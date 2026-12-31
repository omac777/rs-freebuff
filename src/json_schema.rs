//! A small JSON Schema validator, enough to validate agent input prompts and
//! params the way the Zod schemas in the reference do. Issue objects use the
//! Zod issue field names (`code`, `path`, `message`).

use serde_json::{Value, json};

fn type_matches(expected: &str, value: &Value) -> bool {
    match expected {
        "string" => value.is_string(),
        "number" => value.is_number(),
        "integer" => value
            .as_f64()
            .is_some_and(|number| number.fract() == 0.0 && number.is_finite()),
        "boolean" => value.is_boolean(),
        "object" => value.is_object(),
        "array" => value.is_array(),
        "null" => value.is_null(),
        _ => true,
    }
}

fn issue(code: &str, path: &[Value], message: String) -> Value {
    json!({"code": code, "path": path, "message": message})
}

fn validate_type(schema: &Value, value: &Value, path: &[Value], issues: &mut Vec<Value>) {
    match schema.get("type") {
        Some(Value::String(expected)) => {
            if !type_matches(expected, value) {
                issues.push(issue(
                    "invalid_type",
                    path,
                    format!("Invalid input: expected {expected}"),
                ));
            }
        }
        Some(Value::Array(expected)) => {
            let matches = expected
                .iter()
                .filter_map(Value::as_str)
                .any(|expected| type_matches(expected, value));
            if !matches {
                let names: Vec<&str> = expected.iter().filter_map(Value::as_str).collect();
                issues.push(issue(
                    "invalid_type",
                    path,
                    format!("Invalid input: expected {}", names.join(" or ")),
                ));
            }
        }
        _ => {}
    }
}

fn validate_value(schema: &Value, value: &Value, path: &mut Vec<Value>, issues: &mut Vec<Value>) {
    let Some(schema_object) = schema.as_object() else {
        return;
    };

    validate_type(schema, value, path.as_slice(), issues);

    if let Value::String(text) = value {
        let length = text.chars().count();
        if let Some(min) = schema_object.get("minLength").and_then(Value::as_u64)
            && length < min as usize
        {
            issues.push(issue(
                "too_small",
                path.as_slice(),
                format!("Too small: expected string to have >= {min} characters"),
            ));
        }
        if let Some(max) = schema_object.get("maxLength").and_then(Value::as_u64)
            && length > max as usize
        {
            issues.push(issue(
                "too_big",
                path.as_slice(),
                format!("Too big: expected string to have <= {max} characters"),
            ));
        }
    }
    if let Some(number) = value.as_f64() {
        if let Some(min) = schema_object.get("minimum").and_then(Value::as_f64)
            && number < min
        {
            issues.push(issue(
                "too_small",
                path.as_slice(),
                format!("Too small: expected number to be >= {min}"),
            ));
        }
        if let Some(max) = schema_object.get("maximum").and_then(Value::as_f64)
            && number > max
        {
            issues.push(issue(
                "too_big",
                path.as_slice(),
                format!("Too big: expected number to be <= {max}"),
            ));
        }
    }

    if let Some(Value::Array(options)) = schema_object.get("enum")
        && !options.contains(value)
    {
        issues.push(issue(
            "invalid_value",
            path.as_slice(),
            format!("Invalid option: expected one of {}", serde_json::to_string(options).unwrap_or_default()),
        ));
    }
    if let Some(constant) = schema_object.get("const")
        && value != constant
    {
        issues.push(issue(
            "invalid_value",
            path.as_slice(),
            format!("Invalid input: expected {}", serde_json::to_string(constant).unwrap_or_default()),
        ));
    }

    if let Value::Array(items) = value {
        if let Some(min) = schema_object.get("minItems").and_then(Value::as_u64)
            && (items.len() as u64) < min
        {
            issues.push(issue(
                "too_small",
                path.as_slice(),
                format!("Too small: expected array to have >= {min} items"),
            ));
        }
        if let Some(max) = schema_object.get("maxItems").and_then(Value::as_u64)
            && (items.len() as u64) > max
        {
            issues.push(issue(
                "too_big",
                path.as_slice(),
                format!("Too big: expected array to have <= {max} items"),
            ));
        }
        if let Some(item_schema) = schema_object.get("items") {
            for (index, item) in items.iter().enumerate() {
                path.push(json!(index));
                validate_value(item_schema, item, path, issues);
                path.pop();
            }
        }
    }

    if let Value::Object(map) = value {
        if let Some(required) = schema_object.get("required").and_then(Value::as_array) {
            for key in required.iter().filter_map(Value::as_str) {
                if !map.contains_key(key) {
                    issues.push(issue(
                        "invalid_type",
                        &[json!(key)],
                        "Invalid input: expected value, received undefined".to_string(),
                    ));
                }
            }
        }
        if let Some(properties) = schema_object.get("properties").and_then(Value::as_object) {
            for (key, item) in map {
                if let Some(property_schema) = properties.get(key) {
                    path.push(json!(key));
                    validate_value(property_schema, item, path, issues);
                    path.pop();
                } else if let Some(additional) = schema_object.get("additionalProperties") {
                    match additional {
                        Value::Bool(false) => issues.push(issue(
                            "unrecognized_keys",
                            &[json!(key)],
                            "Unrecognized key".to_string(),
                        )),
                        Value::Object(_) => {
                            path.push(json!(key));
                            validate_value(additional, item, path, issues);
                            path.pop();
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    if let Some(Value::Array(options)) = schema_object.get("allOf") {
        for option in options {
            validate_value(option, value, path, issues);
        }
    }
    if let Some(Value::Array(options)) = schema_object.get("anyOf") {
        let passes = options.iter().any(|option| {
            let mut errors = Vec::new();
            validate_value(option, value, &mut path.clone(), &mut errors);
            errors.is_empty()
        });
        if !passes {
            issues.push(issue("invalid_union", path.as_slice(), "Invalid input".to_string()));
        }
    }
    if let Some(Value::Array(options)) = schema_object.get("oneOf") {
        let passes = options
            .iter()
            .filter(|option| {
                let mut errors = Vec::new();
                validate_value(option, value, &mut path.clone(), &mut errors);
                errors.is_empty()
            })
            .count();
        if passes != 1 {
            issues.push(issue("invalid_union", path.as_slice(), "Invalid input".to_string()));
        }
    }
}

/// Validate a value against a JSON Schema. Returns the Zod-like issue list.
pub fn validate(schema: &Value, value: &Value) -> Vec<Value> {
    let mut issues = Vec::new();
    validate_value(schema, value, &mut Vec::new(), &mut issues);
    issues
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn validates_types_required_and_unions() {
        let schema = json!({
            "type": "object",
            "properties": {
                "prompt": {"type": "string", "minLength": 1},
                "paths": {"type": "array", "items": {"type": "string"}},
                "mode": {"oneOf": [{"const": "a"}, {"const": "b"}]}
            },
            "required": ["prompt"],
            "additionalProperties": false
        });
        assert!(validate(&schema, &json!({"prompt": "hi", "paths": ["a"], "mode": "a"})).is_empty());
        let issues = validate(&schema, &json!({"prompt": "", "paths": [1], "extra": true, "mode": "c"}));
        assert_eq!(issues.len(), 4);
        assert!(issues.iter().any(|issue| issue["path"] == json!(["paths", 0])));
        assert!(issues.iter().any(|issue| issue["code"] == "unrecognized_keys"));
    }
}
