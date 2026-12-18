//! Parse familiar scalar expressions as an authoring projection.

use super::{Expr, Member};
use crate::{Diagnostic, Result, lex, parse};

pub(super) fn expression(source: &str) -> Result<Expr> {
    if source.len() > 16_384 {
        return Err(Diagnostic::new(
            "S0204",
            segel_core::Span::default(),
            "source fragment exceeds 16 KiB",
        ));
    }
    convert(parse::scalar_fragment(&lex::scan(source)?)?)
}

fn convert(syntax: parse::Expr<'_>) -> Result<Expr> {
    use parse::ExprKind as Ast;

    Ok(match syntax.kind {
        Ast::Unit => Expr::Unit,
        Ast::Bool(value) => Expr::Bool { value },
        Ast::Float(text, suffix) => Expr::Float {
            value: match suffix {
                Some(segel_core::Type::F32) => format!("{text}f32"),
                Some(segel_core::Type::F64) => format!("{text}f64"),
                _ => text.to_owned(),
            },
        },
        Ast::Int(value, suffix) => {
            let value = Expr::Int { value };
            if let Some(ty) = suffix {
                Expr::Typed {
                    ty,
                    value: Box::new(value),
                }
            } else {
                value
            }
        }
        // A signed minimum is one literal for checking purposes. Move its suffix
        // outside the negation so that this remains true in the structured form.
        Ast::Unary(segel_core::Unary::Neg, operand)
            if matches!(operand.kind, Ast::Int(_, Some(_))) =>
        {
            let Ast::Int(value, Some(ty)) = operand.kind else {
                unreachable!()
            };
            Expr::Typed {
                ty,
                value: Box::new(Expr::Unary {
                    operator: segel_core::Unary::Neg,
                    value: Box::new(Expr::Int { value }),
                }),
            }
        }
        Ast::Name(name) => Expr::Value {
            name: name.to_owned(),
        },
        Ast::Unary(operator, value) => Expr::Unary {
            operator,
            value: Box::new(convert(*value)?),
        },
        Ast::Binary(operator, left, right) => Expr::Binary {
            operator,
            left: Box::new(convert(*left)?),
            right: Box::new(convert(*right)?),
        },
        Ast::Cast(ty, mode, value) => Expr::Cast {
            ty,
            mode,
            value: Box::new(convert(*value)?),
        },
        Ast::Struct(name, fields) => Expr::Struct {
            structure: name.to_owned(),
            fields: fields
                .into_iter()
                .map(|(name, _, value)| {
                    Ok(Member {
                        name: name.to_owned(),
                        value: convert(value)?,
                    })
                })
                .collect::<Result<_>>()?,
        },
        Ast::Field(value, field) => Expr::Field {
            value: Box::new(convert(*value)?),
            field: field.to_owned(),
        },
        Ast::WordAccess {
            array,
            index,
            word,
            order,
            value: None,
        } => Expr::LoadWord {
            array: array.to_owned(),
            index: Box::new(convert(*index)?),
            word,
            order,
        },
        Ast::Call(function, false, arguments) => Expr::Call {
            function: function.to_owned(),
            arguments: arguments.into_iter().map(convert).collect::<Result<_>>()?,
        },
        Ast::Call(name, true, arguments) => Expr::Intrinsic {
            name: name.to_owned(),
            arguments: arguments.into_iter().map(convert).collect::<Result<_>>()?,
        },
        _ => {
            return Err(Diagnostic::new(
                "S0206",
                syntax.span,
                "operation is outside the scalar source-fragment profile",
            ));
        }
    })
}
