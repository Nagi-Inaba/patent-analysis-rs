use std::collections::HashMap;

use super::advanced::{Budget, Capacity};

pub(super) struct Counts<'a> {
    pub(super) nodes: HashMap<&'a str, usize>,
    pub(super) pairs: HashMap<(&'a str, &'a str), usize>,
    pub(super) visible: usize,
    pub(super) contributions: usize,
}

pub(super) fn accumulate<'a>(
    rows: &[Vec<Vec<&'a str>>],
    include_singletons: bool,
) -> Result<Counts<'a>, Capacity> {
    let mut nodes = HashMap::new();
    let mut pairs = HashMap::new();
    let mut budget = Budget::default();
    let mut visible = 0;
    for row in rows {
        let mut values = row[0].clone();
        values.sort_unstable();
        if values.is_empty() || (values.len() == 1 && !include_singletons) {
            continue;
        }
        let amount = values.len() * values.len().saturating_sub(1) / 2;
        if budget.contributions + amount > 1_000_000 {
            return Err(Capacity);
        }
        let mut new_keys = values
            .iter()
            .filter(|value| !nodes.contains_key(**value))
            .count();
        for (i, &a) in values.iter().enumerate() {
            for &b in &values[i + 1..] {
                new_keys += usize::from(!pairs.contains_key(&(a, b)));
            }
        }
        budget.reserve(amount, new_keys)?;
        visible += 1;
        for &value in &values {
            *nodes.entry(value).or_default() += 1;
        }
        for (i, &a) in values.iter().enumerate() {
            for &b in &values[i + 1..] {
                *pairs.entry((a, b)).or_default() += 1;
            }
        }
    }
    Ok(Counts {
        nodes,
        pairs,
        visible,
        contributions: budget.contributions,
    })
}
