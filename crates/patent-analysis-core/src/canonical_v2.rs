//! The legacy probe selects the contract; the strict pass retains number types.

use serde_json::{Map, Number, Value};
use std::{collections::HashMap, fmt::Write as _};

pub(crate) fn ascii_escape(character: char, output: &mut String) {
    let mut units = [0; 2];
    for unit in character.encode_utf16(&mut units) {
        write!(output, "\\u{unit:04x}").unwrap();
    }
}

pub(crate) fn python_string_size(value: &str) -> usize {
    value.len()
        + 2
        + value
            .bytes()
            .map(|byte| match byte {
                b'"' | b'\\' | b'\x08' | b'\t' | b'\n' | b'\x0c' | b'\r' => 1,
                0..=31 => 5,
                _ => 0,
            })
            .sum::<usize>()
}

pub(crate) fn python_json(value: &Value, ascii: bool, sorted: bool) -> String {
    fn write_json(value: &Value, ascii: bool, sorted: bool, output: &mut String) {
        match value {
            Value::Null => output.push_str("null"),
            Value::Bool(value) => output.push_str(if *value { "true" } else { "false" }),
            Value::Number(value) => output.push_str(&python_number(value)),
            Value::String(value) => {
                let encoded = serde_json::to_string(value).expect("strings serialize");
                if ascii {
                    for character in encoded.chars() {
                        if character >= '\x7f' {
                            ascii_escape(character, output);
                        } else {
                            output.push(character);
                        }
                    }
                } else {
                    output.push_str(&encoded);
                }
            }
            Value::Array(items) => {
                output.push('[');
                for (index, item) in items.iter().enumerate() {
                    if index != 0 {
                        output.push(',');
                    }
                    write_json(item, ascii, sorted, output);
                }
                output.push(']');
            }
            Value::Object(items) => {
                output.push('{');
                let mut items = items.iter().collect::<Vec<_>>();
                if sorted {
                    items.sort_unstable_by_key(|(key, _)| *key);
                }
                for (index, (key, value)) in items.into_iter().enumerate() {
                    if index != 0 {
                        output.push(',');
                    }
                    write_json(&Value::String(key.clone()), ascii, sorted, output);
                    output.push(':');
                    write_json(value, ascii, sorted, output);
                }
                output.push('}');
            }
        }
    }
    let mut output = String::new();
    write_json(value, ascii, sorted, &mut output);
    output
}

const MAX_SAFE: i64 = (1 << 53) - 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CanonicalError;

enum JsonNumber {
    Int(i64),
    Float(f64),
}

#[derive(Clone, Copy)]
pub(crate) enum PlanBound {
    Depth,
    NonFinite,
}

enum Frame {
    Array(Vec<Value>, Option<PlanBound>),
    Object(Map<String, Value>, String, HashMap<String, PlanBound>),
}

#[derive(Default)]
pub(crate) struct LegacyColumns {
    pub dimension: bool,
    pub measure: bool,
}

struct ParsedDocument {
    value: Value,
    bound: Option<PlanBound>,
    legacy_columns: Option<LegacyColumns>,
    unrepresentable_number: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BoundedDocument {
    Render,
    Mcp,
}

struct DocumentBudget {
    kind: BoundedDocument,
    tokens: usize,
    string_chars: usize,
    unrepresentable_number: bool,
}

struct Parser<'a> {
    data: &'a str,
    offset: usize,
    strict: bool,
    retained_depth: usize,
    plan: bool,
    budget: Option<DocumentBudget>,
    non_finite: bool,
    lone_surrogate: bool,
    legacy_columns: Option<LegacyColumns>,
}

