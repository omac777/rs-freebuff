//! `/import`: scan Claude Code, Codex, Cursor, and Antigravity setup files.
//! Port of `common/src/setup-import` and `cli/src/commands/setup-import.ts`.
#![allow(clippy::result_unit_err)]

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use async_trait::async_trait;
use hmac::{Hmac, Mac};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use url::Url;
use uuid::Uuid;

type HmacSha256 = Hmac<Sha256>;

pub const UNREADABLE_REASON: &str =
    "This file is unreadable, linked, too large, or has an unsupported format.";

// ---------------------------------------------------------------- types

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SetupImportSource {
    Claude,
    Codex,
    Cursor,
    Antigravity,
}

impl SetupImportSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Cursor => "cursor",
            Self::Antigravity => "antigravity",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
            Self::Cursor => "Cursor",
            Self::Antigravity => "Antigravity",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SetupImportKind {
    Skill,
    Command,
    Instructions,
    Mcp,
    Hook,
}

impl SetupImportKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Skill => "skill",
            Self::Command => "command",
            Self::Instructions => "instructions",
            Self::Mcp => "mcp",
            Self::Hook => "hook",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemStatus {
    Available,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SetupImportItem {
    pub id: String,
    pub source: SetupImportSource,
    pub kind: SetupImportKind,
    pub display_name: String,
    pub status: ItemStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloudSkillFile {
    pub path: String,
    pub contents: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloudSkill {
    pub name: String,
    pub description: String,
    pub instructions: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<CloudSkillFile>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookAddInput {
    pub event: String,
    pub matcher: String,
    pub command: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum SetupImportMcp {
    Stdio {
        command: String,
        args: Vec<String>,
        env: std::collections::BTreeMap<String, String>,
    },
    Http {
        url: String,
        headers: std::collections::BTreeMap<String, String>,
    },
}

impl SetupImportMcp {
    pub fn kind_name(&self) -> &'static str {
        match self {
            Self::Stdio { .. } => "stdio",
            Self::Http { .. } => "http",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum LocalCandidate {
    Skill { value: CloudSkill },
    Command { value: CloudSkill },
    Instructions { value: String },
    Hook { value: HookAddInput },
    Mcp { name: String, value: SetupImportMcp },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ScannedItem {
    pub item: SetupImportItem,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub candidate: Option<LocalCandidate>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SetupImportOutcome {
    Imported,
    Unchanged,
    Conflict,
    Unsupported,
    Failed,
    Declined,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SetupImportResult {
    pub id: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[async_trait(?Send)]
pub trait SetupImportSinks {
    async fn skill(&mut self, skill: &CloudSkill, item: &SetupImportItem) -> SetupImportOutcome;
    async fn instructions(&mut self, text: &str, item: &SetupImportItem) -> SetupImportOutcome;
    async fn hook(&mut self, hook: &HookAddInput, item: &SetupImportItem) -> SetupImportOutcome;
    async fn mcp(
        &mut self,
        name: &str,
        config: &SetupImportMcp,
        item: &SetupImportItem,
    ) -> SetupImportOutcome;
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SetupImportOptions {
    pub home: Option<PathBuf>,
    pub claude_dir: Option<PathBuf>,
    pub codex_dir: Option<PathBuf>,
    pub cursor_dir: Option<PathBuf>,
    pub antigravity_dir: Option<PathBuf>,
    pub gemini_dir: Option<PathBuf>,
}

impl SetupImportOptions {
    pub fn with_home(home: PathBuf) -> Self {
        Self {
            home: Some(home),
            ..Self::default()
        }
    }
}

// ---------------------------------------------------------------- file safety

fn absolute_clean(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    }
}

fn is_regular_unlinked(path: &Path) -> Result<bool, ()> {
    let Ok(link_metadata) = std::fs::symlink_metadata(path) else {
        return Ok(false);
    };
    if link_metadata.file_type().is_symlink() {
        return Err(());
    }
    let Ok(canonical) = std::fs::canonicalize(path) else {
        return Ok(false);
    };
    Ok(canonical == absolute_clean(path))
}

/// Read a regular, non-linked UTF-8 text file up to `cap` bytes.
/// `Ok(None)` means the file does not exist.
pub fn regular_text(path: &Path, cap: usize) -> Result<Option<String>, ()> {
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
        Ok(_) => {}
    }
    if !is_regular_unlinked(path)? {
        return Err(());
    }
    let metadata = std::fs::metadata(path).map_err(|_| ())?;
    if !metadata.is_file() || metadata.len() > cap as u64 {
        return Err(());
    }
    let bytes = std::fs::read(path).map_err(|_| ())?;
    if bytes.len() as u64 != metadata.len() || bytes.len() > cap {
        return Err(());
    }
    if bytes.contains(&0) {
        return Err(());
    }
    String::from_utf8(bytes).map(Some).map_err(|_| ())
}

/// Immediate child names, sorted, without dotfiles. Bounded by `limit`.
/// A missing directory is ordinary; an unsafe or too-full directory is an error.
pub fn entries(path: &Path, limit: usize) -> Result<Vec<String>, ()> {
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(()),
        Ok(_) => {}
    }
    if !is_regular_unlinked(path)? {
        return Err(());
    }
    let metadata = std::fs::metadata(path).map_err(|_| ())?;
    if !metadata.is_dir() {
        return Err(());
    }
    let mut names = Vec::new();
    for entry in std::fs::read_dir(path).map_err(|_| ())? {
        let entry = entry.map_err(|_| ())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        if names.len() >= limit {
            return Err(());
        }
        names.push(name);
    }
    names.sort();
    Ok(names)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillResource {
    pub path: String,
    pub contents: String,
}

/// Supporting files under a skill folder, excluding SKILL.md. Bounded.
pub fn skill_resources(root: &Path) -> Result<Vec<SkillResource>, ()> {
    fn collect(
        root: &Path,
        relative: &str,
        files: &mut Vec<SkillResource>,
        total: &mut usize,
        visited: &mut usize,
    ) -> Result<(), ()> {
        let dir = if relative.is_empty() {
            root.to_path_buf()
        } else {
            root.join(relative)
        };
        for name in entries(&dir, 101)? {
            let path = if relative.is_empty() {
                name.clone()
            } else {
                format!("{relative}/{name}")
            };
            if path == "SKILL.md" {
                continue;
            }
            *visited += 1;
            if *visited > 200 || path.len() > 256 {
                return Err(());
            }
            let metadata = std::fs::symlink_metadata(root.join(&path)).map_err(|_| ())?;
            if metadata.is_dir() {
                if metadata.file_type().is_symlink() {
                    return Err(());
                }
                collect(root, &path, files, total, visited)?;
            } else {
                let contents = regular_text(&root.join(&path), 100_000)?
                    .ok_or(())?;
                if files.len() >= 100 {
                    return Err(());
                }
                *total += contents.len();
                if *total > 2_500_000 {
                    return Err(());
                }
                files.push(SkillResource { path, contents });
            }
        }
        Ok(())
    }

    let mut files = Vec::new();
    let mut total = 0;
    let mut visited = 0;
    collect(root, "", &mut files, &mut total, &mut visited)?;
    Ok(files)
}

// ---------------------------------------------------------------- formats

fn record(value: &Value) -> Result<&Map<String, Value>, ()> {
    value.as_object().ok_or(())
}

fn string_map(value: &Value) -> Result<std::collections::BTreeMap<String, String>, ()> {
    let map = record(value)?;
    let mut out = std::collections::BTreeMap::new();
    for (key, item) in map {
        let text = item.as_str().ok_or(())?;
        out.insert(key.clone(), text.to_string());
    }
    Ok(out)
}

fn variable_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Za-z_][A-Za-z0-9_]*$").expect("variable regex is valid"))
}

fn variable_in_text(text: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"\$\{?[A-Za-z_]").expect("variable-in-text regex is valid")
    });
    re.is_match(text)
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|n| n != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

fn push_env_vars(
    config: &Map<String, Value>,
    env: &mut std::collections::BTreeMap<String, String>,
) -> Result<(), ()> {
    let Some(value) = config.get("env_vars") else {
        return Ok(());
    };
    let array = value.as_array().ok_or(())?;
    for item in array {
        let reference = item.as_str().ok_or(())?;
        if !variable_regex().is_match(reference) {
            return Err(());
        }
        if env.contains_key(reference) {
            return Err(());
        }
        env.insert(reference.to_string(), format!("${{{reference}}}"));
    }
    Ok(())
}

/// Only equivalent transports and filters may be imported. In particular
/// dropping a source tool allowlist would expose additional tools, and
/// resolving env references here would leak values.
pub fn mcp_config(raw: &Value, source: SetupImportSource) -> Result<SetupImportMcp, ()> {
    let config = record(raw)?;
    let codex = source == SetupImportSource::Codex;
    let base_allowed = ["type", "command", "args", "env", "url", "headers"];
    let codex_allowed = [
        "http_headers",
        "env_http_headers",
        "bearer_token_env_var",
        "env_vars",
    ];
    for key in config.keys() {
        if !base_allowed.contains(&key.as_str())
            && !(codex && codex_allowed.contains(&key.as_str()))
        {
            return Err(());
        }
    }
    if let Some(command_value) = config.get("command") {
        if truthy(command_value) || command_value.is_string() {
            let mixed = ["url", "headers", "http_headers", "env_http_headers", "bearer_token_env_var"]
                .iter()
                .any(|key| config.get(*key).is_some_and(truthy))
                || config
                    .get("type")
                    .is_some_and(|value| truthy(value) && value.as_str() != Some("stdio"));
            if mixed {
                return Err(());
            }
            let command = command_value.as_str().map(str::trim).unwrap_or("");
            if command.is_empty() || variable_in_text(command) {
                return Err(());
            }
            let mut env = match config.get("env") {
                None | Some(Value::Null) => std::collections::BTreeMap::new(),
                Some(value) => string_map(value)?,
            };
            if codex {
                push_env_vars(config, &mut env)?;
            }
            let args = match config.get("args") {
                None | Some(Value::Null) => Vec::new(),
                Some(value) => value
                    .as_array()
                    .ok_or(())?
                    .iter()
                    .map(|item| item.as_str().map(str::to_string).ok_or(()))
                    .collect::<Result<Vec<_>, _>>()?,
            };
            return Ok(SetupImportMcp::Stdio {
                command: command.to_string(),
                args,
                env,
            });
        }
        // An explicit empty/null command falls through to HTTP validation in the
        // reference? `config.command !== undefined` is true for null, so fail.
        return Err(());
    }
    let unsupported_transport = ["args", "env_vars", "env"]
        .iter()
        .any(|key| config.get(*key).is_some_and(truthy))
        || config.get("type").is_some_and(|value| {
            truthy(value)
                && !matches!(value.as_str(), Some("http" | "streamable-http"))
        });
    if unsupported_transport {
        return Err(());
    }
    let endpoint = config.get("url").and_then(Value::as_str).ok_or(())?;
    if endpoint.is_empty() || variable_in_text(endpoint) {
        return Err(());
    }
    let url = Url::parse(endpoint).map_err(|_| ())?;
    let protocol = url.scheme();
    let host = url.host_str().unwrap_or("");
    let local = matches!(host, "localhost" | "127.0.0.1" | "[::1]" | "::1");
    if !url.username().is_empty()
        || url.password().is_some()
        || (protocol != "https" && !(protocol == "http" && local))
    {
        return Err(());
    }
    let headers_value = config.get("headers").filter(|value| !value.is_null());
    let http_headers_value = config.get("http_headers").filter(|value| !value.is_null());
    if headers_value.is_some() && http_headers_value.is_some() {
        return Err(());
    }
    let mut headers = match headers_value.or(http_headers_value) {
        Some(value) => string_map(value)?,
        None => std::collections::BTreeMap::new(),
    };
    if codex {
        // `config.headers` wins over `http_headers`; both present rejects.
        if let Some(value) = config.get("env_http_headers").filter(|value| !value.is_null()) {
            let env_headers = string_map(value)?;
            for (name, reference) in env_headers {
                if !variable_regex().is_match(&reference)
                    || headers
                        .keys()
                        .any(|key| key.eq_ignore_ascii_case(&name))
                {
                    return Err(());
                }
                headers.insert(name, format!("${{{reference}}}"));
            }
        }
        if let Some(value) = config.get("bearer_token_env_var") {
            let reference = value.as_str().ok_or(())?;
            if !variable_regex().is_match(reference)
                || headers.keys().any(|key| key.eq_ignore_ascii_case("authorization"))
            {
                return Err(());
            }
            headers.insert(
                "Authorization".to_string(),
                format!("Bearer ${{{reference}}}"),
            );
        }
    }
    let mut clean = url.clone();
    clean.set_fragment(None);
    let serialized = format!(
        "{}{}{}",
        url.origin().ascii_serialization(),
        url.path(),
        url.query().map(|query| format!("?{query}")).unwrap_or_default()
    );
    let _ = clean;
    Ok(SetupImportMcp::Http {
        url: serialized,
        headers,
    })
}

fn strip_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

/// YAML frontmatter between `---` markers at the very top.
/// Returns the metadata object and the body after the closing marker.
pub fn plain_frontmatter(content: &str) -> Option<(Map<String, Value>, String)> {
    let opener = Regex::new(r"^---[ \t]*\r?\n").expect("frontmatter opener regex is valid");
    let normalized = strip_bom(content).replace("\r\n", "\n");
    let opener_match = opener.find(&normalized)?;
    let after_open = &normalized[opener_match.end()..];
    let mut offset = 0usize;
    let mut close_start = None;
    let mut close_end = 0usize;
    for line in after_open.split_inclusive('\n') {
        let trimmed = line.trim_end_matches('\n').trim_end_matches('\r');
        if trimmed == "---" {
            close_start = Some(offset);
            close_end = offset + line.len();
            break;
        }
        offset += line.len();
    }
    let close_start = close_start?;
    let front = &after_open[..close_start];
    let body = &after_open[close_end..];
    let parsed: Value = serde_yaml::from_str(front).ok()?;
    let map = parsed.as_object()?.clone();
    if map.is_empty() {
        return None;
    }
    Some((map, body.to_string()))
}

/// Markdown with optional YAML frontmatter, as used for commands and rules.
/// A frontmatter block whose YAML is not an object is an error.
pub fn markdown(text: &str) -> Result<(Map<String, Value>, String), ()> {
    let pattern = Regex::new(r"(?s)^---\r?\n([\s\S]*?)\r?\n---(?:\r?\n|$)([\s\S]*)$")
        .expect("markdown frontmatter regex is valid");
    let Some(captures) = pattern.captures(text) else {
        return Ok((Map::new(), text.to_string()));
    };
    let raw = captures.get(1).map_or("", |m| m.as_str());
    let body = captures.get(2).map_or("", |m| m.as_str()).to_string();
    let parsed: Value = serde_yaml::from_str(raw).map_err(|_| ())?;
    let meta = match parsed {
        Value::Null => Map::new(),
        Value::Object(map) => map,
        _ => return Err(()),
    };
    Ok((meta, body))
}

// ---------------------------------------------------------------- cloud skill validation

fn skill_name_valid(name: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"^[a-z0-9][a-z0-9-]{0,63}$").expect("valid"));
    re.is_match(name)
}

fn strict_frontmatter_name_valid(name: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"^[a-z0-9]+(-[a-z0-9]+)*$").expect("valid"));
    name.len() <= 64 && re.is_match(name)
}

pub(crate) fn validate_cloud_skill(skill: &CloudSkill) -> Result<CloudSkill, ()> {
    if !skill_name_valid(&skill.name) {
        return Err(());
    }
    let description = skill.description.trim().to_string();
    if description.is_empty() || description.chars().count() > 1000 {
        return Err(());
    }
    let instructions = skill.instructions.trim().to_string();
    if instructions.is_empty() || instructions.chars().count() > 50_000 {
        return Err(());
    }
    if let Some(folder) = &skill.folder {
        let trimmed = folder.trim();
        if trimmed.is_empty()
            || trimmed.chars().count() > 40
            || trimmed.chars().any(|ch| ch <= '\u{1f}' || ch == '\u{7f}')
        {
            return Err(());
        }
    }
    let files = match &skill.files {
        None => None,
        Some(files) => {
            if files.len() > 100 {
                return Err(());
            }
            for file in files {
                let path = &file.path;
                let lower = path.to_lowercase();
                if path.is_empty()
                    || path.chars().count() > 256
                    || path.starts_with('/')
                    || path.contains('\\')
                    || lower == "skill.md"
                    || path.chars().any(|ch| matches!(ch, '<' | '>' | ':' | '"' | '|' | '?' | '*') || ch <= '\u{1f}')
                    || path.split('/').any(|part| part.is_empty() || part == "." || part == "..")
                    || file.contents.chars().count() > 100_000
                {
                    return Err(());
                }
                for other in files {
                    if !std::ptr::eq(file, other)
                        && (other.path.to_lowercase() == lower
                            || other.path.to_lowercase().starts_with(&format!("{lower}/")))
                    {
                        return Err(());
                    }
                }
            }
            Some(files.clone())
        }
    };
    Ok(CloudSkill {
        name: skill.name.clone(),
        description,
        instructions,
        enabled: skill.enabled,
        folder: skill.folder.as_ref().map(|folder| folder.trim().to_string()),
        files,
    })
}

fn skill_description_limit(description: &str) -> String {
    description.chars().take(1024).collect()
}

/// Parse a SKILL.md document against the skill frontmatter schema. The name
/// must match its folder name.
pub fn parse_skill_file_content(content: &str, directory_name: &str) -> Result<(String, String), ()> {
    let (front, _body) = plain_frontmatter(content).ok_or(())?;
    let name = front.get("name").and_then(Value::as_str).ok_or(())?;
    let description = front.get("description").and_then(Value::as_str).ok_or(())?;
    if !strict_frontmatter_name_valid(name) || description.is_empty() || name != directory_name {
        return Err(());
    }
    if let Some(license) = front.get("license")
        && !license.is_string()
    {
        return Err(());
    }
    if let Some(disable) = front.get("disable-model-invocation")
        && !disable.is_boolean()
    {
        return Err(());
    }
    if let Some(metadata) = front.get("metadata")
        && !metadata.is_object()
    {
        return Err(());
    }
    Ok((
        name.to_string(),
        skill_description_limit(description),
    ))
}

/// A skill package (with resources) or a Claude/Codex command (without).
pub fn skill_value(
    name: &str,
    text: &str,
    files: Option<&[SkillResource]>,
) -> Result<CloudSkill, ()> {
    if name == "autorun" {
        return Err(());
    }
    if let Some(files) = files {
        let (_parsed_name, description) = parse_skill_file_content(text, name)?;
        let cloud_files = files
            .iter()
            .map(|file| CloudSkillFile {
                path: file.path.clone(),
                contents: file.contents.clone(),
            })
            .collect::<Vec<_>>();
        return validate_cloud_skill(&CloudSkill {
            name: name.to_string(),
            description,
            instructions: text.to_string(),
            enabled: None,
            folder: None,
            files: if cloud_files.is_empty() {
                None
            } else {
                Some(cloud_files)
            },
        });
    }
    let (meta, body) = markdown(text).map_err(|_| ())?;
    for key in meta.keys() {
        if !["description", "argument-hint", "name"].contains(&key.as_str()) {
            return Err(());
        }
    }
    if let Some(meta_name) = meta.get("name")
        && meta_name.as_str() != Some(name)
    {
        return Err(());
    }
    let bash_injection = Regex::new(r"!`|^!\s").expect("valid");
    let positional = Regex::new(r"\$[0-9]+").expect("valid");
    if bash_injection.is_match(&body) || positional.is_match(&body) {
        return Err(());
    }
    let description = match meta.get("description") {
        Some(Value::String(value)) => value.clone(),
        Some(_) => return Err(()),
        None => format!("Imported command {name}"),
    };
    let arguments = Regex::new(r"\$ARGUMENTS\b").expect("valid");
    let instructions = arguments
        .replace_all(&body, "the arguments the user supplies when invoking this skill")
        .trim()
        .to_string();
    if instructions.is_empty() {
        return Err(());
    }
    let formatted = format!(
        "---\nname: {}\ndescription: {}\n---\n{instructions}",
        json!(name),
        json!(description)
    );
    validate_cloud_skill(&CloudSkill {
        name: name.to_string(),
        description,
        instructions: formatted,
        enabled: None,
        folder: None,
        files: None,
    })
}

// ---------------------------------------------------------------- hooks

const HOOK_COMMAND_MAX_CHARS: usize = 4000;
const HOOK_MATCHER_MAX: usize = 200;
const HOOK_TIMEOUT_MAX_S: i64 = 60;
pub(crate) const HOOKS_LIMIT: usize = 50;

fn mapped_tools() -> HashSet<&'static str> {
    [
        "run_terminal_command",
        "write_file",
        "str_replace",
        "read_files",
        "code_search",
        "glob",
        "list_directory",
        "process_start",
        "process_write",
        "terminal_write",
        "request_elevation",
        "apply_patch",
    ]
    .into_iter()
    .collect()
}

fn dead_claude_code_name(name: &str) -> bool {
    const UNMAPPED: &[&str] = &[
        "NotebookEdit",
        "NotebookRead",
        "WebFetch",
        "WebSearch",
        "Task",
        "Agent",
        "TodoWrite",
        "TodoRead",
        "BashOutput",
        "KillShell",
        "KillBash",
        "ExitPlanMode",
        "SlashCommand",
        "Skill",
        "AskUserQuestion",
        "ListMcpResourcesTool",
        "ReadMcpResourceTool",
    ];
    if UNMAPPED.contains(&name) {
        return true;
    }
    if mapped_tools().contains(name) {
        return false;
    }
    const CLAUDE_NAMES: &[&str] = &[
        "Bash",
        "Write",
        "Edit",
        "MultiEdit",
        "Read",
        "Grep",
        "Glob",
        "LS",
    ];
    let lower = name.to_lowercase();
    CLAUDE_NAMES
        .iter()
        .find(|known| known.to_lowercase() == lower)
        .is_some_and(|known| *known != name)
}

pub fn matcher_problem(matcher: &str) -> Option<String> {
    if matcher.is_empty() {
        return None;
    }
    let names: Vec<&str> = matcher
        .split('|')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .collect();
    if names.is_empty() {
        return Some("Enter a tool name".to_string());
    }
    let regex_chars = Regex::new(r"[.*+?()\[\]{}^$\\]").expect("valid");
    if names
        .iter()
        .any(|name| !matches!(*name, "*" | ".*") && regex_chars.is_match(name))
    {
        return Some("Enter tool names separated by |, not a pattern".to_string());
    }
    if let Some(dead) = names.iter().find(|name| dead_claude_code_name(name)) {
        return Some(format!("Freebuff has no {dead} tool"));
    }
    None
}

pub fn hook_command_problem(command: &str) -> Option<&'static str> {
    if command.trim().is_empty() {
        return Some("A hook needs a command");
    }
    if command.chars().count() > HOOK_COMMAND_MAX_CHARS {
        return Some("Too long to show for approval");
    }
    if !command
        .chars()
        .all(|ch| ch == '\n' || (' '..='~').contains(&ch))
    {
        return Some("Has curly quotes or other special characters, so it can’t be turned on");
    }
    if command.contains("\n\n\n") {
        return Some("Remove the blank lines from the command");
    }
    if command.contains(" \n") || command.ends_with(' ') {
        return Some("Remove the spaces at the end of each line");
    }
    if command.contains("        ") {
        return Some("Use at most 8 spaces in a row");
    }
    None
}

