//! `code_search`: ripgrep-backed search with flag parsing, exec-flag refusal,
//! output-format detection, early stop limits, env-file filtering, and grouped
//! output formatting. Ported from `sdk/src/tools/code-search.ts`,
//! `common/src/util/code-search-flags.ts`, and
//! `common/src/util/format-code-search.ts`.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::{Value, json};

use crate::tools::files::is_sensitive_env_file_path;
use crate::tools::paths::{normalize_path, resolve_file_path};
use crate::tools::text::clip_long_line;

use super::{ToolError, ToolOutputPart};

pub const INCLUDED_HIDDEN_DIRS: [&str; 6] = [
    ".agents", ".claude", ".github", ".gitlab", ".circleci", ".husky",
];
const DEFAULT_MAX_RESULTS: usize = 15;
const GLOBAL_MAX_RESULTS: usize = 250;
const MAX_OUTPUT_STRING_LENGTH: usize = 20_000;
const TIMEOUT_SECONDS: u64 = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeSearchOutputFormat {
    Json,
    Paths,
    Counts,
}

// -------------------------------------------------------------- flag handling

/// Parse the flag string once; quotes group whitespace and are not passed on.
pub fn parse_code_search_flags(flags: Option<&str>) -> Option<Vec<String>> {
    let Some(flags) = flags else {
        return Some(Vec::new());
    };
    if flags.trim().is_empty() {
        return Some(Vec::new());
    }
    let mut tokens = Vec::new();
    let mut token = String::new();
    let mut quote: Option<char> = None;
    let mut token_started = false;
    for character in flags.chars() {
        if let Some(active) = quote {
            if character == active {
                quote = None;
            } else {
                token.push(character);
            }
            token_started = true;
            continue;
        }
        if character == '\'' || character == '"' {
            quote = Some(character);
            token_started = true;
        } else if character.is_whitespace() {
            if token_started {
                tokens.push(std::mem::take(&mut token));
                token_started = false;
            }
        } else {
            token.push(character);
            token_started = true;
        }
    }
    if quote.is_some() {
        return None;
    }
    if token_started {
        tokens.push(token);
    }
    Some(tokens)
}

const RIPGREP_EXEC_LONG_FLAGS: [&str; 4] = ["--pre", "--pre-glob", "--hostname-bin", "--search-zip"];
const RIPGREP_EXEC_SHORT_FLAGS: [char; 1] = ['z'];
const RIPGREP_SHORT_FLAGS_WITH_VALUE: &str = "efEmjgdtTABCMr";

pub fn code_search_exec_flag_refusal(tokens: &[String]) -> Option<String> {
    for token in tokens {
        let mut flag: Option<String> = None;
        if token.starts_with("--") {
            let name = token.split('=').next().unwrap_or(token);
            if RIPGREP_EXEC_LONG_FLAGS.contains(&name) {
                flag = Some(name.to_string());
            }
        } else if let Some(rest) = token.strip_prefix('-') {
            for short in rest.chars() {
                if RIPGREP_EXEC_SHORT_FLAGS.contains(&short) {
                    flag = Some(format!("-{short}"));
                    break;
                }
                if RIPGREP_SHORT_FLAGS_WITH_VALUE.contains(short) {
                    break;
                }
            }
        }
        if let Some(flag) = flag {
            return Some(format!(
                "Code search flag {flag} is not allowed: it makes ripgrep run another program. Search again without it."
            ));
        }
    }
    None
}

const RIPGREP_LONG_FLAGS_WITH_VALUE: [&str; 35] = [
    "--after-context",
    "--before-context",
    "--color",
    "--colors",
    "--context",
    "--context-separator",
    "--dfa-size-limit",
    "--encoding",
    "--engine",
    "--field-context-separator",
    "--field-match-separator",
    "--file",
    "--generate",
    "--glob",
    "--hostname-bin",
    "--hyperlink-format",
    "--iglob",
    "--ignore-file",
    "--max-columns",
    "--max-count",
    "--max-depth",
    "--max-filesize",
    "--path-separator",
    "--pre",
    "--pre-glob",
    "--regex-size-limit",
    "--regexp",
    "--replace",
    "--sort",
    "--sortr",
    "--threads",
    "--type",
    "--type-add",
    "--type-clear",
    "--type-not",
];

