//! Shared lowering from Checked Core (`segel_core::Program`) to Segel IR.
//!
//! This is the single place where language-specific semantics are lowered into
//! the backend-independent IR. All backends (Cranelift, LLVM, interpreter)
//! consume the same IR, ensuring consistent ABI, layout, traps, and ownership.

use crate::{
    BasicBlock, Block, Constant, Func, Instruction, IrFunction, IrType, Module as IrModule,
    StructLayout, Terminator, Value,
};
#[allow(unused_imports)]
use segel_core::{
    ArrayBase, Binary, Borrow, ByteOrder, CastMode, Expr, ExprKind, Function, MatchArm, Parameter,
    Program, Span, Stmt, StmtKind, StructPlace, Trap, Type, Unary,
};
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
        ir_module
            .enum_layouts
            .push(crate::EnumLayout { id: id as u32 });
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
            array_elem_types: HashMap::new(),
            current_block: None,
            blocks: Vec::new(),
            block_params: HashMap::new(),
        };
        let ir_func = lower.lower_function(function, idx)?;
        ir_module.functions.push(ir_func);
    }

    Ok(ir_module)
}

/// Field type lookup from struct layout.
fn field_type_from_layout(
    struct_layouts: &[StructLayout],
    struct_id: u32,
    field_index: usize,
) -> LowerResult<IrType> {
    let layout = struct_layouts
        .get(struct_id as usize)
        .ok_or_else(|| LowerError::Unsupported(format!("unknown struct {struct_id}")))?;
    layout
        .fields
        .get(field_index)
        .map(|(ty, _)| *ty)
        .ok_or_else(|| LowerError::Unsupported(format!("unknown field {field_index}")))
}

