//! Experimental semantic construction with atomic, revisioned scalar edits.

mod adapter;
mod fragment;
mod syntax;

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

use segel_core::{Parameter, StructField, StructType, Type};
use serde::Serialize;

use crate::{
    Diagnostic, Module,
    check::{self, Signature},
};
pub use syntax::{
    Binding, Body, Edit, Expr, Function, Hole, Interface, Member, Snapshot, StructDecl,
};

pub const FORMAT: u32 = 1;
const MAX_FUNCTIONS: usize = 8_192;
const MAX_EDITS: usize = 256;
const MAX_CANDIDATES: usize = 32;
const MAX_WORKSPACE_NODES: u32 = 100_000;

#[derive(Debug, Serialize)]
pub struct Failure {
    pub code: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub function: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diagnostic: Option<Diagnostic>,
}

impl Failure {
    fn new(code: &'static str) -> Self {
        Self {
            code,
            function: None,
            diagnostic: None,
        }
    }

    fn in_function(code: &'static str, function: &str) -> Self {
        Self {
            function: Some(function.to_owned()),
            ..Self::new(code)
        }
    }

    fn rejected(function: &str, diagnostic: Diagnostic) -> Self {
        Self {
            diagnostic: Some(diagnostic),
            ..Self::in_function("rejected", function)
        }
    }
}

type Result<T> = std::result::Result<T, Failure>;

#[derive(Default)]
pub struct Workspace {
    revision: u64,
    functions: BTreeMap<String, FunctionState>,
    types: Vec<StructType>,
    signatures: HashMap<String, Signature>,
    by_result: HashMap<Type, BTreeSet<String>>,
    consumers: BTreeMap<String, BTreeSet<String>>,
    open_holes: usize,
    nodes: u32,
}

struct FunctionState {
    function: Function,
    holes: usize,
    nodes: u32,
    dependencies: BTreeSet<String>,
}

#[derive(Serialize)]
pub struct Summary {
    pub revision: u64,
    pub functions: usize,
    pub open_holes: usize,
    pub ready_to_build: bool,
}

#[derive(Serialize)]
pub struct Context<'a> {
    pub hole: Hole<'a>,
    pub interface: &'a Interface,
    pub effects: [&'static str; 0],
    pub heap_allocation: bool,
    pub ownership: &'static str,
    pub obligations: [&'static str; 3],
    pub dependencies: &'a BTreeSet<String>,
    pub calls: Vec<Callable<'a>>,
    pub intent_operations: &'static [&'static str],
    pub after: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_struct: Option<&'a StructType>,
}

#[derive(Serialize)]
pub struct Callable<'a> {
    pub id: &'a str,
    pub parameters: &'a [Binding],
    pub has_contract: bool,
}

#[derive(Serialize)]
pub struct Relationships<'a> {
    pub dependencies: &'a BTreeSet<String>,
    pub affected: BTreeSet<&'a str>,
}

impl Workspace {
    pub fn load(snapshot: Snapshot) -> Result<Self> {
        if snapshot.format != FORMAT {
            return Err(Failure::new("unsupported_format"));
        }
        if snapshot.functions.len() > MAX_FUNCTIONS {
            return Err(Failure::new("too_many_functions"));
        }
        let mut workspace = Self::default();
        let mut pending = BTreeMap::new();
        for function in snapshot.functions {
            let id = function.interface.id.clone();
            if pending.insert(id.clone(), function).is_some() {
                return Err(Failure::in_function("duplicate_function", &id));
            }
        }
        workspace.publish(pending, snapshot.structs, 0)?;
        Ok(workspace)
    }

    pub fn summary(&self) -> Summary {
        Summary {
            revision: self.revision,
            functions: self.functions.len(),
            open_holes: self.open_holes,
            ready_to_build: self.open_holes == 0 && self.functions.contains_key("main"),
        }
    }

    pub fn open(&mut self, revision: u64, snapshot: Snapshot) -> Result<Summary> {
        self.expect_revision(revision)?;
        let mut replacement = Self::load(snapshot)?;
        replacement.revision = revision
            .checked_add(1)
            .ok_or_else(|| Failure::new("revision_exhausted"))?;
        *self = replacement;
        Ok(self.summary())
    }

