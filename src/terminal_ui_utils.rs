//! Shell detection, input modes, keypad mapping, path completion, browser and
//! editor opening, and directory browsing.
//!
//! Port of `cli/src/utils/detect-shell.ts`, `input-modes.ts`,
//! `keypad-keys.ts`, `path-completion.ts`, `open-url.ts`, `open-file.ts`, and
//! `directory-browser.ts`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputModeConfig {
    pub icon: Option<String>,
    pub label: Option<String>,
    pub color: &'static str,
    pub placeholder: &'static str,
    pub width_adjustment: u32,
    pub disable_slash_suggestions: bool,
}

pub fn input_mode_config(mode: &str) -> Option<InputModeConfig> {
    let (color, label, placeholder, width, disable) = match mode {
        "default" => ("foreground", None, "enter a coding task or / for commands", 0, false),
        "bash" => ("info", Some("!"), "enter bash command...", 4, true),
        "homeDir" => ("warning", None, "enter a coding task or / for commands", 0, false),
        "interview" => (
            "info",
            Some("Interview"),
            "describe a feature/bug or other request to be fleshed out...",
            12,
            true,
        ),
        "skill" => (
            "info",
            Some("Skill"),
            "add instructions for this skill, or press Enter to run it as-is...",
            8,
            true,
        ),
        "plan" => (
            "info",
            Some("Plan"),
            "describe what you want to plan...",
            7,
            true,
        ),
        "review" => (
            "info",
            Some("Review"),
            "describe what to review...",
            9,
            true,
        ),
        "help" => ("info", None, "enter a coding task or / for commands", 0, false),
        _ => return None,
    };
    Some(InputModeConfig {
        icon: None,
        label: label.map(str::to_string),
        color,
        placeholder,
        width_adjustment: width,
        disable_slash_suggestions: disable,
    })
}

pub fn is_keypad_enter(name: Option<&str>, sequence: Option<&str>) -> bool {
    name == Some("kpenter") || sequence == Some("\u{1b}OM")
}

pub fn get_keypad_printable_sequence(name: Option<&str>, sequence: Option<&str>) -> Option<String> {
    if let Some(name) = name {
        if name.len() == 3
            && name.starts_with("kp")
            && name.as_bytes()[2].is_ascii_digit()
        {
            return Some(name[2..].to_string());
        }
        let operator = match name {
            "kpdecimal" => Some("."),
            "kpdivide" => Some("/"),
            "kpmultiply" => Some("*"),
            "kpminus" => Some("-"),
            "kpplus" => Some("+"),
            "kpequal" => Some("="),
            "kpseparator" => Some(","),
            _ => None,
        };
        if let Some(operator) = operator {
            return Some(operator.to_string());
        }
    }
    let sequence = sequence?;
    if !sequence.starts_with("\u{1b}O") || sequence.chars().count() != 3 {
        return None;
    }
    let application_key = sequence.chars().nth(2)?;
    if let Some(index) = "pqrstuvwxy".find(application_key) {
        return Some(index.to_string());
    }
    Some(
        match application_key {
            'n' => ".",
            'o' => "/",
            'j' => "*",
            'm' => "-",
            'k' => "+",
            'X' => "=",
            'l' => ",",
            _ => return None,
        }
        .to_string(),
    )
}

fn normalize_shell(candidate: &str) -> Option<String> {
    let trimmed = candidate.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_lowercase();
    let last = lower.rsplit(['/', '\\']).next().unwrap_or(&lower);
    let base = last.strip_suffix(".exe").unwrap_or(last);
    let alias = match base {
        "bash" => Some("bash"),
        "zsh" => Some("zsh"),
        "fish" => Some("fish"),
        "cmd" => Some("cmd.exe"),
        "cmd.exe" => Some("cmd.exe"),
        "pwsh" => Some("powershell"),
        "powershell" => Some("powershell"),
        "powershell.exe" => Some("powershell"),
        _ => None,
    };
    if let Some(alias) = alias {
        return Some(alias.to_string());
    }
    if base.ends_with("sh") {
        return Some(base.to_string());
    }
    None
}

/// Detect the shell from `SHELL`, then from the parent process name.
pub fn detect_shell(env: &BTreeMap<String, String>) -> String {
    if let Some(shell) = env.get("SHELL").and_then(|value| normalize_shell(value)) {
        return shell;
    }
    let parent = std::os::unix::process::parent_id();
    let output = Command::new("ps")
        .args(["-p", &parent.to_string(), "-o", "comm="])
        .output();
    if let Ok(output) = output {
        let text = String::from_utf8_lossy(&output.stdout);
        if let Some(shell) = normalize_shell(&text) {
            return shell;
        }
    }
    "unknown".to_string()
}

