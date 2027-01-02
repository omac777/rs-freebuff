//! OS containment policy helpers for sponsored runs.
//! Ported from the pure and host-side parts of `sdk/src/tools/sponsored-sandbox.ts`.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use regex::Regex;

use crate::sponsored_capabilities::{
    CREDENTIAL_BASENAMES, CREDENTIAL_SUFFIXES, SponsoredPathDecision, evaluate_sponsored_read_path,
};
use crate::sponsored_local_execution::{
    SponsoredFloorGrantFacts, sponsored_compute_grant_names_floor,
};

pub const SECCOMP_FD: u32 = 3;

/// Keep the capability probe and real commands on the same namespace policy.
pub const LINUX_NAMESPACE_ARGS: &[&str] = &[
    "--die-with-parent",
    "--unshare-all",
    "--share-net",
    "--new-session",
    "--seccomp",
    "3",
];

pub const SPONSORED_DEVICE_WRITE_LITERALS: &[&str] = &["/dev/null"];
pub const SPONSORED_DEVICE_WRITE_SUBPATHS: &[&str] = &["/dev/fd"];
pub const SPONSORED_RESOLVER_READ_LITERALS: &[&str] = &["/var"];
pub const SPONSORED_SHELL_SELECT_READ_LITERALS: &[&str] = &["/private/var/select/sh"];

/// The system trees the macOS profile makes readable.
pub const SPONSORED_MAC_SYSTEM_READ_SUBPATHS: &[&str] = &[
    "/System",
    "/usr",
    "/bin",
    "/sbin",
    "/Library",
    "/opt",
    "/etc",
    "/private/etc",
    "/private/var/db",
    "/dev",
];

/// Apple's `/usr/bin/git`: an xcode-select shim, not git.
pub const XCODE_SELECT_GIT_SHIM: &str = "/usr/bin/git";
/// Where the xcode-select shims live.
pub const XCODE_SELECT_SHIM_DIR: &str = "/usr/bin";
/// Where xcode-select records the active developer directory.
pub const XCODE_SELECT_DEVELOPER_DIR_LINKS: &[&str] = &[
    "/var/select/developer_dir",
    "/var/db/xcode_select_link",
];

/// The paths under a common dir that must never be writable.
pub const SPONSORED_GIT_FORBIDDEN_WRITES: &[&str] = &[
    "hooks",
    "config",
    "config.worktree",
    "info",
    "packed-refs",
];

pub const SPONSORED_SECRET_SCAN_LIMIT: usize = 200_000;

pub const SPONSORED_POWERSHELL_ARGS: &[&str] = &[
    "-NoLogo",
    "-NoProfile",
    "-NonInteractive",
    "-ExecutionPolicy",
    "RemoteSigned",
    "-Command",
];

pub const SPONSORED_POWERSHELL_PREAMBLE: &str = "$ProgressPreference = 'SilentlyContinue'; try { [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false) } catch {}; $OutputEncoding = [System.Text.UTF8Encoding]::new($false)";

const ENV_TEMPLATE_BASENAMES: &[&str] = &[".env.example", ".env.sample", ".env.template"];
const HIDDEN_COMMON_DIR_ENTRIES: &[&str] = &["packed-refs", "packed-refs.lock"];

fn under_system_read_root(target: &str) -> bool {
    SPONSORED_MAC_SYSTEM_READ_SUBPATHS
        .iter()
        .any(|root| target.starts_with(&format!("{root}/")))
}

fn canonical_root(target: &str) -> String {
    fs::canonicalize(target)
        .map(|path| path.to_string_lossy().to_string())
        .unwrap_or_else(|_| target.to_string())
}

fn canonical_file(target: &str) -> String {
    let path = Path::new(target);
    let dir = path
        .parent()
        .map(|parent| canonical_root(&parent.to_string_lossy()))
        .unwrap_or_else(|| "/".to_string());
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default();
    Path::new(&dir).join(name).to_string_lossy().to_string()
}

