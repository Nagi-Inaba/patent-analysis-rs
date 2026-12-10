use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};
use unicode_normalization::UnicodeNormalization;

use crate::{InspectError, unicode16::trim};

pub(crate) type PersonKey = (&'static str, String);
const MAX_IDENTITIES: usize = 1000;

pub(crate) fn text_ok(value: &str, empty: bool) -> bool {
    (empty || !value.is_empty())
        && value.chars().count() <= 2048
        && !value.bytes().any(|byte| byte < 32)
}

pub(crate) fn name_key(value: &str) -> Result<String, InspectError> {
    if !text_ok(value, true) {
        return Err(InspectError::Invalid);
    }
    let normalized = value.nfkc().collect::<String>();
    Ok(trim(&normalized).to_owned())
}

pub(crate) fn token(key: &PersonKey) -> String {
    super::numeric::person_token(key.0, &key.1)
}

pub(crate) fn eligible(key: &PersonKey) -> bool {
    matches!(key.0, "id" | "name")
}

pub(crate) struct Alias {
    pub kind: &'static str,
    pub raw: String,
    pub inventor_id: String,
    pub display: String,
    pub sources: Vec<String>,
    pub confirmed: bool,
}

pub(crate) struct Identity {
    pub key: PersonKey,
    pub raw_id: Option<String>,
    pub display: String,
    pub status: &'static str,
    pub candidates: Vec<String>,
    pub sources: Vec<String>,
    pub caveats: Vec<&'static str>,
}

#[derive(Default)]
pub(crate) struct Resolver(BTreeMap<PersonKey, Vec<Alias>>);

impl Resolver {
    pub fn new(aliases: Vec<Alias>) -> Result<Self, InspectError> {
        if aliases.len() > 5000 {
            return Err(InspectError::Invalid);
        }
        let mut grouped = BTreeMap::<PersonKey, Vec<Alias>>::new();
        let mut labels = BTreeMap::new();
        let mut seen = BTreeSet::new();
        for alias in aliases {
            let value = if alias.kind == "name" {
                name_key(&alias.raw)?
            } else {
                alias.raw.clone()
            };
            if !["id", "name"].contains(&alias.kind)
                || value.is_empty()
                || [&alias.raw, &alias.inventor_id, &alias.display]
                    .iter()
                    .any(|text| !text_ok(text, false))
                || alias.sources.is_empty()
                || alias.sources.len() > 64
                || alias.sources.iter().collect::<BTreeSet<_>>().len() != alias.sources.len()
                || alias.sources.iter().any(|source| !text_ok(source, false))
                || !seen.insert((alias.kind, value.clone(), alias.inventor_id.clone()))
            {
                return Err(InspectError::Invalid);
            }
            if labels
                .entry(alias.inventor_id.clone())
                .or_insert_with(|| alias.display.clone())
                != &alias.display
            {
                return Err(InspectError::Invalid);
            }
            grouped.entry((alias.kind, value)).or_default().push(alias);
        }
        if labels.len() > MAX_IDENTITIES
            || labels.keys().any(|id| {
                grouped
                    .get(&("id", id.clone()))
                    .is_some_and(|rows| rows.iter().any(|row| row.inventor_id != *id))
            })
        {
            return Err(InspectError::Invalid);
        }
        for rows in grouped.values_mut() {
            if rows.len() != 1 && rows.iter().any(|alias| alias.confirmed) {
                return Err(InspectError::Invalid);
            }
            rows.sort_by(|a, b| a.inventor_id.cmp(&b.inventor_id));
        }
        Ok(Self(grouped))
    }

    pub fn resolve(
        &self,
        raw_id: Option<&str>,
        raw_name: Option<&str>,
    ) -> Result<Option<Identity>, InspectError> {
        if raw_id.is_some_and(|id| !text_ok(id, true)) {
            return Err(InspectError::Invalid);
        }
        let label = name_key(raw_name.unwrap_or_default())?;
        let id = raw_id.filter(|id| !id.is_empty());
        if id.is_none() && label.is_empty() {
            return Ok(None);
        }
        let (kind, value) = id.map_or_else(|| ("name", label.clone()), |id| ("id", id.to_owned()));
        let rows = self
            .0
            .get(&(kind, value.clone()))
            .map_or(&[][..], Vec::as_slice);
        let sources = rows
            .iter()
            .flat_map(|row| row.sources.iter().cloned())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let (key, display, status, candidates, caveats) = match rows {
            [alias] if alias.confirmed => (
                ("id", alias.inventor_id.clone()),
                alias.display.clone(),
                "curated_mapping",
                Vec::new(),
                Vec::new(),
            ),
            [] if id.is_some() => (
                ("id", value.clone()),
                if label.is_empty() { value } else { label },
                "provided_id",
                Vec::new(),
                Vec::new(),
            ),
            [] => (
                ("name", label.clone()),
                label,
                "normalized_name_only",
                Vec::new(),
                vec!["name_match_is_not_person_confirmation"],
            ),
            found => (
                (
                    if id.is_some() {
                        "ambiguous_id"
                    } else {
                        "ambiguous_name"
                    },
                    value.clone(),
                ),
                value,
                "ambiguous",
                found.iter().map(|row| row.inventor_id.clone()).collect(),
                vec!["unresolved_alias_not_confirmed"],
            ),
        };
        if !text_ok(&display, false) || candidates.len() > 64 || sources.len() > 64 {
            return Err(InspectError::Invalid);
        }
        Ok(Some(Identity {
            key,
            raw_id: raw_id.map(str::to_owned),
            display,
            status,
            candidates,
            sources,
            caveats,
        }))
    }
}

pub(crate) fn person_json(key: &PersonKey, identities: &[&Identity]) -> Value {
    json!({
        "person_key": key,
        "person_token": token(key),
        "inventor_id": (key.0 == "id").then_some(&key.1),
        "display_name": identities.iter().map(|item| &item.display).min().unwrap(),
        "identity_status": identities.iter().map(|item| item.status).collect::<BTreeSet<_>>(),
        "caveats": identities.iter().flat_map(|item| item.caveats.iter()).collect::<BTreeSet<_>>(),
        "candidate_ids": identities.iter().flat_map(|item| &item.candidates).collect::<BTreeSet<_>>(),
        "source_ids": identities.iter().flat_map(|item| &item.sources).collect::<BTreeSet<_>>(),
    })
}
