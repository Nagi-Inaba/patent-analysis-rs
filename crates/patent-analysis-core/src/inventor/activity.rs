use std::collections::{BTreeMap, BTreeSet};

use num_rational::BigRational;
use num_traits::Zero;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{
    identity::{self, PersonKey},
    models::{Classification, Observation},
    network::{self, Prepared},
    numeric::{exact, finish},
    units::{self, Unit},
};
use crate::{InspectError, canonical_v2::python_json};

struct Annual<'a> {
    prepared: Prepared<'a>,
    dated: BTreeMap<u16, Vec<&'a Observation>>,
    missing: Vec<String>,
    years: Vec<u16>,
    views: BTreeMap<u16, Vec<Unit>>,
}

fn annual_inputs<'a>(
    units: &[Unit],
    observations: &[&'a Observation],
    mode: &str,
) -> Result<Annual<'a>, InspectError> {
    let prepared = network::prepare(units, observations, mode)?;
    let mut dated: BTreeMap<u16, Vec<&Observation>> = BTreeMap::new();
    let mut missing = Vec::new();
    let mut kinds = BTreeSet::new();
    let mut columns = BTreeSet::new();
    for (&rid, &row) in &prepared.records {
        columns.extend(row.classifications.iter());
        if let Some(date) = row.date.start {
            kinds.insert(row.date.kind.as_str());
            dated.entry(date.year).or_default().push(row);
        } else {
            missing.push(rid.to_owned());
        }
    }
    if kinds.len() > 1
        || columns.len() > 128
        || columns
            .iter()
            .map(|code| &code.0)
            .collect::<BTreeSet<_>>()
            .len()
            > 1
    {
        return Err(InspectError::Invalid);
    }
    let years = match (dated.first_key_value(), dated.last_key_value()) {
        (Some((&first, _)), Some((&last, _))) => {
            if last - first >= 30 {
                return Err(InspectError::Invalid);
            }
            (first..=last).collect::<Vec<_>>()
        }
        _ => Vec::new(),
    };
    let mut views = BTreeMap::new();
    for &year in &years {
        views.insert(
            year,
            units::form(dated.get(&year).map_or(&[], Vec::as_slice), mode)?,
        );
    }
    Ok(Annual {
        prepared,
        dated,
        missing,
        years,
        views,
    })
}

fn witnessed(row: &Observation, person: &PersonKey) -> bool {
    row.inventors.iter().any(|identity| &identity.key == person)
}

fn tokens<'a>(people: impl IntoIterator<Item = &'a PersonKey>) -> Vec<String> {
    people.into_iter().map(identity::token).collect()
}

