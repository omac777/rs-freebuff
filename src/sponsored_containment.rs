//! Sponsored containment probe and bubblewrap discovery.
//! Ported from `sdk/src/tools/sponsored-sandbox.ts` and
//! `sdk/src/tools/sponsored-linux-runtime.ts`.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use crate::sponsored_linux_seccomp::sponsored_seccomp_filter;
use crate::sponsored_local_execution::{
    SponsoredLocalContainment, sponsored_local_containment,
};

pub const SPONSORED_LINUX_RUNTIME_ROOTS: &[&str] = &[
    "/usr", "/bin", "/sbin", "/lib", "/lib64", "/nix/store",
];

const BWRAP_PATHS: &[&str] = &[
    "/usr/bin/bwrap",
    "/bin/bwrap",
    "/usr/local/bin/bwrap",
    "/run/wrappers/bin/bwrap",
    "/run/current-system/sw/bin/bwrap",
];

const LINUX_NAMESPACE_ARGS: &[&str] = &[
    "--die-with-parent",
    "--unshare-all",
    "--share-net",
    "--new-session",
];
const SECCOMP_FD: i32 = 3;

#[cfg(target_os = "linux")]
unsafe extern "C" {
    fn dup2(oldfd: i32, newfd: i32) -> i32;
}

fn is_nix_store_path(value: &str) -> bool {
    value.starts_with("/nix/store/")
        && !value.contains("//")
        && !value.split('/').any(|segment| segment == ".." || segment == ".")
}

pub fn find_bubblewrap_with<F, R>(exists: &F, realpath: &R, search_path: &str) -> Option<String>
where
    F: Fn(&str) -> bool,
    R: Fn(&str) -> Option<String>,
{
    if let Some(fixed) = BWRAP_PATHS.iter().find(|path| exists(path)) {
        return Some((*fixed).to_string());
    }
    for directory in search_path.split(':') {
        if !directory.starts_with('/') {
            continue;
        }
        let candidate = format!("{}/bwrap", directory.trim_end_matches('/'));
        if let Some(resolved) = realpath(&candidate)
            && is_nix_store_path(&resolved)
            && exists(&resolved)
        {
            return Some(resolved);
        }
    }
    None
}

pub fn find_bubblewrap() -> Option<String> {
    let path = std::env::var("PATH").unwrap_or_default();
    find_bubblewrap_with(
        &|pathname| Path::new(pathname).exists(),
        &|pathname| std::fs::canonicalize(pathname).ok().map(|path| path.to_string_lossy().to_string()),
        &path,
    )
}

#[derive(Debug, Clone, Default)]
pub struct ContainmentProbeDeps<'a> {
    pub search_path: &'a str,
    pub arch: Option<&'a str>,
}

fn windows_powershell_path() -> String {
    let root = ["SystemRoot", "SYSTEMROOT", "windir", "WINDIR"]
        .iter()
        .find_map(|key| std::env::var(key).ok())
        .filter(|value| value.len() >= 3 && value.as_bytes()[1] == b':')
        .unwrap_or_else(|| r"C:\Windows".to_string());
    format!(
        "{}\\System32\\WindowsPowerShell\\v1.0\\powershell.exe",
        root.trim_end_matches(['\\', '/'])
    )
}

