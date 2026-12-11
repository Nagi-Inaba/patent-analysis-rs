//! Closed, presentation-only projections for the twenty advanced marks.
use super::{RenderError, canonical, hash};
use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::Zero;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use unicode_normalization::UnicodeNormalization;

#[path = "inventor_projection.rs"]
mod inventor;
#[path = "advanced_legacy.rs"]
mod legacy;
#[path = "inventor_mds.rs"]
mod mds;
#[path = "inventor_mobility.rs"]
mod mobility;
#[cfg(test)]
#[path = "advanced_oracles.rs"]
mod oracles;
#[path = "inventor_tracking.rs"]
mod tracking;
type R<T> = Result<T, RenderError>;
fn require(test: bool) -> R<()> {
    if test {
        Ok(())
    } else {
        Err(RenderError::Invalid)
    }
}
fn arr(v: &Value) -> R<&[Value]> {
    v.as_array().map(Vec::as_slice).ok_or(RenderError::Invalid)
}
fn s(v: &Value) -> R<&str> {
    v.as_str().ok_or(RenderError::Invalid)
}
fn i(v: &Value) -> R<i64> {
    if let Some(value) = v.as_i64() {
        return Ok(value);
    }
    let value = n(v)?;
    require(value.fract() == 0.0 && value.abs() <= 9_007_199_254_740_991.0)?;
    Ok(value as i64)
}
fn strict_i(v: &Value) -> R<i64> {
    v.as_i64().ok_or(RenderError::Invalid)
}
fn equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(_), Value::Number(_)) => a.as_f64() == b.as_f64(),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| equal(a, b))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len() && a.iter().all(|(k, v)| b.get(k).is_some_and(|w| equal(v, w)))
        }
        _ => a == b,
    }
}
fn n(v: &Value) -> R<f64> {
    v.as_f64()
        .filter(|v| v.is_finite())
        .ok_or(RenderError::Invalid)
}
fn strings(v: &Value) -> R<Vec<String>> {
    arr(v)?.iter().map(|v| Ok(s(v)?.to_owned())).collect()
}
fn unique<T: Ord + Clone>(v: &[T]) -> bool {
    v.iter().cloned().collect::<BTreeSet<_>>().len() == v.len()
}
fn index(v: &[String]) -> R<BTreeMap<String, usize>> {
    require(unique(v))?;
    Ok(v.iter().enumerate().map(|(i, s)| (s.clone(), i)).collect())
}
fn rounded(v: f64) -> R<f64> {
    crate::inventor::numeric::round_float(v).map_err(|_| RenderError::Invalid)
}
fn number(v: &BigRational) -> R<f64> {
    crate::inventor::numeric::round_ratio(v).map_err(|_| RenderError::Invalid)
}
fn sum(v: impl IntoIterator<Item = f64>) -> R<f64> {
    crate::inventor::numeric::fsum(v).map_err(|_| RenderError::Invalid)
}
fn exact(v: &Value) -> R<BigRational> {
    require(v.as_object().is_some_and(|o| {
        o.len() == 3
            && o.contains_key("value")
            && o.contains_key("numerator")
            && o.contains_key("denominator")
    }))?;
    let ns = s(&v["numerator"])?;
    let ds = s(&v["denominator"])?;
    let numerator = ns.parse::<BigInt>().map_err(|_| RenderError::Invalid)?;
    let denominator = ds.parse::<BigInt>().map_err(|_| RenderError::Invalid)?;
    require(
        numerator.to_string() == ns
            && denominator.to_string() == ds
            && numerator >= BigInt::zero()
            && denominator > BigInt::zero(),
    )?;
    let value = BigRational::new(numerator, denominator);
    require(n(&v["value"])? == number(&value)?)?;
    Ok(value)
}
fn token(key: &Value) -> R<String> {
    let a = arr(key)?;
    require(a.len() == 2 && a.iter().all(Value::is_string))?;
    String::from_utf8(canonical(key)).map_err(|_| RenderError::Invalid)
}
fn view(token: &str) -> String {
    format!("view:{}", hash(token.as_bytes()))
}
fn label(value: &str) -> R<String> {
    require(super::text::safe(value))?;
    let normalized: String = value.nfc().collect();
    let mut output = String::new();
    for (idx, cluster) in super::text::clusters(&normalized).into_iter().enumerate() {
        if idx == 27 || output.len() + cluster.len() > 240 {
            return Ok(if output.is_empty() {
                "（表示ラベル省略）".to_owned()
            } else {
                output + "…"
            });
        }
        output.push_str(cluster);
    }
    Ok(output)
}
fn people(rows: &[Value]) -> R<BTreeMap<String, &Value>> {
    let mut result = BTreeMap::new();
    for row in rows {
        let t = s(&row["person_token"])?;
        require(t == token(&row["person_key"])?)?;
        require(result.insert(t.to_owned(), row).is_none())?;
    }
    Ok(result)
}
fn calendar(rows: &Value) -> R<Vec<i64>> {
    let years = arr(rows)?
        .iter()
        .map(|v| strict_i(&v["year"]))
        .collect::<R<Vec<_>>>()?;
    require(years.len() <= 30 && years.windows(2).all(|v| v[1] == v[0] + 1))?;
    Ok(years)
}
fn truth(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
        Value::Number(n) => n.as_f64() != Some(0.0),
    }
}
fn python(v: &Value) -> String {
    if v.is_null() {
        "None".to_owned()
    } else if let Some(t) = v.as_str() {
        t.to_owned()
    } else {
        String::from_utf8(canonical(v)).unwrap_or_default()
    }
}

