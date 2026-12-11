use std::{
    cmp::{Ordering, Reverse},
    collections::{BTreeMap, BTreeSet},
};

use serde_json::{Value, json};

use crate::{
    contracts::registry::PortfolioAnalysis, errors::AnalysisContractError, inputs::AnalysisSpec,
    population::Population,
};

use super::basic_helpers::{self as helpers, BUDGET};

const MAX_OUTPUT_ROWS: usize = 2_000;

#[derive(Default)]
struct Budget {
    contributions: usize,
}

impl Budget {
    fn add(&mut self, count: usize) -> Result<(), AnalysisContractError> {
        self.contributions += count;
        if self.contributions > 1_000_000 {
            return Err(BUDGET);
        }
        Ok(())
    }
}

fn members(row: &[String]) -> Result<Vec<&str>, AnalysisContractError> {
    let values = helpers::values(row);
    for label in &values {
        helpers::label_budget(label)?;
    }
    Ok(values)
}

fn fraction(numerator: usize, denominator: usize) -> Option<f64> {
    (denominator > 0).then(|| numerator as f64 / denominator as f64)
}

fn specialization(left: (u64, u64), right: (u64, u64)) -> Ordering {
    // Counts are bounded to one million. Widen products before comparing ratios.
    (left.0 as u128 * right.1 as u128).cmp(&(right.0 as u128 * left.1 as u128))
}

fn rta(population: &Population, top_n: usize) -> Result<(usize, Value), AnalysisContractError> {
    let mut applicants = BTreeMap::<&str, usize>::new();
    let mut classifications = BTreeMap::<&str, usize>::new();
    let mut pairs = BTreeMap::<(&str, &str), usize>::new();
    let mut budget = Budget::default();
    let mut eligible = 0;
    for row in &population.rows {
        let left = members(&row.values[0])?;
        let right = members(&row.values[1])?;
        for &label in &left {
            *applicants.entry(label).or_default() += right.len();
        }
        for &label in &right {
            *classifications.entry(label).or_default() += left.len();
        }
        if applicants.len().max(1) * classifications.len().max(1) > MAX_OUTPUT_ROWS {
            return Err(BUDGET);
        }
        let count = left.len() * right.len();
        budget.add(count)?;
        eligible += usize::from(count > 0);
        for applicant in left {
            for &class in &right {
                *pairs.entry((applicant, class)).or_default() += 1;
            }
        }
    }

    let mut cells = Vec::new();
    let mut ranked = Vec::new();
    let count = budget.contributions;
    for (&applicant, &applicant_count) in &applicants {
        for (&class, &classification_count) in &classifications {
            let cell_count = pairs.get(&(applicant, class)).copied().unwrap_or(0);
            let numerator = count as u64 * cell_count as u64;
            let denominator = applicant_count as u64 * classification_count as u64;
            let cell = json!({
                "applicant": applicant,
                "classification": class,
                "count": cell_count,
                "applicant_share": fraction(cell_count, applicant_count),
                "classification_share": fraction(classification_count, count),
                "rta": (denominator > 0).then(|| numerator as f64 / denominator as f64),
            });
            if numerator > denominator && denominator > 0 {
                ranked.push((
                    (numerator, denominator),
                    cell_count,
                    applicant,
                    class,
                    cells.len(),
                ));
            }
            cells.push(cell);
        }
    }
    ranked.sort_unstable_by(|left, right| {
        specialization(right.0, left.0).then_with(|| {
            (Reverse(left.1), left.2, left.3).cmp(&(Reverse(right.1), right.2, right.3))
        })
    });
    let top_pairs: Vec<_> = ranked
        .iter()
        .take(top_n)
        .map(|entry| cells[entry.4].clone())
        .collect();
    Ok((
        eligible,
        json!({"total_contributions": count, "cells": cells, "top_pairs": top_pairs}),
    ))
}

#[derive(Default)]
struct Distribution<'a> {
    counts: BTreeMap<&'a str, usize>,
    start_count: usize,
    end_count: usize,
}

