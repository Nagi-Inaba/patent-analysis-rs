use std::collections::HashMap;

use serde_json::{Value, json};

use super::basic_helpers as h;
use crate::{errors::AnalysisContractError, population::Population};

pub(super) fn analyze(
    params: &Value,
    input_rows: usize,
    population: Population,
    roles: &[String],
) -> Result<Value, AnalysisContractError> {
    let date = h::role(params, "date_role", roles);
    let series = h::role(params, "series_role", roles);
    let start = params["start_year"].as_i64().expect("validated start year");
    let end = params["end_year"].as_i64().expect("validated end year");
    let mut counts: HashMap<&str, [usize; 2]> = HashMap::new();
    let (mut invalid, mut outside, mut blank, mut visible, mut contributions, mut distinct) =
        (0, 0, 0, 0, 0, 0);
    for row in &population.rows {
        let Some(year) = h::year(&row.values[date]) else {
            invalid += 1;
            continue;
        };
        if year != start && year != end {
            outside += 1;
            continue;
        }
        let labels = h::values(&row.values[series]);
        if labels.is_empty() {
            blank += 1;
            continue;
        }
        if contributions + labels.len() > 1_000_000 {
            return Err(h::BUDGET);
        }
        let index = usize::from(year == end);
        let new_count = labels
            .iter()
            .filter(|label| counts.get(**label).is_none_or(|bucket| bucket[index] == 0))
            .count();
        if distinct + new_count > 100_000 {
            return Err(h::BUDGET);
        }
        for label in &labels {
            h::label_budget(label)?;
        }
        distinct += new_count;
        contributions += labels.len();
        visible += 1;
        for label in labels {
            counts.entry(label).or_default()[index] += 1;
        }
    }
    let mut candidates: Vec<_> = counts.into_iter().collect();
    candidates.sort_by(|a, b| {
        (b.1[0] + b.1[1])
            .cmp(&(a.1[0] + a.1[1]))
            .then_with(|| a.0.cmp(b.0))
    });
    candidates.truncate(h::limit(params, "top_n", 20));
    let rate = |values: [usize; 2]| {
        if values[0] == 0 {
            0.0
        } else {
            (values[1] as f64 - values[0] as f64) / values[0] as f64
        }
    };
    candidates.sort_by(|a, b| {
        (a.1[0] != 0)
            .cmp(&(b.1[0] != 0))
            .then_with(|| rate(b.1).total_cmp(&rate(a.1)))
            .then_with(|| (b.1[0] + b.1[1]).cmp(&(a.1[0] + a.1[1])))
            .then_with(|| a.0.cmp(b.0))
    });
    let series: Vec<_> = candidates
        .iter()
        .map(|(label, values)| {
            json!({
                "label": label, "values": values, "row_counts": values, "is_other": false,
                "growth_rate": if values[0] == 0 { Value::Null } else { json!(rate(*values)) },
                "growth_state": if values[0] == 0 { "new" } else { "measured" },
            })
        })
        .collect();
    let selected = population.rows.len();
    let data = json!({
        "schema_version": "1.0.0", "analysis_id": "growth.v1", "algorithm_version": "1.0.0",
        "measure": {"mode": "count", "role": null}, "start_year": start, "end_year": end,
        "x": [start.to_string(), end.to_string()], "series": series,
        "population": {"input_rows": selected, "visible_rows": visible, "invalid_year_rows": invalid,
            "outside_endpoint_rows": outside, "blank_series_rows": blank, "excluded_rows": selected - visible},
        "contributions": contributions, "limits": {"max_top_n": 20, "max_expanded_contributions": 1_000_000, "max_distinct_buckets": 100_000},
    });
    Ok(h::envelope(
        "growth.v1",
        "series",
        input_rows,
        visible,
        population,
        data,
    ))
}
