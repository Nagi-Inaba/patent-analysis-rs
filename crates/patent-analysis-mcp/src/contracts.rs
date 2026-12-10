use patent_analysis_core::{canonical_v2, python_casefold};
use serde_json::{Map, Value, json};

pub const MAX_STDIO_MESSAGE_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_RESPONSE_BYTES: usize = 256 * 1024;
const MAX_ARGUMENT_BYTES: usize = 1024 * 1024;
const MAX_RESULT_BYTES: usize = MAX_RESPONSE_BYTES - 16 * 1024;
const FORBIDDEN: &[&str] = &[
    "raw_rows",
    "source_fields",
    "traceback",
    "stderr",
    "environment",
    "secrets",
    "absolute_path",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolError {
    Input,
    InputTooLarge,
    Schema,
    Analysis,
    ResponseTooLarge,
    Renderer,
    Conflict,
    Internal,
}

impl ToolError {
    fn details(self) -> (&'static str, &'static str) {
        match self {
            Self::Input => ("input.invalid", "Tool input is invalid"),
            Self::InputTooLarge => ("input.too_large", "Tool input is too large"),
            Self::Schema => ("schema.unknown", "Public schema is unavailable"),
            Self::Analysis => ("analysis.unknown", "Analysis is unavailable"),
            Self::ResponseTooLarge => ("response.too_large", "Tool response is too large"),
            Self::Renderer => (
                "renderer.unavailable",
                "Trusted local renderer is unavailable",
            ),
            Self::Conflict => (
                "output.conflict",
                "Render output conflicts with an existing artifact",
            ),
            Self::Internal => ("internal.failed", "Internal MCP adapter failure"),
        }
    }
}

#[derive(Default)]
struct Budget {
    nodes: usize,
    code_points: usize,
}

impl Budget {
    fn node(&mut self, depth: usize) -> bool {
        self.nodes += 1;
        depth <= 64 && self.nodes <= 250_000
    }

    fn string(&mut self, text: &str) -> bool {
        self.code_points += text.chars().count();
        text.len() <= 512 * 1024 && self.code_points <= 1_000_000
    }

    fn value(&mut self, value: &Value, depth: usize, private: bool) -> bool {
        self.node(depth)
            && match value {
                Value::String(text) => self.string(text),
                Value::Array(items) => {
                    items.len() <= 100_000
                        && items
                            .iter()
                            .all(|item| self.value(item, depth + 1, private))
                }
                Value::Object(entries) => entries.iter().all(|(key, item)| {
                    self.node(depth + 1)
                        && self.string(key)
                        && (!private || !FORBIDDEN.contains(&python_casefold(key).as_str()))
                        && self.value(item, depth + 1, private)
                }),
                _ => true,
            }
    }
}

fn schema_order(value: Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.into_iter().map(schema_order).collect()),
        Value::Object(object) => {
            let mut items: Vec<_> = object.into_iter().collect();
            items.sort_unstable_by(|a, b| a.0.cmp(&b.0));
            Value::Object(
                items
                    .into_iter()
                    .map(|(key, value)| (key, schema_order(value)))
                    .collect(),
            )
        }
        value => value,
    }
}

pub fn arguments(raw: &Value) -> Result<Value, ToolError> {
    if !raw.is_object() || !Budget::default().value(raw, 0, false) {
        return Err(ToolError::Input);
    }
    let bytes = canonical_v2::canonical_bytes(raw).map_err(|_| ToolError::Input)?;
    if bytes.len() > MAX_ARGUMENT_BYTES {
        return Err(ToolError::InputTooLarge);
    }
    canonical_v2::read_canonical_value(&bytes).map_err(|_| ToolError::Input)
}

fn checked_result(value: Value, schema: bool) -> Result<Value, ToolError> {
    if !value.is_object() || !Budget::default().value(&value, 0, true) {
        return Err(ToolError::Internal);
    }
    if schema {
        if value.as_object().map(Map::len) != Some(2)
            || !value["schema_name"].is_string()
            || !value["schema"].is_object()
        {
            return Err(ToolError::Internal);
        }
        let value = schema_order(value);
        let bytes = serde_json::to_vec(&value).map_err(|_| ToolError::Internal)?;
        return (bytes.len() <= MAX_RESULT_BYTES)
            .then_some(value)
            .ok_or(ToolError::ResponseTooLarge);
    }
    let bytes = canonical_v2::canonical_bytes(&value).map_err(|_| ToolError::Internal)?;
    if bytes.len() > MAX_RESULT_BYTES {
        return Err(ToolError::ResponseTooLarge);
    }
    canonical_v2::read_canonical_value(&bytes).map_err(|_| ToolError::Internal)
}

pub fn success(value: Value, schema: bool) -> Result<Value, ToolError> {
    let value = checked_result(value, schema)?;
    let result = json!({
        "content": [{"text": "Structured local result available.", "type": "text"}],
        "isError": false,
        "structuredContent": {"ok": true, "content": value},
    });
    if serde_json::to_vec(&result)
        .map_err(|_| ToolError::Internal)?
        .len()
        > MAX_RESPONSE_BYTES
    {
        return Err(ToolError::ResponseTooLarge);
    }
    Ok(result)
}

pub fn failure(error: ToolError) -> Value {
    let (code, text) = error.details();
    json!({
        "content": [{"text": text, "type": "text"}],
        "isError": true,
        "structuredContent": {"ok": false, "error": {"code": code, "message": text}},
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn response_keys_numbers_and_limits_follow_the_closed_contract() {
        for key in [
            "RAW_ROWS",
            "source_fields",
            "Traceback",
            "stderr",
            "environment",
            "ſecrets",
            "absolute_path",
        ] {
            let response = json!({"data": [{(key): "private"}]});
            assert_eq!(success(response, false), Err(ToolError::Internal));
        }
        let large = 9_007_199_254_740_992_u64;
        let schema = json!({"schema_name": "example.schema.json", "schema": {"maximum": large}});
        assert_eq!(success(schema.clone(), false), Err(ToolError::Internal));
        assert_eq!(
            success(schema, true).unwrap()["structuredContent"]["content"]["schema"]["maximum"],
            large
        );
        assert_eq!(
            success(json!({"text": "x".repeat(MAX_RESULT_BYTES)}), false),
            Err(ToolError::ResponseTooLarge)
        );
        assert_eq!(
            arguments(
                &json!({"a": "x".repeat(500_000), "b": "x".repeat(500_000), "c": "x".repeat(50_000)})
            ),
            Err(ToolError::Input)
        );
    }
}
