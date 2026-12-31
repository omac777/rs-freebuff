//! Freebuff CLI session identity helpers.
//!
//! Port of the session-identity portion of
//! `cli/src/utils/freebuff-session-identity.ts`.

use std::collections::BTreeMap;

pub const FREEBUFF_CLI_CLAIM_PREFIX: &str = "cli:";

pub fn new_freebuff_cli_instance_id() -> String {
    format!("{FREEBUFF_CLI_CLAIM_PREFIX}{}", uuid::Uuid::new_v4())
}

pub fn freebuff_cli_attempt_id(instance_id: Option<&str>) -> Option<String> {
    instance_id
        .and_then(|id| id.strip_prefix(FREEBUFF_CLI_CLAIM_PREFIX))
        .map(str::to_string)
}

pub fn freebuff_session_metadata(instance_id: &str) -> BTreeMap<String, String> {
    let mut metadata = BTreeMap::new();
    metadata.insert(
        "freebuff_instance_id".to_string(),
        instance_id.to_string(),
    );
    if freebuff_cli_attempt_id(Some(instance_id)).is_some() {
        metadata.insert("freebuff_multi_session".to_string(), "1".to_string());
        metadata.insert("surface".to_string(), "cli".to_string());
    }
    metadata
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_and_metadata() {
        let id = new_freebuff_cli_instance_id();
        assert!(id.starts_with(FREEBUFF_CLI_CLAIM_PREFIX));
        let attempt = freebuff_cli_attempt_id(Some(&id)).unwrap();
        assert_eq!(id, format!("{FREEBUFF_CLI_CLAIM_PREFIX}{attempt}"));
        assert_eq!(freebuff_cli_attempt_id(Some("other")), None);
        let metadata = freebuff_session_metadata(&id);
        assert_eq!(metadata["freebuff_multi_session"], "1");
        assert_eq!(metadata["surface"], "cli");
        let plain = freebuff_session_metadata("plain");
        assert!(!plain.contains_key("surface"));
    }
}
