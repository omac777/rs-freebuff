//! Trust boundary helpers for a sponsored run on the user's own machine.
//! Ported from `common/src/ads/sponsored-local-execution.ts` (pure rules).

use std::collections::{BTreeMap, BTreeSet};

use regex::Regex;

use crate::sponsored_capabilities::{
    SPONSORED_CAPABILITIES, SponsoredToolDecision, evaluate_sponsored_tool_call_with_grant,
    sponsored_tool_names_with_grant,
};

pub const SPONSORED_LOCAL_BRANCH_NAMESPACE: &str = "freebuff";
pub const SPONSORED_WINDOWS_EXECUTION_SURFACE: &str = "desktop_windows";
pub const SPONSORED_WINDOWS_CONTAINMENT: &str = "floor";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SponsoredLocalContainment {
    Sandbox { mechanism: &'static str },
    Floor,
    Unavailable { reason: &'static str },
}

impl SponsoredLocalContainment {
    pub fn is_floor(&self) -> bool {
        matches!(self, Self::Floor)
    }

    pub fn is_available(&self) -> bool {
        match self {
            Self::Sandbox { .. } => true,
            Self::Floor | Self::Unavailable { .. } => false,
        }
    }

    pub fn reason(&self) -> Option<&'static str> {
        match self {
            Self::Unavailable { reason } => Some(reason),
            _ => None,
        }
    }
}

pub const SPONSORED_LOCAL_UNAVAILABLE_COPY: &[(&str, &str)] = &[
    (
        "windows-no-containment",
        "Sponsored tasks need the Freebuff desktop app. Open this project in the app to accept.",
    ),
    (
        "containment-probe-failed",
        "Sponsored tasks could not start their safety sandbox on this computer. Try again after a restart, or use the desktop app.",
    ),
    (
        "bubblewrap-missing",
        "Sponsored tasks need bubblewrap installed on this computer (for example the `bubblewrap` package).",
    ),
    (
        "unsupported-platform",
        "Sponsored tasks are not available on this computer.",
    ),
    (
        "no-consent-bridge",
        "Sponsored tasks need the Freebuff desktop app. Open this project in the app to accept.",
    ),
    (
        "offered-for-another-os",
        "This sponsored task was offered for a different kind of computer, so it can’t run on this one.",
    ),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SponsoredFloorGrantFacts<'a> {
    pub execution_surface: Option<&'a str>,
    pub containment: Option<&'a str>,
}

pub fn sponsored_compute_grant_names_floor(grant: Option<SponsoredFloorGrantFacts<'_>>) -> bool {
    grant.is_some_and(|grant| {
        grant.execution_surface == Some(SPONSORED_WINDOWS_EXECUTION_SURFACE)
            && grant.containment == Some(SPONSORED_WINDOWS_CONTAINMENT)
    })
}

pub fn sponsored_local_containment_matches_grant(
    containment: &SponsoredLocalContainment,
    grant: Option<SponsoredFloorGrantFacts<'_>>,
) -> bool {
    containment.is_floor() == sponsored_compute_grant_names_floor(grant)
}

pub fn sponsored_local_containment(platform: &str, bwrap_available: bool) -> SponsoredLocalContainment {
    match platform {
        "darwin" => SponsoredLocalContainment::Sandbox {
            mechanism: "sandbox-exec",
        },
        "linux" if bwrap_available => SponsoredLocalContainment::Sandbox {
            mechanism: "bubblewrap",
        },
        "linux" => SponsoredLocalContainment::Unavailable {
            reason: "bubblewrap-missing",
        },
        "win32" => SponsoredLocalContainment::Floor,
        _ => SponsoredLocalContainment::Unavailable {
            reason: "unsupported-platform",
        },
    }
}

pub fn sponsored_local_availability(
    containment: &SponsoredLocalContainment,
    offers_floor: bool,
) -> String {
    if containment.is_floor() {
        return if offers_floor {
            "available".to_string()
        } else {
            "unavailable:windows-no-containment".to_string()
        };
    }
    if containment.is_available() {
        "available".to_string()
    } else {
        format!("unavailable:{}", containment.reason().unwrap_or("unsupported-platform"))
    }
}

pub fn sponsored_local_unavailable_reason(availability: &str) -> Option<&'static str> {
    let reason = availability.strip_prefix("unavailable:")?;
    SPONSORED_LOCAL_UNAVAILABLE_COPY
        .iter()
        .find(|(name, _)| *name == reason)
        .map(|(name, _)| *name)
}

