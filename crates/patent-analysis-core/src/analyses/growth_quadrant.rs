use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashMap},
};

use serde_json::{Value, json};

use super::advanced::{Budget, Capacity, Output, top, year};

fn rate(counts: &BTreeMap<i64, i64>, (start, end): (i64, i64)) -> (Option<f64>, Value) {
    let midpoint = (start + end) / 2;
    let previous: i64 = counts.range(start..=midpoint).map(|(_, n)| n).sum();
    let recent: i64 = counts.range(midpoint + 1..=end).map(|(_, n)| n).sum();
    let (rate, state) = if previous > 0 {
        (
            Some((recent - previous) as f64 / previous as f64 * 100.0),
            "measured",
        )
    } else if recent > 0 {
        (None, "new")
    } else {
        (Some(0.0), "empty")
    };
    (
        rate,
        json!({"previous":previous,"recent":recent,"rate_percent":rate,"state":state}),
    )
}

pub(super) fn compute(params: &Value, rows: &[Vec<Vec<&str>>]) -> Result<Output, Capacity> {
    let span = |start, end| {
        (
            params[start].as_i64().unwrap(),
            params[end].as_i64().unwrap(),
        )
    };
    let long = span("long_start_year", "long_end_year");
    let short = span("short_start_year", "short_end_year");
    let mut counts = HashMap::<&str, BTreeMap<i64, i64>>::new();
    let mut budget = Budget::default();
    let mut visible = 0;
    for row in rows {
        let Some(year) = year(&row[0]) else { continue };
        let labels = &row[1];
        if labels.is_empty()
            || !((long.0..=long.1).contains(&year) || (short.0..=short.1).contains(&year))
        {
            continue;
        }
        let new = labels
            .iter()
            .filter(|label| {
                counts
                    .get(**label)
                    .is_none_or(|record| !record.contains_key(&year))
            })
            .count();
        budget.reserve(labels.len(), new)?;
        visible += 1;
        for &label in labels {
            *counts.entry(label).or_default().entry(year).or_default() += 1;
        }
    }
    let mut ranked = counts
        .into_iter()
        .map(|(label, counts)| {
            let total = counts.values().sum::<i64>();
            (label, counts, total)
        })
        .collect::<Vec<_>>();
    ranked.sort_unstable_by_key(|(label, _, total)| (Reverse(*total), *label));
    let points = ranked
        .into_iter()
        .take(top(params))
        .map(|(label, counts, total)| {
            let (x, a) = rate(&counts, long);
            let (y, b) = rate(&counts, short);
            let quadrant = match (x, y) {
                (Some(x), Some(y)) if x >= 0.0 && y >= 0.0 => "sustained_growth",
                (Some(x), Some(y)) if x < 0.0 && y >= 0.0 => "recovery",
                (Some(x), Some(y)) if x >= 0.0 && y < 0.0 => "slowing",
                (Some(_), Some(_)) => "decline",
                _ => "new",
            };
            json!({"label":label,"total_count":total,"long":a,"short":b,"quadrant":quadrant})
        })
        .collect::<Vec<_>>();
    Ok(Output::new(
        visible,
        budget.contributions,
        json!({
            "long_span":{"start_year":long.0,"end_year":long.1},
            "short_span":{"start_year":short.0,"end_year":short.1},
            "points":points,
        }),
    ))
}
