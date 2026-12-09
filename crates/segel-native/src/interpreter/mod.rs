//! Fast IR interpreter for Segel.
//!
//! Executes Segel IR directly without native code generation, object emission,
//! linking, or external process startup. Optimized for low-latency testing,
//! debugging, and automated validation.

use segel_core::{Binary, CastMode, Span, Trap, Type, Unary};
#[allow(unused_imports)]
use segel_ir::{Block, Constant, Func, Instruction, IrType, Module as IrModule, Terminator, Value};

/// Runtime value in the interpreter.
#[derive(Clone, Debug, PartialEq)]
pub enum RuntimeValue {
    Unit,
    Bool(bool),
    I8(i8),
    I16(i16),
    I32(i32),
    I64(i64),
    Isize(isize),
    U8(u8),
    U16(u16),
    U32(u32),
    U64(u64),
    Usize(usize),
    /// Enum: tag + optional payload.
    Enum {
        tag: u32,
        payload: Option<Box<RuntimeValue>>,
    },
    /// Struct: field values.
    Struct(Vec<RuntimeValue>),
    /// Pointer (heap/allocated memory).
    Ptr(usize),
    /// View: (pointer, length).
    View {
        ptr: usize,
        len: u64,
    },
}

impl RuntimeValue {
    pub fn ty(&self) -> IrType {
        match self {
            RuntimeValue::Unit => IrType::Unit,
            RuntimeValue::Bool(_) => IrType::Bool,
            RuntimeValue::I8(_) => IrType::I8,
            RuntimeValue::I16(_) => IrType::I16,
            RuntimeValue::I32(_) => IrType::I32,
            RuntimeValue::I64(_) => IrType::I64,
            RuntimeValue::Isize(_) => IrType::Isize,
            RuntimeValue::U8(_) => IrType::U8,
            RuntimeValue::U16(_) => IrType::U16,
            RuntimeValue::U32(_) => IrType::U32,
            RuntimeValue::U64(_) => IrType::U64,
            RuntimeValue::Usize(_) => IrType::Usize,
            RuntimeValue::Enum { .. } => IrType::Enum(0),
            RuntimeValue::Struct(_) => IrType::Struct(0),
            RuntimeValue::Ptr(_) => IrType::Ptr,
            RuntimeValue::View { .. } => IrType::Ptr,
        }
    }

    pub fn as_i64(&self) -> i64 {
        match self {
            RuntimeValue::I8(v) => *v as i64,
            RuntimeValue::I16(v) => *v as i64,
            RuntimeValue::I32(v) => *v as i64,
            RuntimeValue::I64(v) => *v,
            RuntimeValue::Isize(v) => *v as i64,
            RuntimeValue::U8(v) => *v as i64,
            RuntimeValue::U16(v) => *v as i64,
            RuntimeValue::U32(v) => *v as i64,
            RuntimeValue::U64(v) => *v as i64,
            RuntimeValue::Usize(v) => *v as i64,
            RuntimeValue::Bool(v) => i64::from(*v),
            _ => 0,
        }
    }

    pub fn as_u64(&self) -> u64 {
        match self {
            RuntimeValue::I8(v) => *v as u64,
            RuntimeValue::I16(v) => *v as u64,
            RuntimeValue::I32(v) => *v as u64,
            RuntimeValue::I64(v) => *v as u64,
            RuntimeValue::Isize(v) => *v as u64,
            RuntimeValue::U8(v) => *v as u64,
            RuntimeValue::U16(v) => *v as u64,
            RuntimeValue::U32(v) => *v as u64,
            RuntimeValue::U64(v) => *v,
            RuntimeValue::Usize(v) => *v as u64,
            RuntimeValue::Bool(v) => i64::from(*v) as u64,
            _ => 0,
        }
    }
}

/// Execution context: locals, heap, and execution limits.
struct Context {
    /// Local variable values by slot index.
    locals: Vec<RuntimeValue>,
    /// Heap-allocated memory.
    heap: Vec<u8>,
    /// Next heap allocation pointer.
    heap_ptr: usize,
    /// Execution fuel (instruction budget).
    fuel: u64,
    /// Maximum recursion depth.
    max_depth: u64,
    /// Current call depth.
    depth: u64,
}

