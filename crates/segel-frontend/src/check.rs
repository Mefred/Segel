use std::collections::HashMap;

use segel_core::{
    Binary, Expr, ExprKind, FORMAT_VERSION, Function, Program, Span, Stmt, StmtKind, Type, Unary,
    Value,
};

use crate::{Diagnostic, Module, Result, parse};

struct Signature {
    id: usize,
    parameters: Vec<Type>,
    result: Type,
}

pub(crate) fn check(syntax: Vec<parse::Function<'_>>) -> Result<Module> {
    let mut signatures = HashMap::with_capacity(syntax.len());
    let mut entry = None;
    for (id, function) in syntax.iter().enumerate() {
        let signature = Signature {
            id,
            parameters: function.parameters.iter().map(|&(_, _, ty)| ty).collect(),
            result: function.result,
        };
        if signatures.insert(function.name, signature).is_some() {
            return Err(error(
                "S0101",
                function.span,
                format!("duplicate function `{}`", function.name),
            ));
        }
        if function.public && function.name == "main" {
            if !function.parameters.is_empty() || function.result != Type::I32 {
                return Err(error(
                    "S0108",
                    function.span,
                    "the scalar entry must be `pub fn main() -> i32`",
                ));
            }
            entry = Some(id);
        }
    }
    let mut functions = Vec::with_capacity(syntax.len());
    for function in syntax {
        functions.push(Body::lower(function, &signatures)?);
    }
    Ok(Module {
        program: Program {
            version: FORMAT_VERSION,
            functions,
        },
        entry,
    })
}

#[derive(Clone, Copy)]
struct Binding {
    slot: usize,
    ty: Type,
    mutable: bool,
}

#[derive(Clone, Copy)]
enum Loop {
    While,
    For { slot: usize, ty: Type, span: Span },
}

struct Body<'f, 's> {
    signatures: &'f HashMap<&'s str, Signature>,
    scopes: Vec<HashMap<&'s str, Binding>>,
    locals: Vec<Type>,
    loop_kind: Option<Loop>,
    post: Option<(usize, Stmt)>,
    result: Type,
}

