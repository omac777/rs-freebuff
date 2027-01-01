//! Thread title prompts and sanitizer.
//!
//! Port of `common/src/util/thread-title.ts`.

pub const THREAD_TITLE_INPUT_MAX_CHARS: usize = 2000;
pub const THREAD_TITLE_MAX_CHARS: usize = 60;
pub const THREAD_TITLE_SYSTEM_PROMPT: &str =
    "You generate short, clean titles for chat conversations. You output only the title.";
pub const THREAD_TITLE_INSTRUCTIONS_PROMPT: &str = "Write a concise title (3-6 words) summarizing the topic of the user's message.

Rules:
- Plain text only: no surrounding quotes, no trailing punctuation, no preamble or explanation.
- Write the title in the same language as the user's message.
- Capitalize it like a headline (when the language uses capitalization).
- Describe what the message is *about*, in general terms. Never copy sensitive personal data into the title — names, emails, phone numbers, addresses, API keys, passwords, or other secrets. Summarize the topic, not the private details.
- If the message is too vague to summarize, use its wording as the title instead of a generic placeholder.

Output only the title.";

pub fn sanitize_thread_title(raw: &str) -> Option<String> {
    let mut title = raw
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if title.len() >= 6 && title[..6].eq_ignore_ascii_case("title:") {
        title = title[6..].trim_start().to_string();
    }
    let quote_chars = ['"', '\'', '“', '”', '‘', '’'];
    title = title.trim_matches(|ch| quote_chars.contains(&ch)).trim().to_string();
    title = title
        .trim_end_matches(['.', '!', '?', ',', ';', ':'])
        .trim()
        .to_string();
    if title.is_empty() {
        return None;
    }
    Some(title.chars().take(THREAD_TITLE_MAX_CHARS).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_titles() {
        assert_eq!(
            sanitize_thread_title("  Title: \"Hello world!\"  ").as_deref(),
            Some("Hello world")
        );
        assert_eq!(sanitize_thread_title("  .  "), None);
        assert_eq!(
            sanitize_thread_title("‘Quoted’").as_deref(),
            Some("Quoted")
        );
    }
}