/// Tab completion for directories. Returns the completion or `None`.
pub fn get_path_completion(input_path: &str, home_dir: &Path) -> Option<String> {
    if input_path.is_empty() {
        return None;
    }
    let using_home = input_path.starts_with('~');
    let expanded = if using_home {
        let rest = input_path[1..].trim_start_matches('/');
        home_dir.join(rest)
    } else {
        PathBuf::from(input_path)
    };
    let expanded_text = expanded.to_string_lossy().to_string();
    let (parent_dir, partial) = if expanded_text.ends_with(std::path::MAIN_SEPARATOR) {
        (PathBuf::from(&expanded_text), String::new())
    } else {
        let parent = expanded
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let partial = expanded
            .file_name()
            .map(|name| name.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        (parent, partial)
    };
    let metadata = std::fs::metadata(&parent_dir).ok()?;
    if !metadata.is_dir() {
        return None;
    }
    let mut matches: Vec<String> = Vec::new();
    for entry in std::fs::read_dir(&parent_dir).ok()?.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name.starts_with('.') && !partial.starts_with('.') {
            continue;
        }
        let Ok(metadata) = std::fs::metadata(entry.path()) else {
            continue;
        };
        if !metadata.is_dir() {
            continue;
        }
        if name.to_lowercase().starts_with(&partial) {
            matches.push(name);
        }
    }
    if matches.is_empty() {
        return None;
    }
    let to_display = |completed: PathBuf| -> String {
        let mut text = completed.to_string_lossy().to_string();
        if using_home {
            let home = home_dir.to_string_lossy().to_string();
            if let Some(rest) = text.strip_prefix(&home) {
                text = format!("~{rest}");
            }
        }
        text
    };
    if matches.len() == 1 {
        let completed = parent_dir.join(&matches[0]);
        let mut text = to_display(completed);
        if !text.ends_with(std::path::MAIN_SEPARATOR) {
            text.push(std::path::MAIN_SEPARATOR);
        }
        return Some(text);
    }
    matches.sort();
    let first: Vec<char> = matches[0].to_lowercase().chars().collect();
    let last: Vec<char> = matches
        .last()
        .unwrap()
        .to_lowercase()
        .chars()
        .collect();
    let partial_chars: Vec<char> = partial.chars().collect();
    let mut common = partial_chars.len();
    while common < first.len() && common < last.len() && first[common] == last[common] {
        common += 1;
    }
    if common > partial_chars.len() {
        let prefix: String = matches[0].chars().take(common).collect();
        return Some(to_display(parent_dir.join(prefix)));
    }
    None
}

pub fn is_openable_web_url(url: &str) -> bool {
    if url.is_empty() || url.chars().count() > 8192 {
        return false;
    }
    if url
        .chars()
        .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return false;
    }
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    matches!(parsed.scheme(), "http" | "https")
}