impl<'s> Body<'_, 's> {
    fn lower(
        function: parse::Function<'s>,
        signatures: &HashMap<&'s str, Signature>,
    ) -> Result<Function> {
        let mut this = Body {
            signatures,
            scopes: vec![HashMap::new()],
            locals: Vec::new(),
            loop_kind: None,
            post: None,
            result: function.result,
        };
        for &(name, span, ty) in &function.parameters {
            this.bind(name, ty, false, span)?;
        }
        let mut body = Vec::new();
        if let Some((span, condition)) = function.pre {
            body.push(this.contract(span, &condition, false)?);
        }
        if let Some((span, condition)) = function.post {
            let slot = this.slot(function.result);
            if function.result != Type::Unit {
                this.scopes[0].insert(
                    "result",
                    Binding {
                        slot,
                        ty: function.result,
                        mutable: false,
                    },
                );
            }
            let contract = this.contract(span, &condition, true)?;
            this.scopes[0].remove("result");
            this.post = Some((slot, contract));
        }
        let (statements, falls_through) = this.statements(&function.body)?;
        body.extend(statements);
        if falls_through && function.result != Type::Unit {
            return Err(error(
                "S0107",
                function.span,
                "the function may end without returning a value",
            ));
        }
        if falls_through && this.post.is_some() {
            let result = this.return_kind(
                &mut body,
                function.span,
                Expr {
                    span: function.span,
                    kind: ExprKind::Const { value: Value::Unit },
                },
            );
            body.push(stmt(result, function.span));
        }
        Ok(Function {
            name: function.name.to_owned(),
            parameters: function
                .parameters
                .into_iter()
                .map(|(_, _, ty)| ty)
                .collect(),
            result: function.result,
            locals: this.locals,
            body,
        })
    }

    fn contract(&self, span: Span, source: &parse::Expr<'s>, post: bool) -> Result<Stmt> {
        ensure_total_contract(source)?;
        let (condition, _) = self.expr(source, Some(Type::Bool))?;
        Ok(stmt(StmtKind::Contract { condition, post }, span))
    }

    fn return_kind(&self, body: &mut Vec<Stmt>, span: Span, value: Expr) -> StmtKind {
        if let Some((slot, contract)) = &self.post {
            body.push(stmt(StmtKind::Set { slot: *slot, value }, span));
            body.push(contract.clone());
            StmtKind::Return {
                value: local(*slot, span),
            }
        } else {
            StmtKind::Return { value }
        }
    }

    fn slot(&mut self, ty: Type) -> usize {
        let n = self.locals.len();
        self.locals.push(ty);
        n
    }

    fn bind(&mut self, name: &'s str, ty: Type, mutable: bool, span: Span) -> Result<usize> {
        if self.scopes.last().unwrap().contains_key(name) {
            return Err(error(
                "S0101",
                span,
                format!("`{name}` is already declared in this scope"),
            ));
        }
        let slot = self.slot(ty);
        self.scopes
            .last_mut()
            .unwrap()
            .insert(name, Binding { slot, ty, mutable });
        Ok(slot)
    }

    fn lookup(&self, name: &str, span: Span) -> Result<Binding> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).copied())
            .ok_or_else(|| error("S0100", span, format!("unknown local `{name}`")))
    }

    fn scoped(&mut self, syntax: &[parse::Stmt<'s>]) -> Result<(Vec<Stmt>, bool)> {
        self.scopes.push(HashMap::new());
        let result = self.statements(syntax);
        self.scopes.pop();
        result
    }

    fn statements(&mut self, syntax: &[parse::Stmt<'s>]) -> Result<(Vec<Stmt>, bool)> {
        let mut body = Vec::new();
        let mut falls_through = true;
        for statement in syntax {
            let span = statement.span;
            use parse::StmtKind as Source;
            let kind = match &statement.kind {
                Source::Let {
                    name,
                    mutable,
                    ty,
                    value,
                } => {
                    let (value, ty) = self.expr(value, *ty)?;
                    let slot = self.bind(name, ty, *mutable, span)?;
                    StmtKind::Set { slot, value }
                }
                Source::Assign { name, op, value } => {
                    let binding = self.lookup(name, span)?;
                    if !binding.mutable {
                        return Err(error("S0104", span, format!("`{name}` is immutable")));
                    }
                    let value = if let Some(op) = op {
                        inferred_operator_type(*op, binding.ty, span)?;
                        let input = if is_shift(*op) {
                            Type::Usize
                        } else {
                            binding.ty
                        };
                        let (right, _) = self.expr(value, Some(input))?;
                        binary(*op, local(binding.slot, span), right, span)
                    } else {
                        self.expr(value, Some(binding.ty))?.0
                    };
                    StmtKind::Set {
                        slot: binding.slot,
                        value,
                    }
                }
                Source::Return(value) => {
                    let (value, _) = self.expr(value, Some(self.result))?;
                    falls_through = false;
                    self.return_kind(&mut body, span, value)
                }
                Source::Assert(condition) => {
                    let (condition, _) = self.expr(condition, Some(Type::Bool))?;
                    StmtKind::Assert { condition }
                }
                Source::Evaluate(value) => StmtKind::Evaluate {
                    value: self.expr(value, None)?.0,
                },
                Source::Scope(inner) => {
                    let (inner, falls) = self.scoped(inner)?;
                    body.extend(inner);
                    falls_through &= falls;
                    continue;
                }
                Source::If(condition, yes, no) => {
                    let (condition, _) = self.expr(condition, Some(Type::Bool))?;
                    let (then_body, yes_falls) = self.scoped(yes)?;
                    let (else_body, no_falls) = self.scoped(no)?;
                    falls_through &= yes_falls || no_falls;
                    StmtKind::If {
                        condition,
                        then_body,
                        else_body,
                    }
                }
                Source::While(condition, inner) => {
                    let (condition, _) = self.expr(condition, Some(Type::Bool))?;
                    let outer = self.loop_kind.replace(Loop::While);
                    let result = self.scoped(inner);
                    self.loop_kind = outer;
                    StmtKind::While {
                        condition,
                        body: result?.0,
                    }
                }
                Source::For(name, low, high, inner) => {
                    let ty = self
                        .hint(low)
                        .or_else(|| self.hint(high))
                        .unwrap_or(Type::Usize);
                    integer(ty, span)?;
                    let (low, _) = self.expr(low, Some(ty))?;
                    let (high, _) = self.expr(high, Some(ty))?;
                    self.scopes.push(HashMap::new());
                    let index = self.bind(name, ty, false, span)?;
                    let bound = self.slot(ty);
                    body.push(stmt(
                        StmtKind::Set {
                            slot: index,
                            value: low,
                        },
                        span,
                    ));
                    body.push(stmt(
                        StmtKind::Set {
                            slot: bound,
                            value: high,
                        },
                        span,
                    ));
                    let loop_kind = Loop::For {
                        slot: index,
                        ty,
                        span,
                    };
                    let outer = self.loop_kind.replace(loop_kind);
                    let result = self.statements(inner);
                    self.scopes.pop();
                    self.loop_kind = outer;
                    let (mut inner, falls) = result?;
                    if falls {
                        inner.push(latch(loop_kind).unwrap());
                    }
                    let condition =
                        binary(Binary::Lt, local(index, span), local(bound, span), span);
                    StmtKind::While {
                        condition,
                        body: inner,
                    }
                }
                Source::Break | Source::Continue => {
                    let kind = self.loop_kind.ok_or_else(|| {
                        error("S0106", span, "loop control needs an enclosing loop")
                    })?;
                    falls_through = false;
                    if matches!(statement.kind, Source::Break) {
                        StmtKind::Break
                    } else {
                        body.extend(latch(kind));
                        StmtKind::Continue
                    }
                }
            };
            body.push(stmt(kind, span));
        }
        Ok((body, falls_through))
    }

    fn hint(&self, expression: &parse::Expr<'s>) -> Option<Type> {
        use parse::ExprKind::*;
        match &expression.kind {
            Unit => Some(Type::Unit),
            Bool(_) | Unary(segel_core::Unary::Not, _) => Some(Type::Bool),
            Int(_) => None,
            Name(name) => self.lookup(name, expression.span).ok().map(|b| b.ty),
            Unary(_, input) => self.hint(input),
            Binary(op, ..) if comparison(*op) || logical(*op) => Some(Type::Bool),
            Binary(op, lhs, rhs) => self
                .hint(lhs)
                .or_else(|| if is_shift(*op) { None } else { self.hint(rhs) }),
            Cast(ty, _) => Some(*ty),
            Call(name, false, _) => self.signatures.get(name).map(|signature| signature.result),
            Call(_, true, operands) => operands.first().and_then(|arg| self.hint(arg)),
        }
    }

    fn expr(&self, source: &parse::Expr<'s>, expected: Option<Type>) -> Result<(Expr, Type)> {
        use parse::ExprKind as Ast;
        let span = source.span;
        let (kind, ty) = match &source.kind {
            Ast::Unit => (ExprKind::Const { value: Value::Unit }, Type::Unit),
            Ast::Bool(value) => (
                ExprKind::Const {
                    value: Value::Bool(*value),
                },
                Type::Bool,
            ),
            Ast::Int(value) => {
                let ty = expected.unwrap_or(Type::I32);
                (literal(*value, false, ty, span)?, ty)
            }
            Ast::Name(name) => {
                let binding = self.lookup(name, span)?;
                (ExprKind::Local { slot: binding.slot }, binding.ty)
            }
            Ast::Unary(Unary::Neg, input) if matches!(input.kind, Ast::Int(_)) => {
                let Ast::Int(bits) = input.kind else {
                    unreachable!()
                };
                let ty = expected.unwrap_or(Type::I32);
                (literal(bits, true, ty, span)?, ty)
            }
            Ast::Unary(operator, input) => {
                let (input, ty) = self.expr(
                    input,
                    if *operator == Unary::Not {
                        Some(Type::Bool)
                    } else {
                        expected
                    },
                )?;
                if *operator != Unary::Not {
                    integer(ty, span)?;
                }
                (
                    ExprKind::Unary {
                        operator: *operator,
                        input: Box::new(input),
                    },
                    ty,
                )
            }
            Ast::Binary(operator, left, right) => {
                return self.operation(*operator, left, right, expected, span);
            }
            Ast::Cast(target, source) => {
                let (source, ty) = self.expr(source, None)?;
                integer(ty, span)?;
                integer(*target, span)?;
                (
                    ExprKind::Cast {
                        target: *target,
                        input: Box::new(source),
                    },
                    *target,
                )
            }
            Ast::Call(name, true, arguments) => {
                let operator = intrinsic(name).ok_or_else(|| {
                    error("S0100", span, format!("unknown core intrinsic `{name}`"))
                })?;
                let [left, right] = arguments.as_slice() else {
                    return Err(error("S0105", span, "the intrinsic expects two arguments"));
                };
                return self.operation(operator, left, right, expected, span);
            }
            Ast::Call(name, false, arguments) => {
                let signature = self
                    .signatures
                    .get(name)
                    .ok_or_else(|| error("S0100", span, format!("unknown function `{name}`")))?;
                if arguments.len() != signature.parameters.len() {
                    return Err(error(
                        "S0105",
                        span,
                        format!("`{name}` expects {} arguments", signature.parameters.len()),
                    ));
                }
                let arguments = arguments
                    .iter()
                    .zip(&signature.parameters)
                    .map(|(arg, &ty)| self.expr(arg, Some(ty)).map(|(expr, _)| expr))
                    .collect::<Result<_>>()?;
                (
                    ExprKind::Call {
                        function: signature.id,
                        arguments,
                    },
                    signature.result,
                )
            }
        };
        exact(ty, expected, span)?;
        Ok((Expr { span, kind }, ty))
    }

    fn operation(
        &self,
        op: Binary,
        left: &parse::Expr<'s>,
        right: &parse::Expr<'s>,
        expected: Option<Type>,
        span: Span,
    ) -> Result<(Expr, Type)> {
        let hint = if logical(op) {
            Some(Type::Bool)
        } else {
            expected
                .filter(|_| !comparison(op))
                .or_else(|| self.hint(left))
                .or_else(|| if is_shift(op) { None } else { self.hint(right) })
        };
        let (left, operand) = self.expr(left, hint)?;
        let ty = inferred_operator_type(op, operand, span)?;
        let (right, _) = self.expr(
            right,
            Some(if is_shift(op) { Type::Usize } else { operand }),
        )?;
        exact(ty, expected, span)?;
        Ok((binary(op, left, right, span), ty))
    }
}

fn ensure_total_contract(expr: &parse::Expr<'_>) -> Result<()> {
    use parse::ExprKind::*;
    match &expr.kind {
        Bool(_) | Int(_) | Name(_) => Ok(()),
        Unary(segel_core::Unary::Neg, operand) if matches!(operand.kind, Int(_)) => Ok(()),
        Unary(segel_core::Unary::Not, operand) => ensure_total_contract(operand),
        Binary(op, left, right) if comparison(*op) || logical(*op) => {
            ensure_total_contract(left)?;
            ensure_total_contract(right)
        }
        _ => Err(error(
            "S0109",
            expr.span,
            "contracts require total boolean and comparison expressions",
        )),
    }
}

fn stmt(kind: StmtKind, span: Span) -> Stmt {
    Stmt { span, kind }
}
fn local(slot: usize, span: Span) -> Expr {
    Expr {
        span,
        kind: ExprKind::Local { slot },
    }
}
fn binary(operator: Binary, left: Expr, right: Expr, span: Span) -> Expr {
    Expr {
        span,
        kind: ExprKind::Binary {
            operator,
            left: Box::new(left),
            right: Box::new(right),
        },
    }
}
fn latch(kind: Loop) -> Option<Stmt> {
    let Loop::For { slot, ty, span } = kind else {
        return None;
    };
    let value = binary(
        Binary::Add,
        local(slot, span),
        Expr {
            span,
            kind: ExprKind::Const {
                value: Value::Int(ty, 1),
            },
        },
        span,
    );
    Some(stmt(StmtKind::Set { slot, value }, span))
}

fn literal(magnitude: u64, negative: bool, ty: Type, span: Span) -> Result<ExprKind> {
    let width = integer(ty, span)?;
    let value = if negative {
        -i128::from(magnitude)
    } else {
        i128::from(magnitude)
    };
    let (min, max) = if ty.signed() {
        let signed_limit = 1_i128 << (width - 1);
        (-signed_limit, signed_limit - 1)
    } else {
        (0, (1_i128 << width) - 1)
    };
    if !(min..=max).contains(&value) {
        return Err(error(
            "S0103",
            span,
            format!("integer literal is out of range for {}", display(ty)),
        ));
    }
    let mask = u64::MAX >> (64 - width);
    Ok(ExprKind::Const {
        value: Value::Int(ty, value as u64 & mask),
    })
}

fn inferred_operator_type(op: Binary, operand: Type, span: Span) -> Result<Type> {
    if matches!(op, Binary::Eq | Binary::Ne) && operand == Type::Bool {
        return Ok(Type::Bool);
    }
    if logical(op) {
        exact(operand, Some(Type::Bool), span)?;
        return Ok(Type::Bool);
    }
    integer(operand, span)?;
    Ok(if comparison(op) { Type::Bool } else { operand })
}

fn integer(ty: Type, span: Span) -> Result<u32> {
    ty.width().ok_or_else(|| {
        error(
            "S0102",
            span,
            format!("expected an integer, found {}", display(ty)),
        )
    })
}
fn exact(ty: Type, expected: Option<Type>, span: Span) -> Result<()> {
    if let Some(expected) = expected
        && ty != expected
    {
        return Err(error(
            "S0102",
            span,
            format!("expected {}, found {}", display(expected), display(ty)),
        ));
    }
    Ok(())
}
fn display(ty: Type) -> &'static str {
    match ty {
        Type::Unit => "()",
        Type::Bool => "bool",
        Type::I8 => "i8",
        Type::I16 => "i16",
        Type::I32 => "i32",
        Type::I64 => "i64",
        Type::Isize => "isize",
        Type::U8 => "u8",
        Type::U16 => "u16",
        Type::U32 => "u32",
        Type::U64 => "u64",
        Type::Usize => "usize",
    }
}
fn logical(op: Binary) -> bool {
    matches!(op, Binary::And | Binary::Or)
}
fn is_shift(op: Binary) -> bool {
    matches!(op, Binary::Shl | Binary::Shr)
}
fn comparison(op: Binary) -> bool {
    matches!(
        op,
        Binary::Eq | Binary::Ne | Binary::Lt | Binary::Le | Binary::Gt | Binary::Ge
    )
}
fn error(code: &'static str, span: Span, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(code, span, message)
}

fn intrinsic(name: &str) -> Option<Binary> {
    use Binary::*;
    Some(match name {
        "wrapping_add" => WrappingAdd,
        "wrapping_sub" => WrappingSub,
        "wrapping_mul" => WrappingMul,
        "bit_and" => BitAnd,
        "bit_or" => BitOr,
        "bit_xor" => BitXor,
        "shift_left" => Shl,
        "shift_right" => Shr,
        _ => return None,
    })
}
