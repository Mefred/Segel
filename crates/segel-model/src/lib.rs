//! Tree-walking reference evaluator for versioned, checked scalar core fixtures.

use std::{cell::RefCell, collections::HashMap, rc::Rc};

use segel_core::{
    Argument, ArrayBase, ArrayType, Binary, Borrow, ByteOrder, Expr, ExprKind, FORMAT_VERSION,
    IoError, MatchArm, Parameter, Program, Span, Stmt, StmtKind, Stream, StructPlace, Trap, Type,
    Unary, Value, ViewType,
};

mod float;
mod integer;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub fuel: u64,
    pub call_depth: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            fuel: 100_000,
            call_depth: 64,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Trap { kind: Trap, span: Span },
    FuelExhausted,
    CallDepthExceeded,
    EvaluationDepthExceeded,
    UnsupportedVersion(u32),
    InvalidCore(&'static str),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Trap { kind, span } => write!(out, "{kind:?} at {}..{}", span.start, span.end),
            Self::FuelExhausted => out.write_str("model fuel exhausted"),
            Self::CallDepthExceeded => out.write_str("model call depth exceeded"),
            Self::EvaluationDepthExceeded => out.write_str("model evaluation stack limit exceeded"),
            Self::UnsupportedVersion(v) => write!(out, "unsupported core version {v}"),
            Self::InvalidCore(message) => write!(out, "invalid checked core: {message}"),
        }
    }
}

impl std::error::Error for Failure {}

pub fn evaluate(
    program: &Program,
    entry: usize,
    arguments: &[Value],
    limits: Limits,
) -> Result<Value, Failure> {
    if arguments.iter().any(|value| program.needs_drop(value.ty())) {
        return Err(Failure::InvalidCore(
            "a Box cannot be supplied from outside an invocation",
        ));
    }
    let arguments: Vec<_> = arguments.iter().cloned().map(RuntimeArg::Scalar).collect();
    evaluate_with(program, entry, &arguments, limits, None)
}

pub use segel_core::Host;

pub fn evaluate_hosted(
    program: &Program,
    entry: usize,
    streams: &[Stream],
    host: &mut dyn Host,
    limits: Limits,
) -> Result<Value, Failure> {
    let function = program
        .functions
        .get(entry)
        .ok_or(Failure::InvalidCore("unknown entry"))?;
    let arguments = function
        .parameters
        .iter()
        .map(|parameter| match *parameter {
            Parameter::Stream(stream) if streams.contains(&stream) => {
                Ok(RuntimeArg::Stream(stream))
            }
            _ => Err(Failure::InvalidCore(
                "entry argument has no host stream grant",
            )),
        })
        .collect::<Result<Vec<_>, _>>()?;
    evaluate_with(program, entry, &arguments, limits, Some(host))
}

fn evaluate_with(
    program: &Program,
    entry: usize,
    arguments: &[RuntimeArg],
    limits: Limits,
    host: Option<&mut dyn Host>,
) -> Result<Value, Failure> {
    if !(1..=FORMAT_VERSION).contains(&program.version) {
        return Err(Failure::UnsupportedVersion(program.version));
    }
    let mut evaluator = Evaluator {
        program,
        fuel: limits.fuel,
        depth: limits.call_depth.min(128),
        nesting: 0,
        heap_used: 0,
        boxes: HashMap::new(),
        next_box: 1,
        host,
    };
    let value = evaluator.call(entry, arguments)?;
    if program.needs_drop(value.ty()) {
        return Err(Failure::InvalidCore("a Box cannot leave the invocation"));
    }
    Ok(value)
}

struct Evaluator<'p, 'h> {
    program: &'p Program,
    host: Option<&'h mut dyn Host>,
    fuel: u64,
    depth: u32,
    nesting: u16,
    heap_used: u64,
    boxes: HashMap<u64, (segel_core::BoxElement, Memory)>,
    next_box: u64,
}

enum Flow {
    Next,
    Break,
    Continue,
}

enum Stop {
    Fault(Failure),
    Return(Value),
}

impl From<Failure> for Stop {
    fn from(failure: Failure) -> Self {
        Self::Fault(failure)
    }
}

type Evaluation<T> = Result<T, Stop>;

type Memory = Rc<RefCell<Vec<Value>>>;

#[derive(Clone)]
struct View {
    memory: Memory,
    ty: ViewType,
    range: std::ops::Range<usize>,
}

enum RuntimeArg {
    Scalar(Value),
    View(View),
    Stream(Stream),
}

struct Frame<'p> {
    locals: Vec<Option<Value>>,
    types: &'p [Type],
    arrays: Vec<Option<Memory>>,
    views: Vec<View>,
    split_views: HashMap<usize, View>,
    box_loans: Vec<(usize, Vec<usize>, bool)>,
    allocated: HashMap<usize, u64>,
    array_types: &'p [ArrayType],
    streams: [bool; 2],
    io: bool,
    span_offset: i32,
}

impl Frame<'_> {
    fn check_box_loan(&self, slot: usize, path: &[usize], exclusive: bool) -> Result<(), Failure> {
        if self.box_loans.iter().any(|(owner, loan, mutable)| {
            *owner == slot && (exclusive || *mutable) && (path.is_empty() || loan == path)
        }) {
            return Err(Failure::InvalidCore("conflicting Box access"));
        }
        Ok(())
    }

    fn location(&self, span: Span) -> Span {
        span.shifted(self.span_offset)
    }

    fn view(&self, slot: usize) -> Result<&View, Failure> {
        self.views
            .get(slot)
            .or_else(|| self.split_views.get(&slot))
            .ok_or(Failure::InvalidCore("unknown view slot"))
    }
}

fn alloc_failed(span: Span) -> Failure {
    Failure::Trap {
        kind: Trap::IoError(IoError::Other),
        span,
    }
}

fn zero_value(program: &Program, ty: Type) -> Value {
    match ty {
        Type::Unit => Value::Unit,
        Type::Bool => Value::Bool(false),
        Type::Enum(id) => Value::Enum {
            ty: id,
            tag: 0,
            payload: program.enums[id as usize].variants[0]
                .payload
                .map(|ty| Box::new(zero_value(program, ty))),
        },
        Type::Struct(id) => Value::Struct {
            ty: id,
            fields: program.structs[id as usize]
                .fields
                .iter()
                .map(|field| zero_value(program, field.ty))
                .collect(),
        },
        Type::F32 => Value::F32(0),
        Type::F64 => Value::F64(0),
        _ => Value::Int(ty, 0),
    }
}

impl Evaluator<'_, '_> {
    fn is_affine(&self, ty: Type) -> bool {
        match ty {
            Type::Boxed(_) => true,
            Type::Struct(id) => self
                .program
                .structs
                .get(id as usize)
                .is_some_and(|ty| !ty.copyable),
            Type::Enum(id) => self
                .program
                .enums
                .get(id as usize)
                .is_some_and(|ty| !ty.copyable),
            _ => false,
        }
    }

    fn detach_box(&mut self, value: Value) -> Result<(segel_core::BoxElement, Memory), Failure> {
        let Value::Boxed(element, id) = value else {
            return Err(Failure::InvalidCore("expected an owning Box"));
        };
        if !self
            .boxes
            .get(&id)
            .is_some_and(|(actual, _)| *actual == element)
        {
            return Err(Failure::InvalidCore("Box has no live allocation"));
        }
        Ok(self.boxes.remove(&id).expect("checked live allocation"))
    }

