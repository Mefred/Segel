//! Parser and type checker for Segel source units and projects.

mod borrowck;
mod check;
pub mod construction;
mod lex;
mod parse;

use segel_core::{Parameter, Program, Span, Type};
use serde::Serialize;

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
    pub name: String,
    pub name_span: Span,
    pub body_span: Span,
    pub parameters: Vec<Parameter>,
    pub result: Type,
    pub public: bool,
}

pub struct Module {
    program: Program,
    entry: Option<usize>,
    symbols: Vec<Symbol>,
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
    use std::collections::HashSet;

    let project_error = |code, message| Diagnostic::new(code, Span::default(), message);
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
    check::check(parse::parse_project(&inputs, root)?)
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
    let syntax = parse::parse(&tokens)?;
    check::check(syntax)
}
