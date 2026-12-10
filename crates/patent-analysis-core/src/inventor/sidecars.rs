use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
};

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::{
    InspectError, access, canonical_v2,
    contracts::{native_schema, schemas},
    dataset,
};

use super::{
    identity::{Alias, Resolver, name_key, text_ok},
    models::{Day, Observation, ObservationDate},
};

pub(crate) const TABLES: [(&str, &str); 9] = [
    ("sources", "source_id"),
    ("identities", "alias_id"),
    ("entities", "entity_id"),
    ("entity_aliases", "alias_id"),
    ("groups", "group_id"),
    ("events", "event_id"),
    ("personal_evidence", "evidence_id"),
    ("reviews", "review_id"),
    ("citations", "citation_id"),
];
const MAX_BYTES: u64 = 1024 * 1024;
const SCHEMA: &str = "inventor-sidecar-v1.schema.json";

fn array_field(key: &str) -> bool {
    matches!(
        key,
        "source_ids" | "entity_ids" | "record_ids" | "evidence_ids" | "event_ids" | "citing_ids"
    )
}

fn date_kind(key: &str) -> Option<&'static str> {
    Some(match key {
        "checked_date" | "reviewed_date" => "checked",
        "valid_from" => "valid_from",
        "valid_to" => "valid_to",
        "announcement_date" => "announcement",
        "effective_date" => "effective",
        "snapshot_date" => "citation_snapshot",
        _ => return None,
    })
}

pub(crate) fn relative(path: &str) -> Result<&str, InspectError> {
    if path.is_empty() || path.starts_with(['/', '\\']) || path.contains(['\0', ':']) {
        return Err(InspectError::Access);
    }
    for component in path
        .split(['/', '\\'])
        .filter(|part| !part.is_empty() && *part != ".")
    {
        let base = component
            .split('.')
            .next()
            .unwrap()
            .trim_end_matches(' ')
            .to_ascii_uppercase();
        let port = base
            .strip_prefix("COM")
            .or_else(|| base.strip_prefix("LPT"));
        if component == ".."
            || component.ends_with([' ', '.'])
            || component
                .chars()
                .any(|c| c < ' ' || matches!(c, '*' | '?' | '"' | '<' | '>' | '|'))
            || matches!(
                base.as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
            )
            || port.is_some_and(|part| {
                matches!(
                    part,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        {
            return Err(InspectError::Access);
        }
    }
    Ok(path)
}

fn structure(document: &Value) -> Result<(), InspectError> {
    let mut stack = vec![(document, 1)];
    let mut count = 0;
    while let Some((value, depth)) = stack.pop() {
        count += 1;
        if depth > 12 || count > 100_000 {
            return Err(InspectError::Invalid);
        }
        match value {
            Value::Array(values) => stack.extend(values.iter().map(|value| (value, depth + 1))),
            Value::Object(values) => stack.extend(values.values().map(|value| (value, depth + 1))),
            _ => {}
        }
    }
    Ok(())
}

fn parse(raw: &[u8], bom: bool) -> Result<Value, InspectError> {
    if !bom && raw.starts_with(b"\xef\xbb\xbf") {
        return Err(InspectError::Invalid);
    }
    let value = canonical_v2::parse_to_depth(raw, true, 13).map_err(|_| InspectError::Invalid)?;
    structure(&value)?;
    Ok(value)
}

pub(crate) fn string_array(raw: &str) -> Result<Vec<String>, InspectError> {
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    if raw.as_bytes().starts_with(b"\xef\xbb\xbf") {
        return Err(InspectError::Invalid);
    }
    let value =
        canonical_v2::parse_to_depth(raw.as_bytes(), true, 3).map_err(|_| InspectError::Invalid)?;
    let Value::Array(items) = value else {
        return Err(InspectError::Invalid);
    };
    if items.len() > 64 {
        return Err(InspectError::Invalid);
    }
    items
        .into_iter()
        .map(|item| match item {
            Value::String(text) if text_ok(&text, false) => Ok(text),
            _ => Err(InspectError::Invalid),
        })
        .collect()
}

pub(crate) struct Snapshot {
    tables: Value,
    pub receipts: Vec<Value>,
}

impl Snapshot {
    pub fn rows(&self, table: &str) -> &[Value] {
        self.tables[table].as_array().unwrap()
    }

    pub fn resolver(&self) -> Result<Resolver, InspectError> {
        let aliases = self
            .rows("identities")
            .iter()
            .map(|row| Alias {
                kind: if row["kind"] == "id" { "id" } else { "name" },
                raw: row["raw_alias"].as_str().unwrap().to_owned(),
                inventor_id: row["inventor_id"].as_str().unwrap().to_owned(),
                display: row["display_name"].as_str().unwrap().to_owned(),
                sources: strings(&row["source_ids"]).map(str::to_owned).collect(),
                confirmed: row["status"] == "confirmed",
            })
            .collect();
        Resolver::new(aliases)
    }

    pub fn validate_observations<'a>(
        &self,
        observations: impl IntoIterator<Item = &'a Observation>,
        inventor_ids: &BTreeSet<String>,
    ) -> Result<(), InspectError> {
        let sources = keys(self.rows("sources"), "source_id");
        let entities = keys(self.rows("entities"), "entity_id");
        let mut people = keys(self.rows("identities"), "inventor_id");
        people.extend(inventor_ids.iter().map(String::as_str));
        for row in observations {
            if row
                .source_ids
                .iter()
                .any(|id| !sources.contains(id.as_str()))
                || row
                    .applicant_ids
                    .iter()
                    .any(|id| !entities.contains(id.as_str()))
                || row.inventors.iter().any(|person| {
                    person
                        .sources
                        .iter()
                        .any(|id| !sources.contains(id.as_str()))
                        || (person.key.0 == "id" && !people.contains(person.key.1.as_str()))
                })
            {
                return Err(InspectError::Invalid);
            }
        }
        Ok(())
    }
}

fn strings(value: &Value) -> impl Iterator<Item = &str> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .map(|value| value.as_str().unwrap())
}

fn keys<'a>(rows: &'a [Value], key: &str) -> BTreeSet<&'a str> {
    rows.iter().map(|row| row[key].as_str().unwrap()).collect()
}

