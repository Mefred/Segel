//! Cheap folding over SSA definitions, preserving guard order and effects.

use serde::Serialize;

use crate::{Instruction as Inst, Module, Value, ValueType, scalar};

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct Report {
    pub constants_folded: usize,
    pub guards_removed: usize,
}

/// Optimize already verified functions in reverse postorder. No control-flow
/// analysis or speculative execution is needed for immutable SSA constants.
pub fn functions(module: &mut Module, mut select: impl FnMut(&str) -> bool) -> Vec<Report> {
    module
        .functions
        .iter_mut()
        .map(|function| {
            let mut report = Report::default();
            if !select(&function.name) {
                return report;
            }
            let mut known = vec![None; function.values.len()];
            let ty = |value: Value| match function.values[value.0 as usize] {
                ValueType::Scalar(ty) | ValueType::Address(ty) => ty,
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
                        } => {
                            get(input).map(|bits| (dest, scalar::unary(operator, ty(input), bits)))
                        }
                        Inst::Binary {
                            dest,
                            operator,
                            left,
                            right,
                        } => get(left)
                            .zip(get(right))
                            .and_then(|(a, b)| scalar::binary(operator, ty(left), a, b))
                            .map(|bits| (dest, bits)),
                        Inst::Convert {
                            dest,
                            target,
                            input,
                        } => {
                            get(input).map(|bits| (dest, scalar::convert(ty(input), target, bits)))
                        }
                        Inst::Select {
                            dest,
                            condition,
                            yes,
                            no,
                        } => get(condition).and_then(|bit| {
                            get(if bit != 0 { yes } else { no }).map(|bits| (dest, bits))
                        }),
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
            report
        })
        .collect()
}
