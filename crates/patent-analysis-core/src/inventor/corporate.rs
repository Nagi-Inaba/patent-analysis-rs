use std::collections::BTreeMap;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{InspectError, canonical_v2::python_json};

use super::{
    models::{Day, ObservationDate},
    sidecars::Snapshot,
};

pub(super) const MAX_COMPARISONS: usize = 200_000;
const MAX_OUTPUT_BYTES: usize = 200 * 1024;
const MAX_ROWS: usize = 5000;

fn separator_spaces(value: &Value) -> usize {
    match value {
        Value::Object(fields) => {
            fields.len()
                + fields.len().saturating_sub(1)
                + fields.values().map(separator_spaces).sum::<usize>()
        }
        Value::Array(items) => {
            items.len().saturating_sub(1) + items.iter().map(separator_spaces).sum::<usize>()
        }
        _ => 0,
    }
}

fn size(value: &Value) -> usize {
    // Python's default separators add a space to each list/object comma and
    // object colon. Literal punctuation inside JSON strings adds no spaces.
    python_json(value, false, false).len() + separator_spaces(value)
}

pub(super) fn bounded(value: Value) -> Result<Value, InspectError> {
    if size(&value) > MAX_OUTPUT_BYTES {
        return Err(InspectError::Invalid);
    }
    Ok(value)
}

#[derive(Default)]
pub(super) struct RowBudget(usize);

impl RowBudget {
    pub(super) fn spend(&mut self, value: &Value) -> Result<(), InspectError> {
        self.0 += size(value);
        if self.0 > MAX_OUTPUT_BYTES {
            return Err(InspectError::Invalid);
        }
        Ok(())
    }

    pub(super) fn push(&mut self, rows: &mut Vec<Value>, value: Value) -> Result<(), InspectError> {
        if rows.len() >= MAX_ROWS {
            return Err(InspectError::Invalid);
        }
        self.spend(&value)?;
        rows.push(value);
        Ok(())
    }
}

pub(super) fn stable_id(prefix: &str, facts: &Value) -> String {
    let hash = format!("{:x}", Sha256::digest(python_json(facts, false, true)));
    format!("{prefix}{}", &hash[..32])
}

fn temporal_rows(
    snapshot: Option<&Snapshot>,
    entity: &str,
    observed: &ObservationDate,
    table: &str,
) -> Result<Vec<Value>, InspectError> {
    let Some(snapshot) = snapshot else {
        return Ok(Vec::new());
    };
    let (entity_field, id_field) = if table == "groups" {
        ("child_id", "group_id")
    } else {
        ("entity_id", "alias_id")
    };
    let mut result = Vec::new();
    for row in snapshot
        .rows(table)
        .iter()
        .filter(|row| row[entity_field] == entity)
    {
        let first = ObservationDate::parse(row["valid_from"].as_str(), "valid_from")?;
        let last = ObservationDate::parse(row["valid_to"].as_str(), "valid_to")?;
        if first
            .start
            .zip(observed.end)
            .is_some_and(|(start, end)| start > end)
            || last
                .end
                .zip(observed.start)
                .is_some_and(|(end, start)| end < start)
        {
            continue;
        }
        let definite = observed.start.is_some()
            && first.precision == "day"
            && last.precision == "day"
            && first.start <= observed.start
            && observed.end <= last.end;
        let mut item = json!({
            (id_field): row[id_field], (entity_field): entity,
            "source_ids":row["source_ids"], "valid_from":first.json(), "valid_to":last.json(),
            "strength":if definite {"definite"} else {"possible"},
        });
        if table == "groups" {
            item["parent_id"] = row["parent_id"].clone();
            item["relation"] = row["relation"].clone();
            item["controlling"] = json!(row["relation"] != "minority_interest");
            item["uncertainty"] = if definite {
                json!([])
            } else {
                json!(["incomplete_temporal_containment"])
            };
        } else {
            item["raw_alias"] = row["raw_alias"].clone();
            item["display_hint_only"] = json!(true);
        }
        result.push(item);
    }
    let Value::Array(result) = bounded(Value::Array(result))? else {
        unreachable!()
    };
    Ok(result)
}

