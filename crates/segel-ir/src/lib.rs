//! Segel IR — a compact, SSA-based, backend-independent intermediate representation.
//!
//! The IR is designed to be:
//! - **Compact**: indices instead of handles, dense type encoding
//! - **Deterministic**: stable ordering
//! - **Typed**: every value has a statically known type
//! - **SSA**: values are defined once, basic blocks have explicit control-flow edges
//! - **Backend-friendly**: straightforward to lower to Cranelift, LLVM, or interpret

#![allow(dead_code)]
#![allow(clippy::type_complexity)]

use segel_core::{ArrayBase, Binary, Borrow, ByteOrder, CastMode, Span, Stream, Trap, Type, Unary};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// A reference to an SSA value within a function.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Value(pub u32);

impl Value {
    pub const fn as_u32(self) -> u32 {
        self.0
    }
}

/// A reference to a basic block within a function.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Block(pub u32);

impl Block {
    pub const fn as_u32(self) -> u32 {
        self.0
    }
}

/// A reference to a function within a module.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Func(pub u32);

/// IR-level type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum IrType {
    Unit,
    Bool,
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
    Isize,
    Usize,
    Enum(u32),
    Struct(u32),
    Ptr,
}

impl IrType {
    pub fn width_bits(self) -> u32 {
        match self {
            IrType::Unit | IrType::Bool => 8,
            IrType::I8 | IrType::U8 => 8,
            IrType::I16 | IrType::U16 => 16,
            IrType::I32 | IrType::U32 => 32,
            IrType::I64 | IrType::U64 | IrType::Isize | IrType::Usize | IrType::Ptr => 64,
            IrType::Enum(_) => 128,
            IrType::Struct(_) => 64,
        }
    }

    pub fn is_signed(self) -> bool {
        matches!(
            self,
            IrType::I8 | IrType::I16 | IrType::I32 | IrType::I64 | IrType::Isize
        )
    }

    pub fn from_core(ty: Type) -> Self {
        match ty {
            Type::Unit => IrType::Unit,
            Type::Bool => IrType::Bool,
            Type::I8 => IrType::I8,
            Type::I16 => IrType::I16,
            Type::I32 => IrType::I32,
            Type::I64 => IrType::I64,
            Type::Isize => IrType::Isize,
            Type::U8 => IrType::U8,
            Type::U16 => IrType::U16,
            Type::U32 => IrType::U32,
            Type::U64 => IrType::U64,
            Type::Usize => IrType::Usize,
            Type::Enum(e) => IrType::Enum(e),
            Type::Struct(s) => IrType::Struct(s),
        }
    }

    pub fn to_core(self) -> Type {
        match self {
            IrType::Unit => Type::Unit,
            IrType::Bool => Type::Bool,
            IrType::I8 => Type::I8,
            IrType::I16 => Type::I16,
            IrType::I32 => Type::I32,
            IrType::I64 => Type::I64,
            IrType::Isize => Type::Isize,
            IrType::U8 => Type::U8,
            IrType::U16 => Type::U16,
            IrType::U32 => Type::U32,
            IrType::U64 => Type::U64,
            IrType::Usize => Type::Usize,
            IrType::Enum(e) => Type::Enum(e),
            IrType::Struct(s) => Type::Struct(s),
            IrType::Ptr => Type::U64,
        }
    }
}

/// A constant value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Constant {
    Unit,
    Bool(bool),
    Int(Type, u64),
}

impl Constant {
    pub fn ty(&self) -> IrType {
        match self {
            Constant::Unit => IrType::Unit,
            Constant::Bool(_) => IrType::Bool,
            Constant::Int(ty, _) => IrType::from_core(*ty),
        }
    }
}

