use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
};

use serde_json::{Value, json};

use crate::{
    InspectError,
    catalog::Catalog,
    dataset::{self, Dataset},
    inputs::{NormalizedRow, filters_and_roles},
    normalize::{
        classification::{self, Level},
        multi_value,
    },
};

use super::{
    identity::{Identity, PersonKey, Resolver, text_ok},
    models::{Observation, ObservationDate},
    sidecars::{self, Snapshot, string_array},
    units,
};

pub(crate) const RAW_ROLES: &[&str] = &[
    "record_id",
    "inventor_ids",
    "inventor_names",
    "date",
    "publication_id",
    "application_id",
    "family_id",
    "classification",
    "applicant_ids",
    "source_ids",
];

pub(crate) fn option<'a>(params: &'a Value, key: &str, default: &'a str) -> &'a str {
    params[key].as_str().unwrap_or(default)
}

pub(crate) fn read_dataset(
    source: &OsStr,
    root: &OsStr,
    spec: &Value,
) -> Result<Dataset, InspectError> {
    let parameters = &spec["parameters"];
    if parameters["id_array_format"] != "native" {
        return dataset::read_v2(source, root);
    }
    let bindings = &spec["resolution"]["bindings"];
    let arrays = ["inventor_ids", "applicant_ids", "source_ids"]
        .iter()
        .filter_map(|key| bindings[*key].as_str().map(str::to_owned))
        .collect::<Vec<_>>();
    dataset::read_v2_with_arrays(source, root, &arrays)
}

fn build(
    dataset: &Dataset,
    spec: &Value,
    resolver: &Resolver,
) -> Result<Vec<Observation>, InspectError> {
    if dataset.rows.len() > 5000 {
        return Err(InspectError::Invalid);
    }
    let params = &spec["parameters"];
    let date_kind = option(params, "date_kind", "filing");
    let scheme = option(params, "classification_scheme", "IPC");
    let level = Level::parse(option(params, "classification_level", "full"))
        .ok_or(InspectError::Invalid)?;
    let bindings = spec["resolution"]["bindings"]
        .as_object()
        .ok_or(InspectError::Invalid)?;
    let catalog = Catalog::load().ok_or(InspectError::Invalid)?;
    let roles = bindings.keys().cloned().collect::<Vec<_>>();
    let ordinals = catalog
        .resolve_roles(&dataset.header, &roles, bindings, false)
        .map_err(|_| InspectError::Invalid)?
        .0;
    let index = |role: &str| {
        roles
            .iter()
            .position(|key| key == role)
            .map(|position| ordinals[position])
    };
    let [
        record,
        ids,
        names,
        date,
        publication,
        application,
        family,
        codes,
        applicants,
        sources,
    ] = [
        "record_id",
        "inventor_ids",
        "inventor_names",
        "date",
        "publication_id",
        "application_id",
        "family_id",
        "classification",
        "applicant_ids",
        "source_ids",
    ]
    .map(index);
    dataset
        .rows
        .iter()
        .enumerate()
        .map(|(ordinal, row)| {
            let get = |at: Option<usize>| at.map(|at| row[at].as_str());
            let present = |at| get(at).filter(|value| !value.is_empty()).map(str::to_owned);
            let get_array = |at| -> Result<Vec<String>, InspectError> {
                let values = string_array(get(at).unwrap_or_default())?;
                Ok(values
                    .into_iter()
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect())
            };
            let mut inventors = Vec::new();
            if let Some(ids) = get(ids) {
                for id in string_array(ids)? {
                    if let Some(identity) = resolver.resolve(Some(&id), None)? {
                        inventors.push(identity);
                    }
                }
            } else {
                let values = multi_value::split(get(names).unwrap_or_default(), false)?;
                if values.len() > 64 {
                    return Err(InspectError::Invalid);
                }
                for name in values {
                    if let Some(identity) = resolver.resolve(None, Some(name))? {
                        inventors.push(identity);
                    }
                }
            }
            let classifications = multi_value::split(get(codes).unwrap_or_default(), true)?
                .into_iter()
                .map(|raw| (scheme.to_owned(), classification::format(raw, level)))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            let observation = Observation {
                record_id: get(record).ok_or(InspectError::Invalid)?.to_owned(),
                inventors,
                date: ObservationDate::parse(get(date), date_kind)?,
                publication_id: present(publication),
                application_id: present(application),
                family_id: present(family),
                classifications,
                applicant_ids: get_array(applicants)?,
                source_ids: get_array(sources)?,
                ordinal: ordinal + 1,
            };
            observation.validate()?;
            Ok(observation)
        })
        .collect()
}

