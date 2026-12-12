use crate::OverflowOp;
use segel_core::{Binary, Trap, Type, Unary};

pub fn mask(ty: Type) -> u64 {
    u64::MAX >> (64 - ty.width().unwrap())
}

pub fn number(ty: Type, bits: u64) -> i128 {
    if ty.signed() {
        let shift = 64 - ty.width().unwrap();
        i128::from(((bits << shift) as i64) >> shift)
    } else {
        i128::from(bits)
    }
}

#[derive(Clone, Copy)]
pub enum ArithmeticCondition<T> {
    Nonzero(T),
    EitherDifferent((T, u64), (T, u64)),
    Below(T, u64),
}

impl<T: Copy> ArithmeticCondition<T> {
    pub fn passes(self, get: impl Fn(T) -> u64) -> bool {
        match self {
            Self::Nonzero(value) => get(value) != 0,
            Self::EitherDifferent((left, min), (right, neg_one)) => {
                get(left) != min || get(right) != neg_one
            }
            Self::Below(value, limit) => get(value) < limit,
        }
    }
}

/// Checks are in source trap order and precede the native operation.
pub fn arithmetic_checks<T: Copy>(
    operator: Binary,
    ty: Type,
    left: T,
    right: T,
) -> impl Iterator<Item = (ArithmeticCondition<T>, Trap)> {
    use ArithmeticCondition::*;
    match operator {
        Binary::Div | Binary::Rem => [
            Some((Nonzero(right), Trap::DivisionByZero)),
            ty.signed().then(|| {
                let min = 1 << (ty.width().unwrap() - 1);
                (
                    EitherDifferent((left, min), (right, mask(ty))),
                    Trap::ArithmeticOverflow,
                )
            }),
        ],
        Binary::Shl | Binary::Shr => [
            Some((
                Below(right, u64::from(ty.width().unwrap())),
                Trap::ShiftOutOfRange,
            )),
            None,
        ],
        _ => unreachable!("verified checked operation"),
    }
    .into_iter()
    .flatten()
}

pub fn overflowing(operator: OverflowOp, ty: Type, a: u64, b: u64) -> (u64, bool) {
    let result = match operator {
        OverflowOp::Add => a.wrapping_add(b),
        OverflowOp::Sub => a.wrapping_sub(b),
        OverflowOp::Mul => a.wrapping_mul(b),
    } & mask(ty);
    let (a, b) = (number(ty, a), number(ty, b));
    let exact = match operator {
        OverflowOp::Add => Some(a + b),
        OverflowOp::Sub => Some(a - b),
        OverflowOp::Mul => a.checked_mul(b),
    };
    (result, exact != Some(number(ty, result)))
}

pub fn binary(operator: Binary, ty: Type, a: u64, b: u64) -> Result<u64, Trap> {
    use Binary::*;
    if matches!(operator, Div | Rem | Shl | Shr) {
        for (condition, trap) in arithmetic_checks(operator, ty, a, b) {
            if !condition.passes(std::convert::identity) {
                return Err(trap);
            }
        }
    }
    let (x, y) = (number(ty, a), number(ty, b));
    let value = match operator {
        Eq => return Ok(u64::from(a == b)),
        Ne => return Ok(u64::from(a != b)),
        Lt => return Ok(u64::from(x < y)),
        Le => return Ok(u64::from(x <= y)),
        Gt => return Ok(u64::from(x > y)),
        Ge => return Ok(u64::from(x >= y)),
        And => return Ok(a & b),
        Or => return Ok(a | b),
        BitAnd => a & b,
        BitOr => a | b,
        BitXor => a ^ b,
        WrappingAdd => a.wrapping_add(b),
        WrappingSub => a.wrapping_sub(b),
        WrappingMul => a.wrapping_mul(b),
        Div => (x / y) as u64,
        Rem => (x % y) as u64,
        Shl => a << b,
        Shr => (x >> b) as u64,
        RotateLeft | RotateRight => {
            let width = u64::from(ty.width().unwrap());
            let count = b % width;
            if count == 0 {
                a
            } else if operator == RotateLeft {
                (a << count) | (a >> (width - count))
            } else {
                (a >> count) | (a << (width - count))
            }
        }
        Add | Sub | Mul | SaturatingAdd | SaturatingSub | Min | Max => unreachable!("verified IR"),
    };
    Ok(value & mask(ty))
}

pub fn unary(operator: Unary, ty: Type, bits: u64) -> u64 {
    match operator {
        Unary::Not => u64::from(bits == 0),
        Unary::BitNot => !bits & mask(ty),
        Unary::PopCount => u64::from(bits.count_ones()),
        Unary::Neg | Unary::Abs => unreachable!("verified IR"),
    }
}

pub fn convert(source: Type, target: Type, bits: u64) -> u64 {
    (number(source, bits) as u64) & mask(target)
}
