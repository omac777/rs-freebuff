//! Device-bound request signing for catalog clients. Ported from
//! `common/src/util/freebuff-device-signing.ts` and
//! `cli/src/utils/freebuff-device-key.ts`.
//!
//! One Ed25519 key pair per install, registered once per (account, API host).
//! Signing errors never reach the request path: callers get no headers.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use openssl::pkey::{PKey, Private};
use openssl::sign::Signer;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;

use crate::model_catalog::{
    FREEBUFF_DEVICE_KEYS_PATH, FREEBUFF_DEVICE_KEY_HEADER, FREEBUFF_DEVICE_SIGNATURE_HEADER,
    FREEBUFF_DEVICE_TIMESTAMP_HEADER, freebuff_device_signature_payload,
};

const REGISTER_TIMEOUT_MS: u64 = 10_000;
/// How long a request waits for the key and its registration before going out
/// unsigned.
pub const DEFAULT_DEVICE_WAIT_MS: u64 = 3_000;
/// A refused or failed registration is not retried on every request.
const REGISTER_RETRY_MS: i64 = 5 * 60_000;
/// A server that has no device-key endpoint (404/405) is asked again rarely.
const REGISTER_UNSUPPORTED_RETRY_MS: i64 = 60 * 60_000;

pub fn base64_url_encode(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn base64_url_decode(value: &str) -> Result<Vec<u8>, String> {
    URL_SAFE_NO_PAD
        .decode(value)
        .map_err(|error| error.to_string())
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Lowercase hex SHA-256 of the body bytes as sent ('' for none).
pub fn freebuff_body_sha256(body: Option<&[u8]>) -> String {
    let mut hasher = Sha256::new();
    if let Some(body) = body {
        hasher.update(body);
    }
    hex(&hasher.finalize())
}

/// What an install stores. The private key never leaves it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreebuffDeviceKeyRecord {
    pub version: u32,
    /// base64url of the raw 32-byte Ed25519 public key.
    pub public_key: String,
    /// base64url of the PKCS#8 private key.
    pub private_key: String,
    /// The server's key id per registration scope (API host + account).
    pub registrations: BTreeMap<String, String>,
}

#[async_trait]
pub trait FreebuffDeviceKeyStore: Send + Sync {
    /// The stored record, or `None` when there is none. An `Err` means the
    /// store exists but cannot be read right now: signing is off for this
    /// process rather than replacing the stored key.
    async fn load(&self) -> Result<Option<FreebuffDeviceKeyRecord>, String>;
    async fn save(&self, record: &FreebuffDeviceKeyRecord) -> Result<(), String>;
}

/// `device-key.json`, written atomically and owner-only.
pub struct DeviceKeyFileStore {
    pub file_path: PathBuf,
}

impl DeviceKeyFileStore {
    pub fn new(file_path: impl Into<PathBuf>) -> Self {
        Self {
            file_path: file_path.into(),
        }
    }
}

#[async_trait]
impl FreebuffDeviceKeyStore for DeviceKeyFileStore {
    async fn load(&self) -> Result<Option<FreebuffDeviceKeyRecord>, String> {
        let raw = match std::fs::read_to_string(&self.file_path) {
            Ok(raw) => raw,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.to_string()),
        };
        let value: Value = match serde_json::from_str(&raw) {
            Ok(value) => value,
            Err(_) => return Ok(None),
        };
        Ok(parse_freebuff_device_key_record(&value))
    }

    async fn save(&self, record: &FreebuffDeviceKeyRecord) -> Result<(), String> {
        let parent = self.file_path.parent().unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
        let tmp = self.file_path.with_extension(format!(
            "{}.tmp",
            std::process::id()
        ));
        let write = || -> Result<(), String> {
            let data = serde_json::to_vec(record).map_err(|error| error.to_string())?;
            #[cfg(unix)]
            {
                use std::io::Write;
                use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
                let mut file = std::fs::OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .mode(0o600)
                    .open(&tmp)
                    .map_err(|error| error.to_string())?;
                file.write_all(&data).map_err(|error| error.to_string())?;
                let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
            }
            #[cfg(not(unix))]
            {
                std::fs::write(&tmp, data).map_err(|error| error.to_string())?;
            }
            std::fs::rename(&tmp, &self.file_path).map_err(|error| error.to_string())
        };
        let result = write();
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        result
    }
}

