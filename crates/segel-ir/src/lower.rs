//! Lower checked semantics into explicit effects, guards and control flow.

use std::{error::Error, fmt};

use segel_core::{
    Argument, ArrayBase, Binary, Borrow, ByteOrder, CastMode, Expr, ExprKind, Function, MatchArm,
    Parameter, Program, Span, Stmt, StmtKind, StructPlace, StructType, Trap, Type, Unary,
    Value as CoreValue, ViewType,
};

use crate::{
    Array, BasicBlock, Block, Func, Instruction as Inst, IrFunction, MemoryBase, Module,
    OverflowOp, StructBase, Terminator as Term, Value, ValueType, comparison, field_path,
    is_scalar,
};

#[derive(Debug)]
pub struct LowerError {
    function: String,
    feature: &'static str,
}

impl fmt::Display for LowerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "shared IR cannot lower {} in `{}`",
            self.feature, self.function
        )
    }
}

impl Error for LowerError {}

type Result<T> = std::result::Result<T, LowerError>;

pub fn lower_module(checked: &segel_frontend::Module) -> Result<Module> {
    let program = checked.program();
    Ok(Module {
        entry: checked.entry().map(|index| Func(index as u32)),
        streams: checked.streams().to_vec(),
        capabilities: checked.capabilities().clone(),
        heap_limit: program.heap_limit,
        heap_budget: program.heap_budget,
        structs: program.structs.iter().cloned().map(Some).collect(),
        enums: program.enums.iter().cloned().map(Some).collect(),
        wide_enums: checked.wide_enums().clone(),
        functions: program
            .functions
            .iter()
            .map(|function| Lower::function(program, function))
            .collect::<Result<_>>()?,
    })
}

pub fn lower_function(
    checked: &segel_frontend::Module,
    index: usize,
) -> Option<Result<IrFunction>> {
    let program = checked.program();
    program
        .functions
        .get(index)
        .map(|function| Lower::function(program, function))
}

struct PendingBlock {
    instructions: Vec<Inst>,
    terminator: Option<Term>,
}

#[derive(Clone, Copy)]
enum Cleanup {
    Allocation(Value),
    Box(usize),
    BoxLoan(Value),
    Temporary(Value),
}

struct Lower<'a> {
    program: &'a Program,
    function: &'a Function,
    locals: Vec<Type>,
    views: Vec<Option<Value>>,
    owners: Vec<Cleanup>,
    streams: [Option<Value>; 2],
    values: Vec<ValueType>,
    blocks: Vec<PendingBlock>,
    current: Option<Block>,
    loop_targets: Option<(Block, Block, usize, bool)>,
    return_target: Option<Block>,
}

impl<'a> Lower<'a> {
    fn unsupported(&self, feature: &'static str) -> LowerError {
        LowerError {
            function: self.function.name.clone(),
            feature,
        }
    }

    fn function(program: &'a Program, function: &'a Function) -> Result<IrFunction> {
        let mut lower = Self {
            program,
            function,
            locals: function.locals.clone(),
            views: Vec::new(),
            owners: Vec::new(),
            streams: [None; 2],
            values: Vec::new(),
            blocks: Vec::new(),
            current: None,
            loop_targets: None,
            return_target: None,
        };
        if !lower.is_register(function.result)
            || !function
                .locals
                .iter()
                .copied()
                .all(|ty| lower.is_register(ty))
        {
            return Err(lower.unsupported("aggregate values"));
        }
        let arrays: Vec<_> = function
            .arrays
            .iter()
            .map(|a| Array {
                length: a.length,
                element: a.element,
            })
            .collect();
        if arrays.iter().any(|array| !lower.is_element(array.element)) {
            return Err(lower.unsupported("unpacked aggregate arrays"));
        }
        lower.current = Some(lower.block());
        for (slot, &ty) in function.locals.iter().enumerate() {
            if program.needs_drop(ty) {
                lower.emit(Inst::InitBoxSlot { slot });
            }
        }
        let mut scalar_slot = 0;
        for &parameter in &function.parameters {
            match parameter {
                Parameter::Scalar(ty) if lower.is_register(ty) => {
                    let value = lower.scalar(ty);
                    lower.emit(Inst::WriteLocal {
                        slot: scalar_slot,
                        value,
                    });
                    if program.needs_drop(ty) {
                        lower.owners.push(Cleanup::Box(scalar_slot));
                    }
                    scalar_slot += 1;
                }
                Parameter::View(ty) if lower.is_element(ty.element) => {
                    let view = lower.value(ValueType::View(ty.storage()));
                    lower.views.push(Some(view));
                }
                Parameter::Stream(stream) => {
                    let value = lower.value(ValueType::Capability(stream));
                    lower.streams[stream as usize] = Some(value);
                }
                _ => return Err(lower.unsupported("aggregate or stream parameters")),
            }
        }
        if function.postcondition.is_some() {
            lower.return_target = Some(lower.block());
        }
        lower.statements(&function.body)?;
        if lower.current.is_some() {
            if function.result != Type::Unit {
                return Err(lower.unsupported("missing return value"));
            }
            let unit = lower.constant(Type::Unit, 0);
            lower.return_value(unit);
        }
        if let Some(post) = &function.postcondition {
            lower.current = lower.return_target.take();
            let condition = lower.expr(&post.condition)?;
            lower.guard(condition, Trap::PostconditionFalse, post.span);
            let value = lower.read_local(post.slot);
            lower.end(Term::Return { value });
        }
        let blocks = lower.finish_blocks();
        Ok(IrFunction {
            name: function.name.clone(),
            span_offset: function.span_offset,
            parameters: function.parameters.clone(),
            result: function.result,
            locals: lower.locals,
            arrays,
            values: lower.values,
            blocks,
        })
    }

    fn is_register(&self, ty: Type) -> bool {
        match ty {
            Type::Boxed(_) => true,
            Type::Enum(_) | Type::Struct(_) => true,
            _ => is_scalar(ty),
        }
    }

    fn is_element(&self, ty: Type) -> bool {
        ty != Type::Unit && self.is_register(ty) && !self.is_affine(ty)
    }

    fn struct_type(&self, ty: Type) -> Option<&StructType> {
        if let Type::Struct(id) = ty {
            self.program.structs.get(id as usize)
        } else {
            None
        }
    }

    fn packed(&self, ty: Type) -> bool {
        self.struct_type(ty)
            .is_some_and(|layout| layout.packed_size().is_some())
    }

