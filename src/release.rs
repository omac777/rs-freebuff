//! Release validation, checksum lookup, and registry data ported from
//! `launcher.js`.

use std::collections::BTreeMap;

use serde_json::Value;
use thiserror::Error;

use crate::download::{ClientConfig, get_text_async};
use crate::origin::{is_sha256_hex, is_strict_release_version};
use crate::target::{archive_file_name, binary_file_name, is_known_target};

pub const NPM_REGISTRY_ORIGIN: &str = "https://registry.npmjs.org";

pub type BinaryChecksums = BTreeMap<String, String>;

#[derive(Debug, Error)]
#[error("{message}")]
pub struct ReleaseError {
    pub message: String,
    pub code: Option<&'static str>,
    pub stage: &'static str,
    pub retryable: bool,
    pub version: Option<String>,
    pub target: Option<String>,
}

impl ReleaseError {
    pub fn bad_version(package_name: &str, version: &str) -> Self {
        let shown: String = format!("{version:?}").chars().take(80).collect();
        Self {
            message: format!(
                "Refusing to download {package_name}: {shown} is not a release version."
            ),
            code: Some("EBADVERSION"),
            stage: "version_check",
            retryable: false,
            version: None,
            target: None,
        }
    }

    pub fn unsupported_platform(platform: &str, arch: &str, version: Option<&str>, target: &str) -> Self {
        Self {
            message: format!("Unsupported platform: {platform} {arch}"),
            code: None,
            stage: "platform_check",
            retryable: false,
            version: version.map(str::to_string),
            target: Some(target.to_string()),
        }
    }

    pub fn verification_failed(
        package_name: &str,
        version: &str,
        target: &str,
        reason: &str,
    ) -> Self {
        Self {
            message: format!(
                "Downloaded {package_name} {version} ({target}) failed verification: {reason}"
            ),
            code: Some("ECHECKSUM"),
            stage: "checksum",
            retryable: false,
            version: Some(version.to_string()),
            target: Some(target.to_string()),
        }
    }

