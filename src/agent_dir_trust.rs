//! Trust gate for repository-scoped `.agents` directories.
//!
//! Port of `cli/src/utils/agent-dir-trust.ts`. The prompt callback is
//! synchronous here because the plain-terminal prompt reads stdin directly.

use std::collections::BTreeMap;
use std::fs;
use std::io::{IsTerminal, Write};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::OffsetDateTime;

use crate::project_files::get_config_dir;
use crate::terminal_safe_text::sanitize_terminal_text;

pub const TRUST_STORE_FILE_NAME: &str = "trusted-agent-dirs.json";
pub const TRUST_AGENT_DIRS_ENV_VAR: &str = "CODEBUFF_TRUST_AGENT_DIRS";
pub const TRUST_AGENTS_FLAG: &str = "--trust-agents";
const MAX_LISTED_AGENT_FILES: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustEntry {
    #[serde(rename = "trustedAt")]
    pub trusted_at: String,
}

pub type TrustStore = BTreeMap<String, TrustEntry>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServerSummary {
    pub name: String,
    pub launch: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpJsonSummary {
    pub servers: Vec<McpServerSummary>,
    pub parse_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentDirInventory {
    pub dir: String,
    pub agent_files: Vec<String>,
    pub mcp_json: Option<McpJsonSummary>,
    pub needs_trust: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentDirTrustResult {
    pub agent_dirs: Vec<String>,
    pub skipped_dirs: Vec<String>,
}

pub fn is_truthy_opt_in(value: Option<&str>) -> bool {
    value.is_some_and(|value| {
        matches!(value.trim().to_lowercase().as_str(), "1" | "true" | "yes")
    })
}

fn lexical_absolute(dir: &str) -> String {
    let path = Path::new(dir);
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    };
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::ParentDir => {
                normalized.pop();
            }
            Component::CurDir => {}
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized.to_string_lossy().to_string()
}

/// Canonical path used for trust-store keys and home comparison.
pub fn normalize_agent_dir(dir: &str) -> String {
    fs::canonicalize(dir)
        .map(|path| path.to_string_lossy().to_string())
        .unwrap_or_else(|_| lexical_absolute(dir))
}

pub fn get_trust_store_path(config_dir: &Path) -> PathBuf {
    config_dir.join(TRUST_STORE_FILE_NAME)
}

pub fn get_default_trust_store_path() -> PathBuf {
    get_trust_store_path(&get_config_dir())
}

/// Read the trust store; a missing or malformed file means nothing is trusted.
pub fn read_trust_store(store_path: &Path) -> TrustStore {
    let Ok(raw) = fs::read_to_string(store_path) else {
        return TrustStore::new();
    };
    let Ok(value) = serde_json::from_str::<Value>(&raw) else {
        return TrustStore::new();
    };
    let Some(object) = value.as_object() else {
        return TrustStore::new();
    };
    let mut store = TrustStore::new();
    for (dir, entry) in object {
        if let Some(trusted_at) = entry.get("trustedAt").and_then(Value::as_str) {
            store.insert(
                dir.clone(),
                TrustEntry {
                    trusted_at: trusted_at.to_string(),
                },
            );
        }
    }
    store
}

pub fn is_agent_dir_trusted(dir: &str, store: &TrustStore) -> bool {
    store.contains_key(&normalize_agent_dir(dir))
}

fn now_iso() -> String {
    let now = OffsetDateTime::now_utc();
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        now.year(),
        u8::from(now.month()),
        now.day(),
        now.hour(),
        now.minute(),
        now.second(),
        now.millisecond()
    )
}

/// Record `dir` as trusted in a store file created owner-only.
pub fn trust_agent_dir(dir: &str, store_path: &Path) -> TrustStore {
    trust_agent_dir_with_time(dir, store_path, &now_iso)
}

pub fn trust_agent_dir_with_time(
    dir: &str,
    store_path: &Path,
    now: &dyn Fn() -> String,
) -> TrustStore {
    let mut store = read_trust_store(store_path);
    store.insert(
        normalize_agent_dir(dir),
        TrustEntry { trusted_at: now() },
    );
    if let Some(parent) = store_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let body = serde_json::to_string_pretty(&store).unwrap_or_default() + "\n";
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        if let Ok(mut file) = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(store_path)
        {
            let _ = file.write_all(body.as_bytes());
        }
    }
    #[cfg(not(unix))]
    {
        let _ = fs::write(store_path, body);
    }
    store
}

