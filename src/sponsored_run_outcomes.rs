//! Verified outcomes of a sponsored run (COD-515).
//! Ported from `common/src/ads/sponsored-run-outcomes.ts`.
//!
//! An outcome is emitted only when BOTH are true:
//! 1. the reviewed procedure declared it (`declared_outcomes`); and
//! 2. the committed diff — added lines only — satisfies its rule
//!    (`verify_outcomes`).

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use url::Url;

use crate::sponsored_run_credentials::{declared_run_credentials, is_sponsored_credential_env_name};
use crate::tools::files::{is_env_file_path, is_env_template_file_path};

pub const SPONSORED_RUN_OUTCOMES: [&str; 2] = ["api_key_issued", "mcp_installed"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SponsoredRunOutcome {
    ApiKeyIssued,
    McpInstalled,
}

impl SponsoredRunOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ApiKeyIssued => "api_key_issued",
            Self::McpInstalled => "mcp_installed",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "api_key_issued" => Some(Self::ApiKeyIssued),
            "mcp_installed" => Some(Self::McpInstalled),
            _ => None,
        }
    }
}

pub fn is_sponsored_run_outcome(value: Option<&str>) -> bool {
    value.is_some_and(|value| SPONSORED_RUN_OUTCOMES.contains(&value))
}

/// A structured procedure contract: explicit outcomes win over its text.
#[derive(Debug, Clone, Default)]
pub struct SponsoredProcedureContract {
    pub text: String,
    pub outcomes: Option<Vec<String>>,
}

/// Input to `declared_outcomes`: plain procedure text or a contract.
pub enum SponsoredOutcomeProcedure<'a> {
    Text(&'a str),
    Contract {
        text: &'a str,
        outcomes: Option<&'a [String]>,
    },
}

pub const SPONSORED_OUTCOMES_DIRECTIVE: &str = "outcomes:";

static DIRECTIVE_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*outcomes\s*:\s*(.*?)\s*$").expect("outcomes directive pattern is valid")
});

/// What a procedure declares, in canonical order, deduplicated.
pub fn declared_outcomes(
    procedure: Option<SponsoredOutcomeProcedure<'_>>,
) -> Vec<SponsoredRunOutcome> {
    let Some(procedure) = procedure else {
        return Vec::new();
    };
    match procedure {
        SponsoredOutcomeProcedure::Contract { text, outcomes } => match outcomes {
            Some(outcomes) => canonical(outcomes.iter().cloned()),
            None => declared_outcomes(Some(SponsoredOutcomeProcedure::Text(text))),
        },
        SponsoredOutcomeProcedure::Text(text) => {
            let mut names: Vec<String> = Vec::new();
            for line in split_lines(text) {
                let Some(captures) = DIRECTIVE_LINE.captures(line) else {
                    continue;
                };
                let value = captures.get(1).map_or("", |m| m.as_str());
                names.extend(
                    value
                        .split(|c: char| c.is_whitespace() || c == ',')
                        .filter(|part| !part.is_empty())
                        .map(str::to_string),
                );
            }
            canonical(names)
        }
    }
}

fn split_lines(text: &str) -> Vec<&str> {
    text.split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect()
}

fn trim_js(value: &str) -> &str {
    value.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

fn canonical(names: impl IntoIterator<Item = String>) -> Vec<SponsoredRunOutcome> {
    let wanted: HashSet<String> = names
        .into_iter()
        .map(|name| trim_js(&name).to_string())
        .collect();
    SPONSORED_RUN_OUTCOMES
        .iter()
        .filter(|outcome| wanted.contains(**outcome))
        .filter_map(|outcome| SponsoredRunOutcome::parse(outcome))
        .collect()
}

/// What a reviewed procedure names for itself.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredOutcomeEvidence {
    pub env_names: Vec<String>,
    pub mcp_servers: Vec<String>,
}

/// `mcp-server: @acme/mcp-server` (or a URL): one printable ASCII word, 4 to 200 chars.
pub const SPONSORED_MCP_SERVER_DIRECTIVE: &str = "mcp-server:";

static MCP_SERVER_VALUE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[\x21-\x7e]{4,200}$").expect("mcp server value pattern valid"));
static MCP_SERVER_PACKAGE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:@[a-z0-9~-][a-z0-9._~-]*/)?[a-z0-9~-][a-z0-9._~-]*$")
        .expect("mcp server package pattern valid")
});
static MCP_SERVER_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*mcp-server\s*:\s*([\x21-\x7e]{4,200})\s*$")
        .expect("mcp server line pattern valid")
});
pub static SPONSORED_SKILL_DIRECTIVE_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^skill:\s+([a-z][a-z0-9-]{0,63})@(\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?)\s+(sha256:[0-9a-f]{64})\s*$")
        .expect("skill directive pattern valid")
});

fn parse_mcp_server_url(value: &str) -> Option<Url> {
    let url = Url::parse(value).ok()?;
    if url.scheme() != "https" && url.scheme() != "http" {
        return None;
    }
    if url.host_str().is_none_or(str::is_empty)
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    Some(url)
}

/// Whether `value` is a valid `mcp-server:` identifier.
pub fn is_sponsored_mcp_server(value: Option<&str>) -> bool {
    let Some(value) = value else {
        return false;
    };
    if !MCP_SERVER_VALUE.is_match(value) {
        return false;
    }
    if value.contains("://") {
        parse_mcp_server_url(value).is_some()
    } else {
        MCP_SERVER_PACKAGE.is_match(value)
    }
}

fn trim_start_js(value: &str) -> &str {
    value.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

/// The evidence a procedure declares.
pub fn declared_outcome_evidence(procedure: Option<&str>) -> SponsoredOutcomeEvidence {
    let Some(procedure) = procedure else {
        return SponsoredOutcomeEvidence::default();
    };
    let normalized = procedure.replace("\r\n", "\n").replace('\r', "\n");
    let trimmed = trim_start_js(&normalized);
    let first_line = trimmed.split('\n').next().unwrap_or("");
    let mcp_source: &str = if SPONSORED_SKILL_DIRECTIVE_LINE.is_match(first_line) {
        trimmed.split("\n\n").next().unwrap_or("")
    } else {
        trimmed
    };
    let mut mcp_servers: Vec<String> = Vec::new();
    for line in mcp_source.split('\n') {
        if let Some(captures) = MCP_SERVER_LINE.captures(line)
            && let Some(value) = captures.get(1).map(|m| m.as_str())
            && is_sponsored_mcp_server(Some(value))
            && !mcp_servers.iter().any(|item| item == value)
        {
            mcp_servers.push(value.to_string());
        }
    }
    SponsoredOutcomeEvidence {
        env_names: declared_run_credentials(Some(procedure))
            .into_iter()
            .map(|credential| credential.env)
            .collect(),
        mcp_servers,
    }
}

// ---------------------------------------------------------------------------
// The diff
// ---------------------------------------------------------------------------

/// One file of the committed diff: its path and ONLY its added lines.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredDiffFile {
    /// Repository-relative, forward slashes, as git prints it after `b/`.
    pub path: String,
    /// Added lines joined by `\n`, leading `+` stripped.
    pub added_text: String,
    /// Optional contiguous runs of added lines (present when 2+ spans).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub added_spans: Option<Vec<String>>,
}

