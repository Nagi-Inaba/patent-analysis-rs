use std::collections::HashSet;

use serde_json::{Value, json};

use super::{
    advanced::{Capacity, Output},
    pair_counts,
};

pub(super) fn compute(params: &Value, rows: &[Vec<Vec<&str>>]) -> Result<Output, Capacity> {
    let counts = pair_counts::accumulate(rows, false)?;
    let mut ranked: Vec<_> = counts.nodes.keys().copied().collect();
    ranked.sort_unstable_by(|a, b| counts.nodes[b].cmp(&counts.nodes[a]).then_with(|| a.cmp(b)));
    ranked.truncate(params["top_nodes"].as_u64().unwrap_or(50) as usize);
    let selected: HashSet<_> = ranked.iter().copied().collect();
    let mut pairs: Vec<_> = counts.pairs.iter().collect();
    pairs.sort_unstable_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    // Python truncates globally ranked edges before testing their endpoint set.
    pairs.truncate(params["top_n"].as_u64().unwrap_or(20) as usize);
    let kept: Vec<_> = pairs
        .into_iter()
        .filter(|((a, b), _)| selected.contains(a) && selected.contains(b))
        .collect();
    let linked: HashSet<_> = kept.iter().flat_map(|&(&(a, b), _)| [a, b]).collect();
    let nodes: Vec<_> = ranked
        .into_iter()
        .filter(|label| linked.contains(label))
        .map(|label| json!({"label": label, "count": counts.nodes[label]}))
        .collect();
    let edges: Vec<_> = kept
        .into_iter()
        .map(|(&(a, b), count)| json!({"source": a, "target": b, "count": count}))
        .collect();
    Ok(Output {
        visible: counts.visible,
        contributions: counts.contributions,
        payload: json!({"nodes": nodes, "edges": edges}),
        warnings: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edge_limit_precedes_endpoint_selection_and_singletons_are_skipped() {
        let mut rows = vec![vec![vec!["A", "C"]]; 3];
        rows.extend(vec![vec![vec!["B", "D"]]; 3]);
        rows.push(vec![vec!["A", "B"]]);
        rows.push(vec![vec!["S"]]);
        let result = compute(&json!({"top_nodes": 2, "top_n": 1}), &rows)
            .ok()
            .unwrap();
        assert_eq!(result.visible, 7);
        assert_eq!(result.contributions, 7);
        assert_eq!(result.payload, json!({"nodes": [], "edges": []}));
    }
}
