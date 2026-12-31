//! Repairs for tool calls a model got slightly wrong: argument JSON, and
//! invented tool names. Ported from `common/src/tools/repair-tool-json.ts`.

use serde_json::Value;

/// Names models invent for a real tool. A call is renamed only when the agent
/// has the real tool.
pub const TOOL_NAME_ALIASES: [(&str, &str); 12] = [
    ("run_command", "run_terminal_command"),
    ("run_default", "run_terminal_command"),
    ("run_exec_command", "run_terminal_command"),
    ("run_terminal_code", "run_terminal_command"),
    ("exec_command", "run_terminal_command"),
    ("run_code", "run_terminal_command"),
    ("terminal_command", "run_terminal_command"),
    ("bash", "run_terminal_command"),
    ("run_terminal_code_search", "code_search"),
    ("run_code_search", "code_search"),
    ("grep", "code_search"),
    ("run_files", "read_files"),
];

/// Resolve an invented tool name alias.
pub fn resolve_tool_name_alias(tool_name: &str) -> Option<&'static str> {
    TOOL_NAME_ALIASES
        .iter()
        .find(|(alias, _)| *alias == tool_name)
        .map(|(_, real)| *real)
}

type ToolJsonRepair = (&'static str, fn(&str) -> Option<String>);

pub const TOOL_JSON_REPAIRS: [ToolJsonRepair; 4] = [
    ("unescaped-quote", escape_stray_quotes),
    ("raw-control-character", escape_control_characters),
    ("unclosed-array", close_arrays_before_braces),
    ("invalid-escape", escape_lone_backslashes),
];

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedToolJson {
    pub value: Value,
    pub repair: Option<String>,
}

/// `text` parsed, if it parses as is or after the repairs. Repairs apply in
/// order, each to the previous one's output.
pub fn parse_tool_json(text: &str) -> Option<ParsedToolJson> {
    if let Ok(value) = serde_json::from_str::<Value>(text) {
        return Some(ParsedToolJson { value, repair: None });
    }
    let mut current = text.to_string();
    let mut applied: Vec<&str> = Vec::new();
    for (name, repair) in TOOL_JSON_REPAIRS {
        let Some(repaired) = repair(&current) else {
            continue;
        };
        current = repaired;
        applied.push(name);
        if let Ok(value) = serde_json::from_str::<Value>(&current) {
            return Some(ParsedToolJson {
                value,
                repair: Some(applied.join("+")),
            });
        }
    }
    None
}

/// Visit each character with whether it sits inside a string (escapes kept).
fn scan(text: &str, mut visit: impl FnMut(char, bool) -> String) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut in_string = false;
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        if in_string && ch == '\\' {
            out.push(ch);
            if let Some(next) = chars.get(index + 1) {
                out.push(*next);
            }
            index += 2;
            continue;
        }
        out.push_str(&visit(ch, in_string));
        if ch == '"' {
            in_string = !in_string;
        }
        index += 1;
    }
    if out == text { None } else { Some(out) }
}

fn escape_json_char(ch: char) -> String {
    let quoted = serde_json::to_string(&ch.to_string()).unwrap_or_default();
    quoted
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
        .unwrap_or(&quoted.to_string())
        .to_string()
}

fn escape_control_characters(text: &str) -> Option<String> {
    scan(text, |ch, in_string| {
        if in_string && (ch as u32) < 0x20 {
            escape_json_char(ch)
        } else {
            ch.to_string()
        }
    })
}

fn close_arrays_before_braces(text: &str) -> Option<String> {
    let mut containers: Vec<char> = Vec::new();
    scan(text, |ch, in_string| {
        if in_string {
            return ch.to_string();
        }
        if ch == '{' || ch == '[' {
            containers.push(ch);
        }
        if ch != '}' && ch != ']' {
            return ch.to_string();
        }
        let mut closers = String::new();
        while ch == '}' && containers.last() == Some(&'[') {
            containers.pop();
            closers.push(']');
        }
        containers.pop();
        format!("{closers}{ch}")
    })
}

/// Doubles each backslash in a string that does not start a valid JSON escape.
fn escape_lone_backslashes(text: &str) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut in_string = false;
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        if in_string && ch == '\\' {
            let next = chars.get(index + 1).copied().unwrap_or('\0');
            let valid_escape = matches!(next, '"' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't');
            let unicode_escape = next == 'u'
                && chars
                    .iter()
                    .chain(std::iter::repeat(&'\0'))
                    .skip(index + 2)
                    .take(4)
                    .all(|digit| digit.is_ascii_hexdigit());
            if valid_escape || unicode_escape {
                out.push(ch);
                out.push(next);
                index += 2;
            } else {
                out.push_str("\\\\");
                index += 1;
            }
            continue;
        }
        if ch == '"' {
            in_string = !in_string;
        }
        out.push(ch);
        index += 1;
    }
    if out == text { None } else { Some(out) }
}

fn skip_whitespace(chars: &[char], mut pos: usize) -> usize {
    while pos < chars.len() && chars[pos].is_whitespace() {
        pos += 1;
    }
    pos
}

