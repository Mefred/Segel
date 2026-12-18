mod range;
pub(crate) mod structs;

use std::collections::{HashMap, HashSet};

use segel_core::{
    Argument, ArrayBase, ArrayType, Binary, Borrow, BorrowRange, Capabilities, CastMode, EnumType,
    Expr, ExprKind, FORMAT_VERSION, Function, MatchArm, Parameter, Postcondition, Program, Span,
    Stmt, StmtKind, Stream, StructPlace, StructType, Type, Unary, Value, ViewType,
};

use crate::parse::{Constant, ConstantLookup, LocalType};
use crate::{Diagnostic, Module, Result, Symbol, parse};

struct ArmShape<'s> {
    tag: Option<u32>,
    payload: Option<(&'s str, Type)>,
    literal: Option<u64>,
}

pub(crate) struct Signature {
    pub(crate) updates_receiver: bool,
    pub(crate) id: usize,
    pub(crate) parameters: Vec<Parameter>,
    pub(crate) result: Type,
    pub(crate) io: bool,
}

type SignatureLookup<'a> = dyn Fn(&str) -> Option<&'a Signature> + 'a;
type TypeLookup<'a> = dyn Fn(&str) -> Option<Type> + 'a;

pub(crate) struct Seal {
    module: String,
    pub(crate) prefix: Option<parse::PrefixView>,
}

pub(crate) struct Globals<'a> {
    pub(crate) access: Option<(&'a str, &'a HashMap<u32, Seal>)>,
    pub(crate) types: Option<&'a TypeLookup<'a>>,
    pub(crate) constants: Option<&'a ConstantLookup<'a>>,
    pub(crate) grants: &'a Capabilities,
    pub(crate) wide_enums: Option<&'a std::collections::BTreeMap<u32, segel_core::Layout>>,
}

pub(crate) fn evaluate_constant(
    expression: &parse::Expr<'_>,
    ty: Type,
    constants: &ConstantLookup<'_>,
) -> Result<Constant> {
    let mut body = Body::new(
        &|_| None,
        &[],
        &[],
        Globals {
            access: None,
            types: None,
            constants: Some(constants),
            grants: &Capabilities::NONE,
            wide_enums: None,
        },
        ty,
        false,
        false,
    );
    let (value, _) = body.value_at_boundary(expression, Some(ty))?;
    let program = Program {
        version: FORMAT_VERSION,
        enums: Vec::new(),
        structs: Vec::new(),
        wide_enums: Default::default(),
        heap_limit: None,
        heap_budget: None,
        functions: vec![Function {
            name: String::new(),
            span_offset: None,
            parameters: Vec::new(),
            result: ty,
            io: false,
            locals: Vec::new(),
            arrays: Vec::new(),
            postcondition: None,
            body: vec![stmt(StmtKind::Return { value }, expression.span)],
        }],
    };
    let limits = segel_model::Limits {
        fuel: 4096,
        call_depth: 1,
    };
    let value = segel_model::evaluate(&program, 0, &[], limits).map_err(|failure| {
        if let segel_model::Failure::Trap { kind, span } = failure {
            error(
                "S0140",
                span,
                format!("constant evaluation trapped ({kind:?})"),
            )
        } else {
            error(
                "S0140",
                expression.span,
                format!("constant evaluation failed ({failure})"),
            )
        }
    })?;
    let bits = match value {
        Value::Bool(flag) => u64::from(flag),
        Value::Int(_, bits) | Value::F64(bits) => bits,
        Value::F32(bits) => u64::from(bits),
        _ => {
            return Err(error(
                "S0140",
                expression.span,
                "invalid scalar constant result",
            ));
        }
    };
    Ok(Constant { ty, bits })
}

pub(crate) fn validate_partial<'a>(
    function: parse::Function<'_>,
    signature: &'a SignatureLookup<'a>,
    structs: &'a [StructType],
) -> Result<()> {
    // The probe can express unknown scalar values. Its temporary core is never published.
    Body::lower(
        function,
        signature,
        &[],
        structs,
        Globals {
            access: None,
            types: None,
            constants: None,
            grants: &Capabilities::NONE,
            wide_enums: None,
        },
        true,
    )
    .map(drop)
}

