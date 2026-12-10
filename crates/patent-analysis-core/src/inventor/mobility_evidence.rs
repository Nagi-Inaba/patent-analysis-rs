//! Claim-scoped personal evidence and complete review supersession components.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use super::{
    corporate::{self, RowBudget},
    models::ObservationDate,
    sidecars::Snapshot,
};
use crate::InspectError;

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}
fn strings(value: &Value) -> BTreeSet<String> {
    list(value)
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}
fn sorted(value: &Value) -> Value {
    json!(strings(value))
}
fn id<'a>(value: &'a Value, key: &str) -> Result<&'a str, InspectError> {
    value[key].as_str().ok_or(InspectError::Invalid)
}
fn date(value: &Value, kind: &str) -> Result<ObservationDate, InspectError> {
    ObservationDate::parse(value.as_str(), kind)
}

fn review_data(row: &Value, active: bool) -> Result<Value, InspectError> {
    Ok(
        json!({"review_id": row["review_id"], "inventor_id": row["inventor_id"], "claim": row["claim"],
        "status": row["status"], "reason": row["reason"], "reviewed_date": date(&row["reviewed_date"], "checked")?.json(),
        "evidence_ids": sorted(&row["evidence_ids"]), "event_ids": sorted(&row["event_ids"]),
        "record_ids": sorted(&row["record_ids"]), "source_ids": sorted(&row["source_ids"]),
        "supersedes_review_id": row["supersedes_review_id"], "active": active}),
    )
}

fn evidence_scope(row: &Value, candidate: &Value) -> Result<bool, InspectError> {
    let start = date(&row["valid_from"], "valid_from")?;
    let end = date(&row["valid_to"], "valid_to")?;
    Ok(row["type"] == "employment_move"
        && candidate["removed_ids"] == json!([row["from_entity_id"]])
        && candidate["added_ids"] == json!([row["to_entity_id"]])
        && start.start.is_some()
        && end.end.is_some()
        && start.start.unwrap().iso().as_str() <= id(candidate, "possible_period_end")?
        && end.end.unwrap().iso().as_str() >= id(candidate, "possible_period_start")?)
}