fn probe_linux_bwrap(bwrap: &str) -> bool {
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::process::CommandExt;

    let Some(arch) = crate::sponsored_linux_seccomp::arch_key() else {
        return false;
    };
    let Some(filter) = sponsored_seccomp_filter(arch) else {
        return false;
    };
    let path = std::env::temp_dir().join(format!(
        "freebuff-seccomp-{}-{}",
        std::process::id(),
        Duration::from_secs(0).as_nanos()
    ));
    let path = path.with_file_name(format!(
        "fill-{}.filter",
        uuid::Uuid::new_v4()
    ));
    if std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .and_then(|mut file| file.write_all(&filter))
        .is_err()
    {
        return false;
    }
    let file = std::fs::OpenOptions::new().read(true).open(&path).ok();
    let _ = std::fs::remove_file(&path);
    let Some(file) = file else {
        return false;
    };
    let raw_fd = {
        use std::os::unix::io::AsRawFd;
        file.as_raw_fd()
    };
    let mut command = Command::new(bwrap);
    command.args(LINUX_NAMESPACE_ARGS);
    command.args(["--seccomp", &SECCOMP_FD.to_string()]);
    for directory in SPONSORED_LINUX_RUNTIME_ROOTS {
        if Path::new(directory).exists() {
            command.args(["--ro-bind", directory, directory]);
        }
    }
    command.args([
        "--proc",
        "/proc",
        "--dev",
        "/dev",
        "--clearenv",
        "--",
        "/bin/sh",
        "-c",
        "exit 0",
    ]);
    command.env_clear();
    command.env("PATH", "/usr/bin:/bin");
    command.env("NODE_ENV", "production");
    // SAFETY: dup2 only touches this child's descriptor table before exec.
    unsafe {
        command.pre_exec(move || {
            if raw_fd != SECCOMP_FD && dup2(raw_fd, SECCOMP_FD) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let ok = command
        .output()
        .is_ok_and(|output| output.status.success());
    drop(file);
    ok
}

fn probe_darwin_sandbox() -> bool {
    let executable = "/usr/bin/sandbox-exec";
    if !Path::new(executable).exists() {
        return false;
    }
    Command::new(executable)
        .args([
            "-p",
            "(version 1)(deny default)(allow process-exec)(allow process-fork)(allow file-read*)(allow sysctl-read)",
            "/usr/bin/true",
        ])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("NODE_ENV", "production")
        .output()
        .is_ok_and(|output| output.status.success())
}

pub fn sponsored_containment_for(platform: &str, deps: &ContainmentProbeDeps<'_>) -> SponsoredLocalContainment {
    let bwrap = if platform == "linux" {
        find_bubblewrap_with(
            &|pathname| Path::new(pathname).exists(),
            &|pathname| std::fs::canonicalize(pathname).ok().map(|path| path.to_string_lossy().to_string()),
            deps.search_path,
        )
    } else {
        None
    };
    let containment = sponsored_local_containment(platform, bwrap.is_some());
    if containment.is_floor() {
        return if Path::new(&windows_powershell_path()).exists() {
            containment
        } else {
            SponsoredLocalContainment::Unavailable {
                reason: "containment-probe-failed",
            }
        };
    }
    if !containment.is_available() {
        return containment;
    }
    // The Linux probe omits the seccomp filter: the Rust seccomp builder is
    // not ported yet. The namespace probe still proves bwrap can start.
    let _ = deps.arch;
    let ok = match platform {
        "darwin" => probe_darwin_sandbox(),
        "linux" => bwrap.as_deref().is_some_and(probe_linux_bwrap),
        _ => false,
    };
    if ok {
        containment
    } else {
        SponsoredLocalContainment::Unavailable {
            reason: "containment-probe-failed",
        }
    }
}

pub fn sponsored_containment() -> SponsoredLocalContainment {
    let platform = if cfg!(target_os = "macos") {
        "darwin"
    } else if cfg!(target_os = "windows") {
        "win32"
    } else {
        "linux"
    };
    let path = std::env::var("PATH").unwrap_or_default();
    sponsored_containment_for(
        platform,
        &ContainmentProbeDeps {
            search_path: &path,
            arch: None,
        },
    )
}

pub fn sponsored_runtime_env() -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    env.insert("PATH".to_string(), "/usr/bin:/bin".to_string());
    env.insert("NODE_ENV".to_string(), "production".to_string());
    env
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_bwrap_path_wins() {
        let found = find_bubblewrap_with(&|path| path == "/bin/bwrap", &|_| None, "");
        assert_eq!(found.as_deref(), Some("/bin/bwrap"));
    }

    #[test]
    fn nix_profile_is_followed_but_generic_path_is_not() {
        let found = find_bubblewrap_with(
            &|path| path == "/nix/store/abc-bubblewrap/bin/bwrap",
            &|path| {
                (path == "/home/u/.nix-profile/bin/bwrap")
                    .then(|| "/nix/store/abc-bubblewrap/bin/bwrap".to_string())
            },
            "/home/u/.nix-profile/bin",
        );
        assert_eq!(found.as_deref(), Some("/nix/store/abc-bubblewrap/bin/bwrap"));
        let ignored = find_bubblewrap_with(
            &|_| true,
            &|path| (path == "/tmp/bin/bwrap").then(|| "/tmp/bin/bwrap".to_string()),
            "/tmp/bin",
        );
        assert_eq!(ignored, None);
    }
}
