use std::{cmp::Reverse, collections::HashMap};

use serde_json::{Value, json};

use crate::unicode16::trim;

use super::advanced::{Budget, Capacity, Output, top};

pub(super) fn compute(params: &Value, rows: &[Vec<Vec<&str>>]) -> Result<Output, Capacity> {
    let groups = [
        trim(params["group_a"].as_str().unwrap()),
        trim(params["group_b"].as_str().unwrap()),
    ];
    let mut axes = [HashMap::<&str, usize>::new(), HashMap::new()];
    let mut counts = HashMap::<(&str, &str), [i64; 2]>::new();
    let mut budget = Budget::default();
    let mut visible = 0;
    for row in rows {
        let (xs, ys) = (&row[0], &row[1]);
        let matched = [row[2].contains(&groups[0]), row[2].contains(&groups[1])];
        let memberships = matched.iter().filter(|&&matches| matches).count();
        if xs.is_empty() || ys.is_empty() || memberships == 0 {
            continue;
        }
        let mut new = 0;
        for &x in xs {
            for &y in ys {
                let prior = counts.get(&(x, y)).copied().unwrap_or_default();
                new += (0..2).filter(|&i| matched[i] && prior[i] == 0).count();
            }
        }
        budget.reserve(xs.len() * ys.len() * memberships, new)?;
        visible += 1;
        for (axis, labels) in axes.iter_mut().zip([xs, ys]) {
            for &label in labels {
                *axis.entry(label).or_default() += 1;
            }
        }
        for &x in xs {
            for &y in ys {
                let counter = counts.entry((x, y)).or_default();
                for (count, matched) in counter.iter_mut().zip(matched) {
                    *count += i64::from(matched);
                }
            }
        }
    }
    let [x_axis, y_axis] = axes.map(|axis| {
        let mut sorted = axis.into_iter().collect::<Vec<_>>();
        sorted.sort_unstable_by_key(|&(label, count)| (Reverse(count), label));
        sorted
            .into_iter()
            .map(|(label, _)| label)
            .collect::<Vec<_>>()
    });
    let x = &x_axis[..x_axis.len().min(
        params["top_x"]
            .as_u64()
            .map_or_else(|| top(params), |n| n as usize),
    )];
    let y = &y_axis[..y_axis.len().min(
        params["top_y"]
            .as_u64()
            .map_or_else(|| top(params), |n| n as usize),
    )];
    let mut cells = Vec::with_capacity(x.len() * y.len());
    for &y in y {
        for &x in x {
            let [a, b] = counts.get(&(x, y)).copied().unwrap_or_default();
            cells.push(json!({"x":x,"y":y,"a_count":a,"b_count":b,"difference":a-b}));
        }
    }
    Ok(Output::new(
        visible,
        budget.contributions,
        json!({
            "groups":{"a":groups[0],"b":groups[1]}, "x":x,"y":y,"cells":cells,
        }),
    ))
}
