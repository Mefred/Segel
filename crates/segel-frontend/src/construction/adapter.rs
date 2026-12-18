//! Adapt authoring nodes directly to the shared frontend, with semantic sites in spans.

use std::collections::HashSet;

use segel_core::{ArrayType, Parameter, Span, Type};

use super::{Binding, Body, Expr, Function};
use crate::{
    Diagnostic, Result,
    parse::{self, ExprKind, LocalType, Stmt, StmtKind},
};

const MAX_NODES: u32 = 8192;
const MAX_DEPTH: usize = 32;
const MAX_PARAMETERS: usize = 32;

pub(super) fn valid_id(id: &str) -> bool {
    id.len() <= 64
        && !parse::reserved(id)
        && id
            .bytes()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
        && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

pub(super) fn function(function: &Function, structs: usize) -> Result<(parse::Function<'_>, u32)> {
    let mut lower = Adapter {
        node: 0,
        holes: HashSet::new(),
        structs,
    };
    let interface = &function.interface;
    let span = lower.site()?;
    identifier(&interface.id, span)?;
    lower.check_type(interface.result, span)?;
    if interface.parameters.len() > MAX_PARAMETERS {
        return Err(Diagnostic::new(
            "S0204",
            span,
            "too many construction parameters",
        ));
    }
    if interface.id == "main" && (!interface.parameters.is_empty() || interface.result != Type::I32)
    {
        return Err(Diagnostic::new(
            "S0108",
            span,
            "entry main must have no parameters and return i32",
        ));
    }
    let parameters = interface
        .parameters
        .iter()
        .map(|binding| {
            let span = lower.site()?;
            let (name, ty) = lower.binding(binding, span)?;
            Ok((name, span, Parameter::Scalar(ty)))
        })
        .collect::<Result<_>>()?;
    let pre = lower.contract(interface.requires.as_ref())?;
    let post = lower.contract(interface.ensures.as_ref())?;
    let body_span = lower.site()?;
    let mut body = Vec::new();
    lower.body(&function.body, &mut body, 0)?;
    Ok((
        parse::Function {
            updates_receiver: false,
            uses_type_template: false,
            module: 0,
            name: &interface.id,
            span,
            declaration_start: span.start,
            body_span,
            public: interface.id == "main",
            parameters,
            result: interface.result,
            io: false,
            pre,
            post,
            body,
        },
        lower.node,
    ))
}

fn identifier(id: &str, span: Span) -> Result<()> {
    if valid_id(id) {
        Ok(())
    } else {
        Err(Diagnostic::new(
            "S0201",
            span,
            "invalid construction identifier",
        ))
    }
}

struct Adapter<'a> {
    node: u32,
    holes: HashSet<&'a str>,
    structs: usize,
}

impl<'a> Adapter<'a> {
    fn check_type(&self, ty: Type, span: Span) -> Result<()> {
        if matches!(ty, Type::Enum(_))
            || matches!(ty, Type::Struct(id) if id as usize >= self.structs)
        {
            return Err(Diagnostic::new(
                "S0202",
                span,
                "type is outside this construction workspace",
            ));
        }
        Ok(())
    }

    fn site(&mut self) -> Result<Span> {
        let span = Span {
            start: self.node,
            end: self.node + 1,
        };
        if self.node >= MAX_NODES {
            return Err(Diagnostic::new(
                "S0204",
                span,
                "construction body exceeds its node budget",
            ));
        }
        self.node += 1;
        Ok(span)
    }

    fn binding(&self, binding: &'a Binding, span: Span) -> Result<(&'a str, Type)> {
        identifier(&binding.name, span)?;
        self.check_type(binding.ty, span)?;
        Ok((&binding.name, binding.ty))
    }

    fn depth(&self, depth: usize) -> Result<()> {
        if depth > MAX_DEPTH {
            return Err(Diagnostic::new(
                "S0204",
                Span {
                    start: self.node,
                    end: self.node + 1,
                },
                "construction body exceeds its nesting budget",
            ));
        }
        Ok(())
    }

    fn contract(&mut self, contract: Option<&'a Expr>) -> Result<Option<(Span, parse::Expr<'a>)>> {
        contract
            .map(|expr| self.expr(expr, 0).map(|expr| (expr.span, expr)))
            .transpose()
    }

