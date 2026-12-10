//! Atomic function-body checks when the checked project's interface and spans remain valid.

use std::collections::HashMap;

use crate::{
    Module, Result,
    check::{self, Signature},
    lex, parse,
};

pub(crate) struct BodyLookup {
    signatures: Vec<Signature>,
    local: HashMap<String, HashMap<String, usize>>,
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
                    id,
                    parameters: function.parameters.clone(),
                    result: function.result,
                    io: function.io,
                }
            })
            .collect();
        Self { signatures, local }
    }
}

fn split(qualified: &str) -> (&str, &str) {
    qualified.rsplit_once("::").unwrap_or(("", qualified))
}

impl Module {
    /// Check and replace fixed-span scalar function bodies. Each candidate is
    /// the complete declaration at its original offset. An inapplicable edit
    /// returns false, allowing the caller to run the full project checker.
    /// Diagnostics and inapplicable edits leave every checked body untouched.
    pub fn recheck_bodies(&mut self, candidates: &[(usize, &str)]) -> Result<bool> {
        if candidates.is_empty()
            || !self.streams.is_empty()
            || !self.program.enums.is_empty()
            || !self.program.structs.is_empty()
        {
            return Ok(false);
        }
        let mut updates = Vec::with_capacity(candidates.len());
        for &(id, source) in candidates {
            let Some(symbol) = self.symbols.get(id) else {
                return Ok(false);
            };
            let offset = symbol.declaration_start;
            if source.len() != (symbol.body_span.end - offset) as usize {
                return Ok(false);
            }
            let Ok(mut tokens) = lex::scan(source) else {
                return Ok(false);
            };
            for token in &mut tokens {
                token.span.start += offset;
                token.span.end += offset;
            }
            let Ok(syntax) = parse::parse(&tokens) else {
                return Ok(false);
            };
            if !syntax.enums.is_empty() || !syntax.structs.is_empty() || syntax.functions.len() != 1
            {
                return Ok(false);
            }
            let function = syntax.functions.into_iter().next().unwrap();
            let (namespace, name) = split(&symbol.name);
            if function.body_span != symbol.body_span
                || function.span != symbol.name_span
                || function.declaration_start != offset
                || function.name != name
                || function.public != symbol.public
                || function.io != symbol.io
                || function.result != symbol.result
                || !function
                    .parameters
                    .iter()
                    .map(|&(_, _, ty)| ty)
                    .eq(symbol.parameters.iter().copied())
            {
                return Ok(false);
            }
            let lookup = self.body_lookup.get_or_init(|| BodyLookup::new(self));
            let signature = |name: &str| {
                let id = lookup
                    .local
                    .get(namespace)?
                    .get(name)
                    .or_else(|| self.imports.get(namespace)?.get(name))?;
                lookup.signatures.get(*id)
            };
            let mut checked = check::recheck_scalar(function, &signature)?;
            checked.name.clone_from(&symbol.name);
            updates.push((id, checked));
        }
        for (id, function) in updates {
            self.program.functions[id] = function;
        }
        Ok(true)
    }
}
