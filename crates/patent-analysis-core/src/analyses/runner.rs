use std::ffi::OsStr;

use serde_json::{Value, json};

use crate::{
    InspectError, canonical_v2,
    contracts::{self, ValidatedSpec, native_schema, schemas},
    errors::AnalysisContractError,
    inputs, population,
};

const MAX_RESULT: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunError {
    Input(InspectError),
    Contract(AnalysisContractError),
    Internal,
}

pub fn analyze(source: &OsStr, root: &OsStr, spec: &ValidatedSpec) -> Result<Value, RunError> {
    analyze_with_as_of(source, root, spec, None)
}

pub fn analyze_with_as_of(
    source: &OsStr,
    root: &OsStr,
    spec: &ValidatedSpec,
    override_date: Option<&str>,
) -> Result<Value, RunError> {
    run(source, root, spec, override_date, None)
}

#[derive(Default)]
pub struct Lineage {
    pub column_bindings: Value,
    pub year_range: Option<(i64, i64)>,
}

pub fn analyze_recorded(
    source: &OsStr,
    root: &OsStr,
    spec: &ValidatedSpec,
    override_date: Option<&str>,
) -> Result<(Value, Lineage), RunError> {
    let mut lineage = Lineage::default();
    let result = run(source, root, spec, override_date, Some(&mut lineage))?;
    Ok((result, lineage))
}

fn run(
    source: &OsStr,
    root: &OsStr,
    spec: &ValidatedSpec,
    override_date: Option<&str>,
    mut lineage: Option<&mut Lineage>,
) -> Result<Value, RunError> {
    let as_of = super::publication_lag::as_of(spec.analysis_id(), spec.document(), override_date)
        .map_err(RunError::Contract)?;
    let spec = match spec {
        ValidatedSpec::Legacy(spec) => {
            if let Some(lineage) = lineage {
                lineage.column_bindings = json!({"dimension": spec.document["dimension"]});
                if spec.document["measure"]["mode"] != "count" {
                    lineage.column_bindings["measure"] = spec.document["measure"]["column"].clone();
                }
            }
            return super::legacy_ranking::analyze(source, root, spec);
        }
        ValidatedSpec::Native(spec) => {
            if let Some(lineage) = lineage {
                lineage.column_bindings = spec["resolution"]["bindings"].clone();
            }
            let result =
                crate::inventor::run::analyze(source, root, spec).map_err(RunError::Input)?;
            return validate_result(spec["analysis_id"].as_str().unwrap(), &result)
                .map_err(RunError::Contract);
        }
        ValidatedSpec::V2(spec) => spec,
    };
    let runtime = contracts::runtime_spec(spec).map_err(RunError::Contract)?;
    let spec = runtime.as_ref().unwrap_or(spec);
    let (input_rows, rows) = inputs::load_rows(
        source,
        root,
        spec,
        lineage.as_mut().map(|lineage| &mut lineage.column_bindings),
    )
    .map_err(RunError::Input)?;
    let population = population::apply(rows, &spec.filters, spec.family.as_ref());
    let params = &spec.document["parameters"];
    let id = spec.document["analysis_id"].as_str().unwrap();
    if let Some(definition) = contracts::registry::text(id) {
        let (eligible, data) =
            crate::text::compute(definition, &population, spec).map_err(RunError::Contract)?;
        let result = super::basic_helpers::envelope(
            id,
            definition.variant(),
            input_rows,
            eligible,
            population,
            data,
        );
        return validate_result(id, &result).map_err(RunError::Contract);
    }
    if let Some(definition) = contracts::registry::portfolio(id) {
        let result = super::portfolio::analyze(definition, id, input_rows, population, spec)
            .map_err(RunError::Contract)?;
        return validate_result(id, &result).map_err(RunError::Contract);
    }
    if let Some(definition) = contracts::registry::advanced(id) {
        let entry_exit = if id == "entry-exit.v1" && (as_of.is_some() || lineage.is_some()) {
            super::publication_lag::entry_exit_span(spec, &population)
        } else {
            None
        };
        if let Some(lineage) = lineage {
            lineage.year_range = entry_exit;
        }
        let mut result = super::advanced::analyze(id, definition, input_rows, population, spec)
            .map_err(|_| RunError::Input(InspectError::Invalid))?;
        if let Some(as_of) = as_of {
            super::publication_lag::annotate(id, params, &mut result, as_of, entry_exit);
        }
        return validate_result(id, &result).map_err(RunError::Contract);
    }
    let roles = &spec.roles;
    let mut result = match id {
        "composition.v1" => super::composition::analyze(input_rows, population, spec),
        "ranking.v2" => super::ranking::analyze(params, input_rows, population, roles),
        "matrix.v1" => super::matrix::analyze(params, input_rows, population, roles),
        "timeline.v1" => super::timeline::analyze(params, input_rows, population, roles),
        "growth.v1" => super::growth::analyze(params, input_rows, population, roles),
        "concentration.v1" => super::concentration::analyze(params, input_rows, population, roles),
        "lifecycle.v1" => super::lifecycle::analyze(params, input_rows, population, roles),
        _ => unreachable!("only migrated definitions are dispatched"),
    }
    .map_err(|error| {
        if error.0 == "series_order must match the selected top series exactly" {
            RunError::Internal
        } else {
            RunError::Contract(error)
        }
    })?;
    if let Some(as_of) = as_of {
        super::publication_lag::annotate(id, params, &mut result, as_of, None);
    }
    validate_result(id, &result).map_err(RunError::Contract)
}

fn validate_result(id: &str, result: &Value) -> Result<Value, AnalysisContractError> {
    let invalid = AnalysisContractError("registered analysis returned an invalid result");
    let canonical = canonical_v2::canonical_bytes(result).map_err(|_| invalid)?;
    if canonical.len() > MAX_RESULT {
        return Err(AnalysisContractError(
            "registered analysis result exceeds the canonical byte limit",
        ));
    }
    let normalized = canonical_v2::parse(&canonical, true).map_err(|_| invalid)?;
    let (name, version) = id.split_once('.').unwrap();
    let native = crate::inventor::contract::variant(id).is_some();
    let definition = format!("{name}-result-{version}.schema.json");
    let conforms = if native {
        native_schema::valid(&definition, &normalized["data"])
    } else {
        schemas::named_valid(&definition, &normalized["data"])
    };
    if !conforms {
        return Err(AnalysisContractError(
            "registered analysis result violates its definition schema",
        ));
    }
    let conforms = if native {
        native_schema::valid("analysis-result-v2.schema.json", &normalized)
    } else {
        schemas::valid(&schemas::RESULT, &normalized)
    };
    if !conforms {
        return Err(AnalysisContractError(
            "registered analysis result violates the common result schema",
        ));
    }
    Ok(normalized)
}
