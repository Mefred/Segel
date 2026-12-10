//! Execute verified Segel IR directly, with indexed registers and bounded frames.

use segel_core::{ByteOrder, Layout, Span, Trap, Type, Value as CoreValue};
use segel_ir::{Instruction, IrFunction, Module, Terminator, Value, ValueType, scalar::*};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum RuntimeValue {
    Unit,
    Bool(bool),
    I8(i8),
    I16(i16),
    I32(i32),
    I64(i64),
    Isize(i64),
    U8(u8),
    U16(u16),
    U32(u32),
    U64(u64),
    Usize(u64),
}

impl RuntimeValue {
    pub fn ty(self) -> Type {
        match self {
            Self::Unit => Type::Unit,
            Self::Bool(_) => Type::Bool,
            Self::I8(_) => Type::I8,
            Self::I16(_) => Type::I16,
            Self::I32(_) => Type::I32,
            Self::I64(_) => Type::I64,
            Self::Isize(_) => Type::Isize,
            Self::U8(_) => Type::U8,
            Self::U16(_) => Type::U16,
            Self::U32(_) => Type::U32,
            Self::U64(_) => Type::U64,
            Self::Usize(_) => Type::Usize,
        }
    }

    pub fn to_core(self) -> CoreValue {
        match self {
            Self::Unit => CoreValue::Unit,
            Self::Bool(bit) => CoreValue::Bool(bit),
            _ => CoreValue::Int(self.ty(), self.bits()),
        }
    }

    pub fn from_core(value: &CoreValue) -> Option<Self> {
        match *value {
            CoreValue::Unit => Some(Self::Unit),
            CoreValue::Bool(bit) => Some(Self::Bool(bit)),
            CoreValue::Int(ty, bits) if ty.width().is_some_and(|_| bits <= mask(ty)) => {
                Some(Self::from_bits(ty, bits))
            }
            _ => None,
        }
    }

    fn bits(self) -> u64 {
        match self {
            Self::Unit => 0,
            Self::Bool(bit) => u64::from(bit),
            Self::I8(value) => u64::from(value as u8),
            Self::I16(value) => u64::from(value as u16),
            Self::I32(value) => u64::from(value as u32),
            Self::I64(value) | Self::Isize(value) => value as u64,
            Self::U8(value) => u64::from(value),
            Self::U16(value) => u64::from(value),
            Self::U32(value) => u64::from(value),
            Self::U64(value) | Self::Usize(value) => value,
        }
    }

