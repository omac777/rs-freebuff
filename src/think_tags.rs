//! Think-tag stripping, ported from
//! `packages/agent-runtime/src/util/think-tags.ts` and
//! `stripThinkScaffolding` / `historyLeaksThinkTags` in `think-tag-stream.ts`.

const OPEN_TAG: &str = " thinking";
const CLOSE_TAG: &str = "</think>";

/// Strip XML-style think scaffolding from a model response and trim it.
pub fn strip_think_tags(text: &str) -> String {
    let stripped = cut_at_open_think_tag(&remove_paired_think_blocks(text));
    stripped.replace(CLOSE_TAG, "").trim().to_string()
}

/// Remove ` thinking...` blocks in one pass.
pub fn remove_paired_think_blocks(text: &str) -> String {
    let mut out = String::new();
    let mut from = 0usize;
    while let Some(open) = text[from..].find(OPEN_TAG).map(|index| from + index) {
        let after_open = open + OPEN_TAG.len();
        let Some(close) = text[after_open..].find(CLOSE_TAG).map(|index| after_open + index)
        else {
            break;
        };
        out.push_str(&text[from..open]);
        from = close + CLOSE_TAG.len();
    }
    if from == 0 {
        text.to_string()
    } else {
        out.push_str(&text[from..]);
        out
    }
}

/// An open tag that never closes takes the rest of the text with it.
pub fn cut_at_open_think_tag(text: &str) -> String {
    match text.find(OPEN_TAG) {
        Some(open) => text[..open].to_string(),
        None => text.to_string(),
    }
}

/// True when the response is non-empty but only think-tag scaffolding.
pub fn is_think_only_response(full_response: &str) -> bool {
    if full_response.trim().is_empty() {
        return false;
    }
    strip_think_tags(full_response).is_empty()
}

/// Remove think scaffolding from a fragment, keeping surrounding whitespace.
pub fn strip_think_scaffolding(text: &str) -> String {
    cut_at_open_think_tag(&remove_paired_think_blocks(text)).replace(CLOSE_TAG, "")
}

/// How much leading content matches an orphan close for leak detection.
pub const IMPLICIT_OPEN_BUDGET_CHARS: usize = 4000;

/// True when an assistant turn leaked an orphan ` response` marker into its
/// visible content after all paired blocks are removed. Only the head of the
/// message counts: a marker further in is someone quoting one.
pub fn history_leaks_think_tags(messages: &[serde_json::Value]) -> bool {
    for message in messages {
        if message.get("role").and_then(serde_json::Value::as_str) != Some("assistant") {
            continue;
        }
        let Some(parts) = message.get("content").and_then(serde_json::Value::as_array) else {
            continue;
        };
        for part in parts {
            if part.get("type").and_then(serde_json::Value::as_str) != Some("text") {
                continue;
            }
            let Some(text) = part.get("text").and_then(serde_json::Value::as_str) else {
                continue;
            };
            if !text.contains(CLOSE_TAG) {
                continue;
            }
            let head: String = text
                .chars()
                .take(IMPLICIT_OPEN_BUDGET_CHARS + CLOSE_TAG.len())
                .collect();
            if !head.contains(CLOSE_TAG) {
                continue;
            }
            if remove_paired_think_blocks(&head).contains(CLOSE_TAG) {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn paired_orphan_and_unclosed_tags_are_stripped() {
        assert_eq!(strip_think_tags("a thinkingsecret</think>b"), "ab");
        assert_eq!(strip_think_tags("answer</think>"), "answer");
        assert_eq!(strip_think_tags("start thinkingcut off"), "start");
        assert_eq!(strip_think_tags(" plain "), "plain");
    }

    #[test]
    fn scaffolding_keeps_whitespace() {
        assert_eq!(strip_think_scaffolding("hi  thinkingx</think> there"), "hi   there");
    }

    #[test]
    fn think_only_responses_are_recognized() {
        assert!(is_think_only_response(" thinkinga</think>"));
        assert!(!is_think_only_response(""));
        assert!(!is_think_only_response("hi"));
    }

    #[test]
    fn history_leak_detection_sees_orphan_markers() {
        let leaked = vec![json!({"role": "assistant", "content": [{"type": "text", "text": "a</think>"}]})];
        assert!(history_leaks_think_tags(&leaked));
        let clean = vec![json!({"role": "assistant", "content": [{"type": "text", "text": "a  thinkingx</think>"}]})];
        assert!(!history_leaks_think_tags(&clean));
        let quoted = vec![json!({"role": "assistant", "content": [{"type": "text", "text": format!("{}a", "x".repeat(IMPLICIT_OPEN_BUDGET_CHARS + 20))}]})];
        assert!(!history_leaks_think_tags(&quoted));
    }
}
