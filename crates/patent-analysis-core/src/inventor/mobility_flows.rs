//! M09 conservative organization flows from an internally generated M08 audit.

use std::collections::{BTreeMap, BTreeSet};

use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{One, Zero};
use serde_json::{Value, json};

use super::{
    corporate::{self, RowBudget},
    numeric::exact,
};
use crate::{InspectError, canonical_v2::python_json};

const MAX_ROWS: usize = 5000;
const MAX_BYTES: usize = 200 * 1024;
const MAX_COMPARISONS: usize = 200_000;
type Key = (String, String, String, String, String, Vec<String>);
type Relations<'a> = BTreeMap<(&'a str, &'a str), Vec<&'a Value>>;

#[derive(Default)]
struct Bucket {
    mass: BigRational,
    members: BTreeMap<String, usize>,
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}
fn text<'a>(row: &'a Value, key: &str) -> Result<&'a str, InspectError> {
    row[key].as_str().ok_or(InspectError::Invalid)
}
fn strings(value: &Value) -> Vec<String> {
    list(value)
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

fn default_size(value: &Value) -> usize {
    let mut size = python_json(value, false, false).len();
    let mut pending = vec![value];
    while let Some(value) = pending.pop() {
        match value {
            Value::Array(values) => {
                size += values.len().saturating_sub(1);
                pending.extend(values);
            }
            Value::Object(values) => {
                size += values.len() + values.len().saturating_sub(1);
                pending.extend(values.values());
            }
            _ => {}
        }
    }
    size
}

fn rights_only(candidate: &Value) -> bool {
    let matches = list(&candidate["corporate_matches"]);
    !matches.is_empty()
        && matches
            .iter()
            .all(|row| row["type"] == "patent_rights_transfer" || row["scope"] == "patents_only")
        && !list(&candidate["evidence"])
            .iter()
            .any(|row| row["direct_employment_support"] == true)
}

fn blocked(status: &str) -> bool {
    matches!(status, "conflicting" | "rejected" | "withdrawn" | "pending")
}

fn status<'a>(candidate: &'a Value, layer: &str) -> Result<&'a str, InspectError> {
    text(
        candidate,
        match layer {
            "observed_association_change" => "observed_status",
            "confirmed_employment_move" => "employment_status",
            _ => "candidate_status",
        },
    )
}

fn legacy_reason<'a>(
    candidate: &'a Value,
    layer: &str,
    chosen: &str,
    status: &str,
) -> Result<Option<&'a str>, InspectError> {
    if candidate["canonical_inventor_id"].is_null() {
        return Ok(Some("unconfirmed_identity"));
    }
    if ["removed_ids", "added_ids", "from_ids", "to_ids"]
        .into_iter()
        .any(|key| list(&candidate[key]).len() != 1)
    {
        return Ok(Some("multivalue_or_missing_origin_destination"));
    }
    if list(&candidate["reason_codes"]).contains(&json!("unknown_applicants")) {
        return Ok(Some("unknown_applicants"));
    }
    let employment = text(candidate, "employment_status")?;
    if layer != "observed_association_change" && blocked(employment) {
        return Ok(Some(employment));
    }
    if layer == "individual_move_candidate" && rights_only(candidate) {
        return Ok(Some("rights_only_without_personal_evidence"));
    }
    if layer == "confirmed_employment_move" && employment != "confirmed" {
        return Ok(Some("employment_not_confirmed"));
    }
    if status != chosen {
        return Ok(Some("status_not_selected"));
    }
    Ok(None)
}

