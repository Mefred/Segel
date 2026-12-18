use cranelift_codegen::ir::{
    self, Block, FuncRef, InstBuilder, TrapCode, Value as IrValue, condcodes::IntCC, types,
};
use cranelift_frontend::{FunctionBuilder, Switch, Variable};
use cranelift_module::{DataDescription, FuncId, Module};
use cranelift_object::ObjectModule;
use segel_core::{
    Argument, ArrayBase, Binary, Borrow, ByteOrder, CastMode, Expr, ExprKind, Function, IoError,
    MatchArm, Parameter, Program, Span, Stmt, StmtKind, StructPlace, Trap, Type, Unary, Value,
};

use crate::Optimization;

#[derive(Clone, Copy, PartialEq, Eq)]
enum IndexLimit {
    Constant(u64),
    View(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct IndexBound {
    local: usize,
    limit: IndexLimit,
}

/// How a small struct value is represented in native code.
///
/// - `None`: struct is passed/returned/stored via a memory pointer (I64).
/// - `Packed8`: struct fits in one I64 register (<= 8 bytes, scalar fields only).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum StructPacking {
    None,
    Packed8,
}

/// Scalar fields and bit offsets for a struct represented in one register.
#[derive(Clone, Debug)]
struct StructLayoutInfo {
    /// For each leaf field: (field path, type, bit offset within packed value)
    fields: Vec<(Vec<usize>, Type, u32)>,
    /// Total packed size in bytes
    total_size: u32,
}

impl StructLayoutInfo {
    fn packing(&self) -> StructPacking {
        if self.total_size <= 8 {
            StructPacking::Packed8
        } else {
            StructPacking::None
        }
    }

    /// Pack leaf field values into a single integer register value.
    /// `values` must be in the same order as `self.fields`, each already
    /// zero-extended to I64.
    fn pack_values(
        &self,
        ir: &mut cranelift_frontend::FunctionBuilder,
        values: &[IrValue],
    ) -> IrValue {
        debug_assert_eq!(values.len(), self.fields.len());
        if self.fields.len() == 1 {
            return values[0];
        }
        let mut result = ir.ins().iconst(types::I64, 0);
        for ((_, _field_ty, bit_offset), value) in self.fields.iter().zip(values.iter()) {
            let shifted = ir.ins().ishl_imm_u(*value, i64::from(*bit_offset));
            result = ir.ins().bor(result, shifted);
        }
        result
    }

    /// Extract a leaf field from a packed integer value.
    fn extract_field(
        &self,
        ir: &mut cranelift_frontend::FunctionBuilder,
        packed: IrValue,
        field_index: usize,
    ) -> IrValue {
        let (_, field_ty, bit_offset) = &self.fields[field_index];
        let shifted = ir.ins().ushr_imm_u(packed, i64::from(*bit_offset));
        let target_ty = ir_type(*field_ty);
        if target_ty == types::I64 {
            shifted
        } else {
            ir.ins().ireduce(target_ty, shifted)
        }
    }
}

pub(crate) struct Layouts<'p> {
    program: &'p Program,
    packed: Vec<Option<StructLayoutInfo>>,
}

impl<'p> Layouts<'p> {
    pub(crate) fn new(program: &'p Program) -> Self {
        let packed = program
            .structs
            .iter()
            .map(|structure| {
                structure.packed_size().map(|_| StructLayoutInfo {
                    fields: structure
                        .fields
                        .iter()
                        .enumerate()
                        .map(|(index, field)| (vec![index], field.ty, field.offset * 8))
                        .collect(),
                    total_size: structure.size,
                })
            })
            .collect();
        Self { program, packed }
    }

    pub(crate) fn packed(&self, id: u32) -> bool {
        self.packed[id as usize].is_some()
    }
}

impl IndexBound {
    fn from_guard(condition: &Expr, continuing_when: bool) -> Option<Self> {
        let ExprKind::Binary {
            operator,
            left,
            right,
        } = &condition.kind
        else {
            return None;
        };
        if !matches!(
            (operator, continuing_when),
            (Binary::Lt, true) | (Binary::Ge, false)
        ) {
            return None;
        }
        let ExprKind::Local { slot } = left.kind else {
            return None;
        };
        let limit = match right.kind {
            ExprKind::Const {
                value: Value::Int(Type::Usize, length),
            } => IndexLimit::Constant(length),
            ExprKind::ViewLength { view } => IndexLimit::View(view),
            _ => return None,
        };
        Some(Self { local: slot, limit })
    }
}

pub(crate) struct Imports {
    pub trap: FuncRef,
    pub allocate: FuncId,
    pub release: FuncId,
    pub streams: [Option<FuncId>; 2],
}

#[derive(Clone, Copy)]
struct View {
    address: IrValue,
    length: IrValue,
    element: Type,
}

#[derive(Clone, Copy)]
struct OwnedBuffer {
    view: usize,
    pointer: Variable,
    length: IrValue,
}

pub(crate) struct Lower<'a, 'm> {
    ir: FunctionBuilder<'a>,
    module: &'m mut ObjectModule,
    program: &'m Program,
    ids: &'m [FuncId],
    trap: FuncRef,
    span_offset: i32,
    allocate: FuncId,
    release: FuncId,
    owned: Vec<OwnedBuffer>,
    streams: [Option<FuncId>; 2],
    locals: Vec<(Variable, Type, StructPacking)>,
    arrays: Vec<(ir::StackSlot, segel_core::ArrayType)>,
    views: Vec<Option<View>>,
    loop_head_exit: Option<(Block, Block, usize, bool)>,
    postcondition_exit: Option<Block>,
    return_storage: Option<IrValue>,
    optimize_bounds: bool,
    index_bound: Option<IndexBound>,
    struct_layouts: &'m [Option<StructLayoutInfo>],
}

