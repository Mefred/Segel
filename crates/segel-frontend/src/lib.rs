//! Parser and type checker for Segel source units and projects.

mod borrowck;
mod check;
pub mod construction;
mod lex;
mod parse;
mod recheck;

use segel_core::{Capabilities, Layout, Parameter, Program, Span, Stream, Type};
use serde::Serialize;

pub use recheck::{BodyCandidate, BodyChanges};

/// Find a named edit's body while retaining the original checked declaration.
pub fn named_body<'a>(header: &str, input: &'a str) -> Option<&'a str> {
    let source = input.trim();
    if source.starts_with(['{', '=']) {
        return Some(source);
    }
    if let Some(body) = source.strip_prefix(header).map(str::trim_start)
        && body.starts_with(['{', '='])
    {
        return Some(body);
    }
    let expected = lex::scan(header).ok()?;
    let supplied = lex::scan_prefix(source, expected.len()).ok()?;
    let (header_end, declaration) = expected.split_last()?;
    debug_assert_eq!(header_end.kind, lex::Kind::Eof);
    let body = supplied.get(declaration.len())?;
    if !matches!(body.kind, lex::Kind::Symbol("{" | "="))
        || declaration
            .iter()
            .zip(&supplied)
            .any(|(expected, supplied)| expected.kind != supplied.kind)
    {
        return None;
    }
    source.get(body.span.start as usize..)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Diagnostic {
    pub code: &'static str,
    pub span: Span,
    pub message: String,
}

impl Diagnostic {
    fn new(code: &'static str, span: Span, message: impl Into<String>) -> Self {
        Self {
            code,
            span,
            message: message.into(),
        }
    }
}

pub(crate) type Result<T> = std::result::Result<T, Diagnostic>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Symbol {
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub updates_receiver: bool,
    #[serde(skip_serializing)]
    uses_type_template: bool,
    #[serde(skip_serializing)]
    pub requires_shared_ir: bool,
    pub name: String,
    pub name_span: Span,
    #[serde(skip_serializing)]
    pub declaration_start: u32,
    pub body_span: Span,
    pub parameters: Vec<Parameter>,
    pub result: Type,
    pub public: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub io: bool,
    #[serde(skip_serializing)]
    pub callees: Vec<usize>,
}

impl Symbol {
    pub fn is_specialization(&self) -> bool {
        self.name.contains('$')
    }
}

pub struct Module {
    sealed: std::collections::HashMap<u32, check::Seal>,
    program: Program,
    entry: Option<usize>,
    symbols: Vec<Symbol>,
    streams: Vec<Stream>,
    capabilities: Capabilities,
    imports: std::collections::HashMap<String, std::collections::HashMap<String, usize>>,
    type_scopes:
        std::collections::HashMap<String, std::collections::HashMap<String, segel_core::Type>>,
    constant_scopes:
        std::collections::HashMap<String, std::collections::HashMap<String, parse::Constant>>,
    body_lookup: std::sync::OnceLock<recheck::BodyLookup>,
}

impl Module {
    pub fn program(&self) -> &Program {
        &self.program
    }
    pub fn symbols(&self) -> &[Symbol] {
        &self.symbols
    }

    pub fn entry(&self) -> Option<usize> {
        self.entry
    }

    pub fn streams(&self) -> &[Stream] {
        &self.streams
    }
    pub fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }

    pub fn wide_enums(&self) -> &std::collections::BTreeMap<u32, Layout> {
        &self.program.wide_enums
    }

    pub fn with_heap_budget(mut self, budget: Option<u64>) -> Self {
        self.program.heap_budget = budget;
        self
    }

    /// Check whether a record restricts construction and mutation to its defining module.
    pub fn is_sealed(&self, id: u32) -> bool {
        self.sealed.contains_key(&id)
    }

    /// Return the storage and length field names and the granted write permission.
    pub fn prefix_view(&self, id: u32) -> Option<(&str, Option<&str>, bool)> {
        let prefix = self.sealed.get(&id)?.prefix?;
        let fields = &self.program.structs[id as usize].fields;
        Some((
            &fields[prefix.data].name,
            prefix.length.map(|i| fields[i].name.as_str()),
            prefix.mutable,
        ))
    }

    /// Resolve in the requested module's checked scope, including imports.
    pub fn named_type(&self, qualified_name: &str) -> Option<Type> {
        let (module, name) = qualified_name
            .rsplit_once("::")
            .unwrap_or(("", qualified_name));
        self.type_scopes.get(module)?.get(name).copied()
    }

    pub fn source_type(&self, ty: Type) -> String {
        check::source_type(ty, &self.program.structs, &self.program.enums)
    }

    /// Resolve a checked module constant, including a module's visible imports.
    pub fn constant(&self, qualified_name: &str) -> Option<segel_core::Value> {
        let (module, name) = qualified_name
            .rsplit_once("::")
            .unwrap_or(("", qualified_name));
        Some(self.constant_scopes.get(module)?.get(name)?.value())
    }
}

