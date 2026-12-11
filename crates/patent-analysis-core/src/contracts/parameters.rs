use serde_json::Value;

use crate::{
    canonical_v2::python_string_size, errors::AnalysisContractError,
    normalize::classification::Level, unicode16::trim,
};

use super::registry;

const INVALID: AnalysisContractError =
    AnalysisContractError("analysis parameters or population conditions are not executable");

pub(crate) struct Parameters<'a> {
    pub roles: Vec<&'a str>,
    pub levels: Vec<(&'a str, Level)>,
}

fn role<'a>(params: &'a Value, key: &str) -> Option<&'a str> {
    params[key]
        .as_str()
        .map(trim)
        .filter(|name| !name.is_empty())
}

fn integers(params: &Value, keys: &[&str]) -> bool {
    keys.iter()
        .all(|key| params.get(*key).is_none_or(Value::is_i64))
}

fn matrix(params: &Value, runtime: bool) -> Option<Parameters<'_>> {
    let mut roles = vec![role(params, "x_role")?, role(params, "y_role")?];
    let pie = if params.get("pie_role").is_some() {
        Some(role(params, "pie_role")?)
    } else {
        None
    };
    if !integers(params, &["x_limit", "y_limit", "pie_limit"])
        || (pie.is_none()
            && (params.get("pie_limit").is_some()
                || params.get("pie_classification_level").is_some()))
    {
        return None;
    }
    if runtime && let Some(pie) = pie {
        roles.push(pie);
    }
    let mut raw_levels = Vec::new();
    for (key, name) in [
        ("x_classification_level", params["x_role"].as_str()),
        ("y_classification_level", params["y_role"].as_str()),
        ("pie_classification_level", pie),
    ] {
        if let Some(level) = params.get(key) {
            let level = level.as_str()?;
            let name = name?;
            if raw_levels
                .iter()
                .any(|&(other, prior)| other == name && prior != level)
            {
                return None;
            }
            raw_levels.push((name, level));
        }
    }
    let levels = raw_levels
        .into_iter()
        .map(|(name, level)| Some((name, Level::parse(level)?)))
        .collect::<Option<Vec<_>>>()?;
    Some(Parameters { roles, levels })
}

fn nonempty(key: &str) -> AnalysisContractError {
    AnalysisContractError(match key {
        "date_role" => "date_role must be a nonempty string",
        "label_role" => "label_role must be a nonempty string",
        "citation_role" => "citation_role must be a nonempty string",
        "category_role" => "category_role must be a nonempty string",
        "x_role" => "x_role must be a nonempty string",
        "y_role" => "y_role must be a nonempty string",
        "group_role" => "group_role must be a nonempty string",
        "item_role" => "item_role must be a nonempty string",
        "applicant_role" => "applicant_role must be a nonempty string",
        "classification_role" => "classification_role must be a nonempty string",
        "inventor_role" => "inventor_role must be a nonempty string",
        "group_a" => "group_a must be a nonempty string",
        "group_b" => "group_b must be a nonempty string",
        "x_value" => "x_value must be a nonempty string",
        "y_value" => "y_value must be a nonempty string",
        _ => unreachable!("closed advanced parameter names"),
    })
}

fn advanced_label<'a>(params: &'a Value, key: &str) -> Result<&'a str, AnalysisContractError> {
    let value = role(params, key).ok_or_else(|| nonempty(key))?;
    if python_string_size(value) > 4096 {
        return Err(AnalysisContractError("serialized label exceeds 4096 bytes"));
    }
    Ok(value)
}