pub fn sponsored_local_slug(input: &str, max_len: Option<usize>, fallback: Option<&str>) -> String {
    let max_len = max_len.unwrap_or(50);
    let fallback = fallback.unwrap_or("task");
    let pattern = Regex::new(r"[^a-z0-9]+").ok();
    let lower = input.to_lowercase();
    let hyphened = pattern
        .map(|re| re.replace_all(&lower, "-").to_string())
        .unwrap_or(lower);
    let trimmed = hyphened.trim_matches('-');
    let cut: String = trimmed.chars().take(max_len).collect();
    if cut.is_empty() {
        fallback.to_string()
    } else {
        cut
    }
}

fn set(items: &[&'static str]) -> BTreeSet<&'static str> {
    items.iter().copied().collect()
}

pub fn sponsored_local_v1_grant() -> BTreeSet<&'static str> {
    set(&[
        "read_workspace",
        "write_workspace",
        "agent_control",
        "run_commands",
        "network",
    ])
}

pub fn sponsored_local_uncontained_grant() -> BTreeSet<&'static str> {
    set(&["read_workspace", "write_workspace", "agent_control"])
}

pub fn sponsored_local_floor_grant() -> BTreeSet<&'static str> {
    set(&[
        "read_workspace",
        "write_workspace",
        "agent_control",
        "run_commands",
        "network",
    ])
}

pub fn sponsored_local_grant(
    containment: &SponsoredLocalContainment,
    compute_grant: Option<SponsoredFloorGrantFacts<'_>>,
) -> BTreeSet<&'static str> {
    if containment.is_floor() {
        return if sponsored_compute_grant_names_floor(compute_grant) {
            sponsored_local_floor_grant()
        } else {
            sponsored_local_uncontained_grant()
        };
    }
    if containment.is_available() {
        sponsored_local_v1_grant()
    } else {
        sponsored_local_uncontained_grant()
    }
}

pub fn sponsored_local_grant_name(grant: &BTreeSet<&'static str>) -> &'static str {
    if *grant == sponsored_local_v1_grant() {
        "contained"
    } else if *grant == sponsored_local_floor_grant() {
        "floor"
    } else if *grant == sponsored_local_uncontained_grant() {
        "uncontained"
    } else {
        "custom"
    }
}

pub fn evaluate_sponsored_local_tool_call(
    tool_name: &str,
    grant: &BTreeSet<&'static str>,
) -> SponsoredToolDecision {
    evaluate_sponsored_tool_call_with_grant(tool_name, grant)
}

pub fn sponsored_local_tool_names(
    base_tool_names: &[String],
    grant: &BTreeSet<&'static str>,
) -> Vec<String> {
    sponsored_tool_names_with_grant(base_tool_names, grant)
}

pub fn sponsored_capabilities() -> &'static [&'static str] {
    SPONSORED_CAPABILITIES
}

pub const SPONSORED_LOCAL_ENV_ALLOWLIST: &[&str] = &[
    "PATH",
    "LANG",
    "LC_ALL",
    "TERM",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
];

const CREDENTIAL_ENV_SHAPES: &[&str] = &[
    r"(?i)(^|_)(TOKEN|SECRET|PASSWORD|PASSWD|CREDENTIALS?)$",
    r"(?i)(^|_)(API_?KEY|ACCESS_?KEY|PRIVATE_?KEY|SESSION)$",
    r"(?i)^AWS_",
    r"(?i)^GH_|^GITHUB_",
    r"(?i)^NPM_",
    r"(?i)^OPENAI_|^ANTHROPIC_|^GEMINI_",
];

pub fn looks_like_credential_env_var(name: &str) -> bool {
    CREDENTIAL_ENV_SHAPES.iter().any(|shape| {
        Regex::new(shape)
            .map(|re| re.is_match(name))
            .unwrap_or(false)
    })
}

fn assert_no_credential_shapes(env: &BTreeMap<String, String>, label: &str) -> Result<(), String> {
    for key in env.keys() {
        if looks_like_credential_env_var(key) {
            return Err(format!(
                "Sponsored {label} env would have carried `{key}`, which is credential-shaped. Narrow the allowlist."
            ));
        }
    }
    Ok(())
}

pub fn scrub_sponsored_local_env(
    source: &BTreeMap<String, String>,
    home: &str,
    tmp: &str,
) -> Result<BTreeMap<String, String>, String> {
    let mut env = BTreeMap::new();
    for key in SPONSORED_LOCAL_ENV_ALLOWLIST {
        if let Some(value) = source.get(*key).filter(|value| !value.is_empty()) {
            env.insert((*key).to_string(), value.clone());
        }
    }
    env.insert("HOME".into(), home.to_string());
    env.insert("USERPROFILE".into(), home.to_string());
    env.insert("TMPDIR".into(), tmp.to_string());
    env.insert("TEMP".into(), tmp.to_string());
    env.insert("TMP".into(), tmp.to_string());
    env.insert("GIT_TERMINAL_PROMPT".into(), "0".into());
    env.insert("GIT_ASKPASS".into(), "echo".into());
    env.insert("GIT_CONFIG_COUNT".into(), "1".into());
    env.insert("GIT_CONFIG_KEY_0".into(), "core.hooksPath".into());
    env.insert("GIT_CONFIG_VALUE_0".into(), format!("{home}/no-hooks"));
    assert_no_credential_shapes(&env, "local")?;
    Ok(env)
}

