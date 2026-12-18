//! Map typed Segel IR operations to Cranelift instructions.

use cranelift_codegen::ir::{
    Block, FuncRef, InstBuilder, MemFlagsData, StackSlot, StackSlotData, StackSlotKind, TrapCode,
    Type as ClType, Value,
    condcodes::{FloatCC, IntCC},
    types,
};
use cranelift_frontend::{FunctionBuilder, Variable};
use cranelift_module::{FuncId, Module};
use cranelift_object::ObjectModule;
use segel_core::{
    Binary, ByteOrder, ENUM_PAYLOAD_OFFSET, Layout, Parameter, Span, StructType, Trap, Type, Unary,
};
use segel_ir::{
    ALLOCATION_FAILURE, Instruction, IrFunction, MemoryBase, Module as IrModule, OverflowOp,
    StructBase, Terminator, Value as Register, ValueType,
    scalar::{ArithmeticCondition, arithmetic_checks},
};
use std::collections::HashMap;

use crate::lower::ir_type;

// Locals and packed fields keep raw bits. Scalar calls use the platform FP registers.
pub(crate) fn abi_type(ty: Type) -> ClType {
    match ty {
        Type::F32 => types::F32,
        Type::F64 => types::F64,
        _ => ir_type(ty),
    }
}

pub(crate) struct Runtime {
    pub streams: [Option<FuncId>; 2],
    pub allocator: [FuncId; 2],
    pub application: Option<FuncId>,
}

struct Emitter<'a, 'm> {
    builder: FunctionBuilder<'a>,
    module: &'m mut ObjectModule,
    ids: &'m [Option<FuncId>],
    trap: FuncRef,
    compare: FuncRef,
    runtime: Runtime,
    function: &'m IrFunction,
    ir: &'m IrModule,
    blocks: Vec<Block>,
    values: Vec<Option<Value>>,
    lengths: Vec<Option<Value>>,
    observed_bits: Vec<bool>,
    owners: HashMap<Register, (Variable, Value)>,
    locals: Vec<Local>,
    arrays: Vec<StackSlot>,
}

#[derive(Clone, Copy)]
enum Local {
    Register(Variable),
    Memory(StackSlot),
}

fn stack_slot(builder: &mut FunctionBuilder<'_>, layout: Layout) -> StackSlot {
    builder.create_sized_stack_slot(StackSlotData::new(
        StackSlotKind::ExplicitSlot,
        layout.size.max(1),
        layout.align.trailing_zeros() as u8,
    ))
}

pub(crate) fn lower(
    mut builder: FunctionBuilder<'_>,
    module: &mut ObjectModule,
    ids: &[Option<FuncId>],
    [trap, compare]: [FuncRef; 2],
    runtime: Runtime,
    function: &IrFunction,
    ir: &IrModule,
) {
    let blocks: Vec<_> = function
        .blocks
        .iter()
        .map(|_| builder.create_block())
        .collect();
    let entry = blocks[0];
    builder.append_block_params_for_function_params(entry);
    let mut values = vec![None; function.values.len()];
    let mut lengths = if function
        .values
        .iter()
        .any(|value| matches!(value, ValueType::View(_)))
    {
        vec![None; function.values.len()]
    } else {
        Vec::new()
    };
    builder.switch_to_block(entry);
    let return_ptr = ir
        .indirect_layout(function.result)
        .map(|_| builder.block_params(entry)[0]);
    let mut param_slot = usize::from(return_ptr.is_some());
    for (slot, parameter) in function.parameters.iter().enumerate() {
        if matches!(parameter, Parameter::Stream(_)) {
            continue;
        }
        let first = builder.block_params(entry)[param_slot];
        param_slot += 1;
        values[slot] = Some(match parameter {
            Parameter::Scalar(ty) if ir.is_inline_enum(*ty) => {
                let tag = builder.block_params(entry)[param_slot];
                param_slot += 1;
                builder.ins().iconcat(first, tag)
            }
            Parameter::View(_) => {
                lengths[slot] = Some(builder.block_params(entry)[param_slot]);
                param_slot += 1;
                first
            }
            Parameter::Scalar(ty) if ty.is_float() => {
                builder
                    .ins()
                    .bitcast(ir_type(*ty), MemFlagsData::new(), first)
            }
            _ => first,
        });
    }
    let locals = function
        .locals
        .iter()
        .map(|&ty| {
            if ir.indirect_layout(ty).is_some() {
                Local::Memory(stack_slot(&mut builder, ir.storage_layout(ty)))
            } else {
                Local::Register(builder.declare_var(ir_type(ty)))
            }
        })
        .collect();
    let arrays = function
        .arrays
        .iter()
        .map(|array| {
            let mut layout = ir.storage_layout(array.element);
            layout.size *= array.length;
            stack_slot(&mut builder, layout)
        })
        .collect();
    let mut emitter = Emitter {
        builder,
        module,
        ids,
        trap,
        compare,
        runtime,
        function,
        ir,
        blocks,
        values,
        lengths,
        observed_bits: crate::float::observed_bits(function),
        owners: HashMap::new(),
        locals,
        arrays,
    };
    emitter.builder.seal_block(entry);
    for (index, block) in function.blocks.iter().enumerate() {
        if index != 0 {
            emitter.builder.switch_to_block(emitter.blocks[index]);
        }
        if let Some(destination) = return_ptr
            && let Some(constructor) = block.returned_constructor()
        {
            for instruction in &block.instructions[..block.instructions.len() - 1] {
                emitter.instruction(instruction);
            }
            match *constructor {
                Instruction::PackStruct { dest, ref fields } => {
                    emitter.pack_struct_at(dest, fields, destination)
                }
                Instruction::PackVariant { dest, tag, payload } => {
                    emitter.wide_variant_at(emitter.ty(dest), tag, payload, destination)
                }
                _ => unreachable!("verified return constructor"),
            }
            emitter.builder.ins().return_(&[]);
            continue;
        }
        for instruction in &block.instructions {
            emitter.instruction(instruction);
        }
        match block.terminator {
            Terminator::Return { value } => {
                let value = emitter.get(value);
                if let Some(destination) = return_ptr {
                    emitter.copy_aggregate(function.result, destination, value);
                    emitter.builder.ins().return_(&[]);
                } else if ir.is_inline_enum(function.result) {
                    let (payload, tag) = emitter.builder.ins().isplit(value);
                    emitter.builder.ins().return_(&[payload, tag]);
                } else {
                    let value = if function.result.is_float() {
                        emitter.as_float(function.result, value)
                    } else {
                        value
                    };
                    emitter.builder.ins().return_(&[value]);
                }
            }
            Terminator::Jump { target } => {
                emitter
                    .builder
                    .ins()
                    .jump(emitter.blocks[target.0 as usize], &[]);
            }
            Terminator::Branch { condition, yes, no } => {
                let condition = emitter.get(condition);
                emitter.builder.ins().brif(
                    condition,
                    emitter.blocks[yes.0 as usize],
                    &[],
                    emitter.blocks[no.0 as usize],
                    &[],
                );
            }
        }
    }
    emitter.builder.seal_all_blocks();
    emitter.builder.finalize(emitter.module.target_config());
}

impl Emitter<'_, '_> {
    fn get(&self, value: Register) -> Value {
        self.values[value.0 as usize].expect("verified dominating definition")
    }