impl Parser<'_> {
    fn token(&mut self) -> Result<(), CanonicalError> {
        if let Some(budget) = &mut self.budget {
            budget.tokens += 1;
            if budget.tokens > 250_000 {
                return Err(CanonicalError);
            }
        }
        Ok(())
    }

    fn key(&mut self) -> Result<String, CanonicalError> {
        self.token()?;
        self.string()
    }

    fn peek(&self) -> u8 {
        self.data.as_bytes().get(self.offset).copied().unwrap_or(0)
    }

    fn consume(&mut self, byte: u8) -> bool {
        if self.offset < self.data.len() && self.peek() == byte {
            self.offset += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, byte: u8) -> Result<(), CanonicalError> {
        self.consume(byte).then_some(()).ok_or(CanonicalError)
    }

    fn space(&mut self) {
        while matches!(self.peek(), b' ' | b'\n' | b'\r' | b'\t') {
            self.offset += 1;
        }
    }

    fn hex_unit(&mut self) -> Result<u16, CanonicalError> {
        let mut code = 0;
        for _ in 0..4 {
            code = code * 16 + (self.peek() as char).to_digit(16).ok_or(CanonicalError)? as u16;
            self.offset += 1;
        }
        Ok(code)
    }

    fn escaped_char(&mut self) -> Result<char, CanonicalError> {
        let byte = self.peek();
        self.offset += 1;
        let scalar = match byte {
            b'"' | b'\\' | b'/' => byte as char,
            b'b' => '\u{8}',
            b'f' => '\u{c}',
            b'n' => '\n',
            b'r' => '\r',
            b't' => '\t',
            b'u' => {
                let code = self.hex_unit()?;
                if (0xd800..=0xdbff).contains(&code) && self.data[self.offset..].starts_with("\\u")
                {
                    let end = self.offset;
                    self.offset += 2;
                    let low = self.hex_unit()?;
                    if (0xdc00..=0xdfff).contains(&low) {
                        return char::from_u32(
                            0x10000 + ((u32::from(code) - 0xd800) << 10) + u32::from(low) - 0xdc00,
                        )
                        .ok_or(CanonicalError);
                    }
                    self.offset = end;
                }
                if let Some(character) = char::from_u32(u32::from(code)) {
                    character
                } else if self.strict {
                    return Err(CanonicalError);
                } else {
                    self.lone_surrogate = true;
                    '\u{fffd}'
                }
            }
            _ => return Err(CanonicalError),
        };
        Ok(scalar)
    }

    fn string(&mut self) -> Result<String, CanonicalError> {
        self.expect(b'"')?;
        let mut value = String::new();
        let mut start = self.offset;
        loop {
            match self.peek() {
                b'"' => {
                    value.push_str(&self.data[start..self.offset]);
                    self.offset += 1;
                    if let Some(budget) = &mut self.budget {
                        budget.string_chars += value.chars().count();
                        let maximum = match budget.kind {
                            BoundedDocument::Render => 2_000_000,
                            BoundedDocument::Mcp => 1_000_000,
                        };
                        if budget.string_chars > maximum
                            || value.contains('\0')
                            || (budget.kind == BoundedDocument::Mcp && value.len() > 512 * 1024)
                        {
                            return Err(CanonicalError);
                        }
                    }
                    return Ok(value);
                }
                b'\\' => {
                    value.push_str(&self.data[start..self.offset]);
                    self.offset += 1;
                    value.push(self.escaped_char()?);
                    start = self.offset;
                }
                0..=31 => return Err(CanonicalError),
                _ => self.offset += 1,
            }
        }
    }

    fn digits(&mut self) -> bool {
        let start = self.offset;
        while self.peek().is_ascii_digit() {
            self.offset += 1;
        }
        self.offset != start
    }

    fn number(&mut self) -> Result<Value, CanonicalError> {
        let start = self.offset;
        let negative = self.consume(b'-');
        let digit_start = self.offset;
        if !self.consume(b'0') && !self.digits() {
            return Err(CanonicalError);
        }
        let integer_len = self.offset - digit_start;
        let fraction = self.consume(b'.');
        if fraction && !self.digits() {
            return Err(CanonicalError);
        }
        let exponent = self.consume(b'e') || self.consume(b'E');
        if exponent {
            if !self.consume(b'-') {
                self.consume(b'+');
            }
            if !self.digits() {
                return Err(CanonicalError);
            }
        }
        let token = &self.data[start..self.offset];
        let render = self
            .budget
            .as_ref()
            .is_some_and(|budget| budget.kind == BoundedDocument::Render);
        if self.budget.is_some() && token.len() > 128 {
            return Err(CanonicalError);
        }
        let strict_numbers = self.strict && !render;
        let number = if fraction || exponent {
            let value = token.parse::<f64>().map_err(|_| CanonicalError)?;
            if strict_numbers
                && (!value.is_finite()
                    || (value == 0.0 && negative)
                    || (value.fract() == 0.0 && value.abs() > MAX_SAFE as f64))
            {
                return Err(CanonicalError);
            }
            self.non_finite = !value.is_finite();
            if let Some(budget) = &mut self.budget {
                budget.unrepresentable_number |= self.non_finite;
            }
            JsonNumber::Float(value)
        } else {
            if integer_len > 4300 {
                return Err(CanonicalError);
            }
            match token.parse::<i64>() {
                Ok(value)
                    if !strict_numbers
                        || (value.unsigned_abs() <= MAX_SAFE as u64
                            && !(value == 0 && negative)) =>
                {
                    JsonNumber::Int(value)
                }
                _ if render => {
                    if let Ok(value) = token.parse::<u64>() {
                        return Ok(Value::from(value));
                    }
                    self.budget.as_mut().unwrap().unrepresentable_number = true;
                    return Ok(Value::Null);
                }
                _ if self.strict => return Err(CanonicalError),
                _ => return Ok(Value::Null),
            }
        };
        Ok(match number {
            JsonNumber::Int(value) => Value::Number(value.into()),
            JsonNumber::Float(value) => Number::from_f64(value).map_or(Value::Null, Value::Number),
        })
    }

    fn literal(&mut self, token: &str, value: Value) -> Result<Value, CanonicalError> {
        if !self.data[self.offset..].starts_with(token) {
            return Err(CanonicalError);
        }
        self.offset += token.len();
        Ok(value)
    }

    fn document(mut self) -> Result<ParsedDocument, CanonicalError> {
        let mut frames = Vec::new();
        'values: loop {
            self.space();
            self.token()?;
            self.lone_surrogate = false;
            let column = if let Some(columns) = &mut self.legacy_columns {
                match frames.as_slice() {
                    [Frame::Object(_, key, _)] if key == "dimension" => Some(false),
                    [Frame::Object(_, key, _)] if key == "measure" => {
                        columns.measure = false;
                        None
                    }
                    [Frame::Object(_, outer, _), Frame::Object(_, inner, _)]
                        if outer == "measure" && inner == "column" =>
                    {
                        Some(true)
                    }
                    _ => None,
                }
            } else {
                None
            };
            let mut value = match self.peek() {
                b'[' | b'{' => {
                    if self.budget.is_some() && frames.len() >= 64 {
                        return Err(CanonicalError);
                    }
                    let array = self.consume(b'[');
                    if !array {
                        self.expect(b'{')?;
                    }
                    self.space();
                    if array && self.consume(b']') {
                        Value::Array(Vec::new())
                    } else if !array && self.consume(b'}') {
                        Value::Object(Map::new())
                    } else {
                        let frame = if array {
                            Frame::Array(Vec::new(), None)
                        } else {
                            let key = self.key()?;
                            self.space();
                            self.expect(b':')?;
                            Frame::Object(Map::new(), key, HashMap::new())
                        };
                        frames.push(frame);
                        continue;
                    }
                }
                b'"' => Value::String(self.string()?),
                b'-' | b'0'..=b'9' => self.number()?,
                b't' => self.literal("true", Value::Bool(true))?,
                b'f' => self.literal("false", Value::Bool(false))?,
                b'n' => self.literal("null", Value::Null)?,
                _ => return Err(CanonicalError),
            };
            if let Some(measure) = column {
                let columns = self.legacy_columns.as_mut().unwrap();
                if measure {
                    columns.measure = self.lone_surrogate;
                } else {
                    columns.dimension = self.lone_surrogate;
                }
            }
            let non_finite = std::mem::take(&mut self.non_finite);
            let mut bound = if self.plan && frames.len() > 64 {
                Some(PlanBound::Depth)
            } else if self.plan && non_finite {
                Some(PlanBound::NonFinite)
            } else {
                None
            };
            loop {
                self.space();
                // The legacy pass retains only the root discriminator. The
                // strict pass checks the whole syntax and all key/number
                // rules, retaining one level beyond the structural budget
                // so the dispatcher's ordered complexity walk can reject it.
                let retain = frames.len() <= self.retained_depth;
                let too_deep = self.plan && frames.len() > 65;
                match frames.last_mut() {
                    Some(Frame::Array(values, latest)) => {
                        *latest = bound.or(*latest);
                        if retain {
                            if values.len() == 100_000
                                && self
                                    .budget
                                    .as_ref()
                                    .is_some_and(|budget| budget.kind == BoundedDocument::Mcp)
                            {
                                return Err(CanonicalError);
                            }
                            values.push(value);
                        }
                        if self.consume(b',') {
                            continue 'values;
                        }
                        self.expect(b']')?;
                        bound = if too_deep {
                            Some(PlanBound::Depth)
                        } else {
                            *latest
                        };
                        value = if retain {
                            Value::Array(std::mem::take(values))
                        } else {
                            Value::Null
                        };
                    }
                    Some(Frame::Object(entries, key, bounds)) => {
                        if self.plan && retain {
                            if let Some(bound) = bound {
                                bounds.insert(key.clone(), bound);
                            } else if !bounds.is_empty() {
                                bounds.remove(key.as_str());
                            }
                        }
                        if retain || self.strict {
                            let entry = if retain { value } else { Value::Null };
                            if entries.insert(std::mem::take(key), entry).is_some() && self.strict {
                                return Err(CanonicalError);
                            }
                        }
                        if self.consume(b',') {
                            self.space();
                            *key = self.key()?;
                            self.space();
                            self.expect(b':')?;
                            continue 'values;
                        }
                        self.expect(b'}')?;
                        // Duplicate keys keep their original position but replace their value.
                        bound = if too_deep {
                            Some(PlanBound::Depth)
                        } else if !bounds.is_empty() {
                            entries
                                .keys()
                                .filter_map(|key| bounds.get(key).copied())
                                .next_back()
                        } else {
                            None
                        };
                        value = if retain {
                            Value::Object(std::mem::take(entries))
                        } else {
                            Value::Null
                        };
                    }
                    None if self.offset == self.data.len() => {
                        return Ok(ParsedDocument {
                            value,
                            bound,
                            legacy_columns: self.legacy_columns,
                            unrepresentable_number: self
                                .budget
                                .is_some_and(|budget| budget.unrepresentable_number),
                        });
                    }
                    None => return Err(CanonicalError),
                }
                frames.pop();
            }
        }
    }
}