    pub fn expect_revision(&self, revision: u64) -> Result<()> {
        if self.revision != revision {
            return Err(Failure::new("stale_revision"));
        }
        Ok(())
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            format: FORMAT,
            structs: self
                .types
                .iter()
                .map(|structure| StructDecl {
                    id: structure.name.clone(),
                    fields: structure
                        .fields
                        .iter()
                        .map(|field| Binding {
                            name: field.name.clone(),
                            ty: field.ty,
                        })
                        .collect(),
                })
                .collect(),
            functions: self
                .functions
                .values()
                .map(|state| state.function.clone())
                .collect(),
        }
    }

    pub fn apply(&mut self, revision: u64, edits: Vec<Edit>) -> Result<Summary> {
        self.expect_revision(revision)?;
        if edits.len() > MAX_EDITS {
            return Err(Failure::new("too_many_edits"));
        }
        if edits.is_empty() {
            return Ok(self.summary());
        }
        let next = self
            .revision
            .checked_add(1)
            .ok_or_else(|| Failure::new("revision_exhausted"))?;
        let mut pending = BTreeMap::new();
        let mut types = Vec::new();
        for edit in edits {
            match edit {
                Edit::DeclareStruct { structure } => types.push(structure),
                Edit::Declare { interface } => {
                    let id = interface.id.clone();
                    if self.functions.contains_key(&id) || pending.contains_key(&id) {
                        return Err(Failure::in_function("duplicate_function", &id));
                    }
                    let value = Expr::Hole {
                        id: "body".to_owned(),
                        ty: interface.result,
                    };
                    pending.insert(
                        id,
                        Function {
                            interface,
                            body: Body::Return { value },
                        },
                    );
                }
                Edit::ReplaceBody { function, body } => {
                    self.editable(&mut pending, function)?.body = body;
                }
                Edit::Fill {
                    function,
                    hole,
                    value,
                } => {
                    self.fill(&mut pending, function, &hole, value)?;
                }
                Edit::FillSource {
                    function,
                    hole,
                    source,
                } => {
                    let value = fragment::expression(&source).map_err(|diagnostic| Failure {
                        diagnostic: Some(diagnostic),
                        ..Failure::in_function("invalid_source_fragment", &function)
                    })?;
                    self.fill(&mut pending, function, &hole, value)?;
                }
            }
        }
        self.publish(pending, types, next)?;
        Ok(self.summary())
    }

    fn fill(
        &self,
        pending: &mut BTreeMap<String, Function>,
        id: String,
        hole: &str,
        value: Expr,
    ) -> Result<()> {
        let edited = self.editable(pending, id.clone())?;
        let Some(target @ Expr::Hole { .. }) = edited.body.hole_mut(hole) else {
            return Err(Failure::in_function("unknown_hole", &id));
        };
        let Expr::Hole { ty, .. } = *target else {
            unreachable!()
        };
        *target = Expr::Typed {
            ty,
            value: Box::new(value),
        };
        Ok(())
    }

    fn editable<'a>(
        &self,
        pending: &'a mut BTreeMap<String, Function>,
        id: String,
    ) -> Result<&'a mut Function> {
        use std::collections::btree_map::Entry;
        match pending.entry(id) {
            Entry::Occupied(entry) => Ok(entry.into_mut()),
            Entry::Vacant(entry) => {
                let state = self.function_state(entry.key())?;
                Ok(entry.insert(state.function.clone()))
            }
        }
    }

    fn publish(
        &mut self,
        pending: BTreeMap<String, Function>,
        types: Vec<StructDecl>,
        revision: u64,
    ) -> Result<()> {
        let new_types = if types.is_empty() {
            None
        } else {
            Some(stage_types(&self.types, types)?)
        };
        let types = new_types.as_deref().unwrap_or(&self.types);
        let additions: HashMap<_, _> = pending
            .iter()
            .filter(|(id, _)| !self.signatures.contains_key(*id))
            .enumerate()
            .map(|(offset, (id, function))| {
                (
                    id.clone(),
                    Signature {
                        updates_receiver: false,
                        id: self.signatures.len() + offset,
                        parameters: function
                            .interface
                            .parameters
                            .iter()
                            .map(|b| Parameter::Scalar(b.ty))
                            .collect(),
                        result: function.interface.result,
                        io: false,
                    },
                )
            })
            .collect();
        if self.functions.len() + additions.len() > MAX_FUNCTIONS {
            return Err(Failure::new("too_many_functions"));
        }
        let signature = |name: &str| additions.get(name).or_else(|| self.signatures.get(name));
        let mut checked = BTreeMap::new();
        let mut total_nodes = self.nodes;
        for (id, function) in pending {
            let (syntax, nodes) = adapter::function(&function, types.len())
                .map_err(|error| Failure::rejected(&id, error))?;
            check::validate_partial(syntax, &signature, types)
                .map_err(|error| Failure::rejected(&id, error))?;
            let dependencies = function
                .dependencies()
                .into_iter()
                .map(str::to_owned)
                .collect();
            let holes = function.hole_count();
            total_nodes += nodes;
            total_nodes -= self.functions.get(&id).map_or(0, |previous| previous.nodes);
            checked.insert(
                id,
                FunctionState {
                    function,
                    holes,
                    dependencies,
                    nodes,
                },
            );
        }
        if total_nodes > MAX_WORKSPACE_NODES {
            return Err(Failure::new("workspace_node_limit"));
        }
        for (id, state) in checked {
            if let Some(previous) = self.functions.remove(&id) {
                for call in previous.dependencies.difference(&state.dependencies) {
                    let callers = self.consumers.get_mut(call).expect("indexed dependency");
                    callers.remove(&id);
                    if callers.is_empty() {
                        self.consumers.remove(call);
                    }
                }
                self.open_holes -= previous.holes;
            }
            for call in &state.dependencies {
                self.consumers
                    .entry(call.clone())
                    .or_default()
                    .insert(id.clone());
            }
            self.open_holes += state.holes;
            self.functions.insert(id, state);
        }
        for (id, signature) in additions {
            self.by_result
                .entry(signature.result)
                .or_default()
                .insert(id.clone());
            self.signatures.insert(id, signature);
        }
        if let Some(types) = new_types {
            self.types = types;
        }
        self.nodes = total_nodes;
        self.revision = revision;
        Ok(())
    }

    pub fn inspect_struct(&self, ordinal: u32) -> Result<&StructType> {
        self.types
            .get(ordinal as usize)
            .ok_or_else(|| Failure::new("unknown_struct"))
    }

    pub fn inspect(&self, id: &str) -> Result<&Function> {
        Ok(&self.function_state(id)?.function)
    }

    pub fn context<'a>(&'a self, id: &str, hole: &str, after: Option<&str>) -> Result<Context<'a>> {
        use std::ops::Bound::{Excluded, Unbounded};
        let state = self.function_state(id)?;
        let Some(hole) = state.function.hole(hole) else {
            return Err(Failure::in_function("unknown_hole", id));
        };
        let lower = after.map_or(Unbounded, Excluded);
        let mut candidates = self
            .by_result
            .get(&hole.expected)
            .into_iter()
            .flat_map(|ids| ids.range::<str, _>((lower, Unbounded)))
            .map(|id| &self.functions[id].function.interface);
        let calls: Vec<_> = candidates
            .by_ref()
            .take(MAX_CANDIDATES)
            .map(|interface| Callable {
                id: &interface.id,
                parameters: &interface.parameters,
                has_contract: interface.requires.is_some() || interface.ensures.is_some(),
            })
            .collect();
        let after = candidates
            .next()
            .and_then(|_| calls.last().map(|last| last.id));
        let intent_operations: &[_] = if hole.expected == Type::U32 {
            &["extract_bits"]
        } else {
            &[]
        };
        let expected_struct = if let Type::Struct(id) = hole.expected {
            Some(self.inspect_struct(id)?)
        } else {
            None
        };
        Ok(Context {
            hole,
            interface: &state.function.interface,
            effects: [],
            heap_allocation: false,
            ownership: if expected_struct.is_some() {
                "copy_struct"
            } else {
                "copy_scalars"
            },
            obligations: ["typecheck", "close_all_holes", "validate_task_behavior"],
            dependencies: &state.dependencies,
            calls,
            intent_operations,
            after,
            expected_struct,
        })
    }

    pub fn relationships(&self, id: &str) -> Result<Relationships<'_>> {
        let state = self.function_state(id)?;
        let mut affected = BTreeSet::new();
        let mut next = VecDeque::from([id]);
        while let Some(callee) = next.pop_front() {
            if let Some(callers) = self.consumers.get(callee) {
                for caller in callers {
                    if caller != id && affected.insert(caller.as_str()) {
                        next.push_back(caller);
                    }
                }
            }
        }
        Ok(Relationships {
            dependencies: &state.dependencies,
            affected,
        })
    }

    pub fn closed_module(&self) -> Result<Module> {
        if !self.functions.contains_key("main") && self.open_holes == 0 {
            return Err(Failure::new("missing_entry"));
        }
        self.validation_module()
    }

    /// Check a hole-free workspace for the reference evaluator, even without an executable entry.
    pub fn validation_module(&self) -> Result<Module> {
        if self.open_holes != 0 {
            return Err(Failure::new("unresolved_holes"));
        }
        let functions = self
            .functions
            .iter()
            .map(|(id, state)| {
                adapter::function(&state.function, self.types.len())
                    .map(|(syntax, _)| syntax)
                    .map_err(|error| Failure::rejected(id, error))
            })
            .collect::<Result<_>>()?;
        check::check(
            crate::parse::File {
                concrete: None,
                type_names: vec![],
                requirements: vec![],
                functions,
                enums: Vec::new(),
                structs: self.types.clone(),
                namespaces: Vec::new(),
                root: 0,
                constants: Vec::new(),
            },
            &[],
            &segel_core::Capabilities::NONE,
        )
        .map_err(|diagnostic| Failure {
            diagnostic: Some(diagnostic),
            ..Failure::new("closed_check_failed")
        })
    }

    /// Refresh a validation module from this workspace after body-only changes.
    /// Callers supply every changed body since they obtained the module. An
    /// interface or type addition requires a new validation module.
    pub fn refresh_validation_bodies(
        &self,
        module: &mut Module,
        changed: &BTreeSet<String>,
    ) -> Result<Vec<usize>> {
        if self.open_holes != 0 {
            return Err(Failure::new("unresolved_holes"));
        }
        if module.program.functions.len() != self.functions.len()
            || module.program.structs.len() != self.types.len()
        {
            return Err(Failure::new("shape_changed"));
        }
        let mut updates = Vec::with_capacity(changed.len());
        for id in changed {
            let index = module
                .symbols
                .binary_search_by(|symbol| symbol.name.cmp(id))
                .map_err(|_| Failure::in_function("unknown_function", id))?;
            let state = self.function_state(id)?;
            let (syntax, _) = adapter::function(&state.function, self.types.len())
                .map_err(|error| Failure::rejected(id, error))?;
            let (name_span, body_span) = (syntax.span, syntax.body_span);
            let function = module
                .check_graph_body(syntax)
                .map_err(|error| Failure::rejected(id, error))?;
            updates.push((index, function, name_span, body_span));
        }
        let mut indices = Vec::with_capacity(updates.len());
        for (index, function, name_span, body_span) in updates {
            module.program.functions[index] = function;
            module.symbols[index].name_span = name_span;
            module.symbols[index].body_span = body_span;
            indices.push(index);
        }
        Ok(indices)
    }

    fn function_state(&self, id: &str) -> Result<&FunctionState> {
        self.functions
            .get(id)
            .ok_or_else(|| Failure::in_function("unknown_function", id))
    }
}

