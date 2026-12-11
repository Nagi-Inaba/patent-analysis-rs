use std::collections::BTreeSet;

use serde_json::{Value, json};

use crate::{
    errors::AnalysisContractError, inputs::AnalysisSpec, population::Population, unicode16::trim,
};

use super::{Corpus, role};

const IDS: AnalysisContractError =
    AnalysisContractError("representative analysis requires unique nonempty document identifiers");
const TARGET: AnalysisContractError =
    AnalysisContractError("target_id has no nonempty document in the selected population");
const MAX_TITLE: usize = 160;

type Sparse = Vec<(usize, f64)>;

struct Article<'a> {
    id: &'a str,
    title: Option<String>,
    vector: Sparse,
    relevance: f64,
}

fn bounded_title(text: &str) -> Option<String> {
    let mut title = String::new();
    let mut open = false;
    for ch in text.chars() {
        if crate::unicode16::py_isspace(ch) {
            if !title.is_empty() {
                open = true;
            }
            continue;
        }
        if ch.is_control()
            || matches!(ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}'
                | '\u{2066}'..='\u{2069}' | '\u{feff}' | '\u{fdd0}'..='\u{fdef}')
            || (u32::from(ch) & 0xffff) >= 0xfffe
        {
            continue;
        }
        if open {
            title.push(' ');
            open = false;
        }
        title.push(ch);
        if title.len() >= 4 * MAX_TITLE {
            break;
        }
    }
    let title: String = title.chars().take(MAX_TITLE).collect();
    (!title.trim().is_empty()).then(|| title.trim_end().to_owned())
}

fn dot(left: &Sparse, right: &Sparse) -> f64 {
    let (mut a, mut b) = (0, 0);
    let mut sum = 0.0;
    while a < left.len() && b < right.len() {
        match left[a].0.cmp(&right[b].0) {
            std::cmp::Ordering::Less => a += 1,
            std::cmp::Ordering::Greater => b += 1,
            std::cmp::Ordering::Equal => {
                sum += left[a].1 * right[b].1;
                a += 1;
                b += 1;
            }
        }
    }
    sum.clamp(0.0, 1.0)
}