fn select_reviews(
    candidates: &[Value],
    reviews: &[&Value],
    evidence: &[Value],
    bindings: Option<&Value>,
) -> Result<BTreeMap<String, BTreeSet<String>>, InspectError> {
    let by_id: BTreeMap<_, _> = candidates
        .iter()
        .map(|candidate| Ok((id(candidate, "candidate_id")?, candidate)))
        .collect::<Result<_, InspectError>>()?;
    let by_review: BTreeMap<_, _> = reviews
        .iter()
        .map(|row| Ok((id(row, "review_id")?, *row)))
        .collect::<Result<_, InspectError>>()?;
    let mut selected: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    if let Some(bindings) = bindings {
        let bindings = bindings.as_object().ok_or(InspectError::Invalid)?;
        if bindings.len() > 5000 {
            return Err(InspectError::Invalid);
        }
        for (candidate_id, refs) in bindings {
            let candidate = by_id
                .get(candidate_id.as_str())
                .ok_or(InspectError::Invalid)?;
            let refs = refs.as_array().ok_or(InspectError::Invalid)?;
            if refs.len() > 64 {
                return Err(InspectError::Invalid);
            }
            let mut chosen = BTreeSet::new();
            for reference in refs {
                let reference = reference.as_str().ok_or(InspectError::Invalid)?;
                let review = by_review.get(reference).ok_or(InspectError::Invalid)?;
                if !chosen.insert(reference.to_owned())
                    || review["inventor_id"] != candidate["canonical_inventor_id"]
                {
                    return Err(InspectError::Invalid);
                }
            }
            selected.insert(candidate_id.clone(), chosen);
        }
    } else {
        let evidence_index: BTreeMap<_, _> = evidence
            .iter()
            .map(|row| Ok((id(row, "evidence_id")?, row)))
            .collect::<Result<_, InspectError>>()?;
        for row in reviews {
            let mut matches = Vec::new();
            for candidate in candidates {
                if candidate["canonical_inventor_id"] != row["inventor_id"] {
                    continue;
                }
                let record_ids = strings(&row["record_ids"]);
                let evidence_ids = strings(&row["evidence_ids"]);
                let event_ids = strings(&row["event_ids"]);
                let exact_records =
                    !record_ids.is_empty() && record_ids == strings(&candidate["record_ids"]);
                let mut exact_evidence = record_ids.is_empty() && !evidence_ids.is_empty();
                if exact_evidence {
                    for evidence_id in &evidence_ids {
                        if !evidence_scope(
                            evidence_index
                                .get(evidence_id.as_str())
                                .ok_or(InspectError::Invalid)?,
                            candidate,
                        )? {
                            exact_evidence = false;
                            break;
                        }
                    }
                }
                let matching_events = list(&candidate["corporate_matches"])
                    .iter()
                    .filter_map(|row| row["event_id"].as_str())
                    .map(str::to_owned)
                    .collect::<BTreeSet<_>>();
                let exact_events = record_ids.is_empty()
                    && evidence_ids.is_empty()
                    && !event_ids.is_empty()
                    && event_ids.is_subset(&matching_events);
                if exact_records || exact_evidence || exact_events {
                    matches.push(id(candidate, "candidate_id")?);
                }
            }
            if let [candidate_id] = matches.as_slice() {
                selected
                    .entry((*candidate_id).to_owned())
                    .or_default()
                    .insert(id(row, "review_id")?.to_owned());
            }
        }
    }
    let mut links: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for row in reviews {
        if let Some(parent) = row["supersedes_review_id"].as_str() {
            let child = id(row, "review_id")?;
            links.entry(child).or_default().insert(parent);
            links.entry(parent).or_default().insert(child);
        }
    }
    for refs in selected.values_mut() {
        let mut stack: Vec<_> = refs.iter().cloned().collect();
        while let Some(current) = stack.pop() {
            if let Some(neighbors) = links.get(current.as_str()) {
                for &neighbor in neighbors {
                    if refs.insert(neighbor.to_owned()) {
                        stack.push(neighbor.to_owned());
                    }
                }
            }
        }
    }
    Ok(selected)
}