    pub fn missing_checksum(package_name: &str, version: &str, target: &str) -> Self {
        Self {
            message: format!(
                "No sha256 checksum is published for {package_name} {version} ({target}); refusing to install an unverifiable binary."
            ),
            code: Some("ECHECKSUM"),
            stage: "checksum",
            retryable: false,
            version: Some(version.to_string()),
            target: Some(target.to_string()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryRelease {
    pub version: String,
    pub binary_checksums: Option<BinaryChecksums>,
}

/// The checksum map published for a release, or None when the document does
/// not carry one.
pub fn read_binary_checksums(package_data: &Value) -> Option<BinaryChecksums> {
    let checksums = package_data.get("binaryChecksums")?.as_object()?;
    Some(
        checksums
            .iter()
            .filter_map(|(key, value)| value.as_str().map(|text| (key.clone(), text.to_string())))
            .collect(),
    )
}

pub fn parse_registry_release(body: &str) -> Option<RegistryRelease> {
    let value: Value = serde_json::from_str(body).ok()?;
    let version = value.get("version")?.as_str()?;
    if !is_strict_release_version(version) {
        return None;
    }
    Some(RegistryRelease {
        version: version.to_string(),
        binary_checksums: read_binary_checksums(&value),
    })
}

/// Percent-encode like JavaScript's `encodeURIComponent`.
pub fn encode_uri_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let ch = byte as char;
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | '!' | '~' | '*' | '\'' | '(' | ')') {
            out.push(ch);
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

pub fn registry_url(package_name: &str, version_or_tag: &str) -> String {
    format!(
        "{NPM_REGISTRY_ORIGIN}/{package_name}/{}",
        encode_uri_component(version_or_tag)
    )
}

pub async fn fetch_registry_release<E: Fn(&str) -> Option<String>>(
    package_name: &str,
    version_or_tag: &str,
    config: &ClientConfig,
    get_env: &E,
) -> Option<RegistryRelease> {
    let url = registry_url(package_name, version_or_tag);
    let (status, body) = get_text_async(&url, config, get_env).await.ok()?;
    if status != 200 {
        return None;
    }
    parse_registry_release(&body)
}

/// Checksum maps the caller already holds: one passed in, or the wrapper's
/// own map when the versions match.
pub fn select_local_checksums(
    version: &str,
    provided: Option<&BinaryChecksums>,
    wrapper_version: Option<&str>,
    own: Option<&BinaryChecksums>,
) -> Option<BinaryChecksums> {
    if let Some(provided) = provided {
        return Some(provided.clone());
    }
    if let (Some(wrapper_version), Some(own)) = (wrapper_version, own)
        && version == wrapper_version
    {
        return Some(own.clone());
    }
    None
}

pub async fn resolve_binary_checksums<E: Fn(&str) -> Option<String>>(
    package_name: &str,
    version: &str,
    provided: Option<&BinaryChecksums>,
    wrapper_version: Option<&str>,
    own: Option<&BinaryChecksums>,
    config: &ClientConfig,
    get_env: &E,
) -> Option<BinaryChecksums> {
    if let Some(local) = select_local_checksums(version, provided, wrapper_version, own) {
        return Some(local);
    }
    let release = fetch_registry_release(package_name, version, config, get_env).await?;
    release.binary_checksums
}

/// Expected sha256 for `target_key`, refusing an unverifiable release.
pub fn expected_checksum(
    package_name: &str,
    version: &str,
    target_key: &str,
    checksums: Option<&BinaryChecksums>,
) -> Result<String, ReleaseError> {
    match checksums.and_then(|map| map.get(target_key)) {
        Some(value) if is_sha256_hex(value) => Ok(value.to_ascii_lowercase()),
        _ => Err(ReleaseError::missing_checksum(package_name, version, target_key)),
    }
}

/// Archive filename for a target, refusing an unknown platform target.
pub fn stage_archive_name(
    package_name: &str,
    platform: &str,
    arch: &str,
    target_key: &str,
    version: Option<&str>,
) -> Result<String, ReleaseError> {
    if !is_known_target(target_key) {
        return Err(ReleaseError::unsupported_platform(
            platform, arch, version, target_key,
        ));
    }
    let binary_name = binary_file_name(package_name, platform);
    Ok(archive_file_name(&binary_name, target_key))
}

pub fn release_download_url(origin: &str, version: &str, archive_name: &str) -> String {
    format!("{origin}/api/releases/download/{version}/{archive_name}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checksums() -> BinaryChecksums {
        let mut map = BTreeMap::new();
        map.insert(
            "linux-x64".to_string(),
            "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD".to_string(),
        );
        map
    }

    #[test]
    fn bad_version_is_refused() {
        let error = ReleaseError::bad_version("freebuff", "../evil");
        assert_eq!(error.code, Some("EBADVERSION"));
        assert!(!error.retryable);
        assert!(error.message.contains("is not a release version"));
    }

    #[test]
    fn registry_document_is_parsed() {
        let body = r###"{
            "name": "freebuff",
            "version": "0.2.39",
            "binaryChecksums": { "linux-x64": "abcd" }
        }"###;
        let release = parse_registry_release(body).expect("valid registry document");
        assert_eq!(release.version, "0.2.39");
        let map = release.binary_checksums.expect("checksum map");
        assert_eq!(map.get("linux-x64").map(String::as_str), Some("abcd"));
    }

    #[test]
    fn registry_document_with_unsafe_version_is_rejected() {
        let body = r###"{"version":"../evil"}"###;
        assert!(parse_registry_release(body).is_none());
        assert!(parse_registry_release("not json").is_none());
    }

    #[test]
    fn checksum_map_must_be_an_object() {
        let array = serde_json::json!({"binaryChecksums": ["a"]});
        assert_eq!(read_binary_checksums(&array), None);
        let missing = serde_json::json!({"version": "1.0.0"});
        assert_eq!(read_binary_checksums(&missing), None);
    }

    #[test]
    fn uri_component_encoding_matches_javascript() {
        assert_eq!(encode_uri_component("latest"), "latest");
        assert_eq!(encode_uri_component("1.2.3-rc.1"), "1.2.3-rc.1");
        assert_eq!(encode_uri_component("a/b"), "a%2Fb");
    }

    #[test]
    fn registry_url_encodes_tag() {
        assert_eq!(
            registry_url("freebuff", "latest"),
            "https://registry.npmjs.org/freebuff/latest"
        );
    }

    #[test]
    fn provided_checksums_take_priority() {
        let provided = checksums();
        let own = BinaryChecksums::new();
        let selected =
            select_local_checksums("0.2.39", Some(&provided), Some("0.2.39"), Some(&own));
        assert_eq!(selected, Some(provided));
    }

    #[test]
    fn own_checksums_are_used_only_for_wrapper_version() {
        let own = checksums();
        assert_eq!(
            select_local_checksums("0.2.39", None, Some("0.2.39"), Some(&own)),
            Some(own.clone())
        );
        assert_eq!(
            select_local_checksums("0.3.0", None, Some("0.2.39"), Some(&own)),
            None
        );
    }

    #[test]
    fn expected_checksum_is_lowercased() {
        let map = checksums();
        let expected = expected_checksum("freebuff", "0.2.39", "linux-x64", Some(&map))
            .expect("checksum found");
        assert_eq!(
            expected,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn missing_or_malformed_checksum_is_refused() {
        let empty = BinaryChecksums::new();
        let missing = expected_checksum("freebuff", "0.2.39", "linux-x64", Some(&empty))
            .expect_err("missing checksum must fail");
        assert_eq!(missing.code, Some("ECHECKSUM"));
        assert_eq!(missing.stage, "checksum");

        let mut malformed = BinaryChecksums::new();
        malformed.insert("linux-x64".to_string(), "abc".to_string());
        assert!(expected_checksum("freebuff", "0.2.39", "linux-x64", Some(&malformed)).is_err());
    }

    #[test]
    fn archive_name_rejects_unknown_target_and_accepts_riscv64() {
        let error = stage_archive_name("freebuff", "linux", "mips", "linux-mips", Some("0.2.39"))
            .expect_err("unknown target must fail");
        assert_eq!(error.message, "Unsupported platform: linux mips");
        assert_eq!(error.code, None);

        let name = stage_archive_name("freebuff", "linux", "riscv64", "linux-riscv64", Some("0.2.39"))
            .expect("riscv64 target is known");
        assert_eq!(name, "freebuff-linux-riscv64.tar.gz");
    }

    #[test]
    fn download_url_contains_version_and_archive() {
        assert_eq!(
            release_download_url("https://codebuff.com", "0.2.39", "freebuff-linux-x64.tar.gz"),
            "https://codebuff.com/api/releases/download/0.2.39/freebuff-linux-x64.tar.gz"
        );
    }
}