fn representatives(items: &[Article<'_>], top: usize, limit: usize, lambda: f64) -> Vec<Value> {
    let mut candidates: Vec<usize> = (0..items.len()).collect();
    candidates.sort_unstable_by(|&a, &b| {
        items[b]
            .relevance
            .total_cmp(&items[a].relevance)
            .then(items[a].id.cmp(items[b].id))
    });
    candidates.truncate(limit);
    let mut selected = vec![false; candidates.len()];
    let mut redundancy = vec![0.0_f64; candidates.len()];
    let mut output = Vec::with_capacity(top.min(candidates.len()));
    for rank in 1..=top.min(candidates.len()) {
        let score = |slot: usize| {
            lambda * items[candidates[slot]].relevance - (1.0 - lambda) * redundancy[slot]
        };
        let best = (0..candidates.len())
            .filter(|&slot| !selected[slot])
            .min_by(|&a, &b| {
                score(b)
                    .total_cmp(&score(a))
                    .then(items[candidates[a]].id.cmp(items[candidates[b]].id))
            })
            .expect("a candidate is available");
        let item = &items[candidates[best]];
        output.push(json!({"rank":rank,"id":item.id,"title":item.title,
            "centroid_similarity":item.relevance,"mmr_score":score(best)}));
        selected[best] = true;
        for (slot, &candidate) in candidates.iter().enumerate() {
            if !selected[slot] {
                redundancy[slot] =
                    redundancy[slot].max(dot(&item.vector, &items[candidate].vector));
            }
        }
    }
    output
}

pub(super) fn compute(
    corpus: &Corpus,
    population: &Population,
    spec: &AnalysisSpec,
    params: &Value,
) -> Result<Value, AnalysisContractError> {
    let id = role(spec, &params["id_role"]);
    let title = params.get("title_role").map(|name| role(spec, name));
    let lambda = params["mmr_lambda"].as_f64().unwrap_or(0.7);
    let top = params["top_k"].as_u64().unwrap_or(10) as usize;
    let limit = params["max_candidates"].as_u64().unwrap_or(500) as usize;
    let weights = corpus
        .terms
        .iter()
        .map(|term| corpus.idf(term))
        .collect::<Vec<_>>();
    let mut identities = BTreeSet::new();
    for record in &population.rows {
        if let Some(name) = record.values[id]
            .first()
            .map(|value| trim(value))
            .filter(|value| !value.is_empty())
            && !identities.insert(name)
        {
            return Err(IDS);
        }
    }
    let mut items = Vec::with_capacity(corpus.documents.len());
    let mut centroid = vec![0.0; corpus.terms.len()];
    for doc in &corpus.documents {
        let row = &population.rows[doc.row];
        let name = row.values[id]
            .first()
            .map(|value| trim(value))
            .filter(|value| {
                !value.is_empty() && value.len() <= 1_024 && !value.chars().any(char::is_control)
            })
            .ok_or(IDS)?;
        let mut vector = doc
            .counts
            .iter()
            .map(|(&term, &tf)| (term, tf as f64 / doc.length as f64 * weights[term]))
            .collect::<Sparse>();
        let norm = vector
            .iter()
            .map(|&(_, weight)| weight * weight)
            .sum::<f64>()
            .sqrt();
        for (index, weight) in &mut vector {
            *weight /= norm;
            centroid[*index] += *weight;
        }
        items.push(Article {
            id: name,
            title: title
                .and_then(|position| row.values[position].first())
                .and_then(|value| bounded_title(value)),
            vector,
            relevance: 0.0,
        });
    }
    if !items.is_empty() {
        for weight in &mut centroid {
            *weight /= items.len() as f64;
        }
        let norm = centroid
            .iter()
            .map(|weight| weight * weight)
            .sum::<f64>()
            .sqrt();
        for weight in &mut centroid {
            *weight /= norm;
        }
        for item in &mut items {
            item.relevance = item
                .vector
                .iter()
                .map(|&(index, weight)| weight * centroid[index])
                .sum::<f64>()
                .clamp(0.0, 1.0);
        }
    }
    let target_similar = if let Some(target_id) = params["target_id"].as_str() {
        let target = items
            .iter()
            .find(|item| item.id == trim(target_id))
            .ok_or(TARGET)?;
        let mut nearest = items
            .iter()
            .filter(|item| item.id != target.id)
            .map(|item| (item, dot(&item.vector, &target.vector)))
            .collect::<Vec<_>>();
        nearest.sort_unstable_by(|(a, ra), (b, rb)| rb.total_cmp(ra).then(a.id.cmp(b.id)));
        json!(nearest.into_iter().take(top).enumerate().map(|(index,(item,similarity))| {
            json!({"rank": index+1, "id":item.id, "title":item.title, "similarity":similarity})
        }).collect::<Vec<_>>())
    } else {
        Value::Null
    };
    Ok(json!({
        "document_count":items.len(), "mmr_lambda":lambda,
        "representatives":representatives(&items, top, limit, lambda),
        "target_similar":target_similar,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diversity_penalizes_duplicates_and_uses_lexical_ties() {
        let items = [
            Article {
                id: "B",
                title: None,
                vector: vec![(0, 1.0)],
                relevance: 0.8,
            },
            Article {
                id: "A",
                title: None,
                vector: vec![(0, 1.0)],
                relevance: 0.8,
            },
            Article {
                id: "C",
                title: None,
                vector: vec![(1, 1.0)],
                relevance: 0.6,
            },
        ];
        let output = representatives(&items, 3, 3, 0.7);
        assert_eq!(
            [&output[0]["id"], &output[1]["id"], &output[2]["id"]],
            ["A", "C", "B"]
        );
        assert!((output[1]["mmr_score"].as_f64().unwrap() - 0.42).abs() < 1e-12);
        assert_eq!(representatives(&items, 1, 3, 0.0)[0]["id"], "A");
        assert_eq!(representatives(&items, 9, 2, 0.7).len(), 2);
    }

    #[test]
    fn titles_exclude_control_and_directional_characters_and_bound_length() {
        assert_eq!(
            bounded_title(" \t熱\u{202e}交換器 \n 制御 "),
            Some("熱交換器 制御".to_owned())
        );
        assert_eq!(
            bounded_title(&"長".repeat(1024)).unwrap().chars().count(),
            MAX_TITLE
        );
        assert_eq!(bounded_title("\0\u{feff}"), None);
    }
}
