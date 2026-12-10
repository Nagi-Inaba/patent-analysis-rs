use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};

use super::aggregation;
use crate::{
    errors::AnalysisContractError,
    inputs::{AnalysisSpec, Measure},
    population::Population,
    unicode16::trim,
};

const MAX_TOP_N: usize = 100;
const MAX_CONTRIBUTIONS: usize = 500_000;
const OTHER: &str = "その他（上位外）";

struct Bucket<'a> {
    label: &'a str,
    rows: Vec<usize>,
    value: f64,
}

pub fn analyze(
    input_rows: usize,
    population: Population,
    spec: &AnalysisSpec,
) -> Result<Value, AnalysisContractError> {
    let mut buckets: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut contributions = 0;
    let mut blank = 0;
    for (index, row) in population.rows.iter().enumerate() {
        let labels = &row.values[spec.role_index];
        if labels.is_empty() {
            blank += 1;
        }
        contributions += labels.len();
        if contributions > MAX_CONTRIBUTIONS {
            return Err(AnalysisContractError("analysis exceeds published limits"));
        }
        for label in labels {
            buckets.entry(trim(label)).or_default().push(index);
        }
    }
    let other_label = if spec.include_other && buckets.len() > spec.top_n {
        let mut other = OTHER.to_owned();
        let mut suffix = 2;
        while buckets.contains_key(other.as_str()) {
            other = format!("{OTHER} [{suffix}]");
            suffix += 1;
        }
        Some(other)
    } else {
        None
    };

    let numbers = spec
        .measure_index
        .map(|role| {
            population
                .rows
                .iter()
                .map(|row| aggregation::row_number(row, role))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let mut visible: Vec<_> = buckets
        .into_iter()
        .map(|(label, rows)| {
            let value = aggregation::measure(&rows, spec.measure, &numbers);
            Bucket { label, rows, value }
        })
        .collect();
    visible.sort_by(|left, right| {
        right
            .value
            .partial_cmp(&left.value)
            .unwrap_or(Ordering::Equal)
            .then_with(|| right.rows.len().cmp(&left.rows.len()))
            .then_with(|| left.label.cmp(right.label))
    });
    if visible.len() > spec.top_n {
        let tail = visible.split_off(spec.top_n);
        if let Some(label) = other_label.as_deref() {
            let mut identifiers = HashSet::new();
            let other_rows: Vec<_> = tail
                .into_iter()
                .flat_map(|bucket| bucket.rows)
                .filter(|&index| identifiers.insert(population.rows[index].ordinal))
                .collect();
            let value = aggregation::measure(&other_rows, spec.measure, &numbers);
            visible.push(Bucket {
                label,
                rows: other_rows,
                value,
            });
        }
    }

    let value_basis = matches!(spec.measure, Measure::Count | Measure::Sum)
        && visible.iter().all(|bucket| bucket.value >= 0.0);
    let weight = |bucket: &Bucket<'_>| {
        if value_basis {
            bucket.value
        } else {
            bucket.rows.len() as f64
        }
    };
    let denominator = aggregation::sum(visible.iter().map(weight));
    let mut items = Vec::with_capacity(visible.len());
    for bucket in &visible {
        let share = if denominator > 0.0 {
            weight(bucket) / denominator
        } else {
            0.0
        };
        if !bucket.value.is_finite() || !share.is_finite() {
            return Err(AnalysisContractError(
                "registered analysis returned an invalid result",
            ));
        }
        let value = if bucket.value == 0.0 {
            0.0
        } else {
            bucket.value
        };
        items.push(json!({
            "label": bucket.label, "value": value, "row_count": bucket.rows.len(),
            "share": share, "share_basis": if value_basis { "value" } else { "row_count" },
            "is_other": Some(bucket.label) == other_label.as_deref(),
        }));
    }
    let matched = population.rows.len();
    let analyzed = matched - blank;
    let mut result = json!({
        "analysis_id": "composition.v1", "algorithm_version": "1.0.0",
        "result_variant": "composition",
        "population": { "input_rows": input_rows, "analyzed_rows": analyzed, "excluded_rows": input_rows - analyzed },
        "data": {
            "schema_version": "1.0.0", "analysis_id": "composition.v1", "algorithm_version": "1.0.0",
            "measure": { "mode": spec.measure.name(), "role": spec.measure_role() },
            "items": items,
            "population": { "input_rows": matched, "visible_rows": analyzed, "blank_role_rows": blank, "excluded_rows": blank },
            "contributions": contributions,
            "limits": { "max_top_n": MAX_TOP_N, "max_expanded_contributions": MAX_CONTRIBUTIONS },
        },
        "warnings": [],
    });
    if let Some(selection) = population.family_selection {
        result["family_selection"] = selection;
    }
    Ok(result)
}
