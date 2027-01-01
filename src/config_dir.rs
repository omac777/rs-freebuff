//! CLI config directory resolution and permissions.
//!
//! Port of `cli/src/utils/config-dir.ts`.

use std::fs;
use std::path::{Path, PathBuf};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

/// Owner-only config directory mode.
pub const CONFIG_DIR_MODE: u32 = 0o700;

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Resolve the config directory; rejects a relative `FREEBUFF_CONFIG_DIR`.
pub fn try_get_config_dir() -> Result<PathBuf, String> {
    if let Ok(configured) = std::env::var("FREEBUFF_CONFIG_DIR")
        && !configured.is_empty()
    {
        if !Path::new(&configured).is_absolute() {
            return Err(
                "FREEBUFF_CONFIG_DIR must be an absolute path so CLI settings cannot be written relative to the current project."
                    .to_string(),
            );
        }
        return Ok(PathBuf::from(configured));
    }
    let environment = std::env::var("NEXT_PUBLIC_CB_ENVIRONMENT").unwrap_or_default();
    let dir_name = if environment.is_empty() || environment == "prod" {
        "manicode".to_string()
    } else {
        format!("manicode-{environment}")
    };
    Ok(home_dir().join(".config").join(dir_name))
}

/// Best-effort: clamp an existing config directory to owner-only.
pub fn tighten_config_dir_mode(config_dir: Option<&Path>) {
    let dir = match config_dir {
        Some(dir) => dir.to_path_buf(),
        None => match try_get_config_dir() {
            Ok(dir) => dir,
            Err(_) => return,
        },
    };
    #[cfg(unix)]
    {
        let Ok(metadata) = fs::metadata(&dir) else {
            return;
        };
        if !metadata.is_dir() {
            return;
        }
        let mode = metadata.permissions().mode() & 0o777;
        if mode != CONFIG_DIR_MODE {
            let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(CONFIG_DIR_MODE));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tightens_directory_mode() {
        let dir = std::env::temp_dir().join(format!(
            "rs-freebuff-config-dir-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        #[cfg(unix)]
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        tighten_config_dir_mode(Some(&dir));
        #[cfg(unix)]
        assert_eq!(
            fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            CONFIG_DIR_MODE
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
