//! Compact terminal environment descriptor.
//!
//! Port of `cli/src/utils/client-environment.ts` and
//! `common/src/constants/freebuff-client-descriptor.ts`.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;

pub const FREEBUFF_CLIENT_ENV_HEADER: &str = "x-freebuff-env";
pub const FREEBUFF_CLIENT_ENV_METADATA_KEY: &str = "freebuff_client_env";
pub const FREEBUFF_INPUT_PROFILE_METADATA_KEY: &str = "freebuff_input_profile";
pub const FREEBUFF_CLIENT_DESCRIPTOR_VERSION: &str = "v1";

const TERMINAL_PROGRAMS: &[(&str, &str)] = &[
    ("apple_terminal", "apple_terminal"),
    ("iterm.app", "iterm"),
    ("iterm2", "iterm"),
    ("vscode", "vscode"),
    ("ghostty", "ghostty"),
    ("wezterm", "wezterm"),
    ("warpterminal", "warp"),
    ("hyper", "hyper"),
    ("tmux", "tmux"),
    ("zed", "zed"),
    ("tabby", "tabby"),
    ("rio", "rio"),
    ("mintty", "mintty"),
    ("jetbrains-jediterm", "jetbrains"),
    ("kitty", "kitty"),
    ("alacritty", "alacritty"),
];

const SHELLS: &[&str] = &[
    "sh", "bash", "zsh", "fish", "dash", "ksh", "mksh", "tcsh", "csh", "nu", "elvish",
    "xonsh", "pwsh", "powershell", "cmd", "login",
];
const TERMINALS: &[&str] = &[
    "terminal",
    "iterm2",
    "ghostty",
    "wezterm",
    "wezterm-gui",
    "alacritty",
    "kitty",
    "warp",
    "stable",
    "hyper",
    "tabby",
    "konsole",
    "gnome-terminal",
    "gnome-terminal-server",
    "gnome-terminal-",
    "xfce4-terminal",
    "mate-terminal",
    "lxterminal",
    "tilix",
    "terminator",
    "xterm",
    "urxvt",
    "rxvt",
    "st",
    "foot",
    "rio",
    "mintty",
    "windowsterminal",
    "openconsole",
    "conhost",
    "contour",
    "blackbox",
    "ptyxis",
    "ptyxis-agent",
];
const EDITORS: &[&str] = &[
    "code",
    "code-insiders",
    "cursor",
    "windsurf",
    "zed",
    "idea",
    "pycharm",
    "webstorm",
    "goland",
    "clion",
    "rider",
    "phpstorm",
    "rubymine",
    "datagrip",
    "fleet",
    "nvim",
    "vim",
    "emacs",
    "helix",
    "hx",
    "sublime_text",
];
const MULTIPLEXERS: &[&str] = &["tmux", "screen", "zellij", "byobu", "abduco"];

pub fn bucket_terminal_program(value: Option<&str>) -> &'static str {
    let Some(normalized) = value.map(|value| value.trim().to_lowercase()) else {
        return "none";
    };
    if normalized.is_empty() {
        return "none";
    }
    TERMINAL_PROGRAMS
        .iter()
        .find(|(name, _)| *name == normalized)
        .map(|(_, bucket)| *bucket)
        .unwrap_or("other")
}

pub fn bucket_process_name(raw_name: Option<&str>) -> &'static str {
    let Some(raw_name) = raw_name else {
        return "unknown";
    };
    let trimmed = raw_name.trim();
    let name = match trimmed.rfind('/') {
        Some(index) => &trimmed[index + 1..],
        None => trimmed,
    };
    let name = name.trim_start_matches('-');
    let lower = name
        .strip_suffix(".exe")
        .or_else(|| name.strip_suffix(".EXE"))
        .unwrap_or(name)
        .to_lowercase();
    if lower.is_empty() {
        return "unknown";
    }
    if SHELLS.contains(&lower.as_str()) {
        return "shell";
    }
    if MULTIPLEXERS.contains(&lower.as_str()) || lower.starts_with("tmux") {
        return "mux";
    }
    if lower == "sshd" || lower.starts_with("sshd-") {
        return "sshd";
    }
    if lower == "node" || lower == "nodejs" {
        return "node";
    }
    let python_like = lower.starts_with("python")
        && lower[6..].chars().all(|ch| ch.is_ascii_digit() || ch == '.');
    if python_like || lower == "pypy" || lower == "pypy3" {
        return "python";
    }
    if lower == "bun" {
        return "bun";
    }
    if TERMINALS.contains(&lower.as_str()) {
        return "terminal";
    }
    if EDITORS.contains(&lower.as_str()) {
        return "editor";
    }
    for prefix in ["code", "cursor", "windsurf", "zed", "electron"] {
        if lower == prefix
            || lower
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.starts_with(" helper"))
        {
            return "editor";
        }
    }
    "other"
}