/// A stored record, validated; `None` for anything this build did not write.
pub fn parse_freebuff_device_key_record(value: &Value) -> Option<FreebuffDeviceKeyRecord> {
    let object = value.as_object()?;
    if object.get("version").and_then(Value::as_u64) != Some(1) {
        return None;
    }
    let public_key = object.get("publicKey").and_then(Value::as_str)?;
    let private_key = object.get("privateKey").and_then(Value::as_str)?;
    let mut registrations = BTreeMap::new();
    if let Some(stored) = object.get("registrations").and_then(Value::as_object) {
        for (scope, key_id) in stored {
            if let Some(key_id) = key_id.as_str().filter(|value| !value.is_empty()) {
                registrations.insert(scope.clone(), key_id.to_string());
            }
        }
    }
    Some(FreebuffDeviceKeyRecord {
        version: 1,
        public_key: public_key.to_string(),
        private_key: private_key.to_string(),
        registrations,
    })
}

/// A new Ed25519 key pair, or `None` when OpenSSL cannot make one.
pub fn generate_freebuff_device_key() -> Option<FreebuffDeviceKeyRecord> {
    let key = PKey::<Private>::generate_ed25519().ok()?;
    let public_key = key.raw_public_key().ok()?;
    let private_key = key.private_key_to_pkcs8().ok()?;
    Some(FreebuffDeviceKeyRecord {
        version: 1,
        public_key: base64_url_encode(&public_key),
        private_key: base64_url_encode(&private_key),
        registrations: BTreeMap::new(),
    })
}

fn import_private_key(record: &FreebuffDeviceKeyRecord) -> Option<PKey<Private>> {
    let der = base64_url_decode(&record.private_key).ok()?;
    PKey::private_key_from_pkcs8(&der).ok()
}

/// The three device headers for one request, signed with the record's key.
pub fn sign_freebuff_device_request(
    record: &FreebuffDeviceKeyRecord,
    key_id: &str,
    method: &str,
    url: &str,
    body: Option<&[u8]>,
    fetch_id: Option<&str>,
    timestamp_ms: i64,
) -> Option<BTreeMap<String, String>> {
    let parsed = url::Url::parse(url).ok()?;
    let path = parsed.path().to_string();
    let payload = freebuff_device_signature_payload(
        method,
        &path,
        timestamp_ms,
        &freebuff_body_sha256(body),
        fetch_id,
    );
    let key = import_private_key(record)?;
    let mut signer = Signer::new_without_digest(&key).ok()?;
    signer.update(payload.as_bytes()).ok()?;
    let signature = signer.sign_to_vec().ok()?;
    let mut headers = BTreeMap::new();
    headers.insert(FREEBUFF_DEVICE_KEY_HEADER.to_string(), key_id.to_string());
    headers.insert(
        FREEBUFF_DEVICE_TIMESTAMP_HEADER.to_string(),
        timestamp_ms.to_string(),
    );
    headers.insert(
        FREEBUFF_DEVICE_SIGNATURE_HEADER.to_string(),
        base64_url_encode(&signature),
    );
    Some(headers)
}

/// Whether a server error code says the device key a request named is unknown.
pub fn is_freebuff_device_key_unknown_error(code: Option<&str>) -> bool {
    let Some(code) = code else {
        return false;
    };
    let lower = code.to_ascii_lowercase();
    let mentions_key = lower.contains("device_key")
        || lower.contains("device-key")
        || lower.contains("devicekey");
    let mentions_unknown = lower.contains("unknown")
        || lower.contains("not_found")
        || lower.contains("not-found")
        || lower.contains("notfound")
        || lower.contains("invalid")
        || lower.contains("unregistered");
    mentions_key && mentions_unknown
}

/// Who a request is made as: one registration per account and API host.
#[derive(Debug, Clone)]
pub struct FreebuffDeviceAccount {
    pub token: String,
    pub account_id: Option<String>,
    pub api_host: String,
}

