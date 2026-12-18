//! Resolve bounded, typed scalar constants before parsing fixed array sizes.

use std::collections::HashMap;

use segel_core::{Span, Type, Value};

use super::{Expr, ExprKind, Parser, TypeNames};
use crate::{
    Diagnostic, Result, check,
    lex::{Kind, Token},
};

#[derive(Clone, Copy)]
pub(crate) struct Constant {
    pub(crate) ty: Type,
    pub(crate) bits: u64,
}

impl Constant {
    pub(crate) fn value(self) -> Value {
        if self.ty == Type::F32 {
            Value::F32(self.bits as u32)
        } else if self.ty == Type::F64 {
            Value::F64(self.bits)
        } else if self.ty == Type::Bool {
            Value::Bool(self.bits != 0)
        } else {
            Value::Int(self.ty, self.bits)
        }
    }

    pub(crate) fn array_count(self) -> Option<u32> {
        let width = self.ty.width()?;
        if self.ty.signed() && self.bits >> (width - 1) != 0 {
            return None;
        }
        self.bits.try_into().ok()
    }
}

pub(super) struct Declaration<'s> {
    pub(super) public: bool,
    pub(super) span: Span,
    start: usize,
    end: usize,
    ty: Type,
    expression: Expr<'s>,
}

pub(super) type Declarations<'s> = HashMap<&'s str, Declaration<'s>>;
pub(super) type Id<'s> = (usize, &'s str);

pub(super) fn discover<'s>(
    tokens: &[Token<'s>],
    at: usize,
    declarations: &mut Declarations<'s>,
) -> Result<()> {
    let Some(
        [
            Token {
                kind: Kind::Word("const"),
                ..
            },
            Token {
                kind: Kind::Word(_),
                ..
            },
            Token {
                kind: Kind::Symbol(":"),
                ..
            },
        ],
    ) = tokens.get(at..at + 3)
    else {
        return Ok(());
    };
    let public = at > 0 && tokens[at - 1].kind == Kind::Word("pub");
    if declarations.len() == 4096 {
        return Err(error(
            tokens[at].span,
            "a project supports at most 4096 module constants",
        ));
    }
    let mut parser = Parser {
        generic: Default::default(),
        tokens,
        cursor: at + 1,
        pending: None,
        nesting: 0,
        suppress_struct_literal: false,
        types: TypeNames::Parsed(&HashMap::new()),
        constants: None,
        constant_ends: None,
        definitions: Vec::new(),
        struct_definitions: Vec::new(),
        existing_enums: 0,
        io_error: None,
        applications: HashMap::new(),
        known_applications: None,
    };
    let (name, span) = parser.ident()?;
    parser.expect(":")?;
    let ty = parser.ty()?;
    if ty != Type::Bool && ty.numeric_width().is_none() {
        return Err(error(
            span,
            "a module constant requires a boolean or numeric type",
        ));
    }
    parser.expect("=")?;
    let expression = parser.expr(0)?;
    parser.expect(";")?;
    if declarations
        .insert(
            name,
            Declaration {
                public,
                span,
                start: at - usize::from(public),
                end: parser.cursor,
                ty,
                expression,
            },
        )
        .is_some()
    {
        return Err(error(span, format!("duplicate module constant `{name}`")));
    }
    Ok(())
}

pub(super) fn ends(declarations: &Declarations<'_>) -> HashMap<usize, usize> {
    declarations
        .values()
        .map(|decl| (decl.start, decl.end))
        .collect()
}

pub(super) fn resolve<'s>(
    declarations: &[&Declarations<'s>],
    scopes: &[&HashMap<&'s str, Id<'s>>],
) -> Result<Vec<HashMap<&'s str, Constant>>> {
    let mut ordered = Vec::new();
    for (module, declarations) in declarations.iter().enumerate() {
        ordered.extend(
            declarations
                .iter()
                .map(|(&name, decl)| (decl.span.start, (module, name))),
        );
    }
    if ordered.is_empty() {
        return Ok(Vec::new());
    }
    if ordered.len() > 4096 {
        return Err(error(
            Span::default(),
            "a project supports at most 4096 module constants",
        ));
    }
    ordered.sort_unstable();
    let mut resolver = Resolver {
        declarations,
        scopes,
        active: std::collections::HashSet::new(),
        checked: HashMap::new(),
    };
    for (_, id) in ordered {
        resolver.resolve(id, declarations[id.0][id.1].span)?;
    }
    Ok(scopes
        .iter()
        .map(|scope| {
            scope
                .iter()
                .map(|(&name, id)| (name, resolver.checked[id].0))
                .collect()
        })
        .collect())
}

