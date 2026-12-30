//! Release archive extraction ported from `launcher.js`, built on `flate2`
//! and `tar`.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use flate2::read::GzDecoder;
use tar::{Archive, EntryType};
use thiserror::Error;

const TREE_SITTER_WASM: &str = "tree-sitter.wasm";

#[derive(Debug, Clone, Copy)]
pub struct ExtractOptions<'a> {
    pub binary_name: &'a str,
    pub include_tree_sitter_wasm: bool,
}

#[derive(Debug, Error)]
pub enum ArchiveError {
    #[error("archive extraction failed: {0}")]
    Io(#[from] io::Error),
    #[error("Binary not found after extraction. Expected: {expected}, Available files: {available}")]
    BinaryMissing { expected: String, available: String },
}

/// Admit only the files a release archive is known to contain, as plain
/// files at the archive root. Anything else is dropped.
pub fn is_allowed_archive_entry(
    entry_path: &str,
    entry_type: EntryType,
    options: &ExtractOptions<'_>,
) -> bool {
    if entry_type != EntryType::Regular {
        return false;
    }
    let normalized = normalize_entry_path(entry_path);
    normalized == options.binary_name
        || (options.include_tree_sitter_wasm && normalized == TREE_SITTER_WASM)
}

fn normalize_entry_path(path: &str) -> &str {
    let mut normalized = path;
    while let Some(rest) = normalized.strip_prefix("./") {
        normalized = rest;
    }
    normalized
}

fn list_file_names(directory: &Path) -> String {
    let Ok(entries) = fs::read_dir(directory) else {
        return String::new();
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Extract the allowlisted files from a gzipped tar archive into `destination`
/// and return the path of the binary.
pub fn extract_archive(
    archive_path: &Path,
    destination: &Path,
    options: &ExtractOptions<'_>,
) -> Result<PathBuf, ArchiveError> {
    fs::create_dir_all(destination)?;

    let file = File::open(archive_path)?;
    let decoder = GzDecoder::new(file);
    let mut archive = Archive::new(decoder);

    for entry in archive.entries()? {
        let mut entry = entry?;
        let entry_type = entry.header().entry_type();
        let path = entry.path()?.to_string_lossy().into_owned();
        if !is_allowed_archive_entry(&path, entry_type, options) {
            continue;
        }
        // `unpack_in` refuses absolute and parent-traversing paths.
        entry.unpack_in(destination)?;
    }

    let binary_path = destination.join(options.binary_name);
    if !binary_path.exists() {
        return Err(ArchiveError::BinaryMissing {
            expected: options.binary_name.to_string(),
            available: list_file_names(destination),
        });
    }
    Ok(binary_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use std::io::Write;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn options() -> ExtractOptions<'static> {
        ExtractOptions {
            binary_name: "freebuff",
            include_tree_sitter_wasm: true,
        }
    }

    fn temp_dir() -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "freebuff-archive-test-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn binary_at_root_is_allowed() {
        assert!(is_allowed_archive_entry(
            "freebuff",
            EntryType::Regular,
            &options()
        ));
    }

    #[test]
    fn leading_dot_slash_is_removed_before_matching() {
        assert!(is_allowed_archive_entry(
            "././freebuff",
            EntryType::Regular,
            &options()
        ));
    }

    #[test]
    fn tree_sitter_wasm_follows_the_flag() {
        let with_wasm = options();
        assert!(is_allowed_archive_entry(
            "tree-sitter.wasm",
            EntryType::Regular,
            &with_wasm
        ));
        let without_wasm = ExtractOptions {
            binary_name: "freebuff",
            include_tree_sitter_wasm: false,
        };
        assert!(!is_allowed_archive_entry(
            "tree-sitter.wasm",
            EntryType::Regular,
            &without_wasm
        ));
    }

    #[test]
    fn nested_paths_and_other_names_are_rejected() {
        assert!(!is_allowed_archive_entry(
            "bin/freebuff",
            EntryType::Regular,
            &options()
        ));
        assert!(!is_allowed_archive_entry(
            "../freebuff",
            EntryType::Regular,
            &options()
        ));
        assert!(!is_allowed_archive_entry(
            "README.md",
            EntryType::Regular,
            &options()
        ));
    }

    #[test]
    fn non_regular_entries_are_rejected() {
        assert!(!is_allowed_archive_entry(
            "freebuff",
            EntryType::Symlink,
            &options()
        ));
        assert!(!is_allowed_archive_entry(
            "freebuff",
            EntryType::Directory,
            &options()
        ));
    }

    #[test]
    fn extracts_binary_and_ignores_other_entries() {
        let dir = temp_dir();
        let archive_path = dir.join("release.tar.gz");

        let tar_bytes = {
            let encoder = GzEncoder::new(Vec::new(), Compression::default());
            let mut builder = tar::Builder::new(encoder);

            let mut binary_header = tar::Header::new_gnu();
            binary_header.set_size(3);
            binary_header.set_mode(0o755);
            binary_header.set_cksum();
            builder
                .append_data(&mut binary_header, "freebuff", &b"abc"[..])
                .expect("append binary");

            let mut other_header = tar::Header::new_gnu();
            other_header.set_size(4);
            other_header.set_mode(0o644);
            other_header.set_cksum();
            builder
                .append_data(&mut other_header, "evil.sh", &b"evil"[..])
                .expect("append other");

            let encoder = builder.into_inner().expect("finish tar");
            encoder.finish().expect("finish gzip")
        };
        let mut file = File::create(&archive_path).expect("create archive");
        file.write_all(&tar_bytes).expect("write archive");
        drop(file);

        let destination = dir.join("out");
        let binary = extract_archive(&archive_path, &destination, &options())
            .expect("extract archive");
        assert_eq!(fs::read(&binary).expect("read binary"), b"abc");
        assert!(!destination.join("evil.sh").exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
