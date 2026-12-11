use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};

use crate::analyses::aggregation::sum;
use crate::contracts::schemas::named_valid;

use super::RenderError;
use super::resources::Family;
use super::{canonical, hash};

pub(super) struct Built {
    pub model: Value,
    pub family: Family,
    pub mark: &'static str,
    pub renderer_kind: &'static str,
}

fn balanced(population: &Value) -> bool {
    let input = population["input_rows"].as_f64();
    let analyzed = population["analyzed_rows"].as_f64();
    let excluded = population["excluded_rows"].as_f64();
    matches!((input, analyzed, excluded), (Some(i), Some(a), Some(e)) if i == a + e)
}

fn strict_balance(population: &Value) -> bool {
    let input = population["input_rows"].as_u64();
    let analyzed = population["analyzed_rows"].as_u64();
    let excluded = population["excluded_rows"].as_u64();
    matches!((input, analyzed, excluded), (Some(i), Some(a), Some(e)) if a.checked_add(e) == Some(i))
}

pub(super) fn compatible(result: &Value, variant: &str, schema: &str) -> Result<(), RenderError> {
    if result["result_variant"] != variant
        || !named_valid("analysis-result-v2.schema.json", result)
        || !named_valid(&format!("{schema}.schema.json"), &result["data"])
        || !balanced(&result["population"])
        || !super::canonical_values(result)
    {
        return Err(RenderError::Invalid);
    }
    if let Some(selection) = result.get("family_selection") {
        let rows = |name: &str| selection[name].as_f64().unwrap_or(f64::NAN);
        let representatives = rows("representative_rows");
        let matched = rows("matched_rows");
        let collapsed = rows("collapsed_rows");
        let unidentified = rows("unidentified_rows");
        let count = |name: &str| result["population"][name].as_f64().unwrap_or(f64::NAN);
        if !(result["data"]["population"]["input_rows"].as_f64() == Some(representatives)
            && matched <= count("input_rows")
            && matched == representatives + collapsed
            && count("analyzed_rows") <= representatives
            && unidentified <= representatives
            && (collapsed == 0.0 || unidentified < representatives))
        {
            return Err(RenderError::Invalid);
        }
    }
    Ok(())
}

fn array(value: &Value) -> Result<&[Value], RenderError> {
    value
        .as_array()
        .map(Vec::as_slice)
        .ok_or(RenderError::Invalid)
}

fn unique_labels(items: &[Value], check_other: bool) -> bool {
    let mut labels = HashSet::new();
    items.iter().enumerate().all(|(index, item)| {
        item["label"]
            .as_str()
            .is_some_and(|label| !label.is_empty() && labels.insert(label))
            && (!check_other || item["is_other"] != true || index + 1 == items.len())
    })
}

pub(super) fn warnings(result: &Value) -> Vec<String> {
    result["warnings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|warning| {
            if let Some(text) = warning.as_str() {
                return Some(text.to_owned());
            }
            let years = warning["affected_years"]
                .as_array()?
                .iter()
                .filter_map(Value::as_u64)
                .map(|year| year.to_string())
                .collect::<Vec<_>>()
                .join(", ");
            Some(format!("公開遅延の影響を受ける年: {years}"))
        })
        .collect()
}

fn model(result: &Value, title: &str, chart_type: &str, mark: &str) -> Value {
    json!({
        "chart_model_contract_version": "1.0.0",
        "chart_type": chart_type,
        "mark": mark,
        "analysis_result_sha256": hash(&canonical(result)),
        "title": title,
        "population": result["population"],
        "warnings": warnings(result),
    })
}

