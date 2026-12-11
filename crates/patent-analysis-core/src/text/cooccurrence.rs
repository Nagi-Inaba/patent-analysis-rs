use std::{cmp::Reverse, collections::BTreeMap};

use serde_json::{Value, json};

use crate::errors::AnalysisContractError;

use super::{Corpus, tokenize::LIMIT};

const MAX_PAIR_UPDATES: usize = 10_000_000;
const ROUNDS: usize = 30;
const COMMUNITY_LABELS: usize = 5;

struct Edge {
    u: usize,
    v: usize,
    count: usize,
    weight: f64,
}

fn weight(metric: &str, pair: usize, u: usize, v: usize, documents: usize) -> f64 {
    let (pair, u, v, documents) = (pair as f64, u as f64, v as f64, documents as f64);
    match metric {
        "jaccard" => pair / (u + v - pair),
        "dice" => 2.0 * pair / (u + v),
        "cosine" => pair / (u * v).sqrt(),
        "lift" => pair * documents / (u * v),
        "pmi" => (pair * documents / (u * v)).ln(),
        _ => unreachable!("validated metric"),
    }
}

fn propagate(neighbors: &[Vec<(usize, f64)>]) -> Vec<usize> {
    let mut labels: Vec<_> = (0..neighbors.len()).collect();
    let mut next = labels.clone();
    let mut scores = vec![0.0; labels.len()];
    for _ in 0..ROUNDS {
        for (index, adjacent) in neighbors.iter().enumerate() {
            scores.fill(0.0);
            for &(neighbor, weight) in adjacent {
                scores[labels[neighbor]] += weight.max(0.0);
            }
            let mut strongest = 0.0;
            next[index] = labels[index];
            for (label, &score) in scores.iter().enumerate() {
                if score > strongest {
                    strongest = score;
                    next[index] = label;
                }
            }
        }
        if next == labels {
            break;
        }
        std::mem::swap(&mut labels, &mut next);
    }
    labels
}

