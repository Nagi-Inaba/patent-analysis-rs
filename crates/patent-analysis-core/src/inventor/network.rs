use std::collections::{BTreeMap, BTreeSet};

use num_rational::BigRational;
use num_traits::Zero;
use serde_json::{Value, json};

use super::{
    graph,
    identity::{self, Identity, PersonKey},
    models::Observation,
    numeric::{checked, exact, finish, json_size, round_float, round_ratio},
    units::{self, Unit},
};
use crate::InspectError;

pub(crate) struct Prepared<'a> {
    pub(crate) records: BTreeMap<&'a str, &'a Observation>,
    pub(crate) identities: BTreeMap<PersonKey, Vec<&'a Identity>>,
}

pub(crate) fn prepare<'a>(
    units: &[Unit],
    observations: &[&'a Observation],
    mode: &str,
) -> Result<Prepared<'a>, InspectError> {
    let rebuilt = units::form(observations, mode)?;
    let mut ordered: Vec<_> = units.iter().collect();
    ordered.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    if ordered.len() != rebuilt.len()
        || ordered.iter().zip(&rebuilt).any(|(a, b)| {
            a.id != b.id
                || a.records != b.records
                || a.people != b.people
                || a.pairs != b.pairs
                || a.codes != b.codes
                || a.applicants != b.applicants
                || a.sources != b.sources
        })
    {
        return Err(InspectError::Invalid);
    }
    let (records, identities) = super::prepare::indexes(observations);
    if identities.len() > 200 {
        return Err(InspectError::Invalid);
    }
    Ok(Prepared {
        records,
        identities,
    })
}

