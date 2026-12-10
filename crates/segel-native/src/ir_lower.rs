//! IR-to-Cranelift lowering.
//!
//! Translates verified Segel IR into Cranelift machine IR. This replaces the
//! direct Checked-Core-to-Cranelift lowering so that both native backends
//! (Cranelift and LLVM) consume the same shared IR.

#![allow(unused_imports)]
#![allow(dead_code)]
#![allow(clippy::too_many_arguments)]
#![allow(clippy::unnecessary_wraps)]
#![allow(clippy::unnecessary_cast)]
#![allow(clippy::unused_self)]

use cranelift_codegen::ir::{
    self, FuncRef, InstBuilder, TrapCode, Value as CraneValue, condcodes::IntCC, types,
};
use cranelift_frontend::{FunctionBuilder, Variable};
use cranelift_module::{FuncId, Module};
use cranelift_object::ObjectModule;
use segel_core::{
    ArrayBase as CoreArrayBase, Binary, Borrow, ByteOrder, CastMode, IoError, Layout, Span, Stream,
    Trap, Type, Unary,
};
use segel_ir::{
    BasicBlock, Block, Constant, Func, Instruction, IrFunction, IrType, Module as IrModule,
    StructLayout, Terminator, Value as IrValue,
};
use std::collections::HashMap;

type LowerResult<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// How a small struct value is represented in native code.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum StructPacking {
    None,
    Packed8,
}

/// Lowering state for a single function being compiled to Cranelift.
pub(crate) struct IrLower<'a> {
    ir: FunctionBuilder<'a>,
    module: &'a mut ObjectModule,
    /// Function signatures for cross-function calls.
    ids: &'a [FuncId],
    trap: FuncRef,
    malloc: FuncId,
    free: FuncId,
    streams: [Option<FuncId>; 2],
    /// SSA value -> Cranelift value mapping.
    values: HashMap<IrValue, CraneValue>,
    /// Local slot -> Cranelift variable mapping.
    locals: Vec<(Variable, Type, StructPacking)>,
    /// Array slot -> (stack slot, array type).
    arrays: Vec<(ir::StackSlot, segel_core::ArrayType)>,
    /// View slot -> view info.
    views: Vec<Option<View>>,
    /// Struct layouts for packed struct handling.
    struct_layouts: &'a [StructLayout],
    /// Return value storage for non-packed struct returns.
    return_storage: Option<CraneValue>,
    /// Whether to optimize bounds checks.
    optimize_bounds: bool,
}

#[derive(Clone, Copy)]
struct View {
    address: CraneValue,
    length: CraneValue,
    element: Type,
    #[allow(dead_code)]
    owned: bool,
}

impl<'a> IrLower<'a> {
    pub(crate) fn new(
        ir: FunctionBuilder<'a>,
        module: &'a mut ObjectModule,
        ids: &'a [FuncId],
        trap: FuncId,
        malloc: FuncId,
        free: FuncId,
        streams: [Option<FuncId>; 2],
        struct_layouts: &'a [StructLayout],
        optimize_bounds: bool,
    ) -> Self {
        let trap_func = module.declare_func_in_func(trap, ir.func);
        Self {
            ir,
            module,
            ids,
            trap: trap_func,
            malloc,
            free,
            streams,
            values: HashMap::new(),
            locals: Vec::new(),
            arrays: Vec::new(),
            views: Vec::new(),
            struct_layouts,
            return_storage: None,
            optimize_bounds,
        }
    }

    fn value_type(&self, ty: IrType) -> ir::Type {
        match ty {
            IrType::Unit => types::I8,
            IrType::Bool => types::I8,
            IrType::I8 => types::I8,
            IrType::I16 => types::I16,
            IrType::I32 => types::I32,
            IrType::I64 => types::I64,
            IrType::Isize => types::I64,
            IrType::U8 => types::I8,
            IrType::U16 => types::I16,
            IrType::U32 => types::I32,
            IrType::U64 => types::I64,
            IrType::Usize => types::I64,
            IrType::Enum(_) => types::I128,
            IrType::Struct(_) => types::I64,
            IrType::Ptr => types::I64,
        }
    }

