use std::{collections::BTreeMap, error::Error, fmt};

use segel_core::{Binary, ByteOrder, IoError, Parameter, Stream, Type, Unary, ViewType};

use crate::{
    Block, Instruction as Inst, IrFunction, MemoryBase, Module, StructBase, Terminator, Value,
    ValueType, comparison, is_scalar, parameter_type,
};

#[derive(Debug)]
pub struct VerifyError {
    pub function: Option<String>,
    pub block: Option<usize>,
    pub instruction: Option<usize>,
    pub message: String,
}

impl fmt::Display for VerifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid Segel IR")?;
        if let Some(function) = &self.function {
            write!(f, " in `{function}`")?;
        }
        if let Some(block) = self.block {
            write!(f, " block {block}")?;
        }
        if let Some(instruction) = self.instruction {
            write!(f, " instruction {instruction}")?;
        }
        write!(f, ": {}", self.message)
    }
}

impl Error for VerifyError {}

type Result<T> = std::result::Result<T, VerifyError>;

impl Module {
    pub fn verify(&self) -> Result<()> {
        if let Err(message) = self.capabilities.validate() {
            return Err(VerifyError {
                function: None,
                block: None,
                instruction: None,
                message: message.into(),
            });
        }
        if let Some(entry) = self.entry
            && !self.functions.get(entry.0 as usize).is_some_and(|func| {
                func.result == Type::I32
                    && func.parameters.len() == self.streams.len()
                    && func.parameters.iter().all(|parameter| {
                        matches!(
                            parameter, Parameter::Stream(stream) if self.streams.contains(stream)
                        )
                    })
            })
        {
            return Err(VerifyError {
                function: None,
                block: None,
                instruction: None,
                message: "entry must return i32 and consume exactly the stream grants".into(),
            });
        }
        if self.streams.len() > 2 || (self.streams.len() == 2 && self.streams[0] == self.streams[1])
        {
            return Err(VerifyError {
                function: None,
                block: None,
                instruction: None,
                message: "duplicate stream grants".into(),
            });
        }
        self.verify_layouts()?;
        let has_affine_types = self.has_affine_types();
        for function in &self.functions {
            Verifier::new(self, function).verify()?;
            if has_affine_types {
                crate::affine::verify(self, function)?;
            }
        }
        Ok(())
    }

    fn verify_layouts(&self) -> Result<()> {
        let invalid = |message: &str| VerifyError {
            function: None,
            block: None,
            instruction: None,
            message: message.into(),
        };
        let computed = segel_core::aggregate_layouts(
            self.structs.len(),
            self.enums.len(),
            |id| self.struct_type(Type::Struct(id)),
            |id| self.enum_type(Type::Enum(id)),
        )
        .map_err(|error| {
            invalid(if matches!(error.ty, Type::Struct(_)) {
                "invalid inline struct layout"
            } else {
                "invalid enum layout"
            })
        })?;
        let structs_valid =
            self.structs
                .iter()
                .zip(computed.structures)
                .all(|(ty, layout)| match (ty, layout) {
                    (Some(ty), Some(layout)) => {
                        ty.size == layout.layout.size
                            && ty.align == layout.layout.align
                            && ty.copyable == layout.copyable
                            && ty.needs_drop == layout.needs_drop
                            && ty
                                .fields
                                .iter()
                                .map(|field| field.offset)
                                .eq(layout.offsets)
                    }
                    (None, None) => true,
                    _ => false,
                });
        if !structs_valid {
            return Err(invalid("invalid inline struct layout"));
        }
        let affine = self
            .enums
            .iter()
            .enumerate()
            .filter(|(_, ty)| ty.as_ref().is_some_and(|ty| !ty.copyable))
            .map(|(id, _)| id as u32);
        let owning = self
            .enums
            .iter()
            .enumerate()
            .filter(|(_, ty)| ty.as_ref().is_some_and(|ty| ty.needs_drop))
            .map(|(id, _)| id as u32);
        if computed.wide_enums != self.wide_enums
            || !computed.owning_enums.into_iter().eq(owning)
            || !computed.affine_enums.into_iter().eq(affine)
        {
            return Err(invalid("invalid enum layout"));
        }
        Ok(())
    }

    fn has_affine_types(&self) -> bool {
        self.structs.iter().flatten().any(|ty| !ty.copyable)
            || self.enums.iter().flatten().any(|ty| !ty.copyable)
    }