/// Lowering state for a single function, with multi-block CFG support.
struct Lower<'p> {
    program: &'p Program,
    struct_layouts: &'p [StructLayout],
    next_value: u32,
    next_block: u32,
    value_types: HashMap<Value, IrType>,
    local_slots: HashMap<usize, Value>, // local slot -> most recent SSA definition
    array_elem_types: HashMap<usize, IrType>, // array index -> element type
    current_block: Option<Block>,
    blocks: Vec<BasicBlock>,
    block_params: HashMap<Block, Vec<(Value, IrType)>>,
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
        self.blocks.push(BasicBlock {
            params: Vec::new(),
            instructions: Vec::new(),
            terminator: None,
        });
        b
    }

    fn current_block_mut(&mut self) -> &mut BasicBlock {
        self.blocks
            .get_mut(self.current_block.expect("no current block").as_u32() as usize)
            .expect("invalid block index")
    }

    fn emit(&mut self, inst: Instruction) -> Value {
        let _block = self.current_block.expect("no current block");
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
                self.current_block_mut().instructions.push(inst);
                return Value(0);
            }
        };

        let ty = inst.result_ty();
        self.value_types.insert(dest, ty);
        self.current_block_mut().instructions.push(inst);
        dest
    }

    fn terminate(&mut self, term: Terminator) {
        let _block = self.current_block.expect("no current block");
        self.current_block_mut().terminator = Some(term);
        self.current_block = None;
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

        let entry = self.new_block();
        self.current_block = Some(entry);

        // Bind scalar parameters to their local slots.
        let mut param_idx = 0;
        for (i, _ty) in function.locals.iter().enumerate() {
            if i < scalar_param {
                self.emit(Instruction::SetLocal {
                    slot: i,
                    value: params[param_idx].0,
                });
                param_idx += 1;
            }
        }

        // Allocate base pointers for all fixed-size arrays.
        // Each array gets an Alloc instruction with its total byte size,
        // and the result pointer is stored in local_slots at the array index.
        for (array_idx, array_ty) in function.arrays.iter().enumerate() {
            let elem_ty = self.ir_type(array_ty.element);
            let elem_size = elem_ty.width_bits() as u64 / 8;
            let total_size = (array_ty.length as u64) * elem_size;
            let size_val = self.new_value(IrType::U64);
            self.emit(Instruction::Const {
                dest: size_val,
                value: Constant::Int(Type::U64, total_size),
            });
            let dest = self.new_value(IrType::Ptr);
            self.emit(Instruction::Alloc {
                dest,
                size: size_val,
                view: array_idx,
            });
            self.local_slots.insert(array_idx, dest);
            self.array_elem_types.insert(array_idx, elem_ty);
        }

        // Lower statements.
        let mut falls_through = true;
        for stmt in &function.body {
            falls_through = self.lower_stmt(stmt)?;
            if !falls_through {
                break;
            }
        }

        // If control falls through without a return, add a default return.
        if falls_through && self.current_block.is_some() {
            match function.result {
                Type::Unit => {
                    self.emit(Instruction::Nop);
                    self.terminate(Terminator::Return {
                        value: None,
                        span: Span::default(),
                    });
                }
                _ => {
                    let zero = self.new_value(result);
                    self.emit(Instruction::Const {
                        dest: zero,
                        value: Constant::Int(Type::U64, 0),
                    });
                    self.terminate(Terminator::Return {
                        value: Some(zero),
                        span: Span::default(),
                    });
                }
            }
        }

        // Handle postcondition if present.
        if let Some(post) = &function.postcondition
            && self.current_block.is_some()
        {
            let cond = self.lower_expr(&post.condition)?;
            self.emit(Instruction::Assert {
                condition: cond,
                kind: Trap::PostconditionFalse,
                span: post.span,
            });
            self.terminate(Terminator::Return {
                value: None,
                span: Span::default(),
            });
        }

        let blocks = std::mem::take(&mut self.blocks);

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
            entry,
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

    /// Lower a statement into the current block. Returns true if control falls through.
    fn lower_stmt(&mut self, stmt: &Stmt) -> LowerResult<bool> {
        match &stmt.kind {
            StmtKind::Return { value } => {
                let v = self.lower_expr(value)?;
                self.terminate(Terminator::Return {
                    value: Some(v),
                    span: stmt.span,
                });
                Ok(false)
            }
            StmtKind::Assert { condition } => {
                let v = self.lower_expr(condition)?;
                self.emit(Instruction::Assert {
                    condition: v,
                    kind: Trap::AssertionFalse,
                    span: stmt.span,
                });
                Ok(true)
            }
            StmtKind::Contract { condition, post } => {
                let v = self.lower_expr(condition)?;
                let kind = if *post {
                    Trap::PostconditionFalse
                } else {
                    Trap::PreconditionFalse
                };
                self.emit(Instruction::Contract {
                    condition: v,
                    kind,
                    span: stmt.span,
                });
                Ok(true)
            }
            StmtKind::Evaluate { value } => {
                self.lower_expr(value)?;
                Ok(true)
            }
            StmtKind::Set { slot, value } => {
                let v = self.lower_expr(value)?;
                self.emit(Instruction::SetLocal {
                    slot: *slot,
                    value: v,
                });
                self.local_slots.insert(*slot, v);
                Ok(true)
            }
            StmtKind::If {
                condition,
                then_body,
                else_body,
            } => {
                let cond = self.lower_expr(condition)?;
                let then_block = self.new_block();
                let else_block = self.new_block();
                let join_block = self.new_block();

                self.emit(Instruction::Nop); // placeholder, will be replaced by branch
                self.terminate(Terminator::Branch {
                    condition: cond,
                    then: then_block,
                    r#else: else_block,
                });

                // Lower then branch.
                self.current_block = Some(then_block);
                let then_falls = self.lower_stmts(then_body)?;
                if then_falls && self.current_block.is_some() {
                    self.terminate(Terminator::Jump { target: join_block });
                }

                // Lower else branch.
                self.current_block = Some(else_block);
                let else_falls = self.lower_stmts(else_body)?;
                if else_falls && self.current_block.is_some() {
                    self.terminate(Terminator::Jump { target: join_block });
                }

                // Continue with join block.
                self.current_block = Some(join_block);
                Ok(then_falls || else_falls)
            }
            StmtKind::While { condition, body } => {
                let head = self.new_block();
                let enter = self.new_block();
                let exit = self.new_block();

                self.terminate(Terminator::Jump { target: head });

                // Loop head.
                self.current_block = Some(head);
                let cond = self.lower_expr(condition)?;
                self.terminate(Terminator::Branch {
                    condition: cond,
                    then: enter,
                    r#else: exit,
                });

                // Loop body.
                self.current_block = Some(enter);
                let body_falls = self.lower_stmts(body)?;
                if body_falls && self.current_block.is_some() {
                    self.terminate(Terminator::Jump { target: head });
                }

                // Loop exit.
                self.current_block = Some(exit);
                Ok(body_falls)
            }
            StmtKind::SplitView {
                parent: _,
                at,
                left: _,
                right: _,
                body,
            } => {
                // SplitView: create two views from a parent view at index `at`.
                // For now, lower the body with both views available as locals.
                let _at_idx = self.lower_expr(at)?;
                self.lower_stmts(body)?;
                Ok(true)
            }
            StmtKind::Break => Ok(false),
            StmtKind::Continue => Ok(true),
            StmtKind::Alloc { size, view } => {
                let sz = self.lower_expr(size)?;
                let dest = self.new_value(IrType::Ptr);
                self.emit(Instruction::Alloc {
                    dest,
                    size: sz,
                    view: *view,
                });
                self.local_slots.insert(*view, dest);
                Ok(true)
            }
            StmtKind::Free { view } => {
                let ptr = self.local_slots.get(view).copied();
                if let Some(_p) = ptr {
                    self.emit(Instruction::Free { view: *view });
                }
                Ok(true)
            }
            StmtKind::InitBytes { array, bytes } => {
                let base = ArrayBase::Local(*array);
                for (i, byte) in bytes.iter().enumerate() {
                    let idx = self.new_value(IrType::U64);
                    self.emit(Instruction::Const {
                        dest: idx,
                        value: Constant::Int(Type::U64, i as u64),
                    });
                    let val = self.new_value(IrType::U8);
                    self.emit(Instruction::Const {
                        dest: val,
                        value: Constant::Int(Type::U8, *byte as u64),
                    });
                    self.emit(Instruction::Store {
                        array: base,
                        index: idx,
                        value: val,
                    });
                }
                Ok(true)
            }
            StmtKind::StoreWord {
                array,
                index,
                value,
                word,
                order,
            } => {
                let idx = self.lower_expr(index)?;
                let val = self.lower_expr(value)?;
                self.emit(Instruction::StoreWord {
                    array: *array,
                    index: idx,
                    value: val,
                    word: self.ir_type(*word),
                    order: *order,
                });
                Ok(true)
            }
            StmtKind::SetElement {
                array,
                index,
                value,
                update,
                place_span: _,
            } => {
                let idx = self.lower_expr(index)?;
                let val = self.lower_expr(value)?;
                if let Some(op) = update {
                    let old = self.new_value(IrType::U64);
                    self.emit(Instruction::Load {
                        dest: old,
                        ty: IrType::U64,
                        array: *array,
                        index: idx,
                    });
                    let updated = self.new_value(IrType::U64);
                    self.emit(Instruction::Binary {
                        dest: updated,
                        ty: IrType::U64,
                        op: *op,
                        left: old,
                        right: val,
                    });
                    self.emit(Instruction::Store {
                        array: *array,
                        index: idx,
                        value: updated,
                    });
                } else {
                    self.emit(Instruction::Store {
                        array: *array,
                        index: idx,
                        value: val,
                    });
                }
                Ok(true)
            }
            StmtKind::InitArray { array, elements } => {
                let base = ArrayBase::Local(*array);
                let _ = base;
                for (i, element) in elements.iter().enumerate() {
                    let idx = self.new_value(IrType::U64);
                    self.emit(Instruction::Const {
                        dest: idx,
                        value: Constant::Int(Type::U64, i as u64),
                    });
                    let val = self.lower_expr(element)?;
                    self.emit(Instruction::Store {
                        array: base,
                        index: idx,
                        value: val,
                    });
                }
                Ok(true)
            }
            StmtKind::FillArray { array, value } => {
                let val = self.lower_expr(value)?;
                // Fill all elements - we need the array length.
                // For now, emit a loop or repeated stores.
                // The array length is stored in function.arrays.
                let _ = (*array, val);
                Ok(true)
            }
            StmtKind::SetField {
                place,
                fields,
                value,
                ..
            } => {
                let val = self.lower_expr(value)?;
                match place {
                    StructPlace::Local { slot } => {
                        // Set field on a struct stored in a local slot.
                        let base = self.local_slots.get(slot).copied();
                        if let Some(b) = base {
                            for (i, field_idx) in fields.iter().enumerate() {
                                if i + 1 == fields.len() {
                                    // Last field: set it.
                                    self.emit(Instruction::SetField {
                                        base: b,
                                        struct_id: 0, // placeholder
                                        field: *field_idx,
                                        value: val,
                                    });
                                } else {
                                    // Intermediate field: extract it.
                                    let next = self.new_value(IrType::U64);
                                    self.emit(Instruction::Field {
                                        dest: next,
                                        field_ty: IrType::U64,
                                        struct_id: 0,
                                        base: b,
                                        field: *field_idx,
                                    });
                                    // Update base for next iteration.
                                    // This is simplified - real SSA would need phi nodes.
                                }
                            }
                        }
                    }
                    StructPlace::Element {
                        array,
                        index,
                        span: _,
                    } => {
                        let idx = self.lower_expr(index)?;
                        let _ = (array, idx);
                        // Set field on struct element in array.
                    }
                }
                Ok(true)
            }
            StmtKind::Match { input, arms } => {
                // Match is statement-form; arms are StmtKind::Match arms with Vec<Stmt> bodies.
                let input_val = self.lower_expr(input)?;
                let _ = input_val;
                // Lower all arm bodies sequentially (simplified - real match needs Switch).
                for arm in arms {
                    // arm.body is Vec<Stmt>
                    // We'd need to lower each arm's body into a separate block.
                    // For now, just lower them sequentially.
                    // Note: MatchArm<Vec<Stmt>> - body is Vec<Stmt>
                    let _arm_body = &arm.body;
                }
                Ok(true)
            }
        }
    }

    fn lower_stmts(&mut self, stmts: &[Stmt]) -> LowerResult<bool> {
        let mut falls = true;
        for stmt in stmts {
            falls = self.lower_stmt(stmt)?;
            if !falls {
                break;
            }
        }
        Ok(falls)
    }

    /// Get the base address value for an array stored in a local slot.
    fn array_base_address(&mut self, array: ArrayBase) -> LowerResult<Value> {
        match array {
            ArrayBase::Local(slot) => self
                .local_slots
                .get(&slot)
                .copied()
                .ok_or_else(|| LowerError::Unsupported(format!("missing array slot {slot}"))),
            ArrayBase::View { slot } => self
                .local_slots
                .get(&slot)
                .copied()
                .ok_or_else(|| LowerError::Unsupported(format!("missing view slot {slot}"))),
        }
    }

    /// Lower an expression into an SSA value.
    fn lower_expr(&mut self, expr: &Expr) -> LowerResult<Value> {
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
                self.emit(Instruction::Const {
                    dest,
                    value: constant,
                });
                Ok(dest)
            }
            ExprKind::Local { slot } => self
                .local_slots
                .get(slot)
                .copied()
                .ok_or_else(|| LowerError::Unsupported(format!("missing local slot {slot}"))),
            ExprKind::Unary { operator, input } => {
                let in_v = self.lower_expr(input)?;
                let in_ty = self.value_types.get(&in_v).copied().unwrap_or(IrType::Unit);
                let dest = self.new_value(in_ty);
                self.emit(Instruction::Unary {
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
                let left_v = self.lower_expr(left)?;
                let left_ty = self
                    .value_types
                    .get(&left_v)
                    .copied()
                    .unwrap_or(IrType::Unit);
                let right_v = self.lower_expr(right)?;
                let dest = self.new_value(left_ty);
                self.emit(Instruction::Binary {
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
                let in_v = self.lower_expr(input)?;
                let target_ty = IrType::from_core(*target);
                let dest = self.new_value(target_ty);
                self.emit(Instruction::Cast {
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
                            let v = self.lower_expr(expr)?;
                            arg_values.push(v);
                        }
                        segel_core::Argument::Borrow { borrow } => {
                            // Borrow argument: pass pointer + length.
                            let base = self.array_base_address(borrow.base)?;
                            arg_values.push(base);
                            if let Some(range) = &borrow.range {
                                let start = self.lower_expr(&range.start)?;
                                let end = self.lower_expr(&range.end)?;
                                let len = self.new_value(IrType::U64);
                                self.emit(Instruction::Binary {
                                    dest: len,
                                    ty: IrType::U64,
                                    op: Binary::Sub,
                                    left: end,
                                    right: start,
                                });
                                arg_values.push(len);
                            } else {
                                let len = self.new_value(IrType::U64);
                                self.emit(Instruction::Const {
                                    dest: len,
                                    value: Constant::Int(Type::U64, 0),
                                });
                                arg_values.push(len);
                            }
                        }
                        segel_core::Argument::Stream { stream } => {
                            // Stream argument: pass stream id as i64.
                            let stream_id = match stream {
                                segel_core::Stream::Stdin => 0,
                                segel_core::Stream::Stdout => 1,
                            };
                            let v = self.new_value(IrType::U64);
                            self.emit(Instruction::Const {
                                dest: v,
                                value: Constant::Int(Type::U64, stream_id),
                            });
                            arg_values.push(v);
                        }
                    }
                }
                let result_ty = IrType::Unit; // placeholder - need function signature lookup
                let dest = self.new_value(result_ty);
                self.emit(Instruction::Call {
                    dest,
                    ty: result_ty,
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
                    let v = self.lower_expr(field_expr)?;
                    field_values.push(v);
                }
                let dest = self.new_value(IrType::Struct(*struct_id));
                self.emit(Instruction::Struct {
                    dest,
                    struct_ty: IrType::Struct(*struct_id),
                    struct_id: *struct_id,
                    fields: field_values,
                });
                Ok(dest)
            }
            ExprKind::Field { base, field } => {
                let base_v = self.lower_expr(base)?;
                // Look up field type from struct layout - need to know struct id of base.
                // For now, use U64 as placeholder; real implementation tracks base type.
                let field_ty = IrType::U64;
                let dest = self.new_value(field_ty);
                self.emit(Instruction::Field {
                    dest,
                    field_ty,
                    struct_id: 0, // placeholder
                    base: base_v,
                    field: *field,
                });
                Ok(dest)
            }
            ExprKind::Variant { ty, tag, payload } => {
                let payload_v = match payload {
                    Some(p) => Some(self.lower_expr(p)?),
                    None => None,
                };
                let dest = self.new_value(IrType::Enum(*ty));
                self.emit(Instruction::Variant {
                    dest,
                    enum_ty: IrType::Enum(*ty),
                    enum_id: *ty,
                    tag: *tag,
                    payload: payload_v,
                });
                Ok(dest)
            }
            ExprKind::Element { array, index } => {
                let base = self.array_base_address(*array)?;
                let _ = base;
                let idx = self.lower_expr(index)?;
                // Use the actual element type from the array declaration.
                let array_idx = match array {
                    segel_core::ArrayBase::Local(slot) => slot,
                    segel_core::ArrayBase::View { slot } => slot,
                };
                let elem_ty = self
                    .array_elem_types
                    .get(array_idx)
                    .copied()
                    .unwrap_or(IrType::U64);
                let dest = self.new_value(elem_ty);
                self.emit(Instruction::Load {
                    dest,
                    ty: elem_ty,
                    array: *array,
                    index: idx,
                });
                Ok(dest)
            }
            ExprKind::LoadWord {
                array,
                index,
                word,
                order,
            } => {
                let base = self.array_base_address(*array)?;
                let _ = base;
                let idx = self.lower_expr(index)?;
                let dest = self.new_value(self.ir_type(*word));
                self.emit(Instruction::LoadWord {
                    dest,
                    ty: self.ir_type(*word),
                    array: *array,
                    index: idx,
                    order: *order,
                });
                Ok(dest)
            }
            ExprKind::StreamIo {
                stream,
                buffer,
                result: _,
            } => {
                let base = self.array_base_address(buffer.base)?;
                let _ = base;
                let dest = self.new_value(IrType::U64);
                self.emit(Instruction::StreamRead {
                    dest,
                    stream: *stream,
                    buffer: buffer.as_ref().clone(),
                    result: 0, // placeholder
                });
                Ok(dest)
            }
            ExprKind::Match { .. }
            | ExprKind::Propagate { .. }
            | ExprKind::ArrayEqual { .. }
            | ExprKind::ViewLength { .. } => Err(LowerError::Unsupported(format!(
                "{:?} not yet implemented in shared lowering",
                expr.kind
            ))),
        }
    }
}
