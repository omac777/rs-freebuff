//! Top-level launcher flow ported from `launcher.js`.

use std::fs;
use std::io;
use std::process::{Command, ExitStatus};
use std::time::Instant;

use thiserror::Error;

use crate::config::Config;
use crate::cpu_record::write_cpu_feature_record;
use crate::crash::{FallbackInput, plan_baseline_fallback};
use crate::download::{ClientConfig, Progress};
use crate::install::{
    InstallError, InstallOptions, StageRequest, install_staged_binary, stage_binary,
};
use crate::metadata::read_metadata;
use crate::release::{BinaryChecksums, ReleaseError, fetch_registry_release};
use crate::target::{
    download_target_key, is_target_allowed_for_machine, platform_key, probe_cpu_avx2,
    target_override,
};
use crate::version::compare_versions;

#[derive(Debug, Error)]
pub enum LauncherError {
    #[error("{0}")]
    Install(#[from] InstallError),
    #[error("{0}")]
    Release(#[from] ReleaseError),
    #[error("{0}")]
    Io(#[from] io::Error),
    #[error("Failed to determine latest version")]
    LatestVersionUnknown,
}

pub struct LaunchContext<'a> {
    pub config: &'a Config,
    pub client: &'a ClientConfig,
    pub package_name: &'a str,
    pub platform: &'a str,
    pub arch: &'a str,
    pub wrapper_version: Option<&'a str>,
    pub own_checksums: Option<&'a BinaryChecksums>,
    pub has_avx2: bool,
}

/// Which version a wrapper requires when the installed binary is older than
/// the wrapper, or when no binary is installed yet.
pub fn required_wrapper_version(
    current_version: Option<&str>,
    wrapper_version: Option<&str>,
) -> Option<String> {
    let wrapper_version = wrapper_version?;
    match current_version {
        Some(current) if compare_versions(current, wrapper_version) >= 0 => None,
        _ => Some(wrapper_version.to_string()),
    }
}

/// The installed version, when the binary exists and its recorded target is
/// allowed on this machine.
pub fn current_installed_version<E: Fn(&str) -> Option<String>>(
    context: &LaunchContext<'_>,
    get_env: &E,
) -> Option<String> {
    let metadata = read_metadata(&context.config.metadata_path)?;
    if !context.config.binary_path.exists() {
        return None;
    }
    let target = if metadata.target.is_empty() {
        platform_key(context.platform, context.arch)
    } else {
        metadata.target.clone()
    };
    if !is_target_allowed_for_machine(
        context.platform,
        context.arch,
        get_env,
        context.package_name,
        context.has_avx2,
        &target,
    ) {
        return None;
    }
    metadata.version().map(str::to_string)
}

/// Make sure an installed binary is ready. Download and install a release only
/// when no binary exists or the wrapper needs a newer version.
pub fn ensure_binary_ready<E, F>(
    context: &LaunchContext<'_>,
    get_env: &E,
    on_progress: F,
) -> Result<(), LauncherError>
where
    E: Fn(&str) -> Option<String>,
    F: FnMut(Progress),
{
    let current = current_installed_version(context, get_env);
    let required = required_wrapper_version(current.as_deref(), context.wrapper_version);

    if current.is_some() && required.is_none() {
        return Ok(());
    }

    let mut version = required;
    let mut binary_checksums = None;
    if version.is_none() {
        let release = fetch_registry_release(
            context.package_name,
            "latest",
            context.client,
            get_env,
        )
        .ok_or(LauncherError::LatestVersionUnknown)?;
        version = Some(release.version);
        binary_checksums = release.binary_checksums;
    }
    let Some(version) = version else {
        return Err(LauncherError::LatestVersionUnknown);
    };

    let metadata_target = read_metadata(&context.config.metadata_path)
        .map(|metadata| metadata.target)
        .filter(|target| !target.is_empty());
    let target_key = download_target_key(
        context.platform,
        context.arch,
        |name| get_env(name),
        context.package_name,
        context.has_avx2,
        metadata_target.as_deref(),
    );

    let request = StageRequest {
        config: context.config,
        client: context.client,
        package_name: context.package_name,
        platform: context.platform,
        arch: context.arch,
        version: &version,
        target_key: &target_key,
        provided_checksums: binary_checksums.as_ref(),
        wrapper_version: context.wrapper_version,
        own_checksums: context.own_checksums,
        quiet: false,
    };
    let staged = stage_binary(&request, get_env, on_progress)?;
    install_staged_binary(&staged, context.config, &InstallOptions::default())?;
    Ok(())
}

/// Split an exit status into its code and signal name (on Unix).
pub fn exit_code_and_signal(status: &ExitStatus) -> (Option<i32>, Option<&'static str>) {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            let name = match signal {
                4 => "SIGILL",
                6 => "SIGABRT",
                7 => "SIGBUS",
                11 => "SIGSEGV",
                9 => "SIGKILL",
                15 => "SIGTERM",
                _ => "UNKNOWN",
            };
            return (None, Some(name));
        }
    }
    (status.code(), None)
}