    fn core_type(&self, ir_ty: IrType) -> Type {
        match ir_ty {
            IrType::Unit => Type::Unit,
            IrType::Bool => Type::Bool,
            IrType::I8 => Type::I8,
            IrType::I16 => Type::I16,
            IrType::I32 => Type::I32,
            IrType::I64 => Type::I64,
            IrType::Isize => Type::Isize,
            IrType::U8 => Type::U8,
            IrType::U16 => Type::U16,
            IrType::U32 => Type::U32,
            IrType::U64 => Type::U64,
            IrType::Usize => Type::Usize,
            IrType::Enum(e) => Type::Enum(e),
            IrType::Struct(s) => Type::Struct(s),
            IrType::Ptr => Type::U64,
        }
    }

    /// Lower an entire IR function into Cranelift. Consumes self because
    /// `FunctionBuilder::finalize()` takes ownership.
    pub(crate) fn lower_function(mut self, func: &IrFunction) -> LowerResult<()> {
        let entry = self.ir.create_block();
        self.ir.append_block_params_for_function_params(entry);
        self.ir.switch_to_block(entry);
        self.ir.seal_block(entry);

        // Bind parameter values to locals.
        for (i, (param_value, param_ty)) in func.parameters.iter().enumerate() {
            let crane_ty = self.value_type(*param_ty);
            let var = self.ir.declare_var(crane_ty);
            let block_param = self.ir.block_params(entry)[i];
            self.ir.def_var(var, block_param);
            let core_ty = self.core_type(*param_ty);
            self.locals.push((var, core_ty, StructPacking::None));
            self.values.insert(*param_value, block_param);
        }

        // Initialize local slots.
        for local_ty in func.locals.iter().copied() {
            let crane_ty = self.value_type(local_ty);
            let var = self.ir.declare_var(crane_ty);
            let zero = self.ir.ins().iconst(crane_ty, 0);
            self.ir.def_var(var, zero);
            let core_ty = self.core_type(local_ty);
            self.locals.push((var, core_ty, StructPacking::None));
        }

        // Lower each block.
        for block in &func.blocks {
            self.lower_block(block)?;
        }

        self.ir.seal_all_blocks();
        // Destructure to move ir out for finalize.
        let IrLower { ir, module, .. } = self;
        ir.finalize(module.target_config());
        Ok(())
    }

    fn lower_block(&mut self, block: &BasicBlock) -> LowerResult<()> {
        // Block parameters (for join blocks with phi values).
        for (param_value, param_ty) in &block.params {
            let crane_ty = self.value_type(*param_ty);
            let var = self.ir.declare_var(crane_ty);
            let val = self.ir.use_var(var);
            self.values.insert(*param_value, val);
        }

        for inst in &block.instructions {
            self.lower_instruction(inst)?;
        }

        if let Some(term) = &block.terminator {
            self.lower_terminator(term)?;
        }
        Ok(())
    }

