//! Local system doctor checks: PATH shadowing, Node, history, logs, processes,
//! git, disk, temp, memory, file-watch limits, synced folders, and architecture.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use regex::Regex;

use crate::doctor::{Finding, Severity, finding, redact_path};

// ---------------------------------------------------------------- commands

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommandResult {
    pub missing: bool,
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// Run a command with a time limit and capture its output. Stdin is closed.
pub fn run_command(program: &str, args: &[&str], timeout_ms: u64) -> CommandResult {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let Ok(mut child) = command.spawn() else {
        return CommandResult {
            missing: true,
            ..CommandResult::default()
        };
    };

    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();
    let stdout_reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(pipe) = stdout_pipe.as_mut() {
            let _ = pipe.read_to_end(&mut bytes);
        }
        bytes
    });
    let stderr_reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(pipe) = stderr_pipe.as_mut() {
            let _ = pipe.read_to_end(&mut bytes);
        }
        bytes
    });

    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };

    let stdout = stdout_reader.join().unwrap_or_default();
    let stderr = stderr_reader.join().unwrap_or_default();
    CommandResult {
        missing: false,
        code: status.and_then(|status| status.code()),
        stdout: String::from_utf8_lossy(&stdout).into_owned(),
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
    }
}

// ---------------------------------------------------------------- PATH

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OnPath {
    pub found: Vec<PathBuf>,
    pub repeated: usize,
}

fn normalize_path_dir(dir: &str) -> &str {
    dir.trim_end_matches('/')
}

/// Every executable copy of `name` found in PATH order, and how many duplicate
/// PATH folders were seen. Unix only.
pub fn commands_on_path<E: Fn(&str) -> Option<String>>(
    name: &str,
    get_env: &E,
) -> OnPath {
    let path_value = get_env("PATH")
        .or_else(|| std::env::var("PATH").ok())
        .unwrap_or_default();
    let mut found = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut repeated = 0usize;
    for dir in path_value.split(':').filter(|dir| !dir.is_empty()) {
        let key = normalize_path_dir(dir).to_string();
        if !seen.insert(key) {
            repeated += 1;
            continue;
        }
        let candidate = Path::new(dir).join(name);
        if candidate.is_file() {
            found.push(candidate);
        }
    }
    OnPath { found, repeated }
}

pub fn shadowing_findings(
    name: &str,
    on_path: &OnPath,
    include_paths: bool,
    platform: &str,
) -> Vec<Finding> {
    let mut out = Vec::new();
    let dirs: HashSet<PathBuf> = on_path
        .found
        .iter()
        .filter_map(|file| file.parent().map(Path::to_path_buf))
        .collect();
    if dirs.len() > 1 {
        let first = redact_path(&on_path.found[0], include_paths);
        let plural = if dirs.len() == 1 { "copy" } else { "copies" };
        let which = if platform == "win32" { "where" } else { "which -a" };
        out.push(finding(
            "install.shadowed",
            Severity::Warning,
            "install",
            format!("{} {plural} of `{name}` are on your PATH", dirs.len()),
            format!(
                "Your shell runs the first one ({first}). Updating or reinstalling another copy changes nothing you can run."
            ),
            &[
                "Remove the copies you do not use (for example `npm uninstall -g` from the other Node install, or delete the old file).",
                &format!("Check with `{which} {name}`."),
            ],
        ));
    }
    if on_path.repeated > 0 {
        let suffix = if on_path.repeated == 1 { "s" } else { "" };
        out.push(finding(
            "install.path-repeated",
            Severity::Info,
            "install",
            format!(
                "{} folder{suffix} appear{suffix} more than once on your PATH",
                on_path.repeated
            ),
            "Harmless, but it makes it harder to tell which install runs.",
            &["Remove the repeated entries from your shell profile."],
        ));
    }
    out
}

// ---------------------------------------------------------------- Node and npm

