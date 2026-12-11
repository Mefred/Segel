//! Map typed Segel IR operations to Cranelift instructions.

use cranelift_codegen::ir::{
    Block, FuncRef, InstBuilder, MemFlagsData, StackSlot, StackSlotData, StackSlotKind, TrapCode,
    Type as ClType, Value, condcodes::IntCC, types,
};
use cranelift_frontend::{FunctionBuilder, Variable};
use cranelift_module::{FuncId, Module};
use cranelift_object::ObjectModule;
use segel_core::{Binary, ByteOrder, Parameter, Span, StructType, Trap, Type, Unary};
use segel_ir::{
    Instruction, IrFunction, MemoryBase, Module as IrModule, OverflowOp, Terminator,
    Value as Register, ValueType,
    scalar::{ArithmeticCondition, arithmetic_checks},
};

use crate::lower::ir_type;

struct Emitter<'a, 'm> {
    builder: FunctionBuilder<'a>,
    module: &'m mut ObjectModule,
    ids: &'m [Option<FuncId>],
    trap: FuncRef,
    compare: FuncRef,
    function: &'m IrFunction,
    ir: &'m IrModule,
    blocks: Vec<Block>,
    values: Vec<Option<Value>>,
    lengths: Vec<Option<Value>>,
    locals: Vec<Variable>,
    arrays: Vec<StackSlot>,
}

