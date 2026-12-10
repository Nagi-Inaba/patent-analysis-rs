use std::collections::BTreeSet;

use serde_json::Value;

use crate::{errors::AnalysisContractError, inputs::filters_and_roles};

use super::{
    identity::text_ok,
    models::ObservationDate,
    prepare::{RAW_ROLES, option},
};

pub(crate) fn variant(id: &str) -> Option<&'static str> {
    Some(match id {
        "inventor-network.v1"
        | "inventor-ego-network.v1"
        | "inventor-activity.v1"
        | "inventor-cluster-flow.v1"
        | "inventor-mobility.v1"
        | "inventor-mobility-flow.v1" => "network",
        "inventor-mobility-evidence.v1" => "grouped-metrics",
        "inventor-technology.v1" => "matrix",
        "inventor-similarity.v1" | "inventor-impact.v1" => "points",
        _ => return None,
    })
}

pub(crate) fn mobility(id: &str) -> bool {
    matches!(
        id,
        "inventor-mobility.v1" | "inventor-mobility-flow.v1" | "inventor-mobility-evidence.v1"
    )
}

const INVALID: AnalysisContractError =
    AnalysisContractError("analysis parameters or population conditions are not executable");

pub(crate) fn validate(spec: &Value) -> Result<(), AnalysisContractError> {
    let id = spec["analysis_id"].as_str().unwrap();
    let params = &spec["parameters"];
    let pop = &spec["population"];
    let resolution = &spec["resolution"];
    let bindings = resolution["bindings"].as_object().ok_or(INVALID)?;
    let identity = match (
        bindings.contains_key("inventor_ids"),
        bindings.contains_key("inventor_names"),
    ) {
        (true, false) => "inventor_ids",
        (false, true) => "inventor_names",
        _ => return Err(INVALID),
    };
    if pop["family_mode"] != "records"
        || resolution.get("profile").is_some()
        || !bindings
            .keys()
            .all(|name| RAW_ROLES.contains(&name.as_str()))
    {
        return Err(INVALID);
    }
    let unit = option(params, "unit", "records");
    if id == "inventor-ego-network.v1"
        && (!matches!(params["focus"][0].as_str(), Some("id" | "name"))
            || params["focus"][1].as_str().is_none_or(str::is_empty)
            || params.get("hops").is_some_and(|value| !value.is_i64()))
    {
        return Err(INVALID);
    }
    if mobility(id)
        && (["minimum_observations", "maximum_gap_years"]
            .iter()
            .any(|key| params.get(*key).is_some_and(|value| !value.is_i64()))
            || params["review_bindings"]
                .as_object()
                .is_some_and(|bindings| {
                    bindings.iter().any(|(id, reviews)| {
                        !text_ok(id, false)
                            || reviews
                                .as_array()
                                .unwrap()
                                .iter()
                                .any(|review| !text_ok(review.as_str().unwrap(), false))
                    })
                }))
    {
        return Err(INVALID);
    }
    if id == "inventor-impact.v1" {
        let snapshot = params["snapshot_date"].as_str().ok_or(INVALID)?;
        if ObservationDate::parse(Some(snapshot), "citation_snapshot")
            .ok()
            .and_then(|value| value.start)
            .is_none()
        {
            return Err(INVALID);
        }
        let basis = option(params, "citation_basis", "record_counts");
        let reps = &params["representative_records"];
        if (basis == "representative_record") == reps.is_null()
            || (basis == "record_counts" && matches!(unit, "family" | "application"))
            || ["min_cohort_units", "recent_start_year"].iter().any(|key| {
                params
                    .get(*key)
                    .is_some_and(|value| !value.is_null() && !value.is_i64())
            })
            || reps.as_object().is_some_and(|rows| {
                rows.iter().any(|(key, record)| {
                    !text_ok(key, false) || record.as_str().is_none_or(|name| !text_ok(name, false))
                })
            })
        {
            return Err(INVALID);
        }
    }
    let mut required = BTreeSet::from(["record_id", identity]);
    required.insert(match unit {
        "records" => "record_id",
        "publication" => "publication_id",
        "application" => "application_id",
        "family" => "family_id",
        _ => return Err(INVALID),
    });
    if matches!(
        id,
        "inventor-activity.v1" | "inventor-cluster-flow.v1" | "inventor-impact.v1"
    ) || mobility(id)
    {
        required.insert("date");
    }
    if mobility(id) {
        required.insert("applicant_ids");
    }
    if matches!(
        id,
        "inventor-technology.v1" | "inventor-similarity.v1" | "inventor-impact.v1"
    ) {
        required.insert("classification");
    }
    let mut filter_roles = Vec::new();
    filters_and_roles(pop, &mut filter_roles).ok_or(INVALID)?;
    for role in &filter_roles {
        required.insert(match role.as_str() {
            "inventor_id" | "inventor_name" => identity,
            "year" => "date",
            "applicant_id" => "applicant_ids",
            "classification" | "record_id" | "publication_id" | "application_id" | "family_id" => {
                role
            }
            _ => return Err(INVALID),
        });
    }
    let mut columns = BTreeSet::new();
    for role in required {
        if !columns.insert(bindings.get(role).and_then(Value::as_str).ok_or(INVALID)?) {
            return Err(INVALID);
        }
    }
    Ok(())
}