    fn drop_box(&mut self, value: Value) -> Result<(), Failure> {
        let (element, memory) = self.detach_box(value)?;
        self.heap_used -= self.box_bytes(element, memory.borrow().len());
        Ok(())
    }

    fn drop_owned(&mut self, value: Value) -> Result<(), Failure> {
        match value {
            Value::Struct { fields, .. } => {
                for field in fields.into_iter().rev() {
                    if self.program.needs_drop(field.ty()) {
                        self.drop_owned(field)?;
                    }
                }
                Ok(())
            }
            Value::Enum { payload, .. } => {
                if let Some(payload) = payload
                    && self.program.needs_drop(payload.ty())
                {
                    self.drop_owned(*payload)?;
                }
                Ok(())
            }
            value => self.drop_box(value),
        }
    }

    fn box_bytes(&self, element: segel_core::BoxElement, length: usize) -> u64 {
        length as u64 * u64::from(self.program.layout(element.ty()).size) + element.header()
    }

    fn run_arm<T, R>(
        &mut self,
        value: Value,
        arms: &[MatchArm<T>],
        frame: &mut Frame<'_>,
        run: impl FnOnce(&mut Self, &T, &mut Frame<'_>) -> Evaluation<R>,
    ) -> Evaluation<R> {
        let (arm, payload) = select_arm(self.program, value, arms)?;
        if let Some(slot) = arm.bind {
            let ty = *frame
                .types
                .get(slot)
                .ok_or(Failure::InvalidCore("unknown match binding slot"))?;
            validate_scalar(&payload, ty)?;
            self.drop_box_slot(frame, slot)?;
            frame.locals[slot] = Some(payload);
        } else if self.program.needs_drop(payload.ty()) {
            self.drop_owned(payload)?;
        }
        let flow = run(self, &arm.body, frame);
        if let Some(slot) = arm.bind {
            self.drop_box_slot(frame, slot)?;
        }
        flow
    }

    fn drop_box_slot(&mut self, frame: &mut Frame<'_>, slot: usize) -> Result<(), Failure> {
        frame.check_box_loan(slot, &[], true)?;
        if frame
            .types
            .get(slot)
            .is_some_and(|&ty| self.program.needs_drop(ty))
            && let Some(value) = frame.locals[slot].take()
        {
            self.drop_owned(value)?;
        }
        Ok(())
    }

    fn tick(&mut self) -> Result<(), Failure> {
        self.fuel = self.fuel.checked_sub(1).ok_or(Failure::FuelExhausted)?;
        Ok(())
    }

    fn allocate(
        &mut self,
        frame: &mut Frame<'_>,
        count: usize,
        element: Type,
        view: usize,
    ) -> Evaluation<bool> {
        let layout = segel_core::zeroed_storage_layout(
            element,
            |id| self.program.structs.get(id as usize),
            |id| {
                Some((
                    self.program.enums.get(id as usize)?,
                    self.program.layout(Type::Enum(id)),
                ))
            },
        )
        .ok_or(Failure::InvalidCore("invalid allocation element type"))?;
        if count > self.program.heap_limit() / layout.size as usize {
            return Ok(false);
        }
        let bytes = (count * layout.size as usize) as u64;
        let budget = self.program.heap_budget.unwrap_or(u64::MAX);
        if bytes > budget - self.heap_used {
            return Ok(false);
        }
        if frame.views.get(view).is_some() || frame.split_views.contains_key(&view) {
            return Err(Failure::InvalidCore("allocation reuses a live view slot").into());
        }
        let mut elements = Vec::new();
        if elements.try_reserve_exact(count).is_err() {
            return Ok(false);
        }
        elements.resize(count, zero_value(self.program, element));
        self.heap_used += bytes;
        frame.allocated.insert(view, bytes);
        frame.split_views.insert(
            view,
            View {
                memory: Rc::new(RefCell::new(elements)),
                range: 0..count,
                ty: ViewType {
                    nominal: None,
                    element,
                    mutable: true,
                },
            },
        );
        Ok(true)
    }

    fn release_allocation(&mut self, frame: &mut Frame<'_>, view: usize) -> bool {
        let Some(bytes) = frame.allocated.remove(&view) else {
            return false;
        };
        self.heap_used -= bytes;
        frame.split_views.remove(&view);
        true
    }

    fn call(&mut self, id: usize, args: &[RuntimeArg]) -> Result<Value, Failure> {
        self.tick()?;
        let fun = self
            .program
            .functions
            .get(id)
            .ok_or(Failure::InvalidCore("unknown function index"))?;
        if fun.parameters.len() != args.len() {
            return Err(Failure::InvalidCore("wrong number of call arguments"));
        }
        let mut frame = Frame {
            locals: vec![None; fun.locals.len()],
            types: &fun.locals,
            arrays: vec![None; fun.arrays.len()],
            array_types: &fun.arrays,
            views: Vec::new(),
            split_views: HashMap::new(),
            box_loans: Vec::new(),
            allocated: HashMap::new(),
            streams: [false; 2],
            io: fun.io,
            span_offset: fun.span_offset.unwrap_or_default(),
        };
        let mut scalar_slot = 0;
        for (arg, parameter) in args.iter().zip(&fun.parameters) {
            match (arg, *parameter) {
                (RuntimeArg::Scalar(value), Parameter::Scalar(ty)) => {
                    if frame.types.get(scalar_slot) != Some(&ty) {
                        return Err(Failure::InvalidCore(
                            "parameters disagree with the scalar frame",
                        ));
                    }
                    validate(self.program, value, ty, 0)?;
                    frame.locals[scalar_slot] = Some(value.clone());
                    scalar_slot += 1;
                }
                (RuntimeArg::View(view), Parameter::View(ty)) if view.ty == ty.storage() => {
                    if frame.views.iter().any(|other| {
                        Rc::ptr_eq(&view.memory, &other.memory)
                            && (ty.mutable || other.ty.mutable)
                            && !view.range.is_empty()
                            && !other.range.is_empty()
                            && view.range.start < other.range.end
                            && other.range.start < view.range.end
                    }) {
                        return Err(Failure::InvalidCore(
                            "overlapping call views include an exclusive view",
                        ));
                    }
                    frame.views.push(view.clone());
                }
                (RuntimeArg::Stream(actual), Parameter::Stream(stream)) if *actual == stream => {
                    if std::mem::replace(&mut frame.streams[stream as usize], true) {
                        return Err(Failure::InvalidCore(
                            "duplicate stream loan at call boundary",
                        ));
                    }
                }
                _ => {
                    return Err(Failure::InvalidCore(
                        "call arguments disagree with the signature",
                    ));
                }
            }
        }
        self.depth = self
            .depth
            .checked_sub(1)
            .ok_or(Failure::CallDepthExceeded)?;
        let result = self.block(&fun.body, &mut frame);
        let result = self.finish_call(fun, result, &mut frame);
        if !self.boxes.is_empty() {
            for slot in (0..frame.locals.len()).rev() {
                self.drop_box_slot(&mut frame, slot)?;
            }
        }
        // Legacy unscoped allocations end with their function frame.
        self.heap_used -= frame.allocated.values().sum::<u64>();
        self.depth += 1;
        result
    }

    fn finish_call(
        &mut self,
        fun: &segel_core::Function,
        result: Evaluation<Flow>,
        frame: &mut Frame<'_>,
    ) -> Result<Value, Failure> {
        let value = match result {
            Err(Stop::Return(value)) => value,
            Err(Stop::Fault(failure)) => return Err(failure),
            Ok(Flow::Next) if fun.result == Type::Unit => Value::Unit,
            Ok(Flow::Next) => {
                return Err(Failure::InvalidCore(
                    "function fell through without a result",
                ));
            }
            Ok(Flow::Break | Flow::Continue) => {
                return Err(Failure::InvalidCore("loop control escaped the function"));
            }
        };
        validate(self.program, &value, fun.result, 0)?;
        if let Some(post) = &fun.postcondition {
            if self.program.needs_drop(value.ty()) {
                return Err(Failure::InvalidCore("Box return contracts are unsupported"));
            }
            if frame.types.get(post.slot) != Some(&fun.result) {
                return Err(Failure::InvalidCore(
                    "postcondition result slot type mismatch",
                ));
            }
            frame.locals[post.slot] = Some(value.clone());
            let condition = match self.expr(&post.condition, frame) {
                Ok(condition) => condition,
                Err(Stop::Fault(failure)) => return Err(failure),
                Err(Stop::Return(_)) => {
                    return Err(Failure::InvalidCore("early return in a contract"));
                }
            };
            if !boolean(&condition)? {
                return Err(Failure::Trap {
                    kind: Trap::PostconditionFalse,
                    span: frame.location(post.span),
                });
            }
        }
        Ok(value)
    }

    fn nested<T>(&mut self, evaluate: impl FnOnce(&mut Self) -> Evaluation<T>) -> Evaluation<T> {
        if self.nesting == 256 {
            return Err(Failure::EvaluationDepthExceeded.into());
        }
        self.nesting += 1;
        let result = evaluate(self);
        self.nesting -= 1;
        result
    }

    fn block(&mut self, block: &[Stmt], frame: &mut Frame<'_>) -> Evaluation<Flow> {
        self.nested(|this| this.block_inner(block, frame))
    }

    fn box_scope(
        &mut self,
        frame: &mut Frame<'_>,
        slot: usize,
        initial: &Expr,
        body: &[Stmt],
        on_failure: Option<&[Stmt]>,
        span: Span,
    ) -> Evaluation<Flow> {
        let Some(Type::Boxed(element)) = frame.types.get(slot).copied() else {
            return Err(Failure::InvalidCore("Box declaration requires an owning slot").into());
        };
        let input = self.expr(initial, frame)?;
        let count = if element.is_slice() {
            index_value(input.clone())?
        } else {
            validate(self.program, &input, element.ty(), 0)?;
            1
        };
        let stride = u64::from(self.program.layout(element.ty()).size);
        let bytes = (count as u64)
            .checked_mul(stride)
            .and_then(|bytes| bytes.checked_add(element.header()));
        let mut storage = Vec::new();
        if let Some(bytes) = bytes
            && bytes <= self.program.heap_limit() as u64
            && bytes <= self.program.heap_budget.unwrap_or(u64::MAX) - self.heap_used
            && storage.try_reserve_exact(count).is_ok()
        {
            let id = self.next_box;
            self.next_box = id
                .checked_add(1)
                .ok_or(Failure::InvalidCore("Box identity exhausted"))?;
            if element.is_slice() {
                storage.resize(count, zero_value(self.program, element.ty()));
            } else {
                storage.push(input);
            }
            self.heap_used += bytes;
            self.boxes
                .insert(id, (element, Rc::new(RefCell::new(storage))));
            self.drop_box_slot(frame, slot)?;
            frame.locals[slot] = Some(Value::Boxed(element, id));
            let flow = self.block(body, frame);
            self.drop_box_slot(frame, slot)?;
            flow
        } else if let Some(body) = on_failure {
            self.block(body, frame)
        } else {
            Err(alloc_failed(span).into())
        }
    }

    fn open_box(
        &mut self,
        frame: &mut Frame<'_>,
        owner: &Expr,
        view: usize,
        body: &[Stmt],
    ) -> Evaluation<Flow> {
        if frame.views.get(view).is_some() || frame.split_views.contains_key(&view) {
            return Err(Failure::InvalidCore("opened Box reuses a live view slot").into());
        }
        let value = self.expr(owner, frame)?;
        let (element, memory) = self.detach_box(value)?;
        let length = memory.borrow().len();
        frame
            .allocated
            .insert(view, self.box_bytes(element, length));
        frame.split_views.insert(
            view,
            View {
                memory,
                range: 0..length,
                ty: ViewType {
                    nominal: None,
                    element: element.ty(),
                    mutable: true,
                },
            },
        );
        let flow = self.block(body, frame);
        self.release_allocation(frame, view);
        flow
    }

    fn borrow_box(
        &mut self,
        frame: &mut Frame<'_>,
        slot: usize,
        view: usize,
        mutable: bool,
        path: &[usize],
        body: &[Stmt],
    ) -> Evaluation<Flow> {
        frame.check_box_loan(slot, path, mutable)?;
        if frame.views.get(view).is_some() || frame.split_views.contains_key(&view) {
            return Err(Failure::InvalidCore("Box loan reuses a live view slot").into());
        }
        let mut owner = frame.locals.get(slot).and_then(Option::as_ref);
        for &index in path {
            let Some(Value::Struct { fields, .. }) = owner else {
                return Err(Failure::InvalidCore("invalid Box field path").into());
            };
            owner = fields.get(index);
        }
        let Some(Value::Boxed(element, id)) = owner else {
            return Err(Failure::InvalidCore("Box loan needs an initialized owner").into());
        };
        let Some((actual, memory)) = self.boxes.get(id) else {
            return Err(Failure::InvalidCore("Box has no live allocation").into());
        };
        if element != actual {
            return Err(Failure::InvalidCore("Box allocation has the wrong type").into());
        }
        let length = memory.borrow().len();
        frame.split_views.insert(
            view,
            View {
                memory: Rc::clone(memory),
                range: 0..length,
                ty: ViewType {
                    nominal: None,
                    element: element.ty(),
                    mutable,
                },
            },
        );
        frame.box_loans.push((slot, path.to_vec(), mutable));
        let flow = self.block(body, frame);
        frame.box_loans.pop();
        frame.split_views.remove(&view);
        flow
    }

    fn block_inner(&mut self, block: &[Stmt], frame: &mut Frame<'_>) -> Evaluation<Flow> {
        for stmt in block {
            self.tick()?;
            let span = frame.location(stmt.span);
            match &stmt.kind {
                StmtKind::BoxScope {
                    slot,
                    initial,
                    body,
                    on_failure,
                }
                | StmtKind::BoxSliceScope {
                    slot,
                    count: initial,
                    body,
                    on_failure,
                } => {
                    let flow =
                        self.box_scope(frame, *slot, initial, body, on_failure.as_deref(), span);
                    match flow? {
                        Flow::Next => {}
                        exit => return Ok(exit),
                    }
                }
                StmtKind::OwnerScope { slot, body } => {
                    let flow = self.block(body, frame);
                    self.drop_box_slot(frame, *slot)?;
                    match flow? {
                        Flow::Next => {}
                        exit => return Ok(exit),
                    }
                }
                StmtKind::OpenBox { owner, view, body } => {
                    let flow = self.open_box(frame, owner, *view, body);
                    match flow? {
                        Flow::Next => {}
                        exit => return Ok(exit),
                    }
                }
                StmtKind::BorrowBox {
                    path,
                    slot,
                    view,
                    mutable,
                    body,
                } => {
                    let flow = self.borrow_box(frame, *slot, *view, *mutable, path, body);
                    match flow? {
                        Flow::Next => {}
                        exit => return Ok(exit),
                    }
                }
                StmtKind::DropBox { value } => {
                    let value = self.expr(value, frame)?;
                    self.drop_owned(value)?;
                }
                StmtKind::BorrowScope { parent, view, body } => {
                    let window = self.borrow_argument(parent, frame)?;
                    if frame.views.get(*view).is_some() || frame.split_views.contains_key(view) {
                        return Err(Failure::InvalidCore("borrow reuses a live view slot").into());
                    }
                    frame.split_views.insert(*view, window);
                    let flow = self.block(body, frame);
                    frame.split_views.remove(view);
                    match flow? {
                        Flow::Next => {}
                        exit => return Ok(exit),
                    }
                }
                StmtKind::SplitView {
                    parent,
                    at,
                    left,
                    right,
                    body,
                } => match self.split_view(frame, parent, at, [*left, *right], body, span)? {
                    Flow::Next => {}
                    exit => return Ok(exit),
                },
                StmtKind::AllocScope {
                    size,
                    element,
                    view,
                    body,
                    on_failure,
                } => {
                    let count = index_value(self.expr(size, frame)?)?;
                    let flow = if self.allocate(frame, count, *element, *view)? {
                        let flow = self.block(body, frame);
                        self.release_allocation(frame, *view);
                        flow
                    } else if let Some(on_failure) = on_failure {
                        self.block(on_failure, frame)
                    } else {
                        Err(alloc_failed(span).into())
                    };
                    match flow? {
                        Flow::Next => {}
                        exit => return Ok(exit),
                    }
                }
                StmtKind::Alloc { size, view } => {
                    let count = index_value(self.expr(size, frame)?)?;
                    if !self.allocate(frame, count, Type::U8, *view)? {
                        return Err(alloc_failed(span).into());
                    }
                }
                StmtKind::Free { view } => {
                    if !self.release_allocation(frame, *view) {
                        return Err(Failure::InvalidCore("no allocated memory at view slot").into());
                    }
                }
                StmtKind::Set { slot, value } => {
                    let ty = *frame
                        .types
                        .get(*slot)
                        .ok_or(Failure::InvalidCore("unknown local index"))?;
                    let value = self.expr(value, frame)?;
                    validate(self.program, &value, ty, 0)?;
                    self.drop_box_slot(frame, *slot)?;
                    frame.locals[*slot] = Some(value);
                }
                StmtKind::InitArray { array, elements } => {
                    let ty = *frame
                        .array_types
                        .get(*array)
                        .ok_or(Failure::InvalidCore("unknown array slot"))?;
                    if elements.len() != ty.length as usize {
                        return Err(Failure::InvalidCore(
                            "array initializer length disagrees with its type",
                        )
                        .into());
                    }
                    let mut values = Vec::with_capacity(elements.len());
                    for element in elements {
                        let value = self.expr(element, frame)?;
                        validate(self.program, &value, ty.element, 0)?;
                        values.push(value);
                    }
                    frame.arrays[*array] = Some(Rc::new(RefCell::new(values)));
                }
                StmtKind::InitBytes { array, bytes } => self.init_bytes(frame, *array, bytes)?,
                StmtKind::FillArray { array, value } => {
                    let ty = *frame
                        .array_types
                        .get(*array)
                        .ok_or(Failure::InvalidCore("unknown array slot"))?;
                    let value = self.expr(value, frame)?;
                    validate(self.program, &value, ty.element, 0)?;
                    self.fuel = self
                        .fuel
                        .checked_sub(u64::from(ty.length))
                        .ok_or(Failure::FuelExhausted)?;
                    frame.arrays[*array] =
                        Some(Rc::new(RefCell::new(vec![value; ty.length as usize])));
                }
                StmtKind::SetElement {
                    array,
                    index,
                    value,
                    update,
                    place_span,
                } => {
                    let index = index_value(self.expr(index, frame)?)?;
                    let old = get_element(frame, *array, index, frame.location(*place_span))?;
                    let value = self.expr(value, frame)?;
                    let value = if let Some(op) = update {
                        integer::binary(*op, &old, &value, span)?
                    } else {
                        value
                    };
                    let window = array_memory(frame, *array)?;
                    if !window.ty.mutable {
                        return Err(Failure::InvalidCore("write through a shared view").into());
                    }
                    validate(self.program, &value, window.ty.element, 0)?;
                    window.memory.borrow_mut()[window.range.start + index] = value;
                }
                StmtKind::StoreWord {
                    array,
                    index,
                    value,
                    word,
                    order,
                } => self.store_word(
                    frame,
                    index,
                    value,
                    WordAccess {
                        array: *array,
                        word: *word,
                        order: *order,
                        span,
                    },
                )?,
                StmtKind::SetField {
                    place,
                    fields,
                    value,
                    update,
                } => {
                    self.set_field(frame, place, fields, value, *update, span)?;
                }
                StmtKind::Return { value } => return Err(Stop::Return(self.expr(value, frame)?)),
                StmtKind::Assert { condition } => {
                    if !boolean(&self.expr(condition, frame)?)? {
                        return Err(Failure::Trap {
                            kind: Trap::AssertionFalse,
                            span,
                        }
                        .into());
                    }
                }
                StmtKind::Contract { condition, post } => {
                    if !boolean(&self.expr(condition, frame)?)? {
                        let kind = if *post {
                            Trap::PostconditionFalse
                        } else {
                            Trap::PreconditionFalse
                        };
                        return Err(Failure::Trap { kind, span }.into());
                    }
                }
                StmtKind::Evaluate { value } => {
                    self.expr(value, frame)?;
                }
                StmtKind::If {
                    condition,
                    then_body,
                    else_body,
                } => {
                    let branch = if boolean(&self.expr(condition, frame)?)? {
                        then_body
                    } else {
                        else_body
                    };
                    match self.block(branch, frame)? {
                        Flow::Next => {}
                        exit => return Ok(exit),
                    }
                }
                StmtKind::Match { input, arms } => {
                    let value = self.expr(input, frame)?;
                    match self.run_arm(value, arms, frame, |this, body, frame| {
                        this.block(body, frame)
                    })? {
                        Flow::Next => {}
                        exit => return Ok(exit),
                    }
                }
                StmtKind::While { condition, body } => loop {
                    if let Some(condition) = condition {
                        if !boolean(&self.expr(condition, frame)?)? {
                            break;
                        }
                    } else {
                        self.tick()?;
                    }
                    match self.block(body, frame)? {
                        Flow::Next | Flow::Continue => {}
                        Flow::Break => break,
                    }
                },
                StmtKind::Break => return Ok(Flow::Break),
                StmtKind::Continue => return Ok(Flow::Continue),
            }
        }
        Ok(Flow::Next)
    }

    fn store_word(
        &mut self,
        frame: &mut Frame<'_>,
        index: &Expr,
        value: &Expr,
        access: WordAccess,
    ) -> Evaluation<()> {
        let index = index_value(self.expr(index, frame)?)?;
        let (memory, view, range) =
            word_storage(frame, access.array, index, access.word, access.span)?;
        if !view.mutable {
            return Err(Failure::InvalidCore("word store through a shared view").into());
        }
        let value = self.expr(value, frame)?;
        validate_scalar(&value, access.word)?;
        let Value::Int(_, bits) = value else {
            return Err(Failure::InvalidCore("word store requires an integer").into());
        };
        let bytes = bits.to_le_bytes();
        let width = range.len();
        for (target, i) in memory.borrow_mut()[range].iter_mut().zip(0..width) {
            let i = if access.order == ByteOrder::Little {
                i
            } else {
                width - 1 - i
            };
            *target = Value::Int(Type::U8, u64::from(bytes[i]));
        }
        Ok(())
    }

    fn load_word(
        &mut self,
        frame: &mut Frame<'_>,
        array: ArrayBase,
        index: &Expr,
        word: Type,
        order: ByteOrder,
        span: Span,
    ) -> Evaluation<Value> {
        let index = index_value(self.expr(index, frame)?)?;
        let (memory, _, range) = word_storage(frame, array, index, word, span)?;
        let mut bytes = [0; 8];
        let width = range.len();
        for (i, byte) in memory.borrow()[range].iter().enumerate() {
            let Value::Int(Type::U8, bits) = byte else {
                return Err(Failure::InvalidCore("word load requires byte values").into());
            };
            let i = if order == ByteOrder::Little {
                i
            } else {
                width - 1 - i
            };
            bytes[i] = *bits as u8;
        }
        Ok(Value::Int(word, u64::from_le_bytes(bytes)))
    }

    fn call_expression(
        &mut self,
        frame: &mut Frame<'_>,
        function: usize,
        arguments: &[Argument],
    ) -> Evaluation<Value> {
        let mut args = Vec::with_capacity(arguments.len());
        for arg in arguments {
            let result = match arg {
                Argument::Scalar(value) => self.expr(value, frame).map(RuntimeArg::Scalar),
                Argument::Borrow { borrow } => {
                    self.borrow_argument(borrow, frame).map(RuntimeArg::View)
                }
                Argument::Stream { stream } if frame.streams[*stream as usize] => {
                    Ok(RuntimeArg::Stream(*stream))
                }
                Argument::Stream { .. } => {
                    Err(Failure::InvalidCore("stream argument lacks authority").into())
                }
            };
            match result {
                Ok(value) => args.push(value),
                Err(stop) => {
                    for arg in args.into_iter().rev() {
                        if let RuntimeArg::Scalar(value) = arg
                            && self.program.needs_drop(value.ty())
                        {
                            self.drop_owned(value)?;
                        }
                    }
                    return Err(stop);
                }
            }
        }
        Ok(self.call(function, &args)?)
    }

    fn split_view(
        &mut self,
        frame: &mut Frame<'_>,
        parent: &Borrow,
        at: &Expr,
        [left, right]: [usize; 2],
        body: &[Stmt],
        span: Span,
    ) -> Evaluation<Flow> {
        let parent = self.borrow_argument(parent, frame)?;
        let at = index_value(self.expr(at, frame)?)?;
        if at > parent.range.len() {
            return Err(Failure::Trap {
                kind: Trap::IndexOutOfBounds,
                span,
            }
            .into());
        }
        if !parent.ty.mutable
            || left == right
            || [left, right]
                .into_iter()
                .any(|slot| slot < frame.views.len() || frame.split_views.contains_key(&slot))
        {
            return Err(Failure::InvalidCore("invalid split view slots or permissions").into());
        }
        let mid = parent.range.start + at;
        frame.split_views.insert(
            left,
            View {
                memory: Rc::clone(&parent.memory),
                ty: parent.ty,
                range: parent.range.start..mid,
            },
        );
        frame.split_views.insert(
            right,
            View {
                memory: parent.memory,
                ty: parent.ty,
                range: mid..parent.range.end,
            },
        );
        let result = self.block(body, frame);
        frame.split_views.remove(&left);
        frame.split_views.remove(&right);
        result
    }

    fn stream_io(
        &mut self,
        frame: &mut Frame<'_>,
        stream: Stream,
        buffer: &Borrow,
        result: u32,
    ) -> Evaluation<Value> {
        if !frame.io || !frame.streams[stream as usize] {
            return Err(Failure::InvalidCore("stream operation lacks effect or grant").into());
        }
        let Some(result_type) = self.program.enums.get(result as usize) else {
            return Err(Failure::InvalidCore("unknown stream result type").into());
        };
        let [success, failure] = result_type.variants.as_slice() else {
            return Err(Failure::InvalidCore("stream result must have two variants").into());
        };
        let Some(Type::Enum(io_error)) = failure.payload else {
            return Err(Failure::InvalidCore("stream result must carry an error enum").into());
        };
        if success.payload != Some(Type::Usize) {
            return Err(Failure::InvalidCore("stream result must carry a usize count").into());
        }
        let view = self.borrow_argument(buffer, frame)?;
        if view.ty.element != Type::U8 || view.ty.mutable != (stream == Stream::Stdin) {
            return Err(Failure::InvalidCore("invalid view for stream operation").into());
        }
        let len = view.range.len();
        self.fuel = self
            .fuel
            .checked_sub(len as u64)
            .ok_or(Failure::FuelExhausted)?;
        let host = self
            .host
            .as_deref_mut()
            .ok_or(Failure::InvalidCore("missing host provider"))?;
        let transfer = if len == 0 {
            Ok(0)
        } else {
            match stream {
                Stream::Stdin => match host.read(len) {
                    Ok(bytes) if bytes.len() <= len => {
                        for (target, &byte) in
                            view.memory.borrow_mut()[view.range].iter_mut().zip(&bytes)
                        {
                            *target = Value::Int(Type::U8, u64::from(byte));
                        }
                        Ok(bytes.len())
                    }
                    Ok(_) => return Err(Failure::InvalidCore("host read exceeded the view").into()),
                    Err(error) => Err(error),
                },
                Stream::Stdout => {
                    let bytes = view.memory.borrow()[view.range]
                        .iter()
                        .map(|value| match value {
                            Value::Int(Type::U8, bits) => Ok(*bits as u8),
                            _ => Err(Failure::InvalidCore("invalid byte in write view")),
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    match host.write(&bytes) {
                        Ok(0) => Err(IoError::WouldBlock),
                        Ok(count) if count > len => {
                            return Err(Failure::InvalidCore("host write exceeded the view").into());
                        }
                        reply => reply,
                    }
                }
            }
        };
        let (tag, payload) = match transfer {
            Ok(count) => (0, Value::Int(Type::Usize, count as u64)),
            Err(error) => (
                1,
                Value::Enum {
                    ty: io_error,
                    tag: error as u32,
                    payload: None,
                },
            ),
        };
        Ok(Value::Enum {
            ty: result,
            tag,
            payload: Some(Box::new(payload)),
        })
    }

    fn init_bytes(
        &mut self,
        frame: &mut Frame<'_>,
        array: usize,
        bytes: &[u8],
    ) -> Result<(), Failure> {
        let ty = frame
            .array_types
            .get(array)
            .ok_or(Failure::InvalidCore("unknown array slot"))?;
        if ty.element != Type::U8 || ty.length as usize != bytes.len() {
            return Err(Failure::InvalidCore(
                "byte initializer disagrees with array type",
            ));
        }
        self.fuel = self
            .fuel
            .checked_sub(u64::from(ty.length))
            .ok_or(Failure::FuelExhausted)?;
        let values = bytes
            .iter()
            .map(|&byte| Value::Int(Type::U8, u64::from(byte)))
            .collect();
        frame.arrays[array] = Some(Rc::new(RefCell::new(values)));
        Ok(())
    }

    fn array_equal(&mut self, frame: &Frame<'_>, left: usize, right: usize) -> Evaluation<Value> {
        let left = array_memory(frame, ArrayBase::Local(left))?;
        let right = array_memory(frame, ArrayBase::Local(right))?;
        if left.ty.element != right.ty.element || left.range.len() != right.range.len() {
            return Err(Failure::InvalidCore("array equality type mismatch").into());
        }
        let left_values = left.memory.borrow();
        let right_values = right.memory.borrow();
        for (a, b) in left_values[left.range]
            .iter()
            .zip(&right_values[right.range])
        {
            self.tick()?;
            let equal = if self.program.version >= 34 {
                logical_equal(a, b)
            } else {
                a == b
            };
            if !equal {
                return Ok(Value::Bool(false));
            }
        }
        Ok(Value::Bool(true))
    }

    fn borrow_argument(&mut self, borrow: &Borrow, frame: &mut Frame<'_>) -> Evaluation<View> {
        let subrange = if let Some(range) = &borrow.range {
            let start = index_value(self.expr(&range.start, frame)?)?;
            let end = index_value(self.expr(&range.end, frame)?)?;
            Some(start..end)
        } else {
            None
        };
        let window = array_memory(frame, borrow.base)?;
        if borrow.mutable && !window.ty.mutable {
            return Err(Failure::InvalidCore("exclusive reborrow of a shared view").into());
        }
        let range = match subrange {
            Some(range) => window.subrange(range, frame.location(borrow.span))?,
            None => window.range,
        };
        Ok(View {
            memory: Rc::clone(window.memory),
            range,
            ty: ViewType {
                nominal: None,
                element: window.ty.element,
                mutable: borrow.mutable,
            },
        })
    }

    fn make_struct(
        &mut self,
        ty: u32,
        fields: &[(usize, Expr)],
        frame: &mut Frame<'_>,
    ) -> Evaluation<Value> {
        let definition = self
            .program
            .structs
            .get(ty as usize)
            .ok_or(Failure::InvalidCore("unknown struct type"))?;
        let mut slots = vec![None; definition.fields.len()];
        for (index, (field, value)) in fields.iter().enumerate() {
            let slot = slots
                .get_mut(*field)
                .ok_or(Failure::InvalidCore("unknown struct field"))?;
            if slot.is_some() {
                return Err(Failure::InvalidCore("duplicate struct initializer").into());
            }
            match self.expr(value, frame) {
                Ok(value) => {
                    validate(self.program, &value, definition.fields[*field].ty, 0)?;
                    *slot = Some(value);
                }
                Err(stop) => {
                    for (filled, _) in fields[..index].iter().rev() {
                        if let Some(value) = slots[*filled].take()
                            && self.program.needs_drop(value.ty())
                        {
                            self.drop_owned(value)?;
                        }
                    }
                    return Err(stop);
                }
            }
        }
        let fields = slots
            .into_iter()
            .collect::<Option<Vec<_>>>()
            .ok_or(Failure::InvalidCore("struct initializer is missing fields"))?;
        Ok(Value::Struct { ty, fields })
    }

    fn set_field(
        &mut self,
        frame: &mut Frame<'_>,
        place: &StructPlace,
        fields: &[usize],
        value: &Expr,
        update: Option<Binary>,
        span: Span,
    ) -> Evaluation<()> {
        match place {
            StructPlace::Local { slot } => {
                let root = frame
                    .locals
                    .get_mut(*slot)
                    .and_then(Option::as_mut)
                    .ok_or(Failure::InvalidCore("unknown struct local"))?;
                let field = field_mut(root, fields)?;
                let ty = field.ty();
                let old = update.map(|_| field.clone());
                let value = self.update_field(frame, value, update.zip(old), ty, span)?;
                *field_mut(
                    frame.locals[*slot]
                        .as_mut()
                        .ok_or(Failure::InvalidCore("field update uses a moved local"))?,
                    fields,
                )? = value;
            }
            StructPlace::Element {
                array,
                index,
                span: site,
            } => {
                let index = index_value(self.expr(index, frame)?)?;
                let window = array_memory(frame, *array)?;
                if !window.ty.mutable {
                    return Err(Failure::InvalidCore("write through a shared view").into());
                }
                let index = window.element(index, frame.location(*site))?;
                let memory = Rc::clone(window.memory);
                let (old, ty) = {
                    let mut contents = memory.borrow_mut();
                    let field = field_mut(&mut contents[index], fields)?;
                    (update.map(|_| field.clone()), field.ty())
                };
                let value = self.update_field(frame, value, update.zip(old), ty, span)?;
                *field_mut(&mut memory.borrow_mut()[index], fields)? = value;
            }
        }
        Ok(())
    }

    fn update_field(
        &mut self,
        frame: &mut Frame<'_>,
        value: &Expr,
        update: Option<(Binary, Value)>,
        ty: Type,
        span: Span,
    ) -> Evaluation<Value> {
        let mut value = self.expr(value, frame)?;
        if let Some((op, old)) = update {
            value = integer::binary(op, &old, &value, span)?;
        }
        validate(self.program, &value, ty, 0)?;
        Ok(value)
    }

    fn expr(&mut self, expr: &Expr, frame: &mut Frame<'_>) -> Evaluation<Value> {
        self.expr_with_projection(expr, frame, false)
    }

    fn expr_with_projection(
        &mut self,
        expr: &Expr,
        frame: &mut Frame<'_>,
        projecting: bool,
    ) -> Evaluation<Value> {
        self.nested(|this| this.expr_inner(expr, frame, projecting))
    }

    fn local_value(
        &self,
        frame: &mut Frame<'_>,
        slot: usize,
        projecting: bool,
    ) -> Evaluation<Value> {
        if !projecting {
            frame.check_box_loan(slot, &[], true)?;
        }
        let local = frame
            .locals
            .get_mut(slot)
            .ok_or(Failure::InvalidCore("read of an unknown local"))?;
        let value = if !projecting && self.is_affine(frame.types[slot]) {
            local.take()
        } else {
            local.clone()
        };
        Ok(value.ok_or(Failure::InvalidCore(
            "read of an uninitialized or moved local",
        ))?)
    }

    fn variant_value(
        &mut self,
        frame: &mut Frame<'_>,
        ty: u32,
        tag: u32,
        payload: Option<&Expr>,
    ) -> Evaluation<Value> {
        let variant = self
            .program
            .enums
            .get(ty as usize)
            .and_then(|definition| definition.variants.get(tag as usize))
            .ok_or(Failure::InvalidCore("unknown enum variant"))?;
        let payload_value = match (variant.payload, payload) {
            (Some(expected), Some(input)) => {
                let value = self.expr(input, frame)?;
                validate(self.program, &value, expected, 0)?;
                Some(Box::new(value))
            }
            (None, None) => None,
            _ => {
                return Err(
                    Failure::InvalidCore("enum payload does not match its definition").into(),
                );
            }
        };
        Ok(Value::Enum {
            ty,
            tag,
            payload: payload_value,
        })
    }

    fn field_value(
        &mut self,
        frame: &mut Frame<'_>,
        base: &Expr,
        field: usize,
        projecting: bool,
    ) -> Evaluation<Value> {
        let Value::Struct { mut fields, .. } = self.expr_with_projection(base, frame, true)? else {
            return Err(Failure::InvalidCore("field base is not a struct").into());
        };
        if field >= fields.len() {
            return Err(Failure::InvalidCore("unknown struct field").into());
        }
        let field = fields.swap_remove(field);
        if !projecting && self.is_affine(field.ty()) {
            return Err(Failure::InvalidCore("partial move of an affine field").into());
        }
        Ok(field)
    }

    fn expr_inner(
        &mut self,
        expr: &Expr,
        frame: &mut Frame<'_>,
        projecting: bool,
    ) -> Evaluation<Value> {
        self.tick()?;
        let span = frame.location(expr.span);
        match &expr.kind {
            ExprKind::Const { value } => {
                if self.program.needs_drop(value.ty()) {
                    return Err(Failure::InvalidCore("Box constants are invalid").into());
                }
                validate(self.program, value, value.ty(), 0)?;
                Ok(value.clone())
            }
            ExprKind::Local { slot } => self.local_value(frame, *slot, projecting),
            ExprKind::Element { array, index } => {
                let index = index_value(self.expr(index, frame)?)?;
                Ok(get_element(frame, *array, index, span)?)
            }
            ExprKind::LoadWord {
                array,
                index,
                word,
                order,
            } => self.load_word(frame, *array, index, *word, *order, span),
            ExprKind::StreamIo {
                stream,
                buffer,
                result,
            } => self.stream_io(frame, *stream, buffer, *result),
            ExprKind::Application { .. } => Err(Failure::InvalidCore(
                "application operations require the shared IR host profile",
            )
            .into()),
            ExprKind::Struct { ty, fields } => self.make_struct(*ty, fields, frame),
            ExprKind::ExchangeField { slot, field, value } => {
                if self.program.version < 33 {
                    return Err(Failure::InvalidCore("replace_field requires core 33").into());
                }
                let replacement = self.expr(value, frame)?;
                frame.check_box_loan(*slot, &[], true)?;
                let Some(Value::Struct { fields, .. }) =
                    frame.locals.get_mut(*slot).and_then(Option::as_mut)
                else {
                    return Err(Failure::InvalidCore("expected a live record").into());
                };
                let Some(old) = fields
                    .get_mut(*field)
                    .filter(|v| v.ty() == replacement.ty())
                else {
                    return Err(Failure::InvalidCore("invalid field replacement").into());
                };
                Ok(std::mem::replace(old, replacement))
            }
            ExprKind::TakeField { slot, field } => {
                if self.program.version < 31 {
                    return Err(Failure::InvalidCore("take_field requires core 31").into());
                }
                let Value::Struct { mut fields, .. } = self.local_value(frame, *slot, false)?
                else {
                    return Err(Failure::InvalidCore("expected an owning record").into());
                };
                if !fields
                    .get(*field)
                    .is_some_and(|v| self.program.needs_drop(v.ty()))
                    || fields
                        .iter()
                        .enumerate()
                        .any(|(i, v)| i != *field && self.is_affine(v.ty()))
                {
                    return Err(Failure::InvalidCore("invalid owner extraction").into());
                }
                Ok(fields.swap_remove(*field))
            }
            ExprKind::Field { base, field } => self.field_value(frame, base, *field, projecting),
            ExprKind::Match {
                input,
                arms,
                result,
            } => {
                let value = self.expr(input, frame)?;
                let value = self.run_arm(value, arms, frame, |this, body, frame| {
                    this.expr(body, frame)
                })?;
                validate(self.program, &value, *result, 0)?;
                Ok(value)
            }
            ExprKind::If {
                condition,
                then_value,
                else_value,
                result,
            } => {
                let condition = boolean(&self.expr(condition, frame)?)?;
                let arm = if condition { then_value } else { else_value };
                let value = self.expr(arm, frame)?;
                validate(self.program, &value, *result, 0)?;
                Ok(value)
            }
            ExprKind::Propagate {
                input,
                success,
                return_enum,
            } => match self.expr(input, frame)? {
                Value::Enum {
                    tag: 0, payload, ..
                } => {
                    let value = match payload {
                        Some(inner) => *inner,
                        None => Value::Unit,
                    };
                    Ok(payload_value(*success, value)?)
                }
                Value::Enum {
                    tag: 1, payload, ..
                } => Err(Stop::Return(Value::Enum {
                    ty: *return_enum,
                    tag: 1,
                    payload,
                })),
                _ => Err(Failure::InvalidCore("propagation expects a Result value").into()),
            },
            ExprKind::Variant { ty, tag, payload } => {
                self.variant_value(frame, *ty, *tag, payload.as_deref())
            }
            ExprKind::ArrayEqual { left, right } => self.array_equal(frame, *left, *right),
            ExprKind::ViewLength { view } => {
                let view = frame.view(*view)?;
                Ok(Value::Int(Type::Usize, view.range.len() as u64))
            }
            ExprKind::Unary { operator, input } => {
                Ok(unary(*operator, self.expr(input, frame)?, span)?)
            }
            ExprKind::Binary {
                operator,
                left,
                right,
            } => {
                let a = self.expr(left, frame)?;
                match operator {
                    Binary::And if !boolean(&a)? => return Ok(Value::Bool(false)),
                    Binary::Or if boolean(&a)? => return Ok(Value::Bool(true)),
                    Binary::And | Binary::Or => {
                        return Ok(Value::Bool(boolean(&self.expr(right, frame)?)?));
                    }
                    _ => {}
                }
                let b = self.expr(right, frame)?;
                if matches!(operator, Binary::Eq | Binary::Ne)
                    && let Value::Enum { ty, .. } = &a
                    && self
                        .program
                        .enums
                        .get(*ty as usize)
                        .is_some_and(|ty| !ty.copyable)
                {
                    return Err(Failure::InvalidCore("equality requires copyable enums").into());
                }
                if self.program.version >= 34
                    && matches!(operator, Binary::Eq | Binary::Ne)
                    && matches!(a, Value::Enum { .. })
                    && a.ty() == b.ty()
                {
                    return Ok(Value::Bool(
                        logical_equal(&a, &b) == (*operator == Binary::Eq),
                    ));
                }
                Ok(integer::binary(*operator, &a, &b, span)?)
            }
            ExprKind::Cast {
                target,
                input,
                mode,
            } => {
                if target.is_float() && self.program.version < 30 {
                    return Err(Failure::InvalidCore("floats require core 30").into());
                }
                Ok(integer::cast(
                    self.expr(input, frame)?,
                    *target,
                    *mode,
                    span,
                )?)
            }
            ExprKind::Call {
                function,
                arguments,
            } => self.call_expression(frame, *function, arguments),
        }
    }
}

fn field_mut<'a>(mut root: &'a mut Value, path: &[usize]) -> Result<&'a mut Value, Failure> {
    for index in path {
        let Value::Struct { fields, .. } = root else {
            return Err(Failure::InvalidCore("field base is not a struct"));
        };
        root = fields
            .get_mut(*index)
            .ok_or(Failure::InvalidCore("unknown struct field"))?;
    }
    Ok(root)
}

fn select_arm<'a, T>(
    program: &Program,
    value: Value,
    arms: &'a [MatchArm<T>],
) -> Result<(&'a MatchArm<T>, Value), Failure> {
    let bits = match &value {
        Value::Bool(bit) => Some(u64::from(*bit)),
        Value::Int(_, bits) => Some(*bits),
        _ => None,
    };
    if let Some(bits) = bits {
        return arms
            .iter()
            .find(|arm| arm.literal.is_none_or(|literal| literal == bits))
            .map(|arm| (arm, Value::Unit))
            .ok_or(Failure::InvalidCore("missing scalar match arm"));
    }
    let Value::Enum { ty, tag, payload } = value else {
        return Err(Failure::InvalidCore("match expects an enum"));
    };
    let variant = program
        .enums
        .get(ty as usize)
        .and_then(|definition| definition.variants.get(tag as usize))
        .ok_or(Failure::InvalidCore("unknown match discriminant"))?;
    let arm = arms
        .iter()
        .find(|arm| {
            arm.tag.is_none_or(|expected| tag == expected)
                && arm.literal.is_none_or(|bits| match payload.as_deref() {
                    Some(Value::Bool(value)) => u64::from(*value) == bits,
                    Some(Value::Int(_, value)) => *value == bits,
                    _ => false,
                })
        })
        .ok_or(Failure::InvalidCore("missing match arm"))?;
    let payload_value = match (variant.payload, payload) {
        (Some(ty), Some(inner)) => payload_value(ty, *inner)?,
        (None, None) if arm.bind.is_none() => Value::Unit,
        _ => {
            return Err(Failure::InvalidCore(
                "match payload does not match its variant",
            ));
        }
    };
    Ok((arm, payload_value))
}

