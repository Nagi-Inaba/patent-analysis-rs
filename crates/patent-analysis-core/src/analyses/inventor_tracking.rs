use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::{Value, json};
use unicode_normalization::UnicodeNormalization;

use super::advanced::{Budget, Capacity, Output, year};
use crate::unicode16::trim;

type Membership = BTreeMap<(i64, String), String>;
type Counts = BTreeMap<(i64, String), usize>;
type TripleCounts = BTreeMap<(i64, String, String), usize>;

struct Observation {
    year: i64,
    inventor: String,
    count: usize,
    missing: usize,
    applicants: Vec<String>,
}

fn relationships(
    observed: &[Observation],
    coedges: &TripleCounts,
) -> (Vec<Value>, Membership, Vec<Value>, Vec<Value>) {
    let mut by_year: BTreeMap<i64, BTreeSet<&str>> = BTreeMap::new();
    for observation in observed {
        by_year
            .entry(observation.year)
            .or_default()
            .insert(&observation.inventor);
    }
    let mut clusters = Vec::new();
    let mut membership = Membership::new();
    for (year, names) in by_year {
        let mut adjacency: BTreeMap<&str, BTreeSet<&str>> =
            names.iter().map(|&name| (name, BTreeSet::new())).collect();
        for (edge_year, source, target) in coedges.keys() {
            if *edge_year == year {
                adjacency
                    .get_mut(source.as_str())
                    .expect("observed pair endpoint")
                    .insert(target);
                adjacency
                    .get_mut(target.as_str())
                    .expect("observed pair endpoint")
                    .insert(source);
            }
        }
        let mut remaining = names;
        let mut index = 0;
        while let Some(&first) = remaining.first() {
            let mut pending = vec![first];
            let mut members = BTreeSet::new();
            while let Some(name) = pending.pop() {
                if members.insert(name) {
                    pending.extend(
                        adjacency[name]
                            .iter()
                            .copied()
                            .filter(|neighbor| !members.contains(neighbor)),
                    );
                }
            }
            for name in &members {
                remaining.remove(name);
            }
            index += 1;
            let identity = format!("{year}:{index}");
            clusters.push(json!({"cluster_id": identity, "year": year, "members": members}));
            for name in members {
                membership.insert((year, name.to_owned()), identity.clone());
            }
        }
    }
    let mut flows: BTreeMap<(&str, &str), Vec<&str>> = BTreeMap::new();
    for ((year, name), source) in &membership {
        if let Some(target) = membership.get(&(year + 1, name.clone())) {
            flows.entry((source, target)).or_default().push(name);
        }
    }
    let mut outgoing: HashMap<&str, usize> = HashMap::new();
    let mut incoming: HashMap<&str, usize> = HashMap::new();
    for &(source, target) in flows.keys() {
        *outgoing.entry(source).or_default() += 1;
        *incoming.entry(target).or_default() += 1;
    }
    // BTreeMap compares the string IDs, so :10 sorts before :2, as in Python.
    let links = flows
        .into_iter()
        .map(|((source, target), mut names)| {
            names.sort_unstable();
            json!({"source": source, "target": target, "inventors": names, "count": names.len(),
            "split": outgoing[source] > 1, "merge": incoming[target] > 1})
        })
        .collect();
    let mut changes = Vec::new();
    let mut previous: HashMap<&str, &Observation> = HashMap::new();
    for observation in observed {
        let name = observation.inventor.as_str();
        if let Some(before) = previous.get(name) {
            let known = before.missing == 0 && observation.missing == 0;
            let before_applicants: BTreeSet<_> = before.applicants.iter().collect();
            let after_applicants: BTreeSet<_> = observation.applicants.iter().collect();
            let added: Vec<_> = if known {
                after_applicants
                    .difference(&before_applicants)
                    .copied()
                    .collect()
            } else {
                Vec::new()
            };
            let removed: Vec<_> = if known {
                before_applicants
                    .difference(&after_applicants)
                    .copied()
                    .collect()
            } else {
                Vec::new()
            };
            let status = if !known {
                "unknown"
            } else if !added.is_empty() || !removed.is_empty() {
                "changed"
            } else {
                "unchanged"
            };
            changes.push(
                json!({"inventor": name, "from_year": before.year, "to_year": observation.year,
                "gap_years": observation.year - before.year - 1,
                "from_cluster": membership[&(before.year, before.inventor.clone())],
                "to_cluster": membership[&(observation.year, observation.inventor.clone())],
                "status": status, "added_applicants": added, "removed_applicants": removed}),
            );
        }
        previous.insert(name, observation);
    }
    (clusters, membership, links, changes)
}