impl<'a, 'm> Lower<'a, 'm> {
    pub(crate) fn function(
        ir: FunctionBuilder<'a>,
        module: &'m mut ObjectModule,
        layouts: &'m Layouts<'m>,
        ids: &'m [FuncId],
        imports: Imports,
        function: &Function,
        optimization: Optimization,
    ) {
        let program = layouts.program;
        let struct_layouts = &layouts.packed;
        let struct_return_is_packed = match function.result {
            Type::Struct(struct_id) => matches!(
                struct_layouts[struct_id as usize]
                    .as_ref()
                    .map(|l| l.packing()),
                Some(StructPacking::Packed8)
            ),
            _ => false,
        };
        let mut this = Self {
            ir,
            module,
            program,
            ids,
            trap: imports.trap,
            span_offset: function.span_offset.unwrap_or_default(),
            allocate: imports.allocate,
            release: imports.release,
            owned: Vec::new(),
            streams: imports.streams,
            locals: Vec::new(),
            arrays: Vec::new(),
            views: Vec::new(),
            loop_head_exit: None,
            postcondition_exit: None,
            return_storage: None,
            optimize_bounds: matches!(optimization, Optimization::Speed),
            index_bound: None,
            struct_layouts,
        };
        let entry = this.ir.create_block();
        this.ir.append_block_params_for_function_params(entry);
        this.ir.switch_to_block(entry);
        this.ir.seal_block(entry);
        if function.postcondition.is_some() {
            let exit = this.ir.create_block();
            this.ir.append_block_param(exit, ir_type(function.result));
            this.postcondition_exit = Some(exit);
        }
        let parameters = function
            .parameters
            .iter()
            .filter(|param| matches!(param, Parameter::Scalar(_)))
            .count();
        let post_slot = function.postcondition.as_ref().map(|post| post.slot);
        for (index, &ty) in function.locals.iter().enumerate() {
            let packing = match ty {
                Type::Struct(id) => this
                    .struct_layouts
                    .get(id as usize)
                    .and_then(|o| o.as_ref().map(|l| l.packing()))
                    .unwrap_or(StructPacking::None),
                _ => StructPacking::None,
            };
            let var = this.ir.declare_var(ir_type(ty));
            // Non-packed struct locals that are not params and not postcondition slot need temp storage.
            if matches!(ty, Type::Struct(_))
                && matches!(packing, StructPacking::None)
                && index >= parameters
                && Some(index) != post_slot
            {
                let address = this.temporary(ty);
                this.ir.def_var(var, address);
            }
            this.locals.push((var, ty, packing));
        }
        for &ty in &function.arrays {
            let layout = this.program.layout(ty.element);
            let size = (ty.length * layout.size).max(1);
            let slot = this.ir.create_sized_stack_slot(ir::StackSlotData::new(
                ir::StackSlotKind::ExplicitSlot,
                size,
                layout.align.trailing_zeros() as u8,
            ));
            this.arrays.push((slot, ty));
        }
        let mut args = this.ir.block_params(entry).to_vec().into_iter();
        if matches!(function.result, Type::Struct(_)) && !struct_return_is_packed {
            this.return_storage = args.next();
        }
        let mut scalar = 0;
        for &ty in &function.parameters {
            match ty {
                Parameter::Scalar(ty) => {
                    let first = args.next().expect("scalar parameter");
                    let value = if matches!(ty, Type::Enum(_)) {
                        this.ir.ins().iconcat(first, args.next().expect("enum tag"))
                    } else {
                        first
                    };
                    // For packed struct params, the value is the packed register value.
                    this.ir.def_var(this.locals[scalar].0, value);
                    scalar += 1;
                }
                Parameter::View(ty) => {
                    this.views.push(Some(View {
                        address: args.next().expect("slice pointer"),
                        length: args.next().expect("slice length"),
                        element: ty.element,
                    }));
                }
                Parameter::Stream(_) => {}
            }
        }
        if this.statements(&function.body) {
            let unit = this.ir.ins().iconst(types::I8, 0);
            this.return_value(unit, Type::Unit);
        }
        if let Some(post) = &function.postcondition {
            this.index_bound = None;
            let exit = this.postcondition_exit.take().expect("contract exit block");
            this.ir.switch_to_block(exit);
            let value = this.ir.block_params(exit)[0];
            this.ir.def_var(this.locals[post.slot].0, value);
            let condition = this.expr(&post.condition).0;
            let bad = this.ir.ins().icmp_imm_s(IntCC::Equal, condition, 0);
            this.guard(bad, Trap::PostconditionFalse, post.span);
            this.return_value(value, function.result);
        }
        this.ir.seal_all_blocks();
        this.ir.finalize(this.module.target_config());
    }

