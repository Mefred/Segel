//! Explicit function specialization. The parser binds only type positions.
//! A separate rigid instance validates every declaration, even if unused.

use super::Parser;
use crate::lex::Kind;
use crate::{Diagnostic, Result};
use bumpalo::Bump;
use segel_core::{Span, StructType, Type};
use std::collections::{HashMap, HashSet, VecDeque};

#[derive(Clone)]
pub(super) struct Template {
    pub start: usize,
    pub end: usize,
    copy: Vec<bool>,
}

pub(super) struct Request<'s> {
    pub module: usize,
    pub name: &'s str,
    pub symbol: &'s str,
    pub args: Vec<Type>,
    pub span: Span,
    pub rigid: bool,
}

pub(super) struct Registry<'s> {
    arena: &'s Bump,
    first: usize,
    pub opaque: Vec<StructType>,
    pub declared: HashSet<(usize, &'s str)>,
    templates: HashMap<(usize, &'s str), Template>,
    pending: VecDeque<Request<'s>>,
    checks: VecDeque<Request<'s>>,
    symbol_bytes: usize,
    seen: HashMap<(usize, String), &'s str>,
    pub requirements: Vec<(Type, Span)>,
    remaining: usize,
}

fn error(span: Span, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new("S0135", span, message)
}

impl<'s> Registry<'s> {
    pub fn new(arena: &'s Bump, first: usize) -> Self {
        Self {
            arena,
            first,
            opaque: vec![],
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
        let index = self.first + self.opaque.len();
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

    fn request(
        &mut self,
        module: usize,
        name: &'s str,
        args: Vec<Type>,
        span: Span,
        rigid: bool,
    ) -> Result<&'s str> {
        let key = (module, symbol(name, &args, rigid));
        if let Some(&existing) = self.seen.get(&key) {
            return Ok(existing);
        }
        self.symbol_bytes = self
            .symbol_bytes
            .checked_sub(key.1.len())
            .filter(|_| self.seen.len() < 1024)
            .ok_or_else(|| error(span, format!("specialization limit reached in `{name}`")))?;
        let symbol: &'s str = self.arena.alloc_str(&key.1);
        self.seen.insert(key, symbol);
        let queue = if rigid {
            &mut self.checks
        } else {
            &mut self.pending
        };
        queue.push_back(Request {
            module,
            name,
            args,
            span,
            symbol,
            rigid,
        });
        Ok(symbol)
    }

    // Complete the concrete closure first. All later functions and layouts
    // are validation-only and can be removed without renumbering any ID.
    pub fn next(&mut self) -> Result<Option<(Request<'s>, Template)>> {
        let Some(request) = self.pending.pop_front().or_else(|| self.checks.pop_front()) else {
            return Ok(None);
        };
        let template = self
            .templates
            .get(&(request.module, request.name))
            .ok_or_else(|| {
                error(
                    request.span,
                    format!("unknown generic function `{}`", request.name),
                )
            })?;
        if template.copy.len() != request.args.len() {
            return Err(error(
                request.span,
                format!(
                    "`{}` expects {} type arguments, found {}",
                    request.name,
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
                    format!("specialization limit reached in `{}`", request.name),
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
    ) -> Result<Option<&'s str>> {
        if name == "main" {
            return Err(error(span, "main cannot have type parameters"));
        }
        let mut copy = Vec::new();
        loop {
            let (param, site) = self.ident()?;
            if matches!(param, "Option" | "Result" | "Box" | "host")
                || self.generic.bindings.iter().any(|(n, _)| *n == param)
                || self.types.get(param).is_some()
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
            return Ok(Some(instance.symbol));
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
        registry.templates.insert(
            (self.generic.module, name),
            Template {
                start,
                end: self.cursor,
                copy,
            },
        );
        registry.request(self.generic.module, name, args, span, true)?;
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

    pub(super) fn specialize(&mut self, name: &'s str, span: Span) -> Result<&'s str> {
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
        if !self.at("(") {
            return Err(error(span, "expected a call after type arguments"));
        }
        let rigid = self
            .generic
            .instance
            .map_or(!self.generic.bindings.is_empty(), |r| r.rigid);
        let module = self.call_origin(name);
        let registry = self
            .generic
            .registry
            .as_mut()
            .ok_or_else(|| error(span, format!("unknown generic function `{name}`")))?;
        registry.request(module, name, args, span, rigid)
    }
}