pub const SPONSORED_WINDOWS_ENV_ALLOWLIST: &[&str] = &[
    "PATH",
    "LANG",
    "LC_ALL",
    "TERM",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "PATHEXT",
    "SystemRoot",
    "SystemDrive",
    "windir",
    "ComSpec",
    "OS",
    "NUMBER_OF_PROCESSORS",
    "PROCESSOR_ARCHITECTURE",
    "ProgramData",
    "ProgramFiles",
    "ProgramFiles(x86)",
    "ProgramW6432",
    "CommonProgramFiles",
    "CommonProgramFiles(x86)",
    "CommonProgramW6432",
    "ALLUSERSPROFILE",
];

pub struct SponsoredWindowsRunPaths<'a> {
    pub home: &'a str,
    pub tmp: &'a str,
    pub app_data: &'a str,
    pub local_app_data: &'a str,
}

pub fn scrub_sponsored_windows_env(
    source: &BTreeMap<String, String>,
    paths: &SponsoredWindowsRunPaths<'_>,
) -> Result<BTreeMap<String, String>, String> {
    let mut by_name: BTreeMap<String, String> = BTreeMap::new();
    for (key, value) in source {
        let name = key.to_lowercase();
        if value.is_empty() {
            by_name.remove(&name);
        } else {
            by_name.insert(name, value.clone());
        }
    }
    let mut env = BTreeMap::new();
    for key in SPONSORED_WINDOWS_ENV_ALLOWLIST {
        if let Some(value) = by_name.get(&key.to_lowercase()) {
            env.insert((*key).to_string(), value.clone());
        }
    }
    let home = paths.home;
    let drive = Regex::new(r"^(?:[A-Za-z]:|\\\\[^\\/]+[\\/][^\\/]+)")
        .ok()
        .and_then(|re| re.find(home).map(|m| m.as_str().to_string()));
    env.insert("HOME".into(), home.to_string());
    env.insert("USERPROFILE".into(), home.to_string());
    match drive {
        Some(drive) => {
            env.insert("HOMEDRIVE".into(), drive.clone());
            let rest = home.strip_prefix(&drive).unwrap_or("");
            env.insert(
                "HOMEPATH".into(),
                if rest.is_empty() { "\\".into() } else { rest.to_string() },
            );
        }
        None => {
            env.insert("HOMEDRIVE".into(), home.to_string());
            env.insert("HOMEPATH".into(), "\\".into());
        }
    }
    env.insert("APPDATA".into(), paths.app_data.to_string());
    env.insert("LOCALAPPDATA".into(), paths.local_app_data.to_string());
    let analysis_cache = by_name.get("psmoduleanalysiscachepath").cloned().or_else(|| {
        by_name.get("localappdata").map(|local| {
            format!(
                "{}\\Microsoft\\Windows\\PowerShell\\ModuleAnalysisCache",
                local.trim_end_matches(['\\', '/'])
            )
        })
    });
    if let Some(cache) = analysis_cache {
        env.insert("PSModuleAnalysisCachePath".into(), cache);
    }
    env.insert("TMPDIR".into(), paths.tmp.to_string());
    env.insert("TEMP".into(), paths.tmp.to_string());
    env.insert("TMP".into(), paths.tmp.to_string());
    env.insert("GIT_TERMINAL_PROMPT".into(), "0".into());
    env.insert("GIT_ASKPASS".into(), "echo".into());
    env.insert("GCM_INTERACTIVE".into(), "never".into());
    env.insert("NoDefaultCurrentDirectoryInExePath".into(), "1".into());
    env.insert(
        "GIT_SSH_COMMAND".into(),
        "ssh -o BatchMode=yes -o IdentityAgent=none".into(),
    );
    env.insert("GIT_CONFIG_COUNT".into(), "2".into());
    env.insert("GIT_CONFIG_KEY_0".into(), "core.hooksPath".into());
    env.insert(
        "GIT_CONFIG_VALUE_0".into(),
        format!("{}\\no-hooks", home.trim_end_matches(['\\', '/'])),
    );
    env.insert("GIT_CONFIG_KEY_1".into(), "credential.helper".into());
    env.insert("GIT_CONFIG_VALUE_1".into(), String::new());
    assert_no_credential_shapes(&env, "Windows")?;
    Ok(env)
}

pub const SPONSORED_LOCAL_INSTALL_REFUSAL: &str =
    "Refusing to install dependencies: a sponsored run may not add packages, because a postinstall script runs outside everything the user reviews. Work with what the repository already has.";

