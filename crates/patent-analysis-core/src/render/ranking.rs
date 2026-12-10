use std::collections::HashSet;

use serde_json::{Value, json};

use crate::contracts::schemas::named_valid;

use super::text::{clusters, graphemes, safe};
use super::{RenderError, canonical, hash, models};

const PRIVATE_SCHEMAS: &[(&str, &str)] = &[
    (
        "chart-model",
        include_str!("../../../../resources/schemas/chart-model.schema.json"),
    ),
    (
        "label-overlay-pack",
        include_str!("../../../../resources/schemas/label-overlay-pack.schema.json"),
    ),
    (
        "render-spec",
        include_str!("../../../../resources/schemas/render-spec.schema.json"),
    ),
];

pub(super) fn schema_valid(name: &str, value: &Value) -> bool {
    let Some((_, raw)) = PRIVATE_SCHEMAS.iter().find(|(key, _)| *key == name) else {
        return false;
    };
    let schema: Value = serde_json::from_str(raw).expect("embedded render schema JSON");
    jsonschema::draft202012::new(&schema).is_ok_and(|validator| validator.is_valid(value))
}

fn count(value: &Value, min: usize, max: usize) -> bool {
    value
        .as_str()
        .is_some_and(|text| (min..=max).contains(&graphemes(text)))
}

fn description(value: &Value) -> bool {
    value.is_null() || count(value, 0, 256)
}

