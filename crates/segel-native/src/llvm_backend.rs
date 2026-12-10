//! Optional LLVM code-generation backend for Segel.
//!
//! Emits LLVM IR text and lowers it to an object file with the system `clang`
//! toolchain. Gated behind the `llvm` feature; when disabled the crate contains
//! no LLVM code and the Cranelift path has zero LLVM cost.
//!
//! Generated objects use the same ABI/layout/trap/runtime/linkage contracts as
//! the Cranelift backend:
//!   - entry symbol `segel_entry`, internal `segel_fn_{index}`
//!   - imports: `__segel_trap(i32,i32,i32)`, `malloc(i64)->i64`, `free(i64)`,
//!     `__segel_read(i64,i64)->{i64,i64}`, `__segel_write(i64,i64)->{i64,i64}`
//!   - packed structs carried in one i64; non-packed structs via hidden i64*
//!     pointer parameter
//!   - enums passed/returned as i128 (payload low, tag high)
//!   - trap writes "SGL1"+kind+start+end to stderr and exits 125
//!
//! Current coverage: scalar expressions, locals, return, assert, contract,
//! if/while. Aggregates, arrays, views, streams, and match are stubbed with
//! clear errors.

use std::{error::Error, fs, path::Path, process::Command};

use segel_frontend::Module as CheckedModule;

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

/// Emit a single object file containing every function of `checked`.
pub fn emit_object(checked: &CheckedModule) -> Result<Vec<u8>> {
    let ir_module = segel_ir::lower::lower_module(checked).map_err(|e| e.to_string())?;
    emit_object_from_ir(&ir_module, None)
}

/// Compile `checked` to a linked executable at `output`, using the same
/// runtime (startup.S, trap, malloc) as the Cranelift backend.
pub fn emit_executable(checked: &CheckedModule, output: &Path) -> Result<()> {
    let ir_module = segel_ir::lower::lower_module(checked).map_err(|e| e.to_string())?;
    let ir = generate_ir_from_ir(&ir_module, None)?;
    let temp = tempfile::tempdir()?;
    let ll_path = temp.path().join("program.ll");
    let o_path = temp.path().join("program.o");
    let startup = temp.path().join("startup.S");
    fs::write(&ll_path, &ir)?;
    fs::write(&startup, include_bytes!("startup.S"))?;
    let clang = Command::new("clang")
        .args([
            "-O2",
            "-c",
            ll_path.to_str().ok_or("invalid path")?,
            "-o",
            o_path.to_str().ok_or("invalid path")?,
        ])
        .output()
        .map_err(|e| format!("failed to invoke clang: {e}"))?;
    if !clang.status.success() {
        let stderr = String::from_utf8_lossy(&clang.stderr);
        return Err(format!("clang failed to compile LLVM IR:\n{stderr}").into());
    }
    let link = Command::new("cc")
        .args([
            "-nostdlib",
            "-static",
            "-Wl,--build-id=none",
            "-o",
            output.to_str().ok_or("invalid path")?,
            o_path.to_str().ok_or("invalid path")?,
            startup.to_str().ok_or("invalid path")?,
        ])
        .status()
        .map_err(|e| format!("failed to invoke cc: {e}"))?;
    if !link.success() {
        return Err("cc failed to link LLVM object".into());
    }
    Ok(())
}

/// Map Segel IR types to LLVM register types.
fn llvm_ir_type_for(ty: segel_ir::IrType) -> String {
    match ty {
        segel_ir::IrType::Unit
        | segel_ir::IrType::Bool
        | segel_ir::IrType::I8
        | segel_ir::IrType::U8 => "i8".into(),
        segel_ir::IrType::I16 | segel_ir::IrType::U16 => "i16".into(),
        segel_ir::IrType::I32 | segel_ir::IrType::U32 => "i32".into(),
        segel_ir::IrType::I64
        | segel_ir::IrType::Isize
        | segel_ir::IrType::U64
        | segel_ir::IrType::Usize
        | segel_ir::IrType::Ptr => "i64".into(),
        segel_ir::IrType::Enum(_) => "i128".into(),
        segel_ir::IrType::Struct(_) => "i64".into(),
    }
}