    fn set(&mut self, dest: Register, value: Value) {
        self.values[dest.0 as usize] = Some(value);
    }

    fn ty(&self, value: Register) -> Type {
        match self.function.values[value.0 as usize] {
            ValueType::Scalar(ty) => ty,
            ValueType::Address(view) | ValueType::View(view) => view.element,
            ValueType::Capability(_) => unreachable!("erased capability"),
        }
    }

    fn fields(&self, register: Register) -> &StructType {
        self.ir
            .struct_type(self.ty(register))
            .expect("verified layout")
    }

    fn allocate_aggregate(&mut self, ty: Type) -> Value {
        let slot = stack_slot(&mut self.builder, self.ir.storage_layout(ty));
        self.builder.ins().stack_addr(types::I64, slot, 0)
    }

    fn clear_at(&mut self, ty: Type, destination: Value) {
        let layout = self.ir.storage_layout(ty);
        self.builder.emit_small_memset(
            self.module.target_config(),
            destination,
            0,
            layout.size.into(),
            layout.align as u8,
            MemFlagsData::new(),
        );
    }

    fn pack_struct_at(&mut self, dest: Register, fields: &[Register], destination: Value) {
        self.clear_at(self.ty(dest), destination);
        for (index, &value) in fields.iter().enumerate() {
            let field = &self.fields(dest).fields[index];
            let ty = field.ty;
            let address = self.field_address(destination, field.offset);
            self.store_at(ty, self.get(value), address, ByteOrder::Little);
        }
    }

    fn copy_aggregate(&mut self, ty: Type, destination: Value, source: Value) {
        if let Some(parts) = self.ir.small_padded_copy(ty) {
            let mut loaded = Vec::with_capacity(parts.len());
            for (offset, size) in parts {
                let ty = match size {
                    1 => types::I8,
                    2 => types::I16,
                    4 => types::I32,
                    8 => types::I64,
                    _ => unreachable!("verified copy width"),
                };
                let value = self
                    .builder
                    .ins()
                    .load(ty, MemFlagsData::new(), source, offset as i32);
                loaded.push((offset, value));
            }
            for (offset, value) in loaded {
                self.builder
                    .ins()
                    .store(MemFlagsData::new(), value, destination, offset as i32);
            }
            return;
        }
        let layout = self.ir.storage_layout(ty);
        let align = layout.align as u8;
        self.builder.emit_small_memory_copy(
            self.module.target_config(),
            destination,
            source,
            u64::from(layout.size),
            align,
            align,
            true,
            MemFlagsData::new(),
        );
    }

    fn tag(&mut self, ty: Type, value: Value) -> Value {
        if self.ir.is_inline_enum(ty) {
            self.builder.ins().isplit(value).1
        } else {
            self.builder
                .ins()
                .load(types::I64, MemFlagsData::new(), value, 0)
        }
    }

    fn wide_variant_at(&mut self, ty: Type, tag: u32, payload: Option<Register>, address: Value) {
        self.clear_at(ty, address);
        let bits = self.builder.ins().iconst(types::I64, i64::from(tag));
        self.builder
            .ins()
            .store(MemFlagsData::new(), bits, address, 0);
        if let Some(value) = payload {
            let offset = self.field_address(address, ENUM_PAYLOAD_OFFSET);
            self.store_at(self.ty(value), self.get(value), offset, ByteOrder::Little);
        }
    }

    fn project_wide_variant(&mut self, ty: Type, input: Value, matches: Option<Value>) -> Value {
        let source = self.field_address(input, ENUM_PAYLOAD_OFFSET);
        if self.ir.indirect_layout(ty).is_some() {
            let Some(matches) = matches else {
                return self.snapshot(ty, source);
            };
            let destination = self.allocate_aggregate(ty);
            let active = self.builder.create_block();
            let inactive = self.builder.create_block();
            let done = self.builder.create_block();
            self.builder.ins().brif(matches, active, &[], inactive, &[]);
            self.builder.switch_to_block(active);
            self.copy_aggregate(ty, destination, source);
            self.builder.ins().jump(done, &[]);
            self.builder.switch_to_block(inactive);
            self.clear_at(ty, destination);
            self.builder.ins().jump(done, &[]);
            self.builder.switch_to_block(done);
            destination
        } else if self.ir.is_inline_enum(ty) {
            let payload = self
                .builder
                .ins()
                .load(types::I64, MemFlagsData::new(), source, 0);
            let tag = self
                .builder
                .ins()
                .load(types::I64, MemFlagsData::new(), source, 8);
            let (payload, tag) = if let Some(matches) = matches {
                let zero = self.builder.ins().iconst(types::I64, 0);
                (
                    self.builder.ins().select(matches, payload, zero),
                    self.builder.ins().select(matches, tag, zero),
                )
            } else {
                (payload, tag)
            };
            self.builder.ins().iconcat(payload, tag)
        } else {
            let bits = self.load_bits(ty, source, ByteOrder::Little);
            if let Some(matches) = matches {
                let zero = self.builder.ins().iconst(ir_type(ty), 0);
                self.builder.ins().select(matches, bits, zero)
            } else {
                bits
            }
        }
    }

    fn snapshot(&mut self, ty: Type, source: Value) -> Value {
        let destination = self.allocate_aggregate(ty);
        self.copy_aggregate(ty, destination, source);
        destination
    }

    fn load_bits(&mut self, ty: Type, address: Value, order: ByteOrder) -> Value {
        if self.ir.is_inline_enum(ty) {
            let payload = self
                .builder
                .ins()
                .load(types::I64, MemFlagsData::new(), address, 0);
            let tag = self
                .builder
                .ins()
                .load(types::I64, MemFlagsData::new(), address, 8);
            return self.builder.ins().iconcat(payload, tag);
        }
        let storage = self.storage_type(ty);
        let bits = self
            .builder
            .ins()
            .load(storage, MemFlagsData::new(), address, 0);
        let bits = self.byte_order(storage, order, bits);
        let register = ir_type(ty);
        if storage == register {
            bits
        } else {
            self.builder.ins().uextend(register, bits)
        }
    }

    fn store_at(&mut self, ty: Type, value: Value, address: Value, order: ByteOrder) {
        if self.ir.indirect_layout(ty).is_some() {
            self.copy_aggregate(ty, address, value);
        } else if self.ir.is_inline_enum(ty) {
            let (payload, tag) = self.builder.ins().isplit(value);
            self.builder
                .ins()
                .store(MemFlagsData::new(), payload, address, 0);
            self.builder
                .ins()
                .store(MemFlagsData::new(), tag, address, 8);
        } else {
            let bits = self.storage_value(value, ty);
            let bits = self.byte_order(self.storage_type(ty), order, bits);
            self.builder
                .ins()
                .store(MemFlagsData::new(), bits, address, 0);
        }
    }

    fn field_address(&mut self, base: Value, offset: u32) -> Value {
        if offset == 0 {
            base
        } else {
            self.builder.ins().iadd_imm_u(base, i64::from(offset))
        }
    }

    fn field_place(&mut self, base: StructBase, path: &[usize]) -> (Type, Value) {
        let (ty, address) = match base {
            StructBase::Local(slot) => {
                let Local::Memory(storage) = self.locals[slot] else {
                    unreachable!("verified struct local");
                };
                (
                    self.function.locals[slot],
                    self.builder.ins().stack_addr(types::I64, storage, 0),
                )
            }
            StructBase::Address(address) => (self.ty(address), self.get(address)),
        };
        let (ty, offset) = self.ir.field_path(ty, path).expect("verified field");
        (ty, self.field_address(address, offset))
    }

