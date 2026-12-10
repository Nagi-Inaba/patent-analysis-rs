use std::collections::{BTreeMap, HashMap};

use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

use crate::unicode16::lowercase;

pub const CATALOG_SHA256: &str = "1f6fc11abcf7b37753c85e88534c3eacdef0dcff294329f07064369629b6cac2";
const CATALOG_BYTES: &[u8] = include_bytes!("../../../resources/column-alias.v2.json");

/// ECMAScript WhiteSpace and LineTerminator, as used by the Python catalog.
pub fn is_space(character: char) -> bool {
    matches!(character,
        '\u{9}'..='\u{d}' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}'
        | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

fn normalize(value: &str, header: bool) -> String {
    let normalized: String = if header {
        value
            .nfkc()
            .filter(|&character| character != '\u{feff}')
            .collect()
    } else {
        value.nfkc().collect()
    };
    let lowered = lowercase(normalized.trim_matches(is_space));
    if !header {
        return lowered;
    }
    let mut output = String::with_capacity(lowered.len());
    let mut in_space = false;
    for character in lowered.chars() {
        if is_space(character) {
            if !in_space {
                output.push(' ');
            }
            in_space = true;
        } else {
            output.push(character);
            in_space = false;
        }
    }
    output
}

#[derive(Deserialize)]
struct Document {
    catalog_version: String,
    sources: BTreeMap<String, Source>,
    entries: Vec<Entry>,
}

#[derive(Deserialize)]
struct Source {
    support_status: String,
    header_detection: Option<Detection>,
}

#[derive(Deserialize)]
struct Entry {
    sources: Vec<String>,
    header: String,
    role: String,
    normalized_name: String,
    display_label: String,
    identifier_like: bool,
    #[serde(default)]
    allow_numeric_suffix: bool,
    #[serde(skip)]
    active: bool,
}

#[derive(Deserialize)]
struct Detection {
    preamble_prefix: String,
    preamble_host: String,
    header_signature: Vec<String>,
}

pub struct Preamble {
    pub source_id: String,
    host: String,
    signature: Vec<String>,
}

impl Preamble {
    pub fn matches_url(&self, candidate: &str) -> bool {
        let url = candidate
            .trim_matches(is_space)
            .trim_start_matches(|c| c <= ' ')
            .replace(['\t', '\n', '\r'], "");
        let Some((scheme, tail)) = url.split_once("://") else {
            return false;
        };
        if !scheme
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphabetic)
            || !scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b))
        {
            return false;
        }
        let authority = tail.split(['/', '?', '#']).next().unwrap_or("");
        // The pinned policy requires a DNS name. Python rejects brackets with
        // a non-IP host, including brackets elsewhere in that authority.
        if authority.contains(['[', ']']) {
            return false;
        }
        let hostport = authority.rsplit('@').next().unwrap_or("");
        let host = hostport.split(':').next().unwrap_or("");
        if !host.eq_ignore_ascii_case(&self.host) {
            return false;
        }
        if authority.is_ascii() {
            return true;
        }
        let clean: String = authority
            .chars()
            .filter(|c| !"/?#@:".contains(*c))
            .collect();
        let normalized: String = clean.nfkc().collect();
        !normalized.contains(['/', '?', '#', '@', ':'])
    }
}

pub struct Catalog {
    entries: HashMap<String, Entry>,
    preambles: HashMap<String, Preamble>,
}

impl Catalog {
    pub fn load() -> Option<Self> {
        if unicode_normalization::UNICODE_VERSION != (16, 0, 0)
            || format!("{:x}", Sha256::digest(CATALOG_BYTES)) != CATALOG_SHA256
        {
            return None;
        }
        let document: Document = serde_json::from_slice(CATALOG_BYTES).ok()?;
        if document.catalog_version != "2.0.0" || document.entries.len() != 230 {
            return None;
        }
        let mut entries = HashMap::with_capacity(document.entries.len());
        for mut entry in document.entries {
            entry.active = entry.sources.iter().any(|source| {
                document
                    .sources
                    .get(source)
                    .is_some_and(|item| item.support_status == "active")
            });
            if entries
                .insert(normalize(&entry.header, true), entry)
                .is_some()
            {
                return None;
            }
        }
        let preambles = document
            .sources
            .into_iter()
            .filter_map(|(source_id, source)| {
                let policy = source.header_detection?;
                Some((
                    normalize(&policy.preamble_prefix, false),
                    Preamble {
                        source_id,
                        host: normalize(&policy.preamble_host, false),
                        signature: policy
                            .header_signature
                            .iter()
                            .map(|name| normalize(name, true))
                            .collect(),
                    },
                ))
            })
            .collect();
        Some(Self { entries, preambles })
    }