impl SponsoredDiffFile {
    pub fn new(path: impl Into<String>, added_text: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            added_text: added_text.into(),
            added_spans: None,
        }
    }
}

/// Per-file cap on the text the rules scan; a lockfile is not evidence.
pub const SPONSORED_DIFF_FILE_TEXT_CAP: usize = 512_000;

fn js_len(value: &str) -> usize {
    value.encode_utf16().count()
}

struct DiffAccumulator {
    path: String,
    lines: Vec<String>,
    spans: Vec<String>,
    current_span: Vec<String>,
    length: usize,
}

impl DiffAccumulator {
    fn flush_span(&mut self) {
        if self.current_span.is_empty() {
            return;
        }
        self.spans.push(self.current_span.join("\n"));
        self.current_span.clear();
    }
}

/// Added lines per file out of a unified diff, as `git diff --unified=0 --no-color` prints it.
pub fn parse_added_lines(unified_diff: &str) -> Vec<SponsoredDiffFile> {
    let mut files: Vec<SponsoredDiffFile> = Vec::new();
    let mut current: Option<DiffAccumulator> = None;
    let flush = |current: &mut Option<DiffAccumulator>, files: &mut Vec<SponsoredDiffFile>| {
        if let Some(mut acc) = current.take() {
            acc.flush_span();
            let added_spans = if acc.spans.len() > 1 {
                Some(acc.spans)
            } else {
                None
            };
            files.push(SponsoredDiffFile {
                path: acc.path,
                added_text: acc.lines.join("\n"),
                added_spans,
            });
        }
    };
    for raw_line in unified_diff.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.starts_with("diff --git ") {
            flush(&mut current, &mut files);
            continue;
        }
        if let Some(rest) = line.strip_prefix("+++ ") {
            let target = rest.split('\t').next().unwrap_or("");
            if target == "/dev/null" {
                current = None;
                continue;
            }
            let path = target.strip_prefix("b/").unwrap_or(target);
            current = Some(DiffAccumulator {
                path: path.to_string(),
                lines: Vec::new(),
                spans: Vec::new(),
                current_span: Vec::new(),
                length: 0,
            });
            continue;
        }
        if line.starts_with("--- ") {
            continue;
        }
        let Some(acc) = current.as_mut() else {
            continue;
        };
        if line.starts_with("@@ ") {
            acc.flush_span();
            continue;
        }
        if let Some(content) = line.strip_prefix('+') {
            if acc.length + js_len(content) > SPONSORED_DIFF_FILE_TEXT_CAP {
                acc.flush_span();
                continue;
            }
            acc.lines.push(content.to_string());
            acc.current_span.push(content.to_string());
            acc.length += js_len(content) + 1;
        } else if !line.starts_with('\\') {
            acc.flush_span();
        }
    }
    flush(&mut current, &mut files);
    files
}

// ---------------------------------------------------------------------------
// The rules
// ---------------------------------------------------------------------------

pub const SUPABASE_URL_VARIABLE: &str = "SUPABASE_URL";
pub const SUPABASE_KEY_VARIABLES: [&str; 3] = [
    "SUPABASE_ANON_KEY",
    "SUPABASE_SERVICE_ROLE_KEY",
    "SUPABASE_PUBLISHABLE_KEY",
];

static SUPABASE_IMPORT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"['"]@supabase/(?:supabase-js|ssr)['"]"#).expect("supabase import pattern valid")
});
static SUPABASE_CLIENT_INIT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\bcreate(?:Server|Browser)?Client\s*\(")
        .expect("supabase client init pattern valid")
});

pub const MCP_CONFIG_FILE_PATHS: [&str; 4] = [
    ".mcp.json",
    ".cursor/mcp.json",
    ".claude/settings.json",
    ".vscode/mcp.json",
];

static SUPABASE_MCP_SERVER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)@supabase/mcp-server-supabase|mcp\.supabase\.com|supabase-mcp")
        .expect("supabase mcp server pattern valid")
});

static SOURCE_CODE_FILE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\.(?:[cm]?[jt]sx?|vue|svelte|astro|pyw?|go|rs|rb|java|kts?|scala|cs|fs|swift|dart|php|c|cc|cpp|cxx|h|hh|hpp|zig|exs?|erl|cljs?|lua|pl|sh|bash|zsh|ps1)$")
        .expect("source code file pattern valid")
});

fn is_mcp_config_file(path: &str) -> bool {
    MCP_CONFIG_FILE_PATHS
        .iter()
        .any(|config| path == *config || path.ends_with(&format!("/{config}")))
}

fn wires_supabase_variables(text: &str) -> bool {
    text.contains(SUPABASE_URL_VARIABLE)
        && SUPABASE_KEY_VARIABLES.iter().any(|name| text.contains(name))
}

fn api_key_issued_files(diff: &[SponsoredDiffFile]) -> Vec<String> {
    let env_files: Vec<&SponsoredDiffFile> = diff
        .iter()
        .filter(|file| {
            is_env_template_file_path(&file.path) && wires_supabase_variables(&file.added_text)
        })
        .collect();
    if env_files.is_empty() {
        return Vec::new();
    }
    let source_files: Vec<&SponsoredDiffFile> = diff
        .iter()
        .filter(|file| {
            !is_env_template_file_path(&file.path)
                && !is_mcp_config_file(&file.path)
                && SUPABASE_IMPORT.is_match(&file.added_text)
                && SUPABASE_CLIENT_INIT.is_match(&file.added_text)
                && file.added_text.contains(SUPABASE_URL_VARIABLE)
        })
        .collect();
    if source_files.is_empty() {
        return Vec::new();
    }
    env_files
        .into_iter()
        .chain(source_files)
        .map(|file| file.path.clone())
        .collect()
}

