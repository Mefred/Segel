//! Conflicts involving temporary whole-array/view loans.

use segel_core::{Argument, ArrayBase, Expr, ExprKind, Span, Stmt, StmtKind};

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
                loans.expression(index)?;
                loans.check(*array, true, *place_span)?;
                loans.destination = Some(*array);
                loans.expression(value)?;
                loans.destination = None;
                loans.check(*array, true, *place_span)?;
            }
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
            StmtKind::Break | StmtKind::Continue => {}
        }
    }
    Ok(())
}

#[derive(Clone, Default)]
struct Loans {
    active: Vec<(ArrayBase, bool)>,
    destination: Option<ArrayBase>,
}

impl Loans {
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

    fn expression(&mut self, expr: &Expr) -> Result<()> {
        match &expr.kind {
            ExprKind::Call { arguments, .. } => {
                for arg in arguments {
                    match arg {
                        Argument::Borrow { borrow } => {
                            self.check(borrow.base, borrow.mutable, borrow.span)?;
                            self.active.push((borrow.base, borrow.mutable));
                        }
                        Argument::Scalar(value) => self.expression(value)?,
                    }
                }
            }
            ExprKind::Binary { left, right, .. } => {
                self.expression(left)?;
                self.expression(right)?;
            }
            ExprKind::Unary { input, .. }
            | ExprKind::Cast { input, .. }
            | ExprKind::Propagate { input, .. } => self.expression(input)?,
            ExprKind::Element { array, index } => {
                self.expression(index)?;
                self.check(*array, false, expr.span)?;
            }
            ExprKind::Match { input, arms, .. } => {
                self.expression(input)?;
                let original = self.clone();
                for arm in arms {
                    let mut lane = original.clone();
                    lane.expression(&arm.body)?;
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
