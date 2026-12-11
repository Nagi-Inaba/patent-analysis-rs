use serde_json::{Value, json};

use crate::{
    errors::AnalysisContractError, inputs::AnalysisSpec, normalize::date::Date,
    population::Population,
};

use super::basic_helpers as helpers;

pub(crate) fn supported(id: &str) -> bool {
    matches!(
        id,
        "timeline.v1" | "growth.v1" | "growth-quadrant.v1" | "lifecycle.v1" | "entry-exit.v1"
    )
}

const INVALID: AnalysisContractError = AnalysisContractError(
    "as_of_date must be a calendar date in YYYY-MM-DD format for a supported time-series analysis",
);

pub(crate) fn as_of(
    id: &str,
    spec: &Value,
    override_date: Option<&str>,
) -> Result<Option<Date>, AnalysisContractError> {
    let configured = spec
        .get("as_of_date")
        .map(|value| value.as_str().ok_or(INVALID))
        .transpose()?;
    if let (Some(configured), Some(override_date)) = (configured, override_date)
        && configured != override_date
    {
        return Err(AnalysisContractError(
            "command-line and spec as_of_date must agree",
        ));
    }
    let Some(raw) = override_date.or(configured) else {
        return Ok(None);
    };
    if !supported(id) {
        return Err(INVALID);
    }
    Date::iso(raw).map(Some).ok_or(INVALID)
}

fn span(value: &Value, start: &str, end: &str) -> Option<(i64, i64)> {
    value[start].as_i64().zip(value[end].as_i64())
}

pub(super) fn entry_exit_span(spec: &AnalysisSpec, population: &Population) -> Option<(i64, i64)> {
    let params = &spec.document["parameters"];
    let date = helpers::role(params, "date_role", &spec.roles);
    let category = helpers::role(params, "category_role", &spec.roles);
    population
        .rows
        .iter()
        .filter_map(|row| {
            (!row.values[category].is_empty())
                .then(|| helpers::year(&row.values[date]))
                .flatten()
        })
        .fold(None, |bounds, year| {
            Some(bounds.map_or((year, year), |(first, last): (i64, i64)| {
                (first.min(year), last.max(year))
            }))
        })
}

pub(super) fn annotate(
    id: &str,
    params: &Value,
    document: &mut Value,
    as_of: Date,
    entry_exit: Option<(i64, i64)>,
) {
    let data = &document["data"];
    let periods = match id {
        "timeline.v1" => [
            span(params, "start_year", "end_year").or_else(|| {
                let axis = data["x"].as_array()?;
                let year = |value: &Value| value.as_str()?.parse::<i64>().ok();
                year(axis.first()?).zip(year(axis.last()?))
            }),
            None,
        ],
        "growth.v1" => [span(data, "start_year", "end_year"), None],
        "growth-quadrant.v1" => [
            span(&data["long_span"], "start_year", "end_year"),
            span(&data["short_span"], "start_year", "end_year"),
        ],
        "lifecycle.v1" => [span(&data["window"], "start_year", "end_year"), None],
        "entry-exit.v1" => [entry_exit, None],
        _ => return,
    };
    let cutoff = as_of.minus_18_months();
    let affected = (i64::from(cutoff.year)..=i64::from(as_of.year))
        .filter(|year| {
            periods
                .iter()
                .flatten()
                .any(|(start, end)| (start..=end).contains(&year))
        })
        .collect::<Vec<_>>();
    if !affected.is_empty() {
        document["warnings"]
            .as_array_mut()
            .expect("the analysis has warnings")
            .push(json!({
                "code": "publication_lag_window",
                "as_of_date": as_of.to_string(),
                "cutoff_date": cutoff.to_string(),
                "affected_years": affected,
            }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publication_windows_intersect_calendar_years_and_keep_existing_warnings() {
        let date = Date::iso("2026-08-31").unwrap();
        let mut result =
            json!({"data":{"x":["2024","2025","2026","2027"]}, "warnings":["existing"]});
        annotate("timeline.v1", &Value::Null, &mut result, date, None);
        assert_eq!(
            result["warnings"],
            json!(["existing", {"code":"publication_lag_window",
            "as_of_date":"2026-08-31","cutoff_date":"2025-02-28","affected_years":[2025,2026]}])
        );
        let mut old = json!({"data":{"x":["2018","2019"]},"warnings":[]});
        annotate("timeline.v1", &Value::Null, &mut old, date, None);
        assert_eq!(old["warnings"], json!([]));
        let mut quadrant = json!({"data":{"long_span":{"start_year":2023,"end_year":2024},
            "short_span":{"start_year":2026,"end_year":2027}},"warnings":[]});
        annotate(
            "growth-quadrant.v1",
            &Value::Null,
            &mut quadrant,
            date,
            None,
        );
        assert_eq!(quadrant["warnings"][0]["affected_years"], json!([2026]));
    }

    #[test]
    fn as_of_date_rejects_invalid_and_conflicting_values() {
        assert!(as_of("timeline.v1", &json!({"as_of_date":"2025-02-29"}), None).is_err());
        assert!(as_of("matrix.v1", &Value::Null, Some("2025-01-01")).is_err());
        assert!(
            as_of(
                "growth.v1",
                &json!({"as_of_date":"2025-01-02"}),
                Some("2025-01-01")
            )
            .is_err()
        );
        assert!(as_of("growth.v1", &Value::Null, None).unwrap().is_none());
    }
}
