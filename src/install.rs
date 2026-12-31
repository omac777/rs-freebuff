//! Native binary staging and installation ported from `launcher.js`.
//!
//! This module downloads the Freebuff release archive, verifies its sha256,
//! extracts the binary, and installs it with rollback. It does not run a
//! package manager.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use thiserror::Error;

use crate::archive::{ArchiveError, ExtractOptions, extract_archive};
use crate::checksum::verify_file_sha256;
use crate::config::Config;
use crate::display::partial_archive_path;
use crate::download::{
    ClientConfig, DownloadError, Progress, default_base_delay, download_file_async,
};
use crate::metadata::{Metadata, write_metadata};
use crate::origin::{is_strict_release_version, resolve_download_origin};
use crate::release::{
    BinaryChecksums, ReleaseError, expected_checksum, release_download_url,
    resolve_binary_checksums, stage_archive_name,
};

const TREE_SITTER_WASM: &str = "tree-sitter.wasm";

#[derive(Debug, Error)]
pub enum InstallError {
    #[error("{0}")]
    Release(#[from] ReleaseError),
    #[error("{0}")]
    Download(#[from] DownloadError),
    #[error("{0}")]
    Archive(#[from] ArchiveError),
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("{0}")]
    Other(String),
}

impl InstallError {
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Download(error) => error.retryable,
            Self::Archive(_) => true,
            Self::Release(_) | Self::Io(_) | Self::Other(_) => false,
        }
    }
}

