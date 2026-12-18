//! Contextual type constraints for ranges whose bounds have no concrete type.

use std::collections::HashMap;

use segel_core::{Binary, Parameter, Span, Type, Unary};

use super::{Body, comparison, display, error, is_shift, logical};
use crate::{
    Result,
    parse::{Expr, ExprKind, LocalType, Stmt, StmtKind},
};

#[derive(Clone, Copy)]
enum Binding {
    Index,
    Known(Type),
    Other,
}

struct Constraints<'a, 'f, 's> {
    checker: &'a Body<'f, 's>,
    scopes: Vec<HashMap<&'s str, Binding>>,
    required: Option<Type>,
}

pub(super) fn infer<'s>(
    checker: &Body<'_, 's>,
    index: &'s str,
    lower: &Expr<'s>,
    upper: &Expr<'s>,
    statements: &[Stmt<'s>],
) -> Result<Type> {
    let mut constraints = Constraints {
        checker,
        scopes: vec![HashMap::from([(index, Binding::Index)])],
        required: None,
    };
    constraints.statements(statements)?;
    let default = if [lower, upper].iter().any(|bound| {
        matches!(&bound.kind, ExprKind::Unary(Unary::Neg, value) if matches!(value.kind, ExprKind::Int(..)))
    }) { Type::I32 } else { Type::Usize };
    Ok(constraints.required.unwrap_or(default))
}

