//! Check temporary loans and value availability on normal control paths.

use std::collections::BTreeSet;

use segel_core::{
    Argument, ArrayBase, Borrow, Expr, ExprKind, Span, Stmt, StmtKind, Stream, StructPlace,
};

use crate::{Diagnostic, Result};

pub(crate) fn check(body: &[Stmt], affine: &[bool]) -> Result<()> {
    sequence(body, State::default(), affine).map(|_| ())
}

#[derive(Clone, Default)]
struct State {
    freed: BTreeSet<usize>,
    moved: BTreeSet<usize>,
}

impl State {
    fn extend(&mut self, other: Self) {
        self.freed.extend(other.freed);
        self.moved.extend(other.moved);
    }

    fn len(&self) -> usize {
        self.freed.len() + self.moved.len()
    }
}

#[derive(Default)]
struct Flow {
    next: Option<State>,
    breaks: Option<State>,
    continues: Option<State>,
}

fn merge(target: &mut Option<State>, incoming: Option<State>) {
    if let Some(incoming) = incoming {
        target.get_or_insert_with(State::default).extend(incoming);
    }
}

impl Flow {
    fn next(state: State) -> Self {
        Self {
            next: Some(state),
            ..Self::default()
        }
    }

    fn merge(&mut self, other: Self) {
        merge(&mut self.next, other.next);
        merge(&mut self.breaks, other.breaks);
        merge(&mut self.continues, other.continues);
    }

    fn close_scope(&mut self, view: usize) {
        for state in [&mut self.next, &mut self.breaks, &mut self.continues]
            .into_iter()
            .flatten()
        {
            state.freed.remove(&view);
        }
    }
}

fn sequence(body: &[Stmt], state: State, affine: &[bool]) -> Result<Flow> {
    let mut flow = Flow::next(state);
    for item in body {
        let Some(state) = flow.next.take() else {
            break;
        };
        flow.merge(statement(item, state, affine)?);
    }
    Ok(flow)
}

fn statement(item: &Stmt, state: State, affine: &[bool]) -> Result<Flow> {
    let mut loans = Loans::new(state, affine);
    match &item.kind {
        StmtKind::Set { slot, value } => {
            loans.expression(value)?;
            if !affine.is_empty() {
                loans.state.moved.remove(slot);
            }
        }
        StmtKind::Evaluate { value } | StmtKind::FillArray { value, .. } => {
            loans.expression(value)?;
        }
        StmtKind::DropBox { value } => loans.expression(value)?,
        StmtKind::OwnerScope { body, .. } => return sequence(body, loans.state, affine),
        StmtKind::BoxScope {
            slot,
            initial,
            body,
            on_failure,
        }
        | StmtKind::BoxSliceScope {
            slot,
            count: initial,
            body,
            on_failure,
        } => {
            loans.expression(initial)?;
            let mut success = loans.state.clone();
            success.moved.remove(slot);
            let mut flow = sequence(body, success, affine)?;
            if let Some(failure) = on_failure {
                flow.merge(sequence(failure, loans.state, affine)?);
            }
            return Ok(flow);
        }
        StmtKind::OpenBox { owner, view, body } => {
            loans.expression(owner)?;
            let mut flow = sequence(body, loans.state, affine)?;
            flow.close_scope(*view);
            return Ok(flow);
        }
        StmtKind::BorrowBox { slot, body, .. } => {
            loans.local(*slot, item.span, false)?;
            return sequence(body, loans.state, affine);
        }
        StmtKind::Return { value } => {
            loans.expression(value)?;
            return Ok(Flow::default());
        }
        StmtKind::InitArray { elements, .. } => {
            for element in elements {
                loans.expression(element)?;
            }
        }
        StmtKind::SetElement {
            array,
            index,
            value,
            place_span,
            ..
        } => {
            loans.assignment(*array, index, value, *place_span)?;
        }
        StmtKind::StoreWord {
            array,
            index,
            value,
            ..
        } => loans.assignment(*array, index, value, item.span)?,
        StmtKind::SetField { place, value, .. } => match place {
            StructPlace::Local { slot } => {
                loans.local(*slot, item.span, false)?;
                loans.expression(value)?;
                loans.local(*slot, item.span, false)?;
            }
            StructPlace::Element { array, index, span } => {
                loans.assignment(*array, index, value, *span)?
            }
        },
        StmtKind::Assert { condition } | StmtKind::Contract { condition, .. } => {
            loans.expression(condition)?
        }
        StmtKind::If {
            condition,
            then_body,
            else_body,
        } => {
            loans.expression(condition)?;
            let mut flow = sequence(then_body, loans.state.clone(), affine)?;
            flow.merge(sequence(else_body, loans.state, affine)?);
            return Ok(flow);
        }
        StmtKind::Match { input, arms } => {
            loans.expression(input)?;
            let mut flow = Flow::default();
            for arm in arms {
                let mut state = loans.state.clone();
                if let Some(slot) = arm.bind {
                    state.moved.remove(&slot);
                }
                flow.merge(sequence(&arm.body, state, affine)?);
            }
            return Ok(flow);
        }
        StmtKind::While { condition, body } => {
            return while_flow(condition.as_ref(), body, loans.state, affine);
        }
        StmtKind::SplitView {
            parent, at, body, ..
        } => {
            loans.borrow(parent)?;
            loans.expression(at)?;
            return sequence(body, loans.state, affine);
        }
        StmtKind::BorrowScope { parent, body, .. } => {
            loans.borrow(parent)?;
            return sequence(body, loans.state, affine);
        }
        StmtKind::AllocScope {
            size,
            view,
            body,
            on_failure,
            ..
        } => {
            loans.expression(size)?;
            let (mut flow, failure) = if let Some(on_failure) = on_failure {
                (
                    sequence(body, loans.state.clone(), affine)?,
                    Some(sequence(on_failure, loans.state, affine)?),
                )
            } else {
                (sequence(body, loans.state, affine)?, None)
            };
            flow.close_scope(*view);
            if let Some(failure) = failure {
                flow.merge(failure);
            }
            return Ok(flow);
        }
        StmtKind::Alloc { size, view } => {
            loans.expression(size)?;
            loans.state.freed.remove(view);
        }
        StmtKind::Free { view } => {
            loans.check(ArrayBase::View { slot: *view }, true, item.span)?;
            loans.state.freed.insert(*view);
        }
        StmtKind::Break => {
            return Ok(Flow {
                breaks: Some(loans.state),
                ..Flow::default()
            });
        }
        StmtKind::Continue => {
            return Ok(Flow {
                continues: Some(loans.state),
                ..Flow::default()
            });
        }
        StmtKind::InitBytes { .. } => {}
    }
    Ok(Flow::next(loans.state))
}

