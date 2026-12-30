//! Small display helpers ported from `launcher.js`.

use std::path::{Path, PathBuf};

use crate::origin::is_strict_release_version;

pub fn format_bytes(bytes: u64) -> String {
    if bytes == 0 {
        return "0 B".to_string();
    }

    const K: f64 = 1024.0;
    let sizes = ["B", "KB", "MB", "GB"];
    let index = (((bytes as f64).ln() / K.ln()).floor() as usize).min(sizes.len() - 1);
    let value = ((bytes as f64) / K.powi(index as i32) * 10.0).round() / 10.0;
    let text = format!("{value:.1}");
    let text = text.strip_suffix(".0").unwrap_or(&text);
    format!("{text} {}", sizes[index])
}

pub fn progress_bar(percentage: u32, width: usize) -> String {
    let percentage = percentage.min(100);
    let filled = ((width as f64 * percentage as f64) / 100.0).round() as usize;
    let filled = filled.min(width);
    let empty = width - filled;
    format!("[{}{}]", "█".repeat(filled), "░".repeat(empty))
}

/// Path of the partial archive for a version and target. The version is
/// validated because it becomes part of the file name.
pub fn partial_archive_path(
    config_dir: &Path,
    package_name: &str,
    version: &str,
    target_key: &str,
) -> Result<PathBuf, String> {
    if !is_strict_release_version(version) {
        return Err(format!(
            "Invalid release version for an archive path: {version}"
        ));
    }
    Ok(config_dir.join(format!(
        ".{package_name}-{version}-{target_key}.tar.gz.part"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_zero_bytes() {
        assert_eq!(format_bytes(0), "0 B");
    }

    #[test]
    fn formats_kilobytes_and_megabytes() {
        assert_eq!(format_bytes(1024), "1 KB");
        assert_eq!(format_bytes(1536), "1.5 KB");
        assert_eq!(format_bytes(1024 * 1024), "1 MB");
    }

    #[test]
    fn progress_bar_fills_in_proportion() {
        assert_eq!(progress_bar(0, 4), "[░░░░]");
        assert_eq!(progress_bar(50, 4), "[██░░]");
        assert_eq!(progress_bar(100, 4), "[████]");
    }

    #[test]
    fn partial_archive_path_builds_hidden_file() {
        let path = partial_archive_path(
            Path::new("/tmp/config"),
            "freebuff",
            "0.2.39",
            "linux-x64",
        )
        .expect("valid version");
        assert_eq!(
            path,
            PathBuf::from("/tmp/config/.freebuff-0.2.39-linux-x64.tar.gz.part")
        );
    }

    #[test]
    fn partial_archive_path_rejects_unsafe_version() {
        let result = partial_archive_path(
            Path::new("/tmp/config"),
            "freebuff",
            "../evil",
            "linux-x64",
        );
        assert_eq!(
            result,
            Err("Invalid release version for an archive path: ../evil".to_string())
        );
    }
}