#[derive(Debug, Clone, Default)]
pub struct ProcessInfo {
    pub ppid: Option<i64>,
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessAncestry {
    pub launcher: bool,
    pub parent: &'static str,
    pub grandparent: &'static str,
}

impl Default for ProcessAncestry {
    fn default() -> Self {
        Self {
            launcher: false,
            parent: "unknown",
            grandparent: "unknown",
        }
    }
}

pub fn read_process_info(pid: i64) -> Option<ProcessInfo> {
    if pid < 1 {
        return None;
    }
    if cfg!(target_os = "linux")
        && let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat"))
    {
        let open = stat.find('(')?;
        let close = stat.rfind(')')?;
        if close > open {
            let fields: Vec<&str> = stat[close + 2..].split(' ').collect();
            let ppid = fields
                .get(1)
                .and_then(|value| value.parse::<i64>().ok());
            return Some(ProcessInfo {
                ppid,
                name: Some(stat[open + 1..close].to_string()),
            });
        }
    }
    let output = Command::new("ps")
        .args(["-o", "ppid=,comm=", "-p", &pid.to_string()])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let line = text.lines().next()?.trim();
    let mut parts = line.splitn(2, char::is_whitespace);
    let ppid = parts.next()?.trim().parse::<i64>().ok()?;
    let name = parts.next()?.trim().to_string();
    if name.is_empty() {
        return None;
    }
    Some(ProcessInfo {
        ppid: Some(ppid),
        name: Some(name),
    })
}

pub fn lookup_process_ancestry(
    ppid: i64,
    launcher_pid: Option<&str>,
    platform: &str,
    read: &dyn Fn(i64) -> Option<ProcessInfo>,
) -> ProcessAncestry {
    if platform == "win32" {
        return ProcessAncestry {
            launcher: false,
            parent: "na",
            grandparent: "na",
        };
    }
    let launcher = launcher_pid.is_some_and(|pid| pid == ppid.to_string());
    let mut parent_pid = Some(ppid);
    if launcher {
        parent_pid = read(ppid).and_then(|info| info.ppid);
    }
    let Some(parent_pid) = parent_pid else {
        return ProcessAncestry {
            launcher,
            ..Default::default()
        };
    };
    let parent = read(parent_pid);
    let grandparent = parent
        .as_ref()
        .and_then(|info| info.ppid)
        .and_then(read);
    ProcessAncestry {
        launcher,
        parent: bucket_process_name(parent.as_ref().and_then(|info| info.name.as_deref())),
        grandparent: bucket_process_name(
            grandparent.as_ref().and_then(|info| info.name.as_deref()),
        ),
    }
}

pub fn bucket_proxy(value: Option<&str>) -> &'static str {
    let Some(raw) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return "none";
    };
    let with_scheme = if raw.contains("://") {
        raw.to_string()
    } else {
        format!("http://{raw}")
    };
    let Some(rest) = with_scheme.split("://").nth(1) else {
        return "remote";
    };
    let authority = rest.split('/').next().unwrap_or(rest);
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let host = if host_port.starts_with('[') {
        host_port
            .find(']')
            .map(|index| &host_port[..=index])
            .unwrap_or(host_port)
    } else {
        host_port.split(':').next().unwrap_or(host_port)
    };
    let lower = host.to_lowercase();
    let loopback = lower == "localhost"
        || lower == "0.0.0.0"
        || lower == "::1"
        || lower == "[::1]"
        || lower
            .strip_prefix("127.")
            .is_some_and(|rest| rest.split('.').count() == 3 && rest.split('.').all(|part| part.parse::<u8>().is_ok()));
    if loopback { "loopback" } else { "remote" }
}

pub fn cloud_ide_of(env: &BTreeMap<String, String>) -> &'static str {
    let value = |key: &str| env.get(key).map(|value| value.trim().to_lowercase());
    if value("CODESPACES").as_deref() == Some("true") {
        return "codespaces";
    }
    if env
        .get("GITPOD_WORKSPACE_ID")
        .is_some_and(|value| !value.trim().is_empty())
    {
        return "gitpod";
    }
    if value("CLOUD_SHELL").as_deref() == Some("true") {
        return "cloudshell";
    }
    if value("CODER").as_deref() == Some("true") {
        return "coder";
    }
    "none"
}