pub(crate) fn parse(raw: &[u8], strict: bool) -> Result<Value, CanonicalError> {
    parse_to_depth(raw, strict, if strict { 64 } else { 1 })
}

pub(crate) fn parse_to_depth(
    raw: &[u8],
    strict: bool,
    retained_depth: usize,
) -> Result<Value, CanonicalError> {
    parse_document(raw, strict, retained_depth, false, None).map(|parsed| parsed.value)
}

pub(crate) fn parse_render(raw: &[u8]) -> Result<(Value, bool), CanonicalError> {
    parse_bounded_object(raw, BoundedDocument::Render)
}

pub fn read_canonical_value(raw: &[u8]) -> Result<Value, CanonicalError> {
    parse(raw, true)
}

pub fn parse_mcp_message(raw: &[u8]) -> Result<Value, CanonicalError> {
    if raw.len() > 2 * 1024 * 1024 {
        return Err(CanonicalError);
    }
    let (value, _) = parse_bounded_object(raw, BoundedDocument::Mcp)?;
    match &value["id"] {
        Value::Null => {}
        Value::String(id) if id.len() <= 1024 => {}
        Value::Number(id) if id.is_i64() => {}
        _ => return Err(CanonicalError),
    }
    Ok(value)
}

fn parse_bounded_object(
    raw: &[u8],
    kind: BoundedDocument,
) -> Result<(Value, bool), CanonicalError> {
    let data = std::str::from_utf8(raw).map_err(|_| CanonicalError)?;
    let parsed = Parser {
        data,
        offset: 0,
        strict: true,
        retained_depth: 64,
        plan: false,
        budget: Some(DocumentBudget {
            kind,
            tokens: 0,
            string_chars: 0,
            unrepresentable_number: false,
        }),
        non_finite: false,
        lone_surrogate: false,
        legacy_columns: None,
    }
    .document()?;
    parsed
        .value
        .is_object()
        .then_some((parsed.value, parsed.unrepresentable_number))
        .ok_or(CanonicalError)
}

