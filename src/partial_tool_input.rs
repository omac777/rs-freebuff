//! Partial JSON tool-input preview.
//! Ported from `common/src/util/partial-tool-input.ts`.

use serde_json::Value;

fn closers(stack: &[char]) -> String {
    stack
        .iter()
        .rev()
        .map(|open| if *open == '{' { '}' } else { ']' })
        .collect()
}

pub fn parse_partial_tool_input(text: &str) -> Option<Value> {
    let chars: Vec<char> = text.chars().collect();
    let mut stack: Vec<char> = Vec::new();
    let mut safe_end: usize = 0;
    let mut safe_stack: Vec<char> = Vec::new();
    let mut in_string = false;
    let mut string_is_value = false;
    let mut escape_at: Option<usize> = None;
    let mut previous = '\0';

    fn mark_safe(safe_end: &mut usize, safe_stack: &mut Vec<char>, stack: &[char], end: usize) {
        *safe_end = end;
        *safe_stack = stack.to_vec();
    }

    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if in_string {
            if let Some(escape) = escape_at {
                if chars.get(escape + 1) == Some(&'u') && i - escape < 5 {
                    i += 1;
                    continue;
                }
                escape_at = None;
            } else if ch == '\\' {
                escape_at = Some(i);
            } else if ch == '"' {
                in_string = false;
                previous = '"';
                if string_is_value {
                    mark_safe(&mut safe_end, &mut safe_stack, &stack, i + 1);
                }
            }
            i += 1;
            continue;
        }
        if ch == '"' {
            in_string = true;
            string_is_value = stack.last() != Some(&'{') || previous == ':';
        } else if ch == '{' || ch == '[' {
            stack.push(ch);
            previous = ch;
            mark_safe(&mut safe_end, &mut safe_stack, &stack, i + 1);
        } else if ch == '}' || ch == ']' {
            stack.pop();
            previous = ch;
            mark_safe(&mut safe_end, &mut safe_stack, &stack, i + 1);
        } else if ch == ',' {
            previous = ch;
            mark_safe(&mut safe_end, &mut safe_stack, &stack, i);
        } else if ch == ':' {
            previous = ch;
        }
        i += 1;
    }

    let closed = if in_string && string_is_value {
        let end = escape_at.unwrap_or(chars.len());
        let prefix: String = chars[..end].iter().collect();
        format!("{prefix}\"{}{}", "", closers(&stack))
    } else {
        let prefix: String = chars[..safe_end].iter().collect();
        format!("{prefix}{}", closers(&safe_stack))
    };
    let value: Value = serde_json::from_str(&closed).ok()?;
    if value.is_object() { Some(value) } else { None }
}

pub fn format_partial_tool_input(text: &str) -> String {
    let Some(Value::Object(map)) = parse_partial_tool_input(text) else {
        return text.to_string();
    };
    map.iter()
        .map(|(key, value)| match value {
            Value::String(text) => format!("{key}: {text}"),
            other => format!("{key}: {}", other),
        })
        .collect::<Vec<_>>()
        .join("\n")
}