fn personal_evidence(
    candidate: &mut Value,
    snapshot: &Snapshot,
    sources: &BTreeMap<&str, &str>,
    budget: &mut RowBudget,
) -> Result<BTreeSet<String>, InspectError> {
    let mut direct = BTreeSet::new();
    let mut evidence: Vec<_> = snapshot.rows("personal_evidence").iter().collect();
    evidence.sort_unstable_by_key(|row| row["evidence_id"].as_str());
    for row in evidence {
        if row["inventor_id"] != candidate["canonical_inventor_id"] {
            continue;
        }
        let start = date(&row["valid_from"], "valid_from")?;
        let end = date(&row["valid_to"], "valid_to")?;
        let lower = start
            .start
            .map(|day| day.iso())
            .unwrap_or_else(|| "0001-01-01".to_owned());
        let upper = end
            .end
            .map(|day| day.iso())
            .unwrap_or_else(|| "9999-12-31".to_owned());
        if lower.as_str() > id(candidate, "possible_period_end")?
            || upper.as_str() < id(candidate, "possible_period_start")?
        {
            continue;
        }
        let matching = candidate["removed_ids"] == json!([row["from_entity_id"]])
            && candidate["added_ids"] == json!([row["to_entity_id"]]);
        let has_direct_source = strings(&row["source_ids"])
            .iter()
            .any(|source| sources.get(source.as_str()) == Some(&"employment_record"));
        let is_direct = matching
            && row["type"] == "employment_move"
            && row["claim_status"] == "reported"
            && start.start.is_some()
            && end.end.is_some()
            && has_direct_source;
        if is_direct {
            direct.insert(id(row, "evidence_id")?.to_owned());
        }
        if matching && (row["type"] == "user_assertion" || row["claim_status"] == "user_asserted") {
            candidate["employment_status"] = json!("user_asserted");
        }
        let entities: BTreeSet<_> = strings(&candidate["removed_ids"])
            .union(&strings(&candidate["added_ids"]))
            .cloned()
            .collect();
        let touches = row["from_entity_id"]
            .as_str()
            .is_some_and(|entity| entities.contains(entity))
            || row["to_entity_id"]
                .as_str()
                .is_some_and(|entity| entities.contains(entity));
        if touches
            && has_direct_source
            && (row["claim_status"] == "conflicting"
                || (row["claim_status"] == "reported"
                    && (row["type"] == "employment_continuity"
                        || (row["type"] == "employment_move" && !matching))))
        {
            candidate["conflicts"]
                .as_array_mut()
                .ok_or(InspectError::Invalid)?
                .push(row["evidence_id"].clone());
        }
        let value = json!({"evidence_id": row["evidence_id"], "inventor_id": row["inventor_id"], "from_entity_id": row["from_entity_id"],
            "to_entity_id": row["to_entity_id"], "type": row["type"], "claim_status": row["claim_status"], "valid_from": start.json(), "valid_to": end.json(),
            "source_ids": sorted(&row["source_ids"]), "matching_entities": matching, "direct_employment_support": is_direct});
        budget.push(
            candidate["evidence"]
                .as_array_mut()
                .ok_or(InspectError::Invalid)?,
            value,
        )?;
    }
    Ok(direct)
}

fn apply_claim(candidate: &mut Value, direct: &BTreeSet<String>, corporate: bool) {
    let claim = if corporate {
        "corporate_event"
    } else {
        "employment_move"
    };
    let status_key = if corporate {
        "corporate_status"
    } else {
        "employment_status"
    };
    let conflict_key = if corporate {
        "corporate_conflicts"
    } else {
        "conflicts"
    };
    let reviews = list(&candidate["reviews"]).to_vec();
    let live: Vec<_> = reviews
        .iter()
        .filter(|row| row["active"] == true && row["claim"] == claim)
        .collect();
    let statuses: BTreeSet<_> = live
        .iter()
        .filter_map(|row| row["status"].as_str())
        .collect();
    let mut conflicts = strings(&candidate[conflict_key]);
    if corporate {
        if statuses.contains("conflicting")
            || (statuses.contains("accepted") && statuses.contains("rejected"))
        {
            candidate[status_key] = json!("conflicting");
            conflicts = live
                .iter()
                .filter_map(|row| row["review_id"].as_str())
                .map(str::to_owned)
                .collect();
        } else if statuses.contains("rejected") {
            candidate[status_key] = json!("rejected");
        } else if statuses.contains("accepted") {
            let appropriate = list(&candidate["corporate_matches"]).iter().any(|matched| {
                matched["corporate_status"] == "confirmed"
                    && live.iter().any(|review| {
                        review["status"] == "accepted"
                            && list(&review["event_ids"]).contains(&matched["event_id"])
                    })
            });
            candidate[status_key] = json!(if appropriate {
                "confirmed"
            } else {
                "user_asserted"
            });
        } else {
            for status in ["user_asserted", "pending", "withdrawn"] {
                if statuses.contains(status) {
                    candidate[status_key] = json!(status);
                    break;
                }
            }
        }
    } else {
        if statuses.contains("accepted") {
            let confirmed = live.iter().any(|row| {
                row["status"] == "accepted" && !strings(&row["evidence_ids"]).is_disjoint(direct)
            });
            candidate[status_key] = json!(if confirmed {
                "confirmed"
            } else {
                "user_asserted"
            });
        }
        if statuses.contains("conflicting")
            || (statuses.contains("accepted") && statuses.contains("rejected"))
        {
            conflicts.extend(
                live.iter()
                    .filter_map(|row| row["review_id"].as_str())
                    .map(str::to_owned),
            );
        } else if statuses.contains("rejected") {
            candidate[status_key] = json!("rejected");
        } else if candidate[status_key] == "unknown" {
            for status in ["user_asserted", "pending", "withdrawn"] {
                if statuses.contains(status) {
                    candidate[status_key] = json!(status);
                    break;
                }
            }
        }
    }
    let mut branches: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for row in reviews.iter().filter(|row| row["claim"] == claim) {
        if let (Some(parent), Some(child)) = (
            row["supersedes_review_id"].as_str(),
            row["review_id"].as_str(),
        ) {
            branches.entry(parent).or_default().push(child);
        }
    }
    for children in branches.values().filter(|children| children.len() > 1) {
        conflicts.extend(children.iter().map(|child| (*child).to_owned()));
    }
    if !conflicts.is_empty() {
        candidate[conflict_key] = json!(conflicts);
        candidate[status_key] = json!("conflicting");
    }
}