fn fractional_reason<'a>(
    candidate: &'a Value,
    layer: &str,
    chosen: &str,
) -> Result<Option<&'a str>, InspectError> {
    if candidate["canonical_inventor_id"].is_null() {
        return Ok(Some("unconfirmed_identity"));
    }
    if list(&candidate["reason_codes"]).contains(&json!("unknown_applicants")) {
        return Ok(Some("unknown_applicants"));
    }
    if list(&candidate["removed_ids"]).is_empty()
        || list(&candidate["added_ids"]).is_empty()
        || (layer == "confirmed_employment_move"
            && (list(&candidate["from_ids"]).len() != 1 || list(&candidate["to_ids"]).len() != 1))
    {
        return Ok(Some("multivalue_or_missing_origin_destination"));
    }
    let employment = text(candidate, "employment_status")?;
    if layer != "observed_association_change" {
        if blocked(employment) {
            return Ok(Some(employment));
        }
        if layer == "individual_move_candidate" && rights_only(candidate) {
            return Ok(Some("rights_only_without_personal_evidence"));
        }
        if layer == "confirmed_employment_move" && employment != "confirmed" {
            return Ok(Some("employment_not_confirmed"));
        }
    }
    if layer == "individual_move_candidate" && text(candidate, "candidate_status")? != chosen {
        return Ok(Some("status_not_selected"));
    }
    Ok(None)
}

fn key(
    candidate: &Value,
    origin: String,
    destination: String,
    status: &str,
) -> Result<Key, InspectError> {
    Ok((
        origin,
        destination,
        status.to_owned(),
        text(candidate, "employment_status")?.to_owned(),
        text(candidate, "corporate_status")?.to_owned(),
        strings(&candidate["reason_codes"]),
    ))
}

fn bare_flow(
    key: &Key,
    members: &BTreeMap<String, usize>,
    candidates: &[Value],
    axis: &str,
    layer: &str,
    prefix: &str,
) -> Result<Value, InspectError> {
    let (origin, destination, status, employment, corporate, reasons) = key;
    let people: BTreeSet<_> = members
        .values()
        .map(|&index| text(&candidates[index], "canonical_inventor_id"))
        .collect::<Result<_, _>>()?;
    let facts = json!([
        axis,
        layer,
        origin,
        destination,
        status,
        employment,
        corporate,
        reasons
    ]);
    Ok(
        json!({"flow_id": corporate::stable_id(prefix, &facts), "from_id": origin, "to_id": destination,
        "layer": layer, "status": status, "employment_status": employment, "corporate_status": corporate,
        "reason_codes": reasons, "unique_inventors": people.len(), "transition_events": members.len(),
        "inventor_ids": people, "candidate_ids": members.keys().collect::<Vec<_>>()}),
    )
}

fn legacy_mapping(
    legal: &str,
    episode: &Value,
    relations: &BTreeMap<&str, &Value>,
    reason: &mut Option<String>,
) -> Result<Option<String>, InspectError> {
    let mut parents = BTreeSet::new();
    for record in list(&episode["record_ids"]) {
        let record = record.as_str().ok_or(InspectError::Invalid)?;
        let matched: Vec<_> = list(relations.get(record).ok_or(InspectError::Invalid)?)
            .iter()
            .filter(|row| row["child_id"] == legal && row["controlling"] == true)
            .collect();
        if matched.is_empty() {
            *reason = Some("missing_group_mapping".to_owned());
            break;
        }
        if matched.len() != 1 || matched[0]["strength"] != "definite" {
            *reason = Some("uncertain_group_mapping".to_owned());
            break;
        }
        parents.insert(text(matched[0], "parent_id")?.to_owned());
    }
    if parents.len() != 1 && reason.is_none() {
        *reason = Some("uncertain_group_mapping".to_owned());
    }
    Ok(if parents.len() == 1 {
        parents.into_iter().next()
    } else {
        None
    })
}