/// An individual IR instruction (non-terminator).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Instruction {
    Const {
        dest: Value,
        value: Constant,
    },
    Local {
        dest: Value,
        ty: IrType,
        slot: usize,
    },
    SetLocal {
        slot: usize,
        value: Value,
    },
    Unary {
        dest: Value,
        ty: IrType,
        op: Unary,
        input: Value,
    },
    Binary {
        dest: Value,
        ty: IrType,
        op: Binary,
        left: Value,
        right: Value,
    },
    Cast {
        dest: Value,
        target: IrType,
        input: Value,
        mode: CastMode,
        span: Span,
    },
    Call {
        dest: Value,
        ty: IrType,
        func: Func,
        arguments: Vec<Value>,
    },
    Trap {
        kind: Trap,
        span: Span,
    },
    Assert {
        condition: Value,
        kind: Trap,
        span: Span,
    },
    Contract {
        condition: Value,
        kind: Trap,
        span: Span,
    },
    Load {
        dest: Value,
        ty: IrType,
        array: ArrayBase,
        index: Value,
    },
    Store {
        array: ArrayBase,
        index: Value,
        value: Value,
    },
    LoadWord {
        dest: Value,
        ty: IrType,
        array: ArrayBase,
        index: Value,
        order: ByteOrder,
    },
    StoreWord {
        array: ArrayBase,
        index: Value,
        value: Value,
        word: IrType,
        order: ByteOrder,
    },
    Struct {
        dest: Value,
        struct_ty: IrType,
        struct_id: u32,
        fields: Vec<Value>,
    },
    Field {
        dest: Value,
        field_ty: IrType,
        struct_id: u32,
        base: Value,
        field: usize,
    },
    SetField {
        base: Value,
        struct_id: u32,
        field: usize,
        value: Value,
    },
    Variant {
        dest: Value,
        enum_ty: IrType,
        enum_id: u32,
        tag: u32,
        payload: Option<Value>,
    },
    Alloc {
        dest: Value,
        size: Value,
        view: usize,
    },
    Free {
        view: usize,
    },
    StreamRead {
        dest: Value,
        stream: Stream,
        buffer: Borrow,
        result: u32,
    },
    StreamWrite {
        dest: Value,
        stream: Stream,
        buffer: Borrow,
        result: u32,
    },
    ViewLength {
        dest: Value,
        view: usize,
    },
    Nop,
}

impl Instruction {
    /// The type of the value produced by this instruction, if any.
    pub fn result_ty(&self) -> IrType {
        match self {
            Instruction::Const { value, .. } => value.ty(),
            Instruction::Local { ty, .. } => *ty,
            Instruction::SetLocal { .. } => IrType::Unit,
            Instruction::Unary { ty, .. } => *ty,
            Instruction::Binary { ty, .. } => *ty,
            Instruction::Cast { target, .. } => *target,
            Instruction::Call { ty, .. } => *ty,
            Instruction::Trap { .. } => IrType::Unit,
            Instruction::Assert { .. } => IrType::Unit,
            Instruction::Contract { .. } => IrType::Unit,
            Instruction::Load { ty, .. } => *ty,
            Instruction::Store { .. } => IrType::Unit,
            Instruction::LoadWord { ty, .. } => *ty,
            Instruction::StoreWord { .. } => IrType::Unit,
            Instruction::Struct { struct_ty, .. } => *struct_ty,
            Instruction::Field { field_ty, .. } => *field_ty,
            Instruction::SetField { .. } => IrType::Unit,
            Instruction::Variant { enum_ty, .. } => *enum_ty,
            Instruction::Alloc { .. } => IrType::Ptr,
            Instruction::Free { .. } => IrType::Unit,
            Instruction::StreamRead { .. } => IrType::Unit,
            Instruction::StreamWrite { .. } => IrType::Unit,
            Instruction::ViewLength { .. } => IrType::U64,
            Instruction::Nop => IrType::Unit,
        }
    }
}

/// Control-flow terminator for a basic block.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Terminator {
    Return {
        value: Option<Value>,
        span: Span,
    },
    Jump {
        target: Block,
    },
    Branch {
        condition: Value,
        then: Block,
        r#else: Block,
    },
    Switch {
        input: Value,
        arms: Vec<(u32, Block)>,
        default: Block,
    },
    Unreachable {
        kind: Trap,
        span: Span,
    },
}

/// A basic block.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BasicBlock {
    pub params: Vec<(Value, IrType)>,
    pub instructions: Vec<Instruction>,
    pub terminator: Option<Terminator>,
}

/// A function in the IR.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IrFunction {
    pub name: String,
    pub parameters: Vec<(Value, IrType)>,
    pub result: IrType,
    pub locals: Vec<IrType>,
    pub arrays: Vec<(u32, IrType)>,
    pub blocks: Vec<BasicBlock>,
    pub entry: Block,
}

/// The whole IR module.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Module {
    pub functions: Vec<IrFunction>,
    pub entry: Func,
    pub struct_layouts: Vec<StructLayout>,
    pub enum_layouts: Vec<EnumLayout>,
}

/// Layout of a struct for the IR.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StructLayout {
    pub id: u32,
    pub size: u32,
    pub align: u32,
    pub packed: bool,
    pub fields: Vec<(IrType, u32)>,
}

/// Layout of an enum for the IR.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnumLayout {
    pub id: u32,
}

/// Builder for constructing IR functions incrementally.
pub struct FunctionBuilder<'m> {
    module: &'m mut Module,
    func_idx: usize,
    current_block: Option<Block>,
    next_value: u32,
    next_block: u32,
    value_types: HashMap<Value, IrType>,
    building: Option<(
        Block,
        Vec<(Value, IrType)>,
        Vec<Instruction>,
        Option<Terminator>,
    )>,
    completed: Vec<BasicBlock>,
}