pub fn parse_hook_add_input(
    event: &str,
    matcher: &str,
    command: &str,
    timeout: Option<i64>,
) -> Result<HookAddInput, ()> {
    if event != "PreToolUse" && event != "PostToolUse" {
        return Err(());
    }
    let trimmed_matcher = matcher.trim();
    let allowed_matcher = Regex::new(r"^[A-Za-z0-9_|*. -]*$").expect("valid");
    if trimmed_matcher.chars().count() > HOOK_MATCHER_MAX
        || matcher_problem(trimmed_matcher).is_some()
        || !allowed_matcher.is_match(trimmed_matcher)
        || trimmed_matcher != matcher
    {
        return Err(());
    }
    let trimmed_command = command.trim();
    if trimmed_command.is_empty()
        || trimmed_command != command
        || hook_command_problem(command).is_some()
    {
        return Err(());
    }
    if let Some(seconds) = timeout
        && !(1..=HOOK_TIMEOUT_MAX_S).contains(&seconds)
    {
        return Err(());
    }
    Ok(HookAddInput {
        event: event.to_string(),
        matcher: matcher.to_string(),
        command: command.to_string(),
        timeout,
    })
}

pub fn hook_value(
    event: &str,
    matcher: Option<&Value>,
    raw: &Value,
    cursor: bool,
) -> Result<HookAddInput, ()> {
    let hook = record(raw)?;
    for key in hook.keys() {
        let allowed = ["type", "command", "timeout"].contains(&key.as_str())
            || (cursor && key == "matcher");
        if !allowed {
            return Err(());
        }
    }
    match hook.get("type") {
        Some(Value::String(kind)) if kind == "command" => {}
        None if cursor => {}
        _ => return Err(()),
    }
    let raw_matcher = match matcher {
        None | Some(Value::Null) => "",
        Some(Value::String(text)) => text.as_str(),
        Some(_) => return Err(()),
    };
    let command = hook.get("command").and_then(Value::as_str).ok_or(())?;
    let timeout = match hook.get("timeout") {
        None | Some(Value::Null) => None,
        Some(value) => {
            let number = value.as_i64().ok_or(())?;
            if value.as_f64() != Some(number as f64)
                || !(1..=HOOK_TIMEOUT_MAX_S).contains(&number)
            {
                return Err(());
            }
            Some(number)
        }
    };
    let parsed = parse_hook_add_input(event, raw_matcher, command, timeout)?;
    if parsed.command != command || parsed.matcher != raw_matcher {
        return Err(());
    }
    Ok(parsed)
}

