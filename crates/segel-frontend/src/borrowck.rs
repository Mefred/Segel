//! Conflicts involving temporary whole-array/view loans.

use segel_core::{
    Argument, ArrayBase, Borrow, Expr, ExprKind, Span, Stmt, StmtKind, Stream, StructPlace,
};

use crate::{Diagnostic, Result};

pub(crate) fn check(body: &[Stmt]) -> Result<()> {
    for item in body {
        let mut loans = Loans::default();
        match &item.kind {
            StmtKind::Set { value, .. }
            | StmtKind::Return { value }
            | StmtKind::Evaluate { value }
            | StmtKind::FillArray { value, .. } => {
                loans.expression(value)?;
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
                loans.expression(condition)?;
            }
            StmtKind::If {
                condition,
                then_body,
                else_body,
            } => {
                loans.expression(condition)?;
                check(then_body)?;
                check(else_body)?;
            }
            StmtKind::Match { input, arms } => {
                loans.expression(input)?;
                for arm in arms {
                    check(&arm.body)?;
                }
            }
            StmtKind::While { condition, body } => {
                loans.expression(condition)?;
                check(body)?;
            }
            StmtKind::SplitView {
                parent, at, body, ..
            } => {
                loans.borrow(parent)?;
                loans.expression(at)?;
                check(body)?;
            }
            StmtKind::Alloc { size, view: _ } => {
                loans.expression(size)?;
            }
            StmtKind::Free { view: _ } => {}
            StmtKind::InitBytes { .. } | StmtKind::Break | StmtKind::Continue => {}
        }
    }
    Ok(())
}

#[derive(Clone, Default)]
struct Loans {
    active: Vec<(ArrayBase, bool)>,
    destination: Option<ArrayBase>,
    streams: [bool; 2],
}

impl Loans {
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
                let original = self.clone();
                for arm in arms {
                    let mut lane = original.clone();
                    lane.expression(&arm.body)?;
                    for (active, used) in self.streams.iter_mut().zip(lane.streams) {
                        *active |= used;
                    }
                    for loan in lane.active.into_iter().skip(original.active.len()) {
                        if !self.active.contains(&loan) {
                            self.active.push(loan);
                        }
                    }
                }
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
}