fn proxy_bucket_of(env: &BTreeMap<String, String>) -> &'static str {
    let buckets: Vec<&str> = [
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "all_proxy",
    ]
    .iter()
    .map(|key| bucket_proxy(env.get(*key).map(String::as_str)))
    .collect();
    if buckets.contains(&"loopback") {
        return "loopback";
    }
    if buckets.contains(&"remote") {
        return "remote";
    }
    "none"
}

fn valid_zone_name(zone: &str) -> bool {
    let mut segments = zone.split('/');
    let Some(first) = segments.next() else {
        return false;
    };
    if first.is_empty() || !first.chars().all(|ch| ch.is_ascii_alphabetic()) {
        return false;
    }
    let rest: Vec<&str> = segments.collect();
    if !(1..=2).contains(&rest.len()) {
        return false;
    }
    rest.iter().all(|segment| {
        !segment.is_empty()
            && segment
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '+' | '-'))
    })
}

pub fn zone_from_zoneinfo(value: Option<&str>) -> Option<String> {
    let raw = value?.trim();
    if raw.is_empty() {
        return None;
    }
    let zone = match raw.rfind("zoneinfo/") {
        Some(index) => &raw[index + "zoneinfo/".len()..],
        None => raw,
    };
    (valid_zone_name(zone) && zone.len() <= 64).then(|| zone.to_string())
}

pub fn read_system_time_zone() -> Option<String> {
    if cfg!(target_os = "windows") {
        return None;
    }
    if let Ok(target) = fs::read_link("/etc/localtime")
        && let Some(zone) = zone_from_zoneinfo(Some(&target.to_string_lossy()))
    {
        return Some(zone);
    }
    fs::read_to_string("/etc/timezone")
        .ok()
        .and_then(|text| zone_from_zoneinfo(Some(&text)))
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MachineFacts {
    pub dockerenv: bool,
    pub containerenv: bool,
    pub cgroup: Option<String>,
    pub dmi_vendor: Option<String>,
    pub dmi_product: Option<String>,
    pub proc_version: Option<String>,
}

fn read_text(path: &str) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|text| text.chars().take(4096).collect())
}

pub fn read_machine_facts(platform: &str) -> Option<MachineFacts> {
    if platform != "linux" {
        return None;
    }
    Some(MachineFacts {
        dockerenv: Path::new("/.dockerenv").exists(),
        containerenv: Path::new("/run/.containerenv").exists(),
        cgroup: read_text("/proc/1/cgroup"),
        dmi_vendor: read_text("/sys/class/dmi/id/sys_vendor"),
        dmi_product: read_text("/sys/class/dmi/id/product_name"),
        proc_version: read_text("/proc/version"),
    })
}

pub fn container_of(facts: Option<&MachineFacts>) -> &'static str {
    let Some(facts) = facts else {
        return "na";
    };
    let cgroup = facts.cgroup.as_deref().unwrap_or("").to_lowercase();
    if facts.containerenv || cgroup.contains("libpod") {
        return "podman";
    }
    if cgroup.contains("kubepods") {
        return "k8s";
    }
    if facts.dockerenv || cgroup.contains("docker") {
        return "docker";
    }
    if cgroup.contains("lxc") {
        return "lxc";
    }
    "none"
}

const VIRTUALIZATION_MARKERS: &[(&str, &str)] = &[
    ("amazon", "aws"),
    ("google", "gcp"),
    ("digitalocean", "digitalocean"),
    ("hetzner", "hetzner"),
    ("linode", "linode"),
    ("akamai", "linode"),
    ("vultr", "vultr"),
    ("ovh", "ovh"),
    ("oraclecloud", "oracle"),
    ("alibaba", "alibaba"),
    ("vmware", "vmware"),
    ("parallels", "parallels"),
    ("virtualbox", "vbox"),
    ("innotek", "vbox"),
    ("virtual machine", "hyperv"),
    ("xen", "xen"),
    ("qemu", "qemu"),
    ("bochs", "qemu"),
    ("openstack", "kvm"),
    ("kvm", "kvm"),
];

pub fn virtualization_of(facts: Option<&MachineFacts>) -> &'static str {
    let Some(facts) = facts else {
        return "na";
    };
    if facts.dmi_vendor.is_none() && facts.dmi_product.is_none() {
        return "unk";
    }
    let text = format!(
        "{} {}",
        facts.dmi_vendor.as_deref().unwrap_or(""),
        facts.dmi_product.as_deref().unwrap_or("")
    )
    .to_lowercase();
    for (marker, bucket) in VIRTUALIZATION_MARKERS {
        if text.contains(marker) {
            return bucket;
        }
    }
    "none"
}

