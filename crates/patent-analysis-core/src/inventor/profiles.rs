use std::collections::{BTreeMap, BTreeSet};

use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{ToPrimitive, Zero};
use serde_json::{Value, json};

use crate::InspectError;

use super::{
    identity::{PersonKey, eligible, person_json, token},
    models::{Classification, Observation},
    numeric::{checked, exact, finish, fsum, round_float, round_ratio},
    prepare::{IdentityIndex, RecordIndex, indexes, option},
    units::{self, Unit},
};

type Counts = BTreeMap<(PersonKey, Classification), (BigRational, usize)>;

struct Incidence {
    columns: BTreeSet<Classification>,
    counts: Counts,
    missing: usize,
}

fn incidence(
    units: &[Unit],
    records: &RecordIndex<'_>,
    person_weight: &str,
    code_weight: &str,
) -> Result<Incidence, InspectError> {
    let columns = records
        .values()
        .flat_map(|row| row.classifications.iter().cloned())
        .collect::<BTreeSet<_>>();
    if columns.len() > 128 || columns.iter().map(|c| &c.0).collect::<BTreeSet<_>>().len() > 1 {
        return Err(InspectError::Invalid);
    }
    let mut counts: Counts = BTreeMap::new();
    let mut missing = 0;
    for unit in units {
        let mut codes = BTreeMap::<PersonKey, BTreeSet<_>>::new();
        for record in &unit.records {
            let row = records[record.as_str()];
            for person in row.inventor_keys() {
                codes
                    .entry(person)
                    .or_default()
                    .extend(row.classifications.iter());
            }
        }
        let person_value = units::weight(unit.people.len(), person_weight == "fractional");
        for person in &unit.people {
            let observed = codes.get(person).filter(|codes| !codes.is_empty());
            let Some(observed) = observed else {
                missing += 1;
                continue;
            };
            let value = &person_value * units::weight(observed.len(), code_weight == "fractional");
            for &code in observed {
                let (count, hits) = counts.entry((person.clone(), code.clone())).or_default();
                *count = checked(&*count + &value)?;
                *hits += 1;
            }
        }
    }
    Ok(Incidence {
        columns,
        counts,
        missing,
    })
}

fn to_f64(value: &BigRational) -> Result<f64, InspectError> {
    value
        .to_f64()
        .filter(|value| value.is_finite())
        .ok_or(InspectError::Invalid)
}

fn add_fields(node: &mut Value, fields: Value) {
    let Value::Object(fields) = fields else {
        unreachable!()
    };
    node.as_object_mut().unwrap().extend(fields);
}

fn summaries(
    incidence: &Incidence,
    identities: &IdentityIndex<'_>,
    activity: &BTreeMap<PersonKey, BigRational>,
) -> Result<(Vec<Value>, BTreeMap<PersonKey, BigRational>), InspectError> {
    let mut totals = BTreeMap::<PersonKey, BigRational>::new();
    for ((person, _), (count, _)) in &incidence.counts {
        let total = totals.entry(person.clone()).or_default();
        *total = checked(&*total + count)?;
    }
    let mut profiles = Vec::new();
    let zero = BigRational::zero();
    for (person, entries) in identities {
        let selected = incidence
            .columns
            .iter()
            .filter_map(|code| membership(incidence, person, code).map(|(count, _)| (code, count)))
            .collect::<Vec<_>>();
        let denominator = totals.get(person).unwrap_or(&zero);
        let mut profile = person_json(person, entries);
        let mut entropy = None;
        let mut hhi = None;
        if !selected.is_empty() {
            let shares = selected
                .iter()
                .map(|(_, count)| to_f64(&(*count / denominator)))
                .collect::<Result<Vec<_>, _>>()?;
            entropy = Some(round_float(-fsum(
                shares.iter().map(|share| share * share.log2()),
            )?)?);
            hhi = Some(round_float(fsum(
                shares.iter().map(|share| share * share),
            )?)?);
        }
        let predominant = selected
            .iter()
            .min_by(|(code_a, a), (code_b, b)| b.cmp(a).then_with(|| code_a.cmp(code_b)))
            .map(|(code, _)| *code);
        add_fields(
            &mut profile,
            json!({
                "eligible":eligible(person),"activity":exact(&activity[person])?,
                "classification_total":exact(denominator)?,"entropy":entropy,"hhi":hhi,
                "predominant_classification":predominant,
                "undefined_reason": selected.is_empty().then_some("missing_classification"),
            }),
        );
        profiles.push(profile);
    }
    Ok((profiles, totals))
}