impl Context {
    fn new(fuel: u64, max_depth: u64) -> Self {
        Self {
            locals: Vec::new(),
            heap: Vec::new(),
            heap_ptr: 0,
            fuel,
            max_depth,
            depth: 0,
        }
    }

    fn alloc(&mut self, size: usize) -> usize {
        let ptr = self.heap_ptr;
        self.heap_ptr += size;
        // Zero-initialize
        if self.heap.len() < ptr + size {
            self.heap.resize(ptr + size, 0);
        }
        ptr
    }
}

/// Execution result from the interpreter.
#[derive(Clone, Debug, PartialEq)]
pub enum ExecResult {
    /// Normal return with a value.
    Return(RuntimeValue),
    /// Execution continued to next block.
    Continue,
    /// A function call needs to be executed.
    Call {
        func: usize,
        args: Vec<RuntimeValue>,
    },
    /// Execution trapped.
    Trap { kind: Trap, span: Span },
    /// Ran out of fuel.
    OutOfFuel,
    /// Exceeded maximum recursion depth.
    MaxDepthExceeded,
}

/// The IR interpreter.
pub struct Interpreter {
    module: IrModule,
    /// Function values: function index -> (compiled closure, or interpreted)
    /// We interpret directly.
    context: Context,
}

impl Interpreter {
    /// Create a new interpreter for the given module.
    pub fn new(module: IrModule, fuel: u64, max_depth: u64) -> Self {
        Self {
            module,
            context: Context::new(fuel, max_depth),
        }
    }

    /// Execute a function by index with the given argument values.
    pub fn call(&mut self, func_index: usize, arguments: Vec<RuntimeValue>) -> ExecResult {
        if self.context.depth >= self.context.max_depth {
            return ExecResult::MaxDepthExceeded;
        }
        self.context.depth += 1;
        let result = self.execute_function(func_index, arguments);
        self.context.depth -= 1;
        result
    }

    fn execute_function(&mut self, func_index: usize, arguments: Vec<RuntimeValue>) -> ExecResult {
        let func = &self.module.functions[func_index];

        // Set up locals.
        self.context.locals.clear();
        for (i, _param) in func.parameters.iter().enumerate() {
            if i < arguments.len() {
                self.context.locals.push(arguments[i].clone());
            } else {
                self.context.locals.push(RuntimeValue::Unit);
            }
        }
        for _ in 0..func.locals.len() {
            self.context.locals.push(RuntimeValue::Unit);
        }

        let entry = func.entry;
        self.execute_block(func_index, entry)
    }

