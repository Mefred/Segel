//! Tree-walking reference evaluator for versioned, checked scalar core fixtures.

use segel_core::{
    ArrayType, Binary, Expr, ExprKind, FORMAT_VERSION, Program, Span, Stmt, StmtKind, Trap, Type,
    Unary, Value,
};

mod integer;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub fuel: u64,
    pub call_depth: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            fuel: 100_000,
            call_depth: 64,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Trap { kind: Trap, span: Span },
    FuelExhausted,
    CallDepthExceeded,
    EvaluationDepthExceeded,
    UnsupportedVersion(u32),
    InvalidCore(&'static str),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Trap { kind, span } => write!(out, "{kind:?} at {}..{}", span.start, span.end),
            Self::FuelExhausted => out.write_str("model fuel exhausted"),
            Self::CallDepthExceeded => out.write_str("model call depth exceeded"),
            Self::EvaluationDepthExceeded => out.write_str("model evaluation stack limit exceeded"),
            Self::UnsupportedVersion(v) => write!(out, "unsupported core version {v}"),
            Self::InvalidCore(message) => write!(out, "invalid checked core: {message}"),
        }
    }
}

impl std::error::Error for Failure {}

pub fn evaluate(
    program: &Program,
    entry: usize,
    arguments: &[Value],
    limits: Limits,
) -> Result<Value, Failure> {
    if program.version != FORMAT_VERSION {
        return Err(Failure::UnsupportedVersion(program.version));
    }
    let mut evaluator = Evaluator {
        program,
        fuel: limits.fuel,
        depth: limits.call_depth.min(128),
        nesting: 0,
    };
    evaluator.call(entry, arguments)
}

struct Evaluator<'p> {
    program: &'p Program,
    fuel: u64,
    depth: u32,
    nesting: u16,
}

enum Flow {
    Next,
    Return(Value),
    Break,
    Continue,
}

struct Frame<'p> {
    locals: Vec<Option<Value>>,
    types: &'p [Type],
    arrays: Vec<Option<Vec<Value>>>,
    array_types: &'p [ArrayType],
}

