//! Verify that affine values cannot be read after a move on any incoming edge.

use std::collections::{BTreeSet, VecDeque};

use crate::{
    Instruction as Inst, IrFunction, Module, StructBase, Terminator, Value, ValueType, VerifyError,
};

#[derive(Clone, Default)]
struct Moved {
    locals: BTreeSet<usize>,
    values: BTreeSet<u32>,
}

impl Moved {
    fn merge(&mut self, incoming: &Self) -> bool {
        let old = (self.locals.len(), self.values.len());
        self.locals.extend(incoming.locals.iter().copied());
        self.values.extend(incoming.values.iter().copied());
        old != (self.locals.len(), self.values.len())
    }
}

pub(crate) fn verify(module: &Module, function: &IrFunction) -> Result<(), VerifyError> {
    let affine_value = |value: Value| matches!(function.values[value.0 as usize], ValueType::Scalar(ty) if module.is_affine(ty));
    if !function
        .values
        .iter()
        .any(|&ty| matches!(ty, ValueType::Scalar(ty) if module.is_affine(ty)))
    {
        return Ok(());
    }
    let mut states = vec![None; function.blocks.len()];
    states[0] = Some(Moved::default());
    let mut queued = vec![false; function.blocks.len()];
    let mut pending = VecDeque::from([0]);
    while let Some(block) = pending.pop_front() {
        queued[block] = false;
        let body = &function.blocks[block];
        let mut state = states[block].as_ref().unwrap().clone();
        let error = |instruction, message: &str| VerifyError {
            function: Some(function.name.clone()),
            block: Some(block),
            instruction: Some(instruction),
            message: message.into(),
        };
        for (index, inst) in body.instructions.iter().enumerate() {
            let consume = |state: &mut Moved, value| {
                if affine_value(value) && !state.values.insert(value.0) {
                    return Err(error(index, "use of a moved affine value"));
                }
                Ok(())
            };
            match *inst {
                Inst::MoveLocal { slot, .. } => {
                    if !state.locals.insert(slot) {
                        return Err(error(index, "use of a moved affine local"));
                    }
                }
                Inst::ReadField {
                    base: StructBase::Local(slot),
                    ..
                } => {
                    if state.locals.contains(&slot) {
                        return Err(error(index, "use of a moved affine local"));
                    }
                }
                Inst::ExchangeField { slot, value, .. } => {
                    if state.locals.contains(&slot) {
                        return Err(error(index, "exchange on a moved affine local"));
                    }
                    consume(&mut state, value)?;
                }
                Inst::WriteField { base, value, .. } => {
                    if let StructBase::Local(slot) = base
                        && state.locals.contains(&slot)
                    {
                        return Err(error(index, "use of a moved affine local"));
                    }
                    consume(&mut state, value)?;
                }
                Inst::PackStruct { ref fields, .. } => {
                    for &field in fields {
                        consume(&mut state, field)?;
                    }
                }
                Inst::ExtractField { base, dest, .. } if affine_value(dest) => {
                    consume(&mut state, base)?;
                }
                Inst::ExtractField { base, .. } => {
                    if state.values.contains(&base.0) {
                        return Err(error(index, "use of a moved affine value"));
                    }
                }
                Inst::EnumTag { input, .. }
                | Inst::VariantPayload {
                    input,
                    move_site: None,
                    ..
                } => {
                    if state.values.contains(&input.0) {
                        return Err(error(index, "use of a moved affine value"));
                    }
                }
                Inst::VariantPayload {
                    input,
                    move_site: Some(_),
                    ..
                } => consume(&mut state, input)?,
                Inst::PackVariant {
                    payload: Some(payload),
                    ..
                } => consume(&mut state, payload)?,
                Inst::WriteLocal { slot, value } => {
                    consume(&mut state, value)?;
                    state.locals.remove(&slot);
                }
                Inst::Call { ref arguments, .. } | Inst::CallInto { ref arguments, .. } => {
                    for &argument in arguments {
                        consume(&mut state, argument)?;
                    }
                    if let Inst::CallInto { slot, .. } = *inst {
                        state.locals.remove(&slot);
                    }
                }
                _ => {}
            }
            if let Some(value) = inst.destination() {
                state.values.remove(&value.0);
            }
        }
        if let Terminator::Return { value } = body.terminator
            && state.values.contains(&value.0)
        {
            return Err(error(
                body.instructions.len(),
                "return of a moved affine value",
            ));
        }
        for successor in body.terminator.successors() {
            let successor = successor.0 as usize;
            let changed = match &mut states[successor] {
                Some(entry) => entry.merge(&state),
                entry @ None => {
                    *entry = Some(state.clone());
                    true
                }
            };
            if changed && !queued[successor] {
                queued[successor] = true;
                pending.push_back(successor);
            }
        }
    }
    Ok(())
}
