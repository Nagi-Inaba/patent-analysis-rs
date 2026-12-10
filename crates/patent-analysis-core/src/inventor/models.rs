use std::collections::BTreeSet;

use serde_json::{Value, json};

use crate::InspectError;

use super::identity::{Identity, PersonKey, text_ok};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Day {
    pub year: u16,
    pub month: u8,
    pub day: u8,
}

impl Day {
    pub fn iso(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ObservationDate {
    pub raw: Option<String>,
    pub kind: String,
    pub precision: &'static str,
    pub start: Option<Day>,
    pub end: Option<Day>,
}

impl ObservationDate {
    pub fn parse(raw: Option<&str>, kind: &str) -> Result<Self, InspectError> {
        if !matches!(
            kind,
            "filing"
                | "publication"
                | "priority"
                | "observation"
                | "announcement"
                | "effective"
                | "valid_from"
                | "valid_to"
                | "checked"
                | "citation_snapshot"
        ) {
            return Err(InspectError::Invalid);
        }
        let (precision, start, end) =
            interval(raw.unwrap_or_default()).ok_or(InspectError::Invalid)?;
        Ok(Self {
            raw: raw.map(str::to_owned),
            kind: kind.to_owned(),
            precision,
            start,
            end,
        })
    }

    pub fn json(&self) -> Value {
        json!({"raw":self.raw,"kind":self.kind,"precision":self.precision,
            "start":self.start.map(Day::iso),"end":self.end.map(Day::iso)})
    }
}

fn interval(raw: &str) -> Option<(&'static str, Option<Day>, Option<Day>)> {
    if raw.is_empty() {
        return Some(("missing", None, None));
    }
    let input = raw.as_bytes();
    let digits = |s: &[u8]| -> Option<u16> {
        if !s.iter().all(u8::is_ascii_digit) {
            return None;
        }
        Some(
            s.iter()
                .fold(0, |n, &digit| n * 10 + u16::from(digit - b'0')),
        )
    };
    let (year, month, day) = match input {
        year if year.len() == 4 => (digits(year)?, None, None),
        [a, b, c, d, b'-', e, f] => (
            digits(&[*a, *b, *c, *d])?,
            Some(digits(&[*e, *f])? as u8),
            None,
        ),
        [a, b, c, d, b'-', e, f, b'-', g, h] => (
            digits(&[*a, *b, *c, *d])?,
            Some(digits(&[*e, *f])? as u8),
            Some(digits(&[*g, *h])? as u8),
        ),
        _ => return None,
    };
    if year == 0 {
        return None;
    }
    let date = |month, day| Some(Day { year, month, day });
    let Some(month) = month else {
        return Some(("year", date(1, 1), date(12, 31)));
    };
    let max = match month {
        4 | 6 | 9 | 11 => 30,
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => return None,
    };
    if let Some(day) = day {
        if day == 0 || day > max {
            return None;
        }
        Some(("day", date(month, day), date(month, day)))
    } else {
        Some(("month", date(month, 1), date(month, max)))
    }
}

pub(crate) type Classification = (String, String);

pub(crate) struct Observation {
    pub record_id: String,
    pub inventors: Vec<Identity>,
    pub date: ObservationDate,
    pub publication_id: Option<String>,
    pub application_id: Option<String>,
    pub family_id: Option<String>,
    pub classifications: Vec<Classification>,
    pub applicant_ids: Vec<String>,
    pub source_ids: Vec<String>,
    pub ordinal: usize,
}

impl Observation {
    pub fn inventor_keys(&self) -> Vec<PersonKey> {
        self.inventors
            .iter()
            .map(|item| item.key.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    pub fn validate(&self) -> Result<(), InspectError> {
        if !text_ok(&self.record_id, false)
            || crate::unicode16::trim(&self.record_id).is_empty()
            || self.ordinal == 0
            || self.inventors.len() > 64
            || self.classifications.len() > 64
            || [&self.publication_id, &self.application_id, &self.family_id]
                .into_iter()
                .flatten()
                .any(|id| !text_ok(id, false) || crate::unicode16::trim(id).is_empty())
            || self
                .classifications
                .iter()
                .any(|(scheme, code)| !text_ok(scheme, false) || !text_ok(code, false))
        {
            return Err(InspectError::Invalid);
        }
        Ok(())
    }

    pub fn same_evidence(&self, other: &Self) -> bool {
        self.inventor_keys() == other.inventor_keys()
            && self.date.kind == other.date.kind
            && self.date.raw.as_deref().unwrap_or_default()
                == other.date.raw.as_deref().unwrap_or_default()
            && self.publication_id == other.publication_id
            && self.application_id == other.application_id
            && self.family_id == other.family_id
            && self.classifications == other.classifications
            && self.applicant_ids == other.applicant_ids
            && self.source_ids == other.source_ids
    }
}