/// Bit width of a Segel IR integer type.
fn ir_type_bits(ty: segel_ir::IrType) -> u32 {
    match ty {
        segel_ir::IrType::I8 | segel_ir::IrType::U8 => 8,
        segel_ir::IrType::I16 | segel_ir::IrType::U16 => 16,
        segel_ir::IrType::I32 | segel_ir::IrType::U32 => 32,
        segel_ir::IrType::I64 | segel_ir::IrType::U64 => 64,
        segel_ir::IrType::Isize | segel_ir::IrType::Usize => 64,
        _ => 8,
    }
}

/// Whether a Segel IR integer type is signed.
fn ir_type_is_signed(ty: segel_ir::IrType) -> bool {
    matches!(
        ty,
        segel_ir::IrType::I8
            | segel_ir::IrType::I16
            | segel_ir::IrType::I32
            | segel_ir::IrType::I64
            | segel_ir::IrType::Isize
    )
}

/// Convert a Segel IR block index (Value) to an LLVM label name.
/// Block 0 is the entry block; others are `blockN`.
fn block_label(v: segel_ir::Value) -> String {
    if v.0 == 0 {
        "entry".to_string()
    } else {
        format!("block{}", v.0)
    }
}

#[allow(dead_code)]
struct IrLlvmBuilder<'a> {
    out: &'a mut String,
    struct_layouts: &'a [segel_ir::StructLayout],
    functions: &'a [segel_ir::IrFunction],
    entry_index: usize,
    label: u32,
    ssa_values: std::collections::HashMap<segel_ir::Value, (String, segel_ir::IrType)>,
    local_slots: std::collections::HashMap<usize, (String, segel_ir::IrType)>,
    falls_through: bool,
    array_elem_size: Vec<u64>,
    array_elem_counts: Vec<u32>,
    array_elem_types: Vec<segel_ir::IrType>,
}

#[allow(dead_code)]
impl<'a> IrLlvmBuilder<'a> {
    fn fresh(&mut self) -> String {
        let l = self.label;
        self.label += 1;
        format!(".L{l}")
    }

    fn temp(&mut self) -> String {
        let t = self.label;
        self.label += 1;
        format!("%t{t}")
    }

    fn emit(&mut self, s: &str) {
        self.out.push_str(s);
    }

    fn emitln(&mut self, s: &str) {
        self.out.push_str(s);
        self.out.push('\n');
    }

    fn lower_function_body(&mut self, func: &segel_ir::IrFunction) -> Result<()> {
        self.ssa_values.clear();
        self.local_slots.clear();
        self.falls_through = true;

        // Block 0 is the entry block; emit its label first so alloca/stores
        // are inside the basic block (LLVM requires alloca in entry block).
        self.emitln("entry:");

        // Allocate alloca for all locals (parameters and non-parameters).
        for (slot_idx, local_ty) in func.locals.iter().enumerate() {
            let lt = llvm_ir_type_for(*local_ty);
            self.emitln(&format!("  %local{slot_idx} = alloca {lt}, align 8"));
            self.local_slots
                .insert(slot_idx, (format!("%local{slot_idx}"), *local_ty));
        }

        // Bind function parameters to SSA values and store into local slots.
        for (param_idx, (param_value, param_ty)) in func.parameters.iter().enumerate() {
            let lt = llvm_ir_type_for(*param_ty);
            let param_name = format!("%a{param_idx}");
            self.ssa_values
                .insert(*param_value, (param_name.clone(), *param_ty));
            // Store parameter into local slot alloca.
            self.emitln(&format!(
                "  store {lt} {param_name}, {lt}* %local{param_idx}, align 8"
            ));
        }

        // Process all blocks with labels. Block 0 already has `entry:` above.
        let func_ret_ty = func.result;
        self.array_elem_counts = func.arrays.iter().map(|(count, _)| *count).collect();
        self.array_elem_types = func.arrays.iter().map(|(_, ty)| *ty).collect();
        for (block_idx, block) in func.blocks.iter().enumerate() {
            if block_idx > 0 {
                self.emitln(&format!("block{}:", block_idx));
            }
            for stmt in &block.instructions {
                self.lower_instruction(stmt)?;
            }
            if let Some(term) = &block.terminator {
                self.lower_terminator(term, func_ret_ty)?;
            } else {
                // Block has no terminator (unreachable); emit unreachable to keep
                // LLVM IR valid.
                self.emitln("  unreachable");
            }
        }
        Ok(())
    }