    fn is_affine(&self, ty: Type) -> bool {
        match ty {
            Type::Boxed(_) => true,
            Type::Enum(id) => !self.program.enums[id as usize].copyable,
            Type::Struct(id) => !self.program.structs[id as usize].copyable,
            _ => false,
        }
    }

    fn block(&mut self) -> Block {
        let id = Block(self.blocks.len() as u32);
        self.blocks.push(PendingBlock {
            instructions: Vec::new(),
            terminator: None,
        });
        id
    }

    fn value(&mut self, ty: ValueType) -> Value {
        let id = Value(self.values.len() as u32);
        self.values.push(ty);
        id
    }

    fn scalar(&mut self, ty: Type) -> Value {
        self.value(ValueType::Scalar(ty))
    }

    fn ty(&self, value: Value) -> Type {
        let ValueType::Scalar(ty) = self.values[value.0 as usize] else {
            unreachable!()
        };
        ty
    }

    fn current_block(&mut self) -> &mut PendingBlock {
        &mut self.blocks[self.current.expect("active block").0 as usize]
    }

    fn emit(&mut self, instruction: Inst) {
        self.current_block().instructions.push(instruction);
    }

    fn end(&mut self, terminator: Term) {
        self.current_block().terminator = Some(terminator);
        self.current = None;
    }

    fn jump(&mut self, target: Block) {
        self.end(Term::Jump { target });
    }

    fn constant(&mut self, ty: Type, bits: u64) -> Value {
        let dest = self.scalar(ty);
        self.emit(Inst::Constant { dest, ty, bits });
        dest
    }

    fn read_local(&mut self, slot: usize) -> Value {
        let ty = self.locals[slot];
        let dest = self.scalar(ty);
        let inst = if self.is_affine(ty) {
            Inst::MoveLocal { dest, slot }
        } else {
            Inst::ReadLocal { dest, slot }
        };
        self.emit(inst);
        dest
    }

    fn return_value(&mut self, value: Value) {
        self.release_since(0);
        if let Some(target) = self.return_target {
            let slot = self.function.postcondition.as_ref().unwrap().slot;
            self.emit(Inst::WriteLocal { slot, value });
            self.jump(target);
        } else {
            self.end(Term::Return { value });
        }
    }

    fn release_since(&mut self, depth: usize) {
        for index in (depth..self.owners.len()).rev() {
            self.emit(match self.owners[index] {
                Cleanup::Allocation(owner) => Inst::Release { owner },
                Cleanup::Box(slot) => Inst::DropBoxSlot { slot },
                Cleanup::Temporary(value) => Inst::DropBox { value },
                Cleanup::BoxLoan(view) => Inst::EndBoxBorrow { view },
            });
        }
    }

    fn allocation_branch(&mut self, success: Option<Value>) -> Option<(Block, Block)> {
        success.map(|condition| {
            let yes = self.block();
            let no = self.block();
            let join = self.block();
            self.end(Term::Branch { condition, yes, no });
            self.current = Some(yes);
            (no, join)
        })
    }

    fn allocation_join(
        &mut self,
        blocks: Option<(Block, Block)>,
        failure_body: Option<&[Stmt]>,
    ) -> Result<()> {
        if let Some((failure, join)) = blocks {
            let success_falls = self.current.is_some();
            if success_falls {
                self.jump(join);
            }
            self.current = Some(failure);
            self.statements(failure_body.expect("recoverable allocation"))?;
            let failure_falls = self.current.is_some();
            if failure_falls {
                self.jump(join);
            }
            self.current = (success_falls || failure_falls).then_some(join);
        }
        Ok(())
    }

    fn guard(&mut self, condition: Value, kind: Trap, span: Span) {
        self.emit(Inst::Guard {
            condition,
            kind,
            span,
        });
    }

    fn select(&mut self, condition: Value, yes: Value, no: Value) -> Value {
        let dest = self.scalar(self.ty(yes));
        self.emit(Inst::Select {
            dest,
            condition,
            yes,
            no,
        });
        dest
    }

    fn raw_binary(&mut self, operator: Binary, left: Value, right: Value) -> Value {
        let dest = self.scalar(if comparison(operator) {
            Type::Bool
        } else {
            self.ty(left)
        });
        self.emit(Inst::Binary {
            dest,
            operator,
            left,
            right,
        });
        dest
    }

    fn unary(&mut self, operator: Unary, input: Value) -> Value {
        let dest = self.scalar(self.ty(input));
        self.emit(Inst::Unary {
            dest,
            operator,
            input,
        });
        dest
    }

    fn convert(&mut self, target: Type, input: Value) -> Value {
        if target == self.ty(input) {
            return input;
        }
        let dest = self.scalar(target);
        self.emit(Inst::Convert {
            dest,
            target,
            input,
        });
        dest
    }

    fn needs_float_equality(&self, ty: Type) -> bool {
        segel_core::float_equality_cost(ty, &self.program.structs, &self.program.enums) != 0
    }

    // Branch to mismatch on the first unequal leaf. A payload is only
    // projected after both tags have matched the corresponding variant.
    fn compare_fields(&mut self, left: Value, right: Value, mismatch: Block, span: Span) {
        match self.ty(left) {
            Type::Struct(id) => {
                for i in 0..self.program.structs[id as usize].fields.len() {
                    let a = self.extract_field(left, i);
                    let b = self.extract_field(right, i);
                    self.compare_fields(a, b, mismatch, span);
                }
            }
            Type::Enum(id) => {
                let tag = self.enum_tag(left);
                let other = self.enum_tag(right);
                self.compare_fields(tag, other, mismatch, span);
                let join = self.block();
                for (i, variant) in self.program.enums[id as usize].variants.iter().enumerate() {
                    if variant.payload.is_none() {
                        continue;
                    }
                    let index = i as u32;
                    let condition = self.is_variant(tag, index);
                    let yes = self.block();
                    let no = self.block();
                    self.end(Term::Branch { condition, yes, no });
                    self.current = Some(yes);
                    let a = self.variant_payload(left, index, span);
                    let b = self.variant_payload(right, index, span);
                    self.compare_fields(a, b, mismatch, span);
                    self.jump(join);
                    self.current = Some(no);
                }
                self.jump(join);
                self.current = Some(join);
            }
            Type::Unit => {}
            _ => {
                let condition = self.raw_binary(Binary::Eq, left, right);
                let yes = self.block();
                self.end(Term::Branch {
                    condition,
                    yes,
                    no: mismatch,
                });
                self.current = Some(yes);
            }
        }
    }