pub fn node_findings<E: Fn(&str) -> Option<String>>(
    get_env: &E,
    include_paths: bool,
    platform: &str,
) -> Vec<Finding> {
    let mut out = Vec::new();
    let version = run_command("node", &["--version"], 3_000);
    if !version.missing && version.code == Some(0) {
        let trimmed = version.stdout.trim();
        let major = trimmed
            .strip_prefix('v')
            .and_then(|rest| rest.split('.').next())
            .and_then(|digits| digits.parse::<u32>().ok());
        if major.is_some_and(|major| major > 0 && major < 16) {
            out.push(finding(
                "node.too-old",
                Severity::Error,
                "install",
                format!("Node {trimmed} is too old for the launcher"),
                "The npm launcher needs Node 16 or newer.",
                &["Install a current Node LTS from nodejs.org, then reinstall the CLI."],
            ));
        }
    }
    let nodes = commands_on_path("node", get_env).found;
    let dirs: HashSet<PathBuf> = nodes
        .iter()
        .filter_map(|file| file.parent().map(Path::to_path_buf))
        .collect();
    if dirs.len() > 1 {
        out.push(finding(
            "node.several",
            Severity::Info,
            "install",
            format!("{} Node installs on your PATH", nodes.len()),
            "Global packages installed with one Node are invisible to the other, which is a common reason an update \"does nothing\".",
            &["Use one Node install (or one version manager), and install the CLI with it."],
        ));
    }
    let registry = get_env("npm_config_registry").or_else(|| get_env("NPM_CONFIG_REGISTRY"));
    if let Some(registry) = registry
        && !registry.contains("registry.npmjs.org")
    {
        out.push(finding(
            "env.npm-registry",
            Severity::Info,
            "environment",
            "npm uses a custom registry",
            "npm_config_registry points at a registry other than npmjs.org. If it mirrors slowly, installs and updates lag behind.",
            &[],
        ));
    }
    // Keep unused parameters meaningful for parity with the reference call.
    let _ = (include_paths, platform);
    out
}

// ---------------------------------------------------------------- history, crashes, logs

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

/// Superseded engine copies, interrupted downloads, and download folders whose
/// process is gone are checked elsewhere; this handles local chat history,
/// the newest chat log, and the last fatal crash record.
pub fn history_findings(config_dir: &Path, now: u64) -> (Vec<Finding>, Option<PathBuf>) {
    let projects = config_dir.join("projects");
    let mut bytes = 0u64;
    let mut unreadable = 0u64;
    let mut newest: Option<(u64, PathBuf)> = None;
    let mut seen = 0usize;
    let mut stack = vec![projects.clone()];
    const MAX_ENTRIES: usize = 20_000;
    while let Some(dir) = stack.pop() {
        if seen >= MAX_ENTRIES {
            break;
        }
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(_) => {
                if dir != projects {
                    unreadable += 1;
                }
                continue;
            }
        };
        for entry in entries {
            seen += 1;
            if seen > MAX_ENTRIES {
                break;
            }
            let Ok(entry) = entry else {
                unreadable += 1;
                continue;
            };
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            let Ok(metadata) = entry.metadata() else {
                unreadable += 1;
                continue;
            };
            if metadata.is_dir() {
                stack.push(path);
            } else {
                bytes += metadata.len();
                if name == "log.jsonl" {
                    let modified = metadata
                        .modified()
                        .ok()
                        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                        .map(|duration| duration.as_millis() as u64)
                        .unwrap_or(0);
                    if newest.as_ref().is_none_or(|(time, _)| modified > *time) {
                        newest = Some((modified, path));
                    }
                }
            }
        }
    }

    let mut out = Vec::new();
    if unreadable > 0 {
        let plural = if unreadable == 1 { "file" } else { "files" };
        out.push(finding(
            "history.unreadable",
            Severity::Warning,
            "state",
            format!("{unreadable} history {plural} cannot be read"),
            "Some saved chats cannot be opened, so `--continue` may not find them.",
            &["Check that your user owns the CLI's config folder."],
        ));
    }
    if bytes > 2 * 1024 * 1024 * 1024 {
        let mb = bytes.div_ceil(1024 * 1024).max(1);
        out.push(finding(
            "history.large",
            Severity::Info,
            "state",
            format!("Local history uses {mb} MB"),
            "Old chats are kept until you remove them.",
            &["Delete project folders you no longer need under the CLI's `projects` folder."],
        ));
    }

    let crash_path = config_dir.join("last-fatal-crash.json");
    if let Ok(text) = fs::read_to_string(&crash_path)
        && let Ok(crash) = serde_json::from_str::<serde_json::Value>(&text)
    {
        let error_name = crash.get("errorName").and_then(|value| value.as_str());
        let crashed_version = crash.get("crashedVersion").and_then(|value| value.as_str());
        let crashed_at = crash.get("crashedAt").and_then(|value| value.as_str());
        if crash_is_recent(crashed_at, now) {
            let error_part = error_name
                .map(|name| format!(" ({})", truncate_chars(name, 60)))
                .unwrap_or_default();
            let version_part = crashed_version
                .map(|version| format!(" in version {}", truncate_chars(version, 20)))
                .unwrap_or_default();
            out.push(finding(
                "crash.recent",
                Severity::Warning,
                "state",
                "The CLI crashed recently",
                format!("The last run stopped on a fatal error{error_part}{version_part}."),
                &["Update to the current version.", "If it happens again, send this report to support."],
            ));
        }
    }

    (out, newest.map(|(_, path)| path))
}