pub(crate) fn lower(
    mut builder: FunctionBuilder<'_>,
    module: &mut ObjectModule,
    ids: &[Option<FuncId>],
    [trap, compare]: [FuncRef; 2],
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
    let mut param_slot = 0;
    for (slot, parameter) in function.parameters.iter().enumerate() {
        let first = builder.block_params(entry)[param_slot];
        param_slot += 1;
        values[slot] = Some(match parameter {
            Parameter::Scalar(Type::Enum(_)) => {
                let tag = builder.block_params(entry)[param_slot];
                param_slot += 1;
                builder.ins().iconcat(first, tag)
            }
            Parameter::View(_) => {
                lengths[slot] = Some(builder.block_params(entry)[param_slot]);
                param_slot += 1;
                first
            }
            _ => first,
        });
    }
    let locals = function
        .locals
        .iter()
        .map(|&ty| builder.declare_var(ir_type(ty)))
        .collect();
    let arrays = function
        .arrays
        .iter()
        .map(|array| {
            let size = array.length * array.stride(ir);
            builder.create_sized_stack_slot(StackSlotData::new(
                StackSlotKind::ExplicitSlot,
                size.max(1),
                array.stride(ir).trailing_zeros() as u8,
            ))
        })
        .collect();
    let mut emitter = Emitter {
        builder,
        module,
        ids,
        trap,
        compare,
        function,
        ir,
        blocks,
        values,
        lengths,
        locals,
        arrays,
    };
    emitter.builder.seal_block(entry);
    for (index, block) in function.blocks.iter().enumerate() {
        if index != 0 {
            emitter.builder.switch_to_block(emitter.blocks[index]);
        }
        for instruction in &block.instructions {
            emitter.instruction(instruction);
        }
        match block.terminator {
            Terminator::Return { value } => {
                let value = emitter.get(value);
                if matches!(function.result, Type::Enum(_)) {
                    let (payload, tag) = emitter.builder.ins().isplit(value);
                    emitter.builder.ins().return_(&[payload, tag]);
                } else {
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
        }
    }

    fn fields(&self, register: Register) -> &StructType {
        self.ir
            .packed_struct(self.ty(register))
            .expect("verified layout")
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

    fn instruction(&mut self, inst: &Instruction) {
        let (dest, result) = match *inst {
            Instruction::Constant { dest, ty, bits } => {
                (dest, self.builder.ins().iconst(ir_type(ty), bits as i64))
            }
            Instruction::ReadLocal { dest, slot } => {
                (dest, self.builder.use_var(self.locals[slot]))
            }
            Instruction::WriteLocal { slot, value } => {
                self.builder.def_var(self.locals[slot], self.get(value));
                return;
            }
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
                    Unary::Neg => unreachable!("verified IR"),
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
                if matches!(self.ty(left), Type::Enum(_)) {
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
                let mut packed = self.builder.ins().iconst(types::I64, 0);
                for (index, &value) in fields.iter().enumerate() {
                    let field = &self.fields(dest).fields[index];
                    let (shift, _) = segel_ir::field_bits(field);
                    let bits = self.packed_field(value, shift, field.ty);
                    packed = self.builder.ins().bor(packed, bits);
                }
                (dest, packed)
            }
            Instruction::ExtractField { dest, base, field } => {
                let field = &self.fields(base).fields[field];
                let width = ir_type(field.ty);
                let (shift, _) = segel_ir::field_bits(field);
                let packed = self.get(base);
                let bits = self.builder.ins().ushr_imm_u(packed, i64::from(shift));
                (
                    dest,
                    if width == types::I64 {
                        bits
                    } else {
                        self.builder.ins().ireduce(width, bits)
                    },
                )
            }
            Instruction::ReplaceField {
                dest,
                base,
                field,
                value,
            } => {
                let field = &self.fields(base).fields[field];
                let (shift, mask) = segel_ir::field_bits(field);
                let ty = field.ty;
                let base = self.get(base);
                let bits = self.packed_field(value, shift, ty);
                let retained = self.builder.ins().band_imm_u(base, !(mask << shift) as i64);
                (dest, self.builder.ins().bor(retained, bits))
            }
            Instruction::PackVariant { dest, tag, payload } => {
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
                let input = self.get(input);
                (dest, self.builder.ins().isplit(input).1)
            }
            Instruction::VariantPayload { dest, input, tag } => {
                let input = self.get(input);
                let (payload, tag_bits) = self.builder.ins().isplit(input);
                let matches = self
                    .builder
                    .ins()
                    .icmp_imm_u(IntCC::Equal, tag_bits, i64::from(tag));
                let zero = self.builder.ins().iconst(types::I64, 0);
                let bits = self.builder.ins().select(matches, payload, zero);
                let result = match ir_type(self.ty(dest)) {
                    types::I128 => self.builder.ins().iconcat(zero, bits),
                    types::I64 => bits,
                    width => self.builder.ins().ireduce(width, bits),
                };
                (dest, result)
            }
            Instruction::Call {
                dest,
                function,
                ref arguments,
            } => {
                let mut args = Vec::with_capacity(arguments.len());
                for &arg in arguments {
                    let value = self.get(arg);
                    match self.function.values[arg.0 as usize] {
                        ValueType::View(_) => args
                            .extend([value, self.lengths[arg.0 as usize].expect("verified view")]),
                        ValueType::Scalar(Type::Enum(_)) => {
                            let (payload, tag) = self.builder.ins().isplit(value);
                            args.extend([payload, tag]);
                        }
                        _ => args.push(value),
                    }
                }
                let callee = self.ids[function.0 as usize].expect("declared direct callee");
                let handle = self.module.declare_func_in_func(callee, self.builder.func);
                let call = self.builder.ins().call(handle, &args);
                let results = self.builder.inst_results(call);
                let value = if matches!(self.ty(dest), Type::Enum(_)) {
                    let (payload, tag) = (results[0], results[1]);
                    self.builder.ins().iconcat(payload, tag)
                } else {
                    results[0]
                };
                (dest, value)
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
                let ty = self.storage_type(storage);
                let address = self.get(address);
                let value = self.builder.ins().load(ty, MemFlagsData::new(), address, 0);
                let value = self.byte_order(ty, order, value);
                let register = ir_type(storage);
                let value = if ty == register {
                    value
                } else {
                    self.builder.ins().uextend(register, value)
                };
                (dest, value)
            }
            Instruction::Store {
                address,
                value,
                order,
            } => {
                let storage = self.ty(address);
                let value = self.storage_value(self.get(value), storage);
                let value = self.byte_order(self.storage_type(storage), order, value);
                let address = self.get(address);
                self.builder
                    .ins()
                    .store(MemFlagsData::new(), value, address, 0);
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
                for (index, &element) in elements.iter().enumerate() {
                    let value =
                        self.storage_value(self.get(element), self.function.arrays[array].element);
                    self.builder
                        .ins()
                        .stack_store(types::I64, value, slot, index as i32 * stride);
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
        let value = self.storage_value(value, info.element);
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
        self.builder
            .ins()
            .store(MemFlagsData::new(), value, cursor, 0);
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
            Add | Sub | Mul | SaturatingAdd | SaturatingSub => unreachable!("verified IR"),
        }
    }
}