    /// Validate a function whose stable identity and signature keep all call sites valid.
    pub fn verify_replacement(&self, index: usize, function: &IrFunction) -> Result<()> {
        let verifier = Verifier::new(self, function);
        verifier.require(
            self.functions.get(index).is_some_and(|previous| {
                previous.name == function.name
                    && previous.parameters == function.parameters
                    && previous.result == function.result
            }),
            "replacement changes function identity or signature",
        )?;
        verifier.verify()?;
        if self.has_affine_types() {
            crate::affine::verify(self, function)?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum Definition {
    Parameter,
    Instruction { block: usize, index: usize },
}

struct Verifier<'a> {
    module: &'a Module,
    function: &'a IrFunction,
    block: Option<usize>,
    instruction: Option<usize>,
    definitions: Vec<Option<Definition>>,
    // DFS intervals on the dominator tree.
    dominance: Vec<(usize, usize)>,
}

impl<'a> Verifier<'a> {
    fn new(module: &'a Module, function: &'a IrFunction) -> Self {
        Self {
            module,
            function,
            block: None,
            instruction: None,
            definitions: vec![None; function.values.len()],
            dominance: Vec::new(),
        }
    }

    fn error(&self, message: impl Into<String>) -> VerifyError {
        VerifyError {
            function: Some(self.function.name.clone()),
            block: self.block,
            instruction: self.instruction,
            message: message.into(),
        }
    }

    fn require(&self, ok: bool, message: &'static str) -> Result<()> {
        if ok { Ok(()) } else { Err(self.error(message)) }
    }

    fn verify(mut self) -> Result<()> {
        let function = self.function;
        self.require(self.is_register(function.result), "unsupported result type")?;
        self.require(
            function
                .locals
                .iter()
                .copied()
                .all(|ty| self.is_register(ty)),
            "unsupported local type",
        )?;
        for array in &function.arrays {
            self.require(self.is_element(array.element), "invalid array element type")?;
            self.require(
                array
                    .length
                    .checked_mul(array.stride(self.module))
                    .is_some_and(|bytes| bytes <= i32::MAX as u32),
                "array allocation exceeds native frame limits",
            )?;
        }
        self.dominance = self.dominators()?;
        let mut capabilities = [false; 2];
        for (index, &parameter) in function.parameters.iter().enumerate() {
            if let Parameter::View(view) = parameter
                && let Some(id) = view.nominal
            {
                self.require(
                    !view.mutable
                        && view.element == Type::U8
                        && self
                            .module
                            .struct_type(Type::Struct(id))
                            .is_some_and(|s| s.needs_drop),
                    "invalid nominal byte loan",
                )?;
            }
            let ty = parameter_type(parameter);
            self.require(
                match ty {
                    ValueType::Scalar(ty) => self.is_register(ty),
                    ValueType::View(view) => self.is_element(view.element),
                    ValueType::Capability(stream) => {
                        self.module.streams.contains(&stream)
                            && !std::mem::replace(&mut capabilities[stream as usize], true)
                    }
                    _ => false,
                },
                "unsupported parameter type",
            )?;
            let value = Value(index as u32);
            self.expect_type(value, ty)?;
            self.define(value, Definition::Parameter)?;
        }
        let mut allocates = false;
        let mut box_slots = function
            .locals
            .iter()
            .enumerate()
            .filter_map(|(slot, &ty)| self.module.needs_drop(ty).then_some(slot));
        self.require(box_slots.by_ref().enumerate().all(|(index, slot)| {
            matches!(function.blocks[0].instructions.get(index), Some(Inst::InitBoxSlot { slot: actual }) if *actual == slot)
        }), "Box slots must be cleared at function entry")?;
        let has_wide_enums = !self.module.wide_enums.is_empty();
        let mut wide_bytes: u64 = if has_wide_enums {
            function
                .locals
                .iter()
                .map(|&ty| self.wide_enum_bytes(ty))
                .sum()
        } else {
            0
        };
        for (block, body) in function.blocks.iter().enumerate() {
            self.block = Some(block);
            for (index, instruction) in body.instructions.iter().enumerate() {
                self.instruction = Some(index);
                let definition = Definition::Instruction { block, index };
                if let Some(dest) = instruction.destination() {
                    self.define(dest, definition)?;
                    if has_wide_enums
                        && let ValueType::Scalar(ty @ Type::Enum(_)) = self.value_type(dest)?
                    {
                        wide_bytes += self.wide_enum_bytes(ty);
                    }
                }
                if let Inst::Overflow { overflow, .. } = *instruction {
                    self.define(overflow, definition)?;
                }
                if let Inst::Allocate {
                    success: Some(success),
                    ..
                } = *instruction
                {
                    self.define(success, definition)?;
                    self.expect_type(success, ValueType::Scalar(Type::Bool))?;
                    self.require(
                        index + 1 == body.instructions.len()
                            && matches!(body.terminator, Terminator::Branch { condition, yes, no } if condition == success && yes != no),
                        "recoverable allocation must branch immediately on success",
                    )?;
                }
                allocates |= matches!(
                    instruction,
                    Inst::Allocate { .. } | Inst::OpenBox { .. } | Inst::BorrowBox { .. }
                );
            }
        }
        self.block = None;
        self.instruction = None;
        self.require(
            wide_bytes <= 65_536,
            "wide enum storage exceeds 64 KiB per function",
        )?;
        self.require(
            self.definitions.iter().all(Option::is_some),
            "value table contains an undefined register",
        )?;
        for (block, body) in function.blocks.iter().enumerate() {
            self.block = Some(block);
            for (index, instruction) in body.instructions.iter().enumerate() {
                self.instruction = Some(index);
                self.verify_instruction(instruction)?;
            }
            self.instruction = Some(body.instructions.len());
            match body.terminator {
                Terminator::Return { value } => {
                    self.operand_type(value, ValueType::Scalar(function.result))?
                }
                Terminator::Branch { condition, .. } => {
                    self.operand_type(condition, ValueType::Scalar(Type::Bool))?
                }
                Terminator::Jump { .. } => {}
            }
        }
        self.verify_initialization()?;
        if allocates {
            crate::ownership::verify(function)?;
        }
        if function
            .values
            .iter()
            .any(|value| matches!(value, ValueType::Scalar(ty) if self.module.needs_drop(*ty)))
            || function.locals.iter().any(|&ty| self.module.needs_drop(ty))
        {
            crate::ownership::verify_boxes(self.module, function)?;
        }
        self.verify_bounds()
    }

    fn wide_enum_bytes(&self, ty: Type) -> u64 {
        if let Type::Enum(id) = ty {
            self.module
                .wide_enums
                .get(&id)
                .map_or(0, |layout| u64::from(layout.size))
        } else {
            0
        }
    }

    fn verify_bounds(&mut self) -> Result<()> {
        let mut safe = None;
        for (block, body) in self.function.blocks.iter().enumerate() {
            for (index, inst) in body.instructions.iter().enumerate() {
                if let Inst::Address {
                    dest,
                    bounds_proven: true,
                    ..
                } = inst
                {
                    let safe = safe.get_or_insert_with(|| crate::bounds::addresses(self.function));
                    self.block = Some(block);
                    self.instruction = Some(index);
                    self.require(
                        safe.as_ref().is_some_and(|safe| safe[dest.0 as usize]),
                        "address has no bounds proof",
                    )?;
                }
            }
        }
        Ok(())
    }

    fn define(&mut self, value: Value, definition: Definition) -> Result<()> {
        let Some(slot) = self.definitions.get_mut(value.0 as usize) else {
            return Err(self.error(format!(
                "definition v{} is outside the value table",
                value.0
            )));
        };
        if slot.replace(definition).is_some() {
            return Err(self.error(format!("duplicate definition of v{}", value.0)));
        }
        Ok(())
    }

    fn value_type(&self, value: Value) -> Result<ValueType> {
        self.function
            .values
            .get(value.0 as usize)
            .copied()
            .ok_or_else(|| self.error(format!("v{} is outside the value table", value.0)))
    }

    fn expect_type(&self, value: Value, expected: ValueType) -> Result<()> {
        let actual = self.value_type(value)?;
        if actual == expected {
            Ok(())
        } else {
            Err(self.error(format!(
                "v{} has type {actual:?}, expected {expected:?}",
                value.0
            )))
        }
    }

    fn dominates(&self, definition: (usize, usize), use_site: (usize, usize)) -> bool {
        let (block, index) = definition;
        let (current, instruction) = use_site;
        if block == current {
            index < instruction
        } else {
            let (start, end) = self.dominance[block];
            start <= self.dominance[current].0 && self.dominance[current].1 <= end
        }
    }

    fn operand(&self, value: Value) -> Result<ValueType> {
        let ty = self.value_type(value)?;
        if let Some(Definition::Instruction { block, index }) = self.definitions[value.0 as usize]
            && !self.dominates(
                (block, index),
                (self.block.unwrap(), self.instruction.unwrap()),
            )
        {
            return Err(self.error(format!("v{} does not dominate its use", value.0)));
        }
        Ok(ty)
    }

    fn operand_type(&self, value: Value, ty: ValueType) -> Result<()> {
        self.operand(value)?;
        self.expect_type(value, ty)
    }

    fn array(&self, slot: usize) -> Result<crate::Array> {
        self.function
            .arrays
            .get(slot)
            .copied()
            .ok_or_else(|| self.error("invalid array slot"))
    }

    fn memory(&self, base: MemoryBase) -> Result<ViewType> {
        match base {
            MemoryBase::Array(slot) => Ok(ViewType {
                nominal: None,
                element: self.array(slot)?.element,
                mutable: true,
            }),
            MemoryBase::View(view) => match self.operand(view)? {
                ValueType::View(ty) => Ok(ty),
                _ => Err(self.error("memory operand requires a view")),
            },
        }
    }

    fn local(&self, slot: usize) -> Result<ValueType> {
        self.function
            .locals
            .get(slot)
            .copied()
            .map(ValueType::Scalar)
            .ok_or_else(|| self.error("invalid local slot"))
    }

    fn is_register(&self, ty: Type) -> bool {
        is_scalar(ty)
            || matches!(ty, Type::Boxed(element) if self.zeroed_layout(element.ty()).is_some())
            || self.module.struct_type(ty).is_some()
            || self.module.enum_type(ty).is_some()
    }

    fn zeroed_layout(&self, ty: Type) -> Option<segel_core::Layout> {
        segel_core::zeroed_storage_layout(
            ty,
            |id| self.module.struct_type(Type::Struct(id)),
            |id| {
                let ty = Type::Enum(id);
                Some((self.module.enum_type(ty)?, self.module.storage_layout(ty)))
            },
        )
    }

    fn is_element(&self, ty: Type) -> bool {
        match ty {
            Type::Unit => false,
            Type::Enum(_) => self.module.enum_type(ty).is_some_and(|ty| ty.copyable),
            Type::Struct(_) => self
                .module
                .struct_type(ty)
                .is_some_and(|structure| structure.copyable),
            _ => is_scalar(ty),
        }
    }

    fn enum_layout(&self, value: ValueType) -> Result<&segel_core::EnumType> {
        if let ValueType::Scalar(ty) = value
            && let Some(layout) = self.module.enum_type(ty)
        {
            return Ok(layout);
        }
        Err(self.error("operation requires an enum"))
    }

    fn structure(&self, value: ValueType) -> Result<&segel_core::StructType> {
        if let ValueType::Scalar(ty) = value
            && let Some(layout) = self.module.struct_type(ty)
        {
            return Ok(layout);
        }
        Err(self.error("operation requires a struct"))
    }

    fn field_type(&self, base: StructBase, path: &[usize], write: bool) -> Result<ValueType> {
        let ty = match base {
            StructBase::Local(slot) => {
                let ValueType::Scalar(ty) = self.local(slot)? else {
                    unreachable!("local has a scalar or aggregate type");
                };
                self.require(
                    self.module.indirect_struct(ty).is_some() || self.module.is_affine(ty),
                    "field access requires a memory-backed or affine struct local",
                )?;
                ty
            }
            StructBase::Address(address) => {
                let ValueType::Address(view) = self.operand(address)? else {
                    return Err(self.error("field access requires a checked address"));
                };
                self.require(
                    !write || view.mutable,
                    "field store requires writable memory",
                )?;
                view.element
            }
        };
        self.module
            .field_path(ty, path)
            .map(|(ty, _)| ValueType::Scalar(ty))
            .ok_or_else(|| self.error("invalid field path"))
    }

    fn verify_instruction(&self, instruction: &Inst) -> Result<()> {
        use ValueType::{Address, Scalar};
        match *instruction {
            Inst::Constant { dest, ty, bits } => {
                let valid = match ty {
                    Type::Unit => bits == 0,
                    Type::Bool => bits <= 1,
                    _ => ty
                        .numeric_width()
                        .is_some_and(|width| bits <= u64::MAX >> (64 - width)),
                };
                self.require(valid, "constant is outside its type")?;
                self.expect_type(dest, Scalar(ty))
            }
            Inst::ReadLocal { dest, slot } | Inst::MoveLocal { dest, slot } => {
                let ty = self.local(slot)?;
                self.require(
                    matches!(ty, Scalar(ty) if self.module.is_affine(ty))
                        == matches!(instruction, Inst::MoveLocal { .. }),
                    "local transfer must match its copyability",
                )?;
                self.expect_type(dest, ty)
            }
            Inst::WriteLocal { slot, value } => self.operand_type(value, self.local(slot)?),
            Inst::InitBoxSlot { slot } | Inst::DropBoxSlot { slot } => {
                self.require(
                    matches!(self.local(slot)?, Scalar(ty) if self.module.needs_drop(ty)),
                    "expected a Box slot",
                )?;
                if matches!(instruction, Inst::InitBoxSlot { .. }) {
                    self.require(
                        self.block == Some(0)
                            && self.instruction
                                == Some(
                                    self.function.locals[..slot]
                                        .iter()
                                        .filter(|&&ty| self.module.needs_drop(ty))
                                        .count(),
                                ),
                        "Box slot initialization is only valid at entry",
                    )?;
                }
                Ok(())
            }
            Inst::DropBox { value } => self.require(
                matches!(self.operand(value)?, Scalar(ty) if self.module.needs_drop(ty)),
                "expected a Box",
            ),
            Inst::AdoptBox { dest, allocation } => {
                let ValueType::View(view) = self.operand(allocation)? else {
                    return Err(self.error("Box requires an allocation view"));
                };
                let Some(Definition::Instruction { block, index }) =
                    self.definitions[allocation.0 as usize]
                else {
                    return Err(self.error("Box requires an original allocation"));
                };
                let Inst::Allocate {
                    size, box_slice, ..
                } = self.function.blocks[block].instructions[index]
                else {
                    return Err(self.error("Box requires an original allocation"));
                };
                let Some(element) = segel_core::BoxElement::from_type(view.element, box_slice)
                else {
                    return Err(self.error("invalid Box element"));
                };
                if !box_slice {
                    self.require(matches!(self.definitions.get(size.0 as usize).copied().flatten(),
                        Some(Definition::Instruction { block, index }) if matches!(self.function.blocks[block].instructions[index],
                            Inst::Constant { ty: Type::Usize, bits: 1, .. })), "Box allocation must have one element")?;
                }
                self.expect_type(dest, Scalar(Type::Boxed(element)))
            }
            Inst::OpenBox { dest, owner } => {
                let Scalar(Type::Boxed(element)) = self.operand(owner)? else {
                    return Err(self.error("expected a Box"));
                };
                self.expect_type(
                    dest,
                    ValueType::View(ViewType {
                        nominal: None,
                        element: element.ty(),
                        mutable: true,
                    }),
                )
            }
            Inst::BorrowBox {
                dest,
                slot,
                mutable,
                ref path,
            } => {
                let Some((element, _)) = self
                    .function
                    .locals
                    .get(slot)
                    .and_then(|&ty| self.module.box_field(ty, path))
                else {
                    return Err(self.error("loan requires a Box local or field"));
                };
                self.expect_type(
                    dest,
                    ValueType::View(ViewType {
                        nominal: None,
                        element: element.ty(),
                        mutable,
                    }),
                )
            }
            Inst::EndBoxBorrow { view } => {
                self.operand(view)?;
                self.require(
                    matches!(
                        self.definitions[view.0 as usize],
                        Some(Definition::Instruction { block, index })
                            if matches!(self.function.blocks[block].instructions[index], Inst::BorrowBox { .. })
                    ),
                    "end of Box loan requires its original view",
                )
            }
            Inst::Unary {
                dest,
                operator,
                input,
            } => {
                let ty = self.operand(input)?;
                self.require(
                    match operator {
                        Unary::Not => ty == Scalar(Type::Bool),
                        Unary::BitNot | Unary::PopCount => {
                            matches!(ty, Scalar(t) if t.width().is_some())
                        }
                        Unary::Neg | Unary::Abs | Unary::Sqrt => {
                            matches!(ty, Scalar(t) if t.is_float())
                        }
                    },
                    "invalid unary operation",
                )?;
                self.expect_type(dest, ty)
            }
            Inst::Binary {
                dest,
                operator,
                left,
                right,
            } => {
                let ty = self.operand(left)?;
                self.operand_type(right, ty)?;
                let valid = match operator {
                    _ if matches!(ty, Scalar(t) if t.is_float()) => {
                        comparison(operator)
                            || matches!(
                                operator,
                                Binary::Add | Binary::Sub | Binary::Mul | Binary::Div
                            )
                    }
                    Binary::Add
                    | Binary::Sub
                    | Binary::Mul
                    | Binary::SaturatingAdd
                    | Binary::SaturatingSub
                    | Binary::Min
                    | Binary::Max
                    | Binary::Div
                    | Binary::Rem
                    | Binary::Shl
                    | Binary::Shr => false,
                    Binary::And | Binary::Or => ty == Scalar(Type::Bool),
                    Binary::Eq | Binary::Ne if matches!(ty, Scalar(t @ (Type::Bool | Type::Enum(_))) if !self.module.is_affine(t)) => {
                        true
                    }
                    _ => matches!(ty, Scalar(t) if t.width().is_some()),
                };
                self.require(valid, "invalid binary operation")?;
                self.expect_type(
                    dest,
                    if comparison(operator) {
                        Scalar(Type::Bool)
                    } else {
                        ty
                    },
                )
            }
            Inst::CheckedBinary {
                dest,
                operator,
                left,
                right,
                ..
            } => {
                let ty = self.operand(left)?;
                self.require(
                    matches!(ty, Scalar(t) if t.width().is_some()),
                    "checked operation requires integers",
                )?;
                let right_type = match operator {
                    Binary::Div | Binary::Rem => ty,
                    Binary::Shl | Binary::Shr => Scalar(Type::Usize),
                    _ => return Err(self.error("invalid checked operation")),
                };
                self.operand_type(right, right_type)?;
                self.expect_type(dest, ty)
            }
            Inst::Overflow {
                dest,
                overflow,
                left,
                right,
                ..
            } => {
                let ty = self.operand(left)?;
                self.require(
                    matches!(ty, Scalar(t) if t.width().is_some()),
                    "overflow operation requires integers",
                )?;
                self.operand_type(right, ty)?;
                self.expect_type(dest, ty)?;
                self.expect_type(overflow, Scalar(Type::Bool))
            }
            Inst::FloatCast {
                dest,
                target,
                input,
                bitcast,
                ..
            } => {
                let Scalar(source) = self.operand(input)? else {
                    return Err(self.error("expected scalar float conversion"));
                };
                self.require(
                    (source.is_float() || target.is_float())
                        && source != target
                        && source.numeric_width().is_some()
                        && target.numeric_width().is_some()
                        && (!bitcast || source.numeric_width() == target.numeric_width()),
                    "invalid float conversion",
                )?;
                self.expect_type(dest, Scalar(target))
            }
            Inst::Convert {
                dest,
                target,
                input,
            } => {
                self.require(
                    target.width().is_some()
                        && matches!(self.operand(input)?, Scalar(t) if t.width().is_some()),
                    "conversion requires integers",
                )?;
                self.expect_type(dest, Scalar(target))
            }
            Inst::Select {
                dest,
                condition,
                yes,
                no,
            } => {
                self.operand_type(condition, Scalar(Type::Bool))?;
                let ty = self.operand(yes)?;
                self.require(
                    matches!(ty, Scalar(ty) if !self.module.is_affine(ty)),
                    "select requires copyable scalar operands",
                )?;
                self.operand_type(no, ty)?;
                self.expect_type(dest, ty)
            }
            Inst::PackStruct { dest, ref fields } => {
                let layout = self.structure(self.value_type(dest)?)?;
                self.require(
                    fields.len() == layout.fields.len(),
                    "incorrect number of struct fields",
                )?;
                for (&value, field) in fields.iter().zip(&layout.fields) {
                    self.operand_type(value, Scalar(field.ty))?;
                }
                Ok(())
            }
            Inst::ExtractField { dest, base, field } => {
                let layout = self.structure(self.operand(base)?)?;
                let ty = layout
                    .fields
                    .get(field)
                    .ok_or_else(|| self.error("unknown struct field"))?
                    .ty;
                if self.module.is_affine(ty) {
                    self.require(
                        self.module.needs_drop(ty)
                            && layout
                                .fields
                                .iter()
                                .enumerate()
                                .all(|(i, f)| i == field || !self.module.is_affine(f.ty)),
                        "partial move of an affine field",
                    )?;
                }
                self.expect_type(dest, Scalar(ty))
            }
            Inst::ReplaceField {
                dest,
                base,
                field,
                value,
            } => {
                let ty = self.operand(base)?;
                let layout = self.structure(ty)?;
                self.require(layout.copyable, "replacement requires a copyable value")?;
                let field = layout
                    .fields
                    .get(field)
                    .ok_or_else(|| self.error("unknown struct field"))?;
                self.operand_type(value, Scalar(field.ty))?;
                self.expect_type(dest, ty)
            }
            Inst::ExchangeField {
                dest,
                slot,
                field,
                value,
            } => {
                let ty = self.field_type(StructBase::Local(slot), &[field], true)?;
                self.operand_type(value, ty)?;
                self.expect_type(dest, ty)
            }
            Inst::ReadField {
                dest,
                base,
                ref path,
            } => {
                let ty = self.field_type(base, path, false)?;
                self.require(
                    matches!(ty, Scalar(ty) if !self.module.is_affine(ty)),
                    "partial move of an affine field",
                )?;
                self.expect_type(dest, ty)
            }
            Inst::WriteField {
                base,
                ref path,
                value,
            } => {
                let ty = self.field_type(base, path, true)?;
                self.require(
                    !matches!(ty, Scalar(ty) if self.module.needs_drop(ty)),
                    "replace the entire owning struct",
                )?;
                self.operand_type(value, ty)
            }
            Inst::PackVariant { dest, tag, payload } => {
                let layout = self.enum_layout(self.value_type(dest)?)?;
                let variant = layout
                    .variants
                    .get(tag as usize)
                    .ok_or_else(|| self.error("unknown enum variant"))?;
                match (variant.payload, payload) {
                    (Some(ty), Some(value)) => self.operand_type(value, Scalar(ty)),
                    (None, None) => Ok(()),
                    _ => Err(self.error("variant payload does not match its declaration")),
                }
            }
            Inst::EnumTag { dest, input } => {
                self.enum_layout(self.operand(input)?)?;
                self.expect_type(dest, Scalar(Type::U64))
            }
            Inst::VariantPayload {
                dest,
                input,
                tag,
                move_site,
            } => {
                let input = self.operand(input)?;
                let layout = self.enum_layout(input)?;
                let ty = layout
                    .variants
                    .get(tag as usize)
                    .and_then(|variant| variant.payload)
                    .ok_or_else(|| self.error("variant has no payload"))?;
                self.require(
                    move_site.is_some()
                        == (self.module.is_affine(ty)
                            || matches!(input, Scalar(ty) if self.module.needs_drop(ty))),
                    "payload transfer must match its copyability",
                )?;
                self.expect_type(dest, Scalar(ty))
            }
            Inst::Call {
                function,
                ref arguments,
                ..
            }
            | Inst::CallInto {
                function,
                ref arguments,
                ..
            } => {
                let callee = self
                    .module
                    .functions
                    .get(function.0 as usize)
                    .ok_or_else(|| self.error("unknown function"))?;
                self.require(
                    callee.parameters.len() == arguments.len(),
                    "incorrect argument count",
                )?;
                for (&arg, &parameter) in arguments.iter().zip(&callee.parameters) {
                    self.operand_type(arg, parameter_type(parameter))?;
                }
                match *instruction {
                    Inst::Call { dest, .. } => self.expect_type(dest, Scalar(callee.result)),
                    Inst::CallInto { slot, .. } => {
                        self.require(
                            self.module.indirect_layout(callee.result).is_some()
                                && !self.module.needs_drop(callee.result),
                            "call destination requires an indirect result",
                        )?;
                        self.require(
                            self.local(slot)? == Scalar(callee.result),
                            "call destination disagrees with the result type",
                        )
                    }
                    _ => unreachable!(),
                }
            }
            Inst::StreamIo {
                dest,
                capability,
                buffer,
            } => {
                let ValueType::Capability(stream) = self.operand(capability)? else {
                    return Err(self.error("stream transfer requires a capability"));
                };
                self.operand_type(
                    buffer,
                    ValueType::View(ViewType {
                        nominal: None,
                        element: Type::U8,
                        mutable: stream == Stream::Stdin,
                    }),
                )?;
                let result = self.enum_layout(self.value_type(dest)?)?;
                self.require(result.name == "Result", "stream transfer requires a Result")?;
                let [ok, err] = result.variants.as_slice() else {
                    return Err(self.error("invalid stream result variants"));
                };
                self.require(
                    ok.name == "Ok" && ok.payload == Some(Type::Usize) && err.name == "Err",
                    "invalid stream result signature",
                )?;
                let error = err
                    .payload
                    .and_then(|ty| self.module.enum_type(ty))
                    .ok_or_else(|| self.error("stream result requires a host error enum"))?;
                self.require(
                    error.name == "host::IoError"
                        && error
                            .variants
                            .iter()
                            .map(|v| (v.name.as_str(), v.payload))
                            .eq(IoError::NAMES.into_iter().map(|name| (name, None))),
                    "invalid stream error layout",
                )
            }
            Inst::Application {
                dest,
                operation,
                argument,
                buffer,
            } => {
                self.require(
                    operation.granted(&self.module.capabilities),
                    "application operation is not granted",
                )?;
                self.require(
                    buffer.is_some() == operation.has_buffer(),
                    "invalid application buffer",
                )?;
                if let Some(buffer) = buffer {
                    self.operand_type(
                        buffer,
                        ValueType::View(ViewType {
                            nominal: None,
                            element: Type::U8,
                            mutable: false,
                        }),
                    )?;
                }
                match (argument, operation.argument()) {
                    (Some(arg), Some(ty)) => self.operand_type(arg, Scalar(ty))?,
                    (None, None) => (),
                    _ => return Err(self.error("invalid application argument")),
                }
                self.expect_type(dest, Scalar(operation.result()))
            }
            Inst::Allocate { dest, size, .. } => {
                self.operand_type(size, Scalar(Type::Usize))?;
                let ValueType::View(view) = self.value_type(dest)? else {
                    return Err(self.error("allocation requires a mutable view"));
                };
                self.require(view.mutable, "allocation requires a mutable view")?;
                self.require(
                    self.zeroed_layout(view.element).is_some(),
                    "allocation requires a zero-initializable copyable element",
                )
            }
            Inst::Release { owner } => {
                self.operand(owner)?;
                self.require(
                    matches!(
                        self.definitions[owner.0 as usize],
                        Some(Definition::Instruction { block, index })
                            if matches!(self.function.blocks[block].instructions[index], Inst::Allocate { .. } | Inst::OpenBox { .. })
                    ),
                    "release requires the original allocation",
                )
            }
            Inst::Guard { condition, .. } => self.operand_type(condition, Scalar(Type::Bool)),
            Inst::Address {
                dest,
                base,
                index,
                access,
                ..
            } => {
                let view = self.memory(base)?;
                self.operand_type(index, Scalar(Type::Usize))?;
                self.require(
                    access == view.element
                        || (view.element == Type::U8 && access.width().is_some()),
                    "access disagrees with the memory layout",
                )?;
                self.expect_type(
                    dest,
                    Address(ViewType {
                        element: access,
                        ..view
                    }),
                )
            }
            Inst::Borrow {
                dest,
                base,
                range,
                view,
                ..
            } => {
                let source = self.memory(base)?;
                self.require(
                    source.element == view.element && (!view.mutable || source.mutable),
                    "borrow changes element type or increases permissions",
                )?;
                if let Some((start, end)) = range {
                    self.operand_type(start, Scalar(Type::Usize))?;
                    self.operand_type(end, Scalar(Type::Usize))?;
                }
                self.expect_type(dest, ValueType::View(view))
            }
            Inst::ViewLength { dest, view } => {
                self.memory(MemoryBase::View(view))?;
                self.expect_type(dest, Scalar(Type::Usize))
            }
            Inst::Load {
                dest,
                address,
                order,
            } => {
                let Address(view) = self.operand(address)? else {
                    return Err(self.error("load requires a checked address"));
                };
                self.require(
                    order == ByteOrder::Little || view.element.width().is_some(),
                    "byte swap requires an integer",
                )?;
                self.expect_type(dest, Scalar(view.element))
            }
            Inst::Store {
                address,
                value,
                order,
            } => {
                let Address(view) = self.operand(address)? else {
                    return Err(self.error("store requires a checked address"));
                };
                self.require(view.mutable, "store requires writable memory")?;
                self.require(
                    order == ByteOrder::Little || view.element.width().is_some(),
                    "byte swap requires an integer",
                )?;
                self.operand_type(value, Scalar(view.element))
            }
            Inst::ArrayEqual { dest, left, right } => {
                let ty = self.array(left)?.element;
                self.require(
                    self.array(left)? == self.array(right)?
                        && (is_scalar(ty) || matches!(ty, Type::Enum(_))),
                    "array comparison requires identical primitive or enum layouts",
                )?;
                self.expect_type(dest, Scalar(Type::Bool))
            }
            Inst::Fill { array, value } => {
                self.operand_type(value, Scalar(self.array(array)?.element))
            }
            Inst::InitArray {
                array,
                ref elements,
            } => {
                let array = self.array(array)?;
                self.require(
                    array.length as usize == elements.len(),
                    "initializer length disagrees with the array",
                )?;
                for &element in elements {
                    self.operand_type(element, Scalar(array.element))?;
                }
                Ok(())
            }
            Inst::InitBytes { array, ref bytes } => {
                let array = self.array(array)?;
                self.require(
                    array.element == Type::U8 && array.length as usize == bytes.len(),
                    "byte initializer disagrees with the array layout",
                )
            }
        }
    }

    fn verify_initialization(&mut self) -> Result<()> {
        let locals = self.function.locals.len();
        let mut first_writes = vec![None; locals + self.function.arrays.len()];
        let mut writes = Vec::new();
        let mut pending = BTreeMap::<usize, Vec<(usize, usize)>>::new();

        for (block, body) in self.function.blocks.iter().enumerate() {
            for (index, inst) in body.instructions.iter().enumerate() {
                let position = (block, index);
                let read = match *inst {
                    Inst::ReadLocal { slot, .. } | Inst::MoveLocal { slot, .. } => {
                        [Some(slot), None]
                    }
                    Inst::ExchangeField { slot, .. } => [Some(slot), None],
                    Inst::ReadField {
                        base: StructBase::Local(slot),
                        ..
                    }
                    | Inst::WriteField {
                        base: StructBase::Local(slot),
                        ..
                    } => [Some(slot), None],
                    Inst::Address {
                        base: MemoryBase::Array(slot),
                        ..
                    }
                    | Inst::Borrow {
                        base: MemoryBase::Array(slot),
                        ..
                    } => [Some(locals + slot), None],
                    Inst::ArrayEqual { left, right, .. } => {
                        [Some(locals + left), Some(locals + right)]
                    }
                    _ => [None, None],
                };
                for slot in read.into_iter().flatten() {
                    if !first_writes[slot].is_some_and(|def| self.dominates(def, position)) {
                        pending.entry(slot).or_default().push(position);
                    }
                }
                let write = match *inst {
                    Inst::WriteLocal { slot, .. } | Inst::CallInto { slot, .. } => Some(slot),
                    Inst::Fill { array, .. }
                    | Inst::InitArray { array, .. }
                    | Inst::InitBytes { array, .. } => Some(locals + array),
                    _ => None,
                };
                if let Some(slot) = write {
                    first_writes[slot].get_or_insert(position);
                    writes.push((slot, position));
                }
            }
        }
        if pending.is_empty() {
            return Ok(());
        }
        writes.sort_unstable();
        let blocks = &self.function.blocks;
        let mut written_at = vec![usize::MAX; blocks.len()];
        let mut reachable = vec![false; blocks.len()];
        let mut stack = Vec::new();
        for (slot, reads) in pending {
            written_at.fill(usize::MAX);
            reachable.fill(false);
            let start = writes.partition_point(|(written, _)| *written < slot);
            for &(_, (block, index)) in writes[start..]
                .iter()
                .take_while(|(written, _)| *written == slot)
            {
                written_at[block] = written_at[block].min(index);
            }

            // Explore only paths that reach a block without initializing this slot.
            stack.push(0);
            while let Some(block) = stack.pop() {
                if !std::mem::replace(&mut reachable[block], true)
                    && written_at[block] == usize::MAX
                {
                    stack.extend(
                        blocks[block]
                            .terminator
                            .successors()
                            .map(|id| id.0 as usize),
                    );
                }
            }
            for (block, index) in reads {
                if reachable[block] && written_at[block] >= index {
                    self.block = Some(block);
                    self.instruction = Some(index);
                    return Err(self.error(if slot < locals {
                        "local may be uninitialized"
                    } else {
                        "array may be uninitialized"
                    }));
                }
            }
        }
        Ok(())
    }

    fn dominators(&self) -> Result<Vec<(usize, usize)>> {
        let blocks = &self.function.blocks;
        self.require(!blocks.is_empty(), "missing entry block")?;
        let mut predecessors = vec![Vec::new(); blocks.len()];
        let mut reachable = vec![false; blocks.len()];
        reachable[0] = true;
        for (index, block) in blocks.iter().enumerate() {
            self.require(
                reachable[index],
                "blocks must be reachable and stored in reverse postorder",
            )?;
            for Block(target) in block.terminator.successors() {
                let target = target as usize;
                self.require(
                    target != 0 && target < blocks.len(),
                    "invalid branch target",
                )?;
                predecessors[target].push(index);
                reachable[target] = true;
            }
        }

        // Iterative immediate dominators in reverse postorder.
        let mut parent = vec![None; blocks.len()];
        parent[0] = Some(0);
        loop {
            let mut changed = false;
            for (block, incoming) in predecessors.iter().enumerate().skip(1) {
                let immediate = incoming
                    .iter()
                    .copied()
                    .filter(|&p| parent[p].is_some())
                    .reduce(|mut a, mut b| {
                        while a != b {
                            while a > b {
                                a = parent[a].unwrap();
                            }
                            while b > a {
                                b = parent[b].unwrap();
                            }
                        }
                        a
                    });
                changed |= parent[block] != immediate;
                parent[block] = immediate;
            }
            if !changed {
                break;
            }
        }
        let mut children = vec![Vec::new(); blocks.len()];
        for (block, immediate) in parent.into_iter().enumerate().skip(1) {
            children[immediate.expect("reachable block has a dominator")].push(block);
        }
        let mut intervals = vec![(0, 0); blocks.len()];
        let mut clock = 0;
        let mut stack = vec![(0, false)];
        while let Some((block, exit)) = stack.pop() {
            if exit {
                intervals[block].1 = clock;
            } else {
                intervals[block].0 = clock;
                clock += 1;
                stack.push((block, true));
                stack.extend(children[block].iter().map(|&child| (child, false)));
            }
        }
        Ok(intervals)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BasicBlock, Instruction, lower::lower_module};

    fn lowered(source: &str) -> Module {
        let checked = segel_frontend::check(source).unwrap();
        let module = lower_module(&checked).unwrap();
        module.verify().unwrap();
        module
    }

    #[test]
    fn rejects_supplied_wide_enum_layout_that_disagrees_with_payload() {
        let mut module = lowered("struct Pair { a: u64, b: u64 } fn f() -> Option<Pair> = .None;");
        module.wide_enums.values_mut().next().unwrap().size -= 8;
        assert_eq!(module.verify().unwrap_err().message, "invalid enum layout");
    }

    #[test]
    fn rejects_a_second_move_of_an_affine_slot_or_value() {
        let module = lowered("struct noncopy H { id: i32 } fn relay(h: H) -> H = h;");
        let mut double_move = module.clone();
        let f = &mut double_move.functions[0];
        let dest = Value(f.values.len() as u32);
        f.values.push(ValueType::Scalar(f.result));
        f.blocks[0]
            .instructions
            .push(Inst::MoveLocal { dest, slot: 0 });
        assert_eq!(
            double_move.verify().unwrap_err().message,
            "use of a moved affine local"
        );

        let mut moved_return = module;
        let body = &mut moved_return.functions[0].blocks[0];
        let Terminator::Return { value } = body.terminator else {
            panic!("expected direct return");
        };
        body.instructions.push(Inst::WriteLocal { slot: 0, value });
        assert_eq!(
            moved_return.verify().unwrap_err().message,
            "return of a moved affine value"
        );
    }

    #[test]
    fn exchange_rejects_bad_fields_duplicate_transfers_and_live_loans() {
        let original = lowered(
            "struct R { data:Box<i32> } fn f(a:R, b:Box<i32>)->Box<i32> { var r=a; return core::replace_field(r.data,b); }",
        );
        let mut module = original.clone();
        let body = &mut module.functions[0].blocks[0].instructions;
        let at = body
            .iter()
            .position(|inst| matches!(inst, Inst::ExchangeField { .. }))
            .unwrap();
        let Inst::ExchangeField {
            slot,
            value,
            ref mut field,
            ..
        } = body[at]
        else {
            unreachable!()
        };
        *field = usize::MAX;
        assert_eq!(module.verify().unwrap_err().message, "invalid field path");
        let mut module = original.clone();
        module.functions[0].blocks[0]
            .instructions
            .insert(at, Inst::DropBox { value });
        assert_eq!(
            module.verify().unwrap_err().message,
            "Box value is not owned on every incoming path"
        );
        let mut module = original;
        let f = &mut module.functions[0];
        let dest = Value(f.values.len() as u32);
        f.values.push(ValueType::View(ViewType {
            nominal: None,
            mutable: false,
            element: Type::I32,
        }));
        f.blocks[0].instructions.insert(
            at,
            Inst::BorrowBox {
                dest,
                slot,
                path: vec![0],
                mutable: false,
            },
        );
        f.blocks[0]
            .instructions
            .insert(at + 2, Inst::EndBoxBorrow { view: dest });
        assert_eq!(
            module.verify().unwrap_err().message,
            "cannot exchange a field with a live loan"
        );
    }

    #[test]
    fn rejects_reuse_after_consuming_an_owning_field() {
        let mut module = lowered(
            "struct Owner { data: Box<i32> } fn unwrap(x: Owner) -> Box<i32> = core::take_field(x.data);",
        );
        let f = &mut module.functions[0];
        let instructions = &mut f.blocks[0].instructions;
        let Inst::ExtractField { base, field, .. } = *instructions
            .iter()
            .find(|inst| matches!(inst, Inst::ExtractField { .. }))
            .unwrap()
        else {
            unreachable!()
        };
        let dest = Value(f.values.len() as u32);
        f.values.push(ValueType::Scalar(f.result));
        instructions.push(Inst::ExtractField { dest, base, field });
        assert_eq!(
            module.verify().unwrap_err().message,
            "Box value is not owned on every incoming path"
        );
    }

    #[test]
    fn rejects_duplicate_transfers_into_nested_affine_fields() {
        let mut module = lowered(
            "
            struct noncopy Item { id: i32 }
            struct Pair { first: Item, second: Item }
            fn pair(first: Item) -> Pair = Pair { first: first, second: Item { id: 7 } };
        ",
        );
        let fields = module.functions[0].blocks[0]
            .instructions
            .iter_mut()
            .find_map(|inst| match inst {
                Inst::PackStruct { fields, .. } if fields.len() == 2 => Some(fields),
                _ => None,
            })
            .unwrap();
        fields[1] = fields[0];
        assert_eq!(
            module.verify().unwrap_err().message,
            "use of a moved affine value"
        );
    }

    #[test]
    fn rejects_value_from_a_sibling_branch() {
        let mut module =
            lowered("pub fn main() -> i32 { if (true) { return 1; } else { return 2; } }");
        let function = &mut module.functions[0];
        let [_, first, second] = &mut function.blocks[..] else {
            panic!("expected separate branches");
        };
        let Terminator::Return { value } = first.terminator else {
            panic!()
        };
        second.terminator = Terminator::Return { value };
        assert!(
            module
                .verify()
                .unwrap_err()
                .message
                .contains("does not dominate")
        );
    }

    #[test]
    fn rejects_addresses_to_released_memory_and_missing_cleanup() {
        let module = lowered(
            "fn main() -> i32 { with core::alloc(4) as bytes { return bytes[0] as i32; } }",
        );
        let mut stale = module.clone();
        let instructions = &mut stale.functions[0].blocks[0].instructions;
        let release = instructions
            .iter()
            .position(|inst| matches!(inst, Inst::Release { .. }))
            .unwrap();
        let release = instructions.remove(release);
        let load = instructions
            .iter()
            .position(|inst| matches!(inst, Inst::Load { .. }))
            .unwrap();
        instructions.insert(load, release);
        assert_eq!(
            stale.verify().unwrap_err().message,
            "allocation is not live on every incoming path"
        );

        let mut leak = module;
        leak.functions[0].blocks[0]
            .instructions
            .retain(|inst| !matches!(inst, Inst::Release { .. }));
        assert_eq!(
            leak.verify().unwrap_err().message,
            "return leaves a live allocation"
        );
    }

    #[test]
    fn call_into_requires_a_local_with_the_callee_layout() {
        let mut module = lowered(
            r#"
            struct Pair { first: u64, second: u64 }
            fn pair() -> Pair = Pair { first: 1, second: 2 };
            fn main() -> i32 {
                let code = 0;
                let value = pair();
                return code + value.second as i32;
            }
        "#,
        );
        let slot = module.functions[1].blocks[0]
            .instructions
            .iter_mut()
            .find_map(|instruction| match instruction {
                Inst::CallInto { slot, .. } => Some(slot),
                _ => None,
            })
            .unwrap();
        *slot = 0;
        assert_eq!(
            module.verify().unwrap_err().message,
            "call destination disagrees with the result type"
        );
    }

    #[test]
    fn rejects_maybe_released_views_at_a_join() {
        let mut module = lowered(
            r#"
            fn probe(free_early: bool) -> i32 {
                with core::alloc(4) as bytes {
                    if (free_early) { assert(bytes[1] == 0); }
                    return bytes[0] as i32;
                }
            }
        "#,
        );
        let blocks = &mut module.functions[0].blocks;
        let owner = blocks[0]
            .instructions
            .iter()
            .find_map(|inst| match *inst {
                Inst::Allocate { dest, .. } => Some(dest),
                _ => None,
            })
            .unwrap();
        let branch = blocks
            .iter_mut()
            .find(|block| {
                block
                    .instructions
                    .iter()
                    .any(|inst| matches!(inst, Inst::Guard { .. }))
            })
            .unwrap();
        branch.instructions.push(Inst::Release { owner });
        assert_eq!(
            module.verify().unwrap_err().message,
            "allocation is not live on every incoming path"
        );
    }

    #[test]
    fn rejects_recovery_branches_using_the_failed_allocation() {
        let mut module = lowered(
            "fn f(n: usize) -> usize {
            with core::alloc<u64>(n) as b { return b.len; } else { return 0; }
        }",
        );
        let function = &mut module.functions[0];
        let Inst::Allocate { dest: owner, .. } = *function.blocks[0].instructions.last().unwrap()
        else {
            panic!("expected an allocation");
        };
        let Terminator::Branch { no, .. } = function.blocks[0].terminator else {
            panic!("expected a recovery branch");
        };
        let dest = Value(function.values.len() as u32);
        function.values.push(ValueType::Scalar(Type::Usize));
        function.blocks[no.0 as usize]
            .instructions
            .push(Inst::ViewLength { dest, view: owner });
        assert_eq!(
            module.verify().unwrap_err().message,
            "allocation is not live on every incoming path"
        );
    }

    #[test]
    fn verifies_enum_tags_and_payload_types() {
        let mut module = lowered("enum Reply { Data(i32), Retry } fn get() -> Reply = .Data(42);");
        let mut bad_tag = module.clone();
        let Some(Inst::PackVariant { tag, .. }) =
            bad_tag.functions[0].blocks[0].instructions.last_mut()
        else {
            panic!("expected a variant constructor");
        };
        *tag = 7;
        assert_eq!(
            bad_tag.verify().unwrap_err().message,
            "unknown enum variant"
        );

        let Some(Inst::PackVariant { payload, .. }) =
            module.functions[0].blocks[0].instructions.last_mut()
        else {
            panic!("expected a variant constructor");
        };
        *payload = None;
        assert_eq!(
            module.verify().unwrap_err().message,
            "variant payload does not match its declaration"
        );
    }

    #[test]
    fn rejects_missing_stream_grants_and_mismatched_runtime_tags() {
        let source = segel_frontend::ProjectSource {
            module: "app",
            source: r#"
                fn main(output: &mut host::Writer) -> i32 effects(io) {
                    let data = b"x";
                    let status = host::write(output, &data);
                    return match (status) { .Ok(_) => 0, .Err(_) => 1 };
                }
            "#,
        };
        let checked =
            segel_frontend::check_project_with_streams(&[source], "app", &[Stream::Stdout])
                .unwrap();
        let mut module = lower_module(&checked).unwrap();
        module.verify().unwrap();
        let mut missing = module.clone();
        missing.streams.clear();
        assert!(missing.verify().is_err());
        module
            .enums
            .iter_mut()
            .flatten()
            .find(|layout| layout.name == "host::IoError")
            .unwrap()
            .variants
            .swap(0, 1);
        assert_eq!(
            module.verify().unwrap_err().message,
            "invalid stream error layout"
        );
    }

    #[test]
    fn rejects_overlapping_and_recursive_struct_layouts() {
        let mut module = lowered(
            "struct A { marker: u8, bits: u64 } struct B { data: A, tail: u8 } fn f(x: B) -> u64 = x.data.bits;",
        );
        let mut overlapping = module.clone();
        overlapping.structs[0].as_mut().unwrap().fields[1].offset = 1;
        assert_eq!(
            overlapping.verify().unwrap_err().message,
            "invalid inline struct layout"
        );
        module.structs[0].as_mut().unwrap().fields[0].ty = Type::Struct(1);
        assert_eq!(
            module.verify().unwrap_err().message,
            "invalid inline struct layout"
        );
    }

    #[test]
    fn verifies_field_paths_and_initialization_before_mutation() {
        let mut module = lowered(
            "struct Pair { a: u8, b: u64 } fn update() -> u64 { var p = Pair { a: 1, b: 2 }; p.b = 3; return p.b; }",
        );
        let mut invalid_path = module.clone();
        let instructions = &mut invalid_path.functions[0].blocks[0].instructions;
        let Some(Inst::ReadField { path, .. }) = instructions.last_mut() else {
            panic!("expected a direct field read");
        };
        path.push(1);
        assert_eq!(
            invalid_path.verify().unwrap_err().message,
            "invalid field path"
        );

        module.functions[0].blocks[0]
            .instructions
            .retain(|instruction| !matches!(instruction, Inst::WriteLocal { .. }));
        assert_eq!(
            module.verify().unwrap_err().message,
            "local may be uninitialized"
        );
    }

    #[test]
    fn independently_checks_bounds_facts_for_fixed_arrays() {
        let mut module = lowered(
            r#"
            fn gather(i: usize) -> u16 {
                let data = b"1234";
                let safe = core::load_le::<u16>(data, i & 1);
                return safe ^ core::load_le::<u16>(data, i & 3);
            }
            "#,
        );
        let report = crate::optimize::optimize_function(&mut module.functions[0]);
        assert_eq!(report.bounds_checks_removed, 1);
        module.verify().unwrap();
        let Inst::Address { bounds_proven, .. } = module.functions[0].blocks[0]
            .instructions
            .iter_mut()
            .find(|inst| {
                matches!(
                    inst,
                    Inst::Address {
                        bounds_proven: false,
                        ..
                    }
                )
            })
            .unwrap()
        else {
            unreachable!();
        };
        *bounds_proven = true;
        assert_eq!(
            module.verify().unwrap_err().message,
            "address has no bounds proof"
        );
    }

    #[test]
    fn a_view_bound_requires_the_same_view_and_an_unmodified_index() {
        let mut module = lowered(
            r#"
            fn filter(bytes: &mut [u8]) -> () {
                var i = 0usize;
                while (i < bytes.len) {
                    if (bytes[i] > 1) { bytes[i] -= 1; }
                    i += 1;
                }
            }
            fn unsafe_index(bytes: &[u8], other: &[u8]) -> u16 {
                var i = 0usize;
                if (i < bytes.len) {
                    let first = other[i];
                    let word = core::load_be::<u16>(bytes, i);
                    i += 1;
                    return (first as u16) ^ word ^ (bytes[i] as u16);
                }
                return 0;
            }
        "#,
        );
        let proved = crate::optimize::optimize_function(&mut module.functions[0]);
        assert_eq!(proved.bounds_checks_removed, 2);
        let unmatched = crate::optimize::optimize_function(&mut module.functions[1]);
        assert_eq!(unmatched.bounds_checks_removed, 0);
        module.verify().unwrap();
        let instruction = module.functions[1]
            .blocks
            .iter_mut()
            .flat_map(|block| &mut block.instructions)
            .find(|instruction| matches!(instruction, Inst::Address { .. }))
            .unwrap();
        let Inst::Address { bounds_proven, .. } = instruction else {
            unreachable!()
        };
        *bounds_proven = true;
        assert_eq!(
            module.verify().unwrap_err().message,
            "address has no bounds proof"
        );
    }

    #[test]
    fn a_checked_view_window_proves_only_accesses_inside_that_window() {
        let mut module = lowered(
            r#"
            fn packet(bytes: &[u8], other: &[u8], offset: usize) -> u32 {
                if (offset + 8 <= bytes.len) {
                    let a = core::load_le::<u32>(bytes, offset + 4);
                    let b = core::load_le::<u32>(bytes, offset + 5);
                    return a ^ b ^ core::load_le::<u32>(other, offset + 4);
                }
                return 0;
            }
            "#,
        );
        let report = crate::optimize::optimize_function(&mut module.functions[0]);
        assert_eq!(report.bounds_checks_removed, 1);
        module.verify().unwrap();
        let branch = module.functions[0]
            .blocks
            .iter_mut()
            .find(|block| matches!(block.terminator, Terminator::Branch { .. }))
            .unwrap();
        branch
            .instructions
            .retain(|inst| !matches!(inst, Inst::Guard { .. }));
        assert_eq!(
            module.verify().unwrap_err().message,
            "address has no bounds proof"
        );
    }

    #[test]
    fn rejects_malformed_float_operations() {
        let mut module = lowered("fn widen(x: f32) -> f64 = x as f64;");
        let Inst::FloatCast { bitcast, .. } = module.functions[0].blocks[0]
            .instructions
            .last_mut()
            .unwrap()
        else {
            unreachable!();
        };
        *bitcast = true;
        assert_eq!(
            module.verify().unwrap_err().message,
            "invalid float conversion"
        );

        let mut module = lowered("fn add(x: f32) -> f32 = x + x;");
        let Inst::Binary { operator, .. } = module.functions[0].blocks[0]
            .instructions
            .last_mut()
            .unwrap()
        else {
            unreachable!();
        };
        *operator = Binary::BitOr;
        assert_eq!(
            module.verify().unwrap_err().message,
            "invalid binary operation"
        );
    }

    #[test]
    fn rejects_raw_division_and_narrow_checked_shift_counts() {
        let mut module = lowered("fn divide(n: i8, d: i8) -> i8 = n / d;");
        let instruction = module.functions[0].blocks[0]
            .instructions
            .last_mut()
            .unwrap();
        let Inst::CheckedBinary {
            dest,
            operator,
            left,
            right,
            ..
        } = *instruction
        else {
            panic!("expected checked division");
        };
        *instruction = Inst::Binary {
            dest,
            operator,
            left,
            right,
        };
        assert_eq!(
            module.verify().unwrap_err().message,
            "invalid binary operation"
        );

        let mut module = lowered("fn shift(n: i8, d: usize) -> i8 = n << d;");
        let instruction = module.functions[0].blocks[0]
            .instructions
            .last_mut()
            .unwrap();
        let Inst::CheckedBinary { left, right, .. } = instruction else {
            panic!("expected checked shift");
        };
        *right = *left;
        assert!(module.verify().is_err());
    }

    #[test]
    fn rejects_duplicate_definition_bad_edges_and_call_signature() {
        let mut module = lowered("fn f(x: i32) -> i32 = x; pub fn main() -> i32 = f(1);");
        let mut duplicate = module.clone();
        let main = &mut duplicate.functions[1].blocks[0];
        main.instructions.insert(0, main.instructions[0].clone());
        assert!(
            duplicate
                .verify()
                .unwrap_err()
                .message
                .contains("duplicate definition")
        );

        let mut bad_edge = module.clone();
        let BasicBlock { terminator, .. } = &mut bad_edge.functions[1].blocks[0];
        *terminator = Terminator::Jump { target: Block(7) };
        assert_eq!(
            bad_edge.verify().unwrap_err().message,
            "invalid branch target"
        );

        let Instruction::Call { arguments, .. } = module.functions[1].blocks[0]
            .instructions
            .last_mut()
            .unwrap()
        else {
            panic!()
        };
        arguments.clear();
        assert_eq!(
            module.verify().unwrap_err().message,
            "incorrect argument count"
        );
    }

    #[test]
    fn rejects_uninitialized_local_and_array_on_reachable_paths() {
        let mut module = lowered("pub fn main() -> i32 { var x = 1; x = x + 2; return x; }");
        let body = &mut module.functions[0].blocks[0].instructions;
        let first = body
            .iter()
            .position(|inst| matches!(inst, Instruction::WriteLocal { .. }))
            .unwrap();
        body.remove(first);
        assert_eq!(
            module.verify().unwrap_err().message,
            "local may be uninitialized"
        );

        let mut module =
            lowered("pub fn main() -> i32 { let data = b\"a\"; return data[0] as i32; }");
        module.functions[0].blocks[0]
            .instructions
            .retain(|inst| !matches!(inst, Instruction::InitBytes { .. }));
        assert_eq!(
            module.verify().unwrap_err().message,
            "array may be uninitialized"
        );
    }

    #[test]
    fn merge_reads_require_initialization_on_every_incoming_edge() {
        let mut module = lowered("fn f(flag: bool) -> bool = flag && true;");
        let function = &mut module.functions[0];
        // The short-circuit expression writes its result slot in both paths.
        let entry = &mut function.blocks[0];
        let index = entry
            .instructions
            .iter()
            .position(|inst| matches!(inst, Instruction::WriteLocal { slot: 1, .. }))
            .unwrap();
        entry.instructions.remove(index);
        assert_eq!(
            module.verify().unwrap_err().message,
            "local may be uninitialized"
        );
    }

    #[test]
    fn rejects_a_store_through_an_incompatible_address() {
        let mut module = lowered("pub fn main() -> i32 { var a = [3u8]; a[0] = 4; return 0; }");
        let instructions = &mut module.functions[0].blocks[0].instructions;
        let address = instructions
            .iter_mut()
            .find_map(|inst| match inst {
                Instruction::Store { address, .. } => Some(address),
                _ => None,
            })
            .unwrap();
        *address = Value(0);
        assert_eq!(
            module.verify().unwrap_err().message,
            "store requires a checked address"
        );
    }

    #[test]
    fn rejects_box_leaks_and_adoption_of_multi_element_allocations() {
        let mut module =
            lowered("pub fn main() -> i32 { with core::box<u64>(42) as item { return 0; } }");
        module.verify().unwrap();

        let mut leaking = module.clone();
        for block in &mut leaking.functions[0].blocks {
            block
                .instructions
                .retain(|instruction| !matches!(instruction, Instruction::DropBoxSlot { .. }));
        }
        assert_eq!(
            leaking.verify().unwrap_err().message,
            "return leaves a live Box"
        );

        let instructions = module.functions[0]
            .blocks
            .iter_mut()
            .flat_map(|block| &mut block.instructions);
        for instruction in instructions {
            if let Instruction::Constant {
                ty: Type::Usize,
                bits,
                ..
            } = instruction
                && *bits == 1
            {
                *bits = 2;
            }
        }
        assert_eq!(
            module.verify().unwrap_err().message,
            "Box allocation must have one element"
        );
    }

    #[test]
    fn rejects_stale_box_views_and_ending_owner_before_the_loan() {
        let mut module = lowered(
            "pub fn main() -> i32 {
                with core::box<i32>(42) as item {
                    with &item as cell { return cell[0]; }
                }
            }",
        );
        module.verify().unwrap();
        let cleanup_block = module.functions[0]
            .blocks
            .iter()
            .position(|block| {
                block
                    .instructions
                    .iter()
                    .any(|i| matches!(i, Instruction::EndBoxBorrow { .. }))
            })
            .unwrap();
        let mut early_drop = module.clone();
        let instructions = &mut early_drop.functions[0].blocks[cleanup_block].instructions;
        let end = instructions
            .iter()
            .position(|i| matches!(i, Instruction::EndBoxBorrow { .. }))
            .unwrap();
        let drop = instructions
            .iter()
            .position(|i| matches!(i, Instruction::DropBoxSlot { .. }))
            .unwrap();
        instructions.swap(end, drop);
        assert_eq!(
            early_drop.verify().unwrap_err().message,
            "cannot drop a Box with a live loan"
        );

        let body = &mut module.functions[0].blocks[cleanup_block];
        let load = body
            .instructions
            .iter()
            .position(|instruction| matches!(instruction, Instruction::Load { .. }))
            .unwrap();
        let end = body
            .instructions
            .iter()
            .position(|instruction| matches!(instruction, Instruction::EndBoxBorrow { .. }))
            .unwrap();
        let end = body.instructions.remove(end);
        body.instructions.insert(load, end);
        assert_eq!(
            module.verify().unwrap_err().message,
            "allocation is not live on every incoming path"
        );
    }

