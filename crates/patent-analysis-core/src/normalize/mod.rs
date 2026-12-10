mod applicant;
pub(crate) mod classification;
pub mod family;
pub(crate) mod multi_value;
pub mod year;

use std::collections::HashSet;

use crate::InspectError;
use crate::unicode16::{casefold, trim};

#[derive(Clone, Copy)]
pub enum RoleKind {
    Applicant(bool),
    Classification(classification::Level),
    Year,
    Text,
}

impl RoleKind {
    pub fn from_role(role: &str, level: Option<classification::Level>) -> Self {
        let key = casefold(trim(role)).replace(['-', ' '], "_");
        let classification = level.is_some() || multi_value::classification_role(role);
        if matches!(key.as_str(), "applicant" | "assignee" | "owner") {
            Self::Applicant(classification)
        } else if classification {
            Self::Classification(level.unwrap_or(classification::Level::Full))
        } else if matches!(
            key.as_str(),
            "year"
                | "date"
                | "filing_date"
                | "priority_date"
                | "publication_date"
                | "registration_date"
        ) {
            Self::Year
        } else {
            Self::Text
        }
    }

    pub fn normalize(self, value: &str) -> Result<Vec<String>, InspectError> {
        let parts = multi_value::split(
            value,
            matches!(self, Self::Classification(_) | Self::Applicant(true)),
        )?;
        if matches!(self, Self::Text) {
            return Ok(parts.into_iter().map(str::to_owned).collect());
        }
        let mut seen = HashSet::new();
        let mut output = Vec::with_capacity(parts.len());
        for part in parts {
            let normalized = match self {
                Self::Applicant(_) => applicant::normalize_applicant(part),
                Self::Classification(level) => classification::format(part, level),
                Self::Year => year::extract_year(part).to_owned(),
                Self::Text => unreachable!(),
            };
            if !normalized.is_empty()
                && seen.insert(if matches!(self, Self::Applicant(_)) {
                    casefold(&applicant::normalize_applicant(&normalized))
                } else {
                    normalized.clone()
                })
            {
                output.push(normalized);
            }
        }
        Ok(output)
    }
}