fn json_quote(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| format!("\"{value}\""))
}

fn traversable_ancestors(targets: &[String]) -> Vec<String> {
    let mut ancestors: Vec<String> = vec!["/".to_string()];
    let mut seen: BTreeSet<String> = BTreeSet::new();
    seen.insert("/".to_string());
    for target in targets {
        let mut current = Path::new(target)
            .parent()
            .map(|parent| parent.to_string_lossy().to_string())
            .unwrap_or_else(|| "/".to_string());
        loop {
            let parent = Path::new(&current)
                .parent()
                .map(|parent| parent.to_string_lossy().to_string())
                .unwrap_or_else(|| "/".to_string());
            if current == parent {
                break;
            }
            if seen.insert(current.clone()) {
                ancestors.push(current.clone());
            }
            current = parent;
        }
    }
    ancestors
}

// ------------------------------------------------------- linked worktree grants

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SponsoredLinkedWorktree {
    pub common_dir: String,
    pub git_dir: String,
    pub branch_namespace: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SponsoredLinkedWorktreeGrants {
    pub read_subpaths: Vec<String>,
    pub write_subpaths: Vec<String>,
    pub write_literals: Vec<String>,
}

pub fn sponsored_linked_worktree_grants(
    linked: &SponsoredLinkedWorktree,
) -> SponsoredLinkedWorktreeGrants {
    let common_dir = Path::new(&linked.common_dir)
        .to_string_lossy()
        .to_string();
    let common = Path::new(&common_dir);
    SponsoredLinkedWorktreeGrants {
        read_subpaths: vec![common_dir.clone()],
        write_subpaths: vec![
            Path::new(&linked.git_dir).to_string_lossy().to_string(),
            common.join("objects").to_string_lossy().to_string(),
            common
                .join("refs")
                .join("heads")
                .join(&linked.branch_namespace)
                .to_string_lossy()
                .to_string(),
            common
                .join("logs")
                .join("refs")
                .join("heads")
                .join(&linked.branch_namespace)
                .to_string_lossy()
                .to_string(),
        ],
        write_literals: vec![common
            .join("packed-refs.lock")
            .to_string_lossy()
            .to_string()],
    }
}

// ------------------------------------------------------------- secret file rules

fn sbpl_literal(text: &str, fold_case: bool) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        if fold_case && ch.is_ascii_alphabetic() {
            out.push('[');
            out.push(ch.to_ascii_lowercase());
            out.push(ch.to_ascii_uppercase());
            out.push(']');
        } else if ".*+?^${}()|[]\\".contains(ch) {
            out.push('\\');
            out.push(ch);
        } else {
            out.push(ch);
        }
    }
    out
}

/// The macOS half: a deny on the secret classes under the workspace, emitted
/// after every allow, then the templates granted back.
pub fn sponsored_mac_secret_read_rules(workspace_root: &str) -> Result<Vec<String>, String> {
    let root = canonical_root(workspace_root);
    if root.contains('"') || root.contains('\r') || root.contains('\n') {
        return Err(
            "A sponsored workspace path may not contain a quote or a line break.".to_string(),
        );
    }
    let under = format!("^{}/(.*/)?", sbpl_literal(&root, false));
    let fold = |text: &str| sbpl_literal(text, true);
    let credential_names = CREDENTIAL_BASENAMES
        .iter()
        .map(|name| fold(name))
        .collect::<Vec<_>>()
        .join("|");
    let credential_suffixes = CREDENTIAL_SUFFIXES
        .iter()
        .map(|suffix| fold(suffix))
        .collect::<Vec<_>>()
        .join("|");
    let deny = format!(
        "(deny file-read* file-write* {} {})",
        format_args!(
            "(regex #\"{under}{}(\\.[^/]*)?$\")",
            fold(".env")
        ),
        format_args!(
            "(regex #\"{under}({credential_names})$\") (regex #\"{under}[^/]*({credential_suffixes})$\")"
        )
    );
    let allow = format!(
        "(allow file-read* file-write* {})",
        ENV_TEMPLATE_BASENAMES
            .iter()
            .map(|name| format!("(regex #\"{under}{}$\")", fold(name)))
            .collect::<Vec<_>>()
            .join(" ")
    );
    Ok(vec![deny, allow])
}