    #[test]
    fn rejects_a_loan_from_a_box_slot_that_never_held_an_owner() {
        let mut module = lowered("pub fn main() -> i32 = 0;");
        let f = &mut module.functions[0];
        f.locals.push(Type::Boxed(segel_core::BoxElement::Single(
            segel_core::HeapElement::U64,
        )));
        f.values.push(ValueType::View(ViewType {
            nominal: None,
            element: Type::U64,
            mutable: false,
        }));
        f.blocks[0].instructions.splice(
            ..0,
            [
                Instruction::InitBoxSlot { slot: 0 },
                Instruction::BorrowBox {
                    path: vec![],
                    dest: Value(1),
                    slot: 0,
                    mutable: false,
                },
                Instruction::EndBoxBorrow { view: Value(1) },
            ],
        );
        assert_eq!(
            module.verify().unwrap_err().message,
            "Box loan requires an initialized owner"
        );
    }

    #[test]
    fn removes_only_drops_proved_empty_on_all_paths() {
        let mut module = lowered(
            "
            fn relay(x: Box<u8>) -> Box<u8> { let y = x; return y; }
            fn branch(x: Box<u8>, flag: bool) -> () { if flag { core::drop_box(x); } }
            fn cycle(input: Box<u8>, count: usize) -> () {
                var x = input;
                for i in 0usize..count {
                    with core::box<u8>(0) as next { x = next; }
                }
            }",
        );
        let count = |f: &IrFunction| {
            f.blocks
                .iter()
                .flat_map(|b| &b.instructions)
                .filter(|i| matches!(i, Inst::DropBoxSlot { .. }))
                .count()
        };
        let reports = crate::optimize::functions(&mut module, |_| true);
        assert!(reports[0].empty_drops_removed >= 2);
        assert_eq!(count(&module.functions[0]), 0);
        assert_eq!(count(&module.functions[1]), 1);
        assert_eq!(count(&module.functions[2]), 2);
        module.verify().unwrap();
        assert!(
            crate::optimize::functions(&mut module, |_| true)
                .iter()
                .all(|r| r.empty_drops_removed == 0)
        );
    }