    pub fn preamble(&self, first_cell: &str) -> Option<&Preamble> {
        self.preambles.get(&normalize(first_cell, false))
    }

    pub fn matches_signature(&self, source_id: Option<&str>, header: &[String]) -> bool {
        let Some(source_id) = source_id else {
            return true;
        };
        self.preambles
            .values()
            .find(|policy| policy.source_id == source_id)
            .is_some_and(|policy| {
                policy.signature.len() == header.len()
                    && policy
                        .signature
                        .iter()
                        .zip(header)
                        .all(|(expected, name)| *expected == normalize(name, true))
            })
    }

    fn candidate<'a>(
        &self,
        normalized: &'a str,
    ) -> (&'static str, Option<&Entry>, Option<&'a str>) {
        let direct = self.entries.get(normalized);
        if let Some(entry) = direct.filter(|entry| entry.active) {
            return ("active", Some(entry), None);
        }
        let suffix_match = normalized.rsplit_once('_').filter(|(base, suffix)| {
            !base.is_empty()
                && !base.contains('\n')
                && !suffix.is_empty()
                && suffix.bytes().all(|b| b.is_ascii_digit())
        });
        let base = suffix_match.and_then(|(base, _)| self.entries.get(base));
        if let Some(entry) = base.filter(|entry| entry.active && entry.allow_numeric_suffix) {
            return (
                "active",
                Some(entry),
                suffix_match.map(|(_, suffix)| suffix),
            );
        }
        if direct.is_some_and(|entry| !entry.active) || base.is_some_and(|entry| !entry.active) {
            ("staged", None, None)
        } else {
            ("unmatched", None, None)
        }
    }

    pub fn candidates(&self, header: &[String]) -> Value {
        let mut staged = 0;
        let mut unmatched = 0;
        let candidates: Vec<_> = header
            .iter()
            .enumerate()
            .map(|(index, name)| {
                let normalized = normalize(name, true);
                let (status, entry, suffix) = self.candidate(&normalized);
                staged += usize::from(status == "staged");
                unmatched += usize::from(status == "unmatched");
                json!({
                    "header_ordinal": index,
                    "raw_header": name,
                    "status": status,
                    "role": entry.map(|item| &item.role),
                    "normalized_name": entry.map(|item| &item.normalized_name),
                    "display_label": entry.map(|item| &item.display_label),
                    "numeric_suffix": suffix,
                    "identifier_like": entry.map(|item| item.identifier_like),
                })
            })
            .collect();
        json!({
            "profile": "column-alias.v2",
            "candidates": candidates,
            "warning_counts": { "staged_aliases": staged, "unmatched_headers": unmatched },
        })
    }
}

/// Header bindings retain the analysis role order supplied by the caller.
pub struct RoleMapping(pub Vec<usize>);

impl Catalog {
    pub fn resolve_roles(
        &self,
        header: &[String],
        roles: &[String],
        bindings: &serde_json::Map<String, Value>,
        use_profile: bool,
    ) -> Result<RoleMapping, crate::errors::ResolutionError> {
        use crate::errors::ResolutionError::{Ambiguous, Invalid, Missing, MissingBinding};
        let recognized: Vec<_> = if use_profile {
            header
                .iter()
                .map(|name| {
                    let normalized = normalize(name, true);
                    self.candidate(&normalized)
                        .1
                        .map(|entry| entry.role.as_str())
                })
                .collect()
        } else {
            Vec::new()
        };
        let mut used = std::collections::HashSet::new();
        let mut columns = Vec::with_capacity(roles.len());
        for role in roles {
            let index = if let Some(column) = bindings.get(role).and_then(Value::as_str) {
                let ordinal = header
                    .iter()
                    .position(|name| name == column)
                    .ok_or(Invalid)?;
                if use_profile && recognized[ordinal] != Some(role.as_str()) {
                    return Err(Invalid);
                }
                ordinal
            } else if use_profile {
                let mut matches = recognized
                    .iter()
                    .enumerate()
                    .filter(|(_, found)| **found == Some(role.as_str()));
                let (ordinal, _) = matches.next().ok_or(Missing)?;
                if matches.next().is_some() {
                    return Err(Ambiguous);
                }
                ordinal
            } else {
                return Err(MissingBinding);
            };
            if !used.insert(index) {
                return Err(Invalid);
            }
            columns.push(index);
        }
        Ok(RoleMapping(columns))
    }
}
