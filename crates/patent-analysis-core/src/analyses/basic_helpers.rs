use std::collections::HashSet;

use serde_json::{Value, json};

use super::aggregation;
use crate::{
    errors::AnalysisContractError, inputs::Measure, population::Population, unicode16::trim,
};

pub(super) const BUDGET: AnalysisContractError =
    AnalysisContractError("analysis exceeds published limits");
pub(super) const INVALID_RESULT: AnalysisContractError =
    AnalysisContractError("registered analysis returned an invalid result");

pub(super) fn role(params: &Value, key: &str, roles: &[String]) -> usize {
    let name = trim(params[key].as_str().expect("validated role"));
    roles
        .iter()
        .position(|role| role == name)
        .expect("projected role")
}

pub(super) fn limit(params: &Value, key: &str, default: usize) -> usize {
    params[key].as_u64().map_or(default, |value| value as usize)
}

pub(super) fn flag(params: &Value, key: &str) -> bool {
    params[key].as_bool().unwrap_or(true)
}

pub(super) fn values(values: &[String]) -> Vec<&str> {
    let mut seen = HashSet::new();
    values
        .iter()
        .map(|value| trim(value))
        .filter(|value| !value.is_empty() && seen.insert(*value))
        .collect()
}

pub(super) fn year(values: &[String]) -> Option<i64> {
    values.iter().find_map(|value| {
        let value = trim(value);
        if value.len() != 4 || !value.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        value
            .parse::<i64>()
            .ok()
            .filter(|year| (1800..=2199).contains(year))
    })
}

pub(super) fn unique_label(base: &str, used: impl Iterator<Item = impl AsRef<str>>) -> String {
    let used: HashSet<String> = used.map(|label| label.as_ref().to_owned()).collect();
    let mut label = base.to_owned();
    let mut suffix = 2;
    while used.contains(&label) {
        label = format!("{base} [{suffix}]");
        suffix += 1;
    }
    label
}

pub(super) fn measure(params: &Value) -> Measure {
    match params["measure"].as_str().unwrap_or("count") {
        "sum" => Measure::Sum,
        "average" => Measure::Average,
        "min" => Measure::Min,
        "max" => Measure::Max,
        _ => Measure::Count,
    }
}

pub(super) fn numbers(
    params: &Value,
    population: &Population,
    roles: &[String],
) -> Vec<Option<f64>> {
    if measure(params) == Measure::Count {
        return Vec::new();
    }
    let index = role(params, "measure_role", roles);
    population
        .rows
        .iter()
        .map(|row| aggregation::row_number(row, index))
        .collect()
}

pub(super) fn measured(
    rows: &[usize],
    mode: Measure,
    numbers: &[Option<f64>],
) -> Result<Value, AnalysisContractError> {
    let value = aggregation::measure(rows, mode, numbers);
    if !value.is_finite() {
        return Err(INVALID_RESULT);
    }
    // measure_rows converts integral floats to Python ints, including negative zero.
    if value == value.trunc() && value.abs() <= 9_007_199_254_740_991.0 {
        Ok(json!(value as i64))
    } else {
        Ok(json!(value))
    }
}

pub(super) fn label_budget(label: &str) -> Result<(), AnalysisContractError> {
    if serde_json::to_vec(label).map_err(|_| INVALID_RESULT)?.len() > 4096 {
        Err(BUDGET)
    } else {
        Ok(())
    }
}