fn categorical(
    result: &Value,
    id: &str,
    variant: &str,
    mark: Option<&str>,
) -> Result<Built, RenderError> {
    let (schema, title) = match (id, variant) {
        ("timeline.v1", "series") => ("timeline-result-v1", "年次推移"),
        ("growth.v1", "series") => ("growth-result-v1", "増減率"),
        ("concentration.v1", "series") => ("concentration-result-v1", "HHI集中度推移"),
        ("composition.v1", "composition") => ("composition-result-v1", "構成比"),
        _ => return Err(RenderError::Invalid),
    };
    let (mark, chart_type, renderer_kind) = match (variant, mark) {
        ("series", None | Some("series-line-svg.v1")) => {
            ("series-line-svg.v1", "series.line", "series.line.svg")
        }
        ("series", Some("series-stacked-bar-svg.v1")) if id == "timeline.v1" => (
            "series-stacked-bar-svg.v1",
            "series.stacked-bar",
            "series.stacked-bar.svg",
        ),
        ("composition", None | Some("composition-bar-svg.v1")) => (
            "composition-bar-svg.v1",
            "composition.bar",
            "composition.bar.svg",
        ),
        ("composition", Some("composition-pie-svg.v1")) => (
            "composition-pie-svg.v1",
            "composition.pie",
            "composition.pie.svg",
        ),
        _ => return Err(RenderError::Invalid),
    };
    compatible(result, variant, schema)?;
    if !strict_balance(&result["population"]) {
        return Err(RenderError::Invalid);
    }
    let data = &result["data"];
    let mut model = model(result, title, chart_type, mark);
    model["measure"] = data["measure"].clone();
    if variant == "series" {
        let series = array(&data["series"])?;
        let x = array(&data["x"])?;
        if !unique_labels(series, true)
            || series.iter().any(|item| {
                item["values"].as_array().map(Vec::len) != Some(x.len())
                    || item["row_counts"].as_array().map(Vec::len) != Some(x.len())
            })
        {
            return Err(RenderError::Invalid);
        }
        model["x"] = data["x"].clone();
        model["series"] = series
            .iter()
            .map(|item| {
                json!({
                    "label": item["label"],
                    "values": item["values"],
                    "row_counts": item["row_counts"],
                    "is_other": item["is_other"],
                })
            })
            .collect();
    } else {
        let items = array(&data["items"])?;
        if !unique_labels(items, true) {
            return Err(RenderError::Invalid);
        }
        let values: Vec<_> = items
            .iter()
            .map(|item| item["value"].as_f64().ok_or(RenderError::Invalid))
            .collect::<Result<_, _>>()?;
        let by_value = matches!(data["measure"]["mode"].as_str(), Some("count" | "sum"))
            && values.iter().all(|value| *value >= 0.0);
        let counts: Vec<_> = items
            .iter()
            .map(|item| {
                item["row_count"]
                    .as_u64()
                    .filter(|n| *n > 0)
                    .map(|n| n as f64)
                    .ok_or(RenderError::Invalid)
            })
            .collect::<Result<_, _>>()?;
        let weights = if by_value { values } else { counts };
        let basis = if by_value { "value" } else { "row_count" };
        let total = sum(weights.iter().copied());
        if items.iter().zip(weights).any(|(item, weight)| {
            let expected = if total > 0.0 { weight / total } else { 0.0 };
            item["share_basis"] != basis
                || !item["share"]
                    .as_f64()
                    .is_some_and(|share| (share - expected).abs() <= 1e-12)
        }) {
            return Err(RenderError::Invalid);
        }
        model["items"] = data["items"].clone();
    }
    if !named_valid("categorical-chart-model-v1.schema.json", &model) {
        return Err(RenderError::Invalid);
    }
    Ok(Built {
        model,
        family: Family::Categorical,
        mark,
        renderer_kind,
    })
}

fn categories(axis: &Value, symbol: &str) -> Result<Value, RenderError> {
    Ok(array(&axis["categories"])?
        .iter()
        .enumerate()
        .map(|(index, item)| {
            json!({
                "id": format!("{symbol}:{index}"),
                "index": index,
                "label": item["label"],
                "count": item["count"],
                "is_other": item["is_other"],
            })
        })
        .collect())
}

