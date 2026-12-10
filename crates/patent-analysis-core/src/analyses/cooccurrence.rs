use std::collections::HashSet;

use serde_json::{Value, json};

use super::{
    advanced::{Capacity, Output},
    pair_counts,
};

pub(super) fn compute(params: &Value, rows: &[Vec<Vec<&str>>]) -> Result<Output, Capacity> {
    let counts = pair_counts::accumulate(rows, true)?;
    let mut labels: Vec<_> = counts.nodes.keys().copied().collect();
    labels.sort_unstable_by(|a, b| counts.nodes[b].cmp(&counts.nodes[a]).then_with(|| a.cmp(b)));
    labels.truncate(params["top_n"].as_u64().unwrap_or(20) as usize);
    let selected: HashSet<_> = labels.iter().copied().collect();
    let mut cells = Vec::new();
    for &y in &labels {
        for &x in &labels {
            let pair = if x <= y { (x, y) } else { (y, x) };
            let count = if x == y {
                0
            } else {
                counts.pairs.get(&pair).copied().unwrap_or(0)
            };
            cells.push(json!({"x": x, "y": y, "count": count}));
        }
    }
    let mut pairs: Vec<_> = counts.pairs.iter().collect();
    pairs.sort_unstable_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    let pairs: Vec<_> = pairs
        .into_iter()
        .filter(|((a, b), _)| selected.contains(a) && selected.contains(b))
        .map(|(&(a, b), count)| json!({"source": a, "target": b, "count": count}))
        .collect();
    let label_counts: Vec<_> = labels
        .iter()
        .map(|label| json!({"label": label, "count": counts.nodes[label]}))
        .collect();
    Ok(Output {
        visible: counts.visible,
        contributions: counts.contributions,
        payload: json!({"labels": labels, "label_counts": label_counts, "cells": cells, "pairs": pairs}),
        warnings: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn singleton_is_visible_and_dense_diagonal_is_zero() {
        let rows = vec![vec![vec!["B", "A"]], vec![vec!["C"]], vec![vec![]]];
        let result = compute(&json!({}), &rows).ok().unwrap();
        assert_eq!(result.visible, 2);
        assert_eq!(result.contributions, 1);
        assert_eq!(result.payload["labels"], json!(["A", "B", "C"]));
        assert_eq!(result.payload["cells"].as_array().unwrap().len(), 9);
        assert_eq!(result.payload["cells"][0]["count"], 0);
        assert_eq!(result.payload["cells"][1]["count"], 1);
        assert_eq!(
            result.payload["pairs"],
            json!([{"source": "A", "target": "B", "count": 1}])
        );
    }
}
