//! CPU feature cache ported from `launcher.js`: the persisted AVX2 verdict
//! keeps a machine without AVX2 off the optimized build.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const CPU_FEATURE_CACHE_FILE: &str = "cpu-features.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CpuFeatureRecord {
    pub avx2: bool,
    #[serde(default)]
    pub evidence: Option<String>,
}

impl CpuFeatureRecord {
    fn from_value(value: &Value) -> Option<Self> {
        let avx2 = value.get("avx2")?.as_bool()?;
        let evidence = value
            .get("evidence")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .map(str::to_string);
        Some(Self { avx2, evidence })
    }
}

pub fn cache_path(config_dir: &Path) -> PathBuf {
    config_dir.join(CPU_FEATURE_CACHE_FILE)
}

/// Read the record. Evidence is None on a record written by an older launcher.
pub fn read_cpu_feature_record(config_dir: &Path) -> Option<CpuFeatureRecord> {
    let text = fs::read_to_string(cache_path(config_dir)).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    CpuFeatureRecord::from_value(&value)
}

pub fn read_cached_avx2(config_dir: &Path) -> Option<bool> {
    read_cpu_feature_record(config_dir).map(|record| record.avx2)
}

pub fn write_cpu_feature_record(
    config_dir: &Path,
    avx2: bool,
    evidence: &str,
) -> io::Result<()> {
    fs::create_dir_all(config_dir)?;
    let record = CpuFeatureRecord {
        avx2,
        evidence: Some(evidence.to_string()),
    };
    let text = serde_json::to_string(&record)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    fs::write(cache_path(config_dir), text)
}

pub fn clear_cpu_feature_record(config_dir: &Path) -> io::Result<()> {
    match fs::remove_file(cache_path(config_dir)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "freebuff-cpu-record-test-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp root");
        dir
    }

    #[test]
    fn record_round_trips() {
        let dir = temp_root("roundtrip");
        write_cpu_feature_record(&dir, false, "crash").expect("write record");
        let record = read_cpu_feature_record(&dir).expect("read record");
        assert!(!record.avx2);
        assert_eq!(record.evidence.as_deref(), Some("crash"));
        assert_eq!(read_cached_avx2(&dir), Some(false));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_or_malformed_record_is_none() {
        let dir = temp_root("missing");
        assert_eq!(read_cpu_feature_record(&dir), None);
        fs::write(cache_path(&dir), "not json").expect("write bad record");
        assert_eq!(read_cpu_feature_record(&dir), None);
        fs::write(cache_path(&dir), r###"{"avx2":"no"}"###).expect("write bad avx2 type");
        assert_eq!(read_cpu_feature_record(&dir), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_record_without_evidence_reads_as_none_evidence() {
        let dir = temp_root("old");
        fs::write(cache_path(&dir), r###"{"avx2":false}"###).expect("write old record");
        let record = read_cpu_feature_record(&dir).expect("read old record");
        assert!(!record.avx2);
        assert_eq!(record.evidence, None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn clearing_missing_record_is_ok() {
        let dir = temp_root("clear");
        assert!(clear_cpu_feature_record(&dir).is_ok());
        write_cpu_feature_record(&dir, false, "crash").expect("write record");
        assert!(clear_cpu_feature_record(&dir).is_ok());
        assert!(read_cpu_feature_record(&dir).is_none());
        let _ = fs::remove_dir_all(&dir);
    }
}
