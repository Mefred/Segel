//! Shared lowering from Checked Core (`segel_core::Program`) to Segel IR.
//!
//! This is the single place where language-specific semantics are lowered into
//! the backend-independent IR. All backends (Cranelift, LLVM, interpreter)
//! consume the same IR, ensuring consistent ABI, layout, traps, and ownership.

use crate::{
    BasicBlock, Block, Constant, Func, Instruction, IrFunction, IrType, Module as IrModule,
    StructLayout, Terminator, Value,
};
use segel_core::{Expr, ExprKind, Function, Parameter, Program, Span, Stmt, StmtKind, Trap, Type};
use segel_frontend::Module as CheckedModule;
use std::collections::HashMap;

/// Error type for lowering.
#[derive(Debug)]
pub enum LowerError {
    NoEntryPoint,
    Unsupported(String),
}

impl std::fmt::Display for LowerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LowerError::NoEntryPoint => write!(f, "no entry point found"),
            LowerError::Unsupported(s) => write!(f, "unsupported construct: {s}"),
        }
    }
}

impl std::error::Error for LowerError {}

pub type LowerResult<T> = std::result::Result<T, LowerError>;

/// Layout of an enum for the IR.
use crate::EnumLayout;

/// Compute struct layout information.
fn compute_struct_layout(program: &Program, struct_id: u32) -> StructLayout {
    let structure = &program.structs[struct_id as usize];
    let mut fields = Vec::new();
    let mut packed_end = 0u32;
    let mut packed = true;
    let mut total_size = 0u32;

    for field in &structure.fields {
        let field_ty = IrType::from_core(field.ty);
        if field.offset != packed_end {
            packed = false;
        }
        if packed {
            packed_end += field.ty.width().unwrap_or(8) / 8;
        }
        fields.push((field_ty, field.offset * 8));
        total_size = total_size.max(field.offset + field.ty.width().unwrap_or(8) / 8);
    }

    let packed = packed && structure.size <= 8;

    StructLayout {
        id: struct_id,
        size: structure.size,
        align: structure.align,
        packed,
        fields,
    }
}

/// Lower a checked module into Segel IR.
pub fn lower_module(checked: &CheckedModule) -> LowerResult<IrModule> {
    let program = checked.program();
    let entry = checked.entry().ok_or(LowerError::NoEntryPoint)?;

    let mut ir_module = IrModule {
        functions: Vec::with_capacity(program.functions.len()),
        entry: Func(entry as u32),
        struct_layouts: Vec::with_capacity(program.structs.len()),
        enum_layouts: Vec::with_capacity(program.enums.len()),
    };

    // Compute struct layouts.
    for (id, _structure) in program.structs.iter().enumerate() {
        let layout = compute_struct_layout(program, id as u32);
        ir_module.struct_layouts.push(layout);
    }

    // Compute enum layouts.
    for (id, _enum) in program.enums.iter().enumerate() {
        ir_module.enum_layouts.push(EnumLayout { id: id as u32 });
    }

    // Lower each function.
    for (idx, function) in program.functions.iter().enumerate() {
        let mut lower = Lower {
            program,
            struct_layouts: &ir_module.struct_layouts,
            next_value: 0,
            next_block: 0,
            value_types: HashMap::new(),
            local_slots: HashMap::new(),
        };
        let ir_func = lower.lower_function(function, idx)?;
        ir_module.functions.push(ir_func);
    }

    Ok(ir_module)
}

/// Lowering state for a single function.
struct Lower<'p> {
    program: &'p Program,
    struct_layouts: &'p [StructLayout],
    next_value: u32,
    next_block: u32,
    value_types: HashMap<Value, IrType>,
    local_slots: HashMap<usize, Value>, // local slot -> SSA value (most recent definition)
}

impl<'p> Lower<'p> {
    fn new_value(&mut self, ty: IrType) -> Value {
        let v = Value(self.next_value);
        self.next_value += 1;
        self.value_types.insert(v, ty);
        v
    }

    fn new_block(&mut self) -> Block {
        let b = Block(self.next_block);
        self.next_block += 1;
        b
    }

    fn ir_type(&self, ty: Type) -> IrType {
        IrType::from_core(ty)
    }

