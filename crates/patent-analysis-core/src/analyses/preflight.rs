use std::ffi::OsStr;

use serde_json::{Value, json};

use crate::{
    InspectError,
    catalog::Catalog,
    contracts::{self, ValidatedSpec},
    dataset,
    inputs::project_dataset,
    inventor::{models::ObservationDate, prepare, sidecars::string_array},
    normalize::{RoleKind, date, family::date_key, year::extract_year},
    population,
    unicode16::trim,
};

use super::{aggregation, legacy_ranking, runner::RunError};

fn issue(report: &mut Value, code: &str, role: Option<&str>) {
    report["checks_passed"] = json!(false);
    let item = role.map_or_else(
        || json!({"code": code}),
        |role| json!({"code": code, "role": role}),
    );
    report["issues"].as_array_mut().unwrap().push(item);
}

fn role_counts(
    role: &str,
    data: &dataset::Dataset,
    column: usize,
    family_date: bool,
    automatic_date: Option<bool>,
    legacy_numeric: bool,
    force_year: bool,
) -> Value {
    let mut missing = 0;
    let mut invalid_date = 0;
    let mut invalid_numeric = 0;
    let year = force_year || matches!(RoleKind::from_role(role, None), RoleKind::Year);
    for row in &data.rows {
        let value = &row[column];
        if trim(value).is_empty() {
            missing += 1;
            continue;
        }
        if let Some(require_day) = automatic_date {
            invalid_date += usize::from(if require_day {
                !matches!(date::auto(value), Some(date::AutoDate::Day(_)))
            } else {
                RoleKind::AutoYear
                    .normalize(value)
                    .is_ok_and(|years| years.is_empty())
            });
        } else if family_date {
            invalid_date += usize::from(date_key(value).is_none());
        } else if year {
            invalid_date += usize::from(extract_year(value).is_empty());
        }
        if legacy_numeric {
            invalid_numeric += usize::from(legacy_ranking::parse_number(value).is_none());
        }
    }
    json!({
        "role": role, "bound": true, "missing_rows": missing, "invalid_date_rows": invalid_date,
        "invalid_id_array_rows": 0, "invalid_numeric_rows": invalid_numeric,
        "numeric_checked": legacy_numeric,
    })
}

fn native_preflight(
    source: &OsStr,
    root: &OsStr,
    spec: &Value,
    report: &mut Value,
) -> Result<(), RunError> {
    let data = prepare::read_dataset(source, root, spec).map_err(RunError::Input)?;
    let catalog = Catalog::load().ok_or(RunError::Input(InspectError::Invalid))?;
    let bindings = spec["resolution"]["bindings"]
        .as_object()
        .expect("validated native bindings");
    for role in bindings.keys() {
        let column = match catalog.resolve_roles(
            &data.header,
            std::slice::from_ref(role),
            bindings,
            false,
        ) {
            Ok(mapping) => mapping.0[0],
            Err(error) => {
                add_role(report, json!({"role": role, "bound": false}));
                issue(report, error.code(), Some(role));
                continue;
            }
        };
        let mut missing = 0;
        let mut invalid_date = 0;
        let mut invalid_ids = 0;
        for row in &data.rows {
            let value = &row[column];
            if role == "date" {
                missing += usize::from(value.is_empty());
                invalid_date += usize::from(ObservationDate::parse(Some(value), "filing").is_err());
                continue;
            }
            let blank = trim(value).is_empty();
            missing += usize::from(blank);
            if matches!(
                role.as_str(),
                "inventor_ids" | "applicant_ids" | "source_ids"
            ) {
                match string_array(value) {
                    Ok(ids) => missing += usize::from(ids.is_empty() && !blank),
                    Err(_) => invalid_ids += 1,
                }
            }
        }
        add_role(
            report,
            json!({
                "role":role,"bound":true,"missing_rows":missing,"invalid_date_rows":invalid_date,
                "invalid_id_array_rows":invalid_ids,"invalid_numeric_rows":0,"numeric_checked":false,
            }),
        );
        if invalid_date != 0 || invalid_ids != 0 {
            issue(report, "inventor.invalid_cells", Some(role));
        }
        if role == "record_id" && missing != 0 {
            issue(report, "inventor.missing_record_id", Some(role));
        }
    }
    if report["checks_passed"] == true {
        match prepare::execute(source, root, spec, Some(data)) {
            Ok(execution) => {
                let selected = execution.selected.len();
                report["population"] = counts(execution.full.len(), selected, selected);
                report["input_coverage"] = execution.coverage;
            }
            Err(_) => issue(report, "input.preparation_failed", None),
        }
    }
    Ok(())
}

