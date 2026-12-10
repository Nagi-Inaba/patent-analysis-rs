use std::collections::{BTreeMap, BTreeSet};

use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::One;

use crate::InspectError;

use super::{
    identity::{PersonKey, text_ok},
    models::{Classification, Observation},
};

pub(crate) type Pair = (PersonKey, PersonKey);

pub(crate) struct Unit {
    pub id: String,
    pub records: Vec<String>,
    pub people: Vec<PersonKey>,
    pub pairs: BTreeMap<Pair, Vec<String>>,
    pub codes: Vec<Classification>,
    pub applicants: Vec<String>,
    pub sources: Vec<String>,
}

pub(crate) fn form(observations: &[&Observation], mode: &str) -> Result<Vec<Unit>, InspectError> {
    if observations.len() > 5000 {
        return Err(InspectError::Invalid);
    }
    let mut grouped = BTreeMap::<&str, Vec<&Observation>>::new();
    let mut records = BTreeMap::<&str, &Observation>::new();
    let mut publications = BTreeMap::<&str, &Observation>::new();
    let mut people = BTreeSet::new();
    let mut pair_count = 0;
    for &observation in observations {
        let id = match mode {
            "records" => Some(observation.record_id.as_str()),
            "publication" => observation.publication_id.as_deref(),
            "application" => observation.application_id.as_deref(),
            "family" => observation.family_id.as_deref(),
            _ => None,
        }
        .ok_or(InspectError::Invalid)?;
        if let Some(previous) = records.get(observation.record_id.as_str()) {
            if !previous.same_evidence(observation) {
                return Err(InspectError::Invalid);
            }
            continue;
        }
        records.insert(&observation.record_id, observation);
        if let Some(publication) = &observation.publication_id {
            let previous = publications.entry(publication).or_insert(observation);
            if !previous.same_evidence(observation) {
                return Err(InspectError::Invalid);
            }
        }
        let keys = observation.inventor_keys();
        pair_count += keys.len() * keys.len().saturating_sub(1) / 2;
        people.extend(keys);
        if people.len() > 1000 || pair_count > 50_000 {
            return Err(InspectError::Invalid);
        }
        grouped.entry(id).or_default().push(observation);
    }
    grouped
        .into_iter()
        .map(|(id, rows)| {
            let mut pairs = BTreeMap::<Pair, BTreeSet<String>>::new();
            let mut people = BTreeSet::new();
            for row in &rows {
                let keys = row.inventor_keys();
                for (index, left) in keys.iter().enumerate() {
                    for right in &keys[index + 1..] {
                        pairs
                            .entry((left.clone(), right.clone()))
                            .or_default()
                            .insert(row.record_id.clone());
                    }
                }
                people.extend(keys);
            }
            if people.iter().any(|key| !text_ok(&key.1, false)) {
                return Err(InspectError::Invalid);
            }
            let ordered = |values: BTreeSet<String>| values.into_iter().collect::<Vec<_>>();
            Ok(Unit {
                id: id.to_owned(),
                records: ordered(rows.iter().map(|row| row.record_id.clone()).collect()),
                people: people.into_iter().collect(),
                pairs: pairs
                    .into_iter()
                    .map(|(pair, evidence)| (pair, ordered(evidence)))
                    .collect(),
                codes: rows
                    .iter()
                    .flat_map(|row| row.classifications.iter().cloned())
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect(),
                applicants: ordered(
                    rows.iter()
                        .flat_map(|row| row.applicant_ids.iter().cloned())
                        .collect(),
                ),
                sources: ordered(
                    rows.iter()
                        .flat_map(|row| row.source_ids.iter().cloned())
                        .collect(),
                ),
            })
        })
        .collect()
}

pub(crate) struct Contributions {
    pub people: BTreeMap<PersonKey, BigRational>,
    pub pairs: BTreeMap<Pair, BigRational>,
    pub person_units: usize,
    pub pair_units: usize,
}

pub(crate) fn weight(count: usize, fractional: bool) -> BigRational {
    if fractional && count != 0 {
        BigRational::new(BigInt::one(), BigInt::from(count))
    } else {
        BigRational::one()
    }
}

pub(crate) fn aggregate(units: &[Unit], person_weight: &str, pair_weight: &str) -> Contributions {
    let mut result = Contributions {
        people: BTreeMap::new(),
        pairs: BTreeMap::new(),
        person_units: 0,
        pair_units: 0,
    };
    for unit in units {
        let person = weight(unit.people.len(), person_weight == "fractional");
        let pair = weight(unit.pairs.len(), pair_weight == "unit_pair_fractional");
        result.person_units += usize::from(!unit.people.is_empty());
        result.pair_units += usize::from(!unit.pairs.is_empty());
        for id in &unit.people {
            *result.people.entry(id.clone()).or_default() += &person;
        }
        for id in unit.pairs.keys() {
            *result.pairs.entry(id.clone()).or_default() += &pair;
        }
    }
    result
}
