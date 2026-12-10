//! Evaluate the closed Draft 2020-12 subset used by the embedded inventor schemas.
//! Local references are traversed at validation time so repeated definitions do
//! not expand into separate compiled validators.

use std::collections::HashSet;

use serde_json::Value;

use crate::unicode16::py_isspace;

use super::public_schemas::embedded_schema;

const MAX_DEPTH: usize = 128;
const UNPADDED: &str = r"^\S(?:.*\S)?$";
const ANALYSIS_ID: &str = r"^[a-z][a-z0-9-]*\.v[1-9][0-9]*$";
const HEX_DIGEST: &str = r"^[a-f0-9]{64}$";
const DIGITS: &str = r"^[0-9]+$";
const POSITIVE: &str = r"^[1-9][0-9]*$";
const FULL_DATE: &str = r"^[0-9]{4}-[0-9]{2}-[0-9]{2}$";
const SIDECAR_DATE: &str = r"^[0-9]{4}(-[0-9]{2}(-[0-9]{2})?)?(?![\s\S])";
const SIDECAR_TEXT: &str = r"^[^\u0000-\u001f\ud800-\udfff]+(?![\s\S])";
const TRACKING_CLUSTER: &str = r"^(18|19|20|21)[0-9]{2}:([1-9]|1[0-9]|20)$";

pub(crate) fn valid(name: &str, value: &Value) -> bool {
    let Some(bytes) = embedded_schema(name) else {
        return false;
    };
    let Ok(root) = serde_json::from_str::<Value>(bytes) else {
        return false;
    };
    supported(&root, &root) && evaluate(&root, &root, value, 0)
}

fn reference<'a>(root: &'a Value, reference: &str) -> Option<&'a Value> {
    if !reference.starts_with("#/$defs/") {
        return None;
    }
    root.pointer(&reference[1..])
}

fn strings(value: &Value) -> bool {
    value
        .as_array()
        .is_some_and(|items| items.iter().all(Value::is_string))
}

fn json_type(name: &str) -> bool {
    matches!(
        name,
        "object" | "array" | "string" | "null" | "boolean" | "number" | "integer"
    )
}

fn supported(root: &Value, schema: &Value) -> bool {
    if schema.is_boolean() {
        return true;
    }
    let Some(fields) = schema.as_object() else {
        return false;
    };
    fields.iter().all(|(key, value)| match key.as_str() {
        "$schema" | "$id" | "title" => value.is_string(),
        "default" | "const" => true,
        "$ref" => value
            .as_str()
            .and_then(|path| reference(root, path))
            .is_some(),
        "$defs" | "properties" => value
            .as_object()
            .is_some_and(|fields| fields.values().all(|child| supported(root, child))),
        "additionalProperties" | "propertyNames" | "items" | "not" => supported(root, value),
        "allOf" | "anyOf" | "oneOf" | "prefixItems" => value
            .as_array()
            .is_some_and(|items| items.iter().all(|child| supported(root, child))),
        "dependentRequired" => value
            .as_object()
            .is_some_and(|fields| fields.values().all(strings)),
        "required" => strings(value),
        "uniqueItems" => value.is_boolean(),
        "enum" => value.is_array(),
        "type" => {
            value.as_str().is_some_and(json_type)
                || value.as_array().is_some_and(|items| {
                    items
                        .iter()
                        .all(|kind| kind.as_str().is_some_and(json_type))
                })
        }
        "minLength" | "maxLength" | "minItems" | "maxItems" | "maxProperties" => {
            value.as_u64().is_some()
        }
        "minimum" | "maximum" => value.is_number(),
        "pattern" => value.as_str().is_some_and(|pattern| {
            matches!(
                pattern,
                UNPADDED
                    | ANALYSIS_ID
                    | HEX_DIGEST
                    | DIGITS
                    | POSITIVE
                    | FULL_DATE
                    | SIDECAR_DATE
                    | SIDECAR_TEXT
                    | TRACKING_CLUSTER
            )
        }),
        _ => false,
    })
}

fn equal(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| equal(a, b))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(key, value)| b.get(key).is_some_and(|other| equal(value, other)))
        }
        _ => left == right,
    }
}

fn unique(items: &[Value]) -> bool {
    if items.iter().all(Value::is_string) {
        let mut seen = HashSet::with_capacity(items.len());
        return items.iter().all(|item| seen.insert(item.as_str().unwrap()));
    }
    items
        .iter()
        .enumerate()
        .all(|(index, item)| !items[..index].iter().any(|prior| equal(prior, item)))
}