struct Resolver<'a, 's> {
    declarations: &'a [&'a Declarations<'s>],
    scopes: &'a [&'a HashMap<&'s str, Id<'s>>],
    active: std::collections::HashSet<Id<'s>>,
    checked: HashMap<Id<'s>, (Constant, u16)>,
}

impl<'s> Resolver<'_, 's> {
    fn resolve(&mut self, id: Id<'s>, span: Span) -> Result<u16> {
        if let Some((_, depth)) = self.checked.get(&id) {
            return Ok(*depth);
        }
        if !self.active.insert(id) {
            return Err(error(
                span,
                format!("cyclic module constant dependency on `{}`", id.1),
            ));
        }
        if self.active.len() > 128 {
            return Err(error(
                span,
                "module constant dependencies exceed 128 levels",
            ));
        }
        let decl = &self.declarations[id.0][id.1];
        let mut names = Vec::new();
        dependencies(&decl.expression, &mut names)?;
        let mut depth = 1;
        for (name, span) in names {
            let dependency = self.scopes[id.0]
                .get(name)
                .ok_or_else(|| error(span, format!("unknown module constant `{name}`")))?;
            depth = depth.max(1 + self.resolve(*dependency, span)?);
        }
        if depth > 128 {
            return Err(error(
                span,
                "module constant dependencies exceed 128 levels",
            ));
        }
        let lookup = |name: &str| {
            self.scopes[id.0]
                .get(name)
                .and_then(|id| self.checked.get(id))
                .map(|(value, _)| *value)
        };
        let value = check::evaluate_constant(&decl.expression, decl.ty, &lookup)?;
        self.active.remove(&id);
        self.checked.insert(id, (value, depth));
        Ok(depth)
    }
}

fn dependencies<'s>(expr: &Expr<'s>, result: &mut Vec<(&'s str, Span)>) -> Result<()> {
    match &expr.kind {
        ExprKind::Float(..) | ExprKind::Int(..) | ExprKind::Bool(_) => {}
        ExprKind::Name(name) => result.push((name, expr.span)),
        ExprKind::Unary(_, child) | ExprKind::Cast(_, _, child) | ExprKind::Ascribe(_, child) => {
            dependencies(child, result)?;
        }
        ExprKind::Binary(_, left, right) => {
            dependencies(left, result)?;
            dependencies(right, result)?;
        }
        ExprKind::If(condition, yes, no) => {
            dependencies(condition, result)?;
            dependencies(yes, result)?;
            dependencies(no, result)?;
        }
        ExprKind::Call(_, true, args) => {
            for arg in args {
                dependencies(arg, result)?;
            }
        }
        _ => {
            return Err(error(
                expr.span,
                "a module constant requires a pure scalar expression",
            ));
        }
    }
    Ok(())
}

pub(super) fn array_expression(
    expr: &Expr<'_>,
    lookup: Option<&super::ConstantLookup<'_>>,
) -> Result<u32> {
    let mut names = Vec::new();
    dependencies(expr, &mut names)?;
    let lookup = |name: &str| lookup.and_then(|scope| scope(name));
    for (name, span) in names {
        if lookup(name).is_none() {
            return Err(error(
                span,
                format!("unknown array length constant `{name}`"),
            ));
        }
    }
    check::evaluate_constant(expr, Type::Usize, &lookup)?
        .array_count()
        .ok_or_else(|| error(expr.span, "array length exceeds the u32 range"))
}

fn error(span: Span, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new("S0140", span, message)
}
