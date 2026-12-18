//! Atomic body checks under unchanged semantic interfaces.

use std::collections::HashMap;

use segel_core::{Function, Span};

use crate::{
    MAX_PROJECT_BYTES, MAX_SOURCE_BYTES, Module, Result,
    check::{self, Globals, Signature},
    lex, parse,
};

pub(crate) struct BodyLookup {
    signatures: Vec<Signature>,
    local: HashMap<String, HashMap<String, usize>>,
    types: parse::BodyTypes,
}

impl BodyLookup {
    fn new(module: &Module) -> Self {
        let mut local: HashMap<String, HashMap<String, usize>> = HashMap::new();
        let signatures = module
            .program
            .functions
            .iter()
            .enumerate()
            .map(|(id, function)| {
                let (namespace, name) = split(&function.name);
                local
                    .entry(namespace.to_owned())
                    .or_default()
                    .insert(name.to_owned(), id);
                Signature {
                    updates_receiver: module.symbols[id].updates_receiver,
                    id,
                    parameters: function.parameters.clone(),
                    result: function.result,
                    io: function.io,
                }
            })
            .collect();
        Self {
            signatures,
            local,
            types: parse::BodyTypes::new(
                &module.program.enums,
                !module.streams.is_empty() || !module.capabilities.is_empty(),
            ),
        }
    }
}

fn split(qualified: &str) -> (&str, &str) {
    qualified.rsplit_once("::").unwrap_or(("", qualified))
}

pub struct BodyCandidate<'s> {
    pub index: usize,
    pub declaration_start: u32,
    pub source: &'s str,
}

pub struct BodyChanges {
    pub relocated: bool,
}

struct Update {
    index: usize,
    function: Function,
    callees: Vec<usize>,
    requires_shared_ir: bool,
    name_span: Span,
    body_span: Span,
    declaration_start: u32,
    growth: i32,
}

impl Module {
    pub(crate) fn check_graph_body(&self, function: parse::Function<'_>) -> Result<Function> {
        let lookup = self.body_lookup.get_or_init(|| BodyLookup::new(self));
        let signature = |name: &str| {
            let index = lookup.local.get("")?.get(name)?;
            lookup.signatures.get(*index)
        };
        check::recheck(
            function,
            &signature,
            &self.program,
            Globals {
                access: Some(("", &self.sealed)),
                types: None,
                constants: None,
                grants: &self.capabilities,
                wide_enums: Some(self.wide_enums()),
            },
        )
        .map(|(function, _, _)| function)
    }