pub fn is_wsl(env: &BTreeMap<String, String>, facts: Option<&MachineFacts>) -> bool {
    env.get("WSL_DISTRO_NAME").is_some_and(|value| !value.is_empty())
        || facts
            .and_then(|facts| facts.proc_version.as_deref())
            .is_some_and(|version| version.to_lowercase().contains("microsoft"))
}

#[derive(Debug, Clone, Default)]
pub struct ClientEnvironmentInputs {
    pub env: BTreeMap<String, String>,
    pub ci_env: BTreeMap<String, String>,
    pub stdin_is_tty: bool,
    pub stdout_is_tty: bool,
    pub columns: Option<u32>,
    pub rows: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalColorReply {
    Yes,
    No,
    Na,
}

fn flag(value: bool) -> &'static str {
    if value { "1" } else { "0" }
}

fn clamp_dimension(value: Option<u32>) -> u32 {
    value.map(|value| value.min(9999)).unwrap_or(0)
}

/// `machine`: outer `None` = not probed yet, `Some(None)` = not Linux,
/// `Some(Some(facts))` = Linux facts.
pub fn format_client_environment(
    inputs: &ClientEnvironmentInputs,
    ancestry: &ProcessAncestry,
    color_reply: TerminalColorReply,
    system_zone: Option<&str>,
    machine: Option<Option<&MachineFacts>>,
) -> String {
    let env = &inputs.env;
    let ci_env = &inputs.ci_env;
    let tz_override = env.contains_key("TZ");
    let ci = matches!(
        ci_env.get("CI").map(String::as_str),
        Some("true") | Some("1")
    ) || ci_env.get("GITHUB_ACTIONS").map(String::as_str) == Some("true");
    let env_flag = |key: &str| env.get(key).is_some_and(|value| !value.is_empty());
    let ssh = env_flag("SSH_TTY") || env_flag("SSH_CONNECTION");
    let osc = match color_reply {
        TerminalColorReply::Yes => "1",
        TerminalColorReply::No => "0",
        TerminalColorReply::Na => "na",
    };
    let tls = if env
        .get("NODE_TLS_REJECT_UNAUTHORIZED")
        .map(|value| value.trim() == "0")
        == Some(true)
    {
        "0"
    } else {
        "1"
    };
    let ca = flag(env.get("NODE_EXTRA_CA_CERTS").is_some_and(|value| !value.trim().is_empty()));
    let machine_outer = machine.as_ref();
    let (ctr, vm) = match machine_outer {
        None => ("unk", "unk"),
        Some(None) => ("na", "na"),
        Some(Some(facts)) => (container_of(Some(facts)), virtualization_of(Some(facts))),
    };
    let wsl = is_wsl(env, machine.flatten());
    let mut fields: Vec<(&str, String)> = vec![
        ("in", flag(inputs.stdin_is_tty).to_string()),
        ("out", flag(inputs.stdout_is_tty).to_string()),
        (
            "tp",
            bucket_terminal_program(env.get("TERM_PROGRAM").map(String::as_str)).to_string(),
        ),
        ("term", flag(env_flag("TERM")).to_string()),
        ("ct", flag(env_flag("COLORTERM")).to_string()),
        (
            "sz",
            format!(
                "{}x{}",
                clamp_dimension(inputs.columns),
                clamp_dimension(inputs.rows)
            ),
        ),
        ("ci", flag(ci).to_string()),
        ("ssh", flag(ssh).to_string()),
        ("l", flag(ancestry.launcher).to_string()),
        ("p", ancestry.parent.to_string()),
        ("g", ancestry.grandparent.to_string()),
        ("osc", osc.to_string()),
        ("tzo", flag(tz_override).to_string()),
        ("px", proxy_bucket_of(env).to_string()),
        ("tls", tls.to_string()),
        ("ca", ca.to_string()),
        ("cde", cloud_ide_of(env).to_string()),
        ("ctr", ctr.to_string()),
        ("vm", vm.to_string()),
        ("wsl", flag(wsl).to_string()),
    ];
    if tz_override
        && let Some(zone) = zone_from_zoneinfo(system_zone)
    {
        fields.push(("stz", zone));
    }
    let joined = fields
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join(";");
    format!("{FREEBUFF_CLIENT_DESCRIPTOR_VERSION};{joined}")
}

