//! Conservative fixed-array and view bounds in verified IR.

use segel_core::{Binary, Type, Unary};

use crate::{
    Instruction as Inst, IrFunction, MemoryBase, OverflowOp, Terminator, Value, ValueType,
};

pub(crate) fn addresses(function: &IrFunction) -> Option<Vec<bool>> {
    let has_views = function
        .values
        .iter()
        .any(|value| matches!(value, ValueType::View(_)));
    if function.arrays.is_empty() && !has_views {
        return None;
    }
    let mut safe = vec![false; function.values.len()];
    if !function.arrays.is_empty() {
        fixed_addresses(function, &mut safe);
    }
    if has_views {
        view_addresses(function, &mut safe);
    }
    Some(safe)
}

fn fixed_addresses(function: &IrFunction, safe: &mut [bool]) {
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
                    safe[dest.0 as usize] = array
                        .length
                        .checked_sub(access_elements(array.element, access))
                        .is_some_and(|last| bits(index) <= u64::from(last));
                    continue;
                }
                _ => continue,
            };
            let upper = &mut upper[dest.0 as usize];
            *upper = (*upper).min(bound);
        }
    }
}

fn access_elements(element: Type, access: Type) -> u32 {
    if access == element {
        1
    } else {
        access.width().expect("verified word access") / 8
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ViewBound {
    slot: usize,
    view: Value,
    elements: u64,
}

#[derive(Clone, Copy)]
struct LocalIndex {
    block: usize,
    read_at: usize,
    slot: usize,
    offset: u64,
    bound: Option<ViewBound>,
}

/// A single forward pass waits for all forward predecessors and forgets
/// incoming facts at loop headers. Unsigned comparisons against view lengths
/// bound a local until its next write. Offset arithmetic contributes to the
/// proof only after the exact addition's overflow flag has been guarded.
fn view_addresses(function: &IrFunction, safe: &mut [bool]) {
    let mut incoming = vec![None::<Option<ViewBound>>; function.blocks.len()];
    let mut backedge = vec![false; function.blocks.len()];
    for (index, block) in function.blocks.iter().enumerate() {
        for target in block.terminator.successors() {
            let target = target.0 as usize;
            backedge[target] |= target <= index;
        }
    }
    let mut reads = vec![None; function.values.len()];
    let mut lengths = vec![None; function.values.len()];
    let mut comparisons = vec![None; function.values.len()];
    let mut constants = vec![None; function.values.len()];
    let mut checked_additions = vec![None; function.values.len()];
    let mut negated = vec![None; function.values.len()];
    let mut writes = vec![None; function.locals.len()];

    for (block, body) in function.blocks.iter().enumerate() {
        let mut bound = if backedge[block] {
            None
        } else {
            incoming[block].flatten()
        };
        for (index, instruction) in body.instructions.iter().enumerate() {
            match *instruction {
                Inst::ReadLocal { dest, slot } => {
                    reads[dest.0 as usize] = Some(LocalIndex {
                        block,
                        read_at: index,
                        slot,
                        offset: 0,
                        bound: bound.filter(|known| known.slot == slot),
                    });
                }
                Inst::WriteLocal { slot, .. } => {
                    writes[slot] = Some((block, index));
                    if bound.is_some_and(|known| known.slot == slot) {
                        bound = None;
                    }
                }
                Inst::Constant {
                    dest,
                    ty: Type::Usize,
                    bits,
                } => {
                    constants[dest.0 as usize] = Some(bits);
                }
                Inst::Overflow {
                    dest,
                    overflow,
                    operator: OverflowOp::Add,
                    left,
                    right,
                } if function.values[dest.0 as usize] == ValueType::Scalar(Type::Usize) => {
                    if let (Some(mut local), Some(delta)) =
                        (reads[left.0 as usize], constants[right.0 as usize])
                        && let Some(offset) = local.offset.checked_add(delta)
                    {
                        local.offset = offset;
                        checked_additions[overflow.0 as usize] = Some((block, dest, local));
                    }
                }
                Inst::Unary {
                    dest,
                    operator: Unary::Not,
                    input,
                } => {
                    negated[dest.0 as usize] = Some(input);
                }
                Inst::Guard { condition, .. } => {
                    if let Some((at, dest, local)) = negated[condition.0 as usize]
                        .and_then(|flag: Value| checked_additions[flag.0 as usize])
                        && at == block
                    {
                        reads[dest.0 as usize] = Some(local);
                    }
                }
                Inst::ViewLength { dest, view } => lengths[dest.0 as usize] = Some(view),
                Inst::Binary {
                    dest,
                    operator: op @ (Binary::Lt | Binary::Le | Binary::Ge | Binary::Gt),
                    left,
                    right,
                } => {
                    comparisons[dest.0 as usize] = Some((op, left, right));
                }
                Inst::Address {
                    dest,
                    base: MemoryBase::View(view),
                    index,
                    access,
                    ..
                } => {
                    let ValueType::View(ty) = function.values[view.0 as usize] else {
                        unreachable!("verified view");
                    };
                    safe[dest.0 as usize] = reads[index.0 as usize].is_some_and(|local| {
                        local.bound.is_some_and(|known| {
                            known.view == view
                                && known
                                    .elements
                                    .checked_sub(local.offset)
                                    .is_some_and(|left| {
                                        left >= u64::from(access_elements(ty.element, access))
                                    })
                        })
                    });
                }
                _ => {}
            }
        }
        let mut forward = |target: crate::Block, outgoing| {
            let target = target.0 as usize;
            if target > block {
                incoming[target] = Some(match incoming[target] {
                    Some(previous) if previous != outgoing => None,
                    _ => outgoing,
                });
            }
        };
        match body.terminator {
            Terminator::Jump { target } => forward(target, bound),
            Terminator::Branch { condition, yes, no } => {
                let fact = comparisons[condition.0 as usize].and_then(|(op, index, len)| {
                    let local = reads[index.0 as usize]?;
                    if local.block != block
                        || writes[local.slot]
                            .is_some_and(|(at, write)| at == block && write > local.read_at)
                    {
                        return None;
                    }
                    let view = lengths[len.0 as usize]?;
                    let strict = matches!(op, Binary::Lt | Binary::Ge);
                    let elements = local.offset.checked_add(u64::from(strict))?;
                    Some((
                        matches!(op, Binary::Lt | Binary::Le),
                        ViewBound {
                            slot: local.slot,
                            view,
                            elements,
                        },
                    ))
                });
                forward(
                    yes,
                    fact.filter(|&(yes, _)| yes)
                        .map(|(_, proof)| proof)
                        .or(bound),
                );
                forward(
                    no,
                    fact.filter(|&(yes, _)| !yes)
                        .map(|(_, proof)| proof)
                        .or(bound),
                );
            }
            Terminator::Return { .. } => {}
        }
    }
}