fn while_flow(
    condition: Option<&Expr>,
    body: &[Stmt],
    mut head: State,
    affine: &[bool],
) -> Result<Flow> {
    loop {
        let mut evaluated = head.clone();
        if let Some(condition) = condition {
            let mut loans = Loans::new(evaluated, affine);
            loans.expression(condition)?;
            evaluated = loans.state;
        }
        let flow = sequence(body, evaluated.clone(), affine)?;
        let old_size = head.len();
        for state in flow.next.into_iter().chain(flow.continues) {
            head.extend(state);
        }
        if head.len() == old_size {
            if condition.is_none() {
                return Ok(Flow {
                    next: flow.breaks,
                    ..Flow::default()
                });
            }
            if let Some(state) = flow.breaks {
                evaluated.extend(state);
            }
            return Ok(Flow::next(evaluated));
        }
    }
}

#[derive(Clone)]
struct Loans<'a> {
    active: Vec<(ArrayBase, bool)>,
    destination: Option<ArrayBase>,
    streams: [bool; 2],
    state: State,
    affine: &'a [bool],
}

impl<'a> Loans<'a> {
    fn new(state: State, affine: &'a [bool]) -> Self {
        Self {
            active: Vec::new(),
            destination: None,
            streams: [false; 2],
            state,
            affine,
        }
    }

    fn assignment(
        &mut self,
        array: ArrayBase,
        index: &Expr,
        value: &Expr,
        span: Span,
    ) -> Result<()> {
        self.expression(index)?;
        self.check(array, true, span)?;
        self.destination = Some(array);
        self.expression(value)?;
        self.destination = None;
        self.check(array, true, span)
    }

    fn check(&self, base: ArrayBase, exclusive: bool, span: Span) -> Result<()> {
        if let ArrayBase::View { slot } = base
            && self.state.freed.contains(&slot)
        {
            return Err(Diagnostic::new(
                "S0116",
                span,
                "use of a possibly freed buffer",
            ));
        }
        let blocked = (exclusive && self.destination == Some(base))
            || self
                .active
                .iter()
                .any(|&(other, mutable)| other == base && (exclusive || mutable));
        if blocked {
            Err(Diagnostic::new(
                "S0112",
                span,
                "overlapping slice access while an incompatible loan is active",
            ))
        } else {
            Ok(())
        }
    }