/// Descriptor from the current process environment.
pub fn get_client_environment_descriptor() -> String {
    let env: BTreeMap<String, String> = std::env::vars().collect();
    let ci_env = env.clone();
    let platform = if cfg!(target_os = "macos") {
        "darwin"
    } else if cfg!(target_os = "windows") {
        "win32"
    } else {
        "linux"
    };
    let launcher_pid = env.get("CODEBUFF_LAUNCHER_PID").cloned();
    let ppid = std::os::unix::process::parent_id() as i64;
    let ancestry = lookup_process_ancestry(
        ppid,
        launcher_pid.as_deref(),
        platform,
        &read_process_info,
    );
    let machine = read_machine_facts(platform);
    let system_zone = if env.contains_key("TZ") {
        read_system_time_zone()
    } else {
        None
    };
    let inputs = ClientEnvironmentInputs {
        stdin_is_tty: std::io::IsTerminal::is_terminal(&std::io::stdin()),
        stdout_is_tty: std::io::IsTerminal::is_terminal(&std::io::stdout()),
        columns: None,
        rows: None,
        env,
        ci_env,
    };
    format_client_environment(
        &inputs,
        &ancestry,
        TerminalColorReply::Na,
        system_zone.as_deref(),
        Some(machine.as_ref()),
    )
}

pub fn client_environment_headers() -> BTreeMap<String, String> {
    let mut headers = BTreeMap::new();
    headers.insert(
        FREEBUFF_CLIENT_ENV_HEADER.to_string(),
        get_client_environment_descriptor(),
    );
    headers
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buckets() {
        assert_eq!(bucket_terminal_program(Some("iTerm.app")), "iterm");
        assert_eq!(bucket_terminal_program(None), "none");
        assert_eq!(bucket_terminal_program(Some("weird")), "other");
        assert_eq!(bucket_process_name(Some("-zsh")), "shell");
        assert_eq!(bucket_process_name(Some("Code Helper (Plugin)")), "editor");
        assert_eq!(bucket_process_name(Some("/usr/bin/python3.12")), "python");
        assert_eq!(bucket_process_name(None), "unknown");
        assert_eq!(bucket_proxy(Some("http://127.0.0.1:8080")), "loopback");
        assert_eq!(bucket_proxy(Some("http://localhost:3128")), "loopback");
        assert_eq!(bucket_proxy(None), "none");
    }

    #[test]
    fn descriptor_fields() {
        let mut env = BTreeMap::new();
        env.insert("TERM".into(), "xterm".into());
        env.insert("TERM_PROGRAM".into(), "ghostty".into());
        let inputs = ClientEnvironmentInputs {
            env,
            ci_env: BTreeMap::new(),
            stdin_is_tty: true,
            stdout_is_tty: false,
            columns: Some(120),
            rows: Some(40),
        };
        let ancestry = ProcessAncestry {
            launcher: false,
            parent: "shell",
            grandparent: "terminal",
        };
        let machine = MachineFacts {
            cgroup: Some("docker".into()),
            ..Default::default()
        };
        let text = format_client_environment(
            &inputs,
            &ancestry,
            TerminalColorReply::Yes,
            None,
            Some(Some(&machine)),
        );
        assert!(text.starts_with("v1;in=1;out=0;tp=ghostty;term=1;ct=0;sz=120x40;ci=0;ssh=0;l=0;p=shell;g=terminal;osc=1;tzo=0;px=none;tls=1;ca=0;cde=none;ctr=docker;vm=unk;wsl=0"));
    }

    #[test]
    fn zone_and_ancestry() {
        assert_eq!(
            zone_from_zoneinfo(Some("/var/db/timezone/zoneinfo/Asia/Kolkata")).as_deref(),
            Some("Asia/Kolkata")
        );
        assert_eq!(zone_from_zoneinfo(Some("not a zone")), None);
        let reader = |pid: i64| match pid {
            10 => Some(ProcessInfo {
                ppid: Some(20),
                name: Some("bash".into()),
            }),
            20 => Some(ProcessInfo {
                ppid: Some(30),
                name: Some("ghostty".into()),
            }),
            _ => None,
        };
        let ancestry = lookup_process_ancestry(10, Some("10"), "linux", &reader);
        assert!(ancestry.launcher);
        assert_eq!(ancestry.parent, "unknown");
        let ancestry = lookup_process_ancestry(10, None, "linux", &reader);
        assert_eq!(ancestry.parent, "shell");
        assert_eq!(ancestry.grandparent, "terminal");
    }
}
