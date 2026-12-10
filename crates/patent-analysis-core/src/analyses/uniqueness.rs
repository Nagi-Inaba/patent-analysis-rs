use serde_json::{Value, json};

use super::{
    advanced::{Capacity, Output},
    item_ownership,
};

pub(super) fn compute(params: &Value, rows: &[Vec<Vec<&str>>]) -> Result<Output, Capacity> {
    let owned = item_ownership::ownership(rows)?;
    let mut groups = Vec::new();
    for (&group, items) in &owned.group_items {
        let mut unique: Vec<_> = items
            .iter()
            .copied()
            .filter(|item| owned.owners[item].len() == 1)
            .collect();
        unique.sort_unstable();
        let unique_count = unique.len();
        let rate = unique_count as f64 / items.len() as f64;
        unique.truncate(20);
        groups.push((group, unique_count, rate, items.len(), json!({
            "group": group, "record_count": owned.record_counts[group], "total_item_count": items.len(),
            "unique_item_count": unique_count, "uniqueness_rate": rate, "unique_items": unique,
            "items_truncated": unique_count > 20,
        })));
    }
    groups.sort_unstable_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| b.2.total_cmp(&a.2))
            .then_with(|| b.3.cmp(&a.3))
            .then_with(|| a.0.cmp(b.0))
    });
    let all_group_count = groups.len();
    groups.truncate(params["top_n"].as_u64().unwrap_or(20) as usize);
    let groups: Vec<_> = groups.into_iter().map(|item| item.4).collect();
    Ok(Output {
        visible: owned.memberships.len(),
        contributions: owned.contributions,
        payload: json!({"all_group_count": all_group_count, "groups": groups}),
        warnings: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_groups_still_own_items() {
        let rows = vec![
            vec![vec!["A"], vec!["shared", "unique"]],
            vec![vec!["B"], vec!["shared"]],
        ];
        let result = compute(&json!({"top_n": 1}), &rows).ok().unwrap();
        assert_eq!(result.payload["all_group_count"], 2);
        assert_eq!(result.payload["groups"][0]["group"], "A");
        assert_eq!(
            result.payload["groups"][0]["unique_items"],
            json!(["unique"])
        );
        assert_eq!(result.payload["groups"][0]["uniqueness_rate"], 0.5);
        assert_eq!(result.contributions, 3);
    }
}
