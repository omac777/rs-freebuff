//! Codebuff client helper functions: header shaping, tool display names, and
//! tool-output formatting.
//! Ported from `cli/src/utils/codebuff-client.ts`.

use serde_json::{Map, Value, json};

use crate::freebuff_session_wire::FREEBUFF_CLIENT_VERSION_HEADER;

/// Remove undefined values. JSON values have no undefined, so this clones the
/// value after dropping explicit nulls in objects to match strict JSON.
pub fn remove_undefined_values(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(remove_undefined_values).collect()),
        Value::Object(object) => {
            let mut result = Map::new();
            for (key, item) in object {
                if !item.is_null() {
                    result.insert(key.clone(), remove_undefined_values(item));
                }
            }
            Value::Object(result)
        }
        other => other.clone(),
    }
}

pub fn cli_version_headers(version: Option<&str>) -> Vec<(String, String)> {
    match version {
        Some(version) if !version.is_empty() => {
            vec![(FREEBUFF_CLIENT_VERSION_HEADER.to_string(), version.to_string())]
        }
        _ => Vec::new(),
    }
}

pub fn capitalize_words(input: &str) -> String {
    input
        .replace('_', " ")
        .split(' ')
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn get_tool_display_info(tool_name: &str) -> (String, String) {
    let name = if tool_name == "list_directory" {
        "List Directories".to_string()
    } else {
        capitalize_words(tool_name)
    };
    (name, "tool".to_string())
}

pub fn to_yaml(value: &Value, indent: usize) -> String {
    let spaces = "  ".repeat(indent);
    match value {
        Value::Null => "null".to_string(),
        Value::String(text) => {
            if text.contains('\n') {
                let lines: Vec<String> = text
                    .split('\n')
                    .map(|line| format!("{}{}", "  ".repeat(indent + 1), line))
                    .collect();
                format!("|\n{}", lines.join("\n"))
            } else if text.contains(':') || text.contains('#') {
                format!("\"{text}\"")
            } else {
                text.clone()
            }
        }
        Value::Number(number) => number.to_string(),
        Value::Bool(boolean) => boolean.to_string(),
        Value::Array(items) => {
            if items.is_empty() {
                return "[]".to_string();
            }
            let lines: Vec<String> = items
                .iter()
                .map(|item| {
                    format!(
                        "{}- {}",
                        spaces,
                        to_yaml(item, indent + 1).trim_start()
                    )
                })
                .collect();
            format!("\n{}", lines.join("\n"))
        }
        Value::Object(object) => {
            if object.is_empty() {
                return "{}".to_string();
            }
            object
                .iter()
                .map(|(key, item)| {
                    let yaml_value = to_yaml(item, indent + 1);
                    format!("{spaces}{key}: {yaml_value}")
                })
                .collect::<Vec<_>>()
                .join("\n")
        }
    }
}

pub fn format_tool_output(output: &Value) -> String {
    match output {
        Value::Null => String::new(),
        Value::Bool(false) => String::new(),
        Value::String(text) => text.clone(),
        Value::Number(number) if number.as_f64() == Some(0.0) => String::new(),
        Value::Array(items) => items
            .iter()
            .map(|item| {
                let kind = item.get("type").and_then(Value::as_str).unwrap_or("");
                match kind {
                    "json" => {
                        let value = item.get("value").cloned().unwrap_or(Value::Null);
                        if let Some(message) = value.get("errorMessage") {
                            message
                                .as_str()
                                .map(str::to_string)
                                .unwrap_or_else(|| message.to_string())
                        } else {
                            to_yaml(&value, 0)
                        }
                    }
                    "text" => item
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    _ => item.to_string(),
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
        other => to_yaml(other, 0),
    }
}

pub fn normalize_tool_output_for_debug(output: &Value) -> Value {
    json!(format_tool_output(output))
}