impl Evaluator<'_> {
    fn tick(&mut self) -> Result<(), Failure> {
        self.fuel = self.fuel.checked_sub(1).ok_or(Failure::FuelExhausted)?;
        Ok(())
    }

    fn call(&mut self, id: usize, args: &[Value]) -> Result<Value, Failure> {
        self.tick()?;
        let fun = self
            .program
            .functions
            .get(id)
            .ok_or(Failure::InvalidCore("unknown function index"))?;
        if fun.parameters.len() != args.len() || !fun.locals.starts_with(&fun.parameters) {
            return Err(Failure::InvalidCore(
                "function parameters disagree with the frame",
            ));
        }
        for (value, &ty) in args.iter().zip(&fun.parameters) {
            validate(*value, ty)?;
        }
        let mut frame = Frame {
            locals: vec![None; fun.locals.len()],
            types: &fun.locals,
            arrays: vec![None; fun.arrays.len()],
            array_types: &fun.arrays,
        };
        for (slot, &value) in frame.locals.iter_mut().zip(args) {
            *slot = Some(value);
        }
        self.depth = self
            .depth
            .checked_sub(1)
            .ok_or(Failure::CallDepthExceeded)?;
        let result = self.block(&fun.body, &mut frame);
        self.depth += 1;
        let value = match result? {
            Flow::Return(value) => value,
            Flow::Next if fun.result == Type::Unit => Value::Unit,
            Flow::Next => {
                return Err(Failure::InvalidCore(
                    "function fell through without a result",
                ));
            }
            Flow::Break | Flow::Continue => {
                return Err(Failure::InvalidCore("loop control escaped the function"));
            }
        };
        validate(value, fun.result)?;
        Ok(value)
    }

    fn nested<T>(
        &mut self,
        evaluate: impl FnOnce(&mut Self) -> Result<T, Failure>,
    ) -> Result<T, Failure> {
        if self.nesting == 256 {
            return Err(Failure::EvaluationDepthExceeded);
        }
        self.nesting += 1;
        let result = evaluate(self);
        self.nesting -= 1;
        result
    }

    fn block(&mut self, block: &[Stmt], frame: &mut Frame<'_>) -> Result<Flow, Failure> {
        self.nested(|this| this.block_inner(block, frame))
    }

    fn block_inner(&mut self, block: &[Stmt], frame: &mut Frame<'_>) -> Result<Flow, Failure> {
        for stmt in block {
            self.tick()?;
            match &stmt.kind {
                StmtKind::Set { slot, value } => {
                    let ty = *frame
                        .types
                        .get(*slot)
                        .ok_or(Failure::InvalidCore("unknown local index"))?;
                    let value = self.expr(value, frame)?;
                    validate(value, ty)?;
                    frame.locals[*slot] = Some(value);
                }
                StmtKind::InitArray { array, elements } => {
                    let ty = *frame
                        .array_types
                        .get(*array)
                        .ok_or(Failure::InvalidCore("unknown array slot"))?;
                    if elements.len() != ty.length as usize {
                        return Err(Failure::InvalidCore(
                            "array initializer length disagrees with its type",
                        ));
                    }
                    let mut values = Vec::with_capacity(elements.len());
                    for element in elements {
                        let value = self.expr(element, frame)?;
                        validate(value, ty.element)?;
                        values.push(value);
                    }
                    frame.arrays[*array] = Some(values);
                }
                StmtKind::SetElement {
                    array,
                    index,
                    value,
                    update,
                    place_span,
                } => {
                    let index = index_value(self.expr(index, frame)?)?;
                    let old = get_element(frame, *array, index, *place_span)?;
                    let value = self.expr(value, frame)?;
                    let value = if let Some(op) = update {
                        integer::binary(*op, old, value, stmt.span)?
                    } else {
                        value
                    };
                    validate(value, frame.array_types[*array].element)?;
                    frame.arrays[*array]
                        .as_mut()
                        .expect("checked initialized array")[index] = value;
                }
                StmtKind::Return { value } => return Ok(Flow::Return(self.expr(value, frame)?)),
                StmtKind::Assert { condition } => {
                    if !boolean(self.expr(condition, frame)?)? {
                        return Err(Failure::Trap {
                            kind: Trap::AssertionFalse,
                            span: stmt.span,
                        });
                    }
                }
                StmtKind::Contract { condition, post } => {
                    if !boolean(self.expr(condition, frame)?)? {
                        let kind = if *post {
                            Trap::PostconditionFalse
                        } else {
                            Trap::PreconditionFalse
                        };
                        return Err(Failure::Trap {
                            kind,
                            span: stmt.span,
                        });
                    }
                }
                StmtKind::Evaluate { value } => {
                    self.expr(value, frame)?;
                }
                StmtKind::If {
                    condition,
                    then_body,
                    else_body,
                } => {
                    let branch = if boolean(self.expr(condition, frame)?)? {
                        then_body
                    } else {
                        else_body
                    };
                    match self.block(branch, frame)? {
                        Flow::Next => {}
                        exit => return Ok(exit),
                    }
                }
                StmtKind::While { condition, body } => {
                    while boolean(self.expr(condition, frame)?)? {
                        match self.block(body, frame)? {
                            Flow::Next | Flow::Continue => {}
                            Flow::Break => break,
                            returned => return Ok(returned),
                        }
                    }
                }
                StmtKind::Break => return Ok(Flow::Break),
                StmtKind::Continue => return Ok(Flow::Continue),
            }
        }
        Ok(Flow::Next)
    }

    fn expr(&mut self, expr: &Expr, frame: &Frame<'_>) -> Result<Value, Failure> {
        self.nested(|this| this.expr_inner(expr, frame))
    }

    fn expr_inner(&mut self, expr: &Expr, frame: &Frame<'_>) -> Result<Value, Failure> {
        self.tick()?;
        match &expr.kind {
            ExprKind::Const { value } => {
                validate(*value, value.ty())?;
                Ok(*value)
            }
            ExprKind::Local { slot } => {
                frame
                    .locals
                    .get(*slot)
                    .and_then(|slot| *slot)
                    .ok_or(Failure::InvalidCore(
                        "read of unknown or uninitialized local",
                    ))
            }
            ExprKind::Element { array, index } => {
                let index = index_value(self.expr(index, frame)?)?;
                get_element(frame, *array, index, expr.span)
            }
            ExprKind::Unary { operator, input } => {
                unary(*operator, self.expr(input, frame)?, expr.span)
            }
            ExprKind::Binary {
                operator,
                left,
                right,
            } => {
                let a = self.expr(left, frame)?;
                match operator {
                    Binary::And if !boolean(a)? => return Ok(Value::Bool(false)),
                    Binary::Or if boolean(a)? => return Ok(Value::Bool(true)),
                    Binary::And | Binary::Or => {
                        return Ok(Value::Bool(boolean(self.expr(right, frame)?)?));
                    }
                    _ => {}
                }
                let b = self.expr(right, frame)?;
                integer::binary(*operator, a, b, expr.span)
            }
            ExprKind::Cast { target, input } => {
                integer::cast(self.expr(input, frame)?, *target, expr.span)
            }
            ExprKind::Call {
                function,
                arguments,
            } => {
                let args = arguments
                    .iter()
                    .map(|arg| self.expr(arg, frame))
                    .collect::<Result<Vec<_>, _>>()?;
                self.call(*function, &args)
            }
        }
    }
}

fn index_value(value: Value) -> Result<usize, Failure> {
    if let Value::Int(Type::Usize, index) = value {
        usize::try_from(index)
            .map_err(|_| Failure::InvalidCore("model host cannot represent the index"))
    } else {
        Err(Failure::InvalidCore("index must have type usize"))
    }
}

fn get_element(
    frame: &Frame<'_>,
    array: usize,
    index: usize,
    span: Span,
) -> Result<Value, Failure> {
    let array = frame
        .arrays
        .get(array)
        .and_then(Option::as_ref)
        .ok_or(Failure::InvalidCore("unknown or uninitialized array"))?;
    array.get(index).copied().ok_or(Failure::Trap {
        kind: Trap::IndexOutOfBounds,
        span,
    })
}

fn boolean(value: Value) -> Result<bool, Failure> {
    match value {
        Value::Bool(value) => Ok(value),
        _ => Err(Failure::InvalidCore("expected bool")),
    }
}

fn unary(op: Unary, value: Value, span: Span) -> Result<Value, Failure> {
    match op {
        Unary::Not => Ok(Value::Bool(!boolean(value)?)),
        Unary::BitNot => integer::bit_not(value),
        Unary::Neg => integer::negate(value, span),
    }
}

fn validate(value: Value, ty: Type) -> Result<(), Failure> {
    if value.ty() != ty {
        return Err(Failure::InvalidCore("value has incorrect type"));
    }
    if let Value::Int(ty, bits) = value {
        let width = ty
            .width()
            .ok_or(Failure::InvalidCore("non-integer type in integer value"))?;
        if bits & !integer::mask(width) != 0 {
            return Err(Failure::InvalidCore("integer value exceeds its bit width"));
        }
    }
    Ok(())
}