/// Safely open an http(s) URL in the default browser. Returns false when
/// skipped (headless Linux, invalid URL, or spawn failure).
pub fn safe_open_url(url: &str, env: &BTreeMap<String, String>) -> bool {
    if !is_openable_web_url(url) {
        return false;
    }
    let platform = std::env::consts::OS;
    let wsl = env
        .get("WSL_DISTRO_NAME")
        .is_some_and(|value| !value.is_empty())
        || Path::new("/proc/version").exists()
            && std::fs::read_to_string("/proc/version")
                .map(|text| text.to_lowercase().contains("microsoft"))
                .unwrap_or(false);
    if wsl {
        let candidates = ["/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe"];
        if !candidates.iter().any(|path| Path::new(path).exists()) {
            return false;
        }
        return Command::new(candidates[0])
            .args([
                "-NoProfile",
                "-Command",
                &format!("Start-Process '{url}'"),
            ])
            .status()
            .is_ok();
    }
    if platform == "linux"
        && !env.contains_key("DISPLAY")
        && !env.contains_key("WAYLAND_DISPLAY")
    {
        return false;
    }
    let (program, args): (&str, Vec<&str>) = match platform {
        "macos" => ("open", vec![url]),
        "linux" => ("xdg-open", vec![url]),
        _ => return false,
    };
    Command::new(program)
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

fn escape_for_shell(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn replace_file_placeholder(command: &str, file_path: &str) -> Option<String> {
    let mut out = String::new();
    let bytes = command.as_bytes();
    let mut i = 0usize;
    let mut replaced = false;
    while i < bytes.len() {
        let ch = bytes[i] as char;
        if matches!(ch, '"' | '\'') {
            let quote = ch;
            if command[i + 1..].starts_with("%f") || command[i + 1..].starts_with("{file}") {
                let rest = &command[i + 1..];
                let placeholder_len = if rest.starts_with("%f") { 2 } else { 6 };
                if rest[placeholder_len..].starts_with(quote) {
                    out.push_str(file_path);
                    i += 1 + placeholder_len + 1;
                    replaced = true;
                    continue;
                }
            }
        }
        if command[i..].starts_with("%f") || command[i..].starts_with("{file}") {
            out.push_str(file_path);
            i += if command[i..].starts_with("%f") { 2 } else { 6 };
            replaced = true;
            continue;
        }
        out.push(ch);
        i += 1;
    }
    replaced.then_some(out)
}

/// Candidate editor commands for a file, most specific first.
pub fn build_editor_commands(file_path: &str, env: &BTreeMap<String, String>) -> Vec<String> {
    let mut commands: Vec<String> = Vec::new();
    let shell_path = escape_for_shell(file_path);
    for key in [
        "CODEBUFF_CLI_EDITOR",
        "CODEBUFF_EDITOR",
        "VISUAL",
        "EDITOR",
    ] {
        let Some(value) = env.get(key).filter(|value| !value.is_empty()) else {
            continue;
        };
        let with_file = replace_file_placeholder(value, &shell_path)
            .unwrap_or_else(|| format!("{value} {shell_path}"));
        commands.push(with_file);
    }
    let term_program = env
        .get("TERM_PROGRAM")
        .map(|value| value.to_lowercase())
        .unwrap_or_default();
    let candidates: [(&str, bool); 5] = [
        (
            "code --goto",
            term_program.contains("vscode")
                || env.contains_key("VSCODE_GIT_IPC_HANDLE")
                || env.contains_key("VSCODE_PID"),
        ),
        (
            "cursor --goto",
            term_program.contains("cursor")
                || env.contains_key("CURSOR_PORT")
                || env.contains_key("CURSOR"),
        ),
        (
            "zed --add",
            term_program.contains("zed") || env.contains_key("ZED_NODE_ENV"),
        ),
        ("subl", term_program.contains("sublime")),
        ("atom", term_program.contains("atom")),
    ];
    for (command, detect) in candidates {
        if detect {
            commands.push(format!("{command} {shell_path}"));
        }
    }
    if std::env::consts::OS == "macos" {
        commands.push(format!("open {shell_path}"));
    } else {
        commands.push(format!("xdg-open {shell_path}"));
    }
    let mut seen = std::collections::BTreeSet::new();
    commands
        .into_iter()
        .filter(|command| seen.insert(command.clone()))
        .collect()
}

pub fn open_file_at_path(file_path: &str, env: &BTreeMap<String, String>) -> bool {
    for command in build_editor_commands(file_path, env) {
        let status = Command::new("sh")
            .arg("-c")
            .arg(&command)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        if let Ok(status) = status
            && status.success()
        {
            return true;
        }
    }
    false
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectoryEntry {
    pub name: String,
    pub path: String,
    pub is_parent: bool,
    pub is_git_repo: bool,
}

pub fn has_git_directory(dir_path: &Path) -> bool {
    std::fs::metadata(dir_path.join(".git"))
        .map(|metadata| metadata.is_dir())
        .unwrap_or(false)
}

/// Directory entries with a parent option and hidden directories skipped.
pub fn get_directories(dir_path: &Path) -> Vec<DirectoryEntry> {
    let mut entries = Vec::new();
    if let Some(parent) = dir_path.parent()
        && parent != dir_path
    {
        entries.push(DirectoryEntry {
            name: "..".to_string(),
            path: parent.to_string_lossy().to_string(),
            is_parent: true,
            is_git_repo: false,
        });
    }
    if let Ok(read_dir) = std::fs::read_dir(dir_path) {
        let mut children = Vec::new();
        for entry in read_dir.flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            let full_path = entry.path();
            let Ok(metadata) = std::fs::metadata(&full_path) else {
                continue;
            };
            if !metadata.is_dir() {
                continue;
            }
            children.push(DirectoryEntry {
                name: name.clone(),
                path: full_path.to_string_lossy().to_string(),
                is_parent: false,
                is_git_repo: has_git_directory(&full_path),
            });
        }
        children.sort_by_key(|a| a.name.to_lowercase());
        entries.extend(children);
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_and_keypad() {
        let bash = input_mode_config("bash").unwrap();
        assert_eq!(bash.label.as_deref(), Some("!"));
        assert!(bash.disable_slash_suggestions);
        assert_eq!(input_mode_config("unknown"), None);
        assert!(is_keypad_enter(Some("kpenter"), None));
        assert_eq!(
            get_keypad_printable_sequence(Some("kp7"), None).as_deref(),
            Some("7")
        );
        assert_eq!(
            get_keypad_printable_sequence(None, Some("\u{1b}Op")).as_deref(),
            Some("0")
        );
    }

    #[test]
    fn url_and_completion() {
        assert!(is_openable_web_url("https://freebuff.com/plans"));
        assert!(!is_openable_web_url("file:///etc/passwd"));
        assert!(!is_openable_web_url("https://example.com/a b"));
        let dir = std::env::temp_dir().join(format!(
            "rs-freebuff-path-completion-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("alpha")).unwrap();
        std::fs::create_dir_all(dir.join(".hidden")).unwrap();
        let input = format!("{}/al", dir.to_string_lossy());
        let completed = get_path_completion(&input, &dir).unwrap();
        assert!(completed.ends_with("alpha/"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn editor_commands_use_placeholders() {
        let env = BTreeMap::from([("EDITOR".to_string(), "vim {file}".to_string())]);
        let commands = build_editor_commands("/tmp/a b.txt", &env);
        assert_eq!(commands[0], "vim '/tmp/a b.txt'");
        assert!(commands.iter().any(|c| c.starts_with("xdg-open '")));
    }
}
