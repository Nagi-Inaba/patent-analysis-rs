use serde_json::{Value, json};

use crate::{
    canonical_v2::{self, PlanBound},
    unicode16::trim,
};

use super::schemas;

pub struct PlanError {
    pub code: &'static str,
    pub message: String,
    pub details: Value,
}

impl PlanError {
    fn new(message: &str) -> Self {
        Self {
            code: "contract.invalid",
            message: message.to_owned(),
            details: json!({}),
        }
    }
}

pub fn describe_contract() -> Value {
    serde_json::from_str(include_str!("../../../../resources/contract.json"))
        .expect("embedded contract is valid JSON")
}

pub fn describe_capabilities() -> Value {
    serde_json::from_str(include_str!("../../../../resources/capabilities.json"))
        .expect("embedded capabilities are valid JSON")
}

fn render_marks(analysis: &str) -> Option<&'static [&'static str]> {
    Some(match analysis {
        "ranking" => &["bar"],
        "timeline" => &["line", "area"],
        "matrix" => &["bubble", "heatmap", "scatter", "matrix_pie_glyph"],
        "compara" | "cooccurrence" => &["heatmap"],
        "composition" => &["donut", "pie", "treemap"],
        "growth" => &["bar", "quadrant"],
        "entry_exit" | "citation" | "lifecycle" => &["bubble"],
        "concentration" => &["line"],
        "network" => &["network"],
        _ => return None,
    })
}

pub fn validate_plan(raw: &[u8]) -> Result<(), PlanError> {
    let (plan, bound) = canonical_v2::parse_plan(raw).map_err(|_| PlanError {
        code: "input.invalid",
        message: "OperationPlan input could not be read or parsed".to_owned(),
        details: json!({}),
    })?;
    match bound {
        Some(PlanBound::Depth) => {
            return Err(PlanError {
                details: json!({"limit": 64}),
                ..PlanError::new("operation plan is nested too deeply")
            });
        }
        Some(PlanBound::NonFinite) => {
            return Err(PlanError::new(
                "operation plan contains a non-finite number",
            ));
        }
        None => {}
    }
    if !plan.is_object() {
        return Err(PlanError::new("operation plan must be an object"));
    }
    if plan["intent"]
        .as_str()
        .is_some_and(|value| trim(value).is_empty())
    {
        return Err(PlanError::new("operation plan intent is required"));
    }
    let contract = describe_contract();
    if let Some(operations) = plan["operations"].as_array() {
        for (index, operation) in operations.iter().enumerate() {
            if operation["type"].is_string()
                && !contract["operations"]
                    .as_array()
                    .unwrap()
                    .contains(&operation["type"])
            {
                return Err(PlanError {
                    code: "operation.unknown",
                    message: "unknown operation".to_owned(),
                    details: json!({"operation_index": index}),
                });
            }
        }
    }
    if !schemas::named_valid("operation.schema.json", &plan) {
        return Err(PlanError::new("operation plan violates the schema"));
    }
    let operations = plan["operations"].as_array().unwrap();
    let mut analyses = operations
        .iter()
        .filter(|op| op["type"] == "create_analysis");
    let analysis = analyses
        .next()
        .and_then(|op| op["params"]["analysis_type"].as_str())
        .unwrap_or("ranking");
    if analyses.next().is_some() {
        return Err(PlanError::new(
            "operation plan cannot include multiple create_analysis operations",
        ));
    }
    let mut renders = operations
        .iter()
        .filter(|op| op["type"] == "set_render_mode");
    let render = renders.next().and_then(|op| op["params"]["mark"].as_str());
    if renders.next().is_some() {
        return Err(PlanError::new(
            "operation plan cannot include multiple set_render_mode operations",
        ));
    }
    if let Some(mark) = render
        && render_marks(analysis).is_some_and(|supported| !supported.contains(&mark))
    {
        return Err(PlanError {
            code: "operation.incompatible_render",
            message: format!("{mark} is not supported for {analysis}"),
            details: json!({"analysis_type": analysis, "mark": mark}),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_duplicates_replace_nonfinite_and_overdeep_values() {
        let raw = br#"{"intent":1e999,"intent":"","operations":[]}"#;
        assert_eq!(
            validate_plan(raw).unwrap_err().message,
            "operation plan intent is required"
        );

        let deep = "[".repeat(66) + &"]".repeat(66);
        let raw = format!(r#"{{"extra":{deep},"extra":null,"intent":""}}"#);
        assert_eq!(
            validate_plan(raw.as_bytes()).unwrap_err().message,
            "operation plan intent is required"
        );
        let raw = format!(r#"{{"extra":{deep},"last":1e999}}"#);
        assert_eq!(
            validate_plan(raw.as_bytes()).unwrap_err().message,
            "operation plan contains a non-finite number"
        );
        let raw = format!(r#"{{"first":1e999,"extra":{deep}}}"#);
        assert_eq!(
            validate_plan(raw.as_bytes()).unwrap_err().message,
            "operation plan is nested too deeply"
        );
    }
}
