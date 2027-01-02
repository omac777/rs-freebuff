//! The bench's environment axis: Lab VMs and Desktop setups.
//! Ported from `common/src/ads/agentic-bench-env.ts`.

use std::sync::LazyLock;

/// Toolchains a run installs for itself once spec E1 ships; empty until then.
pub const BENCH_HEALED_TOOLCHAINS: &[&str] = &[];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BenchSetup {
    pub shell: String,
    pub script: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BenchEnvironment {
    pub key: String,
    /// `lab` or `desktop`.
    pub surface: String,
    /// `linux`, `win32` or `darwin`.
    pub os: String,
    /// `smoke` or `full`.
    pub tier: String,
    pub label: String,
    /// The Lab batch's environment case key (surface `lab`).
    pub lab: Option<String>,
    /// Runs on the GitHub runner before a Desktop leg (surface `desktop`).
    pub setup: Option<BenchSetup>,
    /// Toolchains the case takes away.
    pub hides: Vec<String>,
    /// The case needs a root package.json.
    pub needs_root_package_json: bool,
}

/// PATH without any directory a Node install lives in (Linux and macOS runners).
const POSIX_PATH_WITHOUT_NODE: &str = "p=$(printf %s \"$PATH\" | tr ':' '\\n' | grep -v -e hostedtoolcache -e '/usr/local/bin' -e nvm -e volta -e '/opt/homebrew' -e fnm -e asdf -e mise | paste -sd: -)\necho \"PATH=$p:/usr/bin:/bin\" >> \"$BENCH_ENV_FILE\"";

/// A manager activated only from the profile, the way a developer's shell does it.
fn posix_manager(install: &str, profile: &str) -> String {
    let quoted: Vec<String> = profile
        .split('\n')
        .map(|line| format!("'{line}'"))
        .collect();
    let args = quoted.join(" ");
    format!(
        "set -eu\n{install}\nprintf '%s\\n' {args} >> \"$HOME/.bashrc\"\nprintf '%s\\n' {args} >> \"$HOME/.zprofile\"\n{POSIX_PATH_WITHOUT_NODE}"
    )
}

fn win_path_without(pattern: &str) -> String {
    format!(
        "$p = ($env:PATH -split ';' | Where-Object {{ $_ -and $_ -notmatch '{pattern}' }}) -join ';'"
    )
}

fn lab_env(key: &str, tier: &str, label: &str, hides: &[&str]) -> BenchEnvironment {
    BenchEnvironment {
        key: format!("lab:{key}"),
        surface: "lab".to_string(),
        os: "linux".to_string(),
        tier: tier.to_string(),
        label: label.to_string(),
        lab: Some(key.to_string()),
        setup: None,
        hides: hides.iter().map(|tool| tool.to_string()).collect(),
        needs_root_package_json: false,
    }
}

fn desktop_env(
    os: &str,
    key: &str,
    label: &str,
    setup: Option<(&str, String)>,
    hides: &[&str],
) -> BenchEnvironment {
    BenchEnvironment {
        key: format!("desktop:{key}"),
        surface: "desktop".to_string(),
        os: os.to_string(),
        tier: "full".to_string(),
        label: label.to_string(),
        lab: None,
        setup: setup.map(|(shell, script)| BenchSetup {
            shell: shell.to_string(),
            script,
        }),
        hides: hides.iter().map(|tool| tool.to_string()).collect(),
        needs_root_package_json: false,
    }
}

fn posix_desktop(os: &str, key: &str, label: &str, script: String, hides: &[&str]) -> BenchEnvironment {
    desktop_env(os, key, label, Some(("bash", script)), hides)
}

fn pwsh_desktop(os: &str, key: &str, label: &str, script: String, hides: &[&str]) -> BenchEnvironment {
    desktop_env(os, key, label, Some(("pwsh", script)), hides)
}

static BENCH_ENVIRONMENTS_LIST: LazyLock<Vec<BenchEnvironment>> = LazyLock::new(|| {
    let volta_manager = posix_manager(
        "curl -fsSL https://get.volta.sh | bash -s -- --skip-setup >/dev/null 2>&1\n\"$HOME/.volta/bin/volta\" install node@22 >/dev/null 2>&1",
        "export VOLTA_HOME=\"$HOME/.volta\"\nexport PATH=\"$VOLTA_HOME/bin:$PATH\"",
    );
    let asdf_manager = posix_manager(
        "mkdir -p \"$HOME/.asdf/bin\"\ncurl -fsSL https://github.com/asdf-vm/asdf/releases/download/v0.18.0/asdf-v0.18.0-linux-amd64.tar.gz | tar -xz -C \"$HOME/.asdf/bin\"\nexport PATH=\"$HOME/.asdf/bin:$HOME/.asdf/shims:$PATH\"\nasdf plugin add nodejs >/dev/null 2>&1 || true\nasdf install nodejs 22.12.0 >/dev/null 2>&1\n(cd \"$HOME\" && asdf set --home nodejs 22.12.0)",
        "export PATH=\"$HOME/.asdf/bin:$HOME/.asdf/shims:$PATH\"",
    );
    let mise_manager = posix_manager(
        "curl -fsSL https://mise.run | sh >/dev/null 2>&1\n\"$HOME/.local/bin/mise\" use --global node@22 >/dev/null 2>&1",
        "eval \"$(\"$HOME/.local/bin/mise\" activate bash)\"",
    );
    let win_no_node = format!(
        "{}\n\"PATH=$p\" | Out-File -Append -Encoding utf8 $env:BENCH_ENV_FILE",
        win_path_without("nodejs|npm|nvm|volta|fnm")
    );
    let win_nvm = r#"$ErrorActionPreference = 'Stop'
$nvm = "$env:LOCALAPPDATA\nvm"; $link = "$env:LOCALAPPDATA\nodejs-nvm"
New-Item -ItemType Directory -Force $nvm | Out-Null
Invoke-WebRequest https://github.com/coreybutler/nvm-windows/releases/download/1.2.2/nvm-noinstall.zip -OutFile "$env:RUNNER_TEMP\nvm.zip"
Expand-Archive "$env:RUNNER_TEMP\nvm.zip" -DestinationPath $nvm -Force
"root: $nvm`r`npath: $link" | Set-Content "$nvm\settings.txt"
$env:NVM_HOME = $nvm; $env:NVM_SYMLINK = $link
& "$nvm\nvm.exe" install 22.12.0 | Out-Null
& "$nvm\nvm.exe" use 22.12.0 | Out-Null
@PATTERN@
"NVM_HOME=$nvm", "NVM_SYMLINK=$link", "PATH=$nvm;$link;$p" | Out-File -Append -Encoding utf8 $env:BENCH_ENV_FILE"#
        .replace("@PATTERN@", &win_path_without("nodejs|npm|volta|fnm"));
    let win_python_alias = r#"$stub = "$env:RUNNER_TEMP\store-alias"
New-Item -ItemType Directory -Force $stub | Out-Null
foreach ($name in 'python', 'python3') {
  "@echo off`r`necho Python was not found; run without arguments to install from the Microsoft Store, or disable this shortcut from Settings ^> Apps ^> Advanced app settings ^> App execution aliases.`r`nexit /b 9009" | Set-Content -Encoding ascii "$stub\$name.cmd"
}
@PATTERN@
"PATH=$stub;$p;C:\Windows" | Out-File -Append -Encoding utf8 $env:BENCH_ENV_FILE"#
        .replace(
            "@PATTERN@",
            &win_path_without(r"Python|hostedtoolcache\\windows\\Python"),
        );
    vec![
        // Lab Linux: smoke.
        lab_env("default", "smoke", "Lab VM as is", &[]),
        lab_env("no-node", "smoke", "No Node at all", &["node"]),
        lab_env(
            "python-pep668",
            "smoke",
            "System pip refuses (PEP 668)",
            &["pip"],
        ),
        // Lab Linux: full adds.
        lab_env("node-nvm", "full", "Node through nvm only", &[]),
        lab_env("node-mise", "full", "Node through mise only", &[]),
        lab_env("node-volta", "full", "Node through Volta only", &[]),
        lab_env("node-fnm", "full", "Node through fnm only", &[]),
        lab_env("node-asdf", "full", "Node through asdf shims only", &[]),
        lab_env("uv-only", "full", "Python through uv only", &["pip"]),
        BenchEnvironment {
            needs_root_package_json: true,
            ..lab_env(
                "concurrent-package-json",
                "full",
                "Second thread edits package.json",
                &[],
            )
        },
        // Linux Desktop on ubuntu-latest: real bwrap and a private HOME.
        desktop_env(
            "linux",
            "linux-default",
            "Linux Desktop as the runner is",
            None,
            &[],
        ),
        posix_desktop(
            "linux",
            "linux-volta",
            "Linux Desktop, Node through Volta shims",
            volta_manager.clone(),
            &[],
        ),
        posix_desktop(
            "linux",
            "linux-asdf",
            "Linux Desktop, Node through asdf shims",
            asdf_manager,
            &[],
        ),
        posix_desktop(
            "linux",
            "linux-mise",
            "Linux Desktop, Node through mise",
            mise_manager,
            &[],
        ),
        posix_desktop(
            "linux",
            "linux-no-node",
            "Linux Desktop with no Node",
            POSIX_PATH_WITHOUT_NODE.to_string(),
            &["node"],
        ),
        // Windows on windows-latest: PowerShell 5.1 floor, core.autocrlf=true.
        desktop_env(
            "win32",
            "win-default",
            "Windows, Node from the MSI",
            None,
            &[],
        ),
        pwsh_desktop(
            "win32",
            "win-no-node",
            "Windows with Node stripped from PATH",
            win_no_node,
            &["node"],
        ),
        pwsh_desktop(
            "win32",
            "win-nvm",
            "Windows, Node through nvm-windows",
            win_nvm,
            &[],
        ),
        pwsh_desktop(
            "win32",
            "win-python-alias",
            "Windows, only the Store python.exe alias and py",
            win_python_alias,
            &["pip"],
        ),
        pwsh_desktop(
            "win32",
            "win-unicode-path",
            "Windows, project under a path with spaces and non-ASCII",
            r#"$dir = Join-Path $env:USERPROFILE 'Projets Élève\mes apps'
New-Item -ItemType Directory -Force $dir | Out-Null
"BENCH_PROJECT_PARENT=$dir" | Out-File -Append -Encoding utf8 $env:BENCH_ENV_FILE"#
                .to_string(),
            &[],
        ),
        pwsh_desktop(
            "win32",
            "win-onedrive-path",
            "Windows, project in OneDrive Documents",
            r#"$od = Join-Path $env:USERPROFILE 'OneDrive'
$dir = Join-Path $od 'Documents\Projects'
New-Item -ItemType Directory -Force $dir | Out-Null
"OneDrive=$od", "OneDriveConsumer=$od", "BENCH_PROJECT_PARENT=$dir" | Out-File -Append -Encoding utf8 $env:BENCH_ENV_FILE"#
                .to_string(),
            &[],
        ),
        pwsh_desktop(
            "win32",
            "win-long-path",
            "Windows, a >260-character project path with LongPaths off",
            r#"Set-ItemProperty -Path 'HKLM:\SYSTEM\CurrentControlSet\Control\FileSystem' -Name LongPathsEnabled -Value 0
git config --global core.longpaths false
$dir = Join-Path $env:USERPROFILE ((1..12 | ForEach-Object { 'a-rather-long-folder-name' }) -join '\')
New-Item -ItemType Directory -Force "\\?\$dir" | Out-Null
"BENCH_PROJECT_PARENT=$dir" | Out-File -Append -Encoding utf8 $env:BENCH_ENV_FILE"#
                .to_string(),
            &[],
        ),
        // macOS on macos-15.
        posix_desktop(
            "darwin",
            "mac-homebrew",
            "macOS, Node from /opt/homebrew",
            "set -eu\nbrew install node@22 >/dev/null\np=$(printf %s \"$PATH\" | tr ':' '\\n' | grep -v -e hostedtoolcache -e '/usr/local/bin' | paste -sd: -)\necho \"PATH=/opt/homebrew/opt/node@22/bin:/opt/homebrew/bin:$p\" >> \"$BENCH_ENV_FILE\""
                .to_string(),
            &[],
        ),
        posix_desktop(
            "darwin",
            "mac-gui-path",
            "macOS GUI launch: launchd PATH, Node only in the login shell",
            "set -eu\nbrew install node@22 >/dev/null\necho 'eval \"$(/opt/homebrew/bin/brew shellenv)\"; export PATH=\"/opt/homebrew/opt/node@22/bin:$PATH\"' >> \"$HOME/.zprofile\"\necho \"PATH=/usr/bin:/bin:/usr/sbin:/sbin\" >> \"$BENCH_ENV_FILE\""
                .to_string(),
            &[],
        ),
        posix_desktop(
            "darwin",
            "mac-pkg-node",
            "macOS, Node from the official .pkg",
            "set -eu\ncurl -fsSLo \"$RUNNER_TEMP/node.pkg\" https://nodejs.org/dist/v22.12.0/node-v22.12.0.pkg\nsudo installer -pkg \"$RUNNER_TEMP/node.pkg\" -target / >/dev/null\necho \"PATH=/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin\" >> \"$BENCH_ENV_FILE\""
                .to_string(),
            &[],
        ),
        posix_desktop(
            "darwin",
            "mac-volta",
            "macOS, Node through Volta",
            volta_manager,
            &[],
        ),
        posix_desktop(
            "darwin",
            "mac-no-node",
            "macOS with no Node",
            "echo \"PATH=/usr/bin:/bin:/usr/sbin:/sbin\" >> \"$BENCH_ENV_FILE\""
                .to_string(),
            &["node"],
        ),
    ]
});

pub fn bench_environments() -> &'static [BenchEnvironment] {
    &BENCH_ENVIRONMENTS_LIST
}

pub fn bench_environment(key: &str) -> Option<&'static BenchEnvironment> {
    bench_environments().iter().find(|env| env.key == key)
}

