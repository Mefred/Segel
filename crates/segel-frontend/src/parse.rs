mod constants;
mod generic;
mod project;

use std::collections::HashMap;

pub(crate) use constants::Constant;
pub(crate) use project::{Namespace, parse_project};
#[derive(Clone, Copy)]
pub(crate) struct PrefixView {
    pub span: Span,
    pub data: usize,
    pub length: Option<usize>,
    pub mutable: bool,
}

pub(crate) type ConstantLookup<'a> = dyn Fn(&str) -> Option<Constant> + 'a;

use segel_core::{
    ApplicationOp, ArrayBase, ArrayType, Binary, ByteOrder, CastMode, EnumType, EnumVariant,
    Parameter, Span, Stream, StructField, StructType, Type, Unary, ViewType,
};

use crate::{
    Diagnostic, Result,
    lex::{Kind, Token},
};

#[derive(Debug)]
pub(crate) struct Expr<'s> {
    pub span: Span,
    pub kind: ExprKind<'s>,
    pub receiver_call: bool,
    depth: u16,
}

impl<'s> Expr<'s> {
    pub(crate) fn new(span: Span, kind: ExprKind<'s>) -> Result<Self> {
        let depth = 1 + match &kind {
            ExprKind::Binary(_, left, right) => left.depth.max(right.depth),
            ExprKind::Unary(_, input)
            | ExprKind::Ascribe(_, input)
            | ExprKind::Cast(_, _, input)
            | ExprKind::Field(input, _)
            | ExprKind::Index(_, input)
            | ExprKind::Try(input)
            | ExprKind::Repeat(input, _) => input.depth,
            ExprKind::Call(_, _, arguments)
            | ExprKind::Array(arguments)
            | ExprKind::Variant { arguments, .. } => {
                arguments.iter().map(|arg| arg.depth).max().unwrap_or(0)
            }
            ExprKind::Match(input, arms) => input
                .depth
                .max(arms.iter().map(|(_, expr)| expr.depth).max().unwrap_or(0)),
            ExprKind::If(condition, yes, no) => condition.depth.max(yes.depth).max(no.depth),
            ExprKind::Struct(_, fields) => fields
                .iter()
                .map(|(_, _, value)| value.depth)
                .max()
                .unwrap_or(0),
            ExprKind::WordAccess { index, value, .. } => index
                .depth
                .max(value.as_ref().map_or(0, |value| value.depth)),
            ExprKind::StreamIo {
                capability, buffer, ..
            } => capability.depth.max(buffer.depth),
            ExprKind::Application(_, argument) => argument.as_ref().map_or(0, |arg| arg.depth),
            ExprKind::Borrow {
                range: Some(range), ..
            } => range.0.depth.max(range.1.depth),
            _ => 0,
        };
        if depth > 128 {
            return Err(Diagnostic::new(
                "S0003",
                span,
                "expression depth exceeds 128 levels",
            ));
        }
        Ok(Self {
            span,
            kind,
            depth,
            receiver_call: false,
        })
    }
}