    fn borrow(&mut self, borrow: &Borrow) -> Result<()> {
        if let Some(range) = &borrow.range {
            self.expression(&range.start)?;
            self.expression(&range.end)?;
        }
        self.check(borrow.base, borrow.mutable, borrow.span)?;
        self.active.push((borrow.base, borrow.mutable));
        Ok(())
    }

    fn stream(&mut self, stream: Stream, span: Span) -> Result<()> {
        let active = &mut self.streams[stream as usize];
        if *active {
            return Err(Diagnostic::new(
                "S0112",
                span,
                "the stream already has an exclusive loan in this expression",
            ));
        }
        *active = true;
        Ok(())
    }

    fn local(&mut self, slot: usize, span: Span, consume: bool) -> Result<()> {
        if self.affine.get(slot) == Some(&true) {
            if self.state.moved.contains(&slot) {
                return Err(Diagnostic::new(
                    "S0115",
                    span,
                    "use of a possibly moved value",
                ));
            }
            if consume {
                self.state.moved.insert(slot);
            }
        }
        Ok(())
    }

    fn projection(&mut self, expr: &Expr) -> Result<()> {
        match &expr.kind {
            ExprKind::Local { slot } => self.local(*slot, expr.span, false),
            ExprKind::Field { base, .. } => self.projection(base),
            _ => self.expression(expr),
        }
    }

    fn expression(&mut self, expr: &Expr) -> Result<()> {
        match &expr.kind {
            ExprKind::Call { arguments, .. } => {
                for arg in arguments {
                    match arg {
                        Argument::Borrow { borrow } => self.borrow(borrow)?,
                        Argument::Stream { stream } => self.stream(*stream, expr.span)?,
                        Argument::Scalar(value) => self.expression(value)?,
                    }
                }
            }
            ExprKind::StreamIo { stream, buffer, .. } => {
                self.stream(*stream, expr.span)?;
                self.borrow(buffer)?;
            }
            ExprKind::Application {
                argument, buffer, ..
            } => {
                if let Some(argument) = argument {
                    self.expression(argument)?;
                }
                if let Some(buffer) = buffer {
                    self.borrow(buffer)?;
                }
            }
            ExprKind::Binary { left, right, .. } => {
                self.expression(left)?;
                self.expression(right)?;
            }
            ExprKind::Unary { input, .. }
            | ExprKind::Cast { input, .. }
            | ExprKind::Propagate { input, .. } => self.expression(input)?,
            ExprKind::ExchangeField { slot, value, .. } => {
                self.expression(value)?;
                self.local(*slot, expr.span, false)?;
            }
            ExprKind::TakeField { slot, .. } => self.local(*slot, expr.span, true)?,
            ExprKind::Field { base, .. } => self.projection(base)?,
            ExprKind::Struct { fields, .. } => {
                for (_, value) in fields {
                    self.expression(value)?;
                }
            }
            ExprKind::Element { array, index } | ExprKind::LoadWord { array, index, .. } => {
                self.expression(index)?;
                self.check(*array, false, expr.span)?;
            }
            ExprKind::Match { input, arms, .. } => {
                self.expression(input)?;
                self.expression_arms(arms.iter().map(|arm| (arm.bind, &arm.body)))?;
            }
            ExprKind::If {
                condition,
                then_value,
                else_value,
                ..
            } => {
                self.expression(condition)?;
                self.expression_arms([(None, then_value.as_ref()), (None, else_value.as_ref())])?;
            }
            ExprKind::Variant { payload, .. } => {
                if let Some(payload) = payload {
                    self.expression(payload)?;
                }
            }
            ExprKind::ArrayEqual { left, right } => {
                self.check(ArrayBase::Local(*left), false, expr.span)?;
                self.check(ArrayBase::Local(*right), false, expr.span)?;
            }
            ExprKind::ViewLength { view } => {
                self.check(ArrayBase::View { slot: *view }, false, expr.span)?
            }
            ExprKind::Local { slot } => self.local(*slot, expr.span, true)?,
            ExprKind::Const { .. } => {}
        }
        Ok(())
    }

    fn expression_arms<'expr>(
        &mut self,
        arms: impl IntoIterator<Item = (Option<usize>, &'expr Expr)>,
    ) -> Result<()> {
        let original = self.clone();
        for (binding, arm) in arms {
            let mut lane = original.clone();
            if let Some(slot) = binding {
                lane.state.moved.remove(&slot);
            }
            lane.expression(arm)?;
            self.state.moved.extend(lane.state.moved);
            for (active, used) in self.streams.iter_mut().zip(lane.streams) {
                *active |= used;
            }
            for loan in lane.active.into_iter().skip(original.active.len()) {
                if !self.active.contains(&loan) {
                    self.active.push(loan);
                }
            }
        }
        Ok(())
    }
}