fn after_key(chars: &[char], pos: usize) -> bool {
    let pos = skip_whitespace(chars, pos);
    chars.get(pos) == Some(&':')
}

fn after_top_level(chars: &[char], pos: usize) -> bool {
    skip_whitespace(chars, pos) == chars.len()
}

fn after_container_close(chars: &[char], pos: usize) -> bool {
    let pos = skip_whitespace(chars, pos);
    match chars.get(pos) {
        None => true,
        Some(ch) => matches!(ch, ',' | ']' | '}'),
    }
}

fn after_string_then_colon(chars: &[char], mut pos: usize) -> bool {
    let pos_start = skip_whitespace(chars, pos);
    if chars.get(pos_start) != Some(&'"') {
        return false;
    }
    pos = pos_start + 1;
    while pos < chars.len() {
        let ch = chars[pos];
        if ch == '\\' {
            pos += 2;
            continue;
        }
        if ch == '"' {
            pos += 1;
            return after_key(chars, pos);
        }
        pos += 1;
    }
    false
}

fn after_object_value(chars: &[char], pos: usize) -> bool {
    let pos = skip_whitespace(chars, pos);
    match chars.get(pos) {
        Some('}') => after_container_close(chars, pos + 1),
        Some(',') => after_string_then_colon(chars, pos + 1),
        _ => false,
    }
}

fn after_array_value(chars: &[char], pos: usize) -> bool {
    let pos = skip_whitespace(chars, pos);
    match chars.get(pos) {
        Some(']') => after_container_close(chars, pos + 1),
        Some(',') => {
            let next = skip_whitespace(chars, pos + 1);
            matches!(
                chars.get(next),
                Some('"')
                    | Some('{')
                    | Some('[')
                    | Some('-')
                    | Some('0'..='9')
                    | Some('t')
                    | Some('f')
                    | Some('n')
            )
        }
        _ => false,
    }
}

/// Escapes each `"` inside a string that cannot be its closing quote: one not
/// followed by what the JSON around it needs next.
fn escape_stray_quotes(text: &str) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut containers: Vec<char> = Vec::new();
    let mut out = String::new();
    let mut in_string = false;
    let mut is_key = false;
    let mut expect_key = false;
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        if in_string {
            if ch == '\\' {
                out.push(ch);
                if let Some(next) = chars.get(index + 1) {
                    out.push(*next);
                }
                index += 2;
                continue;
            }
            if ch != '"' {
                out.push(ch);
                index += 1;
                continue;
            }
            let container = containers.last().copied();
            let closes = if is_key {
                after_key(&chars, index + 1)
            } else {
                match container {
                    Some('{') => after_object_value(&chars, index + 1),
                    Some('[') => after_array_value(&chars, index + 1),
                    _ => after_top_level(&chars, index + 1),
                }
            };
            if closes {
                out.push(ch);
                in_string = false;
            } else {
                out.push_str("\\\"");
            }
            index += 1;
            continue;
        }
        out.push(ch);
        if ch == '"' {
            in_string = true;
            is_key = expect_key;
        } else if ch == '{' || ch == '[' {
            containers.push(ch);
            expect_key = ch == '{';
        } else if ch == '}' || ch == ']' {
            containers.pop();
        } else if ch == ',' {
            expect_key = containers.last() == Some(&'{');
        } else if ch == ':' {
            expect_key = false;
        }
        index += 1;
    }
    if out == text { None } else { Some(out) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn clean_json_needs_no_repair() {
        let parsed = parse_tool_json("{\"a\": 1}").unwrap();
        assert_eq!(parsed.value, json!({"a": 1}));
        assert_eq!(parsed.repair, None);
    }

    #[test]
    fn raw_control_characters_are_escaped() {
        let parsed = parse_tool_json("{\"a\": \"line1\nline2\"}").unwrap();
        assert_eq!(parsed.value, json!({"a": "line1\nline2"}));
        assert!(parsed.repair.unwrap().contains("raw-control-character"));
    }

    #[test]
    fn invalid_escapes_are_doubled() {
        let parsed = parse_tool_json("{\"path\": \"hunt\\NEXT.md\"}").unwrap();
        assert_eq!(parsed.value, json!({"path": "hunt\\NEXT.md"}));
    }

    #[test]
    fn unclosed_arrays_before_braces_are_closed() {
        let parsed = parse_tool_json("{\"replacements\": [{\"a\": 1}}").unwrap();
        assert_eq!(parsed.value, json!({"replacements": [{"a": 1}]}));
    }

    #[test]
    fn stray_quotes_inside_strings_are_escaped() {
        let parsed =
            parse_tool_json("{\"replacements\": \"[{\"old\": \"a\", \"new\": \"<div class=\"card\">\"}]\"}")
                .unwrap();
        assert!(parsed.value["replacements"].is_string());
        assert!(parsed.repair.is_some());
    }

    #[test]
    fn aliases_resolve_to_real_tools() {
        assert_eq!(resolve_tool_name_alias("bash"), Some("run_terminal_command"));
        assert_eq!(resolve_tool_name_alias("grep"), Some("code_search"));
        assert_eq!(resolve_tool_name_alias("read_files"), None);
    }
}
