//! Typed control-flow IR shared by the native backends and interpreter.

use segel_core::{
    ApplicationOp, Binary, ByteOrder, Capabilities, DEFAULT_HEAP_LIMIT, EnumType, IoError, Layout,
    Parameter, Span, Stream, StructField, StructType, Trap, Type, Unary, ViewType,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

mod affine;
mod bounds;
pub mod lower;
pub mod optimize;
mod ownership;
pub mod scalar;
mod verify;
pub use verify::VerifyError;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Value(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Block(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Func(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ValueType {
    Scalar(Type),
    Address(ViewType),
    View(ViewType),
    Capability(Stream),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryBase {
    Array(usize),
    View(Value),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StructBase {
    Local(usize),
    Address(Value),
}

pub const ALLOCATION_FAILURE: Trap = Trap::IoError(IoError::Other);
pub fn parameter_type(parameter: Parameter) -> ValueType {
    match parameter {
        Parameter::Scalar(ty) => ValueType::Scalar(ty),
        Parameter::View(view) => ValueType::View(view.storage()),
        Parameter::Stream(stream) => ValueType::Capability(stream),
    }
}

/// A fixed frame allocation whose stride comes from the module layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Array {
    pub length: u32,
    pub element: Type,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Instruction {
    Constant {
        dest: Value,
        ty: Type,
        bits: u64,
    },
    ReadLocal {
        dest: Value,
        slot: usize,
    },
    MoveLocal {
        dest: Value,
        slot: usize,
    },
    WriteLocal {
        slot: usize,
        value: Value,
    },
    InitBoxSlot {
        slot: usize,
    },
    DropBoxSlot {
        slot: usize,
    },
    DropBox {
        value: Value,
    },
    AdoptBox {
        dest: Value,
        allocation: Value,
    },
    OpenBox {
        dest: Value,
        owner: Value,
    },
    BorrowBox {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        path: Vec<usize>,
        dest: Value,
        slot: usize,
        mutable: bool,
    },
    EndBoxBorrow {
        view: Value,
    },
    Unary {
        dest: Value,
        operator: Unary,
        input: Value,
    },
    /// Total operations. Rotate counts have the operand's width.
    Binary {
        dest: Value,
        operator: Binary,
        left: Value,
        right: Value,
    },
    /// Division, remainder and shifts trap before executing invalid machine
    /// operations. Shift counts keep their original usize width for the check.
    CheckedBinary {
        dest: Value,
        operator: Binary,
        left: Value,
        right: Value,
        span: Span,
    },
    /// A wrapping result and a boolean indicating whether the exact result overflowed.
    Overflow {
        dest: Value,
        overflow: Value,
        operator: OverflowOp,
        left: Value,
        right: Value,
    },
    /// Resize integer bits. Widening extends according to the input's signedness.
    /// Checked conversions emit explicit range guards before this instruction.
    Convert {
        dest: Value,
        target: Type,
        input: Value,
    },
    /// Numeric float conversions carry their own trap site. A bit cast never converts.
    FloatCast {
        dest: Value,
        target: Type,
        input: Value,
        bitcast: bool,
        span: Span,
    },
    Select {
        dest: Value,
        condition: Value,
        yes: Value,
        no: Value,
    },
    PackStruct {
        dest: Value,
        fields: Vec<Value>,
    },
    ExtractField {
        dest: Value,
        base: Value,
        field: usize,
    },
    ReplaceField {
        dest: Value,
        base: Value,
        field: usize,
        value: Value,
    },
    /// Atomically transfer the initialized field to dest and value into its place.
    ExchangeField {
        dest: Value,
        slot: usize,
        field: usize,
        value: Value,
    },
    /// Read one field from a local or an already-checked struct address.
    ReadField {
        dest: Value,
        base: StructBase,
        path: Vec<usize>,
    },
    /// Mutate one field after the enclosing place and value have been evaluated.
    WriteField {
        base: StructBase,
        path: Vec<usize>,
        value: Value,
    },
    /// An enum is represented by a 64-bit payload word followed by a 64-bit
    /// discriminant. Absent payloads have zero bits. Nested tag-only enums
    /// store their discriminant in the payload word.
    PackVariant {
        dest: Value,
        tag: u32,
        payload: Option<Value>,
    },
    EnumTag {
        dest: Value,
        input: Value,
    },
    /// Project a variant's declared payload, or return its zero representation
    /// if the discriminant differs. This operation is total on verified enums.
    VariantPayload {
        dest: Value,
        input: Value,
        tag: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        move_site: Option<Span>,
    },
    Call {
        dest: Value,
        function: Func,
        arguments: Vec<Value>,
    },
    /// Return a wide struct into a frame local after the call succeeds.
    CallInto {
        slot: usize,
        function: Func,
        arguments: Vec<Value>,
    },
    /// Transfer a prefix of the byte view and return the host result.
    StreamIo {
        dest: Value,
        capability: Value,
        buffer: Value,
    },
    Application {
        dest: Value,
        operation: ApplicationOp,
        argument: Option<Value>,
        buffer: Option<Value>,
    },
    /// Allocate a zeroed typed buffer. Recoverable allocation ends its block
    /// with a branch on success, and the view is available on the true edge.
    Allocate {
        dest: Value,
        size: Value,
        span: Span,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        box_slice: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        success: Option<Value>,
    },
    /// End the lifetime of the original allocation. Repeated cleanup is benign.
    Release {
        owner: Value,
    },
    Guard {
        condition: Value,
        kind: Trap,
        span: Span,
    },
    /// A runtime-checked address unless the verifier can prove the complete
    /// access fits. Word accesses use byte indices.
    Address {
        dest: Value,
        base: MemoryBase,
        index: Value,
        access: Type,
        span: Span,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        bounds_proven: bool,
    },
    Borrow {
        dest: Value,
        base: MemoryBase,
        range: Option<(Value, Value)>,
        view: ViewType,
        span: Span,
    },
    ViewLength {
        dest: Value,
        view: Value,
    },
    Load {
        dest: Value,
        address: Value,
        order: ByteOrder,
    },
    Store {
        address: Value,
        value: Value,
        order: ByteOrder,
    },
    ArrayEqual {
        dest: Value,
        left: usize,
        right: usize,
    },
    Fill {
        array: usize,
        value: Value,
    },
    InitArray {
        array: usize,
        elements: Vec<Value>,
    },
    InitBytes {
        array: usize,
        bytes: Vec<u8>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverflowOp {
    Add,
    Sub,
    Mul,
}

impl Instruction {
    pub fn destination(&self) -> Option<Value> {
        use Instruction::*;
        match *self {
            Constant { dest, .. }
            | ReadLocal { dest, .. }
            | MoveLocal { dest, .. }
            | AdoptBox { dest, .. }
            | OpenBox { dest, .. }
            | BorrowBox { dest, .. }
            | Unary { dest, .. }
            | Binary { dest, .. }
            | CheckedBinary { dest, .. }
            | Overflow { dest, .. }
            | Convert { dest, .. }
            | FloatCast { dest, .. }
            | Select { dest, .. }
            | PackStruct { dest, .. }
            | ExtractField { dest, .. }
            | ReplaceField { dest, .. }
            | ExchangeField { dest, .. }
            | ReadField { dest, .. }
            | PackVariant { dest, .. }
            | EnumTag { dest, .. }
            | VariantPayload { dest, .. }
            | Call { dest, .. }
            | StreamIo { dest, .. }
            | Application { dest, .. }
            | Allocate { dest, .. }
            | Address { dest, .. }
            | Borrow { dest, .. }
            | ViewLength { dest, .. }
            | Load { dest, .. }
            | ArrayEqual { dest, .. } => Some(dest),
            WriteLocal { .. }
            | InitBoxSlot { .. }
            | DropBoxSlot { .. }
            | DropBox { .. }
            | EndBoxBorrow { .. }
            | WriteField { .. }
            | CallInto { .. }
            | Release { .. }
            | Guard { .. }
            | Store { .. }
            | Fill { .. }
            | InitArray { .. }
            | InitBytes { .. } => None,
        }
    }

    pub fn called_function(&self) -> Option<Func> {
        match *self {
            Self::Call { function, .. } | Self::CallInto { function, .. } => Some(function),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Terminator {
    Return {
        value: Value,
    },
    Jump {
        target: Block,
    },
    Branch {
        condition: Value,
        yes: Block,
        no: Block,
    },
}

impl Terminator {
    pub fn successors(self) -> impl Iterator<Item = Block> {
        let targets = match self {
            Self::Return { .. } => [None, None],
            Self::Jump { target } => [Some(target), None],
            Self::Branch { yes, no, .. } => [Some(yes), Some(no)],
        };
        targets.into_iter().flatten()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BasicBlock {
    pub instructions: Vec<Instruction>,
    pub terminator: Terminator,
}

impl BasicBlock {
    /// Recognize a constructor whose value is used immediately by the return.
    /// Earlier instructions have evaluated and captured all operands.
    pub fn returned_constructor(&self) -> Option<&Instruction> {
        let inst = self.instructions.last()?;
        let Terminator::Return { value } = self.terminator else {
            return None;
        };
        (matches!(
            inst,
            Instruction::PackStruct { .. } | Instruction::PackVariant { .. }
        ) && inst.destination() == Some(value))
        .then_some(inst)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IrFunction {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span_offset: Option<i32>,
    /// Parameter values occupy the first registers in declaration order.
    pub parameters: Vec<Parameter>,
    pub result: Type,
    pub locals: Vec<Type>,
    pub arrays: Vec<Array>,
    pub values: Vec<ValueType>,
    /// The entry is block zero. Blocks are stored in reverse postorder.
    pub blocks: Vec<BasicBlock>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Module {
    pub entry: Option<Func>,
    pub functions: Vec<IrFunction>,
    pub structs: Vec<Option<StructType>>,
    #[serde(default)]
    pub enums: Vec<Option<EnumType>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub wide_enums: BTreeMap<u32, Layout>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub streams: Vec<Stream>,
    #[serde(default, skip_serializing_if = "Capabilities::is_empty")]
    pub capabilities: Capabilities,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heap_limit: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heap_budget: Option<u64>,
}

impl Module {
    pub fn needs_drop(&self, ty: Type) -> bool {
        segel_core::needs_drop(
            ty,
            |id| self.struct_type(Type::Struct(id)),
            |id| self.enum_type(Type::Enum(id)),
        )
    }

    /// The active tag selects exactly one of these release paths.
    pub fn owning_variants(&self, ty: Type) -> impl Iterator<Item = (usize, Type)> + Clone + '_ {
        self.enum_type(ty)
            .expect("verified enum")
            .variants
            .iter()
            .enumerate()
            .filter_map(move |(tag, v)| Some((tag, v.payload.filter(|&p| self.needs_drop(p))?)))
    }

    pub fn owning_fields(&self, ty: Type) -> Vec<(u32, Type)> {
        fn append(module: &Module, ty: Type, offset: u32, out: &mut Vec<(u32, Type)>) {
            if !module.needs_drop(ty) {
                return;
            }
            if let Some(structure) = module.struct_type(ty) {
                for field in structure.fields.iter().rev() {
                    append(module, field.ty, offset + field.offset, out);
                }
            } else {
                out.push((offset, ty));
            }
        }
        let mut fields = Vec::new();
        append(self, ty, 0, &mut fields);
        fields
    }

    pub fn heap_limit(&self) -> u64 {
        self.heap_limit.unwrap_or(DEFAULT_HEAP_LIMIT)
    }

    pub fn struct_type(&self, ty: Type) -> Option<&StructType> {
        if let Type::Struct(id) = ty {
            self.structs.get(id as usize)?.as_ref()
        } else {
            None
        }
    }

    pub fn packed_struct(&self, ty: Type) -> Option<&StructType> {
        self.struct_type(ty)
            .filter(|layout| layout.packed_size().is_some())
    }

    pub fn is_affine(&self, ty: Type) -> bool {
        match ty {
            Type::Boxed(_) => true,
            Type::Struct(_) => self
                .struct_type(ty)
                .is_some_and(|structure| !structure.copyable),
            Type::Enum(_) => self.enum_type(ty).is_some_and(|variant| !variant.copyable),
            _ => false,
        }
    }

    pub fn indirect_struct(&self, ty: Type) -> Option<&StructType> {
        self.struct_type(ty)
            .filter(|layout| layout.packed_size().is_none())
    }

    pub fn indirect_layout(&self, ty: Type) -> Option<Layout> {
        match ty {
            Type::Enum(id) => self.wide_enums.get(&id).copied(),
            Type::Struct(_) => self.indirect_struct(ty).map(|structure| Layout {
                size: structure.size,
                align: structure.align,
            }),
            _ => None,
        }
    }

    pub fn is_inline_enum(&self, ty: Type) -> bool {
        matches!(ty, Type::Enum(id) if !self.wide_enums.contains_key(&id))
    }

    pub fn storage_layout(&self, ty: Type) -> Layout {
        if let Type::Enum(id) = ty {
            return self
                .wide_enums
                .get(&id)
                .copied()
                .unwrap_or(Layout::INLINE_ENUM_STORAGE);
        }
        self.struct_type(ty).map_or_else(
            || Layout::scalar(ty),
            |structure| Layout {
                size: structure.size,
                align: structure.align,
            },
        )
    }

    pub fn storage_size(&self, ty: Type) -> u32 {
        self.storage_layout(ty).size
    }

    /// Split a small padded struct copy at field boundaries. Include padding
    /// so adapters can use the same byte-preserving layout as a bulk copy.
    pub fn small_padded_copy(&self, ty: Type) -> Option<Vec<(u32, u32)>> {
        let structure = self.indirect_struct(ty)?;
        if structure.size > 32 || structure.fields.len() > 4 {
            return None;
        }
        let mut parts = Vec::new();
        let mut cursor = 0;
        let mut padded = false;
        let mut append = |mut start: u32, end: u32| {
            while start < end {
                let size = [8, 4, 2, 1]
                    .into_iter()
                    .find(|size| start.is_multiple_of(*size) && *size <= end - start)
                    .expect("a byte fits");
                parts.push((start, size));
                start += size;
            }
        };
        for field in &structure.fields {
            padded |= field.offset > cursor;
            append(cursor, field.offset);
            cursor = field.offset + self.storage_size(field.ty);
            append(field.offset, cursor);
        }
        padded |= structure.size > cursor;
        append(cursor, structure.size);
        (padded && parts.len() <= 8).then_some(parts)
    }

    /// Aggregate instructions that create an immutable storage snapshot in
    /// their frame. Parameters and projections refer to an existing snapshot.
    pub fn aggregate_temporaries<'a>(
        &'a self,
        function: &'a IrFunction,
    ) -> impl Iterator<Item = (Value, Layout)> + 'a {
        function
            .blocks
            .iter()
            .take(if self.structs.is_empty() && self.wide_enums.is_empty() {
                0
            } else {
                function.blocks.len()
            })
            .flat_map(|block| &block.instructions)
            .filter_map(|instruction| {
                let (Instruction::ReadLocal { dest, .. }
                | Instruction::MoveLocal { dest, .. }
                | Instruction::PackStruct { dest, .. }
                | Instruction::ReplaceField { dest, .. }
                | Instruction::ExchangeField { dest, .. }
                | Instruction::ReadField { dest, .. }
                | Instruction::PackVariant { dest, .. }
                | Instruction::VariantPayload { dest, .. }
                | Instruction::Call { dest, .. }
                | Instruction::Load { dest, .. }) = *instruction
                else {
                    return None;
                };
                let ValueType::Scalar(ty) = function.values[dest.0 as usize] else {
                    return None;
                };
                Some((dest, self.indirect_layout(ty)?))
            })
    }

    pub fn enum_type(&self, ty: Type) -> Option<&EnumType> {
        if let Type::Enum(id) = ty {
            self.enums.get(id as usize)?.as_ref()
        } else {
            None
        }
    }

    pub fn box_field(&self, ty: Type, path: &[usize]) -> Option<(segel_core::BoxElement, u32)> {
        box_field(ty, path, |ty| self.struct_type(ty))
    }

    pub fn field_path(&self, ty: Type, path: &[usize]) -> Option<(Type, u32)> {
        field_path(ty, path, |ty| self.struct_type(ty))
    }
}

fn box_field<'a>(
    ty: Type,
    path: &[usize],
    structure: impl Fn(Type) -> Option<&'a StructType>,
) -> Option<(segel_core::BoxElement, u32)> {
    let (Type::Boxed(element), offset) = (if path.is_empty() {
        (ty, 0)
    } else {
        field_path(ty, path, structure)?
    }) else {
        return None;
    };
    Some((element, offset))
}

fn field_path<'a>(
    mut ty: Type,
    path: &[usize],
    structure: impl Fn(Type) -> Option<&'a StructType>,
) -> Option<(Type, u32)> {
    if path.is_empty() {
        return None;
    }
    let mut offset = 0u32;
    for &index in path {
        let field = structure(ty)?.fields.get(index)?;
        offset = offset.checked_add(field.offset)?;
        ty = field.ty;
    }
    Some((ty, offset))
}

pub fn field_bits(field: &StructField) -> (u32, u64) {
    let shift = field.offset * 8;
    let width = field.ty.numeric_width().unwrap_or(8);
    (shift, u64::MAX >> (64 - width))
}

pub fn is_scalar(ty: Type) -> bool {
    ty.numeric_width().is_some() || matches!(ty, Type::Unit | Type::Bool)
}

pub fn comparison(operator: Binary) -> bool {
    matches!(
        operator,
        Binary::Eq | Binary::Ne | Binary::Lt | Binary::Le | Binary::Gt | Binary::Ge
    )
}

impl Array {
    pub fn stride(self, module: &Module) -> u32 {
        module.storage_size(self.element)
    }
}