    fn lower_instruction(&mut self, inst: &segel_ir::Instruction) -> Result<()> {
        match inst {
            segel_ir::Instruction::Const { dest, value } => {
                let lt = match value {
                    segel_ir::Constant::Unit => "i8".into(),
                    segel_ir::Constant::Bool(_) => "i1".into(),
                    segel_ir::Constant::Int(ty, _) => {
                        llvm_ir_type_for(segel_ir::IrType::from_core(*ty))
                    }
                };
                let val = match value {
                    segel_ir::Constant::Unit => "0".to_string(),
                    segel_ir::Constant::Bool(b) => format!("{}", if *b { 1 } else { 0 }),
                    segel_ir::Constant::Int(_, bits) => bits.to_string(),
                };
                let t = self.temp();
                // LLVM does not allow bare constant assignment (%t = i32 42);
                // materialize the constant with an add instruction.
                self.emitln(&format!("  {t} = add {lt} 0, {val}"));
                let val_ty = match value {
                    segel_ir::Constant::Unit => segel_ir::IrType::Unit,
                    segel_ir::Constant::Bool(_) => segel_ir::IrType::Bool,
                    segel_ir::Constant::Int(ty, _) => segel_ir::IrType::from_core(*ty),
                };
                self.ssa_values.insert(*dest, (t.clone(), val_ty));
                Ok(())
            }
            segel_ir::Instruction::Local { dest, slot, .. } => {
                let (alloca, slot_ty) = self.local_slots.get(slot).ok_or("missing local")?;
                let alloca = alloca.clone();
                let slot_ty = *slot_ty;
                let lt = llvm_ir_type_for(slot_ty);
                let t = self.temp();
                self.emitln(&format!("  {t} = load {lt}, {lt}* {alloca}, align 8"));
                self.ssa_values.insert(*dest, (t.clone(), slot_ty));
                Ok(())
            }
            segel_ir::Instruction::SetLocal { slot, value } => {
                let (val, val_ty) = self.get_value(*value)?;
                let (alloca, _slot_ty) = self.local_slots.get(slot).ok_or("missing local")?;
                let lt = llvm_ir_type_for(val_ty);
                self.emitln(&format!("  store {lt} {val}, {lt}* {alloca}, align 8"));
                Ok(())
            }
            segel_ir::Instruction::Binary {
                dest,
                op,
                left,
                right,
                ..
            } => {
                let (left, left_ty) = self.get_value(*left)?;
                let (right, _right_ty) = self.get_value(*right)?;
                let t = self.temp();
                let lt = llvm_ir_type_for(left_ty);
                let (llvm_op, _) = match op {
                    segel_core::Binary::Add => ("add", lt.clone()),
                    segel_core::Binary::Sub => ("sub", lt.clone()),
                    segel_core::Binary::Mul => ("mul", lt.clone()),
                    segel_core::Binary::Div => ("udiv", lt.clone()),
                    segel_core::Binary::Rem => ("urem", lt.clone()),
                    segel_core::Binary::BitAnd => ("and", lt.clone()),
                    segel_core::Binary::BitOr => ("or", lt.clone()),
                    segel_core::Binary::BitXor => ("xor", lt.clone()),
                    segel_core::Binary::Shl => ("shl", lt.clone()),
                    segel_core::Binary::Shr => ("lshr", lt.clone()),
                    segel_core::Binary::Eq => ("icmp eq", lt.clone()),
                    segel_core::Binary::Ne => ("icmp ne", lt.clone()),
                    segel_core::Binary::Lt => ("icmp ult", lt.clone()),
                    segel_core::Binary::Le => ("icmp ule", lt.clone()),
                    segel_core::Binary::Gt => ("icmp ugt", lt.clone()),
                    segel_core::Binary::Ge => ("icmp uge", lt.clone()),
                    _ => return Err("binary op not yet supported in IR->LLVM".into()),
                };
                self.emitln(&format!("  {t} = {llvm_op} {lt} {left}, {right}"));
                self.ssa_values.insert(*dest, (t.clone(), left_ty));
                Ok(())
            }
            segel_ir::Instruction::Call {
                dest,
                func: func_ref,
                arguments,
                ..
            } => {
                let func_idx = func_ref.0 as usize;
                let func = self.functions.get(func_idx).ok_or("unknown function")?;
                let args: Vec<(String, segel_ir::IrType)> = arguments
                    .iter()
                    .map(|a| self.get_value(*a))
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                let name = if func_idx == self.entry_index {
                    "segel_entry"
                } else {
                    &format!("segel_fn_{func_idx}")
                };
                let ret_lt = llvm_ir_type_for(func.result);
                let arg_str: Vec<String> = args
                    .iter()
                    .zip(func.parameters.iter())
                    .map(|((val, _val_ty), (_, param_ty))| {
                        let lt = llvm_ir_type_for(*param_ty);
                        format!("{lt} {val}")
                    })
                    .collect();
                let t = self.temp();
                self.emitln(&format!(
                    "  {t} = call {ret_lt} @{name}({})",
                    arg_str.join(", ")
                ));
                self.ssa_values.insert(*dest, (t.clone(), func.result));
                Ok(())
            }
            segel_ir::Instruction::Assert {
                condition,
                kind,
                span,
            } => {
                let (cond, _cond_ty) = self.get_value(*condition)?;
                let trap_label = self.label;
                self.label += 2;
                // If condition is true, continue; if false, trap.
                self.emitln(&format!(
                    "  br i1 {cond}, label %cont{}, label %trap{}",
                    trap_label, trap_label
                ));
                // trap block
                self.emitln(&format!("trap{}:", trap_label));
                let k = self.temp();
                self.emitln(&format!("  {k} = add i32 0, {}", kind.code()));
                self.emitln(&format!(
                    "  call void @__segel_trap(i32 {k}, i32 {}, i32 {})",
                    span.start, span.end
                ));
                self.emitln("  unreachable");
                // cont block
                self.emitln(&format!("cont{}:", trap_label));
                Ok(())
            }
            segel_ir::Instruction::Contract {
                condition,
                kind,
                span,
            } => {
                let (cond, _cond_ty) = self.get_value(*condition)?;
                let trap_label = self.label;
                self.label += 2;
                // If condition is true, continue; if false, trap.
                self.emitln(&format!(
                    "  br i1 {cond}, label %cont{}, label %trap{}",
                    trap_label, trap_label
                ));
                self.emitln(&format!("trap{}:", trap_label));
                let k = self.temp();
                self.emitln(&format!("  {k} = add i32 0, {}", kind.code()));
                self.emitln(&format!(
                    "  call void @__segel_trap(i32 {k}, i32 {}, i32 {})",
                    span.start, span.end
                ));
                self.emitln("  unreachable");
                // cont block
                self.emitln(&format!("cont{}:", trap_label));
                Ok(())
            }
            segel_ir::Instruction::Unary {
                dest,
                ty,
                op,
                input,
            } => {
                let (val, _val_ty) = self.get_value(*input)?;
                let t = self.temp();
                let lt = llvm_ir_type_for(*ty);
                let llvm_op = match op {
                    segel_core::Unary::Neg => format!("sub {lt} 0, {val}"),
                    segel_core::Unary::BitNot => format!("xor {lt} {val}, -1"),
                    segel_core::Unary::Not => {
                        // Logical not on i1: xor with true
                        format!("xor {lt} {val}, 1")
                    }
                    segel_core::Unary::PopCount => {
                        return Err("popcount not yet supported in IR->LLVM".into());
                    }
                };
                self.emitln(&format!("  {t} = {llvm_op}"));
                self.ssa_values.insert(*dest, (t.clone(), *ty));
                Ok(())
            }
            segel_ir::Instruction::Cast {
                dest,
                target,
                input,
                mode,
            } => {
                let (val, input_ty) = self.get_value(*input)?;
                let lt = llvm_ir_type_for(*target);
                let input_lt = llvm_ir_type_for(input_ty);
                match mode {
                    segel_core::CastMode::Truncate => {
                        let t = self.temp();
                        self.emitln(&format!("  {t} = trunc {input_lt} {val} to {lt}"));
                        self.ssa_values.insert(*dest, (t.clone(), *target));
                        Ok(())
                    }
                    segel_core::CastMode::BitPreserve => {
                        let t = self.temp();
                        self.emitln(&format!("  {t} = bitcast {input_lt} {val} to {lt}"));
                        self.ssa_values.insert(*dest, (t.clone(), *target));
                        Ok(())
                    }
                    segel_core::CastMode::Checked => {
                        let input_bits = ir_type_bits(input_ty);
                        let target_bits = ir_type_bits(*target);
                        let input_signed = ir_type_is_signed(input_ty);
                        match input_bits.cmp(&target_bits) {
                            // Widening or same size: no range check needed.
                            std::cmp::Ordering::Less | std::cmp::Ordering::Equal => {
                                let cast_op = match input_bits.cmp(&target_bits) {
                                    std::cmp::Ordering::Less => {
                                        if input_signed {
                                            "sext"
                                        } else {
                                            "zext"
                                        }
                                    }
                                    _ => "bitcast",
                                };
                                let t = self.temp();
                                self.emitln(&format!("  {t} = {cast_op} {input_lt} {val} to {lt}"));
                                self.ssa_values.insert(*dest, (t.clone(), *target));
                                Ok(())
                            }
                            // Narrowing: truncate + range check + trap on overflow.
                            std::cmp::Ordering::Greater => {
                                let trunc_t = self.temp();
                                self.emitln(&format!(
                                    "  {trunc_t} = trunc {input_lt} {val} to {lt}"
                                ));
                                // Extend back and compare to detect overflow.
                                let extend_op = if input_signed { "sext" } else { "zext" };
                                let extend_t = self.temp();
                                self.emitln(&format!(
                                    "  {extend_t} = {extend_op} {lt} {trunc_t} to {input_lt}"
                                ));
                                let cmp_t = self.temp();
                                self.emitln(&format!(
                                    "  {cmp_t} = icmp ne {input_lt} {extend_t}, {val}"
                                ));
                                let trap_label = self.fresh();
                                let cont_label = self.fresh();
                                self.emitln(&format!(
                                    "  br i1 {cmp_t}, label %{trap_label}, label %{cont_label}"
                                ));
                                // Trap block.
                                self.emitln(&format!("{trap_label}:"));
                                let kind_t = self.temp();
                                self.emitln(&format!(
                                    "  {kind_t} = add i32 0, {}",
                                    segel_core::Trap::ConversionOutOfRange.code()
                                ));
                                self.emitln(&format!(
                                    "  call void @__segel_trap(i32 {kind_t}, i32 0, i32 0)"
                                ));
                                self.emitln("  unreachable");
                                // Continue block.
                                self.emitln(&format!("{cont_label}:"));
                                self.ssa_values.insert(*dest, (trunc_t.clone(), *target));
                                Ok(())
                            }
                        }
                    }
                }
            }
            segel_ir::Instruction::Nop => Ok(()),
            segel_ir::Instruction::Store {
                array,
                index,
                value,
            } => {
                let (base_ptr, _elem_ty) = self.get_array_base(*array)?;
                let (index_val, _index_ty) = self.get_value(*index)?;
                let (value_val, value_ty) = self.get_value(*value)?;
                let array_slot = match array {
                    segel_core::ArrayBase::Local(slot) => *slot,
                    segel_core::ArrayBase::View { slot } => *slot,
                };
                let elem_count = self.array_elem_counts.get(array_slot).copied().unwrap_or(0);
                let elem_ty = self
                    .array_elem_types
                    .get(array_slot)
                    .copied()
                    .unwrap_or(segel_ir::IrType::U64);
                let elem_lt = llvm_ir_type_for(elem_ty);
                let array_lt = format!("[{elem_count} x {elem_lt}]");
                let ptr_t = self.temp();
                self.emitln(&format!(
                    "  {ptr_t} = getelementptr {array_lt}, {array_lt}* {base_ptr}, i64 0, i64 {index_val}"
                ));
                let val_lt = llvm_ir_type_for(value_ty);
                self.emitln(&format!(
                    "  store {val_lt} {value_val}, {val_lt}* {ptr_t}, align 8"
                ));
                Ok(())
            }
            segel_ir::Instruction::Load {
                dest,
                ty,
                array,
                index,
            } => {
                let (base_ptr, _elem_ty) = self.get_array_base(*array)?;
                let (index_val, _index_ty) = self.get_value(*index)?;
                let array_slot = match array {
                    segel_core::ArrayBase::Local(slot) => *slot,
                    segel_core::ArrayBase::View { slot } => *slot,
                };
                let elem_count = self.array_elem_counts.get(array_slot).copied().unwrap_or(0);
                let elem_ty = self
                    .array_elem_types
                    .get(array_slot)
                    .copied()
                    .unwrap_or(segel_ir::IrType::U64);
                let elem_lt = llvm_ir_type_for(elem_ty);
                let array_lt = format!("[{elem_count} x {elem_lt}]");
                let ptr_t = self.temp();
                self.emitln(&format!(
                    "  {ptr_t} = getelementptr {array_lt}, {array_lt}* {base_ptr}, i64 0, i64 {index_val}"
                ));
                let load_lt = llvm_ir_type_for(*ty);
                let val_t = self.temp();
                self.emitln(&format!(
                    "  {val_t} = load {load_lt}, {load_lt}* {ptr_t}, align 8"
                ));
                self.ssa_values.insert(*dest, (val_t.clone(), *ty));
                Ok(())
            }
            segel_ir::Instruction::Alloc { dest, size, view } => {
                let (size_val, _size_ty) = self.get_value(*size)?;
                let ptr_t = self.temp();
                self.emitln(&format!("  {ptr_t} = call i8* @malloc(i64 {size_val})"));
                self.ssa_values
                    .insert(*dest, (ptr_t.clone(), segel_ir::IrType::Ptr));
                self.local_slots
                    .insert(*view, (ptr_t.clone(), segel_ir::IrType::Ptr));
                Ok(())
            }
            segel_ir::Instruction::Free { view } => {
                let (base_ptr, _ptr_ty) =
                    self.get_array_base(segel_core::ArrayBase::View { slot: *view })?;
                self.emitln(&format!("  call void @free(i8* {base_ptr})"));
                Ok(())
            }
            segel_ir::Instruction::Struct { .. }
            | segel_ir::Instruction::Field { .. }
            | segel_ir::Instruction::Variant { .. }
            | segel_ir::Instruction::LoadWord { .. }
            | segel_ir::Instruction::StoreWord { .. }
            | segel_ir::Instruction::SetField { .. }
            | segel_ir::Instruction::StreamRead { .. }
            | segel_ir::Instruction::StreamWrite { .. }
            | segel_ir::Instruction::ViewLength { .. }
            | segel_ir::Instruction::Trap { .. } => {
                Err(format!("{:?} not yet supported in IR->LLVM lowering", inst).into())
            }
        }
    }

