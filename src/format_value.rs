//! Value formatting for error messages, ported from
//! `packages/agent-runtime/src/util/format-value.ts`.

use serde_json::Value;

/// Pretty JSON, truncated to `max_length` characters, with the value type for
/// primitives.
pub fn format_value_for_error(value: Option<&Value>, max_length: usize) -> String {
    let json_text = match value {
        None => "undefined".to_string(),
        Some(value) => serde_json::to_string_pretty(value).unwrap_or_else(|_| "undefined".to_string()),
    };
    let truncated = if json_text.chars().count() > max_length {
        let prefix: String = json_text.chars().take(max_length).collect();
        format!("{prefix}...(truncated)")
    } else {
        json_text
    };
    let type_name = match value {
        None => Some("undefined"),
        Some(Value::Null) => Some("null"),
        Some(Value::Bool(_)) => Some("boolean"),
        Some(Value::Number(_)) => Some("number"),
        Some(Value::String(_)) => Some("string"),
        _ => None,
    };
    match type_name {
        Some(type_name) => format!("{truncated} (type: {type_name})"),
        None => truncated,
    }
}

pub fn format_value_for_error_default(value: Option<&Value>) -> String {
    format_value_for_error(value, 500)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn formats_primitives_objects_and_truncates() {
        assert_eq!(format_value_for_error(Some(&json!(null)), 500), "null (type: null)");
        assert_eq!(format_value_for_error(None, 500), "undefined (type: undefined)");
        assert_eq!(format_value_for_error(Some(&json!(12)), 500), "12 (type: number)");
        assert_eq!(
            format_value_for_error(Some(&json!({"a": 1})), 500),
            "{\n  \"a\": 1\n}"
        );
        let long = "x".repeat(600);
        assert!(format_value_for_error_default(Some(&json!(long))).contains("...(truncated)"));
    }
}