fn hex(value: &Value) -> bool {
    value.as_str().is_some_and(|text| {
        text.len() == 64
            && text
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

fn result(document: &Value) -> Result<(&Value, String), RenderError> {
    if document["analysis_id"] == "ranking.v2" {
        models::compatible(document, "ranking", "ranking-result-v2")?;
        let ranking = &document["data"];
        if document["algorithm_version"] != "1.0.0"
            || ranking["population"]["input_rows"].as_f64()
                != document["population"]["analyzed_rows"].as_f64()
        {
            return Err(RenderError::Invalid);
        }
        return Ok((ranking, hash(&canonical(document))));
    }
    let receipt = &document["receipt"];
    if document.as_object().map(serde_json::Map::len) != Some(4)
        || document["analysis_contract_version"] != "1.0.0"
        || document["ok"] != true
        || !document
            .as_object()
            .is_some_and(|entries| entries.contains_key("result"))
        || receipt.as_object().map(serde_json::Map::len) != Some(5)
        || receipt["algorithm_id"] != "ranking.v1"
        || receipt["package_version"] != env!("CARGO_PKG_VERSION")
        || !["input_sha256", "spec_sha256", "result_sha256"]
            .iter()
            .all(|key| hex(&receipt[key]))
    {
        return Err(RenderError::Invalid);
    }
    let ranking = &document["result"];
    let digest = hash(&canonical(ranking));
    if receipt["result_sha256"] != digest {
        return Err(RenderError::Invalid);
    }
    Ok((ranking, digest))
}

fn overlay_binding(overlay: &Value, ranking: &Value, digest: &str) -> Result<(), RenderError> {
    if !schema_valid("label-overlay-pack", overlay)
        || !super::canonical_values(overlay)
        || overlay["analysis_result_sha256"] != digest
        || overlay["dimension"]["source_label"] != ranking["dimension"]
        || !count(&overlay["dimension"]["source_label"], 1, 256)
        || !count(&overlay["dimension"]["display_label"], 1, 256)
        || !description(&overlay["dimension"]["description"])
    {
        return Err(RenderError::Invalid);
    }
    let result_rows = ranking["rows"].as_array().ok_or(RenderError::Invalid)?;
    let overlay_rows = overlay["rows"].as_array().ok_or(RenderError::Invalid)?;
    if overlay_rows.len() != result_rows.len() {
        return Err(RenderError::Invalid);
    }
    for (index, (row, label)) in result_rows.iter().zip(overlay_rows).enumerate() {
        if label["index"].as_f64() != Some(index as f64)
            || label["row_kind"] != row["row_kind"]
            || label["source_label"] != row["label"]
            || !count(&label["display_label"], 1, 256)
            || !description(&label["description"])
            || !label["evidence_ids"]
                .as_array()
                .is_some_and(|ids| ids.iter().all(|id| count(id, 1, 256)))
        {
            return Err(RenderError::Invalid);
        }
    }
    Ok(())
}

pub(super) fn build(document: &Value, overlay: Option<&Value>) -> Result<Value, RenderError> {
    let (result, digest) = result(document)?;
    if !named_valid("analysis-result.schema.json", result) || !super::canonical_values(result) {
        return Err(RenderError::Invalid);
    }
    let source_rows = result["rows"].as_array().ok_or(RenderError::Invalid)?;
    let warnings = result["warnings"].as_array().ok_or(RenderError::Invalid)?;
    let dimension = result["dimension"].as_str().ok_or(RenderError::Invalid)?;
    if source_rows.len() > 101
        || warnings.len() > 32
        || crate::unicode16::trim(dimension).is_empty()
    {
        return Err(RenderError::Invalid);
    }
    if let Some(overlay) = overlay {
        overlay_binding(overlay, result, &digest)?;
    }
    let label = overlay
        .and_then(|overlay| overlay["dimension"]["display_label"].as_str())
        .unwrap_or(dimension);
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    let mut count_sum = 0.0;
    for (index, row) in source_rows.iter().enumerate() {
        let source_label = row["label"].as_str().ok_or(RenderError::Invalid)?;
        let kind = row["row_kind"].as_str().ok_or(RenderError::Invalid)?;
        if crate::unicode16::trim(source_label).is_empty()
            || !seen.insert((kind, source_label))
            || (kind == "remainder"
                && (source_label != "その他" || index == 0 || index + 1 != source_rows.len()))
        {
            return Err(RenderError::Invalid);
        }
        let row_overlay = overlay.map(|overlay| &overlay["rows"][index]);
        let display = row_overlay
            .and_then(|overlay| overlay["display_label"].as_str())
            .unwrap_or(source_label);
        if !(1..=256).contains(&graphemes(display)) {
            return Err(RenderError::Invalid);
        }
        count_sum += row["count"].as_f64().ok_or(RenderError::Invalid)?;
        rows.push(json!({
            "index": index,
            "row_kind": kind,
            "source_label": source_label,
            "display_label": display,
            "description": row_overlay.map(|overlay| &overlay["description"]),
            "semantic_label": if kind == "dimension_value" { "データ中の分類値" } else { "上位表示外の合計" },
            "value": row["value"],
            "count": row["count"],
            "share": row["share"],
        }));
    }
    let analyzed = result["population"]["analyzed_rows"]
        .as_f64()
        .ok_or(RenderError::Invalid)?;
    if (analyzed == 0.0) != rows.is_empty() || count_sum > analyzed {
        return Err(RenderError::Invalid);
    }
    let title_parts = clusters(label);
    let title = if title_parts.len() + 6 <= 256 {
        format!("{label}のランキング")
    } else {
        format!("{}…のランキング", title_parts[..249].concat())
    };
    let model = json!({
        "chart_model_contract_version": "1.0.0",
        "chart_type": "ranking.horizontal_bar",
        "analysis_result_sha256": digest,
        "label_overlay_sha256": overlay.map(|value| hash(&canonical(value))),
        "title": title,
        "dimension": {
            "source_label": dimension,
            "display_label": label,
            "description": overlay.map(|value| &value["dimension"]["description"]),
        },
        "measure": result["measure"],
        "population": result["population"],
        "rows": rows,
        "warnings": warnings,
    });
    if !schema_valid("chart-model", &model)
        || !count(&model["title"], 1, 256)
        || !count(&model["dimension"]["source_label"], 1, 256)
        || !count(&model["dimension"]["display_label"], 1, 256)
        || (!model["measure"]["column"].is_null() && !count(&model["measure"]["column"], 1, 256))
    {
        return Err(RenderError::Invalid);
    }
    let mut display = vec![
        &model["title"],
        &model["dimension"]["source_label"],
        &model["dimension"]["display_label"],
        &model["dimension"]["description"],
        &model["measure"]["column"],
    ];
    display.extend(warnings);
    for row in model["rows"].as_array().ok_or(RenderError::Invalid)? {
        display.extend([
            &row["source_label"],
            &row["display_label"],
            &row["description"],
            &row["semantic_label"],
        ]);
    }
    let mut total = 0;
    for part in display.into_iter().filter_map(Value::as_str) {
        if !safe(part) || part.chars().count() > 4096 {
            return Err(RenderError::Invalid);
        }
        total += graphemes(part);
        if total > 20_000 {
            return Err(RenderError::Invalid);
        }
    }
    Ok(model)
}
