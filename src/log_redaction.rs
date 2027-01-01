//! Redaction for values that end up in error messages and logs.
//!
//! Port of `common/src/util/log-redaction.ts`.

use serde_json::Value;

pub fn redact_url_for_log(url: &str) -> String {
    if let Ok(parsed) = url::Url::parse(url) {
        if let Some(host) = parsed.host_str() {
            let port = parsed
                .port()
                .map(|port| format!(":{port}"))
                .unwrap_or_default();
            return format!(
                "{}://{}{}{}",
                parsed.scheme(),
                host,
                port,
                parsed.path()
            );
        }
        return format!("{}{}", parsed.scheme(), parsed.path());
    }
    let credential = regex::Regex::new(r###"(?i)^([a-z][a-z0-9+.-]*://)[^/?#]*@"###)
        .map(|regex| regex.replace(url, "$1").to_string())
        .unwrap_or_else(|_| url.to_string());
    regex::Regex::new(r###"[?#][\s\S]*$"###)
        .map(|regex| regex.replace(&credential, "").to_string())
        .unwrap_or(credential)
}

pub fn summarize_request_body_for_log(body: &Value) -> Option<Value> {
    let object = body.as_object()?;
    let conversation = ["messages", "input", "contents"].iter().find_map(|key| {
        object.get(*key).and_then(Value::as_array).map(Vec::len)
    });
    let bytes = serde_json::to_string(body).ok().map(|text| text.chars().count());
    let keys: Vec<Value> = object
        .keys()
        .take(30)
        .map(|key| Value::String(key.clone()))
        .collect();
    let mut summary = serde_json::Map::new();
    if let Some(model) = object.get("model").and_then(Value::as_str) {
        summary.insert("model".to_string(), Value::String(model.to_string()));
    }
    if let Some(count) = conversation {
        summary.insert("messageCount".to_string(), Value::from(count));
    }
    summary.insert("keys".to_string(), Value::Array(keys));
    if let Some(bytes) = bytes {
        summary.insert("bytes".to_string(), Value::from(bytes));
    }
    Some(Value::Object(summary))
}

pub fn redact_headers_for_log(headers: &Value) -> Option<Value> {
    let object = headers.as_object()?;
    let sensitive = regex::Regex::new(
        r###"(?i)authorization|cookie|api[-_]?key|secret|signature|password|(^|[-_])token($|[-_])"###,
    )
    .ok();
    let mut out = serde_json::Map::new();
    for (name, value) in object {
        let is_sensitive = sensitive
            .as_ref()
            .map(|regex| regex.is_match(name))
            .unwrap_or(false);
        out.insert(
            name.clone(),
            if is_sensitive {
                Value::String("[redacted]".to_string())
            } else {
                value.clone()
            },
        );
    }
    Some(Value::Object(out))
}

pub fn redact_error_field_for_log(key: &str, value: Value) -> Value {
    if key == "requestBodyValues" {
        return summarize_request_body_for_log(&value).unwrap_or(value);
    }
    if matches!(key, "requestHeaders" | "responseHeaders" | "headers") {
        return redact_headers_for_log(&value).unwrap_or(value);
    }
    if let Some(text) = value.as_str() {
        let url_like = regex::Regex::new(r###"(?i)^[a-z][a-z0-9+.-]*://"###)
            .map(|regex| regex.is_match(text))
            .unwrap_or(false);
        if key == "url" || (key == "path" && url_like) {
            return Value::String(redact_url_for_log(text));
        }
    }
    value
}

fn replace_regex(pattern: &str, replacement: &str, text: &str) -> String {
    regex::Regex::new(pattern)
        .map(|regex| regex.replace_all(text, replacement).to_string())
        .unwrap_or_else(|_| text.to_string())
}

/// Replace Convex credentials in text with `[redacted]`.
pub fn redact_convex_keys_for_log(text: &str) -> String {
    let assignments = replace_regex(
        r###"(\bCONVEX_[A-Z_]*(?:KEY|TOKEN)=)(['"]?)(?!\$)[^\s'"]+"###,
        "$1$2[redacted]",
        text,
    );
    let named = replace_regex(
        r###"(\b[A-Za-z0-9_.:-]+\|)[A-Za-z0-9+/=_.-]{20,}"###,
        "$1[redacted]",
        &assignments,
    );
    replace_regex(r###"eyJ2MiI6[A-Za-z0-9+/=_.-]*"###, "[redacted]", &named)
}

const QUERY_PARAMS_MARKER: &str = "\nparams: ";

/// Replace bound query parameters in a Drizzle error message with their count.
pub fn redact_query_error_for_log(message: &str, param_count: usize) -> String {
    let omitted = format!("[{param_count} params omitted]");
    match message.find(QUERY_PARAMS_MARKER) {
        Some(marker) => format!(
            "{}{QUERY_PARAMS_MARKER}{omitted}",
            &message[..marker]
        ),
        None => message.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn redacts_urls_headers_and_keys() {
        assert_eq!(
            redact_url_for_log("https://user:pw@example.com/a?token=1#frag"),
            "https://example.com/a"
        );
        let headers = redact_headers_for_log(&json!({
            "authorization": "Bearer x",
            "x-ratelimit-remaining-tokens": "5"
        }))
        .unwrap();
        assert_eq!(headers.get("authorization").and_then(Value::as_str), Some("[redacted]"));
        assert_eq!(
            headers.get("x-ratelimit-remaining-tokens").and_then(Value::as_str),
            Some("5")
        );
        assert_eq!(
            redact_convex_keys_for_log("CONVEX_DEPLOY_KEY=secret"),
            "CONVEX_DEPLOY_KEY=[redacted]"
        );
        assert_eq!(
            redact_query_error_for_log("boom\nparams: [1,2]", 2),
            "boom\nparams: [2 params omitted]"
        );
    }
}
