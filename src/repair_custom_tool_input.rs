//! Repairs custom tool input against its JSON Schema where only the form is
//! wrong. Ported from `packages/agent-runtime/src/util/repair-custom-tool-input.ts`.

use serde_json::Value;

use crate::repair_tool_json::parse_tool_json;

/// Repair parameters in place:
/// - an object or array sent as a JSON-encoded string, where the schema wants
///   an array/object or a union with an object variant;
/// - a number above the schema's `maximum`, clamped to it.
pub fn repair_custom_tool_input(parameters: &mut serde_json::Map<String, Value>, raw_schema: &Value) {
    let Some(properties) = raw_schema.get("properties").and_then(Value::as_object) else {
        return;
    };
    for (param, value) in parameters.iter_mut() {
        let Some(schema) = properties.get(param).and_then(Value::as_object) else {
            continue;
        };
        if let Some(number) = value.as_f64()
            && let Some(maximum) = schema.get("maximum").and_then(Value::as_f64)
            && number > maximum
        {
            *value = Value::from(maximum);
            continue;
        }
        let Some(text) = value.as_str() else {
            continue;
        };
        let union = schema
            .get("anyOf")
            .or_else(|| schema.get("oneOf"))
            .and_then(Value::as_array);
        let union_wants_object = union.is_some_and(|variants| {
            variants.iter().any(|variant| {
                variant.get("type").and_then(Value::as_str) == Some("object")
            })
        });
        let schema_type = schema.get("type").and_then(Value::as_str);
        let wants_structure =
            schema_type == Some("array") || schema_type == Some("object") || union_wants_object;
        let trimmed = text.trim();
        if !wants_structure || !(trimmed.starts_with('[') || trimmed.starts_with('{')) {
            continue;
        }
        if let Some(parsed) = parse_tool_json(trimmed)
            && parsed.value.is_object()
        {
            *value = parsed.value;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Map, json};

    #[test]
    fn clamps_numbers_and_decodes_json_strings() {
        let schema = json!({
            "type": "object",
            "properties": {
                "timeoutMs": {"type": "number", "maximum": 30000},
                "calls": {"anyOf": [{"type": "object"}, {"type": "string"}]},
                "code": {"type": "string"}
            }
        });
        let mut params = Map::new();
        params.insert("timeoutMs".into(), json!(90000));
        params.insert("calls".into(), json!("{\"a\": 1}"));
        params.insert("code".into(), json!("{not json"));
        repair_custom_tool_input(&mut params, &schema);
        assert_eq!(params["timeoutMs"], json!(30000));
        assert_eq!(params["calls"], json!({"a": 1}));
        assert_eq!(params["code"], json!("{not json"));
    }
}