pub(crate) fn compute(
    units: &[Unit],
    observations: &[&Observation],
    params: &Value,
) -> Result<Value, InspectError> {
    let mode = params["unit"].as_str().unwrap_or("records");
    let person_weight = params["person_weight"].as_str().unwrap_or("full");
    let classification_weight = params["classification_weight"].as_str().unwrap_or("full");
    let method = params["community_method"]
        .as_str()
        .unwrap_or("connected_components");
    let annual = annual_inputs(units, observations, mode)?;
    let records = &annual.prepared.records;
    let identities = &annual.prepared.identities;
    let contributions = units::aggregate(units, person_weight, "joint_unit_count");
    let originals: BTreeMap<_, _> = units.iter().map(|unit| (&unit.id, unit)).collect();
    let missing_ids: BTreeSet<_> = annual.missing.iter().collect();
    let mut summaries = Vec::new();
    for (person, identities) in identities {
        let missing_units: BTreeSet<_> = units
            .iter()
            .filter(|unit| {
                unit.records.iter().any(|rid| {
                    missing_ids.contains(rid) && witnessed(records[rid.as_str()], person)
                })
            })
            .map(|unit| &unit.id)
            .collect();
        let mut row = identity::person_json(person, identities);
        row["eligible"] = json!(identity::eligible(person));
        row["cumulative_unit_activity"] = exact(&contributions.people[person])?;
        row["cumulative_unique_units"] = json!(
            units
                .iter()
                .filter(|unit| unit.people.contains(person))
                .count()
        );
        row["annual_unit_presences"] = json!(
            annual
                .views
                .values()
                .flatten()
                .filter(|unit| unit.people.contains(person))
                .count()
        );
        row["missing_date_unit_ids"] = json!(missing_units);
        summaries.push(row);
    }
    let mut output = Vec::new();
    let mut calendar = Vec::new();
    let mut previous_people = BTreeSet::new();
    let mut previous_partners: BTreeMap<PersonKey, BTreeSet<PersonKey>> = BTreeMap::new();
    for &year in &annual.years {
        let annual_units = &annual.views[&year];
        let dated: &[&Observation] = annual.dated.get(&year).map_or(&[], Vec::as_slice);
        let graph = network::compute(
            annual_units,
            dated,
            &json!({"unit": mode, "community_method": method}),
        )?;
        let communities: BTreeMap<_, _> = graph["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|node| {
                (
                    node["person_token"].as_str().unwrap().to_owned(),
                    node["community_id"].clone(),
                )
            })
            .collect();
        let mut partners: BTreeMap<PersonKey, BTreeSet<PersonKey>> = BTreeMap::new();
        let current_people: BTreeSet<_> = annual_units
            .iter()
            .flat_map(|unit| unit.people.iter().cloned())
            .collect();
        for unit in annual_units {
            for (a, b) in unit
                .pairs
                .keys()
                .filter(|(a, b)| identity::eligible(a) && identity::eligible(b))
            {
                partners.entry(a.clone()).or_default().insert(b.clone());
                partners.entry(b.clone()).or_default().insert(a.clone());
            }
        }
        calendar.push(json!({"year": year, "observed": !dated.is_empty(), "record_count": dated.len(), "unit_count": annual_units.len()}));
        for person in current_people.union(&previous_people) {
            let selected: Vec<_> = annual_units
                .iter()
                .filter(|unit| unit.people.contains(person))
                .collect();
            let mut total = BigRational::zero();
            let mut profile: BTreeMap<Classification, BigRational> = BTreeMap::new();
            for unit in &selected {
                let value = units::weight(
                    originals[&unit.id].people.len(),
                    person_weight == "fractional",
                );
                total += &value;
                let codes: BTreeSet<_> = unit
                    .records
                    .iter()
                    .map(|rid| records[rid.as_str()])
                    .filter(|row| witnessed(row, person))
                    .flat_map(|row| row.classifications.iter().cloned())
                    .collect();
                for code in &codes {
                    *profile.entry(code.clone()).or_default() +=
                        &value * units::weight(codes.len(), classification_weight == "fractional");
                }
            }
            let empty = BTreeSet::new();
            let before = previous_partners.get(person).unwrap_or(&empty);
            let after = partners.get(person).unwrap_or(&empty);
            let record_ids: BTreeSet<_> = selected
                .iter()
                .flat_map(|unit| &unit.records)
                .filter(|rid| witnessed(records[rid.as_str()], person))
                .collect();
            let classifications: Vec<_> = profile
                .iter()
                .map(|(code, value)| Ok(json!({"classification": code, "count": exact(value)?})))
                .collect::<Result<_, InspectError>>()?;
            let token = identity::token(person);
            output.push(json!({"person_token": token, "year": year, "observed": !selected.is_empty(),
                "unit_count": (!selected.is_empty()).then_some(selected.len()), "unit_ids": selected.iter().map(|unit| &unit.id).collect::<Vec<_>>(),
                "record_ids": record_ids, "activity": if selected.is_empty() { Value::Null } else { exact(&total)? },
                "classifications": classifications, "partners": tokens(after), "added_partners": tokens(after.difference(before)),
                "continued_partners": tokens(after.intersection(before)), "not_observed_partners": tokens(before.difference(after)),
                "community_id": communities.get(&token)}));
        }
        previous_people = current_people;
        previous_partners = partners;
    }
    finish(
        json!({"people": summaries, "calendar": calendar, "observations": output, "missing_date_record_ids": annual.missing,
        "basis": {"unit": (!units.is_empty()).then_some(mode), "person_weight": person_weight, "classification_weight": classification_weight,
            "annual_person_denominator": "original_unit_unique_people_including_unresolved", "cumulative": "unique_units", "annual": "year_local_unit_presences",
            "partner_comparison": "adjacent_calendar_years", "community_method": method, "annual_graph_basis": "year_local_units",
            "absence": "not_observed_not_inactivity", "precision": 12},
        "coverage": {"records": records.len(), "missing_date_records": annual.missing.len(), "ambiguous_people": identities.keys().filter(|person| !identity::eligible(person)).count()}}),
        0,
    )
}

