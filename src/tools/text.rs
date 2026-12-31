//! Text helpers for the local tools: token estimates, read windows, output
//! budgets, line endings, diff patches, and the truncated-write guard.
//! Ported from `common/src/util/file-read-limits.ts`,
//! `packages/agent-runtime/src/util/token-counter.ts`,
//! `bounded-patch.ts`, `truncated-write-guard.ts`, and
//! `common/src/util/file.ts`.

use std::time::Duration;

use regex::Regex;
use similar::TextDiff;

pub const MAX_READ_FILES_CHARS: usize = 100_000;
pub const MAX_READ_FILES_TOKENS: usize = 20_000;
pub const MAX_READ_FILE_LINES: usize = 2_000;
pub const MAX_READ_FILE_CHARS: usize = 50_000;
pub const MAX_READ_LINE_CHARS: usize = 2_000;

pub const FILE_READ_DOES_NOT_EXIST: &str = "[FILE_DOES_NOT_EXIST]";
pub const FILE_READ_IGNORED: &str = "[BLOCKED]";
pub const FILE_READ_TEMPLATE: &str = "[TEMPLATE]";
pub const FILE_READ_OUTSIDE_PROJECT: &str = "[FILE_OUTSIDE_PROJECT]";
pub const FILE_READ_TOO_LARGE: &str = "[FILE_TOO_LARGE]";
pub const FILE_READ_ERROR: &str = "[FILE_READ_ERROR]";

const TOKEN_CHUNK_CHARS: usize = 1_024;