    fn statements(&mut self, statements: &[Stmt]) -> bool {
        for stmt in statements {
            match &stmt.kind {
                StmtKind::BoxScope { .. }
                | StmtKind::BoxSliceScope { .. }
                | StmtKind::OwnerScope { .. }
                | StmtKind::OpenBox { .. }
                | StmtKind::BorrowBox { .. }
                | StmtKind::DropBox { .. } => {
                    unreachable!("Box operations require shared IR");
                }
                StmtKind::BorrowScope { parent, view, body } => {
                    let parent = self.borrow_address(parent);
                    self.views.resize(self.views.len().max(*view + 1), None);
                    self.views[*view] = Some(parent);
                    self.index_bound = None;
                    let falls = self.statements(body);
                    self.views[*view] = None;
                    self.index_bound = None;
                    if !falls {
                        return false;
                    }
                }
                StmtKind::SplitView {
                    parent,
                    at,
                    left,
                    right,
                    body,
                } => {
                    self.split_view(parent, at, [*left, *right], stmt.span);
                    self.index_bound = None;
                    if !self.statements(body) {
                        return false;
                    }
                    self.index_bound = None;
                }
                StmtKind::AllocScope {
                    size,
                    element,
                    view,
                    body,
                    on_failure,
                } => {
                    let length = self.expr(size).0;
                    let stride = u64::from(self.program.layout(*element).size);
                    let oversized = self.ir.ins().icmp_imm_u(
                        IntCC::UnsignedGreaterThan,
                        length,
                        (self.program.heap_limit() as u64 / stride) as i64,
                    );
                    let failure = on_failure.as_ref().map(|_| self.ir.create_block());
                    if let Some(failure) = failure {
                        let allocate = self.ir.create_block();
                        self.ir.ins().brif(oversized, failure, &[], allocate, &[]);
                        self.ir.switch_to_block(allocate);
                    } else {
                        self.guard(oversized, Trap::IoError(IoError::Other), stmt.span);
                    }
                    let bytes = if stride == 1 {
                        length
                    } else {
                        self.ir.ins().imul_imm_u(length, stride as i64)
                    };
                    let handle = self
                        .module
                        .declare_func_in_func(self.allocate, self.ir.func);
                    let call = self.ir.ins().call(handle, &[bytes]);
                    let address = self.ir.inst_results(call)[0];
                    let failed = self.ir.ins().icmp_imm_u(IntCC::Equal, address, 0);
                    if let Some(failure) = failure {
                        let success = self.ir.create_block();
                        self.ir.ins().brif(failed, failure, &[], success, &[]);
                        self.ir.switch_to_block(success);
                    } else {
                        self.guard(failed, Trap::IoError(IoError::Other), stmt.span);
                    }
                    self.views.resize(self.views.len().max(*view + 1), None);
                    self.views[*view] = Some(View {
                        address,
                        length,
                        element: *element,
                    });
                    let pointer = self.ir.declare_var(types::I64);
                    self.ir.def_var(pointer, address);
                    self.owned.push(OwnedBuffer {
                        view: *view,
                        pointer,
                        length: bytes,
                    });
                    self.index_bound = None;
                    let falls = self.statements(body);
                    let buffer = self.owned.pop().unwrap();
                    self.views[*view] = None;
                    if falls {
                        self.release_buffer(buffer);
                    }
                    self.index_bound = None;
                    if let Some(failure) = failure {
                        let join = self.ir.create_block();
                        if falls {
                            self.ir.ins().jump(join, &[]);
                        }
                        self.ir.switch_to_block(failure);
                        let failed_falls = self.statements(on_failure.as_ref().unwrap());
                        if failed_falls {
                            self.ir.ins().jump(join, &[]);
                        }
                        if !(falls || failed_falls) {
                            return false;
                        }
                        self.ir.switch_to_block(join);
                        self.index_bound = None;
                    } else if !falls {
                        return false;
                    }
                }
                StmtKind::Alloc { .. } => unreachable!("source lowering emits scoped allocations"),
                StmtKind::Free { view } => {
                    let buffer = self
                        .owned
                        .iter()
                        .rev()
                        .find(|buffer| buffer.view == *view)
                        .copied()
                        .expect("checked owned buffer");
                    self.release_buffer(buffer);
                    let null = self.ir.ins().iconst(types::I64, 0);
                    self.ir.def_var(buffer.pointer, null);
                    self.index_bound = None;
                }
                StmtKind::Set { slot, value } => {
                    let value = self.expr(value).0;
                    if self.index_bound.is_some_and(|bound| bound.local == *slot) {
                        self.index_bound = None;
                    }
                    let (variable, ty, packing) = self.locals[*slot];
                    match packing {
                        StructPacking::Packed8 => {
                            self.ir.def_var(variable, value);
                        }
                        _ => {
                            if matches!(ty, Type::Struct(_)) {
                                let target = self.ir.use_var(variable);
                                self.store_value(target, value, ty, 0);
                            } else {
                                self.ir.def_var(variable, value);
                            }
                        }
                    }
                }
                StmtKind::InitArray { array, elements } => {
                    let (slot, ty) = self.arrays[*array];
                    let stride = self.program.layout(ty.element).size as i32;
                    for (index, element) in elements.iter().enumerate() {
                        let value = self.expr(element).0;
                        let offset = index as i32 * stride;
                        if matches!(ty.element, Type::Struct(_)) {
                            let target = self.ir.ins().stack_addr(types::I64, slot, offset);
                            self.store_value(target, value, ty.element, 0);
                        } else {
                            self.ir.ins().stack_store(types::I64, value, slot, offset);
                        }
                    }
                }
                StmtKind::InitBytes { array, bytes } => self.init_bytes(*array, bytes),
                StmtKind::FillArray { array, value } => {
                    let value = self.expr(value).0;
                    self.fill_array(*array, value);
                }
                StmtKind::SetElement {
                    array,
                    index,
                    value,
                    update,
                    place_span,
                } => {
                    let (address, ty) = self.element_address(*array, index, *place_span);
                    let flags = ir::MemFlagsData::new();
                    let old = update.map(|_| self.ir.ins().load(ir_type(ty), flags, address, 0));
                    let value = self.expr(value).0;
                    let value = if let Some((op, old)) = update.zip(old) {
                        self.binary(op, old, value, ty, stmt.span).0
                    } else {
                        value
                    };
                    self.store_value(address, value, ty, 0);
                }
                StmtKind::StoreWord {
                    array,
                    index,
                    value,
                    word,
                    order,
                } => {
                    let address = self.word_address(*array, index, *word, stmt.span);
                    let value = self.expr(value).0;
                    let value = self.endian_word(value, *order);
                    self.ir
                        .ins()
                        .store(ir::MemFlagsData::new(), value, address, 0);
                }
                StmtKind::SetField {
                    place,
                    fields,
                    value,
                    update,
                } => {
                    match place {
                        StructPlace::Local { slot } => {
                            let (local, base_ty, packing) = self.locals[*slot];
                            let Type::Struct(struct_id) = base_ty else {
                                unreachable!("field set on non-struct local")
                            };
                            if matches!(packing, StructPacking::Packed8) {
                                let info = self.struct_layouts[struct_id as usize]
                                    .as_ref()
                                    .unwrap()
                                    .clone();
                                let field_index = info
                                    .fields
                                    .iter()
                                    .position(|(p, _, _)| p == fields)
                                    .expect("field path not found in packed layout");
                                let (_, field_ty, bit_offset) = info.fields[field_index];
                                let packed = self.ir.use_var(local);
                                let old = update
                                    .map(|_| info.extract_field(&mut self.ir, packed, field_index));
                                let mut new_val = self.expr(value).0;
                                if let Some((op, old)) = update.zip(old) {
                                    new_val = self.binary(op, old, new_val, field_ty, stmt.span).0;
                                }
                                // mask out old field bits and insert new
                                let field_bits = field_ty.width().unwrap_or(8);
                                let mask: i64 = if field_bits >= 64 {
                                    -1i64
                                } else {
                                    ((1u64 << field_bits) - 1) as i64
                                };
                                let new_ext = if ir_type(field_ty) == types::I64 {
                                    new_val
                                } else {
                                    self.ir.ins().uextend(types::I64, new_val)
                                };
                                let shifted_mask =
                                    self.ir.ins().iconst(types::I64, !(mask << bit_offset));
                                let masked = self.ir.ins().band(packed, shifted_mask);
                                let shifted_val =
                                    self.ir.ins().ishl_imm_u(new_ext, i64::from(bit_offset));
                                let updated = self.ir.ins().bor(masked, shifted_val);
                                self.ir.def_var(local, updated);
                            } else {
                                let address = self.ir.use_var(local);
                                let (offset, ty) = self.field_layout(base_ty, fields);
                                let old = update.map(|_| self.load_value(address, ty, offset));
                                let mut value = self.expr(value).0;
                                if let Some((op, old)) = update.zip(old) {
                                    value = self.binary(op, old, value, ty, stmt.span).0;
                                }
                                self.store_value(address, value, ty, offset);
                            }
                        }
                        StructPlace::Element { array, index, span } => {
                            let (address, base_ty) = self.element_address(*array, index, *span);
                            let (offset, ty) = self.field_layout(base_ty, fields);
                            let old = update.map(|_| self.load_value(address, ty, offset));
                            let mut value = self.expr(value).0;
                            if let Some((op, old)) = update.zip(old) {
                                value = self.binary(op, old, value, ty, stmt.span).0;
                            }
                            self.store_value(address, value, ty, offset);
                        }
                    }
                }
                StmtKind::Return { value } => {
                    let (value, ty) = self.expr(value);
                    self.return_value(value, ty);
                    return false;
                }
                StmtKind::Assert { condition } => {
                    let value = self.expr(condition).0;
                    let bad = self.ir.ins().icmp_imm_s(IntCC::Equal, value, 0);
                    self.guard(bad, Trap::AssertionFalse, stmt.span);
                }
                StmtKind::Contract { condition, post } => {
                    let value = self.expr(condition).0;
                    let bad = self.ir.ins().icmp_imm_s(IntCC::Equal, value, 0);
                    let kind = if *post {
                        Trap::PostconditionFalse
                    } else {
                        Trap::PreconditionFalse
                    };
                    self.guard(bad, kind, stmt.span);
                }
                StmtKind::Evaluate { value } => {
                    self.expr(value);
                }
                StmtKind::If {
                    condition,
                    then_body,
                    else_body,
                } => {
                    let value = self.expr(condition).0;
                    let incoming = self.index_bound;
                    let yes = self.ir.create_block();
                    let no = self.ir.create_block();
                    let join = self.ir.create_block();
                    self.ir.ins().brif(value, yes, &[], no, &[]);
                    self.ir.switch_to_block(yes);
                    let yes_falls = self.statements(then_body);
                    let yes_bound = self.index_bound;
                    if yes_falls {
                        self.ir.ins().jump(join, &[]);
                    }
                    self.index_bound = incoming;
                    self.ir.switch_to_block(no);
                    let no_falls = self.statements(else_body);
                    let no_bound = self.index_bound;
                    if no_falls {
                        self.ir.ins().jump(join, &[]);
                    }
                    if !(yes_falls || no_falls) {
                        return false;
                    }
                    self.ir.switch_to_block(join);
                    let guard = if self.optimize_bounds && !yes_falls && else_body.is_empty() {
                        IndexBound::from_guard(condition, false)
                    } else if self.optimize_bounds && !no_falls && then_body.is_empty() {
                        IndexBound::from_guard(condition, true)
                    } else {
                        None
                    };
                    self.index_bound = guard.or_else(|| {
                        if !yes_falls || yes_bound == no_bound {
                            no_bound
                        } else if !no_falls {
                            yes_bound
                        } else {
                            None
                        }
                    });
                }
                StmtKind::Match { input, arms } => {
                    let (value, ty) = self.expr(input);
                    let (payload, branches) = self.dispatch(value, ty, arms);
                    let join = self.ir.create_block();
                    let mut falls = false;
                    for (arm, block) in arms.iter().zip(branches) {
                        self.index_bound = None;
                        self.ir.switch_to_block(block);
                        self.bind_payload(arm.bind, payload);
                        if self.statements(&arm.body) {
                            self.ir.ins().jump(join, &[]);
                            falls = true;
                        }
                    }
                    if !falls {
                        return false;
                    }
                    self.ir.switch_to_block(join);
                    self.index_bound = None;
                }
                StmtKind::While { condition, body } => {
                    self.index_bound = None;
                    let head = self.ir.create_block();
                    let exit = self.ir.create_block();
                    self.ir.ins().jump(head, &[]);
                    self.ir.switch_to_block(head);
                    if let Some(condition) = condition {
                        let enter = self.ir.create_block();
                        let keep_going = self.expr(condition).0;
                        self.ir.ins().brif(keep_going, enter, &[], exit, &[]);
                        self.ir.switch_to_block(enter);
                        if self.optimize_bounds {
                            self.index_bound = IndexBound::from_guard(condition, true);
                        }
                    }
                    let outer = self
                        .loop_head_exit
                        .replace((head, exit, self.owned.len(), false));
                    if self.statements(body) {
                        self.ir.ins().jump(head, &[]);
                    }
                    let (_, _, _, breaks) =
                        std::mem::replace(&mut self.loop_head_exit, outer).unwrap();
                    self.index_bound = None;
                    if condition.is_none() && !breaks {
                        return false;
                    }
                    self.ir.switch_to_block(exit);
                }
                StmtKind::Break | StmtKind::Continue => {
                    let (head, exit, depth, breaks) =
                        self.loop_head_exit.as_mut().expect("checked loop control");
                    let target = if matches!(stmt.kind, StmtKind::Break) {
                        *breaks = true;
                        *exit
                    } else {
                        *head
                    };
                    let depth = *depth;
                    self.release_since(depth);
                    self.ir.ins().jump(target, &[]);
                    return false;
                }
            }
        }
        true
    }