fn payload_value(ty: Type, payload: Value) -> Result<Value, Failure> {
    validate_scalar(&payload, ty)?;
    Ok(payload)
}

fn index_value(value: Value) -> Result<usize, Failure> {
    if let Value::Int(Type::Usize, index) = value {
        usize::try_from(index)
            .map_err(|_| Failure::InvalidCore("model host cannot represent the index"))
    } else {
        Err(Failure::InvalidCore("index must have type usize"))
    }
}

struct MemoryWindow<'a> {
    memory: &'a Memory,
    ty: ViewType,
    range: std::ops::Range<usize>,
}

impl MemoryWindow<'_> {
    fn element(&self, index: usize, span: Span) -> Result<usize, Failure> {
        if index >= self.range.len() {
            return Err(Failure::Trap {
                kind: Trap::IndexOutOfBounds,
                span,
            });
        }
        Ok(self.range.start + index)
    }

    fn subrange(
        &self,
        range: std::ops::Range<usize>,
        span: Span,
    ) -> Result<std::ops::Range<usize>, Failure> {
        if range.start > range.end || range.end > self.range.len() {
            return Err(Failure::Trap {
                kind: Trap::IndexOutOfBounds,
                span,
            });
        }
        Ok(self.range.start + range.start..self.range.start + range.end)
    }
}