fn secret_scan_skips(parent: &Path, name: &str) -> bool {
    name == "node_modules"
        || (name == "objects"
            && parent
                .file_name()
                .is_some_and(|parent_name| parent_name == ".git"))
}

/// The Linux half: every file under the workspace the read policy refuses.
pub fn sponsored_secret_files(workspace_root: &str, limit: usize) -> Result<Vec<String>, String> {
    let root = Path::new(workspace_root)
        .to_string_lossy()
        .to_string();
    let mut found: Vec<String> = Vec::new();
    let mut pending: Vec<PathBuf> = vec![PathBuf::from(&root)];
    let mut visited = 0usize;
    while let Some(dir) = pending.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            visited += 1;
            if visited > limit {
                return Err(
                    "This workspace is too large to scan for secret files, so a sponsored run will not be started in it."
                        .to_string(),
                );
            }
            let name = entry.file_name().to_string_lossy().to_string();
            let full = dir.join(&name);
            let file_type = entry.file_type().ok();
            if file_type.as_ref().is_some_and(|kind| kind.is_dir()) {
                if !secret_scan_skips(&dir, &name) {
                    pending.push(full);
                }
                continue;
            }
            let full_str = full.to_string_lossy().to_string();
            if let SponsoredPathDecision::Denied {
                code: "credential_file",
                ..
            } = evaluate_sponsored_read_path(Some(&full_str), &root)
            {
                found.push(full_str);
            }
        }
    }
    found.sort();
    Ok(found)
}

// ------------------------------------------------------------- macOS profile

/// The macOS seatbelt profile for a sponsored run.
pub fn sponsored_mac_profile(
    write_roots: &[String],
    additional_read_roots: &[String],
    write_literals: &[String],
    deny_write_subpaths: &[String],
    secret_read_roots: &[String],
) -> Result<String, String> {
    let writable: Vec<String> = write_roots.iter().map(|root| canonical_root(root)).collect();
    let extra_roots: Vec<String> = additional_read_roots
        .iter()
        .map(|root| canonical_root(root))
        .collect();
    let mut readable: Vec<String> = SPONSORED_MAC_SYSTEM_READ_SUBPATHS
        .iter()
        .map(|root| (*root).to_string())
        .collect();
    readable.extend(writable.iter().cloned());
    readable.extend(extra_roots.iter().cloned());
    let mut ancestor_inputs: Vec<String> = readable.clone();
    ancestor_inputs.extend(write_roots.iter().cloned());
    ancestor_inputs.extend(additional_read_roots.iter().cloned());
    let traversable = traversable_ancestors(&ancestor_inputs);

    let mut read_items: Vec<String> = Vec::new();
    read_items.push("(literal \"/\")".to_string());
    for item in SPONSORED_RESOLVER_READ_LITERALS {
        read_items.push(format!("(literal {})", json_quote(item)));
    }
    for item in SPONSORED_SHELL_SELECT_READ_LITERALS {
        read_items.push(format!("(literal {})", json_quote(item)));
    }
    for item in &readable {
        read_items.push(format!("(subpath {})", json_quote(item)));
    }
    let metadata_items = traversable
        .iter()
        .filter(|item| item.as_str() != "/")
        .map(|item| format!("(literal {})", json_quote(item)))
        .collect::<Vec<_>>()
        .join(" ");

    let mut write_items: Vec<String> = Vec::new();
    for item in &writable {
        write_items.push(format!("(subpath {})", json_quote(item)));
    }
    for item in write_literals {
        write_items.push(format!("(literal {})", json_quote(&canonical_file(item))));
    }
    for item in SPONSORED_DEVICE_WRITE_LITERALS {
        write_items.push(format!("(literal {})", json_quote(item)));
    }
    for item in SPONSORED_DEVICE_WRITE_SUBPATHS {
        write_items.push(format!("(subpath {})", json_quote(item)));
    }

    let mut lines: Vec<String> = vec![
        "(version 1)".to_string(),
        "(deny default)".to_string(),
        "(allow process-exec)".to_string(),
        "(allow process-fork)".to_string(),
        "(allow process-info* (target self))".to_string(),
        "(deny process-info* (target others))".to_string(),
        "(allow signal (target self))".to_string(),
        "(allow sysctl-read)".to_string(),
        "(allow mach-lookup)".to_string(),
        "(allow network*)".to_string(),
        "(deny network-outbound (remote ip \"localhost:*\"))".to_string(),
        "(deny network-inbound (local ip \"localhost:*\"))".to_string(),
        format!("(allow file-read* {})", read_items.join(" ")),
        format!("(allow file-read-metadata {metadata_items})"),
        format!("(allow file-write* {})", write_items.join(" ")),
    ];
    if !deny_write_subpaths.is_empty() {
        let denied = deny_write_subpaths
            .iter()
            .map(|item| format!("(subpath {})", json_quote(&canonical_root(item))))
            .collect::<Vec<_>>()
            .join(" ");
        lines.push(format!("(deny file-write* {denied})"));
    }
    for root in secret_read_roots {
        lines.extend(sponsored_mac_secret_read_rules(root)?);
    }
    Ok(lines.join("\n"))
}