fn interval(row: &Value) -> Result<(Day, Day), InspectError> {
    let start = ObservationDate::parse(row["valid_from"].as_str(), "valid_from")?
        .start
        .unwrap_or(Day {
            year: 1,
            month: 1,
            day: 1,
        });
    let end = ObservationDate::parse(row["valid_to"].as_str(), "valid_to")?
        .end
        .unwrap_or(Day {
            year: 9999,
            month: 12,
            day: 31,
        });
    if start > end {
        return Err(InspectError::Invalid);
    }
    Ok((start, end))
}

fn chains(links: &BTreeMap<&str, &str>) -> Result<(), InspectError> {
    let mut finished = BTreeSet::new();
    for &origin in links.keys() {
        let mut chain = BTreeSet::new();
        let mut prior = origin;
        while let Some(&next) = links.get(prior) {
            if finished.contains(prior) {
                break;
            }
            if !chain.insert(prior) {
                return Err(InspectError::Invalid);
            }
            prior = next;
        }
        finished.extend(chain);
    }
    Ok(())
}

fn history(snapshot: &Snapshot) -> Result<(), InspectError> {
    let groups = snapshot.rows("groups");
    let aliases = snapshot.rows("entity_aliases");
    if groups.len().pow(2) + aliases.len().pow(2) > 200_000 {
        return Err(InspectError::Invalid);
    }
    let mut controlling = Vec::new();
    let mut start_days = BTreeSet::new();
    for row in groups {
        let bounds = interval(row)?;
        if row["child_id"] == row["parent_id"] {
            return Err(InspectError::Invalid);
        }
        if row["relation"] != "minority_interest" {
            controlling.push((row, bounds));
            start_days.insert(bounds.0);
        }
    }
    let mut by_alias = BTreeMap::<String, Vec<(Day, Day)>>::new();
    for row in aliases {
        let bounds = interval(row)?;
        let name = name_key(row["raw_alias"].as_str().unwrap())?;
        if name.is_empty() {
            return Err(InspectError::Invalid);
        }
        let seen = by_alias.entry(name).or_default();
        if seen
            .iter()
            .any(|&(start, end)| bounds.0.max(start) <= bounds.1.min(end))
        {
            return Err(InspectError::Invalid);
        }
        seen.push(bounds);
    }
    for day in start_days {
        let mut links = BTreeMap::new();
        for &(row, (start, end)) in &controlling {
            if start <= day
                && day <= end
                && links
                    .insert(
                        row["child_id"].as_str().unwrap(),
                        row["parent_id"].as_str().unwrap(),
                    )
                    .is_some()
            {
                return Err(InspectError::Invalid);
            }
        }
        chains(&links)?;
    }
    let mut evidence = BTreeMap::new();
    for row in snapshot.rows("personal_evidence") {
        interval(row)?;
        if row["from_entity_id"].is_null() && row["to_entity_id"].is_null() {
            return Err(InspectError::Invalid);
        }
        evidence.insert(row["evidence_id"].as_str().unwrap(), row);
    }
    let reviews = snapshot
        .rows("reviews")
        .iter()
        .map(|row| (row["review_id"].as_str().unwrap(), row))
        .collect::<BTreeMap<_, _>>();
    let mut links = BTreeMap::new();
    for (&key, row) in &reviews {
        if strings(&row["evidence_ids"]).any(|id| evidence[id]["inventor_id"] != row["inventor_id"])
        {
            return Err(InspectError::Invalid);
        }
        if let Some(prior) = row["supersedes_review_id"].as_str() {
            let other = reviews[prior];
            if other["inventor_id"] != row["inventor_id"] || other["claim"] != row["claim"] {
                return Err(InspectError::Invalid);
            }
            links.insert(key, prior);
        }
    }
    chains(&links)
}