/// Format an integer with thousands separators, like `Number.toLocaleString`.
pub fn format_number(value: usize) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    let length = digits.len();
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (length - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Conservative local token estimate: 3 characters per token, charging each
/// extra UTF-8 byte as an extra token.
pub fn count_tokens(text: &str) -> usize {
    let chars = text.chars().count() as f64;
    let bytes = text.len() as f64;
    let estimated = chars + (bytes - chars) * 3.0;
    (estimated / 3.0).ceil() as usize
}

/// Cut one long line at `MAX_READ_LINE_CHARS`, saying how much was left out.
pub fn clip_long_line(line: &str) -> String {
    let length = line.chars().count();
    if length <= MAX_READ_LINE_CHARS {
        return line.to_string();
    }
    let kept: String = line.chars().take(MAX_READ_LINE_CHARS).collect();
    format!(
        "{kept} ... [line clipped: {} more characters]",
        format_number(length - MAX_READ_LINE_CHARS)
    )
}

pub fn normalize_line_endings(text: &str) -> String {
    text.replace("\r\n", "\n")
}

pub fn clean_markdown_code_block(content: &str) -> String {
    let pattern = Regex::new(r###"(?s)^```(?:[a-zA-Z]+)?\n(.*)\n```$"###).expect("valid regex");
    if pattern.is_match(content) {
        let without_open =
            Regex::new(r###"^```(?:[a-zA-Z]+)?\n"###).expect("valid regex");
        let without_close = Regex::new(r###"\n```$"###).expect("valid regex");
        let opened = without_open.replace(content, "");
        return without_close.replace(&opened, "").into_owned();
    }
    content.to_string()
}

pub fn has_crlf(text: &str) -> bool {
    text.contains("\r\n")
}

/// Apply one `read_files` window, with the 2,000-line and 50,000-character
/// per-file caps and the clip notice for long lines.
pub fn window_file_read(content: &str, offset: Option<i64>, limit: Option<i64>) -> String {
    let mut lines: Vec<String> = content.split('\n').map(str::to_string).collect();
    if lines.len() > 1 && lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }
    let has_long_line = lines
        .iter()
        .any(|line| line.chars().count() > MAX_READ_LINE_CHARS);
    if has_long_line {
        lines = lines.iter().map(|line| clip_long_line(line)).collect();
    }
    let total_lines = lines.len();
    let start = offset.unwrap_or(1).max(1) as usize;
    let requested = limit.unwrap_or(MAX_READ_FILE_LINES as i64).max(1) as usize;
    let max_lines = requested.min(MAX_READ_FILE_LINES);

    if start > total_lines {
        return format!(
            "[read_files: {total_lines} lines total; offset {start} is beyond the end of the file.]"
        );
    }

    let mut end = total_lines.min(start - 1 + max_lines);
    let mut selected = lines[start - 1..end].join("\n");
    let mut char_capped = false;
    if selected.chars().count() > MAX_READ_FILE_CHARS {
        char_capped = true;
        let mut chars = 0usize;
        let mut count = 0usize;
        for line in &lines[start - 1..end] {
            let line_length = line.chars().count() + usize::from(count > 0);
            if chars + line_length > MAX_READ_FILE_CHARS && count > 0 {
                break;
            }
            chars += line_length;
            count += 1;
        }
        end = start - 1 + count;
        selected = lines[start - 1..end].join("\n");
    }

    let clip_note = if has_long_line {
        format!(
            " Lines over {} characters are clipped; the clip marker is not part of the file.",
            format_number(MAX_READ_LINE_CHARS)
        )
    } else {
        String::new()
    };
    if start == 1 && end == total_lines {
        return if has_long_line {
            format!("{selected}\n\n[read_files:{clip_note}]")
        } else {
            content.to_string()
        };
    }

    let char_cap_note = if char_capped {
        format!(
            " The window was shortened to stay under {} characters.",
            format_number(MAX_READ_FILE_CHARS)
        )
    } else {
        String::new()
    };
    let continue_note = if end < total_lines {
        format!(
            " Use code_search to locate the part you need and read a window around it, or call read_files again with offset={} to continue.",
            end + 1
        )
    } else {
        String::new()
    };
    format!(
        "{selected}\n\n[read_files: showing lines {start}-{end} of {total_lines}.{char_cap_note}{clip_note}{continue_note}]"
    )
}

/// Ordered character/token limiter for one `read_files` call.
pub struct FileReadLimiter {
    remaining_chars: usize,
    remaining_tokens: usize,
}

impl Default for FileReadLimiter {
    fn default() -> Self {
        Self::new()
    }
}

impl FileReadLimiter {
    pub fn new() -> Self {
        Self {
            remaining_chars: MAX_READ_FILES_CHARS,
            remaining_tokens: MAX_READ_FILES_TOKENS,
        }
    }

    pub fn limit(&mut self, content: &str) -> String {
        let remaining_chars = self.remaining_chars;
        let remaining_tokens = self.remaining_tokens;
        let char_limit = content.chars().count().min(remaining_chars);
        let char_limited: String = content.chars().take(char_limit).collect();
        let (included_chars, included_tokens, token_truncated) =
            limit_content_by_tokens(&char_limited, remaining_tokens);
        self.remaining_chars = self.remaining_chars.saturating_sub(included_chars);
        self.remaining_tokens = self.remaining_tokens.saturating_sub(included_tokens);
        if included_chars == content.chars().count() {
            return content.to_string();
        }

        let notice = if token_truncated {
            if remaining_tokens < MAX_READ_FILES_TOKENS {
                format!(
                    "{FILE_READ_TOO_LARGE}: The combined read_files output exceeded the {} estimated-token limit. This file was truncated after {} estimated tokens. Read it separately or use code_search for the relevant section.",
                    format_number(MAX_READ_FILES_TOKENS),
                    format_number(included_tokens)
                )
            } else {
                format!(
                    "{FILE_READ_TOO_LARGE}: This file exceeded the {} estimated-token per-file limit. It was truncated after {} estimated tokens. Use code_search or a more targeted read for the relevant section.",
                    format_number(MAX_READ_FILES_TOKENS),
                    format_number(included_tokens)
                )
            }
        } else if remaining_chars < MAX_READ_FILES_CHARS {
            format!(
                "{FILE_READ_TOO_LARGE}: The combined read_files output exceeded the {} character hard limit. This file was truncated after {} characters. Read it separately or use code_search for the relevant section.",
                format_number(MAX_READ_FILES_CHARS),
                format_number(included_chars)
            )
        } else {
            format!(
                "{FILE_READ_TOO_LARGE}: This file is {} characters, exceeding the {} character hard limit. The content above has been truncated. Use code_search or a more targeted read for the relevant section.",
                format_number(content.chars().count()),
                format_number(MAX_READ_FILES_CHARS)
            )
        };

        if included_chars == 0 {
            notice
        } else {
            let kept: String = content.chars().take(included_chars).collect();
            format!("{kept}\n\n{notice}")
        }
    }
}

fn limit_content_by_tokens(content: &str, token_budget: usize) -> (usize, usize, bool) {
    let chars: Vec<char> = content.chars().collect();
    let mut position = 0usize;
    let mut tokens = 0usize;
    while position < chars.len() {
        let end = (position + TOKEN_CHUNK_CHARS).min(chars.len());
        let chunk: String = chars[position..end].iter().collect();
        let chunk_tokens = count_tokens(&chunk);
        if tokens + chunk_tokens <= token_budget {
            position = end;
            tokens += chunk_tokens;
            continue;
        }
        return (position, tokens, true);
    }
    (position, tokens, false)
}

// ------------------------------------------------------------- trimmed writes

pub const TRUNCATED_REWRITE_MIN_EXISTING_LINES: usize = 30;
pub const TRUNCATED_REWRITE_MAX_SIZE_RATIO: f64 = 0.6;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TruncatedRewrite {
    pub old_lines: usize,
    pub new_lines: usize,
    pub open_brackets: i64,
    pub last_line: String,
}

pub fn net_open_brackets(text: &str) -> i64 {
    let mut open = 0i64;
    for ch in text.chars() {
        match ch {
            '(' | '[' | '{' => open += 1,
            ')' | ']' | '}' => open -= 1,
            _ => {}
        }
    }
    open
}

fn line_count(text: &str) -> usize {
    text.split('\n').count()
}

pub fn detect_truncated_rewrite(old_content: &str, new_content: &str) -> Option<TruncatedRewrite> {
    let old_lines = line_count(old_content);
    if old_lines < TRUNCATED_REWRITE_MIN_EXISTING_LINES {
        return None;
    }
    if (new_content.chars().count() as f64)
        >= (old_content.chars().count() as f64) * TRUNCATED_REWRITE_MAX_SIZE_RATIO
    {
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
    let last_line = trimmed
        .rsplit('\n')
        .next()
        .unwrap_or("")
        .trim()
        .to_string();
    let last_chars: Vec<char> = last_line.chars().collect();
    let last_line = if last_chars.len() > 120 {
        let tail: String = last_chars[last_chars.len() - 120..].iter().collect();
        format!("…{tail}")
    } else {
        last_line
    };
    Some(TruncatedRewrite {
        old_lines,
        new_lines: line_count(new_content),
        open_brackets,
        last_line,
    })
}

pub fn truncated_rewrite_message(path: &str, rewrite: &TruncatedRewrite) -> String {
    let bracket_word = if rewrite.open_brackets == 1 {
        "bracket"
    } else {
        "brackets"
    };
    [
        format!(
            "Refused to write `{path}`: the new content ({} lines) is far shorter than the current file ({} lines) and ends with {} unclosed {bracket_word} (last line: `{}`), so it looks like a cut-off copy of the file.",
            rewrite.new_lines, rewrite.old_lines, rewrite.open_brackets, rewrite.last_line
        ),
        "Nothing was written; the file on disk is unchanged.".to_string(),
        "To change part of this file, use str_replace. If you really mean to replace the whole file, send its complete new content in a single write_file call.".to_string(),
    ]
    .join(" ")
}

// --------------------------------------------------------------- diff patches

const PATCH_CONTEXT_LINES: usize = 4;

/// Build a unified diff for `old` -> `new`, with a bounded diff time.
pub fn create_bounded_patch(path: &str, old: &str, new: &str) -> String {
    if old == new {
        return String::new();
    }
    let diff = TextDiff::configure()
        .timeout(Duration::from_millis(1_000))
        .diff_lines(old, new);
    diff.unified_diff()
        .context_radius(PATCH_CONTEXT_LINES)
        .header(path, path)
        .to_string()
}

/// Slice from the first `@@` hunk line, as the runtime sends patches to the
/// client without file headers.
pub fn hunk_only(patch: &str) -> Option<String> {
    let lines: Vec<&str> = patch.split('\n').collect();
    let start = lines.iter().position(|line| line.starts_with("@@"))?;
    Some(lines[start..].join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_and_numbers_match_the_runtime_estimate() {
        assert_eq!(count_tokens("abc"), 1);
        assert_eq!(count_tokens("abcdef"), 2);
        assert_eq!(format_number(1_234_567), "1,234,567");
        assert_eq!(format_number(999), "999");
        assert_eq!(format_number(1000), "1,000");
    }

    #[test]
    fn windows_show_ranges_and_clip_long_lines() {
        let content = "a\nb\nc\n";
        assert_eq!(window_file_read(content, None, None), content);
        let window = window_file_read(content, Some(2), Some(1));
        assert!(window.starts_with("b\n\n[read_files: showing lines 2-2 of 3."));
        assert!(window.contains("offset=3 to continue"));
        let beyond = window_file_read(content, Some(9), None);
        assert_eq!(
            beyond,
            "[read_files: 3 lines total; offset 9 is beyond the end of the file.]"
        );
        let long = "x".repeat(2_100);
        let clipped = window_file_read(&long, None, None);
        assert!(clipped.contains("[line clipped: 100 more characters]"));
        assert!(clipped.contains("Lines over 2,000 characters are clipped"));
    }

    #[test]
    fn read_limiter_truncates_and_reports() {
        let mut limiter = FileReadLimiter::new();
        let small = limiter.limit("hello");
        assert_eq!(small, "hello");
        let huge = "a".repeat(120_000);
        let limited = limiter.limit(&huge);
        assert!(limited.contains("[FILE_TOO_LARGE]: The combined read_files output exceeded"));
        assert!(limited.contains("100,000 character hard limit"));
    }

    #[test]
    fn markdown_fence_is_stripped_once() {
        assert_eq!(
            clean_markdown_code_block("```rust\nfn main() {}\n```"),
            "fn main() {}"
        );
        assert_eq!(clean_markdown_code_block("plain"), "plain");
    }

    #[test]
    fn bounded_patch_has_hunks_and_slices_cleanly() {
        let patch = create_bounded_patch("a.rs", "one\ntwo\n", "one\nthree\n");
        assert!(patch.contains("--- a.rs"));
        assert!(patch.contains("@@"));
        let hunk = hunk_only(&patch).expect("hunk");
        assert!(hunk.starts_with("@@"));
        assert!(hunk.contains("-two"));
        assert!(hunk.contains("+three"));
        assert!(hunk_only(&create_bounded_patch("a.rs", "same", "same")).is_none());
    }

    #[test]
    fn truncated_rewrite_guard_catches_cut_off_copies() {
        let old: String = (0..40).map(|i| format!("line {i}\n")).collect();
        let old = format!("fn main() {{\n{old}}}\n");
        assert!(detect_truncated_rewrite(&old, "fn main() {\n  let x = foo(\n").is_some());
        assert!(detect_truncated_rewrite(&old, &old).is_none());
        let cut = detect_truncated_rewrite(&old, "fn main() {\n  x(\n").unwrap();
        let message = truncated_rewrite_message("src/a.rs", &cut);
        assert!(message.contains("Refused to write `src/a.rs`"));
        assert!(message.contains("1 unclosed bracket"));
    }
}