// ----------------------------------------------------------------- macOS git

pub trait SponsoredMacGitDependencies {
    fn is_executable_file(&self, pathname: &str) -> bool;
    fn realpath(&self, pathname: &str) -> Option<String>;
    fn developer_git(&self) -> Option<String>;
    fn developer_shims(&self) -> Option<String> {
        None
    }
}

/// The PATH a contained macOS shell runs with: the caller's, with the
/// directory of a real git put ahead of the first entry that holds any git.
pub fn sponsored_mac_git_path(
    path_value: Option<&str>,
    dependencies: &dyn SponsoredMacGitDependencies,
) -> Option<String> {
    let path_value = path_value?;
    let mut entries: Vec<String> = path_value.split(':').map(str::to_string).collect();
    let shim_at = entries
        .iter()
        .position(|entry| entry == XCODE_SELECT_SHIM_DIR);
    let shims = shim_at.and_then(|_| dependencies.developer_shims());
    if let (Some(shim_at), Some(shims)) = (shim_at, &shims) {
        entries.insert(shim_at, shims.clone());
    }
    let mut developer_git_cache: Option<Option<String>> = None;
    let mut resolve_developer_git = || -> Option<String> {
        if let Some(cached) = &developer_git_cache {
            return cached.clone();
        }
        let found = dependencies.developer_git();
        let resolved = found
            .filter(|path| Path::new(path).is_absolute())
            .filter(|path| dependencies.is_executable_file(path))
            .and_then(|path| dependencies.realpath(&path));
        developer_git_cache = Some(resolved.clone());
        resolved
    };
    let mut first_git: Option<usize> = None;
    for index in 0..entries.len() {
        let entry = entries[index].clone();
        if !Path::new(&entry).is_absolute() {
            continue;
        }
        if shims.as_deref() == Some(entry.as_str()) {
            return Some(entries.join(":"));
        }
        let candidate = Path::new(&entry)
            .join("git")
            .to_string_lossy()
            .to_string();
        if !dependencies.is_executable_file(&candidate) {
            continue;
        }
        if first_git.is_none() {
            first_git = Some(index);
        }
        let mut real = dependencies.realpath(&candidate);
        if real.as_deref() == Some(XCODE_SELECT_GIT_SHIM) {
            real = resolve_developer_git();
        }
        let Some(real) = real else {
            continue;
        };
        if real == XCODE_SELECT_GIT_SHIM || !under_system_read_root(&real) {
            continue;
        }
        let bin_dir = Path::new(&real)
            .parent()
            .map(|parent| parent.to_string_lossy().to_string())
            .unwrap_or_default();
        let first = first_git.unwrap_or(index);
        if entries[first] == bin_dir {
            return Some(entries.join(":"));
        }
        entries.insert(first, bin_dir);
        return Some(entries.join(":"));
    }
    Some(entries.join(":"))
}