impl<'s> Constraints<'_, '_, 's> {
    fn binding(&self, name: &str, span: Span) -> Binding {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).copied())
            .unwrap_or_else(|| {
                match self
                    .checker
                    .lookup(name, span)
                    .ok()
                    .map(|binding| binding.ty)
                {
                    Some(LocalType::Scalar(ty)) => Binding::Known(ty),
                    _ => Binding::Other,
                }
            })
    }

    fn anchor(&self, expression: &Expr<'s>) -> Option<Type> {
        match &expression.kind {
            ExprKind::Name(name) => match self.binding(name, expression.span) {
                Binding::Known(ty) => Some(ty),
                _ => None,
            },
            ExprKind::Unary(Unary::Not, _) => Some(Type::Bool),
            ExprKind::Unary(_, operand) => self.anchor(operand),
            ExprKind::Binary(op, _, _) if logical(*op) || comparison(*op) => Some(Type::Bool),
            ExprKind::Binary(op, a, b) => self
                .anchor(a)
                .or_else(|| if is_shift(*op) { None } else { self.anchor(b) }),
            ExprKind::Call(name, true, args) if *name != "len" => {
                args.first().and_then(|arg| self.anchor(arg))
            }
            // These cases have a type fixed by their own syntax or an existing signature.
            ExprKind::Unit
            | ExprKind::Bool(_)
            | ExprKind::Int(..)
            | ExprKind::Float(..)
            | ExprKind::Hole(_)
            | ExprKind::Ascribe(..)
            | ExprKind::Cast(..)
            | ExprKind::Call(..)
            | ExprKind::Field(..)
            | ExprKind::Struct(..) => self.checker.hint(expression),
            ExprKind::WordAccess { .. } | ExprKind::StreamIo { .. } | ExprKind::Application(..) => {
                self.checker.hint(expression)
            }
            ExprKind::Array(_)
            | ExprKind::ByteString(_)
            | ExprKind::Repeat(..)
            | ExprKind::Index(..)
            | ExprKind::Deref(_)
            | ExprKind::Borrow { .. }
            | ExprKind::Variant { .. }
            | ExprKind::Match(..)
            | ExprKind::If(..)
            | ExprKind::Try(_) => None,
        }
    }

    fn constrain(&mut self, ty: Option<Type>, span: Span) -> Result<()> {
        let Some(ty) = ty.filter(|ty| ty.width().is_some()) else {
            return Ok(());
        };
        match self.required {
            Some(previous) if previous != ty => Err(error(
                "S0113",
                span,
                format!(
                    "range index is constrained to both {} and {}. Type a bound and use an explicit checked cast where needed",
                    display(previous),
                    display(ty)
                ),
            )),
            _ => {
                self.required = Some(ty);
                Ok(())
            }
        }
    }

    fn expression(&mut self, expr: &Expr<'s>, expected: Option<Type>) -> Result<()> {
        match &expr.kind {
            ExprKind::Name(name) if matches!(self.binding(name, expr.span), Binding::Index) => {
                self.constrain(expected, expr.span)?;
            }
            ExprKind::Index(_, index) => self.expression(index, Some(Type::Usize))?,
            ExprKind::StreamIo { buffer, .. } => self.expression(buffer, None)?,
            ExprKind::Application(operation, Some(input)) => {
                self.expression(input, operation.argument())?
            }
            ExprKind::Borrow {
                range: Some(range), ..
            } => {
                self.expression(&range.0, Some(Type::Usize))?;
                self.expression(&range.1, Some(Type::Usize))?;
            }
            ExprKind::WordAccess {
                index, word, value, ..
            } => {
                self.expression(index, Some(Type::Usize))?;
                if let Some(value) = value {
                    self.expression(value, *word)?;
                }
            }
            ExprKind::Field(base, _) => self.expression(base, None)?,
            ExprKind::Cast(_, _, inner) | ExprKind::Try(inner) => self.expression(inner, None)?,
            ExprKind::Ascribe(ty, inner) => self.expression(inner, Some(*ty))?,
            ExprKind::Unary(_, inner) => self.expression(inner, expected)?,
            ExprKind::Binary(op, a, b) => self.operands(*op, a, b, expected)?,
            ExprKind::Call(name, false, args) => {
                for (index, argument) in args.iter().enumerate() {
                    let expected = match (self.checker.signature)(name)
                        .and_then(|sig| sig.parameters.get(index))
                    {
                        Some(Parameter::Scalar(ty)) => Some(*ty),
                        _ => None,
                    };
                    self.expression(argument, expected)?;
                }
            }
            ExprKind::Call(name, true, args) => {
                if let (Some(operator), [a, b]) = (super::intrinsic(name), args.as_slice()) {
                    self.operands(operator, a, b, expected)?;
                } else if matches!(*name, "extract_bits" | "insert_bits" | "pop_count") {
                    let values = if *name == "insert_bits" { 2 } else { 1 };
                    let hint = expected.or_else(|| {
                        args.iter()
                            .take(values)
                            .find_map(|value| self.anchor(value))
                    });
                    for value in args.iter().take(values) {
                        self.expression(value, hint)?;
                    }
                }
            }
            ExprKind::Array(items)
            | ExprKind::Variant {
                arguments: items, ..
            } => {
                for item in items {
                    self.expression(item, expected)?;
                }
            }
            ExprKind::Repeat(item, _) => self.expression(item, expected)?,
            _ => {}
        }
        Ok(())
    }

    fn operands(
        &mut self,
        operator: Binary,
        a: &Expr<'s>,
        b: &Expr<'s>,
        expected: Option<Type>,
    ) -> Result<()> {
        let lhs = if logical(operator) {
            Some(Type::Bool)
        } else {
            expected
                .filter(|_| !comparison(operator))
                .or_else(|| self.anchor(a))
                .or_else(|| {
                    if is_shift(operator) {
                        None
                    } else {
                        self.anchor(b)
                    }
                })
        };
        self.expression(a, lhs)?;
        self.expression(
            b,
            if is_shift(operator) {
                Some(Type::Usize)
            } else {
                lhs
            },
        )
    }

    fn scoped(&mut self, body: &[Stmt<'s>], shadow: Option<&'s str>) -> Result<()> {
        self.scopes.push(HashMap::new());
        if let Some(name) = shadow {
            self.scopes.last_mut().unwrap().insert(name, Binding::Other);
        }
        let result = self.statements(body);
        self.scopes.pop();
        result
    }

    fn statements(&mut self, body: &[Stmt<'s>]) -> Result<()> {
        for statement in body {
            match &statement.kind {
                StmtKind::Let {
                    name, ty, value, ..
                } => {
                    let expected = match ty {
                        Some(LocalType::Scalar(ty) | LocalType::InferredArray(ty)) => Some(*ty),
                        Some(LocalType::Array(ty)) => Some(ty.element),
                        _ => None,
                    };
                    self.expression(value, expected)?;
                    let binding = if matches!(ty, Some(LocalType::Scalar(_))) {
                        Binding::Known(expected.unwrap())
                    } else if ty.is_none()
                        && let ExprKind::Name(alias) = value.kind
                    {
                        self.binding(alias, value.span)
                    } else {
                        match self.anchor(value) {
                            Some(ty) => Binding::Known(ty),
                            None => Binding::Other,
                        }
                    };
                    self.scopes.last_mut().unwrap().insert(name, binding);
                }
                StmtKind::Assign { place, op, value } => {
                    self.expression(place, None)?;
                    let expected = if op.is_some_and(is_shift) {
                        Some(Type::Usize)
                    } else {
                        self.anchor(place)
                    };
                    self.expression(value, expected)?;
                }
                StmtKind::Return(value) | StmtKind::Tail(value) => {
                    self.expression(value, Some(self.checker.result))?;
                }
                StmtKind::Assert(value) | StmtKind::Evaluate(value) => {
                    self.expression(value, None)?
                }
                StmtKind::If(condition, branch, alternative) => {
                    self.expression(condition, Some(Type::Bool))?;
                    self.scoped(branch, None)?;
                    self.scoped(alternative, None)?;
                }
                StmtKind::While(condition, body) => {
                    if let Some(condition) = condition {
                        self.expression(condition, Some(Type::Bool))?;
                    }
                    self.scoped(body, None)?;
                }
                StmtKind::For(name, lower, upper, body) => {
                    let expected = self.anchor(lower).or_else(|| self.anchor(upper));
                    self.expression(lower, expected)?;
                    self.expression(upper, expected)?;
                    self.scoped(body, Some(name))?;
                }
                StmtKind::ForEach { name, body, .. } => self.scoped(body, Some(name))?,
                StmtKind::Match(input, arms) => {
                    self.expression(input, None)?;
                    for (pattern, body) in arms {
                        self.scoped(body, pattern.binding)?;
                    }
                }
                StmtKind::Scope(body) => self.scoped(body, None)?,
                StmtKind::BoxScope {
                    element,
                    initial,
                    owner,
                    body,
                    on_failure,
                } => {
                    let expected = if element.is_slice() {
                        Type::Usize
                    } else {
                        element.ty()
                    };
                    self.expression(initial, Some(expected))?;
                    self.scoped(body, Some(owner.0))?;
                    if let Some(body) = on_failure {
                        self.scoped(body, None)?;
                    }
                }
                StmtKind::OpenBox { owner, view, body } => {
                    self.expression(owner, None)?;
                    self.scoped(body, Some(view.0))?;
                }
                StmtKind::BorrowScope { parent, view, body } => {
                    self.expression(parent, None)?;
                    self.scoped(body, Some(view.0))?;
                }
                StmtKind::SplitView {
                    parent,
                    at,
                    left,
                    right,
                    body,
                } => {
                    self.expression(parent, None)?;
                    self.expression(at, Some(Type::Usize))?;
                    self.scopes.push(HashMap::from([
                        (left.0, Binding::Other),
                        (right.0, Binding::Other),
                    ]));
                    let result = self.statements(body);
                    self.scopes.pop();
                    result?;
                }
                StmtKind::Alloc {
                    size,
                    initializer,
                    element,
                    view,
                    body,
                    on_failure,
                    ..
                } => {
                    self.expression(size, Some(Type::Usize))?;
                    if let Some(initializer) = initializer {
                        self.expression(initializer, Some(*element))?;
                    }
                    self.scoped(body, Some(view.0))?;
                    if let Some(on_failure) = on_failure {
                        self.scoped(on_failure, None)?;
                    }
                }
                StmtKind::Free { target } => self.expression(target, None)?,
                StmtKind::Break | StmtKind::Continue => {}
            }
        }
        Ok(())
    }
}