fn stage_types(existing: &[StructType], declarations: Vec<StructDecl>) -> Result<Vec<StructType>> {
    if existing.len() + declarations.len() > 4096 {
        return Err(Failure::new("too_many_structs"));
    }
    let mut names: BTreeSet<_> = existing
        .iter()
        .map(|structure| structure.name.clone())
        .collect();
    let mut types = existing.to_vec();
    for structure in declarations {
        if !adapter::valid_id(&structure.id) || matches!(structure.id.as_str(), "Option" | "Result")
        {
            return Err(Failure::new("invalid_struct_name"));
        }
        if !names.insert(structure.id.clone()) {
            return Err(Failure::new("duplicate_struct"));
        }
        if structure
            .fields
            .iter()
            .any(|field| !adapter::valid_id(&field.name))
        {
            return Err(Failure::new("invalid_struct_field"));
        }
        types.push(StructType {
            name: structure.id,
            fields: structure
                .fields
                .into_iter()
                .map(|field| StructField {
                    name: field.name,
                    ty: field.ty,
                    offset: 0,
                })
                .collect(),
            size: 0,
            align: 0,
            copyable: true,
            needs_drop: false,
        });
    }
    check::structs::finish(&mut types).map_err(|diagnostic| Failure {
        diagnostic: Some(diagnostic),
        ..Failure::new("invalid_structs")
    })?;
    Ok(types)
}