    #[test]
    fn rejects_forged_field_loans() {
        let module = lowered(
            "struct S { a: Box<u8>, b: Box<u8> }
            fn f(input: S) -> () { var s = input; let a = &mut s.a; let b = &mut s.b; }",
        );
        for (index, expected) in [
            (0, "conflicting Box loans"),
            (2, "loan requires a Box local or field"),
        ] {
            let mut module = module.clone();
            let loans = &mut module.functions[0].blocks[0].instructions;
            let Inst::BorrowBox { path, .. } = loans
                .iter_mut()
                .rev()
                .find(|i| matches!(i, Inst::BorrowBox { .. }))
                .unwrap()
            else {
                unreachable!()
            };
            path[0] = index;
            assert_eq!(module.verify().unwrap_err().message, expected);
        }
    }

    #[test]
    fn rejects_forged_struct_cleanup_and_missing_destructor() {
        let mut module = lowered("struct Item { data: Box<u64> } fn consume(x: Item) -> () {}");
        module.structs[0].as_mut().unwrap().needs_drop = false;
        assert_eq!(
            module.verify().unwrap_err().message,
            "invalid inline struct layout"
        );
        module.structs[0].as_mut().unwrap().needs_drop = true;
        for block in &mut module.functions[0].blocks {
            block
                .instructions
                .retain(|inst| !matches!(inst, Instruction::DropBoxSlot { .. }));
        }
        assert_eq!(
            module.verify().unwrap_err().message,
            "return leaves a live Box"
        );
    }

