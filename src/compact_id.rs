//! Compact unique IDs, ported from `generateCompactId` in
//! `common/src/util/string.ts`.

use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use uuid::Uuid;

/// 32 bits of milliseconds timestamp plus 32 random bits, base64url without
/// padding (11 characters). An optional prefix goes before the string.
pub fn generate_compact_id(prefix: Option<&str>) -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0);
    let timestamp = (millis & 0xffff_ffff) as u32;
    let random = Uuid::new_v4().as_u128() as u32;
    let mut bytes = [0u8; 8];
    bytes[..4].copy_from_slice(&timestamp.to_be_bytes());
    bytes[4..].copy_from_slice(&random.to_be_bytes());
    let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
    match prefix {
        Some(prefix) => format!("{prefix}{encoded}"),
        None => encoded,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_eleven_url_safe_chars_and_unique() {
        let first = generate_compact_id(None);
        assert_eq!(first.len(), 11);
        assert!(first.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_'));
        assert!(generate_compact_id(Some("msg-")).starts_with("msg-"));
        assert_ne!(generate_compact_id(None), generate_compact_id(None));
    }
}