    fn finish_equality(&mut self, mismatch: Block, equal: bool) -> Value {
        let slot = self.locals.len();
        self.locals.push(Type::Bool);
        let join = self.block();
        let value = self.constant(Type::Bool, u64::from(equal));
        self.emit(Inst::WriteLocal { slot, value });
        self.jump(join);
        self.current = Some(mismatch);
        let value = self.constant(Type::Bool, u64::from(!equal));
        self.emit(Inst::WriteLocal { slot, value });
        self.jump(join);
        self.current = Some(join);
        self.read_local(slot)
    }

    fn float_array_equal(&mut self, left: usize, right: usize, span: Span) -> Value {
        let array = self.function.arrays[left];
        let slot = self.locals.len();
        self.locals.push(Type::Usize);
        let value = self.constant(Type::Usize, 0);
        self.emit(Inst::WriteLocal { slot, value });
        let check = self.block();
        let yes = self.block();
        let done = self.block();
        let mismatch = self.block();
        self.jump(check);
        self.current = Some(check);
        let i = self.read_local(slot);
        let length = self.constant(Type::Usize, u64::from(array.length));
        let condition = self.raw_binary(Binary::Lt, i, length);
        self.end(Term::Branch {
            condition,
            yes,
            no: done,
        });
        self.current = Some(yes);
        let [a, b] = [left, right].map(|slot| {
            let address = self.address(MemoryBase::Array(slot), i, array.element, span);
            self.load(address, array.element, ByteOrder::Little)
        });
        self.compare_fields(a, b, mismatch, span);
        let one = self.constant(Type::Usize, 1);
        let value = self.raw_binary(Binary::WrappingAdd, i, one);
        self.emit(Inst::WriteLocal { slot, value });
        self.jump(check);
        self.current = Some(done);
        self.finish_equality(mismatch, true)
    }

    fn binary(&mut self, operator: Binary, left: Value, mut right: Value, span: Span) -> Value {
        use Binary::*;
        let ty = self.ty(left);
        if matches!(operator, Eq | Ne)
            && matches!(ty, Type::Enum(_))
            && self.needs_float_equality(ty)
        {
            let mismatch = self.block();
            self.compare_fields(left, right, mismatch, span);
            return self.finish_equality(mismatch, operator == Eq);
        }
        if ty.is_float() {
            return self.raw_binary(operator, left, right);
        }
        match operator {
            Min | Max => {
                let order = if operator == Min { Lt } else { Gt };
                let choose_left = self.raw_binary(order, left, right);
                return self.select(choose_left, left, right);
            }
            Add | Sub | Mul | SaturatingAdd | SaturatingSub => {
                let dest = self.scalar(ty);
                let overflow = self.scalar(Type::Bool);
                let overflow_op = match operator {
                    Add | SaturatingAdd => OverflowOp::Add,
                    Sub | SaturatingSub => OverflowOp::Sub,
                    _ => OverflowOp::Mul,
                };
                self.emit(Inst::Overflow {
                    dest,
                    overflow,
                    operator: overflow_op,
                    left,
                    right,
                });
                if matches!(operator, SaturatingAdd | SaturatingSub) {
                    let (min, max) = integer_range(ty);
                    let mask = u64::MAX >> (64 - ty.width().unwrap());
                    let limit = if ty.signed() {
                        let min = self.constant(ty, min as u64 & mask);
                        let max = self.constant(ty, max as u64);
                        let zero = self.constant(ty, 0);
                        let negative = self.raw_binary(Lt, left, zero);
                        self.select(negative, min, max)
                    } else {
                        let limit = if operator == SaturatingAdd { max } else { min };
                        self.constant(ty, limit as u64)
                    };
                    return self.select(overflow, limit, dest);
                }
                let fits = self.unary(Unary::Not, overflow);
                self.guard(fits, Trap::ArithmeticOverflow, span);
                return dest;
            }
            Div | Rem | Shl | Shr => {
                let dest = self.scalar(ty);
                self.emit(Inst::CheckedBinary {
                    dest,
                    operator,
                    left,
                    right,
                    span,
                });
                return dest;
            }
            RotateLeft | RotateRight => right = self.convert(ty, right),
            _ => {}
        }
        self.raw_binary(operator, left, right)
    }

    fn cast(&mut self, input: Value, target: Type, mode: CastMode, span: Span) -> Value {
        let source = self.ty(input);
        if source.is_float() || target.is_float() {
            if source == target {
                return input;
            }
            let dest = self.scalar(target);
            self.emit(Inst::FloatCast {
                dest,
                target,
                input,
                bitcast: mode == CastMode::BitPreserve,
                span,
            });
            return dest;
        }
        if mode == CastMode::Checked {
            let source = self.ty(input);
            let (source_min, source_max) = integer_range(source);
            let (target_min, target_max) = integer_range(target);
            let mask = u64::MAX >> (64 - source.width().unwrap());
            if target_min > source_min {
                let limit = self.constant(source, target_min as u64 & mask);
                let fits = self.raw_binary(Binary::Ge, input, limit);
                self.guard(fits, Trap::ConversionOutOfRange, span);
            }
            if target_max < source_max {
                let limit = self.constant(source, target_max as u64 & mask);
                let fits = self.raw_binary(Binary::Le, input, limit);
                self.guard(fits, Trap::ConversionOutOfRange, span);
            }
        }
        self.convert(target, input)
    }

    fn lazy(&mut self, operator: Binary, left: &Expr, right: &Expr) -> Result<Value> {
        let result = self.locals.len();
        self.locals.push(Type::Bool);
        let lhs = self.expr(left)?;
        self.emit(Inst::WriteLocal {
            slot: result,
            value: lhs,
        });
        let rhs = self.block();
        let join = self.block();
        let (yes, no) = if operator == Binary::And {
            (rhs, join)
        } else {
            (join, rhs)
        };
        self.end(Term::Branch {
            condition: lhs,
            yes,
            no,
        });
        self.current = Some(rhs);
        let value = self.expr(right)?;
        self.emit(Inst::WriteLocal {
            slot: result,
            value,
        });
        self.jump(join);
        self.current = Some(join);
        Ok(self.read_local(result))
    }