fn legacy(
    base: &mut Value,
    candidates: &[Value],
    axis: &str,
    layer: &str,
    chosen: &str,
) -> Result<(), InspectError> {
    let mut buckets: BTreeMap<Key, Bucket> = BTreeMap::new();
    let mut unallocated = Vec::new();
    let episodes: BTreeMap<_, _> = list(&base["episodes"])
        .iter()
        .map(|row| Ok((text(row, "episode_id")?, row)))
        .collect::<Result<_, InspectError>>()?;
    let relations: BTreeMap<_, _> = list(&base["associations"])
        .iter()
        .map(|row| Ok((text(row, "record_id")?, &row["group_relations"])))
        .collect::<Result<_, InspectError>>()?;
    for (index, candidate) in candidates.iter().enumerate() {
        let current = status(candidate, layer)?;
        let mut reason = legacy_reason(candidate, layer, chosen, current)?.map(str::to_owned);
        let mut origin = list(&candidate["removed_ids"])
            .first()
            .and_then(Value::as_str)
            .map(str::to_owned);
        let mut destination = list(&candidate["added_ids"])
            .first()
            .and_then(Value::as_str)
            .map(str::to_owned);
        if reason.is_none() && axis == "historical_group" {
            origin = legacy_mapping(
                origin.as_deref().ok_or(InspectError::Invalid)?,
                episodes
                    .get(text(candidate, "preceding_episode_id")?)
                    .ok_or(InspectError::Invalid)?,
                &relations,
                &mut reason,
            )?;
            destination = legacy_mapping(
                destination.as_deref().ok_or(InspectError::Invalid)?,
                episodes
                    .get(text(candidate, "following_episode_id")?)
                    .ok_or(InspectError::Invalid)?,
                &relations,
                &mut reason,
            )?;
            if reason.is_none() && origin == destination {
                reason = Some("same_historical_group".to_owned());
            }
        }
        if let Some(reason) = reason {
            unallocated.push(json!({"candidate_id": candidate["candidate_id"], "reason": reason, "layer": layer, "status": current}));
        } else {
            let entry = buckets
                .entry(key(
                    candidate,
                    origin.ok_or(InspectError::Invalid)?,
                    destination.ok_or(InspectError::Invalid)?,
                    current,
                )?)
                .or_default();
            entry
                .members
                .insert(text(candidate, "candidate_id")?.to_owned(), index);
        }
    }
    let flows: Vec<_> = buckets
        .iter()
        .map(|(key, bucket)| bare_flow(key, &bucket.members, candidates, axis, layer, "mf_"))
        .collect::<Result<_, _>>()?;
    let nodes: BTreeSet<_> = flows
        .iter()
        .flat_map(|row| [row["from_id"].clone(), row["to_id"].clone()])
        .filter_map(|value| value.as_str().map(str::to_owned))
        .collect();
    base["flows"] = json!(flows);
    base["nodes"] = json!(
        nodes
            .into_iter()
            .map(|entity| json!({"entity_id": entity}))
            .collect::<Vec<_>>()
    );
    base["unallocated"] = json!(unallocated);
    base["provenance"]["axis"] = json!(axis);
    base["provenance"]["layer"] = json!(layer);
    base["provenance"]["statuses"] = json!([chosen]);
    base["provenance"]["network_kind"] = json!(if axis == "legal" {
        "directed_legal_network_cycles_permitted"
    } else {
        "directed_historical_group_network_cycles_permitted"
    });
    corporate::bounded(base.clone())?;
    Ok(())
}

fn historical_mapping(
    legal: &str,
    episode: &Value,
    relations: &Relations<'_>,
) -> Result<(Option<String>, Option<&'static str>), InspectError> {
    let mut parents = BTreeSet::new();
    for record in list(&episode["record_ids"]) {
        let record = record.as_str().ok_or(InspectError::Invalid)?;
        let matched = relations
            .get(&(record, legal))
            .map_or(&[][..], Vec::as_slice);
        if matched.is_empty() {
            return Ok((None, Some("missing_group_mapping")));
        }
        if matched.len() != 1 || matched[0]["strength"] != "definite" {
            return Ok((None, Some("uncertain_group_mapping")));
        }
        parents.insert(text(matched[0], "parent_id")?.to_owned());
    }
    if parents.len() != 1 {
        return Ok((None, Some("uncertain_group_mapping")));
    }
    Ok((parents.into_iter().next(), None))
}