#[derive(Debug)]
pub(crate) enum ExprKind<'s> {
    Hole(Type),
    Ascribe(Type, Box<Expr<'s>>),
    Unit,
    Bool(bool),
    Int(u64, Option<Type>),
    Float(&'s str, Option<Type>),
    Name(&'s str),
    Match(Box<Expr<'s>>, Vec<(Pattern<'s>, Expr<'s>)>),
    If(Box<Expr<'s>>, Box<Expr<'s>>, Box<Expr<'s>>),
    Variant {
        qualifier: Option<&'s str>,
        name: &'s str,
        arguments: Vec<Expr<'s>>,
    },
    Array(Vec<Expr<'s>>),
    ByteString(Vec<u8>),
    Repeat(Box<Expr<'s>>, u32),
    Try(Box<Expr<'s>>),
    Index(&'s str, Box<Expr<'s>>),
    WordAccess {
        array: &'s str,
        index: Box<Expr<'s>>,
        word: Option<Type>,
        order: ByteOrder,
        value: Option<Box<Expr<'s>>>,
    },
    StreamIo {
        stream: Stream,
        capability: Box<Expr<'s>>,
        buffer: Box<Expr<'s>>,
        result: Type,
    },
    Application(ApplicationOp, Option<Box<Expr<'s>>>),
    Field(Box<Expr<'s>>, &'s str),
    Struct(&'s str, Vec<(&'s str, Span, Expr<'s>)>),
    Deref(&'s str),
    Borrow {
        fields: Vec<(&'s str, Span)>,
        name: &'s str,
        mutable: bool,
        reborrow: bool,
        range: Option<Box<(Expr<'s>, Expr<'s>)>>,
    },
    Unary(Unary, Box<Expr<'s>>),
    Binary(Binary, Box<Expr<'s>>, Box<Expr<'s>>),
    Cast(Type, CastMode, Box<Expr<'s>>),
    Call(&'s str, bool, Vec<Expr<'s>>),
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum LocalType {
    Scalar(Type),
    Array(ArrayType),
    InferredArray(Type),
    View(ViewType),
    Stream(Stream),
    MutableItem {
        base: ArrayBase,
        index: usize,
        element: Type,
    },
}

#[derive(Debug)]
pub(crate) struct Stmt<'s> {
    pub span: Span,
    pub kind: StmtKind<'s>,
}

#[derive(Debug)]
pub(crate) enum StmtKind<'s> {
    BoxScope {
        element: segel_core::BoxElement,
        initial: Expr<'s>,
        owner: (&'s str, Span),
        body: Vec<Stmt<'s>>,
        on_failure: Option<Vec<Stmt<'s>>>,
    },
    OpenBox {
        owner: Expr<'s>,
        view: (&'s str, Span),
        body: Vec<Stmt<'s>>,
    },
    Let {
        name: &'s str,
        mutable: bool,
        ty: Option<LocalType>,
        value: Expr<'s>,
    },
    Assign {
        place: Expr<'s>,
        op: Option<Binary>,
        value: Expr<'s>,
    },
    Return(Expr<'s>),
    Tail(Expr<'s>),
    Assert(Expr<'s>),
    Evaluate(Expr<'s>),
    If(Expr<'s>, Vec<Stmt<'s>>, Vec<Stmt<'s>>),
    While(Option<Expr<'s>>, Vec<Stmt<'s>>),
    For(&'s str, Expr<'s>, Expr<'s>, Vec<Stmt<'s>>),
    ForEach {
        name: &'s str,
        source: &'s str,
        mutable: bool,
        body: Vec<Stmt<'s>>,
    },
    Match(Expr<'s>, Vec<(Pattern<'s>, Vec<Stmt<'s>>)>),
    Scope(Vec<Stmt<'s>>),
    BorrowScope {
        parent: Expr<'s>,
        view: (&'s str, Span),
        body: Vec<Stmt<'s>>,
    },
    SplitView {
        parent: Expr<'s>,
        at: Expr<'s>,
        left: (&'s str, Span),
        right: (&'s str, Span),
        body: Vec<Stmt<'s>>,
    },
    Alloc {
        size: Expr<'s>,
        initializer: Option<Expr<'s>>,
        element: Type,
        view: (&'s str, Span),
        body: Vec<Stmt<'s>>,
        on_failure: Option<Vec<Stmt<'s>>>,
    },
    Free {
        target: Expr<'s>,
    },
    Break,
    Continue,
}

impl StmtKind<'_> {
    fn has_tail(&self) -> bool {
        let block_has_tail =
            |body: &[Stmt<'_>]| body.last().is_some_and(|stmt| stmt.kind.has_tail());
        match self {
            Self::Tail(_) => true,
            Self::BorrowScope { body, .. }
            | Self::SplitView { body, .. }
            | Self::OpenBox { body, .. } => block_has_tail(body),
            Self::Alloc {
                body, on_failure, ..
            }
            | Self::BoxScope {
                body, on_failure, ..
            } => block_has_tail(body) || on_failure.as_deref().is_some_and(block_has_tail),
            _ => false,
        }
    }
}

#[derive(Debug)]
pub(crate) struct Pattern<'s> {
    pub span: Span,
    pub qualifier: Option<&'s str>,
    pub variant: Option<&'s str>,
    pub binding: Option<&'s str>,
    pub literal: Option<Expr<'s>>,
    pub payload: bool,
}

enum Arms<'s> {
    Values(Vec<(Pattern<'s>, Expr<'s>)>),
    Blocks(Vec<(Pattern<'s>, Vec<Stmt<'s>>)>),
}

fn single_tail(body: Vec<Stmt<'_>>) -> Option<Expr<'_>> {
    let [statement]: [Stmt<'_>; 1] = body.try_into().ok()?;
    match statement.kind {
        StmtKind::Tail(value) => Some(value),
        _ => None,
    }
}

pub(crate) struct Function<'s> {
    pub updates_receiver: bool,
    pub uses_type_template: bool,
    pub module: usize,
    pub name: &'s str,
    pub span: Span,
    pub declaration_start: u32,
    pub body_span: Span,
    pub public: bool,
    pub parameters: Vec<(&'s str, Span, Parameter)>,
    pub result: Type,
    pub io: bool,
    pub pre: Option<(Span, Expr<'s>)>,
    pub post: Option<(Span, Expr<'s>)>,
    pub body: Vec<Stmt<'s>>,
}

pub(crate) struct Concrete {
    pub functions: usize,
    pub structs: usize,
    pub enums: usize,
}

pub(crate) struct File<'s> {
    pub concrete: Option<Concrete>,
    pub type_names: Vec<(Type, &'s str, Vec<Type>)>,
    pub requirements: Vec<(Type, Span)>,
    pub functions: Vec<Function<'s>>,
    pub enums: Vec<EnumType>,
    pub structs: Vec<StructType>,
    pub namespaces: Vec<Namespace<'s>>,
    pub root: usize,
    pub constants: Vec<HashMap<&'s str, Constant>>,
}

pub(crate) fn parse<'s>(tokens: &[Token<'s>]) -> Result<File<'s>> {
    if let Some(token) = tokens.first()
        && token.kind == Kind::Word("use")
    {
        return Err(Diagnostic::new(
            "S0130",
            token.span,
            "use declarations require a .sgproject manifest",
        ));
    }
    let mut types = HashMap::new();
    let mut declarations = constants::Declarations::new();
    let mut named_enums = 0;
    let mut named_structs = 0;
    let mut depth = 0usize;
    let mut i = 0;
    while i + 1 < tokens.len() {
        match tokens[i].kind {
            Kind::Symbol("{") => depth += 1,
            Kind::Symbol("}") => depth = depth.saturating_sub(1),
            Kind::Word("const") if depth == 0 => constants::discover(tokens, i, &mut declarations)?,
            Kind::Word(declaration @ ("enum" | "struct")) if depth == 0 => {
                // Skip an optional `noncopy` modifier after `struct`.
                let name_idx = if matches!(tokens[i + 1].kind, Kind::Word("noncopy")) {
                    i + 2
                } else {
                    i + 1
                };
                let name = tokens.get(name_idx).and_then(|t| match &t.kind {
                    Kind::Word(name) => Some(*name),
                    _ => None,
                });
                if let Some(name) = name {
                    if matches!(name, "Option" | "Result" | "Box") {
                        return Err(Diagnostic::new(
                            "S0101",
                            tokens[name_idx].span,
                            "this name belongs to a prelude enum",
                        ));
                    }
                    let ty = if declaration == "enum" {
                        let id = named_enums;
                        named_enums += 1;
                        Type::Enum(id)
                    } else {
                        let id = named_structs;
                        named_structs += 1;
                        Type::Struct(id)
                    };
                    if types.insert(name, ty).is_some() {
                        return Err(Diagnostic::new(
                            "S0101",
                            tokens[name_idx].span,
                            format!("duplicate type `{name}`"),
                        ));
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
    let imports = declarations.keys().map(|&name| (name, (0, name))).collect();
    let resolved = constants::resolve(&[&declarations], &[&imports])?;
    let lookup = |name: &str| resolved.first().and_then(|scope| scope.get(name)).copied();
    let constant_ends = constants::ends(&declarations);
    let mut parser = Parser {
        generic: generic::Scope::default(),
        tokens,
        cursor: 0,
        pending: None,
        nesting: 0,
        suppress_struct_literal: false,
        types: TypeNames::Parsed(&types),
        constants: (!resolved.is_empty()).then_some(&lookup),
        constant_ends: (!constant_ends.is_empty()).then_some(&constant_ends),
        definitions: Vec::new(),
        struct_definitions: Vec::new(),
        existing_enums: named_enums as usize,
        io_error: None,
        applications: HashMap::new(),
        known_applications: None,
    };
    let functions = parser.declarations()?;
    let enums = expand_enums(parser.definitions, parser.applications, vec![])?;
    Ok(File {
        concrete: None,
        type_names: Vec::new(),
        requirements: Vec::new(),
        functions,
        enums,
        structs: parser.struct_definitions,
        namespaces: Vec::new(),
        root: 0,
        constants: resolved,
    })
}

type Applications = HashMap<(&'static str, Type, Option<Type>), u32>;

fn expand_enums(
    mut enums: Vec<EnumType>,
    applications: Applications,
    user: Vec<(u32, EnumType)>,
) -> Result<Vec<EnumType>> {
    let count = enums.len() + applications.len() + user.len();
    enums.resize_with(count, || EnumType {
        needs_drop: false,
        name: String::new(),
        variants: Vec::new(),
        copyable: true,
    });
    for (id, layout) in user {
        enums[id as usize] = layout;
    }
    for ((name, first, second), index) in applications {
        let pairs = if name == "Option" {
            [("Some", Some(first)), ("None", None)]
        } else {
            [("Ok", Some(first)), ("Err", second)]
        };
        enums[index as usize] = EnumType {
            needs_drop: false,
            name: name.to_owned(),
            copyable: true,
            variants: pairs
                .into_iter()
                .map(|(name, payload)| EnumVariant {
                    name: name.to_owned(),
                    payload,
                })
                .collect(),
        };
    }
    Ok(enums)
}

enum TypeNames<'t, 's> {
    Parsed(&'t HashMap<&'s str, Type>),
    Checked(Option<&'t HashMap<String, Type>>),
}

impl TypeNames<'_, '_> {
    fn get(&self, name: &str) -> Option<Type> {
        match self {
            Self::Parsed(types) => types.get(name).copied(),
            Self::Checked(types) => types.as_ref()?.get(name).copied(),
        }
    }
}

pub(crate) struct BodyTypes {
    applications: Applications,
    io_error: Option<u32>,
    enum_count: usize,
}

impl BodyTypes {
    pub(crate) fn new(enums: &[EnumType], hosted: bool) -> Self {
        let mut applications = HashMap::new();
        let mut io_error = None;
        for (id, layout) in enums.iter().enumerate() {
            let id = id as u32;
            match layout.name.as_str() {
                "Option" => {
                    applications.insert(("Option", layout.variants[0].payload.unwrap(), None), id);
                }
                "Result" => {
                    let first = layout.variants[0].payload.unwrap();
                    applications.insert(("Result", first, layout.variants[1].payload), id);
                }
                "host::IoError" if hosted => io_error = Some(id),
                _ => {}
            }
        }
        Self {
            applications,
            io_error,
            enum_count: enums.len(),
        }
    }

    pub(crate) fn reparse<'s>(
        &self,
        tokens: &[Token<'s>],
        types: Option<&HashMap<String, Type>>,
        constants: Option<&ConstantLookup<'_>>,
    ) -> Result<Option<Function<'s>>> {
        let mut parser = Parser {
            generic: generic::Scope::default(),
            tokens,
            cursor: 0,
            pending: None,
            nesting: 0,
            suppress_struct_literal: false,
            types: TypeNames::Checked(types),
            constants,
            constant_ends: None,
            definitions: Vec::new(),
            struct_definitions: Vec::new(),
            existing_enums: self.enum_count,
            io_error: self.io_error,
            applications: HashMap::new(),
            known_applications: Some(&self.applications),
        };
        let Some(function) = parser.function()? else {
            return Ok(None);
        };
        // An unseen prelude type would change the module's layout table.
        Ok(
            (parser.current().kind == Kind::Eof && parser.applications.is_empty())
                .then_some(function),
        )
    }
}

struct Parser<'t, 's> {
    generic: generic::Scope<'t, 's>,
    tokens: &'t [Token<'s>],
    cursor: usize,
    pending: Option<Token<'s>>,
    nesting: u16,
    suppress_struct_literal: bool,
    types: TypeNames<'t, 's>,
    constants: Option<&'t ConstantLookup<'t>>,
    constant_ends: Option<&'t HashMap<usize, usize>>,
    definitions: Vec<EnumType>,
    struct_definitions: Vec<StructType>,
    existing_enums: usize,
    io_error: Option<u32>,
    applications: Applications,
    known_applications: Option<&'t Applications>,
}

pub(crate) fn scalar_fragment<'s>(tokens: &[Token<'s>]) -> Result<Expr<'s>> {
    let mut parser = Parser {
        generic: generic::Scope::default(),
        tokens,
        cursor: 0,
        pending: None,
        nesting: 0,
        suppress_struct_literal: false,
        types: TypeNames::Checked(None),
        constants: None,
        constant_ends: None,
        definitions: Vec::new(),
        struct_definitions: Vec::new(),
        existing_enums: 0,
        io_error: None,
        applications: HashMap::new(),
        known_applications: None,
    };
    let expression = parser.expr(0)?;
    if parser.current().kind != Kind::Eof {
        return Err(parser.error("expected end of expression fragment"));
    }
    Ok(expression)
}

impl<'s> Parser<'_, 's> {
    fn declarations(&mut self) -> Result<Vec<Function<'s>>> {
        let mut functions = Vec::new();
        while self.current().kind != Kind::Eof {
            if let Some(&end) = self.constant_ends.and_then(|ends| ends.get(&self.cursor)) {
                self.cursor = end;
            } else if self.at("enum")
                || (self.at("pub") && self.tokens[self.cursor + 1].kind == Kind::Word("enum"))
            {
                self.enum_declaration()?;
            } else if self.at("struct")
                || (self.at("pub") && self.tokens[self.cursor + 1].kind == Kind::Word("struct"))
            {
                self.struct_declaration()?;
            } else {
                functions.extend(self.function()?);
            }
        }
        Ok(functions)
    }

    fn current(&self) -> Token<'s> {
        self.pending.unwrap_or(self.tokens[self.cursor])
    }
    fn at(&self, text: &str) -> bool {
        matches!(self.current().kind, Kind::Word(s) | Kind::Symbol(s) if s == text)
    }
    fn advance(&mut self) -> Token<'s> {
        let t = self.current();
        if self.pending.take().is_none() && t.kind != Kind::Eof {
            self.cursor += 1;
        }
        t
    }
    fn take(&mut self, text: &str) -> bool {
        if !self.at(text) {
            return false;
        }
        self.advance();
        true
    }
    fn expect(&mut self, text: &str) -> Result<Span> {
        if self.at(text) {
            return Ok(self.advance().span);
        }
        Err(self.error(format!("expected `{text}`")))
    }
    fn error(&self, message: impl Into<String>) -> Diagnostic {
        Diagnostic::new("S0002", self.current().span, message)
    }
    fn unsupported(&self, message: impl Into<String>) -> Diagnostic {
        Diagnostic::new("S0004", self.current().span, message)
    }
    fn ident(&mut self) -> Result<(&'s str, Span)> {
        let t = self.current();
        match t.kind {
            Kind::Word(name) if !reserved(name) => {
                self.advance();
                Ok((name, t.span))
            }
            _ => Err(self.error("expected an identifier")),
        }
    }

    fn ty(&mut self) -> Result<Type> {
        if self.take("(") {
            self.expect(")")?;
            return Ok(Type::Unit);
        }
        let Kind::Word(name) = self.current().kind else {
            return Err(self.unsupported("only scalar types are implemented in this profile"));
        };
        let span = self.advance().span;
        if let Some(ty) = crate::lex::numeric_type(name) {
            return Ok(ty);
        }
        if name == "bool" {
            return Ok(Type::Bool);
        }
        if name == "host" && self.take("::") {
            self.expect("IoError")?;
            return self.host_error(span).map(Type::Enum);
        }
        if name == "Box" {
            return self.box_element().map(Type::Boxed);
        }
        if let Some(&(_, ty)) = self.generic.bindings.iter().find(|(n, _)| *n == name) {
            return Ok(ty);
        }
        if self
            .generic
            .type_templates
            .is_some_and(|types| types.contains_key(name))
        {
            let args = self.type_arguments(span)?;
            return Ok(self.specialize_type(name, span, args)?.ty.unwrap());
        }
        if let Some(ty) = self.types.get(name) {
            return Ok(ty);
        }
        if matches!(name, "Option" | "Result") {
            self.expect("<")?;
            let first = self.nested(Self::ty)?;
            let second = if name == "Result" {
                self.expect(",")?;
                Some(self.nested(Self::ty)?)
            } else {
                None
            };
            self.close_type_arguments()?;
            let prelude = if second.is_some() { "Result" } else { "Option" };
            return Ok(self.application(prelude, first, second));
        }
        Err(Diagnostic::new(
            "S0004",
            span,
            format!("unknown type `{name}`"),
        ))
    }

    fn box_element(&mut self) -> Result<segel_core::BoxElement> {
        self.expect("<")?;
        let span = self.current().span;
        let slice = self.take("[");
        let ty = self.nested(Self::ty)?;
        if slice {
            self.expect("]")?;
        }
        self.close_type_arguments()?;
        segel_core::BoxElement::from_type(ty, slice)
            .ok_or_else(|| Diagnostic::new("S0114", span, "Box needs a copyable storage type"))
    }

    fn close_type_arguments(&mut self) -> Result<()> {
        let remaining = match self.current().kind {
            Kind::Symbol(">>") => ">",
            Kind::Symbol(">>=") => ">=",
            Kind::Symbol(">=") => "=",
            _ => return self.expect(">").map(|_| ()),
        };
        let span = self.advance().span;
        self.pending = Some(Token {
            kind: Kind::Symbol(remaining),
            span: Span {
                start: span.start + 1,
                end: span.end,
            },
        });
        Ok(())
    }

    fn application(&mut self, name: &'static str, first: Type, second: Option<Type>) -> Type {
        let key = (name, first, second);
        if let Some(&id) = self.known_applications.and_then(|known| known.get(&key)) {
            return Type::Enum(id);
        }
        let next = self.existing_enums + self.applications.len();
        Type::Enum(*self.applications.entry(key).or_insert_with(|| {
            if let Some(registry) = self.generic.registry.as_mut() {
                registry.enums += 1;
                (registry.enums - 1) as u32
            } else {
                next as u32
            }
        }))
    }

    fn host_error(&self, span: Span) -> Result<u32> {
        self.io_error.ok_or_else(|| {
            Diagnostic::new(
                "S0133",
                span,
                "hosted streams require an explicit project manifest grant",
            )
        })
    }

    fn enum_declaration(&mut self) -> Result<()> {
        let start = self.cursor;
        self.take("pub");
        self.expect("enum")?;
        let (name, span) = self.ident()?;
        if self.take("<")
            && self
                .generic_header(name, span, start, generic::Item::Enum)?
                .is_none()
        {
            return Ok(());
        }
        self.expect("{")?;
        let mut variants = Vec::<EnumVariant>::new();
        loop {
            let (variant, span) = self.ident()?;
            if variants.iter().any(|v| v.name == variant) {
                return Err(Diagnostic::new(
                    "S0101",
                    span,
                    format!("duplicate variant `{variant}`"),
                ));
            }
            let payload = if self.take("(") {
                let ty = if self.at(")") { None } else { Some(self.ty()?) };
                self.expect(")")?;
                ty
            } else {
                None
            };
            variants.push(EnumVariant {
                name: variant.to_owned(),
                payload,
            });
            if !self.take(",") || self.at("}") {
                break;
            }
        }
        self.expect("}")?;
        self.definitions.push(EnumType {
            needs_drop: false,
            name: name.to_owned(),
            variants,
            copyable: true,
        });
        Ok(())
    }

    fn struct_declaration(&mut self) -> Result<()> {
        let start = self.cursor;
        self.take("pub");
        self.expect("struct")?;
        let sealed = self.at("sealed")
            && matches!(self.tokens[self.cursor + 1].kind, Kind::Word(_))
            && self.take("sealed");
        let copyable = !sealed && !self.take("noncopy");
        let (name, span) = self.ident()?;
        if self.take("<")
            && self
                .generic_header(name, span, start, generic::Item::Struct)?
                .is_none()
        {
            return Ok(());
        }
        let prefix = if sealed && self.take("view") {
            self.expect("(")?;
            let mutable = self.take("mut");
            let nominal = !mutable
                && self.at("utf8")
                && matches!(self.tokens[self.cursor + 1].kind, Kind::Word(_))
                && self.take("utf8");
            let (data, _) = self.ident()?;
            let length = if !nominal {
                self.expect("[")?;
                self.expect("..")?;
                let (length, _) = self.ident()?;
                self.expect("]")?;
                Some(length)
            } else {
                None
            };
            self.expect(")")?;
            Some((data, length, mutable))
        } else {
            None
        };
        self.expect("{")?;
        let mut fields = Vec::new();
        while !self.at("}") {
            let (name, _) = self.ident()?;
            self.expect(":")?;
            fields.push(StructField {
                name: name.to_owned(),
                ty: self.ty()?,
                offset: 0,
            });
            if !self.take(",") {
                break;
            }
        }
        self.expect("}")?;
        if sealed {
            let ty = self
                .generic
                .instance
                .and_then(|r| r.instance.ty)
                .or_else(|| self.types.get(name));
            let Some(Type::Struct(id)) = ty else {
                return Err(self.error("unknown sealed struct"));
            };
            let prefix = prefix
                .map(|(data, length, mutable)| {
                    let Some(length) = length else {
                        let data = fields
                            .iter()
                            .position(|f| f.name == data && matches!(f.ty, Type::Struct(_)))
                            .filter(|_| !mutable)
                            .ok_or_else(|| {
                                Diagnostic::new(
                                    "S0137",
                                    span,
                                    "a forwarded view requires a shared record field",
                                )
                            })?;
                        return Ok(PrefixView {
                            span,
                            data,
                            length: None,
                            mutable: false,
                        });
                    };
                    let data = fields
                        .iter()
                        .position(|f| {
                            f.name == data && matches!(f.ty, Type::Boxed(e) if e.is_slice())
                        })
                        .ok_or_else(|| {
                            Diagnostic::new("S0137", span, "view storage must be a Box<[T]> field")
                        })?;
                    let length = fields
                        .iter()
                        .position(|f| f.name == length && f.ty == Type::Usize)
                        .ok_or_else(|| {
                            Diagnostic::new("S0137", span, "view length must be a usize field")
                        })?;
                    Ok(PrefixView {
                        span,
                        data,
                        length: Some(length),
                        mutable,
                    })
                })
                .transpose()?;
            self.generic
                .registry
                .as_mut()
                .ok_or_else(|| Diagnostic::new("S0137", span, "missing sealed declaration scope"))?
                .sealed
                .insert(id, (self.generic.module, prefix));
        }
        self.struct_definitions.push(StructType {
            name: name.to_owned(),
            fields,
            size: 0,
            align: 0,
            copyable,
            needs_drop: false,
        });
        Ok(())
    }

    fn local_type(&mut self) -> Result<LocalType> {
        if self.take("&") {
            let mutable = self.take("mut");
            self.slice_type(mutable).map(LocalType::View)
        } else if self.take("[") {
            let element = self.ty()?;
            self.expect(";")?;
            let ty = if self.take("_") {
                LocalType::InferredArray(element)
            } else {
                LocalType::Array(ArrayType {
                    element,
                    length: self.array_count()?,
                })
            };
            self.expect("]")?;
            Ok(ty)
        } else {
            self.ty().map(LocalType::Scalar)
        }
    }

    fn array_count(&mut self) -> Result<u32> {
        let token = self.current();
        if self
            .tokens
            .get(self.cursor + 1)
            .is_some_and(|token| token.kind == Kind::Symbol("]"))
        {
            match token.kind {
                Kind::Number(count) => {
                    self.advance();
                    return integer_value(count)
                        .and_then(|value| u32::try_from(value).ok())
                        .ok_or_else(|| {
                            Diagnostic::new(
                                "S0003",
                                token.span,
                                "array length exceeds the profile limit",
                            )
                        });
                }
                Kind::Word(name) if !reserved(name) => {
                    self.advance();
                    return self.constants.and_then(|lookup| lookup(name))
                        .ok_or_else(|| Diagnostic::new("S0140", token.span, format!("unknown array length constant `{name}`")))?
                        .array_count()
                        .ok_or_else(|| Diagnostic::new("S0140", token.span, "array length requires a nonnegative integer constant in the u32 range"));
                }
                _ => {}
            }
        }
        let expression = self.expr(0)?;
        constants::array_expression(&expression, self.constants)
    }

    fn parameter_type(&mut self) -> Result<Parameter> {
        if !self.take("&") {
            return self.ty().map(Parameter::Scalar);
        }
        let mutable = self.take("mut");
        if self.at("host") {
            let span = self.advance().span;
            self.host_error(span)?;
            self.expect("::")?;
            let (name, name_span) = self.ident()?;
            return match (mutable, name) {
                (true, "Reader") => Ok(Parameter::Stream(Stream::Stdin)),
                (true, "Writer") => Ok(Parameter::Stream(Stream::Stdout)),
                _ => Err(Diagnostic::new(
                    "S0133",
                    name_span,
                    "expected `&mut host::Reader` or `&mut host::Writer`",
                )),
            };
        }
        self.slice_type(mutable).map(Parameter::View)
    }

    fn slice_type(&mut self, mutable: bool) -> Result<ViewType> {
        if !self.take("[") {
            if !mutable && let Type::Struct(id) = self.ty()? {
                return Ok(ViewType {
                    element: Type::U8,
                    mutable: false,
                    nominal: Some(id),
                });
            }
            return Err(self.unsupported("expected a slice or shared nominal view"));
        }
        let element = self.ty()?;
        self.expect("]")?;
        Ok(ViewType {
            element,
            mutable,
            nominal: None,
        })
    }

    fn function(&mut self) -> Result<Option<Function<'s>>> {
        self.generic.uses_type_template = false;
        let start = self.cursor;
        let declaration_start = self.current().span.start;
        let public = self.take("pub");
        if self.at("const") {
            return Err(self.unsupported(
                "expected a typed module constant, for example `const WIDTH: usize = 2;`",
            ));
        }
        if !self.at("fn") {
            return Err(
                self.unsupported("this profile supports function declarations in a single module")
            );
        }
        self.advance();
        let (original, span) = self.ident()?;
        let name = if self.take("<") {
            let Some(name) = self.generic_header(original, span, start, generic::Item::Function)?
            else {
                return Ok(None);
            };
            name
        } else {
            original
        };
        self.expect("(")?;
        let updates_receiver = self.take("mut");
        if updates_receiver && !self.at("self") {
            return Err(self.error("expected `self` after `mut` in the receiver declaration"));
        }
        let mut parameters = Vec::new();
        while !self.at(")") {
            let (parameter, span) = self.ident()?;
            self.expect(":")?;
            parameters.push((parameter, span, self.parameter_type()?));
            if !self.take(",") {
                break;
            }
        }
        self.expect(")")?;
        self.expect("->")?;
        let result = self.ty()?;
        if updates_receiver
            && !matches!(parameters.first(),Some((_,_,Parameter::Scalar(ty))) if *ty == result && result != Type::Unit)
        {
            return Err(Diagnostic::new(
                "S0136",
                span,
                "a mut self method must return exactly its receiver's value type",
            ));
        }
        let io = self.take("effects");
        if io {
            self.host_error(self.tokens[self.cursor - 1].span)?;
            self.expect("(")?;
            self.expect("io")?;
            self.expect(")")?;
        }
        let pre = self.contract("requires")?;
        let post = self.contract("ensures")?;
        let body_start = self.current().span.start;
        let body = if self.take("=") {
            let value = self.expr(0)?;
            self.expect(";")?;
            vec![Stmt {
                span: value.span,
                kind: StmtKind::Return(value),
            }]
        } else {
            self.body_block(true)?
        };
        Ok(Some(Function {
            updates_receiver,
            uses_type_template: self.generic.uses_type_template,
            module: self.generic.module,
            name,
            span,
            declaration_start,
            body_span: Span {
                start: body_start,
                end: self.tokens[self.cursor - 1].span.end,
            },
            public,
            parameters,
            result,
            io,
            pre,
            post,
            body,
        }))
    }

    fn contract(&mut self, keyword: &str) -> Result<Option<(Span, Expr<'s>)>> {
        if !self.at(keyword) {
            return Ok(None);
        }
        let span = self.advance().span;
        Ok(Some((span, self.condition()?)))
    }

    fn nested<T>(&mut self, run: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        if self.nesting >= 128 {
            return Err(Diagnostic::new(
                "S0003",
                self.current().span,
                "syntax nesting exceeds 128 levels",
            ));
        }
        self.nesting += 1;
        let result = run(self);
        self.nesting -= 1;
        result
    }
    fn block(&mut self) -> Result<Vec<Stmt<'s>>> {
        self.body_block(false)
    }

    fn body_block(&mut self, return_tail: bool) -> Result<Vec<Stmt<'s>>> {
        self.nested(|this| {
            this.expect("{")?;
            let mut statements = Vec::new();
            while !this.take("}") {
                this.statement(&mut statements, return_tail)?;
            }
            Ok(statements)
        })
    }
    fn condition(&mut self) -> Result<Expr<'s>> {
        self.expect("(")?;
        let expr = self.expr(0)?;
        self.expect(")")?;
        Ok(expr)
    }
    fn control_transfer(&mut self) -> Result<Option<Stmt<'s>>> {
        let token = self.current();
        let kind = match token.kind {
            Kind::Word("return") => {
                self.advance();
                let value = if matches!(self.current().kind, Kind::Symbol(";" | "}") | Kind::Eof) {
                    Expr::new(token.span, ExprKind::Unit)?
                } else {
                    self.expr(0)?
                };
                StmtKind::Return(value)
            }
            Kind::Word("break") => {
                self.advance();
                StmtKind::Break
            }
            Kind::Word("continue") => {
                self.advance();
                StmtKind::Continue
            }
            _ => return Ok(None),
        };
        self.expect(";")?;
        Ok(Some(Stmt {
            span: token.span,
            kind,
        }))
    }

    fn control_condition(&mut self) -> Result<Expr<'s>> {
        // A brace after a bare condition starts the body. A parenthesized
        // subexpression can still contain a struct literal.
        let previous = std::mem::replace(&mut self.suppress_struct_literal, true);
        let condition = self.expr(0);
        self.suppress_struct_literal = previous;
        condition
    }

    fn if_statement(&mut self, allow_guard: bool, return_tail: bool) -> Result<StmtKind<'s>> {
        let start = self.tokens[self.cursor - 1].span;
        let condition = self.control_condition()?;
        if self.at("{") {
            let yes = self.body_block(return_tail)?;
            let no = if self.take("else") {
                let span = self.current().span;
                if self.take("if") {
                    let kind = self.nested(|this| this.if_statement(false, return_tail))?;
                    vec![Stmt { span, kind }]
                } else {
                    self.body_block(return_tail)?
                }
            } else {
                Vec::new()
            };
            let has_tail = |body: &[Stmt<'s>]| body.last().is_some_and(|stmt| stmt.kind.has_tail());
            if has_tail(&yes) || has_tail(&no) {
                let error = || {
                    self.error("a final `if` value requires a single expression in each arm and a final `else`")
                };
                if !self.at("}") {
                    return Err(error());
                }
                let yes = single_tail(yes).ok_or_else(error)?;
                let no = single_tail(no).ok_or_else(error)?;
                return Ok(StmtKind::Tail(Expr::new(
                    start,
                    ExprKind::If(Box::new(condition), Box::new(yes), Box::new(no)),
                )?));
            }
            return Ok(StmtKind::If(condition, yes, no));
        }
        if !allow_guard {
            return Err(self.error("expected a braced conditional body"));
        }
        let transfer = self.control_transfer()?.ok_or_else(|| {
            self.error("expected `{`, `return`, `break`, or `continue` after the condition")
        })?;
        if self.at("else") {
            return Err(self.error("an `if` with `else` requires a braced body"));
        }
        Ok(StmtKind::If(condition, vec![transfer], Vec::new()))
    }

    fn if_value(&mut self) -> Result<ExprKind<'s>> {
        let condition = self.control_condition()?;
        let yes = self.value_block()?;
        self.expect("else")?;
        let no = if self.at("if") {
            self.nested(Self::unary)?
        } else {
            self.value_block()?
        };
        Ok(ExprKind::If(
            Box::new(condition),
            Box::new(yes),
            Box::new(no),
        ))
    }

    fn value_block(&mut self) -> Result<Expr<'s>> {
        self.expect("{")?;
        let result = self.expr(0)?;
        self.expect("}")?;
        Ok(result)
    }

    fn finish_expression(&mut self, value: Expr<'s>, return_tail: bool) -> Result<StmtKind<'s>> {
        if return_tail && self.at("}") {
            return Ok(StmtKind::Tail(value));
        }
        self.expect(";")?;
        Ok(StmtKind::Evaluate(value))
    }

    fn statement(&mut self, block: &mut Vec<Stmt<'s>>, return_tail: bool) -> Result<()> {
        if let Some(transfer) = self.control_transfer()? {
            block.push(transfer);
            return Ok(());
        }
        let start = self.current().span;
        let kind = if self.at("let") || self.at("var") {
            let mutable = if self.take("var") {
                true
            } else {
                self.advance();
                self.take("mut")
            };
            loop {
                let (name, span) = self.ident()?;
                let ty = if self.take(":") {
                    Some(self.local_type()?)
                } else {
                    None
                };
                self.expect("=")?;
                let value = self.expr(0)?;
                block.push(Stmt {
                    span,
                    kind: StmtKind::Let {
                        name,
                        mutable,
                        ty,
                        value,
                    },
                });
                if !self.take(",") {
                    break;
                }
                if self.at(";") {
                    break;
                }
            }
            self.expect(";")?;
            return Ok(());
        } else if self.take("assert") {
            let condition = self.condition()?;
            self.expect(";")?;
            StmtKind::Assert(condition)
        } else if self.take("if") {
            self.if_statement(true, return_tail)?
        } else if self.take("match") {
            let scrutinee = self.control_condition()?;
            match self.match_arms()? {
                Arms::Blocks(arms) => StmtKind::Match(scrutinee, arms),
                Arms::Values(arms) => self.finish_expression(
                    Expr::new(start, ExprKind::Match(Box::new(scrutinee), arms))?,
                    return_tail,
                )?,
            }
        } else if self.at("with")
            && self
                .tokens
                .get(self.cursor + 1)
                .is_some_and(|token| token.kind == Kind::Symbol("&"))
        {
            self.cursor += 1;
            let parent = self.unary()?;
            self.expect("as")?;
            StmtKind::BorrowScope {
                parent,
                view: self.ident()?,
                body: self.body_block(return_tail)?,
            }
        } else if self.take("with") {
            self.expect("core")?;
            self.expect("::")?;
            if self.take("box") {
                let element = self.box_element()?;
                self.expect("(")?;
                let initial = self.expr(0)?;
                self.expect(")")?;
                self.expect("as")?;
                let owner = self.ident()?;
                let body = self.body_block(return_tail)?;
                let on_failure = self
                    .take("else")
                    .then(|| self.body_block(return_tail))
                    .transpose()?;
                StmtKind::BoxScope {
                    element,
                    initial,
                    owner,
                    body,
                    on_failure,
                }
            } else if self.take("open_box") {
                self.expect("(")?;
                let owner = self.expr(0)?;
                self.expect(")")?;
                self.expect("as")?;
                StmtKind::OpenBox {
                    owner,
                    view: self.ident()?,
                    body: self.body_block(return_tail)?,
                }
            } else if self.take("split_at_mut") {
                self.expect("(")?;
                let parent = self.expr(0)?;
                self.expect(",")?;
                let at = self.expr(0)?;
                self.expect(")")?;
                self.expect("as")?;
                self.expect("(")?;
                let left = self.ident()?;
                self.expect(",")?;
                let right = self.ident()?;
                self.expect(")")?;
                StmtKind::SplitView {
                    parent,
                    at,
                    left,
                    right,
                    body: self.body_block(return_tail)?,
                }
            } else if self.take("alloc") {
                let element = if self.take("<") {
                    let element = self.ty()?;
                    self.close_type_arguments()?;
                    element
                } else {
                    Type::U8
                };
                self.expect("(")?;
                let size = self.expr(0)?;
                let initializer = self.take(",").then(|| self.expr(0)).transpose()?;
                self.expect(")")?;
                self.expect("as")?;
                let view = self.ident()?;
                let body = self.body_block(return_tail)?;
                let on_failure = self
                    .take("else")
                    .then(|| self.body_block(return_tail))
                    .transpose()?;
                StmtKind::Alloc {
                    size,
                    initializer,
                    element,
                    view,
                    body,
                    on_failure,
                }
            } else {
                return Err(self.error("expected alloc, box, open_box, or split_at_mut"));
            }
        } else if self.take("free") {
            let target = self.expr(0)?;
            self.expect(";")?;
            StmtKind::Free { target }
        } else if self.take("while") {
            let condition = self.control_condition()?;
            let condition = (!matches!(condition.kind, ExprKind::Bool(true))).then_some(condition);
            StmtKind::While(condition, self.block()?)
        } else if self.take("loop") {
            StmtKind::While(None, self.block()?)
        } else if self.take("for") {
            let delimited = self.take("(");
            let mutable = self.take("&");
            if mutable {
                self.expect("mut")?;
            }
            let name = if !mutable && self.take("_") {
                "_"
            } else {
                self.ident()?.0
            };
            self.expect("in")?;
            let header_expr = |this: &mut Self| {
                if delimited {
                    this.expr(0)
                } else {
                    this.control_condition()
                }
            };
            let first = header_expr(self)?;
            let high = if !mutable && self.take("..") {
                Some(header_expr(self)?)
            } else {
                None
            };
            if delimited {
                self.expect(")")?;
            }
            if let Some(hi) = high {
                StmtKind::For(name, first, hi, self.block()?)
            } else {
                let ExprKind::Name(source) = first.kind else {
                    return Err(Diagnostic::new(
                        "S0004",
                        first.span,
                        "view iteration requires a named slice",
                    ));
                };
                StmtKind::ForEach {
                    name,
                    source,
                    mutable,
                    body: self.block()?,
                }
            }
        } else if self.at("{") {
            StmtKind::Scope(self.block()?)
        } else {
            let expr = self.expr(0)?;
            let compound = assignment_operator(self.current().kind);
            if self.at("=") || compound.is_some() {
                let operator = self.advance().span;
                let value = self.expr(0)?;
                self.expect(";")?;
                block.push(Stmt {
                    span: operator,
                    kind: StmtKind::Assign {
                        place: expr,
                        op: compound,
                        value,
                    },
                });
                return Ok(());
            }
            self.finish_expression(expr, return_tail)?
        };
        if kind.has_tail() && !self.at("}") {
            return Err(self.error("a scope with a final value must be in tail position"));
        }
        block.push(Stmt { span: start, kind });
        Ok(())
    }

    fn expr(&mut self, min: u8) -> Result<Expr<'s>> {
        self.nested(|this| {
            let mut lhs = this.prefix()?;
            let mut last_non_associative = None;
            while let Some((prec, op, non_associative)) = binary_operator(this.current().kind) {
                if prec < min {
                    break;
                }
                if non_associative && last_non_associative == Some(prec) {
                    return Err(this.error("comparison operators at this level do not associate"));
                }
                let span = this.advance().span;
                let rhs = this.expr(prec + 1)?;
                lhs = Expr::new(span, ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)))?;
                last_non_associative = non_associative.then_some(prec);
            }
            Ok(lhs)
        })
    }
    fn prefix(&mut self) -> Result<Expr<'s>> {
        let mut input = self.unary()?;
        while self.take("as") {
            let span = self.tokens[self.cursor - 1].span;
            let ty = self.ty()?;
            input = Expr::new(span, ExprKind::Cast(ty, CastMode::Checked, Box::new(input)))?;
        }
        Ok(input)
    }
    fn unary(&mut self) -> Result<Expr<'s>> {
        let token = self.current();
        if self.take("&") {
            let mutable = self.take("mut");
            let reborrow = self.take("*");
            let (name, _) = self.ident()?;
            let mut fields = Vec::new();
            while self.take(".") {
                fields.push(self.ident()?);
            }
            let range = if self.take("[") {
                let start = if self.at("..") {
                    Expr::new(self.current().span, ExprKind::Int(0, Some(Type::Usize)))?
                } else {
                    self.expr(0)?
                };
                self.expect("..")?;
                let end = if self.at("]") {
                    let span = self.current().span;
                    let base = Expr::new(span, ExprKind::Name(name))?;
                    Expr::new(span, ExprKind::Field(Box::new(base), "len"))?
                } else {
                    self.expr(0)?
                };
                self.expect("]")?;
                Some(Box::new((start, end)))
            } else {
                None
            };
            return Expr::new(
                token.span,
                ExprKind::Borrow {
                    fields,
                    name,
                    mutable,
                    reborrow,
                    range,
                },
            );
        }
        if self.take("*") {
            let (name, _) = self.ident()?;
            return Expr::new(token.span, ExprKind::Deref(name));
        }
        let operator = match token.kind {
            Kind::Symbol("-") => Some(Unary::Neg),
            Kind::Symbol("!") => Some(Unary::Not),
            Kind::Symbol("~") => Some(Unary::BitNot),
            _ => None,
        };
        if let Some(op) = operator {
            self.advance();
            let input = self.nested(Self::unary)?;
            return Expr::new(token.span, ExprKind::Unary(op, Box::new(input)));
        }
        let kind = match token.kind {
            Kind::Byte(value) => {
                self.advance();
                ExprKind::Int(u64::from(value), Some(Type::U8))
            }
            Kind::ByteString(contents) => {
                self.advance();
                ExprKind::ByteString(crate::lex::decode_byte_string(contents, token.span)?)
            }
            Kind::Word("true" | "false") => {
                self.advance();
                ExprKind::Bool(token.kind == Kind::Word("true"))
            }
            Kind::Float(value, ty) => {
                self.advance();
                ExprKind::Float(value, ty)
            }
            Kind::Number(value) | Kind::TypedNumber(value, _) => {
                self.advance();
                let ty = match token.kind {
                    Kind::TypedNumber(_, ty) => Some(ty),
                    _ => None,
                };
                let value = integer_value(value).ok_or_else(|| {
                    Diagnostic::new("S0103", token.span, "integer literal exceeds 64 bits")
                })?;
                ExprKind::Int(value, ty)
            }
            Kind::Symbol("[") => {
                self.advance();
                if self.take("]") {
                    return Expr::new(token.span, ExprKind::Array(Vec::new()));
                }
                let first = self.expr(0)?;
                if self.take(";") {
                    let count = self.array_count()?;
                    self.expect("]")?;
                    ExprKind::Repeat(Box::new(first), count)
                } else {
                    let mut elements = vec![first];
                    while self.take(",") && !self.at("]") {
                        elements.push(self.expr(0)?);
                    }
                    self.expect("]")?;
                    ExprKind::Array(elements)
                }
            }
            Kind::Symbol("(") => {
                self.advance();
                if self.take(")") {
                    ExprKind::Unit
                } else {
                    let previous = std::mem::replace(&mut self.suppress_struct_literal, false);
                    let expr = self.expr(0);
                    self.suppress_struct_literal = previous;
                    let expr = expr?;
                    self.expect(")")?;
                    return self.postfix(expr);
                }
            }
            Kind::Symbol(".") => {
                self.advance();
                let (name, _) = self.ident()?;
                ExprKind::Variant {
                    qualifier: None,
                    name,
                    arguments: self.arguments(None)?,
                }
            }
            Kind::Word("match") => {
                self.advance();
                let input = self.control_condition()?;
                let Arms::Values(arms) = self.match_arms()? else {
                    return Err(Diagnostic::new(
                        "S0002",
                        token.span,
                        "a value match requires expression arms",
                    ));
                };
                ExprKind::Match(Box::new(input), arms)
            }
            Kind::Word("if") => {
                self.advance();
                self.if_value()?
            }
            Kind::Word(name) if !reserved(name) => {
                self.advance();
                let (name, intrinsic) = if self.take("::") {
                    if self.at("<") {
                        let types = self.type_arguments(token.span)?;
                        if self.at("{") {
                            let instance = self.specialize_type(name, token.span, types)?;
                            let kind = self.struct_literal(instance.symbol)?;
                            return self.postfix(Expr::new(token.span, kind)?);
                        }
                        let function = self.specialize(name, token.span, types)?;
                        let args = self.arguments(None)?;
                        return self.postfix(Expr::new(
                            token.span,
                            ExprKind::Call(function, false, args),
                        )?);
                    }
                    let (member, _) = self.ident()?;
                    if name == "host" {
                        return self.host_call(token.span, member);
                    }
                    if name != "core" {
                        let args = self.arguments(None)?;
                        return self.postfix(Expr::new(
                            token.span,
                            ExprKind::Variant {
                                qualifier: Some(name),
                                name: member,
                                arguments: args,
                            },
                        )?);
                    }
                    (member, true)
                } else {
                    (name, false)
                };
                if intrinsic && matches!(name, "checked_cast" | "trunc_cast" | "bit_cast") {
                    self.expect("::")?;
                    self.expect("<")?;
                    let target = self.ty()?;
                    self.expect(">")?;
                    self.expect("(")?;
                    let input = self.expr(0)?;
                    self.expect(")")?;
                    let mode = match name {
                        "trunc_cast" => CastMode::Truncate,
                        "bit_cast" => CastMode::BitPreserve,
                        _ => CastMode::Checked,
                    };
                    ExprKind::Cast(target, mode, Box::new(input))
                } else if intrinsic
                    && matches!(name, "load_le" | "load_be" | "store_le" | "store_be")
                {
                    let word = if self.take("::") {
                        self.expect("<")?;
                        let word = self.ty()?;
                        self.expect(">")?;
                        Some(word)
                    } else {
                        None
                    };
                    self.expect("(")?;
                    let (array, _) = self.ident()?;
                    self.expect(",")?;
                    let index = Box::new(self.expr(0)?);
                    let value = if name.starts_with("store_") {
                        self.expect(",")?;
                        Some(Box::new(self.expr(0)?))
                    } else {
                        None
                    };
                    self.take(",");
                    self.expect(")")?;
                    let order = if name.ends_with("_le") {
                        ByteOrder::Little
                    } else {
                        ByteOrder::Big
                    };
                    ExprKind::WordAccess {
                        array,
                        index,
                        word,
                        order,
                        value,
                    }
                } else if self.at("(") {
                    if !intrinsic {
                        self.check_plain_call(name, token.span)?;
                    }
                    ExprKind::Call(name, intrinsic, self.arguments(None)?)
                } else if !intrinsic && !self.suppress_struct_literal && self.at("{") {
                    self.struct_literal(name)?
                } else if intrinsic {
                    return Err(self.error("expected a call to the intrinsic"));
                } else {
                    ExprKind::Name(name)
                }
            }
            _ => return Err(self.error("expected a scalar expression")),
        };
        let atom = Expr::new(token.span, kind)?;
        self.postfix(atom)
    }

    fn struct_literal(&mut self, name: &'s str) -> Result<ExprKind<'s>> {
        self.expect("{")?;
        let mut fields = Vec::new();
        while !self.at("}") {
            let (field, span) = self.ident()?;
            self.expect(":")?;
            fields.push((field, span, self.expr(0)?));
            if !self.take(",") {
                break;
            }
        }
        self.expect("}")?;
        Ok(ExprKind::Struct(name, fields))
    }

    fn host_call(&mut self, span: Span, member: &str) -> Result<Expr<'s>> {
        if let Some(operation) = ApplicationOp::named(member) {
            self.expect("(")?;
            let argument = if operation.has_buffer() || operation.argument().is_some() {
                let argument = Box::new(self.expr(0)?);
                self.take(",");
                Some(argument)
            } else {
                None
            };
            self.expect(")")?;
            let call = Expr::new(span, ExprKind::Application(operation, argument))?;
            return self.postfix(call);
        }
        let error = self.host_error(span)?;
        let stream = match member {
            "read" => Stream::Stdin,
            "write" => Stream::Stdout,
            _ => {
                return Err(Diagnostic::new(
                    "S0133",
                    span,
                    "unknown hosted stream operation",
                ));
            }
        };
        self.expect("(")?;
        let capability = Box::new(self.expr(0)?);
        self.expect(",")?;
        let buffer = Box::new(self.expr(0)?);
        self.take(",");
        self.expect(")")?;
        let result = self.application("Result", Type::Usize, Some(Type::Enum(error)));
        let call = Expr::new(
            span,
            ExprKind::StreamIo {
                stream,
                capability,
                buffer,
                result,
            },
        )?;
        self.postfix(call)
    }

    fn pattern(&mut self) -> Result<Pattern<'s>> {
        let span = self.current().span;
        if self.take("_") {
            return Ok(Pattern {
                span,
                qualifier: None,
                variant: None,
                binding: None,
                literal: None,
                payload: false,
            });
        }
        if self.at_literal_pattern() {
            return Ok(Pattern {
                span,
                qualifier: None,
                variant: None,
                binding: None,
                literal: Some(self.unary()?),
                payload: false,
            });
        }
        let qualifier = if self.take(".") {
            None
        } else {
            let (qualifier, _) = self.ident()?;
            self.expect("::")?;
            Some(qualifier)
        };
        let (name, _) = self.ident()?;
        let mut payload = false;
        let mut binding = None;
        let mut literal = None;
        if self.take("(") {
            if !self.at(")") {
                payload = true;
                if !self.take("_") {
                    if self.at_literal_pattern() {
                        literal = Some(self.unary()?);
                    } else {
                        binding = Some(self.ident()?.0);
                    }
                }
            }
            self.expect(")")?;
        }
        Ok(Pattern {
            span,
            qualifier,
            variant: Some(name),
            binding,
            literal,
            payload,
        })
    }

    fn at_literal_pattern(&self) -> bool {
        matches!(
            self.current().kind,
            Kind::Number(_)
                | Kind::TypedNumber(..)
                | Kind::Byte(_)
                | Kind::Word("true" | "false")
                | Kind::Symbol("-")
        )
    }

    fn match_arms(&mut self) -> Result<Arms<'s>> {
        self.expect("{")?;
        let mut pattern = self.pattern()?;
        self.expect("=>")?;
        if self.at("{") {
            let mut arms = Vec::new();
            loop {
                arms.push((pattern, self.block()?));
                self.take(",");
                if self.take("}") {
                    break;
                }
                pattern = self.pattern()?;
                self.expect("=>")?;
            }
            Ok(Arms::Blocks(arms))
        } else {
            let mut arms = Vec::new();
            loop {
                arms.push((pattern, self.expr(0)?));
                if self.take("}") {
                    break;
                }
                self.expect(",")?;
                if self.take("}") {
                    break;
                }
                pattern = self.pattern()?;
                self.expect("=>")?;
            }
            Ok(Arms::Values(arms))
        }
    }

    fn arguments(&mut self, receiver: Option<Expr<'s>>) -> Result<Vec<Expr<'s>>> {
        let mut values = Vec::new();
        if let Some(receiver) = receiver {
            values.push(receiver);
        }
        if self.take("(") {
            while !self.at(")") {
                values.push(self.expr(0)?);
                if !self.take(",") {
                    break;
                }
            }
            self.expect(")")?;
        }
        Ok(values)
    }

    fn postfix(&mut self, mut atom: Expr<'s>) -> Result<Expr<'s>> {
        loop {
            let span = self.current().span;
            if self.take("[") {
                let ExprKind::Name(name) = atom.kind else {
                    return Err(self.unsupported("indexing requires a named array or view"));
                };
                let index = self.expr(0)?;
                self.expect("]")?;
                atom = Expr::new(span, ExprKind::Index(name, Box::new(index)))?;
            } else if self.take(".") {
                let (name, span) = self.ident()?;
                let kind = if self.take("::") {
                    let types = self.type_arguments(span)?;
                    let function = self.specialize(name, span, types)?;
                    ExprKind::Call(function, false, self.arguments(Some(atom))?)
                } else if name == "len" && self.take("(") {
                    self.expect(")")?;
                    ExprKind::Call("len", true, vec![atom])
                } else if self.at("(") {
                    self.check_plain_call(name, span)?;
                    ExprKind::Call(name, false, self.arguments(Some(atom))?)
                } else {
                    ExprKind::Field(Box::new(atom), name)
                };
                atom = Expr::new(span, kind)?;
                atom.receiver_call = matches!(atom.kind, ExprKind::Call(_, false, _));
            } else if self.take("?") {
                atom = Expr::new(span, ExprKind::Try(Box::new(atom)))?;
            } else {
                return Ok(atom);
            }
        }
    }
}

fn integer_value(text: &str) -> Option<u64> {
    let (digits, base) = if let Some(digits) = text.strip_prefix("0x") {
        (digits, 16)
    } else if let Some(digits) = text.strip_prefix("0b") {
        (digits, 2)
    } else {
        (text, 10)
    };
    if !digits.contains('_') {
        return u64::from_str_radix(digits, base).ok();
    }
    digits
        .chars()
        .filter(|&digit| digit != '_')
        .try_fold(0u64, |value, digit| {
            value
                .checked_mul(u64::from(base))?
                .checked_add(u64::from(digit.to_digit(base)?))
        })
}

pub(crate) fn reserved(name: &str) -> bool {
    matches!(
        name,
        "_" | "fn"
            | "pub"
            | "for"
            | "in"
            | "if"
            | "else"
            | "while"
            | "loop"
            | "with"
            | "free"
            | "break"
            | "continue"
            | "return"
            | "let"
            | "var"
            | "true"
            | "false"
            | "assert"
            | "as"
            | "match"
            | "use"
            | "struct"
            | "noncopy"
            | "enum"
            | "mut"
            | "requires"
            | "ensures"
            | "effects"
            | "bool"
            | "i8"
            | "i16"
            | "f32"
            | "f64"
            | "i32"
            | "i64"
            | "isize"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "usize"
    )
}

fn binary_operator(kind: Kind<'_>) -> Option<(u8, Binary, bool)> {
    use Binary::*;
    let (precedence, op) = match kind {
        Kind::Symbol("||") => (1, Or),
        Kind::Symbol("&&") => (2, And),
        Kind::Symbol("==") => (3, Eq),
        Kind::Symbol("!=") => (3, Ne),
        Kind::Symbol("<") => (4, Lt),
        Kind::Symbol("<=") => (4, Le),
        Kind::Symbol(">") => (4, Gt),
        Kind::Symbol(">=") => (4, Ge),
        Kind::Symbol("|") => (5, BitOr),
        Kind::Symbol("^") => (6, BitXor),
        Kind::Symbol("&") => (7, BitAnd),
        Kind::Symbol("<<") => (8, Shl),
        Kind::Symbol(">>") => (8, Shr),
        Kind::Symbol("+") => (9, Add),
        Kind::Symbol("-") => (9, Sub),
        Kind::Symbol("*") => (10, Mul),
        Kind::Symbol("/") => (10, Div),
        Kind::Symbol("%") => (10, Rem),
        _ => return None,
    };
    Some((precedence, op, matches!(precedence, 3 | 4)))
}

fn assignment_operator(kind: Kind<'_>) -> Option<Binary> {
    use Binary::*;
    Some(match kind {
        Kind::Symbol("+=") => Add,
        Kind::Symbol("-=") => Sub,
        Kind::Symbol("*=") => Mul,
        Kind::Symbol("/=") => Div,
        Kind::Symbol("%=") => Rem,
        Kind::Symbol("<<=") => Shl,
        Kind::Symbol(">>=") => Shr,
        Kind::Symbol("&=") => BitAnd,
        Kind::Symbol("|=") => BitOr,
        Kind::Symbol("^=") => BitXor,
        _ => return None,
    })
}