pub(crate) fn compute(
    units: &[Unit],
    observations: &[&Observation],
    params: &Value,
) -> Result<Value, InspectError> {
    let mode = params["unit"].as_str().unwrap_or("records");
    let prepared = prepare(units, observations, mode)?;
    let records = &prepared.records;
    let identities = &prepared.identities;
    if records
        .values()
        .filter(|row| row.date.start.is_some())
        .map(|row| &row.date.kind)
        .collect::<BTreeSet<_>>()
        .len()
        > 1
    {
        return Err(InspectError::Invalid);
    }
    let person_weight = params["person_weight"].as_str().unwrap_or("full");
    let pair_weight = params["pair_weight"].as_str().unwrap_or("joint_unit_count");
    let method = params["community_method"]
        .as_str()
        .unwrap_or("connected_components");
    let contributions = units::aggregate(units, person_weight, pair_weight);
    for value in contributions
        .people
        .values()
        .chain(contributions.pairs.values())
    {
        checked(value.clone())?;
    }
    let people: Vec<_> = identities
        .keys()
        .filter(|key| identity::eligible(key))
        .cloned()
        .collect();
    let positions: BTreeMap<_, _> = people
        .iter()
        .enumerate()
        .map(|(index, key)| (key.clone(), index))
        .collect();
    let pairs: BTreeMap<_, _> = contributions
        .pairs
        .iter()
        .filter(|((a, b), _)| identity::eligible(a) && identity::eligible(b))
        .map(|(pair, weight)| (pair.clone(), weight.clone()))
        .collect();
    if pairs.len() > 5000 {
        return Err(InspectError::Invalid);
    }
    let mut adjacency: graph::Adjacency = vec![BTreeMap::new(); people.len()];
    for ((a, b), weight) in &pairs {
        let (left, right) = (positions[a], positions[b]);
        adjacency[left].insert(right, weight.clone());
        adjacency[right].insert(left, weight.clone());
    }
    let strengths: Vec<_> = adjacency
        .iter()
        .map(|neighbors| checked(neighbors.values().cloned().sum()))
        .collect::<Result<_, _>>()?;
    let mut evidence = BTreeMap::new();
    let mut unit_evidence = BTreeMap::new();
    let mut ordered: Vec<_> = units.iter().collect();
    ordered.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    for unit in ordered {
        for (pair, ids) in &unit.pairs {
            evidence
                .entry(pair.clone())
                .or_insert_with(BTreeSet::new)
                .extend(ids.iter().cloned());
            unit_evidence
                .entry(pair.clone())
                .or_insert_with(Vec::new)
                .push(unit.id.clone());
        }
    }
    let mut edges = Vec::new();
    for ((a, b), weight) in &pairs {
        let pair = (a.clone(), b.clone());
        let ids = &evidence[&pair];
        let dates: Vec<_> = ids
            .iter()
            .map(|id| &records[id.as_str()].date)
            .filter(|date| date.start.is_some())
            .collect();
        let first = dates
            .iter()
            .min_by_key(|date| (date.start, date.end, &date.raw));
        let last = dates
            .iter()
            .max_by_key(|date| (date.end, date.start, &date.raw));
        let codes: BTreeSet<_> = ids
            .iter()
            .flat_map(|id| &records[id.as_str()].classifications)
            .collect();
        edges.push(json!({"source": identity::token(a), "target": identity::token(b), "weight": exact(weight)?,
            "unit_ids": unit_evidence[&pair], "record_ids": ids,
            "first_observation": first.map(|date| date.json()), "last_observation": last.map(|date| date.json()),
            "missing_date_records": ids.iter().filter(|id| records[id.as_str()].date.start.is_none()).count(), "classifications": codes}));
    }
    let mut preliminary = Vec::new();
    for (key, identities) in identities {
        let mut row = identity::person_json(key, identities);
        row["activity"] = exact(&contributions.people[key])?;
        row["strength"] = exact(
            &positions
                .get(key)
                .map_or_else(BigRational::zero, |&index| strengths[index].clone()),
        )?;
        preliminary.push(row);
    }
    let token_bytes = identities
        .keys()
        .map(|key| json_size(&json!(identity::token(key))))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .max()
        .unwrap_or(0);
    finish(
        json!({"nodes": preliminary, "edges": edges}),
        identities.len() * (256 + 3 * token_bytes) + 4096,
    )?;
    let unweighted = graph::betweenness(&adjacency, false)?;
    let weighted = graph::betweenness(&adjacency, true)?;
    let (rank, convergence) = graph::page_rank(&adjacency, 1000)?;
    let groups = graph::communities(&adjacency, method)?;
    let mut membership = vec![String::new(); people.len()];
    for group in &groups {
        for &index in group {
            membership[index] = identity::token(&people[group[0]]);
        }
    }
    let mut nodes = Vec::new();
    for (index, key) in people.iter().enumerate() {
        let mut row = identity::person_json(key, &identities[key]);
        row["activity"] = exact(&contributions.people[key])?;
        row["degree"] = json!(adjacency[index].len());
        row["strength"] = exact(&strengths[index])?;
        row["betweenness_unweighted"] = json!(round_ratio(&unweighted[index])?);
        row["betweenness_weighted"] = json!(round_ratio(&weighted[index])?);
        row["pagerank"] = json!(round_float(rank[index])?);
        row["community_id"] = json!(membership[index]);
        nodes.push(row);
    }
    let mut unplottable = Vec::new();
    for (key, identities) in identities
        .iter()
        .filter(|(key, _)| !identity::eligible(key))
    {
        let mut row = identity::person_json(key, identities);
        row["activity"] = exact(&contributions.people[key])?;
        row["reason"] = json!("ambiguous_identity");
        unplottable.push(row);
    }
    let communities: Vec<_> = groups
        .iter()
        .map(|group| {
            json!({"community_id": identity::token(&people[group[0]]),
        "members": group.iter().map(|&index| identity::token(&people[index])).collect::<Vec<_>>()})
        })
        .collect();
    let excluded_pair_weight: BigRational = contributions
        .pairs
        .iter()
        .filter(|((a, b), _)| !identity::eligible(a) || !identity::eligible(b))
        .map(|(_, value)| value.clone())
        .sum();
    let excluded_person_weight: BigRational = contributions
        .people
        .iter()
        .filter(|(key, _)| !identity::eligible(key))
        .map(|(_, value)| value.clone())
        .sum();
    finish(
        json!({"nodes": nodes, "edges": edges, "unplottable": unplottable, "communities": communities,
        "coverage": {"units": units.len(), "records": records.len(), "ambiguous_people": identities.keys().filter(|key| !identity::eligible(key)).count(),
            "missing_inventor_units": units.len() - contributions.person_units,
            "excluded_pair_weight": exact(&excluded_pair_weight)?, "excluded_person_weight": exact(&excluded_person_weight)?},
        "basis": {"unit": (!units.is_empty()).then_some(mode), "person_weight": person_weight, "pair_weight": pair_weight,
            "community_method": method, "metrics_scope": "full_graph", "distance": "reciprocal_strength", "precision": 12,
            "pagerank_alpha": 0.85, "pagerank_l1_tolerance": 1e-12, "pagerank_max_iterations": 1000, "algorithm_version": "inventor_graph.v1"},
        "pagerank_convergence": convergence}),
        0,
    )
}

fn token_order(token: &str) -> (String, String) {
    serde_json::from_str(token).expect("generated PersonKey token")
}

