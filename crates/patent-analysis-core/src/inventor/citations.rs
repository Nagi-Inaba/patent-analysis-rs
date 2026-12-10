use std::collections::{BTreeMap, BTreeSet};

use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::Zero;
use serde_json::{Value, json};

use crate::InspectError;

use super::{
    identity::{eligible, person_json, token},
    models::{Classification, Observation, ObservationDate},
    numeric::{checked, exact, finish},
    prepare::{Execution, RecordIndex, indexes, option},
    units::{self, Unit},
};

#[derive(Clone, PartialEq, Eq)]
struct Citation<'a> {
    count: Option<u64>,
    citing: Option<Vec<&'a str>>,
}

type CitationIndex<'a> = BTreeMap<&'a str, Citation<'a>>;

fn citations<'a>(
    evidence: &[&'a Value],
    records: &RecordIndex<'_>,
    snapshot: &str,
) -> Result<(CitationIndex<'a>, usize), InspectError> {
    let mut selected = BTreeMap::new();
    let mut all = BTreeMap::new();
    for &row in evidence {
        let id = row["record_id"].as_str().ok_or(InspectError::Invalid)?;
        let date = row["snapshot_date"].as_str().ok_or(InspectError::Invalid)?;
        if !records.contains_key(id)
            || ObservationDate::parse(Some(date), "citation_snapshot")?
                .start
                .is_none()
        {
            return Err(InspectError::Invalid);
        }
        let value = Citation {
            count: row["count"].as_u64(),
            citing: row["citing_ids"]
                .as_array()
                .map(|values| values.iter().map(|value| value.as_str().unwrap()).collect()),
        };
        if all.entry((id, date)).or_insert_with(|| value.clone()) != &value {
            return Err(InspectError::Invalid);
        }
        if date == snapshot {
            selected.insert(id, value);
        }
    }
    let ignored = all.keys().filter(|(_, date)| *date != snapshot).count();
    Ok((selected, ignored))
}

fn citation_counts(
    units: &[Unit],
    selected: &CitationIndex<'_>,
    basis: &str,
    representatives: &Value,
) -> Result<Vec<Option<u64>>, InspectError> {
    if basis == "representative_record"
        && representatives
            .as_object()
            .is_none_or(|rows| rows.len() != units.len())
    {
        return Err(InspectError::Invalid);
    }
    units
        .iter()
        .map(|unit| match basis {
            "representative_record" => {
                let record = representatives[unit.id.as_str()]
                    .as_str()
                    .ok_or(InspectError::Invalid)?;
                if !unit.records.iter().any(|id| id == record) {
                    return Err(InspectError::Invalid);
                }
                Ok(selected.get(record).and_then(|value| value.count))
            }
            "unique_citing_ids" => {
                let mut distinct = BTreeSet::<&str>::new();
                for record in &unit.records {
                    let Some(ids) = selected
                        .get(record.as_str())
                        .and_then(|value| value.citing.as_ref())
                    else {
                        return Ok(None);
                    };
                    distinct.extend(ids);
                }
                Ok(Some(distinct.len() as u64))
            }
            "record_counts" => {
                let known = unit
                    .records
                    .iter()
                    .filter_map(|id| selected.get(id.as_str()).and_then(|value| value.count))
                    .collect::<BTreeSet<_>>();
                if known.len() > 1 {
                    return Err(InspectError::Invalid);
                }
                Ok(known.first().copied())
            }
            _ => Err(InspectError::Invalid),
        })
        .collect()
}

fn rational(value: u64) -> BigRational {
    BigRational::from_integer(BigInt::from(value))
}

fn optional_exact(value: &BigRational, present: bool) -> Result<Option<Value>, InspectError> {
    present.then(|| exact(value)).transpose()
}

#[derive(Default)]
struct Cohort {
    weight: BigRational,
    weighted_citations: BigRational,
    units: usize,
}

struct UnitImpact {
    count: Option<u64>,
    year: Option<u16>,
    adjusted: Option<BigRational>,
    reasons: BTreeSet<&'static str>,
}