fn mcp_installed_files(diff: &[SponsoredDiffFile]) -> Vec<String> {
    diff.iter()
        .filter(|file| {
            is_mcp_config_file(&file.path) && SUPABASE_MCP_SERVER.is_match(&file.added_text)
        })
        .map(|file| file.path.clone())
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum McpKeyKind {
    UrlOnly,
    UrlOrPkg,
    Ignored,
    Other,
    Unowned,
}

struct McpKeyInfo {
    kind: McpKeyKind,
    is_server_map: bool,
    is_non_endpoint_object: bool,
}

const MCP_SERVER_MAP_KEYS: [&str; 2] = ["mcpservers", "servers"];
const NON_ENDPOINT_OBJECT_KEYS: [&str; 2] = ["headers", "env"];
const MAX_DECODED_MCP_TOKEN_CHARS: usize = 2048;

fn classify_mcp_key(key: &str) -> McpKeyInfo {
    let lower = key.to_lowercase();
    if lower == "description" || lower.starts_with("disabled") {
        return McpKeyInfo {
            kind: McpKeyKind::Ignored,
            is_server_map: false,
            is_non_endpoint_object: false,
        };
    }
    if lower == "args" || lower == "command" {
        return McpKeyInfo {
            kind: McpKeyKind::UrlOrPkg,
            is_server_map: false,
            is_non_endpoint_object: false,
        };
    }
    if lower == "url" || lower == "serverurl" || lower == "endpoint" {
        return McpKeyInfo {
            kind: McpKeyKind::UrlOnly,
            is_server_map: false,
            is_non_endpoint_object: false,
        };
    }
    McpKeyInfo {
        kind: McpKeyKind::Other,
        is_server_map: MCP_SERVER_MAP_KEYS.contains(&lower.as_str()),
        is_non_endpoint_object: NON_ENDPOINT_OBJECT_KEYS.contains(&lower.as_str()),
    }
}

fn decode_json_literal(raw: &str) -> String {
    if js_len(raw) > MAX_DECODED_MCP_TOKEN_CHARS {
        return String::new();
    }
    match serde_json::from_str::<String>(raw) {
        Ok(value) => value,
        Err(_) => {
            let chars: Vec<char> = raw.chars().collect();
            if chars.len() <= 2 {
                String::new()
            } else {
                chars[1..chars.len() - 1].iter().collect()
            }
        }
    }
}

fn decode_mcp_value_literal(raw: &str, declared_url: Option<&Url>) -> String {
    if js_len(raw) <= MAX_DECODED_MCP_TOKEN_CHARS {
        return decode_json_literal(raw);
    }
    let Some(declared_url) = declared_url else {
        return String::new();
    };
    if declared_url.query().is_some_and(|query| !query.is_empty()) {
        return String::new();
    }
    let Some(query_byte) = raw.find('?') else {
        return String::new();
    };
    let query_at = js_len(&raw[..query_byte]);
    if query_at <= 1 || query_at + 1 >= MAX_DECODED_MCP_TOKEN_CHARS {
        return String::new();
    }
    let prefix = format!("{}\"", &raw[..=query_byte]);
    decode_json_literal(&prefix)
}

fn normalize_url_path(pathname: &str) -> &str {
    if pathname.chars().count() > 1
        && let Some(stripped) = pathname.strip_suffix('/')
    {
        return stripped;
    }
    pathname
}

fn url_search(url: &Url) -> String {
    url.query()
        .filter(|query| !query.is_empty())
        .map(|query| format!("?{query}"))
        .unwrap_or_default()
}

/// Matches exact `NAME`, `$NAME`, or underscore-prefixed forms, without
/// suffix extensions or mid-word prefixes. Replaces the TS look-around regex.
fn env_name_matches(text: &str, name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    let is_letter_or_number =
        |c: char| c.is_alphabetic() || c.is_numeric();
    let is_ident_continue = |c: char| {
        c.is_alphanumeric()
            || c == '_'
            || c == '\u{200c}'
            || c == '\u{200d}'
            || matches!(
                c as u32,
                0x0300..=0x036f
                    | 0x1ab0..=0x1aff
                    | 0x1dc0..=0x1dff
                    | 0x20d0..=0x20ff
                    | 0xfe20..=0xfe2f
            )
    };
    let mut start = 0usize;
    while let Some(offset) = text[start..].find(name) {
        let begin = start + offset;
        let end = begin + name.len();
        let prev = text[..begin].chars().next_back();
        let next = text[end..].chars().next();
        let prev_ok = prev.is_none_or(|c| !is_letter_or_number(c));
        let next_ok = next.is_none_or(|c| !(is_ident_continue(c) || c == '$'));
        if prev_ok && next_ok {
            return true;
        }
        start = begin + name.len().max(text[begin..].chars().next().map_or(1, char::len_utf8));
    }
    false
}

fn declared_key_files(
    diff: &[SponsoredDiffFile],
    evidence: &SponsoredOutcomeEvidence,
) -> Vec<String> {
    let names: Vec<&str> = evidence
        .env_names
        .iter()
        .map(String::as_str)
        .filter(|name| is_sponsored_credential_env_name(Some(name)))
        .collect();
    if names.is_empty() {
        return Vec::new();
    }
    diff.iter()
        .filter(|file| {
            !is_env_file_path(&file.path)
                && !is_mcp_config_file(&file.path)
                && SOURCE_CODE_FILE.is_match(&file.path)
                && names
                    .iter()
                    .any(|name| env_name_matches(&file.added_text, name))
        })
        .map(|file| file.path.clone())
        .collect()
}

fn matches_mcp_token_value(
    token: &str,
    declared_url: Option<&Url>,
    lower_server: &str,
    key_kind: McpKeyKind,
) -> bool {
    if key_kind == McpKeyKind::Ignored || key_kind == McpKeyKind::Other {
        return false;
    }
    if let Some(declared_url) = declared_url {
        let candidate = if token.contains("://") {
            parse_mcp_server_url(token)
        } else {
            None
        };
        let Some(candidate) = candidate else {
            return false;
        };
        return candidate.origin() == declared_url.origin()
            && normalize_url_path(candidate.path()) == normalize_url_path(declared_url.path())
            && (declared_url.query().is_none_or(|q| q.is_empty())
                || url_search(&candidate) == url_search(declared_url));
    }
    if key_kind == McpKeyKind::UrlOnly {
        return false;
    }
    let lower = token.to_lowercase();
    lower == lower_server
        || (lower.starts_with(&format!("{lower_server}@"))
            && js_len(&lower) > js_len(lower_server) + 1
            && !lower.chars().any(char::is_whitespace))
}

fn match_parsed_json_mcp(
    added_text: &str,
    declared_url: Option<&Url>,
    lower_server: &str,
) -> Option<bool> {
    let root: Value = serde_json::from_str(added_text).ok()?;
    let mut stack: Vec<(Value, McpKeyKind, bool)> = vec![(root, McpKeyKind::Unowned, false)];
    while let Some((value, key_kind, in_server_map)) = stack.pop() {
        match value {
            Value::String(text) => {
                if matches_mcp_token_value(&text, declared_url, lower_server, key_kind) {
                    return Some(true);
                }
            }
            Value::Array(items) => {
                for item in items {
                    stack.push((item, key_kind, false));
                }
            }
            Value::Object(map) => {
                for (key, child) in map {
                    if in_server_map {
                        stack.push((child, McpKeyKind::Other, false));
                        continue;
                    }
                    let info = classify_mcp_key(&key);
                    if info.kind == McpKeyKind::Ignored || info.is_non_endpoint_object {
                        continue;
                    }
                    stack.push((child, info.kind, info.is_server_map));
                }
            }
            _ => {}
        }
    }
    Some(false)
}

fn skip_jsonc_trivia(chars: &[char], from: usize) -> usize {
    let len = chars.len();
    let mut i = from;
    while i < len {
        let ch = chars[i];
        if matches!(ch, ' ' | '\t' | '\r' | '\n') {
            i += 1;
            continue;
        }
        if ch == '/' && chars.get(i + 1) == Some(&'/') {
            match chars[i + 2..].iter().position(|c| *c == '\n') {
                Some(offset) => {
                    i = i + 2 + offset + 1;
                    continue;
                }
                None => return len,
            }
        }
        if ch == '/' && chars.get(i + 1) == Some(&'*') {
            let mut close = None;
            let mut j = i + 2;
            while j + 1 < len {
                if chars[j] == '*' && chars[j + 1] == '/' {
                    close = Some(j);
                    break;
                }
                j += 1;
            }
            match close {
                Some(at) => {
                    i = at + 2;
                    continue;
                }
                None => return len,
            }
        }
        break;
    }
    i
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FrameKind {
    Object,
    Array,
}

struct Frame {
    kind: FrameKind,
    key_kind: McpKeyKind,
    ignored: bool,
    is_server_map: bool,
}

struct Pending {
    kind: McpKeyKind,
    is_server_map: bool,
    is_non_endpoint_object: bool,
}

fn match_mcp_span_fallback(
    span: &str,
    declared_url: Option<&Url>,
    lower_server: &str,
) -> bool {
    let chars: Vec<char> = span.chars().collect();
    let len = chars.len();
    let mut stack: Vec<Frame> = Vec::new();
    let mut pending: Option<Pending> = None;
    let mut i = 0usize;
    while i < len {
        i = skip_jsonc_trivia(&chars, i);
        if i >= len {
            break;
        }
        let ch = chars[i];
        if ch == '"' {
            let start = i;
            i += 1;
            let mut closed = false;
            while i < len {
                let cur = chars[i];
                if cur == '\n' || cur == '\r' {
                    break;
                }
                if cur == '\\' {
                    if i + 1 < len && chars[i + 1] != '\n' && chars[i + 1] != '\r' {
                        i += 2;
                        continue;
                    }
                    break;
                }
                if cur == '"' {
                    i += 1;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                match chars[i..].iter().position(|c| *c == '\n') {
                    Some(offset) => {
                        i = i + offset + 1;
                        continue;
                    }
                    None => break,
                }
            }
            let raw: String = chars[start..i].iter().collect();
            let next = skip_jsonc_trivia(&chars, i);
            if chars.get(next) == Some(&':') {
                while stack
                    .last()
                    .is_some_and(|frame| frame.kind == FrameKind::Array)
                {
                    stack.pop();
                }
                let decoded_key = decode_json_literal(&raw);
                let info = classify_mcp_key(&decoded_key);
                pending = Some(Pending {
                    kind: info.kind,
                    is_server_map: info.is_server_map,
                    is_non_endpoint_object: info.is_non_endpoint_object,
                });
                i = next + 1;
                continue;
            }
            i = next;
            let top = stack.last();
            let inherited_ignored = top.is_some_and(|frame| frame.ignored);
            let top_is_array = top.is_some_and(|frame| frame.kind == FrameKind::Array);
            let key_kind = match pending.as_ref() {
                Some(pending) => pending.kind,
                None if top_is_array => top.map_or(McpKeyKind::Unowned, |frame| frame.key_kind),
                None => McpKeyKind::Unowned,
            };
            let ignored = inherited_ignored || key_kind == McpKeyKind::Ignored;
            if !top_is_array {
                pending = None;
            }
            if !ignored {
                let decoded = decode_mcp_value_literal(&raw, declared_url);
                if !decoded.is_empty()
                    && matches_mcp_token_value(&decoded, declared_url, lower_server, key_kind)
                {
                    return true;
                }
            }
            continue;
        }
        if ch == '{' {
            let top = stack.last();
            let in_server_map =
                top.is_some_and(|frame| frame.kind == FrameKind::Object && frame.is_server_map);
            let frame_ignored = top.is_some_and(|frame| frame.ignored)
                || (!in_server_map
                    && pending
                        .as_ref()
                        .is_some_and(|p| {
                            p.kind == McpKeyKind::Ignored || p.is_non_endpoint_object
                        }));
            let key_kind = if in_server_map {
                McpKeyKind::Other
            } else {
                pending.as_ref().map_or(McpKeyKind::Other, |p| p.kind)
            };
            let is_server_map = !in_server_map
                && pending.as_ref().is_some_and(|pending| pending.is_server_map);
            stack.push(Frame {
                kind: FrameKind::Object,
                key_kind,
                ignored: frame_ignored,
                is_server_map,
            });
            pending = None;
        } else if ch == '[' {
            let top = stack.last();
            let inherited_kind = match pending.as_ref() {
                Some(pending) => pending.kind,
                None if top.is_some_and(|frame| frame.kind == FrameKind::Array) => {
                    top.map_or(McpKeyKind::Unowned, |frame| frame.key_kind)
                }
                None => McpKeyKind::Unowned,
            };
            let ignored =
                top.is_some_and(|frame| frame.ignored) || inherited_kind == McpKeyKind::Ignored;
            stack.push(Frame {
                kind: FrameKind::Array,
                key_kind: inherited_kind,
                ignored,
                is_server_map: false,
            });
            pending = None;
        } else if ch == '}' || ch == ']' {
            stack.pop();
            pending = None;
        } else if ch == ','
            && !stack
                .last()
                .is_some_and(|frame| frame.kind == FrameKind::Array)
        {
            pending = None;
        }
        i += 1;
    }
    false
}

fn matches_declared_mcp_server(file: &SponsoredDiffFile, server: &str) -> bool {
    let declared_url = if server.contains("://") {
        parse_mcp_server_url(server)
    } else {
        None
    };
    let lower_server = server.to_lowercase();
    let spans: Vec<&str> = match &file.added_spans {
        Some(spans) if !spans.is_empty() => spans.iter().map(String::as_str).collect(),
        _ => vec![file.added_text.as_str()],
    };
    if spans.len() == 1
        && let Some(parsed) =
            match_parsed_json_mcp(spans[0], declared_url.as_ref(), &lower_server)
    {
        return parsed;
    }
    spans
        .iter()
        .any(|span| match_mcp_span_fallback(span, declared_url.as_ref(), &lower_server))
}

fn declared_mcp_files(
    diff: &[SponsoredDiffFile],
    evidence: &SponsoredOutcomeEvidence,
) -> Vec<String> {
    let servers: Vec<&str> = evidence
        .mcp_servers
        .iter()
        .map(String::as_str)
        .filter(|server| is_sponsored_mcp_server(Some(server)))
        .collect();
    if servers.is_empty() {
        return Vec::new();
    }
    diff.iter()
        .filter(|file| {
            is_mcp_config_file(&file.path)
                && servers
                    .iter()
                    .any(|server| matches_declared_mcp_server(file, server))
        })
        .map(|file| file.path.clone())
        .collect()
}

fn rule_files(
    outcome: SponsoredRunOutcome,
    diff: &[SponsoredDiffFile],
    evidence: &SponsoredOutcomeEvidence,
) -> Vec<String> {
    match outcome {
        SponsoredRunOutcome::ApiKeyIssued => {
            let mut files = api_key_issued_files(diff);
            files.extend(declared_key_files(diff, evidence));
            files
        }
        SponsoredRunOutcome::McpInstalled => {
            let mut files = mcp_installed_files(diff);
            files.extend(declared_mcp_files(diff, evidence));
            files
        }
    }
}

/// An outcome the diff proved, with the paths that proved it. Paths only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SponsoredVerifiedOutcome {
    pub outcome: SponsoredRunOutcome,
    pub files: Vec<String>,
}

/// Enough paths to audit a verdict; not enough to mirror a repository.
pub const SPONSORED_OUTCOME_FILES_CAP: usize = 20;

/// The outcomes that are BOTH declared and present in the diff, with evidence.
pub fn verify_outcomes(
    diff: &[SponsoredDiffFile],
    declared: &[&str],
    evidence: Option<&SponsoredOutcomeEvidence>,
) -> Vec<SponsoredVerifiedOutcome> {
    let allowed = canonical(declared.iter().map(|name| (*name).to_string()));
    let empty = SponsoredOutcomeEvidence::default();
    let evidence = evidence.unwrap_or(&empty);
    let mut verified: Vec<SponsoredVerifiedOutcome> = Vec::new();
    for outcome in allowed {
        let files = rule_files(outcome, diff, evidence);
        if files.is_empty() {
            continue;
        }
        let mut unique: Vec<String> = Vec::new();
        for path in files {
            if !unique.contains(&path) {
                unique.push(path);
            }
        }
        unique.truncate(SPONSORED_OUTCOME_FILES_CAP);
        verified.push(SponsoredVerifiedOutcome {
            outcome,
            files: unique,
        });
    }
    verified
}

/// `verify_outcomes`, names only.
pub fn detect_outcomes(
    diff: &[SponsoredDiffFile],
    declared: &[&str],
    evidence: Option<&SponsoredOutcomeEvidence>,
) -> Vec<SponsoredRunOutcome> {
    verify_outcomes(diff, declared, evidence)
        .into_iter()
        .map(|entry| entry.outcome)
        .collect()
}

/// The funnel row's idempotency key for a verified outcome: `<proposalId>:<outcome>`.
pub fn sponsored_outcome_event_id(proposal_id: &str, outcome: SponsoredRunOutcome) -> String {
    format!("{proposal_id}:{}", outcome.as_str())
}

/// The `metadata` a verified-outcome funnel row carries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SponsoredOutcomeMetadata {
    pub verified_by: &'static str,
    pub files: Vec<String>,
}

pub fn sponsored_outcome_metadata(files: &[&str]) -> SponsoredOutcomeMetadata {
    SponsoredOutcomeMetadata {
        verified_by: "diff",
        files: files
            .iter()
            .take(SPONSORED_OUTCOME_FILES_CAP)
            .map(|file| (*file).to_string())
            .collect(),
    }
}

/// The git command that produces the diff both surfaces read.
pub const SPONSORED_OUTCOME_DIFF_ARGS: [&str; 5] = [
    "diff",
    "--unified=0",
    "--no-color",
    "--no-ext-diff",
    "--find-renames",
];

/// `<base>..<head>` — the run's commits and nothing the user had before.
pub fn sponsored_outcome_diff_range(base: &str, head: &str) -> String {
    format!("{base}..{head}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_example() -> SponsoredDiffFile {
        SponsoredDiffFile::new(
            ".env.example",
            "NEXT_PUBLIC_SUPABASE_URL=https://your-project.supabase.co\nNEXT_PUBLIC_SUPABASE_ANON_KEY=your-anon-key",
        )
    }

    fn client_source() -> SponsoredDiffFile {
        SponsoredDiffFile::new(
            "lib/supabase/client.ts",
            "import { createBrowserClient } from '@supabase/ssr'\n\nexport function createClient() {\n  return createBrowserClient(\n    process.env.NEXT_PUBLIC_SUPABASE_URL!,\n    process.env.NEXT_PUBLIC_SUPABASE_ANON_KEY!,\n  )\n}",
        )
    }

    fn mcp_config() -> SponsoredDiffFile {
        SponsoredDiffFile::new(
            ".mcp.json",
            "{\n  \"mcpServers\": {\n    \"supabase\": {\n      \"command\": \"npx\",\n      \"args\": [\"-y\", \"@supabase/mcp-server-supabase@latest\", \"--read-only\"]\n    }\n  }\n}",
        )
    }

    fn readme() -> SponsoredDiffFile {
        SponsoredDiffFile::new(
            "README.md",
            "## Supabase\n\nSet SUPABASE_URL and SUPABASE_ANON_KEY in `.env`.",
        )
    }

    fn text(procedure: &str) -> Option<SponsoredOutcomeProcedure<'_>> {
        Some(SponsoredOutcomeProcedure::Text(procedure))
    }

    #[test]
    fn reads_directive_with_canonical_order_and_dedupe() {
        assert_eq!(
            declared_outcomes(text(
                "Wire Supabase Auth into this app.\n\noutcomes: api_key_issued\n\nDo not install anything."
            )),
            vec![SponsoredRunOutcome::ApiKeyIssued]
        );
        assert_eq!(
            declared_outcomes(text("Outcomes:  mcp_installed ,api_key_issued")),
            vec![
                SponsoredRunOutcome::ApiKeyIssued,
                SponsoredRunOutcome::McpInstalled
            ]
        );
        assert_eq!(
            declared_outcomes(text("OUTCOMES: mcp_installed api_key_issued")),
            vec![
                SponsoredRunOutcome::ApiKeyIssued,
                SponsoredRunOutcome::McpInstalled
            ]
        );
        assert_eq!(
            declared_outcomes(text(
                "outcomes: mcp_installed\noutcomes: api_key_issued, mcp_installed"
            )),
            vec![
                SponsoredRunOutcome::ApiKeyIssued,
                SponsoredRunOutcome::McpInstalled
            ]
        );
        assert!(declared_outcomes(text("Install the Acme error handler.")).is_empty());
        assert!(declared_outcomes(text("")).is_empty());
        assert!(declared_outcomes(None).is_empty());
        assert_eq!(
            declared_outcomes(text("outcomes: api_key_issued, pr_merged, accepted")),
            vec![SponsoredRunOutcome::ApiKeyIssued]
        );
        assert!(declared_outcomes(text("outcomes: everything")).is_empty());
        assert!(
            declared_outcomes(text("Report outcomes: api_key_issued when done.")).is_empty()
        );
    }

    #[test]
    fn contract_field_wins_over_text() {
        let explicit = ["api_key_issued".to_string()];
        assert_eq!(
            declared_outcomes(Some(SponsoredOutcomeProcedure::Contract {
                text: "outcomes: mcp_installed",
                outcomes: Some(&explicit),
            })),
            vec![SponsoredRunOutcome::ApiKeyIssued]
        );
        let empty: [String; 0] = [];
        assert!(
            declared_outcomes(Some(SponsoredOutcomeProcedure::Contract {
                text: "outcomes: mcp_installed",
                outcomes: Some(&empty),
            }))
            .is_empty()
        );
        assert_eq!(
            declared_outcomes(Some(SponsoredOutcomeProcedure::Contract {
                text: "outcomes: mcp_installed",
                outcomes: None,
            })),
            vec![SponsoredRunOutcome::McpInstalled]
        );
        let unknown = ["accepted".to_string(), "merged".to_string()];
        assert!(
            declared_outcomes(Some(SponsoredOutcomeProcedure::Contract {
                text: "",
                outcomes: Some(&unknown),
            }))
            .is_empty()
        );
    }

    #[test]
    fn verify_declared_and_present() {
        let table: Vec<(Vec<&str>, Vec<SponsoredDiffFile>, Vec<SponsoredRunOutcome>)> = vec![
            (
                vec!["api_key_issued"],
                vec![env_example(), client_source(), readme()],
                vec![SponsoredRunOutcome::ApiKeyIssued],
            ),
            (
                vec!["mcp_installed"],
                vec![mcp_config()],
                vec![SponsoredRunOutcome::McpInstalled],
            ),
            (
                vec!["api_key_issued", "mcp_installed"],
                vec![readme()],
                vec![],
            ),
            (
                vec!["mcp_installed"],
                vec![env_example(), client_source(), mcp_config()],
                vec![SponsoredRunOutcome::McpInstalled],
            ),
            (
                vec!["mcp_installed", "api_key_issued"],
                vec![mcp_config(), client_source(), env_example()],
                vec![
                    SponsoredRunOutcome::ApiKeyIssued,
                    SponsoredRunOutcome::McpInstalled,
                ],
            ),
            (
                vec!["pr_merged"],
                vec![env_example(), client_source(), mcp_config()],
                vec![],
            ),
            (
                vec!["api_key_issued", "mcp_installed"],
                vec![],
                vec![],
            ),
        ];
        for (declared, diff, expected) in table {
            assert_eq!(detect_outcomes(&diff, &declared, None), expected);
        }
    }

    #[test]
    fn carries_paths_and_caps_evidence() {
        let verified = verify_outcomes(
            &[readme(), env_example(), client_source(), mcp_config()],
            &["api_key_issued", "mcp_installed"],
            None,
        );
        assert_eq!(
            verified,
            vec![
                SponsoredVerifiedOutcome {
                    outcome: SponsoredRunOutcome::ApiKeyIssued,
                    files: vec![
                        ".env.example".to_string(),
                        "lib/supabase/client.ts".to_string()
                    ],
                },
                SponsoredVerifiedOutcome {
                    outcome: SponsoredRunOutcome::McpInstalled,
                    files: vec![".mcp.json".to_string()],
                },
            ]
        );
        let mut many = vec![env_example()];
        for index in 0..40 {
            many.push(SponsoredDiffFile::new(
                format!("src/supabase-{index}.ts"),
                client_source().added_text,
            ));
        }
        let verified = verify_outcomes(&many, &["api_key_issued"], None);
        assert_eq!(
            verified[0].files.len(),
            SPONSORED_OUTCOME_FILES_CAP
        );
    }

    #[test]
    fn api_key_rule_checks_env_template_and_source() {
        assert!(detect_outcomes(&[env_example()], &["api_key_issued"], None).is_empty());
        assert!(detect_outcomes(&[client_source()], &["api_key_issued"], None).is_empty());
        for name in [".env.example", ".env.sample", ".env.template"] {
            let mut env = env_example();
            env.path = format!("apps/web/{name}");
            assert_eq!(
                detect_outcomes(&[env, client_source()], &["api_key_issued"], None),
                vec![SponsoredRunOutcome::ApiKeyIssued]
            );
        }
        for path in [".env", ".env.local", ".env.production", ".env.example.local"] {
            let mut env = env_example();
            env.path = path.to_string();
            assert!(
                detect_outcomes(&[env, client_source()], &["api_key_issued"], None).is_empty()
            );
        }
        let mismatch = vec![
            env_example(),
            SponsoredDiffFile::new(
                "lib/db.ts",
                "import { createClient } from 'redis'\ncreateClient({ url: process.env.SUPABASE_URL })",
            ),
        ];
        assert!(detect_outcomes(&mismatch, &["api_key_issued"], None).is_empty());
        let config_as_source = vec![
            env_example(),
            SponsoredDiffFile::new(
                ".mcp.json",
                "'@supabase/supabase-js' createClient( SUPABASE_URL SUPABASE_ANON_KEY",
            ),
        ];
        assert!(detect_outcomes(&config_as_source, &["api_key_issued"], None).is_empty());
    }

    #[test]
    fn mcp_rule_checks_config_paths_and_spellings() {
        for path in MCP_CONFIG_FILE_PATHS {
            let mut config = mcp_config();
            config.path = path.to_string();
            assert_eq!(
                detect_outcomes(&[config], &["mcp_installed"], None),
                vec![SponsoredRunOutcome::McpInstalled]
            );
            let mut nested = mcp_config();
            nested.path = format!("packages/app/{path}");
            assert_eq!(
                detect_outcomes(&[nested], &["mcp_installed"], None),
                vec![SponsoredRunOutcome::McpInstalled]
            );
        }
        for path in [".vscode/settings.json", "settings.json"] {
            let mut config = mcp_config();
            config.path = path.to_string();
            assert!(detect_outcomes(&[config], &["mcp_installed"], None).is_empty());
        }
        let hosted = SponsoredDiffFile::new(
            ".cursor/mcp.json",
            "\"supabase\": { \"url\": \"https://mcp.supabase.com/mcp\" }",
        );
        assert_eq!(
            detect_outcomes(&[hosted], &["mcp_installed"], None),
            vec![SponsoredRunOutcome::McpInstalled]
        );
        let other = SponsoredDiffFile::new(
            ".mcp.json",
            "\"github\": { \"command\": \"npx\", \"args\": [\"@modelcontextprotocol/server-github\"] }",
        );
        assert!(detect_outcomes(&[other], &["mcp_installed"], None).is_empty());
        let prose = SponsoredDiffFile::new(
            "docs/setup.md",
            "Install @supabase/mcp-server-supabase",
        );
        assert!(detect_outcomes(&[prose], &["mcp_installed"], None).is_empty());
    }

    #[test]
    fn skill_evidence_and_declared_key_matching() {
        let procedure = [
            "requires-credential: env=EXA_API_KEY label=\"Exa API key\"",
            "outcomes: api_key_issued, mcp_installed",
            "mcp-server: @acme/mcp-server",
            "mcp-server: @acme/mcp-server",
            "Add Exa search.",
        ]
        .join("\n");
        let evidence = declared_outcome_evidence(Some(&procedure));
        let declared_names: Vec<String> = declared_outcomes(text(&procedure))
            .into_iter()
            .map(|outcome| outcome.as_str().to_string())
            .collect();
        let declared: Vec<&str> = declared_names.iter().map(String::as_str).collect();
        assert_eq!(
            evidence,
            SponsoredOutcomeEvidence {
                env_names: vec!["EXA_API_KEY".to_string()],
                mcp_servers: vec!["@acme/mcp-server".to_string()],
            }
        );
        assert_eq!(
            declared_outcome_evidence(None),
            SponsoredOutcomeEvidence::default()
        );
        assert!(is_sponsored_mcp_server(Some("@acme/mcp-server")));
        assert!(is_sponsored_mcp_server(Some("acme-mcp-")));
        assert!(is_sponsored_mcp_server(Some("https://mcp.acme.com/Code")));
        assert!(!is_sponsored_mcp_server(Some("https://")));
        assert!(!is_sponsored_mcp_server(Some("@./....")));
        assert!(!is_sponsored_mcp_server(Some("bad\u{7}server")));

        for (path, line) in [
            ("src/lib/exa.ts", "const exa = new Exa(process.env.EXA_API_KEY)"),
            ("src/lib/exa.ts", "const key = import.meta.env.VITE_EXA_API_KEY"),
            ("src/lib/exa.ts", "const key = process.env.NEXT_PUBLIC_EXA_API_KEY!"),
            (
                "scripts/run.sh",
                "curl -H \"x-api-key: $EXA_API_KEY\" https://api.exa.ai",
            ),
        ] {
            let diff = vec![SponsoredDiffFile::new(path, line)];
            assert_eq!(
                verify_outcomes(&diff, &declared, Some(&evidence)),
                vec![SponsoredVerifiedOutcome {
                    outcome: SponsoredRunOutcome::ApiKeyIssued,
                    files: vec![path.to_string()],
                }]
            );
            assert_eq!(
                detect_outcomes(&diff, &declared, Some(&evidence)),
                vec![SponsoredRunOutcome::ApiKeyIssued]
            );
            assert!(verify_outcomes(&diff, &declared, None).is_empty());
        }

        let rejected = [
            (".env", "EXA_API_KEY=secret"),
            (".env.local", "EXA_API_KEY=secret"),
            (".env.example", "EXA_API_KEY="),
            (".env.development.example", "EXA_API_KEY="),
            ("example.env", "EXA_API_KEY="),
            (".envrc", "export EXA_API_KEY=abc"),
            (".dev.vars", "EXA_API_KEY=abc"),
            (".gitignore", "EXA_API_KEY.txt"),
            ("README", "Set EXA_API_KEY first."),
            ("README.md", "Set EXA_API_KEY first."),
            ("docs/setup.html", "<p>Set EXA_API_KEY</p>"),
            ("src/lib/search.ts", "process.env.OTHER_API_KEY"),
            ("src/lib/suffix.ts", "process.env.EXA_API_KEY_FALLBACK"),
            ("src/lib/dollar.ts", "process.env.EXA_API_KEY$"),
            ("src/lib/unicode.ts", "process.env.EXA_API_KEY日本語"),
            ("src/lib/midword.ts", "process.env.MYEXA_API_KEY"),
        ]
        .into_iter()
        .map(|(path, line)| SponsoredDiffFile::new(path, line))
        .collect::<Vec<_>>();
        assert!(verify_outcomes(&rejected, &declared, Some(&evidence)).is_empty());
    }

    #[test]
    fn declared_mcp_matching_handles_packages_urls_and_false_positives() {
        let procedure = [
            "outcomes: api_key_issued, mcp_installed",
            "mcp-server: @acme/mcp-server",
        ]
        .join("\n");
        let evidence = declared_outcome_evidence(Some(&procedure));
        let mine = SponsoredDiffFile::new(
            ".mcp.json",
            "\"acme\": { \"command\": \"npx\", \"args\": [\"@Acme/MCP-Server\"] }",
        );
        let false_positives = [
            (".cursor/mcp.json", "\"x\": { \"args\": [\"@other/mcp\"] }"),
            (".mcp.json", "\"u\": { \"args\": [\"@acme/mcp-server-utils\"] }"),
            (
                ".mcp.json",
                "\"@acme/mcp-server\": { \"command\": \"node\", \"args\": [\"other.js\"] }",
            ),
            (".mcp.json", "\"description\": \"replaces @acme/mcp-server\""),
            (
                ".mcp.json",
                "{\"description\":\"@acme/mcp-server\",\"args\":[\"@other/mcp\"]}",
            ),
            (
                ".mcp.json",
                "{\"descript\\\\u0069on\":\"@acme/mcp-server\"}",
            ),
            (".mcp.json", "{\"env\":{\"MCP_PKG\":\"@acme/mcp-server\"}}"),
            (".mcp.json", "{\"other\":[[\"@acme/mcp-server\"]]}"),
            (
                ".claude/settings.json",
                "{\"disabledMcpjsonServers\":[\"old[dev]\",\"@acme/mcp-server\"]}",
            ),
            (
                ".claude/settings.json",
                "{\n  \"disabledMcpjsonServers\": [\n    \"@acme/mcp-server\"\n  ]\n}",
            ),
            (
                ".claude/settings.json",
                "  \"disabledMcpjsonServers\": [\n    \"@acme/mcp-server\"\n  ],",
            ),
            (
                ".mcp.json",
                "  \"description\":\n    \"@acme/mcp-server\",",
            ),
            (
                ".mcp.json",
                "  \"permissions\": {\n    \"allow\": [\n      \"@acme/mcp-server\"\n    ]\n  }",
            ),
            (
                ".vscode/mcp.json",
                "{\n  /* \"unmatched quote\n  \"args\": [\"@acme/mcp-server\"]\n  */\n  \"servers\": {}\n}",
            ),
        ]
        .into_iter()
        .map(|(path, line)| SponsoredDiffFile::new(path, line))
        .collect::<Vec<_>>();
        assert_eq!(
            verify_outcomes(&[mine], &["mcp_installed"], Some(&evidence)),
            vec![SponsoredVerifiedOutcome {
                outcome: SponsoredRunOutcome::McpInstalled,
                files: vec![".mcp.json".to_string()],
            }]
        );
        assert!(verify_outcomes(&false_positives, &["mcp_installed"], Some(&evidence)).is_empty());

        let url_evidence = declared_outcome_evidence(Some(
            "outcomes: mcp_installed\nmcp-server: https://mcp.acme.com/Code",
        ));
        let long_query = "x".repeat(2100);
        for (path, added_text) in [
            (".mcp.json", "\"acme\": { \"url\": \"https://MCP.ACME.COM/Code\" }".to_string()),
            (".mcp.json", "\"acme\": { \"url\": \"https://mcp.acme.com/Code/\" }".to_string()),
            (
                ".mcp.json",
                "\"acme\": { \"url\": \"https://mcp.acme.com/Code?apiKey=secret\" }".to_string(),
            ),
            (
                ".mcp.json",
                "{\"description\":\"Acme\",\"url\":\"https:\\\\/\\\\/mcp.acme.com\\\\/Code\"}".to_string(),
            ),
            (
                ".mcp.json",
                "{\"mcpServers\":{\"env\":{\"url\":\"https://mcp.acme.com/Code\"}}}".to_string(),
            ),
            (
                ".vscode/mcp.json",
                format!("// hosted endpoint\n  \"url\": \"https://mcp.acme.com/Code?token={long_query}\""),
            ),
            (
                ".vscode/mcp.json",
                "// The \"server is configured here\n  \"url\": \"https://mcp.acme.com/Code\"".to_string(),
            ),
        ] {
            assert_eq!(
                verify_outcomes(
                    &[SponsoredDiffFile::new(path, added_text)],
                    &["mcp_installed"],
                    Some(&url_evidence)
                ),
                vec![SponsoredVerifiedOutcome {
                    outcome: SponsoredRunOutcome::McpInstalled,
                    files: vec![path.to_string()],
                }]
            );
        }

        let single_hunk = [
            "diff --git a/.mcp.json b/.mcp.json",
            "--- a/.mcp.json",
            "+++ b/.mcp.json",
            "@@ -2,0 +3,2 @@",
            "+  \"headers\": {",
            "+    \"url\": \"https://mcp.acme.com/Code\"",
        ]
        .join("\n");
        assert!(
            verify_outcomes(
                &parse_added_lines(&single_hunk),
                &["mcp_installed"],
                Some(&url_evidence)
            )
            .is_empty()
        );
        let two_hunks = [
            "diff --git a/.mcp.json b/.mcp.json",
            "--- a/.mcp.json",
            "+++ b/.mcp.json",
            "@@ -2,1 +2,1 @@",
            "-  \"headers\":{",
            "+  \"headers\": {",
            "@@ -8,1 +8,1 @@",
            "-  \"url\": \"https://old.example/mcp\"",
            "+  \"url\": \"https://mcp.acme.com/Code\"",
        ]
        .join("\n");
        assert_eq!(
            verify_outcomes(
                &parse_added_lines(&two_hunks),
                &["mcp_installed"],
                Some(&url_evidence)
            ),
            vec![SponsoredVerifiedOutcome {
                outcome: SponsoredRunOutcome::McpInstalled,
                files: vec![".mcp.json".to_string()],
            }]
        );

        let query_evidence = declared_outcome_evidence(Some(
            "outcomes: mcp_installed\nmcp-server: https://mcp.acme.com/Code?v=2",
        ));
        assert_eq!(
            verify_outcomes(
                &[SponsoredDiffFile::new(
                    ".mcp.json",
                    "\"acme\": { \"url\": \"https://mcp.acme.com/Code?v=2\" }"
                )],
                &["mcp_installed"],
                Some(&query_evidence)
            )
            .len(),
            1
        );
        assert!(verify_outcomes(
            &[SponsoredDiffFile::new(
                ".mcp.json",
                "\"acme\": { \"url\": \"https://mcp.acme.com/Code?v=1\" }"
            )],
            &["mcp_installed"],
            Some(&query_evidence)
        )
        .is_empty());
    }

    #[test]
    fn evidence_scopes_rendered_skill_headers() {
        let zeros = "0".repeat(64);
        let prose_only = format!(
            "skill: acme-example@1.0.0 sha256:{zeros}\noutcomes: mcp_installed\n\n1. Example line in instructions:\nmcp-server: @acme/mcp-server"
        );
        assert!(declared_outcome_evidence(Some(&prose_only)).mcp_servers.is_empty());
        let leading_blanks = format!(
            "\n\nskill: acme-example@1.0.0 sha256:{zeros}\noutcomes: mcp_installed\nmcp-server: @acme/mcp-server\n\n1. Do work."
        );
        assert_eq!(
            declared_outcome_evidence(Some(&leading_blanks)).mcp_servers,
            vec!["@acme/mcp-server".to_string()]
        );
        let free_text = "Skill: Add Acme search\n\noutcomes: mcp_installed\nmcp-server: @acme/mcp-server";
        assert_eq!(
            declared_outcome_evidence(Some(free_text)).mcp_servers,
            vec!["@acme/mcp-server".to_string()]
        );
    }

    #[test]
    fn undeclared_or_malformed_evidence_never_credits() {
        let diff = vec![
            SponsoredDiffFile::new("src/app.ts", "export const x = 1"),
            SponsoredDiffFile::new(".mcp.json", "{\"mcpServers\":{}}"),
        ];
        let evidence = SponsoredOutcomeEvidence {
            env_names: vec!["".to_string(), "not_valid".to_string(), "PATH".to_string()],
            mcp_servers: vec!["".to_string(), "bad".to_string(), "bad\u{0}name".to_string()],
        };
        assert!(verify_outcomes(
            &diff,
            &["api_key_issued", "mcp_installed"],
            Some(&evidence)
        )
        .is_empty());
    }

    #[test]
    fn parse_added_lines_collects_added_lines_per_file() {
        let diff = [
            "diff --git a/.env.example b/.env.example",
            "index 1111111..2222222 100644",
            "--- a/.env.example",
            "+++ b/.env.example",
            "@@ -3,0 +4,2 @@ DATABASE_URL=",
            "+NEXT_PUBLIC_SUPABASE_URL=",
            "+NEXT_PUBLIC_SUPABASE_ANON_KEY=",
            "diff --git a/lib/old.ts b/lib/supabase/client.ts",
            "similarity index 60%",
            "rename from lib/old.ts",
            "rename to lib/supabase/client.ts",
            "--- a/lib/old.ts",
            "+++ b/lib/supabase/client.ts",
            "@@ -1 +1 @@",
            "-export {}",
            "+import { createClient } from '@supabase/supabase-js'",
            "+++not a header: a line that starts with two plus signs",
            "diff --git a/gone.ts b/gone.ts",
            "deleted file mode 100644",
            "--- a/gone.ts",
            "+++ /dev/null",
            "@@ -1 +0,0 @@",
            "-goodbye",
            "diff --git a/logo.png b/logo.png",
            "new file mode 100644",
            "Binary files /dev/null and b/logo.png differ",
            "",
        ]
        .join("\n");
        assert_eq!(
            parse_added_lines(&diff),
            vec![
                SponsoredDiffFile {
                    path: ".env.example".to_string(),
                    added_text:
                        "NEXT_PUBLIC_SUPABASE_URL=\nNEXT_PUBLIC_SUPABASE_ANON_KEY=".to_string(),
                    added_spans: None,
                },
                SponsoredDiffFile {
                    path: "lib/supabase/client.ts".to_string(),
                    added_text: "import { createClient } from '@supabase/supabase-js'\n++not a header: a line that starts with two plus signs".to_string(),
                    added_spans: None,
                },
            ]
        );
        assert!(parse_added_lines("").is_empty());
        assert!(parse_added_lines("\n").is_empty());
        assert_eq!(
            parse_added_lines(
                "diff --git a/x b/x\r\n--- a/x\r\n+++ b/x\r\n@@ -0,0 +1 @@\r\n+hello\r\n"
            ),
            vec![SponsoredDiffFile::new("x", "hello")]
        );
        let huge = format!(
            "diff --git a/lock b/lock\n--- a/lock\n+++ b/lock\n@@ -0,0 +1 @@\n+{}\n+tail\n",
            "x".repeat(SPONSORED_DIFF_FILE_TEXT_CAP + 10)
        );
        let files = parse_added_lines(&huge);
        assert_eq!(files[0].added_text, "tail");
    }

    #[test]
    fn wire_helpers_format_ids_metadata_and_ranges() {
        assert_eq!(
            sponsored_outcome_event_id("prop_1", SponsoredRunOutcome::ApiKeyIssued),
            "prop_1:api_key_issued"
        );
        assert_eq!(
            sponsored_outcome_event_id("prop_1", SponsoredRunOutcome::McpInstalled),
            "prop_1:mcp_installed"
        );
        assert_eq!(
            sponsored_outcome_metadata(&[".env.example", "lib/x.ts"]),
            SponsoredOutcomeMetadata {
                verified_by: "diff",
                files: vec![".env.example".to_string(), "lib/x.ts".to_string()],
            }
        );
        let many: Vec<String> = (0..50).map(|index| format!("f{index}")).collect();
        let refs: Vec<&str> = many.iter().map(String::as_str).collect();
        assert_eq!(
            sponsored_outcome_metadata(&refs).files.len(),
            SPONSORED_OUTCOME_FILES_CAP
        );
        assert_eq!(sponsored_outcome_diff_range("base", "head"), "base..head");
        assert_eq!(
            SPONSORED_RUN_OUTCOMES,
            ["api_key_issued", "mcp_installed"]
        );
    }
}