pub struct StageRequest<'a> {
    pub config: &'a Config,
    pub client: &'a ClientConfig,
    pub package_name: &'a str,
    pub platform: &'a str,
    pub arch: &'a str,
    pub version: &'a str,
    pub target_key: &'a str,
    pub provided_checksums: Option<&'a BinaryChecksums>,
    pub wrapper_version: Option<&'a str>,
    pub own_checksums: Option<&'a BinaryChecksums>,
    pub quiet: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedBinary {
    pub temp_binary_path: PathBuf,
    pub version: String,
    pub target_key: String,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct InstallOptions {
    pub keep_staging_on_failure: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallReport {
    pub binary_path: PathBuf,
    pub wasm_installed: bool,
    pub metadata_path: PathBuf,
}

fn prepare_temp_download_dir(path: &Path) -> io::Result<()> {
    if path.exists() {
        fs::remove_dir_all(path)?;
    }
    fs::create_dir_all(path)
}

fn remove_file_best_effort(path: &Path) {
    let _ = fs::remove_file(path);
}

async fn download_attempt<E, F>(
    request: &StageRequest<'_>,
    download_url: &str,
    expected: &str,
    partial_path: &Path,
    get_env: &E,
    on_progress: &mut F,
) -> Result<PathBuf, InstallError>
where
    E: Fn(&str) -> Option<String>,
    F: FnMut(Progress),
{
    let config = request.config;
    prepare_temp_download_dir(&config.temp_download_dir)?;

    download_file_async(
        download_url,
        partial_path,
        request.client,
        &[],
        get_env,
        on_progress,
    )
    .await?;

    // Verify the archive as downloaded, before a single byte is unpacked.
    let verification = match verify_file_sha256(partial_path, Some(expected)) {
        Ok(verification) => verification,
        Err(error) => {
            remove_file_best_effort(partial_path);
            return Err(InstallError::Other(format!(
                "Failed to verify downloaded archive: {error}"
            )));
        }
    };
    if !verification.ok {
        remove_file_best_effort(partial_path);
        let reason = verification
            .reason
            .unwrap_or_else(|| "unknown checksum failure".to_string());
        let mut error = ReleaseError::verification_failed(
            request.package_name,
            request.version,
            request.target_key,
            &reason,
        );
        error.code = Some("ECHECKSUM");
        return Err(error.into());
    }

    let options = ExtractOptions {
        binary_name: &config.binary_name,
        include_tree_sitter_wasm: true,
    };
    let extracted = match extract_archive(partial_path, &config.temp_download_dir, &options) {
        Ok(path) => path,
        Err(error) => {
            // A complete archive that cannot be extracted is corrupt. Do not
            // resume it on the next attempt.
            remove_file_best_effort(partial_path);
            return Err(InstallError::Archive(error));
        }
    };

    remove_file_best_effort(partial_path);
    Ok(extracted)
}

fn set_executable(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

/// Download, verify, and extract the release binary into the temp download
/// directory. The binary is not installed until `install_staged_binary` runs.
pub async fn stage_binary<E, F>(
    request: &StageRequest<'_>,
    get_env: &E,
    mut on_progress: F,
) -> Result<StagedBinary, InstallError>
where
    E: Fn(&str) -> Option<String>,
    F: FnMut(Progress),
{
    let config = request.config;

    // Before anything is built from it: the version becomes a URL path
    // segment and part of a file name below.
    if !is_strict_release_version(request.version) {
        let mut error = ReleaseError::bad_version(request.package_name, request.version);
        error.target = Some(request.target_key.to_string());
        return Err(error.into());
    }

    let archive_name = stage_archive_name(
        request.package_name,
        request.platform,
        request.arch,
        request.target_key,
        Some(request.version),
    )?;

    // Resolved before the download so an unverifiable release is refused
    // without spending the bandwidth.
    let checksums = resolve_binary_checksums(
        request.package_name,
        request.version,
        request.provided_checksums,
        request.wrapper_version,
        request.own_checksums,
        request.client,
        get_env,
    )
    .await;
    let expected = expected_checksum(
        request.package_name,
        request.version,
        request.target_key,
        checksums.as_ref(),
    )?;

    let configured_origin = get_env("NEXT_PUBLIC_CODEBUFF_APP_URL");
    let (download_origin, warning) = resolve_download_origin(configured_origin.as_deref());
    if let Some(warning) = warning {
        eprintln!("⚠️  {warning}");
    }
    let download_url = release_download_url(&download_origin, request.version, &archive_name);

    fs::create_dir_all(&config.config_dir)?;
    let partial_path = partial_archive_path(
        &config.config_dir,
        request.package_name,
        request.version,
        request.target_key,
    )
    .map_err(InstallError::Other)?;

    let max_attempts = config.download_max_attempts.max(1);
    let base_delay = default_base_delay();
    let mut attempt = 1u32;

    let temp_binary_path = loop {
        match download_attempt(
            request,
            &download_url,
            &expected,
            &partial_path,
            get_env,
            &mut on_progress,
        )
        .await
        {
            Ok(path) => break path,
            Err(error) => {
                if attempt >= max_attempts || !error.is_retryable() {
                    let _ = fs::remove_dir_all(&config.temp_download_dir);
                    return Err(error);
                }
                let factor = 1u32 << (attempt - 1).min(31);
                let delay = base_delay.saturating_mul(factor);
                if !request.quiet {
                    eprintln!(
                        "Download interrupted. Retrying in {}s ({}/{max_attempts})...",
                        delay.as_secs(),
                        attempt + 1
                    );
                }
                tokio::time::sleep(delay).await;
                attempt += 1;
            }
        }
    };

    if let Err(error) = set_executable(&temp_binary_path) {
        let _ = fs::remove_dir_all(&config.temp_download_dir);
        return Err(error.into());
    }

    Ok(StagedBinary {
        temp_binary_path,
        version: request.version.to_string(),
        target_key: request.target_key.to_string(),
    })
}

#[derive(Debug)]
struct Replacement {
    backup_path: Option<PathBuf>,
    target_path: PathBuf,
}

fn backup_path_for(target: &Path, index: usize) -> PathBuf {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    let file_name = target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    target.with_file_name(format!("{file_name}.old.{timestamp}.{index}"))
}

fn replace_file_with_rollback(
    source: &Path,
    target: &Path,
    replacements: &mut Vec<Replacement>,
) -> io::Result<()> {
    let backup_path = target
        .exists()
        .then(|| backup_path_for(target, replacements.len()));

    if let Some(backup) = &backup_path {
        fs::rename(target, backup)?;
    }

    if let Err(error) = fs::rename(source, target) {
        if let Some(backup) = &backup_path
            && backup.exists()
        {
            let _ = fs::rename(backup, target);
        }
        return Err(error);
    }

    replacements.push(Replacement {
        backup_path,
        target_path: target.to_path_buf(),
    });
    Ok(())
}

fn rollback_replacements(replacements: &mut Vec<Replacement>) {
    for replacement in replacements.drain(..).rev() {
        let _ = fs::remove_file(&replacement.target_path);
        if let Some(backup) = &replacement.backup_path
            && backup.exists()
        {
            let _ = fs::rename(backup, &replacement.target_path);
        }
    }
}

fn commit_replacements(replacements: &[Replacement]) {
    for replacement in replacements {
        if let Some(backup) = &replacement.backup_path {
            // The replacement is already committed. A stale backup is safer
            // than rolling back a working install because cleanup failed.
            let _ = fs::remove_file(backup);
        }
    }
}

fn metadata_temp_path(metadata_path: &Path) -> PathBuf {
    let file_name = metadata_path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    metadata_path.with_file_name(format!("{file_name}.new.{}", std::process::id()))
}

/// Move a staged binary (and `tree-sitter.wasm`, when present) into place,
/// write the metadata file, and roll everything back on failure.
pub fn install_staged_binary(
    staged: &StagedBinary,
    config: &Config,
    options: &InstallOptions,
) -> Result<InstallReport, InstallError> {
    fs::create_dir_all(&config.config_dir)?;

    let staging_dir = staged
        .temp_binary_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| config.temp_download_dir.clone());
    let wasm_source = staging_dir.join(TREE_SITTER_WASM);
    let wasm_target = config.config_dir.join(TREE_SITTER_WASM);
    let metadata_temp = metadata_temp_path(&config.metadata_path);
    let metadata = Metadata {
        version: staged.version.clone(),
        target: staged.target_key.clone(),
    };

    let mut replacements = Vec::new();
    let outcome = (|| -> Result<bool, InstallError> {
        write_metadata(&metadata_temp, &metadata)?;
        replace_file_with_rollback(
            &staged.temp_binary_path,
            &config.binary_path,
            &mut replacements,
        )?;

        let mut wasm_installed = false;
        if wasm_source.exists() {
            replace_file_with_rollback(&wasm_source, &wasm_target, &mut replacements)?;
            wasm_installed = true;
        }

        replace_file_with_rollback(&metadata_temp, &config.metadata_path, &mut replacements)?;
        commit_replacements(&replacements);
        Ok(wasm_installed)
    })();

    remove_file_best_effort(&metadata_temp);

    match outcome {
        Ok(wasm_installed) => {
            if staging_dir.exists() {
                let _ = fs::remove_dir_all(&staging_dir);
            }
            Ok(InstallReport {
                binary_path: config.binary_path.clone(),
                wasm_installed,
                metadata_path: config.metadata_path.clone(),
            })
        }
        Err(error) => {
            rollback_replacements(&mut replacements);
            if !options.keep_staging_on_failure && staging_dir.exists() {
                let _ = fs::remove_dir_all(&staging_dir);
            }
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::read_metadata;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "freebuff-install-test-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp root");
        dir
    }

    #[test]
    fn install_moves_binary_wasm_and_metadata() {
        let root = temp_root("ok");
        let config = Config::new("freebuff", "linux", &root, 7, false);
        let staging = config.temp_download_dir.clone();
        fs::create_dir_all(&staging).expect("create staging");
        fs::write(staging.join("freebuff"), b"binary").expect("write binary");
        fs::write(staging.join("tree-sitter.wasm"), b"wasm").expect("write wasm");

        let staged = StagedBinary {
            temp_binary_path: staging.join("freebuff"),
            version: "0.2.39".to_string(),
            target_key: "linux-x64".to_string(),
        };

        let report = install_staged_binary(&staged, &config, &InstallOptions::default())
            .expect("install succeeds");
        assert!(report.wasm_installed);
        assert_eq!(fs::read(&config.binary_path).expect("read binary"), b"binary");
        assert_eq!(
            fs::read(config.config_dir.join("tree-sitter.wasm")).expect("read wasm"),
            b"wasm"
        );
        let metadata = read_metadata(&config.metadata_path).expect("metadata written");
        assert_eq!(metadata.version, "0.2.39");
        assert_eq!(metadata.target, "linux-x64");
        assert!(!staging.exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn install_without_wasm_still_succeeds() {
        let root = temp_root("nowasm");
        let config = Config::new("freebuff", "linux", &root, 8, false);
        let staging = config.temp_download_dir.clone();
        fs::create_dir_all(&staging).expect("create staging");
        fs::write(staging.join("freebuff"), b"binary").expect("write binary");

        let staged = StagedBinary {
            temp_binary_path: staging.join("freebuff"),
            version: "0.2.39".to_string(),
            target_key: "linux-x64".to_string(),
        };

        let report = install_staged_binary(&staged, &config, &InstallOptions::default())
            .expect("install succeeds");
        assert!(!report.wasm_installed);
        assert!(config.binary_path.exists());
        assert!(!config.config_dir.join("tree-sitter.wasm").exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn commit_removes_backups() {
        let root = temp_root("commit");
        let source = root.join("new");
        let target = root.join("current");
        fs::write(&source, b"new").expect("write source");
        fs::write(&target, b"old").expect("write target");

        let mut replacements = Vec::new();
        replace_file_with_rollback(&source, &target, &mut replacements).expect("replace");
        assert_eq!(fs::read(&target).expect("read target"), b"new");
        assert_eq!(replacements.len(), 1);
        let backup = replacements[0].backup_path.clone().expect("backup path");
        assert!(backup.exists());

        commit_replacements(&replacements);
        assert!(!backup.exists());
        assert_eq!(fs::read(&target).expect("read target"), b"new");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rollback_restores_original_files() {
        let root = temp_root("rollback");
        let source = root.join("new");
        let target = root.join("current");
        fs::write(&source, b"new").expect("write source");
        fs::write(&target, b"old").expect("write target");

        let mut replacements = Vec::new();
        replace_file_with_rollback(&source, &target, &mut replacements).expect("replace");
        rollback_replacements(&mut replacements);

        assert_eq!(fs::read(&target).expect("read target"), b"old");
        assert!(replacements.is_empty());

        let _ = fs::remove_dir_all(&root);
    }
}
