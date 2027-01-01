//! API error handling and user-facing error messages.
//!
//! Port of `cli/src/utils/error-handling.ts` and the constants in
//! `common/src/constants/freebuff-errors.ts`.

use serde_json::{Value, json};

use crate::freebuff_admission::format_freebuff_hard_blocked_privacy_signals;
use crate::freebuff_session_response::get_freebuff_gate_code;

pub const FREEBUFF_PROMPT_POLICY_REFUSED_ERROR_CODE: &str = "prompt_policy_refused";
pub const FREEBUFF_TURN_SPEND_LIMIT_ERROR_CODE: &str = "turn_spend_limit";
pub const FREEBUFF_TURN_SPEND_LIMIT_MESSAGE: &str = "This turn reached its model usage limit. Your session is still available — send a new message to continue from here.";
pub const FREEBUFF_REFUNDED_START_HINT: &str = "The model may be busy or unavailable right now: send your message again to retry, or pick another model with /model.";
pub const WAKE_TURN_FAILED_MESSAGE: &str =
    "The automatic turn for a finished background command did not complete.";
pub const WAKE_SESSION_ENDED_MESSAGE: &str =
    "Your free session ended, so the automatic turn for a finished background command stopped here.";
pub const FREEBUFF_RATE_LIMIT_MESSAGE: &str =
    "Freebuff is temporarily busy. Please try again in a moment.";
pub const FREEBUFF_MODEL_UNAVAILABLE_MESSAGE: &str =
    "This model is no longer available in Freebuff. Pick another model with /model and send your message again.";
pub const FREE_MODE_UNAVAILABLE_MESSAGE: &str = "Freebuff is not available in your country.";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApiErrorDetails {
    pub status_code: Option<u16>,
    pub error_code: Option<String>,
    pub message: Option<String>,
    pub country_code: Option<String>,
    pub country_block_reason: Option<String>,
    pub ip_privacy_signals: Option<Vec<String>>,
}

impl ApiErrorDetails {
    fn has_any_parsed_field(&self) -> bool {
        self.error_code.is_some()
            || self.message.is_some()
            || self.country_code.is_some()
            || self.country_block_reason.is_some()
            || self.ip_privacy_signals.is_some()
    }
}

fn parse_api_error_response_body(response_body: &Value) -> ApiErrorDetails {
    let Some(text) = response_body.as_str() else {
        return ApiErrorDetails::default();
    };
    let Ok(parsed) = serde_json::from_str::<Value>(text) else {
        return ApiErrorDetails::default();
    };
    let Some(object) = parsed.as_object() else {
        return ApiErrorDetails::default();
    };
    let mut result = ApiErrorDetails::default();
    if let Some(error) = object.get("error").and_then(Value::as_str) {
        result.error_code = Some(error.to_string());
    }
    if let Some(message) = object.get("message").and_then(Value::as_str) {
        result.message = Some(message.to_string());
    }
    if let Some(nested) = object.get("error").and_then(Value::as_object) {
        if result.error_code.is_none() {
            if let Some(code) = nested.get("code").and_then(Value::as_str) {
                result.error_code = Some(code.to_string());
            } else if let Some(kind) = nested.get("type").and_then(Value::as_str) {
                result.error_code = Some(kind.to_string());
            }
        }
        if result.message.is_none()
            && let Some(message) = nested.get("message").and_then(Value::as_str)
        {
            result.message = Some(message.to_string());
        }
    }
    if let Some(country_code) = object.get("countryCode").and_then(Value::as_str) {
        result.country_code = Some(country_code.to_string());
    }
    if let Some(reason) = object.get("countryBlockReason").and_then(Value::as_str) {
        result.country_block_reason = Some(reason.to_string());
    }
    if let Some(signals) = object.get("ipPrivacySignals").and_then(Value::as_array) {
        result.ip_privacy_signals = Some(
            signals
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect(),
        );
    }
    result
}

fn status_code_of(candidate: &Value) -> Option<u16> {
    let object = candidate.as_object()?;
    for key in ["statusCode", "status"] {
        if let Some(number) = object.get(key).and_then(Value::as_u64)
            && let Ok(code) = u16::try_from(number)
        {
            return Some(code);
        }
    }
    None
}

fn collect_api_error_candidates(error: &Value, depth: usize, out: &mut Vec<Value>) {
    if depth > 32 {
        return;
    }
    out.push(error.clone());
    let Some(object) = error.as_object() else {
        return;
    };
    if let Some(last_error) = object.get("lastError") {
        collect_api_error_candidates(last_error, depth + 1, out);
    }
    if let Some(errors) = object.get("errors").and_then(Value::as_array) {
        for nested in errors.iter().rev() {
            collect_api_error_candidates(nested, depth + 1, out);
        }
    }
    if let Some(cause) = object.get("cause") {
        collect_api_error_candidates(cause, depth + 1, out);
    }
}