fn filing_year(unit: &Unit, records: &RecordIndex<'_>) -> (Option<u16>, Option<&'static str>) {
    let dates = unit
        .records
        .iter()
        .map(|id| &records[id.as_str()].date)
        .collect::<Vec<_>>();
    let (year, reason) = if dates.iter().any(|date| date.kind != "filing") {
        (None, Some("not_filing_date"))
    } else if dates.iter().any(|date| date.start.is_none()) {
        (None, Some("missing_filing_date"))
    } else {
        let first = dates[0].start.unwrap().year;
        if dates.iter().any(|date| date.start.unwrap().year != first) {
            (None, Some("multiple_filing_years"))
        } else {
            (Some(first), None)
        }
    };
    (
        year,
        reason.or_else(|| unit.codes.is_empty().then_some("missing_classification")),
    )
}

pub(crate) fn compute(
    units: &[Unit],
    observations: &[&Observation],
    params: &Value,
    execution: &Execution,
) -> Result<Value, InspectError> {
    let (records, identities) = indexes(observations);
    let unit_mode = option(params, "unit", "records");
    let person_weight = option(params, "person_weight", "full");
    let basis = option(params, "citation_basis", "record_counts");
    let snapshot = params["snapshot_date"].as_str().unwrap();
    let reps = &params["representative_records"];
    let min_units = params["min_cohort_units"].as_u64().unwrap_or(5) as usize;
    let largest_year = records
        .values()
        .filter_map(|row| row.date.start.map(|date| date.year))
        .max();
    let recent_start = params["recent_start_year"]
        .as_u64()
        .map(|year| year as u16)
        .or_else(|| largest_year.map(|year| year.saturating_sub(2).max(1)));
    let estimates = execution
        .snapshot
        .as_ref()
        .map_or(&[][..], |snap| snap.rows("citations"));
    let full = execution
        .full
        .iter()
        .map(|row| (row.record_id.as_str(), row))
        .collect::<RecordIndex<'_>>();
    citations(&estimates.iter().collect::<Vec<_>>(), &full, snapshot)?;
    let filtered = estimates
        .iter()
        .filter(|row| records.contains_key(row["record_id"].as_str().unwrap()))
        .collect::<Vec<_>>();
    let (selected, ignored) = citations(&filtered, &records, snapshot)?;
    let counts = citation_counts(units, &selected, basis, reps)?;

    let mut cohorts = BTreeMap::<(u16, Classification), Cohort>::new();
    let mut statistics = Vec::new();
    for (unit, count) in units.iter().zip(counts) {
        let (year, reason) = filing_year(unit, &records);
        if let (Some(count), Some(year), None) = (count, year, reason) {
            let weight = units::weight(unit.codes.len(), true);
            for code in &unit.codes {
                let cohort = cohorts.entry((year, code.clone())).or_default();
                cohort.weight += &weight;
                cohort.weighted_citations += &weight * rational(count);
                cohort.units += 1;
            }
        }
        let mut reasons = BTreeSet::new();
        reasons.extend(reason);
        if count.is_none() {
            reasons.insert(if basis == "unique_citing_ids" {
                "missing_citing_ids"
            } else {
                "missing_citations"
            });
        }
        statistics.push(UnitImpact {
            count,
            year,
            adjusted: None,
            reasons,
        });
    }
    let mut baselines = BTreeMap::new();
    let mut baseline_rows = Vec::new();
    for ((year, code), cohort) in cohorts {
        let denominator = checked(cohort.weight)?;
        let numerator = checked(cohort.weighted_citations)?;
        let mean = checked(numerator / &denominator)?;
        let reason = if cohort.units < min_units {
            Some("insufficient_cohort_units")
        } else if mean.is_zero() {
            Some("zero_cohort_mean")
        } else {
            None
        };
        baseline_rows.push(json!({"filing_year":year,"classification":code,"distinct_units":cohort.units,
            "reference_weight":exact(&denominator)?,"raw_mean":exact(&mean)?,"undefined_reason":reason}));
        baselines.insert((year, code), (mean, reason));
    }
    let mut unit_rows = Vec::new();
    for (unit, item) in units.iter().zip(&mut statistics) {
        if item.reasons.is_empty() {
            let mut value = BigRational::zero();
            let weight = units::weight(unit.codes.len(), true);
            let count = rational(item.count.unwrap());
            for code in &unit.codes {
                match baselines.get(&(item.year.unwrap(), code.clone())) {
                    Some((mean, None)) => value = checked(value + &count / mean * &weight)?,
                    Some((_, Some(reason))) => {
                        item.reasons.insert(reason);
                    }
                    None => {
                        item.reasons.insert("insufficient_cohort_units");
                    }
                }
            }
            if item.reasons.is_empty() {
                item.adjusted = Some(value);
            }
        }
        unit_rows.push(
            json!({"unit_id":unit.id,"record_ids":unit.records,"citation_count":item.count,
            "filing_year":item.year,"adjusted_value":item.adjusted.as_ref().map(exact).transpose()?,
            "undefined_reasons":item.reasons}),
        );
    }

    let contribution = units::aggregate(units, person_weight, "joint_unit_count");
    let mut people = Vec::new();
    let mut unplottable = Vec::new();
    let mut allocated = BigRational::zero();
    let mut reserved = BigRational::zero();
    for (person, entries) in &identities {
        let activity = &contribution.people[person];
        let mut known = BigRational::zero();
        let mut sum = BigRational::zero();
        let mut adjusted_sum = BigRational::zero();
        let mut recent = BigRational::zero();
        let mut recent_complete = recent_start.is_some();
        let mut complete = true;
        let mut reasons = BTreeSet::new();
        if !eligible(person) {
            reasons.insert("ambiguous_identity");
        }
        for (unit, item) in units
            .iter()
            .zip(&statistics)
            .filter(|(u, _)| u.people.binary_search(person).is_ok())
        {
            let weight = units::weight(unit.people.len(), person_weight == "fractional");
            if let Some(count) = item.count {
                known += &weight;
                sum = checked(sum + &weight * rational(count))?;
            } else {
                reasons.insert("missing_citations");
            }
            if let Some(adjustment) = &item.adjusted {
                adjusted_sum = checked(adjusted_sum + &weight * adjustment)?;
            } else {
                complete = false;
                reasons.extend(item.reasons.iter().copied());
            }
            let dates = unit
                .records
                .iter()
                .map(|id| records[id.as_str()])
                .filter(|row| row.inventors.iter().any(|p| p.key == *person))
                .map(|row| row.date.start)
                .collect::<Vec<_>>();
            let missing = dates.iter().any(Option::is_none);
            if missing {
                reasons.insert("missing_activity_date");
            }
            if recent_start.is_some_and(|year| dates.iter().flatten().any(|date| date.year >= year))
            {
                recent += &weight;
            } else if missing {
                recent_complete = false;
            }
        }
        allocated = checked(allocated + &sum)?;
        if !eligible(person) {
            reserved = checked(reserved + &sum)?;
        }
        let mut value = person_json(person, entries);
        let fields = json!({
            "activity":exact(activity)?,"known_citation_activity":exact(&known)?,
            "raw_sum":optional_exact(&sum,!known.is_zero())?,
            "raw_mean":if known.is_zero(){None}else{Some(exact(&(&sum/&known))?)},
            "adjusted_sum":optional_exact(&adjusted_sum,complete)?,
            "adjusted_mean":if complete{Some(exact(&(adjusted_sum/activity))?)}else{None},
            "recent_activity":optional_exact(&recent,recent_complete)?,
            "partial_citation_coverage":known != *activity,"unplottable_reasons":reasons,
        });
        value
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        if !reasons.is_empty() {
            unplottable.push(json!({"person_token":token(person),"reasons":reasons}));
        }
        people.push(value);
    }
    let representatives = reps
        .as_object()
        .into_iter()
        .flat_map(|values| values.iter())
        .collect::<BTreeMap<_, _>>()
        .into_iter()
        .map(|(unit, record)| json!({"unit_id":unit,"record_id":record}))
        .collect::<Vec<_>>();
    let unit_total = statistics
        .iter()
        .filter_map(|value| value.count)
        .map(rational)
        .sum::<BigRational>();
    let unallocated = statistics
        .iter()
        .zip(units)
        .filter(|(_, unit)| unit.people.is_empty())
        .filter_map(|(value, _)| value.count)
        .map(rational)
        .sum::<BigRational>();
    finish(
        json!({
            "people":people,"units":unit_rows,"cohorts":baseline_rows,"unplottable":unplottable,
            "basis":{"unit":(!units.is_empty()).then_some(unit_mode),"snapshot_date":snapshot,
                "citation_basis":basis,"person_weight":person_weight,"representative_records":representatives,
                "min_cohort_units":min_units,"recent_start_year":recent_start,
                "cohort":"same_snapshot_filing_year_observed_unit_classifications",
                "classification_reference_weight":"fractional_unit_codes","raw_mean_denominator":"known_citation_activity",
                "self_citation_information":"unknown","precision":12,
                "interpretation":"patent_citations_not_personal_ability_or_employment_quality"},
            "coverage":{"units":units.len(),"known_citation_units":statistics.iter().filter(|v|v.count.is_some()).count(),
                "missing_citation_units":statistics.iter().filter(|v|v.count.is_none()).count(),
                "known_zero_units":statistics.iter().filter(|v|v.count==Some(0)).count(),
                "other_snapshot_record_entries":ignored,
                "selected_source_ids":filtered.iter().filter(|row|row["snapshot_date"]==snapshot)
                    .flat_map(|row| row["source_ids"].as_array().unwrap().iter().map(|value|value.as_str().unwrap()))
                    .collect::<BTreeSet<_>>(),
                "ambiguous_people":identities.keys().filter(|key|!eligible(key)).count(),
                "unit_citation_sum":exact(&unit_total)?,"allocated_citation_sum":exact(&allocated)?,
                "reserved_ambiguous_citations":exact(&reserved)?,"unallocated_missing_person_citations":exact(&unallocated)?},
        }),
        0,
    )
}