fn definition(id: &str) -> Option<(&'static str, &'static str, &'static str)> {
    Some(match id {
        "growth-quadrant.v1" => ("長期・短期成長四象限", "quadrant", "quadrant"),
        "entry-exit.v1" => ("初回・最終観測年", "scatter", "points"),
        "citation.v1" => ("レコード別被引用マップ", "scatter", "points"),
        "matrix-composition.v1" => ("選択セルの構成内訳", "bars", "composition"),
        "new-entrants.v1" => ("母集団内の新規参入者と分類", "heatmap", "matrix"),
        "compara.v1" => ("グループ間の件数差分", "heatmap", "matrix"),
        "cooccurrence.v1" => ("分類の共起件数", "heatmap", "matrix"),
        "collaboration-network.v1" => ("共同関係ネットワーク", "network", "network"),
        "uniqueness.v1" => ("グループ別の固有項目", "bars", "grouped-metrics"),
        "shared-involvement.v1" => ("グループ別の共有項目と関与", "bars", "grouped-metrics"),
        "inventor-tracking.v1" => ("発明者・共発明クラスタの年次追跡", "tracking", "network"),
        "inventor-network.v1" => ("共発明ネットワーク", "inventor-network", "network"),
        "inventor-ego-network.v1" => ("発明者中心の関係マップ", "inventor-network", "network"),
        "inventor-technology.v1" => ("発明者×技術分野", "inventor-heatmap", "matrix"),
        "inventor-activity.v1" => ("発明者の活動履歴", "inventor-timeline", "network"),
        "inventor-cluster-flow.v1" => ("協働グループの変遷", "inventor-alluvial", "network"),
        "inventor-similarity.v1" => ("発明者の技術類似度", "inventor-scatter", "points"),
        "inventor-impact.v1" => ("発明者の活動量と引用指標", "inventor-scatter", "points"),
        "inventor-mobility.v1" => ("発明者と企業の関係変化", "inventor-timeline", "network"),
        "inventor-mobility-flow.v1" => ("企業間の観測・移動フロー", "inventor-network", "network"),
        _ => return None,
    })
}
fn valid(name: &str, v: &Value) -> bool {
    crate::contracts::schemas::named_valid(name, v)
}
pub(super) fn build(result: &Value, id: &str, mark: &str) -> R<Value> {
    let (title, kind, variant) = definition(id).ok_or(RenderError::Invalid)?;
    let stem = id.strip_suffix(".v1").ok_or(RenderError::Invalid)?;
    require(
        mark == format!("{stem}-svg.v1")
            && result["analysis_id"] == id
            && result["result_variant"] == variant
            && result["algorithm_version"] == "1.0.0",
    )?;
    require(super::canonical_values(result))?;
    let result_schema = format!("{stem}-result-v1.schema.json");
    let native = kind.starts_with("inventor-");
    require(
        valid("analysis-result-v2.schema.json", result)
            && if native {
                crate::contracts::native_schema::valid(&result_schema, &result["data"])
            } else {
                valid(&result_schema, &result["data"])
            },
    )?;
    let data = &result["data"];
    let outer = &result["population"];
    require(
        data["analysis_id"] == id
            && i(&outer["input_rows"])?
                == i(&outer["analyzed_rows"])? + i(&outer["excluded_rows"])?,
    )?;
    if let Some(selection) = result.get("family_selection") {
        let representatives = n(&selection["representative_rows"])?;
        let matched = n(&selection["matched_rows"])?;
        let collapsed = n(&selection["collapsed_rows"])?;
        let unidentified = n(&selection["unidentified_rows"])?;
        require(
            n(&data["population"]["input_rows"])? == representatives
                && matched <= n(&outer["input_rows"])?
                && matched == representatives + collapsed
                && n(&outer["analyzed_rows"])? <= representatives
                && unidentified <= representatives
                && (collapsed == 0.0 || unidentified < representatives),
        )?;
    }
    if native {
        let c = &data["input_coverage"];
        require(
            equal(&c["included_rows"], &outer["analyzed_rows"])
                && equal(&c["input_rows"], &outer["input_rows"])
                && equal(&c["filtered_rows"], &outer["excluded_rows"]),
        )?;
    } else {
        let p = &data["population"];
        require(
            equal(&p["visible_rows"], &outer["analyzed_rows"])
                && i(&p["input_rows"])? <= i(&outer["input_rows"])?
                && i(&p["input_rows"])? == i(&p["visible_rows"])? + i(&p["excluded_rows"])?,
        )?;
    }
    let projection = if native {
        inventor::project(id, data)?
    } else if id == "inventor-tracking.v1" {
        tracking::project(data)?
    } else {
        legacy::project(id, data)?
    };
    require(
        projection["kind"] == kind && valid("advanced-projection-v1.schema.json", &projection),
    )?;
    if native {
        inventor::validate(id, &projection)?;
    }
    let model = json!({"chart_model_contract_version":"1.0.0","chart_type":"advanced.svg","analysis_id":id,"mark":mark,"title":title,"analysis_result_sha256":hash(&canonical(result)),"projection":projection,"population":outer,"warnings":super::models::warnings(result)});
    require(valid("advanced-chart-model-v1.schema.json", &model))?;
    let mut stack = vec![&model];
    let mut count = 0;
    while let Some(value) = stack.pop() {
        match value {
            Value::String(t) => {
                require(super::text::safe(t) && t.nfc().eq(t.chars()))?;
                count += super::text::graphemes(t);
                require(count <= 20_000)?;
            }
            Value::Array(a) => stack.extend(a),
            Value::Object(o) => stack.extend(o.values()),
            _ => {}
        }
    }
    require(canonical(&model).len() <= 256 * 1024)?;
    Ok(model)
}
