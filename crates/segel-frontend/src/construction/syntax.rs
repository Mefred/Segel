//! The versioned authoring data, independent of the source parser and checked core.

use segel_core::{Binary, ByteOrder, CastMode, Type, Unary};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub format: u32,
    #[serde(default, alias = "records", skip_serializing_if = "Vec::is_empty")]
    pub structs: Vec<StructDecl>,
    pub functions: Vec<Function>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Function {
    pub interface: Interface,
    pub body: Body,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Interface {
    pub id: String,
    pub parameters: Vec<Binding>,
    pub result: Type,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requires: Option<Expr>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ensures: Option<Expr>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub name: String,
    pub ty: Type,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StructDecl {
    pub id: String,
    pub fields: Vec<Binding>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Member {
    pub name: String,
    pub value: Expr,
}

fn immutable(mutable: &bool) -> bool {
    !mutable
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Body {
    Return {
        value: Expr,
    },
    If {
        condition: Expr,
        yes: Box<Body>,
        no: Box<Body>,
    },
    Let {
        binding: Binding,
        #[serde(default, skip_serializing_if = "immutable")]
        mutable: bool,
        value: Expr,
        next: Box<Body>,
    },
    Assign {
        target: Expr,
        value: Expr,
        next: Box<Body>,
    },
    ByteBuffer {
        name: String,
        length: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        initial: Option<Vec<u8>>,
        next: Box<Body>,
    },
    StoreWord {
        array: String,
        index: Expr,
        word: Type,
        order: ByteOrder,
        value: Expr,
        next: Box<Body>,
    },
    FoldRange {
        accumulator: Binding,
        initial: Expr,
        index: Binding,
        end: Expr,
        updates: Vec<Expr>,
        next: Box<Body>,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Expr {
    Hole {
        id: String,
        ty: Type,
    },
    Value {
        name: String,
    },
    Unit,
    Bool {
        value: bool,
    },
    Int {
        value: u64,
    },
    /// Preserve decimal text for contextual rounding in the checker.
    Float {
        value: String,
    },
    Typed {
        ty: Type,
        value: Box<Expr>,
    },
    Unary {
        operator: Unary,
        value: Box<Expr>,
    },
    Binary {
        operator: Binary,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Cast {
        ty: Type,
        value: Box<Expr>,
        #[serde(default, skip_serializing_if = "CastMode::is_checked")]
        mode: CastMode,
    },
    Call {
        function: String,
        arguments: Vec<Expr>,
    },
    #[serde(alias = "record")]
    Struct {
        #[serde(rename = "struct", alias = "record")]
        structure: String,
        fields: Vec<Member>,
    },
    Field {
        value: Box<Expr>,
        field: String,
    },
    Intrinsic {
        name: String,
        arguments: Vec<Expr>,
    },
    LoadWord {
        array: String,
        index: Box<Expr>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        word: Option<Type>,
        order: ByteOrder,
    },
    ExtractBits {
        value: Box<Expr>,
        offset: u8,
        width: u8,
    },
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Edit {
    Declare {
        interface: Interface,
    },
    #[serde(alias = "declare_record")]
    DeclareStruct {
        #[serde(rename = "struct", alias = "record")]
        structure: StructDecl,
    },
    ReplaceBody {
        function: String,
        body: Body,
    },
    Fill {
        function: String,
        hole: String,
        value: Expr,
    },
    FillSource {
        function: String,
        hole: String,
        source: String,
    },
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Buffer<'a> {
    pub name: &'a str,
    pub length: u32,
}

#[derive(Clone, Copy)]
enum InScope<'a> {
    Value(&'a Binding, bool),
    Buffer(Buffer<'a>),
}

impl<'a> InScope<'a> {
    fn name(self) -> &'a str {
        match self {
            Self::Value(binding, _) => &binding.name,
            Self::Buffer(binding) => binding.name,
        }
    }
}

impl Body {
    fn walk<'a>(
        &'a self,
        scope: &mut Vec<InScope<'a>>,
        visit: &mut impl FnMut(&'a Expr, &[InScope<'a>]),
    ) {
        let mut expression = |value: &'a Expr| value.walk(&mut |node| visit(node, scope));
        match self {
            Self::Return { value } => expression(value),
            Self::If { condition, yes, no } => {
                expression(condition);
                yes.walk(scope, visit);
                no.walk(scope, visit);
            }
            Self::Let {
                binding,
                value,
                next,
                mutable,
            } => {
                expression(value);
                scope.push(InScope::Value(binding, *mutable));
                next.walk(scope, visit);
                scope.pop();
            }
            Self::Assign {
                target,
                value,
                next,
            } => {
                expression(target);
                expression(value);
                next.walk(scope, visit);
            }
            Self::ByteBuffer {
                name, length, next, ..
            } => {
                scope.push(InScope::Buffer(Buffer {
                    name,
                    length: *length,
                }));
                next.walk(scope, visit);
                scope.pop();
            }
            Self::StoreWord {
                index, value, next, ..
            } => {
                expression(index);
                expression(value);
                next.walk(scope, visit);
            }
            Self::FoldRange {
                accumulator,
                initial,
                index,
                end,
                updates,
                next,
            } => {
                expression(initial);
                scope.push(InScope::Value(accumulator, true));
                end.walk(&mut |node| visit(node, scope));
                scope.push(InScope::Value(index, false));
                for update in updates {
                    update.walk(&mut |node| visit(node, scope));
                }
                scope.pop();
                next.walk(scope, visit);
                scope.pop();
            }
        }
    }

    pub(super) fn hole_mut(&mut self, id: &str) -> Option<&mut Expr> {
        match self {
            Self::Return { value } => value.hole_mut(id),
            Self::If { condition, yes, no } => condition
                .hole_mut(id)
                .or_else(|| yes.hole_mut(id))
                .or_else(|| no.hole_mut(id)),
            Self::Let { value, next, .. } => value.hole_mut(id).or_else(|| next.hole_mut(id)),
            Self::Assign {
                target,
                value,
                next,
            } => target
                .hole_mut(id)
                .or_else(|| value.hole_mut(id))
                .or_else(|| next.hole_mut(id)),
            Self::ByteBuffer { next, .. } => next.hole_mut(id),
            Self::StoreWord {
                index, value, next, ..
            } => index
                .hole_mut(id)
                .or_else(|| value.hole_mut(id))
                .or_else(|| next.hole_mut(id)),
            Self::FoldRange {
                initial,
                end,
                updates,
                next,
                ..
            } => initial
                .hole_mut(id)
                .or_else(|| end.hole_mut(id))
                .or_else(|| updates.iter_mut().find_map(|expr| expr.hole_mut(id)))
                .or_else(|| next.hole_mut(id)),
        }
    }
}

impl Expr {
    fn walk<'a>(&'a self, visit: &mut impl FnMut(&'a Expr)) {
        visit(self);
        match self {
            Self::LoadWord { index: value, .. }
            | Self::Field { value, .. }
            | Self::Typed { value, .. }
            | Self::Unary { value, .. }
            | Self::Cast { value, .. }
            | Self::ExtractBits { value, .. } => value.walk(visit),
            Self::Binary { left, right, .. } => {
                left.walk(visit);
                right.walk(visit);
            }
            Self::Struct { fields, .. } => {
                for field in fields {
                    field.value.walk(visit);
                }
            }
            Self::Call { arguments, .. } | Self::Intrinsic { arguments, .. } => {
                for argument in arguments {
                    argument.walk(visit);
                }
            }
            Self::Hole { .. }
            | Self::Value { .. }
            | Self::Unit
            | Self::Bool { .. }
            | Self::Int { .. }
            | Self::Float { .. } => {}
        }
    }

    fn hole_mut(&mut self, id: &str) -> Option<&mut Self> {
        if matches!(self, Self::Hole { id: name, .. } if name == id) {
            return Some(self);
        }
        match self {
            Self::LoadWord { index: value, .. }
            | Self::Field { value, .. }
            | Self::Typed { value, .. }
            | Self::Unary { value, .. }
            | Self::Cast { value, .. }
            | Self::ExtractBits { value, .. } => value.hole_mut(id),
            Self::Binary { left, right, .. } => left.hole_mut(id).or_else(|| right.hole_mut(id)),
            Self::Struct { fields, .. } => {
                fields.iter_mut().find_map(|field| field.value.hole_mut(id))
            }
            Self::Call { arguments, .. } | Self::Intrinsic { arguments, .. } => {
                arguments.iter_mut().find_map(|node| node.hole_mut(id))
            }
            Self::Hole { .. }
            | Self::Value { .. }
            | Self::Unit
            | Self::Bool { .. }
            | Self::Int { .. }
            | Self::Float { .. } => None,
        }
    }
}

impl Function {
    pub(super) fn hole_count(&self) -> usize {
        let mut count = 0;
        self.body.walk(&mut Vec::new(), &mut |node, _| {
            if matches!(node, Expr::Hole { .. }) {
                count += 1;
            }
        });
        count
    }

    pub(super) fn hole(&self, name: &str) -> Option<Hole<'_>> {
        let mut found = None;
        let mut scope = self
            .interface
            .parameters
            .iter()
            .map(|binding| InScope::Value(binding, false))
            .collect();
        self.body.walk(&mut scope, &mut |expr, scope| {
            if let Expr::Hole { id, ty } = expr
                && id == name
            {
                let bindings = scope
                    .iter()
                    .copied()
                    .map(|item| (item.name(), item))
                    .collect::<std::collections::BTreeMap<_, _>>();
                let mut hole = Hole {
                    id,
                    expected: *ty,
                    values: Vec::new(),
                    writable: Vec::new(),
                    buffers: Vec::new(),
                };
                for binding in bindings.into_values() {
                    match binding {
                        InScope::Value(binding, mutable) => {
                            if mutable {
                                hole.writable.push(binding.name.clone());
                            }
                            hole.values.push(binding.clone());
                        }
                        InScope::Buffer(buffer) => hole.buffers.push(buffer),
                    }
                }
                found = Some(hole);
            }
        });
        found
    }

    pub(super) fn dependencies(&self) -> std::collections::BTreeSet<&str> {
        let mut names = std::collections::BTreeSet::new();
        self.body.walk(&mut Vec::new(), &mut |expr, _| {
            if let Expr::Call { function, .. } = expr {
                names.insert(function.as_str());
            }
        });
        names
    }
}

#[derive(Debug, Serialize)]
pub struct Hole<'a> {
    pub id: &'a str,
    pub expected: Type,
    pub values: Vec<Binding>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub writable: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub buffers: Vec<Buffer<'a>>,
}
