//! Verify the lifetime of each owned buffer and its derived views and addresses.

use std::collections::{BTreeSet, VecDeque};

use crate::{
    Instruction as Inst, IrFunction, MemoryBase, StructBase, Terminator, Value, VerifyError,
};

#[derive(Clone, Default)]
struct Live {
    may: BTreeSet<u32>,
    must: BTreeSet<u32>,
}

impl Live {
    fn merge(&mut self, edge: &Self) -> bool {
        let before = (self.may.len(), self.must.len());
        self.may.extend(edge.may.iter().copied());
        self.must.retain(|owner| edge.must.contains(owner));
        before != (self.may.len(), self.must.len())
    }
}

pub(crate) fn verify(function: &IrFunction) -> Result<(), VerifyError> {
    // Operands have already passed the dominance check. Their defining
    // instructions precede them in the verified reverse postorder.
    let mut origins = vec![None; function.values.len()];
    for body in &function.blocks {
        for inst in &body.instructions {
            match *inst {
                Inst::Allocate { dest, .. } => origins[dest.0 as usize] = Some(dest.0),
                Inst::Address {
                    dest,
                    base: MemoryBase::View(view),
                    ..
                }
                | Inst::Borrow {
                    dest,
                    base: MemoryBase::View(view),
                    ..
                } => {
                    origins[dest.0 as usize] = origins[view.0 as usize];
                }
                _ => {}
            }
        }
    }
    let mut entries = vec![None; function.blocks.len()];
    entries[0] = Some(Live::default());
    let mut queued = vec![false; function.blocks.len()];
    let mut pending = VecDeque::from([0]);
    while let Some(block) = pending.pop_front() {
        queued[block] = false;
        let mut live = entries[block].as_ref().unwrap().clone();
        let body = &function.blocks[block];
        let error = |index, message: &str| VerifyError {
            function: Some(function.name.clone()),
            block: Some(block),
            instruction: Some(index),
            message: message.into(),
        };
        for (index, inst) in body.instructions.iter().enumerate() {
            let check = |value: Value| {
                if origins[value.0 as usize].is_some_and(|owner| !live.must.contains(&owner)) {
                    Err(error(
                        index,
                        "allocation is not live on every incoming path",
                    ))
                } else {
                    Ok(())
                }
            };
            match *inst {
                Inst::Allocate { dest, .. } => {
                    if !live.may.insert(dest.0) {
                        return Err(error(index, "reallocation with a live owner"));
                    }
                    live.must.insert(dest.0);
                }
                Inst::Release { owner } => {
                    live.may.remove(&owner.0);
                    live.must.remove(&owner.0);
                }
                Inst::Address {
                    base: MemoryBase::View(value),
                    ..
                }
                | Inst::Borrow {
                    base: MemoryBase::View(value),
                    ..
                }
                | Inst::ViewLength { view: value, .. }
                | Inst::StreamIo { buffer: value, .. }
                | Inst::Application {
                    buffer: Some(value),
                    ..
                }
                | Inst::Load { address: value, .. }
                | Inst::Store { address: value, .. }
                | Inst::ReadField {
                    base: StructBase::Address(value),
                    ..
                }
                | Inst::WriteField {
                    base: StructBase::Address(value),
                    ..
                } => check(value)?,
                Inst::Call { ref arguments, .. } | Inst::CallInto { ref arguments, .. } => {
                    for &value in arguments {
                        check(value)?;
                    }
                }
                _ => {}
            }
        }
        if matches!(body.terminator, Terminator::Return { .. }) && !live.may.is_empty() {
            return Err(error(
                body.instructions.len(),
                "return leaves a live allocation",
            ));
        }
        for successor in body.terminator.successors() {
            let successor = successor.0 as usize;
            let mut failed = None;
            if let Some(Inst::Allocate {
                dest,
                success: Some(_),
                ..
            }) = body.instructions.last()
                && let Terminator::Branch { no, .. } = body.terminator
                && no.0 as usize == successor
            {
                let mut edge = live.clone();
                edge.may.remove(&dest.0);
                edge.must.remove(&dest.0);
                failed = Some(edge);
            }
            let edge = failed.as_ref().unwrap_or(&live);
            let changed = match &mut entries[successor] {
                Some(entry) => entry.merge(edge),
                slot @ None => {
                    *slot = Some(edge.clone());
                    true
                }
            };
            if changed && !std::mem::replace(&mut queued[successor], true) {
                pending.push_back(successor);
            }
        }
    }
    Ok(())
}
