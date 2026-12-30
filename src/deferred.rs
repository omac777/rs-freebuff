//! Deferred update staging: `staged.json` manifests and orphan adoption from
//! `launcher.js`. A launcher that stages an update for install-on-exit writes a
//! manifest so a later launch can adopt the directory if the first launcher
//! died before installing it.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::checksum::{compute_file_sha256, verify_file_sha256};
use crate::config::Config;
use crate::install::{InstallError, InstallOptions, InstallReport, StagedBinary, install_staged_binary};
use crate::origin::is_strict_release_version;
use crate::target::{PLATFORM_TARGET_KEYS, is_target_allowed_for_machine};
use crate::version::compare_versions;

pub const STAGED_MANIFEST_NAME: &str = "staged.json";
const TREE_SITTER_WASM: &str = "tree-sitter.wasm";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedManifest {
    pub version: String,
    pub target_key: String,
    pub files: BTreeMap<String, String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct ManifestJson {
    version: String,
    target: String,
    files: BTreeMap<String, String>,
}

fn base_staging_dir_name(package_name: &str) -> String {
    format!(".{package_name}-download-temp")
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.chars().all(|c| c.is_ascii_hexdigit())
}

/// Return the owning pid of a deferred staging directory name such as
/// `.freebuff-download-temp-4242` or `.freebuff-download-temp-4242.adopting`.
pub fn parse_staging_dir_owner(name: &str, package_name: &str) -> Option<u32> {
    let prefix = format!("{}-", base_staging_dir_name(package_name));
    let rest = name.strip_prefix(&prefix)?;
    let digits = rest.strip_suffix(".adopting").unwrap_or(rest);
    if digits.is_empty() || digits.len() > 10 || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u32>().ok()
}

fn staging_manifest_path(staging_dir: &Path) -> PathBuf {
    staging_dir.join(STAGED_MANIFEST_NAME)
}

/// Record that a staged update is complete. Written last and renamed into
/// place, so a launcher killed mid-download leaves a directory with no
/// manifest, which is only deleted.
pub fn write_staged_manifest(staged: &StagedBinary, config: &Config) -> io::Result<()> {
    let staging_dir = staged
        .temp_binary_path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "staged binary has no parent"))?;
    let manifest_path = staging_manifest_path(staging_dir);
    let temp_path = manifest_path.with_extension("json.tmp");
    let result = (|| -> io::Result<()> {
        let mut files = BTreeMap::new();
        files.insert(
            config.binary_name.clone(),
            compute_file_sha256(&staged.temp_binary_path)?,
        );
        let wasm_path = staging_dir.join(TREE_SITTER_WASM);
        if wasm_path.exists() {
            files.insert(
                TREE_SITTER_WASM.to_string(),
                compute_file_sha256(&wasm_path)?,
            );
        }
        let manifest = ManifestJson {
            version: staged.version.clone(),
            target: staged.target_key.clone(),
            files,
        };
        let text = serde_json::to_string(&manifest)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        fs::write(&temp_path, text)?;
        fs::rename(&temp_path, &manifest_path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    result
}

/// Read and validate a staged manifest. Malformed, unsafe, or unknown-target
/// manifests are returned as None and treated as absent.
pub fn read_staged_manifest(staging_dir: &Path, config: &Config) -> Option<StagedManifest> {
    let text = fs::read_to_string(staging_manifest_path(staging_dir)).ok()?;
    let manifest: ManifestJson = serde_json::from_str(&text).ok()?;
    if !is_strict_release_version(&manifest.version) {
        return None;
    }
    if !PLATFORM_TARGET_KEYS.contains(&manifest.target.as_str()) {
        return None;
    }
    let binary_digest = manifest.files.get(&config.binary_name)?;
    if !is_sha256_hex(binary_digest) {
        return None;
    }
    if manifest.files.iter().any(|(name, digest)| {
        let allowed = name == &config.binary_name || name == TREE_SITTER_WASM;
        !allowed || !is_sha256_hex(digest)
    }) {
        return None;
    }
    Some(StagedManifest {
        version: manifest.version,
        target_key: manifest.target,
        files: manifest.files,
    })
}

/// True when every listed file exists with its recorded sha256 and no unlisted
/// file is present in the staging directory.
pub fn staged_files_match(staging_dir: &Path, manifest: &StagedManifest) -> bool {
    for (name, digest) in &manifest.files {
        let path = staging_dir.join(name);
        if !path.exists() {
            return false;
        }
        let Ok(verification) = verify_file_sha256(&path, Some(digest)) else {
            return false;
        };
        if !verification.ok {
            return false;
        }
    }
    let Ok(entries) = fs::read_dir(staging_dir) else {
        return false;
    };
    entries.filter_map(Result::ok).all(|entry| {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        name == STAGED_MANIFEST_NAME || manifest.files.contains_key(name.as_ref())
    })
}

/// Whether a process with this pid exists. EPERM still means it exists.
pub fn is_process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        // SAFETY: kill with signal 0 only checks for existence.
        let result = unsafe { libc::kill(pid as libc::pid_t, 0) };
        if result == 0 {
            return true;
        }
        std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(not(unix))]
    {
        // No cheap existence probe here; leave foreign directories alone.
        true
    }
}