    fn storage_type(&self, ty: Type) -> ClType {
        ClType::int(self.ir.storage_size(ty) as u16 * 8).expect("verified storage width")
    }

    fn storage_value(&mut self, value: Value, ty: Type) -> Value {
        let width = self.storage_type(ty);
        if self.builder.func.dfg.value_type(value) == width {
            value
        } else {
            self.builder.ins().ireduce(width, value)
        }
    }

    fn packed_field(&mut self, value: Register, shift: u32, ty: Type) -> Value {
        let value = self.get(value);
        let bits = if ir_type(ty) == types::I64 {
            value
        } else {
            self.builder.ins().uextend(types::I64, value)
        };
        if shift == 0 {
            bits
        } else {
            self.builder.ins().ishl_imm_u(bits, i64::from(shift))
        }
    }

    fn extract_packed(&mut self, bits: Value, shift: u32, ty: Type) -> Value {
        let bits = self.builder.ins().ushr_imm_u(bits, i64::from(shift));
        let width = ir_type(ty);
        if width == types::I64 {
            bits
        } else {
            self.builder.ins().ireduce(width, bits)
        }
    }

    fn replace_packed(
        &mut self,
        bits: Value,
        value: Register,
        shift: u32,
        mask: u64,
        ty: Type,
    ) -> Value {
        let value = self.packed_field(value, shift, ty);
        let retained = self.builder.ins().band_imm_u(bits, !(mask << shift) as i64);
        self.builder.ins().bor(retained, value)
    }

    fn memory(&mut self, base: MemoryBase) -> (Value, Value, u32) {
        match base {
            MemoryBase::Array(slot) => {
                let layout = self.function.arrays[slot];
                let address = self
                    .builder
                    .ins()
                    .stack_addr(types::I64, self.arrays[slot], 0);
                let length = self
                    .builder
                    .ins()
                    .iconst(types::I64, i64::from(layout.length));
                (address, length, layout.stride(self.ir))
            }
            MemoryBase::View(view) => (
                self.get(view),
                self.lengths[view.0 as usize].expect("verified view length"),
                self.ir.storage_size(self.ty(view)),
            ),
        }
    }

    fn index_fits(&mut self, index: Value, length: Value, elements: i64) -> Value {
        if elements == 1 {
            self.builder
                .ins()
                .icmp(IntCC::UnsignedLessThan, index, length)
        } else {
            let long_enough =
                self.builder
                    .ins()
                    .icmp_imm_u(IntCC::UnsignedGreaterThanOrEqual, length, elements);
            let limit = self.builder.ins().iadd_imm_s(length, -elements);
            let in_range = self
                .builder
                .ins()
                .icmp(IntCC::UnsignedLessThanOrEqual, index, limit);
            self.builder.ins().band(long_enough, in_range)
        }
    }

    fn guard(&mut self, condition: Value, kind: Trap, span: Span) {
        let span = span.shifted(self.function.span_offset.unwrap_or_default());
        let pass = self.builder.create_block();
        let fail = self.builder.create_block();
        self.builder.set_cold_block(fail);
        self.builder.ins().brif(condition, pass, &[], fail, &[]);
        self.builder.switch_to_block(fail);
        self.builder.seal_block(fail);
        let kind = self.builder.ins().iconst(types::I32, kind.code());
        let start = self.builder.ins().iconst(types::I32, i64::from(span.start));
        let end = self.builder.ins().iconst(types::I32, i64::from(span.end));
        self.builder.ins().call(self.trap, &[kind, start, end]);
        self.builder.ins().trap(TrapCode::unwrap_user(1));
        self.builder.switch_to_block(pass);
        self.builder.seal_block(pass);
    }

    fn arithmetic_condition(&mut self, condition: ArithmeticCondition<Register>) -> Value {
        match condition {
            ArithmeticCondition::Nonzero(value) => {
                let value = self.get(value);
                self.builder.ins().icmp_imm_u(IntCC::NotEqual, value, 0)
            }
            ArithmeticCondition::EitherDifferent((left, min), (right, neg_one)) => {
                let ty = ir_type(self.ty(left));
                let (left, right) = (self.get(left), self.get(right));
                let min = self.builder.ins().iconst(ty, min as i64);
                let neg_one = self.builder.ins().iconst(ty, neg_one as i64);
                let left_ok = self.builder.ins().icmp(IntCC::NotEqual, left, min);
                let right_ok = self.builder.ins().icmp(IntCC::NotEqual, right, neg_one);
                self.builder.ins().bor(left_ok, right_ok)
            }
            ArithmeticCondition::Below(value, limit) => {
                let value = self.get(value);
                self.builder
                    .ins()
                    .icmp_imm_u(IntCC::UnsignedLessThan, value, limit as i64)
            }
        }
    }

    fn box_view(&mut self, pointer: Value, element: segel_core::BoxElement) -> (Value, Value) {
        if element.is_slice() {
            let length = self
                .builder
                .ins()
                .load(types::I64, MemFlagsData::new(), pointer, 0);
            let data = self
                .builder
                .ins()
                .iadd_imm_u(pointer, element.header() as i64);
            (data, length)
        } else {
            (pointer, self.builder.ins().iconst(types::I64, 1))
        }
    }

    fn box_bytes(&mut self, length: Value, element: segel_core::BoxElement) -> Value {
        let stride = i64::from(self.ir.storage_size(element.ty()));
        let content = self.builder.ins().imul_imm_u(length, stride);
        self.builder
            .ins()
            .iadd_imm_u(content, element.header() as i64)
    }

    fn release_box(&mut self, pointer: Value, ty: Type) {
        let Type::Boxed(element) = ty else {
            unreachable!("verified Box")
        };
        let done = if element.is_slice() {
            let release = self.builder.create_block();
            let done = self.builder.create_block();
            let active = self.builder.ins().icmp_imm_u(IntCC::NotEqual, pointer, 0);
            self.builder.ins().brif(active, release, &[], done, &[]);
            self.builder.switch_to_block(release);
            Some(done)
        } else {
            None
        };
        let (_, length) = self.box_view(pointer, element);
        let bytes = self.box_bytes(length, element);
        let handle = self
            .module
            .declare_func_in_func(self.runtime.allocator[1], self.builder.func);
        self.builder.ins().call(handle, &[pointer, bytes]);
        if let Some(done) = done {
            self.builder.ins().jump(done, &[]);
            self.builder.switch_to_block(done);
        }
    }

    fn release_at(&mut self, address: Value, ty: Type) {
        let bits = if self.ir.indirect_layout(ty).is_some() {
            address
        } else {
            self.load_bits(ty, address, ByteOrder::Little)
        };
        self.release_owned(bits, ty);
    }

