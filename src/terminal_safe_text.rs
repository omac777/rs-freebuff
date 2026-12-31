//! Terminal-safe normalization for text a remote party wrote and a terminal UI
//! will draw. Ported from `common/src/util/terminal-safe-text.ts`.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

static OSC: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:\x1b\]|\x9d)[\s\S]*?(?:\x07|\x1b\\|\x9c|$)").unwrap());
static STRING_COMMAND: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:\x1b[PX^_]|[\x90\x98\x9e\x9f])[\s\S]*?(?:\x1b\\|\x07|\x9c|$)").unwrap()
});
static CSI: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:\x1b\[|\x9b)[0-?]*[ -/]*[@-~]").unwrap());
static SHORT_ESCAPE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\x1b[\x20-\x2f]*[\x30-\x7e]?").unwrap());
static DEFAULT_IGNORABLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        "[\u{00ad}\u{034f}\u{061c}\u{115f}\u{1160}\u{17b4}\u{17b5}\u{180b}-\u{180f}\u{200b}-\u{200f}\u{202a}-\u{202e}\u{2060}-\u{206f}\u{3164}\u{fe00}-\u{fe0f}\u{feff}\u{ffa0}\u{fff0}-\u{fff8}\u{1bca0}-\u{1bca3}\u{1d173}-\u{1d17a}\u{e0000}-\u{e0fff}]",
    )
    .unwrap()
});
static CONTROL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[\x00-\x08\x0b-\x1f\x7f-\x9f]").unwrap());

/// Strip every escape sequence, other C0/C1 controls, and invisible Unicode
/// formatting characters. Newlines survive; a tab becomes two spaces.
pub fn sanitize_terminal_text(input: &str) -> String {
    let text = OSC.replace_all(input, "");
    let text = STRING_COMMAND.replace_all(&text, "");
    let text = CSI.replace_all(&text, "");
    let text = SHORT_ESCAPE.replace_all(&text, "");
    let text = DEFAULT_IGNORABLE.replace_all(&text, "");
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let text = text.replace('\t', "  ");
    CONTROL.replace_all(&text, "").into_owned()
}

/// Sanitize captured process output. Only the text after the last `\r` on each
/// line is kept, as a terminal would show it.
pub fn sanitize_terminal_output(input: &str) -> String {
    if input.is_empty() {
        return String::new();
    }
    let collapsed = if input.contains('\r') {
        let normalized = Regex::new(r"\r+\n").unwrap().replace_all(input, "\n");
        normalized
            .split('\n')
            .map(|line| {
                let tail = line.rsplit('\r').next().unwrap_or("");
                tail.to_string()
            })
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        input.to_string()
    };
    sanitize_terminal_text(&collapsed)
}

const MAX_DEPTH: usize = 32;

/// Apply [`sanitize_terminal_text`] to every string inside a parsed JSON value
/// (object keys excluded), returning a copy of the same shape.
pub fn sanitize_terminal_strings(value: Value) -> Value {
    sanitize_value(value, 0).unwrap_or(Value::Null)
}

fn sanitize_value(value: Value, depth: usize) -> Option<Value> {
    match value {
        Value::String(text) => Some(Value::String(sanitize_terminal_text(&text))),
        Value::Array(items) => {
            if depth >= MAX_DEPTH {
                return None;
            }
            let sanitized = items
                .into_iter()
                .map(|item| sanitize_value(item, depth + 1).unwrap_or(Value::Null))
                .collect();
            Some(Value::Array(sanitized))
        }
        Value::Object(map) => {
            if depth >= MAX_DEPTH {
                return None;
            }
            let mut out = serde_json::Map::new();
            for (key, item) in map {
                if let Some(sanitized) = sanitize_value(item, depth + 1) {
                    out.insert(key, sanitized);
                }
            }
            Some(Value::Object(out))
        }
        other => Some(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_escape_sequences_and_controls() {
        assert_eq!(sanitize_terminal_text("\x1b[31mred\x1b[0m"), "red");
        assert_eq!(sanitize_terminal_text("a\x1b]8;;http://x\x07link\x1b]8;;\x07b"), "alinkb");
        assert_eq!(sanitize_terminal_text("a\tb\r\nc"), "a  b\nc");
        assert_eq!(sanitize_terminal_text("hi\x00\x07\u{200b}there"), "hithere");
        assert_eq!(sanitize_terminal_text("line1\rline2"), "line1\nline2");
    }

    #[test]
    fn output_keeps_text_after_carriage_return() {
        assert_eq!(sanitize_terminal_output("10%\r50%\r100%\n"), "100%\n");
        assert_eq!(sanitize_terminal_output("plain"), "plain");
        assert_eq!(sanitize_terminal_output(""), "");
    }

    #[test]
    fn strings_are_sanitized_recursively_without_touching_keys() {
        let value = serde_json::json!({
            "ok": "\x1b[32myes\x1b[0m",
            "\x1bkey": ["x\x07y", 1, null, {"nested": "a\u{200b}b"}],
        });
        let sanitized = sanitize_terminal_strings(value);
        assert_eq!(sanitized["ok"], "yes");
        assert_eq!(sanitized["\x1bkey"][0], "xy");
        assert_eq!(sanitized["\x1bkey"][1], 1);
        assert_eq!(sanitized["\x1bkey"][3]["nested"], "ab");
    }
}