fn truncate_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

fn parse_rfc3339_ms(text: &str) -> Option<i64> {
    let parsed = time::OffsetDateTime::parse(
        text,
        &time::format_description::well_known::Rfc3339,
    )
    .ok()?;
    Some(parsed.unix_timestamp() * 1000 + i64::from(parsed.millisecond()))
}

/// A crash record with a missing or unparseable time is treated as recent,
/// matching the reference.
fn crash_is_recent(crashed_at: Option<&str>, now_ms: u64) -> bool {
    let Some(at) = crashed_at.and_then(parse_rfc3339_ms) else {
        return true;
    };
    (now_ms as i64) - at < 7 * 86_400_000
}

struct LogSignature {
    id: &'static str,
    pattern: Regex,
    severity: Severity,
    area: &'static str,
    title: &'static str,
    detail: &'static str,
    steps: &'static [&'static str],
}

fn log_signatures() -> Vec<LogSignature> {
    type LogSpec<'a> = (&'a str, &'a str, Severity, &'a str, &'a str, &'a str, &'a [&'a str]);
    let specs: &[LogSpec<'_>] = &[
        (
            "log.sqlite-corrupt",
            r"SQLITE_CORRUPT|database disk image is malformed|file is not a database|SQLITE_NOTADB",
            Severity::Error,
            "chats",
            "A local database is damaged",
            "The log shows SQLite reporting a damaged database. Chats stored in it may fail to open.",
            &[
                "Do not delete anything yet: the damaged file still holds your history.",
                "Copy this report into a support request so we can help you recover it.",
            ],
        ),
        (
            "log.git-dubious-ownership",
            r"dubious ownership|safe\.directory",
            Severity::Warning,
            "git",
            "Git refused a folder owned by another user",
            "Git stops working in a folder whose owner is a different user account (\"dubious ownership\"). This often happens after copying a project from another computer or user, or on an external drive.",
            &[
                "If you own this folder, trust it in git: run git config --global --add safe.directory followed by the folder's full path.",
                "Otherwise, take ownership of the folder with your own user account.",
            ],
        ),
        (
            "log.disk-full",
            r"ENOSPC|no space left on device|disk (?:is )?full",
            Severity::Error,
            "disk",
            "The disk ran out of space",
            "A write failed because the disk was full. Chats, worktrees and updates can fail or be left half written.",
            &[
                "Free up at least a few gigabytes on the drive that holds your home folder.",
                "Restart Freebuff.",
            ],
        ),
        (
            "log.permission-denied",
            r"\bE(?:PERM|ACCES)\b|operation not permitted|permission denied",
            Severity::Warning,
            "environment",
            "Access to a file was denied",
            "The system refused to let Freebuff read or write a file. On Windows this is usually antivirus or Controlled Folder Access blocking the app; elsewhere it is usually a file owned by another user.",
            &[
                "If you use Windows Security, allow Freebuff under Ransomware protection > Controlled folder access > Allow an app.",
                "If you use another antivirus, add an exclusion for Freebuff and your project folders.",
                "Check that your user owns the project folder.",
            ],
        ),
        (
            "log.file-busy",
            r"\bEBUSY\b|resource busy or locked|being used by another process",
            Severity::Warning,
            "environment",
            "A file was locked by another program",
            "Another program held a file Freebuff needed. Antivirus scanners and OneDrive sync are the usual cause on Windows.",
            &[
                "Add an antivirus exclusion for Freebuff and your project folders.",
                "Keep project folders and the Freebuff profile out of OneDrive or other sync folders.",
            ],
        ),
        (
            "log.illegal-instruction",
            r"\bSIGILL\b|0xC000001D|illegal instruction",
            Severity::Error,
            "system",
            "The engine crashed on an unsupported processor instruction",
            "The bundled Bun runtime used a processor feature this computer does not have (an older CPU, or a virtual machine that hides AVX).",
            &[
                "Update Freebuff: current versions fall back to a runtime for older processors.",
                "In a virtual machine, enable AVX/AVX2 pass-through for the guest.",
            ],
        ),
        (
            "log.tls-intercepted",
            r"SELF_SIGNED_CERT_IN_CHAIN|UNABLE_TO_GET_ISSUER_CERT(?:_LOCALLY)?|UNABLE_TO_VERIFY_LEAF_SIGNATURE|CERT_UNTRUSTED|certificate (?:verify failed|has expired)|self[- ]signed certificate",
            Severity::Warning,
            "network",
            "Secure connections were rejected",
            "Freebuff could not verify a server certificate. This is what HTTPS scanning by antivirus, or a corporate proxy that inspects traffic, looks like from inside the app.",
            &[
                "Turn off HTTPS or SSL scanning in your antivirus (or exclude freebuff.com and codebuff.com).",
                "On a work network, ask IT to exempt freebuff.com and codebuff.com from TLS inspection.",
                "Check that your computer clock is correct.",
            ],
        ),
        (
            "log.network-unreachable",
            r"\bENOTFOUND\b|\bECONNREFUSED\b|\bETIMEDOUT\b|\bECONNRESET\b|getaddrinfo|ConnectionRefused|FailedToOpenSocket",
            Severity::Info,
            "network",
            "Network requests failed",
            "The log shows connections that could not be made (name lookup, refused or timed out). Occasional failures are normal on a flaky network; many in a row mean something blocks Freebuff.",
            &[
                "Check the network section of this report.",
                "If you use a VPN, firewall or proxy, allow freebuff.com and codebuff.com.",
            ],
        ),
        (
            "log.out-of-memory",
            r"JavaScript heap out of memory|\bout of memory\b|ENOMEM|OOM",
            Severity::Warning,
            "system",
            "A process ran out of memory",
            "Something Freebuff runs ran out of memory and stopped.",
            &[
                "Close other large apps and restart Freebuff.",
                "Very large repositories need more memory; work in a smaller folder if you can.",
            ],
        ),
        (
            "log.too-many-files",
            r"\bEMFILE\b|too many open files|ENOSPC: System limit for number of file watchers",
            Severity::Warning,
            "system",
            "The system limit on open files or file watchers was reached",
            "The operating system refused to open more files or watch more folders.",
            &["Raise the limit (see the system section of this report).", "Restart Freebuff."],
        ),
        (
            "log.port-in-use",
            r"\bEADDRINUSE\b|address already in use",
            Severity::Info,
            "processes",
            "A port was already in use",
            "Something tried to listen on a port another program already holds. A leftover Freebuff or dev server process is the usual cause.",
            &["Quit Freebuff completely and start it again.", "Stop dev servers you no longer need."],
        ),
    ];
    specs
        .iter()
        .map(|&(id, pattern, severity, area, title, detail, steps)| LogSignature {
            id,
            pattern: Regex::new(pattern).expect("log signature pattern is valid"),
            severity,
            area,
            title,
            detail,
            steps,
        })
        .collect()
}