fn fractional(
    base: &mut Value,
    candidates: &[Value],
    axis: &str,
    layer: &str,
    chosen: &str,
) -> Result<BTreeMap<String, BigRational>, InspectError> {
    let count: usize = candidates
        .iter()
        .map(|row| (list(&row["removed_ids"]).len() * list(&row["added_ids"]).len()).max(1))
        .sum();
    if count > MAX_ROWS || count > MAX_COMPARISONS {
        return Err(InspectError::Invalid);
    }
    let mut estimate = default_size(base) + 128 * count;
    for row in candidates {
        estimate += strings(&row["removed_ids"])
            .iter()
            .map(String::len)
            .sum::<usize>()
            * list(&row["added_ids"]).len()
            + strings(&row["added_ids"])
                .iter()
                .map(String::len)
                .sum::<usize>()
                * list(&row["removed_ids"]).len();
    }
    if estimate > MAX_BYTES {
        return Err(InspectError::Invalid);
    }
    let episodes: BTreeMap<_, _> = list(&base["episodes"])
        .iter()
        .map(|row| Ok((text(row, "episode_id")?, row)))
        .collect::<Result<_, InspectError>>()?;
    let mut relations: Relations<'_> = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for row in list(&base["associations"]) {
        let record = text(row, "record_id")?;
        if seen.insert(record) {
            for relation in list(&row["group_relations"])
                .iter()
                .filter(|relation| relation["controlling"] == true)
            {
                relations
                    .entry((record, text(relation, "child_id")?))
                    .or_default()
                    .push(relation);
            }
        }
    }
    let mut comparisons = count;
    if axis == "group" {
        for candidate in candidates {
            for (episode, ids) in [
                ("preceding_episode_id", "removed_ids"),
                ("following_episode_id", "added_ids"),
            ] {
                let episode = episodes
                    .get(text(candidate, episode)?)
                    .ok_or(InspectError::Invalid)?;
                for record in list(&episode["record_ids"]) {
                    for legal in list(&candidate[ids]) {
                        comparisons += relations
                            .get(&(
                                record.as_str().ok_or(InspectError::Invalid)?,
                                legal.as_str().ok_or(InspectError::Invalid)?,
                            ))
                            .map_or(1, |rows| rows.len().max(1));
                    }
                }
            }
        }
    }
    if comparisons > MAX_COMPARISONS {
        return Err(InspectError::Invalid);
    }
    let mut mapping_cache = BTreeMap::new();
    let mut buckets: BTreeMap<Key, Bucket> = BTreeMap::new();
    let mut unallocated = Vec::new();
    let mut budget = RowBudget::default();
    for (index, candidate) in candidates.iter().enumerate() {
        let current = status(candidate, layer)?;
        if let Some(reason) = fractional_reason(candidate, layer, chosen)? {
            budget.push(&mut unallocated, json!({"candidate_id": candidate["candidate_id"], "reason": reason,
                "layer": layer, "status": current, "event_mass": exact(&BigRational::from_integer(BigInt::from(!candidate["canonical_inventor_id"].is_null())))?}))?;
            continue;
        }
        let weight = BigRational::new(
            BigInt::one(),
            BigInt::from(
                list(&candidate["removed_ids"]).len() * list(&candidate["added_ids"]).len(),
            ),
        );
        for legal_origin in strings(&candidate["removed_ids"]) {
            for legal_destination in strings(&candidate["added_ids"]) {
                let mut origin = Some(legal_origin.clone());
                let mut destination = Some(legal_destination.clone());
                let mut pair_reason = None;
                if axis == "group" {
                    let mut mapped = Vec::new();
                    for (legal, episode_key) in [
                        (&legal_origin, "preceding_episode_id"),
                        (&legal_destination, "following_episode_id"),
                    ] {
                        let episode_id = text(candidate, episode_key)?;
                        let cache_key = (legal.clone(), episode_id.to_owned());
                        if !mapping_cache.contains_key(&cache_key) {
                            let mapping = historical_mapping(
                                legal,
                                episodes.get(episode_id).ok_or(InspectError::Invalid)?,
                                &relations,
                            )?;
                            mapping_cache.insert(cache_key.clone(), mapping);
                        }
                        let (parent, reason) = &mapping_cache[&cache_key];
                        pair_reason = pair_reason.or(*reason);
                        mapped.push(parent.clone());
                    }
                    origin = mapped[0].clone();
                    destination = mapped[1].clone();
                    if pair_reason.is_none() && origin == destination {
                        pair_reason = Some("same_historical_group");
                    }
                }
                if pair_reason.is_none() && origin == destination {
                    pair_reason = Some("self_edge");
                }
                if let Some(reason) = pair_reason {
                    budget.push(&mut unallocated, json!({"candidate_id": candidate["candidate_id"], "reason": reason, "layer": layer,
                        "status": current, "event_mass": exact(&weight)?, "from_legal_id": legal_origin, "to_legal_id": legal_destination,
                        "from_id": origin, "to_id": destination}))?;
                } else {
                    budget.spend(&json!([
                        candidate["candidate_id"],
                        origin,
                        destination,
                        exact(&weight)?
                    ]))?;
                    let entry = buckets
                        .entry(key(
                            candidate,
                            origin.ok_or(InspectError::Invalid)?,
                            destination.ok_or(InspectError::Invalid)?,
                            current,
                        )?)
                        .or_default();
                    entry.mass += &weight;
                    entry
                        .members
                        .insert(text(candidate, "candidate_id")?.to_owned(), index);
                }
            }
        }
    }
    let mut flows = Vec::new();
    let mut masses = BTreeMap::new();
    for (key, bucket) in &buckets {
        let flow = bare_flow(key, &bucket.members, candidates, axis, layer, "mff_")?;
        masses.insert(text(&flow, "flow_id")?.to_owned(), bucket.mass.clone());
        budget.push(&mut flows, flow)?;
    }
    let nodes: BTreeSet<_> = flows
        .iter()
        .flat_map(|row| [row["from_id"].clone(), row["to_id"].clone()])
        .filter_map(|value| value.as_str().map(str::to_owned))
        .collect();
    base["flows"] = json!(flows);
    base["nodes"] = json!(
        nodes
            .into_iter()
            .map(|entity| json!({"entity_id": entity}))
            .collect::<Vec<_>>()
    );
    base["unallocated"] = json!(unallocated);
    base["provenance"]["layer"] = json!(layer);
    base["provenance"]["statuses"] = json!([chosen]);
    base["provenance"]["network_kind"] = json!(if axis == "legal_entity" {
        "directed_legal_network_cycles_permitted"
    } else {
        "directed_historical_group_network_cycles_permitted"
    });
    Ok(masses)
}

