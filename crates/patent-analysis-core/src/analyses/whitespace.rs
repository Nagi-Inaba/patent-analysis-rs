use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashMap},
};

use serde_json::{Value, json};

use crate::{errors::AnalysisContractError, inputs::AnalysisSpec, population::Population};

use super::basic_helpers::{self as h, BUDGET};

const MAX_CONTRIBUTIONS: usize = 2_000_000;
const MAX_AXIS_LABELS: usize = 100_000;

#[derive(Clone, Copy, Default)]
struct Cell {
    count: usize,
    incumbents: u32,
}

fn top(counts: BTreeMap<&str, usize>, limit: usize) -> Vec<&str> {
    let mut ranked = counts.into_iter().collect::<Vec<_>>();
    ranked.sort_unstable_by_key(|&(label, count)| (Reverse(count), label));
    ranked
        .into_iter()
        .take(limit)
        .map(|(label, _)| label)
        .collect()
}

pub(super) fn compute(
    population: &Population,
    spec: &AnalysisSpec,
) -> Result<(usize, Value), AnalysisContractError> {
    let params = &spec.document["parameters"];
    let applicant = params
        .get("applicant_role")
        .map(|_| h::role(params, "applicant_role", &spec.roles));
    let rows = h::role(params, "row_role", &spec.roles);
    let cols = h::role(params, "col_role", &spec.roles);
    let mut row_margins = BTreeMap::new();
    let mut col_margins = BTreeMap::new();
    let mut applicant_counts = BTreeMap::new();
    let mut contributions = 0;
    let mut eligible = 0;
    let mut records = Vec::with_capacity(population.rows.len());
    for record in &population.rows {
        let applicant_names = applicant
            .map(|index| h::values(&record.values[index]))
            .unwrap_or_default();
        for &name in &applicant_names {
            h::label_budget(name)?;
            *applicant_counts.entry(name).or_insert(0) += 1;
        }
        if applicant_counts.len() > MAX_AXIS_LABELS {
            return Err(BUDGET);
        }
        let left = h::values(&record.values[rows]);
        let right = h::values(&record.values[cols]);
        if left.is_empty() || right.is_empty() {
            continue;
        }
        eligible += 1;
        contributions += left.len() * right.len();
        if contributions > MAX_CONTRIBUTIONS {
            return Err(BUDGET);
        }
        for &label in &left {
            h::label_budget(label)?;
            *row_margins.entry(label).or_insert(0) += right.len();
        }
        for &label in &right {
            h::label_budget(label)?;
            *col_margins.entry(label).or_insert(0) += left.len();
        }
        if row_margins.len() > MAX_AXIS_LABELS || col_margins.len() > MAX_AXIS_LABELS {
            return Err(BUDGET);
        }
        records.push((left, right, applicant_names));
    }
    let row_names = top(row_margins, h::limit(params, "top_rows", 15));
    let col_names = top(col_margins, h::limit(params, "top_cols", 15));
    let incumbents = top(applicant_counts, h::limit(params, "top_incumbents", 5));
    let row_slots: HashMap<_, _> = row_names
        .iter()
        .copied()
        .enumerate()
        .map(|(index, name)| (name, index))
        .collect();
    let col_slots: HashMap<_, _> = col_names
        .iter()
        .copied()
        .enumerate()
        .map(|(index, name)| (name, index))
        .collect();
    let incumbent_slots: HashMap<_, _> = incumbents
        .iter()
        .copied()
        .enumerate()
        .map(|(index, name)| (name, 1_u32 << index))
        .collect();

    let n = row_names.len();
    let m = col_names.len();
    let mut cells = vec![Cell::default(); n * m];
    let mut row_total = vec![0; n];
    let mut col_total = vec![0; m];
    let mut maximum = 0;
    for (left, right, people) in records {
        let mask = people
            .into_iter()
            .filter_map(|name| incumbent_slots.get(name))
            .fold(0, |a, bit| a | bit);
        let cols = right
            .into_iter()
            .filter_map(|label| col_slots.get(label))
            .collect::<Vec<_>>();
        for &r in left.into_iter().filter_map(|label| row_slots.get(label)) {
            for &&k in &cols {
                let cell = &mut cells[r * m + k];
                cell.count += 1;
                cell.incumbents |= mask;
                row_total[r] += 1;
                col_total[k] += 1;
                maximum = maximum.max(cell.count);
            }
        }
    }
    let mut output = json!({
        "total_contributions":contributions,"row_count":n,"col_count":m,
        "incumbents": incumbents, "opportunities": [],
    });
    if maximum == 0 {
        return Ok((eligible, output));
    }

    let row_max = (*row_total.iter().max().unwrap()) as u128;
    let col_max = (*col_total.iter().max().unwrap()) as u128;
    let density_den = 2 * row_max * col_max;
    let scarcity_den = maximum as u128;
    let absence_den = incumbents.len().max(1) as u128;
    let den = 100 * density_den * scarcity_den * absence_den;
    let mut ranked = Vec::with_capacity(cells.len());
    for (index, cell) in cells.iter().enumerate() {
        let (r, k) = (index / m, index % m);
        let density = row_total[r] as u128 * col_max + col_total[k] as u128 * row_max;
        let scarcity = (maximum - cell.count) as u128;
        let absence = (incumbents.len() - cell.incumbents.count_ones() as usize) as u128;
        // The common denominator keeps equivalent scores tied before sorting.
        let score = if applicant.is_some() {
            45 * density * scarcity_den * absence_den
                + 35 * scarcity * density_den * absence_den
                + 20 * absence * density_den * scarcity_den
        } else {
            55 * density * scarcity_den + 45 * scarcity * density_den
        };
        ranked.push((
            Reverse(score),
            cell.count,
            row_names[r],
            col_names[k],
            index,
            density,
            scarcity,
            absence,
        ));
    }
    ranked.sort_unstable();
    let selected = ranked
        .into_iter()
        .take(h::limit(params, "top_n", 20))
        .map(
            |(Reverse(score), count, row, col, index, density, scarcity, absence)| {
                let present = incumbents
                    .iter()
                    .enumerate()
                    .filter(|(slot, _)| cells[index].incumbents & (1 << slot) != 0)
                    .map(|(_, name)| *name)
                    .collect::<Vec<_>>();
                json!({
                    "row":row,"col":col,"count":count,
                    "whitespace_score":score as f64 / den as f64,
                    "neighborhood_density":density as f64 / density_den as f64,
                    "scarcity_score":scarcity as f64 / scarcity_den as f64,
                    "incumbent_absence":applicant.map(|_| absence as f64 / absence_den as f64),
                    "incumbents_present":present,
                })
            },
        )
        .collect::<Vec<_>>();
    output["opportunities"] = json!(selected);
    Ok((eligible, output))
}