/// Count matching lines per signature, preserving first-seen order.
pub fn scan_log_text(text: &str, signatures: &[(&str, Regex)]) -> Vec<(String, usize)> {
    let mut order: Vec<String> = Vec::new();
    let mut counts: HashMap<String, usize> = HashMap::new();
    for line in text.split('\n') {
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        for (id, pattern) in signatures {
            if !pattern.is_match(line) {
                continue;
            }
            if let Some(count) = counts.get_mut(*id) {
                *count += 1;
            } else {
                order.push((*id).to_string());
                counts.insert((*id).to_string(), 1);
            }
        }
    }
    order
        .into_iter()
        .map(|id| {
            let count = counts[&id];
            (id, count)
        })
        .collect()
}

pub fn log_findings(file: Option<&Path>) -> Vec<Finding> {
    let Some(file) = file else {
        return Vec::new();
    };
    let Ok(bytes) = fs::read(file) else {
        return Vec::new();
    };
    const MAX_BYTES: usize = 512 * 1024;
    let start = bytes.len().saturating_sub(MAX_BYTES);
    let text = String::from_utf8_lossy(&bytes[start..]);
    let signatures = log_signatures();
    let pairs: Vec<(&str, Regex)> = signatures
        .iter()
        .map(|signature| (signature.id, signature.pattern.clone()))
        .collect();
    let scans = scan_log_text(&text, &pairs);
    scans
        .into_iter()
        .filter_map(|(id, count)| {
            let signature = signatures.iter().find(|signature| signature.id == id)?;
            let suffix = if count == 1 { "" } else { "s" };
            Some(finding(
                signature.id,
                signature.severity,
                signature.area,
                signature.title,
                format!(
                    "{} Seen {count} time{suffix} in the most recent chat log.",
                    signature.detail
                ),
                signature.steps,
            ))
        })
        .collect()
}

// ---------------------------------------------------------------- processes

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessRow {
    pub pid: u32,
    pub ppid: u32,
    pub command: String,
}

