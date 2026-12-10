use crate::OverflowOp;
use segel_core::{Binary, Type, Unary};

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

fn limits(ty: Type) -> (i128, i128) {
    if ty.signed() {
        let high = i128::from(mask(ty) >> 1);
        (-high - 1, high)
    } else {
        (0, i128::from(mask(ty)))
    }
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

pub fn binary(operator: Binary, ty: Type, a: u64, b: u64) -> Option<u64> {
    use Binary::*;
    let (x, y) = (number(ty, a), number(ty, b));
    let value = match operator {
        Eq => return Some(u64::from(a == b)),
        Ne => return Some(u64::from(a != b)),
        Lt => return Some(u64::from(x < y)),
        Le => return Some(u64::from(x <= y)),
        Gt => return Some(u64::from(x > y)),
        Ge => return Some(u64::from(x >= y)),
        And => return Some(a & b),
        Or => return Some(a | b),
        BitAnd => a & b,
        BitOr => a | b,
        BitXor => a ^ b,
        WrappingAdd => a.wrapping_add(b),
        WrappingSub => a.wrapping_sub(b),
        WrappingMul => a.wrapping_mul(b),
        Div | Rem => {
            if y == 0 || (ty.signed() && x == limits(ty).0 && y == -1) {
                return None;
            }
            if operator == Div {
                (x / y) as u64
            } else {
                (x % y) as u64
            }
        }
        Shl | Shr => {
            if b >= u64::from(ty.width().unwrap()) {
                return None;
            }
            if operator == Shl {
                a << b
            } else {
                (x >> b) as u64
            }
        }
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
        Add | Sub | Mul | SaturatingAdd | SaturatingSub => unreachable!("verified IR"),
    };
    Some(value & mask(ty))
}

pub fn unary(operator: Unary, ty: Type, bits: u64) -> u64 {
    match operator {
        Unary::Not => u64::from(bits == 0),
        Unary::BitNot => !bits & mask(ty),
        Unary::PopCount => u64::from(bits.count_ones()),
        Unary::Neg => unreachable!("verified IR"),
    }
}

pub fn convert(source: Type, target: Type, bits: u64) -> u64 {
    (number(source, bits) as u64) & mask(target)
}
