//! Execute verified Segel IR directly, with indexed registers and bounded frames.

use segel_core::{ByteOrder, Parameter, Span, Trap, Type, Value as CoreValue};
use segel_ir::{
    Instruction, IrFunction, MemoryBase, Module, Terminator, Value, ValueType, scalar::*,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

mod observe;
use observe::{Event, Observer};
pub use observe::{ObservationOptions, Observations};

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
    ReturnAggregate {
        name: String,
        fields: BTreeMap<String, RuntimeValue>,
    },
    ReturnVariant {
        name: String,
        #[serde(flatten)]
        value: EnumValue,
    },
    Trap {
        kind: Trap,
        span: Span,
    },
    OutOfFuel,
    MaxDepthExceeded,
    MemoryLimitExceeded,
    InvalidInvocation(String),
    InvalidIr(String),
}

impl ExecResult {
    pub fn is_return(&self) -> bool {
        matches!(
            self,
            Self::Return(_) | Self::ReturnAggregate { .. } | Self::ReturnVariant { .. }
        )
    }
}

pub enum Input {
    Scalar(RuntimeValue),
    Slice(Vec<SliceValue>),
    Aggregate(BTreeMap<String, RuntimeValue>),
    Variant(EnumValue),
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct EnumValue {
    pub variant: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<EnumPayload>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum EnumPayload {
    Scalar(RuntimeValue),
    Variant(Box<EnumValue>),
    Aggregate(BTreeMap<String, RuntimeValue>),
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum SliceValue {
    Scalar(RuntimeValue),
    Aggregate(BTreeMap<String, RuntimeValue>),
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Mutation {
    pub argument: usize,
    pub values: Vec<SliceValue>,
}

pub struct Invocation {
    pub result: ExecResult,
    pub mutated: Vec<Mutation>,
}

impl Invocation {
    fn failed(result: ExecResult) -> Self {
        Self {
            result,
            mutated: Vec::new(),
        }
    }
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
    has_extra: bool,
    has_enum_locals: bool,
    total_bytes: usize,
}

impl FrameLayout {
    fn new(function: &IrFunction, module: &Module) -> Result<Self, String> {
        let mut array_bytes = 0usize;
        let mut arrays = Vec::with_capacity(function.arrays.len());
        for array in &function.arrays {
            arrays.push(array_bytes);
            array_bytes = array_bytes
                .checked_add(array.length as usize * array.stride(module) as usize)
                .ok_or("frame layout exceeds address space")?;
        }
        let has_extra = function.values.iter().copied().any(has_extra_word);
        let has_enum_locals = function.locals.iter().any(|ty| matches!(ty, Type::Enum(_)));
        let regs = function
            .values
            .len()
            .checked_mul(if has_extra { 2 } else { 1 })
            .and_then(|size| {
                let local_words =
                    function
                        .locals
                        .len()
                        .checked_mul(if has_enum_locals { 2 } else { 1 })?;
                size.checked_add(local_words)
            })
            .and_then(|words| words.checked_mul(8))
            .ok_or("frame layout exceeds address space")?;
        let total_bytes = array_bytes
            .checked_add(std::mem::size_of::<Frame>())
            .and_then(|size| size.checked_add(regs))
            .ok_or("frame layout exceeds address space")?;
        Ok(Self {
            arrays,
            array_bytes,
            has_extra,
            has_enum_locals,
            total_bytes,
        })
    }
}

fn has_extra_word(ty: ValueType) -> bool {
    matches!(ty, ValueType::View(_) | ValueType::Scalar(Type::Enum(_)))
}

struct Frame {
    function: usize,
    block: usize,
    pc: usize,
    return_to: Option<Value>,
    registers: Vec<u64>,
    locals: Vec<u64>,
    extra: Vec<u64>,
    local_tags: Vec<u64>,
    memory_base: usize,
}

impl Frame {
    fn new(
        function: usize,
        code: &IrFunction,
        layout: &FrameLayout,
        return_to: Option<Value>,
        memory: &mut Vec<u8>,
    ) -> Self {
        let memory_base = memory.len();
        memory.resize(memory_base + layout.array_bytes, 0);
        Self {
            function,
            block: 0,
            pc: 0,
            return_to,
            registers: vec![0; code.values.len()],
            locals: vec![0; code.locals.len()],
            extra: vec![
                0;
                if layout.has_extra {
                    code.values.len()
                } else {
                    0
                }
            ],
            local_tags: vec![
                0;
                if layout.has_enum_locals {
                    code.locals.len()
                } else {
                    0
                }
            ],
            memory_base,
        }
    }

    fn get(&self, value: Value) -> u64 {
        self.registers[value.0 as usize]
    }

    fn set(&mut self, value: Value, bits: u64) {
        self.registers[value.0 as usize] = bits;
    }

    fn extra(&self, value: Value) -> u64 {
        self.extra[value.0 as usize]
    }

    fn set_extra(&mut self, value: Value, bits: u64) {
        self.extra[value.0 as usize] = bits;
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
                    .map(|function| FrameLayout::new(function, &module))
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

    pub fn replace_function(&mut self, index: usize, function: IrFunction) -> Result<(), String> {
        self.module
            .verify_replacement(index, &function)
            .map_err(|error| error.to_string())?;
        let layouts = self.layouts.as_mut().map_err(|error| error.clone())?;
        let layout = FrameLayout::new(&function, &self.module)?;
        self.module.functions[index] = function;
        layouts[index] = layout;
        Ok(())
    }

    pub fn with_memory_limit(mut self, bytes: usize) -> Self {
        self.max_memory = bytes;
        self
    }

    /// Each invocation gets a fresh frame stack and the full execution budget.
    pub fn call(&self, function: usize, arguments: Vec<RuntimeValue>) -> ExecResult {
        self.invoke(function, arguments.into_iter().map(Input::Scalar).collect())
            .result
    }

    pub fn invoke(&self, function: usize, arguments: Vec<Input>) -> Invocation {
        self.invoke_inner::<false>(function, arguments, &mut Observer::default())
    }

    pub fn invoke_observed(
        &self,
        function: usize,
        arguments: Vec<Input>,
        options: ObservationOptions,
    ) -> (Invocation, Observations) {
        if let Err(error) = options.validate() {
            return (
                Invocation::failed(ExecResult::InvalidInvocation(error)),
                Observations::default(),
            );
        }
        let mut observer = Observer::new(options);
        let invocation = self.invoke_inner::<true>(function, arguments, &mut observer);
        (invocation, observer.finish(&self.module))
    }

    fn invoke_inner<const OBSERVE: bool>(
        &self,
        function: usize,
        arguments: Vec<Input>,
        observer: &mut Observer,
    ) -> Invocation {
        let layouts = match &self.layouts {
            Ok(layouts) => layouts,
            Err(error) => return Invocation::failed(ExecResult::InvalidIr(error.clone())),
        };
        let Some(code) = self.module.functions.get(function) else {
            return Invocation::failed(ExecResult::InvalidInvocation(format!(
                "unknown function index {function}"
            )));
        };
        if code.parameters.len() != arguments.len() {
            return Invocation::failed(ExecResult::InvalidInvocation(format!(
                "expected {} arguments, got {}",
                code.parameters.len(),
                arguments.len()
            )));
        }
        if self.max_depth == 0 {
            return Invocation::failed(ExecResult::MaxDepthExceeded);
        }
        let initial_bytes = layouts[function].total_bytes;
        if initial_bytes > self.max_memory {
            return Invocation::failed(ExecResult::MemoryLimitExceeded);
        }
        let mut memory = Vec::new();
        let mut registers = Vec::with_capacity(arguments.len());
        let mut mutable = Vec::new();
        for (index, (&parameter, arg)) in code.parameters.iter().zip(arguments).enumerate() {
            match (parameter, arg) {
                (Parameter::Scalar(ty), Input::Scalar(value)) if ty == value.ty() => {
                    registers.push((value.bits(), None));
                }
                (Parameter::Scalar(ty @ Type::Struct(_)), Input::Aggregate(fields)) => {
                    let Some(bits) = encode_fields(&self.module, ty, &fields) else {
                        return Invocation::failed(ExecResult::InvalidInvocation(format!(
                            "incorrect fields in argument {index}"
                        )));
                    };
                    registers.push((bits, None));
                }
                (Parameter::Scalar(ty @ Type::Enum(_)), Input::Variant(value)) => {
                    let Some((payload, tag)) = encode_variant(&self.module, ty, &value) else {
                        return Invocation::failed(ExecResult::InvalidInvocation(format!(
                            "incorrect variant or payload in argument {index}"
                        )));
                    };
                    registers.push((payload, Some(tag)));
                }
                (Parameter::View(view), Input::Slice(values)) => {
                    let stride = self.module.storage_size(view.element) as usize;
                    if values.len() > (self.max_memory - initial_bytes - memory.len()) / stride {
                        return Invocation::failed(ExecResult::MemoryLimitExceeded);
                    }
                    let start = memory.len();
                    registers.push((start as u64, Some(values.len() as u64)));
                    for (element, value) in values.into_iter().enumerate() {
                        let bits = match value {
                            SliceValue::Scalar(value) if value.ty() == view.element => {
                                Some(value.bits())
                            }
                            SliceValue::Aggregate(fields) => {
                                encode_fields(&self.module, view.element, &fields)
                            }
                            _ => None,
                        };
                        let Some(bits) = bits else {
                            return Invocation::failed(ExecResult::InvalidInvocation(format!(
                                "incorrect type at element {element} of argument {index}"
                            )));
                        };
                        memory.extend_from_slice(&bits.to_le_bytes()[..stride]);
                    }
                    if view.mutable {
                        mutable.push((index, start..memory.len(), view.element, stride));
                    }
                }
                _ => {
                    return Invocation::failed(ExecResult::InvalidInvocation(format!(
                        "argument {index} disagrees with {parameter:?}"
                    )));
                }
            }
        }
        let mut initial = Frame::new(function, code, &layouts[function], None, &mut memory);
        for (index, (bits, extra)) in registers.into_iter().enumerate() {
            initial.registers[index] = bits;
            if let Some(extra) = extra {
                initial.extra[index] = extra;
            }
        }

        let result =
            self.execute::<OBSERVE>(initial, layouts, &mut memory, initial_bytes, observer);
        let mutated = mutable
            .into_iter()
            .map(|(argument, range, ty, stride)| {
                let values = memory[range]
                    .chunks_exact(stride)
                    .map(|bytes| {
                        let bits = read_word(bytes, ByteOrder::Little);
                        if let Some(layout) = self.module.packed_struct(ty) {
                            SliceValue::Aggregate(decode_fields(layout, bits))
                        } else {
                            SliceValue::Scalar(RuntimeValue::from_bits(ty, bits))
                        }
                    })
                    .collect();
                Mutation { argument, values }
            })
            .collect();
        Invocation { result, mutated }
    }

    fn execute<const OBSERVE: bool>(
        &self,
        initial: Frame,
        layouts: &[FrameLayout],
        memory: &mut Vec<u8>,
        frame_bytes: usize,
        observer: &mut Observer,
    ) -> ExecResult {
        let mut used = frame_bytes + initial.memory_base;
        if OBSERVE {
            observer.push(initial.locals.len());
        }
        let mut stack = vec![initial];
        let mut fuel = self.fuel;
        loop {
            let depth = stack.len() as u64;
            let frame = stack.last_mut().unwrap();
            let pc = frame.pc;
            let Some(remaining) = fuel.checked_sub(1) else {
                if OBSERVE {
                    observer.failure(frame, &self.module, pc);
                }
                return ExecResult::OutOfFuel;
            };
            fuel = remaining;
            let code = &self.module.functions[frame.function];
            let block = &code.blocks[frame.block];
            if OBSERVE && pc == 0 {
                observer.enter(frame);
            }
            if let Some(inst) = block.instructions.get(pc) {
                frame.pc += 1;
                if let Instruction::Call {
                    dest,
                    function,
                    arguments,
                } = inst
                {
                    if depth >= self.max_depth {
                        if OBSERVE {
                            observer.failure(frame, &self.module, pc);
                        }
                        return ExecResult::MaxDepthExceeded;
                    }
                    let callee = function.0 as usize;
                    let layout = &layouts[callee];
                    if layout.total_bytes > self.max_memory - used {
                        if OBSERVE {
                            observer.failure(frame, &self.module, pc);
                        }
                        return ExecResult::MemoryLimitExceeded;
                    }
                    if OBSERVE {
                        observer.trace(frame, pc, Event::Call(callee));
                    }
                    used += layout.total_bytes;
                    let mut called = Frame::new(
                        callee,
                        &self.module.functions[callee],
                        layout,
                        Some(*dest),
                        memory,
                    );
                    for (index, &value) in arguments.iter().enumerate() {
                        called.registers[index] = frame.get(value);
                        if has_extra_word(code.values[value.0 as usize]) {
                            called.extra[index] = frame.extra(value);
                        }
                    }
                    if OBSERVE {
                        observer.push(called.locals.len());
                    }
                    stack.push(called);
                } else if let Err(error) = execute(
                    inst,
                    frame,
                    code,
                    &layouts[frame.function],
                    memory,
                    &self.module,
                ) {
                    if OBSERVE {
                        observer.failure(frame, &self.module, pc);
                    }
                    return error;
                } else if OBSERVE && let Instruction::WriteLocal { slot, .. } = inst {
                    observer.write_local(*slot);
                }
                continue;
            }
            frame.pc = 0;
            match block.terminator {
                Terminator::Return { value } => {
                    if OBSERVE {
                        observer.trace(frame, pc, Event::Return);
                        observer.pop();
                    }
                    let result = frame.get(value);
                    let tag = matches!(code.result, Type::Enum(_)).then(|| frame.extra(value));
                    let return_to = frame.return_to;
                    used -= layouts[frame.function].total_bytes;
                    memory.truncate(frame.memory_base);
                    stack.pop();
                    if let Some(dest) = return_to {
                        let caller = stack.last_mut().unwrap();
                        caller.set(dest, result);
                        if let Some(tag) = tag {
                            caller.set_extra(dest, tag);
                        }
                    } else {
                        if let Some(layout) = self.module.packed_struct(code.result) {
                            return ExecResult::ReturnAggregate {
                                name: layout.name.clone(),
                                fields: decode_fields(layout, result),
                            };
                        }
                        if let Some(tag) = tag {
                            return ExecResult::ReturnVariant {
                                name: self.module.inline_enum(code.result).unwrap().name.clone(),
                                value: decode_variant(&self.module, code.result, result, tag),
                            };
                        }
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
    memory: &mut [u8],
    module: &Module,
) -> Result<(), ExecResult> {
    let ty = |value: Value| match code.values[value.0 as usize] {
        ValueType::Scalar(ty) => ty,
        ValueType::Address(view) | ValueType::View(view) => view.element,
    };
    let (dest, result) = match *inst {
        Instruction::Constant { dest, bits, .. } => (dest, bits),
        Instruction::ReadLocal { dest, slot } => {
            if matches!(ty(dest), Type::Enum(_)) {
                frame.set_extra(dest, frame.local_tags[slot]);
            }
            (dest, frame.locals[slot])
        }
        Instruction::WriteLocal { slot, value } => {
            frame.locals[slot] = frame.get(value);
            if matches!(ty(value), Type::Enum(_)) {
                frame.local_tags[slot] = frame.extra(value);
            }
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
            let result = if matches!(ty(left), Type::Enum(_)) {
                let equal =
                    frame.get(left) == frame.get(right) && frame.extra(left) == frame.extra(right);
                u64::from(equal == (operator == segel_core::Binary::Eq))
            } else {
                binary(operator, ty(left), frame.get(left), frame.get(right))
                    .expect("verified total operation")
            };
            (dest, result)
        }
        Instruction::CheckedBinary {
            dest,
            operator,
            left,
            right,
            span,
        } => (
            dest,
            binary(operator, ty(left), frame.get(left), frame.get(right))
                .map_err(|kind| ExecResult::Trap { kind, span })?,
        ),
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
        } => {
            let input = if frame.get(condition) != 0 { yes } else { no };
            if matches!(ty(dest), Type::Enum(_)) {
                frame.set_extra(dest, frame.extra(input));
            }
            (dest, frame.get(input))
        }
        Instruction::PackStruct { dest, ref fields } => {
            let info = module
                .packed_struct(ty(dest))
                .expect("verified struct layout");
            let mut packed = 0;
            for (&value, field) in fields.iter().zip(&info.fields) {
                let (shift, _) = segel_ir::field_bits(field);
                packed |= frame.get(value) << shift;
            }
            (dest, packed)
        }
        Instruction::ExtractField { dest, base, field } => {
            let info = module
                .packed_struct(ty(base))
                .expect("verified struct layout");
            let (shift, mask) = segel_ir::field_bits(&info.fields[field]);
            (dest, (frame.get(base) >> shift) & mask)
        }
        Instruction::ReplaceField {
            dest,
            base,
            field,
            value,
        } => {
            let info = module
                .packed_struct(ty(base))
                .expect("verified struct layout");
            let (shift, mask) = segel_ir::field_bits(&info.fields[field]);
            (
                dest,
                (frame.get(base) & !(mask << shift)) | (frame.get(value) << shift),
            )
        }
        Instruction::PackVariant { dest, tag, payload } => {
            frame.set_extra(dest, u64::from(tag));
            let bits = payload.map_or(0, |value| {
                if matches!(ty(value), Type::Enum(_)) {
                    frame.extra(value)
                } else {
                    frame.get(value)
                }
            });
            (dest, bits)
        }
        Instruction::EnumTag { dest, input } => (dest, frame.extra(input)),
        Instruction::VariantPayload { dest, input, tag } => {
            let bits = if frame.extra(input) == u64::from(tag) {
                frame.get(input)
            } else {
                0
            };
            if matches!(ty(dest), Type::Enum(_)) {
                frame.set_extra(dest, bits);
                (dest, 0)
            } else {
                (dest, bits)
            }
        }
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
            base,
            index,
            access,
            span,
            bounds_proven,
        } => {
            let (ptr, len, stride) = frame_memory(frame, code, layout, base, module);
            let index = frame.get(index);
            if !bounds_proven {
                let elements = u64::from(module.storage_size(access) / stride);
                if !len.checked_sub(elements).is_some_and(|last| index <= last) {
                    return Err(ExecResult::Trap {
                        kind: Trap::IndexOutOfBounds,
                        span,
                    });
                }
            }
            (dest, ptr + index * u64::from(stride))
        }
        Instruction::Borrow {
            dest,
            base,
            range,
            span,
            ..
        } => {
            let (mut ptr, mut length, stride) = frame_memory(frame, code, layout, base, module);
            if let Some((start, end)) = range {
                let (start, end) = (frame.get(start), frame.get(end));
                if start > end || end > length {
                    return Err(ExecResult::Trap {
                        kind: Trap::IndexOutOfBounds,
                        span,
                    });
                }
                ptr += start * u64::from(stride);
                length = end - start;
            }
            frame.set_extra(dest, length);
            (dest, ptr)
        }
        Instruction::ViewLength { dest, view } => (dest, frame.extra(view)),
        Instruction::Load {
            dest,
            address,
            order,
        } => {
            let size = module.storage_size(ty(address)) as usize;
            let offset = frame.get(address) as usize;
            (dest, read_word(&memory[offset..offset + size], order))
        }
        Instruction::Store {
            address,
            value,
            order,
        } => {
            let size = module.storage_size(ty(address)) as usize;
            let offset = frame.get(address) as usize;
            let mut bytes = frame.get(value).to_le_bytes();
            if order == ByteOrder::Big {
                bytes[..size].reverse();
            }
            memory[offset..offset + size].copy_from_slice(&bytes[..size]);
            return Ok(());
        }
        Instruction::ArrayEqual { dest, left, right } => {
            let info = code.arrays[left];
            let size = info.length as usize * info.stride(module) as usize;
            let left = frame.memory_base + layout.arrays[left];
            let right = frame.memory_base + layout.arrays[right];
            (
                dest,
                u64::from(memory[left..left + size] == memory[right..right + size]),
            )
        }
        Instruction::Fill { array, value } => {
            let info = code.arrays[array];
            let stride = info.stride(module) as usize;
            let start = frame.memory_base + layout.arrays[array];
            let end = start + info.length as usize * stride;
            let bytes = frame.get(value).to_le_bytes();
            for target in memory[start..end].chunks_exact_mut(stride) {
                target.copy_from_slice(&bytes[..stride]);
            }
            return Ok(());
        }
        Instruction::InitArray {
            array,
            ref elements,
        } => {
            let stride = code.arrays[array].stride(module) as usize;
            let start = frame.memory_base + layout.arrays[array];
            for (index, &element) in elements.iter().enumerate() {
                let offset = start + index * stride;
                memory[offset..offset + stride]
                    .copy_from_slice(&frame.get(element).to_le_bytes()[..stride]);
            }
            return Ok(());
        }
        Instruction::InitBytes { array, ref bytes } => {
            let start = frame.memory_base + layout.arrays[array];
            memory[start..start + bytes.len()].copy_from_slice(bytes);
            return Ok(());
        }
        Instruction::Call { .. } => unreachable!("handled by the frame stack"),
    };
    frame.set(dest, result);
    Ok(())
}

fn frame_memory(
    frame: &Frame,
    code: &IrFunction,
    layout: &FrameLayout,
    base: MemoryBase,
    module: &Module,
) -> (u64, u64, u32) {
    match base {
        MemoryBase::Array(slot) => {
            let info = code.arrays[slot];
            (
                (frame.memory_base + layout.arrays[slot]) as u64,
                u64::from(info.length),
                info.stride(module),
            )
        }
        MemoryBase::View(view) => {
            let ValueType::View(ty) = code.values[view.0 as usize] else {
                unreachable!("verified view");
            };
            (
                frame.get(view),
                frame.extra(view),
                module.storage_size(ty.element),
            )
        }
    }
}

fn encode_variant(module: &Module, ty: Type, value: &EnumValue) -> Option<(u64, u64)> {
    let layout = module.inline_enum(ty)?;
    let (tag, variant) = layout
        .variants
        .iter()
        .enumerate()
        .find(|(_, variant)| variant.name == value.variant)?;
    let bits = match (variant.payload, &value.payload) {
        (None, None) => 0,
        (Some(ty), Some(EnumPayload::Scalar(value))) if ty == value.ty() => value.bits(),
        (Some(ty @ Type::Struct(_)), Some(EnumPayload::Aggregate(fields))) => {
            encode_fields(module, ty, fields)?
        }
        (Some(ty @ Type::Enum(_)), Some(EnumPayload::Variant(inner))) => {
            encode_variant(module, ty, inner)?.1
        }
        _ => return None,
    };
    Some((bits, tag as u64))
}

fn decode_variant(module: &Module, ty: Type, bits: u64, tag: u64) -> EnumValue {
    let variant = &module.inline_enum(ty).unwrap().variants[tag as usize];
    EnumValue {
        variant: variant.name.clone(),
        payload: variant.payload.map(|ty| match ty {
            Type::Enum(_) => EnumPayload::Variant(Box::new(decode_variant(module, ty, 0, bits))),
            Type::Struct(_) => {
                EnumPayload::Aggregate(decode_fields(module.packed_struct(ty).unwrap(), bits))
            }
            _ => EnumPayload::Scalar(RuntimeValue::from_bits(ty, bits)),
        }),
    }
}

fn encode_fields(
    module: &Module,
    ty: Type,
    fields: &BTreeMap<String, RuntimeValue>,
) -> Option<u64> {
    let layout = module.packed_struct(ty)?;
    if layout.fields.len() != fields.len() {
        return None;
    }
    let mut bits = 0;
    for field in &layout.fields {
        let value = fields
            .get(&field.name)
            .filter(|value| value.ty() == field.ty)?;
        let (shift, _) = segel_ir::field_bits(field);
        bits |= value.bits() << shift;
    }
    Some(bits)
}

fn decode_fields(layout: &segel_core::StructType, bits: u64) -> BTreeMap<String, RuntimeValue> {
    layout
        .fields
        .iter()
        .map(|field| {
            let (shift, mask) = segel_ir::field_bits(field);
            (
                field.name.clone(),
                RuntimeValue::from_bits(field.ty, (bits >> shift) & mask),
            )
        })
        .collect()
}

fn read_word(bytes: &[u8], order: ByteOrder) -> u64 {
    let mut word = [0; 8];
    word[..bytes.len()].copy_from_slice(bytes);
    if order == ByteOrder::Big {
        word[..bytes.len()].reverse();
    }
    u64::from_le_bytes(word)
}