    fn release_buffer(&mut self, buffer: OwnedBuffer) {
        let pointer = self.ir.use_var(buffer.pointer);
        let handle = self.module.declare_func_in_func(self.release, self.ir.func);
        self.ir.ins().call(handle, &[pointer, buffer.length]);
    }

    fn release_since(&mut self, depth: usize) {
        for index in (depth..self.owned.len()).rev() {
            self.release_buffer(self.owned[index]);
        }
    }

    fn return_value(&mut self, value: IrValue, ty: Type) {
        self.release_since(0);
        if let Some(exit) = self.postcondition_exit {
            self.ir.ins().jump(exit, &[value.into()]);
        } else if matches!(ty, Type::Struct(_)) {
            let struct_id = match ty {
                Type::Struct(id) => id,
                _ => unreachable!("return_value with non-struct Type::Struct"),
            };
            let packing = self
                .struct_layouts
                .get(struct_id as usize)
                .and_then(|o| o.as_ref())
                .map(|l| l.packing())
                .unwrap_or(StructPacking::None);
            match packing {
                StructPacking::Packed8 => {
                    self.ir.ins().return_(&[value]);
                }
                StructPacking::None => {
                    let target = self.return_storage.expect("struct result storage");
                    self.store_value(target, value, ty, 0);
                    self.ir.ins().return_(&[]);
                }
            }
        } else if matches!(ty, Type::Enum(_)) {
            let (payload, tag) = self.ir.ins().isplit(value);
            self.ir.ins().return_(&[payload, tag]);
        } else {
            self.ir.ins().return_(&[value]);
        }
    }

