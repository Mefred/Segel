//! Execute verified Segel IR directly, with indexed registers and bounded frames.

use segel_core::{
    ByteOrder, ENUM_PAYLOAD_OFFSET, Host, IoError, Parameter, Span, Stream, Trap, Type,
    Value as CoreValue,
};
use segel_ir::{
    ALLOCATION_FAILURE, Instruction, IrFunction, MemoryBase, Module, StructBase, Terminator, Value,
    ValueType, scalar::*,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

mod heap;
mod observe;
use heap::Heap;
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
    F32(u32),
    F64(u64),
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
            Self::F32(_) => Type::F32,
            Self::F64(_) => Type::F64,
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
            Self::F32(x) => CoreValue::F32(x),
            Self::F64(x) => CoreValue::F64(x),
            _ => CoreValue::Int(self.ty(), self.bits()),
        }
    }

    pub fn from_core(value: &CoreValue) -> Option<Self> {
        match *value {
            CoreValue::F32(x) => Some(Self::F32(x)),
            CoreValue::F64(x) => Some(Self::F64(x)),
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
            Self::F32(value) | Self::U32(value) => u64::from(value),
            Self::F64(value) | Self::U64(value) | Self::Usize(value) => value,
        }
    }

    fn from_bits(ty: Type, bits: u64) -> Self {
        match ty {
            Type::Unit => Self::Unit,
            Type::Bool => Self::Bool(bits != 0),
            Type::I8 => Self::I8(bits as i8),
            Type::I16 => Self::I16(bits as i16),
            Type::I32 => Self::I32(bits as i32),
            Type::F32 => Self::F32(bits as u32),
            Type::F64 => Self::F64(bits),
            Type::I64 => Self::I64(bits as i64),
            Type::Isize => Self::Isize(bits as i64),
            Type::U8 => Self::U8(bits as u8),
            Type::U16 => Self::U16(bits as u16),
            Type::U32 => Self::U32(bits as u32),
            Type::U64 => Self::U64(bits),
            Type::Usize => Self::Usize(bits),
            Type::Enum(_) | Type::Struct(_) | Type::Boxed(_) => {
                unreachable!("verified scalar type")
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "status", content = "value", rename_all = "snake_case")]
pub enum ExecResult {
    Return(RuntimeValue),
    ReturnAggregate {
        name: String,
        fields: Fields,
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
    Aggregate(Fields),
    Variant(EnumValue),
    Capability(Stream),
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
    Aggregate(Fields),
}

pub type Fields = BTreeMap<String, FieldValue>;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum FieldValue {
    Scalar(RuntimeValue),
    Variant(EnumValue),
    Struct(Fields),
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum SliceValue {
    Scalar(RuntimeValue),
    Variant(EnumValue),
    Aggregate(Fields),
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
    limits: ExecutionLimits,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ExecutionLimits {
    pub fuel: u64,
    pub max_depth: u64,
    pub memory_bytes: usize,
}

impl Default for ExecutionLimits {
    fn default() -> Self {
        Self {
            fuel: 1_000_000,
            max_depth: 256,
            memory_bytes: 64 << 20,
        }
    }
}

struct FrameLayout {
    arrays: Vec<usize>,
    indirect_values: Vec<Option<usize>>,
    indirect_locals: Vec<Option<usize>>,
    storage_bytes: usize,
    has_extra: bool,
    has_enum_locals: bool,
    total_bytes: usize,
}

impl FrameLayout {
    fn new(function: &IrFunction, module: &Module) -> Result<Self, String> {
        let mut storage_bytes = 0usize;
        let mut arrays = Vec::with_capacity(function.arrays.len());
        for array in &function.arrays {
            arrays.push(storage_bytes);
            storage_bytes = storage_bytes
                .checked_add(array.length as usize * array.stride(module) as usize)
                .ok_or("frame layout exceeds address space")?;
        }
        let mut allocate = |size: u32| -> Result<usize, String> {
            let offset = storage_bytes;
            storage_bytes = storage_bytes
                .checked_add(size as usize)
                .ok_or("frame layout exceeds address space")?;
            Ok(offset)
        };
        let mut indirect_values = Vec::new();
        let mut indirect_locals = Vec::new();
        if !module.structs.is_empty() || !module.wide_enums.is_empty() {
            for (value, layout) in module.aggregate_temporaries(function) {
                if indirect_values.is_empty() {
                    indirect_values.resize(function.values.len(), None);
                }
                indirect_values[value.0 as usize] = Some(allocate(layout.size)?);
            }
            for (index, &ty) in function.locals.iter().enumerate() {
                if let Some(layout) = module.indirect_layout(ty) {
                    if indirect_locals.is_empty() {
                        indirect_locals.resize(function.locals.len(), None);
                    }
                    indirect_locals[index] = Some(allocate(layout.size)?);
                }
            }
        }
        let has_extra = function.values.iter().any(|&ty| has_extra_word(module, ty));
        let has_enum_locals = function.locals.iter().any(|&ty| module.is_inline_enum(ty));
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
        let total_bytes = storage_bytes
            .checked_add(std::mem::size_of::<Frame>())
            .and_then(|size| size.checked_add(regs))
            .ok_or("frame layout exceeds address space")?;
        Ok(Self {
            arrays,
            indirect_values,
            indirect_locals,
            storage_bytes,
            has_extra,
            has_enum_locals,
            total_bytes,
        })
    }
}

fn has_extra_word(module: &Module, ty: ValueType) -> bool {
    match ty {
        ValueType::View(_) => true,
        ValueType::Scalar(ty) => module.is_inline_enum(ty),
        _ => false,
    }
}

#[derive(Clone, Copy)]
enum ReturnTo {
    Register(Value),
    Local(usize),
}

struct Frame {
    function: usize,
    block: usize,
    pc: usize,
    return_to: Option<ReturnTo>,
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
        return_to: Option<ReturnTo>,
        memory: &mut Vec<u8>,
    ) -> Self {
        let memory_base = memory.len();
        memory.resize(memory_base + layout.storage_bytes, 0);
        let mut locals = vec![0; code.locals.len()];
        for (local, offset) in locals.iter_mut().zip(&layout.indirect_locals) {
            if let Some(offset) = offset {
                *local = (memory_base + offset) as u64;
            }
        }
        Self {
            function,
            block: 0,
            pc: 0,
            return_to,
            registers: vec![0; code.values.len()],
            locals,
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

    fn snapshot(
        &self,
        layout: &FrameLayout,
        dest: Value,
        source: usize,
        size: usize,
        memory: &mut [u8],
    ) -> u64 {
        let destination = self.aggregate_offset(layout, dest);
        memory.copy_within(source..source + size, destination);
        destination as u64
    }

    fn aggregate_offset(&self, layout: &FrameLayout, dest: Value) -> usize {
        self.memory_base
            + layout.indirect_values[dest.0 as usize].expect("verified aggregate value")
    }
}

impl Interpreter {
    pub fn new(module: Module, fuel: u64, max_depth: u64) -> Self {
        Self::with_limits(
            module,
            ExecutionLimits {
                fuel,
                max_depth,
                ..ExecutionLimits::default()
            },
        )
    }

    pub fn with_limits(module: Module, limits: ExecutionLimits) -> Self {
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
            limits,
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

    pub fn relocate_functions(&mut self, functions: &[segel_core::Function]) {
        assert_eq!(functions.len(), self.module.functions.len());
        for (checked, ir) in functions.iter().zip(&mut self.module.functions) {
            ir.span_offset = checked.span_offset;
        }
    }

    pub fn with_memory_limit(mut self, bytes: usize) -> Self {
        self.limits.memory_bytes = bytes;
        self
    }

    /// Each invocation gets a fresh frame stack and the full execution budget.
    pub fn call(&self, function: usize, arguments: Vec<RuntimeValue>) -> ExecResult {
        self.invoke(function, arguments.into_iter().map(Input::Scalar).collect())
            .result
    }

    pub fn invoke(&self, function: usize, arguments: Vec<Input>) -> Invocation {
        self.invoke_inner::<false>(
            function,
            arguments,
            &mut Observer::default(),
            None,
            self.limits,
        )
    }

    pub fn invoke_observed(
        &self,
        function: usize,
        arguments: Vec<Input>,
        options: ObservationOptions,
    ) -> (Invocation, Observations) {
        self.observe(function, arguments, options, None, self.limits)
    }

    pub fn invoke_hosted(
        &self,
        function: usize,
        arguments: Vec<Input>,
        host: &mut dyn Host,
        options: Option<ObservationOptions>,
    ) -> (Invocation, Option<Observations>) {
        self.invoke_bounded(function, arguments, self.limits, Some(host), options)
    }

    /// Apply invocation-specific budgets without rebuilding verified IR or frames.
    pub fn invoke_bounded(
        &self,
        function: usize,
        arguments: Vec<Input>,
        limits: ExecutionLimits,
        host: Option<&mut dyn Host>,
        options: Option<ObservationOptions>,
    ) -> (Invocation, Option<Observations>) {
        if let Some(options) = options {
            let (invocation, observations) =
                self.observe(function, arguments, options, host, limits);
            (invocation, Some(observations))
        } else {
            (
                self.invoke_inner::<false>(
                    function,
                    arguments,
                    &mut Observer::default(),
                    host,
                    limits,
                ),
                None,
            )
        }
    }

    fn observe(
        &self,
        function: usize,
        arguments: Vec<Input>,
        options: ObservationOptions,
        host: Option<&mut dyn Host>,
        limits: ExecutionLimits,
    ) -> (Invocation, Observations) {
        if let Err(error) = options.validate() {
            return (
                Invocation::failed(ExecResult::InvalidInvocation(error)),
                Observations::default(),
            );
        }
        let mut observer = Observer::new(options);
        let invocation =
            self.invoke_inner::<true>(function, arguments, &mut observer, host, limits);
        (invocation, observer.finish(&self.module))
    }

    fn invoke_inner<const OBSERVE: bool>(
        &self,
        function: usize,
        arguments: Vec<Input>,
        observer: &mut Observer,
        host: Option<&mut dyn Host>,
        limits: ExecutionLimits,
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
        if limits.max_depth == 0 {
            return Invocation::failed(ExecResult::MaxDepthExceeded);
        }
        let initial_bytes = layouts[function].total_bytes;
        if initial_bytes > limits.memory_bytes {
            return Invocation::failed(ExecResult::MemoryLimitExceeded);
        }
        let mut memory = Vec::new();
        let mut registers = Vec::with_capacity(arguments.len());
        let mut mutable = Vec::new();
        for (index, (&parameter, arg)) in code.parameters.iter().zip(arguments).enumerate() {
            match (parameter, arg) {
                (Parameter::Scalar(ty), _) if self.module.needs_drop(ty) => {
                    return Invocation::failed(ExecResult::InvalidInvocation(
                        "cannot supply a heap owner from outside the interpreter".into(),
                    ));
                }
                (Parameter::Stream(stream), Input::Capability(grant)) if stream == grant => {
                    if host.is_none() {
                        return Invocation::failed(ExecResult::InvalidInvocation(
                            "stream argument requires a host provider".into(),
                        ));
                    }
                    registers.push((0, None));
                }
                (Parameter::Scalar(ty), Input::Scalar(value)) if ty == value.ty() => {
                    registers.push((value.bits(), None));
                }
                (Parameter::Scalar(ty @ Type::Struct(_)), Input::Aggregate(fields)) => {
                    let mut word = [0; 8];
                    let indirect = self.module.indirect_layout(ty).is_some();
                    let size = self.module.storage_size(ty) as usize;
                    let offset = memory.len();
                    let target = if indirect {
                        if size > limits.memory_bytes - initial_bytes - offset {
                            return Invocation::failed(ExecResult::MemoryLimitExceeded);
                        }
                        memory.resize(offset + size, 0);
                        &mut memory[offset..]
                    } else {
                        &mut word[..size]
                    };
                    if encode_fields(&self.module, ty, &fields, target).is_none() {
                        return Invocation::failed(ExecResult::InvalidInvocation(format!(
                            "incorrect fields in argument {index}"
                        )));
                    }
                    let bits = if indirect {
                        offset as u64
                    } else {
                        u64::from_le_bytes(word)
                    };
                    registers.push((bits, None));
                }
                (Parameter::Scalar(ty @ Type::Enum(_)), Input::Variant(value)) => {
                    let encoded = if let Some(layout) = self.module.indirect_layout(ty) {
                        let offset = memory.len();
                        let size = layout.size as usize;
                        if size > limits.memory_bytes - initial_bytes - offset {
                            return Invocation::failed(ExecResult::MemoryLimitExceeded);
                        }
                        memory.resize(offset + size, 0);
                        encode_enum_storage(&self.module, ty, &value, &mut memory[offset..])
                            .map(|()| (offset as u64, None))
                    } else {
                        encode_variant(&self.module, ty, &value)
                            .map(|(payload, tag)| (payload, Some(tag)))
                    };
                    let Some(encoded) = encoded else {
                        return Invocation::failed(ExecResult::InvalidInvocation(format!(
                            "incorrect variant or payload in argument {index}"
                        )));
                    };
                    registers.push(encoded);
                }
                (Parameter::View(view), Input::Slice(values)) => {
                    if view.nominal.is_some() {
                        return Invocation::failed(ExecResult::InvalidInvocation(
                            "a nominal view requires a checked owner, use a Segel wrapper".into(),
                        ));
                    }
                    let stride = self.module.storage_size(view.element) as usize;
                    if values.len() > (limits.memory_bytes - initial_bytes - memory.len()) / stride
                    {
                        return Invocation::failed(ExecResult::MemoryLimitExceeded);
                    }
                    let start = memory.len();
                    registers.push((start as u64, Some(values.len() as u64)));
                    memory.resize(start + values.len() * stride, 0);
                    for (element, (value, target)) in values
                        .into_iter()
                        .zip(memory[start..].chunks_exact_mut(stride))
                        .enumerate()
                    {
                        let result = match value {
                            SliceValue::Scalar(value) if value.ty() == view.element => {
                                target.copy_from_slice(&value.bits().to_le_bytes()[..stride]);
                                Some(())
                            }
                            SliceValue::Aggregate(fields) => {
                                encode_fields(&self.module, view.element, &fields, target)
                            }
                            SliceValue::Variant(value) => {
                                encode_enum_storage(&self.module, view.element, &value, target)
                            }
                            _ => None,
                        };
                        if result.is_none() {
                            return Invocation::failed(ExecResult::InvalidInvocation(format!(
                                "incorrect type at element {element} of argument {index}"
                            )));
                        }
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

        let result = self.execute::<OBSERVE>(initial, layouts, &mut memory, observer, host, limits);
        let mutated = mutable
            .into_iter()
            .map(|(argument, range, ty, stride)| {
                let values = memory[range]
                    .chunks_exact(stride)
                    .map(|bytes| {
                        if matches!(ty, Type::Enum(_)) {
                            SliceValue::Variant(decode_enum_storage(&self.module, ty, bytes))
                        } else if self.module.struct_type(ty).is_some() {
                            SliceValue::Aggregate(decode_fields(&self.module, ty, bytes))
                        } else {
                            let bits = read_word(bytes, ByteOrder::Little);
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
        observer: &mut Observer,
        mut host: Option<&mut dyn Host>,
        limits: ExecutionLimits,
    ) -> ExecResult {
        let mut used = layouts[initial.function].total_bytes + initial.memory_base;
        if OBSERVE {
            observer.push(initial.locals.len());
        }
        let mut stack = vec![initial];
        let mut fuel = limits.fuel;
        let mut heap = Heap::default();
        loop {
            let depth = stack.len() as u64;
            let frame = stack.last_mut().unwrap();
            let pc = frame.pc;
            let Some(remaining) = fuel.checked_sub(1) else {
                if OBSERVE {
                    observer.failure(frame, &self.module, pc, memory);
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
                let call = match inst {
                    Instruction::Call {
                        dest,
                        function,
                        arguments,
                    } => Some((ReturnTo::Register(*dest), function, arguments)),
                    Instruction::CallInto {
                        slot,
                        function,
                        arguments,
                    } => Some((ReturnTo::Local(*slot), function, arguments)),
                    _ => None,
                };
                if let Some((dest, function, arguments)) = call {
                    if depth >= limits.max_depth {
                        if OBSERVE {
                            observer.failure(frame, &self.module, pc, memory);
                        }
                        return ExecResult::MaxDepthExceeded;
                    }
                    let callee = function.0 as usize;
                    let layout = &layouts[callee];
                    if layout.total_bytes > limits.memory_bytes - used {
                        if OBSERVE {
                            observer.failure(frame, &self.module, pc, memory);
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
                        Some(dest),
                        memory,
                    );
                    for (index, &value) in arguments.iter().enumerate() {
                        called.registers[index] = frame.get(value);
                        if has_extra_word(&self.module, code.values[value.0 as usize]) {
                            called.extra[index] = frame.extra(value);
                        }
                    }
                    if OBSERVE {
                        observer.push(called.locals.len());
                    }
                    stack.push(called);
                } else {
                    let result = match *inst {
                        Instruction::StreamIo {
                            dest,
                            capability,
                            buffer,
                        } => {
                            let ValueType::Capability(stream) = code.values[capability.0 as usize]
                            else {
                                unreachable!("verified stream capability");
                            };
                            let start = frame.get(buffer);
                            let len = frame.extra(buffer);
                            fuel.checked_sub(len).ok_or(ExecResult::OutOfFuel).and_then(
                                |remaining| {
                                    fuel = remaining;
                                    let host =
                                        host.as_mut().expect("invocation supplied stream provider");
                                    let (payload, tag) = stream_transfer(
                                        stream,
                                        heap.bytes_mut(memory, start, len as usize),
                                        &mut **host,
                                    )?;
                                    frame.set(dest, payload);
                                    frame.set_extra(dest, tag);
                                    Ok(())
                                },
                            )
                        }
                        Instruction::Application {
                            dest,
                            operation,
                            argument,
                            buffer,
                        } => {
                            let value = argument.map_or(0, |arg| frame.get(arg));
                            let len = buffer.map_or(0, |buffer| frame.extra(buffer));
                            let grants = &self.module.capabilities;
                            let invalid = match operation {
                                segel_core::ApplicationOp::Present => {
                                    len != grants.graphics.unwrap().bytes()
                                }
                                segel_core::ApplicationOp::SleepMs => {
                                    value > segel_core::MAX_SLEEP_MS
                                }
                                segel_core::ApplicationOp::Held
                                | segel_core::ApplicationOp::Pressed
                                | segel_core::ApplicationOp::Released => {
                                    value >= grants.input.as_ref().unwrap().bindings.len() as u64
                                }
                                segel_core::ApplicationOp::SubmitPcm => {
                                    !grants.audio.unwrap().valid_submission(len)
                                }
                                segel_core::ApplicationOp::HeldMask => {
                                    value >= grants.input.as_ref().unwrap().groups.len() as u64
                                }
                                _ => false,
                            };
                            if invalid {
                                frame.set(dest, 0);
                                Ok(())
                            } else {
                                fuel.checked_sub(len).ok_or(ExecResult::OutOfFuel).and_then(|remaining| {
                                    fuel = remaining;
                                    let bytes: &[u8] = match buffer {
                                        Some(buffer) => heap.bytes_mut(memory, frame.get(buffer), len as usize),
                                        None => &[],
                                    };
                                    let bits = host.as_mut()
                                        .and_then(|host| host.application(operation, value, bytes))
                                        .ok_or_else(|| ExecResult::InvalidInvocation("application operation requires a simulator host".into()))?;
                                    if (operation.result() == Type::Bool && bits > 1)
                                        || (operation.result() == Type::U32 && bits > u64::from(u32::MAX))
                                    {
                                        return Err(ExecResult::InvalidInvocation("host returned an invalid application value".into()));
                                    }
                                    frame.set(dest, bits);
                                    Ok(())
                                })
                            }
                        }
                        Instruction::Allocate {
                            dest,
                            size,
                            span,
                            box_slice,
                            success,
                        } => {
                            let count = frame.get(size);
                            let ValueType::View(view) = code.values[dest.0 as usize] else {
                                unreachable!("verified allocation view");
                            };
                            let stride = u64::from(self.module.storage_size(view.element));
                            let header = if box_slice {
                                segel_core::BOX_SLICE_HEADER
                            } else {
                                0
                            };
                            let payload_limit = self.module.heap_limit().checked_sub(header);
                            let address =
                                if payload_limit.is_none_or(|limit| count > limit / stride) {
                                    Ok(None)
                                } else {
                                    let bytes = count * stride + header;
                                    if !heap.fits_budget(bytes, self.module.heap_budget) {
                                        Ok(None)
                                    } else if bytes > (limits.memory_bytes - used) as u64
                                        || bytes > u64::from(u32::MAX)
                                    {
                                        Err(ExecResult::MemoryLimitExceeded)
                                    } else if let Some(remaining) =
                                        fuel.checked_sub(bytes.div_ceil(4096))
                                    {
                                        fuel = remaining;
                                        heap.allocate(bytes as usize).inspect(|address| {
                                            if address.is_some() {
                                                used += bytes as usize;
                                            }
                                        })
                                    } else {
                                        Err(ExecResult::OutOfFuel)
                                    }
                                };
                            address.and_then(|address| {
                                if let Some(success) = success {
                                    frame.set(success, u64::from(address.is_some()));
                                } else if address.is_none() {
                                    return Err(ExecResult::Trap {
                                        kind: ALLOCATION_FAILURE,
                                        span,
                                    });
                                }
                                frame.set(dest, address.map_or(0, |base| base + header));
                                frame.set_extra(dest, count);
                                Ok(())
                            })
                        }
                        Instruction::Release { owner } => {
                            used -= heap.release(Heap::base(frame.get(owner)));
                            Ok(())
                        }
                        Instruction::DropBox { value } => {
                            let ValueType::Scalar(ty) = code.values[value.0 as usize] else {
                                unreachable!("verified owning value");
                            };
                            let tag = if self.module.is_inline_enum(ty) {
                                frame.extra(value)
                            } else {
                                0
                            };
                            used -= release_owner(
                                &mut heap,
                                &self.module,
                                ty,
                                frame.get(value),
                                tag,
                                memory,
                            );
                            Ok(())
                        }
                        Instruction::DropBoxSlot { slot } => {
                            let ty = code.locals[slot];
                            let tag = if self.module.is_inline_enum(ty) {
                                frame.local_tags[slot]
                            } else {
                                0
                            };
                            used -= release_owner(
                                &mut heap,
                                &self.module,
                                ty,
                                frame.locals[slot],
                                tag,
                                memory,
                            );
                            clear_owner(frame, slot, ty, &self.module, memory);
                            Ok(())
                        }
                        _ => execute(
                            inst,
                            frame,
                            code,
                            &layouts[frame.function],
                            memory,
                            &mut heap,
                            &self.module,
                        ),
                    };
                    if let Err(error) = result {
                        if OBSERVE {
                            observer.failure(frame, &self.module, pc, memory);
                        }
                        return match error {
                            ExecResult::Trap { kind, span } => ExecResult::Trap {
                                kind,
                                span: span.shifted(code.span_offset.unwrap_or_default()),
                            },
                            other => other,
                        };
                    }
                    if OBSERVE {
                        match *inst {
                            Instruction::WriteLocal { slot, .. } => observer.write_local(slot),
                            Instruction::MoveLocal { slot, .. }
                            | Instruction::DropBoxSlot { slot } => observer.move_local(slot),
                            _ => {}
                        }
                    }
                }
                continue;
            }
            frame.pc = 0;
            match block.terminator {
                Terminator::Return { value } => {
                    let result = frame.get(value);
                    if OBSERVE {
                        observer.trace(frame, pc, Event::Return);
                        observer.returned(frame.function, code.result, result);
                        observer.pop();
                    }
                    let tag = self
                        .module
                        .is_inline_enum(code.result)
                        .then(|| frame.extra(value));
                    let indirect = self.module.indirect_layout(code.result);
                    let return_to = frame.return_to;
                    used -= layouts[frame.function].total_bytes;
                    let memory_base = frame.memory_base;
                    stack.pop();
                    if let Some(dest) = return_to {
                        let caller = stack.last_mut().unwrap();
                        match dest {
                            ReturnTo::Register(dest) => {
                                let result = if let Some(record) = indirect {
                                    caller.snapshot(
                                        &layouts[caller.function],
                                        dest,
                                        result as usize,
                                        record.size as usize,
                                        memory,
                                    )
                                } else {
                                    result
                                };
                                caller.set(dest, result);
                                if let Some(tag) = tag {
                                    caller.set_extra(dest, tag);
                                }
                            }
                            ReturnTo::Local(slot) => {
                                let source = result as usize;
                                let size =
                                    indirect.expect("verified wide struct return").size as usize;
                                memory.copy_within(
                                    source..source + size,
                                    caller.locals[slot] as usize,
                                );
                                if OBSERVE {
                                    observer.write_local(slot);
                                }
                            }
                        }
                        memory.truncate(memory_base);
                    } else {
                        if let Some(layout) = self.module.struct_type(code.result) {
                            let word = result.to_le_bytes();
                            let bytes = if indirect.is_some() {
                                &memory[result as usize..result as usize + layout.size as usize]
                            } else {
                                &word[..layout.size as usize]
                            };
                            return ExecResult::ReturnAggregate {
                                name: layout.name.clone(),
                                fields: decode_fields(&self.module, code.result, bytes),
                            };
                        }
                        if let Some(layout) = self.module.enum_type(code.result) {
                            return ExecResult::ReturnVariant {
                                name: layout.name.clone(),
                                value: decode_frame_variant(
                                    &self.module,
                                    code.result,
                                    result,
                                    tag.unwrap_or(0),
                                    memory,
                                ),
                            };
                        }
                        if self.module.needs_drop(code.result) {
                            return ExecResult::InvalidInvocation(
                                "a Box cannot leave the invocation".into(),
                            );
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
    heap: &mut Heap,
    module: &Module,
) -> Result<(), ExecResult> {
    let ty = |value: Value| match code.values[value.0 as usize] {
        ValueType::Scalar(ty) => ty,
        ValueType::Address(view) | ValueType::View(view) => view.element,
        ValueType::Capability(_) => unreachable!("erased capability"),
    };
    let (dest, result) = match *inst {
        Instruction::Constant { dest, bits, .. } => (dest, bits),
        Instruction::ReadLocal { dest, slot } | Instruction::MoveLocal { dest, slot } => {
            let mut bits = frame.locals[slot];
            if module.is_inline_enum(ty(dest)) {
                frame.set_extra(dest, frame.local_tags[slot]);
            } else if let Some(record) = module.indirect_layout(ty(dest)) {
                bits = frame.snapshot(layout, dest, bits as usize, record.size as usize, memory);
            }
            if matches!(inst, Instruction::MoveLocal { .. }) && module.needs_drop(ty(dest)) {
                clear_owner(frame, slot, ty(dest), module, memory);
            }
            (dest, bits)
        }
        Instruction::WriteLocal { slot, value } => {
            if let Some(record) = module.indirect_layout(ty(value)) {
                let source = frame.get(value) as usize;
                memory.copy_within(
                    source..source + record.size as usize,
                    frame.locals[slot] as usize,
                );
            } else {
                frame.locals[slot] = frame.get(value);
                if module.is_inline_enum(ty(value)) {
                    frame.local_tags[slot] = frame.extra(value);
                }
            }
            return Ok(());
        }
        Instruction::InitBoxSlot { slot } => {
            clear_owner(frame, slot, code.locals[slot], module, memory);
            return Ok(());
        }
        Instruction::AdoptBox { dest, allocation } => {
            let pointer = Heap::base(frame.get(allocation));
            if matches!(ty(dest), Type::Boxed(element) if element.is_slice()) {
                heap.region_bytes_mut(pointer, segel_core::BOX_SLICE_HEADER as usize)
                    .copy_from_slice(&frame.extra(allocation).to_le_bytes());
            }
            frame.set(allocation, 0);
            (dest, pointer)
        }
        Instruction::OpenBox { dest, owner } => {
            let Type::Boxed(element) = ty(owner) else {
                unreachable!("verified Box")
            };
            let (data, length) = box_view(heap, frame.get(owner), element);
            frame.set_extra(dest, length);
            (dest, data)
        }
        Instruction::BorrowBox {
            dest,
            slot,
            ref path,
            ..
        } => {
            let (element, offset) = module
                .box_field(code.locals[slot], path)
                .expect("verified Box");
            let pointer = if path.is_empty() {
                frame.locals[slot]
            } else {
                let at = frame.locals[slot] as usize + offset as usize;
                read_word(&memory[at..at + 8], ByteOrder::Little)
            };
            let (data, length) = box_view(heap, pointer, element);
            frame.set_extra(dest, length);
            (dest, data)
        }
        Instruction::EndBoxBorrow { view } => {
            frame.set(view, 0);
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
                let left_bits = frame.get(left);
                let right_bits = frame.get(right);
                let equal = if let Some(layout) = module.indirect_layout(ty(left)) {
                    let size = layout.size as usize;
                    let left = left_bits as usize;
                    let right = right_bits as usize;
                    memory[left..left + size] == memory[right..right + size]
                } else {
                    left_bits == right_bits && frame.extra(left) == frame.extra(right)
                };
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
        Instruction::FloatCast {
            dest,
            target,
            input,
            bitcast,
            span,
        } => (
            dest,
            float_cast(ty(input), target, frame.get(input), bitcast)
                .map_err(|kind| ExecResult::Trap { kind, span })?,
        ),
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
            if module.is_inline_enum(ty(dest)) {
                frame.set_extra(dest, frame.extra(input));
            }
            (dest, frame.get(input))
        }
        Instruction::PackStruct { dest, ref fields } => {
            let ty = ty(dest);
            let info = module.struct_type(ty).expect("verified struct layout");
            if module.indirect_layout(ty).is_some() {
                let offset = frame.aggregate_offset(layout, dest);
                memory[offset..offset + info.size as usize].fill(0);
                for (&value, field) in fields.iter().zip(&info.fields) {
                    store_register(
                        module,
                        field.ty,
                        frame,
                        value,
                        offset + field.offset as usize,
                        memory,
                    );
                }
                (dest, offset as u64)
            } else {
                let mut packed = 0;
                for (&value, field) in fields.iter().zip(&info.fields) {
                    let (shift, _) = segel_ir::field_bits(field);
                    packed |= frame.get(value) << shift;
                }
                (dest, packed)
            }
        }
        Instruction::ExtractField { dest, base, field } => {
            let info = module
                .struct_type(ty(base))
                .expect("verified struct layout");
            let field = &info.fields[field];
            let bits = frame.get(base);
            if module.indirect_layout(ty(base)).is_some() {
                let offset = bits as usize + field.offset as usize;
                if module.indirect_layout(field.ty).is_some() {
                    (dest, offset as u64)
                } else if module.is_inline_enum(field.ty) {
                    (
                        dest,
                        read_inline_variant(frame, dest, &memory[offset..offset + 16]),
                    )
                } else {
                    let size = module.storage_size(field.ty) as usize;
                    (
                        dest,
                        read_word(&memory[offset..offset + size], ByteOrder::Little),
                    )
                }
            } else {
                let (shift, mask) = segel_ir::field_bits(field);
                (dest, (bits >> shift) & mask)
            }
        }
        Instruction::ReplaceField {
            dest,
            base,
            field,
            value,
        } => {
            let info = module
                .struct_type(ty(base))
                .expect("verified struct layout");
            let field = &info.fields[field];
            if module.indirect_layout(ty(base)).is_some() {
                let offset = frame.snapshot(
                    layout,
                    dest,
                    frame.get(base) as usize,
                    info.size as usize,
                    memory,
                );
                store_register(
                    module,
                    field.ty,
                    frame,
                    value,
                    offset as usize + field.offset as usize,
                    memory,
                );
                (dest, offset)
            } else {
                let (shift, mask) = segel_ir::field_bits(field);
                (
                    dest,
                    (frame.get(base) & !(mask << shift)) | (frame.get(value) << shift),
                )
            }
        }
        Instruction::ExchangeField {
            dest,
            slot,
            field,
            value,
        } => {
            if let Some(record) = module.packed_struct(code.locals[slot]) {
                let (shift, mask) = segel_ir::field_bits(&record.fields[field]);
                let old = (frame.locals[slot] >> shift) & mask;
                frame.locals[slot] =
                    (frame.locals[slot] & !(mask << shift)) | (frame.get(value) << shift);
                frame.set(dest, old);
                return Ok(());
            }
            let (ty, offset) = field_place(frame, code, module, StructBase::Local(slot), &[field]);
            let size = module.storage_size(ty) as usize;
            if module.is_inline_enum(ty) {
                let bytes = heap.bytes_mut(memory, offset, size);
                let old = read_inline_variant(frame, dest, bytes);
                bytes.copy_from_slice(&inline_variant_bytes(frame.get(value), frame.extra(value)));
                (dest, old)
            } else {
                let old = if module.indirect_layout(ty).is_some() {
                    snapshot_place(frame, layout, dest, offset, size, memory, heap)
                } else {
                    read_word(heap.bytes_mut(memory, offset, size), ByteOrder::Little)
                };
                write_place(
                    module,
                    ty,
                    frame.get(value),
                    offset,
                    ByteOrder::Little,
                    memory,
                    heap,
                );
                (dest, old)
            }
        }
        Instruction::ReadField {
            dest,
            base,
            ref path,
        } => {
            if let StructBase::Local(slot) = base
                && let Some(record) = module.packed_struct(code.locals[slot])
            {
                let (shift, mask) = segel_ir::field_bits(&record.fields[path[0]]);
                frame.set(dest, (frame.locals[slot] >> shift) & mask);
                return Ok(());
            }
            let (ty, offset) = field_place(frame, code, module, base, path);
            let size = module.storage_size(ty) as usize;
            let bits = if module.indirect_layout(ty).is_some() {
                snapshot_place(frame, layout, dest, offset, size, memory, heap)
            } else if module.is_inline_enum(ty) {
                read_inline_variant(frame, dest, heap.bytes_mut(memory, offset, size))
            } else {
                read_word(heap.bytes_mut(memory, offset, size), ByteOrder::Little)
            };
            (dest, bits)
        }
        Instruction::WriteField {
            base,
            ref path,
            value,
        } => {
            if let StructBase::Local(slot) = base
                && let Some(record) = module.packed_struct(code.locals[slot])
            {
                let (shift, mask) = segel_ir::field_bits(&record.fields[path[0]]);
                frame.locals[slot] =
                    (frame.locals[slot] & !(mask << shift)) | (frame.get(value) << shift);
                return Ok(());
            }
            let (ty, offset) = field_place(frame, code, module, base, path);
            if module.is_inline_enum(ty) {
                heap.bytes_mut(memory, offset, 16)
                    .copy_from_slice(&inline_variant_bytes(frame.get(value), frame.extra(value)));
            } else {
                write_place(
                    module,
                    ty,
                    frame.get(value),
                    offset,
                    ByteOrder::Little,
                    memory,
                    heap,
                );
            }
            return Ok(());
        }
        Instruction::PackVariant { dest, tag, payload } => {
            if let Some(record) = module.indirect_layout(ty(dest)) {
                let offset = frame.aggregate_offset(layout, dest);
                memory[offset..offset + record.size as usize].fill(0);
                memory[offset..offset + 8].copy_from_slice(&u64::from(tag).to_le_bytes());
                if let Some(value) = payload {
                    let at = offset + ENUM_PAYLOAD_OFFSET as usize;
                    if module.is_inline_enum(ty(value)) {
                        memory[at..at + 8].copy_from_slice(&frame.get(value).to_le_bytes());
                        memory[at + 8..at + 16].copy_from_slice(&frame.extra(value).to_le_bytes());
                    } else {
                        store_value(
                            module,
                            ty(value),
                            frame.get(value),
                            at,
                            ByteOrder::Little,
                            memory,
                        );
                    }
                }
                frame.set(dest, offset as u64);
                return Ok(());
            }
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
        Instruction::EnumTag { dest, input } => {
            (dest, variant_tag(module, ty(input), input, frame, memory))
        }
        Instruction::VariantPayload {
            dest,
            input,
            tag,
            move_site,
        } => {
            let active = variant_tag(module, ty(input), input, frame, memory) == u64::from(tag);
            if let Some(span) = move_site
                && !active
            {
                return Err(ExecResult::Trap {
                    kind: Trap::AssertionFalse,
                    span,
                });
            }
            if module.indirect_layout(ty(input)).is_some() {
                let source = frame.get(input) as usize + ENUM_PAYLOAD_OFFSET as usize;
                let dest_ty = ty(dest);
                let bits = if let Some(record) = module.indirect_layout(dest_ty) {
                    let offset = frame.aggregate_offset(layout, dest);
                    let size = record.size as usize;
                    if active {
                        memory.copy_within(source..source + size, offset);
                    } else {
                        memory[offset..offset + size].fill(0);
                    }
                    offset as u64
                } else {
                    let size = if module.is_inline_enum(dest_ty) {
                        let tag = if active {
                            read_word(&memory[source + 8..source + 16], ByteOrder::Little)
                        } else {
                            0
                        };
                        frame.set_extra(dest, tag);
                        8
                    } else {
                        module.storage_size(dest_ty) as usize
                    };
                    if active {
                        read_word(&memory[source..source + size], ByteOrder::Little)
                    } else {
                        0
                    }
                };
                frame.set(dest, bits);
                return Ok(());
            }
            let bits = if active { frame.get(input) } else { 0 };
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
            let ty = ty(address);
            let size = module.storage_size(ty) as usize;
            let offset = frame.get(address);
            let bits = if module.indirect_layout(ty).is_some() {
                snapshot_place(frame, layout, dest, offset, size, memory, heap)
            } else if module.is_inline_enum(ty) {
                read_inline_variant(frame, dest, heap.bytes_mut(memory, offset, size))
            } else {
                read_word(heap.bytes_mut(memory, offset, size), order)
            };
            (dest, bits)
        }
        Instruction::Store {
            address,
            value,
            order,
        } => {
            let ty = ty(address);
            let bits = frame.get(value);
            let offset = frame.get(address);
            if module.is_inline_enum(ty) {
                heap.bytes_mut(memory, offset, 16)
                    .copy_from_slice(&inline_variant_bytes(bits, frame.extra(value)));
            } else {
                write_place(module, ty, bits, offset, order, memory, heap);
            }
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
            let bits = frame.get(value);
            if module.indirect_layout(info.element).is_some() {
                let source = bits as usize;
                for offset in (start..end).step_by(stride) {
                    memory.copy_within(source..source + stride, offset);
                }
            } else if module.is_inline_enum(info.element) {
                let bytes = inline_variant_bytes(bits, frame.extra(value));
                for target in memory[start..end].chunks_exact_mut(stride) {
                    target.copy_from_slice(&bytes);
                }
            } else {
                let bytes = bits.to_le_bytes();
                for target in memory[start..end].chunks_exact_mut(stride) {
                    target.copy_from_slice(&bytes[..stride]);
                }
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
                store_register(module, ty(element), frame, element, offset, memory);
            }
            return Ok(());
        }
        Instruction::InitBytes { array, ref bytes } => {
            let start = frame.memory_base + layout.arrays[array];
            memory[start..start + bytes.len()].copy_from_slice(bytes);
            return Ok(());
        }
        Instruction::Call { .. }
        | Instruction::CallInto { .. }
        | Instruction::StreamIo { .. }
        | Instruction::Application { .. }
        | Instruction::Allocate { .. }
        | Instruction::Release { .. }
        | Instruction::DropBox { .. }
        | Instruction::DropBoxSlot { .. } => {
            unreachable!("handled by the execution loop")
        }
    };
    frame.set(dest, result);
    Ok(())
}

fn clear_owner(frame: &mut Frame, slot: usize, ty: Type, module: &Module, memory: &mut [u8]) {
    if let Some(layout) = module.indirect_layout(ty) {
        let start = frame.locals[slot] as usize;
        memory[start..start + layout.size as usize].fill(0);
    } else {
        frame.locals[slot] = 0;
        if module.is_inline_enum(ty) {
            frame.local_tags[slot] = 0;
        }
    }
}

fn release_owner(
    heap: &mut Heap,
    module: &Module,
    ty: Type,
    value: u64,
    tag: u64,
    memory: &[u8],
) -> usize {
    let mut release_at = |ty: Type, at: usize| {
        let bits = if module.indirect_layout(ty).is_some() {
            at as u64
        } else {
            read_word(&memory[at..at + 8], ByteOrder::Little)
        };
        let tag = if module.is_inline_enum(ty) {
            read_word(&memory[at + 8..at + 16], ByteOrder::Little)
        } else {
            0
        };
        release_owner(heap, module, ty, bits, tag, memory)
    };
    if let Some(record) = module.struct_type(ty) {
        return record
            .fields
            .iter()
            .rev()
            .filter(|f| module.needs_drop(f.ty))
            .map(|f| release_at(f.ty, value as usize + f.offset as usize))
            .sum();
    }
    if let Some(definition) = module.enum_type(ty) {
        let at = value as usize;
        let wide = !module.is_inline_enum(ty);
        let active = if wide {
            read_word(&memory[at..at + 8], ByteOrder::Little)
        } else {
            tag
        };
        let Some(payload) = definition
            .variants
            .get(active as usize)
            .and_then(|v| v.payload)
            .filter(|&ty| module.needs_drop(ty))
        else {
            return 0;
        };
        if wide {
            return release_at(payload, at + ENUM_PAYLOAD_OFFSET as usize);
        }
        debug_assert!(matches!(payload, Type::Boxed(_)));
    }
    heap.release(value)
}

fn box_view(heap: &mut Heap, base: u64, element: segel_core::BoxElement) -> (u64, u64) {
    if element.is_slice() {
        let header = element.header();
        let length = u64::from_le_bytes(
            heap.region_bytes_mut(base, header as usize)
                .try_into()
                .expect("verified Box slice header"),
        );
        (base + header, length)
    } else {
        (base, 1)
    }
}

fn stream_transfer(
    stream: Stream,
    window: &mut [u8],
    host: &mut dyn Host,
) -> Result<(u64, u64), ExecResult> {
    if window.is_empty() {
        return Ok((0, 0));
    }
    let transfer = match stream {
        Stream::Stdin => match host.read(window.len()) {
            Ok(bytes) if bytes.len() <= window.len() => {
                window[..bytes.len()].copy_from_slice(&bytes);
                Ok(bytes.len())
            }
            Ok(_) => {
                return Err(ExecResult::InvalidInvocation(
                    "host read exceeded the view".into(),
                ));
            }
            Err(error) => Err(error),
        },
        Stream::Stdout => match host.write(window) {
            Ok(0) => Err(IoError::WouldBlock),
            Ok(count) if count > window.len() => {
                return Err(ExecResult::InvalidInvocation(
                    "host write exceeded the view".into(),
                ));
            }
            reply => reply,
        },
    };
    Ok(match transfer {
        Ok(count) => (count as u64, 0),
        Err(error) => (error as u64, 1),
    })
}

fn store_value(
    module: &Module,
    ty: Type,
    bits: u64,
    destination: usize,
    order: ByteOrder,
    memory: &mut [u8],
) {
    let size = module.storage_size(ty) as usize;
    if module.indirect_layout(ty).is_some() {
        let source = bits as usize;
        memory.copy_within(source..source + size, destination);
    } else {
        write_word(&mut memory[destination..destination + size], bits, order);
    }
}

fn store_register(
    module: &Module,
    ty: Type,
    frame: &Frame,
    value: Value,
    offset: usize,
    memory: &mut [u8],
) {
    if module.is_inline_enum(ty) {
        memory[offset..offset + 16]
            .copy_from_slice(&inline_variant_bytes(frame.get(value), frame.extra(value)));
    } else {
        store_value(
            module,
            ty,
            frame.get(value),
            offset,
            ByteOrder::Little,
            memory,
        );
    }
}

fn snapshot_place(
    frame: &Frame,
    layout: &FrameLayout,
    dest: Value,
    address: u64,
    size: usize,
    memory: &mut [u8],
    heap: &mut Heap,
) -> u64 {
    if !Heap::contains_address(address) {
        return frame.snapshot(layout, dest, address as usize, size, memory);
    }
    let offset = frame.aggregate_offset(layout, dest);
    memory[offset..offset + size].copy_from_slice(heap.region_bytes_mut(address, size));
    offset as u64
}

fn write_place(
    module: &Module,
    ty: Type,
    bits: u64,
    address: u64,
    order: ByteOrder,
    memory: &mut [u8],
    heap: &mut Heap,
) {
    if Heap::contains_address(address) {
        let target = heap.region_bytes_mut(address, module.storage_size(ty) as usize);
        if module.indirect_layout(ty).is_some() {
            let offset = bits as usize;
            target.copy_from_slice(&memory[offset..offset + target.len()]);
        } else {
            write_word(target, bits, order);
        }
    } else {
        store_value(module, ty, bits, address as usize, order, memory);
    }
}

fn write_word(destination: &mut [u8], bits: u64, order: ByteOrder) {
    let mut word = bits.to_le_bytes();
    let bytes = &mut word[..destination.len()];
    if order == ByteOrder::Big {
        bytes.reverse();
    }
    destination.copy_from_slice(bytes);
}

fn field_place(
    frame: &Frame,
    code: &IrFunction,
    module: &Module,
    base: StructBase,
    path: &[usize],
) -> (Type, u64) {
    let (ty, address) = match base {
        StructBase::Local(slot) => (code.locals[slot], frame.locals[slot]),
        StructBase::Address(address) => {
            let ValueType::Address(view) = code.values[address.0 as usize] else {
                unreachable!("verified struct address");
            };
            (view.element, frame.get(address))
        }
    };
    let (ty, offset) = module.field_path(ty, path).expect("verified field");
    (ty, address + u64::from(offset))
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

fn variant_tag(module: &Module, ty: Type, value: Value, frame: &Frame, memory: &[u8]) -> u64 {
    if module.is_inline_enum(ty) {
        frame.extra(value)
    } else {
        let offset = frame.get(value) as usize;
        read_word(&memory[offset..offset + 8], ByteOrder::Little)
    }
}

fn encode_enum_storage(
    module: &Module,
    ty: Type,
    value: &EnumValue,
    target: &mut [u8],
) -> Option<()> {
    if module.is_inline_enum(ty) {
        let (bits, tag) = encode_variant(module, ty, value)?;
        target[..16].copy_from_slice(&inline_variant_bytes(bits, tag));
        return Some(());
    }
    let (tag, variant) = module
        .enum_type(ty)?
        .variants
        .iter()
        .enumerate()
        .find(|(_, variant)| variant.name == value.variant)?;
    target[..8].copy_from_slice(&(tag as u64).to_le_bytes());
    let target = &mut target[ENUM_PAYLOAD_OFFSET as usize..];
    match (variant.payload, &value.payload) {
        (None, None) => Some(()),
        (Some(ty), Some(EnumPayload::Scalar(value))) if value.ty() == ty => {
            let size = module.storage_size(ty) as usize;
            target[..size].copy_from_slice(&value.bits().to_le_bytes()[..size]);
            Some(())
        }
        (Some(ty @ Type::Struct(_)), Some(EnumPayload::Aggregate(fields))) => {
            encode_fields(module, ty, fields, target)
        }
        (Some(ty @ Type::Enum(_)), Some(EnumPayload::Variant(value))) => {
            encode_enum_storage(module, ty, value, target)
        }
        _ => None,
    }
}

fn inline_variant_bytes(bits: u64, tag: u64) -> [u8; 16] {
    (u128::from(bits) | (u128::from(tag) << 64)).to_le_bytes()
}

fn read_inline_variant(frame: &mut Frame, dest: Value, bytes: &[u8]) -> u64 {
    frame.set_extra(dest, read_word(&bytes[8..], ByteOrder::Little));
    read_word(&bytes[..8], ByteOrder::Little)
}

fn decode_frame_variant(
    module: &Module,
    ty: Type,
    bits: u64,
    tag: u64,
    memory: &[u8],
) -> EnumValue {
    if module.is_inline_enum(ty) {
        decode_variant(module, ty, bits, tag)
    } else {
        decode_enum_storage(module, ty, &memory[bits as usize..])
    }
}

fn decode_enum_storage(module: &Module, ty: Type, bytes: &[u8]) -> EnumValue {
    let word = |offset| read_word(&bytes[offset..offset + 8], ByteOrder::Little);
    if module.is_inline_enum(ty) {
        return decode_variant(module, ty, word(0), word(8));
    }
    let variant = &module.enum_type(ty).unwrap().variants[word(0) as usize];
    let payload = &bytes[ENUM_PAYLOAD_OFFSET as usize..];
    EnumValue {
        variant: variant.name.clone(),
        payload: variant.payload.map(|ty| match ty {
            Type::Enum(_) => {
                EnumPayload::Variant(Box::new(decode_enum_storage(module, ty, payload)))
            }
            Type::Struct(_) => EnumPayload::Aggregate(decode_fields(module, ty, payload)),
            _ => EnumPayload::Scalar(RuntimeValue::from_bits(
                ty,
                read_word(
                    &payload[..module.storage_size(ty) as usize],
                    ByteOrder::Little,
                ),
            )),
        }),
    }
}

fn encode_variant(module: &Module, ty: Type, value: &EnumValue) -> Option<(u64, u64)> {
    let layout = module.enum_type(ty)?;
    let (tag, variant) = layout
        .variants
        .iter()
        .enumerate()
        .find(|(_, variant)| variant.name == value.variant)?;
    let bits = match (variant.payload, &value.payload) {
        (None, None) => 0,
        (Some(ty), Some(EnumPayload::Scalar(value))) if ty == value.ty() => value.bits(),
        (Some(ty @ Type::Struct(_)), Some(EnumPayload::Aggregate(fields))) => {
            let mut word = [0; 8];
            encode_fields(
                module,
                ty,
                fields,
                &mut word[..module.packed_struct(ty)?.size as usize],
            )?;
            u64::from_le_bytes(word)
        }
        (Some(ty @ Type::Enum(_)), Some(EnumPayload::Variant(inner))) => {
            encode_variant(module, ty, inner)?.1
        }
        _ => return None,
    };
    Some((bits, tag as u64))
}

fn decode_variant(module: &Module, ty: Type, bits: u64, tag: u64) -> EnumValue {
    let variant = &module.enum_type(ty).unwrap().variants[tag as usize];
    EnumValue {
        variant: variant.name.clone(),
        payload: variant.payload.map(|ty| match ty {
            Type::Enum(_) => EnumPayload::Variant(Box::new(decode_variant(module, ty, 0, bits))),
            Type::Struct(_) => {
                EnumPayload::Aggregate(decode_fields(module, ty, &bits.to_le_bytes()))
            }
            _ => EnumPayload::Scalar(RuntimeValue::from_bits(ty, bits)),
        }),
    }
}

fn encode_fields(module: &Module, ty: Type, fields: &Fields, target: &mut [u8]) -> Option<()> {
    let layout = module.struct_type(ty)?;
    if layout.fields.len() != fields.len() {
        return None;
    }
    for field in &layout.fields {
        let size = module.storage_size(field.ty) as usize;
        let offset = field.offset as usize;
        let bytes = &mut target[offset..offset + size];
        match fields.get(&field.name)? {
            FieldValue::Scalar(value) if value.ty() == field.ty => {
                bytes.copy_from_slice(&value.bits().to_le_bytes()[..size]);
            }
            FieldValue::Struct(fields) => encode_fields(module, field.ty, fields, bytes)?,
            FieldValue::Variant(value) => encode_enum_storage(module, field.ty, value, bytes)?,
            FieldValue::Scalar(_) => return None,
        }
    }
    Some(())
}

fn decode_fields(module: &Module, ty: Type, bytes: &[u8]) -> Fields {
    module
        .struct_type(ty)
        .expect("verified struct")
        .fields
        .iter()
        .map(|field| {
            let offset = field.offset as usize;
            let size = module.storage_size(field.ty) as usize;
            let member = &bytes[offset..offset + size];
            let value = match field.ty {
                Type::Struct(_) => FieldValue::Struct(decode_fields(module, field.ty, member)),
                Type::Enum(_) => FieldValue::Variant(decode_enum_storage(module, field.ty, member)),
                _ => FieldValue::Scalar(RuntimeValue::from_bits(
                    field.ty,
                    read_word(member, ByteOrder::Little),
                )),
            };
            (field.name.clone(), value)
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
