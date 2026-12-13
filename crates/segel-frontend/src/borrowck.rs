//! Conflicts involving temporary whole-array/view loans.

use std::collections::BTreeSet;

use segel_core::{
    Argument, ArrayBase, Borrow, Expr, ExprKind, Span, Stmt, StmtKind, Stream, StructPlace,
};

use crate::{Diagnostic, Result};

pub(crate) fn check(body: &[Stmt]) -> Result<()> {
    sequence(body, Freed::new()).map(|_| ())
}

type Freed = BTreeSet<usize>;

#[derive(Default)]
struct Flow {
    next: Option<Freed>,
    breaks: Option<Freed>,
    continues: Option<Freed>,
}

fn merge(target: &mut Option<Freed>, incoming: Option<Freed>) {
    if let Some(incoming) = incoming {
        target.get_or_insert_with(Freed::new).extend(incoming);
    }
}

impl Flow {
    fn next(state: Freed) -> Self {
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
            state.remove(&view);
        }
    }
}

fn sequence(body: &[Stmt], state: Freed) -> Result<Flow> {
    let mut flow = Flow::next(state);
    for item in body {
        let Some(state) = flow.next.take() else {
            break;
        };
        flow.merge(statement(item, state)?);
    }
    Ok(flow)
}

fn statement(item: &Stmt, mut state: Freed) -> Result<Flow> {
    let mut loans = Loans::new(&state);
    match &item.kind {
        StmtKind::Set { value, .. }
        | StmtKind::Evaluate { value }
        | StmtKind::FillArray { value, .. } => {
            loans.expression(value)?;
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
            StructPlace::Local { .. } => loans.expression(value)?,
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
            let mut flow = sequence(then_body, state.clone())?;
            flow.merge(sequence(else_body, state)?);
            return Ok(flow);
        }
        StmtKind::Match { input, arms } => {
            loans.expression(input)?;
            let mut flow = Flow::default();
            for arm in arms {
                flow.merge(sequence(&arm.body, state.clone())?);
            }
            return Ok(flow);
        }
        StmtKind::While { condition, body } => {
            return while_flow(condition.as_ref(), body, state);
        }
        StmtKind::SplitView {
            parent, at, body, ..
        } => {
            loans.borrow(parent)?;
            loans.expression(at)?;
            return sequence(body, state);
        }
        StmtKind::AllocScope {
            size,
            view,
            body,
            on_failure,
            ..
        } => {
            loans.expression(size)?;
            let mut flow = sequence(body, state.clone())?;
            flow.close_scope(*view);
            if let Some(on_failure) = on_failure {
                flow.merge(sequence(on_failure, state)?);
            }
            return Ok(flow);
        }
        StmtKind::Alloc { size, view } => {
            loans.expression(size)?;
            state.remove(view);
        }
        StmtKind::Free { view } => {
            loans.check(ArrayBase::View { slot: *view }, true, item.span)?;
            state.insert(*view);
        }
        StmtKind::Break => {
            return Ok(Flow {
                breaks: Some(state),
                ..Flow::default()
            });
        }
        StmtKind::Continue => {
            return Ok(Flow {
                continues: Some(state),
                ..Flow::default()
            });
        }
        StmtKind::InitBytes { .. } => {}
    }
    Ok(Flow::next(state))
}

fn while_flow(condition: Option<&Expr>, body: &[Stmt], mut head: Freed) -> Result<Flow> {
    loop {
        if let Some(condition) = condition {
            Loans::new(&head).expression(condition)?;
        }
        let flow = sequence(body, head.clone())?;
        let old_size = head.len();
        head.extend(flow.next.into_iter().flatten());
        head.extend(flow.continues.into_iter().flatten());
        if head.len() == old_size {
            if condition.is_none() {
                return Ok(Flow {
                    next: flow.breaks,
                    ..Flow::default()
                });
            }
            head.extend(flow.breaks.into_iter().flatten());
            return Ok(Flow::next(head));
        }
    }
}

#[derive(Clone)]
struct Loans<'a> {
    active: Vec<(ArrayBase, bool)>,
    destination: Option<ArrayBase>,
    streams: [bool; 2],
    freed: &'a Freed,
}

impl<'a> Loans<'a> {
    fn new(freed: &'a Freed) -> Self {
        Self {
            active: Vec::new(),
            destination: None,
            streams: [false; 2],
            freed,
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
            && self.freed.contains(&slot)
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
            | ExprKind::Field { base: input, .. }
            | ExprKind::Propagate { input, .. } => self.expression(input)?,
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
                self.expression_arms(arms.iter().map(|arm| &arm.body))?;
            }
            ExprKind::If {
                condition,
                then_value,
                else_value,
                ..
            } => {
                self.expression(condition)?;
                self.expression_arms([then_value.as_ref(), else_value.as_ref()])?;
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
            ExprKind::Const { .. } | ExprKind::Local { .. } => {}
        }
        Ok(())
    }

    fn expression_arms<'expr>(
        &mut self,
        arms: impl IntoIterator<Item = &'expr Expr>,
    ) -> Result<()> {
        let original = self.clone();
        for arm in arms {
            let mut lane = original.clone();
            lane.expression(arm)?;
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