    fn expr(&mut self, expression: &Expr) -> (IrValue, Type) {
        let span = expression.span;
        match &expression.kind {
            ExprKind::Const { value } => {
                if let Value::Enum { ty, tag, payload } = value {
                    let payload_bits = match payload {
                        Some(inner) => match inner.as_ref() {
                            Value::Int(_, bits) => *bits as i64,
                            Value::Bool(b) => i64::from(*b),
                            Value::Unit => 0,
                            _ => unreachable!("non-scalar enum payload in const"),
                        },
                        None => 0,
                    };
                    let payload = self.ir.ins().iconst(types::I64, payload_bits);
                    let tag = self.ir.ins().iconst(types::I64, i64::from(*tag));
                    return (self.ir.ins().iconcat(payload, tag), Type::Enum(*ty));
                }
                let bits = match value {
                    Value::Unit => 0,
                    Value::Bool(x) => i64::from(*x),
                    Value::F32(_) | Value::F64(_) => unreachable!("floats use shared IR"),
                    Value::Int(_, x) => *x as i64,
                    Value::Enum { .. } | Value::Struct { .. } | Value::Boxed(..) => {
                        unreachable!("checked constant")
                    }
                };
                (self.ir.ins().iconst(ir_type(value.ty()), bits), value.ty())
            }
            ExprKind::Local { slot } => {
                let (var, ty, _packing) = self.locals[*slot];
                (self.ir.use_var(var), ty)
            }
            ExprKind::Element { array, index } => {
                let (address, ty) = self.element_address(*array, index, span);
                let value = self.load_value(address, ty, 0);
                if let Type::Struct(id) = ty
                    && self.struct_layouts[id as usize].is_none()
                {
                    // Later arguments can mutate the array after this value has been read.
                    let snapshot = self.temporary(ty);
                    self.copy_struct(snapshot, value, id);
                    (snapshot, ty)
                } else {
                    (value, ty)
                }
            }
            ExprKind::LoadWord {
                array,
                index,
                word,
                order,
            } => {
                let address = self.word_address(*array, index, *word, span);
                let value = self
                    .ir
                    .ins()
                    .load(ir_type(*word), ir::MemFlagsData::new(), address, 0);
                (self.endian_word(value, *order), *word)
            }
            ExprKind::StreamIo {
                stream,
                buffer,
                result,
            } => {
                let window = self.borrow_address(buffer);
                let arguments = [window.address, window.length];
                let function = self.streams[*stream as usize].expect("checked stream import");
                let handle = self.module.declare_func_in_func(function, self.ir.func);
                let call = self.ir.ins().call(handle, &arguments);
                let results = self.ir.inst_results(call);
                let (payload, tag) = (results[0], results[1]);
                (self.ir.ins().iconcat(payload, tag), Type::Enum(*result))
            }
            ExprKind::Application { .. } => unreachable!("application builds use shared IR"),
            ExprKind::Struct { ty, fields } => {
                let struct_id = *ty;
                let ty = Type::Struct(struct_id);
                let packing = self
                    .struct_layouts
                    .get(struct_id as usize)
                    .and_then(|o| o.as_ref().map(|l| l.packing()))
                    .unwrap_or(StructPacking::None);
                match packing {
                    StructPacking::Packed8 => {
                        let info = self.struct_layouts[struct_id as usize]
                            .as_ref()
                            .unwrap()
                            .clone();
                        // values indexed by leaf-field position in layout info
                        let mut values =
                            vec![self.ir.ins().iconst(types::I64, 0); info.fields.len()];
                        for (field, expr) in fields {
                            let path = vec![*field];
                            let field_index = info
                                .fields
                                .iter()
                                .position(|(p, _, _)| *p == path)
                                .expect("field path not found in packed layout");
                            let (_, field_ty, _) = info.fields[field_index];
                            let value = self.expr(expr).0;
                            let value = if ir_type(field_ty) == types::I64 {
                                value
                            } else {
                                self.ir.ins().uextend(types::I64, value)
                            };
                            values[field_index] = value;
                        }
                        let packed = info.pack_values(&mut self.ir, &values);
                        (packed, ty)
                    }
                    StructPacking::None => {
                        let address = self.temporary(ty);
                        for (field, expr) in fields {
                            let (offset, field_ty) = self.field_layout(ty, &[*field]);
                            let value = self.expr(expr).0;
                            self.store_value(address, value, field_ty, offset);
                        }
                        (address, ty)
                    }
                }
            }
            ExprKind::TakeField { .. } | ExprKind::ExchangeField { .. } => {
                unreachable!("field transfers use shared IR")
            }
            ExprKind::Field { base, field } => {
                let (base_value, base_ty) = self.expr(base);
                match base_ty {
                    Type::Struct(struct_id) => {
                        let packing = self
                            .struct_layouts
                            .get(struct_id as usize)
                            .and_then(|o| o.as_ref())
                            .map(|l| l.packing())
                            .unwrap_or(StructPacking::None);
                        match packing {
                            StructPacking::Packed8 => {
                                let info = self.struct_layouts[struct_id as usize]
                                    .as_ref()
                                    .unwrap()
                                    .clone();
                                let (_bit_offset, field_ty) =
                                    self.packed_field_info(struct_id, &[*field]);
                                // Find the field index in info.fields for this path
                                let field_index = info
                                    .fields
                                    .iter()
                                    .position(|(p, _, _)| p == &[*field])
                                    .expect("field path not found in packed layout");
                                (
                                    info.extract_field(&mut self.ir, base_value, field_index),
                                    field_ty,
                                )
                            }
                            _ => {
                                let (offset, field_ty) = self.field_layout(base_ty, &[*field]);
                                let value = self.load_value(base_value, field_ty, offset);
                                (value, field_ty)
                            }
                        }
                    }
                    _ => {
                        let (offset, field_ty) = self.field_layout(base_ty, &[*field]);
                        let value = self.load_value(base_value, field_ty, offset);
                        (value, field_ty)
                    }
                }
            }
            ExprKind::Match {
                input,
                arms,
                result,
            } => {
                let (value, ty) = self.expr(input);
                let (payload, branches) = self.dispatch(value, ty, arms);
                let join = self.ir.create_block();
                let output = self.ir.append_block_param(join, ir_type(*result));
                for (arm, block) in arms.iter().zip(branches) {
                    self.ir.switch_to_block(block);
                    self.bind_payload(arm.bind, payload);
                    let value = self.expr(&arm.body).0;
                    self.ir.ins().jump(join, &[value.into()]);
                }
                self.ir.switch_to_block(join);
                (output, *result)
            }
            ExprKind::If {
                condition,
                then_value,
                else_value,
                result,
            } => {
                let (condition, _) = self.expr(condition);
                let yes = self.ir.create_block();
                let no = self.ir.create_block();
                let join = self.ir.create_block();
                let output = self.ir.append_block_param(join, ir_type(*result));
                self.ir.ins().brif(condition, yes, &[], no, &[]);
                for (block, arm) in [(yes, then_value), (no, else_value)] {
                    self.ir.switch_to_block(block);
                    let (value, _) = self.expr(arm);
                    self.ir.ins().jump(join, &[value.into()]);
                }
                self.ir.switch_to_block(join);
                (output, *result)
            }
            ExprKind::Propagate {
                input,
                success,
                return_enum,
            } => {
                let value = self.expr(input).0;
                let (payload, tag) = self.ir.ins().isplit(value);
                let ok = self.ir.ins().icmp_imm_s(IntCC::Equal, tag, 0);
                let resume = self.ir.create_block();
                let exit = self.ir.create_block();
                self.ir.ins().brif(ok, resume, &[], exit, &[]);
                self.ir.switch_to_block(exit);
                self.return_value(value, Type::Enum(*return_enum));
                self.ir.switch_to_block(resume);
                (self.unpack_payload(payload, *success), *success)
            }
            ExprKind::Variant { ty, tag, payload } => {
                let low = if let Some(value) = payload {
                    let (value, ty) = self.expr(value);
                    match ty {
                        Type::Enum(_) => self.ir.ins().isplit(value).1,
                        ty if ir_type(ty) == types::I64 => value,
                        _ => self.ir.ins().uextend(types::I64, value),
                    }
                } else {
                    self.ir.ins().iconst(types::I64, 0)
                };
                let high = self.ir.ins().iconst(types::I64, i64::from(*tag));
                (self.ir.ins().iconcat(low, high), Type::Enum(*ty))
            }
            ExprKind::ArrayEqual { left, right } => (self.array_equal(*left, *right), Type::Bool),
            ExprKind::ViewLength { view } => {
                (self.views[*view].expect("checked view").length, Type::Usize)
            }
            ExprKind::Call {
                function,
                arguments,
            } => {
                let ty = self.program.functions[*function].result;
                let struct_id = match ty {
                    Type::Struct(id) => id,
                    _ => 0,
                };
                let packing = self
                    .struct_layouts
                    .get(struct_id as usize)
                    .and_then(|o| o.as_ref().map(|l| l.packing()))
                    .unwrap_or(StructPacking::None);
                let is_packed_return =
                    matches!(ty, Type::Struct(_)) && matches!(packing, StructPacking::Packed8);
                let destination = (!is_packed_return && matches!(ty, Type::Struct(_)))
                    .then(|| self.temporary(ty));
                let mut args =
                    Vec::with_capacity(arguments.len() + usize::from(destination.is_some()));
                args.extend(destination);
                for arg in arguments {
                    match arg {
                        Argument::Scalar(expr) => {
                            let (value, ty) = self.expr(expr);
                            if matches!(ty, Type::Enum(_)) {
                                let (payload, tag) = self.ir.ins().isplit(value);
                                args.extend([payload, tag]);
                            } else {
                                args.push(value);
                            }
                        }
                        Argument::Borrow { borrow } => {
                            let window = self.borrow_address(borrow);
                            args.extend([window.address, window.length]);
                        }
                        Argument::Stream { .. } => {}
                    }
                }
                let handle = self
                    .module
                    .declare_func_in_func(self.ids[*function], self.ir.func);
                let call = self.ir.ins().call(handle, &args);
                if is_packed_return {
                    let results = self.ir.inst_results(call);
                    return (results[0], ty);
                }
                if let Some(destination) = destination {
                    return (destination, ty);
                }
                let results = self.ir.inst_results(call);
                let value = if matches!(ty, Type::Enum(_)) {
                    let (payload, tag) = (results[0], results[1]);
                    self.ir.ins().iconcat(payload, tag)
                } else {
                    results[0]
                };
                (value, ty)
            }
            ExprKind::Cast {
                target,
                input,
                mode,
            } => {
                let (value, src) = self.expr(input);
                let value = match mode {
                    CastMode::Checked => self.cast(value, src, *target, span),
                    CastMode::Truncate => self.ir.ins().ireduce(ir_type(*target), value),
                    CastMode::BitPreserve => value,
                };
                (value, *target)
            }
            ExprKind::Unary { operator, input } => {
                let (value, ty) = self.expr(input);
                let result = match operator {
                    Unary::Sqrt => unreachable!("floats use shared IR"),
                    Unary::Not => self.ir.ins().icmp_imm_s(IntCC::Equal, value, 0),
                    Unary::BitNot => self.ir.ins().bnot(value),
                    Unary::PopCount => self.ir.ins().popcnt(value),
                    Unary::Neg | Unary::Abs => {
                        let zero = self.ir.ins().iconst(ir_type(ty), 0);
                        let negative = self.checked(Binary::Sub, zero, value, ty, span);
                        if *operator == Unary::Abs {
                            let below_zero =
                                self.ir.ins().icmp_imm_s(IntCC::SignedLessThan, value, 0);
                            self.ir.ins().select(below_zero, negative, value)
                        } else {
                            negative
                        }
                    }
                };
                (result, ty)
            }
            ExprKind::Binary {
                operator,
                left,
                right,
            } => {
                let (a, ty) = self.expr(left);
                if matches!(operator, Binary::And | Binary::Or) {
                    return (self.lazy(*operator, a, right), Type::Bool);
                }
                let b = self.expr(right).0;
                self.binary(*operator, a, b, ty, span)
            }
        }
    }

    fn dispatch<T>(
        &mut self,
        value: IrValue,
        ty: Type,
        arms: &[MatchArm<T>],
    ) -> (IrValue, Vec<Block>) {
        let is_enum = matches!(ty, Type::Enum(_));
        let (payload, tag) = if is_enum {
            self.ir.ins().isplit(value)
        } else {
            (value, value)
        };
        if is_enum && arms.iter().any(|arm| arm.literal.is_some()) {
            let branches: Vec<_> = arms.iter().map(|_| self.ir.create_block()).collect();
            for (arm, &branch) in arms[..arms.len() - 1].iter().zip(&branches) {
                let variant = arm.tag.expect("checked arm order");
                let mut matched = self
                    .ir
                    .ins()
                    .icmp_imm_s(IntCC::Equal, tag, i64::from(variant));
                if let Some(bits) = arm.literal {
                    let equal = self.ir.ins().icmp_imm_s(IntCC::Equal, payload, bits as i64);
                    matched = self.ir.ins().band(matched, equal);
                }
                let next = self.ir.create_block();
                self.ir.ins().brif(matched, branch, &[], next, &[]);
                self.ir.switch_to_block(next);
            }
            self.ir
                .ins()
                .jump(*branches.last().expect("checked match"), &[]);
            return (payload, branches);
        }
        let mut switch = Switch::new();
        let mut default = None;
        let branches = arms
            .iter()
            .map(|arm| {
                let block = self.ir.create_block();
                let key = if is_enum {
                    arm.tag.map(u128::from)
                } else {
                    arm.literal.map(u128::from)
                };
                if let Some(key) = key {
                    switch.set_entry(key, block);
                } else {
                    default = Some(block);
                }
                block
            })
            .collect();
        let fallback = default.unwrap_or_else(|| self.ir.create_block());
        switch.emit(&mut self.ir, tag, fallback);
        if default.is_none() {
            self.ir.switch_to_block(fallback);
            self.ir.ins().trap(TrapCode::unwrap_user(2));
        }
        (payload, branches)
    }