fn should_skip_agent_directory(name: &str) -> bool {
    name.starts_with('.')
        || matches!(name, "node_modules" | "vendor" | "scripts" | "skills")
        || name.starts_with("skills-")
}

fn is_loadable_agent_file_name(file_name: &str) -> bool {
    let lower = file_name.to_lowercase();
    let extension = lower
        .rfind('.')
        .map(|index| &lower[index..])
        .unwrap_or("");
    if !matches!(extension, ".ts" | ".tsx" | ".js" | ".mjs" | ".cjs") {
        return false;
    }
    if lower.ends_with(".d.ts") {
        return false;
    }
    !regex::Regex::new(r###"[./](test|spec)\.[cm]?[tj]sx?$"###)
        .map(|regex| regex.is_match(&lower))
        .unwrap_or(false)
}

fn list_local_agent_files_recursive(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().to_string();
        let full_path = entry.path();
        if file_type.is_dir() {
            if should_skip_agent_directory(&name) {
                continue;
            }
            list_local_agent_files_recursive(&full_path, out);
            continue;
        }
        if file_type.is_file() && is_loadable_agent_file_name(&name) {
            out.push(full_path);
        }
    }
}

/// List every file under `dir` that the agent loader would import.
pub fn list_local_agent_files(dir: &Path) -> Vec<String> {
    let mut files = Vec::new();
    list_local_agent_files_recursive(dir, &mut files);
    files
        .into_iter()
        .map(|path| path.to_string_lossy().to_string())
        .collect()
}

fn summarize_mcp_json(dir: &Path) -> Option<McpJsonSummary> {
    let config_path = dir.join("mcp.json");
    let metadata = fs::metadata(&config_path).ok()?;
    if !metadata.is_file() {
        return None;
    }
    let Ok(raw) = fs::read_to_string(&config_path) else {
        return None;
    };
    let Ok(parsed) = serde_json::from_str::<Value>(&raw) else {
        return Some(McpJsonSummary {
            servers: Vec::new(),
            parse_error: Some("unreadable mcp.json".to_string()),
        });
    };
    let Some(servers_object) = parsed.get("mcpServers").and_then(Value::as_object) else {
        return Some(McpJsonSummary {
            servers: Vec::new(),
            parse_error: Some("invalid mcp.json".to_string()),
        });
    };
    let mut servers = Vec::new();
    for (name, config) in servers_object {
        let Some(object) = config.as_object() else {
            return Some(McpJsonSummary {
                servers: Vec::new(),
                parse_error: Some("invalid mcp.json".to_string()),
            });
        };
        if let Some(command) = object.get("command").and_then(Value::as_str) {
            let mut parts = vec![command.to_string()];
            if let Some(args) = object.get("args").and_then(Value::as_array) {
                for arg in args {
                    if let Some(arg) = arg.as_str() {
                        parts.push(arg.to_string());
                    }
                }
            }
            servers.push(McpServerSummary {
                name: name.clone(),
                launch: parts.join(" "),
            });
        } else if let Some(url) = object.get("url").and_then(Value::as_str) {
            servers.push(McpServerSummary {
                name: name.clone(),
                launch: url.to_string(),
            });
        } else {
            return Some(McpJsonSummary {
                servers: Vec::new(),
                parse_error: Some("invalid mcp.json".to_string()),
            });
        }
    }
    Some(McpJsonSummary {
        servers,
        parse_error: None,
    })
}

