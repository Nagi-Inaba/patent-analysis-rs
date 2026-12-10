use std::collections::HashSet;

use serde_json::{Map, Value};

use crate::{InspectError, canonical_v2, catalog::is_space};

pub(crate) const MAX_BYTES: u64 = 32 * 1024 * 1024;
const MAX_DEPTH: usize = 64;
const MAX_CELL: usize = 1_000_000;

fn scalar(value: Value) -> Result<String, InspectError> {
    match value {
        Value::Null => Ok(String::new()),
        Value::String(s) => Ok(s),
        Value::Bool(_) | Value::Number(_) => canonical_v2::canonical_bytes(&value)
            .map(|bytes| String::from_utf8(bytes).expect("canonical JSON is UTF-8"))
            .map_err(|_| InspectError::Invalid),
        _ => Err(InspectError::Invalid),
    }
}

fn flatten(
    name: String,
    value: Value,
    depth: usize,
    record: &mut Map<String, Value>,
    native_arrays: &[String],
) -> Result<(), InspectError> {
    if depth > MAX_DEPTH || name.is_empty() {
        return Err(InspectError::Invalid);
    }
    let cell = match value {
        Value::Object(object) if !object.is_empty() => {
            for (key, child) in object {
                if key.is_empty() {
                    return Err(InspectError::Invalid);
                }
                flatten(
                    format!("{name}.{key}"),
                    child,
                    depth + 1,
                    record,
                    native_arrays,
                )?;
            }
            return Ok(());
        }
        Value::Object(_) => "{}".to_owned(),
        Value::Array(items) if native_arrays.contains(&name) => {
            if items.len() > 64 || !items.iter().all(Value::is_string) {
                return Err(InspectError::Invalid);
            }
            let bytes = canonical_v2::canonical_bytes(&Value::Array(items))
                .map_err(|_| InspectError::Invalid)?;
            let text = String::from_utf8(bytes).expect("canonical JSON is UTF-8");
            if text.chars().count() > MAX_CELL {
                return Err(InspectError::Invalid);
            }
            text
        }
        Value::Array(items) => {
            let mut text = String::new();
            let mut chars = 0;
            for (index, item) in items.into_iter().enumerate() {
                let item = scalar(item)?;
                chars += item.chars().count() + usize::from(index > 0);
                if chars > MAX_CELL {
                    return Err(InspectError::DatasetBytes);
                }
                if index > 0 {
                    text.push('|');
                }
                text.push_str(&item);
            }
            text
        }
        _ => scalar(value)?,
    };
    if record.contains_key(&name) {
        return Err(InspectError::Invalid);
    }
    if cell.chars().count() > MAX_CELL {
        return Err(InspectError::DatasetBytes);
    }
    record.insert(name, Value::String(cell));
    Ok(())
}

pub(crate) fn parse(
    raw: &[u8],
    native_arrays: &[String],
) -> Result<(Vec<String>, Vec<Vec<String>>), InspectError> {
    if native_arrays.len() > 64
        || native_arrays
            .iter()
            .any(|name| name.is_empty() || name.chars().count() > 16_384)
    {
        return Err(InspectError::Invalid);
    }
    let document = canonical_v2::parse_to_depth(raw, true, MAX_DEPTH + 3)
        .map_err(|_| InspectError::Invalid)?;
    let records = match document {
        Value::Array(records) => records,
        value => vec![value],
    };
    if records.is_empty() || records.len() > 100_000 {
        return Err(InspectError::Header);
    }
    if !records.iter().all(Value::is_object) {
        return Err(InspectError::Invalid);
    }
    let mut header = Vec::new();
    let mut seen = HashSet::new();
    let mut flattened = Vec::with_capacity(records.len());
    for record in records {
        let Value::Object(record) = record else {
            unreachable!()
        };
        let mut row = Map::new();
        for (key, value) in record {
            flatten(key, value, 1, &mut row, native_arrays)?;
        }
        if row.is_empty() {
            return Err(InspectError::Header);
        }
        for name in row.keys() {
            if seen.insert(name.clone()) {
                header.push(name.clone());
                if header.len() > 1_000 {
                    return Err(InspectError::Header);
                }
            }
        }
        flattened.push(row);
        if header.len() * (flattened.len() + 1) > 2_000_000 {
            return Err(InspectError::DatasetBytes);
        }
    }
    if header
        .iter()
        .any(|name| name.trim_matches(is_space).is_empty() || name.chars().count() > MAX_CELL)
    {
        return Err(InspectError::Header);
    }
    let rows = flattened
        .into_iter()
        .map(|mut row| {
            header
                .iter()
                .map(|name| match row.swap_remove(name) {
                    Some(Value::String(cell)) => cell,
                    _ => String::new(),
                })
                .collect()
        })
        .collect();
    Ok((header, rows))
}
