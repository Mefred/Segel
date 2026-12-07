//! Discover project interfaces before parsing bodies.

use std::collections::HashMap;

use segel_core::{EnumType, EnumVariant, IoError, Span, Type};

use super::{File, Parser, expand_enums, reserved};
use crate::{
    Diagnostic, Result,
    lex::{Kind, Token},
};

pub(crate) struct Namespace<'s> {
    pub name: &'s str,
    pub call_imports: HashMap<&'s str, usize>,
    pub types: HashMap<&'s str, Type>,
}

#[derive(Default)]
struct Header<'s> {
    functions: HashMap<&'s str, bool>,
    types: HashMap<&'s str, (Type, bool)>,
    imports: Vec<Import<'s>>,
    first_declaration: usize,
}

struct Import<'s> {
    module: &'s str,
    item: &'s str,
    span: Span,
}

#[derive(Default)]
struct TypeIds {
    enums: usize,
    structs: usize,
}

pub(crate) fn parse_project<'s>(
    units: &[(&'s str, Vec<Token<'s>>)],
    root: usize,
    hosted: bool,
) -> Result<File<'s>> {
    let mut ids = TypeIds::default();
    let headers = units
        .iter()
        .map(|(_, tokens)| discover(tokens, &mut ids))
        .collect::<Result<Vec<_>>>()?;
    let by_name: HashMap<_, _> = units
        .iter()
        .enumerate()
        .map(|(index, (name, _))| (*name, index))
        .collect();
    let mut namespaces = Vec::with_capacity(units.len());
    let mut functions = Vec::new();
    let mut enums = Vec::new();
    let io_error = hosted.then_some(ids.enums as u32);
    let mut structs = Vec::new();
    let mut applications = HashMap::new();
    for (index, (name, tokens)) in units.iter().enumerate() {
        let header = &headers[index];
        let namespace = namespace(name, header, &headers, &by_name)?;
        let mut parser = Parser {
            tokens,
            cursor: header.first_declaration,
            nesting: 0,
            enums: namespace
                .types
                .iter()
                .filter_map(|(&name, &ty)| match ty {
                    Type::Enum(id) => Some((name, id)),
                    _ => None,
                })
                .collect(),
            structs: namespace
                .types
                .iter()
                .filter_map(|(&name, &ty)| match ty {
                    Type::Struct(id) => Some((name, id)),
                    _ => None,
                })
                .collect(),
            definitions: Vec::new(),
            struct_definitions: Vec::new(),
            named_enums: ids.enums + usize::from(hosted),
            io_error,
            applications,
        };
        let mut parsed = parser.declarations()?;
        for function in &mut parsed {
            function.module = index;
        }
        functions.extend(parsed);
        enums.extend(parser.definitions);
        structs.extend(parser.struct_definitions);
        applications = parser.applications;
        namespaces.push(namespace);
    }
    if hosted {
        enums.push(EnumType {
            name: "host::IoError".into(),
            variants: IoError::NAMES
                .into_iter()
                .map(|name| EnumVariant {
                    name: name.into(),
                    payload: None,
                })
                .collect(),
        });
    }
    let enums = expand_enums(enums, applications)?;
    Ok(File {
        functions,
        enums,
        structs,
        namespaces,
        root,
    })
}

fn discover<'s>(tokens: &[Token<'s>], ids: &mut TypeIds) -> Result<Header<'s>> {
    let mut header = Header::default();
    while let Some(token) = tokens.get(header.first_declaration)
        && token.kind == Kind::Word("use")
    {
        let index = header.first_declaration;
        let Some(
            [
                _,
                Token {
                    kind: Kind::Word(module),
                    ..
                },
                Token {
                    kind: Kind::Symbol("::"),
                    ..
                },
                Token {
                    kind: Kind::Word(item),
                    span,
                },
                Token {
                    kind: Kind::Symbol(";"),
                    ..
                },
            ],
        ) = tokens.get(index..index + 5)
        else {
            return Err(error(token.span, "expected `use module::name;`"));
        };
        if reserved(module) || reserved(item) {
            return Err(error(*span, "import requires module and declaration names"));
        }
        header.imports.push(Import {
            module,
            item,
            span: *span,
        });
        header.first_declaration += 5;
    }
    let mut depth = 0_usize;
    for index in header.first_declaration..tokens.len() - 1 {
        let next = tokens[index + 1];
        let public = index
            .checked_sub(1)
            .is_some_and(|previous| tokens[previous].kind == Kind::Word("pub"));
        match tokens[index].kind {
            Kind::Symbol("{") => depth += 1,
            Kind::Symbol("}") => depth = depth.saturating_sub(1),
            Kind::Word(word @ ("enum" | "struct")) if depth == 0 => {
                if let Kind::Word(name) = next.kind {
                    if matches!(name, "Option" | "Result") || header.types.contains_key(name) {
                        return Err(Diagnostic::new(
                            "S0101",
                            next.span,
                            format!("duplicate or reserved type `{name}`"),
                        ));
                    }
                    let ty = if word == "enum" {
                        let ty = Type::Enum(ids.enums as u32);
                        ids.enums += 1;
                        ty
                    } else {
                        let ty = Type::Struct(ids.structs as u32);
                        ids.structs += 1;
                        ty
                    };
                    header.types.insert(name, (ty, public));
                }
            }
            Kind::Word("fn") if depth == 0 => {
                if let Kind::Word(name) = next.kind
                    && header.functions.insert(name, public).is_some()
                {
                    return Err(Diagnostic::new(
                        "S0101",
                        next.span,
                        format!("duplicate function `{name}`"),
                    ));
                }
            }
            _ => {}
        }
    }
    Ok(header)
}

fn namespace<'s>(
    name: &'s str,
    header: &Header<'s>,
    headers: &[Header<'s>],
    by_name: &HashMap<&'s str, usize>,
) -> Result<Namespace<'s>> {
    let mut scope = Namespace {
        name,
        call_imports: HashMap::new(),
        types: header
            .types
            .iter()
            .map(|(&name, &(ty, _))| (name, ty))
            .collect(),
    };
    for &Import { module, item, span } in &header.imports {
        let index = *by_name
            .get(module)
            .ok_or_else(|| error(span, format!("unknown module `{module}`")))?;
        let other = &headers[index];
        let function = other.functions.get(item).copied() == Some(true);
        let ty = other
            .types
            .get(item)
            .filter(|(_, public)| *public)
            .map(|(ty, _)| *ty);
        if !function && ty.is_none() {
            return Err(error(
                span,
                format!("`{module}::{item}` is missing or private"),
            ));
        }
        if function
            && (header.functions.contains_key(item)
                || scope.call_imports.insert(item, index).is_some())
        {
            return Err(error(
                span,
                format!("function import `{item}` conflicts with another declaration"),
            ));
        }
        if let Some(ty) = ty
            && scope.types.insert(item, ty).is_some()
        {
            return Err(error(
                span,
                format!("type import `{item}` conflicts with another declaration"),
            ));
        }
    }
    Ok(scope)
}

fn error(span: Span, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new("S0130", span, message)
}
