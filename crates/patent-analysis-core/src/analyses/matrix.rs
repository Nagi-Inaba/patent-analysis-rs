use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::{Value, json};

use super::basic_helpers as h;
use crate::{errors::AnalysisContractError, population::Population};

const OTHER: &str = "その他（上位外）";

struct Axis<'a> {
    labels: Vec<String>,
    top: HashMap<&'a str, usize>,
    categories: Vec<Value>,
    include_other: bool,
}

impl<'a> Axis<'a> {
    fn new(rows: &[&Vec<&'a str>], limit: usize, include_other: bool) -> Self {
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for values in rows {
            for &label in values.iter() {
                *counts.entry(label).or_default() += 1;
            }
        }
        let other = h::unique_label(OTHER, counts.keys());
        let mut ranked: Vec<_> = counts
            .iter()
            .map(|(&label, &count)| (label, count))
            .collect();
        ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        let has_other = include_other && ranked.len() > limit;
        ranked.truncate(limit);
        let top: HashMap<_, _> = ranked
            .iter()
            .enumerate()
            .map(|(index, &(label, _))| (label, index))
            .collect();
        let mut labels: Vec<_> = ranked.iter().map(|&(label, _)| label.to_owned()).collect();
        let mut categories: Vec<_> = ranked
            .iter()
            .map(|&(label, count)| json!({"label": label, "count": count, "is_other": false}))
            .collect();
        if has_other {
            let count = rows
                .iter()
                .filter(|values| values.iter().any(|label| !top.contains_key(label)))
                .count();
            labels.push(other.clone());
            categories.push(json!({"label": other, "count": count, "is_other": true}));
        }
        Self {
            labels,
            top,
            categories,
            include_other,
        }
    }

    fn project(&self, values: &[&str]) -> Vec<usize> {
        let mut seen = HashSet::new();
        values
            .iter()
            .filter_map(|label| {
                self.top
                    .get(label)
                    .copied()
                    .or_else(|| self.include_other.then_some(self.top.len()))
            })
            .filter(|index| seen.insert(*index))
            .collect()
    }
}

pub(super) fn analyze(
    params: &Value,
    input_rows: usize,
    population: Population,
    roles: &[String],
) -> Result<Value, AnalysisContractError> {
    let x_role = h::role(params, "x_role", roles);
    let y_role = h::role(params, "y_role", roles);
    let pie_role = params
        .get("pie_role")
        .map(|_| h::role(params, "pie_role", roles));
    let axis_rows: Vec<_> = population
        .rows
        .iter()
        .map(|row| {
            (
                h::values(&row.values[x_role]),
                h::values(&row.values[y_role]),
            )
        })
        .collect();
    let eligible: Vec<_> = axis_rows
        .iter()
        .filter(|(x, y)| !x.is_empty() && !y.is_empty())
        .collect();
    let include_other = h::flag(params, "include_axis_other");
    let x = Axis::new(
        &eligible.iter().map(|(x, _)| x).collect::<Vec<_>>(),
        h::limit(params, "x_limit", 10),
        include_other,
    );
    let y = Axis::new(
        &eligible.iter().map(|(_, y)| y).collect::<Vec<_>>(),
        h::limit(params, "y_limit", 10),
        include_other,
    );
    if x.labels.len() * y.labels.len() > 400 {
        return Err(h::BUDGET);
    }
    let mut cells: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    let mut visible = Vec::new();
    let (mut blank, mut other_rows, mut contributions) = (0, 0, 0);
    for (position, (xs, ys)) in axis_rows.iter().enumerate() {
        if xs.is_empty() || ys.is_empty() {
            blank += 1;
            continue;
        }
        let px = x.project(xs);
        let py = y.project(ys);
        if px.is_empty() || py.is_empty() {
            continue;
        }
        if include_other
            && (xs.iter().any(|label| !x.top.contains_key(label))
                || ys.iter().any(|label| !y.top.contains_key(label)))
        {
            other_rows += 1;
        }
        for &yi in &py {
            for &xi in &px {
                if contributions >= 2_000_000 {
                    return Err(h::BUDGET);
                }
                contributions += 1;
                *cells.entry((yi, xi)).or_default() += 1;
            }
        }
        visible.push((position, px, py));
    }
    let mut pie_document = None;
    let mut slices: BTreeMap<(usize, usize), Vec<Value>> = BTreeMap::new();
    if let Some(pie_role) = pie_role {
        let source: Vec<_> = visible
            .iter()
            .map(|(position, _, _)| h::values(&population.rows[*position].values[pie_role]))
            .collect();
        let blank_label = h::unique_label("(空白)", source.iter().flatten());
        let pie_rows: Vec<_> = source
            .iter()
            .map(|values| {
                if values.is_empty() {
                    vec![blank_label.as_str()]
                } else {
                    values.clone()
                }
            })
            .collect();
        let limit = h::limit(params, "pie_limit", 5);
        let pie = Axis::new(&pie_rows.iter().collect::<Vec<_>>(), limit, true);
        let mut slice_counts: BTreeMap<(usize, usize), HashMap<usize, usize>> = BTreeMap::new();
        let mut expanded = 0;
        for ((_, px, py), values) in visible.iter().zip(&pie_rows) {
            let projected = pie.project(values);
            for &yi in py {
                for &xi in px {
                    let bucket = slice_counts.entry((yi, xi)).or_default();
                    for &index in &projected {
                        if expanded >= 2_000_000 {
                            return Err(h::BUDGET);
                        }
                        expanded += 1;
                        *bucket.entry(index).or_default() += 1;
                    }
                }
            }
        }
        for (key, bucket) in slice_counts {
            let values = pie
                .labels
                .iter()
                .enumerate()
                .filter_map(|(index, label)| {
                    bucket
                        .get(&index)
                        .map(|count| json!({"label": label, "count": count}))
                })
                .collect();
            slices.insert(key, values);
        }
        pie_document = Some(json!({"role": roles[pie_role], "categories": pie.categories}));
    }
    let cell_documents: Vec<_> = cells.into_iter().map(|((yi, xi), count)| {
        let mut cell = json!({"x_index": xi, "y_index": yi, "x_label": x.labels[xi], "y_label": y.labels[yi], "value": count, "row_count": count});
        if pie_document.is_some() { cell["slices"] = json!(slices[&(yi, xi)]); }
        cell
    }).collect();
    let selected = population.rows.len();
    let visible_rows = visible.len();
    let mut data = json!({
        "schema_version": "1.0.0", "analysis_id": "matrix.v1", "algorithm_version": "1.0.0", "measure": "count",
        "x_axis": {"role": roles[x_role], "categories": x.categories},
        "y_axis": {"role": roles[y_role], "categories": y.categories}, "cells": cell_documents,
        "population": {"input_rows": selected, "visible_rows": visible_rows, "blank_axis_rows": blank, "axis_other_rows": other_rows, "excluded_rows": selected - visible_rows},
        "contributions": contributions, "limits": {"max_visible_cells": 400, "max_expanded_contributions": 2_000_000},
    });
    if let Some(pie) = pie_document {
        data["pie"] = pie;
    }
    Ok(h::envelope(
        "matrix.v1",
        "matrix",
        input_rows,
        visible_rows,
        population,
        data,
    ))
}
