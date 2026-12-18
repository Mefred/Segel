use segel_core::{Binary, CastMode, Span, Trap, Type, Value};

use crate::Failure;

pub(crate) const fn mask(width: u32) -> u64 {
    u64::MAX >> (64 - width)
}

struct Integer {
    ty: Type,
    bits: u64,
    width: u32,
}

impl Integer {
    fn read(value: &Value) -> Result<Self, Failure> {
        let Value::Int(ty, bits) = value else {
            return Err(Failure::InvalidCore("expected integer"));
        };
        let width = ty
            .width()
            .ok_or(Failure::InvalidCore("expected concrete integer type"))?;
        Ok(Self {
            ty: *ty,
            bits: *bits,
            width,
        })
    }

    fn number(&self) -> i128 {
        let n = i128::from(self.bits);
        if self.ty.signed() && self.bits & (1 << (self.width - 1)) != 0 {
            n - (1_i128 << self.width)
        } else {
            n
        }
    }

    fn with_bits(&self, bits: u64) -> Value {
        Value::Int(self.ty, bits & mask(self.width))
    }
}

fn checked(number: i128, ty: Type, kind: Trap, span: Span) -> Result<Value, Failure> {
    let width = ty
        .width()
        .ok_or(Failure::InvalidCore("expected concrete integer type"))?;
    let fits = if ty.signed() {
        let limit = 1_i128 << (width - 1);
        (-limit..limit).contains(&number)
    } else {
        (0..(1_i128 << width)).contains(&number)
    };
    if !fits {
        return Err(Failure::Trap { kind, span });
    }
    Ok(Value::Int(ty, number as u64 & mask(width)))
}

pub(crate) fn bit_not(value: Value) -> Result<Value, Failure> {
    let x = Integer::read(&value)?;
    Ok(x.with_bits(!x.bits))
}

pub(crate) fn pop_count(value: Value) -> Result<Value, Failure> {
    let x = Integer::read(&value)?;
    Ok(x.with_bits(u64::from(x.bits.count_ones())))
}

pub(crate) fn negate(value: Value, span: Span) -> Result<Value, Failure> {
    let x = Integer::read(&value)?;
    checked(-x.number(), x.ty, Trap::ArithmeticOverflow, span)
}

pub(crate) fn abs(value: Value, span: Span) -> Result<Value, Failure> {
    let x = Integer::read(&value)?;
    if !x.ty.signed() {
        return Err(Failure::InvalidCore("abs requires a signed integer"));
    }
    checked(x.number().abs(), x.ty, Trap::ArithmeticOverflow, span)
}

pub(crate) fn cast(value: Value, ty: Type, mode: CastMode, span: Span) -> Result<Value, Failure> {
    if ty.is_float() || value.ty().is_float() {
        use crate::float::{double, single};
        if mode == CastMode::BitPreserve && ty.numeric_width() == value.ty().numeric_width() {
            let bits = match value {
                Value::F32(x) => x as u64,
                Value::F64(x) | Value::Int(_, x) => x,
                _ => return Err(Failure::InvalidCore("invalid bit cast")),
            };
            return Ok(match ty {
                Type::F32 => Value::F32(bits as u32),
                Type::F64 => Value::F64(bits),
                _ => Value::Int(ty, bits),
            });
        }
        if mode != CastMode::Checked {
            return Err(Failure::InvalidCore("invalid float cast"));
        }
        if value.ty() == ty {
            return Ok(value);
        }
        let x = match value {
            Value::F32(x) => f64::from(f32::from_bits(x)),
            Value::F64(x) => f64::from_bits(x),
            _ => {
                let n = Integer::read(&value)?.number();
                return Ok(if ty == Type::F32 {
                    single(n as f32)
                } else {
                    double(n as f64)
                });
            }
        };
        return match ty {
            Type::F32 => Ok(single(x as f32)),
            Type::F64 => Ok(double(x)),
            _ if !x.is_finite() => Err(Failure::Trap {
                kind: Trap::ConversionOutOfRange,
                span,
            }),
            _ => checked(x.trunc() as i128, ty, Trap::ConversionOutOfRange, span),
        };
    }
    let input = Integer::read(&value)?;
    let width = ty
        .width()
        .ok_or(Failure::InvalidCore("expected concrete integer type"))?;
    match mode {
        CastMode::Checked => checked(input.number(), ty, Trap::ConversionOutOfRange, span),
        CastMode::Truncate if width < input.width => Ok(Value::Int(ty, input.bits & mask(width))),
        CastMode::BitPreserve if width == input.width => Ok(Value::Int(ty, input.bits)),
        _ => Err(Failure::InvalidCore(
            "integer cast widths disagree with the cast mode",
        )),
    }
}