    fn lower_function(&mut self, function: &Function, _index: usize) -> LowerResult<IrFunction> {
        let mut params = Vec::new();
        let mut scalar_param = 0;

        // Hidden return pointer for non-packed struct returns.
        let result = self.ir_type(function.result);
        let needs_ret_ptr =
            matches!(function.result, Type::Struct(_)) && !self.is_packed_struct(function.result);

        if needs_ret_ptr {
            params.push((self.new_value(IrType::Ptr), IrType::Ptr));
        }

        for parameter in &function.parameters {
            match parameter {
                Parameter::Scalar(ty) => {
                    let ir_ty = self.ir_type(*ty);
                    let v = self.new_value(ir_ty);
                    params.push((v, ir_ty));
                    self.local_slots.insert(scalar_param, v);
                    scalar_param += 1;
                }
                Parameter::View(_view_ty) => {
                    let ptr = self.new_value(IrType::Ptr);
                    let len = self.new_value(IrType::U64);
                    params.push((ptr, IrType::Ptr));
                    params.push((len, IrType::U64));
                }
                Parameter::Stream(_) => {}
            }
        }

        let mut insts = Vec::new();

        // Bind scalar parameters to their local slots.
        let mut param_idx = 0;
        for (i, _ty) in function.locals.iter().enumerate() {
            if i < scalar_param {
                insts.push(Instruction::SetLocal {
                    slot: i,
                    value: params[param_idx].0,
                });
                param_idx += 1;
            }
        }

        // Lower statements.
        let mut falls_through = true;
        for stmt in &function.body {
            falls_through = self.lower_stmt(stmt, &mut insts)?;
            if !falls_through {
                break;
            }
        }

        // If control falls through without a return, add a default return.
        if falls_through {
            match function.result {
                Type::Unit => {
                    insts.push(Instruction::Nop);
                }
                _ => {
                    let zero = self.new_value(result);
                    insts.push(Instruction::Const {
                        dest: zero,
                        value: Constant::Int(Type::U64, 0),
                    });
                }
            }
        }

        let terminator = if falls_through {
            Terminator::Return {
                value: None,
                span: Span::default(),
            }
        } else {
            Terminator::Unreachable {
                kind: Trap::AssertionFalse,
                span: Span::default(),
            }
        };

        let blocks = vec![BasicBlock {
            params: Vec::new(),
            instructions: insts,
            terminator: Some(terminator),
        }];

        Ok(IrFunction {
            name: function.name.clone(),
            parameters: params,
            result,
            locals: function.locals.iter().map(|t| self.ir_type(*t)).collect(),
            arrays: function
                .arrays
                .iter()
                .map(|a| (a.length, self.ir_type(a.element)))
                .collect(),
            blocks,
            entry: Block(0),
        })
    }

    fn is_packed_struct(&self, ty: Type) -> bool {
        match ty {
            Type::Struct(id) => self
                .struct_layouts
                .get(id as usize)
                .map(|l| l.packed)
                .unwrap_or(false),
            _ => false,
        }
    }

    fn lower_stmt(&mut self, stmt: &Stmt, insts: &mut Vec<Instruction>) -> LowerResult<bool> {
        match &stmt.kind {
            StmtKind::Return { value } => {
                let _v = self.lower_expr(value, insts)?;
                // For now, just mark as not falling through
                Ok(false)
            }
            StmtKind::Assert { condition } => {
                let v = self.lower_expr(condition, insts)?;
                insts.push(Instruction::Assert {
                    condition: v,
                    kind: Trap::AssertionFalse,
                    span: stmt.span,
                });
                Ok(true)
            }
            StmtKind::Contract { condition, post } => {
                let v = self.lower_expr(condition, insts)?;
                let kind = if *post {
                    Trap::PostconditionFalse
                } else {
                    Trap::PreconditionFalse
                };
                insts.push(Instruction::Contract {
                    condition: v,
                    kind,
                    span: stmt.span,
                });
                Ok(true)
            }
            StmtKind::Evaluate { value } => {
                self.lower_expr(value, insts)?;
                Ok(true)
            }
            StmtKind::Set { slot, value } => {
                let v = self.lower_expr(value, insts)?;
                insts.push(Instruction::SetLocal {
                    slot: *slot,
                    value: v,
                });
                Ok(true)
            }
            StmtKind::If {
                condition,
                then_body,
                else_body,
            } => {
                let _cond = self.lower_expr(condition, insts)?;
                // Inline both branches (no CFG splitting yet)
                self.lower_stmts(then_body, insts)?;
                self.lower_stmts(else_body, insts)?;
                Ok(true)
            }
            StmtKind::While { condition, body } => {
                let _cond = self.lower_expr(condition, insts)?;
                self.lower_stmts(body, insts)?;
                Ok(true)
            }
            StmtKind::SplitView { .. }
            | StmtKind::Alloc { .. }
            | StmtKind::Free { .. }
            | StmtKind::InitBytes { .. }
            | StmtKind::StoreWord { .. }
            | StmtKind::Break
            | StmtKind::Continue
            | StmtKind::SetElement { .. }
            | StmtKind::InitArray { .. }
            | StmtKind::FillArray { .. }
            | StmtKind::SetField { .. }
            | StmtKind::Match { .. } => Err(LowerError::Unsupported(format!(
                "{:?} not yet implemented in shared lowering",
                stmt.kind
            ))),
        }
    }

    fn lower_stmts(&mut self, stmts: &[Stmt], insts: &mut Vec<Instruction>) -> LowerResult<bool> {
        let mut falls = true;
        for stmt in stmts {
            falls = self.lower_stmt(stmt, insts)?;
            if !falls {
                break;
            }
        }
        Ok(falls)
    }

