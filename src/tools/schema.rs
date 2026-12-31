//! Tool schema helpers. Ported from `packages/agent-runtime/src/util/to-json-schema.ts`
//! and `packages/agent-runtime/src/tools/serve-input-schema.ts`, adapted to
//! plain JSON Schema inputs.

use serde_json::{Map, Value, json};

/// Convert a tool's stored input schema into JSON Schema suitable for
/// Anthropic's count_tokens API: drop `$schema` and guarantee a top-level
/// `type: "object"`.
pub fn to_token_count_input_schema(input_schema: Option<&Value>) -> Option<Value> {
    let input_schema = input_schema?;
    let Value::Object(object) = input_schema else {
        return None;
    };
    let mut schema = object.clone();
    schema.remove("$schema");
    let missing_or_empty = match schema.get("type") {
        None | Some(Value::Null) => true,
        Some(Value::String(text)) => text.is_empty(),
        _ => false,
    };
    if missing_or_empty {
        schema.insert("type".to_string(), Value::String("object".to_string()));
    }
    Some(Value::Object(schema))
}

/// Prepare a custom tool's input schema for the model. JSON Schema inputs pass
/// through verbatim. A non-object schema becomes an empty object schema.
pub fn serve_input_schema(input_schema: Option<&Value>) -> Value {
    match input_schema {
        Some(schema @ Value::Object(_)) => schema.clone(),
        _ => Value::Object(Map::from_iter([(
            "type".to_string(),
            Value::String("object".to_string()),
        ), (
            "properties".to_string(),
            json!({}),
        )])),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn count_schema_drops_meta_and_backfills_object_type() {
        let schema = json!({"$schema": "x", "anyOf": [{"type": "string"}]});
        let out = to_token_count_input_schema(Some(&schema)).unwrap();
        assert!(out.get("$schema").is_none());
        assert_eq!(out["type"], "object");
        assert!(to_token_count_input_schema(Some(&json!("nope"))).is_none());
        assert!(to_token_count_input_schema(None).is_none());
    }

    #[test]
    fn serve_schema_passes_json_schema_through() {
        let schema = json!({"type": "object", "properties": {"x": {"type": "string"}}, "description": "d"});
        assert_eq!(serve_input_schema(Some(&schema)), schema);
        assert_eq!(serve_input_schema(None), json!({"type": "object", "properties": {}}));
    }
}
