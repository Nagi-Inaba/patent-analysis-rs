use std::collections::{HashMap, HashSet};

use super::advanced::{Budget, Capacity};

pub(super) struct Ownership<'a> {
    pub(super) group_items: HashMap<&'a str, HashSet<&'a str>>,
    pub(super) owners: HashMap<&'a str, HashSet<&'a str>>,
    pub(super) record_counts: HashMap<&'a str, usize>,
    pub(super) memberships: Vec<usize>,
    pub(super) contributions: usize,
}

pub(super) fn ownership<'a>(rows: &[Vec<Vec<&'a str>>]) -> Result<Ownership<'a>, Capacity> {
    let mut group_items: HashMap<&str, HashSet<&str>> = HashMap::new();
    let mut owners: HashMap<&str, HashSet<&str>> = HashMap::new();
    let mut record_counts = HashMap::new();
    let mut memberships = Vec::new();
    let mut budget = Budget::default();
    for (index, row) in rows.iter().enumerate() {
        let (groups, items) = (&row[0], &row[1]);
        if groups.is_empty() || items.is_empty() {
            continue;
        }
        let amount = groups.len() * items.len();
        if budget.contributions + amount > 1_000_000 {
            return Err(Capacity);
        }
        let new_count = groups
            .iter()
            .map(|group| {
                items
                    .iter()
                    .filter(|item| {
                        group_items
                            .get(group)
                            .is_none_or(|owned| !owned.contains(**item))
                    })
                    .count()
            })
            .sum();
        budget.reserve(amount, new_count)?;
        memberships.push(index);
        for &group in groups {
            *record_counts.entry(group).or_default() += 1;
            let owned = group_items.entry(group).or_default();
            for &item in items {
                owned.insert(item);
                owners.entry(item).or_default().insert(group);
            }
        }
    }
    Ok(Ownership {
        group_items,
        owners,
        record_counts,
        memberships,
        contributions: budget.contributions,
    })
}
