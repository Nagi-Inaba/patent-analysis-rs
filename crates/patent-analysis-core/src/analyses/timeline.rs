use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde_json::{Value, json};

use super::{aggregation, basic_helpers as h};
use crate::{errors::AnalysisContractError, population::Population};

pub(super) fn analyze(
    params: &Value,
    input_rows: usize,
    population: Population,
    roles: &[String],
) -> Result<Value, AnalysisContractError> {
    let date = h::role(params, "date_role", roles);
    let category = h::role(params, "series_role", roles);
    let mode = h::measure(params);
    let numbers = h::numbers(params, &population, roles);
    let range = params["start_year"]
        .as_i64()
        .zip(params["end_year"].as_i64());
    let mut eligible = Vec::new();
    let mut overall: HashMap<&str, Vec<usize>> = HashMap::new();
    let (mut invalid, mut outside, mut blank, mut contributions) = (0, 0, 0, 0);
    let mut years = BTreeSet::new();
    for (index, row) in population.rows.iter().enumerate() {
        let Some(year) = h::year(&row.values[date]) else {
            invalid += 1;
            continue;
        };
        if range.is_some_and(|(start, end)| !(start..=end).contains(&year)) {
            outside += 1;
            continue;
        }
        let labels = h::values(&row.values[category]);
        if labels.is_empty() {
            blank += 1;
            continue;
        }
        if contributions + labels.len() > 1_000_000 {
            return Err(h::BUDGET);
        }
        contributions += labels.len();
        for &label in &labels {
            overall.entry(label).or_default().push(index);
        }
        years.insert(year);
        eligible.push((year, index, labels));
    }
    let mut ranked: Vec<_> = overall
        .iter()
        .map(|(&label, rows)| (label, rows, aggregation::measure(rows, mode, &numbers)))
        .collect();
    if ranked.iter().any(|(_, _, value)| !value.is_finite()) {
        return Err(h::INVALID_RESULT);
    }
    ranked.sort_by(|a, b| {
        b.2.partial_cmp(&a.2)
            .expect("finite measures")
            .then_with(|| b.1.len().cmp(&a.1.len()))
            .then_with(|| a.0.cmp(b.0))
    });
    let mut top: Vec<&str> = ranked
        .iter()
        .take(h::limit(params, "top_n", 10))
        .map(|item| item.0)
        .collect();
    let top_set: HashSet<_> = top.iter().copied().collect();
    if let Some(order) = params["series_order"].as_array() {
        let specified: Vec<_> = order
            .iter()
            .map(|value| value.as_str().expect("validated label"))
            .collect();
        if specified.iter().copied().collect::<HashSet<_>>() != top_set {
            return Err(AnalysisContractError(
                "series_order must match the selected top series exactly",
            ));
        }
        top = specified;
    }
    let use_other = h::flag(params, "include_other") && ranked.len() > top.len();
    let mut by_series: HashMap<&str, BTreeMap<i64, Vec<usize>>> =
        top.iter().map(|&label| (label, BTreeMap::new())).collect();
    let mut other: BTreeMap<i64, Vec<usize>> = BTreeMap::new();
    for (year, index, labels) in &eligible {
        for label in labels {
            if let Some(bucket) = by_series.get_mut(label) {
                bucket.entry(*year).or_default().push(*index);
            }
        }
        if use_other && labels.iter().any(|label| !top_set.contains(label)) {
            other.entry(*year).or_default().push(*index);
        }
    }
    let mut series = Vec::new();
    for label in top {
        let bucket = &by_series[label];
        let values: Result<Vec<_>, _> = years
            .iter()
            .map(|year| h::measured(bucket.get(year).map_or(&[], Vec::as_slice), mode, &numbers))
            .collect();
        let counts: Vec<_> = years
            .iter()
            .map(|year| bucket.get(year).map_or(0, Vec::len))
            .collect();
        series.push(
            json!({"label": label, "values": values?, "row_counts": counts, "is_other": false}),
        );
    }
    if use_other {
        let mut values = Vec::new();
        let mut counts = Vec::new();
        for year in &years {
            let mut seen = HashSet::new();
            let deduped: Vec<_> = other
                .get(year)
                .into_iter()
                .flatten()
                .copied()
                .filter(|&index| seen.insert(population.rows[index].ordinal))
                .collect();
            values.push(h::measured(&deduped, mode, &numbers)?);
            counts.push(deduped.len());
        }
        series.push(json!({"label": h::unique_label("その他（上位外）", overall.keys()), "values": values, "row_counts": counts, "is_other": true}));
    }
    let selected = population.rows.len();
    let visible = eligible.len();
    let data = json!({
        "schema_version": "1.0.0", "analysis_id": "timeline.v1", "algorithm_version": "1.0.0",
        "measure": {"mode": mode.name(), "role": if mode == crate::inputs::Measure::Count { Value::Null } else { json!(roles[h::role(params, "measure_role", roles)]) }},
        "x": years.iter().map(i64::to_string).collect::<Vec<_>>(), "series": series,
        "population": {"input_rows": selected, "visible_rows": visible, "invalid_year_rows": invalid,
            "outside_year_range_rows": outside, "blank_series_rows": blank, "excluded_rows": selected - visible},
        "contributions": contributions, "limits": {"max_top_n": 100, "max_expanded_contributions": 1_000_000},
    });
    Ok(h::envelope(
        "timeline.v1",
        "series",
        input_rows,
        visible,
        population,
        data,
    ))
}