// Keep Value's derived equality bit-exact for snapshots and diagnostics.
fn logical_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::F32(x), Value::F32(y)) => f32::from_bits(*x) == f32::from_bits(*y),
        (Value::F64(x), Value::F64(y)) => f64::from_bits(*x) == f64::from_bits(*y),
        (
            Value::Enum { ty, tag, payload },
            Value::Enum {
                ty: other,
                tag: variant,
                payload: value,
            },
        ) => {
            ty == other
                && tag == variant
                && match (payload, value) {
                    (Some(left), Some(right)) => logical_equal(left, right),
                    (None, None) => true,
                    _ => false,
                }
        }
        (
            Value::Struct { ty, fields },
            Value::Struct {
                ty: other,
                fields: values,
            },
        ) => {
            ty == other
                && fields.len() == values.len()
                && fields.iter().zip(values).all(|(x, y)| logical_equal(x, y))
        }
        _ => a == b,
    }
}

fn array_memory<'frame>(
    frame: &'frame Frame<'_>,
    base: ArrayBase,
) -> Result<MemoryWindow<'frame>, Failure> {
    match base {
        ArrayBase::Local(slot) => {
            let memory = frame
                .arrays
                .get(slot)
                .and_then(Option::as_ref)
                .ok_or(Failure::InvalidCore("unknown or uninitialized array"))?;
            Ok(MemoryWindow {
                memory,
                range: 0..frame.array_types[slot].length as usize,
                ty: ViewType {
                    nominal: None,
                    element: frame.array_types[slot].element,
                    mutable: true,
                },
            })
        }
        ArrayBase::View { slot } => {
            let view = frame.view(slot)?;
            Ok(MemoryWindow {
                memory: &view.memory,
                range: view.range.clone(),
                ty: view.ty,
            })
        }
    }
}

