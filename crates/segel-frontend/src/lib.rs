//! Parser and type checker for the single-module Segel scalar profile.

mod borrowck;
mod check;
mod lex;
mod parse;

use segel_core::{Program, Span};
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

pub struct Module {
    program: Program,
    entry: Option<usize>,
}

impl Module {
    pub fn program(&self) -> &Program {
        &self.program
    }
    pub fn entry(&self) -> Option<usize> {
        self.entry
    }
}

pub fn check(source: &str) -> Result<Module> {
    if source.len() > 4 * 1024 * 1024 {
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