pub(crate) fn check(
    file: parse::File<'_>,
    streams: &[Stream],
    grants: &Capabilities,
) -> Result<Module> {
    let parse::File {
        functions: syntax,
        concrete,
        type_names,
        requirements,
        mut enums,
        mut structs,
        namespaces,
        root,
        constants,
    } = file;
    let mut sealed: HashMap<_, _> = namespaces
        .iter()
        .flat_map(|ns| {
            ns.sealed.iter().map(move |&(id, prefix)| {
                (
                    id,
                    Seal {
                        module: ns.name.to_owned(),
                        prefix,
                    },
                )
            })
        })
        .collect();
    let mut wide_enums = structs::finish_layouts(&mut structs, &mut enums)?;
    for (id, structure) in structs.iter().enumerate() {
        if let Some(prefix) = sealed.get(&(id as u32)).and_then(|seal| seal.prefix)
            && prefix.length.is_none()
        {
            let Type::Struct(inner) = structure.fields[prefix.data].ty else {
                unreachable!()
            };
            let valid = sealed.get(&inner).and_then(|seal| seal.prefix)
                .is_some_and(|p| p.length.is_some() &&
                    matches!(structs[inner as usize].fields[p.data].ty, Type::Boxed(e) if e.ty() == Type::U8));
            if !valid {
                return Err(error(
                    "S0137",
                    prefix.span,
                    "a nominal view must forward a byte prefix",
                ));
            }
        }
    }
    // Type arguments are interned before the outer application. Use
    // their source spellings only for presentation, never for identity.
    for (ty, name, args) in type_names {
        let args = args
            .into_iter()
            .map(|ty| source_type(ty, &structs, &enums))
            .collect::<Vec<_>>()
            .join(", ");
        let label = format!("{name}<{args}>");
        if label.len() > 4096 {
            return Err(error(
                "S0135",
                Span::default(),
                "specialized type name exceeds 4096 bytes",
            ));
        }
        match ty {
            Type::Struct(id) => structs[id as usize].name = label,
            Type::Enum(id) => enums[id as usize].name = label,
            _ => unreachable!(),
        }
    }
    for (ty, span) in requirements {
        let copy = match ty {
            Type::Struct(id) => structs[id as usize].copyable,
            Type::Enum(id) => enums[id as usize].copyable,
            Type::Boxed(_) => false,
            _ => true,
        };
        if !copy {
            return Err(error(
                "S0135",
                span,
                format!(
                    "{} does not satisfy the copy bound",
                    source_type(ty, &structs, &enums)
                ),
            ));
        }
    }
    let mut signatures = if namespaces.is_empty() {
        vec![HashMap::with_capacity(syntax.len())]
    } else {
        (0..namespaces.len()).map(|_| HashMap::new()).collect()
    };
    let mut entry = None;
    for (id, function) in syntax.iter().enumerate() {
        if segel_core::needs_drop(
            function.result,
            |id| structs.get(id as usize),
            |id| enums.get(id as usize),
        ) && function.post.is_some()
        {
            return Err(error(
                "S0109",
                function.span,
                "an owning result cannot have a postcondition yet",
            ));
        }
        let mut capabilities = Vec::new();
        for &(_, span, parameter) in &function.parameters {
            if let Parameter::Stream(stream) = parameter {
                if !streams.contains(&stream) {
                    return Err(error(
                        "S0133",
                        span,
                        "this stream is absent from the project grants",
                    ));
                }
                if capabilities.contains(&stream) {
                    return Err(error(
                        "S0133",
                        span,
                        "a function can borrow each stream only once",
                    ));
                }
                capabilities.push(stream);
            }
        }
        let signature = Signature {
            updates_receiver: function.updates_receiver,
            id,
            parameters: function.parameters.iter().map(|&(_, _, ty)| ty).collect(),
            result: function.result,
            io: function.io,
        };
        if signatures[function.module]
            .insert(function.name, signature)
            .is_some()
        {
            return Err(error(
                "S0101",
                function.span,
                format!("duplicate function `{}`", function.name),
            ));
        }
        if function.module == root && function.name == "main" {
            if !streams.is_empty() || !grants.is_empty() {
                if function.result != Type::I32
                    || !function.io
                    || capabilities.len() != streams.len()
                    || function.parameters.len() != capabilities.len()
                {
                    return Err(error(
                        "S0133",
                        function.span,
                        "the hosted entry must take exactly the granted stream references and return i32 with effects(io)",
                    ));
                }
                entry = Some(id);
                continue;
            }
            let entry_shape = function.parameters.is_empty() && function.result == Type::I32;
            if function.public && !entry_shape {
                return Err(error(
                    "S0108",
                    function.span,
                    "the scalar entry must be `fn main() -> i32`",
                ));
            }
            if entry_shape {
                entry = Some(id);
            }
        }
    }
    if (!streams.is_empty() || !grants.is_empty()) && entry.is_none() {
        return Err(error(
            "S0133",
            Span::default(),
            "project host grants require a hosted root main",
        ));
    }
    let mut functions = Vec::with_capacity(syntax.len());
    let mut symbols = Vec::with_capacity(syntax.len());
    for function in syntax {
        let module = function.module;
        let namespace = namespaces.get(module);
        let name = namespace
            .filter(|ns| !ns.name.is_empty())
            .map(|ns| format!("{}::{}", ns.name, function.name));
        let mut symbol = Symbol {
            updates_receiver: function.updates_receiver,
            uses_type_template: function.uses_type_template,
            name: name.clone().unwrap_or_else(|| function.name.to_owned()),
            name_span: function.span,
            declaration_start: function.declaration_start,
            body_span: function.body_span,
            parameters: function.parameters.iter().map(|&(_, _, ty)| ty).collect(),
            result: function.result,
            public: function.public,
            io: function.io,
            callees: Vec::new(),
            requires_shared_ir: false,
        };
        let signature = |name: &str| {
            signatures[module].get(name).or_else(|| {
                let base = name.split_once('$').map_or(name, |(base, _)| base);
                let origin = namespace?.call_imports.get(base)?;
                signatures[*origin].get(name)
            })
        };
        let lookup_type = |name: &str| namespace.and_then(|scope| scope.types.get(name)).copied();
        let scoped_constants = constants
            .get(module)
            .filter(|constants| !constants.is_empty());
        let lookup_constant = |name: &str| {
            scoped_constants
                .and_then(|constants| constants.get(name))
                .copied()
        };
        let (mut checked, callees, requires_shared_ir) = Body::lower(
            function,
            &signature,
            &enums,
            &structs,
            Globals {
                access: namespace.map(|ns| (ns.name, &sealed)),
                types: namespace.map(|_| &lookup_type as &TypeLookup<'_>),
                constants: scoped_constants.map(|_| &lookup_constant as &ConstantLookup<'_>),
                grants,
                wide_enums: Some(&wide_enums),
            },
            false,
        )?;
        if let Some(name) = name {
            checked.name = name;
        }
        symbol.callees = callees;
        symbol.requires_shared_ir = requires_shared_ir;
        symbols.push(symbol);
        functions.push(checked);
    }
    if let Some(count) = concrete {
        functions.truncate(count.functions);
        symbols.truncate(count.functions);
        structs.truncate(count.structs);
        sealed.retain(|&id, _| (id as usize) < count.structs);
        enums.truncate(count.enums);
        wide_enums.retain(|&id, _| (id as usize) < count.enums);
    }
    let imports = namespaces
        .iter()
        .filter(|namespace| !namespace.call_imports.is_empty())
        .map(|namespace| {
            let calls = namespace
                .call_imports
                .iter()
                .filter_map(|(&name, &origin)| {
                    Some((name.to_owned(), signatures[origin].get(name)?.id))
                })
                .collect();
            (namespace.name.to_owned(), calls)
        })
        .collect();
    let constant_scopes = constants
        .into_iter()
        .enumerate()
        .filter(|(_, constants)| !constants.is_empty())
        .map(|(index, constants)| {
            let name = namespaces
                .get(index)
                .map_or("", |scope| scope.name)
                .to_owned();
            (
                name,
                constants
                    .into_iter()
                    .map(|(name, value)| (name.to_owned(), value))
                    .collect(),
            )
        })
        .collect();
    let type_scopes = if namespaces.is_empty() {
        let mut named = HashMap::new();
        for (id, layout) in enums.iter().enumerate() {
            if !matches!(layout.name.as_str(), "Option" | "Result") {
                named.insert(layout.name.clone(), Type::Enum(id as u32));
            }
        }
        named.extend(
            structs
                .iter()
                .enumerate()
                .map(|(id, layout)| (layout.name.clone(), Type::Struct(id as u32))),
        );
        if named.is_empty() {
            HashMap::new()
        } else {
            HashMap::from([(String::new(), named)])
        }
    } else {
        namespaces
            .into_iter()
            .filter(|scope| !scope.types.is_empty())
            .map(|scope| {
                let mut visible = HashMap::new();
                let mut ambiguous = HashSet::new();
                for (name, ty) in scope.types {
                    if !name.contains('$') {
                        visible.insert(name.to_owned(), ty);
                        continue;
                    }
                    // Validation-only instances are no longer in the program.
                    let label = match ty {
                        Type::Struct(id) => structs.get(id as usize).map(|t| &t.name),
                        Type::Enum(id) => enums.get(id as usize).map(|t| &t.name),
                        _ => None,
                    };
                    if let Some(label) = label
                        && let Some(previous) = visible.insert(label.clone(), ty)
                        && previous != ty
                    {
                        // Two callers can have unrelated private types with
                        // the same name. Never choose one by hash order.
                        ambiguous.insert(label);
                    }
                }
                for label in ambiguous {
                    visible.remove(label);
                }
                (scope.name.to_owned(), visible)
            })
            .collect()
    };
    Ok(Module {
        sealed,
        program: Program {
            version: FORMAT_VERSION,
            enums,
            structs,
            wide_enums,
            heap_limit: None,
            heap_budget: None,
            functions,
        },
        entry,
        symbols,
        streams: streams.to_vec(),
        capabilities: grants.clone(),
        imports,
        type_scopes,
        constant_scopes,
        body_lookup: std::sync::OnceLock::new(),
    })
}

pub(crate) fn recheck<'a>(
    function: parse::Function<'_>,
    signature: &'a SignatureLookup<'a>,
    program: &'a Program,
    globals: Globals<'a>,
) -> Result<(Function, Vec<usize>, bool)> {
    Body::lower(
        function,
        signature,
        &program.enums,
        &program.structs,
        globals,
        false,
    )
}

#[derive(Clone, Copy)]
struct Binding {
    slot: usize,
    ty: LocalType,
    mutable: bool,
}

struct ArrayBinding {
    base: ArrayBase,
    element: Type,
    length: Option<u32>,
    mutable: bool,
}

#[derive(Clone, Copy)]
enum Loop {
    While,
    Unconditional { breaks: bool },
    For { slot: usize, ty: Type, span: Span },
}

enum ScopedBorrow {
    Slice(Box<Borrow>),
    Owned {
        slot: usize,
        path: Vec<usize>,
        mutable: bool,
        prefix: Option<Box<Borrow>>,
    },
}

impl ScopedBorrow {
    fn scope(self, view: usize, body: Vec<Stmt>) -> StmtKind {
        match self {
            Self::Slice(parent) => StmtKind::BorrowScope { parent, view, body },
            Self::Owned {
                slot,
                path,
                mutable,
                prefix,
            } => {
                let (view, body) = if let Some(parent) = prefix {
                    let ArrayBase::View { slot } = parent.base else {
                        unreachable!()
                    };
                    let span = parent.span;
                    (
                        slot,
                        vec![stmt(StmtKind::BorrowScope { view, body, parent }, span)],
                    )
                } else {
                    (view, body)
                };
                StmtKind::BorrowBox {
                    path,
                    slot,
                    view,
                    mutable,
                    body,
                }
            }
        }
    }
}

struct Body<'f, 's> {
    access: Option<(&'f str, &'f HashMap<u32, Seal>)>,
    signature: &'f SignatureLookup<'f>,
    enums: &'f [EnumType],
    structs: &'f [StructType],
    types: Option<&'f TypeLookup<'f>>,
    constants: Option<&'f ConstantLookup<'f>>,
    grants: &'f Capabilities,
    wide_enums: Option<&'f std::collections::BTreeMap<u32, segel_core::Layout>>,
    scopes: Vec<HashMap<&'s str, Binding>>,
    locals: Vec<Type>,
    arrays: Vec<ArrayType>,
    literal_initializers: Vec<Stmt>,
    view_count: usize,
    scope_loans: Vec<(ArrayBase, bool)>,
    box_loans: Vec<(usize, Vec<usize>, bool)>,
    owned_views: Vec<usize>,
    array_bytes: u32,
    loop_kind: Option<Loop>,
    result: Type,
    callees: Vec<usize>,
    requires_shared_ir: bool,
    equality_nodes: usize,
    partial: bool,
    io: bool,
}

impl<'f, 's> Body<'f, 's> {
    fn new(
        signature: &'f SignatureLookup<'f>,
        enums: &'f [EnumType],
        structs: &'f [StructType],
        globals: Globals<'f>,
        result: Type,
        partial: bool,
        io: bool,
    ) -> Self {
        Self {
            signature,
            enums,
            structs,
            access: globals.access,
            types: globals.types,
            constants: globals.constants,
            grants: globals.grants,
            wide_enums: globals.wide_enums,
            scopes: vec![HashMap::new()],
            locals: Vec::new(),
            arrays: Vec::new(),
            literal_initializers: Vec::new(),
            view_count: 0,
            scope_loans: Vec::new(),
            box_loans: Vec::new(),
            owned_views: Vec::new(),
            array_bytes: 0,
            loop_kind: None,
            result,
            callees: Vec::new(),
            requires_shared_ir: false,
            equality_nodes: 0,
            partial,
            io,
        }
    }

    fn lower(
        function: parse::Function<'s>,
        signature: &'f SignatureLookup<'f>,
        enums: &'f [EnumType],
        structs: &'f [StructType],
        globals: Globals<'f>,
        partial: bool,
    ) -> Result<(Function, Vec<usize>, bool)> {
        let mut this = Self::new(
            signature,
            enums,
            structs,
            globals,
            function.result,
            partial,
            function.io,
        );
        this.requires_shared_ir = function.result.is_float()
            || function.parameters.iter().any(|(_, _, p)| match p {
                Parameter::Scalar(ty) => ty.is_float(),
                Parameter::View(view) => view.element.is_float(),
                Parameter::Stream(_) => false,
            });
        this.check_box_element(function.result, function.span)?;
        for &(name, span, ty) in &function.parameters {
            let binding = match ty {
                Parameter::Scalar(ty) => LocalType::Scalar(ty),
                Parameter::View(ty) => {
                    if let Some(id) = ty.nominal
                        && !this
                            .prefix_view(Type::Struct(id))
                            .is_some_and(|p| p.length.is_none())
                    {
                        return Err(error("S0137", span, "this record has no nominal byte view"));
                    }
                    if this.is_affine(ty.element) {
                        return Err(error("S0115", span, "slice elements must be copyable"));
                    }
                    LocalType::View(ty)
                }
                Parameter::Stream(stream) => LocalType::Stream(stream),
            };
            this.bind(
                name,
                binding,
                function.updates_receiver && name == "self",
                span,
            )?;
        }
        let mut body = Vec::new();
        if let Some((span, condition)) = function.pre {
            let condition = this.contract(&condition)?;
            body.push(stmt(
                StmtKind::Contract {
                    condition,
                    post: false,
                },
                span,
            ));
        }
        let postcondition = if let Some((span, condition)) = function.post {
            let slot = this.slot(function.result);
            let mut bindings = HashMap::new();
            if function.result != Type::Unit {
                bindings.insert(
                    "result",
                    Binding {
                        slot,
                        ty: LocalType::Scalar(function.result),
                        mutable: false,
                    },
                );
            }
            this.scopes.push(bindings);
            let condition = this.contract(&condition)?;
            this.scopes.pop();
            Some(Postcondition {
                slot,
                condition,
                span,
            })
        } else {
            None
        };
        if function.updates_receiver && postcondition.is_some() {
            // Postconditions refer to the entry parameter. Mutate a private
            // binding in the body so that the original slot stays intact.
            let (_, span, _) = function.parameters[0];
            if this.is_affine(function.result) {
                return Err(error(
                    "S0109",
                    span,
                    "a postcondition needs a copyable mut self receiver",
                ));
            }
            let slot =
                this.insert_binding("self", LocalType::Scalar(function.result), true, span)?;
            body.push(stmt(
                StmtKind::Set {
                    slot,
                    value: local(0, span),
                },
                span,
            ));
        }
        let (statements, falls_through) = this.statements(&function.body)?;
        body.append(&mut this.literal_initializers);
        body.extend(statements);
        if falls_through && function.result != Type::Unit {
            return Err(error(
                "S0107",
                function.span,
                "the function may end without returning a value",
            ));
        }
        let affine = this
            .locals
            .iter()
            .rposition(|&ty| this.is_affine(ty))
            .map_or_else(Vec::new, |last| {
                this.locals[..=last]
                    .iter()
                    .map(|&ty| this.is_affine(ty))
                    .collect()
            });
        crate::borrowck::check(&body, &affine)?;
        this.callees.sort_unstable();
        this.callees.dedup();
        Ok((
            Function {
                name: function.name.to_owned(),
                span_offset: None,
                parameters: function
                    .parameters
                    .into_iter()
                    .map(|(_, _, ty)| ty)
                    .collect(),
                result: function.result,
                io: function.io,
                locals: this.locals,
                arrays: this.arrays,
                postcondition,
                body,
            },
            this.callees,
            this.requires_shared_ir,
        ))
    }

    fn expect_type(&self, got: Type, expected: Option<Type>, span: Span) -> Result<()> {
        if let Some(expected) = expected
            && expected != got
        {
            let expected_name = self.type_name(expected);
            let found_name = self.type_name(got);
            let message = if expected_name == found_name {
                format!("distinct nominal types share the spelling `{expected_name}`")
            } else {
                format!("expected {expected_name}, found {found_name}")
            };
            return Err(error("S0102", span, message));
        }
        Ok(())
    }

    fn type_name(&self, ty: Type) -> String {
        source_type(ty, self.structs, self.enums)
    }

    fn is_affine(&self, ty: Type) -> bool {
        match ty {
            Type::Boxed(_) => true,
            Type::Enum(id) => !self.enums[id as usize].copyable,
            Type::Struct(id) => !self.structs[id as usize].copyable,
            _ => false,
        }
    }

    fn needs_drop(&self, ty: Type) -> bool {
        segel_core::needs_drop(
            ty,
            |id| self.structs.get(id as usize),
            |id| self.enums.get(id as usize),
        )
    }

    fn reserve(&mut self, bytes: u32, span: Span) -> Result<()> {
        self.array_bytes = self
            .array_bytes
            .checked_add(bytes)
            .filter(|&bytes| bytes <= 65_536)
            .ok_or_else(|| error("S0003", span, "fixed storage exceeds 64 KiB per function"))?;
        Ok(())
    }

    fn reserve_struct(&mut self, ty: Type, span: Span) -> Result<()> {
        if matches!(ty, Type::Struct(_)) {
            let layout = structs::layout(self.structs, ty);
            self.reserve(layout.size + layout.align - 1, span)?;
        }
        Ok(())
    }

    fn struct_type(&self, name: &str, span: Span) -> Result<Type> {
        let found = if let Some(types) = self.types {
            types(name).filter(|ty| matches!(ty, Type::Struct(_)))
        } else {
            self.structs
                .iter()
                .position(|structure| structure.name == name)
                .map(|id| Type::Struct(id as u32))
        };
        found.ok_or_else(|| error("S0125", span, format!("unknown struct `{name}`")))
    }

    fn field(&self, ty: Type, name: &str, span: Span) -> Result<(usize, Type)> {
        let Type::Struct(id) = ty else {
            return Err(error("S0125", span, "field access requires a struct"));
        };
        self.structs[id as usize]
            .fields
            .iter()
            .enumerate()
            .find(|(_, field)| field.name == name)
            .map(|(index, field)| (index, field.ty))
            .ok_or_else(|| error("S0125", span, format!("unknown field `{name}`")))
    }

    fn require_field_access(&self, ty: Type, span: Span) -> Result<()> {
        if let Type::Struct(id) = ty
            && let Some((module, sealed)) = self.access
            && let Some(Seal { module: origin, .. }) = sealed.get(&id)
            && origin != module
        {
            return Err(error(
                "S0137",
                span,
                format!(
                    "only module `{origin}` may construct or mutate fields of sealed `{}`",
                    self.type_name(ty)
                ),
            ));
        }
        Ok(())
    }

    fn struct_value(
        &mut self,
        name: &str,
        fields: &[(&str, Span, parse::Expr<'s>)],
        expected: Option<Type>,
        span: Span,
    ) -> Result<(Expr, Type)> {
        let ty = self.struct_type(name, span)?;
        self.require_field_access(ty, span)?;
        self.expect_type(ty, expected, span)?;
        let Type::Struct(id) = ty else { unreachable!() };
        let size = self.structs[id as usize].fields.len();
        let mut initialized = vec![false; size];
        let mut values = Vec::with_capacity(size);
        for &(field, site, ref value) in fields {
            let (slot, ty) = self.field(ty, field, site)?;
            if std::mem::replace(&mut initialized[slot], true) {
                return Err(error(
                    "S0125",
                    site,
                    format!("field `{field}` is initialized twice"),
                ));
            }
            values.push((slot, self.expr(value, Some(ty))?.0));
        }
        if let Some(missing) = initialized.iter().position(|initialized| !initialized) {
            let field = &self.structs[id as usize].fields[missing].name;
            return Err(error(
                "S0125",
                span,
                format!("struct literal is missing field `{field}`"),
            ));
        }
        self.reserve_struct(ty, span)?;
        Ok((
            Expr {
                span,
                kind: ExprKind::Struct {
                    ty: id,
                    fields: values,
                },
            },
            ty,
        ))
    }

    fn field_assignment(
        &mut self,
        target: &parse::Expr<'s>,
        op: Option<Binary>,
        value: &parse::Expr<'s>,
        span: Span,
    ) -> Result<StmtKind> {
        let mut base = target;
        let mut names = Vec::new();
        while let parse::ExprKind::Field(structure, name) = &base.kind {
            names.push((*name, base.span));
            base = structure;
        }
        let (place, mut ty) = match &base.kind {
            parse::ExprKind::Name(name) => {
                let binding = self.lookup(name, base.span)?;
                writable(binding, name, base.span)?;
                let LocalType::Scalar(ty) = binding.ty else {
                    return Err(error(
                        "S0125",
                        base.span,
                        "field assignment requires struct storage",
                    ));
                };
                (StructPlace::Local { slot: binding.slot }, ty)
            }
            parse::ExprKind::Index(name, index) => {
                let array = self.array(name, base.span)?;
                if !array.mutable {
                    return Err(error("S0104", base.span, "the array or view is immutable"));
                }
                let (index, _) = self.expr(index, Some(Type::Usize))?;
                (
                    StructPlace::Element {
                        array: array.base,
                        index,
                        span: base.span,
                    },
                    array.element,
                )
            }
            parse::ExprKind::Deref(name) => {
                let (array, slot, ty) = self.iteration_item(name, base.span)?;
                (
                    StructPlace::Element {
                        array,
                        index: local(slot, base.span),
                        span: base.span,
                    },
                    ty,
                )
            }
            _ => {
                return Err(error(
                    "S0104",
                    base.span,
                    "field assignment requires a writable place",
                ));
            }
        };
        let mut fields = Vec::with_capacity(names.len());
        for (name, site) in names.into_iter().rev() {
            self.require_field_access(ty, site)?;
            let (field, field_ty) = self.field(ty, name, site)?;
            fields.push(field);
            ty = field_ty;
        }
        if self.needs_drop(ty) {
            return Err(error(
                "S0115",
                span,
                "use core::replace_field to recover the old owner",
            ));
        }
        let value = self.assignment_value(value, op, ty, span)?;
        Ok(StmtKind::SetField {
            place,
            fields,
            value,
            update: op,
        })
    }

    fn contract(&mut self, source: &parse::Expr<'s>) -> Result<Expr> {
        ensure_total_contract(source)?;
        self.expr(source, Some(Type::Bool)).map(|(expr, _)| expr)
    }

    fn slot(&mut self, ty: Type) -> usize {
        let n = self.locals.len();
        self.locals.push(ty);
        n
    }

    fn bind(&mut self, name: &'s str, ty: LocalType, mutable: bool, span: Span) -> Result<usize> {
        if self.scopes.last().unwrap().contains_key(name) {
            return Err(error(
                "S0101",
                span,
                format!("`{name}` is already declared in this scope"),
            ));
        }
        self.insert_binding(name, ty, mutable, span)
    }

    fn insert_binding(
        &mut self,
        name: &'s str,
        ty: LocalType,
        mutable: bool,
        span: Span,
    ) -> Result<usize> {
        let slot = match ty {
            LocalType::Scalar(ty) => {
                self.check_box_element(ty, span)?;
                self.reserve_struct(ty, span)?;
                self.slot(ty)
            }
            LocalType::MutableItem { index, .. } => index,
            LocalType::Stream(_) => 0,
            LocalType::View(_) => {
                let slot = self.view_count;
                self.view_count += 1;
                slot
            }
            LocalType::InferredArray(_) => unreachable!("array length resolved before binding"),
            LocalType::Array(ty) => self.frame_array(ty, span)?,
        };
        self.scopes
            .last_mut()
            .unwrap()
            .insert(name, Binding { slot, ty, mutable });
        Ok(slot)
    }

    fn zeroed_layout(&self, ty: Type) -> Option<segel_core::Layout> {
        segel_core::zeroed_storage_layout(
            ty,
            |id| self.structs.get(id as usize),
            |id| {
                let layout = self.wide_enums.and_then(|layouts| layouts.get(&id));
                Some((
                    self.enums.get(id as usize)?,
                    layout
                        .copied()
                        .unwrap_or(segel_core::Layout::INLINE_ENUM_STORAGE),
                ))
            },
        )
    }

    fn check_box_element(&self, ty: Type, span: Span) -> Result<()> {
        if let Type::Boxed(element) = ty
            && self.zeroed_layout(element.ty()).is_none()
        {
            return Err(error("S0114", span, "Box needs a copyable storage type"));
        }
        Ok(())
    }

    fn frame_array(&mut self, ty: ArrayType, span: Span) -> Result<usize> {
        let layout = if let Type::Enum(id) = ty.element {
            self.wide_enums
                .and_then(|layouts| layouts.get(&id))
                .copied()
                .unwrap_or(segel_core::Layout::INLINE_ENUM_STORAGE)
        } else {
            structs::layout(self.structs, ty.element)
        };
        let bytes = ty
            .length
            .checked_mul(layout.size)
            .ok_or_else(|| error("S0003", span, "array exceeds 64 KiB per function"))?;
        self.reserve(bytes.max(1), span)?;
        let slot = self.arrays.len();
        self.arrays.push(ty);
        Ok(slot)
    }

    fn array(&self, name: &str, span: Span) -> Result<ArrayBinding> {
        let binding = self.lookup(name, span)?;
        let mut array = match binding.ty {
            LocalType::Array(ty) => Ok(ArrayBinding {
                base: ArrayBase::Local(binding.slot),
                element: ty.element,
                length: Some(ty.length),
                mutable: binding.mutable,
            }),
            LocalType::View(ty) => Ok(ArrayBinding {
                base: ArrayBase::View { slot: binding.slot },
                element: ty.element,
                length: None,
                mutable: ty.mutable,
            }),
            LocalType::Scalar(ty) if self.prefix_view(ty).is_some() => Err(error(
                "S0102",
                span,
                format!("bind a slice with `let items = &{name};` before indexing or iterating"),
            )),
            LocalType::Scalar(_)
            | LocalType::MutableItem { .. }
            | LocalType::InferredArray(_)
            | LocalType::Stream(_) => Err(error(
                "S0102",
                span,
                format!("`{name}` is not an array or slice view"),
            )),
        }?;
        for &(base, exclusive) in &self.scope_loans {
            if base == array.base {
                if exclusive {
                    return Err(error(
                        "S0112",
                        span,
                        "an exclusive reborrow suspends direct access to this view",
                    ));
                }
                array.mutable = false;
            }
        }
        Ok(array)
    }

    fn word_array(&self, name: &str, span: Span) -> Result<ArrayBinding> {
        let array = self.array(name, span)?;
        if array.element != Type::U8 {
            return Err(error("S0131", span, "word access requires byte storage"));
        }
        Ok(array)
    }

    fn lookup(&self, name: &str, span: Span) -> Result<Binding> {
        self.local_binding(name).ok_or_else(|| {
            if self.constant(name).is_some() {
                error(
                    "S0104",
                    span,
                    format!("module constant `{name}` is immutable"),
                )
            } else {
                error("S0100", span, format!("unknown local `{name}`"))
            }
        })
    }

    fn local_binding(&self, name: &str) -> Option<Binding> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).copied())
    }

    fn constant(&self, name: &str) -> Option<Constant> {
        self.constants.and_then(|lookup| lookup(name))
    }

    fn scoped(&mut self, syntax: &[parse::Stmt<'s>]) -> Result<(Vec<Stmt>, bool)> {
        self.scopes.push(HashMap::new());
        let result = self.statements(syntax);
        self.scopes.pop();
        result
    }

    fn statements(&mut self, syntax: &[parse::Stmt<'s>]) -> Result<(Vec<Stmt>, bool)> {
        enum BindingScope {
            View(ScopedBorrow, usize),
            Box(usize),
        }
        let mut body = Vec::new();
        let mut falls_through = true;
        let loan_start = self.scope_loans.len();
        let box_loan_start = self.box_loans.len();
        let mut bindings = Vec::new();
        for statement in syntax {
            let span = statement.span;
            use parse::StmtKind as Source;
            let kind = match &statement.kind {
                Source::Let {
                    name,
                    mutable,
                    ty,
                    value,
                } if matches!(value.kind, parse::ExprKind::Borrow { .. }) => {
                    if *mutable {
                        return Err(error(
                            "S0111",
                            span,
                            "bind a slice with `let`; use `&mut` for exclusive access",
                        ));
                    }
                    if loan_start + bindings.len() >= 128 {
                        return Err(error(
                            "S0003",
                            span,
                            "slice binding nesting exceeds 128 levels",
                        ));
                    }
                    let (mut parent, view_type) = self.scoped_borrow(value, *ty)?;
                    if view_type.nominal.is_some()
                        && let ScopedBorrow::Slice(borrow) = &mut parent
                    {
                        self.check_text_range(borrow, &mut body);
                    }
                    let view = self.bind(name, LocalType::View(view_type), false, span)?;
                    self.start_scoped_loan(&parent, view_type);
                    bindings.push((
                        std::mem::take(&mut body),
                        BindingScope::View(parent, view),
                        span,
                    ));
                    continue;
                }
                Source::Let {
                    name,
                    mutable,
                    ty,
                    value,
                } => {
                    let initializer = self.declaration(name, *mutable, *ty, value, span)?;
                    if let StmtKind::Set { slot, .. } = initializer
                        && self.needs_drop(self.locals[slot])
                    {
                        if bindings.len() >= 128 {
                            return Err(error(
                                "S0003",
                                span,
                                "owning binding nesting exceeds 128 levels",
                            ));
                        }
                        bindings.push((std::mem::take(&mut body), BindingScope::Box(slot), span));
                    }
                    initializer
                }
                Source::Assign { place, op, value } => match &place.kind {
                    parse::ExprKind::Name(name) => {
                        let binding = self.lookup(name, place.span)?;
                        self.check_box_access(binding, &[], true, place.span)?;
                        writable(binding, name, place.span)?;
                        let LocalType::Scalar(ty) = binding.ty else {
                            return Err(error(
                                "S0004",
                                place.span,
                                "whole-array assignment is outside this profile",
                            ));
                        };
                        let right = self.assignment_value(value, *op, ty, span)?;
                        let value = if let Some(op) = op {
                            binary(*op, local(binding.slot, place.span), right, span)
                        } else {
                            right
                        };
                        StmtKind::Set {
                            slot: binding.slot,
                            value,
                        }
                    }
                    parse::ExprKind::Index(name, index) => {
                        let array = self.array(name, place.span)?;
                        if !array.mutable {
                            return Err(error(
                                "S0104",
                                place.span,
                                format!("elements of `{name}` are immutable"),
                            ));
                        }
                        let (index, _) = self.expr(index, Some(Type::Usize))?;
                        let value = self.assignment_value(value, *op, array.element, span)?;
                        StmtKind::SetElement {
                            array: array.base,
                            index,
                            value,
                            update: *op,
                            place_span: place.span,
                        }
                    }
                    parse::ExprKind::Field(..) => self.field_assignment(place, *op, value, span)?,
                    parse::ExprKind::Deref(name) => {
                        let (array, index, ty) = self.iteration_item(name, place.span)?;
                        let value = self.assignment_value(value, *op, ty, span)?;
                        StmtKind::SetElement {
                            array,
                            index: local(index, place.span),
                            value,
                            update: *op,
                            place_span: place.span,
                        }
                    }
                    _ => {
                        return Err(error(
                            "S0104",
                            place.span,
                            "expected a writable local place",
                        ));
                    }
                },
                Source::Return(value) | Source::Tail(value) => {
                    let (value, _) = self.value_at_boundary(value, Some(self.result))?;
                    falls_through = false;
                    StmtKind::Return { value }
                }
                Source::Assert(condition) => {
                    let (condition, _) = self.expr(condition, Some(Type::Bool))?;
                    StmtKind::Assert { condition }
                }
                Source::Evaluate(expr) => {
                    // Only a standalone receiver call opts into writeback.
                    // Lower it to the ordinary checked assignment, including
                    // the same argument order and cleanup on early returns.
                    if expr.receiver_call
                        && let parse::ExprKind::Call(name, false, args) = &expr.kind
                        && let Some(signature) = (self.signature)(name)
                        && signature.updates_receiver
                    {
                        let receiver = &args[0];
                        let parse::ExprKind::Name(target) = receiver.kind else {
                            return Err(error(
                                "S0136",
                                receiver.span,
                                "an updating method statement needs a mutable local receiver",
                            ));
                        };
                        let binding = self.lookup(target, receiver.span)?;
                        writable(binding, target, receiver.span)?;
                        self.check_box_access(binding, &[], true, receiver.span)?;
                        if !matches!(binding.ty, LocalType::Scalar(ty) if ty == signature.result) {
                            return Err(error(
                                "S0136",
                                receiver.span,
                                "an updating method needs the exact receiver type",
                            ));
                        }
                        let value = self.assignment_value(expr, None, signature.result, span)?;
                        body.push(stmt(
                            StmtKind::Set {
                                slot: binding.slot,
                                value,
                            },
                            span,
                        ));
                        continue;
                    }
                    if let parse::ExprKind::Call("drop_box", true, arguments) = &expr.kind {
                        let [value] = arguments.as_slice() else {
                            return Err(error(
                                "S0105",
                                expr.span,
                                "drop_box expects one owning value",
                            ));
                        };
                        let (value, ty) = self.expr(value, None)?;
                        if !self.needs_drop(ty) {
                            return Err(error(
                                "S0102",
                                value.span,
                                "expected a Box or an aggregate that owns a Box",
                            ));
                        }
                        body.push(stmt(StmtKind::DropBox { value }, span));
                        continue;
                    }
                    if let parse::ExprKind::WordAccess {
                        array,
                        index,
                        word,
                        order,
                        value: Some(value),
                    } = &expr.kind
                    {
                        let array = self.word_array(array, expr.span)?;
                        if let Some(word) = word {
                            check_word_type(*word, expr.span)?;
                        }
                        if !array.mutable {
                            return Err(error(
                                "S0104",
                                expr.span,
                                "word store requires writable byte storage",
                            ));
                        }
                        let (index, _) = self.expr(index, Some(Type::Usize))?;
                        let (value, word) = self.expr(value, *word)?;
                        check_word_type(word, expr.span)?;
                        body.push(stmt(
                            StmtKind::StoreWord {
                                array: array.base,
                                index,
                                value,
                                word,
                                order: *order,
                            },
                            expr.span,
                        ));
                        continue;
                    }
                    let (value, ty) = self.expr(expr, None)?;
                    if self.needs_drop(ty) {
                        return Err(error(
                            "S0115",
                            span,
                            "bind the returned owner or release it with core::drop_box",
                        ));
                    }
                    StmtKind::Evaluate { value }
                }
                Source::BoxScope {
                    element,
                    initial,
                    owner,
                    body,
                    on_failure,
                } => {
                    let input_type = if element.is_slice() {
                        Type::Usize
                    } else {
                        element.ty()
                    };
                    let (initial, _) = self.value_at_boundary(initial, Some(input_type))?;
                    self.scopes.push(HashMap::new());
                    let slot = self.bind(
                        owner.0,
                        LocalType::Scalar(Type::Boxed(*element)),
                        true,
                        owner.1,
                    )?;
                    let (body, falls) = self.statements(body)?;
                    self.scopes.pop();
                    let on_failure = on_failure
                        .as_ref()
                        .map(|body| self.scoped(body))
                        .transpose()?;
                    falls_through &= falls || on_failure.as_ref().is_some_and(|(_, falls)| *falls);
                    let on_failure = on_failure.map(|(body, _)| body);
                    if element.is_slice() {
                        StmtKind::BoxSliceScope {
                            slot,
                            count: initial,
                            body,
                            on_failure,
                        }
                    } else {
                        StmtKind::BoxScope {
                            slot,
                            initial,
                            body,
                            on_failure,
                        }
                    }
                }
                Source::OpenBox { owner, view, body } => {
                    let (owner, element) = self.box_value(owner)?;
                    self.scopes.push(HashMap::new());
                    let ty = ViewType {
                        nominal: None,
                        element: element.ty(),
                        mutable: true,
                    };
                    let view = self.bind(view.0, LocalType::View(ty), true, view.1)?;
                    self.owned_views.push(view);
                    let (body, falls) = self.statements(body)?;
                    self.owned_views.pop();
                    self.scopes.pop();
                    falls_through &= falls;
                    StmtKind::OpenBox { owner, view, body }
                }
                Source::Scope(inner) => {
                    let (inner, falls) = self.scoped(inner)?;
                    body.extend(inner);
                    falls_through &= falls;
                    continue;
                }
                Source::BorrowScope { parent, view, body } => {
                    let (parent, ty) = self.scoped_borrow(parent, None)?;
                    self.scopes.push(HashMap::new());
                    let view = self.bind(view.0, LocalType::View(ty), false, view.1)?;
                    self.start_scoped_loan(&parent, ty);
                    let lowered = self.statements(body);
                    match parent {
                        ScopedBorrow::Slice(_) => {
                            self.scope_loans.pop();
                        }
                        ScopedBorrow::Owned { .. } => {
                            self.box_loans.pop();
                        }
                    }
                    self.scopes.pop();
                    let (body, falls) = lowered?;
                    falls_through &= falls;
                    parent.scope(view, body)
                }
                Source::SplitView {
                    parent,
                    at,
                    left,
                    right,
                    body,
                } => {
                    let (parent, ty) = self.split_parent(parent)?;
                    let (at, _) = self.expr(at, Some(Type::Usize))?;
                    self.scopes.push(HashMap::new());
                    let left = self.bind(left.0, LocalType::View(ty), false, left.1)?;
                    let right = self.bind(right.0, LocalType::View(ty), false, right.1)?;
                    self.scope_loans.push((parent.base, true));
                    let lowered = self.statements(body);
                    self.scope_loans.pop();
                    self.scopes.pop();
                    let (body, falls) = lowered?;
                    falls_through &= falls;
                    StmtKind::SplitView {
                        parent: Box::new(parent),
                        at,
                        left,
                        right,
                        body,
                    }
                }
                Source::Alloc {
                    size,
                    initializer,
                    element,
                    view,
                    body,
                    on_failure,
                } => {
                    let (size, _) = self.expr(size, Some(Type::Usize))?;
                    if self.zeroed_layout(*element).is_none() {
                        return Err(error(
                            "S0114",
                            span,
                            "allocation elements must be zero-initializable copyable storage types",
                        ));
                    }
                    let ty = ViewType {
                        nominal: None,
                        element: *element,
                        mutable: true,
                    };
                    let initializer = initializer
                        .as_ref()
                        .map(|value| self.expr(value, Some(*element)).map(|(value, _)| value))
                        .transpose()?;
                    self.scopes.push(HashMap::new());
                    let slot = self.bind(view.0, LocalType::View(ty), true, view.1)?;
                    self.owned_views.push(slot);
                    let lowered = self.statements(body);
                    self.owned_views.pop();
                    self.scopes.pop();
                    let (mut body, falls) = lowered?;
                    if let Some(initializer) = initializer {
                        self.reserve_struct(*element, initializer.span)?;
                        let value = self.slot(*element);
                        let index = self.slot(Type::Usize);
                        body.splice(..0, fill_allocation(slot, value, index, initializer));
                    }
                    let on_failure = on_failure
                        .as_ref()
                        .map(|body| self.scoped(body))
                        .transpose()?;
                    falls_through &= falls || on_failure.as_ref().is_some_and(|(_, falls)| *falls);
                    StmtKind::AllocScope {
                        size,
                        element: *element,
                        view: slot,
                        body,
                        on_failure: on_failure.map(|(body, _)| body),
                    }
                }
                Source::Free { target } => {
                    let parse::ExprKind::Name(name) = &target.kind else {
                        return Err(error(
                            "S0114",
                            target.span,
                            "free requires the original allocation",
                        ));
                    };
                    let binding = self.lookup(name, target.span)?;
                    if !matches!(binding.ty, LocalType::View(_))
                        || !self.owned_views.contains(&binding.slot)
                    {
                        return Err(error(
                            "S0114",
                            target.span,
                            "free requires the original allocation",
                        ));
                    }
                    if !self.array(name, target.span)?.mutable {
                        return Err(error("S0112", target.span, "cannot free a borrowed buffer"));
                    }
                    StmtKind::Free { view: binding.slot }
                }
                Source::If(condition, yes, no) => {
                    let (condition, _) = self.expr(condition, Some(Type::Bool))?;
                    let (then_body, yes_falls) = self.scoped(yes)?;
                    let (else_body, no_falls) = self.scoped(no)?;
                    falls_through &= yes_falls || no_falls;
                    StmtKind::If {
                        condition,
                        then_body,
                        else_body,
                    }
                }
                Source::Match(input, arms) => {
                    let (input, ty) = self.expr(input, None)?;
                    let shapes = self.match_shapes(ty, arms, span)?;
                    let mut lowered = Vec::with_capacity(arms.len());
                    let mut any_fallthrough = false;
                    for ((_, arm), shape) in arms.iter().zip(shapes) {
                        self.scopes.push(HashMap::new());
                        let bind = self.arm_binding(&shape, span)?;
                        let (body, falls) = self.statements(arm)?;
                        self.scopes.pop();
                        any_fallthrough |= falls;
                        lowered.push(MatchArm {
                            tag: shape.tag,
                            bind,
                            literal: shape.literal,
                            body,
                        });
                    }
                    falls_through &= any_fallthrough;
                    StmtKind::Match {
                        input,
                        arms: lowered,
                    }
                }
                Source::While(condition, inner) => {
                    let condition = condition
                        .as_ref()
                        .map(|value| self.expr(value, Some(Type::Bool)).map(|(expr, _)| expr))
                        .transpose()?;
                    let kind = if condition.is_some() {
                        Loop::While
                    } else {
                        Loop::Unconditional { breaks: false }
                    };
                    let outer = self.loop_kind.replace(kind);
                    let result = self.scoped(inner);
                    let finished = std::mem::replace(&mut self.loop_kind, outer);
                    if let Some(Loop::Unconditional { breaks }) = finished {
                        falls_through &= breaks;
                    }
                    StmtKind::While {
                        condition,
                        body: result?.0,
                    }
                }
                Source::For(name, low, high, inner) => {
                    let ty = match self.hint(low).or_else(|| self.hint(high)) {
                        Some(bound_type) => bound_type,
                        None => range::infer(self, name, low, high, inner)?,
                    };
                    integer(ty, span)?;
                    let (low, _) = self.expr(low, Some(ty))?;
                    let (high, _) = self.expr(high, Some(ty))?;
                    self.scopes.push(HashMap::new());
                    let index = self.bind(name, LocalType::Scalar(ty), false, span)?;
                    let bound = self.slot(ty);
                    body.push(stmt(
                        StmtKind::Set {
                            slot: index,
                            value: low,
                        },
                        span,
                    ));
                    body.push(stmt(
                        StmtKind::Set {
                            slot: bound,
                            value: high,
                        },
                        span,
                    ));
                    let loop_kind = Loop::For {
                        slot: index,
                        ty,
                        span,
                    };
                    let outer = self.loop_kind.replace(loop_kind);
                    let result = self.statements(inner);
                    self.scopes.pop();
                    self.loop_kind = outer;
                    let (mut inner, falls) = result?;
                    if falls {
                        inner.push(latch(loop_kind).unwrap());
                    }
                    let condition =
                        binary(Binary::Lt, local(index, span), local(bound, span), span);
                    StmtKind::While {
                        condition: Some(condition),
                        body: inner,
                    }
                }
                Source::ForEach {
                    name,
                    source,
                    mutable,
                    body: inner,
                } => {
                    let array = self.array(source, span)?;
                    if *mutable && !array.mutable {
                        return Err(error(
                            "S0111",
                            span,
                            "mutable iteration requires a mutable array or exclusive slice reference",
                        ));
                    }
                    let index = self.slot(Type::Usize);
                    let length = self.array_length(source, span)?.0;
                    body.push(stmt(
                        StmtKind::Set {
                            slot: index,
                            value: Expr {
                                span,
                                kind: ExprKind::Const {
                                    value: Value::Int(Type::Usize, 0),
                                },
                            },
                        },
                        span,
                    ));
                    self.scopes.push(HashMap::new());
                    let item = if *mutable {
                        LocalType::MutableItem {
                            base: array.base,
                            index,
                            element: array.element,
                        }
                    } else {
                        LocalType::Scalar(array.element)
                    };
                    let item_slot = self.bind(name, item, false, span)?;
                    if !*mutable {
                        self.reserve_struct(array.element, span)?;
                    }
                    let loop_kind = Loop::For {
                        slot: index,
                        ty: Type::Usize,
                        span,
                    };
                    let outer = self.loop_kind.replace(loop_kind);
                    self.scope_loans.push((array.base, *mutable));
                    let result = self.statements(inner);
                    self.scope_loans.pop();
                    self.scopes.pop();
                    self.loop_kind = outer;
                    let (mut inner, falls) = result?;
                    if !mutable {
                        let value = Expr {
                            span,
                            kind: ExprKind::Element {
                                array: array.base,
                                index: Box::new(local(index, span)),
                            },
                        };
                        inner.insert(
                            0,
                            stmt(
                                StmtKind::Set {
                                    slot: item_slot,
                                    value,
                                },
                                span,
                            ),
                        );
                    }
                    if falls {
                        inner.push(latch(loop_kind).unwrap());
                    }
                    StmtKind::While {
                        condition: Some(binary(
                            Binary::Lt,
                            local(index, span),
                            Expr { span, kind: length },
                            span,
                        )),
                        body: inner,
                    }
                }
                Source::Break | Source::Continue => {
                    let kind = self.loop_kind.ok_or_else(|| {
                        error("S0106", span, "loop control needs an enclosing loop")
                    })?;
                    falls_through = false;
                    if matches!(statement.kind, Source::Break) {
                        if let Some(Loop::Unconditional { breaks }) = &mut self.loop_kind {
                            *breaks = true;
                        }
                        StmtKind::Break
                    } else {
                        body.extend(latch(kind));
                        StmtKind::Continue
                    }
                }
            };
            body.push(stmt(kind, span));
        }
        self.scope_loans.truncate(loan_start);
        self.box_loans.truncate(box_loan_start);
        for (mut prefix, binding, span) in bindings.into_iter().rev() {
            let scope = match binding {
                BindingScope::View(parent, view) => parent.scope(view, body),
                BindingScope::Box(slot) => StmtKind::OwnerScope { slot, body },
            };
            prefix.push(stmt(scope, span));
            body = prefix;
        }
        Ok((body, falls_through))
    }

    fn declaration(
        &mut self,
        name: &'s str,
        mutable: bool,
        annotation: Option<LocalType>,
        value: &parse::Expr<'s>,
        span: Span,
    ) -> Result<StmtKind> {
        use parse::ExprKind as Ast;
        if matches!(annotation, Some(LocalType::View(_))) {
            return Err(error(
                "S0111",
                span,
                "initialize a slice binding with a borrow",
            ));
        }
        let (length, inferred) = match &value.kind {
            Ast::Array(elements) => (
                elements.len() as u32,
                elements.iter().find_map(|e| self.hint(e)),
            ),
            Ast::Repeat(value, count) => (*count, self.hint(value)),
            Ast::ByteString(bytes) => (bytes.len() as u32, Some(Type::U8)),
            _ => {
                let expected = match annotation {
                    Some(LocalType::Scalar(ty)) => Some(ty),
                    None => None,
                    _ => {
                        return Err(error(
                            "S0004",
                            span,
                            "fixed array declarations require an array literal",
                        ));
                    }
                };
                let (value, ty) = self.value_at_boundary(value, expected)?;
                let shadows = !mutable
                    && is_primitive(ty)
                    && self.scopes.last().unwrap().get(name).is_some_and(|binding| {
                        !binding.mutable
                            && matches!(binding.ty, LocalType::Scalar(previous) if is_primitive(previous))
                    });
                let ty = LocalType::Scalar(ty);
                let slot = if shadows {
                    self.insert_binding(name, ty, mutable, span)?
                } else {
                    self.bind(name, ty, mutable, span)?
                };
                return Ok(StmtKind::Set { slot, value });
            }
        };
        let mut first = None;
        let element = match annotation {
            Some(LocalType::Array(ty)) => {
                if ty.length != length {
                    return Err(error(
                        "S0110",
                        span,
                        format!("expected {} array elements, found {length}", ty.length),
                    ));
                }
                ty.element
            }
            Some(LocalType::InferredArray(element)) => element,
            None => match inferred {
                Some(ty) => ty,
                None => {
                    // With no concrete hint, let the first expression choose its own
                    // default precision. Keep the checked operand so we visit it once.
                    let source = match &value.kind {
                        Ast::Array(elements) => elements.first().ok_or_else(|| {
                            error("S0102", span, "empty array needs an element type")
                        })?,
                        Ast::Repeat(value, _) => value.as_ref(),
                        _ => unreachable!(),
                    };
                    let (expr, ty) = self.expr(source, None)?;
                    first = Some(expr);
                    ty
                }
            },
            _ => {
                return Err(error(
                    "S0102",
                    span,
                    "an array literal requires an array type",
                ));
            }
        };
        if self.is_affine(element) {
            return Err(error("S0115", span, "array elements must be copyable"));
        }
        if matches!(value.kind, Ast::ByteString(_)) {
            self.expect_type(Type::U8, Some(element), span)?;
        }
        let ty = LocalType::Array(ArrayType { element, length });
        match &value.kind {
            Ast::Array(elements) => {
                let mut checked = Vec::with_capacity(elements.len());
                checked.extend(first);
                for value in &elements[checked.len()..] {
                    checked.push(self.expr(value, Some(element))?.0);
                }
                let array = self.bind(name, ty, mutable, span)?;
                Ok(StmtKind::InitArray {
                    array,
                    elements: checked,
                })
            }
            Ast::Repeat(value, _) => {
                let value = match first {
                    Some(expr) => expr,
                    None => self.expr(value, Some(element))?.0,
                };
                let array = self.bind(name, ty, mutable, span)?;
                Ok(StmtKind::FillArray { array, value })
            }
            Ast::ByteString(bytes) => {
                let array = self.bind(name, ty, mutable, span)?;
                Ok(StmtKind::InitBytes {
                    array,
                    bytes: bytes.clone(),
                })
            }
            _ => unreachable!(),
        }
    }

    fn assignment_value(
        &mut self,
        value: &parse::Expr<'s>,
        op: Option<Binary>,
        ty: Type,
        span: Span,
    ) -> Result<Expr> {
        let Some(op) = op else {
            return self.value_at_boundary(value, Some(ty)).map(|v| v.0);
        };
        inferred_operator_type(op, ty, span)?;
        let expected = if is_shift(op) { Type::Usize } else { ty };
        if bitwise(op) {
            self.value_at_boundary(value, Some(expected)).map(|v| v.0)
        } else {
            self.expr(value, Some(expected)).map(|v| v.0)
        }
    }

    fn hint(&self, expression: &parse::Expr<'s>) -> Option<Type> {
        use parse::ExprKind::*;
        match &expression.kind {
            Unit => Some(Type::Unit),
            Hole(ty) | Ascribe(ty, _) => Some(*ty),
            Bool(_) | Unary(segel_core::Unary::Not, _) => Some(Type::Bool),
            Int(_, ty) | Float(_, ty) => *ty,
            Variant { qualifier, .. } => qualifier
                .and_then(|name| self.named_enum(name))
                .map(Type::Enum),
            Name(name) => match self.local_binding(name).map(|binding| binding.ty) {
                Some(LocalType::Scalar(ty)) => Some(ty),
                Some(_) => None,
                None => self.constant(name).map(|value| value.ty),
            },
            Array(_) | Repeat(..) | ByteString(_) | Match(..) | Borrow { .. } => None,
            If(_, yes, no) => self.hint(yes).or_else(|| self.hint(no)),
            Try(input) => self.result_payloads(self.hint(input)?).map(|(_, ok, _)| ok),
            Deref(name) => self
                .iteration_item(name, expression.span)
                .ok()
                .map(|(_, _, ty)| ty),
            Index(name, _) => self.array(name, expression.span).ok().map(|ty| ty.element),
            WordAccess { word, value, .. } => {
                if value.is_some() {
                    Some(Type::Unit)
                } else {
                    *word
                }
            }
            Field(base, field) => {
                if *field == "len"
                    && matches!(&base.kind, Name(name) if self.array(name, base.span).is_ok())
                {
                    Some(Type::Usize)
                } else {
                    self.hint(base).and_then(|ty| {
                        self.field(ty, field, expression.span)
                            .ok()
                            .map(|(_, ty)| ty)
                    })
                }
            }
            Struct(name, _) => self.struct_type(name, expression.span).ok(),
            Call("len", true, _) => Some(Type::Usize),
            Unary(_, input) => self.hint(input),
            Binary(op, ..) if comparison(*op) || logical(*op) => Some(Type::Bool),
            Binary(op, lhs, rhs) if bitwise(*op) => bitwise_hint(self.hint(lhs), self.hint(rhs)),
            Binary(op, lhs, rhs) => self
                .hint(lhs)
                .or_else(|| if is_shift(*op) { None } else { self.hint(rhs) }),
            Cast(ty, _, _) => Some(*ty),
            Call(name, false, _) => (self.signature)(name).map(|signature| signature.result),
            Call(_, true, operands) => operands.first().and_then(|arg| self.hint(arg)),
            StreamIo { result, .. } => Some(*result),
            Application(operation, _) => Some(operation.result()),
        }
    }

    fn result_payloads(&self, ty: Type) -> Option<(u32, Type, Type)> {
        let Type::Enum(id) = ty else { return None };
        let definition = &self.enums[id as usize];
        if definition.name != "Result" {
            return None;
        }
        Some((
            id,
            definition.variants[0].payload?,
            definition.variants[1].payload?,
        ))
    }

    fn expr(&mut self, source: &parse::Expr<'s>, expected: Option<Type>) -> Result<(Expr, Type)> {
        self.expression(source, expected, false, false)
    }

    fn value_at_boundary(
        &mut self,
        source: &parse::Expr<'s>,
        expected: Option<Type>,
    ) -> Result<(Expr, Type)> {
        self.expression(source, expected, true, false)
    }

    fn box_value(&mut self, source: &parse::Expr<'s>) -> Result<(Expr, segel_core::BoxElement)> {
        let (value, ty) = self.expr(source, None)?;
        match ty {
            Type::Boxed(element) => Ok((value, element)),
            _ => Err(error("S0102", source.span, "expected a Box value")),
        }
    }

    fn expression(
        &mut self,
        source: &parse::Expr<'s>,
        expected: Option<Type>,
        widen: bool,
        projecting: bool,
    ) -> Result<(Expr, Type)> {
        use parse::ExprKind as Ast;
        let span = source.span;
        let (kind, ty) = match &source.kind {
            Ast::Hole(ty) if self.partial => (
                ExprKind::Local {
                    slot: self.slot(*ty),
                },
                *ty,
            ),
            Ast::Hole(_) => return Err(error("S0200", span, "unresolved implementation hole")),
            Ast::Ascribe(ty, value) => {
                self.expect_type(*ty, expected, span)?;
                return self.expr(value, Some(*ty));
            }
            Ast::Unit => (ExprKind::Const { value: Value::Unit }, Type::Unit),
            Ast::Bool(value) => (
                ExprKind::Const {
                    value: Value::Bool(*value),
                },
                Type::Bool,
            ),
            Ast::Float(text, suffix) => {
                let ty = suffix.or(expected).unwrap_or(Type::F64);
                let clean = text.contains('_').then(|| text.replace('_', ""));
                let clean = clean.as_deref().unwrap_or(text);
                let value = match ty {
                    Type::F32 => clean
                        .parse::<f32>()
                        .ok()
                        .filter(|x| x.is_finite())
                        .map(|x| Value::F32(x.to_bits())),
                    Type::F64 => clean
                        .parse::<f64>()
                        .ok()
                        .filter(|x| x.is_finite())
                        .map(|x| Value::F64(x.to_bits())),
                    _ => {
                        return Err(error(
                            "S0102",
                            span,
                            "a floating literal requires f32 or f64",
                        ));
                    }
                }
                .ok_or_else(|| {
                    error(
                        "S0103",
                        span,
                        format!("floating literal out of range for {}", display(ty)),
                    )
                })?;
                (ExprKind::Const { value }, ty)
            }
            Ast::Int(value, suffix) => {
                let ty = suffix.or(expected).unwrap_or(Type::I32);
                (literal(*value, false, ty, span)?, ty)
            }
            Ast::Try(input) => {
                let Some((return_enum, _, error_type)) = self.result_payloads(self.result) else {
                    return Err(error(
                        "S0123",
                        span,
                        "`?` requires a function returning `Result`",
                    ));
                };
                let (input, ty) = self.expr(input, None)?;
                let Some((_, success, operand_error)) = self.result_payloads(ty) else {
                    return Err(error("S0123", span, "`?` expects a `Result` operand"));
                };
                if error_type != operand_error {
                    return Err(error(
                        "S0123",
                        span,
                        "the operand and the function must use the same `Result` error type",
                    ));
                }
                (
                    ExprKind::Propagate {
                        input: Box::new(input),
                        success,
                        return_enum,
                    },
                    success,
                )
            }
            Ast::Name(name) => {
                if let Some(binding) = self.local_binding(name) {
                    if !projecting {
                        self.check_box_access(binding, &[], true, span)?;
                    }
                    let LocalType::Scalar(ty) = binding.ty else {
                        return Err(error(
                            "S0004",
                            span,
                            "whole-array value expressions are outside this profile",
                        ));
                    };
                    (ExprKind::Local { slot: binding.slot }, ty)
                } else if let Some(value) = self.constant(name) {
                    (
                        ExprKind::Const {
                            value: value.value(),
                        },
                        value.ty,
                    )
                } else {
                    return Err(error("S0100", span, format!("unknown local `{name}`")));
                }
            }
            Ast::Match(input, arms) => {
                let (input, ty) = self.expr(input, None)?;
                let shapes = self.match_shapes(ty, arms, span)?;
                let mut context = expected;
                for ((_, body), shape) in arms.iter().zip(&shapes) {
                    if context.is_some() {
                        break;
                    }
                    let mut names = HashMap::new();
                    if let Some((name, ty)) = shape.payload {
                        names.insert(
                            name,
                            Binding {
                                slot: 0,
                                ty: LocalType::Scalar(ty),
                                mutable: false,
                            },
                        );
                    }
                    self.scopes.push(names);
                    context = self.hint(body);
                    self.scopes.pop();
                }
                let mut lowered = Vec::with_capacity(arms.len());
                for ((_, body), shape) in arms.iter().zip(shapes) {
                    self.scopes.push(HashMap::new());
                    let bind = self.arm_binding(&shape, span)?;
                    let (body, ty) = self.expr(body, context)?;
                    self.scopes.pop();
                    context = Some(ty);
                    lowered.push(MatchArm {
                        tag: shape.tag,
                        bind,
                        literal: shape.literal,
                        body,
                    });
                }
                let result = context.expect("nonempty match");
                if self.needs_drop(result) {
                    return Err(error(
                        "S0115",
                        span,
                        "use a local assignment to join owning values",
                    ));
                }
                (
                    ExprKind::Match {
                        input: Box::new(input),
                        arms: lowered,
                        result,
                    },
                    result,
                )
            }
            Ast::If(condition, yes, no) => {
                let (condition, _) = self.expr(condition, Some(Type::Bool))?;
                let context = expected
                    .or_else(|| self.hint(yes))
                    .or_else(|| self.hint(no));
                let (yes, result) = self.expr(yes, context)?;
                if !is_primitive(result) {
                    return Err(error(
                        "S0004",
                        span,
                        "a value conditional requires primitive arms",
                    ));
                }
                let (no, _) = self.expr(no, Some(result))?;
                (
                    ExprKind::If {
                        condition: Box::new(condition),
                        then_value: Box::new(yes),
                        else_value: Box::new(no),
                        result,
                    },
                    result,
                )
            }
            Ast::Variant {
                qualifier,
                name,
                arguments,
            } => {
                let id = self.variant_type(*qualifier, expected, span)?;
                let definition = &self.enums[id as usize];
                let (tag, variant) = definition
                    .variants
                    .iter()
                    .enumerate()
                    .find(|(_, v)| v.name == *name)
                    .ok_or_else(|| {
                        error(
                            "S0121",
                            span,
                            format!("enum `{}` has no variant `{name}`", definition.name),
                        )
                    })?;
                let payload = match (variant.payload, arguments.as_slice()) {
                    (Some(ty), [value]) => Some(Box::new(self.expr(value, Some(ty))?.0)),
                    (None, []) => None,
                    (expected, _) => {
                        return Err(error(
                            "S0105",
                            span,
                            format!(
                                "variant `{name}` expects {} arguments",
                                usize::from(expected.is_some())
                            ),
                        ));
                    }
                };
                (
                    ExprKind::Variant {
                        ty: id,
                        tag: tag as u32,
                        payload,
                    },
                    Type::Enum(id),
                )
            }
            Ast::Array(_) | Ast::Repeat(..) | Ast::ByteString(_) => {
                return Err(error(
                    "S0004",
                    span,
                    "array literals currently initialize named locals",
                ));
            }
            Ast::Index(name, index) => {
                let array = self.array(name, span)?;
                let (index, _) = self.expr(index, Some(Type::Usize))?;
                self.reserve_struct(array.element, span)?;
                (
                    ExprKind::Element {
                        array: array.base,
                        index: Box::new(index),
                    },
                    array.element,
                )
            }
            Ast::WordAccess {
                array,
                index,
                word,
                order,
                value,
            } => {
                if value.is_some() {
                    return Err(error(
                        "S0131",
                        span,
                        "word stores must be standalone statements",
                    ));
                }
                let array = self.word_array(array, span)?;
                let word = word.or(expected).ok_or_else(|| {
                    error(
                        "S0131",
                        span,
                        "word load needs an expected integer type or an explicit type argument",
                    )
                })?;
                check_word_type(word, span)?;
                let (index, _) = self.expr(index, Some(Type::Usize))?;
                (
                    ExprKind::LoadWord {
                        array: array.base,
                        index: Box::new(index),
                        word,
                        order: *order,
                    },
                    word,
                )
            }
            Ast::StreamIo {
                stream,
                capability,
                buffer,
                result,
            } => {
                self.require_io(span)?;
                self.stream_argument(capability, *stream)?;
                let buffer = self.borrow_argument(
                    buffer,
                    ViewType {
                        nominal: None,
                        element: Type::U8,
                        mutable: matches!(stream, Stream::Stdin),
                    },
                )?;
                let Type::Enum(id) = *result else {
                    unreachable!("host result type")
                };
                (
                    ExprKind::StreamIo {
                        stream: *stream,
                        buffer: Box::new(buffer),
                        result: id,
                    },
                    *result,
                )
            }
            Ast::Application(operation, input) => {
                if !operation.granted(self.grants) {
                    return Err(error(
                        "S0133",
                        span,
                        format!(
                            "this host operation requires the project capability `{}`",
                            operation.grant()
                        ),
                    ));
                }
                self.require_io(span)?;
                let argument = operation
                    .argument()
                    .map(|ty| {
                        let arg = input.as_ref().expect("parsed host operand");
                        if !operation.takes_input_name() {
                            return self
                                .value_at_boundary(arg, Some(ty))
                                .map(|(expr, _)| Box::new(expr));
                        }
                        let Ast::Variant {
                            qualifier: None,
                            name,
                            arguments,
                        } = &arg.kind
                        else {
                            return Err(error(
                                "S0133",
                                arg.span,
                                "expected a named manifest action or group, for example `.jump`",
                            ));
                        };
                        if !arguments.is_empty() {
                            return Err(error(
                                "S0133",
                                arg.span,
                                "manifest input names take no payload",
                            ));
                        }
                        let config = self.grants.input.as_ref().expect("checked input grant");
                        let index = if *operation == segel_core::ApplicationOp::HeldMask {
                            config.group(name).ok_or_else(|| {
                                error("S0133", arg.span, format!("unknown input group `.{name}`"))
                            })?
                        } else {
                            config.action(name).ok_or_else(|| {
                                error("S0133", arg.span, format!("unknown input action `.{name}`"))
                            })?
                        };
                        Ok(Box::new(Expr {
                            span: arg.span,
                            kind: ExprKind::Const {
                                value: Value::Int(Type::U32, u64::from(index)),
                            },
                        }))
                    })
                    .transpose()?;
                let buffer = operation
                    .has_buffer()
                    .then(|| {
                        self.borrow_argument(
                            input.as_ref().expect("parsed host buffer"),
                            ViewType {
                                nominal: None,
                                element: Type::U8,
                                mutable: false,
                            },
                        )
                        .map(Box::new)
                    })
                    .transpose()?;
                (
                    ExprKind::Application {
                        operation: *operation,
                        argument,
                        buffer,
                    },
                    operation.result(),
                )
            }
            Ast::Struct(name, fields) => return self.struct_value(name, fields, expected, span),
            Ast::Field(base, field) => {
                if *field == "len"
                    && let Ast::Name(name) = base.kind
                    && matches!(
                        self.lookup(name, base.span)?.ty,
                        LocalType::Array(_) | LocalType::View(_)
                    )
                {
                    self.array_length(name, span)?
                } else {
                    let (base, ty) = self.expression(base, None, false, true)?;
                    if self.needs_drop(ty)
                        && !matches!(base.kind, ExprKind::Local { .. } | ExprKind::Field { .. })
                    {
                        return Err(error(
                            "S0115",
                            span,
                            "bind the owning struct before reading a field",
                        ));
                    }
                    let (field, ty) = self.field(ty, field, span)?;
                    if !projecting && self.is_affine(ty) {
                        return Err(error(
                            "S0115",
                            span,
                            "move the enclosing struct to transfer a non-copyable field",
                        ));
                    }
                    (
                        ExprKind::Field {
                            base: Box::new(base),
                            field,
                        },
                        ty,
                    )
                }
            }
            Ast::Deref(name) => {
                let (array, index, element) = self.iteration_item(name, span)?;
                self.reserve_struct(element, span)?;
                (
                    ExprKind::Element {
                        array,
                        index: Box::new(local(index, span)),
                    },
                    element,
                )
            }
            Ast::Borrow { .. } => {
                return Err(error(
                    "S0111",
                    span,
                    "use a slice borrow in an argument, a `let` binding, or a `with` block",
                ));
            }
            Ast::Call("len", true, args) => {
                let [
                    parse::Expr {
                        kind: Ast::Name(name),
                        ..
                    },
                ] = args.as_slice()
                else {
                    return Err(error(
                        "S0105",
                        span,
                        "the length intrinsic expects a named array",
                    ));
                };
                self.array_length(name, span)?
            }
            Ast::Call("replace_field", true, args) => {
                let [
                    parse::Expr {
                        kind: Ast::Field(base, name),
                        ..
                    },
                    replacement,
                ] = args.as_slice()
                else {
                    return Err(error(
                        "S0115",
                        span,
                        "replace_field expects local.field and a replacement",
                    ));
                };
                let Ast::Name(local) = base.kind else {
                    return Err(error(
                        "S0115",
                        span,
                        "replace_field requires a named record",
                    ));
                };
                let binding = self.lookup(local, span)?;
                let LocalType::Scalar(ty @ Type::Struct(_)) = binding.ty else {
                    return Err(error("S0115", span, "replace_field requires a record"));
                };
                writable(binding, local, span)?;
                self.require_field_access(ty, span)?;
                self.check_box_access(binding, &[], true, span)?;
                let (field, result) = self.field(ty, name, span)?;
                self.reserve_struct(result, span)?;
                let (value, _) = self.expr(replacement, Some(result))?;
                self.requires_shared_ir = true;
                (
                    ExprKind::ExchangeField {
                        slot: binding.slot,
                        field,
                        value: Box::new(value),
                    },
                    result,
                )
            }
            Ast::Call("take_field", true, args) => {
                let [
                    parse::Expr {
                        kind: Ast::Field(base, field),
                        ..
                    },
                ] = args.as_slice()
                else {
                    return Err(error("S0115", span, "take_field requires one local.field"));
                };
                let Ast::Name(name) = base.kind else {
                    return Err(error("S0115", span, "take_field requires a named record"));
                };
                let binding = self.lookup(name, span)?;
                let LocalType::Scalar(ty @ Type::Struct(id)) = binding.ty else {
                    return Err(error("S0115", span, "take_field requires a record"));
                };
                self.require_field_access(ty, span)?;
                self.check_box_access(binding, &[], true, span)?;
                let (field, result) = self.field(ty, field, span)?;
                if !self.needs_drop(result)
                    || self.structs[id as usize]
                        .fields
                        .iter()
                        .enumerate()
                        .any(|(i, f)| i != field && self.is_affine(f.ty))
                {
                    return Err(error(
                        "S0115",
                        span,
                        "take_field requires one owning field and copyable siblings",
                    ));
                }
                (
                    ExprKind::TakeField {
                        slot: binding.slot,
                        field,
                    },
                    result,
                )
            }
            Ast::Call(name @ ("pop_count" | "abs" | "sqrt"), true, args) => {
                let [input] = args.as_slice() else {
                    return Err(error("S0105", span, format!("{name} expects one operand")));
                };
                let (input, ty) = self.expr(input, expected)?;
                let operator = if *name == "sqrt" {
                    Unary::Sqrt
                } else if *name == "abs" {
                    Unary::Abs
                } else {
                    Unary::PopCount
                };
                check_unary_type(operator, ty, span)?;
                (
                    ExprKind::Unary {
                        operator,
                        input: Box::new(input),
                    },
                    ty,
                )
            }
            Ast::Call(name @ ("extract_bits" | "insert_bits"), true, args) => {
                return self.bit_field(*name == "insert_bits", args, expected, span);
            }
            Ast::Unary(Unary::Neg, input) if matches!(input.kind, Ast::Int(..)) => {
                let Ast::Int(bits, suffix) = input.kind else {
                    unreachable!()
                };
                let ty = suffix.or(expected).unwrap_or(Type::I32);
                (literal(bits, true, ty, span)?, ty)
            }
            Ast::Unary(operator, input) => {
                let (input, ty) = self.expr(
                    input,
                    if *operator == Unary::Not {
                        Some(Type::Bool)
                    } else {
                        expected
                    },
                )?;
                check_unary_type(*operator, ty, span)?;
                (
                    ExprKind::Unary {
                        operator: *operator,
                        input: Box::new(input),
                    },
                    ty,
                )
            }
            Ast::Binary(operator, left, right) => {
                return self.operation(*operator, left, right, expected, span);
            }
            Ast::Cast(target, mode, source) => {
                let (source, ty) = self.expr(source, None)?;
                let (from, to) = if ty.is_float() || target.is_float() {
                    if *mode == CastMode::Truncate {
                        return Err(error("S0132", span, "use as for numeric float conversions"));
                    }
                    let (Some(a), Some(b)) = (ty.numeric_width(), target.numeric_width()) else {
                        return Err(error(
                            "S0132",
                            span,
                            "a float conversion requires numeric types",
                        ));
                    };
                    (a, b)
                } else {
                    (integer(ty, span)?, integer(*target, span)?)
                };
                match mode {
                    CastMode::Truncate if to >= from => {
                        return Err(error(
                            "S0132",
                            span,
                            "truncating cast requires a narrower integer type",
                        ));
                    }
                    CastMode::BitPreserve if to != from => {
                        return Err(error(
                            "S0132",
                            span,
                            "bit-preserving cast requires equal-width numeric types",
                        ));
                    }
                    _ => {}
                }
                (
                    ExprKind::Cast {
                        target: *target,
                        input: Box::new(source),
                        mode: *mode,
                    },
                    *target,
                )
            }
            Ast::Call(name, true, arguments) => {
                let operator = intrinsic(name).ok_or_else(|| {
                    error("S0100", span, format!("unknown core intrinsic `{name}`"))
                })?;
                let [left, right] = arguments.as_slice() else {
                    return Err(error("S0105", span, "the intrinsic expects two arguments"));
                };
                return self.operation(operator, left, right, expected, span);
            }
            Ast::Call(name, false, arguments) => {
                let signature = (self.signature)(name)
                    .ok_or_else(|| error("S0100", span, format!("unknown function `{name}`")))?;
                if signature.io {
                    self.require_io(span)?;
                }
                if arguments.len() != signature.parameters.len() {
                    let mut parameters: Vec<_> = signature
                        .parameters
                        .iter()
                        .take(8)
                        .map(|parameter| match *parameter {
                            Parameter::Scalar(ty) => self.type_name(ty),
                            Parameter::View(view) if view.nominal.is_some() => {
                                format!("&{}", self.type_name(Type::Struct(view.nominal.unwrap())))
                            }
                            Parameter::View(view) => format!(
                                "&{}[{}]",
                                if view.mutable { "mut " } else { "" },
                                self.type_name(view.element)
                            ),
                            Parameter::Stream(Stream::Stdin) => "&mut host::Reader".into(),
                            Parameter::Stream(Stream::Stdout) => "&mut host::Writer".into(),
                        })
                        .collect();
                    if signature.parameters.len() > parameters.len() {
                        parameters.push("…".into());
                    }
                    return Err(error(
                        "S0105",
                        span,
                        format!(
                            "`{name}` expects {} arguments ({}), found {}",
                            signature.parameters.len(),
                            parameters.join(", "),
                            arguments.len()
                        ),
                    ));
                }
                self.reserve_struct(signature.result, span)?;
                let arguments = arguments
                    .iter()
                    .zip(&signature.parameters)
                    .map(|(arg, &ty)| match ty {
                        Parameter::Scalar(ty) => {
                            let (expr, _) = self.value_at_boundary(arg, Some(ty))?;
                            Ok(Argument::Scalar(expr))
                        }
                        Parameter::View(ty) => self
                            .borrow_argument(arg, ty)
                            .map(|borrow| Argument::Borrow { borrow }),
                        Parameter::Stream(stream) => {
                            self.stream_argument(arg, stream)?;
                            Ok(Argument::Stream { stream })
                        }
                    })
                    .collect::<Result<_>>()?;
                self.callees.push(signature.id);
                (
                    ExprKind::Call {
                        function: signature.id,
                        arguments,
                    },
                    signature.result,
                )
            }
        };
        let value = Expr { span, kind };
        if widen
            && let Some(target) = expected
            && lossless_widening(ty, target)
        {
            return Ok((widen_integer(value, target), target));
        }
        self.expect_type(ty, expected, span)
            .map_err(|mut diagnostic| {
                if let Some(target) = expected
                    && lossless_widening(ty, target)
                {
                    diagnostic
                        .message
                        .push_str(&format!(" (convert with `as {}`)", display(target)));
                }
                diagnostic
            })?;
        self.requires_shared_ir |= ty.is_float();
        Ok((value, ty))
    }

    fn iteration_item(&self, name: &str, span: Span) -> Result<(ArrayBase, usize, Type)> {
        if let LocalType::MutableItem {
            base,
            index,
            element,
        } = self.lookup(name, span)?.ty
        {
            Ok((base, index, element))
        } else {
            Err(error(
                "S0111",
                span,
                "only an exclusive iteration item can be dereferenced in this profile",
            ))
        }
    }

    fn arm_binding(&mut self, shape: &ArmShape<'s>, span: Span) -> Result<Option<usize>> {
        shape
            .payload
            .map(|(name, ty)| self.bind(name, LocalType::Scalar(ty), false, span))
            .transpose()
    }

    fn match_shapes<T>(
        &self,
        ty: Type,
        arms: &[(parse::Pattern<'s>, T)],
        span: Span,
    ) -> Result<Vec<ArmShape<'s>>> {
        if ty == Type::Bool || ty.width().is_some() {
            return scalar_arms(ty, arms, span);
        }
        let Type::Enum(id) = ty else {
            return Err(error(
                "S0122",
                span,
                format!(
                    "match requires an enum, integer, or boolean scrutinee, found {}",
                    self.type_name(ty)
                ),
            ));
        };
        let definition = &self.enums[id as usize];
        let mut seen = vec![false; definition.variants.len()];
        let mut counts = Vec::new();
        let mut literals = HashSet::new();
        let mut shapes = Vec::with_capacity(arms.len());
        for (index, (pattern, _)) in arms.iter().enumerate() {
            let Some(name) = pattern.variant else {
                if pattern.literal.is_some() {
                    return Err(error(
                        "S0122",
                        pattern.span,
                        "match an enum with variant patterns",
                    ));
                }
                if index + 1 != arms.len() || seen.iter().all(|v| *v) {
                    return Err(error(
                        "S0122",
                        pattern.span,
                        "wildcard must be the final arm and cover at least one variant",
                    ));
                }
                seen.fill(true);
                shapes.push(ArmShape {
                    tag: None,
                    payload: None,
                    literal: None,
                });
                continue;
            };
            if pattern
                .qualifier
                .is_some_and(|name| name != definition.name)
            {
                return Err(error(
                    "S0122",
                    pattern.span,
                    "pattern qualifier does not match the scrutinee type",
                ));
            }
            let (tag, variant) = definition
                .variants
                .iter()
                .enumerate()
                .find(|(_, v)| v.name == name)
                .ok_or_else(|| error("S0121", pattern.span, format!("unknown variant `{name}`")))?;
            if seen[tag] {
                return Err(error(
                    "S0122",
                    pattern.span,
                    format!("duplicate match arm for `{name}`"),
                ));
            }
            if pattern.payload != variant.payload.is_some() {
                return Err(error(
                    "S0122",
                    pattern.span,
                    "pattern payload does not match the variant declaration",
                ));
            }
            let literal = if let Some(source) = &pattern.literal {
                if self.needs_drop(ty) {
                    return Err(error(
                        "S0122",
                        source.span,
                        "use a binding to test an owning enum payload",
                    ));
                }
                let ty = variant.payload.expect("checked pattern has a payload");
                let (bits, width) = pattern_literal(source, ty)?;
                if !literals.insert((tag, bits)) {
                    return Err(error(
                        "S0122",
                        source.span,
                        "duplicate match payload literal",
                    ));
                }
                if counts.is_empty() {
                    counts.resize(definition.variants.len(), 0u128);
                }
                counts[tag] += 1;
                seen[tag] = counts[tag] == 1u128 << width;
                Some(bits)
            } else {
                seen[tag] = true;
                None
            };
            shapes.push(ArmShape {
                tag: Some(tag as u32),
                payload: pattern.binding.zip(variant.payload),
                literal,
            });
        }
        if let Some(index) = seen.iter().position(|seen| !seen) {
            let name = &definition.variants[index].name;
            let message = if counts.get(index).is_some_and(|&count| count > 0) {
                format!(
                    "non-exhaustive match, use `.{name}(_)` or a final wildcard for remaining values"
                )
            } else {
                format!("non-exhaustive match, missing `.{name}`")
            };
            return Err(error("S0122", span, message));
        }
        Ok(shapes)
    }

    fn named_enum(&self, name: &str) -> Option<u32> {
        if let Some(types) = self.types {
            return match types(name)? {
                Type::Enum(id) => Some(id),
                _ => None,
            };
        }
        if matches!(name, "Option" | "Result") {
            return None;
        }
        self.enums
            .iter()
            .position(|definition| definition.name == name)
            .map(|id| id as u32)
    }

    fn variant_type(
        &self,
        qualifier: Option<&str>,
        expected: Option<Type>,
        span: Span,
    ) -> Result<u32> {
        if let Some(id) = qualifier.and_then(|name| self.named_enum(name)) {
            return Ok(id);
        }
        if let Some(Type::Enum(id)) = expected
            && qualifier.is_none_or(|name| self.enums[id as usize].name == name)
        {
            return Ok(id);
        }
        Err(error(
            "S0120",
            span,
            "variant needs a known enum type. Add an enum qualifier or a type annotation",
        ))
    }

    fn array_length(&self, name: &str, span: Span) -> Result<(ExprKind, Type)> {
        if let Some(binding) = self.local_binding(name)
            && let LocalType::Scalar(ty) = binding.ty
            && let Some(prefix) = self.prefix_view(ty)
        {
            let mut base = local(binding.slot, span);
            let length = if let Some(length) = prefix.length {
                length
            } else {
                let Type::Struct(id) = ty else { unreachable!() };
                let nested = self.structs[id as usize].fields[prefix.data].ty;
                base = Expr {
                    span,
                    kind: ExprKind::Field {
                        base: Box::new(base),
                        field: prefix.data,
                    },
                };
                self.prefix_view(nested).unwrap().length.unwrap()
            };
            return Ok((
                ExprKind::Field {
                    base: Box::new(base),
                    field: length,
                },
                Type::Usize,
            ));
        }
        let array = self.array(name, span)?;
        let value = match (array.base, array.length) {
            (ArrayBase::Local(_), Some(length)) => ExprKind::Const {
                value: Value::Int(Type::Usize, u64::from(length)),
            },
            (ArrayBase::View { slot }, None) => ExprKind::ViewLength { view: slot },
            _ => unreachable!("array binding shape"),
        };
        Ok((value, Type::Usize))
    }

    fn require_io(&self, span: Span) -> Result<()> {
        if self.io {
            Ok(())
        } else {
            Err(error(
                "S0134",
                span,
                "this operation requires effects(io) on the enclosing function",
            ))
        }
    }

    fn stream_argument(&self, arg: &parse::Expr<'s>, stream: Stream) -> Result<()> {
        if let parse::ExprKind::Name(name) = arg.kind
            && matches!(self.lookup(name, arg.span)?.ty, LocalType::Stream(actual) if stream == actual)
        {
            Ok(())
        } else {
            Err(error(
                "S0133",
                arg.span,
                "expected the named stream capability with the required direction",
            ))
        }
    }

    fn borrow_argument(&mut self, arg: &parse::Expr<'s>, view: ViewType) -> Result<Borrow> {
        let span = arg.span;
        if let Some(id) = view.nominal {
            let trusted = match arg.kind {
                parse::ExprKind::Name(name) => self.local_binding(name).is_some_and(
                    |binding| matches!(binding.ty, LocalType::View(v) if v.nominal == Some(id)),
                ),
                _ => false,
            };
            if !trusted {
                return Err(error(
                    "S0137",
                    span,
                    format!(
                        "expected a named &{} loan from its sealed owner",
                        self.type_name(Type::Struct(id))
                    ),
                ));
            }
        }
        if let parse::ExprKind::ByteString(bytes) = &arg.kind {
            if view.mutable {
                return Err(error(
                    "S0111",
                    span,
                    "a byte literal grants only shared access",
                ));
            }
            self.expect_type(Type::U8, Some(view.element), span)?;
            let array = self.frame_array(
                ArrayType {
                    element: Type::U8,
                    length: bytes.len().try_into().expect("bounded source length"),
                },
                span,
            )?;
            self.literal_initializers.push(stmt(
                StmtKind::InitBytes {
                    array,
                    bytes: bytes.clone(),
                },
                span,
            ));
            return Ok(Borrow {
                base: ArrayBase::Local(array),
                mutable: false,
                span,
                range: None,
            });
        }
        let (name, mutable, reborrow, range) = match &arg.kind {
            parse::ExprKind::Borrow {
                name,
                mutable,
                reborrow,
                range,
                fields,
            } if fields.is_empty() => (*name, *mutable, *reborrow, range.as_deref()),
            parse::ExprKind::Borrow { .. } => {
                return Err(error(
                    "S0111",
                    span,
                    "bind a boxed field with let or with before passing the slice",
                ));
            }
            parse::ExprKind::Name(name) => (*name, view.mutable, true, None),
            _ => {
                return Err(error(
                    "S0111",
                    span,
                    "expected a named array borrow or slice reference",
                ));
            }
        };
        let array = self.array(name, span)?;
        let is_view = matches!(array.base, ArrayBase::View { .. });
        if is_view != reborrow && (!is_view || range.is_none()) {
            let message = if reborrow {
                "borrow an owned array explicitly with `&` or `&mut`"
            } else {
                "forward a slice reference by name or specify a reborrow range"
            };
            return Err(error("S0111", span, message));
        }
        self.expect_type(array.element, Some(view.element), span)?;
        if mutable != view.mutable || (mutable && !array.mutable) {
            return Err(error(
                "S0111",
                span,
                "the borrow does not grant the required slice permission",
            ));
        }
        let range = if let Some((start, end)) = range {
            Some(Box::new(BorrowRange {
                start: self.expr(start, Some(Type::Usize))?.0,
                end: self.expr(end, Some(Type::Usize))?.0,
            }))
        } else {
            None
        };
        Ok(Borrow {
            base: array.base,
            mutable,
            span,
            range,
        })
    }

    fn prefix_view(&self, ty: Type) -> Option<parse::PrefixView> {
        let Type::Struct(id) = ty else { return None };
        self.access?.1.get(&id)?.prefix
    }

    fn scoped_borrow(
        &mut self,
        parent: &parse::Expr<'s>,
        annotation: Option<LocalType>,
    ) -> Result<(ScopedBorrow, ViewType)> {
        let parse::ExprKind::Borrow {
            name,
            mutable,
            ref range,
            ref fields,
            reborrow,
        } = parent.kind
        else {
            unreachable!("scoped borrow syntax requires a borrow");
        };
        if let Some(binding) = self.local_binding(name)
            && let LocalType::Scalar(mut ty) = binding.ty
            && (!fields.is_empty()
                || matches!(ty, Type::Boxed(_))
                || self.prefix_view(ty).is_some())
        {
            let mut path = Vec::with_capacity(fields.len());
            for &(name, span) in fields {
                let (index, field) = self.field(ty, name, span)?;
                if mutable {
                    self.require_field_access(ty, span)?;
                } else if self
                    .prefix_view(ty)
                    .is_some_and(|prefix| prefix.length.is_some() && prefix.data == index)
                {
                    self.require_field_access(ty, span).map_err(|_| {
                        error(
                            "S0137",
                            span,
                            "borrow the sealed record directly to access its logical slice",
                        )
                    })?;
                }
                path.push(index);
                ty = field;
            }
            let mut nominal = None;
            if let Some(forward) = self.prefix_view(ty)
                && forward.length.is_none()
            {
                if mutable {
                    return Err(error("S0137", parent.span, "a nominal loan is shared"));
                }
                let Type::Struct(id) = ty else { unreachable!() };
                nominal = Some(id);
                path.push(forward.data);
                ty = self.structs[id as usize].fields[forward.data].ty;
            }
            let prefix = if let Some(prefix) = self.prefix_view(ty) {
                let span = parent.span;
                if mutable && !prefix.mutable {
                    return Err(error(
                        "S0137",
                        span,
                        "this record exposes only a shared view",
                    ));
                }
                let Type::Struct(id) = ty else { unreachable!() };
                let mut end = local(binding.slot, span);
                for field in path
                    .iter()
                    .copied()
                    .chain([prefix.length.expect("direct prefix")])
                {
                    end = Expr {
                        span,
                        kind: ExprKind::Field {
                            base: Box::new(end),
                            field,
                        },
                    };
                }
                ty = self.structs[id as usize].fields[prefix.data].ty;
                path.push(prefix.data);
                let slot = self.view_count;
                self.view_count += 1;
                let start = Expr {
                    span,
                    kind: ExprKind::Const {
                        value: Value::Int(Type::Usize, 0),
                    },
                };
                Some(Box::new(Borrow {
                    base: ArrayBase::View { slot },
                    mutable,
                    span,
                    range: Some(Box::new(BorrowRange { start, end })),
                }))
            } else {
                None
            };
            let Type::Boxed(element) = ty else {
                return Err(error("S0111", parent.span, "the field must own a Box"));
            };
            self.check_box_access(binding, &path, mutable, parent.span)?;
            let view = ViewType {
                nominal,
                element: element.ty(),
                mutable,
            };
            if reborrow
                || range.is_some()
                || annotation.is_some_and(|ty| !matches!(ty, LocalType::View(ty) if ty == view))
            {
                return Err(error(
                    "S0111",
                    parent.span,
                    "borrow the whole Box as a matching slice",
                ));
            }
            if mutable {
                writable(binding, name, parent.span)?;
            }
            return Ok((
                ScopedBorrow::Owned {
                    path,
                    slot: binding.slot,
                    mutable,
                    prefix,
                },
                view,
            ));
        }
        let view = match annotation {
            Some(LocalType::View(view)) => view,
            Some(_) => {
                return Err(error(
                    "S0102",
                    parent.span,
                    "a slice binding needs a slice type",
                ));
            }
            None => ViewType {
                nominal: None,
                element: self.array(name, parent.span)?.element,
                mutable,
            },
        };
        if let Some(id) = view.nominal {
            let valid = self.local_binding(name).is_some_and(
                |binding| matches!(binding.ty, LocalType::View(ty) if ty.nominal == Some(id)),
            );
            if !valid {
                return Err(error(
                    "S0137",
                    parent.span,
                    "a text range requires a loan of the same sealed type",
                ));
            }
        }
        Ok((
            ScopedBorrow::Slice(Box::new(self.borrow_argument(parent, view.storage())?)),
            view,
        ))
    }

    // Save both endpoints in source order. The ordinary range check handles
    // out-of-bounds indices. Never inspect a byte at or past the end.
    fn check_text_range(&mut self, borrow: &mut Borrow, body: &mut Vec<Stmt>) {
        let Some(range) = &mut borrow.range else {
            return;
        };
        let ArrayBase::View { slot: view } = borrow.base else {
            unreachable!()
        };
        let span = borrow.span;
        let mut checks = Vec::new();
        for endpoint in [&mut range.start, &mut range.end] {
            let slot = self.slot(Type::Usize);
            let value = std::mem::replace(endpoint, local(slot, span));
            body.push(stmt(StmtKind::Set { slot, value }, span));
            let byte = |bits| Expr {
                span,
                kind: ExprKind::Const {
                    value: Value::Int(Type::U8, bits),
                },
            };
            let length = Expr {
                span,
                kind: ExprKind::ViewLength { view },
            };
            let current = Expr {
                span,
                kind: ExprKind::Element {
                    array: borrow.base,
                    index: Box::new(local(slot, span)),
                },
            };
            let boundary = binary(
                Binary::Ne,
                binary(Binary::BitAnd, current, byte(0xc0), span),
                byte(0x80),
                span,
            );
            let condition = binary(
                Binary::Or,
                binary(Binary::Ge, local(slot, span), length, span),
                boundary,
                span,
            );
            checks.push(stmt(StmtKind::Assert { condition }, span));
        }
        body.extend(checks);
    }

    fn start_scoped_loan(&mut self, parent: &ScopedBorrow, view: ViewType) {
        match parent {
            ScopedBorrow::Slice(parent) => self.scope_loans.push((parent.base, view.mutable)),
            ScopedBorrow::Owned {
                slot,
                path,
                mutable,
                ..
            } => self.box_loans.push((*slot, path.clone(), *mutable)),
        }
    }

    fn check_box_access(
        &self,
        binding: Binding,
        path: &[usize],
        exclusive: bool,
        span: Span,
    ) -> Result<()> {
        if self.box_loans.iter().any(|(slot, loan, mutable)| {
            *slot == binding.slot && (exclusive || *mutable) && (path.is_empty() || loan == path)
        }) {
            return Err(error(
                "S0112",
                span,
                "access conflicts with an active Box loan",
            ));
        }
        Ok(())
    }

    fn split_parent(&mut self, parent: &parse::Expr<'s>) -> Result<(Borrow, ViewType)> {
        let name = match parent.kind {
            parse::ExprKind::Name(name) | parse::ExprKind::Borrow { name, .. } => name,
            _ => {
                return Err(error(
                    "S0111",
                    parent.span,
                    "split_at_mut needs an exclusive array borrow or slice",
                ));
            }
        };
        let ty = ViewType {
            nominal: None,
            element: self.array(name, parent.span)?.element,
            mutable: true,
        };
        Ok((self.borrow_argument(parent, ty)?, ty))
    }

    fn aggregate_equality(&mut self, ty: Type, span: Span) -> Result<()> {
        let cost = segel_core::float_equality_cost(ty, self.structs, self.enums);
        if cost != 0 {
            self.requires_shared_ir = true;
            self.equality_nodes = self.equality_nodes.saturating_add(cost);
            if self.equality_nodes > 1024 {
                return Err(error(
                    "S0003",
                    span,
                    "floating aggregate comparisons exceed 1024 expanded nodes in one function",
                ));
            }
        }
        Ok(())
    }

    fn operation(
        &mut self,
        op: Binary,
        left: &parse::Expr<'s>,
        right: &parse::Expr<'s>,
        expected: Option<Type>,
        span: Span,
    ) -> Result<(Expr, Type)> {
        if let (parse::ExprKind::Name(a), parse::ExprKind::Name(b)) = (&left.kind, &right.kind)
            && let (Ok(left_binding), Ok(right_binding)) =
                (self.lookup(a, left.span), self.lookup(b, right.span))
            && let (LocalType::Array(left_type), LocalType::Array(right_type)) =
                (left_binding.ty, right_binding.ty)
        {
            if !matches!(op, Binary::Eq | Binary::Ne)
                || left_type != right_type
                || matches!(left_type.element, Type::Struct(_))
            {
                return Err(error(
                    "S0102",
                    span,
                    "array equality requires arrays of the same type and length",
                ));
            }
            self.aggregate_equality(left_type.element, span)?;
            self.array(a, left.span)?;
            self.array(b, right.span)?;
            self.expect_type(Type::Bool, expected, span)?;
            let equality = Expr {
                span,
                kind: ExprKind::ArrayEqual {
                    left: left_binding.slot,
                    right: right_binding.slot,
                },
            };
            let result = if op == Binary::Ne {
                Expr {
                    span,
                    kind: ExprKind::Unary {
                        operator: Unary::Not,
                        input: Box::new(equality),
                    },
                }
            } else {
                equality
            };
            return Ok((result, Type::Bool));
        }
        let comparison_types = comparison(op).then(|| (self.hint(left), self.hint(right)));
        if let Some((Some(left_type), Some(right_type))) = comparison_types
            && (lossless_widening(left_type, right_type)
                || lossless_widening(right_type, left_type))
        {
            let (left, _) = self.expr(left, Some(left_type))?;
            let (right, _) = self.expr(right, Some(right_type))?;
            let (left, right) = if lossless_widening(left_type, right_type) {
                (widen_integer(left, right_type), right)
            } else {
                (left, widen_integer(right, left_type))
            };
            self.expect_type(Type::Bool, expected, span)?;
            return Ok((binary(op, left, right, span), Type::Bool));
        }
        let bitwise = bitwise(op);
        let hint = if logical(op) {
            Some(Type::Bool)
        } else if let Some((left, right)) = comparison_types {
            left.or(right)
        } else {
            expected.or_else(|| {
                let left_type = self.hint(left);
                if bitwise {
                    bitwise_hint(left_type, self.hint(right))
                } else {
                    left_type.or_else(|| if is_shift(op) { None } else { self.hint(right) })
                }
            })
        };
        let (left, operand) = if bitwise || (op == Binary::Shl && expected.is_some()) {
            self.value_at_boundary(left, hint)?
        } else {
            self.expr(left, hint)?
        };
        if matches!(op, Binary::Eq | Binary::Ne) && self.is_affine(operand) {
            return Err(error("S0115", span, "equality requires copyable values"));
        }
        if matches!(op, Binary::Eq | Binary::Ne) && matches!(operand, Type::Enum(_)) {
            self.aggregate_equality(operand, span)?;
        }
        let ty = inferred_operator_type(op, operand, span)?;
        let (right, _) = if bitwise {
            self.value_at_boundary(right, Some(operand))?
        } else {
            self.expr(
                right,
                Some(if is_shift(op) { Type::Usize } else { operand }),
            )?
        };
        self.expect_type(ty, expected, span)?;
        Ok((binary(op, left, right, span), ty))
    }

    fn bit_field(
        &mut self,
        insert: bool,
        args: &[parse::Expr<'s>],
        expected: Option<Type>,
        span: Span,
    ) -> Result<(Expr, Type)> {
        let (base, field, offset, count) = match (insert, args) {
            (false, [base, offset, count]) => (base, None, offset, count),
            (true, [base, field, offset, count]) => (base, Some(field), offset, count),
            _ => {
                return Err(error(
                    "S0105",
                    span,
                    "extract_bits expects three operands and insert_bits expects four",
                ));
            }
        };
        let base_type = if insert {
            expected
                .or_else(|| self.hint(base))
                .or_else(|| field.and_then(|field| self.hint(field)))
        } else {
            self.hint(base).or(expected)
        };
        let (base, ty) = self.expr(base, base_type)?;
        let width = u64::from(integer(ty, span)?);
        if ty.signed() {
            return Err(error(
                "S0102",
                span,
                "bit fields require an unsigned integer",
            ));
        }
        let immediate = |expr: &parse::Expr<'_>| match expr.kind {
            parse::ExprKind::Int(value, None | Some(Type::Usize)) => Ok(value),
            _ => Err(error(
                "S0205",
                expr.span,
                "bit field offset and width must be usize literals",
            )),
        };
        let offset = immediate(offset)?;
        let count = immediate(count)?;
        if offset >= width || count == 0 || count > width - offset {
            return Err(error(
                "S0205",
                span,
                format!("bit field requires 0 < width and offset + width <= {width}"),
            ));
        }
        let constant = |ty, bits| Expr {
            span,
            kind: ExprKind::Const {
                value: Value::Int(ty, bits),
            },
        };
        let mask = u64::MAX >> (64 - count);
        let output = if let Some(field) = field {
            let (field, _) = self.value_at_boundary(field, Some(ty))?;
            let keep = (u64::MAX >> (64 - width)) ^ (mask << offset);
            let kept = binary(Binary::BitAnd, base, constant(ty, keep), span);
            let field = binary(Binary::BitAnd, field, constant(ty, mask), span);
            let field = binary(Binary::Shl, field, constant(Type::Usize, offset), span);
            binary(Binary::BitOr, kept, field, span)
        } else {
            let shifted = binary(Binary::Shr, base, constant(Type::Usize, offset), span);
            binary(Binary::BitAnd, shifted, constant(ty, mask), span)
        };
        let result = expected.unwrap_or(ty);
        if insert || result == ty {
            return Ok((output, ty));
        }
        let result_width = u64::from(integer(result, span)?);
        if count > result_width - u64::from(result.signed()) {
            return Err(error(
                "S0102",
                span,
                format!(
                    "a {count}-bit field does not always fit in {}",
                    display(result)
                ),
            ));
        }
        let mode = match result_width.cmp(&width) {
            std::cmp::Ordering::Less => CastMode::Truncate,
            std::cmp::Ordering::Equal => CastMode::BitPreserve,
            std::cmp::Ordering::Greater => CastMode::Checked,
        };
        Ok((
            Expr {
                span,
                kind: ExprKind::Cast {
                    target: result,
                    input: Box::new(output),
                    mode,
                },
            },
            result,
        ))
    }
}

fn writable(binding: Binding, name: &str, span: Span) -> Result<()> {
    if binding.mutable {
        Ok(())
    } else {
        Err(error("S0104", span, format!("`{name}` is immutable")))
    }
}

fn ensure_total_contract(expr: &parse::Expr<'_>) -> Result<()> {
    use parse::ExprKind::*;
    match &expr.kind {
        Bool(_) | Int(..) | Float(..) | Name(_) => Ok(()),
        Field(base, _) => ensure_total_contract(base),
        Unary(segel_core::Unary::Neg, operand) if matches!(operand.kind, Int(..) | Float(..)) => {
            Ok(())
        }
        Unary(segel_core::Unary::Not, operand) => ensure_total_contract(operand),
        Binary(op, left, right) if comparison(*op) || logical(*op) => {
            ensure_total_contract(left)?;
            ensure_total_contract(right)
        }
        _ => Err(error(
            "S0109",
            expr.span,
            "contracts require total boolean and comparison expressions",
        )),
    }
}

fn stmt(kind: StmtKind, span: Span) -> Stmt {
    Stmt { span, kind }
}
fn local(slot: usize, span: Span) -> Expr {
    Expr {
        span,
        kind: ExprKind::Local { slot },
    }
}
fn binary(operator: Binary, left: Expr, right: Expr, span: Span) -> Expr {
    Expr {
        span,
        kind: ExprKind::Binary {
            operator,
            left: Box::new(left),
            right: Box::new(right),
        },
    }
}

fn fill_allocation(view: usize, value: usize, index: usize, initializer: Expr) -> [Stmt; 3] {
    let span = initializer.span;
    let set = |slot, value| stmt(StmtKind::Set { slot, value }, span);
    let zero = Expr {
        span,
        kind: ExprKind::Const {
            value: Value::Int(Type::Usize, 0),
        },
    };
    let length = Expr {
        span,
        kind: ExprKind::ViewLength { view },
    };
    let store = stmt(
        StmtKind::SetElement {
            array: ArrayBase::View { slot: view },
            index: local(index, span),
            value: local(value, span),
            update: None,
            place_span: span,
        },
        span,
    );
    let step = latch(Loop::For {
        slot: index,
        ty: Type::Usize,
        span,
    })
    .unwrap();
    [
        set(value, initializer),
        set(index, zero),
        stmt(
            StmtKind::While {
                condition: Some(binary(Binary::Lt, local(index, span), length, span)),
                body: vec![store, step],
            },
            span,
        ),
    ]
}

fn latch(kind: Loop) -> Option<Stmt> {
    let Loop::For { slot, ty, span } = kind else {
        return None;
    };
    // The range test establishes index < bound, and the body cannot modify either slot.
    let value = binary(
        Binary::WrappingAdd,
        local(slot, span),
        Expr {
            span,
            kind: ExprKind::Const {
                value: Value::Int(ty, 1),
            },
        },
        span,
    );
    Some(stmt(StmtKind::Set { slot, value }, span))
}

fn check_word_type(ty: Type, span: Span) -> Result<()> {
    ty.endian_bytes().map(|_| ()).ok_or_else(|| {
        error(
            "S0131",
            span,
            "word access requires a fixed-width 16-, 32-, or 64-bit integer",
        )
    })
}

fn is_primitive(ty: Type) -> bool {
    !matches!(ty, Type::Enum(_) | Type::Struct(_))
}

fn lossless_widening(source: Type, target: Type) -> bool {
    match (source.width(), target.width()) {
        (Some(from), Some(to)) => from < to && (!source.signed() || target.signed()),
        _ => false,
    }
}

fn widen_integer(input: Expr, target: Type) -> Expr {
    Expr {
        span: input.span,
        kind: ExprKind::Cast {
            target,
            input: Box::new(input),
            mode: CastMode::Checked,
        },
    }
}

fn check_unary_type(operator: Unary, ty: Type, span: Span) -> Result<()> {
    match operator {
        Unary::Neg | Unary::Abs | Unary::Sqrt if ty.is_float() => Ok(()),
        Unary::Sqrt => Err(error("S0103", span, "sqrt requires f32 or f64")),
        Unary::Not => Ok(()),
        Unary::Abs if !ty.signed() => Err(error("S0103", span, "abs requires a signed integer")),
        _ => integer(ty, span).map(|_| ()),
    }
}

fn literal(magnitude: u64, negative: bool, ty: Type, span: Span) -> Result<ExprKind> {
    let width = integer(ty, span)?;
    let value = if negative {
        -i128::from(magnitude)
    } else {
        i128::from(magnitude)
    };
    let (min, max) = if ty.signed() {
        let signed_limit = 1_i128 << (width - 1);
        (-signed_limit, signed_limit - 1)
    } else {
        (0, (1_i128 << width) - 1)
    };
    if !(min..=max).contains(&value) {
        return Err(error(
            "S0103",
            span,
            format!("integer literal is out of range for {}", display(ty)),
        ));
    }
    let mask = u64::MAX >> (64 - width);
    Ok(ExprKind::Const {
        value: Value::Int(ty, value as u64 & mask),
    })
}

fn pattern_literal(source: &parse::Expr<'_>, ty: Type) -> Result<(u64, u32)> {
    use parse::ExprKind as Ast;
    let span = source.span;
    let mismatch = || {
        error(
            "S0122",
            span,
            "pattern requires a literal of the matched type",
        )
    };
    let (kind, negative) = match &source.kind {
        Ast::Bool(value) if ty == Type::Bool => return Ok((u64::from(*value), 1)),
        Ast::Unary(Unary::Neg, input) => (&input.kind, true),
        kind => (kind, false),
    };
    let Ast::Int(value, suffix) = *kind else {
        return Err(mismatch());
    };
    let width = ty
        .width()
        .filter(|_| suffix.is_none_or(|suffix| suffix == ty))
        .ok_or_else(mismatch)?;
    let ExprKind::Const {
        value: Value::Int(_, bits),
    } = literal(value, negative, ty, span)?
    else {
        unreachable!("integer literal");
    };
    Ok((bits, width))
}

fn scalar_arms<'s, T>(
    ty: Type,
    arms: &[(parse::Pattern<'s>, T)],
    span: Span,
) -> Result<Vec<ArmShape<'s>>> {
    let cardinality = 1u128 << ty.width().unwrap_or(1);
    let mut literals = HashSet::new();
    let mut shapes = Vec::with_capacity(arms.len());
    for (index, (pattern, _)) in arms.iter().enumerate() {
        if pattern.variant.is_some() {
            return Err(error(
                "S0122",
                pattern.span,
                "match a scalar with literal patterns or a wildcard",
            ));
        }
        let literal = if let Some(value) = &pattern.literal {
            let (bits, _) = pattern_literal(value, ty)?;
            if !literals.insert(bits) {
                return Err(error("S0122", pattern.span, "duplicate match literal"));
            }
            Some(bits)
        } else {
            if index + 1 != arms.len() || literals.len() as u128 == cardinality {
                return Err(error(
                    "S0122",
                    pattern.span,
                    "wildcard must be final and cover a value",
                ));
            }
            None
        };
        shapes.push(ArmShape {
            tag: None,
            payload: None,
            literal,
        });
    }
    if shapes.last().is_some_and(|shape| shape.literal.is_none())
        || literals.len() as u128 == cardinality
    {
        Ok(shapes)
    } else {
        Err(error(
            "S0122",
            span,
            "non-exhaustive scalar match, add a final wildcard",
        ))
    }
}

fn inferred_operator_type(op: Binary, operand: Type, span: Span) -> Result<Type> {
    if matches!(op, Binary::Eq | Binary::Ne) && matches!(operand, Type::Bool | Type::Enum(_)) {
        return Ok(Type::Bool);
    }
    if logical(op) {
        exact(operand, Some(Type::Bool), span)?;
        return Ok(Type::Bool);
    }
    if operand.is_float() {
        if !comparison(op) && !matches!(op, Binary::Add | Binary::Sub | Binary::Mul | Binary::Div) {
            return Err(error("S0103", span, "operator is unavailable for floats"));
        }
    } else {
        integer(operand, span)?;
    }
    Ok(if comparison(op) { Type::Bool } else { operand })
}

fn integer(ty: Type, span: Span) -> Result<u32> {
    ty.width().ok_or_else(|| {
        error(
            "S0102",
            span,
            format!("expected an integer, found {}", display(ty)),
        )
    })
}
fn exact(ty: Type, expected: Option<Type>, span: Span) -> Result<()> {
    if let Some(expected) = expected
        && ty != expected
    {
        return Err(error(
            "S0102",
            span,
            format!("expected {}, found {}", display(expected), display(ty)),
        ));
    }
    Ok(())
}
/// Render only checked source types. Nominal declarations terminate expansion.
pub(crate) fn source_type(ty: Type, structs: &[StructType], enums: &[EnumType]) -> String {
    let nested = |ty| source_type(ty, structs, enums);
    match ty {
        Type::Struct(id) => structs
            .get(id as usize)
            .map_or_else(|| display(ty).into(), |record| record.name.clone()),
        Type::Enum(id) => {
            let Some(definition) = enums.get(id as usize) else {
                return display(ty).into();
            };
            if matches!(definition.name.as_str(), "Option" | "Result") {
                let args = definition
                    .variants
                    .iter()
                    .filter_map(|v| v.payload.map(nested))
                    .collect::<Vec<_>>();
                format!("{}<{}>", definition.name, args.join(", "))
            } else {
                definition.name.clone()
            }
        }
        Type::Boxed(element) => {
            let inner = nested(element.ty());
            if element.is_slice() {
                format!("Box<[{inner}]>")
            } else {
                format!("Box<{inner}>")
            }
        }
        _ => display(ty).into(),
    }
}

fn display(ty: Type) -> &'static str {
    match ty {
        Type::Unit => "()",
        Type::Bool => "bool",
        Type::I8 => "i8",
        Type::I16 => "i16",
        Type::I32 => "i32",
        Type::I64 => "i64",
        Type::F32 => "f32",
        Type::F64 => "f64",
        Type::Isize => "isize",
        Type::U8 => "u8",
        Type::U16 => "u16",
        Type::U32 => "u32",
        Type::U64 => "u64",
        Type::Usize => "usize",
        Type::Enum(_) => "enum",
        Type::Struct(_) => "struct",
        Type::Boxed(_) => "Box",
    }
}
fn logical(op: Binary) -> bool {
    matches!(op, Binary::And | Binary::Or)
}
fn bitwise(op: Binary) -> bool {
    matches!(op, Binary::BitAnd | Binary::BitOr | Binary::BitXor)
}
fn bitwise_hint(left: Option<Type>, right: Option<Type>) -> Option<Type> {
    match (left, right) {
        (Some(left), Some(right)) if lossless_widening(left, right) => Some(right),
        _ => left.or(right),
    }
}
fn is_shift(op: Binary) -> bool {
    matches!(
        op,
        Binary::Shl | Binary::Shr | Binary::RotateLeft | Binary::RotateRight
    )
}
fn comparison(op: Binary) -> bool {
    matches!(
        op,
        Binary::Eq | Binary::Ne | Binary::Lt | Binary::Le | Binary::Gt | Binary::Ge
    )
}
fn error(code: &'static str, span: Span, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(code, span, message)
}

fn intrinsic(name: &str) -> Option<Binary> {
    use Binary::*;
    Some(match name {
        "wrapping_add" => WrappingAdd,
        "wrapping_sub" => WrappingSub,
        "wrapping_mul" => WrappingMul,
        "saturating_add" => SaturatingAdd,
        "saturating_sub" => SaturatingSub,
        "min" => Min,
        "max" => Max,
        "rotate_left" => RotateLeft,
        "rotate_right" => RotateRight,
        "bit_and" => BitAnd,
        "bit_or" => BitOr,
        "bit_xor" => BitXor,
        "shift_left" => Shl,
        "shift_right" => Shr,
        _ => return None,
    })
}
