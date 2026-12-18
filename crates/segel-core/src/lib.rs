//! Data-only interchange for the checked core.
//!
//! The evaluator and native lowering each implement the operations independently.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

mod aggregate_layout;
mod application;
pub use aggregate_layout::{ENUM_PAYLOAD_OFFSET, aggregate_layouts, float_equality_cost};
pub use application::{
    ApplicationOp, Audio, Capabilities, Framebuffer, Input as ApplicationInput, MAX_SLEEP_MS,
    Timing, Window, physical_key,
};

pub const FORMAT_VERSION: u32 = 34;

fn byte_element() -> Type {
    Type::U8
}

fn is_byte_element(ty: &Type) -> bool {
    *ty == Type::U8
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Span {
    pub start: u32,
    pub end: u32,
}

impl Span {
    #[inline]
    pub fn shifted(self, offset: i32) -> Self {
        if offset == 0 {
            return self;
        }
        Self {
            start: self.start.saturating_add_signed(offset),
            end: self.end.saturating_add_signed(offset),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Type {
    Unit,
    Bool,
    I8,
    I16,
    I32,
    I64,
    F32,
    F64,
    Isize,
    U8,
    U16,
    U32,
    U64,
    Usize,
    Boxed(BoxElement),
    Enum(u32),
    #[serde(alias = "record")]
    Struct(u32),
}

impl Type {
    pub const fn is_float(self) -> bool {
        matches!(self, Self::F32 | Self::F64)
    }

    pub const fn numeric_width(self) -> Option<u32> {
        match self {
            Self::F32 => Some(32),
            Self::F64 => Some(64),
            _ => self.width(),
        }
    }

    /// Integer width. Float storage has a width but cannot be used as an index.
    pub const fn width(self) -> Option<u32> {
        match self {
            Self::I8 | Self::U8 => Some(8),
            Self::I16 | Self::U16 => Some(16),
            Self::I32 | Self::U32 => Some(32),
            Self::I64 | Self::Isize | Self::U64 | Self::Usize => Some(64),
            Self::F32
            | Self::F64
            | Self::Unit
            | Self::Bool
            | Self::Enum(_)
            | Self::Struct(_)
            | Self::Boxed(_) => None,
        }
    }

    pub const fn signed(self) -> bool {
        matches!(
            self,
            Self::I8 | Self::I16 | Self::I32 | Self::I64 | Self::Isize
        )
    }

    pub const fn endian_bytes(self) -> Option<usize> {
        match self {
            Self::I16 | Self::U16 => Some(2),
            Self::I32 | Self::U32 => Some(4),
            Self::I64 | Self::U64 => Some(8),
            _ => None,
        }
    }
}

macro_rules! box_elements {
    ($($element:ident),+) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum HeapElement { $($element),+, Struct(u32), Enum(u32) }

        impl HeapElement {
            pub const fn ty(self) -> Type {
                match self {
                    $(Self::$element => Type::$element,)+
                    Self::Struct(id) => Type::Struct(id),
                    Self::Enum(id) => Type::Enum(id),
                }
            }

            pub const fn from_type(ty: Type) -> Option<Self> {
                match ty {
                    $(Type::$element => Some(Self::$element),)+
                    Type::Struct(id) => Some(Self::Struct(id)),
                    Type::Enum(id) => Some(Self::Enum(id)),
                    _ => None,
                }
            }
        }
    };
}

box_elements!(
    Bool, F32, F64, I8, I16, I32, I64, Isize, U8, U16, U32, U64, Usize
);

pub const BOX_SLICE_HEADER: u64 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum BoxElement {
    Single(HeapElement),
    Slice { slice: HeapElement },
}

impl BoxElement {
    pub fn from_type(ty: Type, slice: bool) -> Option<Self> {
        let element = HeapElement::from_type(ty)?;
        Some(if slice {
            Self::Slice { slice: element }
        } else {
            Self::Single(element)
        })
    }

    pub const fn ty(self) -> Type {
        match self {
            Self::Single(element) | Self::Slice { slice: element } => element.ty(),
        }
    }

    pub const fn is_slice(self) -> bool {
        matches!(self, Self::Slice { .. })
    }

    pub const fn header(self) -> u64 {
        if self.is_slice() { BOX_SLICE_HEADER } else { 0 }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum Value {
    Unit,
    Bool(bool),
    /// The type and integer bit pattern, with unused upper bits zero.
    Int(Type, u64),
    /// Raw IEEE bits so serialization preserves NaNs and signed zeros.
    F32(u32),
    F64(u64),
    Boxed(BoxElement, u64),
    Enum {
        ty: u32,
        tag: u32,
        /// Payload bits for scalar payloads, or a boxed struct/value for aggregate payloads.
        /// `None` for payloadless variants.
        payload: Option<Box<Value>>,
    },
    #[serde(alias = "record")]
    Struct {
        ty: u32,
        fields: Vec<Value>,
    },
}

impl Value {
    pub const fn ty(&self) -> Type {
        match self {
            Self::Unit => Type::Unit,
            Self::Bool(_) => Type::Bool,
            Self::F32(_) => Type::F32,
            Self::F64(_) => Type::F64,
            Self::Int(ty, _) => *ty,
            Self::Boxed(element, _) => Type::Boxed(*element),
            Self::Enum { ty, .. } => Type::Enum(*ty),
            Self::Struct { ty, .. } => Type::Struct(*ty),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unary {
    Neg,
    Abs,
    Sqrt,
    Not,
    BitNot,
    PopCount,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Binary {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    WrappingAdd,
    WrappingSub,
    WrappingMul,
    SaturatingAdd,
    SaturatingSub,
    Min,
    Max,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    RotateLeft,
    RotateRight,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum Trap {
    ArithmeticOverflow = 1,
    DivisionByZero,
    ConversionOutOfRange,
    ShiftOutOfRange,
    AssertionFalse,
    PreconditionFalse,
    PostconditionFalse,
    IndexOutOfBounds,
    IoError(IoError),
}

impl Trap {
    pub const fn code(self) -> i64 {
        match self {
            Self::ArithmeticOverflow => 1,
            Self::DivisionByZero => 2,
            Self::ConversionOutOfRange => 3,
            Self::ShiftOutOfRange => 4,
            Self::AssertionFalse => 5,
            Self::PreconditionFalse => 6,
            Self::PostconditionFalse => 7,
            Self::IndexOutOfBounds => 8,
            Self::IoError(error) => 100 + error as i64,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ByteOrder {
    Little,
    Big,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Expr {
    pub span: Span,
    #[serde(flatten)]
    pub kind: ExprKind,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CastMode {
    #[default]
    Checked,
    Truncate,
    BitPreserve,
}

impl CastMode {
    pub const fn is_checked(&self) -> bool {
        matches!(self, Self::Checked)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ExprKind {
    Const {
        value: Value,
    },
    Local {
        slot: usize,
    },
    Element {
        array: ArrayBase,
        index: Box<Expr>,
    },
    LoadWord {
        array: ArrayBase,
        index: Box<Expr>,
        word: Type,
        order: ByteOrder,
    },
    StreamIo {
        stream: Stream,
        buffer: Box<Borrow>,
        result: u32,
    },
    Application {
        operation: ApplicationOp,
        argument: Option<Box<Expr>>,
        buffer: Option<Box<Borrow>>,
    },
    #[serde(alias = "record")]
    Struct {
        ty: u32,
        fields: Vec<(usize, Expr)>,
    },
    /// Evaluate the replacement, then exchange it for one initialized field.
    ExchangeField {
        slot: usize,
        field: usize,
        value: Box<Expr>,
    },
    /// Consume the entire local, transferring its only owning field.
    TakeField {
        slot: usize,
        field: usize,
    },
    Field {
        base: Box<Expr>,
        field: usize,
    },
    Variant {
        ty: u32,
        tag: u32,
        payload: Option<Box<Expr>>,
    },
    Match {
        input: Box<Expr>,
        arms: Vec<MatchArm<Expr>>,
        result: Type,
    },
    If {
        condition: Box<Expr>,
        then_value: Box<Expr>,
        else_value: Box<Expr>,
        result: Type,
    },
    Propagate {
        input: Box<Expr>,
        success: Type,
        return_enum: u32,
    },
    ArrayEqual {
        left: usize,
        right: usize,
    },
    ViewLength {
        view: usize,
    },
    Unary {
        operator: Unary,
        input: Box<Expr>,
    },
    Binary {
        operator: Binary,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Cast {
        target: Type,
        input: Box<Expr>,
        #[serde(default, skip_serializing_if = "CastMode::is_checked")]
        mode: CastMode,
    },
    Call {
        function: usize,
        arguments: Vec<Argument>,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Stmt {
    pub span: Span,
    #[serde(flatten)]
    pub kind: StmtKind,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum StmtKind {
    BoxScope {
        slot: usize,
        initial: Expr,
        body: Vec<Stmt>,
        on_failure: Option<Vec<Stmt>>,
    },
    BoxSliceScope {
        slot: usize,
        count: Expr,
        body: Vec<Stmt>,
        on_failure: Option<Vec<Stmt>>,
    },
    OwnerScope {
        slot: usize,
        body: Vec<Stmt>,
    },
    OpenBox {
        owner: Expr,
        view: usize,
        body: Vec<Stmt>,
    },
    BorrowBox {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        path: Vec<usize>,
        slot: usize,
        view: usize,
        mutable: bool,
        body: Vec<Stmt>,
    },
    DropBox {
        value: Expr,
    },
    BorrowScope {
        parent: Box<Borrow>,
        view: usize,
        body: Vec<Stmt>,
    },
    SplitView {
        parent: Box<Borrow>,
        at: Expr,
        left: usize,
        right: usize,
        body: Vec<Stmt>,
    },
    AllocScope {
        size: Expr,
        #[serde(default = "byte_element", skip_serializing_if = "is_byte_element")]
        element: Type,
        view: usize,
        body: Vec<Stmt>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on_failure: Option<Vec<Stmt>>,
    },
    /// Unscoped allocation retained for checked-core versions 11 and 12.
    Alloc {
        size: Expr,
        view: usize,
    },
    Free {
        view: usize,
    },
    Set {
        slot: usize,
        value: Expr,
    },
    InitArray {
        array: usize,
        elements: Vec<Expr>,
    },
    InitBytes {
        array: usize,
        bytes: Vec<u8>,
    },
    FillArray {
        array: usize,
        value: Expr,
    },
    SetElement {
        array: ArrayBase,
        index: Expr,
        value: Expr,
        update: Option<Binary>,
        place_span: Span,
    },
    StoreWord {
        array: ArrayBase,
        index: Expr,
        value: Expr,
        word: Type,
        order: ByteOrder,
    },
    SetField {
        place: StructPlace,
        fields: Vec<usize>,
        value: Expr,
        update: Option<Binary>,
    },
    Return {
        value: Expr,
    },
    Assert {
        condition: Expr,
    },
    Contract {
        condition: Expr,
        /// True for a return contract and false for an entry contract.
        post: bool,
    },
    Evaluate {
        value: Expr,
    },
    If {
        condition: Expr,
        then_body: Vec<Stmt>,
        else_body: Vec<Stmt>,
    },
    While {
        condition: Option<Expr>,
        body: Vec<Stmt>,
    },
    Match {
        input: Expr,
        arms: Vec<MatchArm<Vec<Stmt>>>,
    },
    Break,
    Continue,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StructPlace {
    Local {
        slot: usize,
    },
    Element {
        array: ArrayBase,
        index: Expr,
        span: Span,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MatchArm<T> {
    /// Selected variant of an enum, absent for an enum wildcard or scalar arm.
    pub tag: Option<u32>,
    pub bind: Option<usize>,
    /// Width-normalized bits when testing a scalar or primitive variant payload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub literal: Option<u64>,
    pub body: T,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ArrayBase {
    Local(usize),
    View { slot: usize },
}

impl ViewType {
    /// Nominal read authority is checked at the source boundary. Runtime
    /// windows have only element layout and mutability.
    pub fn storage(self) -> Self {
        Self {
            nominal: None,
            ..self
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewType {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nominal: Option<u32>,
    pub element: Type,
    pub mutable: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stream {
    Stdin,
    Stdout,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u32)]
pub enum IoError {
    Denied,
    Interrupted,
    WouldBlock,
    Closed,
    Other,
}

impl IoError {
    pub const NAMES: [&'static str; 5] = ["Denied", "Interrupted", "WouldBlock", "Closed", "Other"];
}

/// Byte transfers supplied by the environment that grants the streams.
pub trait Host {
    fn read(&mut self, capacity: usize) -> Result<Vec<u8>, IoError>;
    fn write(&mut self, bytes: &[u8]) -> Result<usize, IoError>;
    fn application(&mut self, _: ApplicationOp, _: u64, _: &[u8]) -> Option<u64> {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Parameter {
    Scalar(Type),
    View(ViewType),
    Stream(Stream),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Argument {
    Borrow { borrow: Borrow },
    Stream { stream: Stream },
    Scalar(Expr),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Borrow {
    pub base: ArrayBase,
    pub mutable: bool,
    pub span: Span,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<Box<BorrowRange>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BorrowRange {
    pub start: Expr,
    pub end: Expr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArrayType {
    pub element: Type,
    pub length: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Function {
    pub name: String,
    /// Byte displacement from the revision in which this body was checked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span_offset: Option<i32>,
    pub parameters: Vec<Parameter>,
    pub result: Type,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub io: bool,
    /// Scalar parameters occupy the initial slots in scalar declaration order.
    /// View parameters have an independent slot sequence.
    pub locals: Vec<Type>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub arrays: Vec<ArrayType>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub postcondition: Option<Postcondition>,
    pub body: Vec<Stmt>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Postcondition {
    pub slot: usize,
    pub condition: Expr,
    pub span: Span,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EnumVariant {
    pub name: String,
    pub payload: Option<Type>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EnumType {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs_drop: bool,
    pub name: String,
    pub variants: Vec<EnumVariant>,
    #[serde(default = "copyable_enum", skip_serializing_if = "is_copyable_enum")]
    pub copyable: bool,
}

impl EnumType {
    pub fn box_payloads(&self) -> impl Iterator<Item = (usize, BoxElement)> {
        self.variants
            .iter()
            .enumerate()
            .filter_map(|(tag, variant)| {
                if let Some(Type::Boxed(element)) = variant.payload {
                    Some((tag, element))
                } else {
                    None
                }
            })
    }
}

pub fn needs_drop<'a>(
    ty: Type,
    structure: impl FnOnce(u32) -> Option<&'a StructType>,
    enumeration: impl FnOnce(u32) -> Option<&'a EnumType>,
) -> bool {
    match ty {
        Type::Boxed(_) => true,
        Type::Struct(id) => structure(id).is_some_and(|ty| ty.needs_drop),
        Type::Enum(id) => enumeration(id).is_some_and(|ty| ty.needs_drop),
        _ => false,
    }
}

fn copyable_enum() -> bool {
    true
}

fn is_copyable_enum(copyable: &bool) -> bool {
    *copyable
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StructField {
    pub name: String,
    pub ty: Type,
    pub offset: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StructType {
    pub name: String,
    pub fields: Vec<StructField>,
    pub size: u32,
    pub align: u32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub copyable: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs_drop: bool,
}

impl StructType {
    /// Byte width for the packed-register ABI, when all fields are scalars
    /// at adjacent byte offsets and the tail padding fits the register.
    pub fn packed_size(&self) -> Option<u32> {
        packed_fields(
            self.size,
            self.fields.iter().map(|field| (field, field.offset)),
        )
    }
}

fn packed_fields<'a>(
    size: u32,
    fields: impl Iterator<Item = (&'a StructField, u32)>,
) -> Option<u32> {
    if !matches!(size, 1 | 2 | 4 | 8) {
        return None;
    }
    let mut end = 0u32;
    for (field, offset) in fields {
        let bits = field
            .ty
            .numeric_width()
            .or((field.ty == Type::Bool).then_some(8))?;
        if offset != end {
            return None;
        }
        end = end.checked_add(bits / 8)?;
    }
    (end <= size).then_some(size)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Layout {
    pub size: u32,
    pub align: u32,
}

/// A zero-filled allocation can hold copyable types whose all-zero bit
/// pattern is a valid value. Enum tag zero selects the first variant.
pub fn zeroed_storage_layout<'a>(
    ty: Type,
    structure: impl Fn(u32) -> Option<&'a StructType>,
    enumeration: impl Fn(u32) -> Option<(&'a EnumType, Layout)>,
) -> Option<Layout> {
    fn resolve<'a>(
        ty: Type,
        structure: &impl Fn(u32) -> Option<&'a StructType>,
        enumeration: &impl Fn(u32) -> Option<(&'a EnumType, Layout)>,
        depth: u8,
    ) -> Option<Layout> {
        match ty {
            Type::Struct(id) if depth < 32 => {
                let ty = structure(id)?;
                if !ty.copyable || ty.size == 0 {
                    return None;
                }
                for field in &ty.fields {
                    resolve(field.ty, structure, enumeration, depth + 1)?;
                }
                Some(Layout {
                    size: ty.size,
                    align: ty.align,
                })
            }
            Type::Enum(id) if depth < 32 => {
                let (ty, layout) = enumeration(id)?;
                if !ty.copyable {
                    return None;
                }
                if let Some(payload) = ty.variants.first()?.payload {
                    resolve(payload, structure, enumeration, depth + 1)?;
                }
                Some(layout)
            }
            Type::Struct(_) | Type::Enum(_) | Type::Boxed(_) => None,
            _ => Some(Layout::scalar(ty)),
        }
    }
    if ty == Type::Unit {
        return None;
    }
    resolve(ty, &structure, &enumeration, 0)
}

impl Layout {
    pub const INLINE_ENUM_STORAGE: Self = Self { size: 16, align: 8 };

    pub fn append_field(self, member: Self) -> Option<(u32, Self)> {
        let offset = self.size.checked_next_multiple_of(member.align)?;
        Some((
            offset,
            Self {
                size: offset.checked_add(member.size)?,
                align: self.align.max(member.align),
            },
        ))
    }

    pub fn finish_struct(self) -> Option<Self> {
        Some(Self {
            size: self.size.max(1).checked_next_multiple_of(self.align)?,
            ..self
        })
    }

    pub fn scalar(ty: Type) -> Self {
        let size = if matches!(ty, Type::Boxed(_)) {
            8
        } else if matches!(ty, Type::Enum(_)) {
            16
        } else {
            ty.numeric_width().unwrap_or(8) / 8
        };
        Self { size, align: size }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Program {
    pub version: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub enums: Vec<EnumType>,
    #[serde(default, alias = "records", skip_serializing_if = "Vec::is_empty")]
    pub structs: Vec<StructType>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub wide_enums: BTreeMap<u32, Layout>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heap_limit: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heap_budget: Option<u64>,
    pub functions: Vec<Function>,
}

pub const DEFAULT_HEAP_LIMIT: u64 = 1 << 20;

impl Program {
    pub fn needs_drop(&self, ty: Type) -> bool {
        if self.version < 29
            && let Type::Enum(id) = ty
        {
            // Earlier cores supported only direct owning payloads.
            return self
                .enums
                .get(id as usize)
                .is_some_and(|e| e.box_payloads().next().is_some());
        }
        needs_drop(
            ty,
            |id| self.structs.get(id as usize),
            |id| self.enums.get(id as usize),
        )
    }

    pub fn layout(&self, ty: Type) -> Layout {
        match ty {
            Type::Struct(id) => {
                let structure = &self.structs[id as usize];
                Layout {
                    size: structure.size,
                    align: structure.align,
                }
            }
            Type::Enum(id) => self
                .wide_enums
                .get(&id)
                .copied()
                .unwrap_or(Layout::INLINE_ENUM_STORAGE),
            _ => Layout::scalar(ty),
        }
    }

    pub fn heap_limit(&self) -> usize {
        self.heap_limit.unwrap_or(DEFAULT_HEAP_LIMIT) as usize
    }
}
