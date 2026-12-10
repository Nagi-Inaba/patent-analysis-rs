use std::{cmp::Reverse, collections::HashMap};

use serde_json::{Value, json};

use crate::unicode16::trim;

use super::advanced::{Budget, Capacity, Output, top};

pub(super) fn compute(params: &Value, rows: &[Vec<Vec<&str>>]) -> Result<Output, Capacity> {
    let x = trim(params["x_value"].as_str().unwrap());
    let y = trim(params["y_value"].as_str().unwrap());
    let mut counts = HashMap::<&str, usize>::new();
    let mut budget = Budget::default();
    let (mut cell_rows, mut visible) = (0, 0);
    for row in rows {
        if !row[0].contains(&x) || !row[1].contains(&y) {
            continue;
        }
        cell_rows += 1;
        let labels = &row[2];
        if labels.is_empty() {
            continue;
        }
        budget.reserve(
            labels.len(),
            labels
                .iter()
                .filter(|label| !counts.contains_key(**label))
                .count(),
        )?;
        visible += 1;
        for &label in labels {
            *counts.entry(label).or_default() += 1;
        }
    }
    let total = budget.contributions;
    let mut ranked = counts.into_iter().collect::<Vec<_>>();
    ranked.sort_unstable_by_key(|&(label, count)| (Reverse(count), label));
    let items = ranked.into_iter().take(top(params)).map(|(label,count)| {
        json!({"label":label,"count":count,"share":count as f64 / total as f64})
    }).collect::<Vec<_>>();
    Ok(Output::new(
        visible,
        total,
        json!({
            "cell":{"x":x,"y":y},"cell_rows":cell_rows,"category_memberships":total,
            "share_basis":"category_memberships","items":items,
        }),
    ))
}
