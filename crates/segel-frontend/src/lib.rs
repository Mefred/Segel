//! Parser and type checker for the single-module Segel scalar profile.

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
