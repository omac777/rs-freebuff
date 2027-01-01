//! Per-project private state files keyed by the canonical project root.
//!
//! Port of `cli/src/utils/private-state.ts`.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrivateStateFile {
    pub directory: PathBuf,
    pub key: String,
    pub target: PathBuf,
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Resolve the private state file path for a project root.
pub fn private_state_file(
    directory: impl AsRef<Path>,
    project_root: impl AsRef<Path>,
) -> io::Result<PrivateStateFile> {
    let directory = directory.as_ref().to_path_buf();
    let canonical_root = fs::canonicalize(project_root.as_ref())?;
    let key = sha256_hex(canonical_root.to_string_lossy().as_bytes());
    let target = directory.join(format!("{key}.json"));
    Ok(PrivateStateFile {
        directory,
        key,
        target,
    })
}

/// Write `value` to `target` atomically through a private temporary file.
pub fn atomic_private_write(
    directory: &Path,
    key: &str,
    target: &Path,
    value: &str,
) -> io::Result<()> {
    fs::create_dir_all(directory)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(directory, fs::Permissions::from_mode(0o700));
    }
    let temporary = directory.join(format!(".{}.{}.tmp", key, uuid::Uuid::new_v4()));
    let result = (|| -> io::Result<()> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        let mut file = options.open(&temporary)?;
        file.write_all(value.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, target)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_by_canonical_root() {
        let dir = std::env::temp_dir().join(format!(
            "rs-freebuff-private-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let state = private_state_file(&dir, &dir).unwrap();
        assert_eq!(state.key.len(), 64);
        assert!(state.target.ends_with(format!("{}.json", state.key)));
        atomic_private_write(
            &state.directory,
            &state.key,
            &state.target,
            "{\"ok\":true}",
        )
        .unwrap();
        assert_eq!(fs::read_to_string(&state.target).unwrap(), "{\"ok\":true}");
        let _ = fs::remove_dir_all(&dir);
    }
}