pub(crate) fn ego(
    units: &[Unit],
    observations: &[&Observation],
    params: &Value,
) -> Result<Value, InspectError> {
    let graph = compute(units, observations, params)?;
    let focus = &params["focus"];
    let focus_token = super::numeric::person_token(
        focus[0].as_str().expect("validated focus kind"),
        focus[1].as_str().expect("validated focus value"),
    );
    let hops = params["hops"].as_u64().unwrap_or(1) as usize;
    let all_nodes = graph["nodes"].as_array().expect("graph nodes");
    let all_edges = graph["edges"].as_array().expect("graph edges");
    let mut adjacency: BTreeMap<String, BTreeSet<String>> = all_nodes
        .iter()
        .map(|row| {
            (
                row["person_token"].as_str().unwrap().to_owned(),
                BTreeSet::new(),
            )
        })
        .collect();
    if !adjacency.contains_key(&focus_token) {
        return Err(InspectError::Invalid);
    }
    for edge in all_edges {
        let (a, b) = (
            edge["source"].as_str().unwrap(),
            edge["target"].as_str().unwrap(),
        );
        adjacency.get_mut(a).unwrap().insert(b.to_owned());
        adjacency.get_mut(b).unwrap().insert(a.to_owned());
    }
    let mut distances = BTreeMap::from([(focus_token.clone(), 0)]);
    for depth in 1..=hops {
        let frontier: Vec<_> = distances
            .iter()
            .filter(|(_, distance)| **distance == depth - 1)
            .map(|(token, _)| token.clone())
            .collect();
        for token in frontier {
            for neighbor in &adjacency[&token] {
                distances.entry(neighbor.clone()).or_insert(depth);
            }
        }
    }
    let nodes: Vec<_> = all_nodes
        .iter()
        .filter(|row| distances.contains_key(row["person_token"].as_str().unwrap()))
        .collect();
    let edges: Vec<_> = all_edges
        .iter()
        .filter(|edge| {
            distances.contains_key(edge["source"].as_str().unwrap())
                && distances.contains_key(edge["target"].as_str().unwrap())
        })
        .collect();
    let mut partners = Vec::new();
    for edge in all_edges
        .iter()
        .filter(|edge| edge["source"] == focus_token || edge["target"] == focus_token)
    {
        let token = if edge["source"] == focus_token {
            &edge["target"]
        } else {
            &edge["source"]
        };
        let mut partner = json!({"person_token": token});
        for field in [
            "weight",
            "unit_ids",
            "record_ids",
            "first_observation",
            "last_observation",
            "missing_date_records",
            "classifications",
        ] {
            partner[field] = edge[field].clone();
        }
        partners.push(partner);
    }
    partners.sort_unstable_by_key(|row| token_order(row["person_token"].as_str().unwrap()));
    let hop_membership: Vec<_> = nodes.iter().map(|row| json!({"person_token": row["person_token"], "hop": distances[row["person_token"].as_str().unwrap()]})).collect();
    finish(
        json!({"focus": focus, "hops": hops, "nodes": nodes, "edges": edges, "hop_membership": hop_membership,
        "partners": partners, "basis": graph["basis"], "coverage": graph["coverage"], "unplottable": graph["unplottable"],
        "omitted_nodes": all_nodes.len() - nodes.len(), "omitted_edges": all_edges.len() - edges.len()}),
        0,
    )
}

#[cfg(test)]
mod tests {
    use super::super::{identity::Resolver, models::ObservationDate};
    use super::*;

    fn observation(id: &str, names: &[&str], date: Option<&str>) -> Observation {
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
            date: ObservationDate::parse(date, "filing").unwrap(),
            publication_id: Some(id.to_owned()),
            application_id: Some(id.to_owned()),
            family_id: Some("F".to_owned()),
            classifications: vec![("ipc".to_owned(), "X".to_owned())],
            applicant_ids: Vec::new(),
            source_ids: Vec::new(),
            ordinal: 1,
        }
    }

    #[test]
    fn ego_preserves_global_metrics_and_full_population_coverage() {
        let rows = [
            observation("1", &["A", "B"], Some("2020")),
            observation("2", &["B", "C"], Some("2020")),
            observation("3", &["D"], Some("2020")),
        ];
        let refs: Vec<_> = rows.iter().collect();
        let units = units::form(&refs, "records").unwrap();
        let graph = compute(&units, &refs, &json!({})).unwrap();
        assert_eq!(graph["nodes"][1]["degree"], 2);
        assert_eq!(graph["nodes"][1]["betweenness_unweighted"], 0.333333333333);
        let ego = ego(&units, &refs, &json!({"focus": ["id", "A"]})).unwrap();
        assert_eq!(ego["nodes"].as_array().unwrap().len(), 2);
        assert_eq!(ego["nodes"][1], graph["nodes"][1]);
        assert_eq!(ego["coverage"], graph["coverage"]);
        assert_eq!(ego["omitted_nodes"], 2);
        assert_eq!(ego["partners"][0]["person_token"], "[\"id\",\"B\"]");
        assert_eq!(ego["partners"][0]["missing_date_records"], 0);
    }

    #[test]
    fn missing_dates_keep_record_evidence_and_unit_weight() {
        let rows = [
            observation("1", &["A", "B"], Some("2020")),
            observation("2", &["A", "B"], None),
        ];
        let refs: Vec<_> = rows.iter().collect();
        let units = units::form(&refs, "records").unwrap();
        let graph = compute(&units, &refs, &json!({})).unwrap();
        assert_eq!(graph["edges"][0]["weight"]["numerator"], "2");
        assert_eq!(graph["edges"][0]["record_ids"], json!(["1", "2"]));
        assert_eq!(graph["edges"][0]["missing_date_records"], 1);
        assert_eq!(graph["edges"][0]["last_observation"]["end"], "2020-12-31");
    }
}
