//! `freebuff doctor`: read-only local diagnostics ported from the CLI's
//! `doctor` modules.

use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use regex::Regex;
use serde::Serialize;
use serde_json::Value;

use crate::config::Config;
use crate::download::ClientConfig;
use crate::release::fetch_registry_release;
use crate::version::compare_versions;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
    Info,
    Ok,
}

impl Severity {
    fn label(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Info => "info",
            Self::Ok => "ok",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Finding {
    pub id: String,
    pub severity: Severity,
    pub area: String,
    pub title: String,
    pub detail: String,
    pub steps: Vec<String>,
}

pub(crate) fn finding(
    id: &str,
    severity: Severity,
    area: &str,
    title: impl Into<String>,
    detail: impl Into<String>,
    steps: &[&str],
) -> Finding {
    Finding {
        id: id.to_string(),
        severity,
        area: area.to_string(),
        title: title.into(),
        detail: detail.into(),
        steps: steps.iter().map(|step| (*step).to_string()).collect(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DoctorFormat {
    Text,
    Markdown,
    Json,
    Ask,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoctorOptions {
    pub include_paths: bool,
    pub format: DoctorFormat,
    pub verbose: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DoctorArgs {
    Help,
    Options(DoctorOptions),
}

pub fn parse_doctor_args(args: &[String]) -> DoctorArgs {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        return DoctorArgs::Help;
    }
    let has = |flag: &str| args.iter().any(|arg| arg == flag);
    let format = if has("--json") {
        DoctorFormat::Json
    } else if has("--ask") {
        DoctorFormat::Ask
    } else if has("--markdown") {
        DoctorFormat::Markdown
    } else {
        DoctorFormat::Text
    };
    DoctorArgs::Options(DoctorOptions {
        include_paths: has("--full-paths"),
        format,
        verbose: has("--verbose"),
    })
}

pub fn doctor_help(command: &str) -> String {
    format!(
        "Usage: {command} doctor [options]\n\n\
Checks this computer for the problems that most often break {command}: how it is installed,\n\
your sign-in, the network, TLS interception, your clock, disk, git and more. Read-only, and\n\
nothing is sent anywhere.\n\n\
Options:\n  \
--markdown     Print the report as Markdown, to paste into a support request or Discord\n  \
--ask          Print a message to paste into {command} so it explains and fixes what it found\n  \
--json         Print the report as JSON\n  \
--full-paths   Include full folder paths (redacted to the last folder by default)\n  \
--verbose      Also list the checks that passed\n"
    )
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DoctorReportOptions {
    pub include_paths: bool,
    pub verbose: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DoctorReport {
    pub version: u32,
    pub product: &'static str,
    pub app_version: String,
    pub platform: String,
    pub arch: String,
    pub options: DoctorReportOptions,
    pub findings: Vec<Finding>,
}

pub(crate) fn redact_path(path: &Path, include_paths: bool) -> String {
    if include_paths {
        return path.display().to_string();
    }
    match path.file_name() {
        Some(name) => format!("…/{}", name.to_string_lossy()),
        None => "…".to_string(),
    }
}

pub fn install_findings(
    version: &str,
    latest: Option<&str>,
    launcher_version: Option<&str>,
    package_name: &str,
) -> Vec<Finding> {
    let mut out = Vec::new();
    if version == "dev" {
        return out;
    }
    if let Some(latest) = latest
        && compare_versions(latest, version) > 0
    {
        out.push(finding(
            "install.outdated",
            Severity::Warning,
            "install",
            format!("{package_name} {latest} is available (you have {version})"),
            "Many problems are already fixed in the current version.",
            &[
                &format!(
                    "Quit {package_name} and start it again: the launcher installs the update when it starts."
                ),
                &format!("If it stays on {version}, install {package_name}@{latest} again."),
            ],
        ));
    } else if latest.is_some() {
        out.push(finding(
            "install.current",
            Severity::Ok,
            "install",
            format!("{package_name} is up to date"),
            format!("Version {version}."),
            &[],
        ));
    }
    if let Some(launcher) = launcher_version
        && let Some(latest) = latest
        && compare_versions(latest, launcher) > 0
        && compare_versions(version, launcher) > 0
    {
        out.push(finding(
            "install.old-launcher",
            Severity::Info,
            "install",
            "The launcher is older than the app it starts",
            format!(
                "The launcher ({launcher}) never updates itself. Newer launchers recover from more update failures."
            ),
            &["Install the latest launcher."],
        ));
    }
    out
}

/// The binary the launcher downloads into the config folder: present,
/// non-empty, and runnable.
pub fn binary_findings(config: &Config, platform: &str, include_paths: bool) -> Vec<Finding> {
    let Ok(metadata) = fs::metadata(&config.binary_path) else {
        return Vec::new();
    };
    let shown = redact_path(&config.binary_path, include_paths);
    if metadata.len() == 0 {
        return vec![finding(
            "install.binary-empty",
            Severity::Error,
            "install",
            "The downloaded app is empty",
            format!("{shown} has no content, usually from a download that was cut off."),
            &["Delete that file and start the CLI again; the launcher downloads it again."],
        )];
    }
    #[cfg(unix)]
    if platform != "win32" {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 {
            return vec![finding(
                "install.binary-not-executable",
                Severity::Error,
                "install",
                "The downloaded app cannot be run",
                format!("{shown} is not marked as executable."),
                &[&format!("Run `chmod +x {shown}`, or delete it and start the CLI again.")],
            )];
        }
    }
    Vec::new()
}

/// The credentials file's shape and permissions. The token itself is never
/// read into a finding.
pub fn auth_findings(
    config_dir: &Path,
    platform: &str,
    include_paths: bool,
    command: &str,
) -> Vec<Finding> {
    let file = config_dir.join("credentials.json");
    let shown = redact_path(&file, include_paths);
    let text = match fs::read_to_string(&file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return vec![finding(
                "auth.signed-out",
                Severity::Info,
                "auth",
                "Not signed in",
                "There is no saved sign-in on this computer.",
                &[&format!("Run `{command} login`.")],
            )];
        }
        Err(_) => {
            return vec![finding(
                "auth.unreadable",
                Severity::Error,
                "auth",
                "The saved sign-in cannot be read",
                format!("{shown} exists but could not be opened."),
                &["Check that your user owns the file, or delete it and sign in again."],
            )];
        }
    };

    let parsed: Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(_) => {
            return vec![finding(
                "auth.corrupt",
                Severity::Error,
                "auth",
                "The saved sign-in is damaged",
                format!("{shown} is not valid JSON, so every request runs signed out."),
                &[&format!("Delete it and run `{command} login`.")],
            )];
        }
    };

    let profiles: Vec<&Value> = parsed
        .as_object()
        .map(|object| object.values().collect())
        .unwrap_or_default();
    let usable = profiles.iter().any(|profile| {
        profile.as_object().is_some_and(|object| {
            object.get("authToken").is_some_and(Value::is_string)
                || object.get("tokenStore").is_some_and(|store| store == "keychain")
        })
    });

    let mut out = if usable {
        vec![finding(
            "auth.ok",
            Severity::Ok,
            "auth",
            "A sign-in is saved",
            "The saved sign-in file reads cleanly.",
            &[],
        )]
    } else {
        vec![finding(
            "auth.empty",
            Severity::Warning,
            "auth",
            "The saved sign-in has no account in it",
            "The file exists but holds no usable sign-in.",
            &[&format!("Run `{command} login`.")],
        )]
    };

    #[cfg(unix)]
    if platform != "win32" {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(metadata) = fs::metadata(&file)
            && metadata.permissions().mode() & 0o077 != 0
        {
            out.push(finding(
                "auth.permissions",
                Severity::Warning,
                "auth",
                "Other users on this computer can read your sign-in",
                format!("{shown} is readable beyond your own account."),
                &[&format!("Run `chmod 600 {shown}`.")],
            ));
        }
    }

    out
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

/// Superseded engine copies, interrupted downloads, and download folders whose
/// process is gone.
pub fn leftover_findings(
    config_dir: &Path,
    now: u64,
    is_alive: impl Fn(u32) -> bool,
) -> Vec<Finding> {
    let Ok(entries) = fs::read_dir(config_dir) else {
        return Vec::new();
    };

    let old_copy = Regex::new(r"\.old\.\d+(?:\.\d+)?$").expect("old copy pattern is valid");
    let partial = Regex::new(r"\.(?:part|crdownload)$").expect("partial pattern is valid");
    let pid_dir = Regex::new(r"^\.download-temp-(\d+)$").expect("pid dir pattern is valid");

    let mut old_copies = 0u64;
    let mut partials = 0u64;
    let mut bytes = 0u64;
    let mut stale = 0u64;

    for entry in entries.filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if old_copy.is_match(&name) {
            old_copies += 1;
            bytes += metadata.len();
        } else if partial.is_match(&name) {
            let modified = metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|duration| duration.as_millis() as u64)
                .unwrap_or(now);
            if now.saturating_sub(modified) > 60 * 60 * 1000 {
                partials += 1;
                bytes += metadata.len();
            }
        } else if let Some(captures) = pid_dir.captures(&name)
            && metadata.is_dir()
            && let Some(pid) = captures.get(1).and_then(|value| value.as_str().parse::<u32>().ok())
            && !is_alive(pid)
        {
            stale += 1;
        }
    }

    let mut out = Vec::new();
    if old_copies > 0 || partials > 0 {
        let mb = bytes.div_ceil(1024 * 1024).max(1);
        out.push(finding(
            "install.leftover-copies",
            Severity::Info,
            "install",
            format!("Old app copies and unfinished downloads use {mb} MB"),
            "Replaced copies and unfinished downloads are left in the CLI's folder from earlier updates.",
            &["Quit every running copy of the CLI, then delete the files ending in `.old.<number>` or `.part` in its config folder."],
        ));
    }
    if stale > 0 {
        out.push(finding(
            "install.stale-download",
            Severity::Info,
            "install",
            format!("{stale} download folder(s) from a process that is gone"),
            "An update download was interrupted and its folder was left behind. The next update starts over.",
            &["Delete the `.download-temp-<number>` folders in the CLI's config folder."],
        ));
    }
    out
}

pub fn is_pid_alive(pid: u32) -> bool {
    if cfg!(target_os = "linux") {
        Path::new("/proc").join(pid.to_string()).exists()
    } else {
        true
    }
}

pub async fn latest_published_version<E: Fn(&str) -> Option<String>>(
    package_name: &str,
    client: &ClientConfig,
    get_env: &E,
) -> Option<String> {
    fetch_registry_release(package_name, "latest", client, get_env)
        .await
        .map(|release| release.version)
}

/// Run all local doctor checks and collect the findings.
pub async fn build_report<E: Fn(&str) -> Option<String>>(
    config: &Config,
    platform: &str,
    version: &str,
    launcher_version: Option<&str>,
    options: &DoctorOptions,
    client: &ClientConfig,
    get_env: &E,
) -> DoctorReport {
    let latest = latest_published_version(&config.package_name, client, get_env).await;

    let mut findings = install_findings(
        version,
        latest.as_deref(),
        launcher_version,
        &config.package_name,
    );
    findings.extend(binary_findings(
        config,
        platform,
        options.include_paths,
    ));
    findings.extend(auth_findings(
        &config.config_dir,
        platform,
        options.include_paths,
        &config.package_name,
    ));
    findings.extend(leftover_findings(
        &config.config_dir,
        now_ms(),
        is_pid_alive,
    ));

    // Network, TLS, DNS, hosts, proxy, environment, and clock checks.
    let api_url = crate::doctor_network::api_base_url(get_env);
    findings.extend(crate::doctor_network::network_findings(
        &api_url, get_env,
    ).await);

    // Local system checks: PATH, Node, history, logs, processes, git, disk,
    // temp, memory, file-watch limits, synced folders, architecture.
    let cwd = std::env::current_dir().unwrap_or_else(|_| {
        std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("/"))
    });
    findings.extend(crate::doctor_system::system_findings(
        &config.config_dir,
        &config.package_name,
        &cwd,
        options.include_paths,
        platform,
        get_env,
    ));

    DoctorReport {
        version: 1,
        product: "cli",
        app_version: version.to_string(),
        platform: platform.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        options: DoctorReportOptions {
            include_paths: options.include_paths,
            verbose: options.verbose,
        },
        findings,
    }
}

pub fn format_report(report: &DoctorReport, options: &DoctorOptions, command: &str) -> String {
    match options.format {
        DoctorFormat::Json => serde_json::to_string_pretty(report)
            .map(|text| text + "\n")
            .unwrap_or_else(|_| "{}\n".to_string()),
        DoctorFormat::Markdown => format_markdown(report, options, command),
        DoctorFormat::Ask => format_ask(report, command),
        DoctorFormat::Text => format_text(report, options, command),
    }
}

fn format_text(report: &DoctorReport, options: &DoctorOptions, command: &str) -> String {
    let mut out = format!(
        "{command} doctor report ({command} {}, {} {})\n\n",
        report.app_version, report.platform, report.arch
    );
    let mut any = false;
    for item in &report.findings {
        if item.severity == Severity::Ok && !options.verbose {
            continue;
        }
        any = true;
        out.push_str(&format!("[{}] {}\n", item.severity.label(), item.title));
        if !item.detail.is_empty() {
            out.push_str(&format!("  {}\n", item.detail));
        }
        for step in &item.steps {
            out.push_str(&format!("  - {step}\n"));
        }
        out.push('\n');
    }
    if !any {
        out.push_str("No problems found.\n");
    }
    let has_problems = report
        .findings
        .iter()
        .any(|item| matches!(item.severity, Severity::Error | Severity::Warning));
    if has_problems {
        out.push_str(&format!(
            "To have {command} explain and fix these, run `{command} doctor --ask`, copy what it prints, start {command} in a folder you are working in, and paste it as your first message.\nFor a support request, `{command} doctor --markdown` prints a redacted report to paste.\n"
        ));
    }
    out
}

fn format_markdown(report: &DoctorReport, options: &DoctorOptions, command: &str) -> String {
    let mut out = format!(
        "# {command} doctor report\n\n- Version: {}\n- Platform: {} {}\n\n",
        report.app_version, report.platform, report.arch
    );
    for item in &report.findings {
        if item.severity == Severity::Ok && !options.verbose {
            continue;
        }
        out.push_str(&format!(
            "## {} ({})\n\n{}\n\n",
            item.title,
            item.severity.label(),
            item.detail
        ));
        for step in &item.steps {
            out.push_str(&format!("- {step}\n"));
        }
        out.push('\n');
    }
    out
}

fn format_ask(report: &DoctorReport, command: &str) -> String {
    let mut out = format!(
        "The {command} doctor found these problems. Please explain them and help me fix them:\n\n"
    );
    for item in &report.findings {
        if matches!(item.severity, Severity::Error | Severity::Warning) {
            out.push_str(&format!(
                "- {} ({}): {}\n",
                item.title,
                item.severity.label(),
                item.detail
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "freebuff-doctor-test-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp root");
        dir
    }

    #[test]
    fn parses_doctor_flags() {
        let args: Vec<String> = ["--json", "--full-paths", "--verbose"]
            .iter()
            .map(|value| (*value).to_string())
            .collect();
        assert_eq!(
            parse_doctor_args(&args),
            DoctorArgs::Options(DoctorOptions {
                include_paths: true,
                format: DoctorFormat::Json,
                verbose: true,
            })
        );
        let help = parse_doctor_args(&["--help".to_string()]);
        assert_eq!(help, DoctorArgs::Help);
    }

    #[test]
    fn help_text_names_command_and_options() {
        let help = doctor_help("freebuff");
        assert!(help.starts_with("Usage: freebuff doctor [options]"));
        assert!(help.contains("--markdown"));
        assert!(help.contains("--json"));
    }

    #[test]
    fn install_findings_report_outdated_and_current() {
        let outdated = install_findings("0.2.38", Some("0.2.39"), None, "freebuff");
        assert_eq!(outdated.len(), 1);
        assert_eq!(outdated[0].id, "install.outdated");
        assert_eq!(outdated[0].severity, Severity::Warning);

        let current = install_findings("0.2.39", Some("0.2.39"), None, "freebuff");
        assert_eq!(current[0].id, "install.current");
        assert_eq!(current[0].severity, Severity::Ok);

        let unknown = install_findings("0.2.39", None, None, "freebuff");
        assert!(unknown.is_empty());
        let dev = install_findings("dev", Some("0.2.39"), None, "freebuff");
        assert!(dev.is_empty());
    }

    #[test]
    fn empty_binary_is_reported_as_error() {
        let root = temp_root("binary");
        let config = Config::new("freebuff", "linux", &root, 21, false);
        fs::create_dir_all(&config.config_dir).expect("create config dir");
        fs::write(&config.binary_path, b"").expect("write empty binary");

        let findings = binary_findings(&config, "linux", false);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].id, "install.binary-empty");
        assert_eq!(findings[0].severity, Severity::Error);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_binary_is_not_reported() {
        let root = temp_root("nobinary");
        let config = Config::new("freebuff", "linux", &root, 22, false);
        assert!(binary_findings(&config, "linux", false).is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn auth_reports_signed_out_ok_and_corrupt() {
        let root = temp_root("auth");
        let signed_out = auth_findings(&root, "linux", false, "freebuff");
        assert_eq!(signed_out[0].id, "auth.signed-out");

        let file = root.join("credentials.json");
        fs::write(&file, r###"{"default":{"authToken":"secret"}}"###).expect("write credentials");
        let ok = auth_findings(&root, "linux", false, "freebuff");
        assert!(ok.iter().any(|item| item.id == "auth.ok"));

        fs::write(&file, "not json").expect("write bad credentials");
        let corrupt = auth_findings(&root, "linux", false, "freebuff");
        assert_eq!(corrupt[0].id, "auth.corrupt");
        assert_eq!(corrupt[0].severity, Severity::Error);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn leftovers_report_old_copies_and_stale_download_dirs() {
        let root = temp_root("leftovers");
        let config_dir = root.join(".config").join("manicode");
        fs::create_dir_all(&config_dir).expect("create config dir");
        fs::write(config_dir.join("freebuff.old.123.0"), b"old").expect("write old copy");
        fs::create_dir_all(config_dir.join(".download-temp-999999")).expect("create stale dir");

        let findings = leftover_findings(&config_dir, now_ms(), |_pid| false);
        let ids: Vec<&str> = findings.iter().map(|item| item.id.as_str()).collect();
        assert!(ids.contains(&"install.leftover-copies"));
        assert!(ids.contains(&"install.stale-download"));

        let live = leftover_findings(&config_dir, now_ms(), |_pid| true);
        assert!(
            live.iter()
                .all(|item| item.id != "install.stale-download")
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn text_and_markdown_formats_include_findings() {
        let report = DoctorReport {
            version: 1,
            product: "cli",
            app_version: "0.2.39".to_string(),
            platform: "linux".to_string(),
            arch: "x86_64".to_string(),
            options: DoctorReportOptions {
                include_paths: false,
                verbose: false,
            },
            findings: vec![finding(
                "sample",
                Severity::Warning,
                "install",
                "Something is wrong",
                "Details here.",
                &["Fix it."],
            )],
        };
        let options = DoctorOptions {
            include_paths: false,
            format: DoctorFormat::Text,
            verbose: false,
        };
        let text = format_report(&report, &options, "freebuff");
        assert!(text.contains("[warning] Something is wrong"));
        assert!(text.contains("  - Fix it."));

        let markdown = format_report(
            &report,
            &DoctorOptions {
                format: DoctorFormat::Markdown,
                ..options.clone()
            },
            "freebuff",
        );
        assert!(markdown.starts_with("# freebuff doctor report"));
        assert!(markdown.contains("## Something is wrong (warning)"));

        let json = format_report(
            &report,
            &DoctorOptions {
                format: DoctorFormat::Json,
                ..options
            },
            "freebuff",
        );
        let parsed: Value = serde_json::from_str(&json).expect("valid report json");
        assert_eq!(parsed["findings"][0]["id"], "sample");
    }
}
