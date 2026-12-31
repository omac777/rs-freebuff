//! Guards against applying a file edit cut off mid-generation. Ported from
//! `packages/agent-runtime/src/util/truncated-write-guard.ts`.

/// Tools whose call changes files on disk.
pub const FILE_MUTATING_TOOL_NAMES: [&str; 6] = [
    "write_file",
    "str_replace",
    "apply_patch",
    "propose_write_file",
    "propose_str_replace",
    "create_plan",
];

pub fn is_file_mutating_tool(tool_name: &str) -> bool {
    FILE_MUTATING_TOOL_NAMES.contains(&tool_name)
}

/// True when `text` is the beginning of a JSON object, array or string that
/// stops before it is closed. Only for text that JSON parsing rejected.
pub fn is_truncated_json_prefix(text: &str) -> bool {
    let s = text.trim();
    if s.is_empty() {
        return false;
    }
    let Some(first) = s.chars().next() else {
        return false;
    };
    if first != '{' && first != '[' && first != '"' {
        return false;
    }
    let mut stack: Vec<char> = Vec::new();
    let mut in_string = false;
    let mut escaped = false;
    for ch in s.chars() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        if ch == '"' {
            in_string = true;
        } else if ch == '{' || ch == '[' {
            stack.push(ch);
        } else if ch == '}' || ch == ']' {
            let Some(open) = stack.pop() else {
                return false;
            };
            if (open == '{') != (ch == '}') {
                return false;
            }
        }
    }
    in_string || !stack.is_empty()
}