/// Run the installed binary and, when it dies like a missing-AVX2 CPU, switch
/// to the baseline build and relaunch it once.
pub fn handle_exit<E, F>(
    context: &LaunchContext<'_>,
    args: &[String],
    get_env: &E,
    mut on_progress: F,
) -> Result<ExitStatus, LauncherError>
where
    E: Fn(&str) -> Option<String>,
    F: FnMut(Progress),
{
    let started = Instant::now();
    let status = spawn_installed_binary(context.config, args)?;
    if status.success() {
        return Ok(status);
    }
    let ms_alive = started.elapsed().as_millis() as u64;
    let (code, signal) = exit_code_and_signal(&status);

    let metadata = read_metadata(&context.config.metadata_path);
    let metadata_version = metadata
        .as_ref()
        .and_then(|metadata| metadata.version().map(str::to_string));
    let metadata_target = metadata
        .as_ref()
        .map(|metadata| metadata.target.clone())
        .filter(|target| !target.is_empty());
    let current_target = match metadata_target.as_deref() {
        Some(target) => target.to_string(),
        None => download_target_key(
            context.platform,
            context.arch,
            |name| get_env(name),
            context.package_name,
            context.has_avx2,
            None,
        ),
    };
    let explicit_target = target_override(|name| get_env(name), context.package_name);
    let probed_avx2 = if context.platform == "linux" && context.arch == "x64" {
        probe_cpu_avx2()
    } else {
        None
    };
    let probe_evidence = match context.platform {
        "linux" => "cpuinfo",
        "darwin" => "sysctl",
        _ => "probe",
    };

    let Some(plan) = plan_baseline_fallback(&FallbackInput {
        platform: context.platform,
        arch: context.arch,
        code,
        signal,
        ms_alive,
        stderr_tail: "",
        probe_avx2: probed_avx2,
        probe_evidence,
        explicit_target: explicit_target.as_deref(),
        current_target: &current_target,
    }) else {
        return Ok(status);
    };

    if let Some(avx2) = plan.record_avx2 {
        let _ = write_cpu_feature_record(
            &context.config.config_dir,
            avx2,
            plan.record_evidence.unwrap_or("crash"),
        );
    }

    let mut version = metadata_version;
    let mut binary_checksums = None;
    if version.is_none() {
        let Some(release) = fetch_registry_release(
            context.package_name,
            "latest",
            context.client,
            get_env,
        ) else {
            return Ok(status);
        };
        version = Some(release.version);
        binary_checksums = release.binary_checksums;
    }
    let Some(version) = version else {
        return Ok(status);
    };

    let request = StageRequest {
        config: context.config,
        client: context.client,
        package_name: context.package_name,
        platform: context.platform,
        arch: context.arch,
        version: &version,
        target_key: &plan.target,
        provided_checksums: binary_checksums.as_ref(),
        wrapper_version: context.wrapper_version,
        own_checksums: context.own_checksums,
        quiet: false,
    };
    let staged = stage_binary(&request, get_env, &mut on_progress)?;
    install_staged_binary(&staged, context.config, &InstallOptions::default())?;

    spawn_installed_binary(context.config, args).map_err(LauncherError::Io)
}

