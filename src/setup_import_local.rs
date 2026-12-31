//! Local sinks, secret storage, and account endpoints for `/import`, plus the
//! interactive terminal flow. Port of `local-sinks.ts`, `mcp-secrets.ts`, and
//! `setup-import.ts`.
#![allow(clippy::result_unit_err)]

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{IsTerminal, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use base64::Engine;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use url::Url;
use uuid::Uuid;

use crate::config::Config;
use crate::doctor_network::api_base_url;
use crate::download::{ClientConfig, api_json_request_async};
use crate::login::read_auth_token;
use crate::setup_import::{
    CloudSkill, HookAddInput, HOOKS_LIMIT, ItemStatus, LocalCandidate, SetupImportItem,
    SetupImportKind, SetupImportMcp, SetupImportOptions, SetupImportOutcome,
    SetupImportResult, SetupImportSinks, SetupImportSource, account_source_key,
    apply_agent_setup, regular_text, scan_agent_setup, validate_cloud_skill,
};

const KEYCHAIN_SERVICE: &str = "Freebuff setup import";
const HOOK_FILE_BYTES: usize = 1024 * 1024;
pub const IMPORTED_MCP_OFF_FILE: &str = "mcp-imported-off.json";
const MCP_URL_PATH_PREFIX: &str = "/.freebuff/imported-mcp/";
const ACCOUNT_SKILLS_MAX_COUNT: usize = 50;
const ACCOUNT_SKILLS_MAX_BYTES: usize = 2_500_000;
const ACCOUNT_SKILLS_STATE_PATH: &str = "/api/v1/cloud/skills?includeEnabled=1";
const ACCOUNT_INSTRUCTIONS_PATH: &str = "/api/v1/cloud/account-instructions";

// ---------------------------------------------------------------- secret vault

pub trait SecretVault {
    fn get(&self, service: &str, name: &str) -> Option<String>;
    fn set(&self, service: &str, name: &str, value: &str) -> Result<(), ()>;
    fn delete(&self, service: &str, name: &str) -> Result<(), ()>;
}

pub struct KeyringVault;

impl SecretVault for KeyringVault {
    fn get(&self, service: &str, name: &str) -> Option<String> {
        let entry = keyring::Entry::new(service, name).ok()?;
        entry.get_password().ok()
    }

    fn set(&self, service: &str, name: &str, value: &str) -> Result<(), ()> {
        let entry = keyring::Entry::new(service, name).map_err(|_| ())?;
        entry.set_password(value).map_err(|_| ())
    }

    fn delete(&self, service: &str, name: &str) -> Result<(), ()> {
        let entry = keyring::Entry::new(service, name).map_err(|_| ())?;
        entry.delete_credential().map_err(|_| ())
    }
}

fn reference_regex() -> &'static Regex {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^freebuff-keychain:([0-9a-f-]{36})$").expect("valid")
    })
}

fn variables_regex() -> &'static Regex {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\$\{([A-Za-z_][A-Za-z0-9_]*)\}|\$([A-Za-z_][A-Za-z0-9_]*)")
            .expect("valid")
    })
}

fn fields(config: &SetupImportMcp) -> BTreeMap<String, String> {
    match config {
        SetupImportMcp::Stdio { env, .. } => env.clone(),
        SetupImportMcp::Http { headers, .. } => headers.clone(),
    }
}

fn normalized(config: &SetupImportMcp) -> Value {
    let values: Vec<Vec<String>> = fields(config)
        .into_iter()
        .map(|(key, value)| vec![key, value])
        .collect();
    match config {
        SetupImportMcp::Stdio { command, args, .. } => json!(["stdio", command, args, values]),
        SetupImportMcp::Http { url, .. } => json!(["http", url, values]),
    }
}

pub fn same_imported_mcp(left: &SetupImportMcp, right: &SetupImportMcp) -> bool {
    normalized(left) == normalized(right)
}