/// Fill `dir` with stand-ins for every xcode-select shim name. Recreated from
/// scratch on every call.
pub struct SponsoredDeveloperShimsOptions<'a> {
    pub dir: &'a str,
    pub developer_git: Option<&'a str>,
    pub shim_dir: Option<&'a str>,
}

pub fn link_developer_shims(options: SponsoredDeveloperShimsOptions<'_>) -> Option<String> {
    let developer_git = options.developer_git?;
    let shim_dir = options.shim_dir.unwrap_or(XCODE_SELECT_SHIM_DIR);
    let developer_git_real = fs::canonicalize(developer_git).ok()?;
    let developer_bin = developer_git_real.parent()?.to_path_buf();
    let developer_bin_str = developer_bin.to_string_lossy().to_string();
    if !under_system_read_root(&developer_bin_str) {
        return None;
    }
    let shims: BTreeSet<OsString> = fs::read_dir(shim_dir)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.file_name())
        .collect();
    let dir = Path::new(options.dir);
    let _ = fs::remove_dir_all(dir);
    fs::create_dir_all(dir).ok()?;
    for entry in fs::read_dir(&developer_bin).ok()? {
        let entry = entry.ok()?;
        if !shims.contains(&entry.file_name()) {
            continue;
        }
        let target = entry.path();
        let target_str = target.to_string_lossy().to_string();
        let executable = fs::metadata(&target)
            .map(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
            .unwrap_or(false);
        if !executable {
            continue;
        }
        let escaped = target_str.replace('\'', "'\\''");
        let script = format!("#!/bin/sh\nexec '{escaped}' \"$@\"\n");
        let out_path = dir.join(entry.file_name());
        let file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o755)
            .open(&out_path)
            .ok()?;
        use std::io::Write;
        let mut file = file;
        file.write_all(script.as_bytes()).ok()?;
    }
    Some(options.dir.to_string())
}

pub trait FindXcodeDeveloperGitDependencies {
    fn readlink(&self, pathname: &str) -> Option<String>;
    fn is_executable_file(&self, pathname: &str) -> bool;
}

/// The active developer directory's git, read outside the sandbox.
pub fn find_xcode_developer_git(deps: &dyn FindXcodeDeveloperGitDependencies) -> Option<String> {
    for link in XCODE_SELECT_DEVELOPER_DIR_LINKS {
        let Some(developer_dir) = deps.readlink(link) else {
            continue;
        };
        if !Path::new(&developer_dir).is_absolute() {
            continue;
        }
        let git = Path::new(&developer_dir)
            .join("usr")
            .join("bin")
            .join("git")
            .to_string_lossy()
            .to_string();
        return deps.is_executable_file(&git).then_some(git);
    }
    None
}

// ------------------------------------------------------------- Linux helpers

/// Keep the host resolver's symlink target readable without exposing all of `/run`.
pub fn sponsored_linux_resolver_mounts(resolver_path: &str) -> Vec<String> {
    if !Path::new(resolver_path).exists() {
        return Vec::new();
    }
    let Ok(target) = fs::canonicalize(resolver_path) else {
        return Vec::new();
    };
    let target = target.to_string_lossy().to_string();
    if target == resolver_path {
        Vec::new()
    } else {
        vec!["--ro-bind".to_string(), target.clone(), target]
    }
}