fn matrix(
    result: &Value,
    mark: Option<&str>,
    value_labels: Option<&str>,
) -> Result<Built, RenderError> {
    let (mark, chart_type, renderer_kind) = match mark {
        None | Some("matrix-bubble-svg.v1") => {
            ("matrix-bubble-svg.v1", "matrix.bubble", "matrix.bubble.svg")
        }
        Some("matrix-heatmap-svg.v1") if value_labels.is_none() => (
            "matrix-heatmap-svg.v1",
            "matrix.heatmap",
            "matrix.heatmap.svg",
        ),
        _ => return Err(RenderError::Invalid),
    };
    compatible(result, "matrix", "matrix-result-v1")?;
    let data = &result["data"];
    let x = &data["x_axis"];
    let y = &data["y_axis"];
    let x_role = x["role"].as_str().ok_or(RenderError::Invalid)?;
    let y_role = y["role"].as_str().ok_or(RenderError::Invalid)?;
    let title = format!("{x_role} × {y_role}");
    let mut model = model(result, &title, chart_type, mark);
    model["x_axis"] = json!({"role": x_role, "categories": categories(x, "x")?});
    model["y_axis"] = json!({"role": y_role, "categories": categories(y, "y")?});
    let pie = data.get("pie").filter(|pie| !pie.is_null());
    let mut pie_index = HashMap::new();
    if let Some(pie) = pie {
        for (index, category) in array(&pie["categories"])?.iter().enumerate() {
            let label = category["label"].as_str().ok_or(RenderError::Invalid)?;
            if pie_index.insert(label, index).is_some() {
                return Err(RenderError::Invalid);
            }
        }
        model["pie"] = json!({"role": pie["role"], "categories": categories(pie, "p")?});
    }
    let mut cells = Vec::new();
    for cell in array(&data["cells"])? {
        let mut projected = json!({
            "x_index": cell["x_index"], "y_index": cell["y_index"],
            "x_label": cell["x_label"], "y_label": cell["y_label"],
            "value": cell["value"], "row_count": cell["row_count"],
        });
        match (pie.is_some(), cell.get("slices")) {
            (false, None) => {}
            (true, Some(slices)) => {
                let slices = array(slices)?;
                if !unique_labels(slices, false) {
                    return Err(RenderError::Invalid);
                }
                projected["slices"] = slices
                    .iter()
                    .map(|slice| {
                        let label = slice["label"].as_str().ok_or(RenderError::Invalid)?;
                        let index = pie_index.get(label).ok_or(RenderError::Invalid)?;
                        Ok(json!({"index": index, "label": label, "count": slice["count"]}))
                    })
                    .collect::<Result<Vec<_>, _>>()?
                    .into();
            }
            _ => return Err(RenderError::Invalid),
        }
        cells.push(projected);
    }
    model["cells"] = cells.into();
    if !named_valid("matrix-chart-model-v1.schema.json", &model) {
        return Err(RenderError::Invalid);
    }
    Ok(Built {
        model,
        family: Family::Matrix,
        mark,
        renderer_kind,
    })
}

fn points(result: &Value, id: &str, requested: Option<&str>) -> Result<Built, RenderError> {
    let mark = "points-bubble-svg.v1";
    if id != "lifecycle.v1" || requested.is_some_and(|requested| requested != mark) {
        return Err(RenderError::Invalid);
    }
    compatible(result, "points", "lifecycle-result-v1")?;
    let data = &result["data"];
    if !unique_labels(array(&data["points"])?, false) {
        return Err(RenderError::Invalid);
    }
    let mut model = model(result, "技術ライフサイクル", "points.bubble", mark);
    model["x_axis"] = json!({"label": "ピーク年", "value_kind": "year"});
    model["y_axis"] = json!({"label": "CAGR（%）", "value_kind": "number"});
    model["size_axis"] = json!({"label": "総件数", "value_kind": "count"});
    model["points"] = data["points"].clone();
    if !named_valid("points-chart-model-v1.schema.json", &model) {
        return Err(RenderError::Invalid);
    }
    Ok(Built {
        model,
        family: Family::Points,
        mark,
        renderer_kind: "points.bubble.svg",
    })
}

pub(super) fn build(
    result: &Value,
    id: &str,
    variant: &str,
    mark: Option<&str>,
    overlay: Option<&Value>,
    value_labels: Option<&str>,
) -> Result<Built, RenderError> {
    if id == "matrix.v1" && variant == "matrix" {
        if overlay.is_some() {
            return Err(RenderError::Invalid);
        }
        return matrix(result, mark, value_labels);
    }
    if value_labels.is_some() {
        return Err(RenderError::Invalid);
    }
    if matches!(variant, "series" | "composition" | "points") {
        if overlay.is_some() {
            return Err(RenderError::Invalid);
        }
        return if variant == "points" {
            points(result, id, mark)
        } else {
            categorical(result, id, variant, mark)
        };
    }
    if !matches!(mark, None | Some("ranking-svg.v1")) {
        return Err(RenderError::Invalid);
    }
    Ok(Built {
        model: super::ranking::build(result, overlay)?,
        family: Family::Ranking,
        mark: "ranking-svg.v1",
        renderer_kind: "ranking.horizontal_bar.svg",
    })
}
