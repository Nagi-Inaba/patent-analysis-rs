use serde_json::{Value, json};

use crate::{
    canonical_v2::{python_json, python_string_size},
    inputs::AnalysisSpec,
    population::Population,
};

use super::basic_helpers;

#[derive(Clone, Copy, Debug)]
pub(super) struct Capacity;

pub(super) struct Output {
    pub(super) visible: usize,
    pub(super) contributions: usize,
    pub(super) payload: Value,
    pub(super) warnings: Vec<&'static str>,
}

impl Output {
    pub(super) fn new(visible: usize, contributions: usize, payload: Value) -> Self {
        Self {
            visible,
            contributions,
            payload,
            warnings: Vec::new(),
        }
    }
}

#[derive(Default)]
pub(super) struct Budget {
    pub(super) contributions: usize,
    pub(super) buckets: usize,
}

impl Budget {
    pub(super) fn reserve(&mut self, amount: usize, new_buckets: usize) -> Result<(), Capacity> {
        if self.contributions + amount > 1_000_000 || self.buckets + new_buckets > 100_000 {
            return Err(Capacity);
        }
        self.contributions += amount;
        self.buckets += new_buckets;
        Ok(())
    }
}

pub(super) fn year(values: &[&str]) -> Option<i64> {
    values.iter().find_map(|value| {
        if value.len() != 4 || !value.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        value
            .parse::<i64>()
            .ok()
            .filter(|year| (1800..=2199).contains(year))
    })
}

pub(super) fn top(params: &Value) -> usize {
    params["top_n"].as_u64().unwrap_or(20) as usize
}

fn checked_records(population: &Population, roles: usize) -> Result<Vec<Vec<Vec<&str>>>, Capacity> {
    let mut used = 0;
    let mut output = Vec::with_capacity(population.rows.len());
    for row in &population.rows {
        let mut record = Vec::with_capacity(roles);
        for column in &row.values[..roles] {
            let values = basic_helpers::values(column);
            used += values.len();
            if values.len() > 100
                || used > 2_000_000
                || values.iter().any(|value| python_string_size(value) > 4096)
            {
                return Err(Capacity);
            }
            record.push(values);
        }
        output.push(record);
    }
    Ok(output)
}

pub(super) fn analyze(
    id: &str,
    definition: crate::contracts::registry::Advanced,
    input_rows: usize,
    population: Population,
    spec: &AnalysisSpec,
) -> Result<Value, Capacity> {
    let rows = checked_records(&population, definition.roles.len())?;
    let params = &spec.document["parameters"];
    let output = match id {
        "citation.v1" => super::citation::compute(params, &rows),
        "compara.v1" => super::compara::compute(params, &rows),
        "entry-exit.v1" => super::entry_exit::compute(params, &rows),
        "growth-quadrant.v1" => super::growth_quadrant::compute(params, &rows),
        "matrix-composition.v1" => super::matrix_composition::compute(params, &rows),
        "cooccurrence.v1" => super::cooccurrence::compute(params, &rows),
        "collaboration-network.v1" => super::collaboration_network::compute(params, &rows),
        "new-entrants.v1" => super::new_entrants::compute(params, &rows),
        "shared-involvement.v1" => super::shared_involvement::compute(params, &rows),
        "uniqueness.v1" => super::uniqueness::compute(params, &rows),
        "inventor-tracking.v1" => super::inventor_tracking::compute(params, &rows),
        _ => unreachable!("advanced definition has a computation"),
    }?;
    let visible = output.visible;
    let mut data = json!({
        "schema_version": "1.0.0", "analysis_id": id, "algorithm_version": "1.0.0",
        "population": {
            "input_rows": rows.len(), "visible_rows": visible, "excluded_rows": rows.len() - visible,
        },
        "contributions": output.contributions,
    });
    let Value::Object(payload) = output.payload else {
        unreachable!("analysis payload is an object")
    };
    data.as_object_mut().unwrap().extend(payload);
    let max_bytes = if id == "inventor-tracking.v1" {
        192 * 1024
    } else {
        96 * 1024
    };
    if python_json(&data, false, true).len() > max_bytes {
        return Err(Capacity);
    }
    let mut envelope = json!({
        "analysis_id": id, "algorithm_version": "1.0.0", "result_variant": definition.variant,
        "population": {
            "input_rows": input_rows, "analyzed_rows": visible, "excluded_rows": input_rows - visible,
        },
        "data": data, "warnings": output.warnings,
    });
    if let Some(family) = population.family_selection {
        envelope["family_selection"] = family;
    }
    Ok(envelope)
}