    fn base(&self, base: ArrayBase) -> Result<MemoryBase> {
        match base {
            ArrayBase::Local(slot) => Ok(MemoryBase::Array(slot)),
            ArrayBase::View { slot } => self
                .views
                .get(slot)
                .and_then(|&view| view)
                .map(MemoryBase::View)
                .ok_or_else(|| self.unsupported("unknown view")),
        }
    }

    fn view_type(&self, base: MemoryBase) -> ViewType {
        match base {
            MemoryBase::Array(slot) => ViewType {
                nominal: None,
                element: self.function.arrays[slot].element,
                mutable: true,
            },
            MemoryBase::View(value) => match self.values[value.0 as usize] {
                ValueType::View(ty) => ty,
                _ => unreachable!("view register"),
            },
        }
    }

    fn address(&mut self, base: MemoryBase, index: Value, access: Type, span: Span) -> Value {
        let view = ViewType {
            nominal: None,
            element: access,
            mutable: self.view_type(base).mutable,
        };
        let dest = self.value(ValueType::Address(view));
        self.emit(Inst::Address {
            dest,
            base,
            index,
            access,
            span,
            bounds_proven: false,
        });
        dest
    }

    fn make_borrow(
        &mut self,
        base: MemoryBase,
        range: Option<(Value, Value)>,
        mutable: bool,
        span: Span,
    ) -> Value {
        let view = ViewType {
            mutable,
            ..self.view_type(base)
        };
        let dest = self.value(ValueType::View(view));
        self.emit(Inst::Borrow {
            dest,
            base,
            range,
            view,
            span,
        });
        dest
    }

    fn borrow(&mut self, borrow: &Borrow) -> Result<Value> {
        let range = if let Some(range) = &borrow.range {
            Some((self.expr(&range.start)?, self.expr(&range.end)?))
        } else {
            None
        };
        let base = self.base(borrow.base)?;
        Ok(self.make_borrow(base, range, borrow.mutable, borrow.span))
    }

    fn length(&mut self, view: Value) -> Value {
        let dest = self.scalar(Type::Usize);
        self.emit(Inst::ViewLength { dest, view });
        dest
    }

    fn load(&mut self, address: Value, ty: Type, order: ByteOrder) -> Value {
        let dest = self.scalar(ty);
        self.emit(Inst::Load {
            dest,
            address,
            order,
        });
        dest
    }

    fn expr(&mut self, expr: &Expr) -> Result<Value> {
        let span = expr.span;
        Ok(match &expr.kind {
            ExprKind::Const { value } => match *value {
                CoreValue::Unit => self.constant(Type::Unit, 0),
                CoreValue::Bool(value) => self.constant(Type::Bool, u64::from(value)),
                CoreValue::F32(bits) => self.constant(Type::F32, bits.into()),
                CoreValue::F64(bits) => self.constant(Type::F64, bits),
                CoreValue::Int(ty, bits) => self.constant(ty, bits),
                CoreValue::Boxed(..) => return Err(self.unsupported("Box constants")),
                _ => return Err(self.unsupported("aggregate constants")),
            },
            ExprKind::Local { slot } => self.read_local(*slot),
            ExprKind::Unary { operator, input } => {
                let input = self.expr(input)?;
                if !self.ty(input).is_float() && matches!(operator, Unary::Neg | Unary::Abs) {
                    let zero = self.constant(self.ty(input), 0);
                    let negative = self.binary(Binary::Sub, zero, input, span);
                    if *operator == Unary::Abs {
                        let below_zero = self.raw_binary(Binary::Lt, input, zero);
                        self.select(below_zero, negative, input)
                    } else {
                        negative
                    }
                } else {
                    self.unary(*operator, input)
                }
            }
            ExprKind::Binary {
                operator,
                left,
                right,
            } => {
                if matches!(operator, Binary::And | Binary::Or) {
                    return self.lazy(*operator, left, right);
                }
                let left = self.expr(left)?;
                let right = self.expr(right)?;
                self.binary(*operator, left, right, span)
            }
            ExprKind::Cast {
                target,
                input,
                mode,
            } => {
                let input = self.expr(input)?;
                self.cast(input, *target, *mode, span)
            }
            ExprKind::Call {
                function,
                arguments,
            } => {
                let arguments = self.call_arguments(arguments)?;
                let ty = self.program.functions[*function].result;
                if !self.is_register(ty) {
                    return Err(self.unsupported("unpacked aggregate call results"));
                }
                let dest = self.scalar(ty);
                self.emit(Inst::Call {
                    dest,
                    function: Func(*function as u32),
                    arguments,
                });
                dest
            }
            ExprKind::Element { array, index } => {
                let base = self.base(*array)?;
                let ty = self.view_type(base).element;
                let index = self.expr(index)?;
                let address = self.address(base, index, ty, span);
                self.load(address, ty, ByteOrder::Little)
            }
            ExprKind::LoadWord {
                array,
                index,
                word,
                order,
            } => {
                let base = self.base(*array)?;
                let index = self.expr(index)?;
                let address = self.address(base, index, *word, span);
                self.load(address, *word, *order)
            }
            ExprKind::ArrayEqual { left, right }
                if self.needs_float_equality(self.function.arrays[*left].element) =>
            {
                self.float_array_equal(*left, *right, span)
            }
            ExprKind::ArrayEqual { left, right } => {
                let dest = self.scalar(Type::Bool);
                self.emit(Inst::ArrayEqual {
                    dest,
                    left: *left,
                    right: *right,
                });
                dest
            }
            ExprKind::ViewLength { view } => {
                let MemoryBase::View(view) = self.base(ArrayBase::View { slot: *view })? else {
                    unreachable!("view length")
                };
                self.length(view)
            }
            ExprKind::StreamIo {
                stream,
                buffer,
                result,
            } => {
                let capability = self.streams[*stream as usize].expect("checked stream capability");
                let buffer = self.borrow(buffer)?;
                let dest = self.scalar(Type::Enum(*result));
                self.emit(Inst::StreamIo {
                    dest,
                    capability,
                    buffer,
                });
                dest
            }
            ExprKind::Application {
                operation,
                argument,
                buffer,
            } => {
                let argument = argument.as_ref().map(|arg| self.expr(arg)).transpose()?;
                let buffer = buffer
                    .as_ref()
                    .map(|buffer| self.borrow(buffer))
                    .transpose()?;
                let dest = self.scalar(operation.result());
                self.emit(Inst::Application {
                    dest,
                    operation: *operation,
                    argument,
                    buffer,
                });
                dest
            }
            ExprKind::Struct { ty, fields } => {
                let ty = Type::Struct(*ty);
                let mut values = vec![None; fields.len()];
                let depth = self.owners.len();
                for (field, expr) in fields {
                    values[*field] = Some(self.pending_operand(expr)?);
                }
                self.owners.truncate(depth);
                let fields = values
                    .into_iter()
                    .map(|field| field.expect("checked struct initializer"))
                    .collect();
                let dest = self.scalar(ty);
                self.emit(Inst::PackStruct { dest, fields });
                dest
            }
            ExprKind::ExchangeField { slot, field, value } => {
                let value = self.expr(value)?;
                let ty = self.locals[*slot];
                if self.packed(ty) && !self.is_affine(ty) {
                    let base = self.read_local(*slot);
                    let previous = self.extract_field(base, *field);
                    let updated = self.replace_field(base, *field, value);
                    self.emit(Inst::WriteLocal {
                        slot: *slot,
                        value: updated,
                    });
                    previous
                } else {
                    let dest = self.scalar(self.ty(value));
                    self.emit(Inst::ExchangeField {
                        dest,
                        slot: *slot,
                        field: *field,
                        value,
                    });
                    dest
                }
            }
            ExprKind::TakeField { slot, field } => {
                let base = self.read_local(*slot);
                self.extract_field(base, *field)
            }
            ExprKind::Field { base, field } => self.field_expr(base, *field)?,
            ExprKind::Variant { ty, tag, payload } => {
                let ty = Type::Enum(*ty);
                let payload = payload.as_ref().map(|expr| self.expr(expr)).transpose()?;
                self.pack_variant(ty, *tag, payload)
            }
            ExprKind::Match {
                input,
                arms,
                result,
            } => {
                let input = self.expr(input)?;
                let slot = self.locals.len();
                self.locals.push(*result);
                self.match_arms(input, arms, span, |lower, body| {
                    let value = lower.expr(body)?;
                    lower.emit(Inst::WriteLocal { slot, value });
                    Ok(())
                })?;
                self.read_local(slot)
            }
            ExprKind::If {
                condition,
                then_value,
                else_value,
                result,
            } => {
                let condition = self.expr(condition)?;
                let yes = self.block();
                let no = self.block();
                let join = self.block();
                let slot = self.locals.len();
                self.locals.push(*result);
                self.end(Term::Branch { condition, yes, no });
                for (block, arm) in [(yes, then_value), (no, else_value)] {
                    self.current = Some(block);
                    let value = self.expr(arm)?;
                    self.emit(Inst::WriteLocal { slot, value });
                    self.jump(join);
                }
                self.current = Some(join);
                self.read_local(slot)
            }
            ExprKind::Propagate {
                input, return_enum, ..
            } => {
                let input = self.expr(input)?;
                let discriminant = self.enum_tag(input);
                let ok = self.is_variant(discriminant, 0);
                let resume = self.block();
                let exit = self.block();
                self.end(Term::Branch {
                    condition: ok,
                    yes: resume,
                    no: exit,
                });
                self.current = Some(exit);
                let error = self.variant_payload(input, 1, span);
                let failure = self.pack_variant(Type::Enum(*return_enum), 1, Some(error));
                self.return_value(failure);
                self.current = Some(resume);
                self.variant_payload(input, 0, span)
            }
        })
    }