struct FlowNode {
    id: String,
    year: u16,
    kind: &'static str,
    members: BTreeSet<PersonKey>,
    split: bool,
    merge: bool,
}

impl FlowNode {
    fn json(&self) -> Value {
        json!({"node_id": self.id, "year": self.year, "kind": self.kind, "members": tokens(&self.members),
            "size": self.members.len(), "split": self.split, "merge": self.merge})
    }
}

fn group_id(year: u16, kind: &str, members: &[String]) -> String {
    let payload = python_json(&json!([year, kind, members]), false, false);
    format!("{year}:{kind}:{:x}", Sha256::digest(payload.as_bytes()))
}

fn connect(
    nodes: &[FlowNode],
    links: &mut Vec<Value>,
    source: usize,
    target: usize,
    members: &BTreeSet<PersonKey>,
    kind: &str,
) {
    links.push(json!({"source": nodes[source].id, "target": nodes[target].id, "source_year": nodes[source].year,
        "target_year": nodes[target].year, "members": tokens(members), "width": members.len(), "kind": kind}));
}

fn auxiliary(
    nodes: &mut Vec<FlowNode>,
    links: &mut Vec<Value>,
    cluster: usize,
    members: BTreeSet<PersonKey>,
    year: u16,
    kind: &'static str,
    incoming: bool,
) {
    if members.is_empty() {
        return;
    }
    let payload: Vec<_> = std::iter::once(nodes[cluster].id.clone())
        .chain(tokens(&members))
        .collect();
    let index = nodes.len();
    nodes.push(FlowNode {
        id: group_id(year, kind, &payload),
        year,
        kind,
        members: members.clone(),
        split: false,
        merge: false,
    });
    if incoming {
        connect(nodes, links, index, cluster, &members, kind);
    } else {
        connect(nodes, links, cluster, index, &members, kind);
    }
}

fn person_from_token(token: &str) -> PersonKey {
    let (kind, value): (String, String) =
        serde_json::from_str(token).expect("generated PersonKey token");
    (
        match kind.as_str() {
            "id" => "id",
            "name" => "name",
            _ => unreachable!("eligible graph community"),
        },
        value,
    )
}

