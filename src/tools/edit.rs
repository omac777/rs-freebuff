//! Local file-editing tools: `write_file`, `str_replace`, and `apply_patch`.
//! Ported from `packages/agent-runtime/src/process-file-block.ts`,
//! `process-str-replace.ts`, `generate-diffs-prompt.ts`,
//! `sdk/src/tools/change-file.ts`, and `sdk/src/tools/apply-patch.ts`.

use std::fs;
use std::path::Path;

use regex::Regex;
use serde_json::{Value, json};

use crate::tools::files::{ReadFileRequest, get_files};
use crate::tools::paths::resolve_file_path;
use crate::tools::text::{
    FILE_READ_DOES_NOT_EXIST, FILE_READ_ERROR, FILE_READ_IGNORED, FILE_READ_OUTSIDE_PROJECT,
    FILE_READ_TOO_LARGE, clean_markdown_code_block, create_bounded_patch, detect_truncated_rewrite,
    has_crlf, hunk_only, normalize_line_endings, truncated_rewrite_message,
};

use super::{ToolError, ToolOutputPart};

const FILE_CONTENT_UNCHANGED_MESSAGE: &str = "The new content was the same as the old content, skipping. The file already has exactly this content, so do not send this write again: continue with the next task, or end your turn.";
const PATCH_MAX_EDIT_LINES_USIZE: usize = 2_000;

fn json_part(value: Value) -> Vec<ToolOutputPart> {
    vec![ToolOutputPart::Json(value)]
}

fn is_hidden_read_status(content: &str) -> bool {
    [
        FILE_READ_DOES_NOT_EXIST,
        FILE_READ_IGNORED,
        FILE_READ_OUTSIDE_PROJECT,
        FILE_READ_TOO_LARGE,
        FILE_READ_ERROR,
    ]
    .iter()
    .any(|status| content.starts_with(status))
}

/// Read a file for editing, without display limits or env policy.
pub(crate) fn read_optional_file(cwd: &Path, file_path: &str) -> Option<String> {
    let requests = vec![ReadFileRequest {
        path: file_path.to_string(),
        offset: None,
        limit: None,
    }];
    let files = get_files(cwd, &requests, None, false, false);
    files
        .into_iter()
        .next()
        .and_then(|entry| (!is_hidden_read_status(&entry.content)).then_some(entry.content))
}

fn ensure_parent_directory(file_path: &Path) -> std::io::Result<()> {
    if let Some(parent) = file_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    Ok(())
}

// ------------------------------------------------------------------- write_file

/// Keep the patch in the file's own line ending. The `\ No newline` marker and
/// the line before it keep a bare `\n`.
fn with_patch_line_endings(patch: &str, line_ending: &str) -> String {
    if line_ending == "\n" {
        return patch.to_string();
    }
    let lines: Vec<&str> = patch.split('\n').collect();
    let mut out = String::new();
    for (index, line) in lines.iter().enumerate() {
        if index == lines.len() - 1 {
            out.push_str(line);
            continue;
        }
        let next_is_marker = lines.get(index + 1).is_some_and(|next| next.starts_with('\\'));
        let ending = if line.starts_with('\\') || next_is_marker {
            "\n"
        } else {
            line_ending
        };
        out.push_str(line);
        out.push_str(ending);
    }
    out
}

fn patch_applies_to_original(initial_content: &str, line_ending: &str) -> bool {
    if line_ending == "\n" {
        return true;
    }
    let mixed = has_crlf(initial_content)
        && initial_content
            .char_indices()
            .any(|(index, ch)| ch == '\n' && (index == 0 || !initial_content[..index].ends_with('\r')));
    mixed || !initial_content.ends_with('\n')
}

pub fn write_file(cwd: &Path, input: &Value) -> Result<Vec<ToolOutputPart>, ToolError> {
    let path = input
        .get("path")
        .and_then(Value::as_str)
        .filter(|path| !path.is_empty())
        .ok_or_else(|| ToolError::new("Path cannot be empty"))?;
    let content = input
        .get("content")
        .and_then(Value::as_str)
        .ok_or_else(|| ToolError::new("Invalid input for write_file: content must be a string."))?;
    let file_content = content.strip_prefix('\n').unwrap_or(content);
    let resolved = resolve_file_path(cwd, path);
    let initial_content = read_optional_file(cwd, path);

    let Some(initial_content) = initial_content else {
        let clean_content = clean_markdown_code_block(file_content);
        if let Err(error) = ensure_parent_directory(&resolved.full_path)
            .and_then(|()| fs::write(&resolved.full_path, &clean_content))
        {
            return Err(ToolError::new(format!(
                "Failed to write to file: {error}"
            )));
        }
        return Ok(json_part(json!({
            "file": resolved.relative_path,
            "message": "Created file successfully.",
        })));
    };

    if file_content == initial_content {
        return Ok(json_part(json!({
            "file": resolved.relative_path,
            "errorMessage": FILE_CONTENT_UNCHANGED_MESSAGE,
        })));
    }

    let line_ending = if has_crlf(&initial_content) { "\r\n" } else { "\n" };
    let normalized_initial = normalize_line_endings(&initial_content);
    let normalized_new = normalize_line_endings(file_content);

    if let Some(rewrite) = detect_truncated_rewrite(&normalized_initial, &normalized_new) {
        return Ok(json_part(json!({
            "file": resolved.relative_path,
            "errorMessage": truncated_rewrite_message(path, &rewrite),
        })));
    }

    let patch = create_bounded_patch(path, &normalized_initial, &normalized_new);
    let Some(hunk) = hunk_only(&patch) else {
        return Ok(json_part(json!({
            "file": resolved.relative_path,
            "errorMessage": FILE_CONTENT_UNCHANGED_MESSAGE,
        })));
    };
    let updated_content = normalized_new.replace('\n', line_ending);
    if let Err(error) = fs::write(&resolved.full_path, &updated_content) {
        return Err(ToolError::new(format!("Failed to write to file: {error}")));
    }
    let patch_line_endings = with_patch_line_endings(&hunk, line_ending);
    let message = if patch_applies_to_original(&initial_content, line_ending) {
        let _ = patch_line_endings;
        "String replace applied successfully."
    } else {
        "Overwrote file successfully."
    };
    Ok(json_part(json!({
        "file": resolved.relative_path,
        "message": message,
    })))
}

