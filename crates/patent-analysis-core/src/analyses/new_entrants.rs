use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};

use super::advanced::{Budget, Capacity, Output, year};

pub(super) fn compute(params: &Value, rows: &[Vec<Vec<&str>>]) -> Result<Output, Capacity> {
    let as_of = params["as_of_year"].as_i64().expect("validated as_of_year");
    let mut first: HashMap<&str, i64> = HashMap::new();
    let mut row_counts: HashMap<&str, usize> = HashMap::new();
    let mut history_budget = Budget::default();
    for row in rows {
        let Some(observed) = year(&row[0]) else {
            continue;
        };
        let labels = &row[1];
        if labels.is_empty() {
            continue;
        }
        history_budget.reserve(
            labels.len(),
            labels
                .iter()
                .filter(|label| !first.contains_key(**label))
                .count(),
        )?;
        for &label in labels {
            first
                .entry(label)
                .and_modify(|previous| *previous = (*previous).min(observed))
                .or_insert(observed);
            *row_counts.entry(label).or_default() += 1;
        }
    }
    let mut candidates: Vec<_> = first
        .iter()
        .filter(|(_, observed)| **observed >= as_of)
        .map(|(&label, _)| label)
        .collect();
    candidates.sort_unstable_by(|a, b| row_counts[b].cmp(&row_counts[a]).then_with(|| a.cmp(b)));
    candidates.truncate(params["top_n"].as_u64().unwrap_or(20) as usize);
    let selected: HashSet<_> = candidates.iter().copied().collect();
    let mut pairs: HashMap<(&str, &str), usize> = HashMap::new();
    let mut totals: HashMap<&str, usize> = HashMap::new();
    let mut classifications: HashMap<&str, usize> = HashMap::new();
    let mut budget = Budget::default();
    let mut visible = 0;
    for row in rows {
        if year(&row[0]).is_none() {
            continue;
        }
        let applicants: Vec<_> = row[1]
            .iter()
            .copied()
            .filter(|applicant| selected.contains(applicant))
            .collect();
        let items = &row[2];
        if applicants.is_empty() || items.is_empty() {
            continue;
        }
        let amount = applicants.len() * items.len();
        let new_count = applicants
            .iter()
            .map(|&applicant| {
                items
                    .iter()
                    .filter(|&&item| !pairs.contains_key(&(applicant, item)))
                    .count()
            })
            .sum();
        budget.reserve(amount, new_count)?;
        visible += 1;
        for &applicant in &applicants {
            for &item in items {
                *pairs.entry((applicant, item)).or_default() += 1;
                *totals.entry(applicant).or_default() += 1;
                *classifications.entry(item).or_default() += 1;
            }
        }
    }
    let mut labels: Vec<_> = classifications.keys().copied().collect();
    labels.sort_unstable_by(|a, b| {
        classifications[b]
            .cmp(&classifications[a])
            .then_with(|| a.cmp(b))
    });
    labels.truncate(params["top_classifications"].as_u64().unwrap_or(20) as usize);
    let kept: HashSet<_> = labels.iter().copied().collect();
    let mut ranked_pairs: Vec<_> = pairs.into_iter().collect();
    ranked_pairs.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let cells: Vec<_> = ranked_pairs.into_iter().filter(|((_, item), _)| kept.contains(item)).map(|((applicant, classification), count)| {
        json!({"applicant": applicant, "classification": classification, "count": count, "share": count as f64 / totals[applicant] as f64})
    }).collect();
    let applicants: Vec<_> = candidates.into_iter().map(|label| json!({"label": label, "first_year": first[label],
        "row_count": row_counts[label], "classification_memberships": totals.get(label).copied().unwrap_or(0)})).collect();
    Ok(Output {
        visible,
        contributions: budget.contributions,
        payload: json!({"as_of_year": as_of, "applicants": applicants, "classifications": labels, "cells": cells,
            "share_basis": "all_classification_memberships_per_applicant"}),
        warnings: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_classification_preserves_history_and_share_uses_all_memberships() {
        let rows = vec![
            vec![vec!["2020"], vec!["A"], vec![]],
            vec![vec!["2024"], vec!["A"], vec!["X"]],
            vec![vec!["2024"], vec!["B"], vec![]],
            vec![vec!["2024"], vec!["B"], vec!["X", "Y"]],
            vec![vec!["2024"], vec!["C"], vec!["X"]],
        ];
        let result = compute(
            &json!({"as_of_year": 2022, "top_n": 1, "top_classifications": 1}),
            &rows,
        )
        .ok()
        .unwrap();
        assert_eq!(result.visible, 1);
        assert_eq!(result.contributions, 2);
        assert_eq!(result.payload["applicants"][0]["label"], "B");
        assert_eq!(result.payload["applicants"][0]["row_count"], 2);
        assert_eq!(result.payload["cells"][0]["share"], 0.5);
        assert_eq!(result.payload["classifications"], json!(["X"]));
    }
}