    fn bind_payload(&mut self, bind: Option<usize>, payload: IrValue) {
        if let Some(slot) = bind {
            let (variable, ty, _packing) = self.locals[slot];
            let value = self.unpack_payload(payload, ty);
            self.ir.def_var(variable, value);
        }
    }

    fn unpack_payload(&mut self, payload: IrValue, ty: Type) -> IrValue {
        match ty {
            Type::Enum(_) => {
                let empty = self.ir.ins().iconst(types::I64, 0);
                self.ir.ins().iconcat(empty, payload)
            }
            ty if ir_type(ty) == types::I64 => payload,
            _ => self.ir.ins().ireduce(ir_type(ty), payload),
        }
    }

    fn lazy(&mut self, operator: Binary, left: IrValue, right: &Expr) -> IrValue {
        let rhs = self.ir.create_block();
        let join = self.ir.create_block();
        let result = self.ir.append_block_param(join, types::I8);
        let early = [left.into()];
        if operator == Binary::And {
            self.ir.ins().brif(left, rhs, &[], join, &early);
        } else {
            self.ir.ins().brif(left, join, &early, rhs, &[]);
        }
        self.ir.switch_to_block(rhs);
        let right = self.expr(right).0;
        self.ir.ins().jump(join, &[right.into()]);
        self.ir.switch_to_block(join);
        result
    }

    fn binary(
        &mut self,
        op: Binary,
        a: IrValue,
        b: IrValue,
        ty: Type,
        span: Span,
    ) -> (IrValue, Type) {
        use Binary::*;
        let order = match op {
            Eq => Some(IntCC::Equal),
            Ne => Some(IntCC::NotEqual),
            Lt if ty.signed() => Some(IntCC::SignedLessThan),
            Le if ty.signed() => Some(IntCC::SignedLessThanOrEqual),
            Gt if ty.signed() => Some(IntCC::SignedGreaterThan),
            Ge if ty.signed() => Some(IntCC::SignedGreaterThanOrEqual),
            Lt => Some(IntCC::UnsignedLessThan),
            Le => Some(IntCC::UnsignedLessThanOrEqual),
            Gt => Some(IntCC::UnsignedGreaterThan),
            Ge => Some(IntCC::UnsignedGreaterThanOrEqual),
            _ => None,
        };
        if matches!(ty, Type::Enum(_)) {
            let (low_a, high_a) = self.ir.ins().isplit(a);
            let (low_b, high_b) = self.ir.ins().isplit(b);
            let low_eq = self.ir.ins().icmp(IntCC::Equal, low_a, low_b);
            let high_eq = self.ir.ins().icmp(IntCC::Equal, high_a, high_b);
            let equal = self.ir.ins().band(low_eq, high_eq);
            let value = if op == Binary::Ne {
                self.ir.ins().icmp_imm_s(IntCC::Equal, equal, 0)
            } else {
                equal
            };
            return (value, Type::Bool);
        }
        if let Some(condition) = order {
            return (self.ir.ins().icmp(condition, a, b), Type::Bool);
        }
        let result = match op {
            Add | Sub | Mul => self.checked(op, a, b, ty, span),
            WrappingAdd => self.ir.ins().iadd(a, b),
            WrappingSub => self.ir.ins().isub(a, b),
            WrappingMul => self.ir.ins().imul(a, b),
            SaturatingAdd | SaturatingSub => self.saturating(op, a, b, ty),
            Min | Max => {
                let condition = match (op == Min, ty.signed()) {
                    (true, true) => IntCC::SignedLessThan,
                    (false, true) => IntCC::SignedGreaterThan,
                    (true, false) => IntCC::UnsignedLessThan,
                    (false, false) => IntCC::UnsignedGreaterThan,
                };
                let first = self.ir.ins().icmp(condition, a, b);
                self.ir.ins().select(first, a, b)
            }
            BitAnd => self.ir.ins().band(a, b),
            BitOr => self.ir.ins().bor(a, b),
            BitXor => self.ir.ins().bxor(a, b),
            RotateLeft | RotateRight => {
                let b = if ty.width() == Some(64) {
                    b
                } else {
                    self.ir.ins().ireduce(ir_type(ty), b)
                };
                if op == RotateLeft {
                    self.ir.ins().rotl(a, b)
                } else {
                    self.ir.ins().rotr(a, b)
                }
            }
            Shl | Shr => {
                let width = ty.width().expect("checked integer");
                let bad = self.ir.ins().icmp_imm_u(
                    IntCC::UnsignedGreaterThanOrEqual,
                    b,
                    i64::from(width),
                );
                self.guard(bad, Trap::ShiftOutOfRange, span);
                let b = if width == 64 {
                    b
                } else {
                    self.ir.ins().ireduce(ir_type(ty), b)
                };
                match op {
                    Shl => self.ir.ins().ishl(a, b),
                    _ if ty.signed() => self.ir.ins().sshr(a, b),
                    _ => self.ir.ins().ushr(a, b),
                }
            }
            Div | Rem => {
                let zero = self.ir.ins().icmp_imm_s(IntCC::Equal, b, 0);
                self.guard(zero, Trap::DivisionByZero, span);
                if ty.signed() {
                    let min = i64::MIN >> (64 - ty.width().expect("checked integer"));
                    let at_min = self.ir.ins().icmp_imm_s(IntCC::Equal, a, min);
                    let neg_one = self.ir.ins().icmp_imm_s(IntCC::Equal, b, -1);
                    let bad = self.ir.ins().band(at_min, neg_one);
                    self.guard(bad, Trap::ArithmeticOverflow, span);
                }
                match (op, ty.signed()) {
                    (Div, true) => self.ir.ins().sdiv(a, b),
                    (Div, false) => self.ir.ins().udiv(a, b),
                    (_, true) => self.ir.ins().srem(a, b),
                    _ => self.ir.ins().urem(a, b),
                }
            }
            _ => unreachable!("operator lowered before native integer dispatch"),
        };
        (result, ty)
    }

    fn checked(&mut self, op: Binary, a: IrValue, b: IrValue, ty: Type, span: Span) -> IrValue {
        let (value, overflow) = self.overflowing(op, a, b, ty);
        self.guard(overflow, Trap::ArithmeticOverflow, span);
        value
    }

    fn overflowing(&mut self, op: Binary, a: IrValue, b: IrValue, ty: Type) -> (IrValue, IrValue) {
        match (op, ty.signed()) {
            (Binary::Add, true) => self.ir.ins().sadd_overflow(a, b),
            (Binary::Add, false) => self.ir.ins().uadd_overflow(a, b),
            (Binary::Sub, true) => self.ir.ins().ssub_overflow(a, b),
            (Binary::Sub, false) => self.ir.ins().usub_overflow(a, b),
            (Binary::Mul, true) => self.ir.ins().smul_overflow(a, b),
            (Binary::Mul, false) => self.ir.ins().umul_overflow(a, b),
            _ => unreachable!("checked arithmetic operator"),
        }
    }

    fn saturating(&mut self, op: Binary, a: IrValue, b: IrValue, ty: Type) -> IrValue {
        let ordinary = if op == Binary::SaturatingAdd {
            Binary::Add
        } else {
            Binary::Sub
        };
        let (value, overflow) = self.overflowing(ordinary, a, b, ty);
        let ir_ty = ir_type(ty);
        let width = ty.width().expect("checked integer");
        let endpoint = if ty.signed() {
            let negative = self.ir.ins().icmp_imm_s(IntCC::SignedLessThan, a, 0);
            let min = self.ir.ins().iconst(ir_ty, i64::MIN >> (64 - width));
            let max = self.ir.ins().iconst(ir_ty, i64::MAX >> (64 - width));
            self.ir.ins().select(negative, min, max)
        } else {
            self.ir
                .ins()
                .iconst(ir_ty, if ordinary == Binary::Add { -1 } else { 0 })
        };
        self.ir.ins().select(overflow, endpoint, value)
    }