pub(super) fn envelope(
    id: &str,
    variant: &str,
    input_rows: usize,
    analyzed: usize,
    population: Population,
    data: Value,
) -> Value {
    let mut result = json!({
        "analysis_id": id, "algorithm_version": "1.0.0", "result_variant": variant,
        "population": {"input_rows": input_rows, "analyzed_rows": analyzed, "excluded_rows": input_rows - analyzed},
        "data": data, "warnings": [],
    });
    if let Some(selection) = population.family_selection {
        result["family_selection"] = selection;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inputs::NormalizedRow;

    fn population(rows: &[&[&str]]) -> Population {
        Population {
            rows: rows
                .iter()
                .enumerate()
                .map(|(ordinal, cells)| NormalizedRow {
                    ordinal,
                    values: cells
                        .iter()
                        .map(|cell| {
                            if cell.is_empty() {
                                Vec::new()
                            } else {
                                cell.split('|').map(str::to_owned).collect()
                            }
                        })
                        .collect(),
                    family_id: String::new(),
                    date: String::new(),
                })
                .collect(),
            family_selection: None,
        }
    }

    fn roles(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn ranking_shares_use_all_contributions_and_blank_is_a_bucket() {
        let result = super::super::ranking::analyze(
            &json!({"role": "category", "top_n": 1}),
            3,
            population(&[&["A|B"], &["A"], &[""]]),
            &roles(&["category"]),
        )
        .unwrap();
        assert_eq!(result["data"]["population"]["analyzed_rows"], 4);
        assert_eq!(result["data"]["rows"][0]["label"], "A");
        assert_eq!(result["data"]["rows"][0]["share"], 0.5);
        assert_eq!(result["data"]["rows"][1]["count"], 2);
    }

    #[test]
    fn timeline_other_is_a_row_union_and_years_remain_sparse() {
        let result = super::super::timeline::analyze(
            &json!({"date_role": "year", "series_role": "category", "top_n": 1}),
            4,
            population(&[
                &["2020", "A|B|C"],
                &["2022", "A"],
                &["bad", "D"],
                &["2021", ""],
            ]),
            &roles(&["year", "category"]),
        )
        .unwrap();
        assert_eq!(result["data"]["x"], json!(["2020", "2022"]));
        assert_eq!(result["data"]["series"][1]["values"], json!([1, 0]));
        assert_eq!(result["data"]["contributions"], 4);
        assert_eq!(result["population"]["analyzed_rows"], 2);
    }

    #[test]
    fn matrix_axis_fold_deduplicates_and_pie_blank_does_not_reuse_source_label() {
        let result = super::super::matrix::analyze(
            &json!({"x_role": "x", "y_role": "y", "x_limit": 1, "pie_role": "pie", "pie_limit": 2}),
            3,
            population(&[&["A|B|C", "Y", ""], &["A", "Y", "(空白)"], &["A", "Y", "P"]]),
            &roles(&["x", "y", "pie"]),
        )
        .unwrap();
        assert_eq!(result["data"]["contributions"], 4);
        assert_eq!(result["data"]["cells"][1]["value"], 1);
        assert_eq!(result["data"]["pie"]["categories"][0]["label"], "(空白)");
        assert_eq!(
            result["data"]["pie"]["categories"][1]["label"],
            "(空白) [2]"
        );
        assert_eq!(
            result["data"]["cells"][1]["slices"][0]["label"],
            "(空白) [2]"
        );
    }

    #[test]
    fn growth_selects_top_totals_before_sorting_new_first() {
        let result = super::super::growth::analyze(&json!({"date_role": "year", "series_role": "category", "start_year": 2020, "end_year": 2022, "top_n": 1}), 3,
            population(&[&["2020", "A"], &["2022", "A"], &["2022", "B"]]),
            &roles(&["year", "category"])).unwrap();
        assert_eq!(result["data"]["series"][0]["label"], "A");
        assert_eq!(result["data"]["series"][0]["growth_rate"], 0.0);
    }

    #[test]
    fn lifecycle_uses_global_window_and_earliest_peak() {
        let result = super::super::lifecycle::analyze(
            &json!({"date_role": "year", "category_role": "category"}),
            3,
            population(&[&["1800", "A"], &["1801", "A"], &["1804", "B"]]),
            &roles(&["year", "category"]),
        )
        .unwrap();
        assert_eq!(result["data"]["window"]["start_year"], 1800);
        assert_eq!(result["data"]["points"][0]["x"], 1800);
        assert_eq!(result["data"]["points"][0]["y"], -100.0);
        assert_eq!(result["data"]["points"][1]["y"], 100.0);
    }

    #[test]
    fn canonical_year_skips_invalid_tokens_and_requires_ascii() {
        assert_eq!(
            year(&roles(&["２０２０", "1799", "2022", "2020"])),
            Some(2022)
        );
        assert_eq!(year(&roles(&["2200", "2020-01-01"])), None);
    }
}