pub fn parse_ps_rows(output: &str) -> Vec<ProcessRow> {
    let row = Regex::new(r"^\s*(\d+)\s+(\d+)\s+(.*)$").expect("ps row pattern is valid");
    output
        .split('\n')
        .filter_map(|line| {
            let captures = row.captures(line)?;
            Some(ProcessRow {
                pid: captures.get(1)?.as_str().parse().ok()?,
                ppid: captures.get(2)?.as_str().parse().ok()?,
                command: captures.get(3)?.as_str().to_string(),
            })
        })
        .collect()
}

pub fn process_table() -> Vec<ProcessRow> {
    let result = run_command("ps", &["-axww", "-o", "pid=,ppid=,command="], 4_000);
    parse_ps_rows(&result.stdout)
}

pub fn orphaned_process_finding(config_dir: &Path, package_name: &str, platform: &str) -> Vec<Finding> {
    let table = process_table();
    if table.is_empty() {
        return Vec::new();
    }
    let binary = config_dir.join(package_name);
    let binary_text = binary.to_string_lossy().into_owned();
    let pids: HashSet<u32> = table.iter().map(|row| row.pid).collect();
    let current = std::process::id();
    let orphans: Vec<u32> = table
        .iter()
        .filter(|row| {
            row.pid != current
                && row.command.starts_with(&binary_text)
                && (row.ppid == 1 || !pids.contains(&row.ppid))
        })
        .map(|row| row.pid)
        .collect();
    if orphans.is_empty() {
        return Vec::new();
    }
    let count = orphans.len();
    let verb = if count == 1 { "is" } else { "es are" };
    let monitor = match platform {
        "win32" => "Task Manager",
        "darwin" => "Activity Monitor",
        _ => "your system monitor",
    };
    let pid_list = orphans
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    vec![finding(
        "processes.orphaned-cli",
        Severity::Info,
        "processes",
        format!("{count} {package_name} process{verb} left from a closed terminal"),
        "They keep running after their terminal closed and can hold files an update needs to replace.",
        &[&format!("End them in {monitor} (process {pid_list}).")],
    )]
}

// ---------------------------------------------------------------- git

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitFolderState {
    Ok,
    NotRepo,
    Dubious,
}

pub fn classify_git_folder(code: Option<i32>, stderr: &str) -> GitFolderState {
    if code == Some(0) {
        return GitFolderState::Ok;
    }
    let lower = stderr.to_lowercase();
    if lower.contains("dubious ownership") || lower.contains("safe.directory") {
        GitFolderState::Dubious
    } else if lower.contains("not a git repository") {
        GitFolderState::NotRepo
    } else {
        GitFolderState::Ok
    }
}

pub fn git_install_findings(platform: &str) -> Vec<Finding> {
    let version = run_command("git", &["--version"], 4_000);
    if version.missing || version.code != Some(0) {
        let step = if platform == "darwin" {
            "Run `xcode-select --install`, or install git from git-scm.com."
        } else {
            "Install git from git-scm.com (or your package manager), then restart Freebuff."
        };
        return vec![finding(
            "git.missing",
            Severity::Error,
            "git",
            "Git is not installed",
            "Freebuff uses git for changes, worktrees and pull requests.",
            &[step],
        )];
    }
    vec![finding(
        "git.ok",
        Severity::Ok,
        "git",
        "Git is installed",
        version.stdout.trim(),
        &[],
    )]
}

pub fn git_folder_state(dir: &Path) -> GitFolderState {
    let dir_text = dir.to_string_lossy().into_owned();
    let result = run_command("git", &["-C", &dir_text, "rev-parse", "--show-toplevel"], 4_000);
    classify_git_folder(result.code, &result.stderr)
}

pub fn git_findings(cwd: &Path, include_paths: bool, platform: &str) -> Vec<Finding> {
    let mut out = git_install_findings(platform);
    if git_folder_state(cwd) == GitFolderState::Dubious {
        let shown = redact_path(cwd, include_paths);
        out.push(finding(
            "git.dubious-ownership",
            Severity::Warning,
            "git",
            "Git refuses to work in this folder",
            format!(
                "{shown} is owned by another user account, so git stops with \"detected dubious ownership\". Changes, worktrees and diffs fail for this project."
            ),
            &[
                &format!("If this is your folder, run `git config --global --add safe.directory {shown}` (only for folders you own)."),
                "Otherwise, take ownership of the folder with your own account.",
            ],
        ));
    }
    out
}

// ---------------------------------------------------------------- disk, sync, temp

const LOW_DISK_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const CRITICAL_DISK_BYTES: u64 = 512 * 1024 * 1024;

fn format_gb(bytes: u64) -> String {
    let gib = bytes as f64 / (1024.0 * 1024.0 * 1024.0);
    if bytes < 10 * 1024 * 1024 * 1024 {
        format!("{gib:.1} GB")
    } else {
        format!("{gib:.0} GB")
    }
}

