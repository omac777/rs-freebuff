//! Installed-binary metadata ported from `launcher.js`.

use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Metadata {
    pub version: String,
    pub target: String,
}

impl Metadata {
    pub fn version(&self) -> Option<&str> {
        if self.version.is_empty() {
            None
        } else {
            Some(self.version.as_str())
        }
    }
}

pub fn read_metadata(path: &Path) -> Option<Metadata> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn write_metadata(path: &Path, metadata: &Metadata) -> io::Result<()> {
    let text = serde_json::to_string_pretty(metadata)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    fs::write(path, text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_path() -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        std::env::temp_dir().join(format!(
            "freebuff-metadata-test-{}-{nanos}.json",
            std::process::id()
        ))
    }

    #[test]
    fn metadata_round_trips_through_json() {
        let path = temp_path();
        let metadata = Metadata {
            version: "0.2.39".to_string(),
            target: "linux-x64".to_string(),
        };
        write_metadata(&path, &metadata).expect("write metadata");
        let read = read_metadata(&path).expect("read metadata");
        let _ = fs::remove_file(&path);
        assert_eq!(read, metadata);
        assert_eq!(read.version(), Some("0.2.39"));
    }

    #[test]
    fn missing_or_malformed_metadata_is_none() {
        let path = temp_path();
        assert!(read_metadata(&path).is_none());
        fs::write(&path, "not json").expect("write malformed metadata");
        assert!(read_metadata(&path).is_none());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn empty_version_is_treated_as_missing() {
        let metadata = Metadata {
            version: String::new(),
            target: "linux-x64".to_string(),
        };
        assert_eq!(metadata.version(), None);
    }
}