#[derive(Debug, Clone)]
pub struct FreebuffDeviceRequest {
    pub method: String,
    pub url: String,
    pub body: Option<Vec<u8>>,
    pub fetch_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RegisterError {
    pub unsupported: bool,
    pub message: String,
}

#[async_trait]
pub trait FreebuffDeviceKeyRegistrar: Send + Sync {
    async fn register(
        &self,
        account: &FreebuffDeviceAccount,
        public_key: &str,
        client: &str,
    ) -> Result<String, RegisterError>;
}

pub struct ReqwestDeviceKeyRegistrar;

#[async_trait]
impl FreebuffDeviceKeyRegistrar for ReqwestDeviceKeyRegistrar {
    async fn register(
        &self,
        account: &FreebuffDeviceAccount,
        public_key: &str,
        client: &str,
    ) -> Result<String, RegisterError> {
        let url = format!(
            "{}{}",
            account.api_host.trim_end_matches('/'),
            FREEBUFF_DEVICE_KEYS_PATH
        );
        let client_builder = reqwest::Client::builder()
            .timeout(Duration::from_millis(REGISTER_TIMEOUT_MS))
            .build()
            .map_err(|error| RegisterError {
                unsupported: false,
                message: error.to_string(),
            })?;
        let response = client_builder
            .post(&url)
            .bearer_auth(&account.token)
            .json(&json!({ "publicKey": public_key, "client": client }))
            .send()
            .await
            .map_err(|error| RegisterError {
                unsupported: false,
                message: error.to_string(),
            })?;
        let status = response.status().as_u16();
        if !response.status().is_success() {
            return Err(RegisterError {
                unsupported: status == 404 || status == 405,
                message: format!("HTTP {status}"),
            });
        }
        let body: Option<Value> = response.json().await.ok();
        let key_id = body
            .as_ref()
            .and_then(|value| value.get("keyId"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if key_id.is_empty() {
            return Err(RegisterError {
                unsupported: false,
                message: "no keyId in the answer".to_string(),
            });
        }
        Ok(key_id.to_string())
    }
}

pub struct DeviceSignerOptions {
    pub store: Arc<dyn FreebuffDeviceKeyStore>,
    pub client: String,
    pub registrar: Arc<dyn FreebuffDeviceKeyRegistrar>,
    pub now: Arc<dyn Fn() -> i64 + Send + Sync>,
    pub wait_ms: u64,
    pub log: Arc<dyn Fn(&str) + Send + Sync>,
}

struct SignerState {
    record: Option<FreebuffDeviceKeyRecord>,
    loaded: bool,
    unavailable: bool,
    retry_after: BTreeMap<String, i64>,
}

pub struct FreebuffDeviceSigner {
    options: DeviceSignerOptions,
    state: Mutex<SignerState>,
    load_lock: Mutex<()>,
    persist_lock: Mutex<()>,
}

impl FreebuffDeviceSigner {
    pub fn new(options: DeviceSignerOptions) -> Self {
        Self {
            options,
            state: Mutex::new(SignerState {
                record: None,
                loaded: false,
                unavailable: false,
                retry_after: BTreeMap::new(),
            }),
            load_lock: Mutex::new(()),
            persist_lock: Mutex::new(()),
        }
    }

    fn now(&self) -> i64 {
        (self.options.now)()
    }

    fn log(&self, message: &str) {
        (self.options.log)(&format!("[device-key] {message}"));
    }

    async fn persist(&self, record: &FreebuffDeviceKeyRecord) {
        let _guard = self.persist_lock.lock().await;
        if let Err(error) = self.options.store.save(record).await {
            self.log(&format!("saving the device key failed: {error}"));
        }
    }

    async fn ensure_loaded(&self, generate: bool) {
        let _guard = self.load_lock.lock().await;
        {
            let state = self.state.lock().await;
            if state.loaded {
                return;
            }
        }
        let loaded = match self.options.store.load().await {
            Ok(record) => record,
            Err(error) => {
                let mut state = self.state.lock().await;
                state.unavailable = true;
                state.loaded = true;
                drop(state);
                self.log(&format!("device key unavailable: {error}"));
                return;
            }
        };
        let mut record = loaded;
        if record.is_none() && generate {
            record = generate_freebuff_device_key();
            if let Some(new_record) = &record {
                self.persist(new_record).await;
            }
        }
        let mut state = self.state.lock().await;
        state.record = record;
        state.loaded = true;
    }

    async fn scope_for(&self, account: &FreebuffDeviceAccount) -> String {
        let host = account.api_host.trim_end_matches('/').to_string();
        if let Some(account_id) = account
            .account_id
            .as_deref()
            .filter(|value| !value.is_empty())
        {
            return format!("{host} user:{account_id}");
        }
        let digest = &freebuff_body_sha256(Some(account.token.as_bytes()))[..32];
        format!("{host} token:{digest}")
    }

    async fn prepare(
        &self,
        account: &FreebuffDeviceAccount,
        register: bool,
    ) -> Option<(FreebuffDeviceKeyRecord, String)> {
        self.ensure_loaded(register).await;
        let record = {
            let state = self.state.lock().await;
            state.record.clone()?
        };
        let scope = self.scope_for(account).await;
        if !register {
            let key_id = record.registrations.get(&scope)?.clone();
            return Some((record, key_id));
        }
        if let Some(key_id) = record.registrations.get(&scope).cloned() {
            return Some((record, key_id));
        }
        {
            let state = self.state.lock().await;
            if state.retry_after.get(&scope).copied().unwrap_or(0) > self.now() {
                return None;
            }
        }
        match self
            .options
            .registrar
            .register(account, &record.public_key, &self.options.client)
            .await
        {
            Ok(key_id) => {
                let snapshot = {
                    let mut state = self.state.lock().await;
                    let record = state.record.as_mut()?;
                    record.registrations.insert(scope.clone(), key_id.clone());
                    record.clone()
                };
                self.persist(&snapshot).await;
                Some((snapshot, key_id))
            }
            Err(error) => {
                let retry_ms = if error.unsupported {
                    REGISTER_UNSUPPORTED_RETRY_MS
                } else {
                    REGISTER_RETRY_MS
                };
                {
                    let mut state = self.state.lock().await;
                    state
                        .retry_after
                        .insert(scope, self.now() + retry_ms);
                }
                self.log(&format!(
                    "device key registration failed ({})",
                    error.message
                ));
                None
            }
        }
    }

    /// The device headers for one request, or an empty map (send it unsigned)
    /// when there is no key or registration yet. Never throws or blocks past
    /// `wait_ms`; the work carries on behind a request that stopped waiting.
    pub async fn headers(
        self: &Arc<Self>,
        account: FreebuffDeviceAccount,
        request: FreebuffDeviceRequest,
        register: bool,
    ) -> BTreeMap<String, String> {
        let this = self.clone();
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let prepared = this.prepare(&account, register).await;
            let _ = tx.send(prepared);
        });
        let prepared = match tokio::time::timeout(
            Duration::from_millis(self.options.wait_ms),
            rx,
        )
        .await
        {
            Ok(Ok(prepared)) => prepared,
            _ => return BTreeMap::new(),
        };
        let Some((record, key_id)) = prepared else {
            return BTreeMap::new();
        };
        match sign_freebuff_device_request(
            &record,
            &key_id,
            &request.method,
            &request.url,
            request.body.as_deref(),
            request.fetch_id.as_deref(),
            self.now(),
        ) {
            Some(headers) => headers,
            None => {
                self.log("signing failed");
                BTreeMap::new()
            }
        }
    }