fn filter_values(row: &Observation, role: &str) -> Vec<String> {
    match role {
        "inventor_id" => row
            .inventors
            .iter()
            .filter(|p| p.key.0 == "id")
            .map(|p| p.key.1.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect(),
        "inventor_name" => row
            .inventors
            .iter()
            .map(|p| p.display.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect(),
        "year" => row
            .date
            .start
            .map(|date| vec![format!("{:04}", date.year)])
            .unwrap_or_default(),
        "record_id" => vec![row.record_id.clone()],
        "publication_id" => row.publication_id.iter().cloned().collect(),
        "application_id" => row.application_id.iter().cloned().collect(),
        "family_id" => row.family_id.iter().cloned().collect(),
        "applicant_id" => row.applicant_ids.clone(),
        "classification" => row
            .classifications
            .iter()
            .map(|(_, code)| code.clone())
            .collect(),
        _ => unreachable!("validated native population role"),
    }
}

pub(crate) type RecordIndex<'a> = BTreeMap<&'a str, &'a Observation>;
pub(crate) type IdentityIndex<'a> = BTreeMap<PersonKey, Vec<&'a Identity>>;

pub(crate) fn indexes<'a>(
    observations: &[&'a Observation],
) -> (RecordIndex<'a>, IdentityIndex<'a>) {
    let records = observations
        .iter()
        .map(|&row| (row.record_id.as_str(), row))
        .collect::<RecordIndex<'_>>();
    let mut identities = IdentityIndex::new();
    for row in records.values() {
        for person in &row.inventors {
            identities
                .entry(person.key.clone())
                .or_default()
                .push(person);
        }
    }
    (records, identities)
}

pub(crate) struct Execution {
    pub full: Vec<Observation>,
    pub selected: Vec<usize>,
    pub snapshot: Option<Snapshot>,
    pub coverage: Value,
    pub patent_sha256: String,
}

impl Execution {
    pub fn rows(&self) -> Vec<&Observation> {
        self.selected
            .iter()
            .map(|&index| &self.full[index])
            .collect()
    }
}

pub(crate) fn execute(
    source: &OsStr,
    root: &OsStr,
    spec: &Value,
    dataset: Option<Dataset>,
) -> Result<Execution, InspectError> {
    let params = &spec["parameters"];
    let auxiliary = params.get("auxiliary");
    if let Some(auxiliary) = auxiliary {
        sidecars::approve_paths(auxiliary)?;
    }
    let dataset = match dataset {
        Some(dataset) => dataset,
        None => read_dataset(source, root, spec)?,
    };
    let mut full = build(&dataset, spec, &Resolver::default())?;
    let snapshot = if let Some(auxiliary) = auxiliary {
        let raw_ids = full
            .iter()
            .flat_map(|row| row.inventors.iter().filter_map(|item| item.raw_id.clone()))
            .collect::<BTreeSet<_>>();
        let record_ids = full
            .iter()
            .map(|row| row.record_id.clone())
            .collect::<BTreeSet<_>>();
        if raw_ids.iter().any(|id| !text_ok(id, false)) {
            return Err(InspectError::Invalid);
        }
        let snapshot = sidecars::read(auxiliary, root, &raw_ids, &record_ids)?;
        full = build(&dataset, spec, &snapshot.resolver()?)?;
        snapshot.validate_observations(&full, &raw_ids)?;
        Some(snapshot)
    } else {
        None
    };
    full.sort_by(|a, b| a.record_id.cmp(&b.record_id));
    units::form(&full.iter().collect::<Vec<_>>(), "records")?;
    let mut roles = Vec::new();
    let filters =
        filters_and_roles(&spec["population"], &mut roles).ok_or(InspectError::Invalid)?;
    let selected = full
        .iter()
        .enumerate()
        .filter_map(|(index, row)| {
            let normalized = NormalizedRow {
                ordinal: row.ordinal,
                values: roles.iter().map(|role| filter_values(row, role)).collect(),
                family_id: String::new(),
                date: String::new(),
            };
            filters
                .iter()
                .all(|filter| filter.accepts(&normalized))
                .then_some(index)
        })
        .collect::<Vec<_>>();
    let retained = selected
        .iter()
        .map(|&index| &full[index])
        .collect::<Vec<_>>();
    let coverage = json!({
        "input_rows": full.len(),"included_rows": selected.len(),"filtered_rows": full.len() - selected.len(),
        "missing_inventors":retained.iter().filter(|row|row.inventors.is_empty()).count(),
        "missing_date":retained.iter().filter(|row|row.date.start.is_none()).count(),
        "missing_applicants":retained.iter().filter(|row|row.applicant_ids.is_empty()).count(),
        "missing_classification":retained.iter().filter(|row|row.classifications.is_empty()).count(),
    });
    Ok(Execution {
        full,
        selected,
        snapshot,
        coverage,
        patent_sha256: dataset.content_sha256,
    })
}