    fn body(&mut self, body: &'a Body, statements: &mut Vec<Stmt<'a>>, depth: usize) -> Result<()> {
        self.depth(depth)?;
        let span = self.site()?;
        let kind = match body {
            Body::Return { value } => StmtKind::Return(self.expr(value, depth + 1)?),
            Body::If { condition, yes, no } => {
                let condition = self.expr(condition, depth + 1)?;
                let (mut then_body, mut else_body) = (Vec::new(), Vec::new());
                self.body(yes, &mut then_body, depth + 1)?;
                self.body(no, &mut else_body, depth + 1)?;
                StmtKind::If(condition, then_body, else_body)
            }
            Body::Let {
                binding,
                value,
                next,
                mutable,
            } => {
                let (name, ty) = self.binding(binding, span)?;
                statements.push(Stmt {
                    span,
                    kind: StmtKind::Let {
                        name,
                        mutable: *mutable,
                        ty: Some(LocalType::Scalar(ty)),
                        value: self.expr(value, depth + 1)?,
                    },
                });
                return self.body(next, statements, depth + 1);
            }
            Body::Assign {
                target,
                value,
                next,
            } => {
                let place = self.expr(target, depth + 1)?;
                let value = self.expr(value, depth + 1)?;
                statements.push(Stmt {
                    span,
                    kind: StmtKind::Assign {
                        place,
                        op: None,
                        value,
                    },
                });
                return self.body(next, statements, depth + 1);
            }
            Body::ByteBuffer {
                name,
                length,
                initial,
                next,
            } => {
                identifier(name, span)?;
                let value = if let Some(bytes) = initial {
                    ExprKind::ByteString(bytes.clone())
                } else {
                    let zero = parse::Expr::new(span, ExprKind::Int(0, Some(Type::U8)))?;
                    ExprKind::Repeat(Box::new(zero), *length)
                };
                statements.push(Stmt {
                    span,
                    kind: StmtKind::Let {
                        name,
                        mutable: true,
                        ty: Some(LocalType::Array(ArrayType {
                            element: Type::U8,
                            length: *length,
                        })),
                        value: parse::Expr::new(span, value)?,
                    },
                });
                return self.body(next, statements, depth + 1);
            }
            Body::StoreWord {
                array,
                index,
                word,
                order,
                value,
                next,
            } => {
                identifier(array, span)?;
                let index = Box::new(self.expr(index, depth + 1)?);
                let value = Some(Box::new(self.expr(value, depth + 1)?));
                let access = parse::Expr::new(
                    span,
                    ExprKind::WordAccess {
                        array,
                        index,
                        word: Some(*word),
                        order: *order,
                        value,
                    },
                )?;
                statements.push(Stmt {
                    span,
                    kind: StmtKind::Evaluate(access),
                });
                return self.body(next, statements, depth + 1);
            }
            Body::FoldRange {
                accumulator,
                initial,
                index,
                end,
                updates,
                next,
            } => {
                let (name, accumulator_ty) = self.binding(accumulator, span)?;
                let (index, index_ty) = self.binding(index, span)?;
                if name == index || index_ty.width().is_none() || updates.is_empty() {
                    return Err(Diagnostic::new(
                        "S0207",
                        span,
                        "fold_range requires a distinct integer index and at least one update",
                    ));
                }
                statements.push(Stmt {
                    span,
                    kind: StmtKind::Let {
                        name,
                        mutable: true,
                        ty: Some(LocalType::Scalar(accumulator_ty)),
                        value: self.expr(initial, depth + 1)?,
                    },
                });
                let zero = parse::Expr::new(span, ExprKind::Int(0, Some(index_ty)))?;
                let end = self.expr(end, depth + 1)?;
                let end = parse::Expr::new(end.span, ExprKind::Ascribe(index_ty, Box::new(end)))?;
                let updates = updates
                    .iter()
                    .map(|update| {
                        let value = self.expr(update, depth + 1)?;
                        let span = value.span;
                        let place = parse::Expr::new(span, ExprKind::Name(name))?;
                        Ok(Stmt {
                            span,
                            kind: StmtKind::Assign {
                                place,
                                op: None,
                                value,
                            },
                        })
                    })
                    .collect::<Result<_>>()?;
                statements.push(Stmt {
                    span,
                    kind: StmtKind::For(index, zero, end, updates),
                });
                return self.body(next, statements, depth + 1);
            }
        };
        statements.push(Stmt { span, kind });
        Ok(())
    }

