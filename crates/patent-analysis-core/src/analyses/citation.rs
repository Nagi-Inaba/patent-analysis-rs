use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};

use crate::unicode16::{decimal_digit, decimal_pattern, trim};

use super::advanced::{Budget, Capacity, Output, top, year};

const MAX_CITATION: &str = "1000000000000";
static COUNT: LazyLock<Regex> = LazyLock::new(|| {
    let d = decimal_pattern();
    let ws = r"[\s\x1c-\x1f]";
    let i = "[iİı]";
    let citation = format!("c{i}tat{i}on");
    Regex::new(&format!(
        r"(?i)^(?:(?:被引用(?:件数|数|回数)?|引用(?:件数|数|回数)?|c{i}ted{ws}*by|{citation}{ws}*count|{citation}s?|forward{ws}*{citation}s?){ws}*[:：]{ws}*)?((?:{d}{{1,3}}(?:,{d}{{3}})+|{d}+)(?:\.{d}+)?)$"
    )).expect("citation number grammar")
});

fn parse_count(value: &str) -> Option<f64> {
    if value.chars().count() > 128 {
        return None;
    }
    let capture = COUNT.captures(trim(value))?;
    let decimal = capture[1]
        .chars()
        .filter(|&c| c != ',')
        .map(|c| decimal_digit(c).map_or(c, |digit| char::from(b'0' + digit)))
        .collect::<String>();
    let (integer, fraction) = decimal.split_once('.').unwrap_or((&decimal, ""));
    let digits = integer.trim_start_matches('0');
    if digits.len() > MAX_CITATION.len()
        || (digits.len() == MAX_CITATION.len()
            && (digits > MAX_CITATION
                || (digits == MAX_CITATION && fraction.bytes().any(|d| d != b'0'))))
    {
        return None;
    }
    decimal.parse().ok()
}

pub(super) fn compute(params: &Value, rows: &[Vec<Vec<&str>>]) -> Result<Output, Capacity> {
    let mut candidates = Vec::new();
    let mut budget = Budget::default();
    for row in rows {
        let (Some(year), [label], [citation]) =
            (year(&row[0]), row[1].as_slice(), row[2].as_slice())
        else {
            continue;
        };
        if let Some(value) = parse_count(citation) {
            budget.reserve(1, 1)?;
            candidates.push((*label, year, value));
        }
    }
    candidates.sort_by(|a, b| {
        b.2.total_cmp(&a.2)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.0.cmp(b.0))
    });
    let points = candidates
        .iter()
        .take(top(params))
        .enumerate()
        .map(|(index, &(label, year, value))| {
            let value = if value.fract() == 0.0 {
                json!(value as u64)
            } else {
                json!(value)
            };
            json!({"point_id":index+1,"label":label,"year":year,"citation_value":value})
        })
        .collect::<Vec<_>>();
    Ok(Output::new(
        candidates.len(),
        budget.contributions,
        json!({"points":points}),
    ))
}