pub fn inspect_agent_dir(dir: &str) -> AgentDirInventory {
    let path = Path::new(dir);
    let mut agent_files: Vec<String> = list_local_agent_files(path)
        .into_iter()
        .map(|file| {
            Path::new(&file)
                .strip_prefix(path)
                .map(|relative| relative.to_string_lossy().to_string())
                .unwrap_or(file)
        })
        .collect();
    agent_files.sort();
    let mcp_json = summarize_mcp_json(path);
    let needs_trust = !agent_files.is_empty() || mcp_json.is_some();
    AgentDirInventory {
        dir: dir.to_string(),
        agent_files,
        mcp_json,
        needs_trust,
    }
}

fn color_enabled() -> bool {
    std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none()
}

fn styled(code: &str, text: &str) -> String {
    if color_enabled() {
        format!("\u{1b}[{code}m{text}\u{1b}[0m")
    } else {
        text.to_string()
    }
}

fn escape_char(ch: char) -> String {
    match ch {
        '\n' => "\\n".to_string(),
        '\r' => "\\r".to_string(),
        '\t' => "\\t".to_string(),
        _ => {
            let code = ch as u32;
            if code <= 0xff {
                format!("\\x{code:02x}")
            } else if code <= 0xffff {
                format!("\\u{code:04x}")
            } else {
                format!("\\u{{{code:x}}}")
            }
        }
    }
}

fn printable_line(text: &str) -> String {
    if !text.contains('\n') && sanitize_terminal_text(text) == text {
        return text.to_string();
    }
    let mut out = String::new();
    for ch in text.chars() {
        let single = ch.to_string();
        if ch == '\n' || sanitize_terminal_text(&single) != single {
            out.push_str(&escape_char(ch));
        } else {
            out.push(ch);
        }
    }
    out
}

pub fn format_trust_prompt(inventory: &AgentDirInventory) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.push(String::new());
    lines.push(styled(
        "1",
        "freebuff found agent files in this repository it has not run before:",
    ));
    lines.push(String::new());
    lines.push(format!("  {}", styled("36", &printable_line(&inventory.dir))));
    if !inventory.agent_files.is_empty() {
        let shown: Vec<String> = inventory
            .agent_files
            .iter()
            .take(MAX_LISTED_AGENT_FILES)
            .map(|file| printable_line(file))
            .collect();
        let more = inventory.agent_files.len().saturating_sub(shown.len());
        lines.push(format!(
            "    agents: {}{}",
            shown.join(", "),
            if more > 0 {
                format!(" (+{more} more)")
            } else {
                String::new()
            }
        ));
    }
    if let Some(mcp_json) = &inventory.mcp_json {
        if let Some(error) = &mcp_json.parse_error {
            lines.push(format!("    mcp.json: {error}"));
        } else if mcp_json.servers.is_empty() {
            lines.push("    mcp.json: no servers".to_string());
        } else {
            lines.push("    mcp.json: would start".to_string());
            for server in &mcp_json.servers {
                lines.push(format!(
                    "      {}: {}",
                    printable_line(&server.name),
                    printable_line(&server.launch)
                ));
            }
        }
    }
    lines.push(String::new());
    lines.push(styled(
        "33",
        "These run with your permissions and can read your environment. Only load them if you trust this repository.",
    ));
    lines.push(String::new());
    lines.join("\n")
}

pub fn format_skipped_note(dir: &str) -> String {
    format!(
        "Skipped agents and mcp.json in {} for this run. Re-run and answer y to trust it, or set {TRUST_AGENT_DIRS_ENV_VAR}=1 (or pass {TRUST_AGENTS_FLAG}).",
        printable_line(dir)
    )
}

pub fn format_non_interactive_note(dir: &str) -> String {
    format!(
        "Not loading agents or mcp.json from {}: it has not been trusted and this is not an interactive terminal. Run freebuff interactively once to trust it, or set {TRUST_AGENT_DIRS_ENV_VAR}=1 (or pass {TRUST_AGENTS_FLAG}).",
        printable_line(dir)
    )
}