    fn release_owned(&mut self, value: Value, ty: Type) {
        if self.ir.indirect_struct(ty).is_some() {
            for (offset, field) in self.ir.owning_fields(ty) {
                let address = self.field_address(value, offset);
                self.release_at(address, field);
            }
        } else if self.ir.enum_type(ty).is_some() {
            let (payload, discriminant) = if self.ir.is_inline_enum(ty) {
                self.builder.ins().isplit(value)
            } else {
                (
                    self.field_address(value, ENUM_PAYLOAD_OFFSET),
                    self.tag(ty, value),
                )
            };
            let done = self.builder.create_block();
            for (tag, field) in self.ir.owning_variants(ty) {
                let release = self.builder.create_block();
                let next = self.builder.create_block();
                let matches = self
                    .builder
                    .ins()
                    .icmp_imm_u(IntCC::Equal, discriminant, tag as i64);
                self.builder.ins().brif(matches, release, &[], next, &[]);
                self.builder.switch_to_block(release);
                if self.ir.is_inline_enum(ty) {
                    self.release_box(payload, field);
                } else {
                    self.release_at(payload, field);
                }
                self.builder.ins().jump(done, &[]);
                self.builder.switch_to_block(next);
            }
            self.builder.ins().jump(done, &[]);
            self.builder.switch_to_block(done);
        } else {
            self.release_box(value, ty);
        }
    }

    fn clear_owner_fields(&mut self, address: Value, ty: Type) {
        let zero = self.builder.ins().iconst(types::I64, 0);
        for (offset, field) in self.ir.owning_fields(ty) {
            // A moved wide enum has no active variant. Do not read or
            // clear the inactive payload, which may be uninitialized.
            let empty = if self.ir.indirect_layout(field).is_some() {
                self.builder.ins().iconst(types::I64, -1)
            } else {
                zero
            };
            self.builder
                .ins()
                .store(MemFlagsData::new(), empty, address, offset as i32);
            if self.ir.is_inline_enum(field) {
                self.builder
                    .ins()
                    .store(MemFlagsData::new(), zero, address, offset as i32 + 8);
            }
        }
    }

    fn clear_owner(&mut self, slot: Variable, ty: Type) {
        let zero = self.builder.ins().iconst(types::I64, 0);
        let empty = if self.ir.is_inline_enum(ty) {
            self.builder.ins().iconcat(zero, zero)
        } else {
            zero
        };
        self.builder.def_var(slot, empty);
    }