// ---------------------------------------------------------------- inventory

fn safe_name_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[a-zA-Z0-9][A-Za-z0-9 _.-]{0,80}$").expect("valid"))
}

fn fingerprint_key() -> &'static [u8; 32] {
    static KEY: OnceLock<[u8; 32]> = OnceLock::new();
    KEY.get_or_init(|| {
        let first = *Uuid::new_v4().as_bytes();
        let second = *Uuid::new_v4().as_bytes();
        let mut key = [0u8; 32];
        key[..16].copy_from_slice(&first);
        key[16..].copy_from_slice(&second);
        key
    })
}

fn fingerprint(
    source: SetupImportSource,
    root: &Path,
    kind: SetupImportKind,
    key: &str,
    candidate: Option<&LocalCandidate>,
    reason: &str,
) -> String {
    let payload = match candidate {
        Some(candidate) => json!([
            source.as_str(),
            root.to_string_lossy(),
            kind.as_str(),
            key,
            candidate
        ]),
        None => json!([
            source.as_str(),
            root.to_string_lossy(),
            kind.as_str(),
            key,
            reason
        ]),
    };
    let mut mac = HmacSha256::new_from_slice(fingerprint_key()).expect("HMAC accepts any key");
    mac.update(payload.to_string().as_bytes());
    mac.finalize()
        .into_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn emit(
    items: &mut Vec<ScannedItem>,
    source: SetupImportSource,
    root: &Path,
    kind: SetupImportKind,
    key: &str,
    name: &str,
    candidate: Option<LocalCandidate>,
    reason: &str,
) {
    let id = fingerprint(source, root, kind, key, candidate.as_ref(), reason);
    let display_name = if safe_name_regex().is_match(name) {
        name.to_string()
    } else {
        "Unsupported name".to_string()
    };
    let status = if candidate.is_some() {
        ItemStatus::Available
    } else {
        ItemStatus::Unsupported
    };
    items.push(ScannedItem {
        item: SetupImportItem {
            id,
            source,
            kind,
            display_name,
            status,
            reason: if candidate.is_some() {
                None
            } else {
                Some(reason.to_string())
            },
        },
        candidate,
    });
}

#[allow(clippy::too_many_arguments)]
fn from_file<F>(
    items: &mut Vec<ScannedItem>,
    source: SetupImportSource,
    root: &Path,
    path: &Path,
    kind: SetupImportKind,
    name: &str,
    cap: usize,
    handler: F,
) where
    F: FnOnce(&mut Vec<ScannedItem>, &str) -> Result<(), ()>,
{
    match regular_text(path, cap) {
        Ok(Some(text)) => {
            let before = items.len();
            if handler(items, &text).is_err() {
                items.truncate(before);
                emit(
                    items,
                    source,
                    root,
                    kind,
                    &path.to_string_lossy(),
                    name,
                    None,
                    UNREADABLE_REASON,
                );
            }
        }
        Ok(None) => {}
        Err(_) => emit(
            items,
            source,
            root,
            kind,
            &path.to_string_lossy(),
            name,
            None,
            UNREADABLE_REASON,
        ),
    }
}

fn read_tree(
    items: &mut Vec<ScannedItem>,
    source: SetupImportSource,
    root: &Path,
    dir: &Path,
    kind: SetupImportKind,
    name: &str,
) -> Vec<String> {
    match entries(dir, 512) {
        Ok(names) => names,
        Err(_) => {
            emit(
                items,
                source,
                root,
                kind,
                &dir.to_string_lossy(),
                name,
                None,
                UNREADABLE_REASON,
            );
            Vec::new()
        }
    }
}

fn skill_dir_scan(
    items: &mut Vec<ScannedItem>,
    source: SetupImportSource,
    root: &Path,
    skill_dir: &Path,
) {
    let names = read_tree(items, source, root, skill_dir, SetupImportKind::Skill, "Unreadable skill folder");
    for name in names {
        let folder = skill_dir.join(&name);
        from_file(
            items,
            source,
            root,
            &folder.join("SKILL.md"),
            SetupImportKind::Skill,
            &name,
            50_000,
            |items, text| {
                let resources = skill_resources(&folder)?;
                let value = skill_value(&name, text, Some(&resources))?;
                emit(
                    items,
                    source,
                    root,
                    SetupImportKind::Skill,
                    &folder.to_string_lossy(),
                    &name,
                    Some(LocalCandidate::Skill { value }),
                    UNREADABLE_REASON,
                );
                Ok(())
            },
        );
    }
}

fn command_dir_scan(
    items: &mut Vec<ScannedItem>,
    source: SetupImportSource,
    root: &Path,
    dir: &Path,
    prefix: &str,
    count: &mut usize,
) -> Result<(), ()> {
    let names = match entries(dir, 512) {
        Ok(names) => names,
        Err(_) => {
            emit(
                items,
                source,
                root,
                SetupImportKind::Command,
                &dir.to_string_lossy(),
                "Unreadable command folder",
                None,
                UNREADABLE_REASON,
            );
            return Ok(());
        }
    };
    for file in names {
        *count += 1;
        if *count > 512 || prefix.len() > 48 {
            return Err(());
        }
        let location = dir.join(&file);
        let metadata = std::fs::symlink_metadata(&location).map_err(|_| ())?;
        if metadata.is_dir() {
            if metadata.file_type().is_symlink() {
                return Err(());
            }
            let next_prefix = format!("{prefix}{file}-");
            command_dir_scan(items, source, root, &location, &next_prefix, count)?;
            continue;
        }
        if !file.ends_with(".md") {
            continue;
        }
        let name = format!("{prefix}{}", &file[..file.len() - 3]);
        from_file(
            items,
            source,
            root,
            &location,
            SetupImportKind::Command,
            &name,
            50_000,
            |items, text| {
                let value = skill_value(&name, text, None)?;
                emit(
                    items,
                    source,
                    root,
                    SetupImportKind::Command,
                    &location.to_string_lossy(),
                    &name,
                    Some(LocalCandidate::Command { value }),
                    UNREADABLE_REASON,
                );
                Ok(())
            },
        );
    }
    Ok(())
}

fn instructions_text_handler(
    items: &mut Vec<ScannedItem>,
    source: SetupImportSource,
    root: &Path,
    path: &Path,
    name: &str,
) {
    from_file(
        items,
        source,
        root,
        path,
        SetupImportKind::Instructions,
        name,
        50_000,
        |items, text| {
            let trimmed = text.trim();
            if trimmed.is_empty() || trimmed.chars().count() > 16_000 {
                return Err(());
            }
            emit(
                items,
                source,
                root,
                SetupImportKind::Instructions,
                &path.to_string_lossy(),
                name,
                Some(LocalCandidate::Instructions {
                    value: trimmed.to_string(),
                }),
                UNREADABLE_REASON,
            );
            Ok(())
        },
    );
}

fn connectors(
    items: &mut Vec<ScannedItem>,
    source: SetupImportSource,
    root: &Path,
    value: Option<&Value>,
) -> Result<(), ()> {
    let Some(value) = value else {
        return Ok(());
    };
    let servers = record(value)?;
    if servers.len() > 256 {
        return Err(());
    }
    for (name, server) in servers {
        let usable = safe_name_regex().is_match(name);
        match (usable, mcp_config(server, source)) {
            (true, Ok(config)) => emit(
                items,
                source,
                root,
                SetupImportKind::Mcp,
                name,
                name,
                Some(LocalCandidate::Mcp {
                    name: name.clone(),
                    value: config,
                }),
                UNREADABLE_REASON,
            ),
            _ => emit(
                items,
                source,
                root,
                SetupImportKind::Mcp,
                name,
                name,
                None,
                "This server has settings Freebuff cannot preserve.",
            ),
        }
    }
    Ok(())
}

fn hooks_file_scan(
    items: &mut Vec<ScannedItem>,
    source: SetupImportSource,
    root: &Path,
    text: &str,
) -> Result<(), ()> {
    let parsed: Value = serde_json::from_str(text).map_err(|_| ())?;
    let config = record(&parsed)?;
    let Some(hooks) = config.get("hooks") else {
        return Ok(());
    };
    if hooks.is_null() {
        return Ok(());
    }
    let events = record(hooks)?;
    let cursor = source == SetupImportSource::Cursor;
    for (event, groups) in events {
        let translated = if cursor {
            match event.as_str() {
                "preToolUse" => "PreToolUse",
                "postToolUse" => "PostToolUse",
                _ => "",
            }
        } else {
            event.as_str()
        };
        let title = match translated {
            "PreToolUse" => "Before a tool",
            "PostToolUse" => "After a tool",
            _ => "Unsupported hook event",
        };
        let Some(groups) = groups.as_array() else {
            emit(
                items,
                source,
                root,
                SetupImportKind::Hook,
                event,
                title,
                None,
                "This hook event or format is unavailable in Freebuff.",
            );
            continue;
        };
        if !matches!(translated, "PreToolUse" | "PostToolUse") {
            emit(
                items,
                source,
                root,
                SetupImportKind::Hook,
                event,
                title,
                None,
                "This hook event or format is unavailable in Freebuff.",
            );
            continue;
        }
        for (group_index, entry) in groups.iter().enumerate() {
            let key = format!("{event}/{group_index}");
            let group_result: Result<(), ()> = (|| {
                let group = record(entry)?;
                if !cursor {
                    for group_key in group.keys() {
                        if !["hooks", "matcher"].contains(&group_key.as_str()) {
                            return Err(());
                        }
                    }
                }
                let commands: Vec<&Value> = if cursor {
                    vec![entry]
                } else {
                    group
                        .get("hooks")
                        .and_then(Value::as_array)
                        .ok_or(())?
                        .iter()
                        .collect()
                };
                let matcher = group.get("matcher");
                for (index, raw) in commands.into_iter().enumerate() {
                    let location = format!("{key}/{index}");
                    match hook_value(translated, matcher, raw, cursor) {
                        Ok(value) => {
                            let label = if !value.matcher.is_empty()
                                && safe_name_regex().is_match(&value.matcher)
                            {
                                format!("{title} - {}", value.matcher)
                            } else {
                                title.to_string()
                            };
                            emit(
                                items,
                                source,
                                root,
                                SetupImportKind::Hook,
                                &location,
                                &label,
                                Some(LocalCandidate::Hook { value }),
                                UNREADABLE_REASON,
                            );
                        }
                        Err(()) => emit(
                            items,
                            source,
                            root,
                            SetupImportKind::Hook,
                            &location,
                            title,
                            None,
                            "This hook cannot be imported unchanged.",
                        ),
                    }
                }
                Ok(())
            })();
            if group_result.is_err() {
                emit(
                    items,
                    source,
                    root,
                    SetupImportKind::Hook,
                    &key,
                    title,
                    None,
                    UNREADABLE_REASON,
                );
            }
        }
    }
    Ok(())
}

fn inventory(options: &SetupImportOptions) -> Vec<ScannedItem> {
    let home_raw = options
        .home
        .clone()
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("/"));
    let home = std::fs::canonicalize(&home_raw).unwrap_or(home_raw);
    let env_dir = |name: &str| {
        std::env::var_os(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    let gemini_dir = options
        .gemini_dir
        .clone()
        .unwrap_or_else(|| home.join(".gemini"));
    let sources: [(SetupImportSource, PathBuf); 4] = [
        (
            SetupImportSource::Claude,
            options
                .claude_dir
                .clone()
                .or_else(|| env_dir("CLAUDE_CONFIG_DIR"))
                .unwrap_or_else(|| home.join(".claude")),
        ),
        (
            SetupImportSource::Codex,
            options
                .codex_dir
                .clone()
                .or_else(|| env_dir("CODEX_HOME"))
                .unwrap_or_else(|| home.join(".codex")),
        ),
        (
            SetupImportSource::Cursor,
            options
                .cursor_dir
                .clone()
                .unwrap_or_else(|| home.join(".cursor")),
        ),
        (
            SetupImportSource::Antigravity,
            options
                .antigravity_dir
                .clone()
                .unwrap_or_else(|| gemini_dir.join("config")),
        ),
    ];
    let mut items = Vec::new();
    for (source, root) in &sources {
        let source = *source;
        let root = root.as_path();
        let skill_dir = root.join("skills");
        skill_dir_scan(&mut items, source, root, &skill_dir);
        if source == SetupImportSource::Codex {
            let shared = home.join(".agents").join("skills");
            skill_dir_scan(&mut items, source, root, &shared);
        }
        let command_dir = root.join(if source == SetupImportSource::Codex {
            "prompts"
        } else {
            "commands"
        });
        let mut command_count = 0usize;
        if command_dir_scan(&mut items, source, root, &command_dir, "", &mut command_count).is_err() {
            emit(
                &mut items,
                source,
                root,
                SetupImportKind::Command,
                &command_dir.to_string_lossy(),
                "Unreadable command folder",
                None,
                UNREADABLE_REASON,
            );
        }
        match source {
            SetupImportSource::Cursor => {
                let rules = root.join("rules");
                let names = read_tree(&mut items, source, root, &rules, SetupImportKind::Instructions, "Unreadable instructions folder");
                for file in names {
                    if !file.ends_with(".mdc") && !file.ends_with(".md") {
                        continue;
                    }
                    let location = rules.join(&file);
                    from_file(
                        &mut items,
                        source,
                        root,
                        &location,
                        SetupImportKind::Instructions,
                        &file,
                        50_000,
                        |items, text| {
                            let (meta, body) = markdown(text)?;
                            let conditional_globs = match meta.get("globs") {
                                None | Some(Value::Null) => false,
                                Some(Value::Array(values)) => !values.is_empty(),
                                Some(_) => true,
                            };
                            let not_always = file.ends_with(".mdc")
                                && meta.get("alwaysApply") != Some(&Value::Bool(true));
                            if conditional_globs || not_always {
                                emit(
                                    items,
                                    source,
                                    root,
                                    SetupImportKind::Instructions,
                                    &file,
                                    &file,
                                    None,
                                    "A conditional rule cannot become account-wide instructions.",
                                );
                                return Ok(());
                            }
                            let trimmed = body.trim();
                            if trimmed.is_empty() || trimmed.chars().count() > 16_000 {
                                return Err(());
                            }
                            emit(
                                items,
                                source,
                                root,
                                SetupImportKind::Instructions,
                                &file,
                                &file,
                                Some(LocalCandidate::Instructions {
                                    value: trimmed.to_string(),
                                }),
                                UNREADABLE_REASON,
                            );
                            Ok(())
                        },
                    );
                }
            }
            SetupImportSource::Antigravity => {
                let gemini_md = gemini_dir.join("GEMINI.md");
                instructions_text_handler(&mut items, source, root, &gemini_md, "GEMINI.md");
                let rules = root.join("rules");
                let names = read_tree(&mut items, source, root, &rules, SetupImportKind::Instructions, "Unreadable instructions folder");
                for file in names {
                    if !file.ends_with(".md") {
                        continue;
                    }
                    let location = rules.join(&file);
                    from_file(
                        &mut items,
                        source,
                        root,
                        &location,
                        SetupImportKind::Instructions,
                        &file,
                        50_000,
                        |items, text| {
                            let (meta, body) = markdown(text)?;
                            if let Some(trigger) = meta.get("trigger")
                                && trigger.as_str() != Some("always_on")
                            {
                                emit(
                                    items,
                                    source,
                                    root,
                                    SetupImportKind::Instructions,
                                    &file,
                                    &file,
                                    None,
                                    "A conditional rule cannot become account-wide instructions.",
                                );
                                return Ok(());
                            }
                            let trimmed = body.trim();
                            if trimmed.is_empty() || trimmed.chars().count() > 16_000 {
                                return Err(());
                            }
                            emit(
                                items,
                                source,
                                root,
                                SetupImportKind::Instructions,
                                &file,
                                &file,
                                Some(LocalCandidate::Instructions {
                                    value: trimmed.to_string(),
                                }),
                                UNREADABLE_REASON,
                            );
                            Ok(())
                        },
                    );
                }
            }
            SetupImportSource::Claude | SetupImportSource::Codex => {
                let name = if source == SetupImportSource::Claude {
                    "CLAUDE.md"
                } else {
                    "AGENTS.md"
                };
                let path = root.join(name);
                instructions_text_handler(&mut items, source, root, &path, name);
            }
        }

        if source == SetupImportSource::Codex {
            let path = root.join("config.toml");
            from_file(
                &mut items,
                source,
                root,
                &path,
                SetupImportKind::Mcp,
                "Codex servers",
                1_048_576,
                |items, text| {
                    let table: toml::Table = toml::from_str(text).map_err(|_| ())?;
                    let value = serde_json::to_value(table).map_err(|_| ())?;
                    connectors(items, source, root, record(&value)?.get("mcp_servers"))
                },
            );
        } else if source == SetupImportSource::Antigravity {
            for path in [
                root.join("mcp_config.json"),
                gemini_dir.join("antigravity").join("mcp_config.json"),
            ] {
                from_file(
                    &mut items,
                    source,
                    root,
                    &path,
                    SetupImportKind::Mcp,
                    "Local servers",
                    4_194_304,
                    |items, text| {
                        if text.trim().is_empty() {
                            return Ok(());
                        }
                        let parsed: Value = serde_json::from_str(text).map_err(|_| ())?;
                        connectors(items, source, root, record(&parsed)?.get("mcpServers"))
                    },
                );
            }
        } else {
            let path = if source == SetupImportSource::Claude {
                home.join(".claude.json")
            } else {
                root.join("mcp.json")
            };
            from_file(
                &mut items,
                source,
                root,
                &path,
                SetupImportKind::Mcp,
                "Local servers",
                4_194_304,
                |items, text| {
                    let parsed: Value = serde_json::from_str(text).map_err(|_| ())?;
                    connectors(items, source, root, record(&parsed)?.get("mcpServers"))
                },
            );
        }

        let hooks = root.join(if source == SetupImportSource::Claude {
            "settings.json"
        } else {
            "hooks.json"
        });
        from_file(
            &mut items,
            source,
            root,
            &hooks,
            SetupImportKind::Hook,
            "User hooks",
            1_048_576,
            |items, text| hooks_file_scan(items, source, root, text),
        );
    }
    items
}

pub fn scan_agent_setup(options: &SetupImportOptions) -> Vec<SetupImportItem> {
    inventory(options)
        .into_iter()
        .map(|scanned| scanned.item)
        .collect()
}

/// Re-scan, then apply each selected id in input order. A selected id whose
/// source changed is reported as stale; an item that cannot be applied is
/// reported as unsupported.
pub async fn apply_agent_setup(
    options: &SetupImportOptions,
    ids: &[String],
    sinks: &mut dyn SetupImportSinks,
) -> Vec<SetupImportResult> {
    let selected: HashSet<&str> = ids.iter().map(String::as_str).collect();
    let mut current: HashMap<String, ScannedItem> = HashMap::new();
    for scanned in inventory(options) {
        if selected.contains(scanned.item.id.as_str()) {
            current.insert(scanned.item.id.clone(), scanned);
        }
    }
    let mut results = Vec::new();
    for id in ids {
        let Some(scanned) = current.get(id) else {
            results.push(SetupImportResult {
                id: id.clone(),
                status: "stale".to_string(),
                reason: Some("The source changed. Scan again.".to_string()),
            });
            continue;
        };
        let Some(candidate) = &scanned.candidate else {
            results.push(SetupImportResult {
                id: id.clone(),
                status: "unsupported".to_string(),
                reason: scanned.item.reason.clone(),
            });
            continue;
        };
        let outcome = match candidate {
            LocalCandidate::Skill { value } | LocalCandidate::Command { value } => {
                sinks.skill(value, &scanned.item).await
            }
            LocalCandidate::Instructions { value } => {
                sinks.instructions(value, &scanned.item).await
            }
            LocalCandidate::Hook { value } => sinks.hook(value, &scanned.item).await,
            LocalCandidate::Mcp { name, value } => sinks.mcp(name, value, &scanned.item).await,
        };
        results.push(SetupImportResult {
            id: id.clone(),
            status: outcome_name(outcome).to_string(),
            reason: match outcome {
                SetupImportOutcome::Failed => Some("Could not apply this item.".to_string()),
                _ => None,
            },
        });
    }
    results
}

pub fn outcome_name(outcome: SetupImportOutcome) -> &'static str {
    match outcome {
        SetupImportOutcome::Imported => "imported",
        SetupImportOutcome::Unchanged => "unchanged",
        SetupImportOutcome::Conflict => "conflict",
        SetupImportOutcome::Unsupported => "unsupported",
        SetupImportOutcome::Failed => "failed",
        SetupImportOutcome::Declined => "declined",
    }
}

/// Pair a selected item with its outcome key used by the CLI output.
pub fn source_items(items: &[SetupImportItem]) -> Vec<&SetupImportItem> {
    items.iter().collect()
}

// ---------------------------------------------------------------- account helpers

pub fn account_source_key(source: SetupImportSource, kind: SetupImportKind, display_name: &str) -> String {
    let payload = json!([source.as_str(), kind.as_str(), display_name]);
    let mut hasher = Sha256::new();
    hasher.update(payload.to_string().as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_config_imports_stdio_and_codex_env_vars() {
        let stdio = mcp_config(
            &json!({"command": "npx", "args": ["-y", "server"], "env": {"A": "1"}}),
            SetupImportSource::Claude,
        )
        .unwrap();
        assert_eq!(
            stdio,
            SetupImportMcp::Stdio {
                command: "npx".to_string(),
                args: vec!["-y".to_string(), "server".to_string()],
                env: [("A".to_string(), "1".to_string())].into_iter().collect(),
            }
        );
        let codex = mcp_config(
            &json!({"command": "run", "env_vars": ["TOKEN"]}),
            SetupImportSource::Codex,
        )
        .unwrap();
        assert_eq!(
            codex,
            SetupImportMcp::Stdio {
                command: "run".to_string(),
                args: vec![],
                env: [("TOKEN".to_string(), "${TOKEN}".to_string())]
                    .into_iter()
                    .collect(),
            }
        );
        assert!(mcp_config(&json!({"command": "run", "env_vars": ["X"]}), SetupImportSource::Claude).is_err());
        assert!(mcp_config(&json!({"command": "run", "url": "https://x"}), SetupImportSource::Claude).is_err());
        assert!(mcp_config(&json!({"url": "http://example.com/mcp"}), SetupImportSource::Claude).is_err());
        assert_eq!(
            mcp_config(
                &json!({"url": "https://example.com/mcp?q=1", "env_http_headers": {"X-Key": "KEY"}, "bearer_token_env_var": "TOKEN"}),
                SetupImportSource::Codex
            )
            .unwrap(),
            SetupImportMcp::Http {
                url: "https://example.com/mcp?q=1".to_string(),
                headers: [
                    ("Authorization".to_string(), "Bearer ${TOKEN}".to_string()),
                    ("X-Key".to_string(), "${KEY}".to_string()),
                ]
                .into_iter()
                .collect(),
            }
        );
    }

    #[test]
    fn mcp_config_rejects_unsafe_or_inexact_settings() {
        assert!(mcp_config(&json!({"command": "run", "allowedTools": []}), SetupImportSource::Claude).is_err());
        assert!(mcp_config(&json!({"url": "https://user:pass@example.com"}), SetupImportSource::Claude).is_err());
        assert!(mcp_config(&json!({"url": "https://${HOST}/mcp"}), SetupImportSource::Claude).is_err());
        assert!(mcp_config(&json!({"url": "http://localhost:3000/sse"}), SetupImportSource::Claude).is_ok());
    }

    #[test]
    fn skill_and_command_formats_follow_the_reference_rules() {
        let skill_text = "---\nname: my-skill\ndescription: Does things\n---\nBody";
        let resources = Vec::new();
        let packaged = skill_value("my-skill", skill_text, Some(&resources)).unwrap();
        assert_eq!(packaged.name, "my-skill");
        assert_eq!(packaged.description, "Does things");
        assert!(skill_value("other", skill_text, Some(&resources)).is_err());
        assert!(skill_value("autorun", skill_text, Some(&resources)).is_err());
        assert!(skill_value("Bad_Name", skill_text, Some(&resources)).is_err());

        let command = skill_value("review", "---\ndescription: Review code\n---\nCheck $ARGUMENTS now", None).unwrap();
        assert_eq!(command.description, "Review code");
        assert!(command.instructions.contains("the arguments the user supplies when invoking this skill"));
        assert!(skill_value("review", "Run $1", None).is_err());
        assert!(skill_value("review", "!`ls`", None).is_err());
        assert!(skill_value("review", "---\ntools: all\n---\nHi", None).is_err());
    }

    #[test]
    fn hooks_validate_matchers_and_commands() {
        let hook = hook_value("PreToolUse", Some(&json!("Bash|Edit")), &json!({"type": "command", "command": "echo ok", "timeout": 5}), false).unwrap();
        assert_eq!(hook.matcher, "Bash|Edit");
        assert_eq!(hook.timeout, Some(5));
        assert!(hook_value("PreToolUse", Some(&json!("WebFetch")), &json!({"type": "command", "command": "echo"}), false).is_err());
        assert!(hook_value("PreToolUse", None, &json!({"type": "command", "command": "echo "}), false).is_err());
        assert!(hook_value("PreToolUse", None, &json!({"type": "shell", "command": "echo"}), false).is_err());
        assert!(hook_value("PreToolUse", None, &json!({"command": "echo"}), true).is_ok());
        let cursor = hook_value("PostToolUse", None, &json!({"command": "echo hi"}), true).unwrap();
        assert_eq!(cursor.event, "PostToolUse");
    }

    #[test]
    fn scan_reads_claude_setup_fixture() {
        let base = std::env::temp_dir().join(format!("freebuff-import-test-{}", Uuid::new_v4()));
        let home = base.join("home");
        let claude = home.join(".claude");
        std::fs::create_dir_all(claude.join("skills/demo")).unwrap();
        std::fs::create_dir_all(claude.join("commands")).unwrap();
        std::fs::write(
            claude.join("skills/demo/SKILL.md"),
            "---\nname: demo\ndescription: Demo skill\n---\nDo it\n",
        )
        .unwrap();
        std::fs::write(claude.join("commands/check.md"), "Run checks on $ARGUMENTS").unwrap();
        std::fs::write(claude.join("CLAUDE.md"), "Always be careful.").unwrap();
        std::fs::write(
            home.join(".claude.json"),
            json!({"mcpServers": {"demo": {"command": "node", "args": ["s.js"]}}}).to_string(),
        )
        .unwrap();
        std::fs::write(
            claude.join("settings.json"),
            json!({"hooks": {"PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "echo hi"}]}]}}).to_string(),
        )
        .unwrap();
        let items = scan_agent_setup(&SetupImportOptions::with_home(home.clone()));
        let kinds: HashSet<(SetupImportKind, String, ItemStatus)> = items
            .iter()
            .map(|item| (item.kind, item.display_name.clone(), item.status))
            .collect();
        assert!(kinds.contains(&(SetupImportKind::Skill, "demo".to_string(), ItemStatus::Available)));
        assert!(kinds.contains(&(SetupImportKind::Command, "check".to_string(), ItemStatus::Available)));
        assert!(kinds.contains(&(SetupImportKind::Instructions, "CLAUDE.md".to_string(), ItemStatus::Available)));
        assert!(kinds.contains(&(SetupImportKind::Mcp, "demo".to_string(), ItemStatus::Available)));
        assert!(kinds.contains(&(SetupImportKind::Hook, "Before a tool - Bash".to_string(), ItemStatus::Available)));
        let _ = std::fs::remove_dir_all(&base);
    }
}