    // A later operand can propagate an error before the call or pack
    // takes ownership. Keep completed owning operands on the cleanup stack
    // until the entire expression commits, including across nested calls.
    fn pending_operand(&mut self, expr: &Expr) -> Result<Value> {
        let value = self.expr(expr)?;
        if self.program.needs_drop(self.ty(value)) {
            self.owners.push(Cleanup::Temporary(value));
        }
        Ok(value)
    }

    fn call_arguments(&mut self, arguments: &[Argument]) -> Result<Vec<Value>> {
        let depth = self.owners.len();
        let mut values = Vec::with_capacity(arguments.len());
        for argument in arguments {
            values.push(match argument {
                Argument::Scalar(expr) => self.pending_operand(expr)?,
                Argument::Borrow { borrow } => self.borrow(borrow)?,
                Argument::Stream { stream } => {
                    self.streams[*stream as usize].expect("checked stream")
                }
            });
        }
        self.owners.truncate(depth);
        Ok(values)
    }

    fn pack_variant(&mut self, ty: Type, tag: u32, payload: Option<Value>) -> Value {
        let dest = self.scalar(ty);
        self.emit(Inst::PackVariant { dest, tag, payload });
        dest
    }

    fn enum_tag(&mut self, input: Value) -> Value {
        let dest = self.scalar(Type::U64);
        self.emit(Inst::EnumTag { dest, input });
        dest
    }

    fn is_variant(&mut self, discriminant: Value, tag: u32) -> Value {
        let tag = self.constant(Type::U64, u64::from(tag));
        self.raw_binary(Binary::Eq, discriminant, tag)
    }

    fn variant_payload(&mut self, input: Value, tag: u32, span: Span) -> Value {
        let Type::Enum(id) = self.ty(input) else {
            unreachable!("checked enum projection");
        };
        let ty = self.program.enums[id as usize].variants[tag as usize]
            .payload
            .expect("checked payload");
        let dest = self.scalar(ty);
        self.emit(Inst::VariantPayload {
            dest,
            input,
            tag,
            move_site: (self.is_affine(ty) || self.program.needs_drop(Type::Enum(id)))
                .then_some(span),
        });
        dest
    }

