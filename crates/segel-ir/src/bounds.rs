//! Conservative upper bounds on unsigned bit patterns in verified IR.

use segel_core::{Binary, Type};

use crate::{Instruction as Inst, IrFunction, MemoryBase, ValueType};

pub(crate) fn fixed_addresses(function: &IrFunction) -> Vec<bool> {
    let mut safe = vec![false; function.values.len()];
    let mut upper: Vec<_> = function
        .values
        .iter()
        .map(|ty| match ty {
            ValueType::Scalar(Type::Bool) => 1,
            ValueType::Scalar(ty) => ty
                .width()
                .map_or(u64::MAX, |width| u64::MAX >> (64 - width)),
            _ => u64::MAX,
        })
        .collect();
    // A local fact only reaches later instructions in the same block. Its
    // defining value cannot be modified through a call or by storing to memory.
    let mut locals = vec![None; function.locals.len()];
    for (block, body) in function.blocks.iter().enumerate() {
        for instruction in &body.instructions {
            let bits = |value: crate::Value| upper[value.0 as usize];
            let (dest, bound) = match *instruction {
                Inst::Constant { dest, bits, .. } => (dest, bits),
                Inst::WriteLocal { slot, value } => {
                    locals[slot] = Some((block, bits(value)));
                    continue;
                }
                Inst::ReadLocal { dest, slot } => {
                    let Some((at, bound)) = locals[slot] else {
                        continue;
                    };
                    if at != block {
                        continue;
                    }
                    (dest, bound)
                }
                Inst::Binary {
                    dest,
                    operator: Binary::BitAnd,
                    left,
                    right,
                } => (dest, bits(left).min(bits(right))),
                Inst::Binary {
                    dest,
                    operator: Binary::BitOr | Binary::BitXor,
                    left,
                    right,
                } => (
                    dest,
                    u64::MAX
                        .checked_shr(bits(left).max(bits(right)).leading_zeros())
                        .unwrap_or(0),
                ),
                Inst::Convert {
                    dest,
                    target,
                    input,
                } => {
                    let ValueType::Scalar(source) = function.values[input.0 as usize] else {
                        unreachable!("verified convert");
                    };
                    let width = source.width().unwrap();
                    if target.width().unwrap() > width
                        && source.signed()
                        && bits(input) >= 1 << (width - 1)
                    {
                        continue;
                    }
                    (dest, bits(input))
                }
                Inst::Select { dest, yes, no, .. } => (dest, bits(yes).max(bits(no))),
                Inst::Address {
                    dest,
                    base: MemoryBase::Array(slot),
                    index,
                    access,
                    ..
                } => {
                    let array = function.arrays[slot];
                    let elements = if access == array.element {
                        1
                    } else {
                        access.width().expect("verified word access") / 8
                    };
                    safe[dest.0 as usize] = array
                        .length
                        .checked_sub(elements)
                        .is_some_and(|last| bits(index) <= u64::from(last));
                    continue;
                }
                _ => continue,
            };
            let upper = &mut upper[dest.0 as usize];
            *upper = (*upper).min(bound);
        }
    }
    safe
}