fn verify(
    snapshot: &Snapshot,
    inventors: &BTreeSet<String>,
    records: &BTreeSet<String>,
) -> Result<(), InspectError> {
    let mut total = 0;
    let mut ids = BTreeMap::new();
    for (table, key) in TABLES {
        let rows = snapshot.rows(table);
        total += rows.len();
        let set = keys(rows, key);
        if set.len() != rows.len() {
            return Err(InspectError::Invalid);
        }
        ids.insert(table, set);
    }
    let mut people = keys(snapshot.rows("identities"), "inventor_id");
    people.extend(inventors.iter().map(String::as_str));
    if total > 5000 || people.len() > 1000 || ids["entities"].len() > 1000 {
        return Err(InspectError::Invalid);
    }
    for (table, _) in TABLES {
        for row in snapshot.rows(table) {
            for (key, value) in row.as_object().unwrap() {
                if value.as_str().is_some_and(|text| !text_ok(text, false))
                    || (value.is_array() && strings(value).any(|text| !text_ok(text, false)))
                {
                    return Err(InspectError::Invalid);
                }
                if let Some(kind) = date_kind(key) {
                    ObservationDate::parse(value.as_str(), kind)?;
                }
                let valid = match key.as_str() {
                    "source_ids" => strings(value).all(|id| ids["sources"].contains(id)),
                    "entity_ids" => strings(value).all(|id| ids["entities"].contains(id)),
                    "record_ids" => strings(value).all(|id| records.contains(id)),
                    "evidence_ids" => {
                        strings(value).all(|id| ids["personal_evidence"].contains(id))
                    }
                    "event_ids" => strings(value).all(|id| ids["events"].contains(id)),
                    "entity_id" | "child_id" | "parent_id" | "from_entity_id" | "to_entity_id" => {
                        value.as_str().is_none_or(|id| ids["entities"].contains(id))
                    }
                    "inventor_id" => value.as_str().is_none_or(|id| people.contains(id)),
                    "record_id" => value.as_str().is_none_or(|id| records.contains(id)),
                    "supersedes_review_id" => {
                        value.as_str().is_none_or(|id| ids["reviews"].contains(id))
                    }
                    _ => true,
                };
                if !valid {
                    return Err(InspectError::Invalid);
                }
            }
            if table == "citations"
                && ((!row["count"].is_null() && !row["count"].is_i64())
                    || row["citing_ids"]
                        .as_array()
                        .is_some_and(|values| row["count"].as_u64() != Some(values.len() as u64)))
            {
                return Err(InspectError::Invalid);
            }
        }
    }
    snapshot.resolver()?;
    history(snapshot)
}