    fn match_arms<T>(
        &mut self,
        input: Value,
        arms: &[MatchArm<T>],
        span: Span,
        mut lower: impl FnMut(&mut Self, &T) -> Result<()>,
    ) -> Result<()> {
        let input_type = self.ty(input);
        let discriminant =
            (arms.len() > 1 && matches!(input_type, Type::Enum(_))).then(|| self.enum_tag(input));
        let join = self.block();
        let mut falls_through = false;
        for (index, arm) in arms.iter().enumerate() {
            let next = if index + 1 < arms.len() {
                let condition = if let Some(discriminant) = discriminant {
                    self.is_variant(discriminant, arm.tag.expect("checked arm order"))
                } else {
                    let expected =
                        self.constant(input_type, arm.literal.expect("checked scalar arm"));
                    self.raw_binary(Binary::Eq, input, expected)
                };
                let yes = self.block();
                let no = self.block();
                self.end(Term::Branch { condition, yes, no });
                self.current = Some(yes);
                if let (Some(tag), Some(bits)) = (arm.tag, arm.literal) {
                    let payload = self.variant_payload(input, tag, span);
                    let expected = self.constant(self.ty(payload), bits);
                    let condition = self.raw_binary(Binary::Eq, payload, expected);
                    let yes = self.block();
                    self.end(Term::Branch { condition, yes, no });
                    self.current = Some(yes);
                }
                Some(no)
            } else {
                None
            };
            let owning_slot = arm
                .bind
                .filter(|&slot| self.program.needs_drop(self.locals[slot]));
            if let Some(slot) = arm.bind {
                let value = self.variant_payload(input, arm.tag.expect("checked binder"), span);
                self.emit(Inst::WriteLocal { slot, value });
            } else if self.program.needs_drop(input_type) {
                self.emit(Inst::DropBox { value: input });
            }
            if let Some(slot) = owning_slot {
                self.owners.push(Cleanup::Box(slot));
            }
            lower(self, &arm.body)?;
            if let Some(slot) = owning_slot {
                self.owners.pop();
                if self.current.is_some() {
                    self.emit(Inst::DropBoxSlot { slot });
                }
            }
            if self.current.is_some() {
                self.jump(join);
                falls_through = true;
            }
            self.current = next;
        }
        self.current = falls_through.then_some(join);
        Ok(())
    }

    fn extract_field(&mut self, base: Value, field: usize) -> Value {
        let Type::Struct(id) = self.ty(base) else {
            unreachable!("checked field base");
        };
        let ty = self.program.structs[id as usize].fields[field].ty;
        let dest = self.scalar(ty);
        self.emit(Inst::ExtractField { dest, base, field });
        dest
    }

    fn read_field(&mut self, base: StructBase, ty: Type, path: Vec<usize>) -> Value {
        let (ty, _) = field_path(ty, &path, |ty| self.struct_type(ty)).expect("checked field path");
        let dest = self.scalar(ty);
        self.emit(Inst::ReadField { dest, base, path });
        dest
    }

    fn field_expr(&mut self, mut base: &Expr, field: usize) -> Result<Value> {
        if let ExprKind::Local { slot } = base.kind
            && self.packed(self.locals[slot])
            && self
                .struct_type(self.locals[slot])
                .is_some_and(|structure| structure.copyable)
        {
            let base = self.read_local(slot);
            return Ok(self.extract_field(base, field));
        }
        let mut path = vec![field];
        while let ExprKind::Field {
            base: parent,
            field,
        } = &base.kind
        {
            path.push(*field);
            base = parent;
        }
        path.reverse();
        match &base.kind {
            ExprKind::Local { slot } => {
                Ok(self.read_field(StructBase::Local(*slot), self.locals[*slot], path))
            }
            ExprKind::Element { array, index } => {
                let memory = self.base(*array)?;
                let ty = self.view_type(memory).element;
                let index = self.expr(index)?;
                let address = self.address(memory, index, ty, base.span);
                Ok(self.read_field(StructBase::Address(address), ty, path))
            }
            _ => {
                let mut value = self.expr(base)?;
                let ty = self.ty(value);
                if self
                    .struct_type(ty)
                    .is_some_and(|structure| !structure.copyable)
                {
                    let slot = self.locals.len();
                    self.locals.push(ty);
                    self.emit(Inst::WriteLocal { slot, value });
                    return Ok(self.read_field(StructBase::Local(slot), ty, path));
                }
                for field in path {
                    value = self.extract_field(value, field);
                }
                Ok(value)
            }
        }
    }

    fn statements(&mut self, stmts: &[Stmt]) -> Result<()> {
        for stmt in stmts {
            if self.current.is_none() {
                break;
            }
            self.statement(stmt)?;
        }
        Ok(())
    }

    fn owned_allocation(
        &mut self,
        slot: usize,
        size: Value,
        initial: Option<Value>,
        body: &[Stmt],
        on_failure: Option<&[Stmt]>,
        span: Span,
    ) -> Result<()> {
        let ty = self.locals[slot];
        let Type::Boxed(element) = ty else {
            return Err(self.unsupported("boxed allocation needs an owning slot"));
        };
        let view = self.value(ValueType::View(ViewType {
            nominal: None,
            element: element.ty(),
            mutable: true,
        }));
        let success = on_failure.map(|_| self.scalar(Type::Bool));
        self.emit(Inst::Allocate {
            dest: view,
            size,
            span,
            box_slice: element.is_slice(),
            success,
        });
        let join = self.allocation_branch(success);
        if let Some(initial) = initial {
            let index = self.constant(Type::Usize, 0);
            let address = self.address(MemoryBase::View(view), index, element.ty(), span);
            self.emit(Inst::Store {
                address,
                value: initial,
                order: ByteOrder::Little,
            });
        }
        let owner = self.scalar(ty);
        self.emit(Inst::AdoptBox {
            dest: owner,
            allocation: view,
        });
        self.emit(Inst::WriteLocal { slot, value: owner });
        self.owners.push(Cleanup::Box(slot));
        self.statements(body)?;
        self.owners.pop();
        if self.current.is_some() {
            self.emit(Inst::DropBoxSlot { slot });
        }
        self.allocation_join(join, on_failure)
    }

