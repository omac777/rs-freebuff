//! Atomic durable file writes for chat transcripts and run state.
//!
//! Port of `cli/src/utils/write-file-atomic.ts`.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;

/// Owner read/write only.
pub const PRIVATE_FILE_MODE: u32 = 0o600;

fn temp_path_for(file_path: &Path) -> PathBuf {
    let extension = file_path
        .extension()
        .map(|value| value.to_string_lossy().to_string())
        .unwrap_or_default();
    let stem = file_path
        .file_stem()
        .map(|value| value.to_string_lossy().to_string())
        .unwrap_or_default();
    let suffix = format!(
        ".{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4()
    );
    let name = if extension.is_empty() {
        format!("{stem}{suffix}")
    } else {
        format!("{stem}.{extension}{suffix}")
    };
    file_path
        .parent()
        .map(|parent| parent.join(&name))
        .unwrap_or_else(|| PathBuf::from(name))
}

fn open_private_new(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(PRIVATE_FILE_MODE);
    options.open(path)
}

fn sync_directory(directory: &Path) {
    let _ = File::open(directory).and_then(|file| file.sync_all());
}

fn write_atomic_blocking(file_path: &Path, data: &str) -> io::Result<()> {
    let tmp_path = temp_path_for(file_path);
    let result = (|| -> io::Result<()> {
        let mut file = open_private_new(&tmp_path)?;
        file.write_all(data.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp_path, file_path)?;
        if let Some(parent) = file_path.parent() {
            sync_directory(parent);
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    result
}

/// Write a file atomically and durably.
pub fn write_file_atomic(file_path: &Path, data: &str) -> io::Result<()> {
    write_atomic_blocking(file_path, data)
}

/// Async counterpart to `write_file_atomic`.
pub async fn write_file_atomic_async(file_path: &Path, data: &str) -> io::Result<()> {
    let path = file_path.to_path_buf();
    let data = data.to_string();
    tokio::task::spawn_blocking(move || write_atomic_blocking(&path, &data))
        .await
        .map_err(io::Error::other)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_private_file_and_cleans_temp() {
        let dir = std::env::temp_dir().join(format!(
            "rs-freebuff-atomic-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("state.json");
        write_file_atomic(&target, "{\"a\":1}").unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "{\"a\":1}");
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}