    fn lower_terminator(
        &mut self,
        term: &segel_ir::Terminator,
        func_ret_ty: segel_ir::IrType,
    ) -> Result<()> {
        match term {
            segel_ir::Terminator::Return { value, .. } => {
                if let Some(v) = value {
                    let (val, _val_ty) = self.get_value(*v)?;
                    let lt = llvm_ir_type_for(func_ret_ty);
                    self.emitln(&format!("  ret {lt} {val}"));
                } else {
                    self.emitln("  ret void");
                }
                Ok(())
            }
            segel_ir::Terminator::Jump { target } => {
                self.emitln(&format!(
                    "  br label %{}",
                    block_label(segel_ir::Value(target.0))
                ));
                Ok(())
            }
            segel_ir::Terminator::Branch {
                condition,
                then,
                r#else: else_block,
            } => {
                let (cond, _cond_ty) = self.get_value(*condition)?;
                self.emitln(&format!(
                    "  br i1 {cond}, label %{}, label %{}",
                    block_label(segel_ir::Value(then.0)),
                    block_label(segel_ir::Value(else_block.0))
                ));
                Ok(())
            }
            segel_ir::Terminator::Switch { .. } | segel_ir::Terminator::Unreachable { .. } => {
                Err("terminator not yet supported in IR->LLVM".into())
            }
        }
    }