pub(crate) fn parse_plan(raw: &[u8]) -> Result<(Value, Option<PlanBound>), CanonicalError> {
    parse_document(raw, false, 65, true, None).map(|parsed| (parsed.value, parsed.bound))
}

pub(crate) fn parse_legacy_spec(raw: &[u8]) -> Result<(Value, LegacyColumns), CanonicalError> {
    parse_document(raw, false, 8, false, Some(LegacyColumns::default()))
        .map(|parsed| (parsed.value, parsed.legacy_columns.unwrap()))
}

fn parse_document(
    raw: &[u8],
    strict: bool,
    retained_depth: usize,
    plan: bool,
    legacy_columns: Option<LegacyColumns>,
) -> Result<ParsedDocument, CanonicalError> {
    let raw = raw.strip_prefix(b"\xef\xbb\xbf").unwrap_or(raw);
    let data = std::str::from_utf8(raw).map_err(|_| CanonicalError)?;
    Parser {
        data,
        offset: 0,
        strict,
        retained_depth,
        plan,
        budget: None,
        non_finite: false,
        lone_surrogate: false,
        legacy_columns,
    }
    .document()
}

fn digits_and_point(value: f64) -> (String, i32) {
    let mut buffer = ryu::Buffer::new();
    let text = buffer.format_finite(value);
    let (mantissa, exponent) = text.split_once('e').map_or((text, 0), |(body, exponent)| {
        (
            body,
            exponent.parse::<i32>().expect("shortest float exponent"),
        )
    });
    let point = mantissa.find('.').unwrap_or(mantissa.len()) as i32 + exponent;
    let digits = mantissa.replace('.', "");
    let leading = digits.len() - digits.trim_start_matches('0').len();
    let clean = digits.trim_matches('0');
    (clean.to_owned(), point - leading as i32)
}

