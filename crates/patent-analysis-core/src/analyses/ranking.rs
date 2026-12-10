use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};

use super::{aggregation, basic_helpers as h};
use crate::{errors::AnalysisContractError, inputs::Measure, population::Population};

#[derive(Default)]
pub(super) struct Bucket {
    pub(super) count: usize,
    total: f64,
    numeric: usize,
    min: Option<f64>,
    max: Option<f64>,
}

impl Bucket {
    pub(super) fn update(&mut self, number: Option<f64>) {
        self.count += 1;
        if let Some(number) = number {
            self.total += number;
            self.numeric += 1;
            if self.min.is_none_or(|minimum| number < minimum) {
                self.min = Some(number);
            }
            if self.max.is_none_or(|maximum| number > maximum) {
                self.max = Some(number);
            }
        }
    }

    pub(super) fn merge(&mut self, other: &Self) {
        self.count += other.count;
        self.total += other.total;
        self.numeric += other.numeric;
        if let Some(value) = other.min
            && self.min.is_none_or(|minimum| value < minimum)
        {
            self.min = Some(value);
        }
        if let Some(value) = other.max
            && self.max.is_none_or(|maximum| value > maximum)
        {
            self.max = Some(value);
        }
    }

    pub(super) fn value(&self, mode: Measure) -> f64 {
        match mode {
            Measure::Count => self.count as f64,
            Measure::Sum => self.total,
            Measure::Average => {
                if self.numeric == 0 {
                    0.0
                } else {
                    self.total / self.numeric as f64
                }
            }
            Measure::Min => self.min.unwrap_or(0.0),
            Measure::Max => self.max.unwrap_or(0.0),
        }
    }
}

pub(super) fn document(
    label: &str,
    bucket: &Bucket,
    mode: Measure,
    total: f64,
    contributions: usize,
    remainder: bool,
) -> Result<Value, AnalysisContractError> {
    let value = bucket.value(mode);
    if !value.is_finite() {
        return Err(AnalysisContractError("analysis result is not finite"));
    }
    let share = if mode == Measure::Sum && total > 0.0 {
        value / total
    } else if contributions == 0 {
        0.0
    } else {
        bucket.count as f64 / contributions as f64
    };
    if !share.is_finite() {
        return Err(AnalysisContractError("analysis result is not finite"));
    }
    Ok(json!({
        "row_kind": if remainder { "remainder" } else { "dimension_value" },
        "label": label, "value": if mode == Measure::Count { json!(bucket.count) } else { json!(value) },
        "count": bucket.count, "share": share,
    }))
}

pub(super) fn analyze(
    params: &Value,
    input_rows: usize,
    population: Population,
    roles: &[String],
) -> Result<Value, AnalysisContractError> {
    let dimension = h::role(params, "role", roles);
    let mode = h::measure(params);
    let numbers = h::numbers(params, &population, roles);
    let first = params["multi_value_mode"] == "first";
    // Python dictionaries retain first encounter order. Both the compensated total
    // and naive remainder merge must consume buckets in that order.
    let mut slots = HashMap::new();
    let mut buckets: Vec<(&str, Bucket)> = Vec::new();
    let mut contributions = 0;
    for (index, row) in population.rows.iter().enumerate() {
        let mut labels = h::values(&row.values[dimension]);
        if labels.is_empty() {
            labels.push("(空白)");
        }
        if first {
            labels.truncate(1);
        }
        if contributions + labels.len() > 500_000 {
            return Err(h::BUDGET);
        }
        let number = if mode == Measure::Count {
            None
        } else {
            numbers[index]
        };
        for label in labels {
            let slot = match slots.get(label) {
                Some(&slot) => slot,
                None => {
                    if buckets.len() >= 100_000 {
                        return Err(h::BUDGET);
                    }
                    let slot = buckets.len();
                    slots.insert(label, slot);
                    buckets.push((label, Bucket::default()));
                    slot
                }
            };
            buckets[slot].1.update(number);
            contributions += 1;
        }
    }
    let total = if matches!(mode, Measure::Count | Measure::Sum) {
        aggregation::sum(buckets.iter().map(|(_, bucket)| bucket.value(mode)))
    } else {
        0.0
    };
    if !total.is_finite() {
        return Err(AnalysisContractError("analysis result is not finite"));
    }
    let mut order: Vec<_> = (0..buckets.len()).collect();
    for (_, bucket) in &buckets {
        let value = bucket.value(mode);
        if !value.is_finite()
            || (mode == Measure::Sum && total > 0.0 && !(value / total).is_finite())
        {
            return Err(AnalysisContractError("analysis result is not finite"));
        }
    }
    order.sort_by(|&a, &b| {
        buckets[b]
            .1
            .value(mode)
            .partial_cmp(&buckets[a].1.value(mode))
            .expect("finite values")
            .then_with(|| buckets[b].1.count.cmp(&buckets[a].1.count))
            .then_with(|| buckets[a].0.cmp(buckets[b].0))
    });
    order.truncate(h::limit(params, "top_n", 10));
    let mut rows = Vec::new();
    for &index in &order {
        let (label, bucket) = &buckets[index];
        rows.push(document(label, bucket, mode, total, contributions, false)?);
    }
    if h::flag(params, "include_other") && order.len() < buckets.len() {
        let selected: HashSet<_> = order.iter().copied().collect();
        let mut other = Bucket::default();
        for (index, (_, bucket)) in buckets.iter().enumerate() {
            if !selected.contains(&index) {
                other.merge(bucket);
            }
        }
        rows.push(document(
            "その他",
            &other,
            mode,
            total,
            contributions,
            true,
        )?);
    }
    let selected = population.rows.len();
    let data = json!({
        "analysis_type": "ranking", "dimension": roles[dimension],
        "measure": {"mode": mode.name(), "column": if mode == Measure::Count { Value::Null } else { json!(roles[h::role(params, "measure_role", roles)]) }},
        "population": {"input_rows": selected, "analyzed_rows": contributions}, "rows": rows, "warnings": [],
    });
    Ok(h::envelope(
        "ranking.v2",
        "ranking",
        input_rows,
        selected,
        population,
        data,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bucket_sum_is_naive_and_extrema_preserve_first_signed_zero() {
        let mut bucket = Bucket::default();
        for value in [1e16, 1.0, -1e16] {
            bucket.update(Some(value));
        }
        assert_eq!(bucket.value(Measure::Sum), 0.0);
        let mut zeros = Bucket::default();
        zeros.update(Some(-0.0));
        zeros.update(Some(0.0));
        assert!(zeros.value(Measure::Min).is_sign_negative());
        assert!(zeros.value(Measure::Max).is_sign_negative());
    }
}