/// Extract HTTP status and structured server error fields from an API error.
pub fn extract_api_error_details(error: &Value) -> ApiErrorDetails {
    let mut candidates = Vec::new();
    collect_api_error_candidates(error, 0, &mut candidates);
    for candidate in candidates {
        let status_code = status_code_of(&candidate);
        let response_body = candidate
            .get("responseBody")
            .cloned()
            .unwrap_or(Value::Null);
        let parsed = parse_api_error_response_body(&response_body);
        if status_code.is_some() || parsed.has_any_parsed_field() {
            let mut details = parsed;
            if status_code.is_some() {
                details.status_code = status_code;
            }
            return details;
        }
    }
    ApiErrorDetails::default()
}

fn get_top_level_api_error_details(error: &Value) -> ApiErrorDetails {
    let Some(object) = error.as_object() else {
        return ApiErrorDetails::default();
    };
    let status_code = object
        .get("statusCode")
        .and_then(Value::as_u64)
        .or_else(|| object.get("status").and_then(Value::as_u64))
        .and_then(|value| u16::try_from(value).ok());
    let error_code = object
        .get("error")
        .and_then(Value::as_str)
        .map(str::to_string);
    let message = object
        .get("message")
        .and_then(Value::as_str)
        .filter(|message| !message.is_empty())
        .map(str::to_string);
    let country_code = object
        .get("countryCode")
        .and_then(Value::as_str)
        .filter(|code| !code.is_empty())
        .map(str::to_string);
    let country_block_reason = object
        .get("countryBlockReason")
        .and_then(Value::as_str)
        .map(str::to_string);
    let ip_privacy_signals = object
        .get("ipPrivacySignals")
        .and_then(Value::as_array)
        .map(|signals| {
            signals
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        });
    ApiErrorDetails {
        status_code,
        error_code,
        message,
        country_code,
        country_block_reason,
        ip_privacy_signals,
    }
}

fn get_cli_api_error_details(error: &Value) -> ApiErrorDetails {
    let parsed = extract_api_error_details(error);
    let top_level = get_top_level_api_error_details(error);
    ApiErrorDetails {
        status_code: top_level.status_code.or(parsed.status_code),
        error_code: top_level.error_code.or(parsed.error_code),
        message: parsed.message.or(top_level.message),
        country_code: top_level.country_code.or(parsed.country_code),
        country_block_reason: top_level
            .country_block_reason
            .or(parsed.country_block_reason),
        ip_privacy_signals: top_level.ip_privacy_signals.or(parsed.ip_privacy_signals),
    }
}

fn extract_error_message(error: &Value, fallback: &str) -> String {
    if let Some(text) = error.as_str() {
        return text.to_string();
    }
    if let Some(object) = error.as_object()
        && let Some(message) = object.get("message").and_then(Value::as_str)
        && !message.is_empty()
    {
        let stack = object
            .get("stack")
            .and_then(Value::as_str)
            .filter(|stack| !stack.is_empty())
            .map(|stack| format!("\n\n{stack}"))
            .unwrap_or_default();
        return format!("{message}{stack}");
    }
    fallback.to_string()
}

pub fn is_free_mode_unavailable_error(error: &Value) -> bool {
    let details = get_cli_api_error_details(error);
    details.status_code == Some(403)
        && details.error_code.as_deref() == Some("free_mode_unavailable")
}

pub fn is_prompt_policy_refusal(error: &Value) -> bool {
    get_cli_api_error_details(error).error_code.as_deref()
        == Some(FREEBUFF_PROMPT_POLICY_REFUSED_ERROR_CODE)
}

pub fn get_wake_failure_message(error: &Value) -> String {
    let message = if is_prompt_policy_refusal(error) {
        get_cli_api_error_details(error)
            .message
            .map(|message| message.trim().to_string())
            .filter(|message| !message.is_empty())
    } else {
        None
    };
    match message {
        Some(message) => {
            format!("Automatic turn for a finished background command: {message}")
        }
        None => WAKE_TURN_FAILED_MESSAGE.to_string(),
    }
}

