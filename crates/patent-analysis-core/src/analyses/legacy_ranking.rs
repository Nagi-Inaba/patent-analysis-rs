use std::{
    collections::{HashMap, HashSet},
    ffi::OsStr,
    sync::LazyLock,
};

use regex::Regex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{
    InspectError,
    canonical_v2::python_json,
    contracts::{LegacySpec, schemas},
    dataset,
    errors::AnalysisContractError,
    inputs::Measure,
    unicode16::{py_isspace, trim},
};

use super::{
    aggregation,
    ranking::{Bucket, document},
    runner::RunError,
};

// CPython re.IGNORECASE also matches the dotted and dotless forms of ASCII i.
const CASE_I: &str = "[iİı]";
const WORD_BOUNDARY: &str = "[^A-Za-z0-9İı]";
const WHITESPACE: &str = r"[\x09-\x0d\x1c-\x20\x85\xa0\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}]";

static CLASSIFICATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i:(?:^|{WORD_BOUNDARY})(?:{CASE_I}c|{CASE_I}pc|cpc|f{CASE_I}|ftm)(?:$|{WORD_BOUNDARY})|f(?:{WHITESPACE}|[_-])*term)|[ＦF]ターム|サブクラス|メイングループ"
    )).unwrap()
});
static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^-?[0-9]+(?:\.[0-9]+)?$").unwrap());
static CITATION: LazyLock<Regex> = LazyLock::new(|| {
    let citation = format!("c{CASE_I}tat{CASE_I}on");
    Regex::new(&format!(
        r"(?i)^(?:被引用(?:件数|数|回数)?|引用(?:件数|数|回数)?|c{CASE_I}ted{WHITESPACE}*by|{citation}{WHITESPACE}*count|{citation}s?|forward{WHITESPACE}*{citation}s?){WHITESPACE}*[:：]{WHITESPACE}*(-?[0-9]+(?:\.[0-9]+)?)$"
    )).unwrap()
});

pub(super) fn parse_number(value: &str) -> Option<f64> {
    let normalized = trim(value).replace(',', "");
    let value = CITATION
        .captures(normalized.trim_matches(py_isspace))
        .and_then(|capture| capture.get(1))
        .map_or(normalized.as_str(), |item| item.as_str());
    if !NUMBER.is_match(value) {
        return None;
    }
    value.parse::<f64>().ok().filter(|value| value.is_finite())
}

fn sha(value: &Value) -> String {
    format!("{:x}", Sha256::digest(python_json(value, false, true)))
}

pub(super) fn analyze(
    source: &OsStr,
    root: &OsStr,
    validated: &LegacySpec,
) -> Result<Value, RunError> {
    let dataset = dataset::read_v1(source, root).map_err(RunError::Input)?;
    let spec = &validated.document;
    let dimension = spec["dimension"].as_str().unwrap();
    let measure = &spec["measure"];
    let mode = Measure::parse(measure["mode"].as_str().unwrap()).unwrap();
    let index = validated
        .dimension_column(&dataset.header)
        .ok_or(RunError::Contract(AnalysisContractError(
            "analysis spec references missing dimension",
        )))?;
    let numeric = if mode == Measure::Count {
        None
    } else {
        Some(
            validated
                .measure_column(&dataset.header)
                .ok_or(RunError::Contract(AnalysisContractError(
                    "analysis spec references missing measure column",
                )))?,
        )
    };
    let classify = CLASSIFICATION.is_match(trim(dimension));
    let first = spec["multi_value_mode"] == "first";
    let mut buckets: Vec<(&str, Bucket)> = Vec::new();
    let mut slots = HashMap::new();
    let mut contributions = 0;
    let budget = RunError::Input(InspectError::RankingExpansion);
    for row in &dataset.rows {
        let number = numeric.and_then(|position| parse_number(&row[position]));
        let mut tokens = row[index]
            .split(|character| {
                matches!(character, '|' | ';' | '；' | '、' | '，' | '\r' | '\n')
                    || (classify && character == ',')
            })
            .map(trim)
            .filter(|token| !token.is_empty())
            .peekable();
        let labels = if tokens.peek().is_none() {
            vec!["(空白)"]
        } else if first {
            vec![tokens.next().unwrap()]
        } else {
            let mut seen = HashSet::new();
            let mut labels = Vec::new();
            for (index, token) in tokens.enumerate() {
                if index == 1000 {
                    return Err(budget);
                }
                if seen.insert(token) {
                    labels.push(token);
                }
            }
            labels
        };
        for label in labels {
            contributions += 1;
            if contributions > 500_000 {
                return Err(budget);
            }
            let position = *slots.entry(label).or_insert_with(|| {
                let position = buckets.len();
                buckets.push((label, Bucket::default()));
                position
            });
            if buckets.len() > 100_000 {
                return Err(budget);
            }
            buckets[position].1.update(number);
        }
    }
    let total = if mode == Measure::Sum {
        aggregation::sum(buckets.iter().map(|(_, bucket)| bucket.value(mode)))
    } else {
        0.0
    };
    if !total.is_finite() {
        return Err(RunError::Contract(AnalysisContractError(
            "analysis result is not finite",
        )));
    }
    let top = spec["top_n"].as_f64().unwrap() as usize;
    let mut order = (0..buckets.len()).collect::<Vec<_>>();
    let source_rows = buckets
        .iter()
        .map(|(label, bucket)| document(label, bucket, mode, total, contributions, false))
        .collect::<Result<Vec<_>, _>>()
        .map_err(RunError::Contract)?;
    order.sort_by(|&a, &b| {
        let (left, right) = (&buckets[a], &buckets[b]);
        right
            .1
            .value(mode)
            .partial_cmp(&left.1.value(mode))
            .unwrap()
            .then_with(|| right.1.count.cmp(&left.1.count))
            .then_with(|| left.0.cmp(right.0))
    });
    order.truncate(top);
    let mut rows = order
        .iter()
        .map(|&position| source_rows[position].clone())
        .collect::<Vec<_>>();
    if spec["include_other"] == true && order.len() < buckets.len() {
        let top = order.into_iter().collect::<HashSet<_>>();
        let mut remainder = Bucket::default();
        for (index, (_, bucket)) in buckets.iter().enumerate() {
            if !top.contains(&index) {
                remainder.merge(bucket);
            }
        }
        rows.push(
            document("その他", &remainder, mode, total, contributions, true)
                .map_err(RunError::Contract)?,
        );
    }
    let result = json!({
        "analysis_type": "ranking", "dimension": dimension,
        "measure": { "mode": mode.name(), "column": measure["column"] },
        "population": { "input_rows": dataset.rows.len(), "analyzed_rows": contributions },
        "rows": rows, "warnings": [],
    });
    if !schemas::named_valid("analysis-result.schema.json", &result) {
        return Err(RunError::Contract(AnalysisContractError(
            "analysis result violates the schema",
        )));
    }
    Ok(json!({
        "analysis_contract_version": "1.0.0", "ok": true,
        "result": result,
        "receipt": {
            "algorithm_id": "ranking.v1", "package_version": "0.2.0",
            "input_sha256": dataset.content_sha256, "spec_sha256": sha(spec), "result_sha256": sha(&result),
        },
    }))
}