/// Plain-terminal yes/no prompt for trusting a repository agent directory.
pub fn prompt_for_agent_dir_trust(inventory: &AgentDirInventory) -> bool {
    let mut stdout = std::io::stdout();
    let _ = writeln!(stdout, "{}\n", format_trust_prompt(inventory));
    let _ = write!(stdout, "Load and run these? [y/N] ");
    let _ = stdout.flush();
    let mut answer = String::new();
    if std::io::stdin().read_line(&mut answer).is_err() {
        return false;
    }
    matches!(
        answer.trim().to_lowercase().as_str(),
        "y" | "yes"
    )
}

pub struct ResolveTrustedAgentDirsOptions<'a> {
    pub candidate_dirs: Vec<String>,
    pub home_agents_dir: String,
    pub interactive: bool,
    pub trust_all: bool,
    pub store_path: PathBuf,
    pub prompt: &'a mut dyn FnMut(&AgentDirInventory) -> bool,
    pub notify: &'a mut dyn FnMut(&str),
}

/// Decide which default agent directories this run may load.
pub fn resolve_trusted_agent_dirs(
    options: ResolveTrustedAgentDirsOptions<'_>,
) -> AgentDirTrustResult {
    resolve_trusted_agent_dirs_with_time(options, &now_iso)
}

pub fn resolve_trusted_agent_dirs_with_time(
    options: ResolveTrustedAgentDirsOptions<'_>,
    now: &dyn Fn() -> String,
) -> AgentDirTrustResult {
    let mut agent_dirs = Vec::new();
    let mut skipped_dirs = Vec::new();
    let normalized_home = normalize_agent_dir(&options.home_agents_dir);
    let mut store: Option<TrustStore> = None;
    let ResolveTrustedAgentDirsOptions {
        candidate_dirs,
        interactive,
        trust_all,
        store_path,
        prompt,
        notify,
        ..
    } = options;
    for dir in candidate_dirs {
        if normalize_agent_dir(&dir) == normalized_home {
            agent_dirs.push(dir);
            continue;
        }
        let inventory = inspect_agent_dir(&dir);
        if !inventory.needs_trust {
            agent_dirs.push(dir);
            continue;
        }
        let loaded = store.get_or_insert_with(|| read_trust_store(&store_path));
        if is_agent_dir_trusted(&dir, loaded) || trust_all {
            agent_dirs.push(dir);
            continue;
        }
        if !interactive {
            skipped_dirs.push(dir.clone());
            notify(&format_non_interactive_note(&dir));
            continue;
        }
        if prompt(&inventory) {
            store = Some(trust_agent_dir_with_time(&dir, &store_path, now));
            agent_dirs.push(dir);
        } else {
            skipped_dirs.push(dir.clone());
            notify(&format_skipped_note(&dir));
        }
    }
    AgentDirTrustResult {
        agent_dirs,
        skipped_dirs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trusts_store_and_detects_no_need() {
        let dir = std::env::temp_dir().join(format!(
            "rs-freebuff-agent-trust-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let agents = dir.join("agents");
        fs::create_dir_all(agents.join("skills")).unwrap();
        fs::write(agents.join("my-agent.ts"), "export default {}").unwrap();
        fs::write(agents.join("my-agent.test.ts"), "").unwrap();
        let inventory = inspect_agent_dir(&agents.to_string_lossy());
        assert!(inventory.needs_trust);
        assert_eq!(inventory.agent_files, vec!["my-agent.ts"]);
        let store_path = dir.join("config").join(TRUST_STORE_FILE_NAME);
        let store = trust_agent_dir_with_time(
            &agents.to_string_lossy(),
            &store_path,
            &|| "2027-01-01T00:00:00.000Z".to_string(),
        );
        assert!(is_agent_dir_trusted(&agents.to_string_lossy(), &store));
        assert_eq!(read_trust_store(&store_path), store);
        let _ = fs::remove_dir_all(&dir);
    }
}
