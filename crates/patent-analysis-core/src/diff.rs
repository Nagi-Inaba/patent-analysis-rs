use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    fmt::Write,
};

use serde_json::{Value, json};

use crate::{
    InspectError,
    access::VerifiedDirectory,
    dataset::{self, Dataset, SnapshotLimit},
    unicode16::trim,
};

const MAX_KEYS: usize = 1_000;
const MAX_TRANSITIONS: usize = 10_000;
const MAX_RESULT_TEXT: usize = 12 * 1024 * 1024;

#[derive(Default)]
struct ResultLimit(usize);

impl ResultLimit {
    fn add(&mut self, text: &str) -> Result<(), InspectError> {
        self.0 += crate::canonical_v2::python_string_size(text) + 128;
        if self.0 > MAX_RESULT_TEXT {
            Err(InspectError::Cells)
        } else {
            Ok(())
        }
    }
}

pub struct Options<'a> {
    pub key: &'a str,
    pub applicant: Option<&'a str>,
    pub class: Option<&'a str>,
    pub status: Option<&'a str>,
    pub top_n: usize,
}

struct Snapshot<'a> {
    records: BTreeMap<&'a str, &'a [String]>,
    empty: usize,
    duplicate: usize,
}

fn column(header: &[String], name: &str) -> Result<usize, InspectError> {
    header
        .iter()
        .position(|field| field == name)
        .ok_or(InspectError::Header)
}

impl<'a> Snapshot<'a> {
    fn new(data: &'a Dataset, key: &str) -> Result<Self, InspectError> {
        let index = column(&data.header, key)?;
        let mut records = BTreeMap::new();
        let mut empty = 0;
        let mut duplicate = 0;
        for row in &data.rows {
            let key = &row[index];
            if trim(key).is_empty() {
                empty += 1;
            } else if let std::collections::btree_map::Entry::Vacant(entry) =
                records.entry(key.as_str())
            {
                entry.insert(row.as_slice());
            } else {
                duplicate += 1;
            }
        }
        Ok(Self {
            records,
            empty,
            duplicate,
        })
    }

    fn counts(&self, column: usize) -> Result<BTreeMap<&str, usize>, InspectError> {
        let mut counts = BTreeMap::new();
        let mut total = 0;
        for row in self.records.values() {
            let mut set = BTreeSet::new();
            for (index, value) in row[column]
                .split([';', '|'])
                .map(trim)
                .filter(|value| !value.is_empty())
                .enumerate()
            {
                if index >= 1_000 {
                    return Err(InspectError::Cells);
                }
                set.insert(value);
            }
            total += set.len();
            if total > crate::csv_v2::MAX_CELLS {
                return Err(InspectError::Cells);
            }
            for value in set {
                *counts.entry(value).or_default() += 1;
            }
        }
        Ok(counts)
    }

    fn summary(&self, relative: &std::path::Path, data: &Dataset) -> Result<Value, InspectError> {
        Ok(json!({
            "path": dataset::relative_name(relative)?,
            "sha256": data.content_sha256,
            "row_count": data.rows.len(),
            "unique_keys": self.records.len(),
            "empty_key_rows": self.empty,
            "duplicate_key_rows": self.duplicate,
        }))
    }
}

struct Changes {
    added: Vec<Value>,
    removed: Vec<Value>,
    increases: Vec<Value>,
    decreases: Vec<Value>,
}

fn changes(
    left: BTreeMap<&str, usize>,
    right: BTreeMap<&str, usize>,
    top: usize,
    entrants: bool,
    limit: &mut ResultLimit,
) -> Result<Changes, InspectError> {
    let labels = left
        .keys()
        .chain(right.keys())
        .copied()
        .collect::<BTreeSet<_>>();
    let mut items = Changes {
        added: Vec::new(),
        removed: Vec::new(),
        increases: Vec::new(),
        decreases: Vec::new(),
    };
    let mut up = Vec::new();
    let mut down = Vec::new();
    for label in labels {
        let from = left.get(label).copied().unwrap_or(0);
        let to = right.get(label).copied().unwrap_or(0);
        let delta = to as i64 - from as i64;
        if delta == 0 {
            continue;
        }
        let change = (delta, label, from, to);
        if delta > 0 {
            up.push(change);
        } else {
            down.push(change);
        }
        if entrants && from == 0 {
            limit.add(label)?;
            items
                .added
                .push(json!({"label": label, "current_count": to}));
        }
        if entrants && to == 0 {
            limit.add(label)?;
            items
                .removed
                .push(json!({"label": label, "baseline_count": from}));
        }
    }
    up.sort_unstable_by_key(|item| (Reverse(item.0), item.1));
    down.sort_unstable_by_key(|item| (item.0, item.1));
    let mut rows = |sorted: Vec<(i64, &str, usize, usize)>| {
        sorted
            .into_iter()
            .take(top)
            .map(|(delta, label, from, to)| {
                limit.add(label)?;
                Ok(
                    json!({"label": label, "baseline_count": from, "current_count": to,
                "delta": delta, "change_rate": (from != 0).then(|| delta as f64 / from as f64)}),
                )
            })
            .collect::<Result<_, InspectError>>()
    };
    items.increases = rows(up)?;
    items.decreases = rows(down)?;
    Ok(items)
}

