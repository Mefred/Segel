//! Reference arithmetic uses the declared precision, including intermediate results.
use super::Failure;
use segel_core::{Binary, Unary, Value};
macro_rules! result_of {
    (F32,$x:expr) => {
        single($x)
    };
    (F64,$x:expr) => {
        double($x)
    };
}

pub(super) fn unary(op: Unary, value: Value) -> Result<Value, Failure> {
    macro_rules! apply {
        ($t:ident,$v:ident,$bits:expr) => {{
            let x = $t::from_bits($bits);
            let result = match op {
                Unary::Neg => -x,
                Unary::Abs => x.abs(),
                Unary::Sqrt => return Ok(result_of!($v, x.sqrt())),
                _ => return Err(Failure::InvalidCore("invalid float unary operation")),
            };
            Ok(Value::$v(result.to_bits()))
        }};
    }
    match value {
        Value::F32(x) => apply!(f32, F32, x),
        Value::F64(x) => apply!(f64, F64, x),
        _ => Err(Failure::InvalidCore("expected float")),
    }
}

pub(super) fn binary(op: Binary, a: &Value, b: &Value) -> Result<Value, Failure> {
    use Binary::*;
    macro_rules! apply {
        ($t:ident,$v:ident,$a:expr,$b:expr) => {{
            let (x, y) = ($t::from_bits(*$a), $t::from_bits(*$b));
            Ok(match op {
                Eq => Value::Bool(x == y),
                Ne => Value::Bool(x != y),
                Lt => Value::Bool(x < y),
                Le => Value::Bool(x <= y),
                Gt => Value::Bool(x > y),
                Ge => Value::Bool(x >= y),
                Add => result_of!($v, x + y),
                Sub => result_of!($v, x - y),
                Mul => result_of!($v, x * y),
                Div => result_of!($v, x / y),
                _ => return Err(Failure::InvalidCore("invalid float binary operation")),
            })
        }};
    }
    match (a, b) {
        (Value::F32(a), Value::F32(b)) => apply!(f32, F32, a, b),
        (Value::F64(a), Value::F64(b)) => apply!(f64, F64, a, b),
        _ => Err(Failure::InvalidCore("float operand type mismatch")),
    }
}

pub(super) fn single(x: f32) -> Value {
    Value::F32(if x.is_nan() { 0x7fc00000 } else { x.to_bits() })
}
pub(super) fn double(x: f64) -> Value {
    Value::F64(if x.is_nan() {
        0x7ff8000000000000
    } else {
        x.to_bits()
    })
}