    fn statement(&mut self, stmt: &Stmt) -> Result<()> {
        let span = stmt.span;
        match &stmt.kind {
            StmtKind::DropBox { value } => {
                let value = self.expr(value)?;
                self.emit(Inst::DropBox { value });
            }
            StmtKind::OwnerScope { slot, body } => {
                self.owners.push(Cleanup::Box(*slot));
                self.statements(body)?;
                self.owners.pop();
                if self.current.is_some() {
                    self.emit(Inst::DropBoxSlot { slot: *slot });
                }
            }
            StmtKind::BoxScope {
                slot,
                initial,
                body,
                on_failure,
            } => {
                let initial = self.expr(initial)?;
                let size = self.constant(Type::Usize, 1);
                self.owned_allocation(
                    *slot,
                    size,
                    Some(initial),
                    body,
                    on_failure.as_deref(),
                    span,
                )?;
            }
            StmtKind::BoxSliceScope {
                slot,
                count,
                body,
                on_failure,
            } => {
                let size = self.expr(count)?;
                self.owned_allocation(*slot, size, None, body, on_failure.as_deref(), span)?;
            }
            StmtKind::OpenBox { owner, view, body } => {
                let owner = self.expr(owner)?;
                let Type::Boxed(element) = self.ty(owner) else {
                    return Err(self.unsupported("open_box without a Box"));
                };
                let window = self.value(ValueType::View(ViewType {
                    nominal: None,
                    element: element.ty(),
                    mutable: true,
                }));
                self.emit(Inst::OpenBox {
                    dest: window,
                    owner,
                });
                self.views.resize(self.views.len().max(*view + 1), None);
                self.views[*view] = Some(window);
                self.owners.push(Cleanup::Allocation(window));
                self.statements(body)?;
                self.owners.pop();
                self.views[*view] = None;
                if self.current.is_some() {
                    self.emit(Inst::Release { owner: window });
                }
            }
            StmtKind::BorrowBox {
                path,
                slot,
                view,
                mutable,
                body,
            } => {
                let Some((element, _)) =
                    crate::box_field(self.locals[*slot], path, |ty| self.struct_type(ty))
                else {
                    return Err(self.unsupported("Box loan needs an owned local"));
                };
                let window = self.value(ValueType::View(ViewType {
                    nominal: None,
                    element: element.ty(),
                    mutable: *mutable,
                }));
                self.emit(Inst::BorrowBox {
                    path: path.clone(),
                    dest: window,
                    slot: *slot,
                    mutable: *mutable,
                });
                self.views.resize(self.views.len().max(*view + 1), None);
                self.views[*view] = Some(window);
                self.owners.push(Cleanup::BoxLoan(window));
                self.statements(body)?;
                self.owners.pop();
                self.views[*view] = None;
                if self.current.is_some() {
                    self.emit(Inst::EndBoxBorrow { view: window });
                }
            }
            StmtKind::Return { value } => {
                let value = self.expr(value)?;
                self.return_value(value);
            }
            StmtKind::Assert { condition } | StmtKind::Contract { condition, .. } => {
                let kind = match stmt.kind {
                    StmtKind::Assert { .. } => Trap::AssertionFalse,
                    StmtKind::Contract { post: true, .. } => Trap::PostconditionFalse,
                    _ => Trap::PreconditionFalse,
                };
                let condition = self.expr(condition)?;
                self.guard(condition, kind, span);
            }
            StmtKind::Evaluate { value } => {
                self.expr(value)?;
            }
            StmtKind::Set { slot, value } => {
                let ty = self.locals[*slot];
                if let ExprKind::Call {
                    function,
                    arguments,
                } = &value.kind
                    && !self.program.needs_drop(ty)
                    && match ty {
                        Type::Enum(id) => self.program.wide_enums.contains_key(&id),
                        Type::Struct(_) => !self.packed(ty),
                        _ => false,
                    }
                {
                    let arguments = self.call_arguments(arguments)?;
                    self.emit(Inst::CallInto {
                        slot: *slot,
                        function: Func(*function as u32),
                        arguments,
                    });
                } else {
                    let value = self.expr(value)?;
                    if self.program.needs_drop(ty) {
                        self.emit(Inst::DropBoxSlot { slot: *slot });
                    }
                    self.emit(Inst::WriteLocal { slot: *slot, value });
                }
            }
            StmtKind::If {
                condition,
                then_body,
                else_body,
            } => {
                let condition = self.expr(condition)?;
                let yes = self.block();
                let no = self.block();
                let join = self.block();
                self.end(Term::Branch { condition, yes, no });
                self.current = Some(yes);
                self.statements(then_body)?;
                let then_falls = self.current.is_some();
                if then_falls {
                    self.jump(join);
                }
                self.current = Some(no);
                self.statements(else_body)?;
                let else_falls = self.current.is_some();
                if else_falls {
                    self.jump(join);
                }
                self.current = (then_falls || else_falls).then_some(join);
            }
            StmtKind::While { condition, body } => {
                let head = self.block();
                let exit = self.block();
                self.jump(head);
                self.current = Some(head);
                if let Some(condition) = condition {
                    let enter = self.block();
                    let condition = self.expr(condition)?;
                    self.end(Term::Branch {
                        condition,
                        yes: enter,
                        no: exit,
                    });
                    self.current = Some(enter);
                }
                let previous = self
                    .loop_targets
                    .replace((head, exit, self.owners.len(), false));
                self.statements(body)?;
                let (_, _, _, breaks) =
                    std::mem::replace(&mut self.loop_targets, previous).unwrap();
                if self.current.is_some() {
                    self.jump(head);
                }
                self.current = (condition.is_some() || breaks).then_some(exit);
            }
            StmtKind::Break | StmtKind::Continue => {
                let (head, exit, depth, breaks) = self.loop_targets.as_mut().expect("checked loop");
                let target = if matches!(stmt.kind, StmtKind::Break) {
                    *breaks = true;
                    *exit
                } else {
                    *head
                };
                let depth = *depth;
                self.release_since(depth);
                self.jump(target);
            }
            StmtKind::InitArray { array, elements } => {
                let elements = elements
                    .iter()
                    .map(|element| self.expr(element))
                    .collect::<Result<Vec<_>>>()?;
                self.emit(Inst::InitArray {
                    array: *array,
                    elements,
                });
            }
            StmtKind::InitBytes { array, bytes } => {
                self.emit(Inst::InitBytes {
                    array: *array,
                    bytes: bytes.clone(),
                });
            }
            StmtKind::FillArray { array, value } => {
                let value = self.expr(value)?;
                self.emit(Inst::Fill {
                    array: *array,
                    value,
                });
            }
            StmtKind::SetElement {
                array,
                index,
                value,
                update,
                place_span,
            } => {
                let base = self.base(*array)?;
                let ty = self.view_type(base).element;
                let index = self.expr(index)?;
                let address = self.address(base, index, ty, *place_span);
                let old = update.map(|_| self.load(address, ty, ByteOrder::Little));
                let mut value = self.expr(value)?;
                if let (Some(operator), Some(old)) = (update, old) {
                    value = self.binary(*operator, old, value, span);
                }
                self.emit(Inst::Store {
                    address,
                    value,
                    order: ByteOrder::Little,
                });
            }
            StmtKind::StoreWord {
                array,
                index,
                value,
                word,
                order,
            } => {
                let base = self.base(*array)?;
                let index = self.expr(index)?;
                let address = self.address(base, index, *word, span);
                let value = self.expr(value)?;
                self.emit(Inst::Store {
                    address,
                    value,
                    order: *order,
                });
            }
            StmtKind::BorrowScope { parent, view, body } => {
                let parent = self.borrow(parent)?;
                self.views.resize(self.views.len().max(*view + 1), None);
                self.views[*view] = Some(parent);
                self.statements(body)?;
                self.views[*view] = None;
            }
            StmtKind::SplitView {
                parent,
                at,
                left,
                right,
                body,
            } => {
                let parent = self.borrow(parent)?;
                let at = self.expr(at)?;
                let base = MemoryBase::View(parent);
                let zero = self.constant(Type::Usize, 0);
                let length = self.length(parent);
                let left_view = self.make_borrow(base, Some((zero, at)), true, span);
                let right_view = self.make_borrow(base, Some((at, length)), true, span);
                self.views
                    .resize(self.views.len().max(left.max(right) + 1), None);
                self.views[*left] = Some(left_view);
                self.views[*right] = Some(right_view);
                self.statements(body)?;
                self.views[*left] = None;
                self.views[*right] = None;
            }
            StmtKind::AllocScope {
                size,
                element,
                view,
                body,
                on_failure,
            } => {
                let size = self.expr(size)?;
                let owner = self.value(ValueType::View(ViewType {
                    nominal: None,
                    element: *element,
                    mutable: true,
                }));
                let success = on_failure.as_ref().map(|_| self.scalar(Type::Bool));
                self.emit(Inst::Allocate {
                    dest: owner,
                    size,
                    span,
                    box_slice: false,
                    success,
                });
                let failure_and_join = self.allocation_branch(success);
                self.views.resize(self.views.len().max(*view + 1), None);
                self.views[*view] = Some(owner);
                self.owners.push(Cleanup::Allocation(owner));
                self.statements(body)?;
                self.owners.pop();
                self.views[*view] = None;
                if self.current.is_some() {
                    self.emit(Inst::Release { owner });
                }
                self.allocation_join(failure_and_join, on_failure.as_deref())?;
            }
            StmtKind::Free { view } => {
                let owner = self.views[*view].expect("checked owner");
                self.emit(Inst::Release { owner });
            }
            StmtKind::Alloc { .. } => {
                return Err(self.unsupported("unscoped allocation in checked core"));
            }
            StmtKind::SetField {
                place,
                fields,
                value,
                update,
            } => {
                let (base, ty) = match place {
                    StructPlace::Local { slot } => (StructBase::Local(*slot), self.locals[*slot]),
                    StructPlace::Element { array, index, span } => {
                        let memory = self.base(*array)?;
                        let ty = self.view_type(memory).element;
                        let index = self.expr(index)?;
                        let address = self.address(memory, index, ty, *span);
                        (StructBase::Address(address), ty)
                    }
                };
                if let StructBase::Local(slot) = base
                    && self.packed(ty)
                    && self
                        .struct_type(ty)
                        .is_some_and(|structure| structure.copyable)
                {
                    let &[field] = fields.as_slice() else {
                        unreachable!("packed fields contain only scalars");
                    };
                    let old = update.map(|_| {
                        let owner = self.read_local(slot);
                        self.extract_field(owner, field)
                    });
                    let mut value = self.expr(value)?;
                    if let (Some(op), Some(old)) = (update, old) {
                        value = self.binary(*op, old, value, span);
                    }
                    // Only the target field's old value is captured before the
                    // RHS. A nested exchange may have changed a sibling.
                    let owner = self.read_local(slot);
                    let value = self.replace_field(owner, field, value);
                    self.emit(Inst::WriteLocal { slot, value });
                } else {
                    let old = update.map(|_| self.read_field(base, ty, fields.clone()));
                    let mut value = self.expr(value)?;
                    if let (Some(op), Some(old)) = (update, old) {
                        value = self.binary(*op, old, value, span);
                    }
                    self.emit(Inst::WriteField {
                        base,
                        path: fields.clone(),
                        value,
                    });
                }
            }
            StmtKind::Match { input, arms } => {
                let input = self.expr(input)?;
                self.match_arms(input, arms, span, |lower, body| lower.statements(body))?;
            }
        }
        Ok(())
    }