    fn instruction(&mut self, inst: &Instruction) {
        let (dest, result) = match *inst {
            Instruction::Constant { dest, ty, bits } => {
                (dest, self.builder.ins().iconst(ir_type(ty), bits as i64))
            }
            Instruction::ReadLocal { dest, slot } | Instruction::MoveLocal { dest, slot } => {
                let value = match self.locals[slot] {
                    Local::Register(variable) => {
                        let value = self.builder.use_var(variable);
                        if matches!(inst, Instruction::MoveLocal { .. })
                            && self.ir.needs_drop(self.ty(dest))
                        {
                            self.clear_owner(variable, self.ty(dest));
                        }
                        value
                    }
                    Local::Memory(slot) => {
                        let source = self.builder.ins().stack_addr(types::I64, slot, 0);
                        let ty = self.ty(dest);
                        let value = self.snapshot(ty, source);
                        if matches!(inst, Instruction::MoveLocal { .. }) && self.ir.needs_drop(ty) {
                            self.clear_owner_fields(source, ty);
                        }
                        value
                    }
                };
                (dest, value)
            }
            Instruction::WriteLocal { slot, value } => {
                match self.locals[slot] {
                    Local::Register(variable) => self.builder.def_var(variable, self.get(value)),
                    Local::Memory(slot) => {
                        let destination = self.builder.ins().stack_addr(types::I64, slot, 0);
                        self.copy_aggregate(self.ty(value), destination, self.get(value));
                    }
                }
                return;
            }
            Instruction::InitBoxSlot { slot } | Instruction::DropBoxSlot { slot } => {
                let ty = self.function.locals[slot];
                let drop = matches!(inst, Instruction::DropBoxSlot { .. });
                match self.locals[slot] {
                    Local::Register(variable) => {
                        if drop {
                            let bits = self.builder.use_var(variable);
                            self.release_owned(bits, ty);
                        }
                        self.clear_owner(variable, ty);
                    }
                    Local::Memory(storage) => {
                        let address = self.builder.ins().stack_addr(types::I64, storage, 0);
                        if drop {
                            self.release_owned(address, ty);
                        }
                        self.clear_owner_fields(address, ty);
                    }
                }
                return;
            }
            Instruction::DropBox { value } => {
                self.release_owned(self.get(value), self.ty(value));
                return;
            }
            Instruction::AdoptBox { dest, allocation } => {
                let (active, _) = self.owners[&allocation];
                let pointer = self.builder.use_var(active);
                if matches!(self.ty(dest), Type::Boxed(element) if element.is_slice()) {
                    let length = self.lengths[allocation.0 as usize].expect("allocation length");
                    self.builder
                        .ins()
                        .store(MemFlagsData::new(), length, pointer, 0);
                }
                let null = self.builder.ins().iconst(types::I64, 0);
                self.builder.def_var(active, null);
                (dest, pointer)
            }
            Instruction::OpenBox { dest, owner } => {
                let pointer = self.get(owner);
                let Type::Boxed(element) = self.ty(owner) else {
                    unreachable!("verified Box")
                };
                let (data, length) = self.box_view(pointer, element);
                let bytes = self.box_bytes(length, element);
                let active = self.builder.declare_var(types::I64);
                self.builder.def_var(active, pointer);
                self.owners.insert(dest, (active, bytes));
                self.lengths[dest.0 as usize] = Some(length);
                (dest, data)
            }
            Instruction::BorrowBox {
                dest,
                slot,
                ref path,
                ..
            } => {
                let (element, offset) = self
                    .ir
                    .box_field(self.function.locals[slot], path)
                    .expect("verified Box");
                let pointer = match self.locals[slot] {
                    Local::Register(variable) => self.builder.use_var(variable),
                    Local::Memory(storage) => self.builder.ins().stack_load(
                        types::I64,
                        types::I64,
                        storage,
                        offset as i32,
                    ),
                };
                let (data, length) = self.box_view(pointer, element);
                self.lengths[dest.0 as usize] = Some(length);
                (dest, data)
            }
            Instruction::EndBoxBorrow { .. } => return,
            Instruction::Unary {
                dest,
                operator,
                input,
            } => {
                let value = self.get(input);
                let result = match operator {
                    Unary::Not => self.builder.ins().icmp_imm_s(IntCC::Equal, value, 0),
                    Unary::BitNot => self.builder.ins().bnot(value),
                    Unary::PopCount => self.builder.ins().popcnt(value),
                    Unary::Neg | Unary::Abs => {
                        let ty = ir_type(self.ty(input));
                        let sign = self.builder.ins().iconst(ty, 1i64 << (ty.bits() - 1));
                        if operator == Unary::Neg {
                            self.builder.ins().bxor(value, sign)
                        } else {
                            self.builder.ins().band_not(value, sign)
                        }
                    }
                    Unary::Sqrt => {
                        let ty = self.ty(input);
                        let x = self.as_float(ty, value);
                        let y = self.builder.ins().sqrt(x);
                        self.float_result(ty, y)
                    }
                };
                (dest, result)
            }
            Instruction::Binary {
                dest,
                operator,
                left,
                right,
            } => {
                let a = self.get(left);
                let b = self.get(right);
                if self.ty(left).is_float() {
                    (dest, self.float_binary(dest, operator, self.ty(left), a, b))
                } else if let Some(layout) = self.ir.indirect_layout(self.ty(left)) {
                    let bytes = self
                        .builder
                        .ins()
                        .iconst(types::I64, i64::from(layout.size));
                    let call = self.builder.ins().call(self.compare, &[a, b, bytes]);
                    let comparison = self.builder.inst_results(call)[0];
                    let cc = if operator == Binary::Eq {
                        IntCC::Equal
                    } else {
                        IntCC::NotEqual
                    };
                    (dest, self.builder.ins().icmp_imm_s(cc, comparison, 0))
                } else if self.ir.is_inline_enum(self.ty(left)) {
                    let (a_payload, a_tag) = self.builder.ins().isplit(a);
                    let (b_payload, b_tag) = self.builder.ins().isplit(b);
                    let cc = if operator == Binary::Eq {
                        IntCC::Equal
                    } else {
                        IntCC::NotEqual
                    };
                    let payload = self.builder.ins().icmp(cc, a_payload, b_payload);
                    let tag = self.builder.ins().icmp(cc, a_tag, b_tag);
                    let result = if operator == Binary::Eq {
                        self.builder.ins().band(payload, tag)
                    } else {
                        self.builder.ins().bor(payload, tag)
                    };
                    (dest, result)
                } else {
                    (dest, self.binary(operator, self.ty(left).signed(), a, b))
                }
            }
            Instruction::CheckedBinary {
                dest,
                operator,
                left,
                right,
                span,
            } => {
                let ty = self.ty(left);
                for (condition, kind) in arithmetic_checks(operator, ty, left, right) {
                    let fits = self.arithmetic_condition(condition);
                    self.guard(fits, kind, span);
                }
                let (a, mut b) = (self.get(left), self.get(right));
                if matches!(operator, Binary::Shl | Binary::Shr) && ir_type(ty) != types::I64 {
                    b = self.builder.ins().ireduce(ir_type(ty), b);
                }
                (dest, self.binary(operator, ty.signed(), a, b))
            }
            Instruction::Overflow {
                dest,
                overflow,
                operator,
                left,
                right,
            } => {
                let a = self.get(left);
                let b = self.get(right);
                let (result, flag) = match (operator, self.ty(left).signed()) {
                    (OverflowOp::Add, true) => self.builder.ins().sadd_overflow(a, b),
                    (OverflowOp::Add, false) => self.builder.ins().uadd_overflow(a, b),
                    (OverflowOp::Sub, true) => self.builder.ins().ssub_overflow(a, b),
                    (OverflowOp::Sub, false) => self.builder.ins().usub_overflow(a, b),
                    (OverflowOp::Mul, true) => self.builder.ins().smul_overflow(a, b),
                    (OverflowOp::Mul, false) => self.builder.ins().umul_overflow(a, b),
                };
                self.set(overflow, flag);
                (dest, result)
            }
            Instruction::FloatCast {
                dest,
                target,
                input,
                bitcast,
                span,
            } => (
                dest,
                if bitcast {
                    self.get(input)
                } else {
                    self.float_cast(input, target, span)
                },
            ),
            Instruction::Convert {
                dest,
                target,
                input,
            } => {
                let src = self.ty(input);
                let value = self.get(input);
                let result = match src.width().cmp(&target.width()) {
                    std::cmp::Ordering::Equal => value,
                    std::cmp::Ordering::Greater => {
                        self.builder.ins().ireduce(ir_type(target), value)
                    }
                    std::cmp::Ordering::Less if src.signed() => {
                        self.builder.ins().sextend(ir_type(target), value)
                    }
                    std::cmp::Ordering::Less => self.builder.ins().uextend(ir_type(target), value),
                };
                (dest, result)
            }
            Instruction::Select {
                dest,
                condition,
                yes,
                no,
            } => {
                let (condition, yes, no) = (self.get(condition), self.get(yes), self.get(no));
                (dest, self.builder.ins().select(condition, yes, no))
            }
            Instruction::PackStruct { dest, ref fields } => {
                let ty = self.ty(dest);
                if self.ir.indirect_layout(ty).is_some() {
                    let destination = self.allocate_aggregate(ty);
                    self.pack_struct_at(dest, fields, destination);
                    (dest, destination)
                } else {
                    let mut packed = self.builder.ins().iconst(types::I64, 0);
                    for (index, &value) in fields.iter().enumerate() {
                        let field = &self.fields(dest).fields[index];
                        let (shift, _) = segel_ir::field_bits(field);
                        let bits = self.packed_field(value, shift, field.ty);
                        packed = self.builder.ins().bor(packed, bits);
                    }
                    (dest, packed)
                }
            }
            Instruction::ExtractField { dest, base, field } => {
                let field = &self.fields(base).fields[field];
                let ty = field.ty;
                let bits = self.get(base);
                let result = if self.ir.indirect_layout(self.ty(base)).is_some() {
                    let address = self.field_address(bits, field.offset);
                    if self.ir.indirect_layout(ty).is_some() {
                        address
                    } else {
                        self.load_bits(ty, address, ByteOrder::Little)
                    }
                } else {
                    let (shift, _) = segel_ir::field_bits(field);
                    self.extract_packed(bits, shift, ty)
                };
                (dest, result)
            }
            Instruction::ReplaceField {
                dest,
                base,
                field,
                value,
            } => {
                let field = &self.fields(base).fields[field];
                let ty = field.ty;
                let base_ty = self.ty(base);
                let bits = self.get(base);
                if self.ir.indirect_layout(base_ty).is_some() {
                    let offset = field.offset;
                    let destination = self.snapshot(base_ty, bits);
                    let address = self.field_address(destination, offset);
                    self.store_at(ty, self.get(value), address, ByteOrder::Little);
                    (dest, destination)
                } else {
                    let (shift, mask) = segel_ir::field_bits(field);
                    (dest, self.replace_packed(bits, value, shift, mask, ty))
                }
            }
            Instruction::ExchangeField {
                dest,
                slot,
                field,
                value,
            } => {
                if let Local::Register(variable) = self.locals[slot] {
                    let field = &self
                        .ir
                        .struct_type(self.function.locals[slot])
                        .unwrap()
                        .fields[field];
                    let (shift, mask) = segel_ir::field_bits(field);
                    let ty = field.ty;
                    let bits = self.builder.use_var(variable);
                    let old = self.extract_packed(bits, shift, ty);
                    let replacement = self.replace_packed(bits, value, shift, mask, ty);
                    self.builder.def_var(variable, replacement);
                    self.set(dest, old);
                    return;
                }
                let (ty, address) = self.field_place(StructBase::Local(slot), &[field]);
                let old = if self.ir.indirect_layout(ty).is_some() {
                    self.snapshot(ty, address)
                } else {
                    self.load_bits(ty, address, ByteOrder::Little)
                };
                self.store_at(ty, self.get(value), address, ByteOrder::Little);
                (dest, old)
            }
            Instruction::ReadField {
                dest,
                base,
                ref path,
            } => {
                if let StructBase::Local(slot) = base
                    && let Local::Register(variable) = self.locals[slot]
                {
                    let field = &self
                        .ir
                        .struct_type(self.function.locals[slot])
                        .unwrap()
                        .fields[path[0]];
                    let (shift, _) = segel_ir::field_bits(field);
                    let ty = field.ty;
                    let bits = self.builder.use_var(variable);
                    let result = self.extract_packed(bits, shift, ty);
                    self.set(dest, result);
                    return;
                }
                let (ty, address) = self.field_place(base, path);
                let value = if self.ir.indirect_layout(ty).is_some() {
                    self.snapshot(ty, address)
                } else {
                    self.load_bits(ty, address, ByteOrder::Little)
                };
                (dest, value)
            }
            Instruction::WriteField {
                base,
                ref path,
                value,
            } => {
                if let StructBase::Local(slot) = base
                    && let Local::Register(variable) = self.locals[slot]
                {
                    let field = &self
                        .ir
                        .struct_type(self.function.locals[slot])
                        .unwrap()
                        .fields[path[0]];
                    let (shift, mask) = segel_ir::field_bits(field);
                    let ty = field.ty;
                    let bits = self.builder.use_var(variable);
                    let bits = self.replace_packed(bits, value, shift, mask, ty);
                    self.builder.def_var(variable, bits);
                    return;
                }
                let (ty, address) = self.field_place(base, path);
                self.store_at(ty, self.get(value), address, ByteOrder::Little);
                return;
            }
            Instruction::PackVariant { dest, tag, payload } => {
                let ty = self.ty(dest);
                if self.ir.indirect_layout(ty).is_some() {
                    let storage = self.allocate_aggregate(ty);
                    self.wide_variant_at(ty, tag, payload, storage);
                    self.set(dest, storage);
                    return;
                }
                let payload = if let Some(value) = payload {
                    let bits = self.get(value);
                    match ir_type(self.ty(value)) {
                        types::I128 => self.builder.ins().isplit(bits).1,
                        types::I64 => bits,
                        _ => self.builder.ins().uextend(types::I64, bits),
                    }
                } else {
                    self.builder.ins().iconst(types::I64, 0)
                };
                let tag = self.builder.ins().iconst(types::I64, i64::from(tag));
                (dest, self.builder.ins().iconcat(payload, tag))
            }
            Instruction::EnumTag { dest, input } => {
                (dest, self.tag(self.ty(input), self.get(input)))
            }
            Instruction::VariantPayload {
                dest,
                input,
                tag,
                move_site,
            } => {
                let ty = self.ty(input);
                let input = self.get(input);
                if !self.ir.is_inline_enum(ty) {
                    let tag_bits = self.tag(ty, input);
                    let matches =
                        self.builder
                            .ins()
                            .icmp_imm_u(IntCC::Equal, tag_bits, i64::from(tag));
                    if let Some(span) = move_site {
                        self.guard(matches, Trap::AssertionFalse, span);
                    }
                    let value = self.project_wide_variant(
                        self.ty(dest),
                        input,
                        move_site.is_none().then_some(matches),
                    );
                    self.set(dest, value);
                    return;
                }
                let (payload, tag_bits) = self.builder.ins().isplit(input);
                let matches = self
                    .builder
                    .ins()
                    .icmp_imm_u(IntCC::Equal, tag_bits, i64::from(tag));
                if let Some(span) = move_site {
                    self.guard(matches, Trap::AssertionFalse, span);
                }
                let zero = self.builder.ins().iconst(types::I64, 0);
                let bits = if move_site.is_none() {
                    self.builder.ins().select(matches, payload, zero)
                } else {
                    payload
                };
                let result = match ir_type(self.ty(dest)) {
                    types::I128 => self.builder.ins().iconcat(zero, bits),
                    types::I64 => bits,
                    width => self.builder.ins().ireduce(width, bits),
                };
                (dest, result)
            }
            Instruction::Call {
                function,
                ref arguments,
                ..
            }
            | Instruction::CallInto {
                function,
                ref arguments,
                ..
            } => {
                let ty = self.ir.functions[function.0 as usize].result;
                let (dest, return_ptr) = match *inst {
                    Instruction::Call { dest, .. } => (
                        Some(dest),
                        self.ir
                            .indirect_layout(ty)
                            .is_some()
                            .then(|| self.allocate_aggregate(ty)),
                    ),
                    Instruction::CallInto { slot, .. } => {
                        let Local::Memory(local) = self.locals[slot] else {
                            unreachable!("verified wide struct destination");
                        };
                        (
                            None,
                            Some(self.builder.ins().stack_addr(types::I64, local, 0)),
                        )
                    }
                    _ => unreachable!(),
                };
                let mut args =
                    Vec::with_capacity(arguments.len() + usize::from(return_ptr.is_some()));
                args.extend(return_ptr);
                for &arg in arguments {
                    if matches!(
                        self.function.values[arg.0 as usize],
                        ValueType::Capability(_)
                    ) {
                        continue;
                    }
                    let value = self.get(arg);
                    match self.function.values[arg.0 as usize] {
                        ValueType::View(_) => args
                            .extend([value, self.lengths[arg.0 as usize].expect("verified view")]),
                        ValueType::Scalar(ty) if self.ir.is_inline_enum(ty) => {
                            let (payload, tag) = self.builder.ins().isplit(value);
                            args.extend([payload, tag]);
                        }
                        ValueType::Scalar(ty) if ty.is_float() => {
                            args.push(self.as_float(ty, value))
                        }
                        _ => args.push(value),
                    }
                }
                let callee = self.ids[function.0 as usize].expect("declared direct callee");
                let handle = self.module.declare_func_in_func(callee, self.builder.func);
                let call = self.builder.ins().call(handle, &args);
                let Some(dest) = dest else { return };
                let results = self.builder.inst_results(call);
                let value = if let Some(return_ptr) = return_ptr {
                    return_ptr
                } else if self.ir.is_inline_enum(ty) {
                    let (payload, tag) = (results[0], results[1]);
                    self.builder.ins().iconcat(payload, tag)
                } else if ty.is_float() {
                    let v = results[0];
                    self.builder
                        .ins()
                        .bitcast(ir_type(ty), MemFlagsData::new(), v)
                } else {
                    results[0]
                };
                (dest, value)
            }
            Instruction::StreamIo {
                dest,
                capability,
                buffer,
            } => {
                let ValueType::Capability(stream) = self.function.values[capability.0 as usize]
                else {
                    unreachable!("verified stream capability");
                };
                let pointer = self.get(buffer);
                let length = self.lengths[buffer.0 as usize].expect("verified buffer length");
                let function = self.runtime.streams[stream as usize].expect("declared stream");
                let handle = self
                    .module
                    .declare_func_in_func(function, self.builder.func);
                let call = self.builder.ins().call(handle, &[pointer, length]);
                let results = self.builder.inst_results(call);
                let (payload, tag) = (results[0], results[1]);
                (dest, self.builder.ins().iconcat(payload, tag))
            }
            Instruction::Application {
                dest,
                operation,
                argument,
                buffer,
            } => {
                let code = self.builder.ins().iconst(types::I32, operation as i64);
                let zero = self.builder.ins().iconst(types::I64, 0);
                let argument = argument.map_or(zero, |arg| {
                    let value = self.get(arg);
                    self.builder.ins().uextend(types::I64, value)
                });
                let (pointer, length) = buffer.map_or((zero, zero), |buffer| {
                    (
                        self.get(buffer),
                        self.lengths[buffer.0 as usize].expect("verified application buffer"),
                    )
                });
                let function = self
                    .runtime
                    .application
                    .expect("declared application provider");
                let handle = self
                    .module
                    .declare_func_in_func(function, self.builder.func);
                let call = self
                    .builder
                    .ins()
                    .call(handle, &[code, argument, pointer, length]);
                let value = self.builder.inst_results(call)[0];
                let ty = ir_type(operation.result());
                (
                    dest,
                    if ty == types::I64 {
                        value
                    } else {
                        self.builder.ins().ireduce(ty, value)
                    },
                )
            }
            Instruction::Allocate {
                dest,
                size,
                span,
                box_slice,
                success,
            } => {
                let length = self.get(size);
                let stride = u64::from(self.ir.storage_size(self.ty(dest)));
                let header = if box_slice {
                    segel_core::BOX_SLICE_HEADER
                } else {
                    0
                };
                let within = if let Some(budget) = self.ir.heap_limit().checked_sub(header) {
                    self.builder.ins().icmp_imm_u(
                        IntCC::UnsignedLessThanOrEqual,
                        length,
                        (budget / stride) as i64,
                    )
                } else {
                    self.builder.ins().iconst(types::I8, 0)
                };
                if success.is_none() {
                    self.guard(within, ALLOCATION_FAILURE, span);
                }
                let bytes = if stride == 1 {
                    length
                } else {
                    self.builder.ins().imul_imm_u(length, stride as i64)
                };
                let bytes = if box_slice {
                    self.builder.ins().iadd_imm_u(bytes, header as i64)
                } else {
                    bytes
                };
                let handle = self
                    .module
                    .declare_func_in_func(self.runtime.allocator[0], self.builder.func);
                let join = success.map(|_| {
                    let allocate = self.builder.create_block();
                    let join = self.builder.create_block();
                    self.builder.append_block_param(join, types::I64);
                    let null = self.builder.ins().iconst(types::I64, 0);
                    self.builder
                        .ins()
                        .brif(within, allocate, &[], join, &[null.into()]);
                    self.builder.switch_to_block(allocate);
                    join
                });
                let call = self.builder.ins().call(handle, &[bytes]);
                let mut pointer = self.builder.inst_results(call)[0];
                if let Some(join) = join {
                    self.builder.ins().jump(join, &[pointer.into()]);
                    self.builder.switch_to_block(join);
                    pointer = self.builder.block_params(join)[0];
                }
                let valid = self.builder.ins().icmp_imm_u(IntCC::NotEqual, pointer, 0);
                if let Some(success) = success {
                    self.set(success, valid);
                } else {
                    self.guard(valid, ALLOCATION_FAILURE, span);
                }
                let active = self.builder.declare_var(types::I64);
                self.builder.def_var(active, pointer);
                self.owners.insert(dest, (active, bytes));
                self.lengths[dest.0 as usize] = Some(length);
                let data = if box_slice {
                    self.builder.ins().iadd_imm_u(pointer, header as i64)
                } else {
                    pointer
                };
                (dest, data)
            }
            Instruction::Release { owner } => {
                let (active, bytes) = self.owners[&owner];
                let pointer = self.builder.use_var(active);
                let handle = self
                    .module
                    .declare_func_in_func(self.runtime.allocator[1], self.builder.func);
                self.builder.ins().call(handle, &[pointer, bytes]);
                let null = self.builder.ins().iconst(types::I64, 0);
                self.builder.def_var(active, null);
                return;
            }
            Instruction::Guard {
                condition,
                kind,
                span,
            } => {
                self.guard(self.get(condition), kind, span);
                return;
            }
            Instruction::Address {
                dest,
                base,
                index,
                access,
                span,
                bounds_proven,
            } => {
                let (ptr, length, stride) = self.memory(base);
                let index = self.get(index);
                if !bounds_proven {
                    let elements = i64::from(self.ir.storage_size(access) / stride);
                    let fits = self.index_fits(index, length, elements);
                    self.guard(fits, Trap::IndexOutOfBounds, span);
                }
                let offset = self.builder.ins().imul_imm_u(index, i64::from(stride));
                (dest, self.builder.ins().iadd(ptr, offset))
            }
            Instruction::Borrow {
                dest,
                base,
                range,
                span,
                ..
            } => {
                let (mut ptr, mut length, stride) = self.memory(base);
                if let Some((start, end)) = range {
                    let (start, end) = (self.get(start), self.get(end));
                    let ordered =
                        self.builder
                            .ins()
                            .icmp(IntCC::UnsignedLessThanOrEqual, start, end);
                    let within =
                        self.builder
                            .ins()
                            .icmp(IntCC::UnsignedLessThanOrEqual, end, length);
                    let fits = self.builder.ins().band(ordered, within);
                    self.guard(fits, Trap::IndexOutOfBounds, span);
                    let offset = self.builder.ins().imul_imm_u(start, i64::from(stride));
                    ptr = self.builder.ins().iadd(ptr, offset);
                    length = self.builder.ins().isub(end, start);
                }
                self.lengths[dest.0 as usize] = Some(length);
                (dest, ptr)
            }
            Instruction::ViewLength { dest, view } => (
                dest,
                self.lengths[view.0 as usize].expect("verified view length"),
            ),
            Instruction::Load {
                dest,
                address,
                order,
            } => {
                let storage = self.ty(address);
                let address = self.get(address);
                let value = if self.ir.indirect_layout(storage).is_some() {
                    self.snapshot(storage, address)
                } else {
                    self.load_bits(storage, address, order)
                };
                (dest, value)
            }
            Instruction::Store {
                address,
                value,
                order,
            } => {
                self.store_at(self.ty(address), self.get(value), self.get(address), order);
                return;
            }
            Instruction::ArrayEqual { dest, left, right } => {
                let info = self.function.arrays[left];
                let lhs = self
                    .builder
                    .ins()
                    .stack_addr(types::I64, self.arrays[left], 0);
                let rhs = self
                    .builder
                    .ins()
                    .stack_addr(types::I64, self.arrays[right], 0);
                let bytes = self.builder.ins().iconst(
                    types::I64,
                    i64::from(info.length) * i64::from(info.stride(self.ir)),
                );
                let call = self.builder.ins().call(self.compare, &[lhs, rhs, bytes]);
                let result = self.builder.inst_results(call)[0];
                (dest, self.builder.ins().icmp_imm_s(IntCC::Equal, result, 0))
            }
            Instruction::Fill { array, value } => {
                self.fill(array, self.get(value));
                return;
            }
            Instruction::InitArray {
                array,
                ref elements,
            } => {
                let slot = self.arrays[array];
                let stride = self.function.arrays[array].stride(self.ir) as i32;
                let ty = self.function.arrays[array].element;
                for (index, &element) in elements.iter().enumerate() {
                    let offset = index as i32 * stride;
                    let value = self.get(element);
                    if matches!(ty, Type::Enum(_)) || self.ir.indirect_layout(ty).is_some() {
                        let address = self.builder.ins().stack_addr(types::I64, slot, offset);
                        self.store_at(ty, value, address, ByteOrder::Little);
                    } else {
                        let bits = self.storage_value(value, ty);
                        self.builder
                            .ins()
                            .stack_store(types::I64, bits, slot, offset);
                    }
                }
                return;
            }
            Instruction::InitBytes { array, ref bytes } => {
                let slot = self.arrays[array];
                let mut offset = 0;
                let mut bytes = bytes.as_slice();
                for (width, ty) in [
                    (8, types::I64),
                    (4, types::I32),
                    (2, types::I16),
                    (1, types::I8),
                ] {
                    let mut chunks = bytes.chunks_exact(width);
                    for chunk in &mut chunks {
                        let mut word = [0; 8];
                        word[..width].copy_from_slice(chunk);
                        let value = self.builder.ins().iconst(ty, i64::from_le_bytes(word));
                        self.builder
                            .ins()
                            .stack_store(types::I64, value, slot, offset);
                        offset += width as i32;
                    }
                    bytes = chunks.remainder();
                }
                return;
            }
        };
        self.set(dest, result);
    }