    fn from_bits(ty: Type, bits: u64) -> Self {
        match ty {
            Type::Unit => Self::Unit,
            Type::Bool => Self::Bool(bits != 0),
            Type::I8 => Self::I8(bits as i8),
            Type::I16 => Self::I16(bits as i16),
            Type::I32 => Self::I32(bits as i32),
            Type::I64 => Self::I64(bits as i64),
            Type::Isize => Self::Isize(bits as i64),
            Type::U8 => Self::U8(bits as u8),
            Type::U16 => Self::U16(bits as u16),
            Type::U32 => Self::U32(bits as u32),
            Type::U64 => Self::U64(bits),
            Type::Usize => Self::Usize(bits),
            Type::Enum(_) | Type::Struct(_) => unreachable!("verified scalar type"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "status", content = "value", rename_all = "snake_case")]
pub enum ExecResult {
    Return(RuntimeValue),
    Trap { kind: Trap, span: Span },
    OutOfFuel,
    MaxDepthExceeded,
    MemoryLimitExceeded,
    InvalidInvocation(String),
    InvalidIr(String),
}

pub struct Interpreter {
    module: Module,
    layouts: Result<Vec<FrameLayout>, String>,
    fuel: u64,
    max_depth: u64,
    max_memory: usize,
}

struct FrameLayout {
    arrays: Vec<usize>,
    array_bytes: usize,
    total_bytes: usize,
}

struct Frame {
    function: usize,
    block: usize,
    pc: usize,
    return_to: Option<Value>,
    registers: Vec<u64>,
    locals: Vec<u64>,
    memory: Vec<u8>,
}

impl Frame {
    fn new(
        function: usize,
        code: &IrFunction,
        layout: &FrameLayout,
        return_to: Option<Value>,
    ) -> Self {
        Self {
            function,
            block: 0,
            pc: 0,
            return_to,
            registers: vec![0; code.values.len()],
            locals: vec![0; code.locals.len()],
            memory: vec![0; layout.array_bytes],
        }
    }

    fn get(&self, value: Value) -> u64 {
        self.registers[value.0 as usize]
    }

    fn set(&mut self, value: Value, bits: u64) {
        self.registers[value.0 as usize] = bits;
    }
}

impl Interpreter {
    pub fn new(module: Module, fuel: u64, max_depth: u64) -> Self {
        let layouts = module
            .verify()
            .map_err(|error| error.to_string())
            .and_then(|()| {
                module
                    .functions
                    .iter()
                    .map(|function| {
                        let mut array_bytes = 0usize;
                        let mut arrays = Vec::with_capacity(function.arrays.len());
                        for array in &function.arrays {
                            arrays.push(array_bytes);
                            array_bytes = array_bytes
                                .checked_add(array.length as usize * array.stride() as usize)
                                .ok_or("frame layout exceeds address space")?;
                        }
                        let total_bytes = array_bytes
                            .checked_add(std::mem::size_of::<Frame>())
                            .and_then(|size| {
                                size.checked_add(
                                    (function.values.len() + function.locals.len())
                                        .checked_mul(8)?,
                                )
                            })
                            .ok_or("frame layout exceeds address space")?;
                        Ok(FrameLayout {
                            arrays,
                            array_bytes,
                            total_bytes,
                        })
                    })
                    .collect()
            });
        Self {
            module,
            layouts,
            fuel,
            max_depth,
            max_memory: 64 << 20,
        }
    }

    pub fn module(&self) -> &Module {
        &self.module
    }

    pub fn with_memory_limit(mut self, bytes: usize) -> Self {
        self.max_memory = bytes;
        self
    }

    /// Each invocation gets a fresh frame stack and the full execution budget.
    pub fn call(&self, function: usize, arguments: Vec<RuntimeValue>) -> ExecResult {
        let layouts = match &self.layouts {
            Ok(layouts) => layouts,
            Err(error) => return ExecResult::InvalidIr(error.clone()),
        };
        let Some(code) = self.module.functions.get(function) else {
            return ExecResult::InvalidInvocation(format!("unknown function index {function}"));
        };
        if code.parameters.len() != arguments.len() {
            return ExecResult::InvalidInvocation(format!(
                "expected {} arguments, got {}",
                code.parameters.len(),
                arguments.len()
            ));
        }
        for (index, (&ty, arg)) in code.parameters.iter().zip(&arguments).enumerate() {
            if arg.ty() != ty {
                return ExecResult::InvalidInvocation(format!(
                    "argument {index} requires {ty:?}, got {:?}",
                    arg.ty()
                ));
            }
        }
        if self.max_depth == 0 {
            return ExecResult::MaxDepthExceeded;
        }
        let mut memory = layouts[function].total_bytes;
        if memory > self.max_memory {
            return ExecResult::MemoryLimitExceeded;
        }
        let mut initial = Frame::new(function, code, &layouts[function], None);
        for (slot, value) in initial.registers.iter_mut().zip(arguments) {
            *slot = value.bits();
        }
        let mut stack = vec![initial];
        let mut fuel = self.fuel;
        loop {
            let Some(remaining) = fuel.checked_sub(1) else {
                return ExecResult::OutOfFuel;
            };
            fuel = remaining;
            let frame = stack.last_mut().unwrap();
            let code = &self.module.functions[frame.function];
            let block = &code.blocks[frame.block];
            if let Some(inst) = block.instructions.get(frame.pc) {
                frame.pc += 1;
                if let Instruction::Call {
                    dest,
                    function,
                    arguments,
                } = inst
                {
                    if stack.len() as u64 >= self.max_depth {
                        return ExecResult::MaxDepthExceeded;
                    }
                    let callee = function.0 as usize;
                    let layout = &layouts[callee];
                    if layout.total_bytes > self.max_memory - memory {
                        return ExecResult::MemoryLimitExceeded;
                    }
                    memory += layout.total_bytes;
                    let mut called =
                        Frame::new(callee, &self.module.functions[callee], layout, Some(*dest));
                    let caller = stack.last().unwrap();
                    for (slot, &value) in called.registers.iter_mut().zip(arguments) {
                        *slot = caller.get(value);
                    }
                    stack.push(called);
                } else if let Err(error) = execute(inst, frame, code, &layouts[frame.function]) {
                    return error;
                }
                continue;
            }
            frame.pc = 0;
            match block.terminator {
                Terminator::Return { value } => {
                    let result = frame.get(value);
                    let return_to = frame.return_to;
                    memory -= layouts[frame.function].total_bytes;
                    stack.pop();
                    if let Some(dest) = return_to {
                        stack.last_mut().unwrap().set(dest, result);
                    } else {
                        return ExecResult::Return(RuntimeValue::from_bits(code.result, result));
                    }
                }
                Terminator::Jump { target } => frame.block = target.0 as usize,
                Terminator::Branch { condition, yes, no } => {
                    frame.block = if frame.get(condition) != 0 {
                        yes.0
                    } else {
                        no.0
                    } as usize;
                }
            }
        }
    }
}

fn execute(
    inst: &Instruction,
    frame: &mut Frame,
    code: &IrFunction,
    layout: &FrameLayout,
) -> Result<(), ExecResult> {
    let ty = |value: Value| match code.values[value.0 as usize] {
        ValueType::Scalar(ty) | ValueType::Address(ty) => ty,
    };
    let (dest, result) = match *inst {
        Instruction::Constant { dest, bits, .. } => (dest, bits),
        Instruction::ReadLocal { dest, slot } => (dest, frame.locals[slot]),
        Instruction::WriteLocal { slot, value } => {
            frame.locals[slot] = frame.get(value);
            return Ok(());
        }
        Instruction::Unary {
            dest,
            operator,
            input,
        } => (dest, unary(operator, ty(input), frame.get(input))),
        Instruction::Binary {
            dest,
            operator,
            left,
            right,
        } => {
            let result =
                binary(operator, ty(left), frame.get(left), frame.get(right)).ok_or_else(|| {
                    ExecResult::InvalidIr("integer operation reached without its guard".into())
                })?;
            (dest, result)
        }
        Instruction::Overflow {
            dest,
            overflow,
            operator,
            left,
            right,
        } => {
            let ty = ty(left);
            let (result, flag) = overflowing(operator, ty, frame.get(left), frame.get(right));
            frame.set(overflow, u64::from(flag));
            (dest, result)
        }
        Instruction::Convert {
            dest,
            target,
            input,
        } => (dest, convert(ty(input), target, frame.get(input))),
        Instruction::Select {
            dest,
            condition,
            yes,
            no,
        } => (
            dest,
            frame.get(if frame.get(condition) != 0 { yes } else { no }),
        ),
        Instruction::Guard {
            condition,
            kind,
            span,
        } => {
            if frame.get(condition) == 0 {
                return Err(ExecResult::Trap { kind, span });
            }
            return Ok(());
        }
        Instruction::Address {
            dest,
            array,
            index,
            access,
            span,
        } => {
            let info = code.arrays[array];
            let index = frame.get(index);
            if index >= u64::from(info.accessible_indices(access)) {
                return Err(ExecResult::Trap {
                    kind: Trap::IndexOutOfBounds,
                    span,
                });
            }
            let offset = layout.arrays[array] as u64 + index * u64::from(info.stride());
            (dest, offset)
        }
        Instruction::Load {
            dest,
            address,
            order,
        } => {
            let size = Layout::scalar(ty(address)).size as usize;
            let offset = frame.get(address) as usize;
            let mut bytes = [0; 8];
            bytes[..size].copy_from_slice(&frame.memory[offset..offset + size]);
            if order == ByteOrder::Big {
                bytes[..size].reverse();
            }
            (dest, u64::from_le_bytes(bytes))
        }
        Instruction::Store {
            address,
            value,
            order,
        } => {
            let size = Layout::scalar(ty(address)).size as usize;
            let offset = frame.get(address) as usize;
            let mut bytes = frame.get(value).to_le_bytes();
            if order == ByteOrder::Big {
                bytes[..size].reverse();
            }
            frame.memory[offset..offset + size].copy_from_slice(&bytes[..size]);
            return Ok(());
        }
        Instruction::Fill { array, value } => {
            let info = code.arrays[array];
            let stride = info.stride() as usize;
            let start = layout.arrays[array];
            let end = start + info.length as usize * stride;
            let bytes = frame.get(value).to_le_bytes();
            for target in frame.memory[start..end].chunks_exact_mut(stride) {
                target.copy_from_slice(&bytes[..stride]);
            }
            return Ok(());
        }
        Instruction::InitBytes { array, ref bytes } => {
            let start = layout.arrays[array];
            frame.memory[start..start + bytes.len()].copy_from_slice(bytes);
            return Ok(());
        }
        Instruction::Call { .. } => unreachable!("handled by the frame stack"),
    };
    frame.set(dest, result);
    Ok(())
}
