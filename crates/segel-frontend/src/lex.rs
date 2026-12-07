use segel_core::Span;

use crate::{Diagnostic, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind<'s> {
    Word(&'s str),
    Number(&'s str),
    TypedNumber(&'s str, segel_core::Type),
    Symbol(&'s str),
    Eof,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Token<'s> {
    pub kind: Kind<'s>,
    pub span: Span,
}

pub(crate) fn scan(source: &str) -> Result<Vec<Token<'_>>> {
    let bytes = source.as_bytes();
    let mut tokens = Vec::new();
    let mut cursor = 0;
    while cursor < bytes.len() {
        let start = cursor;
        let first = bytes[cursor];
        cursor += 1;
        let kind = match first {
            b' ' | b'\t' | b'\r' | b'\n' => continue,
            b'/' if bytes.get(cursor) == Some(&b'/') => {
                while cursor < bytes.len() && bytes[cursor] != b'\n' {
                    cursor += 1;
                }
                continue;
            }
            b'A'..=b'Z' | b'a'..=b'z' | b'_' => {
                while bytes
                    .get(cursor)
                    .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
                {
                    cursor += 1;
                }
                Kind::Word(&source[start..cursor])
            }
            b'0'..=b'9' => {
                let hex = first == b'0' && bytes.get(cursor) == Some(&b'x');
                let is_digit = if hex {
                    u8::is_ascii_hexdigit
                } else {
                    u8::is_ascii_digit
                };
                if hex {
                    cursor += 1;
                    if !bytes.get(cursor).is_some_and(is_digit) {
                        return Err(Diagnostic::new(
                            "S0001",
                            span(start, cursor),
                            "expected digits after `0x`",
                        ));
                    }
                }
                while let Some(byte) = bytes.get(cursor) {
                    if *byte == b'_' {
                        if !bytes.get(cursor + 1).is_some_and(is_digit) {
                            return Err(Diagnostic::new(
                                "S0001",
                                span(cursor, cursor + 1),
                                "an integer separator must be between digits",
                            ));
                        }
                    } else if !is_digit(byte) {
                        break;
                    }
                    cursor += 1;
                }
                let end = cursor;
                while bytes
                    .get(cursor)
                    .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
                {
                    cursor += 1;
                }
                if cursor == end {
                    Kind::Number(&source[start..end])
                } else if let Some(ty) = integer_type(&source[end..cursor]) {
                    Kind::TypedNumber(&source[start..end], ty)
                } else {
                    return Err(Diagnostic::new(
                        "S0001",
                        span(end, cursor),
                        "invalid integer suffix",
                    ));
                }
            }
            b'(' | b')' | b'{' | b'}' | b'[' | b']' | b'+' | b'-' | b'*' | b'/' | b'%' | b'<'
            | b'>' | b'=' | b'!' | b'&' | b'|' | b'^' | b'~' | b':' | b',' | b';' | b'.' | b'?' => {
                const MULTI: &[&str] = &[
                    "<<=", ">>=", "->", "=>", "==", "!=", "<=", ">=", "&&", "||", "<<", ">>", "+=",
                    "-=", "*=", "/=", "%=", "&=", "|=", "^=", "::", "..",
                ];
                if let Some(symbol) = MULTI
                    .iter()
                    .find(|symbol| source[start..].starts_with(**symbol))
                {
                    cursor = start + symbol.len();
                }
                Kind::Symbol(&source[start..cursor])
            }
            _ => {
                let end = start + source[start..].chars().next().unwrap().len_utf8();
                return Err(Diagnostic::new(
                    "S0001",
                    span(start, end),
                    "invalid source character",
                ));
            }
        };
        tokens.push(Token {
            kind,
            span: span(start, cursor),
        });
    }
    tokens.push(Token {
        kind: Kind::Eof,
        span: span(cursor, cursor),
    });
    Ok(tokens)
}

fn span(start: usize, end: usize) -> Span {
    Span {
        start: start as u32,
        end: end as u32,
    }
}

pub(crate) fn integer_type(name: &str) -> Option<segel_core::Type> {
    use segel_core::Type::*;
    Some(match name {
        "i8" => I8,
        "i16" => I16,
        "i32" => I32,
        "i64" => I64,
        "isize" => Isize,
        "u8" => U8,
        "u16" => U16,
        "u32" => U32,
        "u64" => U64,
        "usize" => Usize,
        _ => return None,
    })
}