pub struct SponsoredLinuxEnvArgs {
    pub args: Vec<String>,
    pub spawn_env: BTreeMap<String, String>,
}

/// How the Linux arm hands the run its environment. Pure.
pub fn sponsored_linux_env_args(
    env: &BTreeMap<String, String>,
    credential_names: &BTreeSet<String>,
) -> SponsoredLinuxEnvArgs {
    let mut args: Vec<String> = Vec::new();
    let mut spawn_env: BTreeMap<String, String> = BTreeMap::new();
    if let Some(path) = env.get("PATH") {
        spawn_env.insert("PATH".to_string(), path.clone());
    }
    let carries_credentials = credential_names
        .iter()
        .any(|name| env.contains_key(name));
    if !carries_credentials {
        args.push("--clearenv".to_string());
    }
    for (key, value) in env {
        if credential_names.contains(key) {
            spawn_env.insert(key.clone(), value.clone());
        } else {
            args.push("--setenv".to_string());
            args.push(key.clone());
            args.push(value.clone());
        }
    }
    SponsoredLinuxEnvArgs { args, spawn_env }
}

/// Create the loose refs and writable bind sources a linked worktree needs.
pub fn prepare_linked_worktree_for_linux(linked: &SponsoredLinkedWorktree) {
    let common_dir = Path::new(&linked.common_dir);
    if !common_dir.exists() {
        return;
    }
    let namespace = linked
        .branch_namespace
        .trim_matches('/')
        .to_string();
    for dir in [
        common_dir.join("refs").join("heads").join(&namespace),
        common_dir
            .join("logs")
            .join("refs")
            .join("heads")
            .join(&namespace),
    ] {
        let _ = fs::create_dir_all(dir);
    }
    let packed_refs_path = common_dir.join("packed-refs");
    let Ok(packed) = fs::read_to_string(&packed_refs_path) else {
        return;
    };
    let prefix = format!("refs/heads/{namespace}/");
    let sha_re = Regex::new(r"^[0-9a-f]{40,64}$").ok();
    for line in packed.split('\n') {
        if line.starts_with('#') || line.starts_with('^') {
            continue;
        }
        let Some(space) = line.find(' ') else {
            continue;
        };
        let sha = &line[..space];
        let reference = line[space + 1..].trim();
        if !sha_re.as_ref().is_some_and(|re| re.is_match(sha))
            || !reference.starts_with(&prefix)
        {
            continue;
        }
        let rel = &reference["refs/heads/".len()..];
        if rel.split('/').any(|part| part.is_empty() || part == "..") {
            continue;
        }
        let loose = common_dir.join("refs").join("heads").join(rel);
        if loose.exists() {
            continue;
        }
        if let Some(parent) = loose.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(loose, format!("{sha}\n"));
    }
}

/// The mount plan for the common dir: an empty tmpfs, then every existing
/// entry except the hidden two rebound read-only at its own path.
pub fn linux_common_dir_mounts(common_dir: &str) -> Vec<String> {
    let mut args = vec!["--tmpfs".to_string(), common_dir.to_string()];
    let Ok(entries) = fs::read_dir(common_dir) else {
        return args;
    };
    let mut names: Vec<String> = entries
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    for name in names {
        if HIDDEN_COMMON_DIR_ENTRIES.contains(&name.as_str()) {
            continue;
        }
        let target = Path::new(common_dir)
            .join(&name)
            .to_string_lossy()
            .to_string();
        args.push("--ro-bind".to_string());
        args.push(target.clone());
        args.push(target);
    }
    args
}

// ------------------------------------------------------------- broker arm

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SponsoredBrokerArm {
    SandboxExec,
    Bubblewrap,
    Floor,
}

impl SponsoredBrokerArm {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SandboxExec => "sandbox-exec",
            Self::Bubblewrap => "bubblewrap",
            Self::Floor => "floor",
        }
    }
}