impl<'a> Distribution<'a> {
    fn observe(&mut self, categories: &[&'a str], date: Option<i64>, period: Option<(i64, i64)>) {
        for &category in categories {
            *self.counts.entry(category).or_default() += 1;
        }
        if let (Some(date), Some((start, end))) = (date, period) {
            self.start_count += usize::from(date == start);
            self.end_count += usize::from(date == end);
        }
    }

    fn metrics(self, group: Option<&str>, period: Option<(i64, i64)>) -> Value {
        let mut counts = self.counts.into_values().collect::<Vec<_>>();
        counts.sort_unstable();
        let total = counts.iter().sum::<usize>();
        let size = counts.len();
        let mut metrics = json!({
            "group": group, "total_count": total, "category_count": size,
            "hhi": null, "hhi_10000": null, "shannon_entropy": null, "evenness": null,
            "gini": null, "cr4": null,
            "start_count": period.map(|_| self.start_count), "end_count": period.map(|_| self.end_count),
            "cagr": period.and_then(|(start, end)| {
                if self.start_count == 0 || start == end {
                    None
                } else {
                    Some((self.end_count as f64 / self.start_count as f64).powf(1.0 / (end - start) as f64) - 1.0)
                }
            }),
        });
        if total > 0 {
            let mut squares = 0_u64;
            let mut entropy = 0.0;
            let mut differences = 0_i64;
            for (index, n) in counts.iter().copied().enumerate() {
                let share = n as f64 / total as f64;
                squares += (n as u64).pow(2);
                entropy -= share * share.ln();
                differences += (2 * index as i64 + 1 - size as i64) * n as i64;
            }
            let hhi = squares as f64 / (total as f64).powi(2);
            metrics["hhi"] = json!(hhi);
            metrics["hhi_10000"] = json!(hhi * 10_000.0);
            metrics["shannon_entropy"] = json!(entropy);
            if size > 1 {
                metrics["evenness"] = json!((entropy / (size as f64).ln()).clamp(0.0, 1.0));
            }
            metrics["gini"] = json!(differences as f64 / (size as f64 * total as f64));
            metrics["cr4"] = json!(fraction(counts.iter().rev().take(4).sum(), total));
        }
        metrics
    }
}

fn diversity(
    population: &Population,
    spec: &AnalysisSpec,
) -> Result<(usize, Value), AnalysisContractError> {
    let params = &spec.document["parameters"];
    let optional = |field: &str| {
        params
            .get(field)
            .map(|_| helpers::role(params, field, &spec.roles))
    };
    let group = optional("group_role");
    let date = optional("date_role");
    let period = params["start_year"]
        .as_i64()
        .zip(params["end_year"].as_i64());
    let mut all = Distribution::default();
    let mut grouped = BTreeMap::<&str, Distribution<'_>>::new();
    let mut budget = Budget::default();
    let mut eligible = 0;
    for row in &population.rows {
        let categories = members(&row.values[0])?;
        if categories.is_empty() {
            continue;
        }
        let year = date.and_then(|role| helpers::year(&row.values[role]));
        let groups = group.map_or_else(|| Ok(Vec::new()), |role| members(&row.values[role]))?;
        budget.add(categories.len() * (1 + groups.len()))?;
        eligible += 1;
        all.observe(&categories, year, period);
        for label in groups {
            grouped
                .entry(label)
                .or_default()
                .observe(&categories, year, period);
        }
        if grouped.len() >= MAX_OUTPUT_ROWS {
            return Err(BUDGET);
        }
    }
    let mut metrics = vec![all.metrics(None, period)];
    metrics.extend(
        grouped
            .into_iter()
            .map(|(group, dist)| dist.metrics(Some(group), period)),
    );
    Ok((
        eligible,
        json!({
            "period": period.map(|(start, end)| json!({"start_year": start, "end_year": end})),
            "metrics": metrics,
        }),
    ))
}

#[derive(Default)]
struct Family<'a> {
    rows: usize,
    countries: BTreeSet<String>,
    pairs: BTreeSet<(&'a str, String)>,
}

fn footprint(population: &Population) -> Result<(usize, Value), AnalysisContractError> {
    let mut families = BTreeMap::<&str, Family<'_>>::new();
    let mut cells = BTreeMap::<(&str, String), (usize, usize)>::new();
    let mut eligible = 0;
    let mut missing_country_rows = 0;
    let mut budget = Budget::default();
    for row in &population.rows {
        let ids = members(&row.values[0])?;
        let id = match ids.as_slice() {
            [] => continue,
            [id] => *id,
            _ => {
                return Err(AnalysisContractError(
                    "family_role must have one identifier per record",
                ));
            }
        };
        eligible += 1;
        let applicants = members(&row.values[1])?;
        let countries = helpers::values(&row.values[2])
            .into_iter()
            .filter(|text| text.len() == 2 && text.bytes().all(|ch| ch.is_ascii_alphabetic()))
            .map(str::to_ascii_uppercase)
            .collect::<BTreeSet<_>>();
        missing_country_rows += usize::from(countries.is_empty());
        budget.add(countries.len() * (1 + applicants.len()))?;
        let family = families.entry(id).or_default();
        family.rows += 1;
        for country in countries {
            family.countries.insert(country.clone());
            for &applicant in &applicants {
                let pair = (applicant, country.clone());
                let cell = cells.entry(pair.clone()).or_default();
                cell.0 += 1;
                cell.1 += usize::from(family.pairs.insert(pair));
                if cells.len() > MAX_OUTPUT_ROWS {
                    return Err(BUDGET);
                }
            }
        }
    }
    let mut bins = [0; 5];
    let mut known = 0;
    let mut multiple = 0;
    for family in families.values() {
        let bin = match family.rows {
            1 => 0,
            2 => 1,
            3..=5 => 2,
            6..=10 => 3,
            _ => 4,
        };
        bins[bin] += 1;
        known += usize::from(!family.countries.is_empty());
        multiple += usize::from(family.countries.len() >= 2);
    }
    let distribution: Vec<_> = ["1", "2", "3-5", "6-10", "11+"]
        .into_iter()
        .zip(bins)
        .map(|(size, family_count)| json!({"size": size, "family_count": family_count}))
        .collect();
    let matrix: Vec<_> = cells.into_iter().map(|((applicant, country), (record_count, family_count))| {
        json!({"applicant": applicant, "country": country, "record_count": record_count, "family_count": family_count})
    }).collect();
    Ok((
        eligible,
        json!({
            "family_count": families.len(), "families_with_known_country": known,
            "multi_country_families": multiple, "multi_country_share": fraction(multiple, known),
            "missing_country_rows": missing_country_rows, "size_distribution": distribution, "matrix": matrix,
        }),
    ))
}

pub(super) fn analyze(
    definition: PortfolioAnalysis,
    id: &str,
    input_rows: usize,
    population: Population,
    spec: &AnalysisSpec,
) -> Result<Value, AnalysisContractError> {
    let (eligible, data) = match definition {
        PortfolioAnalysis::Rta => rta(
            &population,
            helpers::limit(&spec.document["parameters"], "top_n", 20),
        ),
        PortfolioAnalysis::Diversity => diversity(&population, spec),
        PortfolioAnalysis::Footprint => footprint(&population),
        PortfolioAnalysis::Whitespace => super::whitespace::compute(&population, spec),
    }?;
    Ok(helpers::envelope(
        id,
        definition.variant(),
        input_rows,
        eligible,
        population,
        data,
    ))
}