/// Start the installed binary with the original arguments and inherited stdio.
pub fn spawn_installed_binary(config: &Config, args: &[String]) -> io::Result<ExitStatus> {
    if !config.binary_path.exists() {
        let _ = fs::remove_file(&config.metadata_path);
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!(
                "downloaded binary is missing at {}",
                config.binary_path.display()
            ),
        ));
    }

    let mut command = Command::new(&config.binary_path);
    command.args(args);
    command.env("CODEBUFF_LAUNCHER_PID", std::process::id().to_string());
    command.status()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::{Metadata, write_metadata};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(label: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "freebuff-launcher-test-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp root");
        dir
    }

    #[test]
    fn wrapper_version_is_required_when_missing_or_older() {
        assert_eq!(required_wrapper_version(None, None), None);
        assert_eq!(
            required_wrapper_version(None, Some("0.2.39")),
            Some("0.2.39".to_string())
        );
        assert_eq!(
            required_wrapper_version(Some("0.2.38"), Some("0.2.39")),
            Some("0.2.39".to_string())
        );
        assert_eq!(required_wrapper_version(Some("0.2.39"), Some("0.2.39")), None);
        assert_eq!(required_wrapper_version(Some("0.3.0"), Some("0.2.39")), None);
    }

    #[test]
    fn ready_when_installed_binary_meets_wrapper_version() {
        let root = temp_root("ready");
        let config = Config::new("freebuff", "linux", &root, 11, true);
        fs::create_dir_all(&config.config_dir).expect("create config dir");
        fs::write(&config.binary_path, b"binary").expect("write binary");
        write_metadata(
            &config.metadata_path,
            &Metadata {
                version: "0.2.39".to_string(),
                target: "linux-x64".to_string(),
            },
        )
        .expect("write metadata");

        let client = ClientConfig::default();
        let context = LaunchContext {
            config: &config,
            client: &client,
            package_name: "freebuff",
            platform: "linux",
            arch: "x64",
            wrapper_version: Some("0.2.39"),
            own_checksums: None,
            has_avx2: true,
        };
        let env = |_name: &str| None;
        let result = ensure_binary_ready(&context, &env, |_progress| {});
        assert!(result.is_ok());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn installed_version_requires_binary_and_allowed_target() {
        let root = temp_root("current");
        let config = Config::new("freebuff", "linux", &root, 12, true);
        fs::create_dir_all(&config.config_dir).expect("create config dir");
        write_metadata(
            &config.metadata_path,
            &Metadata {
                version: "0.2.39".to_string(),
                target: "darwin-arm64".to_string(),
            },
        )
        .expect("write metadata");

        let client = ClientConfig::default();
        let context = LaunchContext {
            config: &config,
            client: &client,
            package_name: "freebuff",
            platform: "linux",
            arch: "x64",
            wrapper_version: Some("0.2.39"),
            own_checksums: None,
            has_avx2: true,
        };
        let env = |_name: &str| None;
        // No binary yet.
        assert_eq!(current_installed_version(&context, &env), None);

        fs::write(&config.binary_path, b"binary").expect("write binary");
        // Foreign target is not allowed on this machine.
        assert_eq!(current_installed_version(&context, &env), None);

        write_metadata(
            &config.metadata_path,
            &Metadata {
                version: "0.2.39".to_string(),
                target: "linux-x64".to_string(),
            },
        )
        .expect("write metadata");
        assert_eq!(
            current_installed_version(&context, &env).as_deref(),
            Some("0.2.39")
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn spawn_reports_missing_binary() {
        let root = temp_root("spawn");
        let config = Config::new("freebuff", "linux", &root, 13, true);
        let error = spawn_installed_binary(&config, &[]).expect_err("missing binary must fail");
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert!(error.to_string().contains("downloaded binary is missing"));
        let _ = fs::remove_dir_all(&root);
    }
}