/// Which broker arm a sponsored run gets, or none for a refusal.
pub fn sponsored_broker_arm(
    host_platform: &str,
    platform: &str,
    server_grant: Option<SponsoredFloorGrantFacts<'_>>,
) -> Option<SponsoredBrokerArm> {
    if platform == "darwin" {
        return Some(SponsoredBrokerArm::SandboxExec);
    }
    if platform == "linux" {
        return Some(SponsoredBrokerArm::Bubblewrap);
    }
    if host_platform == "win32"
        && platform == "win32"
        && sponsored_compute_grant_names_floor(server_grant)
    {
        return Some(SponsoredBrokerArm::Floor);
    }
    None
}

// ------------------------------------------------------------- Windows floor

fn windows_is_absolute(value: &str) -> bool {
    if value.starts_with('\\') || value.starts_with('/') {
        return true;
    }
    let bytes = value.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

/// Windows PowerShell 5.1, by its fixed absolute path under the system root.
pub fn windows_power_shell_path(env: &BTreeMap<String, String>) -> String {
    let root = ["SystemRoot", "SYSTEMROOT", "windir", "WINDIR"]
        .iter()
        .find_map(|key| {
            env.get(*key).filter(|value| {
                let bytes = value.as_bytes();
                bytes.len() >= 3
                    && bytes[0].is_ascii_alphabetic()
                    && bytes[1] == b':'
                    && (bytes[2] == b'\\' || bytes[2] == b'/')
            })
        })
        .cloned()
        .unwrap_or_else(|| "C:\\Windows".to_string());
    format!(
        "{}\\System32\\WindowsPowerShell\\v1.0\\powershell.exe",
        root.trim_end_matches(['\\', '/'])
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SponsoredWindowsRunPathsOwned {
    pub home: String,
    pub tmp: String,
    pub app_data: String,
    pub local_app_data: String,
}

/// The per-run directories the floor points a Windows run at.
pub fn sponsored_windows_run_paths(runtime_dir: &str) -> SponsoredWindowsRunPathsOwned {
    let runtime = Path::new(runtime_dir);
    let home = runtime.join("home");
    SponsoredWindowsRunPathsOwned {
        tmp: runtime.join("tmp").to_string_lossy().to_string(),
        app_data: home
            .join("AppData")
            .join("Roaming")
            .to_string_lossy()
            .to_string(),
        local_app_data: home
            .join("AppData")
            .join("Local")
            .to_string_lossy()
            .to_string(),
        home: home.to_string_lossy().to_string(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SponsoredWindowsFloorLaunch {
    pub file: String,
    pub args: Vec<String>,
}

/// What the floor spawns for one request. Pure.
pub fn sponsored_windows_floor_launch(
    command: Option<&str>,
    executable: &str,
    args: &[String],
    powershell: &str,
) -> Result<SponsoredWindowsFloorLaunch, String> {
    if let Some(command) = command {
        let mut out: Vec<String> = SPONSORED_POWERSHELL_ARGS
            .iter()
            .map(|arg| (*arg).to_string())
            .collect();
        out.push(format!("{SPONSORED_POWERSHELL_PREAMBLE}\n{command}"));
        return Ok(SponsoredWindowsFloorLaunch {
            file: powershell.to_string(),
            args: out,
        });
    }
    if !windows_is_absolute(executable) {
        return Err(
            "A sponsored run on Windows starts a program outside its shell only by absolute path."
                .to_string(),
        );
    }
    Ok(SponsoredWindowsFloorLaunch {
        file: executable.to_string(),
        args: args.to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct DummyMacDeps;

    impl SponsoredMacGitDependencies for DummyMacDeps {
        fn is_executable_file(&self, pathname: &str) -> bool {
            pathname == "/usr/bin/git" || pathname == "/usr/local/bin/git"
        }
        fn realpath(&self, pathname: &str) -> Option<String> {
            match pathname {
                "/usr/bin/git" => Some(XCODE_SELECT_GIT_SHIM.to_string()),
                "/usr/local/bin/git" => Some("/usr/local/bin/git".to_string()),
                _ => None,
            }
        }
        fn developer_git(&self) -> Option<String> {
            Some("/Library/Developer/CommandLineTools/usr/bin/git".to_string())
        }
    }

    #[test]
    fn profile_and_secret_rules_have_expected_lines() {
        let profile = sponsored_mac_profile(
            &["/tmp/work".to_string()],
            &[],
            &[],
            &["/tmp/work/.git".to_string()],
            &["/tmp/work".to_string()],
        )
        .expect("profile");
        assert!(profile.starts_with("(version 1)\n(deny default)\n"));
        assert!(profile.contains("(deny file-write* (subpath \"/tmp/work/.git\"))"));
        assert!(profile.contains("(deny file-read* file-write*"));
        let rules = sponsored_mac_secret_read_rules("/tmp/work").expect("rules");
        assert_eq!(rules.len(), 2);
        assert!(rules[1].contains(".env.example"));
        assert!(sponsored_mac_secret_read_rules("/tmp/bad\"path").is_err());
    }

    #[test]
    fn env_args_keep_credentials_out_of_argv() {
        let mut env = BTreeMap::new();
        env.insert("PATH".to_string(), "/usr/bin".to_string());
        env.insert("HOME".to_string(), "/run/home".to_string());
        env.insert("API_KEY".to_string(), "secret".to_string());
        let mut names = BTreeSet::new();
        names.insert("API_KEY".to_string());
        let out = sponsored_linux_env_args(&env, &names);
        assert!(!out.args.iter().any(|arg| arg == "--clearenv"));
        assert!(!out.args.iter().any(|arg| arg == "secret"));
        assert_eq!(out.spawn_env.get("API_KEY").map(String::as_str), Some("secret"));
        let out = sponsored_linux_env_args(&env, &BTreeSet::new());
        assert_eq!(out.args.first().map(String::as_str), Some("--clearenv"));
    }

    #[test]
    fn broker_arm_and_windows_launch_rules() {
        assert_eq!(
            sponsored_broker_arm("darwin", "darwin", None).map(SponsoredBrokerArm::as_str),
            Some("sandbox-exec")
        );
        assert_eq!(
            sponsored_broker_arm("linux", "linux", None).map(SponsoredBrokerArm::as_str),
            Some("bubblewrap")
        );
        assert_eq!(sponsored_broker_arm("linux", "win32", None), None);
        let launch = sponsored_windows_floor_launch(
            Some("echo hi"),
            "",
            &[],
            "C:\\Windows\\powershell.exe",
        )
        .expect("launch");
        assert!(launch.args.last().is_some_and(|arg| arg.ends_with("echo hi")));
        assert!(sponsored_windows_floor_launch(None, "rg", &[], "p").is_err());
        assert!(crate::sponsored_local_execution::SPONSORED_REFUSED_GIT_SUBCOMMANDS.contains(&"commit"));
        assert!(SPONSORED_GIT_FORBIDDEN_WRITES.contains(&"hooks"));
    }

    #[test]
    fn mac_git_path_prefers_system_git() {
        let path = sponsored_mac_git_path(Some("/usr/bin:/opt/homebrew/bin"), &DummyMacDeps);
        assert_eq!(
            path.as_deref(),
            Some("/Library/Developer/CommandLineTools/usr/bin:/usr/bin:/opt/homebrew/bin")
        );
        assert_eq!(sponsored_mac_git_path(None, &DummyMacDeps), None);
        let grants = sponsored_linked_worktree_grants(&SponsoredLinkedWorktree {
            common_dir: "/tmp/main/.git".to_string(),
            git_dir: "/tmp/main/.git/worktrees/a".to_string(),
            branch_namespace: "freebuff".to_string(),
        });
        assert_eq!(grants.write_literals.len(), 1);
        assert!(grants.write_literals[0].ends_with("packed-refs.lock"));
    }
}