pub const MAX_SOURCE_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_PROJECT_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_PROJECT_MODULES: usize = 256;

pub struct ProjectSource<'s> {
    pub module: &'s str,
    pub source: &'s str,
}

/// Check a closed project in input order. Spans address the input sources
/// separated by one virtual byte between successive sources.
pub fn check_project(sources: &[ProjectSource<'_>], root: &str) -> Result<Module> {
    check_project_with_streams(sources, root, &[])
}

pub fn check_project_with_streams(
    sources: &[ProjectSource<'_>],
    root: &str,
    streams: &[Stream],
) -> Result<Module> {
    check_project_with_capabilities(sources, root, streams, &Capabilities::default())
}

pub fn check_project_with_capabilities(
    sources: &[ProjectSource<'_>],
    root: &str,
    streams: &[Stream],
    capabilities: &Capabilities,
) -> Result<Module> {
    use std::collections::HashSet;

    let project_error = |code, message| Diagnostic::new(code, Span::default(), message);
    capabilities
        .validate()
        .map_err(|message| project_error("S0133", message))?;
    if capabilities.input.as_ref().is_some_and(|input| {
        input
            .bindings
            .keys()
            .chain(input.groups.keys())
            .any(|name| parse::reserved(name))
    }) {
        return Err(project_error(
            "S0133",
            "input action and group names cannot be reserved keywords",
        ));
    }
    if streams.iter().collect::<HashSet<_>>().len() != streams.len() {
        return Err(project_error("S0133", "duplicate hosted stream grant"));
    }
    if sources.is_empty() || sources.len() > MAX_PROJECT_MODULES {
        return Err(project_error(
            "S0003",
            "expected between 1 and 256 project modules",
        ));
    }
    let mut offset = 0_u32;
    let mut names = HashSet::new();
    let mut root_index = None;
    let mut inputs = Vec::with_capacity(sources.len());
    for (index, unit) in sources.iter().enumerate() {
        if !valid_module_name(unit.module) || !names.insert(unit.module) {
            return Err(project_error("S0130", "invalid or duplicate module name"));
        }
        if unit.module == root {
            root_index = Some(index);
        }
        if unit.source.len() > MAX_SOURCE_BYTES
            || offset as usize + unit.source.len() > MAX_PROJECT_BYTES
        {
            return Err(Diagnostic::new(
                "S0003",
                Span {
                    start: offset,
                    end: offset,
                },
                "project or module exceeds its source byte limit",
            ));
        }
        let adjust = |span: &mut Span| {
            span.start += offset;
            span.end += offset;
        };
        let mut tokens = lex::scan(unit.source).map_err(|mut error| {
            adjust(&mut error.span);
            error
        })?;
        for token in &mut tokens {
            adjust(&mut token.span);
        }
        inputs.push((unit.module, tokens));
        offset += unit.source.len() as u32 + 1;
    }
    let root = root_index
        .ok_or_else(|| project_error("S0130", "the root module is not in the project"))?;
    check::check(
        parse::parse_project(
            &inputs,
            root,
            !streams.is_empty() || !capabilities.is_empty(),
            &bumpalo::Bump::new(),
        )?,
        streams,
        capabilities,
    )
}

fn valid_module_name(name: &str) -> bool {
    name.len() <= 64
        && !matches!(name, "core" | "host")
        && !parse::reserved(name)
        && name
            .bytes()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

pub fn check(source: &str) -> Result<Module> {
    if source.len() > MAX_SOURCE_BYTES {
        return Err(Diagnostic::new(
            "S0003",
            Span::default(),
            "source exceeds the 4 MiB frontend limit",
        ));
    }
    let tokens = lex::scan(source)?;
    if !matches!(tokens[0].kind, lex::Kind::Word("use"))
        && tokens.windows(3).any(|t| {
            (t[0].kind == lex::Kind::Word("struct") && t[1].kind == lex::Kind::Word("sealed"))
                || matches!(
                    t[0].kind,
                    lex::Kind::Word("fn" | "struct" | "noncopy" | "enum")
                ) && t[2].kind == lex::Kind::Symbol("<")
        })
    {
        let arena = bumpalo::Bump::new();
        let file = parse::parse_project(&[("", tokens)], 0, false, &arena)?;
        return check::check(file, &[], &Capabilities::default());
    }
    let syntax = parse::parse(&tokens)?;
    check::check(syntax, &[], &Capabilities::default())
}