    fn expr(&mut self, value: &'a Expr, depth: usize) -> Result<parse::Expr<'a>> {
        self.depth(depth)?;
        let span = self.site()?;
        if let Expr::Hole { ty, .. } | Expr::Typed { ty, .. } | Expr::Cast { ty, .. } = value {
            self.check_type(*ty, span)?;
        }
        let mut child = |value| self.expr(value, depth + 1).map(Box::new);
        let kind = match value {
            Expr::Hole { id, ty } => {
                identifier(id, span)?;
                if !self.holes.insert(id) {
                    return Err(Diagnostic::new(
                        "S0203",
                        span,
                        "duplicate hole identity in function",
                    ));
                }
                ExprKind::Hole(*ty)
            }
            Expr::Value { name } => {
                identifier(name, span)?;
                ExprKind::Name(name)
            }
            Expr::Unit => ExprKind::Unit,
            Expr::Bool { value } => ExprKind::Bool(*value),
            Expr::Float { value } => {
                let token = crate::lex::scan_prefix(value, 1)
                    .ok()
                    .and_then(|tokens| tokens.first().copied());
                match token {
                    Some(crate::lex::Token {
                        kind: crate::lex::Kind::Float(text, suffix),
                        span: site,
                    }) if site.start == 0 && site.end as usize == value.len() => {
                        ExprKind::Float(text, suffix)
                    }
                    _ => {
                        return Err(Diagnostic::new(
                            "S0202",
                            span,
                            "expected one floating literal",
                        ));
                    }
                }
            }
            Expr::Int { value } => ExprKind::Int(*value, None),
            Expr::Typed { ty, value } => ExprKind::Ascribe(*ty, child(value)?),
            Expr::Unary { operator, value } => ExprKind::Unary(*operator, child(value)?),
            Expr::Binary {
                operator,
                left,
                right,
            } => ExprKind::Binary(*operator, child(left)?, child(right)?),
            Expr::Cast { ty, value, mode } => ExprKind::Cast(*ty, *mode, child(value)?),
            Expr::Call {
                function,
                arguments,
            } => {
                identifier(function, span)?;
                let arguments = arguments
                    .iter()
                    .map(|value| self.expr(value, depth + 1))
                    .collect::<Result<_>>()?;
                ExprKind::Call(function, false, arguments)
            }
            Expr::Struct { structure, fields } => {
                identifier(structure, span)?;
                let fields = fields
                    .iter()
                    .map(|field| {
                        identifier(&field.name, span)?;
                        let value = self.expr(&field.value, depth + 1)?;
                        Ok((field.name.as_str(), value.span, value))
                    })
                    .collect::<Result<_>>()?;
                ExprKind::Struct(structure, fields)
            }
            Expr::Field { value, field } => {
                identifier(field, span)?;
                ExprKind::Field(child(value)?, field)
            }
            Expr::Intrinsic { name, arguments } => {
                identifier(name, span)?;
                let arguments = arguments
                    .iter()
                    .map(|value| self.expr(value, depth + 1))
                    .collect::<Result<_>>()?;
                ExprKind::Call(name, true, arguments)
            }
            Expr::LoadWord {
                array,
                index,
                word,
                order,
            } => {
                identifier(array, span)?;
                ExprKind::WordAccess {
                    array,
                    index: child(index)?,
                    word: *word,
                    order: *order,
                    value: None,
                }
            }
            Expr::ExtractBits {
                value,
                offset,
                width,
            } => {
                if *width == 0 || u16::from(*offset) + u16::from(*width) > 32 {
                    return Err(Diagnostic::new(
                        "S0205",
                        span,
                        "extract_bits requires 0 < width and offset + width <= 32",
                    ));
                }
                let input = parse::Expr::new(span, ExprKind::Ascribe(Type::U32, child(value)?))?;
                let count =
                    parse::Expr::new(span, ExprKind::Int(u64::from(*offset), Some(Type::Usize)))?;
                let width =
                    parse::Expr::new(span, ExprKind::Int(u64::from(*width), Some(Type::Usize)))?;
                ExprKind::Call("extract_bits", true, vec![input, count, width])
            }
        };
        parse::Expr::new(span, kind)
    }
}