/// The case a surface and OS run when nothing else is asked for.
pub fn bench_default_environment(
    surface: &str,
    os: &str,
) -> Option<&'static BenchEnvironment> {
    let key = if surface == "lab" {
        "lab:default"
    } else if os == "win32" {
        "desktop:win-default"
    } else if os == "darwin" {
        "desktop:mac-homebrew"
    } else {
        "desktop:linux-default"
    };
    bench_environment(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn environment_keys_and_defaults_exist() {
        let envs = bench_environments();
        assert_eq!(envs.len(), 27);
        let keys: Vec<&str> = envs.iter().map(|env| env.key.as_str()).collect();
        assert!(keys.contains(&"lab:default"));
        assert!(keys.contains(&"desktop:win-python-alias"));
        assert!(keys.contains(&"desktop:mac-no-node"));
        assert_eq!(
            bench_default_environment("lab", "linux").map(|env| env.key.as_str()),
            Some("lab:default")
        );
        assert_eq!(
            bench_default_environment("desktop", "win32").map(|env| env.key.as_str()),
            Some("desktop:win-default")
        );
        assert_eq!(
            bench_default_environment("desktop", "darwin").map(|env| env.key.as_str()),
            Some("desktop:mac-homebrew")
        );
        assert_eq!(
            bench_default_environment("desktop", "linux").map(|env| env.key.as_str()),
            Some("desktop:linux-default")
        );
        assert!(bench_environment("missing").is_none());
    }

    #[test]
    fn hides_setup_and_flags_are_kept() {
        let no_node = bench_environment("lab:no-node").unwrap();
        assert_eq!(no_node.hides, vec!["node".to_string()]);
        assert_eq!(no_node.tier, "smoke");
        let collision = bench_environment("lab:concurrent-package-json").unwrap();
        assert!(collision.needs_root_package_json);
        assert!(collision.setup.is_none());
        let volta = bench_environment("desktop:linux-volta").unwrap();
        let setup = volta.setup.as_ref().unwrap();
        assert_eq!(setup.shell, "bash");
        assert!(setup.script.contains("export VOLTA_HOME=\"$HOME/.volta\""));
        assert!(setup.script.contains(">> \"$HOME/.zprofile\""));
        assert!(setup.script.contains("tr ':' '\\n'"));
        let python_alias = bench_environment("desktop:win-python-alias").unwrap();
        assert_eq!(python_alias.hides, vec!["pip".to_string()]);
        assert!(python_alias
            .setup
            .as_ref()
            .unwrap()
            .script
            .contains("Python|hostedtoolcache\\\\windows\\\\Python"));
        let unicode = bench_environment("desktop:win-unicode-path").unwrap();
        assert!(unicode
            .setup
            .as_ref()
            .unwrap()
            .script
            .contains("Projets Élève\\mes apps"));
    }
}