pub fn get_freebuff_rate_limit_error_message(error: &Value) -> Option<String> {
    let details = get_cli_api_error_details(error);
    if details.status_code != Some(429) {
        return None;
    }
    if details.error_code.as_deref() == Some("free_mode_rate_limited") {
        return Some(
            details
                .message
                .unwrap_or_else(|| FREEBUFF_RATE_LIMIT_MESSAGE.to_string()),
        );
    }
    if details.error_code.as_deref() == Some(FREEBUFF_TURN_SPEND_LIMIT_ERROR_CODE) {
        return Some(
            details
                .message
                .unwrap_or_else(|| FREEBUFF_TURN_SPEND_LIMIT_MESSAGE.to_string()),
        );
    }
    let is_run_output_object = error
        .get("type")
        .and_then(Value::as_str)
        .is_some_and(|kind| kind == "error");
    let detail = extract_api_error_details(error).message.or_else(|| {
        if is_run_output_object {
            details.message.clone()
        } else {
            None
        }
    });
    if let Some(detail) = detail {
        let too_many = regex::Regex::new(r###"(?i)^too many requests\.?$"###)
            .map(|regex| regex.is_match(&detail))
            .unwrap_or(false);
        if !too_many {
            return Some(format!("{FREEBUFF_RATE_LIMIT_MESSAGE} ({detail})"));
        }
    }
    Some(FREEBUFF_RATE_LIMIT_MESSAGE.to_string())
}

pub fn is_freebuff_provider_usage_error(error: &Value) -> bool {
    let details = get_cli_api_error_details(error);
    let message = details
        .message
        .clone()
        .unwrap_or_else(|| extract_error_message(error, ""));
    let own_credits = regex::Regex::new(r###"(?i)codebuff\.com/usage"###)
        .map(|regex| regex.is_match(&message))
        .unwrap_or(false);
    if own_credits {
        return false;
    }
    if details.status_code == Some(402) {
        return true;
    }
    regex::Regex::new(
        r###"(?i)\b(?:(?:not enough|insufficient|out of)\s+credits?|(?:add|purchase|refill|top up)\s+(?:more\s+)?credits?)\b"###,
    )
    .map(|regex| regex.is_match(&message))
    .unwrap_or(false)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CountryBlockFromFreeMode {
    pub country_code: String,
    pub country_block_reason: Option<String>,
    pub ip_privacy_signals: Option<Vec<String>>,
}

pub fn get_country_block_from_free_mode_error(
    error: &Value,
) -> Option<CountryBlockFromFreeMode> {
    if !is_free_mode_unavailable_error(error) {
        return None;
    }
    let details = get_cli_api_error_details(error);
    let country_code = details
        .country_code
        .filter(|code| !code.is_empty())
        .unwrap_or_else(|| "UNKNOWN".to_string());
    Some(CountryBlockFromFreeMode {
        country_code,
        country_block_reason: details.country_block_reason,
        ip_privacy_signals: details.ip_privacy_signals,
    })
}

pub fn get_free_mode_unavailable_error_message(error: &Value) -> String {
    let details = get_cli_api_error_details(error);
    let block = get_country_block_from_free_mode_error(error);
    if block
        .as_ref()
        .and_then(|block| block.country_block_reason.as_deref())
        == Some("anonymous_network")
    {
        let signals = block
            .as_ref()
            .and_then(|block| block.ip_privacy_signals.as_deref());
        return format!(
            "Freebuff cannot be used from {} traffic. Please disable it and try again.",
            format_freebuff_hard_blocked_privacy_signals(signals)
        );
    }
    details
        .message
        .unwrap_or_else(|| FREE_MODE_UNAVAILABLE_MESSAGE.to_string())
}

pub fn get_freebuff_gate_error_kind(error: &Value) -> Option<String> {
    let object = error.as_object()?;
    let error_code = object.get("error").and_then(Value::as_str)?;
    let status_code = object
        .get("statusCode")
        .and_then(Value::as_u64)
        .and_then(|value| u16::try_from(value).ok());
    let code = get_freebuff_gate_code(Some(error_code), status_code)?;
    if code == "session_limit_reached" {
        None
    } else {
        Some(code)
    }
}

pub fn get_freebuff_superseded_reason(server_message: Option<&str>) -> &'static str {
    let message = server_message.unwrap_or("");
    let refund = regex::Regex::new(r###"(?i)refund"###)
        .map(|regex| regex.is_match(message))
        .unwrap_or(false);
    if refund {
        return "refunded_start";
    }
    let closed = regex::Regex::new(r###"(?i)ended before this request started"###)
        .map(|regex| regex.is_match(message))
        .unwrap_or(false);
    if closed {
        return "session_closed";
    }
    "taken_over"
}

/// Build the partial chat message used to show an error.
pub fn create_error_message(error: &Value, ai_message_id: &str) -> Value {
    let message = extract_error_message(error, "Unknown error occurred");
    json!({
        "id": ai_message_id,
        "content": format!("**Error:** {message}"),
        "isComplete": true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_errors() {
        let error = json!({
            "statusCode": 403,
            "errorCode": "free_mode_unavailable",
            "message": "blocked",
            "countryCode": "US"
        });
        assert!(is_free_mode_unavailable_error(&error));
        let details = get_cli_api_error_details(&error);
        assert_eq!(details.status_code, Some(403));
        assert_eq!(
            get_freebuff_superseded_reason(Some("This model purchase was refunded.")),
            "refunded_start"
        );
        let message = create_error_message(&json!("boom"), "ai-1");
        assert_eq!(message.get("content").and_then(Value::as_str), Some("**Error:** boom"));
    }
}
