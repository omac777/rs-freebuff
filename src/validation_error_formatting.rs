//! Format agent validation errors for display.
//!
//! Port of `cli/src/utils/validation-error-formatting.ts`.

use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormattedValidationError {
    pub field_name: Option<String>,
    pub message: String,
}

fn strip_common_prefixes(text: &str) -> String {
    let agent = regex::Regex::new(r###"Agent "[^"]+"\s*(?:\([^)]+\))?\s*:\s*"###)
        .map(|regex| regex.replace_all(text, "").to_string())
        .unwrap_or_else(|_| text.to_string());
    let schema = regex::Regex::new(r###"(?i)Schema validation failed:\s*"###)
        .map(|regex| regex.replace_all(&agent, "").to_string())
        .unwrap_or(agent);
    schema.trim().to_string()
}

fn try_parse_json_errors(text: &str) -> Option<FormattedValidationError> {
    if !text.starts_with('[') && !text.starts_with('{') {
        return None;
    }
    let parsed: Value = serde_json::from_str(text).ok()?;
    let first = if let Some(array) = parsed.as_array() {
        array.first()?.clone()
    } else {
        parsed
    };
    let field_name = first
        .get("path")
        .and_then(Value::as_array)
        .filter(|path| !path.is_empty())
        .map(|path| {
            path.iter()
                .map(|part| {
                    part.as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| part.to_string())
                })
                .collect::<Vec<_>>()
                .join(".")
        });
    let message = first
        .get("message")
        .and_then(Value::as_str)
        .filter(|message| !message.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| text.to_string());
    Some(FormattedValidationError {
        field_name,
        message,
    })
}

fn try_extract_field_pattern(text: &str) -> Option<FormattedValidationError> {
    let colon_index = text.find(':')?;
    let potential_field = text[..colon_index].trim();
    let remaining_message = text[colon_index + 1..].trim();
    let valid = regex::Regex::new(r###"^[\w.\-\[\]]+$"###)
        .map(|regex| regex.is_match(potential_field))
        .unwrap_or(false);
    if !valid || remaining_message.is_empty() {
        return None;
    }
    Some(FormattedValidationError {
        field_name: Some(potential_field.to_string()),
        message: remaining_message.to_string(),
    })
}

pub fn format_validation_error(raw_message: &str) -> FormattedValidationError {
    if raw_message.is_empty() {
        return FormattedValidationError {
            field_name: None,
            message: "Unknown validation error".to_string(),
        };
    }
    let cleaned = strip_common_prefixes(raw_message);
    if let Some(result) = try_parse_json_errors(&cleaned) {
        return result;
    }
    if let Some(result) = try_extract_field_pattern(&cleaned) {
        return result;
    }
    FormattedValidationError {
        field_name: None,
        message: cleaned,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_errors() {
        let json_error = format_validation_error(
            r###"Schema validation failed: [{"path":["tools",0],"message":"bad"}]"###,
        );
        assert_eq!(json_error.field_name.as_deref(), Some("tools.0"));
        assert_eq!(json_error.message, "bad");
        let field_error = format_validation_error("tools.0: bad tool");
        assert_eq!(field_error.field_name.as_deref(), Some("tools.0"));
        assert_eq!(field_error.message, "bad tool");
        let plain = format_validation_error("plain message");
        assert_eq!(plain.field_name, None);
        assert_eq!(plain.message, "plain message");
        assert_eq!(
            format_validation_error("").message,
            "Unknown validation error"
        );
    }
}