    /// Check and replace function bodies in declaration order. Each
    /// candidate contains the complete declaration at its new source offset.
    /// Inapplicable edits leave the project available for a full check.
    /// Diagnostics and inapplicable edits leave every checked body untouched.
    pub fn recheck_bodies(
        &mut self,
        candidates: &[BodyCandidate<'_>],
    ) -> Result<Option<BodyChanges>> {
        if candidates.is_empty() {
            return Ok(None);
        }
        let mut updates = Vec::with_capacity(candidates.len());
        let mut offset_change = 0i32;
        let mut first = 0;
        for &BodyCandidate {
            index,
            declaration_start,
            source,
        } in candidates
        {
            let Some(symbol) = self.symbols.get(index) else {
                return Ok(None);
            };
            // Editing a template affects all its instances. Removing a
            // generic call may also remove an instance. New generic calls
            // require the registry and fall back during reparse below.
            if symbol.uses_type_template
                || symbol.is_specialization()
                || symbol
                    .callees
                    .iter()
                    .any(|&id| self.symbols[id].is_specialization())
                || index < first
                || source.len() > MAX_SOURCE_BYTES
                || symbol.declaration_start.checked_add_signed(offset_change)
                    != Some(declaration_start)
            {
                return Ok(None);
            }
            first = index + 1;
            let Ok(length) = i32::try_from(source.len()) else {
                return Ok(None);
            };
            let Some(end) = declaration_start.checked_add_signed(length) else {
                return Ok(None);
            };
            if end as usize > MAX_PROJECT_BYTES {
                return Ok(None);
            }
            let growth = length - (symbol.body_span.end - symbol.declaration_start) as i32;
            let Ok(mut tokens) = lex::scan(source) else {
                return Ok(None);
            };
            for token in &mut tokens {
                token.span.start += declaration_start;
                token.span.end += declaration_start;
            }
            let (namespace, name) = split(&symbol.name);
            let lookup = self.body_lookup.get_or_init(|| BodyLookup::new(self));
            let scoped_types = self.type_scopes.get(namespace);
            let scoped_constants = self.constant_scopes.get(namespace);
            let lookup_constant =
                |name: &str| scoped_constants.and_then(|scope| scope.get(name)).copied();
            let constants =
                scoped_constants.map(|_| &lookup_constant as &parse::ConstantLookup<'_>);
            let Ok(Some(function)) = lookup.types.reparse(&tokens, scoped_types, constants) else {
                return Ok(None);
            };
            if function.body_span.start
                != symbol.body_span.start.saturating_add_signed(offset_change)
                || function.body_span.end != end
                || function.span != symbol.name_span.shifted(offset_change)
                || function.declaration_start != declaration_start
                || function.name != name
                || function.updates_receiver != symbol.updates_receiver
                || function.public != symbol.public
                || function.io != symbol.io
                || function.result != symbol.result
                || !function
                    .parameters
                    .iter()
                    .map(|&(_, _, ty)| ty)
                    .eq(symbol.parameters.iter().copied())
            {
                return Ok(None);
            }
            let signature = |name: &str| {
                let id = lookup
                    .local
                    .get(namespace)?
                    .get(name)
                    .or_else(|| self.imports.get(namespace)?.get(name))?;
                lookup.signatures.get(*id)
            };
            let lookup_type = |name: &str| scoped_types.and_then(|scope| scope.get(name)).copied();
            let name_span = function.span;
            let body_span = function.body_span;
            let (mut checked, callees, requires_shared_ir) = check::recheck(
                function,
                &signature,
                &self.program,
                Globals {
                    access: Some((namespace, &self.sealed)),
                    types: (!namespace.is_empty()).then_some(&lookup_type as &dyn Fn(&str) -> _),
                    constants,
                    grants: &self.capabilities,
                    wide_enums: Some(self.wide_enums()),
                },
            )?;
            checked.name.clone_from(&symbol.name);
            updates.push(Update {
                index,
                function: checked,
                callees,
                requires_shared_ir,
                name_span,
                body_span,
                declaration_start,
                growth,
            });
            offset_change += growth;
        }
        let mut relocated = false;
        let mut start = 0;
        let mut offset_change = 0i32;
        for update in updates {
            self.relocate(start..update.index, offset_change);
            let symbol = &mut self.symbols[update.index];
            symbol.name_span = update.name_span;
            symbol.declaration_start = update.declaration_start;
            symbol.body_span = update.body_span;
            symbol.callees = update.callees;
            symbol.requires_shared_ir = update.requires_shared_ir;
            self.program.functions[update.index] = update.function;
            relocated |= update.growth != 0;
            start = update.index + 1;
            offset_change += update.growth;
        }
        self.relocate(start..self.symbols.len(), offset_change);
        Ok(Some(BodyChanges { relocated }))
    }

    fn relocate(&mut self, functions: std::ops::Range<usize>, offset: i32) {
        if offset == 0 {
            return;
        }
        for (symbol, function) in self.symbols[functions.clone()]
            .iter_mut()
            .zip(&mut self.program.functions[functions])
        {
            symbol.name_span = symbol.name_span.shifted(offset);
            symbol.declaration_start = symbol.declaration_start.saturating_add_signed(offset);
            symbol.body_span = symbol.body_span.shifted(offset);
            let shift = function.span_offset.unwrap_or_default() + offset;
            function.span_offset = (shift != 0).then_some(shift);
        }
    }
}