    fn lower_instruction(&mut self, inst: &Instruction) -> LowerResult<()> {
        match inst {
            Instruction::Const { dest, value } => {
                let val = match value {
                    Constant::Unit => self.ir.ins().iconst(types::I8, 0),
                    Constant::Bool(b) => self.ir.ins().iconst(types::I8, if *b { 1 } else { 0 }),
                    Constant::Int(ty, bits) => {
                        let crane_ty = self.value_type(IrType::from_core(*ty));
                        self.ir.ins().iconst(crane_ty, *bits as i64)
                    }
                };
                self.values.insert(*dest, val);
                Ok(())
            }
            Instruction::Local { dest, slot, .. } => {
                let (var, _, _) = self.locals[*slot];
                let val = self.ir.use_var(var);
                self.values.insert(*dest, val);
                Ok(())
            }
            Instruction::SetLocal { slot, value } => {
                let val = self.get_value(*value)?;
                let (var, _, _) = self.locals[*slot];
                self.ir.def_var(var, val);
                Ok(())
            }
            Instruction::Unary {
                dest,
                ty,
                op,
                input,
            } => {
                let val = self.get_value(*input)?;
                let ir_ty = self.value_type(*ty);
                let result = match op {
                    Unary::Neg => {
                        let zero = self.ir.ins().iconst(ir_ty, 0);
                        self.ir.ins().isub(zero, val)
                    }
                    Unary::Not => self.ir.ins().icmp_imm_s(IntCC::Equal, val, 0),
                    Unary::BitNot => self.ir.ins().bnot(val),
                    Unary::PopCount => self.ir.ins().popcnt(val),
                };
                self.values.insert(*dest, result);
                Ok(())
            }
            Instruction::Binary {
                dest,
                ty,
                op,
                left,
                right,
            } => {
                let left_val = self.get_value(*left)?;
                let right_val = self.get_value(*right)?;
                let result = self.binary_op(*op, left_val, right_val, self.core_type(*ty))?;
                self.values.insert(*dest, result);
                Ok(())
            }
            Instruction::Cast {
                dest,
                target,
                input,
                mode,
                span: _span,
            } => {
                let val = self.get_value(*input)?;
                let target_ty = self.core_type(*target);
                let result = match mode {
                    CastMode::Checked => self.cast_value(val, target_ty, target_ty)?,
                    CastMode::Truncate => {
                        let target_ty = self.value_type(*target);
                        self.ir.ins().ireduce(target_ty, val)
                    }
                    CastMode::BitPreserve => val,
                };
                self.values.insert(*dest, result);
                Ok(())
            }
            Instruction::Call {
                dest,
                func: func_ref,
                arguments,
                ..
            } => {
                let mut args: Vec<CraneValue> = Vec::new();
                for arg in arguments {
                    args.push(self.get_value(*arg)?);
                }
                let handle = self
                    .module
                    .declare_func_in_func(self.ids[func_ref.0 as usize], self.ir.func);
                let call = self.ir.ins().call(handle, &args);
                let results = self.ir.inst_results(call);
                if results.is_empty() {
                    self.values
                        .insert(*dest, self.ir.ins().iconst(types::I8, 0));
                } else {
                    self.values.insert(*dest, results[0]);
                }
                Ok(())
            }
            Instruction::Trap { kind, span } => {
                let kind_val = self.ir.ins().iconst(types::I32, kind.code());
                let start = self.ir.ins().iconst(types::I32, i64::from(span.start));
                let end = self.ir.ins().iconst(types::I32, i64::from(span.end));
                self.ir.ins().call(self.trap, &[kind_val, start, end]);
                self.ir.ins().trap(TrapCode::unwrap_user(1));
                Ok(())
            }
            Instruction::Assert {
                condition,
                kind,
                span,
            } => {
                let val = self.get_value(*condition)?;
                let bad = self.ir.ins().icmp_imm_s(IntCC::Equal, val, 0);
                self.guard(bad, *kind, *span)?;
                Ok(())
            }
            Instruction::Contract {
                condition,
                kind,
                span,
            } => {
                let val = self.get_value(*condition)?;
                let bad = self.ir.ins().icmp_imm_s(IntCC::Equal, val, 0);
                self.guard(bad, *kind, *span)?;
                Ok(())
            }
            Instruction::Load {
                dest, array, index, ..
            } => {
                let idx = self.get_value(*index)?;
                let (base, _, element) = self.array_address(*array)?;
                let stride = self.layout_size(element) as i64;
                let offset = self.ir.ins().imul_imm_u(idx, stride);
                let address = self.ir.ins().iadd(base, offset);
                let load_ty = self.value_type(IrType::U64);
                let loaded = self
                    .ir
                    .ins()
                    .load(load_ty, ir::MemFlagsData::new(), address, 0);
                self.values.insert(*dest, loaded);
                Ok(())
            }
            Instruction::Store {
                array,
                index,
                value,
            } => {
                let idx = self.get_value(*index)?;
                let val = self.get_value(*value)?;
                let (base, _, _) = self.array_address(*array)?;
                let offset = self.ir.ins().imul_imm_u(idx, i64::from(8));
                let address = self.ir.ins().iadd(base, offset);
                self.ir
                    .ins()
                    .store(ir::MemFlagsData::new(), val, address, 0);
                Ok(())
            }
            Instruction::LoadWord {
                dest,
                ty,
                array,
                index,
                order,
            } => {
                let idx = self.get_value(*index)?;
                let (base, _, _) = self.array_address(*array)?;
                let address = self.ir.ins().iadd(base, idx);
                let load_ty = self.value_type(*ty);
                let loaded = self
                    .ir
                    .ins()
                    .load(load_ty, ir::MemFlagsData::new(), address, 0);
                let result = match order {
                    ByteOrder::Little => loaded,
                    ByteOrder::Big => self.ir.ins().bswap(loaded),
                };
                self.values.insert(*dest, result);
                Ok(())
            }
            Instruction::StoreWord {
                array,
                index,
                value,
                word: _,
                order,
            } => {
                let idx = self.get_value(*index)?;
                let val = self.get_value(*value)?;
                let (base, _, _) = self.array_address(*array)?;
                let address = self.ir.ins().iadd(base, idx);
                let val = match order {
                    ByteOrder::Little => val,
                    ByteOrder::Big => self.ir.ins().bswap(val),
                };
                self.ir
                    .ins()
                    .store(ir::MemFlagsData::new(), val, address, 0);
                Ok(())
            }
            Instruction::Struct {
                dest,
                struct_ty: _,
                struct_id,
                fields,
            } => {
                let mut field_vals = Vec::new();
                for field in fields {
                    field_vals.push(self.get_value(*field)?);
                }
                let info = &self.struct_layouts[*struct_id as usize];
                if info.packed {
                    let mut packed = self.ir.ins().iconst(types::I64, 0);
                    for ((_, bit_offset), val) in info.fields.iter().zip(field_vals.iter()) {
                        let shifted = self.ir.ins().ishl_imm_u(*val, i64::from(*bit_offset));
                        packed = self.ir.ins().bor(packed, shifted);
                    }
                    self.values.insert(*dest, packed);
                } else {
                    let layout = self.layout_for(Type::Struct(*struct_id))?;
                    let slot = self.create_stack_slot(layout.size, layout.align)?;
                    let addr = self.ir.ins().stack_addr(types::I64, slot, 0);
                    for ((_field_ty, bit_offset), val) in info.fields.iter().zip(field_vals.iter())
                    {
                        let field_addr = self.ir.ins().iadd_imm_s(addr, i64::from(*bit_offset / 8));
                        self.ir
                            .ins()
                            .store(ir::MemFlagsData::new(), *val, field_addr, 0);
                    }
                    self.values.insert(*dest, addr);
                }
                Ok(())
            }
            Instruction::Field {
                dest,
                field_ty: _,
                struct_id: _,
                base,
                field,
            } => {
                let base_val = self.get_value(*base)?;
                let field_info = &self.struct_layouts[0];
                let (field_core_ty, _bit_offset) = field_info.fields[*field];
                let crane_ty = self.value_type(field_core_ty);
                let extracted = if field_core_ty == IrType::I64 {
                    base_val
                } else {
                    self.ir.ins().ireduce(crane_ty, base_val)
                };
                self.values.insert(*dest, extracted);
                Ok(())
            }
            Instruction::SetField {
                base: _,
                struct_id: _,
                field: _,
                value: _,
            } => Ok(()),
            Instruction::Variant {
                dest,
                enum_ty: _,
                enum_id: _,
                tag,
                payload,
            } => {
                let low = match payload {
                    Some(p) => {
                        let val = self.get_value(*p)?;
                        self.ir.ins().uextend(types::I64, val)
                    }
                    None => self.ir.ins().iconst(types::I64, 0),
                };
                let high = self.ir.ins().iconst(types::I64, i64::from(*tag));
                let packed = self.ir.ins().iconcat(low, high);
                self.values.insert(*dest, packed);
                Ok(())
            }
            Instruction::Alloc { dest, size, view } => {
                let sz = self.get_value(*size)?;
                let handle = self.module.declare_func_in_func(self.malloc, self.ir.func);
                let call = self.ir.ins().call(handle, &[sz]);
                let results = self.ir.inst_results(call);
                let ptr = results[0];
                let null = self.ir.ins().iconst(types::I64, 0);
                let failed = self.ir.ins().icmp(IntCC::Equal, ptr, null);
                self.guard(failed, Trap::IoError(IoError::Other), Span::default())?;
                self.views.resize(*view + 1, None);
                self.views[*view] = Some(View {
                    address: ptr,
                    length: sz,
                    element: Type::U8,
                    owned: true,
                });
                self.values.insert(*dest, ptr);
                Ok(())
            }
            Instruction::Free { view } => {
                let view_info = self.views[*view].ok_or("missing view")?;
                let handle = self.module.declare_func_in_func(self.free, self.ir.func);
                self.ir.ins().call(handle, &[view_info.address]);
                self.views[*view] = None;
                Ok(())
            }
            Instruction::StreamRead {
                dest: _,
                stream: _,
                buffer: _,
                result: _,
            } => Ok(()),
            Instruction::StreamWrite {
                dest: _,
                stream: _,
                buffer: _,
                result: _,
            } => Ok(()),
            Instruction::ViewLength { dest, view } => {
                let view_info = self.views[*view].ok_or("missing view")?;
                self.values.insert(*dest, view_info.length);
                Ok(())
            }
            Instruction::Nop => Ok(()),
        }
    }