pub fn disk_finding_for_free(label: &str, shown: &str, free: Option<u64>) -> Finding {
    let Some(free) = free else {
        return finding(
            "disk.unknown",
            Severity::Info,
            "disk",
            format!("Could not read free space for {label}"),
            format!("The drive holding {shown} did not report its free space."),
            &[],
        );
    };
    let size = format_gb(free);
    if free < CRITICAL_DISK_BYTES {
        return finding(
            "disk.critical",
            Severity::Error,
            "disk",
            format!("Almost no disk space left ({size})"),
            format!(
                "The drive holding {label} has {size} free. Chats, worktrees and updates fail or are left half written when it fills."
            ),
            &[
                "Free up several gigabytes on this drive (empty the trash, remove old downloads or unused node_modules folders).",
                "Restart Freebuff.",
            ],
        );
    }
    if free < LOW_DISK_BYTES {
        return finding(
            "disk.low",
            Severity::Warning,
            "disk",
            format!("Disk space is low ({size})"),
            format!("The drive holding {label} has {size} free. Worktrees and dependency installs need room."),
            &["Free up a few gigabytes on this drive."],
        );
    }
    finding(
        "disk.ok",
        Severity::Ok,
        "disk",
        "Enough disk space",
        format!("{size} free on the drive holding {label}."),
        &[],
    )
}

#[cfg(unix)]
fn free_disk_bytes(dir: &Path) -> Option<u64> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let path = CString::new(dir.as_os_str().as_bytes()).ok()?;
    // SAFETY: statvfs writes into a zeroed buffer and the path is NUL-terminated.
    let mut stats: libc::statvfs = unsafe { std::mem::zeroed() };
    let code = unsafe { libc::statvfs(path.as_ptr(), &mut stats) };
    if code != 0 {
        return None;
    }
    let size = stats.f_bsize as u64;
    Some((stats.f_bavail as u64).saturating_mul(size))
}

pub fn disk_findings(config_dir: &Path, include_paths: bool) -> Vec<Finding> {
    let label = "the CLI's settings folder";
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let target = if config_dir.exists() {
        config_dir.to_path_buf()
    } else {
        home.unwrap_or_else(|| PathBuf::from("/"))
    };
    let shown = redact_path(&target, include_paths);
    #[cfg(unix)]
    let free = free_disk_bytes(&target);
    #[cfg(not(unix))]
    let free = None;
    vec![disk_finding_for_free(label, &shown, free)]
}

const SYNC_PROVIDERS: &[(&str, &str)] = &[
    (r"(?:^|[\\/])OneDrive(?: - [^\\/]+)?(?:[\\/]|$)", "OneDrive"),
    (r"(?:^|[\\/])Dropbox(?: \([^\\/]+\))?(?:[\\/]|$)", "Dropbox"),
    (r"(?:^|[\\/])(?:Google Drive|GoogleDrive-[^\\/]+|My Drive)(?:[\\/]|$)", "Google Drive"),
    (r"[\\/]Library[\\/]Mobile Documents[\\/]|(?:^|[\\/])iCloud ?Drive(?:[\\/]|$)", "iCloud Drive"),
    (r"(?:^|[\\/])Box(?: Sync)?(?:[\\/]|$)|[\\/]Library[\\/]CloudStorage[\\/]Box-", "Box"),
    (r"[\\/]Library[\\/]CloudStorage[\\/](?:OneDrive|Dropbox|GoogleDrive)", "a cloud storage provider"),
];

pub fn sync_provider_for(path: &str) -> Option<&'static str> {
    for (pattern, name) in SYNC_PROVIDERS {
        let regex = Regex::new(&format!("(?i){pattern}")).expect("sync provider pattern is valid");
        if regex.is_match(path) {
            return Some(name);
        }
    }
    None
}

pub fn config_location_findings(config_dir: &Path, include_paths: bool) -> Vec<Finding> {
    let path_text = config_dir.to_string_lossy();
    let Some(provider) = sync_provider_for(&path_text) else {
        return Vec::new();
    };
    let shown = redact_path(config_dir, include_paths);
    vec![finding(
        "state.synced-folder",
        Severity::Warning,
        "state",
        format!("The CLI's settings folder is inside {provider}"),
        format!("{provider} can lock or rewrite its files while the CLI uses them."),
        &[&format!("Exclude {shown} from {provider}.")],
    )]
}