fn remove_dir_quietly(dir: &Path) {
    let _ = fs::remove_dir_all(dir);
}

fn adopting_dir(config: &Config) -> PathBuf {
    let mut name = config
        .temp_download_dir
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_default();
    name.push(".adopting");
    config.temp_download_dir.with_file_name(name)
}

struct Orphan {
    dir: PathBuf,
    staged: Option<StagedManifest>,
}

fn orphan_sort_key(orphan: &Orphan) -> Option<&str> {
    orphan.staged.as_ref().map(|staged| staged.version.as_str())
}

fn sort_orphans(orphans: &mut [Orphan]) {
    orphans.sort_by(|a, b| {
        match (orphan_sort_key(a), orphan_sort_key(b)) {
            (Some(a_version), Some(b_version)) => compare_versions(b_version, a_version).cmp(&0),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        }
    });
}

/// Install an update a previous launcher downloaded but never installed, and
/// delete what dead launchers left behind. Runs before the binary starts.
/// Never fails the launch.
pub fn adopt_orphaned_staged_updates<E>(
    config: &Config,
    platform: &str,
    arch: &str,
    package_name: &str,
    has_avx2: bool,
    get_env: &E,
    installed_version: Option<&str>,
) -> Option<String>
where
    E: Fn(&str) -> Option<String>,
{
    adopt_with(
        config,
        platform,
        arch,
        package_name,
        has_avx2,
        get_env,
        installed_version,
        is_process_alive,
    )
}

#[allow(clippy::too_many_arguments)]
fn adopt_with<E, A>(
    config: &Config,
    platform: &str,
    arch: &str,
    package_name: &str,
    has_avx2: bool,
    get_env: &E,
    installed_version: Option<&str>,
    is_alive: A,
) -> Option<String>
where
    E: Fn(&str) -> Option<String>,
    A: Fn(u32) -> bool,
{
    if !config.defer_updates_until_exit {
        return None;
    }
    let entries = fs::read_dir(&config.config_dir).ok()?;
    let mut orphans = Vec::new();
    for entry in entries.filter_map(Result::ok) {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let Some(owner) = parse_staging_dir_owner(&name, package_name) else {
            continue;
        };
        // Our own pid was just assigned to us, so a directory under it is a
        // leftover from an earlier process that had the same pid.
        if owner != std::process::id() && is_alive(owner) {
            continue;
        }
        let dir = entry.path();
        let staged = read_staged_manifest(&dir, config);
        orphans.push(Orphan { dir, staged });
    }
    if orphans.is_empty() {
        return None;
    }

    sort_orphans(&mut orphans);

    let mut adopted_version: Option<String> = None;
    for orphan in orphans {
        let eligible = adopted_version.is_none()
            && orphan.staged.as_ref().is_some_and(|staged| {
                (installed_version.is_none()
                    || compare_versions(installed_version.unwrap_or_default(), &staged.version) < 0)
                    && is_target_allowed_for_machine(
                        platform,
                        arch,
                        |name| get_env(name),
                        package_name,
                        has_avx2,
                        &staged.target_key,
                    )
            });
        if eligible {
            let staged = orphan.staged.as_ref()?;
            let claimed_dir = adopting_dir(config);
            if fs::rename(&orphan.dir, &claimed_dir).is_err() {
                continue; // Another launcher claimed it first.
            }
            if staged_files_match(&claimed_dir, staged) {
                let staged_binary = StagedBinary {
                    temp_binary_path: claimed_dir.join(&config.binary_name),
                    version: staged.version.clone(),
                    target_key: staged.target_key.clone(),
                };
                let options = InstallOptions {
                    keep_staging_on_failure: true,
                };
                if install_staged_binary(&staged_binary, config, &options).is_ok() {
                    adopted_version = Some(staged.version.clone());
                }
            } else {
                remove_dir_quietly(&claimed_dir);
            }
            continue;
        }
        remove_dir_quietly(&orphan.dir);
    }

    adopted_version
}