fn integer_options(
    params: &Value,
    keys: &[(&str, &'static str)],
) -> Result<(), AnalysisContractError> {
    for &(key, diagnostic) in keys {
        if params.get(key).is_some_and(|value| !value.is_i64()) {
            return Err(AnalysisContractError(diagnostic));
        }
    }
    Ok(())
}

fn advanced_parameters<'a>(
    id: &str,
    params: &'a Value,
    definition: registry::Advanced,
) -> Result<Parameters<'a>, AnalysisContractError> {
    let roles = definition
        .roles
        .iter()
        .map(|key| advanced_label(params, key))
        .collect::<Result<Vec<_>, _>>()?;
    if roles
        .iter()
        .enumerate()
        .any(|(index, role)| roles[..index].contains(role))
    {
        return Err(AnalysisContractError("analysis roles must differ"));
    }
    integer_options(
        params,
        &[(
            "top_n",
            if id == "collaboration-network.v1" {
                "top_n must be an integer in [1, 80]"
            } else {
                "top_n must be an integer in [1, 20]"
            },
        )],
    )?;
    match id {
        "compara.v1" => {
            if advanced_label(params, "group_a")? == advanced_label(params, "group_b")? {
                return Err(AnalysisContractError("comparison groups must differ"));
            }
            integer_options(
                params,
                &[
                    ("top_x", "top_x must be an integer in [1, 20]"),
                    ("top_y", "top_y must be an integer in [1, 20]"),
                ],
            )?;
        }
        "growth-quadrant.v1" => {
            for (a, b) in [
                (
                    (
                        "long_start_year",
                        "long_start_year must be an integer in [1800, 2199]",
                    ),
                    (
                        "long_end_year",
                        "long_end_year must be an integer in [1800, 2199]",
                    ),
                ),
                (
                    (
                        "short_start_year",
                        "short_start_year must be an integer in [1800, 2199]",
                    ),
                    (
                        "short_end_year",
                        "short_end_year must be an integer in [1800, 2199]",
                    ),
                ),
            ] {
                integer_options(params, &[a, b])?;
                if params[a.0].as_i64().unwrap() >= params[b.0].as_i64().unwrap() {
                    return Err(AnalysisContractError(
                        "year span must have distinct ordered endpoints",
                    ));
                }
            }
        }
        "matrix-composition.v1" => {
            advanced_label(params, "x_value")?;
            advanced_label(params, "y_value")?;
        }
        "new-entrants.v1" => integer_options(
            params,
            &[
                (
                    "as_of_year",
                    "as_of_year must be an integer in [1800, 2199]",
                ),
                (
                    "top_classifications",
                    "top_classifications must be an integer in [1, 20]",
                ),
            ],
        )?,
        "shared-involvement.v1" => integer_options(
            params,
            &[("min_groups", "min_groups must be an integer in [2, 100000]")],
        )?,
        "collaboration-network.v1" => integer_options(
            params,
            &[("top_nodes", "top_nodes must be an integer in [1, 50]")],
        )?,
        _ => {}
    }
    Ok(Parameters {
        roles,
        levels: Vec::new(),
    })
}

fn text_parameters(params: &Value) -> Result<Parameters<'_>, AnalysisContractError> {
    let mut roles = params["text_roles"]
        .as_array()
        .ok_or(INVALID)?
        .iter()
        .map(|name| {
            name.as_str()
                .map(trim)
                .filter(|name| !name.is_empty())
                .ok_or(INVALID)
        })
        .collect::<Result<Vec<_>, _>>()?;
    if roles
        .iter()
        .enumerate()
        .any(|(index, role)| roles[..index].contains(role))
        || !integers(
            params,
            &[
                "top_n",
                "min_df",
                "max_edges",
                "min_cooccurrence",
                "top_terms",
                "top_k",
                "max_candidates",
            ],
        )
        || params
            .get("target_id")
            .and_then(Value::as_str)
            .is_some_and(|id| trim(id).is_empty())
    {
        return Err(INVALID);
    }
    for key in ["group_role", "date_role", "id_role", "title_role"] {
        if params.get(key).is_some() {
            let name = role(params, key).ok_or(INVALID)?;
            if roles.contains(&name) {
                if matches!(key, "group_role" | "date_role") {
                    return Err(INVALID);
                }
            } else {
                roles.push(name);
            }
        }
    }
    Ok(Parameters {
        roles,
        levels: Vec::new(),
    })
}