fn get_element(
    frame: &Frame<'_>,
    base: ArrayBase,
    index: usize,
    span: Span,
) -> Result<Value, Failure> {
    let window = array_memory(frame, base)?;
    let index = window.element(index, span)?;
    Ok(window.memory.borrow()[index].clone())
}

struct WordAccess {
    array: ArrayBase,
    word: Type,
    order: ByteOrder,
    span: Span,
}

fn word_storage(
    frame: &Frame<'_>,
    array: ArrayBase,
    index: usize,
    word: Type,
    span: Span,
) -> Result<(Memory, ViewType, std::ops::Range<usize>), Failure> {
    let window = array_memory(frame, array)?;
    let size = word
        .endian_bytes()
        .ok_or(Failure::InvalidCore("invalid word width"))?;
    if window.ty.element != Type::U8 {
        return Err(Failure::InvalidCore("word access requires byte storage"));
    }
    let end = index.checked_add(size).ok_or(Failure::Trap {
        kind: Trap::IndexOutOfBounds,
        span,
    })?;
    let range = window.subrange(index..end, span)?;
    Ok((Rc::clone(window.memory), window.ty, range))
}

fn boolean(value: &Value) -> Result<bool, Failure> {
    match value {
        Value::Bool(value) => Ok(*value),
        _ => Err(Failure::InvalidCore("expected bool")),
    }
}