fn counts(input: usize, matched: usize, selected: usize) -> Value {
    json!({
        "input_rows": input, "matched_rows": matched, "selected_rows": selected,
        "filtered_rows": input - matched, "collapsed_rows": matched - selected,
    })
}

fn add_role(report: &mut Value, role: Value) {
    report["roles"].as_array_mut().unwrap().push(role);
}

pub fn preflight(source: &OsStr, root: &OsStr, spec: &ValidatedSpec) -> Result<Value, RunError> {
    let mut report = json!({
        "preflight_contract_version": "1.0.0", "analysis_id": spec.analysis_id(),
        "checks_passed": true, "analysis_eligibility_checked": false,
        "roles": [], "population": null, "issues": [],
    });
    if let ValidatedSpec::Legacy(spec) = spec {
        let data = dataset::read_v1(source, root).map_err(RunError::Input)?;
        for (role, column) in [
            ("dimension", spec.dimension_column(&data.header)),
            ("measure", spec.measure_column(&data.header)),
        ] {
            if role == "measure" && spec.document["measure"]["mode"] == "count" {
                continue;
            }
            if let Some(position) = column {
                add_role(
                    &mut report,
                    role_counts(role, &data, position, false, None, role == "measure", false),
                );
            } else {
                add_role(&mut report, json!({"role": role, "bound": false}));
                issue(&mut report, "resolution.missing", Some(role));
            }
        }
        if report["checks_passed"] == true {
            let rows = data.rows.len();
            report["population"] = counts(rows, rows, rows);
        }
        return Ok(report);
    }
    if let ValidatedSpec::Native(spec) = spec {
        native_preflight(source, root, spec, &mut report)?;
        return Ok(report);
    }
    let ValidatedSpec::V2(spec) = spec else {
        unreachable!()
    };
    let data = dataset::read_v2(source, root).map_err(RunError::Input)?;
    let catalog = Catalog::load().ok_or(RunError::Input(InspectError::Invalid))?;
    let runtime = contracts::runtime_spec(spec).map_err(RunError::Contract)?;
    let spec = runtime.as_ref().unwrap_or(spec);
    let family_date = spec.family.as_ref().and_then(|family| family.date.as_ref());
    let text_date = (spec.document["analysis_id"] == "text-keywords.v1")
        .then(|| spec.document["parameters"]["date_role"].as_str().map(trim))
        .flatten();
    let mut columns = Vec::with_capacity(spec.roles.len());
    for (index, role) in spec.roles.iter().enumerate() {
        match catalog.resolve_roles(
            &data.header,
            std::slice::from_ref(role),
            &spec.bindings,
            spec.has_profile && !spec.bindings.contains_key(role),
        ) {
            Ok(mapping) => {
                let column = mapping.0[0];
                columns.push(column);
                let family_date = family_date.is_some_and(|(_, name)| role == name);
                let automatic_date = if family_date && spec.profiles.date {
                    Some(true)
                } else if matches!(spec.normalized_roles.get(index), Some(RoleKind::AutoYear)) {
                    Some(false)
                } else {
                    None
                };
                add_role(
                    &mut report,
                    role_counts(
                        role,
                        &data,
                        column,
                        family_date,
                        automatic_date,
                        false,
                        text_date == Some(role.as_str()),
                    ),
                );
            }
            Err(error) => {
                add_role(&mut report, json!({"role": role, "bound": false}));
                issue(&mut report, error.code(), Some(role));
            }
        }
    }
    if report["checks_passed"] == false {
        return Ok(report);
    }
    let Ok(rows) = project_dataset(&data, &catalog, spec) else {
        issue(&mut report, "input.preparation_failed", None);
        return Ok(report);
    };
    if let Some(index) = spec.measure_index {
        let invalid = data
            .rows
            .iter()
            .zip(&rows)
            .filter(|(raw, row)| {
                !trim(&raw[columns[index]]).is_empty()
                    && aggregation::row_number(row, index).is_none()
            })
            .count();
        report["roles"][index]["numeric_checked"] = json!(true);
        report["roles"][index]["invalid_numeric_rows"] = json!(invalid);
    }
    let selected = population::apply(rows, &spec.filters, spec.family.as_ref());
    let matched = selected
        .family_selection
        .as_ref()
        .and_then(|family| family["matched_rows"].as_u64())
        .map_or(selected.rows.len(), |count| count as usize);
    report["population"] = counts(data.rows.len(), matched, selected.rows.len());
    Ok(report)
}
