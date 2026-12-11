mod applicant;
pub(crate) mod classification;
pub(crate) mod date;
pub mod family;
pub(crate) mod multi_value;
mod name;
pub mod year;

use std::collections::HashSet;

use crate::InspectError;
use crate::unicode16::{casefold, trim};

#[derive(Clone, Copy)]
pub enum RoleKind {
    Applicant(bool, bool),
    CompactName,
    AutoYear,
    RawText,
    Classification(classification::Level),
    Year,
    Text,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Profiles {
    pub applicant: bool,
    pub name: bool,
    pub date: bool,
}

impl Profiles {
    pub fn read(document: &serde_json::Value) -> Self {
        let mut flags = Self::default();
        if let Some(profiles) = document["normalization"]["profiles"].as_array() {
            for profile in profiles {
                match profile.as_str() {
                    Some("applicant.extended.v1") => flags.applicant = true,
                    Some("name.cjk-compact.v1") => flags.name = true,
                    Some("date.auto.v1") => flags.date = true,
                    _ => {}
                }
            }
        }
        flags
    }

    pub fn role(self, name: &str, base: RoleKind, parameters: &serde_json::Value) -> RoleKind {
        let key = casefold(trim(name)).replace(['-', ' '], "_");
        let mapped = |parameter: &str| {
            parameters[parameter]
                .as_str()
                .is_some_and(|role| trim(role) == name)
        };
        if self.date
            && (matches!(base, RoleKind::Year) || mapped("date_role") || key == "date_role")
        {
            RoleKind::AutoYear
        } else if self.applicant
            && (matches!(base, RoleKind::Applicant(..))
                || mapped("applicant_role")
                || key == "applicant_role")
        {
            RoleKind::Applicant(matches!(base, RoleKind::Applicant(true, _)), true)
        } else if self.name
            && (matches!(
                key.as_str(),
                "name" | "person" | "person_name" | "inventor" | "inventor_name"
            ) || mapped("name_role")
                || mapped("inventor_role"))
        {
            RoleKind::CompactName
        } else {
            base
        }
    }
}

impl RoleKind {
    pub fn from_role(role: &str, level: Option<classification::Level>) -> Self {
        let key = casefold(trim(role)).replace(['-', ' '], "_");
        let classification = level.is_some() || multi_value::classification_role(role);
        if matches!(key.as_str(), "applicant" | "assignee" | "owner") {
            Self::Applicant(classification, false)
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
        if matches!(self, Self::RawText) {
            return Ok(if trim(value).is_empty() {
                Vec::new()
            } else {
                vec![value.to_owned()]
            });
        }
        let parts = multi_value::split(
            value,
            matches!(self, Self::Classification(_) | Self::Applicant(true, _)),
        )?;
        if matches!(self, Self::Text) {
            return Ok(parts.into_iter().map(str::to_owned).collect());
        }
        let mut seen = HashSet::new();
        let mut output = Vec::with_capacity(parts.len());
        for part in parts {
            let normalized = match self {
                Self::Applicant(_, extended) => applicant::normalize_applicant(part, extended),
                Self::CompactName => name::compact(part),
                Self::AutoYear => date::auto(part)
                    .map_or_else(String::new, |value| format!("{:04}", value.year())),
                Self::Classification(level) => classification::format(part, level),
                Self::Year => year::extract_year(part).to_owned(),
                Self::Text | Self::RawText => unreachable!(),
            };
            if !normalized.is_empty()
                && seen.insert(if let Self::Applicant(_, extended) = self {
                    casefold(&applicant::normalize_applicant(&normalized, extended))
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