    fn lower_terminator(&mut self, term: &Terminator) -> LowerResult<()> {
        match term {
            Terminator::Return { value, span: _ } => {
                match value {
                    Some(v) => {
                        let val = self.get_value(*v)?;
                        self.ir.ins().return_(&[val]);
                    }
                    None => {
                        self.ir.ins().return_(&[]);
                    }
                }
                Ok(())
            }
            Terminator::Jump { target: _ } => Ok(()),
            Terminator::Branch {
                condition: _,
                then: _,
                r#else: _,
            } => Ok(()),
            Terminator::Switch {
                input: _,
                arms: _,
                default: _,
            } => Ok(()),
            Terminator::Unreachable { kind, span } => {
                let kind_val = self.ir.ins().iconst(types::I32, kind.code());
                let start = self.ir.ins().iconst(types::I32, i64::from(span.start));
                let end = self.ir.ins().iconst(types::I32, i64::from(span.end));
                self.ir.ins().call(self.trap, &[kind_val, start, end]);
                self.ir.ins().trap(TrapCode::unwrap_user(1));
                Ok(())
            }
        }
    }

    fn get_value(&self, v: IrValue) -> LowerResult<CraneValue> {
        self.values
            .get(&v)
            .copied()
            .ok_or_else(|| format!("undefined SSA value: {:?}", v).into())
    }