fn has_type(value: &Value, kind: &str) -> bool {
    match kind {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "null" => value.is_null(),
        "boolean" => value.is_boolean(),
        "number" => value.is_number(),
        "integer" => value.as_f64().is_some_and(|number| number.fract() == 0.0),
        _ => false,
    }
}

fn evaluate(root: &Value, schema: &Value, value: &Value, depth: usize) -> bool {
    if depth >= MAX_DEPTH {
        return false;
    }
    if let Some(boolean) = schema.as_bool() {
        return boolean;
    }
    let next = |child, instance| evaluate(root, child, instance, depth + 1);
    // The embedded schemas have already passed the closed keyword/shape check.
    if let Some(path) = schema["$ref"].as_str()
        && !next(reference(root, path).unwrap(), value)
    {
        return false;
    }
    if let Some(kinds) = schema.get("type") {
        let matches = if let Some(kind) = kinds.as_str() {
            has_type(value, kind)
        } else {
            kinds
                .as_array()
                .unwrap()
                .iter()
                .any(|kind| has_type(value, kind.as_str().unwrap()))
        };
        if !matches {
            return false;
        }
    }
    if schema
        .get("const")
        .is_some_and(|option| !equal(option, value))
        || schema["enum"]
            .as_array()
            .is_some_and(|items| !items.iter().any(|option| equal(option, value)))
        || schema.get("not").is_some_and(|rule| next(rule, value))
    {
        return false;
    }
    for keyword in ["allOf", "anyOf", "oneOf"] {
        if let Some(alternatives) = schema[keyword].as_array() {
            let mut matches = alternatives.iter().filter(|child| next(child, value));
            let valid = match keyword {
                "allOf" => matches.count() == alternatives.len(),
                "anyOf" => matches.next().is_some(),
                "oneOf" => matches.next().is_some() && matches.next().is_none(),
                _ => unreachable!(),
            };
            if !valid {
                return false;
            }
        }
    }
    match value {
        Value::Object(map) => {
            if schema["maxProperties"]
                .as_u64()
                .is_some_and(|max| map.len() as u64 > max)
                || schema["required"].as_array().is_some_and(|keys| {
                    keys.iter()
                        .any(|key| !map.contains_key(key.as_str().unwrap()))
                })
                || schema["dependentRequired"]
                    .as_object()
                    .is_some_and(|dependencies| {
                        dependencies.iter().any(|(key, required)| {
                            map.contains_key(key)
                                && required
                                    .as_array()
                                    .unwrap()
                                    .iter()
                                    .any(|member| !map.contains_key(member.as_str().unwrap()))
                        })
                    })
            {
                return false;
            }
            for (key, item) in map {
                if let Some(rule) = schema.get("propertyNames")
                    && !evaluate(root, rule, &Value::String(key.clone()), depth + 1)
                {
                    return false;
                }
                let rule = schema["properties"]
                    .get(key)
                    .or_else(|| schema.get("additionalProperties"));
                if rule.is_some_and(|rule| !next(rule, item)) {
                    return false;
                }
            }
            true
        }
        Value::Array(items) => {
            if schema["maxItems"]
                .as_u64()
                .is_some_and(|max| items.len() as u64 > max)
                || schema["minItems"]
                    .as_u64()
                    .is_some_and(|min| (items.len() as u64) < min)
                || (schema["uniqueItems"] == true && !unique(items))
            {
                return false;
            }
            let prefix = schema["prefixItems"].as_array();
            items.iter().enumerate().all(|(index, item)| {
                prefix
                    .and_then(|prefix| prefix.get(index))
                    .or_else(|| schema.get("items"))
                    .is_none_or(|rule| next(rule, item))
            })
        }
        Value::String(text) => {
            if let Some(minimum) = schema["minLength"].as_u64()
                && (text.chars().count() as u64) < minimum
            {
                return false;
            }
            if let Some(maximum) = schema["maxLength"].as_u64()
                && text.chars().count() as u64 > maximum
            {
                return false;
            }
            schema["pattern"]
                .as_str()
                .is_none_or(|pattern| pattern_matches(pattern, text))
        }
        Value::Number(number) => {
            let number = number
                .as_f64()
                .expect("JSON number has a finite representation");
            schema["minimum"].as_f64().is_none_or(|min| number >= min)
                && schema["maximum"].as_f64().is_none_or(|max| number <= max)
        }
        _ => true,
    }
}