fn temp_dir_path() -> PathBuf {
    std::env::var_os("TMPDIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}

pub fn temp_dir_finding(include_paths: bool) -> Finding {
    let dir = temp_dir_path();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let probe = dir.join(format!("freebuff-doctor-{}-{nanos}", std::process::id()));
    let writable = fs::create_dir(&probe).is_ok();
    if writable {
        let _ = fs::remove_dir_all(&probe);
        finding(
            "temp.ok",
            Severity::Ok,
            "system",
            "The temporary folder is writable",
            "Freebuff can create temporary files.",
            &[],
        )
    } else {
        let shown = redact_path(&dir, include_paths);
        finding(
            "temp.unwritable",
            Severity::Error,
            "system",
            "The temporary folder is not writable",
            format!(
                "Freebuff could not create a file in {shown}. Installs, downloads and tools that need scratch space fail."
            ),
            &[
                "Check that TMPDIR, TEMP or TMP points at a folder that exists and that you can write to.",
                "Free up disk space if the drive is full.",
            ],
        )
    }
}

// ---------------------------------------------------------------- architecture and memory

pub fn architecture_finding(platform: &str) -> Option<Finding> {
    let arch = std::env::consts::ARCH;
    let translated = if platform == "darwin" && arch == "x86_64" {
        let model = run_command("sysctl", &["-n", "machdep.cpu.brand_string"], 2_000).stdout;
        model.contains("Apple")
    } else {
        false
    };
    if translated {
        return Some(finding(
            "system.rosetta",
            Severity::Warning,
            "system",
            "Running the Intel build on an Apple silicon Mac",
            "This copy of Freebuff runs under Rosetta translation. It is slower, and tools it starts may not match your Mac.",
            &["Download Freebuff again from freebuff.com and choose the Apple silicon build."],
        ));
    }
    if platform == "win32" && arch == "x86" {
        return Some(finding(
            "system.32-bit",
            Severity::Error,
            "system",
            "A 32-bit runtime is in use",
            "Freebuff needs a 64-bit system and runtime.",
            &["Install the 64-bit version."],
        ));
    }
    None
}

fn parse_meminfo(text: &str) -> Option<(u64, u64)> {
    let mut total_kb = None;
    let mut free_kb = None;
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let key = parts.next()?;
        let value = parts.next().and_then(|value| value.parse::<u64>().ok());
        match key {
            "MemTotal:" => total_kb = value,
            "MemAvailable:" => free_kb = value,
            _ => {}
        }
    }
    Some((free_kb? * 1024, total_kb? * 1024))
}

pub fn memory_finding(free: u64, total: u64) -> Option<Finding> {
    if total > 0 && (free as f64 / total as f64) < 0.05 && free < 1024 * 1024 * 1024 {
        return Some(finding(
            "system.memory-low",
            Severity::Warning,
            "system",
            format!("Memory is almost full ({} free)", format_gb(free)),
            "With this little memory left, Freebuff and the tools it runs can be killed or freeze.",
            &["Close apps you are not using, then try again."],
        ));
    }
    None
}

pub fn current_memory_finding() -> Option<Finding> {
    let text = fs::read_to_string("/proc/meminfo").ok()?;
    let (free, total) = parse_meminfo(&text)?;
    memory_finding(free, total)
}

fn watcher_limit_finding_for(watches: u64) -> Option<Finding> {
    if watches < 65_536 {
        Some(finding(
            "system.inotify-low",
            Severity::Warning,
            "system",
            format!("The file-watch limit is low ({watches})"),
            "Linux limits how many folders one user can watch. Large projects exceed a low limit, and file changes then go unnoticed (or tools fail with ENOSPC).",
            &["Raise it: `echo fs.inotify.max_user_watches=524288 | sudo tee /etc/sysctl.d/60-freebuff.conf && sudo sysctl --system`."],
        ))
    } else {
        None
    }
}

pub fn watcher_limit_finding(platform: &str) -> Option<Finding> {
    if platform != "linux" {
        return None;
    }
    let text = fs::read_to_string("/proc/sys/fs/inotify/max_user_watches").ok()?;
    let watches = text.trim().parse::<u64>().ok()?;
    watcher_limit_finding_for(watches)
}

pub fn system_findings(
    config_dir: &Path,
    package_name: &str,
    cwd: &Path,
    include_paths: bool,
    platform: &str,
    get_env: &impl Fn(&str) -> Option<String>,
) -> Vec<Finding> {
    let mut out = Vec::new();
    out.extend(shadowing_findings(
        package_name,
        &commands_on_path(package_name, get_env),
        include_paths,
        platform,
    ));
    out.extend(node_findings(get_env, include_paths, platform));

    let (mut history, newest_log) = history_findings(config_dir, now_ms());
    out.append(&mut history);
    out.extend(log_findings(newest_log.as_deref()));
    out.extend(config_location_findings(config_dir, include_paths));
    out.extend(orphaned_process_finding(
        config_dir,
        package_name,
        platform,
    ));
    out.extend(git_findings(cwd, include_paths, platform));
    out.extend(disk_findings(config_dir, include_paths));
    out.push(temp_dir_finding(include_paths));
    out.extend(architecture_finding(platform));
    out.extend(current_memory_finding());
    out.extend(watcher_limit_finding(platform));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_on_path_counts_duplicates_and_ignores_missing_dirs() {
        let unique = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let base = std::env::temp_dir().join(format!("freebuff-path-test-{}-{unique}", std::process::id()));
        let first = base.join("a");
        let second = base.join("b");
        fs::create_dir_all(&first).unwrap();
        fs::create_dir_all(&second).unwrap();
        let binary = first.join("freebuff");
        fs::write(&binary, b"#!/bin/sh\n").unwrap();
        let path_value = format!(
            "{}:{}/:{}:{}",
            first.display(),
            first.display(),
            second.display(),
            base.join("missing").display()
        );
        let on_path = commands_on_path("freebuff", &|key| (key == "PATH").then(|| path_value.clone()));
        assert_eq!(on_path.found, vec![binary]);
        assert_eq!(on_path.repeated, 1);
        let _ = fs::remove_dir_all(&base);

        let two = OnPath {
            found: vec![
                PathBuf::from("/opt/a/freebuff"),
                PathBuf::from("/opt/b/freebuff"),
            ],
            repeated: 0,
        };
        let findings = shadowing_findings("freebuff", &two, false, "linux");
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].id, "install.shadowed");
    }

    #[test]
    fn log_scan_counts_each_signature_once_per_line() {
        let signatures = log_signatures();
        let pairs: Vec<(&str, Regex)> = signatures
            .iter()
            .map(|signature| (signature.id, signature.pattern.clone()))
            .collect();
        let text = "ENOSPC no space left on device\r\nENOTFOUND lookup\nall good\nSQLITE_CORRUPT and ENOTFOUND\n";
        let scans = scan_log_text(text, &pairs);
        let counts: HashMap<&str, usize> = scans
            .iter()
            .map(|(id, count)| (id.as_str(), *count))
            .collect();
        assert_eq!(counts.get("log.disk-full"), Some(&1));
        assert_eq!(counts.get("log.network-unreachable"), Some(&2));
        assert_eq!(counts.get("log.sqlite-corrupt"), Some(&1));
        assert_eq!(scans[0].0, "log.disk-full");
    }

    #[test]
    fn ps_rows_and_git_states_are_classified() {
        let rows = parse_ps_rows("  1   0 /sbin/init\n 42   1 /home/a/.config/manicode/freebuff\nbad\n");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].ppid, 1);
        assert_eq!(classify_git_folder(Some(128), "fatal: detected dubious ownership in repository"), GitFolderState::Dubious);
        assert_eq!(classify_git_folder(Some(128), "fatal: not a git repository"), GitFolderState::NotRepo);
        assert_eq!(classify_git_folder(Some(0), ""), GitFolderState::Ok);
    }

    #[test]
    fn sync_provider_and_system_thresholds() {
        assert_eq!(sync_provider_for("/home/a/OneDrive/projects"), Some("OneDrive"));
        assert_eq!(sync_provider_for("/home/a/Library/Mobile Documents/x"), Some("iCloud Drive"));
        assert_eq!(sync_provider_for("/home/a/projects"), None);
        assert!(memory_finding(512 * 1024 * 1024, 16 * 1024 * 1024 * 1024).is_some());
        assert!(memory_finding(2 * 1024 * 1024 * 1024, 16 * 1024 * 1024 * 1024).is_none());
        assert_eq!(watcher_limit_finding_for(8192).unwrap().id, "system.inotify-low");
        assert!(watcher_limit_finding_for(524_288).is_none());
        assert_eq!(disk_finding_for_free("x", "…/x", Some(100)).id, "disk.critical");
        assert_eq!(disk_finding_for_free("x", "…/x", Some(1024 * 1024 * 1024)).id, "disk.low");
        assert_eq!(disk_finding_for_free("x", "…/x", Some(8 * 1024 * 1024 * 1024)).id, "disk.ok");
        assert_eq!(disk_finding_for_free("x", "…/x", None).id, "disk.unknown");
        assert!(crash_is_recent(Some("not a date"), 1_000));
        assert!(crash_is_recent(Some("2026-12-30T00:00:00Z"), 1_000));
    }
}