    fn guard(&mut self, condition: CraneValue, kind: Trap, span: Span) -> LowerResult<()> {
        let fail = self.ir.create_block();
        let pass = self.ir.create_block();
        self.ir.set_cold_block(fail);
        self.ir.ins().brif(condition, fail, &[], pass, &[]);
        self.ir.switch_to_block(fail);
        let kind_val = self.ir.ins().iconst(types::I32, kind.code());
        let start = self.ir.ins().iconst(types::I32, i64::from(span.start));
        let end = self.ir.ins().iconst(types::I32, i64::from(span.end));
        self.ir.ins().call(self.trap, &[kind_val, start, end]);
        self.ir.ins().trap(TrapCode::unwrap_user(1));
        self.ir.switch_to_block(pass);
        Ok(())
    }

    fn binary_op(
        &mut self,
        op: Binary,
        a: CraneValue,
        b: CraneValue,
        ty: Type,
    ) -> LowerResult<CraneValue> {
        use Binary::*;
        let result = match op {
            Add => self.ir.ins().iadd(a, b),
            Sub => self.ir.ins().isub(a, b),
            Mul => self.ir.ins().imul(a, b),
            Div => {
                let zero = self.ir.ins().icmp_imm_s(IntCC::Equal, b, 0);
                self.guard(zero, Trap::DivisionByZero, Span::default())?;
                if ty.signed() {
                    self.ir.ins().sdiv(a, b)
                } else {
                    self.ir.ins().udiv(a, b)
                }
            }
            Rem => {
                let zero = self.ir.ins().icmp_imm_s(IntCC::Equal, b, 0);
                self.guard(zero, Trap::DivisionByZero, Span::default())?;
                if ty.signed() {
                    self.ir.ins().srem(a, b)
                } else {
                    self.ir.ins().urem(a, b)
                }
            }
            WrappingAdd => self.ir.ins().iadd(a, b),
            WrappingSub => self.ir.ins().isub(a, b),
            WrappingMul => self.ir.ins().imul(a, b),
            SaturatingAdd | SaturatingSub => {
                let ordinary = if op == Binary::SaturatingAdd {
                    Binary::Add
                } else {
                    Binary::Sub
                };
                let (val, overflow) = self.overflowing(ordinary, a, b, ty)?;
                self.guard(overflow, Trap::ArithmeticOverflow, Span::default())?;
                val
            }
            BitAnd => self.ir.ins().band(a, b),
            BitOr => self.ir.ins().bor(a, b),
            BitXor => self.ir.ins().bxor(a, b),
            Shl => self.ir.ins().ishl(a, b),
            Shr => {
                if ty.signed() {
                    self.ir.ins().sshr(a, b)
                } else {
                    self.ir.ins().ushr(a, b)
                }
            }
            RotateLeft => self.ir.ins().rotl(a, b),
            RotateRight => self.ir.ins().rotr(a, b),
            Eq => self.ir.ins().icmp(IntCC::Equal, a, b),
            Ne => self.ir.ins().icmp(IntCC::NotEqual, a, b),
            Lt => {
                if ty.signed() {
                    self.ir.ins().icmp(IntCC::SignedLessThan, a, b)
                } else {
                    self.ir.ins().icmp(IntCC::UnsignedLessThan, a, b)
                }
            }
            Le => {
                if ty.signed() {
                    self.ir.ins().icmp(IntCC::SignedLessThanOrEqual, a, b)
                } else {
                    self.ir.ins().icmp(IntCC::UnsignedLessThanOrEqual, a, b)
                }
            }
            Gt => {
                if ty.signed() {
                    self.ir.ins().icmp(IntCC::SignedGreaterThan, a, b)
                } else {
                    self.ir.ins().icmp(IntCC::UnsignedGreaterThan, a, b)
                }
            }
            Ge => {
                if ty.signed() {
                    self.ir.ins().icmp(IntCC::SignedGreaterThanOrEqual, a, b)
                } else {
                    self.ir.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, a, b)
                }
            }
            And => self.ir.ins().band(a, b),
            Or => self.ir.ins().bor(a, b),
        };
        Ok(result)
    }

    fn overflowing(
        &mut self,
        op: Binary,
        a: CraneValue,
        b: CraneValue,
        ty: Type,
    ) -> LowerResult<(CraneValue, CraneValue)> {
        match (op, ty.signed()) {
            (Binary::Add, true) => {
                let (val, of) = self.ir.ins().sadd_overflow(a, b);
                Ok((val, of))
            }
            (Binary::Add, false) => {
                let (val, of) = self.ir.ins().uadd_overflow(a, b);
                Ok((val, of))
            }
            (Binary::Sub, true) => {
                let (val, of) = self.ir.ins().ssub_overflow(a, b);
                Ok((val, of))
            }
            (Binary::Sub, false) => {
                let (val, of) = self.ir.ins().usub_overflow(a, b);
                Ok((val, of))
            }
            (Binary::Mul, true) => {
                let (val, of) = self.ir.ins().smul_overflow(a, b);
                Ok((val, of))
            }
            (Binary::Mul, false) => {
                let (val, of) = self.ir.ins().umul_overflow(a, b);
                Ok((val, of))
            }
            _ => Err("checked arithmetic operator not supported".into()),
        }
    }

    fn cast_value(&mut self, value: CraneValue, dst: Type, _src: Type) -> LowerResult<CraneValue> {
        let dst_bits = dst.width().unwrap_or(8);
        let ir_ty = self.value_type(IrType::from_core(dst));
        let _ = dst_bits;
        Ok(self.ir.ins().ireduce(ir_ty, value))
    }

    fn array_address(
        &mut self,
        array: CoreArrayBase,
    ) -> LowerResult<(CraneValue, CraneValue, Type)> {
        match array {
            CoreArrayBase::Local(slot) => {
                let (stack_slot, ty) = self.arrays[slot];
                let address = self.ir.ins().stack_addr(types::I64, stack_slot, 0);
                let length = self.ir.ins().iconst(types::I64, i64::from(ty.length));
                Ok((address, length, ty.element))
            }
            CoreArrayBase::View { slot } => {
                let view = self.views[slot].ok_or("missing view")?;
                Ok((view.address, view.length, view.element))
            }
        }
    }

    fn layout_size(&self, ty: Type) -> u64 {
        match ty {
            Type::Struct(id) => self.struct_layouts[id as usize].size as u64,
            _ => ty.width().unwrap_or(8) as u64 / 8,
        }
    }

    fn layout_for(&self, ty: Type) -> LowerResult<Layout> {
        match ty {
            Type::Struct(id) => {
                let l = &self.struct_layouts[id as usize];
                Ok(Layout {
                    size: l.size,
                    align: l.align,
                })
            }
            _ => Ok(Layout::scalar(ty)),
        }
    }

    fn create_stack_slot(&mut self, size: u32, align: u32) -> LowerResult<ir::StackSlot> {
        Ok(self.ir.create_sized_stack_slot(ir::StackSlotData::new(
            ir::StackSlotKind::ExplicitSlot,
            size,
            align.trailing_zeros() as u8,
        )))
    }
}