pub(crate) fn describe<'a>(
    id: &str,
    params: &'a Value,
    runtime: bool,
) -> Result<Parameters<'a>, AnalysisContractError> {
    if registry::text(id).is_some() {
        return text_parameters(params);
    }
    if let Some(definition) = registry::portfolio(id) {
        let roles = definition
            .role_parameters()
            .iter()
            .filter(|key| params.get(**key).is_some())
            .map(|key| role(params, key).ok_or(INVALID))
            .collect::<Result<Vec<_>, _>>()?;
        if roles
            .iter()
            .enumerate()
            .any(|(index, role)| roles[..index].contains(role))
            || !integers(
                params,
                &[
                    "top_n",
                    "start_year",
                    "end_year",
                    "top_rows",
                    "top_cols",
                    "top_incumbents",
                ],
            )
            || matches!((params["start_year"].as_i64(), params["end_year"].as_i64()),
                (Some(start), Some(end)) if start > end)
        {
            return Err(INVALID);
        }
        let levels = role(params, "classification_role")
            .map(|name| vec![(name, Level::Full)])
            .unwrap_or_default();
        return Ok(Parameters { roles, levels });
    }
    if let Some(definition) = registry::advanced(id) {
        return advanced_parameters(id, params, definition);
    }
    if id == "matrix.v1" {
        return matrix(params, runtime).ok_or(INVALID);
    }
    let keys: &[&str] = match id {
        "ranking.v2" | "composition.v1" => &["role"],
        "growth.v1" | "timeline.v1" => &["date_role", "series_role"],
        "concentration.v1" | "lifecycle.v1" => &["date_role", "category_role"],
        _ => return Err(INVALID),
    };
    let roles = keys
        .iter()
        .map(|key| {
            let error = match (id, *key) {
                ("growth.v1", "date_role") => {
                    AnalysisContractError("date_role must be a non-empty string")
                }
                ("growth.v1", "series_role") => {
                    AnalysisContractError("series_role must be a non-empty string")
                }
                _ => INVALID,
            };
            role(params, key).ok_or(error)
        })
        .collect::<Result<Vec<_>, _>>()?;
    if id == "growth.v1" {
        if roles[0] == roles[1] {
            return Err(AnalysisContractError(
                "date_role and series_role must differ",
            ));
        }
        if !matches!((params["start_year"].as_i64(), params["end_year"].as_i64()),
            (Some(start), Some(end)) if 1800 <= start && start < end && end <= 2199)
        {
            return Err(AnalysisContractError("year range is invalid"));
        }
        if !integers(params, &["top_n"]) {
            return Err(AnalysisContractError(
                "top_n must be an integer from 1 through 20",
            ));
        }
    } else if !integers(
        params,
        &[
            "top_n",
            "start_year",
            "end_year",
            "top_rows",
            "top_cols",
            "top_incumbents",
        ],
    ) {
        return Err(INVALID);
    }
    if matches!(id, "concentration.v1" | "lifecycle.v1") && roles[0] == roles[1] {
        return Err(INVALID);
    }
    if id == "timeline.v1" {
        let start = params["start_year"].as_i64();
        let end = params["end_year"].as_i64();
        if start.is_some() != end.is_some()
            || start.zip(end).is_some_and(|(a, b)| a > b)
            || params["series_order"].as_array().is_some_and(|labels| {
                labels
                    .iter()
                    .any(|label| label.as_str().is_none_or(|text| trim(text).is_empty()))
            })
        {
            return Err(INVALID);
        }
    }
    if matches!(id, "ranking.v2" | "composition.v1" | "timeline.v1") {
        if params["measure"].as_str().unwrap_or("count") == "count" {
            if !params["measure_role"].is_null()
                || (id == "ranking.v2" && params.get("measure_role").is_some())
            {
                return Err(INVALID);
            }
        } else if role(params, "measure_role").is_none() {
            return Err(INVALID);
        }
    }
    Ok(Parameters {
        roles,
        levels: Vec::new(),
    })
}