    fn replace_field(&mut self, base: Value, field: usize, value: Value) -> Value {
        let dest = self.scalar(self.ty(base));
        self.emit(Inst::ReplaceField {
            dest,
            base,
            field,
            value,
        });
        dest
    }

    fn finish_blocks(&mut self) -> Vec<BasicBlock> {
        let mut seen = vec![false; self.blocks.len()];
        let mut order = Vec::with_capacity(self.blocks.len());
        let mut stack = vec![(Block(0), false)];
        while let Some((block, finished)) = stack.pop() {
            if finished {
                order.push(block);
            } else if !std::mem::replace(&mut seen[block.0 as usize], true) {
                stack.push((block, true));
                let term = self.blocks[block.0 as usize]
                    .terminator
                    .expect("reachable block must terminate");
                stack.extend(term.successors().map(|next| (next, false)));
            }
        }
        order.reverse();
        let mut indices = vec![Block(0); self.blocks.len()];
        for (index, old) in order.iter().enumerate() {
            indices[old.0 as usize] = Block(index as u32);
        }
        order
            .into_iter()
            .map(|old| {
                let block = &mut self.blocks[old.0 as usize];
                let map = |id: Block| indices[id.0 as usize];
                let terminator = match block.terminator.take().unwrap() {
                    Term::Return { value } => Term::Return { value },
                    Term::Jump { target } => Term::Jump {
                        target: map(target),
                    },
                    Term::Branch { condition, yes, no } => Term::Branch {
                        condition,
                        yes: map(yes),
                        no: map(no),
                    },
                };
                BasicBlock {
                    instructions: std::mem::take(&mut block.instructions),
                    terminator,
                }
            })
            .collect()
    }
}

fn integer_range(ty: Type) -> (i128, i128) {
    let width = ty.width().expect("checked integer");
    if ty.signed() {
        let limit = 1_i128 << (width - 1);
        (-limit, limit - 1)
    } else {
        (0, (1_i128 << width) - 1)
    }
}