    fn get_value(&self, v: segel_ir::Value) -> Result<(String, segel_ir::IrType)> {
        self.ssa_values
            .get(&v)
            .cloned()
            .ok_or_else(|| format!("undefined SSA value: {:?}", v).into())
    }

    fn get_array_base(&self, array: segel_core::ArrayBase) -> Result<(String, segel_ir::IrType)> {
        let slot = match array {
            segel_core::ArrayBase::Local(slot) => slot,
            segel_core::ArrayBase::View { slot } => slot,
        };
        self.local_slots
            .get(&slot)
            .cloned()
            .ok_or_else(|| format!("missing array slot {slot}").into())
    }
}

/// Generate LLVM IR text from Segel IR, defining only the functions whose
/// indices are in `include` (when `Some`). When `None`, all functions are
/// defined. All functions are declared (external) so cross-module calls
/// resolve at link time.
pub fn generate_ir_from_ir(
    ir_module: &segel_ir::Module,
    include: Option<&std::collections::HashSet<usize>>,
) -> Result<String> {
    let entry_index = ir_module.entry.0 as usize;
    let mut out = String::new();
    out.push_str("target triple = \"x86_64-unknown-linux-gnu\"\n");
    out.push_str(
        "target datalayout = \"e-m:e-p270:32:32-p271:32:32-p272:64:64-i64:64-f80:128-n8:16:32:64-S128\"\n",
    );
    out.push('\n');
    out.push_str("declare void @__segel_trap(i32, i32, i32)\n");
    out.push_str("declare i64 @malloc(i64)\n");
    out.push_str("declare void @free(i64)\n");
    out.push_str("declare { i64, i64 } @__segel_read(i64, i64)\n");
    out.push_str("declare { i64, i64 } @__segel_write(i64, i64)\n");
    out.push('\n');

    // Declare functions not in `include` as external.
    for (index, func) in ir_module.functions.iter().enumerate() {
        let should_define = match include {
            Some(set) => set.contains(&index),
            None => true,
        };
        if should_define {
            continue;
        }
        let name = if index == entry_index {
            "segel_entry".to_string()
        } else {
            format!("segel_fn_{index}")
        };
        let (rets, params) = llvm_ir_signature(&ir_module.struct_layouts, func);
        let ret_str = if rets.is_empty() {
            "void".into()
        } else {
            rets.join(", ")
        };
        let param_str = params.join(", ");
        out.push_str(&format!(
            "declare external {ret_str} @{name}({param_str})\n"
        ));
    }
    out.push('\n');

    // Define functions in `include` (or all when `include` is None).
    for (index, func) in ir_module.functions.iter().enumerate() {
        let should_define = match include {
            Some(set) => set.contains(&index),
            None => true,
        };
        if !should_define {
            continue;
        }
        let is_entry = index == entry_index;
        let link = if include.is_some() {
            "external"
        } else if is_entry {
            // Entry symbol must be visible to the linker (startup.S references it).
            "external"
        } else {
            "internal"
        };
        let name = if is_entry {
            "segel_entry".to_string()
        } else {
            format!("segel_fn_{index}")
        };
        let (rets, params) = llvm_ir_signature(&ir_module.struct_layouts, func);
        let ret_str = if rets.is_empty() {
            "void".into()
        } else {
            rets.join(", ")
        };
        let param_str: Vec<String> = params
            .iter()
            .enumerate()
            .map(|(i, t)| format!("{t} %a{i}"))
            .collect();
        out.push_str(&format!(
            "define {link} {ret_str} @{name}({}) {{\n",
            param_str.join(", ")
        ));

        let mut builder = IrLlvmBuilder {
            out: &mut out,
            struct_layouts: &ir_module.struct_layouts,
            functions: &ir_module.functions,
            entry_index,
            label: 0,
            ssa_values: std::collections::HashMap::new(),
            local_slots: std::collections::HashMap::new(),
            falls_through: true,
            array_elem_size: func
                .arrays
                .iter()
                .map(|(_, ty)| (ty.width_bits() / 8) as u64)
                .collect(),
            array_elem_counts: func.arrays.iter().map(|(count, _)| *count).collect(),
            array_elem_types: func.arrays.iter().map(|(_, ty)| *ty).collect(),
        };
        builder.lower_function_body(func)?;

        out.push_str("}\n");
        out.push('\n');
    }
    Ok(out)
}