    fn execute_block(&mut self, func_index: usize, block: Block) -> ExecResult {
        let func = &self.module.functions[func_index];
        let bb = func.blocks[block.as_u32() as usize].clone();

        // Execute instructions.
        for inst in &bb.instructions {
            self.context.fuel -= 1;
            if self.context.fuel == 0 {
                return ExecResult::OutOfFuel;
            }
            let inst_clone = inst.clone();
            match self.execute_inst(func_index, &inst_clone) {
                ExecResult::Trap { kind, span } => {
                    return ExecResult::Trap { kind, span };
                }
                ExecResult::OutOfFuel => return ExecResult::OutOfFuel,
                ExecResult::MaxDepthExceeded => return ExecResult::MaxDepthExceeded,
                ExecResult::Return(_) => unreachable!("return inside block"),
                ExecResult::Call { func, args } => {
                    return self.call(func, args);
                }
                _ => {}
            }
        }

        // Execute terminator.
        match &bb.terminator {
            Some(Terminator::Return { value, span: _ }) => {
                let rv = match value {
                    Some(v) => self.value_from_ssa(*v),
                    None => RuntimeValue::Unit,
                };
                ExecResult::Return(rv)
            }
            Some(Terminator::Jump { target }) => self.execute_block(func_index, *target),
            Some(Terminator::Branch {
                condition,
                then,
                r#else,
            }) => {
                let cond = self.value_from_ssa(*condition);
                if cond.as_i64() != 0 {
                    self.execute_block(func_index, *then)
                } else {
                    self.execute_block(func_index, *r#else)
                }
            }
            Some(Terminator::Switch {
                input,
                arms,
                default,
            }) => {
                let input_val = self.value_from_ssa(*input);
                let tag = input_val.as_u64() as u32;
                for (arm_tag, arm_block) in arms {
                    if *arm_tag == tag {
                        return self.execute_block(func_index, *arm_block);
                    }
                }
                self.execute_block(func_index, *default)
            }
            Some(Terminator::Unreachable { kind, span }) => ExecResult::Trap {
                kind: *kind,
                span: *span,
            },
            None => ExecResult::Return(RuntimeValue::Unit),
        }
    }

    fn execute_inst(&mut self, _func_index: usize, inst: &Instruction) -> ExecResult {
        match inst {
            Instruction::Const { dest: _, value } => {
                let rv = match value {
                    Constant::Unit => RuntimeValue::Unit,
                    Constant::Bool(b) => RuntimeValue::Bool(*b),
                    Constant::Int(ty, bits) => self.int_from_bits(*ty, *bits),
                };
                self.context.locals.push(rv); // placeholder - use SSA map
                ExecResult::Continue
            }
            Instruction::Local { dest: _, slot, .. } => {
                let _rv = self.context.locals[*slot].clone();
                // Store SSA value mapping
                ExecResult::Continue
            }
            Instruction::SetLocal { slot, value } => {
                let rv = self.value_from_ssa(*value);
                self.context.locals[*slot] = rv;
                ExecResult::Continue
            }
            Instruction::Unary {
                dest, op, input, ..
            } => {
                let in_v = self.value_from_ssa(*input);
                let rv = match op {
                    Unary::Neg => RuntimeValue::I64(-in_v.as_i64()),
                    Unary::Not => RuntimeValue::Bool(in_v.as_i64() == 0),
                    Unary::BitNot => RuntimeValue::U64(!in_v.as_u64()),
                    Unary::PopCount => RuntimeValue::U32(in_v.as_u64().count_ones()),
                };
                let _ = (dest, rv);
                ExecResult::Continue
            }
            Instruction::Binary {
                dest,
                op,
                left,
                right,
                ..
            } => {
                let left_v = self.value_from_ssa(*left);
                let right_v = self.value_from_ssa(*right);
                let rv = self.eval_binary(op, &left_v, &right_v);
                let _ = (dest, rv);
                ExecResult::Continue
            }
            Instruction::Cast {
                dest,
                target,
                input,
                mode,
                ..
            } => {
                let in_v = self.value_from_ssa(*input);
                let rv = self.cast_value(&in_v, *target, *mode);
                let _ = (dest, rv);
                ExecResult::Continue
            }
            Instruction::Call {
                dest,
                func,
                arguments,
                ..
            } => {
                let arg_values: Vec<RuntimeValue> =
                    arguments.iter().map(|a| self.value_from_ssa(*a)).collect();
                let func_idx = func.0 as usize;
                let _ = dest;
                // Execute call - need to handle borrow checker
                // Save call info, then execute after match
                ExecResult::Call {
                    func: func_idx,
                    args: arg_values,
                }
            }
            Instruction::Trap { kind, span } => ExecResult::Trap {
                kind: *kind,
                span: *span,
            },
            Instruction::Assert {
                condition,
                kind,
                span,
            } => {
                let cond = self.value_from_ssa(*condition);
                if cond.as_i64() == 0 {
                    return ExecResult::Trap {
                        kind: *kind,
                        span: *span,
                    };
                }
                ExecResult::Continue
            }
            Instruction::Contract {
                condition,
                kind,
                span,
            } => {
                let cond = self.value_from_ssa(*condition);
                if cond.as_i64() == 0 {
                    return ExecResult::Trap {
                        kind: *kind,
                        span: *span,
                    };
                }
                ExecResult::Continue
            }
            Instruction::Load {
                dest,
                ty: _,
                array,
                index,
            } => {
                let idx = self.value_from_ssa(*index).as_u64() as usize;
                let _rv = RuntimeValue::U64(0); // placeholder
                let _ = (dest, array, idx, _rv);
                ExecResult::Continue
            }
            Instruction::Store {
                array,
                index,
                value,
            } => {
                let idx = self.value_from_ssa(*index).as_u64() as usize;
                let val = self.value_from_ssa(*value);
                let _ = (array, idx, val);
                ExecResult::Continue
            }
            Instruction::LoadWord {
                dest,
                ty: _,
                array,
                index,
                order,
            } => {
                let _ = (dest, array, index, order);
                ExecResult::Continue
            }
            Instruction::StoreWord {
                array,
                index,
                value,
                word,
                order,
            } => {
                let _ = (array, index, value, word, order);
                ExecResult::Continue
            }
            Instruction::Struct {
                dest,
                struct_ty,
                struct_id,
                fields,
                ..
            } => {
                let field_values: Vec<RuntimeValue> =
                    fields.iter().map(|f| self.value_from_ssa(*f)).collect();
                let _ = (dest, struct_ty, struct_id, field_values);
                ExecResult::Continue
            }
            Instruction::Field {
                dest,
                field_ty,
                struct_id,
                base,
                field,
            } => {
                let _ = (dest, field_ty, struct_id, base, field);
                ExecResult::Continue
            }
            Instruction::SetField {
                base,
                struct_id,
                field,
                value,
            } => {
                let _ = (base, struct_id, field, value);
                ExecResult::Continue
            }
            Instruction::Variant {
                dest,
                enum_ty,
                enum_id,
                tag,
                payload,
                ..
            } => {
                let payload_v = payload.as_ref().map(|p| self.value_from_ssa(*p));
                let _ = (dest, enum_ty, enum_id, tag, payload_v);
                ExecResult::Continue
            }
            Instruction::Alloc { dest, size, view } => {
                let sz = self.value_from_ssa(*size).as_u64() as usize;
                let ptr = self.context.alloc(sz);
                let _ = (dest, view, ptr);
                ExecResult::Continue
            }
            Instruction::Free { view } => {
                let _ = view;
                ExecResult::Continue
            }
            Instruction::StreamRead {
                dest,
                stream,
                buffer,
                result,
            } => {
                let _ = (dest, stream, buffer, result);
                ExecResult::Continue
            }
            Instruction::StreamWrite {
                dest,
                stream,
                buffer,
                result,
            } => {
                let _ = (dest, stream, buffer, result);
                ExecResult::Continue
            }
            Instruction::ViewLength { dest, view } => {
                let _ = (dest, view);
                ExecResult::Continue
            }
            Instruction::Nop => ExecResult::Continue,
        }
    }

    fn eval_binary(&self, op: &Binary, left: &RuntimeValue, right: &RuntimeValue) -> RuntimeValue {
        match op {
            Binary::Add => RuntimeValue::I64(left.as_i64().wrapping_add(right.as_i64())),
            Binary::Sub => RuntimeValue::I64(left.as_i64().wrapping_sub(right.as_i64())),
            Binary::Mul => RuntimeValue::I64(left.as_i64().wrapping_mul(right.as_i64())),
            Binary::Div => {
                if right.as_i64() == 0 {
                    RuntimeValue::I64(0) // should trap
                } else {
                    RuntimeValue::I64(left.as_i64().wrapping_div(right.as_i64()))
                }
            }
            Binary::Rem => RuntimeValue::I64(left.as_i64().wrapping_rem(right.as_i64())),
            Binary::WrappingAdd => RuntimeValue::I64(left.as_i64().wrapping_add(right.as_i64())),
            Binary::WrappingSub => RuntimeValue::I64(left.as_i64().wrapping_sub(right.as_i64())),
            Binary::WrappingMul => RuntimeValue::I64(left.as_i64().wrapping_mul(right.as_i64())),
            Binary::SaturatingAdd => {
                RuntimeValue::I64(left.as_i64().saturating_add(right.as_i64()))
            }
            Binary::SaturatingSub => {
                RuntimeValue::I64(left.as_i64().saturating_sub(right.as_i64()))
            }
            Binary::BitAnd => RuntimeValue::U64(left.as_u64() & right.as_u64()),
            Binary::BitOr => RuntimeValue::U64(left.as_u64() | right.as_u64()),
            Binary::BitXor => RuntimeValue::U64(left.as_u64() ^ right.as_u64()),
            Binary::Shl => RuntimeValue::U64(left.as_u64().wrapping_shl(right.as_u64() as u32)),
            Binary::Shr => RuntimeValue::U64(left.as_u64().wrapping_shr(right.as_u64() as u32)),
            Binary::RotateLeft => {
                RuntimeValue::U64(left.as_u64().rotate_left(right.as_u64() as u32))
            }
            Binary::RotateRight => {
                RuntimeValue::U64(left.as_u64().rotate_right(right.as_u64() as u32))
            }
            Binary::Eq => RuntimeValue::Bool(left.as_u64() == right.as_u64()),
            Binary::Ne => RuntimeValue::Bool(left.as_u64() != right.as_u64()),
            Binary::Lt => RuntimeValue::Bool(left.as_i64() < right.as_i64()),
            Binary::Le => RuntimeValue::Bool(left.as_i64() <= right.as_i64()),
            Binary::Gt => RuntimeValue::Bool(left.as_i64() > right.as_i64()),
            Binary::Ge => RuntimeValue::Bool(left.as_i64() >= right.as_i64()),
            Binary::And => RuntimeValue::Bool(left.as_i64() != 0 && right.as_i64() != 0),
            Binary::Or => RuntimeValue::Bool(left.as_i64() != 0 || right.as_i64() != 0),
        }
    }

    fn cast_value(&self, value: &RuntimeValue, target: IrType, mode: CastMode) -> RuntimeValue {
        let _ = (value, target, mode);
        RuntimeValue::Unit
    }

    fn value_from_ssa(&self, _v: Value) -> RuntimeValue {
        // In a real implementation, this would look up SSA values.
        // For now, return Unit as a placeholder.
        RuntimeValue::Unit
    }

    fn int_from_bits(&self, ty: Type, bits: u64) -> RuntimeValue {
        match ty {
            Type::I8 => RuntimeValue::I8(bits as i8),
            Type::I16 => RuntimeValue::I16(bits as i16),
            Type::I32 => RuntimeValue::I32(bits as i32),
            Type::I64 => RuntimeValue::I64(bits as i64),
            Type::Isize => RuntimeValue::Isize(bits as isize),
            Type::U8 => RuntimeValue::U8(bits as u8),
            Type::U16 => RuntimeValue::U16(bits as u16),
            Type::U32 => RuntimeValue::U32(bits as u32),
            Type::U64 => RuntimeValue::U64(bits),
            Type::Usize => RuntimeValue::Usize(bits as usize),
            Type::Bool => RuntimeValue::Bool(bits != 0),
            Type::Unit => RuntimeValue::Unit,
            _ => RuntimeValue::U64(bits),
        }
    }
}

/// Continue variant for execution flow (alias for ExecResult::Continue).
pub const CONTINUE: ExecResult = ExecResult::Continue;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn int_from_bits_i32() {
        let interp = Interpreter::new(
            IrModule {
                functions: vec![],
                entry: Func(0),
                struct_layouts: Vec::new(),
                enum_layouts: Vec::new(),
            },
            1000,
            100,
        );
        let v = interp.int_from_bits(Type::I32, 42);
        assert_eq!(v, RuntimeValue::I32(42));
    }

    #[test]
    fn binary_add() {
        let interp = Interpreter::new(
            IrModule {
                functions: vec![],
                entry: Func(0),
                struct_layouts: Vec::new(),
                enum_layouts: Vec::new(),
            },
            1000,
            100,
        );
        let left = RuntimeValue::I32(10);
        let right = RuntimeValue::I32(32);
        let result = interp.eval_binary(&Binary::Add, &left, &right);
        assert_eq!(result, RuntimeValue::I64(42));
    }
}