const RIPGREP_LONG_MODE_FLAGS: [(&str, CodeSearchOutputFormat); 5] = [
    ("--json", CodeSearchOutputFormat::Json),
    ("--files-with-matches", CodeSearchOutputFormat::Paths),
    ("--files-without-match", CodeSearchOutputFormat::Paths),
    ("--count", CodeSearchOutputFormat::Counts),
    ("--count-matches", CodeSearchOutputFormat::Counts),
];

const RIPGREP_SHORT_MODE_FLAGS: [(char, CodeSearchOutputFormat); 2] = [
    ('l', CodeSearchOutputFormat::Paths),
    ('c', CodeSearchOutputFormat::Counts),
];

const RIPGREP_NO_RESULTS_LONG_FLAGS: [&str; 7] = [
    "--generate",
    "--help",
    "--no-json",
    "--pcre2-version",
    "--quiet",
    "--type-list",
    "--version",
];
const RIPGREP_NO_RESULTS_SHORT_FLAGS: &str = "hqV";

pub struct OutputFormatDecision {
    pub format: CodeSearchOutputFormat,
    pub lists_files: bool,
    pub refusal: Option<String>,
}

pub fn code_search_output_format(tokens: &[String]) -> OutputFormatDecision {
    let mut format = CodeSearchOutputFormat::Json;
    let mut lists_files = false;
    let mut index = 0usize;
    let mut refusal = None;

    while index < tokens.len() {
        let token = &tokens[index];
        if token == "--" {
            break;
        }
        if token.starts_with("--") {
            let name = token.split('=').next().unwrap_or(token);
            if RIPGREP_NO_RESULTS_LONG_FLAGS.contains(&name) {
                refusal = Some(format!(
                    "Code search flag {name} gives this tool no search results to read. Search again without it."
                ));
                break;
            }
            if name == "--files" {
                lists_files = true;
            }
            if let Some((_, mode)) = RIPGREP_LONG_MODE_FLAGS
                .iter()
                .find(|(flag, _)| *flag == name)
            {
                format = *mode;
                lists_files = false;
            }
            if name == token && RIPGREP_LONG_FLAGS_WITH_VALUE.contains(&name) {
                index += 1;
            }
        } else if let Some(rest) = token.strip_prefix('-') {
            let characters: Vec<char> = rest.chars().collect();
            for (position, short) in characters.iter().enumerate() {
                if RIPGREP_NO_RESULTS_SHORT_FLAGS.contains(*short) {
                    refusal = Some(format!(
                        "Code search flag -{short} gives this tool no search results to read. Search again without it."
                    ));
                    break;
                }
                if let Some((_, mode)) = RIPGREP_SHORT_MODE_FLAGS
                    .iter()
                    .find(|(flag, _)| flag == short)
                {
                    format = *mode;
                    lists_files = false;
                }
                if RIPGREP_SHORT_FLAGS_WITH_VALUE.contains(*short) {
                    if position == characters.len() - 1 {
                        index += 1;
                    }
                    break;
                }
            }
            if refusal.is_some() {
                break;
            }
        }
        index += 1;
    }

    OutputFormatDecision {
        format: if lists_files {
            CodeSearchOutputFormat::Paths
        } else {
            format
        },
        lists_files,
        refusal,
    }
}

// ------------------------------------------------------------ output formatting

fn match_line_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| Regex::new(r###"^(.*?):(\d+):(.*)$"###).expect("valid regex"))
}

fn context_line_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| Regex::new(r###"^(.*?)-(\d+)-(.*)$"###).expect("valid regex"))
}

struct ParsedRipgrepLine<'a> {
    file_path: &'a str,
    line_number: &'a str,
    content: &'a str,
    is_context: bool,
}