fn csv_rows(raw: &[u8], definition: &Value) -> Result<Vec<Value>, InspectError> {
    let (header, rows) = dataset::sidecar_rows(raw)?;
    let properties = definition["items"]["properties"].as_object().unwrap();
    if header.len() != properties.len()
        || !header.iter().all(|name| properties.contains_key(name))
        || rows.len() > 5000
    {
        return Err(InspectError::Invalid);
    }
    rows.into_iter()
        .map(|row| {
            let mut record = Map::new();
            for (key, value) in header.iter().zip(row) {
                if value.chars().count() > 16_384 {
                    return Err(InspectError::Invalid);
                }
                let converted = if array_field(key) {
                    if value.is_empty() {
                        if key != "citing_ids" {
                            return Err(InspectError::Invalid);
                        }
                        Value::Null
                    } else {
                        json!(string_array(&value)?)
                    }
                } else if key == "count" && !value.is_empty() {
                    parse(value.as_bytes(), false)?
                } else if value.is_empty()
                    && (key == "count"
                        || date_kind(key).is_some()
                        || properties[key]["$ref"] == "#/$defs/nullable_text")
                {
                    Value::Null
                } else {
                    Value::String(value)
                };
                record.insert(key.clone(), converted);
            }
            Ok(Value::Object(record))
        })
        .collect()
}

fn receipt(table: &str, format: &str, raw: &[u8]) -> Value {
    json!({"table":table,"format":format,"schema_version":"1.0.0","byte_size":raw.len(),
        "sha256":format!("{:x}",Sha256::digest(raw))})
}

pub(crate) fn approve_paths(aux: &Value) -> Result<(), InspectError> {
    if aux["format"] == "json" {
        relative(aux["path"].as_str().unwrap())?;
    } else {
        for (table, _) in TABLES {
            relative(aux["tables"][table].as_str().unwrap())?;
        }
    }
    Ok(())
}

pub(crate) fn read(
    aux: &Value,
    root: &OsStr,
    inventors: &BTreeSet<String>,
    records: &BTreeSet<String>,
) -> Result<Snapshot, InspectError> {
    let mut receipts = Vec::new();
    let mut document = if aux["format"] == "json" {
        let raw = access::read_verified_bytes(
            OsStr::new(aux["path"].as_str().unwrap()),
            root,
            MAX_BYTES,
        )?;
        let document = parse(&raw, true)?;
        receipts.push(receipt("bundle", "json", &raw));
        document
    } else {
        let schema = schemas::public_schema(SCHEMA).unwrap();
        let mut tables = Map::new();
        let mut remaining = MAX_BYTES;
        for (table, _) in TABLES {
            let source = aux["tables"][table].as_str().unwrap();
            let raw = access::read_verified_bytes(OsStr::new(source), root, remaining)?;
            remaining -= raw.len() as u64;
            tables.insert(
                table.to_owned(),
                Value::Array(csv_rows(&raw, &schema["$defs"][table])?),
            );
            receipts.push(receipt(table, "csv", &raw));
        }
        json!({"version":"1.0.0","tables":tables})
    };
    structure(&document)?;
    if !native_schema::valid(SCHEMA, &document) {
        return Err(InspectError::Invalid);
    }
    let tables = document["tables"].take();
    let mut snapshot = Snapshot { tables, receipts };
    verify(&snapshot, inventors, records)?;
    for (table, key) in TABLES {
        let rows = snapshot.tables[table].as_array_mut().unwrap();
        rows.sort_by(|a, b| a[key].as_str().cmp(&b[key].as_str()));
        for row in rows {
            for (name, value) in row.as_object_mut().unwrap() {
                if array_field(name)
                    && let Some(values) = value.as_array_mut()
                {
                    values.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
                }
            }
        }
    }
    Ok(snapshot)
}