pub(super) fn relations(
    snapshot: Option<&Snapshot>,
    entity: &str,
    observed: &ObservationDate,
) -> Result<Vec<Value>, InspectError> {
    temporal_rows(snapshot, entity, observed, "groups")
}

pub(super) fn aliases(
    snapshot: Option<&Snapshot>,
    entity: &str,
    observed: &ObservationDate,
) -> Result<Vec<Value>, InspectError> {
    temporal_rows(snapshot, entity, observed, "entity_aliases")
}

pub(super) fn strings(value: &Value) -> impl Iterator<Item = &str> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .map(|value| value.as_str().unwrap())
}

pub(super) fn matches(
    snapshot: Option<&Snapshot>,
    from: &[&str],
    to: &[&str],
    records: &[&str],
    lower: Day,
    upper: Day,
) -> Result<Vec<Value>, InspectError> {
    let Some(snapshot) = snapshot else {
        return Ok(Vec::new());
    };
    let events = snapshot.rows("events");
    if events.is_empty() {
        return Ok(Vec::new());
    }
    let sources = snapshot
        .rows("sources")
        .iter()
        .map(|row| {
            (
                row["source_id"].as_str().unwrap(),
                row["kind"].as_str().unwrap(),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let mut result = Vec::new();
    for row in events {
        let intersects = |field: &str, expected: &[&str]| {
            strings(&row[field]).any(|value| expected.contains(&value))
        };
        if !intersects("entity_ids", from) || !intersects("entity_ids", to) {
            continue;
        }
        let effective = ObservationDate::parse(row["effective_date"].as_str(), "effective")?;
        if effective.start.is_some_and(|start| start > upper)
            || effective.end.is_some_and(|end| end < lower)
        {
            continue;
        }
        let scoped = intersects("record_ids", records);
        let kind = row["type"].as_str().unwrap();
        let completed = row["status"] == "completed";
        let supported = completed
            && (row["scope"] == "whole_entity"
                && (row["record_ids"].as_array().unwrap().is_empty() || scoped)
                && matches!(kind, "acquisition" | "merger")
                || row["scope"] == "partial_business"
                    && scoped
                    && matches!(kind, "acquisition" | "merger" | "business_transfer"));
        let confirmed = completed
            && strings(&row["source_ids"])
                .any(|source| sources.get(source) == Some(&"corporate_record"));
        let mut uncertainty = vec!["date_overlap_not_temporal_proof"];
        if effective.start.is_none() {
            uncertainty.push("effective_date_missing");
        }
        if !scoped {
            uncertainty.push("record_scope_not_matched");
        }
        result.push(json!({
            "event_id":row["event_id"], "type":kind, "status":row["status"], "scope":row["scope"],
            "entity_ids":row["entity_ids"], "record_ids":row["record_ids"], "source_ids":row["source_ids"],
            "announcement_date":ObservationDate::parse(row["announcement_date"].as_str(),"announcement")?.json(),
            "effective_date":effective.json(), "strength":"possible",
            "corporate_status":if confirmed {"confirmed"} else {"unknown"},
            "organizational_transfer_support":supported, "employment_confirmation":false,
            "uncertainty":uncertainty,
        }));
    }
    let Value::Array(result) = bounded(Value::Array(result))? else {
        unreachable!()
    };
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_counts_python_default_separator_spaces() {
        let item = json!({"k":[1,2],"dot":"a,b:c"});
        assert_eq!(size(&item), r#"{"k": [1, 2], "dot": "a,b:c"}"#.len());
        let at_limit = json!(["a".repeat(MAX_OUTPUT_BYTES - 4)]);
        assert!(bounded(at_limit).is_ok());
        assert!(bounded(json!(["a".repeat(MAX_OUTPUT_BYTES - 3)])).is_err());
    }
}