impl<'m> FunctionBuilder<'m> {
    fn new(module: &'m mut Module, func_idx: usize) -> Self {
        Self {
            module,
            func_idx,
            current_block: None,
            next_value: 0,
            next_block: 0,
            value_types: HashMap::new(),
            building: None,
            completed: Vec::new(),
        }
    }

    fn new_value(&mut self, ty: IrType) -> Value {
        let v = Value(self.next_value);
        self.next_value += 1;
        self.value_types.insert(v, ty);
        v
    }

    pub fn value_type(&self, v: Value) -> IrType {
        self.value_types.get(&v).copied().unwrap_or(IrType::Unit)
    }

    pub fn block(&mut self) -> Block {
        let b = Block(self.next_block);
        self.next_block += 1;
        self.building = Some((b, Vec::new(), Vec::new(), None));
        self.current_block = Some(b);
        b
    }

    pub fn emit(&mut self, inst: Instruction) -> Value {
        let _block = self.current_block.expect("no current block");
        let (_b, _params, insts, _term) = self.building.as_mut().expect("no block being built");

        let dest = match &inst {
            Instruction::Const { dest, .. } => *dest,
            Instruction::Local { dest, .. } => *dest,
            Instruction::Unary { dest, .. } => *dest,
            Instruction::Binary { dest, .. } => *dest,
            Instruction::Cast { dest, .. } => *dest,
            Instruction::Call { dest, .. } => *dest,
            Instruction::Load { dest, .. } => *dest,
            Instruction::LoadWord { dest, .. } => *dest,
            Instruction::Struct { dest, .. } => *dest,
            Instruction::Field { dest, .. } => *dest,
            Instruction::Variant { dest, .. } => *dest,
            Instruction::Alloc { dest, .. } => *dest,
            Instruction::StreamRead { dest, .. } => *dest,
            Instruction::StreamWrite { dest, .. } => *dest,
            Instruction::ViewLength { dest, .. } => *dest,
            Instruction::SetLocal { .. }
            | Instruction::Store { .. }
            | Instruction::StoreWord { .. }
            | Instruction::SetField { .. }
            | Instruction::Free { .. }
            | Instruction::Trap { .. }
            | Instruction::Assert { .. }
            | Instruction::Contract { .. }
            | Instruction::Nop => {
                insts.push(inst);
                return Value(0);
            }
        };

        let ty = inst.result_ty();
        self.value_types.insert(dest, ty);
        insts.push(inst);
        dest
    }

    pub fn terminate(&mut self, term: Terminator) {
        let (_b, params, insts, _term) = self.building.take().expect("no block being built");
        let completed = BasicBlock {
            params,
            instructions: insts,
            terminator: Some(term),
        };
        self.completed.push(completed);
        self.current_block = None;
    }

    pub fn finish(mut self, name: String, parameters: Vec<(Value, IrType)>, result: IrType) {
        let blocks = std::mem::take(&mut self.completed);
        let entry = blocks.first().map(|_| Block(0)).unwrap_or(Block(0));
        let func = IrFunction {
            name,
            parameters,
            result,
            locals: Vec::new(),
            arrays: Vec::new(),
            blocks,
            entry,
        };
        self.module.functions[self.func_idx] = func;
    }
}

pub mod lower;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ir_type_widths() {
        assert_eq!(IrType::I8.width_bits(), 8);
        assert_eq!(IrType::I64.width_bits(), 64);
        assert_eq!(IrType::Enum(0).width_bits(), 128);
        assert_eq!(IrType::Ptr.width_bits(), 64);
    }

    #[test]
    fn const_ty() {
        let c = Constant::Int(Type::I32, 42);
        assert_eq!(c.ty(), IrType::I32);
    }

    #[test]
    fn build_simple_function() {
        let mut module = Module {
            functions: vec![],
            entry: Func(0),
            struct_layouts: Vec::new(),
            enum_layouts: Vec::new(),
        };
        module.functions.push(IrFunction {
            name: "test".to_string(),
            parameters: Vec::new(),
            result: IrType::I32,
            locals: Vec::new(),
            arrays: Vec::new(),
            blocks: Vec::new(),
            entry: Block(0),
        });

        let mut builder = FunctionBuilder::new(&mut module, 0);
        let _entry = builder.block();
        let v = builder.emit(Instruction::Const {
            dest: Value(0),
            value: Constant::Int(Type::I32, 42),
        });
        builder.terminate(Terminator::Return {
            value: Some(v),
            span: Span::default(),
        });
        builder.finish("test".to_string(), Vec::new(), IrType::I32);

        assert_eq!(module.functions.len(), 1);
        assert_eq!(module.functions[0].name, "test");
        assert_eq!(module.functions[0].blocks.len(), 1);
    }
}
