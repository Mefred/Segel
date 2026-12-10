//! Map typed Segel IR operations to Cranelift instructions.

use cranelift_codegen::ir::{
    Block, FuncRef, InstBuilder, MemFlagsData, StackSlot, StackSlotData, StackSlotKind, TrapCode,
    Type as ClType, Value, condcodes::IntCC, types,
};
use cranelift_frontend::{FunctionBuilder, Variable};
use cranelift_module::{FuncId, Module};
use cranelift_object::ObjectModule;
use segel_core::{Binary, ByteOrder, Span, Trap, Type, Unary};
use segel_ir::{Instruction, IrFunction, OverflowOp, Terminator, Value as Register, ValueType};

use crate::lower::ir_type;

struct Emitter<'a, 'm> {
    builder: FunctionBuilder<'a>,
    module: &'m mut ObjectModule,
    ids: &'m [FuncId],
    trap: FuncRef,
    function: &'m IrFunction,
    blocks: Vec<Block>,
    values: Vec<Option<Value>>,
    locals: Vec<Variable>,
    arrays: Vec<StackSlot>,
}

pub(crate) fn lower(
    mut builder: FunctionBuilder<'_>,
    module: &mut ObjectModule,
    ids: &[FuncId],
    trap: FuncRef,
    function: &IrFunction,
) {
    let blocks: Vec<_> = function
        .blocks
        .iter()
        .map(|_| builder.create_block())
        .collect();
    let entry = blocks[0];
    builder.append_block_params_for_function_params(entry);
    let mut values = vec![None; function.values.len()];
    for (slot, &param) in values.iter_mut().zip(builder.block_params(entry)) {
        *slot = Some(param);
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
            let size = array.length * array.stride();
            builder.create_sized_stack_slot(StackSlotData::new(
                StackSlotKind::ExplicitSlot,
                size.max(1),
                array.stride().trailing_zeros() as u8,
            ))
        })
        .collect();
    let mut emitter = Emitter {
        builder,
        module,
        ids,
        trap,
        function,
        blocks,
        values,
        locals,
        arrays,
    };
    emitter.builder.seal_block(entry);
    for (index, block) in function.blocks.iter().enumerate() {
        emitter.builder.switch_to_block(emitter.blocks[index]);
        for instruction in &block.instructions {
            emitter.instruction(instruction);
        }
        match block.terminator {
            Terminator::Return { value } => {
                let value = emitter.get(value);
                emitter.builder.ins().return_(&[value]);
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
            ValueType::Scalar(ty) | ValueType::Address(ty) => ty,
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
                (dest, self.binary(operator, self.ty(left).signed(), a, b))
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
            Instruction::Call {
                dest,
                function,
                ref arguments,
            } => {
                let args: Vec<_> = arguments.iter().map(|&arg| self.get(arg)).collect();
                let handle = self
                    .module
                    .declare_func_in_func(self.ids[function.0 as usize], self.builder.func);
                let call = self.builder.ins().call(handle, &args);
                (dest, self.builder.inst_results(call)[0])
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
                array,
                index,
                access,
                span,
            } => {
                let info = self.function.arrays[array];
                let index = self.get(index);
                let limit = info.accessible_indices(access);
                let fits =
                    self.builder
                        .ins()
                        .icmp_imm_u(IntCC::UnsignedLessThan, index, i64::from(limit));
                self.guard(fits, Trap::IndexOutOfBounds, span);
                let offset = self
                    .builder
                    .ins()
                    .imul_imm_u(index, i64::from(info.stride()));
                let base = self
                    .builder
                    .ins()
                    .stack_addr(types::I64, self.arrays[array], 0);
                (dest, self.builder.ins().iadd(base, offset))
            }
            Instruction::Load {
                dest,
                address,
                order,
            } => {
                let ty = ir_type(self.ty(address));
                let address = self.get(address);
                let value = self.builder.ins().load(ty, MemFlagsData::new(), address, 0);
                (dest, self.byte_order(ty, order, value))
            }
            Instruction::Store {
                address,
                value,
                order,
            } => {
                let ty = ir_type(self.ty(address));
                let value = self.byte_order(ty, order, self.get(value));
                let address = self.get(address);
                self.builder
                    .ins()
                    .store(MemFlagsData::new(), value, address, 0);
                return;
            }
            Instruction::Fill { array, value } => {
                self.fill(array, self.get(value));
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
        let end = self
            .builder
            .ins()
            .iadd_imm_u(base, i64::from(info.length) * i64::from(info.stride()));
        self.builder.ins().jump(loop_block, &[base.into()]);
        self.builder.switch_to_block(loop_block);
        self.builder
            .ins()
            .store(MemFlagsData::new(), value, cursor, 0);
        let next = self
            .builder
            .ins()
            .iadd_imm_u(cursor, i64::from(info.stride()));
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