pub fn compare(
    baseline: &OsStr,
    current: &OsStr,
    root: &OsStr,
    options: Options<'_>,
) -> Result<Value, InspectError> {
    if !(1..=1000).contains(&options.top_n) {
        return Err(InspectError::Invalid);
    }
    let root = VerifiedDirectory::open(root)?;
    let mut limits = SnapshotLimit::default();
    let (left_path, left) = limits.read(baseline, &root)?;
    let (right_path, right) = limits.read(current, &root)?;
    let before = Snapshot::new(&left, options.key)?;
    let after = Snapshot::new(&right, options.key)?;
    let mut added = Vec::new();
    let mut removed = Vec::new();
    let mut result_limit = ResultLimit::default();
    let mut added_count = 0;
    let mut removed_count = 0;
    for &key in after
        .records
        .keys()
        .filter(|key| !before.records.contains_key(**key))
    {
        added_count += 1;
        if added.len() < MAX_KEYS {
            result_limit.add(key)?;
            added.push(key);
        }
    }
    for &key in before
        .records
        .keys()
        .filter(|key| !after.records.contains_key(**key))
    {
        removed_count += 1;
        if removed.len() < MAX_KEYS {
            result_limit.add(key)?;
            removed.push(key);
        }
    }
    let mut result = json!({
        "summary": {
            "baseline": before.summary(&left_path, &left)?,
            "current": after.summary(&right_path, &right)?,
            "added_count": added_count,
            "removed_count": removed_count,
            "continuing_count": before.records.len() - removed_count,
        },
        "added_keys": added, "removed_keys": removed,
        "truncated": added_count > MAX_KEYS || removed_count > MAX_KEYS,
    });

    let mut distribution = |name: &str, entrants: bool| -> Result<Changes, InspectError> {
        let from = column(&left.header, name)?;
        let to = column(&right.header, name)?;
        changes(
            before.counts(from)?,
            after.counts(to)?,
            options.top_n,
            entrants,
            &mut result_limit,
        )
    };
    if let Some(name) = options.applicant {
        let items = distribution(name, true)?;
        result["applicants"] = json!({
            "entrants": items.added, "exits": items.removed, "increases": items.increases, "decreases": items.decreases,
        });
    }
    if let Some(name) = options.class {
        let items = distribution(name, false)?;
        result["classifications"] =
            json!({"increases": items.increases, "decreases": items.decreases});
    }
    if let Some(name) = options.status {
        let from = column(&left.header, name)?;
        let to = column(&right.header, name)?;
        let mut transitions = BTreeMap::new();
        for (key, left) in &before.records {
            if let Some(right) = after.records.get(key) {
                let pair = (left[from].as_str(), right[to].as_str());
                if pair.0 != pair.1 {
                    let count = transitions.entry(pair).or_insert(0);
                    if *count == 0 {
                        result_limit.add(pair.0)?;
                        result_limit.add(pair.1)?;
                    }
                    *count += 1;
                    if transitions.len() > MAX_TRANSITIONS {
                        return Err(InspectError::Cells);
                    }
                }
            }
        }
        result["status_transitions"] = json!(
            transitions
                .into_iter()
                .map(|((from, to), count)| { json!({"from": from, "to": to, "count": count}) })
                .collect::<Vec<_>>()
        );
    }
    Ok(result)
}

fn label(value: &Value) -> String {
    let raw = value.as_str().unwrap_or_default();
    let mut safe = String::new();
    for ch in raw.chars().take(120) {
        match ch {
            c if c.is_control() => safe.push(' '),
            c if c.is_ascii_punctuation() => write!(safe, "&#{};", u32::from(c)).unwrap(),
            c => safe.push(c),
        }
    }
    if safe.is_empty() {
        "（空欄）".to_owned()
    } else {
        safe
    }
}

pub fn markdown(diff: &Value) -> String {
    let summary = &diff["summary"];
    let mut text = format!(
        "# スナップショット比較\n\n| 区分 | 件数 |\n| --- | ---: |\n| 追加 | {} |\n| 削除 | {} |\n| 継続 | {} |\n",
        summary["added_count"], summary["removed_count"], summary["continuing_count"],
    );
    text.push_str("\n| 項目 | 基準 | 現在 |\n| --- | ---: | ---: |\n");
    for (key, title) in [
        ("row_count", "入力行"),
        ("unique_keys", "一意キー"),
        ("empty_key_rows", "空キー"),
        ("duplicate_key_rows", "重複キー"),
    ] {
        writeln!(
            text,
            "| {title} | {} | {} |",
            summary["baseline"][key], summary["current"][key]
        )
        .unwrap();
    }
    for (kind, title) in [("applicants", "出願人"), ("classifications", "分類コード")] {
        if let Some(group) = diff.get(kind) {
            for (key, trend) in [("increases", "増加"), ("decreases", "減少")] {
                writeln!(text, "\n## {title}の{trend}\n\n| 名称 | 基準 | 現在 | 増減 |\n| --- | ---: | ---: | ---: |").unwrap();
                for row in group[key].as_array().into_iter().flatten() {
                    writeln!(
                        text,
                        "| {} | {} | {} | {} |",
                        label(&row["label"]),
                        row["baseline_count"],
                        row["current_count"],
                        row["delta"]
                    )
                    .unwrap();
                }
            }
        }
    }
    if let Some(transitions) = diff["status_transitions"].as_array() {
        text.push_str("\n## ステータス遷移\n\n| 基準 | 現在 | 件数 |\n| --- | --- | ---: |\n");
        for row in transitions {
            writeln!(
                text,
                "| {} | {} | {} |",
                label(&row["from"]),
                label(&row["to"]),
                row["count"]
            )
            .unwrap();
        }
    }
    if diff["truncated"] == true {
        text.push_str("\n追加・削除のキー一覧はそれぞれ最大1,000件です。\n");
    }
    text
}