fn binding(name: &str, config: &SetupImportMcp, field: &str) -> String {
    let payload = json!([name, normalized(config), field]);
    let mut hasher = Sha256::new();
    hasher.update(payload.to_string().as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn url_marker(url: &str) -> String {
    let Ok(entry) = Url::parse(url) else {
        return String::new();
    };
    if entry.path().starts_with(MCP_URL_PATH_PREFIX) && entry.query().is_none() {
        entry.path()[MCP_URL_PATH_PREFIX.len()..].to_string()
    } else {
        String::new()
    }
}

pub fn has_imported_mcp_secrets(config: &SetupImportMcp) -> bool {
    fields(config)
        .values()
        .any(|value| reference_regex().is_match(value))
        || match config {
            SetupImportMcp::Stdio { args, .. } => {
                args.iter().any(|value| reference_regex().is_match(value))
            }
            SetupImportMcp::Http { url, .. } => reference_regex().is_match(&url_marker(url)),
        }
}

pub fn list_mcp_variables(config: &SetupImportMcp) -> Vec<String> {
    let mut values: Vec<String> = fields(config).into_values().collect();
    if let SetupImportMcp::Stdio { args, .. } = config {
        values.extend(args.iter().cloned());
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for value in values {
        for captures in variables_regex().captures_iter(&value) {
            let name = captures
                .get(1)
                .or_else(|| captures.get(2))
                .map(|m| m.as_str().to_string())
                .unwrap_or_default();
            if !name.is_empty() && seen.insert(name.clone()) {
                out.push(name);
            }
        }
    }
    out
}

pub fn interpolate_imported_mcp(
    raw: &SetupImportMcp,
    bindings: &HashMap<String, String>,
) -> SetupImportMcp {
    let replace = |value: &str| {
        variables_regex()
            .replace_all(value, |captures: &regex::Captures<'_>| {
                let name = captures
                    .get(1)
                    .or_else(|| captures.get(2))
                    .map(|m| m.as_str())
                    .unwrap_or_default();
                bindings.get(name).cloned().unwrap_or_default()
            })
            .into_owned()
    };
    let values: BTreeMap<String, String> = fields(raw)
        .into_iter()
        .map(|(key, value)| (key, replace(&value)))
        .collect();
    match raw {
        SetupImportMcp::Stdio { command, args, .. } => SetupImportMcp::Stdio {
            command: command.clone(),
            args: args.iter().map(|value| replace(value)).collect(),
            env: values,
        },
        SetupImportMcp::Http { url, .. } => SetupImportMcp::Http {
            url: url.clone(),
            headers: values,
        },
    }
}

pub fn resolve_imported_mcp(
    name: &str,
    config: &SetupImportMcp,
    vault: &dyn SecretVault,
) -> Result<SetupImportMcp, ()> {
    let resolve = |field: &str, value: &str| -> Result<String, ()> {
        let Some(captures) = reference_regex().captures(value) else {
            return Ok(value.to_string());
        };
        let key = captures.get(1).ok_or(())?.as_str();
        let raw = vault.get(KEYCHAIN_SERVICE, key).ok_or(())?;
        let entry: Value = serde_json::from_str(&raw).map_err(|_| ())?;
        let entry_binding = entry.get("binding").and_then(Value::as_str);
        let entry_value = entry.get("value").and_then(Value::as_str);
        if entry_binding != Some(binding(name, config, field).as_str()) || entry_value.is_none() {
            return Err(());
        }
        Ok(entry_value.unwrap_or_default().to_string())
    };
    let mut values = BTreeMap::new();
    for (field, value) in fields(config) {
        values.insert(field.clone(), resolve(&field, &value)?);
    }
    match config {
        SetupImportMcp::Stdio { command, args, .. } => {
            let mut resolved_args = Vec::new();
            for (index, value) in args.iter().enumerate() {
                resolved_args.push(resolve(&format!("argv/{index}"), value)?);
            }
            Ok(SetupImportMcp::Stdio {
                command: command.clone(),
                args: resolved_args,
                env: values,
            })
        }
        SetupImportMcp::Http { url, .. } => {
            let marker = url_marker(url);
            let resolved_url = if reference_regex().is_match(&marker) {
                resolve("http/url", &marker)?
            } else {
                url.clone()
            };
            Ok(SetupImportMcp::Http {
                url: resolved_url,
                headers: values,
            })
        }
    }
}

pub struct SealedMcp {
    pub config: SetupImportMcp,
    pub keys: Vec<String>,
}

pub fn seal_imported_mcp(
    name: &str,
    raw: &SetupImportMcp,
    prompt_variable: &mut dyn FnMut(&str) -> Result<Option<String>, ()>,
    vault: &dyn SecretVault,
) -> Result<Option<SealedMcp>, ()> {
    let outside = match raw {
        SetupImportMcp::Stdio { command, .. } => vec![command.as_str()],
        SetupImportMcp::Http { url, .. } => vec![url.as_str()],
    };
    if outside.iter().any(|value| variables_regex().is_match(value)) {
        return Err(());
    }
    let mut bindings = HashMap::new();
    for variable in list_mcp_variables(raw) {
        let Some(answer) = prompt_variable(&variable)? else {
            return Ok(None);
        };
        bindings.insert(variable, answer);
    }
    let materialized = interpolate_imported_mcp(raw, &bindings);
    let mut records: Vec<(String, String, String)> = Vec::new();
    let mut seal = |field: &str, value: &str| -> String {
        let key = Uuid::new_v4().to_string();
        records.push((field.to_string(), value.to_string(), key.clone()));
        format!("freebuff-keychain:{key}")
    };
    let materialized_fields = fields(&materialized);
    let safe_values: BTreeMap<String, String> = materialized_fields
        .iter()
        .map(|(field, value)| (field.clone(), seal(field, value)))
        .collect();
    let config = match &materialized {
        SetupImportMcp::Stdio { command, args, .. } => SetupImportMcp::Stdio {
            command: command.clone(),
            args: args
                .iter()
                .enumerate()
                .map(|(index, value)| seal(&format!("argv/{index}"), value))
                .collect(),
            env: safe_values,
        },
        SetupImportMcp::Http { url, .. } => {
            let parsed = Url::parse(url).map_err(|_| ())?;
            let origin = parsed.origin().ascii_serialization();
            let opaque = if parsed.path() == "/" && parsed.query().is_none() {
                format!("{origin}/")
            } else {
                format!("{origin}{MCP_URL_PATH_PREFIX}{}", seal("http/url", url))
            };
            SetupImportMcp::Http {
                url: opaque,
                headers: safe_values,
            }
        }
    };
    let mut saved: Vec<String> = Vec::new();
    for (field, value, key) in &records {
        saved.push(key.clone());
        let stored = json!({
            "binding": binding(name, &config, field),
            "value": value,
        });
        if vault.set(KEYCHAIN_SERVICE, key, &stored.to_string()).is_err() {
            for stored_key in &saved {
                let _ = vault.delete(KEYCHAIN_SERVICE, stored_key);
            }
            return Err(());
        }
    }
    Ok(Some(SealedMcp {
        config,
        keys: saved,
    }))
}

// ---------------------------------------------------------------- lock and file update

enum LockError {
    Conflict,
    Failed,
}

struct ImportLock {
    file: File,
}

impl Drop for ImportLock {
    fn drop(&mut self) {
        // SAFETY: the file descriptor is open for the life of the guard.
        unsafe {
            libc::flock(self.file.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

fn acquire_lock(parent: &Path) -> Result<ImportLock, LockError> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true).mode(0o700);
    builder.create(parent).map_err(|_| LockError::Failed)?;
    let canonical = fs::canonicalize(parent).map_err(|_| LockError::Failed)?;
    if canonical != parent {
        return Err(LockError::Failed);
    }
    let lock_path = parent.join(".setup-import.lock");
    if let Ok(metadata) = fs::symlink_metadata(&lock_path)
        && (metadata.file_type().is_symlink() || !metadata.is_file())
    {
        return Err(LockError::Failed);
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&lock_path)
        .map_err(|_| LockError::Failed)?;
    let metadata = file.metadata().map_err(|_| LockError::Failed)?;
    if !metadata.is_file() {
        return Err(LockError::Failed);
    }
    // SAFETY: the descriptor is open and flock only takes the descriptor.
    let code = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if code != 0 {
        let error = std::io::Error::last_os_error();
        return Err(if error.raw_os_error() == Some(libc::EWOULDBLOCK) {
            LockError::Conflict
        } else {
            LockError::Failed
        });
    }
    Ok(ImportLock { file })
}

fn temporary_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(format!(".{}.tmp", Uuid::new_v4()));
    PathBuf::from(name)
}

type EditFn<'a> = dyn FnMut(&mut Map<String, Value>) -> Result<SetupImportOutcome, ()> + 'a;

/// Detect edits made by other applications before replacing the file. Commit
/// one item at a time, under an OS lock that is released if the process exits.
pub fn update_local_file(
    path: &Path,
    cap: usize,
    edit: &mut EditFn<'_>,
) -> SetupImportOutcome {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let _lock = match acquire_lock(parent) {
        Ok(lock) => lock,
        Err(LockError::Conflict) => return SetupImportOutcome::Conflict,
        Err(LockError::Failed) => return SetupImportOutcome::Failed,
    };
    let temporary = temporary_path(path);
    let result = (|| -> Result<SetupImportOutcome, ()> {
        let original = regular_text(path, cap)?;
        let mode = match &original {
            None => 0o600,
            Some(_) => fs::symlink_metadata(path).map_err(|_| ())?.permissions().mode() & 0o600,
        };
        let mut doc = match &original {
            None => Map::new(),
            Some(text) => {
                let parsed: Value = serde_json::from_str(text).map_err(|_| ())?;
                parsed.as_object().cloned().ok_or(())?
            }
        };
        let outcome = edit(&mut doc)?;
        if outcome != SetupImportOutcome::Imported {
            return Ok(outcome);
        }
        let mut updated = serde_json::to_string_pretty(&Value::Object(doc)).map_err(|_| ())?;
        updated.push('\n');
        if updated.len() > cap {
            return Ok(SetupImportOutcome::Failed);
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&temporary)
            .map_err(|_| ())?;
        file.write_all(updated.as_bytes()).map_err(|_| ())?;
        file.sync_all().map_err(|_| ())?;
        drop(file);
        fs::set_permissions(&temporary, fs::Permissions::from_mode(mode)).map_err(|_| ())?;
        if regular_text(path, cap)? != original {
            return Ok(SetupImportOutcome::Conflict);
        }
        fs::rename(&temporary, path).map_err(|_| ())?;
        Ok(SetupImportOutcome::Imported)
    })();
    let _ = fs::remove_file(&temporary);
    result.unwrap_or(SetupImportOutcome::Failed)
}

// ---------------------------------------------------------------- hook sink

pub fn import_hook_off(home: &Path, hook: &HookAddInput) -> SetupImportOutcome {
    let path = home.join(".agents").join("hooks.json");
    update_local_file(&path, HOOK_FILE_BYTES, &mut |doc| {
        let events_value = match doc.get("hooks") {
            None | Some(Value::Null) => Value::Object(Map::new()),
            Some(value) => value.clone(),
        };
        let mut events = events_value.as_object().cloned().ok_or(())?;
        let mut count = 0usize;
        for (event, groups) in &events {
            let groups = groups.as_array().ok_or(())?;
            for raw in groups {
                let group = raw.as_object().ok_or(())?;
                let hooks = group.get("hooks").and_then(Value::as_array).ok_or(())?;
                for entry in hooks {
                    count += 1;
                    let item = entry.as_object().ok_or(())?;
                    let matcher_matches = match group.get("matcher") {
                        None | Some(Value::Null) => hook.matcher.is_empty(),
                        Some(Value::String(text)) => *text == hook.matcher,
                        Some(_) => false,
                    };
                    let timeout_matches = match item.get("timeout") {
                        None | Some(Value::Null) => hook.timeout.is_none(),
                        Some(value) => value
                            .as_f64()
                            .is_some_and(|number| hook.timeout.is_some_and(|seconds| number == seconds as f64)),
                    };
                    if event == &hook.event
                        && matcher_matches
                        && item.get("type").and_then(Value::as_str) == Some("command")
                        && item.get("command").and_then(Value::as_str) == Some(hook.command.as_str())
                        && timeout_matches
                    {
                        return Ok(SetupImportOutcome::Unchanged);
                    }
                }
            }
        }
        if count >= HOOKS_LIMIT {
            return Ok(SetupImportOutcome::Failed);
        }
        let mut entry = Map::new();
        entry.insert("type".to_string(), json!("command"));
        entry.insert("command".to_string(), json!(hook.command));
        if let Some(timeout) = hook.timeout {
            entry.insert("timeout".to_string(), json!(timeout));
        }
        entry.insert(
            "freebuffImportId".to_string(),
            json!(Uuid::new_v4().to_string()),
        );
        let group = json!({
            "matcher": hook.matcher,
            "hooks": [Value::Object(entry)],
        });
        let mut existing = events
            .get(&hook.event)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        existing.push(group);
        events.insert(hook.event.clone(), Value::Array(existing));
        doc.insert("hooks".to_string(), Value::Object(events));
        Ok(SetupImportOutcome::Imported)
    })
}

// ---------------------------------------------------------------- local MCP sink

pub fn imported_mcp_off(home: &Path) -> Vec<String> {
    let path = home.join(".agents").join(IMPORTED_MCP_OFF_FILE);
    let Ok(Some(raw)) = regular_text(&path, 65_536) else {
        return Vec::new();
    };
    let Ok(parsed) = serde_json::from_str::<Value>(&raw) else {
        return Vec::new();
    };
    parsed
        .as_object()
        .and_then(|doc| doc.get("servers"))
        .and_then(Value::as_array)
        .map(|names| {
            names
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn set_imported_mcp_off(home: &Path, name: &str, off: bool) -> SetupImportOutcome {
    let path = home.join(".agents").join(IMPORTED_MCP_OFF_FILE);
    update_local_file(&path, 65_536, &mut |doc| {
        let names: Vec<String> = doc
            .get("servers")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        if names.iter().any(|existing| existing == name) == off {
            return Ok(SetupImportOutcome::Unchanged);
        }
        let mut updated = names.clone();
        if off {
            updated.push(name.to_string());
        } else {
            updated.retain(|existing| existing != name);
        }
        doc.insert(
            "servers".to_string(),
            Value::Array(updated.into_iter().map(Value::String).collect()),
        );
        Ok(SetupImportOutcome::Imported)
    })
}

pub fn import_local_mcp(
    home: &Path,
    name: &str,
    config: &SetupImportMcp,
    prompt: &mut dyn FnMut(&str) -> Result<Option<String>, ()>,
    vault: &dyn SecretVault,
) -> SetupImportOutcome {
    let path = home.join(".agents").join("mcp.json");
    let raw = match regular_text(&path, 1_048_576) {
        Ok(raw) => raw,
        Err(_) => return SetupImportOutcome::Failed,
    };
    let existing: Option<Value> = match raw {
        None => None,
        Some(text) => {
            let Ok(parsed) = serde_json::from_str::<Value>(&text) else {
                return SetupImportOutcome::Failed;
            };
            let Some(doc) = parsed.as_object() else {
                return SetupImportOutcome::Failed;
            };
            let servers_value = match doc.get("mcpServers") {
                None | Some(Value::Null) => Value::Object(Map::new()),
                Some(value) => value.clone(),
            };
            let Some(servers) = servers_value.as_object() else {
                return SetupImportOutcome::Failed;
            };
            servers.get(name).cloned()
        }
    };
    let listed = existing.is_none();
    if listed {
        let off = set_imported_mcp_off(home, name, true);
        if off != SetupImportOutcome::Imported && off != SetupImportOutcome::Unchanged {
            return SetupImportOutcome::Failed;
        }
    }
    let result = write_local_mcp(home, name, config, prompt, vault);
    if listed && result != SetupImportOutcome::Imported {
        let _ = set_imported_mcp_off(home, name, false);
    }
    result
}

fn write_local_mcp(
    home: &Path,
    name: &str,
    config: &SetupImportMcp,
    prompt: &mut dyn FnMut(&str) -> Result<Option<String>, ()>,
    vault: &dyn SecretVault,
) -> SetupImportOutcome {
    let path = home.join(".agents").join("mcp.json");
    let mut discard_keys: Option<Vec<String>> = None;
    let result = update_local_file(&path, 1_048_576, &mut |doc| {
        let servers_value = match doc.get("mcpServers") {
            None | Some(Value::Null) => Value::Object(Map::new()),
            Some(value) => value.clone(),
        };
        let mut servers = servers_value.as_object().cloned().ok_or(())?;
        if let Some(existing_raw) = servers.get(name) {
            let Ok(old_config) = crate::setup_import::mcp_config(existing_raw, SetupImportSource::Claude) else {
                return Ok(SetupImportOutcome::Conflict);
            };
            let Ok(old) = resolve_imported_mcp(name, &old_config, vault) else {
                return Ok(SetupImportOutcome::Conflict);
            };
            if same_imported_mcp(&old, config) {
                return Ok(SetupImportOutcome::Unchanged);
            }
            let variable_names = list_mcp_variables(config);
            if variable_names.is_empty() {
                return Ok(SetupImportOutcome::Conflict);
            }
            let mut answers = HashMap::new();
            for key in variable_names {
                let Some(value) = prompt(&key)? else {
                    return Ok(SetupImportOutcome::Declined);
                };
                answers.insert(key, value);
            }
            let candidate = interpolate_imported_mcp(config, &answers);
            return Ok(if same_imported_mcp(&old, &candidate) {
                SetupImportOutcome::Unchanged
            } else {
                SetupImportOutcome::Conflict
            });
        }
        let Some(sealed) = seal_imported_mcp(name, config, prompt, vault)? else {
            return Ok(SetupImportOutcome::Declined);
        };
        discard_keys = Some(sealed.keys.clone());
        servers.insert(name.to_string(), serde_json::to_value(&sealed.config).map_err(|_| ())?);
        doc.insert("mcpServers".to_string(), Value::Object(servers));
        Ok(SetupImportOutcome::Imported)
    });
    if result == SetupImportOutcome::Imported {
        discard_keys = None;
    }
    if let Some(keys) = discard_keys {
        for key in keys {
            let _ = vault.delete(KEYCHAIN_SERVICE, &key);
        }
    }
    result
}

// ---------------------------------------------------------------- account sinks

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AccountSettings {
    skills: Vec<CloudSkill>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AccountSkillsSnapshot {
    revision: u64,
    settings: AccountSettings,
}

fn validate_snapshot(snapshot: &AccountSkillsSnapshot) -> Result<AccountSkillsSnapshot, ()> {
    if snapshot.settings.skills.len() > ACCOUNT_SKILLS_MAX_COUNT {
        return Err(());
    }
    let mut names = HashSet::new();
    let mut skills = Vec::new();
    for skill in &snapshot.settings.skills {
        let normalized = validate_cloud_skill(skill)?;
        if !names.insert(normalized.name.clone()) {
            return Err(());
        }
        skills.push(normalized);
    }
    let normalized = AccountSkillsSnapshot {
        revision: snapshot.revision,
        settings: AccountSettings { skills },
    };
    let encoded = serde_json::to_vec(&normalized).map_err(|_| ())?;
    if encoded.len() > ACCOUNT_SKILLS_MAX_BYTES {
        return Err(());
    }
    Ok(normalized)
}

fn json_ok(status: u16) -> bool {
    (200..300).contains(&status)
}

pub async fn account_skill<E: Fn(&str) -> Option<String>>(
    token: &str,
    base: &str,
    client: &ClientConfig,
    get_env: &E,
    skill: &CloudSkill,
) -> SetupImportOutcome {
    let url = format!("{base}{ACCOUNT_SKILLS_STATE_PATH}");
    for _ in 0..3 {
        let Ok((status, text)) = api_json_request_async("GET", &url, None, token, client, get_env).await else {
            return SetupImportOutcome::Failed;
        };
        if !json_ok(status) {
            return SetupImportOutcome::Failed;
        }
        let Ok(snapshot) = serde_json::from_str::<AccountSkillsSnapshot>(&text) else {
            return SetupImportOutcome::Failed;
        };
        let Ok(snapshot) = validate_snapshot(&snapshot) else {
            return SetupImportOutcome::Failed;
        };
        if let Some(old) = snapshot
            .settings
            .skills
            .iter()
            .find(|entry| entry.name == skill.name)
        {
            let old_files = old.files.clone().unwrap_or_default();
            let new_files = skill.files.clone().unwrap_or_default();
            let same = old.instructions == skill.instructions
                && old.description == skill.description
                && old_files == new_files;
            return if same {
                SetupImportOutcome::Unchanged
            } else {
                SetupImportOutcome::Conflict
            };
        }
        let mut updated = snapshot.clone();
        updated.settings.skills.push(skill.clone());
        let Ok(updated) = validate_snapshot(&updated) else {
            return SetupImportOutcome::Failed;
        };
        let Ok(bytes) = serde_json::to_vec(&updated) else {
            return SetupImportOutcome::Failed;
        };
        let encoded = json!({
            "encoding": "base64",
            "data": base64::engine::general_purpose::STANDARD.encode(bytes),
        });
        let Ok((status, _)) =
            api_json_request_async("PUT", &url, Some(&encoded), token, client, get_env).await
        else {
            return SetupImportOutcome::Failed;
        };
        if status == 409 {
            continue;
        }
        return if json_ok(status) {
            SetupImportOutcome::Imported
        } else {
            SetupImportOutcome::Failed
        };
    }
    SetupImportOutcome::Conflict
}

pub async fn account_instructions<E: Fn(&str) -> Option<String>>(
    token: &str,
    base: &str,
    client: &ClientConfig,
    get_env: &E,
    item: &SetupImportItem,
    text: &str,
) -> SetupImportOutcome {
    let url = format!("{base}{ACCOUNT_INSTRUCTIONS_PATH}");
    let Ok((status, body)) = api_json_request_async("GET", &url, None, token, client, get_env).await else {
        return SetupImportOutcome::Failed;
    };
    if !json_ok(status) {
        return SetupImportOutcome::Failed;
    }
    let Ok(current) = serde_json::from_str::<Value>(&body) else {
        return SetupImportOutcome::Failed;
    };
    let Some(account_id) = current.get("accountId").and_then(Value::as_str) else {
        return SetupImportOutcome::Failed;
    };
    let source_key = account_source_key(item.source, item.kind, &item.display_name);
    let payload = json!({
        "expectedAccountId": account_id,
        "sourceKey": source_key,
        "instructions": text,
    });
    let Ok((status, applied)) =
        api_json_request_async("POST", &url, Some(&payload), token, client, get_env).await
    else {
        return SetupImportOutcome::Failed;
    };
    if status == 409 {
        return SetupImportOutcome::Conflict;
    }
    if !json_ok(status) {
        return SetupImportOutcome::Failed;
    }
    let Ok(response) = serde_json::from_str::<Value>(&applied) else {
        return SetupImportOutcome::Failed;
    };
    match response.get("status").and_then(Value::as_str) {
        Some("imported") => SetupImportOutcome::Imported,
        Some("unchanged") => SetupImportOutcome::Unchanged,
        Some("conflict") => SetupImportOutcome::Conflict,
        _ => SetupImportOutcome::Failed,
    }
}

// ---------------------------------------------------------------- interactive CLI

fn is_account_item(item: &SetupImportItem) -> bool {
    matches!(
        item.kind,
        SetupImportKind::Skill | SetupImportKind::Command | SetupImportKind::Instructions
    )
}

fn item_type_label(kind: SetupImportKind) -> &'static str {
    match kind {
        SetupImportKind::Skill => "Skill",
        SetupImportKind::Command => "Command",
        SetupImportKind::Instructions => "Instructions",
        SetupImportKind::Hook => "Hook · starts off",
        SetupImportKind::Mcp => "MCP server · starts off",
    }
}

fn outcome_label(status: &str) -> &'static str {
    match status {
        "imported" => "Imported",
        "unchanged" => "Already imported",
        "declined" => "Skipped",
        "conflict" => "Conflict · existing setup kept",
        "failed" => "Couldn’t import",
        "stale" => "Changed since review",
        "unsupported" => "Unavailable",
        _ => "Sign in required",
    }
}

fn read_line_prompt(prompt: &str) -> Result<String, ()> {
    print!("{prompt}");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    let read = std::io::stdin().read_line(&mut line).map_err(|_| ())?;
    if read == 0 {
        return Ok(String::new());
    }
    while line.ends_with('\n') || line.ends_with('\r') {
        line.pop();
    }
    Ok(line)
}

fn read_hidden_prompt(prompt: &str) -> Result<String, ()> {
    rpassword::prompt_password(prompt).map_err(|_| ())
}

struct InteractiveSinks<'a> {
    home: &'a Path,
    token: Option<String>,
    base: String,
    client: &'a ClientConfig,
    vault: &'a dyn SecretVault,
}

impl InteractiveSinks<'_> {
    fn get_env(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }
}

#[async_trait(?Send)]
impl SetupImportSinks for InteractiveSinks<'_> {
    async fn skill(&mut self, skill: &CloudSkill, item: &SetupImportItem) -> SetupImportOutcome {
        let Some(token) = self.token.clone() else {
            return SetupImportOutcome::Failed;
        };
        let _ = item;
        account_skill(
            &token,
            &self.base,
            self.client,
            &|name| self.get_env(name),
            skill,
        )
        .await
    }

    async fn instructions(&mut self, text: &str, item: &SetupImportItem) -> SetupImportOutcome {
        let Some(token) = self.token.clone() else {
            return SetupImportOutcome::Failed;
        };
        let prompt = format!(
            "Append the selected {} to your account instructions? [y/N] ",
            item.display_name
        );
        let Ok(answer) = read_line_prompt(&prompt) else {
            return SetupImportOutcome::Failed;
        };
        if answer.to_lowercase() != "y" {
            return SetupImportOutcome::Declined;
        }
        account_instructions(
            &token,
            &self.base,
            self.client,
            &|name| self.get_env(name),
            item,
            text,
        )
        .await
    }

    async fn hook(&mut self, hook: &HookAddInput, _item: &SetupImportItem) -> SetupImportOutcome {
        import_hook_off(self.home, hook)
    }

    async fn mcp(
        &mut self,
        name: &str,
        config: &SetupImportMcp,
        _item: &SetupImportItem,
    ) -> SetupImportOutcome {
        let target = match config {
            SetupImportMcp::Stdio { .. } => "a local command".to_string(),
            SetupImportMcp::Http { url, .. } => Url::parse(url)
                .ok()
                .and_then(|parsed| parsed.host_str().map(str::to_string))
                .unwrap_or_else(|| "a remote server".to_string()),
        };
        let prompt = format!(
            "Add {name} ({target}) for use on this computer? [y/N] "
        );
        let Ok(answer) = read_line_prompt(&prompt) else {
            return SetupImportOutcome::Failed;
        };
        if answer.to_lowercase() != "y" {
            return SetupImportOutcome::Declined;
        }
        let mut prompt_variable = |variable: &str| -> Result<Option<String>, ()> {
            let prompt = format!("Local credential for {variable} (hidden, Enter to skip): ");
            let answer = read_hidden_prompt(&prompt)?;
            if answer.is_empty() {
                Ok(None)
            } else {
                Ok(Some(answer))
            }
        };
        import_local_mcp(self.home, name, config, &mut prompt_variable, self.vault)
    }
}

/// Run the interactive `/import` flow. Prompts are printed directly; the
/// returned string is the final message to show in the terminal.
pub async fn run_import_cli(config: &Config, client: &ClientConfig) -> String {
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return "Open an interactive terminal to review your setup.".to_string();
    }
    let home = match fs::canonicalize(&config.home_dir) {
        Ok(home) => home,
        Err(_) => config.home_dir.clone(),
    };
    let items = scan_agent_setup(&SetupImportOptions::with_home(home.clone()));
    if items.is_empty() {
        return "No Claude Code, Codex, or Cursor setup found on this computer.".to_string();
    }
    println!("\nImport setup");
    let mut choices: Vec<Option<SetupImportItem>> = Vec::new();
    let mut source: Option<SetupImportSource> = None;
    for item in &items {
        if source != Some(item.source) {
            source = Some(item.source);
            println!("\n{}", item.source.display_name());
        }
        if item.status != ItemStatus::Available {
            println!(
                "  – {} · Unavailable\n    {}",
                item.display_name,
                item.reason.as_deref().unwrap_or("Unsupported format.")
            );
            continue;
        }
        let number = choices.iter().filter(|choice| choice.is_some()).count() + 1;
        choices.push(Some(item.clone()));
        println!(
            "  {number}. {} · {} · {}",
            item.display_name,
            item_type_label(item.kind),
            if is_account_item(item) {
                "Your account"
            } else {
                "This computer"
            }
        );
    }
    if choices.is_empty() {
        return "No items available to import.".to_string();
    }
    println!();
    let split = Regex::new(r"[ ,]+").expect("selection split regex is valid");
    let selected: Vec<SetupImportItem> = loop {
        let Ok(input) = read_line_prompt(
            "Choose item numbers, separated by spaces (Enter to cancel): ",
        ) else {
            return "Import was interrupted. Run /import again to check remaining items.".to_string();
        };
        let input = input.trim();
        if input.is_empty() {
            return "Import canceled.".to_string();
        }
        let mut numbers: Vec<usize> = Vec::new();
        let mut valid = true;
        for value in split.split(input).filter(|value| !value.is_empty()) {
            if value.chars().all(|ch| ch.is_ascii_digit())
                && let Ok(number) = value.parse::<usize>()
            {
                if !numbers.contains(&number) {
                    numbers.push(number);
                }
            } else {
                valid = false;
                break;
            }
        }
        if valid
            && numbers.iter().all(|number| {
                *number >= 1
                    && *number <= choices.len()
                    && choices.get(*number - 1).and_then(Option::as_ref).is_some()
            })
        {
            break numbers
                .iter()
                .filter_map(|number| choices.get(*number - 1).and_then(Clone::clone))
                .collect();
        }
        println!("Choose a listed number for each item.");
    };

    let wants_account = selected.iter().any(is_account_item);
    let token = if wants_account {
        read_auth_token(config)
    } else {
        None
    };
    let base = api_base_url(&|name| std::env::var(name).ok());
    let has_token = token.is_some();
    let ids: Vec<String> = selected
        .iter()
        .filter(|item| has_token || !is_account_item(item))
        .map(|item| item.id.clone())
        .collect();
    let vault = KeyringVault;
    let mut sinks = InteractiveSinks {
        home: &home,
        token,
        base,
        client,
        vault: &vault,
    };
    let results = apply_agent_setup(
        &SetupImportOptions::with_home(home.clone()),
        &ids,
        &mut sinks,
    )
    .await;
    let outcomes: HashMap<&str, &SetupImportResult> = results
        .iter()
        .map(|result| (result.id.as_str(), result))
        .collect();
    let mut lines = vec!["\nImport results".to_string()];
    for item in &selected {
        let result = outcomes.get(item.id.as_str());
        let outcome = result
            .map(|result| outcome_label(&result.status))
            .unwrap_or("Sign in required");
        let reason = result
            .and_then(|result| result.reason.as_ref())
            .map(|reason| format!(" · {reason}"))
            .unwrap_or_default();
        lines.push(format!(
            "  {} ({}) — {outcome}{reason}",
            item.display_name,
            item.source.display_name()
        ));
    }
    if wants_account && !has_token {
        lines.push("Sign in and run /import again to add the account items.".to_string());
    }
    lines.join("\n")
}

/// Used by tests to check the local item list without a terminal.
pub fn local_candidate_description(candidate: &LocalCandidate) -> String {
    match candidate {
        LocalCandidate::Skill { value } | LocalCandidate::Command { value } => {
            format!("skill {}: {}", value.name, value.description)
        }
        LocalCandidate::Instructions { value } => format!("instructions {} bytes", value.len()),
        LocalCandidate::Hook { value } => format!("hook {} {}", value.event, value.matcher),
        LocalCandidate::Mcp { name, value } => format!("mcp {name} {}", value.kind_name()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MemoryVault(std::cell::RefCell<HashMap<String, String>>);

    impl SecretVault for MemoryVault {
        fn get(&self, _service: &str, name: &str) -> Option<String> {
            self.0.borrow().get(name).cloned()
        }
        fn set(&self, _service: &str, name: &str, value: &str) -> Result<(), ()> {
            self.0.borrow_mut().insert(name.to_string(), value.to_string());
            Ok(())
        }
        fn delete(&self, _service: &str, name: &str) -> Result<(), ()> {
            self.0.borrow_mut().remove(name);
            Ok(())
        }
    }

    #[test]
    fn mcp_secrets_round_trip_and_binding_checks() {
        let vault = MemoryVault(std::cell::RefCell::new(HashMap::new()));
        let config = SetupImportMcp::Stdio {
            command: "run".to_string(),
            args: vec!["--token".to_string(), "${TOKEN}".to_string()],
            env: [("API_KEY".to_string(), "$API_KEY".to_string())]
                .into_iter()
                .collect(),
        };
        let mut prompt = |variable: &str| Ok(Some(format!("value-{variable}")));
        let sealed = seal_imported_mcp("demo", &config, &mut prompt, &vault)
            .unwrap()
            .unwrap();
        assert!(has_imported_mcp_secrets(&sealed.config));
        assert!(matches!(&sealed.config, SetupImportMcp::Stdio { args, .. } if args.iter().all(|arg| arg.starts_with("freebuff-keychain:"))));
        let resolved = resolve_imported_mcp("demo", &sealed.config, &vault).unwrap();
        let expected = SetupImportMcp::Stdio {
            command: "run".to_string(),
            args: vec!["--token".to_string(), "value-TOKEN".to_string()],
            env: [("API_KEY".to_string(), "value-API_KEY".to_string())]
                .into_iter()
                .collect(),
        };
        assert_eq!(resolved, expected);
        assert!(resolve_imported_mcp("other", &sealed.config, &vault).is_err());

        let http = SetupImportMcp::Http {
            url: "https://example.com/mcp?key=1".to_string(),
            headers: [("Authorization".to_string(), "Bearer $TOKEN".to_string())]
                .into_iter()
                .collect(),
        };
        let sealed_http = seal_imported_mcp("remote", &http, &mut prompt, &vault)
            .unwrap()
            .unwrap();
        let resolved_http = resolve_imported_mcp("remote", &sealed_http.config, &vault).unwrap();
        assert_eq!(resolved_http, http);
        assert_eq!(list_mcp_variables(&config), vec!["API_KEY".to_string(), "TOKEN".to_string()]);
    }

    #[test]
    fn hook_import_writes_an_off_entry_once() {
        let base = std::env::temp_dir().join(format!("freebuff-hook-test-{}", Uuid::new_v4()));
        fs::create_dir_all(&base).unwrap();
        let home = fs::canonicalize(&base).unwrap();
        let hook = HookAddInput {
            event: "PreToolUse".to_string(),
            matcher: "Bash".to_string(),
            command: "echo hi".to_string(),
            timeout: Some(5),
        };
        assert_eq!(import_hook_off(&home, &hook), SetupImportOutcome::Imported);
        assert_eq!(import_hook_off(&home, &hook), SetupImportOutcome::Unchanged);
        let path = home.join(".agents/hooks.json");
        let text = fs::read_to_string(&path).unwrap();
        let parsed: Value = serde_json::from_str(&text).unwrap();
        let groups = parsed["hooks"]["PreToolUse"].as_array().unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0]["matcher"], "Bash");
        assert!(groups[0]["hooks"][0]["freebuffImportId"].is_string());
        assert_eq!(
            fs::symlink_metadata(path).unwrap().permissions().mode() & 0o077,
            0
        );
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn local_mcp_import_lists_new_servers_off_and_seals_credentials() {
        let base = std::env::temp_dir().join(format!("freebuff-mcp-test-{}", Uuid::new_v4()));
        fs::create_dir_all(&base).unwrap();
        let home = fs::canonicalize(&base).unwrap();
        let vault = MemoryVault(std::cell::RefCell::new(HashMap::new()));
        let config = SetupImportMcp::Stdio {
            command: "node".to_string(),
            args: vec!["server.js".to_string()],
            env: [("API_KEY".to_string(), "${KEY}".to_string())]
                .into_iter()
                .collect(),
        };
        let mut prompt = |variable: &str| Ok(Some(format!("secret-{variable}")));
        assert_eq!(
            import_local_mcp(&home, "demo", &config, &mut prompt, &vault),
            SetupImportOutcome::Imported
        );
        assert_eq!(imported_mcp_off(&home), vec!["demo".to_string()]);
        let mcp: Value =
            serde_json::from_str(&fs::read_to_string(home.join(".agents/mcp.json")).unwrap())
                .unwrap();
        let stored = &mcp["mcpServers"]["demo"];
        assert!(stored["env"]["API_KEY"]
            .as_str()
            .unwrap()
            .starts_with("freebuff-keychain:"));
        // A second import with the same answers resolves the existing server and
        // reports it unchanged.
        let mut prompt = |variable: &str| Ok(Some(format!("secret-{variable}")));
        assert_eq!(
            import_local_mcp(&home, "demo", &config, &mut prompt, &vault),
            SetupImportOutcome::Unchanged
        );
        let _ = fs::remove_dir_all(&base);
    }
}