    #[test]
    fn verifies_nested_variant_ownership_and_active_payload_checks() {
        let mut module = lowered(
            "struct Item { data: Box<u64> }
            fn consume(input: Option<Item>)->() {
                match input { .Some(x)=>{core::drop_box(x);} .None=>{} }
            }",
        );
        module.enums[0].as_mut().unwrap().needs_drop = false;
        assert_eq!(module.verify().unwrap_err().message, "invalid enum layout");
        module.enums[0].as_mut().unwrap().needs_drop = true;
        let projection = module.functions[0]
            .blocks
            .iter_mut()
            .flat_map(|b| &mut b.instructions)
            .find_map(|inst| match inst {
                Inst::VariantPayload { move_site, .. } => Some(move_site),
                _ => None,
            })
            .unwrap();
        *projection = None;
        assert_eq!(
            module.verify().unwrap_err().message,
            "payload transfer must match its copyability"
        );
    }

    #[test]
    fn rejects_return_that_leaks_an_owning_enum() {
        let mut module = lowered("fn consume(input: Option<Box<u64>>) -> () {}");
        for block in &mut module.functions[0].blocks {
            block
                .instructions
                .retain(|instruction| !matches!(instruction, Instruction::DropBoxSlot { .. }));
        }
        assert_eq!(
            module.verify().unwrap_err().message,
            "return leaves a live Box"
        );
    }
}
