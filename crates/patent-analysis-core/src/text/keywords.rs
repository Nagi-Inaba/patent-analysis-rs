use std::{cmp::Ordering, collections::BTreeMap};

use serde_json::{Value, json};

use crate::{
    errors::AnalysisContractError, inputs::AnalysisSpec, population::Population, unicode16::trim,
};

use super::{Corpus, Document, role, tokenize::LIMIT};

const MAX_GROUPS: usize = 200;
const MAX_GROUP_CONTRIBUTIONS: usize = 2_000_000;

#[derive(Clone, Copy)]
enum Weighting {
    Tfidf,
    Bm25 { k1: f64, b: f64, average: f64 },
}

impl Weighting {
    fn score(self, frequency: usize, length: usize, idf: f64) -> f64 {
        match self {
            Self::Tfidf => frequency as f64 / length as f64 * idf,
            Self::Bm25 { k1, b, average } => {
                let tf = frequency as f64;
                idf * (tf * (k1 + 1.0)) / (tf + k1 * (1.0 - b + b * length as f64 / average))
            }
        }
    }
}

#[derive(Default)]
struct Score {
    value: f64,
    documents: usize,
    occurrences: usize,
}

#[derive(Default)]
struct Group {
    documents: usize,
    scores: BTreeMap<usize, Score>,
}

impl Group {
    fn observe(&mut self, document: &Document, weights: &[Option<f64>], method: Weighting) {
        self.documents += 1;
        for (&term, &tf) in &document.counts {
            if let Some(idf) = weights[term] {
                let score = self.scores.entry(term).or_default();
                score.value += method.score(tf, document.length, idf);
                score.documents += 1;
                score.occurrences += tf;
            }
        }
    }

    fn ranked(self, corpus: &Corpus, top: usize) -> Vec<Value> {
        let mut scores = self.scores.into_iter().collect::<Vec<_>>();
        scores.sort_unstable_by(|(a, first), (b, second)| {
            order(
                first.value,
                second.value,
                &corpus.terms[*a].name,
                &corpus.terms[*b].name,
            )
        });
        scores
            .into_iter()
            .take(top)
            .map(|(index, score)| {
                json!({
                    "term": corpus.terms[index].name,
                    "score": score.value,
                    "doc_freq": score.documents,
                    "term_freq": score.occurrences,
                })
            })
            .collect()
    }
}

fn order(a: f64, b: f64, left: &str, right: &str) -> Ordering {
    b.total_cmp(&a).then_with(|| left.cmp(right))
}

enum Grouping {
    Role(usize),
    Year(usize),
}

pub(super) fn compute(
    corpus: &Corpus,
    population: &Population,
    spec: &AnalysisSpec,
    params: &Value,
) -> Result<Value, AnalysisContractError> {
    let name = params["weighting"].as_str().unwrap_or("tfidf");
    let count = corpus.documents.len() as f64;
    let method = if name == "bm25" {
        let length: usize = corpus.documents.iter().map(|doc| doc.length).sum();
        Weighting::Bm25 {
            k1: params["bm25_k1"].as_f64().unwrap_or(1.5),
            b: params["bm25_b"].as_f64().unwrap_or(0.75),
            average: length as f64 / count.max(1.0),
        }
    } else {
        Weighting::Tfidf
    };
    let minimum = params["min_df"].as_u64().unwrap_or(2) as usize;
    let maximum = params["max_df_ratio"].as_f64().unwrap_or(0.95);
    let weights = corpus
        .terms
        .iter()
        .map(|term| {
            let df = term.doc_freq as f64;
            (term.doc_freq >= minimum && df / count <= maximum).then(|| match method {
                Weighting::Tfidf => corpus.idf(term),
                Weighting::Bm25 { .. } => ((count - df + 0.5) / (df + 0.5)).ln_1p(),
            })
        })
        .collect::<Vec<_>>();
    let grouping = if let Some(value) = params.get("group_role") {
        Some(Grouping::Role(role(spec, value)))
    } else {
        params
            .get("date_role")
            .map(|value| Grouping::Year(role(spec, value)))
    };
    let mut overall = Group::default();
    let mut grouped = BTreeMap::<&str, Group>::new();
    let mut contributions = 0;
    for doc in &corpus.documents {
        overall.observe(doc, &weights, method);
        let record = &population.rows[doc.row];
        let labels = match grouping {
            Some(Grouping::Role(position)) => record.values[position].as_slice(),
            Some(Grouping::Year(position)) => record.values[position]
                .iter()
                .find(|value| {
                    value.len() == 4
                        && value
                            .parse::<u32>()
                            .is_ok_and(|year| (1800..=2199).contains(&year))
                })
                .map(std::slice::from_ref)
                .unwrap_or(&[]),
            None => continue,
        };
        let mut seen = std::collections::HashSet::new();
        for label in labels
            .iter()
            .map(|value| trim(value))
            .filter(|label| !label.is_empty() && seen.insert(*label))
        {
            contributions += doc.counts.len();
            if contributions > MAX_GROUP_CONTRIBUTIONS || label.len() > 4_096 {
                return Err(LIMIT);
            }
            grouped
                .entry(label)
                .or_default()
                .observe(doc, &weights, method);
            if grouped.len() > MAX_GROUPS {
                return Err(LIMIT);
            }
        }
    }
    let top = params["top_n"].as_u64().unwrap_or(20) as usize;
    let groups = grouped.into_iter().map(|(label, group)| {
        json!({"group": label, "document_count": group.documents, "terms": group.ranked(corpus, top)})
    }).collect::<Vec<_>>();
    Ok(json!({
        "document_count": corpus.documents.len(),
        "vocabulary_size": corpus.terms.len(),
        "weighting": name,
        "overall": overall.ranked(corpus, top),
        "groups": groups,
    }))
}