fn decimal(digits: &str, point: i32) -> String {
    if point <= 0 {
        format!("0.{}{digits}", "0".repeat((-point) as usize))
    } else if point as usize >= digits.len() {
        format!("{digits}{}", "0".repeat(point as usize - digits.len()))
    } else {
        let (whole, fraction) = digits.split_at(point as usize);
        format!("{whole}.{fraction}")
    }
}

fn scientific(digits: &str, exponent: i32, padded: bool) -> String {
    let (head, tail) = digits.split_at(1);
    let mantissa = if tail.is_empty() {
        head.to_owned()
    } else {
        format!("{head}.{tail}")
    };
    let sign = if exponent < 0 { '-' } else { '+' };
    if padded {
        format!("{mantissa}e{sign}{:02}", exponent.abs())
    } else {
        format!("{mantissa}e{sign}{}", exponent.abs())
    }
}

pub fn python_number(number: &Number) -> String {
    if !number.is_f64() {
        return number.to_string();
    }
    let value = number.as_f64().expect("finite JSON number");
    let sign = if value.is_sign_negative() { "-" } else { "" };
    if value == 0.0 {
        return format!("{sign}0.0");
    }
    let (digits, point) = digits_and_point(value.abs());
    let exponent = point - 1;
    let body = if !(-4..16).contains(&exponent) {
        scientific(&digits, exponent, true)
    } else {
        let mut body = decimal(&digits, point);
        if point >= digits.len() as i32 {
            body.push_str(".0");
        }
        body
    };
    format!("{sign}{body}")
}