    fn cast(&mut self, value: IrValue, src: Type, dst: Type, span: Span) -> IrValue {
        let src_bits = src.width().expect("checked integer");
        let dst_bits = dst.width().expect("checked integer");
        let src_magnitude = src_bits - u32::from(src.signed());
        let dst_magnitude = dst_bits - u32::from(dst.signed());
        if src.signed() && (!dst.signed() || dst_bits < src_bits) {
            let min = if dst.signed() {
                i64::MIN >> (64 - dst_bits)
            } else {
                0
            };
            let under = self.ir.ins().icmp_imm_s(IntCC::SignedLessThan, value, min);
            self.guard(under, Trap::ConversionOutOfRange, span);
        }
        if dst_magnitude < src_magnitude {
            let max = (u64::MAX >> (64 - dst_magnitude)) as i64;
            let cc = if src.signed() {
                IntCC::SignedGreaterThan
            } else {
                IntCC::UnsignedGreaterThan
            };
            let over = self.ir.ins().icmp_imm_s(cc, value, max);
            self.guard(over, Trap::ConversionOutOfRange, span);
        }
        if dst_bits < src_bits {
            self.ir.ins().ireduce(ir_type(dst), value)
        } else if dst_bits == src_bits {
            value
        } else if src.signed() {
            self.ir.ins().sextend(ir_type(dst), value)
        } else {
            self.ir.ins().uextend(ir_type(dst), value)
        }
    }

    fn fill_array(&mut self, array: usize, value: IrValue) {
        let ty = self.arrays[array].1;
        if ty.length == 0 {
            return;
        }
        let (base, limit, _) = self.array_address(ArrayBase::Local(array));
        let head = self.ir.create_block();
        let done = self.ir.create_block();
        let index = self.ir.append_block_param(head, types::I64);
        let zero = self.ir.ins().iconst(types::I64, 0);
        self.ir.ins().jump(head, &[zero.into()]);
        self.ir.switch_to_block(head);
        let offset = self
            .ir
            .ins()
            .imul_imm_u(index, i64::from(self.program.layout(ty.element).size));
        let address = self.ir.ins().iadd(base, offset);
        self.store_value(address, value, ty.element, 0);
        let next = self.ir.ins().iadd_imm_u(index, 1);
        let complete = self.ir.ins().icmp(IntCC::Equal, next, limit);
        self.ir
            .ins()
            .brif(complete, done, &[], head, &[next.into()]);
        self.ir.switch_to_block(done);
    }

    fn init_bytes(&mut self, array: usize, bytes: &[u8]) {
        let (slot, _) = self.arrays[array];
        // Inline short literals. Larger literals pay for one fixed-size loop.
        let prefix = if bytes.len() > 32 {
            bytes.len() / 8 * 8
        } else {
            0
        };
        if prefix != 0 {
            self.copy_byte_data(slot, &bytes[..prefix]);
        }
        let mut remaining = &bytes[prefix..];
        let mut offset = prefix as i32;
        for (ty, width) in [
            (types::I64, 8),
            (types::I32, 4),
            (types::I16, 2),
            (types::I8, 1),
        ] {
            while let Some((word, rest)) = remaining.split_at_checked(width) {
                let mut immediate = [0; 8];
                immediate[..width].copy_from_slice(word);
                let value = self.ir.ins().iconst(ty, i64::from_le_bytes(immediate));
                self.ir.ins().stack_store(types::I64, value, slot, offset);
                remaining = rest;
                offset += width as i32;
            }
        }
    }

    fn copy_byte_data(&mut self, slot: ir::StackSlot, bytes: &[u8]) {
        let data = self
            .module
            .declare_anonymous_data(false, false)
            .expect("fresh anonymous constant data");
        let mut description = DataDescription::new();
        description.define(bytes.into());
        self.module
            .define_data(data, &description)
            .expect("fresh anonymous constant data definition");
        let global = self.module.declare_data_in_func(data, self.ir.func);
        let source = self.ir.ins().symbol_value(types::I64, global);
        let target = self.ir.ins().stack_addr(types::I64, slot, 0);
        let head = self.ir.create_block();
        let done = self.ir.create_block();
        let offset = self.ir.append_block_param(head, types::I64);
        let zero = self.ir.ins().iconst(types::I64, 0);
        self.ir.ins().jump(head, &[zero.into()]);
        self.ir.switch_to_block(head);
        let flags = ir::MemFlagsData::new();
        let from = self.ir.ins().iadd(source, offset);
        let word = self.ir.ins().load(types::I64, flags, from, 0);
        let to = self.ir.ins().iadd(target, offset);
        self.ir.ins().store(flags, word, to, 0);
        let next = self.ir.ins().iadd_imm_u(offset, 8);
        let complete = self
            .ir
            .ins()
            .icmp_imm_u(IntCC::Equal, next, bytes.len() as i64);
        self.ir
            .ins()
            .brif(complete, done, &[], head, &[next.into()]);
        self.ir.switch_to_block(done);
    }

    fn array_equal(&mut self, left: usize, right: usize) -> IrValue {
        let ty = self.arrays[left].1;
        let yes = self.ir.ins().iconst(types::I8, 1);
        if ty.length == 0 || left == right {
            return yes;
        }
        let no = self.ir.ins().iconst(types::I8, 0);
        let (a, limit, _) = self.array_address(ArrayBase::Local(left));
        let (b, _, _) = self.array_address(ArrayBase::Local(right));
        let head = self.ir.create_block();
        let advance = self.ir.create_block();
        let done = self.ir.create_block();
        let index = self.ir.append_block_param(head, types::I64);
        let result = self.ir.append_block_param(done, types::I8);
        let zero = self.ir.ins().iconst(types::I64, 0);
        self.ir.ins().jump(head, &[zero.into()]);
        self.ir.switch_to_block(head);
        let offset = self
            .ir
            .ins()
            .imul_imm_u(index, i64::from(self.program.layout(ty.element).size));
        let left = self.ir.ins().iadd(a, offset);
        let right = self.ir.ins().iadd(b, offset);
        let flags = ir::MemFlagsData::new();
        let a = self.ir.ins().load(ir_type(ty.element), flags, left, 0);
        let b = self.ir.ins().load(ir_type(ty.element), flags, right, 0);
        let same = self.ir.ins().icmp(IntCC::Equal, a, b);
        self.ir.ins().brif(same, advance, &[], done, &[no.into()]);
        self.ir.switch_to_block(advance);
        let next = self.ir.ins().iadd_imm_u(index, 1);
        let complete = self.ir.ins().icmp(IntCC::Equal, next, limit);
        self.ir
            .ins()
            .brif(complete, done, &[yes.into()], head, &[next.into()]);
        self.ir.switch_to_block(done);
        result
    }

    fn array_address(&mut self, array: ArrayBase) -> (IrValue, IrValue, Type) {
        match array {
            ArrayBase::Local(slot) => {
                let (slot, ty) = self.arrays[slot];
                let address = self.ir.ins().stack_addr(types::I64, slot, 0);
                let length = self.ir.ins().iconst(types::I64, i64::from(ty.length));
                (address, length, ty.element)
            }
            ArrayBase::View { slot } => {
                let view = self.views[slot].expect("checked view");
                (view.address, view.length, view.element)
            }
        }
    }

