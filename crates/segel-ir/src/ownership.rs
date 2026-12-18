//! Verify the lifetime of each owned buffer and its derived views and addresses.

use std::collections::{BTreeSet, VecDeque};

use crate::{
    Instruction as Inst, IrFunction, MemoryBase, Module, StructBase, Terminator, Value, ValueType,
    VerifyError,
};

#[derive(Clone, Default)]
struct Live {
    may: BTreeSet<u32>,
    must: BTreeSet<u32>,
}

impl Live {
    fn make_live(&mut self, id: u32) -> bool {
        self.must.insert(id);
        self.may.insert(id)
    }

    fn retire(&mut self, id: u32) -> bool {
        self.may.remove(&id);
        self.must.remove(&id)
    }

    fn merge(&mut self, edge: &Self) -> bool {
        let before = (self.may.len(), self.must.len());
        self.may.extend(edge.may.iter().copied());
        self.must.retain(|owner| edge.must.contains(owner));
        before != (self.may.len(), self.must.len())
    }
}

#[derive(Clone, Default)]
struct Boxes {
    slots: Live,
    values: Live,
    loans: Live,
}

pub(crate) fn verify_boxes(module: &Module, function: &IrFunction) -> Result<(), VerifyError> {
    let boxed_slot = |slot: usize| module.needs_drop(function.locals[slot]);
    let boxed_value = |value: Value| {
        matches!(
            function.values[value.0 as usize],
            ValueType::Scalar(ty) if module.needs_drop(ty)
        )
    };
    let mut loan_sources = vec![None; function.values.len()];
    for instruction in function.blocks.iter().flat_map(|block| &block.instructions) {
        if let Inst::BorrowBox {
            ref path,
            dest,
            slot,
            mutable,
        } = *instruction
        {
            loan_sources[dest.0 as usize] = Some((slot, path, mutable));
        }
    }
    let mut entry = Boxes::default();
    for index in 0..function.parameters.len() as u32 {
        if boxed_value(Value(index)) {
            entry.values.make_live(index);
        }
    }
    let mut entries = vec![None; function.blocks.len()];
    entries[0] = Some(entry);
    let mut queued = vec![false; function.blocks.len()];
    let mut pending = VecDeque::from([0]);
    while let Some(block) = pending.pop_front() {
        queued[block] = false;
        let mut state = entries[block].as_ref().unwrap().clone();
        let body = &function.blocks[block];
        let error = |index, message: &str| VerifyError {
            function: Some(function.name.clone()),
            block: Some(block),
            instruction: Some(index),
            message: message.into(),
        };
        for (index, inst) in body.instructions.iter().enumerate() {
            let conflicts = |slot, path: &[usize], exclusive| {
                state.loans.may.iter().any(|&view| {
                    loan_sources[view as usize].is_some_and(|(source, loan, mutable)| {
                        source == slot
                            && (exclusive || mutable)
                            && (path.is_empty() || loan == path)
                    })
                })
            };
            let consume = |state: &mut Boxes, value: Value| {
                if boxed_value(value) && !state.values.retire(value.0) {
                    return Err(error(
                        index,
                        "Box value is not owned on every incoming path",
                    ));
                }
                Ok(())
            };
            match *inst {
                Inst::MoveLocal { slot, .. } if boxed_slot(slot) => {
                    if conflicts(slot, &[], true) {
                        return Err(error(index, "cannot move a Box with a live loan"));
                    }
                    if !state.slots.retire(slot as u32) {
                        return Err(error(
                            index,
                            "Box slot is not initialized on every incoming path",
                        ));
                    }
                }
                Inst::WriteLocal { slot, value } if boxed_slot(slot) => {
                    consume(&mut state, value)?;
                    if !state.slots.make_live(slot as u32) {
                        return Err(error(index, "overwrite of a live Box slot"));
                    }
                }
                Inst::DropBoxSlot { slot } => {
                    if conflicts(slot, &[], true) {
                        return Err(error(index, "cannot drop a Box with a live loan"));
                    }
                    state.slots.retire(slot as u32);
                }
                Inst::BorrowBox {
                    ref path,
                    dest,
                    slot,
                    mutable,
                } => {
                    if !state.slots.must.contains(&(slot as u32)) {
                        return Err(error(index, "Box loan requires an initialized owner"));
                    }
                    if conflicts(slot, path, mutable) || !state.loans.make_live(dest.0) {
                        return Err(error(index, "conflicting Box loans"));
                    }
                }
                Inst::EndBoxBorrow { view } => {
                    if !state.loans.retire(view.0) {
                        return Err(error(
                            index,
                            "Box loan is not active on every incoming path",
                        ));
                    }
                }
                Inst::DropBox { value } | Inst::OpenBox { owner: value, .. } => {
                    consume(&mut state, value)?
                }
                Inst::PackVariant {
                    payload: Some(value),
                    ..
                }
                | Inst::VariantPayload {
                    input: value,
                    move_site: Some(_),
                    ..
                } => consume(&mut state, value)?,
                Inst::PackStruct { ref fields, .. } => {
                    for &field in fields {
                        consume(&mut state, field)?;
                    }
                }
                Inst::ExchangeField { slot, value, .. } => {
                    if boxed_slot(slot) && !state.slots.must.contains(&(slot as u32)) {
                        return Err(error(index, "exchange requires an initialized owner"));
                    }
                    if conflicts(slot, &[], true) {
                        return Err(error(index, "cannot exchange a field with a live loan"));
                    }
                    consume(&mut state, value)?;
                }
                Inst::ReadField {
                    base: StructBase::Local(slot),
                    ..
                }
                | Inst::WriteField {
                    base: StructBase::Local(slot),
                    ..
                } if boxed_slot(slot) && !state.slots.must.contains(&(slot as u32)) => {
                    return Err(error(index, "field access requires an initialized owner"));
                }
                Inst::ExtractField { base, dest, .. } if boxed_value(dest) => {
                    consume(&mut state, base)?;
                }
                Inst::ExtractField { base, .. }
                    if boxed_value(base) && !state.values.must.contains(&base.0) =>
                {
                    return Err(error(index, "field read after ownership transfer"));
                }
                Inst::EnumTag { input, .. }
                    if boxed_value(input) && !state.values.must.contains(&input.0) =>
                {
                    return Err(error(index, "enum tag read after ownership transfer"));
                }
                Inst::Call { ref arguments, .. } | Inst::CallInto { ref arguments, .. } => {
                    for &value in arguments {
                        consume(&mut state, value)?;
                    }
                }
                _ => {}
            }
            if let Some(dest) = inst.destination()
                && boxed_value(dest)
                && !state.values.make_live(dest.0)
            {
                return Err(error(index, "Box temporary overwritten before transfer"));
            }
        }
        if let Terminator::Return { value } = body.terminator {
            let at = body.instructions.len();
            if boxed_value(value) && !state.values.retire(value.0) {
                return Err(error(at, "return without ownership of the Box result"));
            }
            if !state.slots.may.is_empty()
                || !state.values.may.is_empty()
                || !state.loans.may.is_empty()
            {
                return Err(error(at, "return leaves a live Box"));
            }
        }
        for successor in body.terminator.successors() {
            let successor = successor.0 as usize;
            let changed = match &mut entries[successor] {
                Some(entry) => {
                    entry.slots.merge(&state.slots)
                        | entry.values.merge(&state.values)
                        | entry.loans.merge(&state.loans)
                }
                slot @ None => {
                    *slot = Some(state.clone());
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

pub(crate) fn verify(function: &IrFunction) -> Result<(), VerifyError> {
    // Operands have already passed the dominance check. Their defining
    // instructions precede them in the verified reverse postorder.
    let mut origins = vec![None; function.values.len()];
    for body in &function.blocks {
        for inst in &body.instructions {
            match *inst {
                Inst::Allocate { dest, .. }
                | Inst::OpenBox { dest, .. }
                | Inst::BorrowBox { dest, .. } => origins[dest.0 as usize] = Some(dest.0),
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
                Inst::Allocate { dest, .. }
                | Inst::OpenBox { dest, .. }
                | Inst::BorrowBox { dest, .. } => {
                    if !live.may.insert(dest.0) {
                        return Err(error(index, "reallocation with a live owner"));
                    }
                    live.must.insert(dest.0);
                }
                Inst::Release { owner } | Inst::EndBoxBorrow { view: owner } => {
                    live.may.remove(&owner.0);
                    live.must.remove(&owner.0);
                }
                Inst::AdoptBox { allocation, .. } => {
                    check(allocation)?;
                    live.may.remove(&allocation.0);
                    live.must.remove(&allocation.0);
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
