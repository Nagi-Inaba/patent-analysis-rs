use std::collections::{BTreeMap, HashMap};

use serde_json::{Value, json};

use super::basic_helpers as h;
use crate::{errors::AnalysisContractError, population::Population};

fn cagr(start: usize, end: usize) -> f64 {
    match (start, end) {
        (0, 0) => 0.0,
        (0, _) => 100.0,
        (_, 0) => -100.0,
        _ => ((end as f64 / start as f64).powf(0.25) - 1.0) * 100.0,
    }
}

fn stage(cagr: f64) -> &'static str {
    if cagr > 10.0 {
        "growth"
    } else if cagr >= 0.0 {
        "stable"
    } else if cagr >= -10.0 {
        "slowing"
    } else {
        "decline"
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
    let mut counts: HashMap<&str, BTreeMap<i64, usize>> = HashMap::new();
    let mut totals: HashMap<&str, usize> = HashMap::new();
    let mut max_year: Option<i64> = None;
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
        let added = labels
            .iter()
            .filter(|label| {
                counts
                    .get(**label)
                    .is_none_or(|bucket| !bucket.contains_key(&year))
            })
            .count();
        if distinct + added > 100_000 {
            return Err(h::BUDGET);
        }
        for label in &labels {
            h::label_budget(label)?;
        }
        distinct += added;
        contributions += labels.len();
        visible += 1;
        max_year = Some(max_year.map_or(year, |previous| previous.max(year)));
        for label in labels {
            *counts.entry(label).or_default().entry(year).or_default() += 1;
            *totals.entry(label).or_default() += 1;
        }
    }
    let mut ranked: Vec<_> = totals.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    ranked.truncate(h::limit(params, "top_n", 20));
    let mut points = Vec::new();
    if let Some(end) = max_year {
        for (label, total) in ranked {
            let by_year = &counts[label];
            let peak_count = by_year.values().max().expect("category has counts");
            let peak_year = by_year
                .iter()
                .find(|(_, count)| *count == peak_count)
                .expect("peak exists")
                .0;
            let value = cagr(
                *by_year.get(&(end - 4)).unwrap_or(&0),
                *by_year.get(&end).unwrap_or(&0),
            );
            points.push(json!({"label": label, "x": peak_year, "y": value, "size": total, "stage": stage(value)}));
        }
    }
    let selected = population.rows.len();
    let data = json!({
        "schema_version": "1.0.0", "analysis_id": "lifecycle.v1", "algorithm_version": "1.0.0",
        "window": max_year.map(|end| json!({"start_year": end - 4, "end_year": end, "years": 5})), "points": points,
        "population": {"input_rows": selected, "visible_rows": visible, "invalid_year_rows": invalid,
            "blank_category_rows": blank, "excluded_rows": selected - visible},
        "contributions": contributions, "limits": {"max_top_n": 20, "max_output_points": 20, "max_distinct_buckets": 100_000, "max_expanded_contributions": 1_000_000},
    });
    Ok(h::envelope(
        "lifecycle.v1",
        "points",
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
    fn endpoint_and_stage_boundaries() {
        assert_eq!(cagr(0, 1), 100.0);
        assert_eq!(cagr(1, 0), -100.0);
        assert_eq!(cagr(0, 0), 0.0);
        assert_eq!(cagr(1, 16), 100.0);
        assert_eq!(stage(10.0), "stable");
        assert_eq!(stage(0.0), "stable");
        assert_eq!(stage(-10.0), "slowing");
        assert_eq!(stage(-10.1), "decline");
    }
}
