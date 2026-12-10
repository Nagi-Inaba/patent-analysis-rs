use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};

use super::{
    advanced::{Capacity, Output},
    item_ownership,
};

pub(super) fn compute(params: &Value, rows: &[Vec<Vec<&str>>]) -> Result<Output, Capacity> {
    let owned = item_ownership::ownership(rows)?;
    let min_groups = params["min_groups"].as_u64().unwrap_or(2) as usize;
    let shared: HashSet<_> = owned
        .owners
        .iter()
        .filter(|(_, groups)| groups.len() >= min_groups)
        .map(|(&item, _)| item)
        .collect();
    let mut involved: HashMap<&str, usize> = HashMap::new();
    for &index in &owned.memberships {
        let row = &rows[index];
        if row[1].iter().any(|item| shared.contains(item)) {
            for &group in &row[0] {
                *involved.entry(group).or_default() += 1;
            }
        }
    }
    let mut groups = Vec::new();
    for (&group, items) in &owned.group_items {
        let mut common: Vec<_> = items
            .iter()
            .copied()
            .filter(|item| shared.contains(item))
            .collect();
        common.sort_unstable();
        let shared_count = common.len();
        let rate = shared_count as f64 / items.len() as f64;
        let involvement = involved.get(group).copied().unwrap_or(0);
        common.truncate(20);
        groups.push((group, shared_count, involvement, rate, items.len(), json!({
            "group": group, "record_count": owned.record_counts[group], "involvement_record_count": involvement,
            "total_item_count": items.len(), "shared_item_count": shared_count, "shared_rate": rate,
            "shared_items": common, "items_truncated": shared_count > 20,
        })));
    }
    groups.sort_unstable_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| b.3.total_cmp(&a.3))
            .then_with(|| b.4.cmp(&a.4))
            .then_with(|| a.0.cmp(b.0))
    });
    let all_group_count = groups.len();
    groups.truncate(params["top_n"].as_u64().unwrap_or(20) as usize);
    let groups: Vec<_> = groups.into_iter().map(|item| item.5).collect();
    Ok(Output {
        visible: owned.memberships.len(),
        contributions: owned.contributions,
        payload: json!({"all_group_count": all_group_count, "min_groups": min_groups, "groups": groups}),
        warnings: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn involvement_counts_each_record_once_and_item_lists_are_bounded() {
        let labels: Vec<_> = (0..25).map(|index| format!("I{index:02}")).collect();
        let items: Vec<_> = labels.iter().map(String::as_str).collect();
        let rows = vec![
            vec![vec!["A"], items.clone()],
            vec![vec!["A"], vec!["I00", "I01"]],
            vec![vec!["B"], items],
        ];
        let result = compute(&json!({}), &rows).ok().unwrap();
        assert_eq!(result.payload["groups"][0]["involvement_record_count"], 2);
        assert_eq!(result.payload["groups"][0]["shared_item_count"], 25);
        assert_eq!(
            result.payload["groups"][0]["shared_items"]
                .as_array()
                .unwrap()
                .len(),
            20
        );
        assert_eq!(result.payload["groups"][0]["items_truncated"], true);
        assert_eq!(result.contributions, 52);
    }
}