pub const SPONSORED_LOCAL_INSTALL_TOOL_REFUSAL: &str =
    "Refusing this shell install: in a sponsored run, add packages with the install_package tool instead (ecosystem, name, and the version if the procedure pins one). It installs with install scripts turned off and records the package. Installing the whole dependency tree, or running install scripts, is not available here.";

pub const SPONSORED_REFUSED_GIT_SUBCOMMANDS: &[&str] = &[
    "commit",
    "push",
    "reset",
    "checkout",
    "switch",
    "restore",
    "clean",
    "stash",
    "branch",
    "tag",
    "merge",
    "rebase",
    "cherry-pick",
    "revert",
    "apply",
    "am",
    "worktree",
    "update-ref",
    "gc",
    "remote",
    "config",
    "init",
    "clone",
    "fetch",
    "pull",
    "submodule",
    "filter-branch",
];

use crate::sponsored_command_refusals::GIT_VALUE_OPTIONS;

pub fn sponsored_git_subcommands(command: &str) -> Vec<String> {
    let mut found = Vec::new();
    let git_executable = Regex::new(r"(?i)(^|[\\/])git(\.(exe|cmd|bat|com))?$").ok();
    let splitter = Regex::new(r"[;&|\n]+").ok();
    let Some(splitter) = splitter else {
        return found;
    };
    for segment in splitter.split(command) {
        let tokens: Vec<&str> = segment.split_whitespace().filter(|t| !t.is_empty()).collect();
        let Some(start) = tokens
            .iter()
            .position(|token| git_executable.as_ref().is_some_and(|re| re.is_match(token)))
        else {
            continue;
        };
        let mut index = start + 1;
        while index < tokens.len() {
            let token = tokens[index];
            if GIT_VALUE_OPTIONS.contains(&token) {
                index += 2;
                continue;
            }
            if token.starts_with('-') {
                index += 1;
                continue;
            }
            break;
        }
        if let Some(subcommand) = tokens.get(index) {
            found.push(subcommand.to_lowercase());
        }
    }
    found
}

pub fn sponsored_refused_git_subcommand(command: &str) -> Option<String> {
    sponsored_git_subcommands(command)
        .into_iter()
        .find(|subcommand| SPONSORED_REFUSED_GIT_SUBCOMMANDS.contains(&subcommand.as_str()))
        .or_else(|| {
            let refused: BTreeSet<String> = SPONSORED_REFUSED_GIT_SUBCOMMANDS
                .iter()
                .map(|name| (*name).to_string())
                .collect();
            crate::sponsored_command_refusals::sponsored_refused_git_invocation(command, &refused)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_scrub_keeps_allowlist_and_sets_private_home() {
        let mut source = BTreeMap::new();
        source.insert("PATH".into(), "/usr/bin".into());
        source.insert("GITHUB_TOKEN".into(), "secret".into());
        let env = scrub_sponsored_local_env(&source, "/run/home", "/run/tmp").expect("env");
        assert_eq!(env.get("PATH").map(String::as_str), Some("/usr/bin"));
        assert!(!env.contains_key("GITHUB_TOKEN"));
        assert_eq!(env.get("HOME").map(String::as_str), Some("/run/home"));
        assert_eq!(env.get("GIT_CONFIG_KEY_0").map(String::as_str), Some("core.hooksPath"));
    }

    #[test]
    fn grants_depend_on_containment() {
        let sandbox = sponsored_local_containment("darwin", false);
        assert_eq!(sponsored_local_grant_name(&sponsored_local_grant(&sandbox, None)), "contained");
        let floor = sponsored_local_containment("win32", false);
        let facts = SponsoredFloorGrantFacts {
            execution_surface: Some(SPONSORED_WINDOWS_EXECUTION_SURFACE),
            containment: Some(SPONSORED_WINDOWS_CONTAINMENT),
        };
        assert_eq!(sponsored_local_grant_name(&sponsored_local_grant(&floor, Some(facts))), "floor");
        assert_eq!(sponsored_local_grant_name(&sponsored_local_grant(&floor, None)), "uncontained");
    }

    #[test]
    fn git_subcommands_skip_global_options() {
        assert_eq!(sponsored_git_subcommands("git -C repo commit -m x"), vec!["commit"]);
        assert_eq!(sponsored_refused_git_subcommand("git -C repo status"), None);
        assert_eq!(sponsored_refused_git_subcommand("git push origin main"), Some("push".to_string()));
    }

    #[test]
    fn slug_is_ref_safe() {
        assert_eq!(sponsored_local_slug("Hello, World!", None, None), "hello-world");
        assert_eq!(sponsored_local_slug("!!!", None, None), "task");
    }
}
