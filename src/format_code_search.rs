//! Ripgrep output grouped by file.
//! Ported from `common/src/util/format-code-search.ts`.

use std::sync::OnceLock;

use regex::Regex;

struct ParsedLine {
    file_path: String,
    line_number: String,
    content: String,
    is_context: bool,
}

fn match_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?s)^(.*?):(\d+):(.*)$").expect("valid match regex"))
}

fn context_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?s)^(.*?)-(\d+)-(.*)$").expect("valid context regex"))
}

fn parse_ripgrep_line(line: &str) -> Option<ParsedLine> {
    if let Some(captures) = match_regex().captures(line) {
        return Some(ParsedLine {
            file_path: captures.get(1)?.as_str().to_string(),
            line_number: captures.get(2)?.as_str().to_string(),
            content: captures.get(3)?.as_str().to_string(),
            is_context: false,
        });
    }
    if let Some(captures) = context_regex().captures(line) {
        return Some(ParsedLine {
            file_path: captures.get(1)?.as_str().to_string(),
            line_number: captures.get(2)?.as_str().to_string(),
            content: captures.get(3)?.as_str().to_string(),
            is_context: true,
        });
    }
    None
}

pub fn format_code_search_output(stdout: &str, match_count: Option<usize>) -> String {
    if stdout.is_empty() {
        return "Found 0 matches".to_string();
    }
    let lines: Vec<&str> = stdout.split('\n').collect();
    let count = match_count.unwrap_or_else(|| {
        lines
            .iter()
            .filter(|line| parse_ripgrep_line(line).is_some_and(|parsed| !parsed.is_context))
            .count()
    });
    let mut formatted: Vec<String> = vec![format!("Found {count} matches")];
    let mut current_file: Option<String> = None;

    for line in lines {
        if line.trim().is_empty() {
            formatted.push(line.to_string());
            continue;
        }
        if line == "--" {
            continue;
        }
        let Some(parsed) = parse_ripgrep_line(line) else {
            formatted.push(line.to_string());
            continue;
        };
        if !parsed.file_path.starts_with(' ') && !parsed.file_path.starts_with('\t') {
            if current_file.as_deref() != Some(parsed.file_path.as_str()) {
                if current_file.is_some() {
                    formatted.push(String::new());
                }
                current_file = Some(parsed.file_path.clone());
                formatted.push(format!("{}:", parsed.file_path));
                formatted.push(format!("  Line {}: {}", parsed.line_number, parsed.content));
            } else {
                formatted.push(format!("  Line {}: {}", parsed.line_number, parsed.content));
            }
        } else {
            formatted.push(line.to_string());
        }
    }
    formatted.join("\n")
}
