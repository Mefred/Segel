//! Determine where native arithmetic must produce the canonical NaN bits.
//! A subsequent IEEE comparison ignores NaN sign and payload. A subsequent
//! arithmetic operation propagates NaN and normalizes its own result before
//! any bit-sensitive use. No reassociation, contraction or rounding changes.

use segel_ir::{Instruction as Inst, IrFunction, Terminator, Value, ValueType};

pub(crate) fn observed_bits(function: &IrFunction) -> Vec<bool> {
    if !function
        .values
        .iter()
        .any(|v| matches!(v, ValueType::Scalar(t) if t.is_float()))
    {
        return Vec::new();
    }
    let mut observed = vec![false; function.values.len()];
    let mut mark = |v: Value| observed[v.0 as usize] = true;
    for block in &function.blocks {
        if let Terminator::Return { value } = block.terminator {
            mark(value);
        }
        for inst in &block.instructions {
            match *inst {
                Inst::WriteLocal { value, .. }
                | Inst::WriteField { value, .. }
                | Inst::ReplaceField { value, .. }
                | Inst::ExchangeField { value, .. }
                | Inst::Store { value, .. }
                | Inst::Fill { value, .. }
                | Inst::PackVariant {
                    payload: Some(value),
                    ..
                }
                | Inst::Application {
                    argument: Some(value),
                    ..
                }
                | Inst::FloatCast { input: value, .. }
                | Inst::Unary { input: value, .. } => mark(value),
                Inst::Select { yes, no, .. } => {
                    mark(yes);
                    mark(no);
                }
                Inst::Call { ref arguments, .. }
                | Inst::CallInto { ref arguments, .. }
                | Inst::PackStruct {
                    fields: ref arguments,
                    ..
                }
                | Inst::InitArray {
                    elements: ref arguments,
                    ..
                } => {
                    for &v in arguments {
                        mark(v);
                    }
                }
                // Verified floating binary operators only perform arithmetic
                // or comparisons. All other cases here have no float operands.
                Inst::Binary { .. }
                | Inst::CheckedBinary { .. }
                | Inst::Overflow { .. }
                | Inst::Convert { .. }
                | Inst::Constant { .. }
                | Inst::ReadLocal { .. }
                | Inst::MoveLocal { .. }
                | Inst::InitBoxSlot { .. }
                | Inst::DropBoxSlot { .. }
                | Inst::DropBox { .. }
                | Inst::AdoptBox { .. }
                | Inst::OpenBox { .. }
                | Inst::BorrowBox { .. }
                | Inst::EndBoxBorrow { .. }
                | Inst::ExtractField { .. }
                | Inst::ReadField { .. }
                | Inst::PackVariant { payload: None, .. }
                | Inst::EnumTag { .. }
                | Inst::VariantPayload { .. }
                | Inst::StreamIo { .. }
                | Inst::Application { argument: None, .. }
                | Inst::Allocate { .. }
                | Inst::Release { .. }
                | Inst::Guard { .. }
                | Inst::Address { .. }
                | Inst::Borrow { .. }
                | Inst::ViewLength { .. }
                | Inst::Load { .. }
                | Inst::ArrayEqual { .. }
                | Inst::InitBytes { .. } => {}
            }
        }
    }
    observed
}