pub(crate) fn apply(
    candidates: &mut [Value],
    snapshot: Option<&Snapshot>,
    bindings: Option<&Value>,
    budget: &mut RowBudget,
) -> Result<Vec<Value>, InspectError> {
    let bindings = bindings.filter(|value| !value.is_null());
    let Some(snapshot) = snapshot else {
        if bindings.is_some_and(|value| value.as_object().is_none_or(|object| !object.is_empty())) {
            return Err(InspectError::Invalid);
        }
        return Ok(Vec::new());
    };
    let sources: BTreeMap<_, _> = snapshot
        .rows("sources")
        .iter()
        .map(|row| Ok((id(row, "source_id")?, id(row, "kind")?)))
        .collect::<Result<_, InspectError>>()?;
    let mut reviews: Vec<_> = snapshot.rows("reviews").iter().collect();
    reviews.sort_unstable_by_key(|row| row["review_id"].as_str());
    let selected = select_reviews(
        candidates,
        &reviews,
        snapshot.rows("personal_evidence"),
        bindings,
    )?;
    let by_review: BTreeMap<_, _> = reviews
        .iter()
        .map(|row| (row["review_id"].as_str().unwrap(), *row))
        .collect();
    let mut attached = BTreeSet::new();
    for candidate in candidates {
        let direct = personal_evidence(candidate, snapshot, &sources, budget)?;
        let refs = selected
            .get(id(candidate, "candidate_id")?)
            .cloned()
            .unwrap_or_default();
        let superseded: BTreeSet<_> = refs
            .iter()
            .filter_map(|reference| by_review[reference.as_str()]["supersedes_review_id"].as_str())
            .collect();
        for row in &reviews {
            let review_id = id(row, "review_id")?;
            if row["inventor_id"] == candidate["canonical_inventor_id"] && refs.contains(review_id)
            {
                budget.push(
                    candidate["reviews"]
                        .as_array_mut()
                        .ok_or(InspectError::Invalid)?,
                    review_data(row, !superseded.contains(review_id))?,
                )?;
                attached.insert(review_id.to_owned());
            }
        }
        apply_claim(candidate, &direct, false);
        apply_claim(candidate, &direct, true);
        if candidate["employment_status"] == "confirmed" {
            let interpretations = candidate["interpretations"]
                .as_array_mut()
                .ok_or(InspectError::Invalid)?;
            interpretations.push(json!("confirmed_employment_move"));
            interpretations.sort_unstable_by(|a, b| a.as_str().cmp(&b.as_str()));
        }
        let mut ids = strings(&candidate["source_ids"]);
        for row in list(&candidate["evidence"])
            .iter()
            .chain(list(&candidate["reviews"]))
        {
            ids.extend(strings(&row["source_ids"]));
        }
        candidate["source_ids"] = json!(ids);
    }
    let globally_superseded: BTreeSet<_> = reviews
        .iter()
        .filter_map(|row| row["supersedes_review_id"].as_str())
        .collect();
    let mut unbound = Vec::new();
    for row in reviews {
        let review_id = id(row, "review_id")?;
        if !attached.contains(review_id) {
            budget.push(
                &mut unbound,
                review_data(row, !globally_superseded.contains(review_id))?,
            )?;
        }
    }
    Ok(unbound)
}

