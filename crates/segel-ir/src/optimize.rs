//! Cheap folding over SSA definitions, preserving guard order and effects.

use serde::Serialize;

use crate::{Instruction as Inst, IrFunction, Module, Value, ValueType, scalar};

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct Report {
    pub constants_folded: usize,
    pub guards_removed: usize,
    pub bounds_checks_removed: usize,
    pub empty_drops_removed: usize,
}

/// Optimize already verified functions in reverse postorder. No control-flow
/// analysis or speculative execution is needed for immutable SSA constants.
pub fn functions(module: &mut Module, mut select: impl FnMut(&str) -> bool) -> Vec<Report> {
    module
        .functions
        .iter_mut()
        .map(|function| {
            if select(&function.name) {
                optimize_function(function)
            } else {
                Report::default()
            }
        })
        .collect()
}

pub fn optimize_function(function: &mut IrFunction) -> Report {
    let mut report = Report::default();
    let mut known = vec![None; function.values.len()];
    let ty = |value: Value| match function.values[value.0 as usize] {
        ValueType::Scalar(ty) => ty,
        ValueType::Address(view) | ValueType::View(view) => view.element,
        ValueType::Capability(_) => unreachable!("capabilities are not arithmetic operands"),
    };
    for block in &mut function.blocks {
        let mut instructions = Vec::with_capacity(block.instructions.len());
        for inst in std::mem::take(&mut block.instructions) {
            let get = |value: Value| known[value.0 as usize];
            let folded = match inst {
                Inst::Constant { dest, bits, .. } => {
                    known[dest.0 as usize] = Some(bits);
                    instructions.push(inst);
                    continue;
                }
                Inst::Unary {
                    dest,
                    operator,
                    input,
                } => get(input).map(|bits| (dest, scalar::unary(operator, ty(input), bits))),
                Inst::Binary {
                    dest,
                    operator,
                    left,
                    right,
                }
                | Inst::CheckedBinary {
                    dest,
                    operator,
                    left,
                    right,
                    ..
                } => get(left)
                    .zip(get(right))
                    .and_then(|(a, b)| scalar::binary(operator, ty(left), a, b).ok())
                    .map(|bits| (dest, bits)),
                Inst::FloatCast {
                    dest,
                    target,
                    input,
                    bitcast,
                    ..
                } => get(input)
                    .and_then(|bits| scalar::float_cast(ty(input), target, bits, bitcast).ok())
                    .map(|bits| (dest, bits)),
                Inst::Convert {
                    dest,
                    target,
                    input,
                } => get(input).map(|bits| (dest, scalar::convert(ty(input), target, bits))),
                Inst::Select {
                    dest,
                    condition,
                    yes,
                    no,
                } => get(condition)
                    .and_then(|bit| get(if bit != 0 { yes } else { no }).map(|bits| (dest, bits))),
                Inst::Overflow {
                    dest,
                    overflow,
                    operator,
                    left,
                    right,
                } => {
                    if let Some((a, b)) = get(left).zip(get(right)) {
                        let (bits, flag) = scalar::overflowing(operator, ty(left), a, b);
                        let flag = u64::from(flag);
                        known[overflow.0 as usize] = Some(flag);
                        instructions.push(Inst::Constant {
                            dest: overflow,
                            ty: ty(overflow),
                            bits: flag,
                        });
                        Some((dest, bits))
                    } else {
                        None
                    }
                }
                Inst::Guard { condition, .. } if get(condition) == Some(1) => {
                    report.guards_removed += 1;
                    continue;
                }
                _ => None,
            };
            if let Some((dest, bits)) = folded {
                report.constants_folded += 1;
                known[dest.0 as usize] = Some(bits);
                instructions.push(Inst::Constant {
                    dest,
                    ty: ty(dest),
                    bits,
                });
            } else {
                instructions.push(inst);
            }
        }
        block.instructions = instructions;
    }
    if let Some(safe) = crate::bounds::addresses(function) {
        for inst in function
            .blocks
            .iter_mut()
            .flat_map(|block| &mut block.instructions)
        {
            if let Inst::Address {
                dest,
                bounds_proven,
                ..
            } = inst
                && !*bounds_proven
                && safe[dest.0 as usize]
            {
                *bounds_proven = true;
                report.bounds_checks_removed += 1;
            }
        }
    }
    report.empty_drops_removed = remove_empty_drops(function);
    report
}

/// A verified owner slot can only become live through WriteLocal. A move or
/// drop empties it. Track up to a word of owners per block and conservatively
/// keep cleanup of any additional slots. Non-owning functions do no work.
fn remove_empty_drops(function: &mut IrFunction) -> usize {
    let Some(Inst::InitBoxSlot { .. }) =
        function.blocks.first().and_then(|b| b.instructions.first())
    else {
        return 0;
    };
    let mut bits = vec![0u64; function.locals.len()];
    for (index, inst) in function.blocks[0].instructions.iter().take(64).enumerate() {
        let Inst::InitBoxSlot { slot } = *inst else {
            break;
        };
        bits[slot] = 1u64 << index;
    }

    // Summarize a block once. Its last write or consumption of each owner
    // determines that owner's outgoing state independently of the predecessors.
    #[derive(Clone, Copy, Default)]
    struct State {
        incoming: u64,
        written: u64,
        changed: u64,
        queued: bool,
    }
    let mut states = vec![State::default(); function.blocks.len()];
    let mut pending = std::collections::VecDeque::new();
    for (index, block) in function.blocks.iter().enumerate() {
        let state = &mut states[index];
        for inst in &block.instructions {
            match *inst {
                Inst::WriteLocal { slot, .. } => {
                    state.changed |= bits[slot];
                    state.written |= bits[slot];
                }
                Inst::MoveLocal { slot, .. } | Inst::DropBoxSlot { slot } => {
                    state.changed |= bits[slot];
                    state.written &= !bits[slot];
                }
                _ => {}
            }
        }
        if state.written != 0 {
            state.queued = true;
            pending.push_back(index);
        }
    }
    // A single possibly live predecessor, including a back edge, requires
    // preserving cleanup. Finish the fixed point before rewriting anything.
    while let Some(index) = pending.pop_front() {
        states[index].queued = false;
        let state = states[index];
        let outgoing = (state.incoming & !state.changed) | state.written;
        for next in function.blocks[index].terminator.successors() {
            let target = &mut states[next.0 as usize];
            if outgoing & !target.incoming != 0 {
                target.incoming |= outgoing;
                if !target.queued {
                    target.queued = true;
                    pending.push_back(next.0 as usize);
                }
            }
        }
    }
    let mut removed = 0;
    for (block, state) in function.blocks.iter_mut().zip(states) {
        let mut live = state.incoming;
        block.instructions.retain(|inst| {
            match *inst {
                Inst::WriteLocal { slot, .. } => live |= bits[slot],
                Inst::DropBoxSlot { slot } if bits[slot] != 0 && live & bits[slot] == 0 => {
                    removed += 1;
                    return false;
                }
                Inst::MoveLocal { slot, .. } | Inst::DropBoxSlot { slot } => live &= !bits[slot],
                _ => {}
            }
            true
        });
    }
    removed
}
