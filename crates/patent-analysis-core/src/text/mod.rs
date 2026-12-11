mod cooccurrence;
mod keywords;
mod representatives;
mod tokenize;

use std::collections::{BTreeMap, HashMap};

use serde_json::Value;

use crate::{
    contracts::registry::TextAnalysis, errors::AnalysisContractError, inputs::AnalysisSpec,
    population::Population,
};

use tokenize::{LIMIT, Tokenizer};

const MAX_TOTAL_TOKENS: usize = 1_000_000;
const MAX_VOCABULARY: usize = 100_000;

struct Term {
    name: String,
    doc_freq: usize,
}

struct Document {
    row: usize,
    length: usize,
    counts: BTreeMap<usize, usize>,
}

struct Corpus {
    documents: Vec<Document>,
    terms: Vec<Term>,
}

fn role(spec: &AnalysisSpec, name: &Value) -> usize {
    let name = crate::unicode16::trim(name.as_str().expect("validated role"));
    spec.roles
        .iter()
        .position(|role| role == name)
        .expect("projected role")
}

impl Corpus {
    fn build(population: &Population, spec: &AnalysisSpec) -> Result<Self, AnalysisContractError> {
        let params = &spec.document["parameters"];
        let columns: Vec<_> = params["text_roles"]
            .as_array()
            .unwrap()
            .iter()
            .map(|column| role(spec, column))
            .collect();
        let tokenizer = Tokenizer::new(params);
        let mut documents = Vec::with_capacity(population.rows.len());
        let mut terms = Vec::<Term>::new();
        let mut lookup = HashMap::new();
        let mut total = 0;
        for (row, record) in population.rows.iter().enumerate() {
            let mut counts = BTreeMap::new();
            let mut length = 0;
            let mut emitted = 0;
            for &column in &columns {
                // Each input cell is a separate word boundary.
                for value in &record.values[column] {
                    tokenizer.scan(value, &mut emitted, |term| {
                        let index = if let Some(&index) = lookup.get(term) {
                            index
                        } else {
                            if terms.len() >= MAX_VOCABULARY {
                                return Err(LIMIT);
                            }
                            let index = terms.len();
                            terms.push(Term {
                                name: term.to_owned(),
                                doc_freq: 0,
                            });
                            lookup.insert(term.to_owned(), index);
                            index
                        };
                        *counts.entry(index).or_insert(0) += 1;
                        length += 1;
                        Ok(())
                    })?;
                }
            }
            total += emitted;
            if total > MAX_TOTAL_TOKENS {
                return Err(LIMIT);
            }
            if length > 0 {
                for &index in counts.keys() {
                    terms[index].doc_freq += 1;
                }
                documents.push(Document {
                    row,
                    length,
                    counts,
                });
            }
        }
        Ok(Self { documents, terms })
    }

    fn idf(&self, term: &Term) -> f64 {
        ((self.documents.len() as f64 + 1.0) / (term.doc_freq as f64 + 1.0)).ln() + 1.0
    }
}

pub(crate) fn compute(
    analysis: TextAnalysis,
    population: &Population,
    spec: &AnalysisSpec,
) -> Result<(usize, Value), AnalysisContractError> {
    let corpus = Corpus::build(population, spec)?;
    let params = &spec.document["parameters"];
    let value = match analysis {
        TextAnalysis::Keywords => keywords::compute(&corpus, population, spec, params)?,
        TextAnalysis::Cooccurrence => cooccurrence::compute(&corpus, params)?,
        TextAnalysis::Representatives => {
            representatives::compute(&corpus, population, spec, params)?
        }
    };
    Ok((corpus.documents.len(), value))
}