    fn byte_order(&mut self, ty: ClType, order: ByteOrder, value: Value) -> Value {
        if order == ByteOrder::Big && ty != types::I8 {
            self.builder.ins().bswap(value)
        } else {
            value
        }
    }

    fn fill(&mut self, array: usize, value: Value) {
        let info = self.function.arrays[array];
        if info.length == 0 {
            return;
        }
        let loop_block = self.builder.create_block();
        let exit = self.builder.create_block();
        let cursor = self.builder.append_block_param(loop_block, types::I64);
        let base = self
            .builder
            .ins()
            .stack_addr(types::I64, self.arrays[array], 0);
        let end = self.builder.ins().iadd_imm_u(
            base,
            i64::from(info.length) * i64::from(info.stride(self.ir)),
        );
        self.builder.ins().jump(loop_block, &[base.into()]);
        self.builder.switch_to_block(loop_block);
        self.store_at(info.element, value, cursor, ByteOrder::Little);
        let next = self
            .builder
            .ins()
            .iadd_imm_u(cursor, i64::from(info.stride(self.ir)));
        let done = self.builder.ins().icmp(IntCC::Equal, next, end);
        self.builder
            .ins()
            .brif(done, exit, &[], loop_block, &[next.into()]);
        self.builder.seal_block(loop_block);
        self.builder.switch_to_block(exit);
        self.builder.seal_block(exit);
    }

