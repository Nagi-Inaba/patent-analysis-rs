use serde_json::Value;

use super::{parameters, registry, schemas, v2_contracts};
use crate::{canonical_v2, errors::AnalysisContractError, inputs::AnalysisSpec};

pub const MAX_SPEC_BYTES: u64 = 2 * 1024 * 1024;

pub enum ValidatedSpec {
    Legacy(LegacySpec),
    Native(Value),
    V2(Box<AnalysisSpec>),
}

pub struct LegacySpec {
    pub(crate) document: Value,
    columns: canonical_v2::LegacyColumns,
}

impl LegacySpec {
    pub(crate) fn dimension_column(&self, header: &[String]) -> Option<usize> {
        Self::column(header, &self.document["dimension"], self.columns.dimension)
    }

    pub(crate) fn measure_column(&self, header: &[String]) -> Option<usize> {
        Self::column(
            header,
            &self.document["measure"]["column"],
            self.columns.measure,
        )
    }

    fn column(header: &[String], value: &Value, has_lone_surrogate: bool) -> Option<usize> {
        // The legacy spec accepts lone surrogates. A verified CSV/JSON header
        // cannot contain one, even when it contains a literal U+FFFD.
        if has_lone_surrogate {
            return None;
        }
        let name = value.as_str()?;
        header.iter().position(|column| column == name)
    }
}

impl ValidatedSpec {
    pub fn analysis_id(&self) -> &str {
        match self {
            Self::Legacy(_) => "ranking.v1",
            Self::Native(value) => value["analysis_id"].as_str().unwrap(),
            Self::V2(spec) => spec.document["analysis_id"].as_str().unwrap(),
        }
    }

    pub fn document(&self) -> &Value {
        match self {
            Self::Legacy(value) => &value.document,
            Self::Native(value) => value,
            Self::V2(spec) => &spec.document,
        }
    }

    pub fn variant(&self) -> &'static str {
        match self {
            Self::Legacy(_) => "versionless-ranking",
            Self::V2(_) | Self::Native(_) => "analysis-spec-v2",
        }
    }
}

pub(crate) fn runtime_spec(
    spec: &AnalysisSpec,
) -> Result<Option<AnalysisSpec>, AnalysisContractError> {
    let id = spec.document["analysis_id"].as_str().unwrap();
    if id == "matrix.v1" {
        let description = parameters::describe(id, &spec.document["parameters"], true)?;
        Ok(AnalysisSpec::new(
            spec.document.clone(),
            &description.roles,
            &description.levels,
            false,
        ))
    } else {
        Ok(None)
    }
}

fn complexity(value: &Value) -> Result<(), AnalysisContractError> {
    let mut stack = vec![(value, 1)];
    let mut nodes = 0;
    let mut code_points = 0;
    while let Some((item, depth)) = stack.pop() {
        nodes += 1;
        if depth > 64 || nodes > 250_000 {
            return Err(AnalysisContractError(
                "analysis spec exceeds structural limits",
            ));
        }
        match item {
            Value::String(value) => code_points += value.chars().count(),
            Value::Array(items) => stack.extend(items.iter().map(|item| (item, depth + 1))),
            Value::Object(entries) => {
                for (key, child) in entries {
                    nodes += 1;
                    code_points += key.chars().count();
                    stack.push((child, depth + 1));
                }
            }
            _ => {}
        }
        if nodes > 250_000 {
            return Err(AnalysisContractError(
                "analysis spec exceeds structural limits",
            ));
        }
        if code_points > 2_000_000 {
            return Err(AnalysisContractError(
                "analysis spec exceeds the decoded string limit",
            ));
        }
    }
    Ok(())
}

pub fn validate_spec(raw: &[u8]) -> Result<ValidatedSpec, AnalysisContractError> {
    if raw.len() as u64 > MAX_SPEC_BYTES {
        return Err(AnalysisContractError(
            "analysis spec exceeds the byte limit",
        ));
    }
    let legacy = canonical_v2::parse(raw, false)
        .map_err(|_| AnalysisContractError("analysis spec is not legacy JSON"))?;
    let object = legacy
        .as_object()
        .ok_or(AnalysisContractError("analysis spec must be an object"))?;
    if !object.contains_key("analysis_contract_version") {
        let (legacy, columns) = canonical_v2::parse_legacy_spec(raw)
            .map_err(|_| AnalysisContractError("analysis spec is not legacy JSON"))?;
        if [&legacy["dimension"], &legacy["measure"]["column"]]
            .iter()
            .any(|value| {
                value
                    .as_str()
                    .is_some_and(|text| crate::unicode16::trim(text).is_empty())
            })
        {
            return Err(AnalysisContractError("analysis spec contains blank fields"));
        }
        if !schemas::named_valid("analysis-spec.schema.json", &legacy) {
            return Err(AnalysisContractError("analysis spec violates the schema"));
        }
        return Ok(ValidatedSpec::Legacy(LegacySpec {
            document: legacy,
            columns,
        }));
    }

    let strict = canonical_v2::parse(raw, true)
        .map_err(|_| AnalysisContractError("analysis spec is not strict JSON"))?;
    complexity(&strict)?;
    match strict["analysis_contract_version"].as_str() {
        Some("2.0.0") => {}
        Some("1.0.0") => {
            return Err(AnalysisContractError(
                "explicit v1 analysis contract version is not legacy v1",
            ));
        }
        _ => {
            return Err(AnalysisContractError(
                "unsupported analysis contract version",
            ));
        }
    }
    v2_contracts::validate(&strict)?;
    let id = strict["analysis_id"].as_str().unwrap();
    registry::supported(id)?;
    crate::analyses::publication_lag::as_of(id, &strict, None)?;
    let (name, version) = id.split_once('.').unwrap();
    let schema = if id == "ranking.v1" {
        "analysis-spec.schema.json".to_owned()
    } else {
        format!("{name}-parameters-{version}.schema.json")
    };
    let native = crate::inventor::contract::variant(id).is_some();
    let conforms = if native {
        super::native_schema::valid(&schema, &strict)
    } else {
        schemas::named_valid(&schema, &strict)
    };
    if !conforms {
        return Err(AnalysisContractError(
            "analysis spec violates the registered definition schema",
        ));
    }
    if native {
        crate::inventor::contract::validate(&strict)?;
        return Ok(ValidatedSpec::Native(strict));
    }
    let description = parameters::describe(id, &strict["parameters"], false)?;
    AnalysisSpec::new(
        strict.clone(),
        &description.roles,
        &description.levels,
        true,
    )
    .map(|spec| ValidatedSpec::V2(Box::new(spec)))
    .ok_or(AnalysisContractError(
        "analysis parameters or population conditions are not executable",
    ))
}
