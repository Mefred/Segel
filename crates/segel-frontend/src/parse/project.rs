//! Discover project interfaces before parsing bodies.

use std::collections::{HashMap, HashSet};

use segel_core::{EnumType, EnumVariant, IoError, Span, Type};

use super::generic::{Declaration, Item};
use super::{File, Parser, TypeNames, constants, expand_enums, reserved};
use crate::{
    Diagnostic, Result,
    lex::{Kind, Token},
};

pub(crate) struct Namespace<'s> {
    pub name: &'s str,
    pub sealed: Vec<(u32, Option<super::PrefixView>)>,
    type_templates: HashMap<&'s str, Declaration<'s>>,
    pub call_imports: HashMap<&'s str, usize>,
    pub types: HashMap<&'s str, Type>,
    constant_ids: HashMap<&'s str, constants::Id<'s>>,
}

#[derive(Default)]
struct Header<'s> {
    functions: HashMap<&'s str, bool>,
    generics: HashSet<&'s str>,
    type_templates: HashMap<&'s str, (Item, bool)>,
    types: HashMap<&'s str, (Type, bool)>,
    imports: Vec<Import<'s>>,
    first_declaration: usize,
    constants: constants::Declarations<'s>,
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
    arena: &'s bumpalo::Bump,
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
    let mut namespaces = units
        .iter()
        .enumerate()
        .map(|(index, (name, _))| namespace(name, index, &headers, &by_name))
        .collect::<Result<Vec<_>>>()?;
    let checked_constants = constants::resolve(
        &headers
            .iter()
            .map(|header| &header.constants)
            .collect::<Vec<_>>(),
        &namespaces
            .iter()
            .map(|namespace| &namespace.constant_ids)
            .collect::<Vec<_>>(),
    )?;
    let mut registry =
        super::generic::Registry::new(arena, ids.structs, ids.enums + usize::from(hosted));
    for (module, header) in headers.iter().enumerate() {
        registry
            .declared
            .extend(header.generics.iter().map(|&name| (module, name)));
    }
    let mut functions = Vec::new();
    let mut enums = Vec::new();
    let mut user_enums = Vec::new();
    let io_error = hosted.then_some(ids.enums as u32);
    let mut structs = Vec::new();
    let mut applications = HashMap::new();
    let mut concrete = None;
    let mut modules = 0..units.len();
    loop {
        let request = if modules.is_empty() {
            if registry.concrete_done() {
                // Session edits and span relocation require source order.
                functions.sort_by_key(|f: &super::Function| f.declaration_start);
                concrete = Some(super::Concrete {
                    functions: functions.len(),
                    structs: registry.structs,
                    enums: registry.enums,
                });
                registry.start_checks()?;
                structs.append(&mut registry.opaque);
            }
            registry.next()?
        } else {
            None
        };
        let (index, start) = if let Some((request, template)) = &request {
            (request.decl.module, template.start)
        } else if let Some(index) = modules.next() {
            (index, headers[index].first_declaration)
        } else {
            break;
        };
        let tokens = &units[index].1;
        let header = &headers[index];
        let namespace = &namespaces[index];
        let scope = checked_constants
            .get(index)
            .filter(|scope| !scope.is_empty());
        let lookup = |name: &str| scope.and_then(|scope| scope.get(name)).copied();
        let constant_ends = request
            .is_none()
            .then(|| constants::ends(&header.constants));
        let mut parser = Parser {
            tokens,
            cursor: start,
            generic: super::generic::Scope {
                registry: Some(&mut registry),
                module: index,
                uses_type_template: false,
                type_templates: Some(&namespace.type_templates),
                imports: Some(&namespace.call_imports),
                instance: request.as_ref().map(|(r, _)| r),
                bindings: vec![],
            },
            pending: None,
            nesting: 0,
            suppress_struct_literal: false,
            types: TypeNames::Parsed(&namespace.types),
            constants: scope.map(|_| &lookup as &super::ConstantLookup<'_>),
            constant_ends: constant_ends.as_ref().filter(|ends| !ends.is_empty()),
            definitions: Vec::new(),
            struct_definitions: Vec::new(),
            existing_enums: ids.enums + usize::from(hosted),
            io_error,
            applications,
            known_applications: None,
        };
        if let Some((instance, template)) = &request {
            match instance.decl.kind {
                Item::Function => {
                    functions.push(parser.function()?.expect("a specialization has a header"))
                }
                Item::Struct => parser.struct_declaration()?,
                Item::Enum => {
                    parser.enum_declaration()?;
                    let Some(Type::Enum(id)) = instance.instance.ty else {
                        unreachable!()
                    };
                    user_enums.push((id, parser.definitions.pop().unwrap()));
                }
            }
            if parser.cursor != template.end {
                return Err(error(instance.span, "generic declaration changed shape"));
            }
        } else {
            functions.extend(parser.declarations()?);
        }
        enums.extend(parser.definitions);
        structs.extend(parser.struct_definitions);
        applications = parser.applications;
    }
    if hosted {
        enums.push(EnumType {
            needs_drop: false,
            name: "host::IoError".into(),
            copyable: true,
            variants: IoError::NAMES
                .into_iter()
                .map(|name| EnumVariant {
                    name: name.into(),
                    payload: None,
                })
                .collect(),
        });
    }
    let enums = expand_enums(enums, applications, user_enums)?;
    for (id, (module, prefix)) in registry.sealed {
        namespaces[module].sealed.push((id, prefix));
    }
    for ((module, symbol), ty) in registry.references {
        namespaces[module].types.insert(symbol, ty);
    }
    Ok(File {
        concrete,
        type_names: registry.type_names,
        requirements: registry.requirements,
        functions,
        enums,
        structs,
        namespaces,
        root,
        constants: checked_constants,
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
            Kind::Word("const") if depth == 0 => {
                constants::discover(tokens, index, &mut header.constants)?
            }
            Kind::Word(word @ ("enum" | "struct")) if depth == 0 => {
                let modifier = word == "struct"
                    && (next.kind == Kind::Word("noncopy")
                        || (next.kind == Kind::Word("sealed")
                            && tokens
                                .get(index + 2)
                                .is_some_and(|t| matches!(t.kind, Kind::Word(_)))));
                let next = if modifier {
                    *tokens
                        .get(index + 2)
                        .ok_or_else(|| error(next.span, "missing struct name"))?
                } else {
                    next
                };
                if let Kind::Word(name) = next.kind {
                    if matches!(name, "Option" | "Result" | "Box")
                        || header.types.contains_key(name)
                        || header.type_templates.contains_key(name)
                    {
                        return Err(Diagnostic::new(
                            "S0101",
                            next.span,
                            format!("duplicate or reserved type `{name}`"),
                        ));
                    }
                    let offset = if modifier { 3 } else { 2 };
                    if tokens
                        .get(index + offset)
                        .is_some_and(|t| t.kind == Kind::Symbol("<"))
                    {
                        let kind = if word == "enum" {
                            Item::Enum
                        } else {
                            Item::Struct
                        };
                        header.type_templates.insert(name, (kind, public));
                        continue;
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
                    && tokens
                        .get(index + 2)
                        .is_some_and(|t| t.kind == Kind::Symbol("<"))
                {
                    header.generics.insert(name);
                }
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
    module_index: usize,
    headers: &[Header<'s>],
    by_name: &HashMap<&'s str, usize>,
) -> Result<Namespace<'s>> {
    let header = &headers[module_index];
    let mut scope = Namespace {
        sealed: vec![],
        name,
        call_imports: HashMap::new(),
        type_templates: header
            .type_templates
            .iter()
            .map(|(&name, &(kind, _))| {
                (
                    name,
                    Declaration {
                        module: module_index,
                        name,
                        kind,
                    },
                )
            })
            .collect(),
        types: header
            .types
            .iter()
            .map(|(&name, &(ty, _))| (name, ty))
            .collect(),
        constant_ids: header
            .constants
            .keys()
            .map(|&name| (name, (module_index, name)))
            .collect(),
    };
    for &Import { module, item, span } in &header.imports {
        let index = *by_name
            .get(module)
            .ok_or_else(|| error(span, format!("unknown module `{module}`")))?;
        let other = &headers[index];
        let function = other.functions.get(item).copied() == Some(true);
        let constant = other.constants.get(item).is_some_and(|decl| decl.public);
        let ty = other
            .types
            .get(item)
            .filter(|(_, public)| *public)
            .map(|(ty, _)| *ty);
        let template = other.type_templates.get(item).filter(|(_, public)| *public);
        if !function && !constant && ty.is_none() && template.is_none() {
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
        if (ty.is_some() || template.is_some())
            && (scope.types.contains_key(item) || scope.type_templates.contains_key(item))
        {
            return Err(error(
                span,
                format!("type import `{item}` conflicts with another declaration"),
            ));
        }
        if let Some(ty) = ty {
            scope.types.insert(item, ty);
        }
        if let Some(&(kind, _)) = template {
            scope.type_templates.insert(
                item,
                Declaration {
                    module: index,
                    name: item,
                    kind,
                },
            );
        }
        if constant && scope.constant_ids.insert(item, (index, item)).is_some() {
            return Err(error(
                span,
                format!("constant import `{item}` conflicts with another declaration"),
            ));
        }
    }
    Ok(scope)
}

fn error(span: Span, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new("S0130", span, message)
}