    fn lower_expr(&mut self, expr: &Expr, insts: &mut Vec<Instruction>) -> LowerResult<Value> {
        match &expr.kind {
            ExprKind::Const { value } => {
                let dest = self.new_value(IrType::from_core(value.ty()));
                let constant = match value {
                    segel_core::Value::Unit => Constant::Unit,
                    segel_core::Value::Bool(b) => Constant::Bool(*b),
                    segel_core::Value::Int(ty, bits) => Constant::Int(*ty, *bits),
                    segel_core::Value::Enum { .. } => {
                        return Err(LowerError::Unsupported(
                            "enum constant not yet implemented".to_string(),
                        ));
                    }
                    segel_core::Value::Struct { .. } => {
                        return Err(LowerError::Unsupported(
                            "struct constant not yet implemented".to_string(),
                        ));
                    }
                };
                insts.push(Instruction::Const {
                    dest,
                    value: constant,
                });
                Ok(dest)
            }
            ExprKind::Local { slot } => {
                let v = *self
                    .local_slots
                    .get(slot)
                    .ok_or_else(|| LowerError::Unsupported(format!("missing local slot {slot}")))?;
                Ok(v)
            }
            ExprKind::Unary { operator, input } => {
                let in_v = self.lower_expr(input, insts)?;
                let in_ty = self.value_types.get(&in_v).copied().unwrap_or(IrType::Unit);
                let dest = self.new_value(in_ty);
                insts.push(Instruction::Unary {
                    dest,
                    ty: in_ty,
                    op: *operator,
                    input: in_v,
                });
                Ok(dest)
            }
            ExprKind::Binary {
                operator,
                left,
                right,
            } => {
                let left_v = self.lower_expr(left, insts)?;
                let left_ty = self
                    .value_types
                    .get(&left_v)
                    .copied()
                    .unwrap_or(IrType::Unit);
                let right_v = self.lower_expr(right, insts)?;
                let dest = self.new_value(left_ty);
                insts.push(Instruction::Binary {
                    dest,
                    ty: left_ty,
                    op: *operator,
                    left: left_v,
                    right: right_v,
                });
                Ok(dest)
            }
            ExprKind::Cast {
                target,
                input,
                mode,
            } => {
                let in_v = self.lower_expr(input, insts)?;
                let target_ty = IrType::from_core(*target);
                let dest = self.new_value(target_ty);
                insts.push(Instruction::Cast {
                    dest,
                    target: target_ty,
                    input: in_v,
                    mode: *mode,
                });
                Ok(dest)
            }
            ExprKind::Call {
                function,
                arguments,
            } => {
                let mut arg_values = Vec::new();
                for arg in arguments {
                    match arg {
                        segel_core::Argument::Scalar(expr) => {
                            let v = self.lower_expr(expr, insts)?;
                            arg_values.push(v);
                        }
                        segel_core::Argument::Borrow { .. } => {
                            return Err(LowerError::Unsupported(
                                "borrow arguments not yet implemented".to_string(),
                            ));
                        }
                        segel_core::Argument::Stream { .. } => {
                            return Err(LowerError::Unsupported(
                                "stream arguments not yet implemented".to_string(),
                            ));
                        }
                    }
                }
                let dest = self.new_value(IrType::Unit);
                insts.push(Instruction::Call {
                    dest,
                    ty: IrType::Unit,
                    func: Func(*function as u32),
                    arguments: arg_values,
                });
                Ok(dest)
            }
            ExprKind::Struct {
                ty: struct_id,
                fields,
            } => {
                let mut field_values = Vec::new();
                for (_, field_expr) in fields {
                    let v = self.lower_expr(field_expr, insts)?;
                    field_values.push(v);
                }
                let dest = self.new_value(IrType::Struct(*struct_id));
                insts.push(Instruction::Struct {
                    dest,
                    struct_ty: IrType::Struct(*struct_id),
                    struct_id: *struct_id,
                    fields: field_values,
                });
                Ok(dest)
            }
            ExprKind::Field { base, field } => {
                let base_v = self.lower_expr(base, insts)?;
                let field_ty = IrType::U64; // placeholder
                let dest = self.new_value(field_ty);
                insts.push(Instruction::Field {
                    dest,
                    field_ty,
                    struct_id: 0,
                    base: base_v,
                    field: *field,
                });
                Ok(dest)
            }
            ExprKind::Variant { ty, tag, payload } => {
                let payload_v = match payload {
                    Some(p) => Some(self.lower_expr(p, insts)?),
                    None => None,
                };
                let dest = self.new_value(IrType::Enum(*ty));
                insts.push(Instruction::Variant {
                    dest,
                    enum_ty: IrType::Enum(*ty),
                    enum_id: *ty,
                    tag: *tag,
                    payload: payload_v,
                });
                Ok(dest)
            }
            ExprKind::Match { .. }
            | ExprKind::Propagate { .. }
            | ExprKind::ArrayEqual { .. }
            | ExprKind::ViewLength { .. }
            | ExprKind::Element { .. }
            | ExprKind::LoadWord { .. }
            | ExprKind::StreamIo { .. } => Err(LowerError::Unsupported(format!(
                "{:?} not yet implemented in shared lowering",
                expr.kind
            ))),
        }
    }
}