fn membership<'a>(
    incidence: &'a Incidence,
    person: &PersonKey,
    code: &Classification,
) -> Option<&'a (BigRational, usize)> {
    incidence.counts.get(&(person.clone(), code.clone()))
}

pub(crate) fn technology(
    units: &[Unit],
    observations: &[&Observation],
    params: &Value,
) -> Result<Value, InspectError> {
    let (records, identities) = indexes(observations);
    let person_weight = option(params, "person_weight", "full");
    let code_weight = option(params, "classification_weight", "full");
    let incidence = incidence(units, &records, person_weight, code_weight)?;
    let mut totals = BTreeMap::<Classification, BigRational>::new();
    for ((_, code), (count, _)) in &incidence.counts {
        let total = totals.entry(code.clone()).or_default();
        *total = checked(&*total + count)?;
    }
    let mass = checked(totals.values().cloned().sum::<BigRational>())?;
    let weights = units::aggregate(units, person_weight, "joint_unit_count");
    let (profiles, denominators) = summaries(&incidence, &identities, &weights.people)?;
    let zero = BigRational::zero();
    let classifications = incidence.columns.iter().map(|code| {
        let total = totals.get(code).unwrap_or(&zero);
        Ok(json!({"classification":code,"count":exact(total)?,
            "reference_share":if mass.is_zero() { None } else { Some(round_ratio(&(total/&mass))?) }}))
    }).collect::<Result<Vec<Value>,InspectError>>()?;
    let cells = incidence
        .counts
        .iter()
        .map(|((person, code), (count, evidence))| {
            let share = count / &denominators[person];
            let reference = &totals[code] / &mass;
            Ok(
                json!({"person_token":token(person),"classification":code,"count":exact(count)?,
            "unit_count":evidence,"share":round_ratio(&share)?,
            "relative_specialization":round_ratio(&(share/reference))?}),
            )
        })
        .collect::<Result<Vec<Value>, InspectError>>()?;
    finish(
        json!({
            "profiles":profiles,"cells":cells,"classifications":classifications,
            "basis":{"unit":(!units.is_empty()).then_some(option(params,"unit","records")),
                "person_weight":person_weight,"classification_weight":code_weight,
                "reference":"all_person_witnessed_classification_contributions",
                "classification_denominator":"person_witnessed_unit_codes","precision":12},
            "coverage":{"units":units.len(),"records":records.len(),"missing_classification_memberships":incidence.missing,
                "ambiguous_people":identities.keys().filter(|key|!eligible(key)).count(),"classification_mass":exact(&mass)?},
        }),
        0,
    )
}