    /// The server does not know the key id this account sent: register again.
    pub async fn forget_registration(self: &Arc<Self>, account: &FreebuffDeviceAccount) {
        let scope = self.scope_for(account).await;
        let snapshot = {
            let mut state = self.state.lock().await;
            state.retry_after.remove(&scope);
            let Some(record) = state.record.as_mut() else {
                return;
            };
            if !record.registrations.contains_key(&scope) {
                return;
            }
            record.registrations.remove(&scope);
            record.clone()
        };
        self.persist(&snapshot).await;
    }

    /// Resolves once queued writes have finished.
    pub async fn settled(&self) {
        let _guard = self.persist_lock.lock().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openssl::pkey::Id;
    use openssl::sign::Verifier;

    #[test]
    fn base64url_round_trips_and_digest_matches() {
        let encoded = base64_url_encode(&[0xfb, 0xff, 0x00, 0x01]);
        assert!(!encoded.contains('='));
        assert_eq!(base64_url_decode(&encoded).unwrap(), vec![0xfb, 0xff, 0x00, 0x01]);
        assert_eq!(
            freebuff_body_sha256(None),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            freebuff_body_sha256(Some(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn generated_key_signs_and_reference_verifies() {
        let record = generate_freebuff_device_key().unwrap();
        assert_eq!(record.version, 1);
        assert!(!record.registrations.contains_key("x"));
        let headers = sign_freebuff_device_request(
            &record,
            "key-1",
            "GET",
            "https://codebuff.com/api/v1/freebuff/models",
            None,
            Some("fetch-1"),
            1_700_000_000_000,
        )
        .unwrap();
        assert_eq!(headers.get(FREEBUFF_DEVICE_KEY_HEADER).unwrap(), "key-1");
        assert_eq!(
            headers.get(FREEBUFF_DEVICE_TIMESTAMP_HEADER).unwrap(),
            "1700000000000"
        );
        let signature = base64_url_decode(
            headers.get(FREEBUFF_DEVICE_SIGNATURE_HEADER).unwrap(),
        )
        .unwrap();
        let payload = freebuff_device_signature_payload(
            "GET",
            "/api/v1/freebuff/models",
            1_700_000_000_000,
            &freebuff_body_sha256(None),
            Some("fetch-1"),
        );
        let raw_public = base64_url_decode(&record.public_key).unwrap();
        let public_key =
            PKey::public_key_from_raw_bytes(&raw_public, Id::ED25519).unwrap();
        let mut verifier = Verifier::new_without_digest(&public_key).unwrap();
        verifier.update(payload.as_bytes()).unwrap();
        assert!(verifier.verify(&signature).unwrap());
    }

    #[test]
    fn record_parsing_and_unknown_error_checks() {
        let value = json!({
            "version": 1,
            "publicKey": "pub",
            "privateKey": "priv",
            "registrations": {"host user:1": "kid", "empty": ""}
        });
        let record = parse_freebuff_device_key_record(&value).unwrap();
        assert_eq!(record.registrations.get("host user:1").unwrap(), "kid");
        assert!(!record.registrations.contains_key("empty"));
        assert!(parse_freebuff_device_key_record(&json!({"version": 2})).is_none());
        assert!(is_freebuff_device_key_unknown_error(Some("device_key_not_found")));
        assert!(is_freebuff_device_key_unknown_error(Some("DEVICE-KEY invalid")));
        assert!(!is_freebuff_device_key_unknown_error(Some("invalid model")));
        assert!(!is_freebuff_device_key_unknown_error(None));
    }

    struct MemoryStore(Mutex<Option<FreebuffDeviceKeyRecord>>, std::sync::atomic::AtomicUsize);

    #[async_trait]
    impl FreebuffDeviceKeyStore for MemoryStore {
        async fn load(&self) -> Result<Option<FreebuffDeviceKeyRecord>, String> {
            Ok(self.0.lock().await.clone())
        }
        async fn save(&self, record: &FreebuffDeviceKeyRecord) -> Result<(), String> {
            self.1.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            *self.0.lock().await = Some(record.clone());
            Ok(())
        }
    }

    struct FixedRegistrar;

    #[async_trait]
    impl FreebuffDeviceKeyRegistrar for FixedRegistrar {
        async fn register(
            &self,
            _account: &FreebuffDeviceAccount,
            _public_key: &str,
            _client: &str,
        ) -> Result<String, RegisterError> {
            Ok("kid-1".to_string())
        }
    }

    #[tokio::test]
    async fn signer_generates_registers_and_signs() {
        let store = Arc::new(MemoryStore(
            Mutex::new(None),
            std::sync::atomic::AtomicUsize::new(0),
        ));
        let signer = Arc::new(FreebuffDeviceSigner::new(DeviceSignerOptions {
            store: store.clone(),
            client: "cli".to_string(),
            registrar: Arc::new(FixedRegistrar),
            now: Arc::new(|| 1_700_000_000_000),
            wait_ms: 3_000,
            log: Arc::new(|_| {}),
        }));
        let account = FreebuffDeviceAccount {
            token: "token".to_string(),
            account_id: Some("user-1".to_string()),
            api_host: "https://www.codebuff.com/".to_string(),
        };
        let request = FreebuffDeviceRequest {
            method: "POST".to_string(),
            url: "https://www.codebuff.com/api/v1/chat/completions".to_string(),
            body: Some(b"{}".to_vec()),
            fetch_id: None,
        };
        // Not registering and no key yet: unsigned.
        assert!(signer.headers(account.clone(), request.clone(), false).await.is_empty());

        let headers = signer.headers(account.clone(), request.clone(), true).await;
        assert_eq!(headers.get(FREEBUFF_DEVICE_KEY_HEADER).unwrap(), "kid-1");
        let saved = store.0.lock().await.clone().unwrap();
        assert_eq!(
            saved
                .registrations
                .get("https://www.codebuff.com user:user-1")
                .unwrap(),
            "kid-1"
        );
        assert_eq!(store.1.load(std::sync::atomic::Ordering::SeqCst), 1);

        // Later requests sign without registering again.
        let again = signer.headers(account.clone(), request, true).await;
        assert_eq!(again.get(FREEBUFF_DEVICE_KEY_HEADER).unwrap(), "kid-1");

        signer.forget_registration(&account).await;
        let saved = store.0.lock().await.clone().unwrap();
        assert!(!saved.registrations.contains_key("https://www.codebuff.com user:user-1"));
        signer.settled().await;
    }
}