    fn as_float(&mut self, ty: Type, bits: Value) -> Value {
        self.builder
            .ins()
            .bitcast(abi_type(ty), MemFlagsData::new(), bits)
    }

    fn float_result(&mut self, ty: Type, value: Value) -> Value {
        let nan = self.builder.ins().fcmp(FloatCC::Unordered, value, value);
        let bits = self
            .builder
            .ins()
            .bitcast(ir_type(ty), MemFlagsData::new(), value);
        let canonical = self
            .builder
            .ins()
            .iconst(ir_type(ty), segel_ir::scalar::canonical_nan(ty) as i64);
        self.builder.ins().select(nan, canonical, bits)
    }

    fn float_binary(&mut self, dest: Register, op: Binary, ty: Type, a: Value, b: Value) -> Value {
        use Binary::*;
        let x = self.as_float(ty, a);
        let y = self.as_float(ty, b);
        let ins = self.builder.ins();
        let value = match op {
            Add => ins.fadd(x, y),
            Sub => ins.fsub(x, y),
            Mul => ins.fmul(x, y),
            Div => ins.fdiv(x, y),
            _ => {
                let cc = match op {
                    Eq => FloatCC::Equal,
                    Ne => FloatCC::NotEqual,
                    Lt => FloatCC::LessThan,
                    Le => FloatCC::LessThanOrEqual,
                    Gt => FloatCC::GreaterThan,
                    Ge => FloatCC::GreaterThanOrEqual,
                    _ => unreachable!("verified float comparison"),
                };
                return ins.fcmp(cc, x, y);
            }
        };
        if !self.observed_bits[dest.0 as usize] {
            return self
                .builder
                .ins()
                .bitcast(ir_type(ty), MemFlagsData::new(), value);
        }
        self.float_result(ty, value)
    }