fn date(text: &str) -> bool {
    matches!(text.len(), 4 | 7 | 10)
        && text.bytes().enumerate().all(|(index, value)| {
            if matches!(index, 4 | 7) {
                value == b'-'
            } else {
                value.is_ascii_digit()
            }
        })
}

fn ascii_digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

fn positive(text: &str) -> bool {
    ascii_digits(text) && !text.starts_with('0')
}

fn pattern_matches(pattern: &str, text: &str) -> bool {
    // Python re.search permits $ just before a single final LF. The sidecar
    // patterns use a negative lookahead instead and require the absolute end.
    let end_anchored = text.strip_suffix('\n').unwrap_or(text);
    match pattern {
        SIDECAR_TEXT => !text.is_empty() && text.bytes().all(|byte| byte >= b' '),
        SIDECAR_DATE => date(text),
        FULL_DATE => end_anchored.len() == 10 && date(end_anchored),
        UNPADDED => {
            end_anchored.chars().next().is_some_and(|c| !py_isspace(c))
                && end_anchored
                    .chars()
                    .next_back()
                    .is_some_and(|c| !py_isspace(c))
                && !end_anchored.contains('\n')
        }
        ANALYSIS_ID => end_anchored.split_once(".v").is_some_and(|(id, version)| {
            id.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
                && positive(version)
        }),
        HEX_DIGEST => {
            end_anchored.len() == 64
                && end_anchored
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        }
        DIGITS => ascii_digits(end_anchored),
        POSITIVE => positive(end_anchored),
        TRACKING_CLUSTER => end_anchored.split_once(':').is_some_and(|(year, ordinal)| {
            year.len() == 4
                && ascii_digits(year)
                && ("1800"..="2199").contains(&year)
                && positive(ordinal)
                && ordinal.parse::<u8>().is_ok_and(|number| number <= 20)
        }),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn every_native_and_tracking_schema_uses_supported_keywords_and_local_references() {
        for id in [
            "activity",
            "cluster-flow",
            "ego-network",
            "impact",
            "mobility",
            "mobility-evidence",
            "mobility-flow",
            "network",
            "similarity",
            "technology",
            "tracking",
        ] {
            for kind in ["parameters", "result"] {
                assert_supported(&format!("inventor-{id}-{kind}-v1.schema.json"));
            }
        }
        for name in [
            "analysis-spec-v2.schema.json",
            "analysis-result-v2.schema.json",
            "inventor-sidecar-v1.schema.json",
        ] {
            assert_supported(name);
        }
    }

    fn assert_supported(name: &str) {
        let schema = serde_json::from_str(embedded_schema(name).unwrap()).unwrap();
        assert!(supported(&schema, &schema), "{name}");
    }

    #[test]
    fn number_equality_tuples_and_ref_siblings_follow_draft_2020_12() {
        let schema = json!({
            "$defs":{"n":{"type":"integer"}}, "type":"array", "uniqueItems":true,
            "prefixItems":[{"$ref":"#/$defs/n", "minimum":1}, {"enum":[1,true]}],
            "items":false,
        });
        assert!(supported(&schema, &schema));
        for (value, expected) in [
            (json!([1.0, true]), true),
            (json!([1.0, 1]), false),
            (json!([0, true]), false),
            (json!([1, true, 3]), false),
            (json!([true, 1]), false),
        ] {
            assert_eq!(evaluate(&schema, &schema, &value, 0), expected);
        }
    }

    #[test]
    fn anchored_patterns_match_python_line_endings_and_whitespace() {
        assert!(pattern_matches(UNPADDED, "A\n"));
        assert!(!pattern_matches(UNPADDED, "A\n\n"));
        assert!(!pattern_matches(UNPADDED, "A\u{1f}"));
        assert!(pattern_matches(UNPADDED, "A\u{feff}"));
        assert!(pattern_matches(UNPADDED, "A\u{2028}B"));
        assert!(pattern_matches(FULL_DATE, "2024-01-01\n"));
        assert!(!pattern_matches(SIDECAR_DATE, "2024-01-01\n"));
        assert!(!pattern_matches(SIDECAR_TEXT, "A\n"));
        assert!(pattern_matches(SIDECAR_TEXT, "A\u{7f}"));
        assert!(!supported(&json!({}), &json!({"pattern":"unknown"})));
        assert!(!supported(
            &json!({}),
            &json!({"anyOf":[true,{"unknown":true}]})
        ));
        assert!(!supported(
            &json!({}),
            &json!({"$ref":"https://example.invalid/s"})
        ));
    }
}