fn jcs_number(number: &Number) -> Result<String, CanonicalError> {
    if !number.is_f64() {
        return number
            .as_i64()
            .filter(|n| n.unsigned_abs() <= MAX_SAFE as u64)
            .map(|n| n.to_string())
            .ok_or(CanonicalError);
    }
    let value = number.as_f64().ok_or(CanonicalError)?;
    if value == 0.0 {
        return if value.is_sign_negative() {
            Err(CanonicalError)
        } else {
            Ok("0".into())
        };
    }
    if value.fract() == 0.0 && value.abs() > MAX_SAFE as f64 {
        return Err(CanonicalError);
    }
    let sign = if value.is_sign_negative() { "-" } else { "" };
    let (digits, point) = digits_and_point(value.abs());
    let body = if (-5..=21).contains(&point) {
        decimal(&digits, point)
    } else {
        scientific(&digits, point - 1, false)
    };
    Ok(format!("{sign}{body}"))
}

fn serialize(value: &Value, output: &mut Vec<u8>) -> Result<(), CanonicalError> {
    match value {
        Value::Object(entries) => {
            output.push(b'{');
            let mut sorted: Vec<_> = entries.iter().collect();
            sorted.sort_by(|(a, _), (b, _)| a.encode_utf16().cmp(b.encode_utf16()));
            for (index, (key, value)) in sorted.into_iter().enumerate() {
                if index != 0 {
                    output.push(b',');
                }
                serde_json::to_writer(&mut *output, key).map_err(|_| CanonicalError)?;
                output.push(b':');
                serialize(value, output)?;
            }
            output.push(b'}');
        }
        Value::Array(values) => {
            output.push(b'[');
            for (index, value) in values.iter().enumerate() {
                if index != 0 {
                    output.push(b',');
                }
                serialize(value, output)?;
            }
            output.push(b']');
        }
        Value::Number(number) => output.extend_from_slice(jcs_number(number)?.as_bytes()),
        _ => serde_json::to_writer(&mut *output, value).map_err(|_| CanonicalError)?,
    }
    Ok(())
}

pub fn canonical_bytes(value: &Value) -> Result<Vec<u8>, CanonicalError> {
    let mut output = Vec::new();
    serialize(value, &mut output)?;
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_numbers_and_strings() {
        for text in [
            r#"{"\ud83d\ude00":1,"😀":2}"#,
            r#""\ud800""#,
            "-0",
            "-0.0",
            "-1e-999",
            "9007199254740992",
            "9007199254740992.0",
            "NaN",
        ] {
            assert!(parse(text.as_bytes(), true).is_err(), "{text}");
        }
        let value = parse(b"[1,1.0,1e-5,1e-7,0.0]", true).unwrap();
        assert!(value[0].is_i64());
        assert!(value[1].is_f64());
        assert_eq!(canonical_bytes(&value).unwrap(), b"[1,1,0.00001,1e-7,0]");
        assert_eq!(python_number(value[2].as_number().unwrap()), "1e-05");
    }
}
