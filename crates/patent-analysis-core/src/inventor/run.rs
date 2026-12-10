use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
};

use serde_json::{Value, json};

use crate::{InspectError, canonical_v2::canonical_bytes};

use super::{
    activity, citations, contract,
    identity::{Identity, PersonKey, person_json},
    mobility, mobility_evidence, mobility_flows, network,
    prepare::{self, option},
    profiles, units,
};

pub(crate) fn analyze(source: &OsStr, root: &OsStr, spec: &Value) -> Result<Value, InspectError> {
    let id = spec["analysis_id"].as_str().unwrap();
    let params = &spec["parameters"];
    let mode = option(params, "unit", "records");
    let execution = prepare::execute(source, root, spec, None)?;
    let rows = execution.rows();
    let mut identities = BTreeMap::<PersonKey, Vec<&Identity>>::new();
    let mut codes = BTreeSet::new();
    let mut years = BTreeSet::new();
    for row in &rows {
        for identity in &row.inventors {
            identities
                .entry(identity.key.clone())
                .or_default()
                .push(identity);
        }
        codes.extend(&row.classifications);
        if let Some(date) = row.date.start {
            years.insert(date.year);
        }
    }
    let annual = matches!(
        id,
        "inventor-activity.v1" | "inventor-cluster-flow.v1" | "inventor-impact.v1"
    ) || contract::mobility(id);
    if rows.len() > 5000
        || identities.len() > 200
        || codes.len() > 128
        || (annual
            && years
                .first()
                .zip(years.last())
                .is_some_and(|(first, last)| last - first + 1 > 30))
    {
        return Err(InspectError::Invalid);
    }
    let units = units::form(&rows, mode)?;
    let statistics = match id {
        "inventor-network.v1" => network::compute(&units, &rows, params),
        "inventor-ego-network.v1" => network::ego(&units, &rows, params),
        "inventor-technology.v1" => profiles::technology(&units, &rows, params),
        "inventor-activity.v1" => activity::compute(&units, &rows, params),
        "inventor-cluster-flow.v1" => activity::cluster_flow(&units, &rows, params),
        "inventor-similarity.v1" => profiles::similarity(&units, &rows, params),
        "inventor-impact.v1" => citations::compute(&units, &rows, params, &execution),
        "inventor-mobility.v1" => mobility::compute(&rows, params, execution.snapshot.as_ref()),
        "inventor-mobility-flow.v1" => mobility_flows::compute(
            mobility::compute(&rows, params, execution.snapshot.as_ref())?,
            params,
        ),
        "inventor-mobility-evidence.v1" => mobility_evidence::compute(
            mobility::compute(&rows, params, execution.snapshot.as_ref())?,
            params,
        ),
        _ => unreachable!("validated native inventor analysis"),
    }?;
    if canonical_bytes(&statistics)
        .map_err(|_| InspectError::Invalid)?
        .len()
        > 200 * 1024
    {
        return Err(InspectError::Invalid);
    }
    let identity_evidence = identities
        .iter()
        .map(|(key, entries)| person_json(key, entries))
        .collect::<Vec<_>>();
    let mut data = json!({
        "schema_version":"1.0.0","analysis_id":id,"algorithm_version":"1.0.0",
        "statistics":statistics,"input_coverage":execution.coverage,"identity_evidence":identity_evidence,
        "family_basis":{"family_mode":"records","unit":mode},
        "provenance":{"patent_sha256":execution.patent_sha256,
            "sidecar_state":if execution.snapshot.is_some() {"provided"} else {"input_not_provided"},
            "sidecars":execution.snapshot.as_ref().map_or(&[][..],|value|value.receipts.as_slice())},
    });
    if id == "inventor-impact.v1" {
        data["citation_evidence"] = citations::evidence(&rows, params, &execution);
    }
    if canonical_bytes(&data)
        .map_err(|_| InspectError::Invalid)?
        .len()
        > 256 * 1024
    {
        return Err(InspectError::Invalid);
    }
    Ok(json!({
        "analysis_id":id,"algorithm_version":"1.0.0","result_variant":contract::variant(id).unwrap(),
        "population":{"input_rows":execution.full.len(),"analyzed_rows":rows.len(),"excluded_rows":execution.full.len()-rows.len()},
        "data":data,"warnings":["Patent associations do not confirm employment or departments."],
    }))
}