fn parse_ripgrep_line(line: &str) -> Option<ParsedRipgrepLine<'_>> {
    if let Some(captures) = match_line_regex().captures(line) {
        return Some(ParsedRipgrepLine {
            file_path: captures.get(1).map_or("", |group| group.as_str()),
            line_number: captures.get(2).map_or("", |group| group.as_str()),
            content: captures.get(3).map_or("", |group| group.as_str()),
            is_context: false,
        });
    }
    let captures = context_line_regex().captures(line)?;
    Some(ParsedRipgrepLine {
        file_path: captures.get(1).map_or("", |group| group.as_str()),
        line_number: captures.get(2).map_or("", |group| group.as_str()),
        content: captures.get(3).map_or("", |group| group.as_str()),
        is_context: true,
    })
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
        if !parsed.file_path.is_empty()
            && !parsed.file_path.starts_with(' ')
            && !parsed.file_path.starts_with('\t')
        {
            if current_file.as_deref() != Some(parsed.file_path) {
                if current_file.is_some() {
                    formatted.push(String::new());
                }
                current_file = Some(parsed.file_path.to_string());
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

// ---------------------------------------------------------------- accumulator

#[derive(Default)]
struct SearchAccumulator {
    order: Vec<String>,
    file_lines: HashMap<String, Vec<String>>,
    file_match_counts: HashMap<String, usize>,
    files_limited: HashSet<String>,
    matches_global: usize,
    counted_matches: usize,
    estimated_output_len: usize,
    json_remainder: String,
    record_remainder: String,
    stderr_buf: String,
    killed_for_limit: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LimitReason {
    Global,
    OutputSize,
}

impl SearchAccumulator {
    fn ensure_file(&mut self, file_path: &str) {
        if !self.file_lines.contains_key(file_path) {
            self.order.push(file_path.to_string());
            self.file_lines.insert(file_path.to_string(), Vec::new());
            self.file_match_counts.insert(file_path.to_string(), 0);
        }
    }

    fn matches_found(&self, format: CodeSearchOutputFormat) -> usize {
        if format == CodeSearchOutputFormat::Counts {
            self.counted_matches
        } else {
            self.matches_global
        }
    }

    fn at_result_limit(&self) -> bool {
        self.matches_global >= GLOBAL_MAX_RESULTS
            || self.estimated_output_len >= MAX_OUTPUT_STRING_LENGTH
    }

    fn limit_reason(&self) -> LimitReason {
        if self.matches_global >= GLOBAL_MAX_RESULTS {
            LimitReason::Global
        } else {
            LimitReason::OutputSize
        }
    }

    fn process_json_event(
        &mut self,
        event: &Value,
        max_results: usize,
    ) -> Option<LimitReason> {
        let event_type = event.get("type").and_then(Value::as_str)?;
        if event_type != "match" && event_type != "context" {
            return None;
        }
        let data = event.get("data")?;
        let file_path = data
            .pointer("/path/text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if is_sensitive_env_file_path(&file_path) {
            return None;
        }
        let line_number = data.get("line_number").and_then(Value::as_u64).unwrap_or(0);
        let raw_text = data
            .pointer("/lines/text")
            .and_then(Value::as_str)
            .unwrap_or("");
        let trimmed = raw_text
            .strip_suffix("\r\n")
            .or_else(|| raw_text.strip_suffix('\n'))
            .unwrap_or(raw_text);
        let line_text = clip_long_line(trimmed);
        let formatted = format!("{file_path}:{line_number}:{line_text}");

        self.ensure_file(&file_path);
        let file_match_count = *self.file_match_counts.get(&file_path).unwrap_or(&0);
        let is_match = event_type == "match";
        let should_include = !is_match || file_match_count < max_results;
        if is_match && !should_include {
            self.files_limited.insert(file_path.clone());
        }
        if should_include {
            if let Some(lines) = self.file_lines.get_mut(&file_path) {
                lines.push(formatted.clone());
            }
            self.estimated_output_len += formatted.chars().count() + 1;
            if is_match {
                self.file_match_counts.insert(file_path, file_match_count + 1);
                self.matches_global += 1;
                if self.at_result_limit() {
                    return Some(self.limit_reason());
                }
            }
        }
        None
    }

    fn add_file_record(&mut self, file_path: &str, count: Option<&str>) -> Option<LimitReason> {
        if is_sensitive_env_file_path(file_path) {
            return None;
        }
        let file_key = file_path
            .strip_prefix("./")
            .or_else(|| file_path.strip_prefix(".\\"))
            .unwrap_or(file_path)
            .to_string();
        if self.file_lines.contains_key(&file_key) {
            return None;
        }
        let formatted_line = match count {
            Some(count) => format!("{file_path}:{count}"),
            None => file_path.to_string(),
        };
        self.order.push(file_key.clone());
        self.file_lines.insert(file_key, vec![formatted_line.clone()]);
        self.estimated_output_len += formatted_line.chars().count() + 1;
        self.matches_global += 1;
        self.counted_matches += count
            .and_then(|count| count.parse::<usize>().ok())
            .unwrap_or(0);
        if self.at_result_limit() {
            return Some(self.limit_reason());
        }
        None
    }

    fn process_json_chunk(&mut self, chunk: &str, max_results: usize) -> Option<LimitReason> {
        self.json_remainder.push_str(chunk);
        let mut lines: Vec<String> = self
            .json_remainder
            .split('\n')
            .map(str::to_string)
            .collect();
        let remainder = lines.pop().unwrap_or_default();
        self.json_remainder = remainder;
        for line in lines {
            if line.is_empty() {
                continue;
            }
            let Ok(event) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if let Some(reason) = self.process_json_event(&event, max_results) {
                return Some(reason);
            }
        }
        None
    }

    fn process_plain_chunk(&mut self, chunk: &str, format: CodeSearchOutputFormat) -> Option<LimitReason> {
        self.record_remainder.push_str(chunk);
        let (pattern, counts) = plain_record_regexes();
        let regex = if format == CodeSearchOutputFormat::Counts {
            counts
        } else {
            pattern
        };
        let remainder = std::mem::take(&mut self.record_remainder);
        let mut consumed = 0usize;
        for captures in regex.captures_iter(&remainder) {
            let whole = captures.get(0).expect("whole match");
            consumed = whole.end();
            let Some(file_path) = captures.get(1).map(|group| group.as_str()) else {
                continue;
            };
            let count = if format == CodeSearchOutputFormat::Counts {
                captures.get(2).map(|group| group.as_str())
            } else {
                None
            };
            if let Some(reason) = self.add_file_record(file_path, count) {
                self.record_remainder = remainder[consumed..].to_string();
                return Some(reason);
            }
        }
        self.record_remainder = remainder[consumed..].to_string();
        None
    }

    fn collected_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for file in &self.order {
            if let Some(file_lines) = self.file_lines.get(file) {
                lines.extend(file_lines.iter().cloned());
            }
        }
        lines
    }

    fn flush_json_remainder(&mut self, max_results: usize) {
        if self.json_remainder.is_empty() {
            return;
        }
        let remainder = std::mem::take(&mut self.json_remainder);
        let lines: Vec<String> = remainder.split('\n').map(str::to_string).collect();
        for line in lines {
            if line.is_empty() {
                continue;
            }
            let Ok(event) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            let _ = self.process_json_event(&event, max_results);
        }
    }
}

fn plain_record_regexes() -> (&'static Regex, &'static Regex) {
    static PATHS: OnceLock<Regex> = OnceLock::new();
    static COUNTS: OnceLock<Regex> = OnceLock::new();
    let paths = PATHS
        .get_or_init(|| Regex::new(r###"([^\x00]+)\x00"###).expect("valid regex"));
    let counts = COUNTS.get_or_init(|| {
        Regex::new(r###"([^\x00]+)\x00(\d+)(?:\x00|\r?\n)"###).expect("valid regex")
    });
    (paths, counts)
}

fn collect_output(
    accumulator: &SearchAccumulator,
    format: CodeSearchOutputFormat,
) -> String {
    let raw_output = accumulator.collected_lines().join("\n");
    match format {
        CodeSearchOutputFormat::Json => {
            format_code_search_output(&raw_output, Some(accumulator.matches_global))
        }
        CodeSearchOutputFormat::Paths | CodeSearchOutputFormat::Counts => {
            let found = accumulator.matches_found(format);
            if raw_output.is_empty() {
                format!("Found {found} matches")
            } else {
                format!("Found {found} matches\n{raw_output}")
            }
        }
    }
}

fn truncate_output(output: &str, max_length: usize) -> String {
    if output.chars().count() > max_length {
        let kept: String = output.chars().take(max_length).collect();
        format!("{kept}\n\n[Output truncated]")
    } else {
        output.to_string()
    }
}

fn limit_reason_text(reason: LimitReason) -> String {
    match reason {
        LimitReason::Global => format!("[Global limit of {GLOBAL_MAX_RESULTS} results reached.]"),
        LimitReason::OutputSize => "[Output size limit reached.]".to_string(),
    }
}

fn finalize_early(
    accumulator: &SearchAccumulator,
    format: CodeSearchOutputFormat,
    reason: LimitReason,
) -> Value {
    let final_output = truncate_output(&collect_output(accumulator, format), MAX_OUTPUT_STRING_LENGTH);
    json!({
        "stdout": format!("{final_output}\n\n{}", limit_reason_text(reason)),
        "message": format!("Stopped early after {} match(es).", accumulator.matches_found(format)),
    })
}

fn finalize_timeout(
    accumulator: &SearchAccumulator,
    format: CodeSearchOutputFormat,
    search_cwd: &Path,
) -> Value {
    let partial_output = truncate_output(&collect_output(accumulator, format), 1000);
    let found = if accumulator.matches_global > 0 {
        format!(
            "{} matches were found before then; stdout shows the first.",
            accumulator.matches_global
        )
    } else {
        "Nothing matched before then.".to_string()
    };
    let error_message = format!(
        "Code search timed out after {TIMEOUT_SECONDS} seconds searching {}. {found} If that folder is larger than you meant, pass cwd; otherwise narrow the pattern.",
        search_cwd.display()
    );
    let truncated_stderr = if accumulator.stderr_buf.chars().count() > 1000 {
        format!(
            "{}\n\n[Error output truncated]",
            accumulator.stderr_buf.chars().take(1000).collect::<String>()
        )
    } else {
        accumulator.stderr_buf.clone()
    };
    json!({
        "errorMessage": error_message,
        "stdout": partial_output,
        "stderr": truncated_stderr,
    })
}

// -------------------------------------------------------------------- execute

fn resolve_rg_path() -> String {
    std::env::var("CODEBUFF_RG_PATH")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "rg".to_string())
}

fn ripgrep_failure_message(error: &std::io::Error, rg_path: &str, search_cwd: &Path) -> String {
    if error.kind() == std::io::ErrorKind::NotFound || error.raw_os_error() == Some(libc::ENOTDIR) {
        match std::fs::metadata(search_cwd) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => {
                return format!(
                    "Search directory \"{}\" is not a directory.",
                    search_cwd.display()
                );
            }
            Err(stat_error) if stat_error.kind() == std::io::ErrorKind::NotFound => {
                return format!(
                    "Search directory \"{}\" does not exist.",
                    search_cwd.display()
                );
            }
            Err(_) => {}
        }
    }
    let binary_missing = error.kind() == std::io::ErrorKind::NotFound && !Path::new(rg_path).exists();
    let suffix = if binary_missing {
        format!(
            " Vendored ripgrep not found at {rg_path}; ensure @codebuff/sdk is up-to-date or set CODEBUFF_RG_PATH."
        )
    } else {
        String::new()
    };
    format!("Failed to execute ripgrep: {error}.{suffix}")
}

fn error_value(message: impl Into<String>) -> Vec<ToolOutputPart> {
    vec![ToolOutputPart::Json(json!({"errorMessage": message.into()}))]
}

pub fn code_search(project_root: &Path, input: &Value) -> Result<Vec<ToolOutputPart>, ToolError> {
    let pattern = input
        .get("pattern")
        .and_then(Value::as_str)
        .filter(|pattern| !pattern.is_empty())
        .ok_or_else(|| ToolError::new("Pattern cannot be empty"))?
        .to_string();
    let flags = match input.get("flags") {
        None | Some(Value::Null) => None,
        Some(Value::String(flags)) => Some(flags.clone()),
        Some(_) => return Err(ToolError::new("Invalid flags: must be a string.")),
    };
    let cwd = match input.get("cwd") {
        None | Some(Value::Null) => None,
        Some(Value::String(cwd)) => Some(cwd.clone()),
        Some(_) => return Err(ToolError::new("Invalid cwd: must be a string.")),
    };
    let max_results = match input.get("maxResults") {
        None | Some(Value::Null) => DEFAULT_MAX_RESULTS,
        Some(value) => match value.as_u64() {
            Some(result) if result >= 1 => result as usize,
            _ => return Err(ToolError::new("Invalid maxResults: must be a positive integer.")),
        },
    };

    let project_root = normalize_path(project_root);
    let search_cwd = match &cwd {
        Some(cwd) => resolve_file_path(&project_root, cwd).full_path,
        None => project_root.clone(),
    };
    let search_file = std::fs::metadata(&search_cwd).is_ok_and(|metadata| metadata.is_file());

    let Some(flags_array) = parse_code_search_flags(flags.as_deref()) else {
        return Ok(error_value("Code search flags contain an unterminated quote."));
    };
    if let Some(refusal) = code_search_exec_flag_refusal(&flags_array) {
        return Ok(error_value(refusal));
    }
    let decision = code_search_output_format(&flags_array);
    if let Some(refusal) = decision.refusal {
        return Ok(error_value(refusal));
    }
    let format = decision.format;

    let existing_hidden_dirs: Vec<&str> = INCLUDED_HIDDEN_DIRS
        .iter()
        .filter(|dir| search_cwd.join(dir).is_dir())
        .copied()
        .collect();
    let search_paths: Vec<String> = if search_file {
        vec![search_cwd
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()]
    } else {
        let mut paths = vec![".".to_string()];
        paths.extend(existing_hidden_dirs.iter().map(|dir| (*dir).to_string()));
        paths
    };

    let mut args: Vec<String> = vec![
        "--no-config".to_string(),
        "-n".to_string(),
        "--json".to_string(),
    ];
    args.extend(flags_array.iter().cloned());
    if format != CodeSearchOutputFormat::Json {
        args.extend(
            ["--with-filename", "--null", "--color", "never"]
                .iter()
                .map(|value| (*value).to_string()),
        );
    }
    args.push("--".to_string());
    if !decision.lists_files {
        args.push(pattern.clone());
    }
    args.extend(search_paths.iter().cloned());

    let rg_path = resolve_rg_path();
    let spawn_cwd: PathBuf = if search_file {
        search_cwd
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| search_cwd.clone())
    } else {
        search_cwd.clone()
    };
    let mut command = Command::new(&rg_path);
    command
        .args(&args)
        .current_dir(&spawn_cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let mut child: Child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return Ok(error_value(ripgrep_failure_message(&error, &rg_path, &search_cwd)));
        }
    };
    let pid = child.id() as i32;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    enum Chunk {
        Stdout(Vec<u8>),
        Stderr(Vec<u8>),
        Done,
    }
    let (sender, receiver) = mpsc::channel::<Chunk>();
    if let Some(mut pipe) = stdout {
        let sender = sender.clone();
        std::thread::spawn(move || {
            let mut buffer = [0u8; 8192];
            loop {
                match pipe.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(read) => {
                        if sender.send(Chunk::Stdout(buffer[..read].to_vec())).is_err() {
                            break;
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            let _ = sender.send(Chunk::Done);
        });
    } else {
        let _ = sender.send(Chunk::Done);
    }
    if let Some(mut pipe) = stderr {
        let sender = sender.clone();
        std::thread::spawn(move || {
            let mut buffer = [0u8; 8192];
            loop {
                match pipe.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(read) => {
                        if sender.send(Chunk::Stderr(buffer[..read].to_vec())).is_err() {
                            break;
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            let _ = sender.send(Chunk::Done);
        });
    } else {
        let sender = sender.clone();
        std::thread::spawn(move || {
            let _ = sender.send(Chunk::Done);
        });
    }
    drop(sender);

    let mut accumulator = SearchAccumulator::default();
    let deadline = Instant::now() + Duration::from_secs(TIMEOUT_SECONDS);
    let stderr_limit = MAX_OUTPUT_STRING_LENGTH / 5;
    let mut done_streams = 0usize;

    let kill_child = |child: &mut Child| {
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
        }
        let _ = child.kill();
    };

    let settled: Option<Value>;
    loop {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            kill_child(&mut child);
            settled = Some(finalize_timeout(&accumulator, format, &search_cwd));
            break;
        };
        match receiver.recv_timeout(remaining.min(Duration::from_millis(100))) {
            Ok(Chunk::Stdout(bytes)) => {
                let text = String::from_utf8_lossy(&bytes);
                let limit = if format == CodeSearchOutputFormat::Json {
                    accumulator.process_json_chunk(&text, max_results)
                } else {
                    accumulator.process_plain_chunk(&text, format)
                };
                if let Some(reason) = limit {
                    accumulator.killed_for_limit = true;
                    kill_child(&mut child);
                    settled = Some(finalize_early(&accumulator, format, reason));
                    break;
                }
            }
            Ok(Chunk::Stderr(bytes)) => {
                let text = String::from_utf8_lossy(&bytes);
                if accumulator.stderr_buf.chars().count() < stderr_limit {
                    let space = stderr_limit - accumulator.stderr_buf.chars().count();
                    let slice: String = text.chars().take(space).collect();
                    accumulator.stderr_buf.push_str(&slice);
                }
            }
            Ok(Chunk::Done) => {
                done_streams += 1;
                if done_streams >= 2 {
                    settled = None;
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                settled = None;
                break;
            }
        }
    }

    if let Some(value) = settled {
        return Ok(vec![ToolOutputPart::Json(value)]);
    }

    let status = child.wait();
    if format == CodeSearchOutputFormat::Json {
        accumulator.flush_json_remainder(max_results);
    }
    let exit_code = status.ok().and_then(|status| status.code());

    let mut raw_output = accumulator.collected_lines().join("\n");
    let mut truncation_messages: Vec<String> = Vec::new();
    let truncated_files: Vec<String> = accumulator
        .order
        .iter()
        .filter(|file| accumulator.files_limited.contains(*file))
        .map(|file| format!("{file}: limited to {max_results} results per file"))
        .collect();
    if !truncated_files.is_empty() {
        truncation_messages.push(format!(
            "Results limited to {max_results} per file. Truncated files:\n{}",
            truncated_files.join("\n")
        ));
    }
    if accumulator.killed_for_limit {
        truncation_messages.push(format!(
            "Global limit of {GLOBAL_MAX_RESULTS} results reached."
        ));
    }
    if !truncation_messages.is_empty() {
        raw_output.push_str(&format!("\n\n[{}]", truncation_messages.join("\n\n")));
    }

    let formatted = match format {
        CodeSearchOutputFormat::Json => {
            format_code_search_output(&raw_output, Some(accumulator.matches_global))
        }
        CodeSearchOutputFormat::Paths | CodeSearchOutputFormat::Counts => {
            let found = accumulator.matches_found(format);
            if raw_output.is_empty() {
                format!("Found {found} matches")
            } else {
                format!("Found {found} matches\n{raw_output}")
            }
        }
    };
    let truncated_stdout = truncate_output(&formatted, MAX_OUTPUT_STRING_LENGTH);
    let truncated_stderr = if accumulator.stderr_buf.is_empty() {
        String::new()
    } else {
        let mut text = accumulator.stderr_buf.clone();
        if text.chars().count() >= stderr_limit {
            text.push_str("\n\n[Error output truncated]");
        }
        text
    };
    let message = match exit_code {
        Some(code) => format!(
            "Exit code: {code}{}",
            if accumulator.killed_for_limit {
                " (early stop)"
            } else {
                ""
            }
        ),
        None => String::new(),
    };
    let mut value = json!({"stdout": truncated_stdout});
    if !truncated_stderr.is_empty() {
        value["stderr"] = json!(truncated_stderr);
    }
    value["message"] = json!(message);
    Ok(vec![ToolOutputPart::Json(value)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flag_parser_groups_quoted_values_and_detects_open_quotes() {
        assert_eq!(parse_code_search_flags(None), Some(vec![]));
        assert_eq!(
            parse_code_search_flags(Some("-i -g *.ts -C 2")),
            Some(vec![
                "-i".to_string(),
                "-g".to_string(),
                "*.ts".to_string(),
                "-C".to_string(),
                "2".to_string()
            ])
        );
        assert_eq!(
            parse_code_search_flags(Some("--glob 'src/*.rs'")),
            Some(vec!["--glob".to_string(), "src/*.rs".to_string()])
        );
        assert_eq!(parse_code_search_flags(Some("-g 'unterminated")), None);
    }

    #[test]
    fn exec_flags_are_refused() {
        let refusal = code_search_exec_flag_refusal(&["--pre".to_string()]).unwrap();
        assert!(refusal.contains("Code search flag --pre is not allowed"));
        assert!(code_search_exec_flag_refusal(&["-izz".to_string()]).unwrap().contains("-z"));
        assert!(code_search_exec_flag_refusal(&["-e".to_string(), "-z".to_string()]).is_some());
        assert!(code_search_exec_flag_refusal(&["-i".to_string(), "-g".to_string()]).is_none());
        assert!(code_search_exec_flag_refusal(&["-e".to_string(), "-c".to_string()]).is_none());
    }

    #[test]
    fn output_format_detects_modes_and_refuses_empty_results() {
        assert_eq!(
            code_search_output_format(&["-l".to_string()]).format,
            CodeSearchOutputFormat::Paths
        );
        assert_eq!(
            code_search_output_format(&["-c".to_string()]).format,
            CodeSearchOutputFormat::Counts
        );
        assert_eq!(
            code_search_output_format(&["-l".to_string(), "-c".to_string()]).format,
            CodeSearchOutputFormat::Counts
        );
        assert!(code_search_output_format(&["--files".to_string()]).lists_files);
        let refusal = code_search_output_format(&["--quiet".to_string()]).refusal.unwrap();
        assert!(refusal.contains("--quiet gives this tool no search results"));
        assert!(code_search_output_format(&["-e".to_string(), "-c".to_string()]).refusal.is_none());
    }

    #[test]
    fn grouped_output_format_reads_match_and_context_lines() {
        let raw = "src/a.rs:2:let x = 1;\nsrc/a.rs-3-let y = 2;\n--\nsrc/b.rs:1:hello";
        let formatted = format_code_search_output(raw, Some(2));
        assert!(formatted.starts_with("Found 2 matches\n"));
        assert!(formatted.contains("src/a.rs:\n  Line 2: let x = 1;\n  Line 3: let y = 2;"));
        assert!(formatted.contains("src/b.rs:\n  Line 1: hello"));
        assert_eq!(format_code_search_output("", None), "Found 0 matches");
    }

    #[test]
    fn accumulator_limits_per_file_and_filters_env_files() {
        let mut accumulator = SearchAccumulator::default();
        for line in 1..=5 {
            let event = json!({
                "type": "match",
                "data": {"path": {"text": "a.rs"}, "line_number": line, "lines": {"text": "x\n"}}
            });
            let _ = accumulator.process_json_event(&event, 2);
        }
        let secret = json!({
            "type": "match",
            "data": {"path": {"text": ".env"}, "line_number": 1, "lines": {"text": "KEY=1\n"}}
        });
        let _ = accumulator.process_json_event(&secret, 2);
        assert_eq!(accumulator.matches_global, 2);
        assert!(accumulator.files_limited.contains("a.rs"));
        assert!(!accumulator.file_lines.contains_key(".env"));
        let count_limit = format_collected_output_for_test(&accumulator, CodeSearchOutputFormat::Json);
        assert!(count_limit.starts_with("Found 2 matches"));
        assert!(count_limit.contains("Results limited to 2 per file"));
    }

    fn format_collected_output_for_test(
        accumulator: &SearchAccumulator,
        format: CodeSearchOutputFormat,
    ) -> String {
        let mut raw = accumulator.collected_lines().join("\n");
        raw.push_str("\n\n[Results limited to 2 per file. Truncated files:\na.rs: limited to 2 results per file]");
        match format {
            CodeSearchOutputFormat::Json => {
                format_code_search_output(&raw, Some(accumulator.matches_global))
            }
            _ => raw,
        }
    }
}