pub(crate) fn binary(op: Binary, a: &Value, b: &Value, span: Span) -> Result<Value, Failure> {
    if a.ty().is_float() {
        return crate::float::binary(op, a, b);
    }
    if let (Value::Enum { ty: ta, .. }, Value::Enum { ty: tb, .. }) = (a, b)
        && ta == tb
    {
        return match op {
            Binary::Eq => Ok(Value::Bool(a == b)),
            Binary::Ne => Ok(Value::Bool(a != b)),
            _ => Err(Failure::InvalidCore("invalid enum operator")),
        };
    }
    if let (Value::Bool(a), Value::Bool(b)) = (a, b) {
        return match op {
            Binary::Eq => Ok(Value::Bool(a == b)),
            Binary::Ne => Ok(Value::Bool(a != b)),
            _ => Err(Failure::InvalidCore("invalid boolean operator")),
        };
    }
    let a = Integer::read(a)?;
    let b = Integer::read(b)?;
    if matches!(
        op,
        Binary::Shl | Binary::Shr | Binary::RotateLeft | Binary::RotateRight
    ) {
        if b.ty != Type::Usize {
            return Err(Failure::InvalidCore("expected usize shift count"));
        }
        if matches!(op, Binary::RotateLeft | Binary::RotateRight) {
            let count = (b.bits % u64::from(a.width)) as u32;
            let left = if op == Binary::RotateLeft {
                count
            } else {
                (a.width - count) % a.width
            };
            let right = (a.width - left) % a.width;
            return Ok(a.with_bits((a.bits << left) | (a.bits >> right)));
        }
        if b.bits >= u64::from(a.width) {
            return Err(Failure::Trap {
                kind: Trap::ShiftOutOfRange,
                span,
            });
        }
        let count = b.bits as u32;
        return Ok(match op {
            Binary::Shl => a.with_bits(a.bits << count),
            _ if a.ty.signed() => a.with_bits((a.number() >> count) as u64),
            _ => a.with_bits(a.bits >> count),
        });
    }
    if a.ty != b.ty {
        return Err(Failure::InvalidCore("mixed integer types"));
    }
    let n = a.number();
    let m = b.number();
    let value = match op {
        Binary::Eq => Value::Bool(n == m),
        Binary::Ne => Value::Bool(n != m),
        Binary::Lt => Value::Bool(n < m),
        Binary::Le => Value::Bool(n <= m),
        Binary::Gt => Value::Bool(n > m),
        Binary::Ge => Value::Bool(n >= m),
        Binary::BitAnd => a.with_bits(a.bits & b.bits),
        Binary::BitOr => a.with_bits(a.bits | b.bits),
        Binary::BitXor => a.with_bits(a.bits ^ b.bits),
        Binary::WrappingAdd => a.with_bits(a.bits.wrapping_add(b.bits)),
        Binary::WrappingSub => a.with_bits(a.bits.wrapping_sub(b.bits)),
        Binary::WrappingMul => a.with_bits(a.bits.wrapping_mul(b.bits)),
        Binary::Min => a.with_bits(n.min(m) as u64),
        Binary::Max => a.with_bits(n.max(m) as u64),
        Binary::SaturatingAdd | Binary::SaturatingSub => {
            let (low, high) = if a.ty.signed() {
                let limit = 1_i128 << (a.width - 1);
                (-limit, limit - 1)
            } else {
                (0, (1_i128 << a.width) - 1)
            };
            let number = if op == Binary::SaturatingAdd {
                n + m
            } else {
                n - m
            };
            a.with_bits(number.clamp(low, high) as u64)
        }
        Binary::Add => return checked(n + m, a.ty, Trap::ArithmeticOverflow, span),
        Binary::Sub => return checked(n - m, a.ty, Trap::ArithmeticOverflow, span),
        // The unsigned product can exceed i128 even though both operands fit.
        Binary::Mul if !a.ty.signed() => {
            let product = u128::from(a.bits) * u128::from(b.bits);
            if product > u128::from(mask(a.width)) {
                return Err(Failure::Trap {
                    kind: Trap::ArithmeticOverflow,
                    span,
                });
            }
            a.with_bits(product as u64)
        }
        Binary::Mul => return checked(n * m, a.ty, Trap::ArithmeticOverflow, span),
        Binary::Div | Binary::Rem => {
            if m == 0 {
                return Err(Failure::Trap {
                    kind: Trap::DivisionByZero,
                    span,
                });
            }
            if a.ty.signed() && n == -(1_i128 << (a.width - 1)) && m == -1 {
                return Err(Failure::Trap {
                    kind: Trap::ArithmeticOverflow,
                    span,
                });
            }
            a.with_bits(if op == Binary::Div { n / m } else { n % m } as u64)
        }
        _ => return Err(Failure::InvalidCore("invalid integer operator")),
    };
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exhausts_signed_and_unsigned_checked_byte_operations() {
        for a in 0..=u8::MAX {
            for b in 0..=u8::MAX {
                for ty in [Type::I8, Type::U8] {
                    let span = Span::default();
                    let args = (Value::Int(ty, a.into()), Value::Int(ty, b.into()));
                    let signed = (a as i8, b as i8);
                    let signed_results = [
                        signed.0.checked_add(signed.1),
                        signed.0.checked_sub(signed.1),
                        signed.0.checked_mul(signed.1),
                        signed.0.checked_div(signed.1),
                        signed.0.checked_rem(signed.1),
                    ];
                    let unsigned_results = [
                        a.checked_add(b),
                        a.checked_sub(b),
                        a.checked_mul(b),
                        a.checked_div(b),
                        a.checked_rem(b),
                    ];
                    let operations = [
                        Binary::Add,
                        Binary::Sub,
                        Binary::Mul,
                        Binary::Div,
                        Binary::Rem,
                    ];
                    for ((op, signed), unsigned) in operations
                        .into_iter()
                        .zip(signed_results)
                        .zip(unsigned_results)
                    {
                        let expected = if ty.signed() {
                            signed.map(|x| x as u8)
                        } else {
                            unsigned
                        };
                        let got = binary(op, &args.0, &args.1, span);
                        let fallback = if matches!(op, Binary::Div | Binary::Rem) && b == 0 {
                            Trap::DivisionByZero
                        } else {
                            Trap::ArithmeticOverflow
                        };
                        assert_eq!(
                            got,
                            expected
                                .map(|bits| Value::Int(ty, bits.into()))
                                .ok_or(Failure::Trap {
                                    kind: fallback,
                                    span
                                })
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn handles_full_width_unsigned_products() {
        let span = Span::default();
        let high = Value::Int(Type::U64, u64::MAX);
        assert_eq!(
            binary(Binary::Mul, &high, &high, span),
            Err(Failure::Trap {
                kind: Trap::ArithmeticOverflow,
                span
            })
        );
        assert_eq!(
            binary(Binary::WrappingMul, &high, &high, span),
            Ok(Value::Int(Type::U64, 1))
        );
        assert_eq!(
            cast(high, Type::I64, CastMode::Checked, span),
            Err(Failure::Trap {
                kind: Trap::ConversionOutOfRange,
                span
            })
        );
    }
}
