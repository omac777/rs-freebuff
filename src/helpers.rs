//! Small display and queue preview helpers.
//!
//! Port of `cli/src/utils/helpers.ts` (timestamp and queued preview part).

use serde_json::Value;
use time::OffsetDateTime;

/// Format the current time as a 2-digit hour and minute.
pub fn format_timestamp() -> String {
    let now = OffsetDateTime::now_utc();
    format!("{:02}:{:02}", now.hour(), now.minute())
}

/// Format the latest queued message as a one-line preview.
pub fn format_queued_preview(messages: &[Value], max_chars: usize) -> String {
    let Some(last) = messages.last() else {
        return String::new();
    };
    let latest = last
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or("");
    let single_line = match regex::Regex::new(r###"\s+"###) {
        Ok(regex) => regex.replace_all(latest, " ").trim().to_string(),
        Err(_) => latest.split_whitespace().collect::<Vec<_>>().join(" "),
    };
    if single_line.is_empty() {
        return String::new();
    }
    let count_suffix = if messages.len() > 1 {
        format!(" (+ {})", messages.len() - 1)
    } else {
        String::new()
    };
    let prefix = "↑ ";
    let suffix = " ↑";
    let available_chars = max_chars as i64
        - prefix.chars().count() as i64
        - suffix.chars().count() as i64
        - count_suffix.chars().count() as i64;
    let mut message_preview = single_line.clone();
    if single_line.chars().count() as i64 > available_chars {
        let keep = (available_chars - 3).max(0) as usize;
        message_preview = single_line.chars().take(keep).collect::<String>() + "...";
    }
    format!("{prefix}{message_preview}{count_suffix}{suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn formats_queued_previews() {
        let messages = vec![json!({ "content": "hello   world" })];
        assert_eq!(format_queued_preview(&messages, 60), "↑ hello world ↑");
        assert_eq!(format_queued_preview(&[], 60), "");
        assert_eq!(format_timestamp().len(), 5);
    }
}