// ------------------------------------------------------------------ str_replace

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replacement {
    pub old_string: String,
    pub new_string: String,
    pub allow_multiple: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StrReplaceSuccess {
    pub path: String,
    pub content: String,
    pub patch: String,
    pub messages: Vec<String>,
}

enum MatchOutcome {
    Found {
        old_str: String,
        new_str: Option<String>,
    },
    NotFound(String),
}

fn count_occurrences(content: &str, search: &str) -> usize {
    if search.is_empty() {
        return 0;
    }
    content.matches(search).count()
}

fn multiple_occurrences_error(old_str: &str, count: usize) -> String {
    format!(
        "Found {count} occurrences of {} in the file. Please try again with a longer (more specified) old string or set allowMultiple to true.",
        serde_json::to_string(old_str).unwrap_or_default()
    )
}

/// Port of `tryToDoStringReplacementWithExtraIndentation`.
fn try_extra_indentation(
    old_file_content: &str,
    search_content: &str,
    replace_content: &str,
) -> Option<(String, String)> {
    for count in 1..=12usize {
        let pad = " ".repeat(count);
        let search: String = search_content
            .split('\n')
            .map(|line| if line.is_empty() { String::new() } else { format!("{pad}{line}") })
            .collect::<Vec<_>>()
            .join("\n");
        if old_file_content.contains(&search) {
            let replace: String = replace_content
                .split('\n')
                .map(|line| if line.is_empty() { String::new() } else { format!("{pad}{line}") })
                .collect::<Vec<_>>()
                .join("\n");
            return Some((search, replace));
        }
    }
    for count in 1..=6usize {
        let pad = "\t".repeat(count);
        let search: String = search_content
            .split('\n')
            .map(|line| if line.is_empty() { String::new() } else { format!("{pad}{line}") })
            .collect::<Vec<_>>()
            .join("\n");
        if old_file_content.contains(&search) {
            let replace: String = replace_content
                .split('\n')
                .map(|line| if line.is_empty() { String::new() } else { format!("{pad}{line}") })
                .collect::<Vec<_>>()
                .join("\n");
            return Some((search, replace));
        }
    }
    None
}

fn indent_of(line: &str) -> String {
    line.chars().take_while(|ch| ch.is_whitespace()).collect()
}

fn reindent(line: &str, from: &str, to: &str) -> String {
    if let Some(rest) = to.strip_prefix(from) {
        return format!("{rest}{line}");
    }
    if from.starts_with(to) {
        let extra = from.len() - to.len();
        let indent_len = indent_of(line).len();
        let skip = extra.min(indent_len);
        return line.chars().skip(skip).collect();
    }
    if let Some(rest) = line.strip_prefix(from) {
        return format!("{to}{rest}");
    }
    line.to_string()
}

#[allow(clippy::too_many_arguments)]
fn align_with_file(
    content: &str,
    start: usize,
    matched: &str,
    old_str: &str,
    new_str: &str,
) -> (String, String) {
    let chars: Vec<char> = content.chars().collect();
    let mut new_str = new_str.to_string();
    let mut from = start;
    let line_start = if start == 0 {
        0
    } else {
        chars[..start]
            .iter()
            .rposition(|ch| *ch == '\n')
            .map(|index| index + 1)
            .unwrap_or(0)
    };
    let file_indent: String = chars[line_start..start].iter().collect();

    if !file_indent.chars().any(|ch| !ch.is_whitespace()) {
        let lead_len = old_str.chars().take_while(|ch| ch.is_whitespace()).count();
        let lead: String = old_str.chars().take(lead_len).collect();
        let blank_len = lead.rfind('\n').map(|index| index + 1).unwrap_or(0);
        let blank_lines: String = lead.chars().take(blank_len).collect();
        let old_indent: String = lead.chars().skip(blank_len).collect();
        if let Some(rest) = new_str.strip_prefix(&blank_lines) {
            new_str = rest.to_string();
        }

        let old_after_blank: String = old_str.chars().skip(blank_len).collect();
        let old_trimmed = old_after_blank.trim_end();
        let old_lines: Vec<&str> = old_trimmed.split('\n').collect();
        let file_content: String = format!("{file_indent}{matched}");
        let file_lines: Vec<&str> = file_content.split('\n').collect();
        let all_lines = (!old_indent.is_empty() || old_lines.len() > 1)
            && old_lines.len() == file_lines.len()
            && old_lines.iter().zip(file_lines.iter()).all(|(line, file_line)| {
                if line.trim().is_empty() {
                    return true;
                }
                let ours = indent_of(line);
                let theirs = indent_of(file_line);
                reindent(&ours, &old_indent, &file_indent) == theirs
                    && reindent(&theirs, &file_indent, &old_indent) == ours
            });
        new_str = new_str
            .split('\n')
            .enumerate()
            .map(|(index, line)| {
                if !line.trim().is_empty() && (index == 0 || all_lines) {
                    reindent(line, &old_indent, &file_indent)
                } else {
                    line.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("\n");

        if let Some(rest) = new_str.strip_prefix(&file_indent) {
            new_str = rest.to_string();
        } else if !lead.is_empty() {
            from = line_start;
        }
    }

    let matched_chars = matched.chars().count();
    let end = start + matched_chars;
    let old_trimmed_chars = old_str.trim_end().chars().count();
    let old_tail: String = old_str.chars().skip(old_trimmed_chars).collect();
    let tail: Vec<char> = chars.iter().skip(end).take(200).cloned().collect();
    let mut position = 0usize;
    while position < tail.len() && tail[position].is_whitespace() && tail[position] != '\n' {
        position += 1;
    }
    let next_blank_line = position < tail.len() && tail[position] == '\n';
    if old_tail.contains('\n') && new_str.ends_with('\n') && next_blank_line {
        new_str.pop();
    }

    let aligned_old: String = chars[from..end.min(chars.len())].iter().collect();
    (aligned_old, new_str)
}

fn fuzzy_match(
    initial_content: &str,
    old_str: &str,
    new_str: &str,
) -> Option<(String, String, usize)> {
    if let Some((search, replace)) = try_extra_indentation(initial_content, old_str, new_str) {
        let count = count_occurrences(initial_content, &search);
        return Some((search, replace, count));
    }

    let no_whitespace_search: String = old_str.chars().filter(|ch| !ch.is_whitespace()).collect();
    if no_whitespace_search.is_empty() {
        return None;
    }
    let content_chars: Vec<char> = initial_content.chars().collect();
    let no_whitespace_old: String = content_chars
        .iter()
        .filter(|ch| !ch.is_whitespace())
        .collect();
    let byte_index = no_whitespace_old.find(&no_whitespace_search)?;
    let non_whitespace_index = no_whitespace_old[..byte_index].chars().count();

    let mut real_index = 0usize;
    let mut non_whitespace_count = 0usize;
    while non_whitespace_count < non_whitespace_index {
        if !content_chars[real_index].is_whitespace() {
            non_whitespace_count += 1;
        }
        real_index += 1;
    }
    while real_index < content_chars.len() && content_chars[real_index].is_whitespace() {
        real_index += 1;
    }
    let target_chars = no_whitespace_search.chars().count();
    let mut search_length = 0usize;
    let mut non_whitespace_search_count = 0usize;
    while non_whitespace_search_count < target_chars
        && real_index + search_length < content_chars.len()
    {
        if !content_chars[real_index + search_length].is_whitespace() {
            non_whitespace_search_count += 1;
        }
        search_length += 1;
    }
    let actual_content: String = content_chars[real_index..real_index + search_length]
        .iter()
        .collect();
    let (aligned_old, aligned_new) = align_with_file(
        initial_content,
        real_index,
        &actual_content,
        old_str,
        new_str,
    );
    let count = count_occurrences(&no_whitespace_old, &no_whitespace_search);
    Some((aligned_old, aligned_new, count))
}

const HINT_MAX_LINES: usize = 20;
const HINT_MAX_LINE_CHARS: usize = 200;
const HINT_MAX_CHARS: usize = 2_000;
const HINT_MIN_KEY_CHARS: usize = 4;

fn line_key(line: &str) -> String {
    let replaced = line
        .replace(['\u{2018}', '\u{2019}'], "'")
        .replace(['\u{201c}', '\u{201d}'], "\"");
    replaced.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn closest_match_hint(content: &str, old_str: &str) -> Option<String> {
    let old_lines: Vec<&str> = old_str.split('\n').collect();
    let mut old_keys = std::collections::HashSet::new();
    for line in &old_lines {
        let key = line_key(line);
        if key.chars().count() >= HINT_MIN_KEY_CHARS {
            old_keys.insert(key);
        }
    }
    if old_keys.is_empty() {
        return None;
    }
    let file_lines: Vec<&str> = content.split('\n').collect();
    let hits: Vec<i64> = file_lines
        .iter()
        .map(|line| i64::from(old_keys.contains(&line_key(line))))
        .collect();
    let window = old_lines.len().min(file_lines.len());
    let mut sum = 0i64;
    let mut best = 0i64;
    let mut best_start = 0usize;
    for (index, hit) in hits.iter().enumerate() {
        sum += hit - if index >= window { hits[index - window] } else { 0 };
        if sum > best {
            best = sum;
            best_start = (index + 1).saturating_sub(window);
        }
    }
    let threshold = old_keys.len().div_ceil(2) as i64;
    if best < threshold {
        return None;
    }
    let from = best_start.saturating_sub(1);
    let to = file_lines
        .len()
        .min(best_start + window + 1)
        .min(from + HINT_MAX_LINES);
    let width = to.to_string().len();
    let mut body = String::new();
    for (index, line) in file_lines[from..to].iter().enumerate() {
        let line = if line.chars().count() > HINT_MAX_LINE_CHARS {
            let kept: String = line.chars().take(HINT_MAX_LINE_CHARS).collect();
            format!("{kept}…")
        } else {
            (*line).to_string()
        };
        let number = format!("{}", from + index + 1);
        let padded = format!("{number:>width$}");
        let row = format!("{padded} | {line}\n");
        if body.chars().count() + row.chars().count() > HINT_MAX_CHARS {
            break;
        }
        body.push_str(&row);
    }
    let region: String = file_lines[best_start..(best_start + window).min(file_lines.len())]
        .join("\n");
    let has_lookalike = region.chars().any(|ch| {
        matches!(
            ch,
            '\u{2018}' | '\u{2019}' | '\u{201c}' | '\u{201d}' | '\u{00a0}'
        )
    });
    let old_has_lookalike = old_str.chars().any(|ch| {
        matches!(
            ch,
            '\u{2018}' | '\u{2019}' | '\u{201c}' | '\u{201d}' | '\u{00a0}'
        )
    });
    let lookalike_note = if has_lookalike && !old_has_lookalike {
        " These lines contain curly quotes or non-breaking spaces where your old string has plain ones; copy them exactly."
    } else {
        ""
    };
    Some(format!(
        "The closest matching lines in the file are below (the line numbers and \" | \" are not part of the file). They may not be the place you meant.{lookalike_note}\n{}",
        body.trim_end()
    ))
}

fn try_match_old_str(
    initial_content: &str,
    old_str: &str,
    new_str: &str,
    allow_multiple: bool,
) -> MatchOutcome {
    let count = count_occurrences(initial_content, old_str);
    if count == 1 {
        return MatchOutcome::Found {
            old_str: old_str.to_string(),
            new_str: None,
        };
    }
    if !allow_multiple && count > 1 {
        return MatchOutcome::NotFound(multiple_occurrences_error(old_str, count));
    }
    if allow_multiple && count > 1 {
        return MatchOutcome::Found {
            old_str: old_str.to_string(),
            new_str: None,
        };
    }

    if let Some((fuzzy_old, fuzzy_new, fuzzy_count)) =
        fuzzy_match(initial_content, old_str, new_str)
    {
        if !allow_multiple && fuzzy_count > 1 {
            return MatchOutcome::NotFound(multiple_occurrences_error(old_str, fuzzy_count));
        }
        return MatchOutcome::Found {
            old_str: fuzzy_old,
            new_str: Some(fuzzy_new),
        };
    }

    let hint = closest_match_hint(initial_content, old_str);
    let mut message = format!(
        "The old string {} was not found in the file, skipping. Please try again with a different old string that matches the file content exactly.",
        serde_json::to_string(old_str).unwrap_or_default()
    );
    if let Some(hint) = hint {
        message.push_str("\n\n");
        message.push_str(&hint);
    }
    MatchOutcome::NotFound(message)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StrReplaceOutcome {
    Success(StrReplaceSuccess),
    Error { path: String, error: String },
}

/// Port of `processStrReplace`.
pub fn process_str_replace(
    path: &str,
    replacements: &[Replacement],
    initial_content: Option<&str>,
) -> StrReplaceOutcome {
    let Some(initial_content) = initial_content else {
        return StrReplaceOutcome::Error {
            path: path.to_string(),
            error: "The file does not exist, skipping. Please use the write_file tool to create the file.".to_string(),
        };
    };

    let mut current_content = initial_content.to_string();
    let mut messages: Vec<String> = Vec::new();
    let line_ending = if has_crlf(&current_content) { "\r\n" } else { "\n" };

    for replacement in replacements {
        if replacement.old_string.is_empty() {
            messages.push(
                "The old string was empty, which does not match any content, skipping."
                    .to_string(),
            );
            continue;
        }
        let normalized_current = normalize_line_endings(&current_content);
        let normalized_old = normalize_line_endings(&replacement.old_string);
        let normalized_new = normalize_line_endings(&replacement.new_string);

        if normalized_old == normalized_new {
            messages.push(
                "The old string and the new string are identical, so this replacement changes nothing. If the file already has the text you want, this edit is done; otherwise send a new string that differs from the old one."
                    .to_string(),
            );
            continue;
        }

        match try_match_old_str(
            &normalized_current,
            &normalized_old,
            &normalized_new,
            replacement.allow_multiple,
        ) {
            MatchOutcome::Found { old_str, new_str } => {
                let replacement_text = new_str.unwrap_or_else(|| normalized_new.clone());
                current_content = normalized_current.replace(&old_str, &replacement_text);
            }
            MatchOutcome::NotFound(error) => {
                messages.push(error);
                current_content = normalized_current;
            }
        }
    }

    current_content = current_content.replace('\n', line_ending);

    if initial_content == current_content {
        messages.push("No change to the file".to_string());
        return StrReplaceOutcome::Error {
            path: path.to_string(),
            error: messages.join("\n\n"),
        };
    }

    let patch = create_bounded_patch(
        path,
        &normalize_line_endings(initial_content),
        &normalize_line_endings(&current_content),
    );
    let patch = hunk_only(&patch).unwrap_or(patch);
    StrReplaceOutcome::Success(StrReplaceSuccess {
        path: path.to_string(),
        content: current_content,
        patch,
        messages,
    })
}

pub fn str_replace(cwd: &Path, input: &Value) -> Result<Vec<ToolOutputPart>, ToolError> {
    let path = input
        .get("path")
        .and_then(Value::as_str)
        .filter(|path| !path.is_empty())
        .ok_or_else(|| ToolError::new("Path cannot be empty"))?;
    let Some(raw_replacements) = input.get("replacements").and_then(Value::as_array) else {
        return Err(ToolError::new(
            "Invalid input for str_replace: replacements must be an array.",
        ));
    };
    if raw_replacements.is_empty() {
        return Err(ToolError::new("Replacements cannot be empty"));
    }
    let mut replacements = Vec::new();
    for raw in raw_replacements {
        let object = raw
            .as_object()
            .ok_or_else(|| ToolError::new("Invalid input for str_replace: each replacement must be an object."))?;
        let old_string = object
            .get("oldString")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::new("Invalid input for str_replace: oldString must be a string."))?;
        if old_string.is_empty() {
            return Err(ToolError::new("oldString cannot be empty"));
        }
        let new_string = object
            .get("newString")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let allow_multiple = object
            .get("allowMultiple")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        replacements.push(Replacement {
            old_string: old_string.to_string(),
            new_string,
            allow_multiple,
        });
    }

    let resolved = resolve_file_path(cwd, path);
    let initial_content = read_optional_file(cwd, path);
    match process_str_replace(path, &replacements, initial_content.as_deref()) {
        StrReplaceOutcome::Error { error, .. } => Ok(json_part(json!({
            "file": resolved.relative_path,
            "errorMessage": error,
        }))),
        StrReplaceOutcome::Success(success) => {
            if let Err(error) = fs::write(&resolved.full_path, &success.content) {
                return Ok(json_part(json!({
                    "file": resolved.relative_path,
                    "errorMessage": format!("Failed to write to file: {error}"),
                })));
            }
            let mut parts = success.messages;
            parts.push("String replace applied successfully.".to_string());
            Ok(json_part(json!({
                "file": resolved.relative_path,
                "message": parts.join("\n\n"),
            })))
        }
    }
}

// ------------------------------------------------------------------- apply_patch

const END_PATCH: &str = "*** End Patch";
const END_FILE: &str = "*** End of File";
const END_SECTION_MARKERS: [&str; 5] = [
    END_PATCH,
    "*** Update File:",
    "*** Delete File:",
    "*** Add File:",
    END_FILE,
];
const SECTION_TERMINATORS: [&str; 4] = [
    END_PATCH,
    "*** Update File:",
    "*** Delete File:",
    "*** Add File:",
];

#[derive(Debug, Clone)]
struct Chunk {
    orig_index: i64,
    del_lines: Vec<String>,
    ins_lines: Vec<String>,
}

fn sanitize_unified_diff(raw_diff: &str) -> String {
    let diff_fence = Regex::new(r###"(?is)```diff\r?\n(.*?)\r?\n```"###).expect("valid regex");
    if let Some(captures) = diff_fence.captures(raw_diff) {
        return captures.get(1).map_or("", |group| group.as_str()).to_string();
    }
    let trimmed = raw_diff.trim();
    let fenced =
        Regex::new(r###"(?s)^```(?:[a-zA-Z0-9_-]+)?\r?\n(.*?)\r?\n```$"###).expect("valid regex");
    if let Some(captures) = fenced.captures(trimmed) {
        return captures.get(1).map_or("", |group| group.as_str()).to_string();
    }
    raw_diff.to_string()
}

fn patch_has_intended_changes(diff: &str) -> bool {
    normalize_line_endings(diff).split('\n').any(|line| {
        if line.starts_with("+++") || line.starts_with("---") {
            return false;
        }
        line.starts_with('+') || line.starts_with('-')
    })
}

fn normalize_diff_lines(diff: &str) -> Vec<String> {
    let mut lines: Vec<String> = diff
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line).to_string())
        .collect();
    if lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }
    lines
}

fn is_done(lines: &[String], index: usize, prefixes: &[&str]) -> bool {
    if index >= lines.len() {
        return true;
    }
    let line = &lines[index];
    prefixes.iter().any(|prefix| line.starts_with(prefix))
}

fn is_wrapped_at_header(line: &str) -> bool {
    let header = Regex::new(r###"^@@.*@@(?: .*)?$"###).expect("valid regex");
    header.is_match(line)
}

fn parse_create_diff(lines: &[String]) -> Result<String, String> {
    let filtered: Vec<String> = lines
        .iter()
        .filter(|line| {
            !line.starts_with("---")
                && !line.starts_with("+++")
                && !line.starts_with("@@")
                && !line.starts_with("***")
        })
        .cloned()
        .collect();
    let mut parser_lines = filtered;
    parser_lines.push(END_PATCH.to_string());
    let mut index = 0usize;
    let mut output: Vec<String> = Vec::new();
    while !is_done(&parser_lines, index, &SECTION_TERMINATORS) {
        let line = parser_lines[index].clone();
        index += 1;
        let Some(rest) = line.strip_prefix('+') else {
            return Err(format!("Invalid Add File Line: {line}"));
        };
        output.push(rest.to_string());
    }
    Ok(output.join("\n"))
}

fn advance_cursor_to_anchor(
    anchor: &str,
    input_lines: &[String],
    mut cursor: usize,
    fuzz: &mut i64,
) -> usize {
    let mut found = false;
    let cursor_slice_end = cursor.min(input_lines.len());
    if !input_lines[..cursor_slice_end].iter().any(|line| line == anchor) {
        for (index, line) in input_lines.iter().enumerate().skip(cursor) {
            if line == anchor {
                cursor = index + 1;
                found = true;
                break;
            }
        }
    }
    if !found {
        let trimmed_anchor = anchor.trim();
        let cursor_slice_end = cursor.min(input_lines.len());
        if !input_lines[..cursor_slice_end]
            .iter()
            .any(|line| line.trim() == trimmed_anchor)
        {
            for (index, line) in input_lines.iter().enumerate().skip(cursor) {
                if line.trim() == trimmed_anchor {
                    cursor = index + 1;
                    *fuzz += 1;
                    break;
                }
            }
        }
    }
    cursor
}

struct Section {
    next_context: Vec<String>,
    section_chunks: Vec<Chunk>,
    end_index: usize,
    eof: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SectionMode {
    Keep,
    Add,
    Delete,
}

fn read_section(lines: &[String], start_index: usize) -> Result<Section, String> {
    let mut context: Vec<String> = Vec::new();
    let mut del_lines: Vec<String> = Vec::new();
    let mut ins_lines: Vec<String> = Vec::new();
    let mut section_chunks: Vec<Chunk> = Vec::new();
    let mut mode = SectionMode::Keep;
    let mut index = start_index;
    let orig_index = index;

    while index < lines.len() {
        let raw = &lines[index];
        if raw.starts_with("@@")
            || raw.starts_with(END_PATCH)
            || raw.starts_with("*** Update File:")
            || raw.starts_with("*** Delete File:")
            || raw.starts_with("*** Add File:")
            || raw.starts_with(END_FILE)
        {
            break;
        }
        if raw == "***" {
            break;
        }
        if raw.starts_with("***") {
            return Err(format!("Invalid Line: {raw}"));
        }
        index += 1;
        let last_mode = mode;
        let mut line = raw.as_str();
        if line.is_empty() {
            line = " ";
        }
        mode = match line.as_bytes()[0] {
            b'+' => SectionMode::Add,
            b'-' => SectionMode::Delete,
            b' ' => SectionMode::Keep,
            _ => return Err(format!("Invalid Line: {line}")),
        };
        let line = &line[1..];

        let switching_to_context = mode == SectionMode::Keep && last_mode != mode;
        if switching_to_context && (!ins_lines.is_empty() || !del_lines.is_empty()) {
            section_chunks.push(Chunk {
                orig_index: context.len() as i64 - del_lines.len() as i64,
                del_lines: std::mem::take(&mut del_lines),
                ins_lines: std::mem::take(&mut ins_lines),
            });
        }
        match mode {
            SectionMode::Delete => {
                del_lines.push(line.to_string());
                context.push(line.to_string());
            }
            SectionMode::Add => ins_lines.push(line.to_string()),
            SectionMode::Keep => context.push(line.to_string()),
        }
    }

    if !ins_lines.is_empty() || !del_lines.is_empty() {
        section_chunks.push(Chunk {
            orig_index: context.len() as i64 - del_lines.len() as i64,
            del_lines,
            ins_lines,
        });
    }

    if index < lines.len() && lines[index] == END_FILE {
        index += 1;
        return Ok(Section {
            next_context: context,
            section_chunks,
            end_index: index,
            eof: true,
        });
    }
    if index == orig_index {
        let line = lines.get(index).map(String::as_str).unwrap_or("");
        return Err(format!("Nothing in this section - index={index} {line}"));
    }
    Ok(Section {
        next_context: context,
        section_chunks,
        end_index: index,
        eof: false,
    })
}

fn equals_slice(
    source: &[String],
    target: &[String],
    start: usize,
    map: impl Fn(&str) -> String,
) -> bool {
    if start + target.len() > source.len() {
        return false;
    }
    target
        .iter()
        .enumerate()
        .all(|(offset, item)| map(&source[start + offset]) == map(item))
}

fn find_context_core(lines: &[String], context: &[String], start: usize) -> (i64, i64) {
    if context.is_empty() {
        return (start as i64, 0);
    }
    for index in start..lines.len() {
        if equals_slice(lines, context, index, |value| value.to_string()) {
            return (index as i64, 0);
        }
    }
    for index in start..lines.len() {
        if equals_slice(lines, context, index, |value| value.trim_end().to_string()) {
            return (index as i64, 1);
        }
    }
    for index in start..lines.len() {
        if equals_slice(lines, context, index, |value| value.trim().to_string()) {
            return (index as i64, 100);
        }
    }
    (-1, 0)
}

fn find_context(lines: &[String], context: &[String], start: usize, eof: bool) -> (i64, i64) {
    if eof {
        let end_start = lines.len().saturating_sub(context.len());
        let end_match = find_context_core(lines, context, end_start);
        if end_match.0 != -1 {
            return end_match;
        }
        let fallback = find_context_core(lines, context, start);
        return (fallback.0, fallback.1 + 10_000);
    }
    find_context_core(lines, context, start)
}

fn parse_update_diff(lines: &[String], input: &str) -> Result<(Vec<Chunk>, i64), String> {
    let mut parser_lines = lines.to_vec();
    parser_lines.push(END_PATCH.to_string());
    let mut index = 0usize;
    let mut fuzz = 0i64;
    let input_lines: Vec<String> = input.split('\n').map(str::to_string).collect();
    let mut chunks: Vec<Chunk> = Vec::new();
    let mut cursor = 0usize;

    while !is_done(&parser_lines, index, &END_SECTION_MARKERS) {
        let line = parser_lines.get(index).cloned().unwrap_or_default();
        let mut anchor = String::new();
        let has_bare_header = line == "@@";
        let has_wrapped_header = is_wrapped_at_header(&line);
        let has_anchor_header = line.starts_with("@@ ") && !has_wrapped_header;
        let has_any_header = has_bare_header || has_wrapped_header || has_anchor_header;

        if has_anchor_header {
            anchor = line[3..].to_string();
            index += 1;
        } else if has_bare_header || has_wrapped_header {
            index += 1;
        }

        if !(has_any_header || cursor == 0) {
            return Err(format!(
                "Invalid Line:\n{}",
                parser_lines.get(index).map(String::as_str).unwrap_or("")
            ));
        }

        if !anchor.trim().is_empty() {
            cursor = advance_cursor_to_anchor(&anchor, &input_lines, cursor, &mut fuzz);
        }

        let section = read_section(&parser_lines, index)?;
        let (new_index, context_fuzz) =
            find_context(&input_lines, &section.next_context, cursor, section.eof);
        if new_index == -1 {
            let next_context_text = section.next_context.join("\n");
            if section.eof {
                return Err(format!("Invalid EOF Context {cursor}:\n{next_context_text}"));
            }
            return Err(format!("Invalid Context {cursor}:\n{next_context_text}"));
        }
        fuzz += context_fuzz;
        for chunk in section.section_chunks {
            chunks.push(Chunk {
                orig_index: chunk.orig_index + new_index,
                del_lines: chunk.del_lines,
                ins_lines: chunk.ins_lines,
            });
        }
        cursor = (new_index as usize) + section.next_context.len();
        index = section.end_index;
    }
    Ok((chunks, fuzz))
}

fn apply_chunks(input: &str, chunks: &[Chunk]) -> Result<String, String> {
    let original_lines: Vec<&str> = input.split('\n').collect();
    let mut destination: Vec<String> = Vec::new();
    let mut original_index: i64 = 0;

    for chunk in chunks {
        if chunk.orig_index > original_lines.len() as i64 {
            return Err(format!(
                "applyDiff: chunk.origIndex {} > input length {}",
                chunk.orig_index,
                original_lines.len()
            ));
        }
        if original_index > chunk.orig_index {
            return Err(format!(
                "applyDiff: overlapping chunk at {} (cursor {original_index})",
                chunk.orig_index
            ));
        }
        destination.extend(
            original_lines[original_index as usize..chunk.orig_index as usize]
                .iter()
                .map(|line| (*line).to_string()),
        );
        original_index = chunk.orig_index;
        destination.extend(chunk.ins_lines.iter().cloned());
        original_index += chunk.del_lines.len() as i64;
    }
    destination.extend(
        original_lines[original_index as usize..]
            .iter()
            .map(|line| (*line).to_string()),
    );
    Ok(destination.join("\n"))
}

#[derive(Clone, Copy)]
enum DiffMode {
    Default,
    Create,
}

fn apply_diff(input: &str, diff: &str, mode: DiffMode) -> Result<String, String> {
    let diff_lines = normalize_diff_lines(diff);
    match mode {
        DiffMode::Create => parse_create_diff(&diff_lines),
        DiffMode::Default => {
            let (chunks, _fuzz) = parse_update_diff(&diff_lines, input)?;
            apply_chunks(input, &chunks)
        }
    }
}

fn is_consistently_crlf(input: &str) -> bool {
    let has_crlf = input.contains("\r\n");
    let has_bare_lf = input
        .char_indices()
        .any(|(index, ch)| ch == '\n' && (index == 0 || !input[..index].ends_with('\r')));
    has_crlf && !has_bare_lf
}

fn preserve_original_line_endings(original: &str, patched: &str) -> String {
    if !is_consistently_crlf(original) {
        return patched.to_string();
    }
    normalize_line_endings(patched).replace('\n', "\r\n")
}

struct PatchResult {
    patched: Option<String>,
    attempted_strategies: Vec<String>,
    last_error: Option<String>,
}

fn try_apply_patch_with_fallbacks(old_content: &str, diff: &str) -> PatchResult {
    let normalized_old = normalize_line_endings(old_content);
    let normalized_diff = normalize_line_endings(diff);
    let with_dash = |text: &str| -> String {
        if text.ends_with('\n') {
            text.to_string()
        } else {
            format!("{text}\n")
        }
    };
    let without_dash = |text: &str| -> String {
        text.strip_suffix('\n').unwrap_or(text).to_string()
    };
    let attempts = [
        ("codex_like", normalized_old.clone()),
        ("with_trailing_newline", with_dash(&normalized_old)),
        ("without_trailing_newline", without_dash(&normalized_old)),
    ];
    let mut attempted = Vec::new();
    let mut last_error: Option<String> = None;
    let mut seen: std::collections::HashSet<(String, String)> = std::collections::HashSet::new();

    for (name, source) in attempts {
        if !seen.insert((source.clone(), normalized_diff.clone())) {
            continue;
        }
        attempted.push(name.to_string());
        match apply_diff(&source, &normalized_diff, DiffMode::Default) {
            Ok(patched) => {
                if patch_has_intended_changes(&normalized_diff) && patched == source {
                    last_error = Some("Patch produced no content changes".to_string());
                    continue;
                }
                return PatchResult {
                    patched: Some(patched),
                    attempted_strategies: attempted,
                    last_error: None,
                };
            }
            Err(error) => last_error = Some(error),
        }
    }
    PatchResult {
        patched: None,
        attempted_strategies: attempted,
        last_error,
    }
}

fn format_patch_failure_message(
    path: &str,
    attempted_strategies: &[String],
    last_error: Option<&str>,
) -> String {
    let mut parts = vec![format!("Failed to apply patch to {path}.")];
    if !attempted_strategies.is_empty() {
        parts.push(format!(
            "Tried strategies: {}.",
            attempted_strategies.join(", ")
        ));
    }
    if let Some(error) = last_error {
        parts.push(format!("Last error: {error}."));
    }
    parts.push(
        "Please re-read the file and generate a patch with exact context lines.".to_string(),
    );
    parts.join(" ")
}

fn success_result(file: &str, action: &str) -> Vec<ToolOutputPart> {
    json_part(json!({
        "message": "Applied 1 patch operation.",
        "applied": [{"file": file, "action": action}],
    }))
}

fn error_result(message: impl Into<String>) -> Vec<ToolOutputPart> {
    json_part(json!({"errorMessage": message.into()}))
}

pub fn apply_patch(cwd: &Path, input: &Value) -> Result<Vec<ToolOutputPart>, ToolError> {
    let Some(operation) = input.get("operation").and_then(Value::as_object) else {
        return Ok(error_result("Missing or invalid operation object."));
    };
    let Some(kind) = operation.get("type").and_then(Value::as_str) else {
        return Err(ToolError::new(
            "Invalid input for apply_patch: operation.type must be create_file, update_file or delete_file.",
        ));
    };
    if !matches!(kind, "create_file" | "update_file" | "delete_file") {
        return Err(ToolError::new(format!(
            "Invalid input for apply_patch: unknown operation type {kind}."
        )));
    }
    let path = operation
        .get("path")
        .and_then(Value::as_str)
        .filter(|path| !path.is_empty())
        .ok_or_else(|| ToolError::new("Path cannot be empty"))?;
    let diff = if kind == "delete_file" {
        None
    } else {
        let diff = operation
            .get("diff")
            .and_then(Value::as_str)
            .filter(|diff| !diff.is_empty())
            .ok_or_else(|| ToolError::new("Diff cannot be empty"))?;
        Some(diff)
    };

    let resolved = resolve_file_path(cwd, path);
    let full_path = resolved.full_path;

    if kind == "create_file" {
        let sanitized = sanitize_unified_diff(diff.unwrap_or(""));
        return match apply_diff("", &sanitized, DiffMode::Create) {
            Ok(content) => match ensure_parent_directory(&full_path)
                .and_then(|()| fs::write(&full_path, content))
            {
                Ok(()) => Ok(success_result(path, "add")),
                Err(error) => Ok(error_result(error.to_string())),
            },
            Err(error) => Ok(error_result(error)),
        };
    }

    if kind == "delete_file" {
        return match fs::remove_file(&full_path) {
            Ok(()) => Ok(success_result(path, "delete")),
            Err(error) => Ok(error_result(error.to_string())),
        };
    }

    let sanitized = sanitize_unified_diff(diff.unwrap_or(""));
    let old_content = match fs::read(&full_path) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(error) => return Ok(error_result(error.to_string())),
    };
    let patch_result = try_apply_patch_with_fallbacks(&old_content, &sanitized);
    let Some(patched) = patch_result.patched else {
        return Ok(error_result(format_patch_failure_message(
            path,
            &patch_result.attempted_strategies,
            patch_result.last_error.as_deref(),
        )));
    };
    let content = preserve_original_line_endings(&old_content, &patched);
    match fs::write(&full_path, content) {
        Ok(()) => Ok(success_result(path, "update")),
        Err(error) => Ok(error_result(error.to_string())),
    }
}

// Keep the line cap constant visible to tests and future callers.
#[allow(dead_code)]
fn patch_line_cap() -> usize {
    PATCH_MAX_EDIT_LINES_USIZE
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_project(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "freebuff-edit-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn write_file_creates_and_overwrites() {
        let dir = temp_project("write");
        let created = write_file(&dir, &json!({"path": "src/a.txt", "content": "\nhello\n"})).unwrap();
        let ToolOutputPart::Json(value) = &created[0] else { panic!() };
        assert_eq!(value["message"], "Created file successfully.");
        assert_eq!(fs::read_to_string(dir.join("src/a.txt")).unwrap(), "hello\n");
        let same = write_file(&dir, &json!({"path": "src/a.txt", "content": "hello\n"})).unwrap();
        let ToolOutputPart::Json(value) = &same[0] else { panic!() };
        assert_eq!(value["errorMessage"], FILE_CONTENT_UNCHANGED_MESSAGE);
        let changed = write_file(&dir, &json!({"path": "src/a.txt", "content": "goodbye\n"})).unwrap();
        let ToolOutputPart::Json(value) = &changed[0] else { panic!() };
        assert_eq!(value["message"], "String replace applied successfully.");
        assert_eq!(fs::read_to_string(dir.join("src/a.txt")).unwrap(), "goodbye\n");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_file_guard_refuses_cut_off_copies() {
        let dir = temp_project("guard");
        let old: String = (0..40).map(|i| format!("line {i};\n")).collect();
        fs::write(dir.join("a.rs"), format!("fn main() {{\n{old}}}\n")).unwrap();
        let result = write_file(&dir, &json!({"path": "a.rs", "content": "fn main() {\n  x(\n"})).unwrap();
        let ToolOutputPart::Json(value) = &result[0] else { panic!() };
        assert!(value["errorMessage"].as_str().unwrap().contains("Refused to write"));
        assert!(fs::read_to_string(dir.join("a.rs")).unwrap().contains("line 39;"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn str_replace_exact_multiple_and_fuzzy() {
        let dir = temp_project("replace");
        fs::write(dir.join("a.txt"), "alpha\nbeta\nalpha\n").unwrap();
        let result = str_replace(
            &dir,
            &json!({"path": "a.txt", "replacements": [{"oldString": "beta", "newString": "gamma"}]}),
        )
        .unwrap();
        let ToolOutputPart::Json(value) = &result[0] else { panic!() };
        assert_eq!(value["message"], "String replace applied successfully.");
        assert_eq!(fs::read_to_string(dir.join("a.txt")).unwrap(), "alpha\ngamma\nalpha\n");

        fs::write(dir.join("b.txt"), "  let x = 1;\n  let y = 2;\n").unwrap();
        let result = str_replace(
            &dir,
            &json!({"path": "b.txt", "replacements": [{"oldString": "let x = 1;", "newString": "let x = 3;"}]}),
        )
        .unwrap();
        let ToolOutputPart::Json(value) = &result[0] else { panic!() };
        assert_eq!(value["message"], "String replace applied successfully.");
        assert!(fs::read_to_string(dir.join("b.txt")).unwrap().contains("let x = 3;"));

        let multiple = process_str_replace(
            "a.txt",
            &[Replacement {
                old_string: "alpha".to_string(),
                new_string: "z".to_string(),
                allow_multiple: false,
            }],
            Some("alpha\nbeta\nalpha\n"),
        );
        assert!(matches!(multiple, StrReplaceOutcome::Error { error, .. } if error.contains("Found 2 occurrences")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_file_preserves_crlf() {
        let dir = temp_project("crlf");
        fs::write(dir.join("a.txt"), "one\r\ntwo\r\n").unwrap();
        let _ = write_file(&dir, &json!({"path": "a.txt", "content": "one\r\nthree\r\n"})).unwrap();
        assert_eq!(fs::read_to_string(dir.join("a.txt")).unwrap(), "one\r\nthree\r\n");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_patch_creates_updates_and_deletes() {
        let dir = temp_project("patch");
        let create = apply_patch(
            &dir,
            &json!({"operation": {"type": "create_file", "path": "x.txt", "diff": "+one\n+two"}}),
        )
        .unwrap();
        let ToolOutputPart::Json(value) = &create[0] else { panic!() };
        assert_eq!(value["applied"][0]["action"], "add");
        assert_eq!(fs::read_to_string(dir.join("x.txt")).unwrap(), "one\ntwo");

        let update = apply_patch(
            &dir,
            &json!({"operation": {"type": "update_file", "path": "x.txt", "diff": "@@\n one\n-two\n+three\n"}}),
        )
        .unwrap();
        let ToolOutputPart::Json(value) = &update[0] else { panic!() };
        assert_eq!(value["applied"][0]["action"], "update");
        assert_eq!(fs::read_to_string(dir.join("x.txt")).unwrap(), "one\nthree");

        let bad = apply_patch(
            &dir,
            &json!({"operation": {"type": "update_file", "path": "x.txt", "diff": "@@\n-missing\n+new\n"}}),
        )
        .unwrap();
        let ToolOutputPart::Json(value) = &bad[0] else { panic!() };
        assert!(value["errorMessage"].as_str().unwrap().contains("Failed to apply patch to x.txt."));

        let delete = apply_patch(
            &dir,
            &json!({"operation": {"type": "delete_file", "path": "x.txt"}}),
        )
        .unwrap();
        let ToolOutputPart::Json(value) = &delete[0] else { panic!() };
        assert_eq!(value["applied"][0]["action"], "delete");
        assert!(!dir.join("x.txt").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn codex_patch_handles_fences_and_end_of_file() {
        let diff = "```diff\n@@\n-one\n+two\n*** End of File\n```";
        let sanitized = sanitize_unified_diff(diff);
        let result = apply_diff("one\nthree", &sanitized, DiffMode::Default).unwrap();
        assert_eq!(result, "two\nthree");
        assert!(sanitize_unified_diff("@@\n-a\n+b").starts_with("@@"));
        assert!(patch_line_cap() >= 2_000);
    }
}