/// Install a staged update at session exit. Skips it when a newer release was
/// already installed by another launcher. Returns Ok(None) when it was skipped.
pub fn install_pending_update(
    staged: &StagedBinary,
    config: &Config,
    current_version: Option<&str>,
) -> Result<Option<InstallReport>, InstallError> {
        if let Some(current) = current_version
        && compare_versions(current, &staged.version) >= 0
    {
        let _ = fs::remove_dir_all(&config.temp_download_dir);
        return Ok(None);
    }
    let options = InstallOptions {
        keep_staging_on_failure: true,
    };
    install_staged_binary(staged, config, &options).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        std::env::temp_dir().join(format!(
            "freebuff-deferred-test-{tag}-{}-{nanos}",
            std::process::id()
        ))
    }

    fn test_config(dir: &Path, pid: u32, defer: bool) -> Config {
        let home = dir.join("home");
        let config = Config::new("freebuff", "linux", &home, pid, defer);
        fs::create_dir_all(&config.temp_download_dir).expect("create staging dir");
        config
    }

    fn write_staged_file(dir: &Path, name: &str, contents: &[u8]) {
        fs::write(dir.join(name), contents).expect("write staged file");
    }

    #[test]
    fn staging_dir_owner_parses_plain_and_adopting_names() {
        assert_eq!(
            parse_staging_dir_owner(".freebuff-download-temp-4242", "freebuff"),
            Some(4242)
        );
        assert_eq!(
            parse_staging_dir_owner(".freebuff-download-temp-4242.adopting", "freebuff"),
            Some(4242)
        );
        assert_eq!(
            parse_staging_dir_owner(".freebuff-download-temp-abc", "freebuff"),
            None
        );
        assert_eq!(
            parse_staging_dir_owner(".freebuff-download-temp", "freebuff"),
            None
        );
    }

    #[test]
    fn staged_manifest_round_trips_and_validates() {
        let dir = temp_dir("manifest");
        let config = test_config(&dir, 7, true);
        let binary = config.temp_download_dir.join("freebuff");
        fs::write(&binary, b"binary").expect("write binary");
        let staged = StagedBinary {
            temp_binary_path: binary.clone(),
            version: "1.2.3".to_string(),
            target_key: "linux-x64".to_string(),
        };
        write_staged_manifest(&staged, &config).expect("write manifest");
        let manifest = read_staged_manifest(&config.temp_download_dir, &config).expect("manifest");
        assert_eq!(manifest.version, "1.2.3");
        assert_eq!(manifest.target_key, "linux-x64");
        assert_eq!(
            manifest.files.get("freebuff"),
            Some(&compute_file_sha256(&binary).expect("sha"))
        );

        // A manifest naming a non-hex digest is rejected.
        let bad_dir = temp_dir("badmanifest");
        let config = test_config(&bad_dir, 8, true);
        fs::write(
            config.temp_download_dir.join(STAGED_MANIFEST_NAME),
            r###"{"version":"1.2.3","target":"linux-x64","files":{"freebuff":"nothex"}}"###,
        )
        .expect("write bad manifest");
        assert!(read_staged_manifest(&config.temp_download_dir, &config).is_none());
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&bad_dir);
    }

    #[test]
    fn staged_files_match_rejects_tampering_and_extra_files() {
        let dir = temp_dir("match");
        let config = test_config(&dir, 9, true);
        let binary = config.temp_download_dir.join("freebuff");
        fs::write(&binary, b"binary").expect("write binary");
        let staged = StagedBinary {
            temp_binary_path: binary.clone(),
            version: "1.2.3".to_string(),
            target_key: "linux-x64".to_string(),
        };
        write_staged_manifest(&staged, &config).expect("write manifest");
        let manifest = read_staged_manifest(&config.temp_download_dir, &config).expect("manifest");
        assert!(staged_files_match(&config.temp_download_dir, &manifest));

        write_staged_file(&config.temp_download_dir, "extra", b"x");
        assert!(!staged_files_match(&config.temp_download_dir, &manifest));
        fs::remove_file(config.temp_download_dir.join("extra")).expect("remove extra");
        fs::write(&binary, b"tampered").expect("tamper");
        assert!(!staged_files_match(&config.temp_download_dir, &manifest));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn adoption_installs_newest_dead_launcher_stage_and_cleans_rest() {
        let dir = temp_dir("adopt");
        let home = dir.join("home");
        let config = Config::new("freebuff", "linux", &home, 77, true);
        fs::create_dir_all(&config.config_dir).expect("config dir");

        // Older staged update.
        let older = config.config_dir.join(".freebuff-download-temp-1001");
        fs::create_dir_all(&older).expect("older dir");
        write_staged_file(&older, "freebuff", b"older-binary");
        let staged = StagedBinary {
            temp_binary_path: older.join("freebuff"),
            version: "1.0.0".to_string(),
            target_key: "linux-x64".to_string(),
        };
        write_staged_manifest(&staged, &config).expect("older manifest");

        // Newer staged update with a different pid.
        let newer = config.config_dir.join(".freebuff-download-temp-1002");
        fs::create_dir_all(&newer).expect("newer dir");
        write_staged_file(&newer, "freebuff", b"newer-binary");
        let staged = StagedBinary {
            temp_binary_path: newer.join("freebuff"),
            version: "2.0.0".to_string(),
            target_key: "linux-x64".to_string(),
        };
        write_staged_manifest(&staged, &config).expect("newer manifest");

        let get_env = |_name: &str| None;
        let adopted = adopt_with(
            &config,
            "linux",
            "x64",
            "freebuff",
            true,
            &get_env,
            None,
            |_pid| false,
        );
        assert_eq!(adopted.as_deref(), Some("2.0.0"));
        assert!(config.binary_path.exists());
        assert_eq!(
            fs::read(&config.binary_path).expect("read installed"),
            b"newer-binary"
        );
        assert!(!older.exists());
        assert!(!newer.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn live_owner_and_non_deferred_config_skip_adoption() {
        let dir = temp_dir("live");
        let home = dir.join("home");
        let config = Config::new("freebuff", "linux", &home, 88, true);
        let live = config.config_dir.join(".freebuff-download-temp-5555");
        fs::create_dir_all(&live).expect("live dir");
        write_staged_file(&live, "freebuff", b"binary");
        let staged = StagedBinary {
            temp_binary_path: live.join("freebuff"),
            version: "2.0.0".to_string(),
            target_key: "linux-x64".to_string(),
        };
        write_staged_manifest(&staged, &config).expect("manifest");
        let get_env = |_name: &str| None;
        let adopted = adopt_with(
            &config,
            "linux",
            "x64",
            "freebuff",
            true,
            &get_env,
            None,
            |pid| pid == 5555,
        );
        assert!(adopted.is_none());
        assert!(live.exists());

        let non_deferred = Config::new("freebuff", "linux", &home, 89, false);
        assert!(
            adopt_with(
                &non_deferred,
                "linux",
                "x64",
                "freebuff",
                true,
                &get_env,
                None,
                |_pid| false,
            )
            .is_none()
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
