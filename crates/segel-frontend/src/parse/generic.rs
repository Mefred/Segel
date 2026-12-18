//! Explicit function and nominal type specialization. The parser binds only type positions.
//! A separate rigid instance validates every declaration, even if unused.

use super::Parser;
use crate::lex::Kind;
use crate::{Diagnostic, Result};
use bumpalo::Bump;
use segel_core::{Span, StructType, Type};
use std::collections::{HashMap, HashSet, VecDeque};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Item {
    Function,
    Struct,
    Enum,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Declaration<'s> {
    pub module: usize,
    pub name: &'s str,
    pub kind: Item,
}

#[derive(Clone, Copy)]
pub(super) struct Instance<'s> {
    pub symbol: &'s str,
    pub ty: Option<Type>,
}

#[derive(Clone)]
pub(super) struct Template {
    pub start: usize,
    pub end: usize,
    copy: Vec<bool>,
}

pub(super) struct Request<'s> {
    pub decl: Declaration<'s>,
    pub instance: Instance<'s>,
    pub args: Vec<Type>,
    pub span: Span,
    pub rigid: bool,
}

pub(super) struct Registry<'s> {
    arena: &'s Bump,
    pub structs: usize,
    pub enums: usize,
    pub opaque: Vec<StructType>,
    pub sealed: HashMap<u32, (usize, Option<super::PrefixView>)>,
    declarations: Vec<(Declaration<'s>, Span, Vec<Type>)>,
    pub type_names: Vec<(Type, &'s str, Vec<Type>)>,
    pub references: HashMap<(usize, &'s str), Type>,
    pub declared: HashSet<(usize, &'s str)>,
    templates: HashMap<Declaration<'s>, Template>,
    pending: VecDeque<Request<'s>>,
    checks: VecDeque<Request<'s>>,
    symbol_bytes: usize,
    seen: HashMap<(usize, Item, String), Instance<'s>>,
    pub requirements: Vec<(Type, Span)>,
    remaining: usize,
}

fn error(span: Span, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new("S0135", span, message)
}

impl<'s> Registry<'s> {
    pub fn new(arena: &'s Bump, structs: usize, enums: usize) -> Self {
        Self {
            arena,
            structs,
            enums,
            declarations: vec![],
            type_names: vec![],
            references: HashMap::new(),
            opaque: vec![],
            sealed: HashMap::new(),
            declared: HashSet::new(),
            templates: HashMap::new(),
            pending: VecDeque::new(),
            checks: VecDeque::new(),
            symbol_bytes: 4 * 1024 * 1024,
            seen: HashMap::new(),
            requirements: vec![],
            remaining: 1_000_000,
        }
    }

    fn parameter(&mut self, name: &str, copyable: bool) -> Type {
        let index = self.opaque.len();
        self.opaque.push(StructType {
            name: name.to_owned(),
            fields: vec![],
            size: 0,
            align: 1,
            copyable,
            needs_drop: false,
        });
        Type::Struct(index as u32)
    }

    // Parameter IDs in the saved headers are offsets until we know
    // exactly how many executable structures have been requested.
    pub fn start_checks(&mut self) -> Result<()> {
        let base = self.structs as u32;
        self.structs += self.opaque.len();
        for (decl, span, mut args) in std::mem::take(&mut self.declarations) {
            for arg in &mut args {
                let Type::Struct(index) = arg else {
                    unreachable!()
                };
                *index += base;
            }
            self.request(decl, args, span, true)?;
        }
        Ok(())
    }

    pub fn concrete_done(&self) -> bool {
        self.pending.is_empty() && !self.declarations.is_empty()
    }

    fn request(
        &mut self,
        decl: Declaration<'s>,
        args: Vec<Type>,
        span: Span,
        rigid: bool,
    ) -> Result<Instance<'s>> {
        let Declaration { module, name, kind } = decl;
        // A rigid body can mention a concrete type already used in a
        // non-generic signature. Both occurrences must have the same ID.
        let key = (
            module,
            kind,
            symbol(name, &args, rigid && kind == Item::Function),
        );
        if let Some(&existing) = self.seen.get(&key) {
            return Ok(existing);
        }
        self.symbol_bytes = self
            .symbol_bytes
            .checked_sub(key.2.len())
            .filter(|_| self.seen.len() < 1024)
            .ok_or_else(|| error(span, format!("specialization limit reached in `{name}`")))?;
        let symbol: &'s str = self.arena.alloc_str(&key.2);
        let ty = match kind {
            Item::Function => None,
            Item::Struct => {
                self.structs += 1;
                Some(Type::Struct((self.structs - 1) as u32))
            }
            Item::Enum => {
                self.enums += 1;
                Some(Type::Enum((self.enums - 1) as u32))
            }
        };
        if let Some(ty) = ty {
            self.type_names.push((ty, name, args.clone()));
        }
        let instance = Instance { symbol, ty };
        self.seen.insert(key, instance);
        let queue = if rigid {
            &mut self.checks
        } else {
            &mut self.pending
        };
        queue.push_back(Request {
            decl,
            instance,
            args,
            span,
            rigid,
        });
        Ok(instance)
    }

    // Complete the concrete closure first. All later functions and layouts
    // are validation-only and can be removed without renumbering any ID.
    pub fn next(&mut self) -> Result<Option<(Request<'s>, Template)>> {
        let Some(request) = self.pending.pop_front().or_else(|| self.checks.pop_front()) else {
            return Ok(None);
        };
        let template = self.templates.get(&request.decl).ok_or_else(|| {
            error(
                request.span,
                format!("unknown generic function `{}`", request.decl.name),
            )
        })?;
        if template.copy.len() != request.args.len() {
            return Err(error(
                request.span,
                format!(
                    "`{}` expects {} type arguments, found {}",
                    request.decl.name,
                    template.copy.len(),
                    request.args.len()
                ),
            ));
        }
        self.remaining = self
            .remaining
            .checked_sub(template.end - template.start)
            .ok_or_else(|| {
                error(
                    request.span,
                    format!("specialization limit reached in `{}`", request.decl.name),
                )
            })?;
        for (&copy, &ty) in template.copy.iter().zip(&request.args) {
            if copy {
                self.requirements.push((ty, request.span));
            }
        }
        Ok(Some((request, template.clone())))
    }
}

// These internal names use characters unavailable in source identifiers.
// Nominal IDs distinguish identically spelled types from different modules.
fn symbol(name: &str, args: &[Type], rigid: bool) -> String {
    fn key(ty: Type) -> String {
        match ty {
            Type::Struct(id) => format!("s{id}"),
            Type::Enum(id) => format!("e{id}"),
            Type::Boxed(element) => format!(
                "{}{}",
                if element.is_slice() { "slice" } else { "box" },
                key(element.ty())
            ),
            Type::Unit => "unit".into(),
            _ => format!("{ty:?}").to_ascii_lowercase(),
        }
    }
    let prefix = if rigid { "$check$" } else { "$" };
    format!(
        "{name}{prefix}{}",
        args.iter().copied().map(key).collect::<Vec<_>>().join("$")
    )
}

#[derive(Default)]
pub(super) struct Scope<'t, 's> {
    pub registry: Option<&'t mut Registry<'s>>,
    pub uses_type_template: bool,
    pub type_templates: Option<&'t HashMap<&'s str, Declaration<'s>>>,
    pub imports: Option<&'t HashMap<&'s str, usize>>,
    pub module: usize,
    pub instance: Option<&'t Request<'s>>,
    pub bindings: Vec<(&'s str, Type)>,
}

impl<'s> Parser<'_, 's> {
    pub(super) fn generic_header(
        &mut self,
        name: &'s str,
        span: Span,
        start: usize,
        kind: Item,
    ) -> Result<Option<&'s str>> {
        if kind == Item::Function && name == "main" {
            return Err(error(span, "main cannot have type parameters"));
        }
        let mut copy = Vec::new();
        loop {
            let (param, site) = self.ident()?;
            if matches!(param, "Option" | "Result" | "Box" | "host")
                || self.generic.bindings.iter().any(|(n, _)| *n == param)
                || self.types.get(param).is_some()
                || self
                    .generic
                    .type_templates
                    .is_some_and(|types| types.contains_key(param))
            {
                return Err(error(site, "duplicate or conflicting type parameter"));
            }
            if copy.len() >= 16 {
                return Err(error(site, "at most 16 type parameters are supported"));
            }
            let bound = self.take(":");
            if bound {
                self.expect("copy")?;
            }
            let ty = if let Some(instance) = self.generic.instance {
                instance.args[copy.len()]
            } else {
                self.generic
                    .registry
                    .as_mut()
                    .ok_or_else(|| error(span, "generic declaration needs a full check"))?
                    .parameter(param, bound)
            };
            self.generic.bindings.push((param, ty));
            copy.push(bound);
            if !self.take(",") {
                break;
            }
        }
        self.expect(">")?;
        if let Some(instance) = self.generic.instance {
            return Ok(Some(instance.instance.symbol));
        }
        let args: Vec<_> = self.generic.bindings.iter().map(|&(_, ty)| ty).collect();
        self.generic.bindings.clear();
        // These keywords only start top-level declarations. Each saved
        // range is subsequently parsed to its exact end, even if unused.
        while !matches!(
            self.current().kind,
            Kind::Eof | Kind::Word("pub" | "fn" | "const" | "enum" | "struct")
        ) {
            self.advance();
        }
        let registry = self.generic.registry.as_mut().unwrap();
        let decl = Declaration {
            module: self.generic.module,
            name,
            kind,
        };
        registry.templates.insert(
            decl,
            Template {
                start,
                end: self.cursor,
                copy,
            },
        );
        registry.declarations.push((decl, span, args));
        Ok(None)
    }

    fn call_origin(&self, name: &str) -> usize {
        self.generic
            .imports
            .and_then(|imports| imports.get(name))
            .copied()
            .unwrap_or(self.generic.module)
    }

    pub(super) fn check_plain_call(&self, name: &str, span: Span) -> Result<()> {
        if let Some(registry) = self.generic.registry.as_ref()
            && !registry.declared.is_empty()
            && registry.declared.contains(&(self.call_origin(name), name))
        {
            return Err(error(
                span,
                format!("provide explicit type arguments for `{name}` with `::<...>`"),
            ));
        }
        Ok(())
    }

    pub(super) fn type_arguments(&mut self, span: Span) -> Result<Vec<Type>> {
        self.expect("<")?;
        let mut args = Vec::new();
        loop {
            if args.len() >= 16 {
                return Err(error(span, "at most 16 type arguments are supported"));
            }
            args.push(self.nested(Self::ty)?);
            if !self.take(",") {
                break;
            }
        }
        self.close_type_arguments()?;
        Ok(args)
    }

    pub(super) fn specialize_type(
        &mut self,
        name: &'s str,
        span: Span,
        args: Vec<Type>,
    ) -> Result<Instance<'s>> {
        self.generic.uses_type_template = true;
        let decl = self
            .generic
            .type_templates
            .and_then(|types| types.get(name))
            .copied()
            .ok_or_else(|| error(span, format!("unknown generic type `{name}`")))?;
        let rigid = self.generic.instance.is_some_and(|r| r.rigid);
        let registry = self.generic.registry.as_mut().unwrap();
        let instance = registry.request(decl, args, span, rigid)?;
        registry
            .references
            .insert((self.generic.module, instance.symbol), instance.ty.unwrap());
        Ok(instance)
    }

    pub(super) fn specialize(
        &mut self,
        name: &'s str,
        span: Span,
        args: Vec<Type>,
    ) -> Result<&'s str> {
        if !self.at("(") {
            return Err(error(span, "expected a call after type arguments"));
        }
        let rigid = self.generic.instance.is_some_and(|r| r.rigid);
        let module = self.call_origin(name);
        let registry = self
            .generic
            .registry
            .as_mut()
            .ok_or_else(|| error(span, format!("unknown generic function `{name}`")))?;
        let decl = Declaration {
            module,
            name,
            kind: Item::Function,
        };
        Ok(registry.request(decl, args, span, rigid)?.symbol)
    }
}
