//! Device-key wiring for CLI requests.
//!
//! Port of `cli/src/utils/freebuff-device-key.ts` without a process-wide
//! signer singleton: callers pass the signer.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::device_signing::{
    DeviceKeyFileStore, FreebuffDeviceAccount, FreebuffDeviceRequest,
    FreebuffDeviceSigner, is_freebuff_device_key_unknown_error,
};
use crate::freebuff_session_wire::FREEBUFF_CATALOG_FETCH_HEADER;

pub fn freebuff_device_key_path(config_dir: &Path) -> PathBuf {
    config_dir.join("device-key.json")
}

pub fn create_freebuff_device_key_file_store(file_path: &Path) -> DeviceKeyFileStore {
    DeviceKeyFileStore::new(file_path)
}

fn url_origin(url: &str) -> String {
    url::Url::parse(url)
        .map(|parsed| parsed.origin().ascii_serialization())
        .unwrap_or_default()
}

pub fn account_for(
    token: &str,
    url: &str,
    credentials: Option<(&str, &str)>,
) -> FreebuffDeviceAccount {
    let account_id = credentials
        .filter(|(credential_token, _)| *credential_token == token)
        .map(|(_, id)| id.to_string());
    FreebuffDeviceAccount {
        token: token.to_string(),
        account_id,
        api_host: url_origin(url),
    }
}

/// Device headers for one request, or an empty map. Never fails.
pub async fn freebuff_device_headers(
    signer: Option<&Arc<FreebuffDeviceSigner>>,
    account: FreebuffDeviceAccount,
    request: FreebuffDeviceRequest,
    register: bool,
) -> BTreeMap<String, String> {
    let Some(signer) = signer else {
        return BTreeMap::new();
    };
    signer.headers(account, request, register).await
}

/// Forget a key registration the server no longer knows.
pub async fn note_freebuff_device_key_error(
    signer: Option<&Arc<FreebuffDeviceSigner>>,
    account: FreebuffDeviceAccount,
    error_code: Option<&str>,
) {
    if !is_freebuff_device_key_unknown_error(error_code) {
        return;
    }
    if let Some(signer) = signer {
        signer.forget_registration(&account).await;
    }
}

/// Catalog completion headers: fetch id plus device signature.
pub async fn freebuff_catalog_completion_headers(
    signer: Option<&Arc<FreebuffDeviceSigner>>,
    token: &str,
    method: &str,
    url: &str,
    body: Option<&[u8]>,
    fetch_id: Option<&str>,
    credentials: Option<(&str, &str)>,
) -> BTreeMap<String, String> {
    let Some(fetch_id) = fetch_id else {
        return BTreeMap::new();
    };
    let mut headers = BTreeMap::new();
    if !fetch_id.is_empty() {
        headers.insert(
            FREEBUFF_CATALOG_FETCH_HEADER.to_string(),
            fetch_id.to_string(),
        );
    }
    let account = account_for(token, url, credentials);
    let request = FreebuffDeviceRequest {
        method: method.to_string(),
        url: url.to_string(),
        body: body.map(|bytes| bytes.to_vec()),
        fetch_id: Some(fetch_id.to_string()),
    };
    headers.extend(freebuff_device_headers(signer, account, request, false).await);
    headers
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_paths_and_accounts() {
        let path = freebuff_device_key_path(Path::new("/config"));
        assert_eq!(path, PathBuf::from("/config/device-key.json"));
        let account = account_for(
            "tok",
            "https://freebuff.com/api/x",
            Some(("tok", "user-1")),
        );
        assert_eq!(account.account_id.as_deref(), Some("user-1"));
        assert_eq!(account.api_host, "https://freebuff.com");
        let other = account_for("tok", "https://freebuff.com", Some(("other", "user-2")));
        assert!(other.account_id.is_none());
    }
}