/// M10 is the complete, internally generated M08 audit without transformation.
pub(crate) fn compute(base: Value, _params: &Value) -> Result<Value, InspectError> {
    corporate::bounded(base)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_binding_cap_precedes_unbounded_connected_review_closure() {
        let rows: Vec<_> = (0..80)
            .map(|index| {
                json!({"review_id": format!("r{index:03}"), "inventor_id": "I",
            "supersedes_review_id": (index > 0).then(|| format!("r{:03}", index - 1))})
            })
            .collect();
        let reviews = rows.iter().collect::<Vec<_>>();
        let candidates = vec![json!({"candidate_id": "C", "canonical_inventor_id": "I"})];
        let selected =
            select_reviews(&candidates, &reviews, &[], Some(&json!({"C": ["r039"]}))).unwrap();
        assert_eq!(selected["C"].len(), 80);
        assert!(selected["C"].contains("r000"));
        assert!(selected["C"].contains("r079"));
        let too_many: Vec<_> = (0..65).map(|index| format!("r{index:03}")).collect();
        assert!(select_reviews(&candidates, &reviews, &[], Some(&json!({"C": too_many}))).is_err());
    }

    #[test]
    fn superseded_rejection_is_history_but_two_accepted_branches_conflict() {
        let review = |id, status, active, parent| {
            json!({"review_id": id, "status": status, "active": active,
            "supersedes_review_id": parent, "claim": "employment_move", "evidence_ids": ["E"]})
        };
        let mut candidate = json!({"employment_status": "unknown", "conflicts": [], "reviews": [
            review("r0", "rejected", false, Value::Null), review("r1", "accepted", true, json!("r0"))]});
        let direct = BTreeSet::from(["E".to_owned()]);
        apply_claim(&mut candidate, &direct, false);
        assert_eq!(candidate["employment_status"], "confirmed");
        candidate["reviews"].as_array_mut().unwrap().push(review(
            "r2",
            "accepted",
            true,
            json!("r0"),
        ));
        apply_claim(&mut candidate, &direct, false);
        assert_eq!(candidate["employment_status"], "conflicting");
        assert_eq!(candidate["conflicts"], json!(["r1", "r2"]));
        assert_eq!(candidate["reviews"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn corporate_review_conflicts_do_not_override_employment_status() {
        let mut candidate = json!({"employment_status": "confirmed", "corporate_status": "unknown", "corporate_conflicts": [],
            "corporate_matches": [], "reviews": [
                {"review_id":"a","claim":"corporate_event","active":true,"status":"accepted","supersedes_review_id":null},
                {"review_id":"b","claim":"corporate_event","active":true,"status":"rejected","supersedes_review_id":null}]});
        apply_claim(&mut candidate, &BTreeSet::new(), true);
        assert_eq!(candidate["employment_status"], "confirmed");
        assert_eq!(candidate["corporate_status"], "conflicting");
        assert_eq!(candidate["corporate_conflicts"], json!(["a", "b"]));
    }

    #[test]
    fn snapshot_absence_accepts_empty_bindings_and_m10_keeps_full_audit() {
        let mut budget = RowBudget::default();
        assert!(apply(&mut [], None, Some(&json!({})), &mut budget).is_ok());
        assert!(apply(&mut [], None, Some(&json!({"C": ["R"]})), &mut budget).is_err());
        let base =
            json!({"candidates": [], "episodes": [], "unbound_reviews": [], "provenance": {}});
        assert_eq!(compute(base.clone(), &json!({})).unwrap(), base);
    }
}