pub(crate) fn evidence(
    observations: &[&Observation],
    params: &Value,
    execution: &Execution,
) -> Value {
    let snapshot = params["snapshot_date"].as_str().unwrap();
    let rows = execution
        .snapshot
        .as_ref()
        .map_or(&[][..], |snap| snap.rows("citations"));
    let mut by_record = BTreeMap::<&str, Vec<&Value>>::new();
    for row in rows.iter().filter(|row| row["snapshot_date"] == snapshot) {
        by_record
            .entry(row["record_id"].as_str().unwrap())
            .or_default()
            .push(row);
    }
    let ids = observations
        .iter()
        .map(|row| row.record_id.as_str())
        .collect::<BTreeSet<_>>();
    json!(ids.into_iter().map(|id|{
        let supplied=by_record.get(id).map_or(&[][..],Vec::as_slice);
        let count=supplied.first().map_or(&Value::Null,|row|&row["count"]);
        let citing=supplied.first().map_or(&Value::Null,|row|&row["citing_ids"]);
        let state=if execution.snapshot.is_none() {"input_not_provided"}
            else if supplied.is_empty() {"entry_not_provided"}
            else if count.is_null() {"unknown"} else {"known"};
        json!({"record_id":id,"snapshot_date":snapshot,"entry_state":state,
            "citation_count":count,"citing_ids":citing,
            "citation_ids":supplied.iter().map(|row|row["citation_id"].as_str().unwrap()).collect::<Vec<_>>(),
            "source_ids":supplied.iter().flat_map(|row|row["source_ids"].as_array().unwrap()
                .iter().map(|value|value.as_str().unwrap())).collect::<BTreeSet<_>>()})
    }).collect::<Vec<_>>())
}
