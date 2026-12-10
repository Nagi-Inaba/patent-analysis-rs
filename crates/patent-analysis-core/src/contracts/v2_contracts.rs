use std::collections::HashSet;

use serde_json::Value;

use super::schemas;
use crate::errors::AnalysisContractError;

pub fn validate(spec: &Value) -> Result<(), AnalysisContractError> {
    let native = spec["analysis_id"].as_str().is_some_and(|id| {
        // Python's anchored ID pattern also matches before one terminal LF.
        // Keep dispatch on the original ID so it remains unknown there.
        let base = id.strip_suffix('\n').unwrap_or(id);
        crate::inventor::contract::variant(base).is_some()
    });
    let conforms = if native {
        super::native_schema::valid("analysis-spec-v2.schema.json", spec)
    } else {
        schemas::valid(&schemas::SPEC, spec)
    };
    if !conforms {
        return Err(AnalysisContractError(
            "analysis v2 spec violates the schema",
        ));
    }
    let reversed = |item: &Value| match (item["start_year"].as_f64(), item["end_year"].as_f64()) {
        (Some(start), Some(end)) => start > end,
        _ => false,
    };
    let population = &spec["population"];
    for item in population["filters"].as_array().unwrap() {
        if matches!(
            item["match"].as_str(),
            Some("year_range" | "outside_year_range")
        ) && reversed(item)
        {
            return Err(AnalysisContractError(
                "analysis v2 spec has a reversed year range",
            ));
        }
    }
    let mut seen = HashSet::new();
    for item in population["selection_sets"].as_array().unwrap() {
        if !seen.insert(item["dimension_role"].as_str().unwrap()) {
            return Err(AnalysisContractError(
                "analysis v2 spec repeats a selection dimension",
            ));
        }
        if reversed(item) {
            return Err(AnalysisContractError(
                "analysis v2 spec has a reversed year range",
            ));
        }
    }
    Ok(())
}