    fn float_cast(&mut self, input: Register, target: Type, span: Span) -> Value {
        let source = self.ty(input);
        let value = self.get(input);
        let dst = abi_type(target);
        if source.is_float() {
            let x = self.as_float(source, value);
            if target.is_float() {
                let y = if target == Type::F64 {
                    self.builder.ins().fpromote(dst, x)
                } else {
                    self.builder.ins().fdemote(dst, x)
                };
                return self.float_result(target, y);
            }
            let (lo, inclusive, hi) = segel_ir::scalar::float_bounds(source, target);
            let low = self.builder.ins().iconst(ir_type(source), lo as i64);
            let high = self.builder.ins().iconst(ir_type(source), hi as i64);
            let low = self.as_float(source, low);
            let high = self.as_float(source, high);
            let lower = self.builder.ins().fcmp(
                if inclusive {
                    FloatCC::GreaterThanOrEqual
                } else {
                    FloatCC::GreaterThan
                },
                x,
                low,
            );
            let upper = self.builder.ins().fcmp(FloatCC::LessThan, x, high);
            let ok = self.builder.ins().band(lower, upper);
            self.guard(ok, Trap::ConversionOutOfRange, span);
            let wide = if dst.bits() < 32 { types::I32 } else { dst };
            let result = if target.signed() {
                self.builder.ins().fcvt_to_sint_sat(wide, x)
            } else {
                self.builder.ins().fcvt_to_uint_sat(wide, x)
            };
            return if wide == dst {
                result
            } else {
                self.builder.ins().ireduce(dst, result)
            };
        }
        let value = if ir_type(source).bits() >= 32 {
            value
        } else if source.signed() {
            self.builder.ins().sextend(types::I32, value)
        } else {
            self.builder.ins().uextend(types::I32, value)
        };
        let result = if source.signed() {
            self.builder.ins().fcvt_from_sint(dst, value)
        } else {
            self.builder.ins().fcvt_from_uint(dst, value)
        };
        self.builder
            .ins()
            .bitcast(ir_type(target), MemFlagsData::new(), result)
    }

    fn binary(&mut self, operator: Binary, signed: bool, a: Value, b: Value) -> Value {
        use Binary::*;
        let ins = self.builder.ins();
        match operator {
            WrappingAdd => ins.iadd(a, b),
            WrappingSub => ins.isub(a, b),
            WrappingMul => ins.imul(a, b),
            Div if signed => ins.sdiv(a, b),
            Div => ins.udiv(a, b),
            Rem if signed => ins.srem(a, b),
            Rem => ins.urem(a, b),
            And | BitAnd => ins.band(a, b),
            Or | BitOr => ins.bor(a, b),
            BitXor => ins.bxor(a, b),
            Shl => ins.ishl(a, b),
            Shr if signed => ins.sshr(a, b),
            Shr => ins.ushr(a, b),
            RotateLeft => ins.rotl(a, b),
            RotateRight => ins.rotr(a, b),
            Eq => ins.icmp(IntCC::Equal, a, b),
            Ne => ins.icmp(IntCC::NotEqual, a, b),
            Lt if signed => ins.icmp(IntCC::SignedLessThan, a, b),
            Lt => ins.icmp(IntCC::UnsignedLessThan, a, b),
            Le if signed => ins.icmp(IntCC::SignedLessThanOrEqual, a, b),
            Le => ins.icmp(IntCC::UnsignedLessThanOrEqual, a, b),
            Gt if signed => ins.icmp(IntCC::SignedGreaterThan, a, b),
            Gt => ins.icmp(IntCC::UnsignedGreaterThan, a, b),
            Ge if signed => ins.icmp(IntCC::SignedGreaterThanOrEqual, a, b),
            Ge => ins.icmp(IntCC::UnsignedGreaterThanOrEqual, a, b),
            Add | Sub | Mul | SaturatingAdd | SaturatingSub | Min | Max => {
                unreachable!("verified IR")
            }
        }
    }
}
