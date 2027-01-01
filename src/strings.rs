//! Text truncation, ANSI stripping, and text paste helpers.
//!
//! Port of the non-clipboard part of `cli/src/utils/strings.ts`.
//! `createPasteHandler` is not ported yet because the clipboard image and
//! file path helpers are not available in this crate.

pub const MAX_COLLAPSED_LINES: usize = 3;
pub const LONG_TEXT_THRESHOLD: usize = 2000;

/// Truncate text to a maximum number of lines, adding `...` if truncated.
pub fn truncate_to_lines(text: Option<&str>, max_lines: usize) -> Option<String> {
    let text = text?;
    if text.is_empty() {
        return Some(String::new());
    }
    let lines: Vec<&str> = text.split('\n').collect();
    if lines.len() <= max_lines {
        return Some(text.to_string());
    }
    let joined = lines[..max_lines].join("\n");
    Some(format!("{}...", joined.trim_end()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InsertedText {
    pub new_text: String,
    pub new_cursor: usize,
}

/// Insert text at a cursor position counted in characters.
pub fn insert_text_at_cursor(
    text: &str,
    cursor_position: usize,
    text_to_insert: &str,
) -> InsertedText {
    let total_chars = text.chars().count();
    let cursor = cursor_position.min(total_chars);
    let before: String = text.chars().take(cursor).collect();
    let after: String = text.chars().skip(cursor).collect();
    let new_text = format!("{before}{text_to_insert}{after}");
    let new_cursor = before.chars().count() + text_to_insert.chars().count();
    InsertedText {
        new_text,
        new_cursor,
    }
}

/// Remove ANSI escape sequences from pasted text.
pub fn strip_ansi(text: &str) -> String {
    let csi = regex::Regex::new(r###"\x1b\[[0-9;?]*[ -/]*[@-~]"###)
        .map(|regex| regex.replace_all(text, "").to_string())
        .unwrap_or_else(|_| text.to_string());
    let osc = regex::Regex::new(r###"\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)"###)
        .map(|regex| regex.replace_all(&csi, "").to_string())
        .unwrap_or(csi);
    regex::Regex::new(r###"\x1b[@-Z\\-_]"###)
        .map(|regex| regex.replace_all(&osc, "").to_string())
        .unwrap_or(osc)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputValue {
    pub text: String,
    pub cursor_position: usize,
    pub last_edit_due_to_nav: bool,
}

/// Create a paste handler for text-only inputs.
pub fn create_text_paste_handler(
    text: String,
    cursor_position: usize,
    read_clipboard: impl Fn() -> Option<String> + 'static,
    mut on_change: impl FnMut(InputValue) + 'static,
) -> Box<dyn FnMut(Option<String>)> {
    Box::new(move |event_text: Option<String>| {
        let raw_paste = event_text
            .filter(|value| !value.is_empty())
            .or_else(&read_clipboard)
            .unwrap_or_default();
        if raw_paste.is_empty() {
            return;
        }
        let paste_text = strip_ansi(&raw_paste);
        if paste_text.is_empty() {
            return;
        }
        let inserted = insert_text_at_cursor(&text, cursor_position, &paste_text);
        on_change(InputValue {
            text: inserted.new_text,
            cursor_position: inserted.new_cursor,
            last_edit_due_to_nav: false,
        });
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncates_and_inserts() {
        assert_eq!(
            truncate_to_lines(Some("a\nb\nc\nd"), 2).as_deref(),
            Some("a\nb...")
        );
        assert_eq!(truncate_to_lines(None, 2), None);
        let inserted = insert_text_at_cursor("ac", 1, "b");
        assert_eq!(inserted.new_text, "abc");
        assert_eq!(inserted.new_cursor, 2);
        assert_eq!(strip_ansi("\u{1b}[31mred\u{1b}[0m"), "red");
    }
}