pub(crate) fn cluster_flow(
    units: &[Unit],
    observations: &[&Observation],
    params: &Value,
) -> Result<Value, InspectError> {
    let mode = params["unit"].as_str().unwrap_or("records");
    let method = params["community_method"]
        .as_str()
        .unwrap_or("connected_components");
    let pair_weight = params["pair_weight"].as_str().unwrap_or("joint_unit_count");
    let annual = annual_inputs(units, observations, mode)?;
    let mut yearly: BTreeMap<u16, Vec<usize>> = BTreeMap::new();
    let mut nodes = Vec::new();
    let mut links = Vec::new();
    for &year in &annual.years {
        let graph = network::compute(
            &annual.views[&year],
            annual.dated.get(&year).map_or(&[], Vec::as_slice),
            &json!({"unit": mode, "pair_weight": pair_weight, "community_method": method}),
        )?;
        let mut groups = Vec::new();
        for community in graph["communities"].as_array().unwrap() {
            let members: BTreeSet<_> = community["members"]
                .as_array()
                .unwrap()
                .iter()
                .map(|token| person_from_token(token.as_str().unwrap()))
                .collect();
            groups.push(nodes.len());
            nodes.push(FlowNode {
                id: group_id(year, "cluster", &tokens(&members)),
                year,
                kind: "cluster",
                members,
                split: false,
                merge: false,
            });
        }
        yearly.insert(year, groups);
    }
    for adjacent in annual.years.windows(2) {
        let year = adjacent[0];
        let old = &yearly[&year];
        let new = &yearly[&adjacent[1]];
        let before: BTreeSet<_> = old
            .iter()
            .flat_map(|&index| nodes[index].members.iter().cloned())
            .collect();
        let after: BTreeSet<_> = new
            .iter()
            .flat_map(|&index| nodes[index].members.iter().cloned())
            .collect();
        for &source in old {
            let mut targets = 0;
            for &target in new {
                let shared = nodes[source]
                    .members
                    .intersection(&nodes[target].members)
                    .cloned()
                    .collect::<BTreeSet<_>>();
                if !shared.is_empty() {
                    connect(
                        &nodes,
                        &mut links,
                        source,
                        target,
                        &shared,
                        "shared_members",
                    );
                    targets += 1;
                }
            }
            nodes[source].split = targets > 1;
            let residual = nodes[source].members.difference(&after).cloned().collect();
            auxiliary(
                &mut nodes,
                &mut links,
                source,
                residual,
                year + 1,
                "not_observed",
                false,
            );
        }
        for &target in new {
            nodes[target].merge = old
                .iter()
                .filter(|&&source| !nodes[target].members.is_disjoint(&nodes[source].members))
                .count()
                > 1;
            let residual = nodes[target].members.difference(&before).cloned().collect();
            auxiliary(
                &mut nodes,
                &mut links,
                target,
                residual,
                year,
                "newly_observed",
                true,
            );
        }
    }
    if let (Some(first), Some(last)) = (annual.years.first(), annual.years.last()) {
        for &index in &yearly[first] {
            let members = nodes[index].members.clone();
            auxiliary(
                &mut nodes,
                &mut links,
                index,
                members,
                *first,
                "scope_entry",
                true,
            );
        }
        for &index in &yearly[last] {
            let members = nodes[index].members.clone();
            auxiliary(
                &mut nodes,
                &mut links,
                index,
                members,
                *last,
                "scope_exit",
                false,
            );
        }
    }
    let dated_people: BTreeSet<_> = annual
        .dated
        .values()
        .flatten()
        .flat_map(|row| row.inventor_keys())
        .collect();
    let mut unplottable = Vec::new();
    for (person, identities) in &annual.prepared.identities {
        let mut reasons = Vec::new();
        if !identity::eligible(person) {
            reasons.push("ambiguous_identity");
        }
        if !dated_people.contains(person) {
            reasons.push("missing_date");
        }
        if !reasons.is_empty() {
            let mut row = identity::person_json(person, identities);
            row["reasons"] = json!(reasons);
            unplottable.push(row);
        }
    }
    nodes.sort_unstable_by(|a, b| {
        a.year
            .cmp(&b.year)
            .then_with(|| a.kind.cmp(b.kind))
            .then_with(|| a.members.cmp(&b.members))
    });
    links.sort_unstable_by(|a, b| {
        (
            a["source_year"].as_u64(),
            a["source"].as_str(),
            a["target"].as_str(),
        )
            .cmp(&(
                b["source_year"].as_u64(),
                b["source"].as_str(),
                b["target"].as_str(),
            ))
    });
    let nodes: Vec<_> = nodes.iter().map(FlowNode::json).collect();
    let calendar: Vec<_> = annual.years.iter().map(|year| json!({"year": year, "observed": annual.dated.get(year).is_some_and(|rows| !rows.is_empty())})).collect();
    finish(
        json!({"unplottable": unplottable, "nodes": nodes, "links": links, "calendar": calendar,
        "missing_date_record_ids": annual.missing,
        "basis": {"community_method": method, "pair_weight": pair_weight, "graph_scope": "full_year_local_units",
            "links": "adjacent_calendar_years_only", "width": "observed_person_memberships", "boundary": "scope_entry_exit_not_activity_claim"},
        "coverage": {"records": annual.prepared.records.len(), "missing_date_records": annual.missing.len(),
            "ambiguous_people": annual.prepared.identities.keys().filter(|person| !identity::eligible(person)).count()}}),
        0,
    )
}

