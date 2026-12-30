//! Archive checksum verification ported from `launcher.js`.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::origin::is_sha256_hex;

const READ_BUFFER_BYTES: usize = 64 * 1024;

pub fn compute_file_sha256(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; READ_BUFFER_BYTES];

    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }

    Ok(format!("{:x}", hasher.finalize()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verification {
    pub ok: bool,
    pub actual: Option<String>,
    pub reason: Option<String>,
}

/// Compare a file against an expected sha256. Fails closed: a missing or
/// malformed expectation is a failure, never a pass.
pub fn verify_file_sha256(path: &Path, expected_sha256: Option<&str>) -> io::Result<Verification> {
    let Some(expected) = expected_sha256.filter(|value| is_sha256_hex(value)) else {
        return Ok(Verification {
            ok: false,
            actual: None,
            reason: Some("no sha256 checksum is published for this archive".to_string()),
        });
    };

    let actual = compute_file_sha256(path)?;
    let expected = expected.to_ascii_lowercase();
    if actual != expected {
        return Ok(Verification {
            ok: false,
            actual: Some(actual.clone()),
            reason: Some(format!(
                "sha256 mismatch: expected {expected}, downloaded {actual}"
            )),
        });
    }

    Ok(Verification {
        ok: true,
        actual: Some(actual),
        reason: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_file(content: &[u8]) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "freebuff-checksum-test-{}-{nanos}.bin",
            std::process::id()
        ));
        fs::write(&path, content).expect("write temp file");
        path
    }

    #[test]
    fn file_digest_matches_known_hash() {
        let path = temp_file(b"abc");
        let digest = compute_file_sha256(&path).expect("hash file");
        let _ = fs::remove_file(&path);
        assert_eq!(
            digest,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn matching_checksum_passes() {
        let path = temp_file(b"abc");
        let result = verify_file_sha256(
            &path,
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"),
        )
        .expect("verify file");
        let _ = fs::remove_file(&path);
        assert!(result.ok);
        assert_eq!(result.reason, None);
    }

    #[test]
    fn uppercase_expected_checksum_is_accepted() {
        let path = temp_file(b"abc");
        let result = verify_file_sha256(
            &path,
            Some("BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD"),
        )
        .expect("verify file");
        let _ = fs::remove_file(&path);
        assert!(result.ok);
    }

    #[test]
    fn mismatched_checksum_fails_with_reason() {
        let path = temp_file(b"abc");
        let result = verify_file_sha256(&path, Some(&"0".repeat(64))).expect("verify file");
        let _ = fs::remove_file(&path);
        assert!(!result.ok);
        assert!(
            result
                .reason
                .as_deref()
                .is_some_and(|reason| reason.starts_with("sha256 mismatch"))
        );
    }

    #[test]
    fn missing_or_malformed_checksum_fails_closed() {
        let path = temp_file(b"abc");
        let missing = verify_file_sha256(&path, None).expect("verify file");
        let malformed = verify_file_sha256(&path, Some("abc")).expect("verify file");
        let _ = fs::remove_file(&path);
        assert!(!missing.ok);
        assert!(!malformed.ok);
        assert_eq!(
            missing.reason.as_deref(),
            Some("no sha256 checksum is published for this archive")
        );
    }
}