    fn split_view(&mut self, parent: &Borrow, at: &Expr, [left, right]: [usize; 2], span: Span) {
        let parent = self.borrow_address(parent);
        let at = self.expr(at).0;
        let invalid = self
            .ir
            .ins()
            .icmp(IntCC::UnsignedGreaterThan, at, parent.length);
        self.guard(invalid, Trap::IndexOutOfBounds, span);
        let stride = i64::from(self.program.layout(parent.element).size);
        let offset = self.ir.ins().imul_imm_u(at, stride);
        let address = self.ir.ins().iadd(parent.address, offset);
        let length = self.ir.ins().isub(parent.length, at);
        self.views
            .resize(self.views.len().max(left.max(right) + 1), None);
        self.views[left] = Some(View {
            length: at,
            ..parent
        });
        self.views[right] = Some(View {
            address,
            length,
            ..parent
        });
    }

    fn borrow_address(&mut self, borrow: &Borrow) -> View {
        let Some(range) = &borrow.range else {
            let (address, length, element) = self.array_address(borrow.base);
            return View {
                address,
                length,
                element,
            };
        };
        let start = self.expr(&range.start).0;
        let end = self.expr(&range.end).0;
        let (base, length, element) = self.array_address(borrow.base);
        let reversed = self.ir.ins().icmp(IntCC::UnsignedGreaterThan, start, end);
        let beyond = self.ir.ins().icmp(IntCC::UnsignedGreaterThan, end, length);
        let invalid = self.ir.ins().bor(reversed, beyond);
        self.guard(invalid, Trap::IndexOutOfBounds, borrow.span);
        let stride = i64::from(self.program.layout(element).size);
        let offset = self.ir.ins().imul_imm_u(start, stride);
        let address = self.ir.ins().iadd(base, offset);
        let length = self.ir.ins().isub(end, start);
        View {
            address,
            length,
            element,
        }
    }

    fn element_address(&mut self, array: ArrayBase, index: &Expr, span: Span) -> (IrValue, Type) {
        let proven = self.index_bound.is_some_and(|bound| {
            matches!(index.kind, ExprKind::Local { slot } if slot == bound.local)
                && match (bound.limit, array) {
                    (IndexLimit::View(checked), ArrayBase::View { slot }) => checked == slot,
                    (IndexLimit::Constant(limit), ArrayBase::Local(slot)) => {
                        limit <= u64::from(self.arrays[slot].1.length)
                    }
                    _ => false,
                }
        });
        let index = self.expr(index).0;
        let (base, length, element) = self.array_address(array);
        if !proven {
            let outside = self
                .ir
                .ins()
                .icmp(IntCC::UnsignedGreaterThanOrEqual, index, length);
            self.guard(outside, Trap::IndexOutOfBounds, span);
        }
        let stride = i64::from(self.program.layout(element).size);
        let offset = self.ir.ins().imul_imm_u(index, stride);
        (self.ir.ins().iadd(base, offset), element)
    }

    fn word_address(&mut self, array: ArrayBase, index: &Expr, word: Type, span: Span) -> IrValue {
        let index = self.expr(index).0;
        let (address, length, _) = self.array_address(array);
        let width = i64::from(ir_type(word).bytes());
        let too_short = self
            .ir
            .ins()
            .icmp_imm_u(IntCC::UnsignedLessThan, length, width);
        let last = self.ir.ins().iadd_imm_s(length, -width);
        let beyond = self.ir.ins().icmp(IntCC::UnsignedGreaterThan, index, last);
        let outside = self.ir.ins().bor(too_short, beyond);
        self.guard(outside, Trap::IndexOutOfBounds, span);
        self.ir.ins().iadd(address, index)
    }

    fn endian_word(&mut self, value: IrValue, order: ByteOrder) -> IrValue {
        match order {
            ByteOrder::Little => value,
            ByteOrder::Big => self.ir.ins().bswap(value),
        }
    }

    fn temporary(&mut self, ty: Type) -> IrValue {
        let layout = self.program.layout(ty);
        let slot = self.ir.create_sized_stack_slot(ir::StackSlotData::new(
            ir::StackSlotKind::ExplicitSlot,
            layout.size,
            layout.align.trailing_zeros() as u8,
        ));
        self.ir.ins().stack_addr(types::I64, slot, 0)
    }

    fn field_layout(&self, mut ty: Type, fields: &[usize]) -> (i32, Type) {
        let mut offset = 0;
        for &index in fields {
            let Type::Struct(id) = ty else {
                unreachable!("checked field path")
            };
            let field = &self.program.structs[id as usize].fields[index];
            offset += field.offset as i32;
            ty = field.ty;
        }
        (offset, ty)
    }

    /// Given a packed struct type and a field path, return the bit offset and
    /// field type for extracting the field from the packed value.
    fn packed_field_info(&self, struct_id: u32, field_path: &[usize]) -> (u32, Type) {
        let info = self.struct_layouts[struct_id as usize]
            .as_ref()
            .expect("packed struct must have layout info");
        for (path, ty, bit_offset) in &info.fields {
            if path == field_path {
                return (*bit_offset, *ty);
            }
        }
        unreachable!(
            "field path {:?} not found in packed struct layout",
            field_path
        )
    }

    fn packed_width(&self, id: u32) -> Option<ir::Type> {
        self.struct_layouts[id as usize]
            .as_ref()
            .map(|layout| match layout.total_size {
                1 => types::I8,
                2 => types::I16,
                4 => types::I32,
                8 => types::I64,
                _ => unreachable!("checked packed struct size"),
            })
    }

    fn load_value(&mut self, address: IrValue, ty: Type, offset: i32) -> IrValue {
        let flags = ir::MemFlagsData::new();
        if let Type::Struct(id) = ty {
            if let Some(width) = self.packed_width(id) {
                let value = self.ir.ins().load(width, flags, address, offset);
                if width == types::I64 {
                    value
                } else {
                    self.ir.ins().uextend(types::I64, value)
                }
            } else {
                self.ir.ins().iadd_imm_s(address, i64::from(offset))
            }
        } else {
            self.ir.ins().load(ir_type(ty), flags, address, offset)
        }
    }

    fn store_value(&mut self, destination: IrValue, value: IrValue, ty: Type, offset: i32) {
        let flags = ir::MemFlagsData::new();
        if let Type::Struct(id) = ty {
            if let Some(width) = self.packed_width(id) {
                let bits = if width == types::I64 {
                    value
                } else {
                    self.ir.ins().ireduce(width, value)
                };
                self.ir.ins().store(flags, bits, destination, offset);
            } else {
                let target = self.ir.ins().iadd_imm_s(destination, i64::from(offset));
                self.copy_struct(target, value, id);
            }
        } else {
            self.ir.ins().store(flags, value, destination, offset);
        }
    }

    fn copy_struct(&mut self, destination: IrValue, source: IrValue, id: u32) {
        for field in &self.program.structs[id as usize].fields {
            let offset = field.offset as i32;
            let value = self.load_value(source, field.ty, offset);
            self.store_value(destination, value, field.ty, offset);
        }
    }

    fn guard(&mut self, condition: IrValue, kind: Trap, span: Span) {
        let span = span.shifted(self.span_offset);
        let fail = self.ir.create_block();
        let pass = self.ir.create_block();
        self.ir.set_cold_block(fail);
        self.ir.ins().brif(condition, fail, &[], pass, &[]);
        self.ir.switch_to_block(fail);
        let kind = self.ir.ins().iconst(types::I32, kind.code());
        let start = self.ir.ins().iconst(types::I32, i64::from(span.start));
        let end = self.ir.ins().iconst(types::I32, i64::from(span.end));
        self.ir.ins().call(self.trap, &[kind, start, end]);
        self.ir.ins().trap(TrapCode::unwrap_user(1));
        self.ir.switch_to_block(pass);
    }
}

pub(crate) fn ir_type(ty: Type) -> ir::Type {
    if matches!(ty, Type::Enum(_)) {
        return types::I128;
    }
    if matches!(ty, Type::Struct(_) | Type::Boxed(_)) {
        return types::I64;
    }
    match ty.numeric_width().unwrap_or(8) {
        8 => types::I8,
        16 => types::I16,
        32 => types::I32,
        64 => types::I64,
        _ => unreachable!("supported scalar width"),
    }
}