#[cfg(test)]
mod tests {
    use super::super::{identity::Resolver, models::ObservationDate};
    use super::*;

    fn observation(id: &str, names: &[&str], date: &str, code: &str) -> Observation {
        Observation {
            record_id: id.to_owned(),
            inventors: names
                .iter()
                .map(|name| {
                    Resolver::default()
                        .resolve(Some(name), None)
                        .unwrap()
                        .unwrap()
                })
                .collect(),
            date: ObservationDate::parse(Some(date), "filing").unwrap(),
            publication_id: Some(id.to_owned()),
            application_id: Some(id.to_owned()),
            family_id: Some("F".to_owned()),
            classifications: vec![("ipc".to_owned(), code.to_owned())],
            applicant_ids: Vec::new(),
            source_ids: Vec::new(),
            ordinal: 1,
        }
    }

    #[test]
    fn annual_fractional_denominator_uses_original_family_and_witnessed_codes() {
        let rows = [
            observation("1", &["A"], "2020", "X"),
            observation("2", &["B"], "2021", "Y"),
        ];
        let refs: Vec<_> = rows.iter().collect();
        let units = units::form(&refs, "family").unwrap();
        let result = compute(&units, &refs, &json!({"unit": "family", "person_weight": "fractional", "classification_weight": "fractional"})).unwrap();
        assert_eq!(
            result["people"][0]["cumulative_unit_activity"]["denominator"],
            "2"
        );
        assert_eq!(result["observations"][0]["activity"]["denominator"], "2");
        assert_eq!(
            result["observations"][0]["classifications"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            result["observations"][0]["classifications"][0]["classification"],
            json!(["ipc", "X"])
        );
        assert_eq!(result["observations"][1]["observed"], false);
        assert_eq!(result["observations"][1]["activity"], Value::Null);
    }

    #[test]
    fn empty_calendar_year_resets_partner_comparison_and_flows_have_no_gap_links() {
        let rows = [
            observation("1", &["A", "B"], "2020", "X"),
            observation("2", &["A", "C"], "2022", "X"),
        ];
        let refs: Vec<_> = rows.iter().collect();
        let units = units::form(&refs, "records").unwrap();
        let activity = compute(&units, &refs, &json!({})).unwrap();
        assert_eq!(activity["calendar"][1]["observed"], false);
        let reappeared = activity["observations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["year"] == 2022 && row["person_token"] == "[\"id\",\"A\"]")
            .unwrap();
        assert_eq!(reappeared["added_partners"], json!(["[\"id\",\"C\"]"]));
        assert_eq!(reappeared["not_observed_partners"], json!([]));
        let flow = cluster_flow(&units, &refs, &json!({})).unwrap();
        let links = flow["links"].as_array().unwrap();
        assert_eq!(links.len(), 4);
        assert!(links.iter().all(|link| link["kind"] != "shared_members"));
        for node in flow["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|node| node["kind"] == "cluster")
        {
            let incoming: u64 = links
                .iter()
                .filter(|link| link["target"] == node["node_id"])
                .map(|link| link["width"].as_u64().unwrap())
                .sum();
            let outgoing: u64 = links
                .iter()
                .filter(|link| link["source"] == node["node_id"])
                .map(|link| link["width"].as_u64().unwrap())
                .sum();
            assert_eq!(incoming, node["size"].as_u64().unwrap());
            assert_eq!(outgoing, node["size"].as_u64().unwrap());
        }
    }
}
