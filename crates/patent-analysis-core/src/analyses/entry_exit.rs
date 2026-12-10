use std::{cmp::Reverse, collections::HashMap};

use serde_json::{Value, json};

use super::advanced::{Budget, Capacity, Output, top, year};

pub(super) fn compute(params: &Value, rows: &[Vec<Vec<&str>>]) -> Result<Output, Capacity> {
    let mut counts = HashMap::<&str, (i64, i64, usize)>::new();
    let mut budget = Budget::default();
    let mut visible = 0;
    let mut maximum: Option<i64> = None;
    for row in rows {
        let Some(year) = year(&row[0]) else { continue };
        let labels = &row[1];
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
        maximum = Some(maximum.map_or(year, |max| max.max(year)));
        for &label in labels {
            let (first, last, count) = counts.entry(label).or_insert((year, year, 0));
            *first = (*first).min(year);
            *last = (*last).max(year);
            *count += 1;
        }
    }
    let mut ranked = counts.into_iter().collect::<Vec<_>>();
    ranked.sort_unstable_by_key(|&(label, (_, _, count))| (Reverse(count), label));
    let cutoff = maximum.map(|year| year - 2);
    let points = ranked
        .into_iter()
        .take(top(params))
        .map(|(label, (first, last, count))| {
            json!({"label":label,"first_year":first,"last_year":last,"count":count,
            "active_recent":last >= cutoff.expect("a populated bucket has a year")})
        })
        .collect::<Vec<_>>();
    Ok(Output::new(
        visible,
        budget.contributions,
        json!({
            "as_of_year":maximum,"active_since_year":cutoff,"points":points,
        }),
    ))
}