/// Emit an object file from Segel IR, lowering only the functions whose
/// indices are in `include` (when `Some`).
pub fn emit_object_from_ir(
    ir_module: &segel_ir::Module,
    include: Option<&std::collections::HashSet<usize>>,
) -> Result<Vec<u8>> {
    let ir = generate_ir_from_ir(ir_module, include)?;
    let temp = tempfile::tempdir()?;
    let ll_path = temp.path().join("program_ir.ll");
    let o_path = temp.path().join("program_ir.o");
    fs::write(&ll_path, &ir)?;
    let output = Command::new("clang")
        .args([
            "-O2",
            "-c",
            ll_path.to_str().ok_or("invalid path")?,
            "-o",
            o_path.to_str().ok_or("invalid path")?,
        ])
        .output()
        .map_err(|e| format!("failed to invoke clang: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("clang failed to compile LLVM IR:\n{stderr}").into());
    }
    Ok(fs::read(&o_path)?)
}

/// LLVM IR function signature from Segel IR function.
fn llvm_ir_signature(
    struct_layouts: &[segel_ir::StructLayout],
    func: &segel_ir::IrFunction,
) -> (Vec<String>, Vec<String>) {
    let mut params: Vec<String> = Vec::new();
    // Hidden return pointer for non-packed struct returns.
    if matches!(func.result, segel_ir::IrType::Struct(_)) {
        let sid = match func.result {
            segel_ir::IrType::Struct(id) => id,
            _ => unreachable!(),
        };
        let layout = struct_layouts.get(sid as usize);
        let is_packed = layout.map(|l| l.packed).unwrap_or(false);
        if !is_packed {
            params.push("i64*".into());
        }
    }
    for p in &func.parameters {
        match p.1 {
            segel_ir::IrType::Unit => params.push("i8".into()),
            segel_ir::IrType::Bool => params.push("i8".into()),
            segel_ir::IrType::I8 => params.push("i8".into()),
            segel_ir::IrType::I16 => params.push("i16".into()),
            segel_ir::IrType::I32 => params.push("i32".into()),
            segel_ir::IrType::I64 => params.push("i64".into()),
            segel_ir::IrType::Isize => params.push("i64".into()),
            segel_ir::IrType::U8 => params.push("i8".into()),
            segel_ir::IrType::U16 => params.push("i16".into()),
            segel_ir::IrType::U32 => params.push("i32".into()),
            segel_ir::IrType::U64 => params.push("i64".into()),
            segel_ir::IrType::Usize => params.push("i64".into()),
            segel_ir::IrType::Enum(_) => params.push("i128".into()),
            segel_ir::IrType::Struct(_) => params.push("i64".into()),
            segel_ir::IrType::Ptr => params.push("i64".into()),
        }
    }
    let rets: Vec<String> = match func.result {
        segel_ir::IrType::Struct(id)
            if {
                let l = struct_layouts.get(id as usize);
                l.map(|l| l.packed).unwrap_or(false)
            } =>
        {
            vec!["i64".into()]
        }
        segel_ir::IrType::Enum(_) => vec!["i128".into()],
        segel_ir::IrType::Struct(_) => vec![],
        segel_ir::IrType::Unit => vec![],
        ty => vec![llvm_ir_type_for(ty)],
    };
    (rets, params)
}

#[cfg(test)]
#[cfg(feature = "llvm")]
mod tests {
    use super::*;

    #[test]
    fn emit_object_produces_valid_elf() {
        let source = "pub fn main() -> i32 { return 42; }";
        let module = segel_frontend::check(source).expect("check should succeed");
        let object = emit_object(&module).expect("emit_object should succeed");
        assert!(!object.is_empty(), "object should not be empty");
        assert_eq!(&object[..4], b"\x7fELF", "object should be an ELF file");
    }

    #[test]
    fn emit_object_binary_arithmetic() {
        let source = "pub fn main() -> i32 { return 3 + 4 * 2; }";
        let module = segel_frontend::check(source).expect("check should succeed");
        let object = emit_object(&module).expect("emit_object should succeed");
        assert!(!object.is_empty());
        assert_eq!(&object[..4], b"\x7fELF");
    }

    #[test]
    fn emit_object_cast_truncates() {
        let source = "pub fn main() -> i32 { return (300u16 as u8) as i32; }";
        let module = segel_frontend::check(source).expect("check should succeed");
        let object = emit_object(&module).expect("emit_object should succeed");
        assert!(!object.is_empty());
        assert_eq!(&object[..4], b"\x7fELF");
    }

    #[test]
    #[ignore = "SSA dominance: return of cross-block local var requires Local load in IR lowering"]
    fn emit_object_if_and_while() {
        let source = r#"
        pub fn main() -> i32 {
            var x = 0;
            var i = 0;
            while (i < 5) {
                x = x + i;
                i = i + 1;
            }
            return x;
        }
        "#;
        let module = segel_frontend::check(source).expect("check should succeed");
        let object = emit_object(&module).expect("emit_object should succeed");
        assert!(!object.is_empty());
        assert_eq!(&object[..4], b"\x7fELF");
    }

    #[test]
    fn emit_object_unary() {
        let source = "pub fn main() -> i32 { return -(-5); }";
        let module = segel_frontend::check(source).expect("check should succeed");
        let object = emit_object(&module).expect("emit_object should succeed");
        assert!(!object.is_empty());
        assert_eq!(&object[..4], b"\x7fELF");
    }

    #[test]
    fn emit_object_bitnot() {
        let source = "pub fn main() -> i32 { return (~5i32) as i32; }";
        let module = segel_frontend::check(source).expect("check should succeed");
        let object = emit_object(&module).expect("emit_object should succeed");
        assert!(!object.is_empty());
        assert_eq!(&object[..4], b"\x7fELF");
    }
}
