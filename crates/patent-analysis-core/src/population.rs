use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};

use crate::{
    catalog::is_space,
    inputs::NormalizedRow,
    normalize::{family::date_key, year::four_digit_year},
};

pub enum Matcher {
    Exact(String),
    Set(HashSet<String>),
    Year(i64, i64),
}

pub struct Filter {
    pub role: usize,
    pub matcher: Matcher,
    pub exclude: bool,
    pub limit: Option<(usize, i64, i64)>,
}

impl Filter {
    pub(crate) fn accepts(&self, row: &NormalizedRow) -> bool {
        let values = &row.values[self.role];
        let matched = match &self.matcher {
            Matcher::Exact(target) => values.contains(target),
            Matcher::Set(values_set) => values.iter().any(|value| values_set.contains(value)),
            Matcher::Year(start, end) => matches_year(values, *start, *end),
        };
        let matched = matched
            && self
                .limit
                .is_none_or(|(role, start, end)| matches_year(&row.values[role], start, end));
        matched != self.exclude
    }
}

fn matches_year(values: &[String], start: i64, end: i64) -> bool {
    values
        .iter()
        .any(|value| four_digit_year(value).is_some_and(|year| (start..=end).contains(&year)))
}

pub struct Family {
    pub role: usize,
    pub name: String,
    pub date: Option<(usize, String)>,
}

pub struct Population {
    pub rows: Vec<NormalizedRow>,
    pub family_selection: Option<Value>,
}

pub fn apply(rows: Vec<NormalizedRow>, filters: &[Filter], family: Option<&Family>) -> Population {
    let matched: Vec<_> = rows
        .into_iter()
        .filter(|row| filters.iter().all(|filter| filter.accepts(row)))
        .collect();
    let Some(family) = family else {
        return Population {
            rows: matched,
            family_selection: None,
        };
    };
    let matched_rows = matched.len();
    let mut rows: Vec<NormalizedRow> = Vec::new();
    let mut slots: HashMap<String, (usize, Option<u32>)> = HashMap::new();
    let mut unidentified = 0;
    for row in matched {
        let id = row.family_id.trim_matches(is_space);
        if id.is_empty() {
            unidentified += 1;
            rows.push(row);
            continue;
        }
        let date = date_key(&row.date);
        if let Some((slot, prior_date)) = slots.get_mut(id) {
            let prior = &rows[*slot];
            let take = match (date, *prior_date) {
                (Some(left), Some(right)) => (left, row.ordinal) < (right, prior.ordinal),
                _ => row.ordinal < prior.ordinal,
            };
            if take {
                rows[*slot] = row;
                *prior_date = date;
            }
        } else {
            slots.insert(id.to_owned(), (rows.len(), date));
            rows.push(row);
        }
    }
    let count = rows.len();
    Population {
        rows,
        family_selection: Some(json!({
            "algorithm_version": "1.0.0",
            "mode": "earliest",
            "family_role": family.name,
            "date_role": family.date.as_ref().map(|(_, name)| name),
            "matched_rows": matched_rows,
            "representative_rows": count,
            "collapsed_rows": matched_rows - count,
            "unidentified_rows": unidentified,
        })),
    }
}