pub(crate) fn similarity(
    units: &[Unit],
    observations: &[&Observation],
    params: &Value,
) -> Result<Value, InspectError> {
    let (records, identities) = indexes(observations);
    let person_weight = option(params, "person_weight", "full");
    let code_weight = option(params, "classification_weight", "full");
    let feature = option(params, "feature", "composition");
    let incidence = incidence(units, &records, person_weight, code_weight)?;
    let people = identities.keys().collect::<Vec<_>>();
    let eligible_people = people.iter().filter(|key| eligible(key)).count();
    if people.len() * (people.len() + 1) / 2 * 100 > 200 * 1024 {
        return Err(InspectError::Invalid);
    }
    let inverse = incidence
        .columns
        .iter()
        .map(|code| {
            let frequency = people
                .iter()
                .filter(|person| eligible(person) && membership(&incidence, person, code).is_some())
                .count();
            1.0 + ((1 + eligible_people) as f64 / (1 + frequency) as f64).ln()
        })
        .collect::<Vec<_>>();
    let zero = BigRational::from_integer(BigInt::from(0));
    let mut vectors = Vec::new();
    let mut norms = Vec::new();
    let mut features = Vec::new();
    for &person in &people {
        let mut vector = incidence
            .columns
            .iter()
            .map(|code| {
                to_f64(membership(&incidence, person, code).map_or(&zero, |(count, _)| count))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let total = fsum(vector.iter().copied())?;
        if feature == "composition" && total != 0.0 {
            for value in &mut vector {
                *value /= total;
            }
        } else if feature == "tfidf" {
            for (value, weight) in vector.iter_mut().zip(&inverse) {
                *value *= weight;
            }
        }
        let norm = fsum(vector.iter().map(|value| value * value))?.sqrt();
        let reason = if !eligible(person) {
            Some("ambiguous_identity")
        } else if norm == 0.0 {
            Some("zero_vector")
        } else {
            None
        };
        let mut result = person_json(person, &identities[person]);
        add_fields(
            &mut result,
            json!({"values":vector.iter().map(|&v|round_float(v)).collect::<Result<Vec<_>,_>>()?,
            "undefined_reason":reason}),
        );
        features.push(result);
        norms.push(if reason.is_none() { norm } else { 0.0 });
        vectors.push(vector);
    }
    let mut similarities = Vec::new();
    for (left, &person) in people.iter().enumerate() {
        for right in left..people.len() {
            let cosine = if norms[left] == 0.0 || norms[right] == 0.0 {
                None
            } else {
                let dot = fsum(
                    vectors[left]
                        .iter()
                        .zip(&vectors[right])
                        .map(|(a, b)| a * b),
                )?;
                let value = dot / (norms[left] * norms[right]);
                if !(-1e-12..=1.0 + 1e-12).contains(&value) {
                    return Err(InspectError::Invalid);
                }
                Some(round_float(value.clamp(0.0, 1.0))?)
            };
            let shared = incidence
                .columns
                .iter()
                .zip(&vectors[left])
                .zip(&vectors[right])
                .filter_map(|((code, &a), &b)| (a > 0.0 && b > 0.0).then_some(code))
                .collect::<Vec<_>>();
            similarities.push(
                json!({"source":token(person),"target":token(people[right]),"cosine":cosine,
                "undefined_reason":cosine.is_none().then_some("undefined_profile"),
                "shared_classifications":shared}),
            );
        }
    }
    let weights = units::aggregate(units, person_weight, "joint_unit_count");
    let (profiles, _) = summaries(&incidence, &identities, &weights.people)?;
    let mut edges = Vec::new();
    if params["co_inventor_overlay"] == true {
        for ((left, right), value) in &weights.pairs {
            if eligible(left) && eligible(right) {
                edges.push(
                    json!({"source":token(left),"target":token(right),"weight":exact(value)?}),
                );
            }
        }
    }
    finish(
        json!({
            "features":features,"profiles":profiles,"classifications":incidence.columns,
            "similarities":similarities,"co_inventor_edges":edges,
            "basis":{"feature":feature,"person_weight":person_weight,"classification_weight":code_weight,
                "precision":12,"distance":"unit_vector_chord","pair_storage":"upper_triangle_with_diagonal",
                "tfidf":"count_times_1_plus_ln_smoothed_eligible_document_frequency"},
            "coverage":{"people":people.len(),"undefined_profiles":norms.iter().filter(|&&v|v==0.0).count()},
        }),
        0,
    )
}