pub(super) fn compute(params: &Value, rows: &[Vec<Vec<&str>>]) -> Result<Output, Capacity> {
    let identity_kind = params["identity_kind"].as_str().unwrap_or("name");
    let mut observations = Counts::new();
    let mut missing = Counts::new();
    let mut pairs = TripleCounts::new();
    let mut associations = TripleCounts::new();
    let mut inventors: BTreeSet<String> = BTreeSet::new();
    let mut years = BTreeSet::new();
    let mut budget = Budget::default();
    let mut visible = 0;
    for row in rows {
        if row[0].len() > 1 {
            return Err(Capacity);
        }
        let observed_year = year(&row[0]);
        let names: Vec<String> = if identity_kind == "name" {
            let mut normalized = BTreeSet::new();
            for name in &row[1] {
                let name: String = name.nfkc().collect();
                let name = trim(&name);
                if name.is_empty() || serde_json::to_vec(name).map_err(|_| Capacity)?.len() > 4096 {
                    return Err(Capacity);
                }
                normalized.insert(name.to_owned());
            }
            normalized.into_iter().collect()
        } else {
            row[1].iter().map(|name| (*name).to_owned()).collect()
        };
        let applicants = &row[2];
        let Some(observed_year) = observed_year.filter(|_| !names.is_empty()) else {
            continue;
        };
        inventors.extend(names.iter().cloned());
        years.insert(observed_year);
        if inventors.len() > 20
            || years.last().expect("year inserted") - years.first().expect("year inserted") >= 12
        {
            return Err(Capacity);
        }
        let n = names.len();
        budget.reserve(n + n * n.saturating_sub(1) / 2 + n * applicants.len(), 0)?;
        visible += 1;
        for name in &names {
            *observations
                .entry((observed_year, name.clone()))
                .or_default() += 1;
            if applicants.is_empty() {
                *missing.entry((observed_year, name.clone())).or_default() += 1;
            }
        }
        let mut ordered: Vec<_> = names.iter().collect();
        ordered.sort_unstable();
        for (i, &a) in ordered.iter().enumerate() {
            for &b in &ordered[i + 1..] {
                *pairs
                    .entry((observed_year, a.clone(), b.clone()))
                    .or_default() += 1;
            }
        }
        for name in &names {
            for &applicant in applicants {
                *associations
                    .entry((observed_year, name.clone(), applicant.to_owned()))
                    .or_default() += 1;
            }
        }
        if observations.len() + pairs.len() + associations.len() > 100_000 {
            return Err(Capacity);
        }
    }
    let affiliations: Vec<_> = associations.iter().map(|((year, name, applicant), count)| {
        json!({"year": year, "inventor": name, "applicant": applicant, "count": count})
    }).collect();
    let mut applicants_by_key: BTreeMap<(i64, &str), Vec<String>> = BTreeMap::new();
    for (year, name, applicant) in associations.keys() {
        applicants_by_key
            .entry((*year, name))
            .or_default()
            .push(applicant.clone());
    }
    let observed: Vec<_> = observations
        .iter()
        .map(|((year, name), count)| Observation {
            year: *year,
            inventor: name.clone(),
            count: *count,
            missing: missing.get(&(*year, name.clone())).copied().unwrap_or(0),
            applicants: applicants_by_key
                .remove(&(*year, name.as_str()))
                .unwrap_or_default(),
        })
        .collect();
    let coedges: Vec<_> = pairs.iter().map(|((year, source, target), count)| {
        json!({"year": year, "source": source, "target": target, "count": count})
    }).collect();
    let (clusters, membership, links, changes) = relationships(&observed, &pairs);
    let observation_rows: Vec<_> = observed.iter().map(|observation| json!({
        "year": observation.year, "inventor": observation.inventor, "count": observation.count,
        "missing_applicant_rows": observation.missing, "applicants": observation.applicants,
        "cluster_id": membership[&(observation.year, observation.inventor.clone())],
    })).collect();
    let inventor_rows: Vec<_> = inventors.iter().map(|name| {
        let relevant: Vec<_> = observations.iter().filter(|((_, inventor), _)| inventor == name).collect();
        let count: usize = relevant.iter().map(|(_, count)| **count).sum();
        let first_year = relevant.first().expect("observed inventor").0.0;
        let last_year = relevant.last().expect("observed inventor").0.0;
        json!({"inventor": name, "count": count, "first_year": first_year, "last_year": last_year})
    }).collect();
    Ok(Output {
        visible,
        contributions: budget.contributions,
        payload: json!({"identity_kind": identity_kind, "years": years, "inventors": inventor_rows,
            "observations": observation_rows, "co_inventions": coedges, "affiliations": affiliations,
            "clusters": clusters, "cluster_links": links, "affiliation_changes": changes}),
        warnings: vec![
            "出願人との関係は同じ特許レコードでの共記載であり、雇用・転職を示しません。",
            if identity_kind == "name" {
                "名前を用いる場合、同姓同名・表記揺れを自動で識別しません。"
            } else {
                "発明者IDは入力データの同一性を前提とし、外部照合しません。"
            },
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clusters_split_and_missing_applicant_changes_stay_unknown() {
        let rows = vec![
            vec![vec!["2020"], vec!["Ａ", "A", "B"], vec!["Old"]],
            vec![vec!["2021"], vec!["A"], vec!["New"]],
            vec![vec!["2021"], vec!["B"], vec![]],
        ];
        let result = compute(&json!({}), &rows).ok().unwrap();
        assert_eq!(result.visible, 3);
        assert_eq!(result.contributions, 8);
        assert_eq!(result.payload["clusters"][0]["members"], json!(["A", "B"]));
        assert_eq!(result.payload["cluster_links"][0]["split"], true);
        assert_eq!(
            result.payload["affiliation_changes"][0]["status"],
            "changed"
        );
        assert_eq!(
            result.payload["affiliation_changes"][1]["status"],
            "unknown"
        );
        assert_eq!(
            result.payload["affiliation_changes"][1]["removed_applicants"],
            json!([])
        );
        assert_eq!(result.warnings.len(), 2);
    }

    #[test]
    fn date_multiplicity_is_checked_before_blank_skip_and_year_span_is_closed() {
        assert!(compute(&json!({}), &[vec![vec!["bad", "2020"], vec![], vec![]]]).is_err());
        assert!(
            compute(
                &json!({}),
                &[
                    vec![vec!["2020"], vec!["A"], vec![]],
                    vec![vec!["2032"], vec!["A"], vec![]]
                ]
            )
            .is_err()
        );
        assert!(
            compute(
                &json!({}),
                &[
                    vec![vec!["2020"], vec!["A"], vec![]],
                    vec![vec!["2031"], vec!["A"], vec![]]
                ]
            )
            .is_ok()
        );
    }

    #[test]
    fn cluster_link_ids_sort_as_strings() {
        let names: Vec<_> = (0..20).map(|index| format!("N{index:02}")).collect();
        let rows: Vec<_> = ["2020", "2021"]
            .into_iter()
            .flat_map(|year| {
                names
                    .iter()
                    .map(move |name| vec![vec![year], vec![name.as_str()], vec![]])
            })
            .collect();
        let result = compute(&json!({"identity_kind": "id"}), &rows)
            .ok()
            .unwrap();
        assert_eq!(result.payload["cluster_links"][1]["source"], "2020:10");
        assert_eq!(result.payload["cluster_links"][11]["source"], "2020:2");
    }
}
