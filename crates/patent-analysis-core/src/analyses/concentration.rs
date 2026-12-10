use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::{Value, json};

use super::basic_helpers as h;
use crate::{errors::AnalysisContractError, population::Population};

fn hhi(counts: impl Iterator<Item = usize>) -> f64 {
    let (total, squares) = counts.fold((0_u128, 0_u128), |(total, squares), count| {
        let count = count as u128;
        (total + count, squares + count * count)
    });
    let denominator = total * total;
    let scaled = squares * 1000;
    let rounded = scaled / denominator + u128::from((scaled % denominator) * 2 >= denominator);
    rounded as f64 / 1000.0
}

fn classification(value: f64) -> &'static str {
    if value < 0.15 {
        "competitive"
    } else if value <= 0.25 {
        "moderate"
    } else {
        "concentrated"
    }
}

pub(super) fn analyze(
    params: &Value,
    input_rows: usize,
    population: Population,
    roles: &[String],
) -> Result<Value, AnalysisContractError> {
    let date = h::role(params, "date_role", roles);
    let category = h::role(params, "category_role", roles);
    let mut counts: BTreeMap<i64, HashMap<&str, usize>> = BTreeMap::new();
    let mut year_rows: HashMap<i64, HashSet<usize>> = HashMap::new();
    let (mut invalid, mut blank, mut visible, mut contributions, mut distinct) = (0, 0, 0, 0, 0);
    for row in &population.rows {
        let Some(year) = h::year(&row.values[date]) else {
            invalid += 1;
            continue;
        };
        let labels = h::values(&row.values[category]);
        if labels.is_empty() {
            blank += 1;
            continue;
        }
        if contributions + labels.len() > 1_000_000 {
            return Err(h::BUDGET);
        }
        if !counts.contains_key(&year) && counts.len() >= 400 {
            return Err(h::BUDGET);
        }
        let bucket = counts.entry(year).or_default();
        let added = labels
            .iter()
            .filter(|label| !bucket.contains_key(**label))
            .count();
        if distinct + added > 100_000 {
            return Err(h::BUDGET);
        }
        distinct += added;
        contributions += labels.len();
        visible += 1;
        year_rows.entry(year).or_default().insert(row.ordinal);
        for label in labels {
            *bucket.entry(label).or_default() += 1;
        }
    }
    let years: Vec<_> = counts.keys().map(i64::to_string).collect();
    let mut series = Vec::new();
    if !counts.is_empty() {
        let values: Vec<_> = counts
            .values()
            .map(|bucket| hhi(bucket.values().copied()))
            .collect();
        let row_counts: Vec<_> = counts.keys().map(|year| year_rows[year].len()).collect();
        let contribution_counts: Vec<usize> = counts
            .values()
            .map(|bucket| bucket.values().sum())
            .collect();
        let classifications: Vec<_> = values.iter().map(|value| classification(*value)).collect();
        series.push(json!({"label": "HHI", "values": values, "row_counts": row_counts, "contribution_counts": contribution_counts,
            "classifications": classifications, "is_other": false}));
    }
    let selected = population.rows.len();
    let data = json!({
        "schema_version": "1.0.0", "analysis_id": "concentration.v1", "algorithm_version": "1.0.0",
        "measure": {"mode": "count", "role": null}, "x": years, "series": series,
        "population": {"input_rows": selected, "visible_rows": visible, "invalid_year_rows": invalid,
            "blank_category_rows": blank, "excluded_rows": selected - visible},
        "contributions": contributions, "limits": {"max_year_buckets": 400, "max_expanded_contributions": 1_000_000, "max_distinct_buckets": 100_000},
    });
    Ok(h::envelope(
        "concentration.v1",
        "series",
        input_rows,
        visible,
        population,
        data,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_rounding_and_closed_thresholds() {
        assert_eq!(hhi([1, 1, 1].into_iter()), 0.333);
        assert_eq!(hhi([1, 7].into_iter()), 0.781);
        assert_eq!(classification(0.149), "competitive");
        assert_eq!(classification(0.15), "moderate");
        assert_eq!(classification(0.25), "moderate");
        assert_eq!(classification(0.251), "concentrated");
    }
}