fn mass(value: &Value) -> Result<BigRational, InspectError> {
    let numerator = text(value, "numerator")?
        .parse::<BigInt>()
        .map_err(|_| InspectError::Invalid)?;
    let denominator = text(value, "denominator")?
        .parse::<BigInt>()
        .map_err(|_| InspectError::Invalid)?;
    if denominator.is_zero() {
        return Err(InspectError::Invalid);
    }
    Ok(BigRational::new(numerator, denominator))
}

fn references(members: &[&Value], field: &str, nested: Option<&str>) -> Value {
    let values: BTreeSet<_> = members
        .iter()
        .flat_map(|candidate| list(&candidate[field]))
        .filter_map(|value| nested.map_or_else(|| value.as_str(), |key| value[key].as_str()))
        .collect();
    json!(values)
}

pub(crate) fn compute(mut base: Value, params: &Value) -> Result<Value, InspectError> {
    corporate::bounded(base.clone())?;
    // Python's verification rebuild synthesizes a binding entry for every
    // candidate under explicit binding provenance. With no snapshot, even
    // an originally empty binding object therefore becomes a nonempty map
    // and is refused. Preserve that M09-only observable boundary.
    if base["coverage"]["sidecar"] == "input_not_provided"
        && base["provenance"]["review_binding_basis"] == "explicit_candidate_ids"
        && !list(&base["candidates"]).is_empty()
    {
        return Err(InspectError::Invalid);
    }
    let axis = params["axis"].as_str().unwrap_or("legal_entity");
    let mode = params["mode"].as_str().unwrap_or("observations");
    let allocation = params["allocation"].as_str().unwrap_or("unique_inventors");
    if !["legal_entity", "group"].contains(&axis)
        || !["unique_inventors", "fractional_flows"].contains(&allocation)
    {
        return Err(InspectError::Invalid);
    }
    let (layer, chosen) = match mode {
        "observations" => ("observed_association_change", "observed"),
        "candidate_moves" => ("individual_move_candidate", "candidate"),
        "confirmed_moves" => ("confirmed_employment_move", "confirmed"),
        _ => return Err(InspectError::Invalid),
    };
    let candidates = list(&base["candidates"]).to_vec();
    let masses = if allocation == "unique_inventors" {
        legacy(
            &mut base,
            &candidates,
            if axis == "legal_entity" {
                "legal"
            } else {
                "historical_group"
            },
            layer,
            chosen,
        )?;
        BTreeMap::new()
    } else {
        fractional(&mut base, &candidates, axis, layer, chosen)?
    };
    let basis = if allocation == "unique_inventors" {
        "unique_canonical_inventors_per_bucket"
    } else {
        "fractional_candidate_event_mass"
    };
    if list(&base["nodes"]).len() > MAX_ROWS {
        return Err(InspectError::Invalid);
    }
    let by_candidate: BTreeMap<_, _> = candidates
        .iter()
        .map(|candidate| Ok((text(candidate, "candidate_id")?, candidate)))
        .collect::<Result<_, InspectError>>()?;
    let mut budget = RowBudget::default();
    for flow in base["flows"].as_array_mut().ok_or(InspectError::Invalid)? {
        let members: Vec<_> = list(&flow["candidate_ids"])
            .iter()
            .map(|reference| {
                by_candidate
                    .get(reference.as_str().ok_or(InspectError::Invalid)?)
                    .copied()
                    .ok_or(InspectError::Invalid)
            })
            .collect::<Result<_, _>>()?;
        let event_mass = masses
            .get(text(flow, "flow_id")?)
            .cloned()
            .unwrap_or_else(|| {
                BigRational::from_integer(flow["transition_events"].as_u64().unwrap().into())
            });
        let flow_weight = if allocation == "unique_inventors" {
            BigRational::from_integer(flow["unique_inventors"].as_u64().unwrap().into())
        } else {
            event_mass.clone()
        };
        flow["axis"] = json!(axis);
        flow["mode"] = json!(mode);
        flow["allocation"] = json!(allocation);
        flow["weight_basis"] = json!(basis);
        flow["flow_weight"] = exact(&flow_weight)?;
        flow["event_mass"] = exact(&event_mass)?;
        for (field, nested) in [
            ("record_ids", None),
            ("source_ids", None),
            ("evidence", Some("evidence_id")),
            ("reviews", Some("review_id")),
            ("corporate_matches", Some("event_id")),
        ] {
            let output = match field {
                "evidence" => "evidence_ids",
                "reviews" => "review_ids",
                "corporate_matches" => "event_ids",
                _ => field,
            };
            flow[output] = references(&members, field, nested);
        }
        budget.spend(flow)?;
    }
    for row in base["unallocated"]
        .as_array_mut()
        .ok_or(InspectError::Invalid)?
    {
        let candidate = by_candidate
            .get(text(row, "candidate_id")?)
            .ok_or(InspectError::Invalid)?;
        row["axis"] = json!(axis);
        row["mode"] = json!(mode);
        row["allocation"] = json!(allocation);
        row["weight_basis"] = json!(basis);
        for field in ["employment_status", "corporate_status", "reason_codes"] {
            row[field] = candidate[field].clone();
        }
        if row.get("event_mass").is_none() {
            row["event_mass"] = exact(&BigRational::from_integer(BigInt::from(
                !candidate["canonical_inventor_id"].is_null(),
            )))?;
        }
        for field in ["from_legal_id", "to_legal_id", "from_id", "to_id"] {
            if row.get(field).is_none() {
                row[field] = Value::Null;
            }
        }
        budget.spend(row)?;
    }
    let allocated: BigRational = list(&base["flows"])
        .iter()
        .map(|row| mass(&row["event_mass"]))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .sum();
    let excluded: BigRational = list(&base["unallocated"])
        .iter()
        .map(|row| mass(&row["event_mass"]))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .sum();
    let eligible = candidates
        .iter()
        .filter(|candidate| !candidate["canonical_inventor_id"].is_null())
        .count();
    let total = &allocated + &excluded;
    if total != BigRational::from_integer(eligible.into()) {
        return Err(InspectError::Invalid);
    }
    base["allocation_summary"] = json!({"allocation": allocation, "weight_basis": basis, "mass_basis": "canonical_candidate_events", "eligible_events": eligible,
        "allocated_event_mass": exact(&allocated)?, "unallocated_event_mass": exact(&excluded)?, "total_event_mass": exact(&total)?});
    base["provenance"]["axis"] = json!(axis);
    base["provenance"]["mode"] = json!(mode);
    base["provenance"]["allocation"] = json!(allocation);
    base["provenance"]["weight_basis"] = json!(basis);
    corporate::bounded(base)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(id: &str, person: Option<&str>, removed: &[&str], added: &[&str]) -> Value {
        json!({"candidate_id": id, "canonical_inventor_id": person, "removed_ids": removed, "added_ids": added,
            "from_ids": removed, "to_ids": added, "observed_status": "observed", "candidate_status": "candidate",
            "employment_status": "unknown", "corporate_status": "unknown", "reason_codes": ["boundary"],
            "preceding_episode_id": "old", "following_episode_id": "new", "record_ids": ["r1", "r2"], "source_ids": ["s1"],
            "evidence": [], "reviews": [], "corporate_matches": []})
    }

    fn base(candidates: Vec<Value>) -> Value {
        json!({"candidates": candidates, "episodes": [{"episode_id":"old","record_ids":["r1"]},{"episode_id":"new","record_ids":["r2"]}],
            "associations": [{"record_id":"r1","group_relations":[]},{"record_id":"r2","group_relations":[]}], "provenance": {}})
    }

    #[test]
    fn unique_headcount_and_event_mass_are_distinct_with_legacy_flow_ids() {
        let result = compute(
            base(vec![
                candidate("C1", Some("I"), &["A"], &["B"]),
                candidate("C2", Some("I"), &["A"], &["B"]),
            ]),
            &json!({}),
        )
        .unwrap();
        assert_eq!(result["flows"][0]["unique_inventors"], 1);
        assert_eq!(result["flows"][0]["transition_events"], 2);
        assert_eq!(result["flows"][0]["flow_weight"]["numerator"], "1");
        assert_eq!(result["flows"][0]["event_mass"]["numerator"], "2");
        assert_eq!(
            result["flows"][0]["flow_id"],
            corporate::stable_id(
                "mf_",
                &json!([
                    "legal",
                    "observed_association_change",
                    "A",
                    "B",
                    "observed",
                    "unknown",
                    "unknown",
                    ["boundary"]
                ])
            )
        );
        assert_eq!(
            result["allocation_summary"]["total_event_mass"]["numerator"],
            "2"
        );
    }

    #[test]
    fn fractional_group_residual_retains_its_original_quarter_mass() {
        let mut input = base(vec![candidate("C", Some("I"), &["A", "B"], &["C", "D"])]);
        input["associations"][0]["group_relations"] = json!([
            {"child_id":"A","parent_id":"G","controlling":true,"strength":"definite"},
            {"child_id":"B","parent_id":"H","controlling":true,"strength":"definite"}]);
        input["associations"][1]["group_relations"] = json!([
            {"child_id":"C","parent_id":"G","controlling":true,"strength":"definite"},
            {"child_id":"D","parent_id":"K","controlling":true,"strength":"definite"}]);
        let result = compute(
            input,
            &json!({"axis":"group","allocation":"fractional_flows"}),
        )
        .unwrap();
        assert_eq!(result["flows"].as_array().unwrap().len(), 3);
        assert_eq!(result["unallocated"][0]["reason"], "same_historical_group");
        assert_eq!(result["unallocated"][0]["from_legal_id"], "A");
        assert_eq!(result["unallocated"][0]["to_legal_id"], "C");
        assert_eq!(
            result["allocation_summary"]["allocated_event_mass"]["numerator"],
            "3"
        );
        assert_eq!(
            result["allocation_summary"]["allocated_event_mass"]["denominator"],
            "4"
        );
        assert_eq!(
            result["allocation_summary"]["unallocated_event_mass"]["denominator"],
            "4"
        );
        assert_eq!(
            result["allocation_summary"]["total_event_mass"]["numerator"],
            "1"
        );
    }

    #[test]
    fn name_only_and_blocked_candidates_keep_mass_without_adoption() {
        for allocation in ["unique_inventors", "fractional_flows"] {
            let mut blocked = candidate("blocked", Some("I"), &["A"], &["B"]);
            blocked["employment_status"] = json!("rejected");
            let result = compute(
                base(vec![candidate("name", None, &["A"], &["B"]), blocked]),
                &json!({"mode":"candidate_moves","allocation":allocation}),
            )
            .unwrap();
            assert_eq!(result["flows"], json!([]));
            assert_eq!(result["unallocated"][0]["event_mass"]["numerator"], "0");
            assert_eq!(result["unallocated"][1]["reason"], "rejected");
            assert_eq!(result["allocation_summary"]["eligible_events"], 1);
            assert_eq!(
                result["allocation_summary"]["unallocated_event_mass"]["numerator"],
                "1"
            );
        }
    }

    #[test]
    fn cartesian_preflight_rejects_before_fractional_expansion() {
        let removed: Vec<_> = (0..64).map(|index| format!("A{index}")).collect();
        let added: Vec<_> = (0..64).map(|index| format!("B{index}")).collect();
        let mut row = candidate("C1", Some("I"), &[], &[]);
        row["removed_ids"] = json!(removed);
        row["added_ids"] = json!(added);
        let mut second = row.clone();
        second["candidate_id"] = json!("C2");
        assert!(
            compute(
                base(vec![row, second]),
                &json!({"allocation":"fractional_flows"})
            )
            .is_err()
        );
    }

    #[test]
    fn m09_verification_rebuild_requires_snapshot_for_explicit_candidate_bindings() {
        let mut input = base(vec![candidate("C", Some("I"), &["A"], &["B"])]);
        input["coverage"] = json!({"sidecar": "input_not_provided"});
        input["provenance"]["review_binding_basis"] = json!("explicit_candidate_ids");
        assert!(compute(input.clone(), &json!({"review_bindings": {}})).is_err());
        assert_eq!(
            super::super::mobility_evidence::compute(input.clone(), &json!({})).unwrap(),
            input
        );
        input["candidates"] = json!([]);
        assert!(compute(input, &json!({"review_bindings": {}})).is_ok());
    }
}
