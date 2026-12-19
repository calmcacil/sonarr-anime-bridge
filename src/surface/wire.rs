use std::{
    borrow::Cow,
    fmt::Write as _,
    io::{self, Write},
};

use bytes::Bytes;
use serde::Serialize;
use serde_json::ser::{Formatter, Serializer};
use unicode_general_category::{GeneralCategory, get_general_category};

pub(super) fn json(value: &impl Serialize) -> serde_json::Result<Bytes> {
    let mut data = Vec::new();
    value.serialize(&mut Serializer::with_formatter(&mut data, WireFormatter))?;
    Ok(Bytes::from(data))
}

struct WireFormatter;

impl Formatter for WireFormatter {
    fn write_string_fragment<W: ?Sized + Write>(
        &mut self,
        writer: &mut W,
        fragment: &str,
    ) -> io::Result<()> {
        let mut cursor = 0;
        for (index, ch) in fragment.char_indices() {
            let escape = match ch {
                '<' => b"\\u003c",
                '>' => b"\\u003e",
                '&' => b"\\u0026",
                '\u{2028}' => b"\\u2028",
                '\u{2029}' => b"\\u2029",
                _ => continue,
            };
            writer.write_all(&fragment.as_bytes()[cursor..index])?;
            writer.write_all(escape)?;
            cursor = index + ch.len_utf8();
        }
        writer.write_all(&fragment.as_bytes()[cursor..])
    }
}

pub(super) fn trim(mut value: &[u8]) -> &[u8] {
    let mut chunks = value.utf8_chunks();
    if let Some(first) = chunks.next() {
        value = &value[first.valid().len() - first.valid().trim_start().len()..];
        let last = chunks.last().unwrap_or(first);
        if last.invalid().is_empty() {
            let end = last.valid().len() - last.valid().trim_end().len();
            value = &value[..value.len().saturating_sub(end)];
        }
    }
    value
}

pub(super) fn uppercase(value: &str) -> String {
    value
        .chars()
        .map(|ch| {
            let mut upper = ch.to_uppercase();
            let first = upper.next().expect("uppercase has at least one scalar");
            if upper.next().is_none() {
                first
            } else {
                // Greek combinations with ypogegrammeni have a scalar title/uppercase
                // form even when full uppercase expands to multiple scalars.
                let [one, two, _] = unicode_case_mapping::to_titlecase(ch);
                if two == 0 {
                    char::from_u32(one).filter(|_| one != 0).unwrap_or(ch)
                } else {
                    ch
                }
            }
        })
        .collect()
}

pub(super) fn fold_equal(left: &str, right: &str) -> bool {
    if left.is_ascii() && right.is_ascii() {
        return left.eq_ignore_ascii_case(right);
    }
    fn fold(c: char) -> u32 {
        unicode_case_mapping::case_folded(c).map_or(c as u32, |cp| cp.get())
    }
    left.chars().map(fold).eq(right.chars().map(fold))
}

pub(super) fn quote(value: &[u8]) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for chunk in value.utf8_chunks() {
        for ch in chunk.valid().chars() {
            match ch {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\x07' => out.push_str("\\a"),
                '\x08' => out.push_str("\\b"),
                '\x0b' => out.push_str("\\v"),
                '\x0c' => out.push_str("\\f"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                '\0'..='\x1f' | '\x7f' => {
                    let _ = write!(out, "\\x{:02x}", ch as u32);
                }
                ch if printable(ch) => out.push(ch),
                ch if (ch as u32) <= 0xffff => {
                    let _ = write!(out, "\\u{:04x}", ch as u32);
                }
                ch => {
                    let _ = write!(out, "\\U{:08x}", ch as u32);
                }
            }
        }
        for byte in chunk.invalid() {
            let _ = write!(out, "\\x{byte:02x}");
        }
    }
    out.push('"');
    out
}

fn printable(ch: char) -> bool {
    use GeneralCategory::*;
    ch.is_ascii()
        || !matches!(
            get_general_category(ch),
            Control
                | Format
                | Surrogate
                | PrivateUse
                | Unassigned
                | LineSeparator
                | ParagraphSeparator
                | SpaceSeparator
        )
}

#[derive(Default)]
pub(super) struct Query<'a> {
    pub country: Option<Cow<'a, [u8]>>,
    pub repeated_country: bool,
    pub season: Option<Cow<'a, [u8]>>,
    pub year: Option<Cow<'a, [u8]>>,
    pub category: Option<Cow<'a, [u8]>>,
}

impl<'a> Query<'a> {
    pub(super) fn parse(raw: &'a str) -> Result<Self, ()> {
        let mut params = Self::default();
        if raw.contains(';') {
            return Err(());
        }
        for pair in raw.as_bytes().split(|&b| b == b'&') {
            let (key, value) = cut_equals(pair).unwrap_or((pair, b""));
            let name = decode(key, true)?;
            let slot = match name.as_ref() {
                b"country" => {
                    params.repeated_country |= params.country.is_some();
                    Some(&mut params.country)
                }
                b"season" => Some(&mut params.season),
                b"year" => Some(&mut params.year),
                b"category" => Some(&mut params.category),
                _ => None,
            };
            if let Some(slot) = slot.filter(|slot| slot.is_none()) {
                *slot = Some(decode(value, true)?);
            } else {
                validate_escapes(value)?;
            }
        }
        Ok(params)
    }
}

fn hex(b: u8) -> Result<u8, ()> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(()),
    }
}

pub(super) fn validate_escapes(mut bytes: &[u8]) -> Result<(), ()> {
    while let Some(p) = bytes.iter().position(|&b| b == b'%') {
        let [b'%', a, b, tail @ ..] = &bytes[p..] else {
            return Err(());
        };
        hex(*a)?;
        hex(*b)?;
        bytes = tail;
    }
    Ok(())
}

pub(super) fn decode(bytes: &[u8], form: bool) -> Result<Cow<'_, [u8]>, ()> {
    let Some(start) = bytes.iter().position(|&b| b == b'%' || (form && b == b'+')) else {
        return Ok(Cow::Borrowed(bytes));
    };
    let mut out = Vec::with_capacity(bytes.len());
    out.extend_from_slice(&bytes[..start]);
    let mut tail = &bytes[start..];
    while let Some((&b, next)) = tail.split_first() {
        tail = next;
        match b {
            b'+' if form => out.push(b' '),
            b'%' => {
                let [a, b, next @ ..] = tail else {
                    return Err(());
                };
                out.push(hex(*a)? * 16 + hex(*b)?);
                tail = next;
            }
            b => out.push(b),
        }
    }
    Ok(Cow::Owned(out))
}

pub(super) fn cut_equals(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let index = bytes.iter().position(|&byte| byte == b'=')?;
    Some((&bytes[..index], &bytes[index + 1..]))
}
