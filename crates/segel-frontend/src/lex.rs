use segel_core::Span;

use crate::{Diagnostic, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind<'s> {
    Word(&'s str),
    Number(&'s str),
    TypedNumber(&'s str, segel_core::Type),
    Byte(u8),
    ByteString(&'s str),
    Symbol(&'s str),
    Eof,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Token<'s> {
    pub kind: Kind<'s>,
    pub span: Span,
}

pub(crate) fn scan(source: &str) -> Result<Vec<Token<'_>>> {
    scan_prefix(source, usize::MAX)
}

pub(crate) fn scan_prefix(source: &str, count: usize) -> Result<Vec<Token<'_>>> {
    let bytes = source.as_bytes();
    let mut tokens = Vec::new();
    let mut cursor = 0;
    while cursor < bytes.len() && tokens.len() < count {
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
            b'b' if matches!(bytes.get(cursor), Some(b'"' | b'\'')) => {
                let quote = bytes[cursor];
                cursor += 1;
                let contents = cursor;
                let mut escaped = false;
                while let Some(&byte) = bytes.get(cursor) {
                    if byte == quote && !escaped {
                        break;
                    }
                    if !(b' '..=b'~').contains(&byte) {
                        let end = cursor + source[cursor..].chars().next().unwrap().len_utf8();
                        return Err(Diagnostic::new(
                            "S0001",
                            span(cursor, end),
                            "byte literals use printable ASCII and byte escapes",
                        ));
                    }
                    escaped = byte == b'\\' && !escaped;
                    cursor += 1;
                }
                if cursor == bytes.len() {
                    return Err(Diagnostic::new(
                        "S0001",
                        span(start, cursor),
                        "unterminated byte literal",
                    ));
                }
                cursor += 1;
                let contents = &source[contents..cursor - 1];
                if quote == b'"' {
                    Kind::ByteString(contents)
                } else {
                    let mut input = contents.bytes();
                    let site = span(start, cursor);
                    if let Some(value) = decoded_byte(&mut input, site, quote)?
                        && input.next().is_none()
                    {
                        Kind::Byte(value)
                    } else {
                        return Err(Diagnostic::new(
                            "S0001",
                            site,
                            "a byte literal must contain exactly one byte",
                        ));
                    }
                }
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
                let prefix = (first == b'0')
                    .then(|| bytes.get(cursor).copied())
                    .flatten();
                let (is_digit, radix_prefix): (fn(&u8) -> bool, _) = match prefix {
                    Some(b'x') => (u8::is_ascii_hexdigit, Some("0x")),
                    Some(b'b') => (|byte| matches!(byte, b'0' | b'1'), Some("0b")),
                    _ => (u8::is_ascii_digit, None),
                };
                if let Some(prefix) = radix_prefix {
                    cursor += 1;
                    if !bytes.get(cursor).is_some_and(is_digit) {
                        return Err(Diagnostic::new(
                            "S0001",
                            span(start, cursor),
                            format!("expected digits after `{prefix}`"),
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

pub(crate) fn decode_byte_string(source: &str, span: Span) -> Result<Vec<u8>> {
    let mut input = source.bytes();
    let mut output = Vec::with_capacity(source.len());
    while let Some(value) = decoded_byte(&mut input, span, b'"')? {
        output.push(value);
    }
    Ok(output)
}

fn decoded_byte(input: &mut std::str::Bytes<'_>, span: Span, quote: u8) -> Result<Option<u8>> {
    let Some(byte) = input.next() else {
        return Ok(None);
    };
    if byte != b'\\' {
        return Ok(Some(byte));
    }
    let value = match input.next() {
        Some(b'0') => 0,
        Some(b'n') => b'\n',
        Some(b'r') => b'\r',
        Some(b't') => b'\t',
        Some(b'\\') => b'\\',
        Some(byte) if byte == quote => byte,
        Some(b'x') => {
            let high = input.next().and_then(|byte| char::from(byte).to_digit(16));
            let low = input.next().and_then(|byte| char::from(byte).to_digit(16));
            let (Some(high), Some(low)) = (high, low) else {
                return Err(Diagnostic::new(
                    "S0001",
                    span,
                    r"expected two hex digits after \x",
                ));
            };
            ((high << 4) | low) as u8
        }
        _ => return Err(Diagnostic::new("S0001", span, "unknown byte escape")),
    };
    Ok(Some(value))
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