/// Best-effort `path` from arguments that did not parse.
pub fn extract_path_from_partial_arguments(text: &str) -> Option<String> {
    let key = "\"path\"";
    let start = text.find(key)? + key.len();
    let rest = text[start..].trim_start();
    let rest = rest.strip_prefix(':')?.trim_start();
    if !rest.starts_with('"') {
        return None;
    }
    let mut escaped = false;
    let mut end = None;
    for (index, ch) in rest.char_indices().skip(1) {
        if escaped {
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '"' {
            end = Some(index + 1);
            break;
        }
    }
    let literal = &rest[..end?];
    let path: String = serde_json::from_str(literal).ok()?;
    if path.is_empty() { None } else { Some(path) }
}

pub fn truncated_custom_tool_call_message(tool_name: &str, text: &str) -> String {
    let inner = if tool_name == "call_tool" {
        let prefix = "{\"name\":\"";
        let trimmed = text.trim_start();
        trimmed.strip_prefix(prefix).and_then(|rest| {
            let end = rest.find('"')?;
            let name = &rest[..end];
            if !name.is_empty()
                && name
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
            {
                Some(name.to_string())
            } else {
                None
            }
        })
    } else {
        None
    };
    let name = inner.as_deref().unwrap_or(tool_name);
    let has_edit_word = name
        .split('_')
        .any(|piece| piece == "edit")
        || name.starts_with("edit")
        || name.ends_with("edit");
    if has_edit_word {
        format!("Your {name} call was cut off, most likely because it was too long, so it was not run. Send smaller edits.")
    } else {
        truncated_tool_call_message(name, None)
    }
}

pub fn truncated_tool_call_message(tool_name: &str, path: Option<&str>) -> String {
    let cause = "the response most likely hit the output token limit, or the connection dropped mid-response";
    if !is_file_mutating_tool(tool_name) {
        return format!(
            "Your {tool_name} call was cut off before its arguments were complete ({cause}), so it was not run. Re-issue it with complete arguments."
        );
    }
    let target = match path {
        Some(path) => format!("`{path}`"),
        None => "the file".to_string(),
    };
    [
        format!(
            "Your {tool_name} call was cut off before its arguments were complete ({cause}). It was NOT applied: nothing was written, and {target} is unchanged on disk."
        ),
        "Do not re-send the same oversized call, and do not conclude that the file itself is truncated.".to_string(),
        "Make smaller edits instead: change existing files with str_replace, a few targeted replacements per call. For a large new file, create it with a shorter write_file and add the remaining sections with further str_replace calls.".to_string(),
        "Never write a partial version of an existing file with write_file: it replaces the entire file with exactly what you send.".to_string(),
    ]
    .join(" ")
}

pub const TRUNCATED_REWRITE_MIN_EXISTING_LINES: usize = 30;
pub const TRUNCATED_REWRITE_MAX_SIZE_RATIO: f64 = 0.6;

/// Net count of unclosed `(`, `[` and `{`.
pub fn net_open_brackets(text: &str) -> i64 {
    let mut open: i64 = 0;
    for ch in text.chars() {
        if ch == '(' || ch == '[' || ch == '{' {
            open += 1;
        } else if ch == ')' || ch == ']' || ch == '}' {
            open -= 1;
        }
    }
    open
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TruncatedRewrite {
    pub old_lines: usize,
    pub new_lines: usize,
    pub open_brackets: i64,
    pub last_line: String,
}

fn line_count(text: &str) -> usize {
    text.split('\n').count()
}

/// True when a `write_file` would replace an existing file with a copy that
/// looks cut off: much shorter, and with brackets left open.
pub fn detect_truncated_rewrite(old_content: &str, new_content: &str) -> Option<TruncatedRewrite> {
    let old_lines = line_count(old_content);
    if old_lines < TRUNCATED_REWRITE_MIN_EXISTING_LINES {
        return None;
    }
    if (new_content.len() as f64) >= (old_content.len() as f64) * TRUNCATED_REWRITE_MAX_SIZE_RATIO {
        return None;
    }
    if net_open_brackets(old_content) != 0 {
        return None;
    }
    let open_brackets = net_open_brackets(new_content);
    if open_brackets <= 0 {
        return None;
    }
    let trimmed = new_content.trim_end();
    let last_line_raw = match trimmed.rfind('\n') {
        Some(index) => &trimmed[index + 1..],
        None => trimmed,
    };
    let last_line = last_line_raw.trim();
    let last_line = if last_line.chars().count() > 120 {
        let count = last_line.chars().count();
        format!("…{}", last_line.chars().skip(count - 120).collect::<String>())
    } else {
        last_line.to_string()
    };
    Some(TruncatedRewrite {
        old_lines,
        new_lines: line_count(new_content),
        open_brackets,
        last_line,
    })
}

pub fn truncated_rewrite_message(path: &str, rewrite: &TruncatedRewrite) -> String {
    let plural = if rewrite.open_brackets == 1 { "" } else { "s" };
    [
        format!(
            "Refused to write `{path}`: the new content ({} lines) is far shorter than the current file ({} lines) and ends with {} unclosed bracket{plural} (last line: `{}`), so it looks like a cut-off copy of the file.",
            rewrite.new_lines, rewrite.old_lines, rewrite.open_brackets, rewrite.last_line
        ),
        "Nothing was written; the file on disk is unchanged.".to_string(),
        "To change part of this file, use str_replace. If you really mean to replace the whole file, send its complete new content in a single write_file call.".to_string(),
    ]
    .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncated_prefix_detection() {
        assert!(is_truncated_json_prefix("{\"a\": [1, 2"));
        assert!(is_truncated_json_prefix("\"abc"));
        assert!(!is_truncated_json_prefix("{\"a\": 1}"));
        assert!(!is_truncated_json_prefix("{\"a\": 1]"));
        assert!(!is_truncated_json_prefix("plain"));
    }

    #[test]
    fn partial_path_extraction() {
        assert_eq!(
            extract_path_from_partial_arguments("{\"path\": \"src/a\\\"b.ts\", \"content\": \"x"),
            Some("src/a\"b.ts".into())
        );
        assert_eq!(extract_path_from_partial_arguments("{\"other\": 1}"), None);
    }

    #[test]
    fn truncated_rewrite_detection() {
        let old: String = (1..=40).map(|n| format!("line {n}\n")).collect();
        let ok_new = "fn a() {}\nfn b() {}\n";
        assert!(detect_truncated_rewrite(&old, ok_new).is_none());
        let cut = "fn a() {\n  call(ui";
        let rewrite = detect_truncated_rewrite(&old, cut).expect("cut rewrite");
        assert_eq!(rewrite.open_brackets, 2);
        assert!(truncated_rewrite_message("a.rs", &rewrite).contains("Refused to write `a.rs`"));
    }
}