fn unary(op: Unary, value: Value, span: Span) -> Result<Value, Failure> {
    if value.ty().is_float() {
        return float::unary(op, value);
    }
    match op {
        Unary::Sqrt => Err(Failure::InvalidCore("sqrt requires float")),
        Unary::Not => Ok(Value::Bool(!boolean(&value)?)),
        Unary::BitNot => integer::bit_not(value),
        Unary::PopCount => integer::pop_count(value),
        Unary::Neg => integer::negate(value, span),
        Unary::Abs => integer::abs(value, span),
    }
}

fn validate(program: &Program, value: &Value, ty: Type, depth: usize) -> Result<(), Failure> {
    if ty.is_float() && program.version < 30 {
        return Err(Failure::InvalidCore("floats require core 30"));
    }
    validate_scalar(value, ty)?;
    match value {
        Value::Struct { ty, fields } => {
            if depth >= 32 {
                return Err(Failure::InvalidCore("aggregate exceeds maximum nesting"));
            }
            let definition = program
                .structs
                .get(*ty as usize)
                .ok_or(Failure::InvalidCore("unknown struct type"))?;
            if definition.fields.len() != fields.len() {
                return Err(Failure::InvalidCore("unexpected number of struct fields"));
            }
            for (field, value) in definition.fields.iter().zip(fields) {
                validate(program, value, field.ty, depth + 1)?;
            }
        }
        Value::Enum { ty, tag, payload } => {
            if depth >= 32 {
                return Err(Failure::InvalidCore("aggregate exceeds maximum nesting"));
            }
            let variant = program
                .enums
                .get(*ty as usize)
                .and_then(|definition| definition.variants.get(*tag as usize))
                .ok_or(Failure::InvalidCore("unknown enum variant"))?;
            match (variant.payload, payload) {
                (Some(ty), Some(value)) => validate(program, value, ty, depth + 1)?,
                (None, None) => {}
                _ => {
                    return Err(Failure::InvalidCore(
                        "enum payload does not match its definition",
                    ));
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn validate_scalar(value: &Value, ty: Type) -> Result<(), Failure> {
    if value.ty() != ty {
        return Err(Failure::InvalidCore("value has incorrect type"));
    }
    if let Value::Int(ty, bits) = value {
        let width = ty
            .width()
            .ok_or(Failure::InvalidCore("non-integer type in integer value"))?;
        if bits & !integer::mask(width) != 0 {
            return Err(Failure::InvalidCore("integer value exceeds its bit width"));
        }
    }
    Ok(())
}