pub(super) fn compute(corpus: &Corpus, params: &Value) -> Result<Value, AnalysisContractError> {
    let metric = params["metric"].as_str().unwrap_or("jaccard");
    let min_df = params["min_df"].as_u64().unwrap_or(2) as usize;
    let top = params["top_terms"].as_u64().unwrap_or(40) as usize;
    let mut nodes: Vec<_> = (0..corpus.terms.len())
        .filter(|&i| corpus.terms[i].doc_freq >= min_df)
        .collect();
    nodes.sort_unstable_by_key(|&i| (Reverse(corpus.terms[i].doc_freq), &corpus.terms[i].name));
    nodes.truncate(top);
    nodes.sort_unstable_by_key(|&i| &corpus.terms[i].name);

    let n = nodes.len();
    let mut slot = vec![None; corpus.terms.len()];
    for (index, &term) in nodes.iter().enumerate() {
        slot[term] = Some(index);
    }
    let mut pairs = vec![0_usize; n * n];
    let mut selected = Vec::with_capacity(n);
    let mut updates = 0;
    for doc in &corpus.documents {
        selected.clear();
        selected.extend(doc.counts.keys().filter_map(|&term| slot[term]));
        selected.sort_unstable();
        let count = selected.len();
        updates += count * count.saturating_sub(1) / 2;
        if updates > MAX_PAIR_UPDATES {
            return Err(LIMIT);
        }
        for (i, &u) in selected.iter().enumerate() {
            for &v in &selected[i + 1..] {
                pairs[u * n + v] += 1;
            }
        }
    }

    let min_pair = params["min_cooccurrence"].as_u64().unwrap_or(2) as usize;
    let max_edges = params["max_edges"].as_u64().unwrap_or(200) as usize;
    let mut edges = Vec::new();
    for u in 0..n {
        for v in u + 1..n {
            let count = pairs[u * n + v];
            if count >= min_pair {
                let score = weight(
                    metric,
                    count,
                    corpus.terms[nodes[u]].doc_freq,
                    corpus.terms[nodes[v]].doc_freq,
                    corpus.documents.len(),
                );
                edges.push(Edge {
                    u,
                    v,
                    count,
                    weight: score,
                });
            }
        }
    }
    edges.sort_unstable_by(|a, b| {
        b.weight
            .total_cmp(&a.weight)
            .then_with(|| (Reverse(a.count), a.u, a.v).cmp(&(Reverse(b.count), b.u, b.v)))
    });
    edges.truncate(max_edges);
    let mut adjacent = vec![Vec::new(); n];
    for edge in &edges {
        adjacent[edge.u].push((edge.v, edge.weight));
        adjacent[edge.v].push((edge.u, edge.weight));
    }
    for neighbors in &mut adjacent {
        neighbors.sort_unstable_by_key(|&(node, _)| node);
    }
    let labels = propagate(&adjacent);
    let mut clusters = BTreeMap::<usize, Vec<usize>>::new();
    for (node, label) in labels.into_iter().enumerate() {
        clusters.entry(label).or_default().push(node);
    }
    let mut clusters = clusters.into_values().collect::<Vec<_>>();
    clusters.sort_unstable_by_key(|group| (Reverse(group.len()), group[0]));
    let mut relabel = vec![0; n];
    let communities = clusters
        .into_iter()
        .enumerate()
        .map(|(id, mut group)| {
            for &node in &group {
                relabel[node] = id;
            }
            group.sort_unstable_by_key(|&node| (Reverse(corpus.terms[nodes[node]].doc_freq), node));
            let top_terms = group
                .iter()
                .take(COMMUNITY_LABELS)
                .map(|&node| &corpus.terms[nodes[node]].name)
                .collect::<Vec<_>>();
            json!({"community_id": id, "size":group.len(), "top_terms":top_terms})
        })
        .collect::<Vec<_>>();
    let node_rows = nodes
        .iter()
        .enumerate()
        .map(|(index, &term)| {
            json!({
                "term": corpus.terms[term].name, "doc_freq": corpus.terms[term].doc_freq,
                "degree": adjacent[index].len(),
                "weighted_degree": adjacent[index].iter().fold(0.0, |sum, &(_, weight)| sum + weight),
                "community_id": relabel[index],
            })
        })
        .collect::<Vec<_>>();
    let edge_rows = edges.iter().map(|edge| json!({
        "source": corpus.terms[nodes[edge.u]].name, "target": corpus.terms[nodes[edge.v]].name,
        "cooccurrence": edge.count, "weight": edge.weight,
    })).collect::<Vec<_>>();
    Ok(
        json!({"document_count":corpus.documents.len(), "metric":metric,
        "nodes":node_rows, "edges":edge_rows, "communities":communities}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weights_use_documents_and_allow_negative_pmi() {
        let expected = [
            ("jaccard", 1.0 / 6.0),
            ("dice", 2.0 / 7.0),
            ("cosine", 1.0 / 12.0_f64.sqrt()),
            ("lift", 2.0 / 3.0),
            ("pmi", (2.0 / 3.0_f64).ln()),
        ];
        for (metric, value) in expected {
            assert!(
                (weight(metric, 1, 3, 4, 8) - value).abs() < 1e-12,
                "{metric}"
            );
        }
    }

    #[test]
    fn propagation_updates_synchronously_and_uses_positive_edges_only() {
        assert_eq!(
            propagate(&[vec![(1, 1.0)], vec![(0, 1.0)], vec![(1, -1.0)]]),
            [0, 1, 2]
        );
        assert_eq!(
            propagate(&[
                vec![(1, 1.0), (2, 1.0)],
                vec![(0, 1.0), (2, 1.0)],
                vec![(0, 1.0), (1, 1.0)]
            ]),
            [0, 0, 0]
        );
    }
}
