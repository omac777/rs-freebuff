//! Plain-text login flow ported from `cli/src/login/plain-login.ts`.
//!
//! Prints a sign-in URL, polls the status endpoint until the user approves or
//! the code expires, then writes `credentials.json` atomically with owner-only
//! permissions.

use std::env;
use std::fs;
use std::io::{Read, Write};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::config::Config;
use crate::download::{ClientConfig, get_text, get_text_async, post_json, post_json_async};

pub const DEFAULT_FREEBUFF_WEB_URL: &str = "https://freebuff.com";
pub const POLL_INTERVAL: Duration = Duration::from_secs(5);
/// Device codes live for one hour (`CLI_AUTH_CODE_LIFETIME_MS`).
pub const POLL_TIMEOUT: Duration = Duration::from_secs(60 * 60);

#[derive(Debug, Error)]
pub enum LoginError {
    #[error("Failed to get login URL")]
    LoginUrl,
    #[error("Failed to get login URL (HTTP {0})")]
    LoginUrlStatus(u16),
    #[error("{0}")]
    Http(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("credentials are not an object")]
    BadCredentials,
    #[error("Login requires an interactive terminal")]
    NotInteractive,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginUrl {
    pub login_url: String,
    pub fingerprint_hash: String,
    pub expires_at: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PollResult {
    Success { user: Value, attempts: u32 },
    Timeout,
    Aborted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginOutcome {
    Success,
    Timeout,
    Aborted,
}

// ---------------------------------------------------------------------------
// Fingerprint
// ---------------------------------------------------------------------------

pub(crate) fn base64url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[((triple >> 18) & 0x3f) as usize] as char);
        out.push(ALPHABET[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[((triple >> 6) & 0x3f) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[(triple & 0x3f) as usize] as char);
        }
    }
    out
}

/// Read a stable machine identifier: `/etc/machine-id` on Linux.
pub fn read_machine_id() -> Option<String> {
    for path in ["/etc/machine-id", "/var/lib/dbus/machine-id"] {
        let Ok(text) = fs::read_to_string(path) else {
            continue;
        };
        let id = text.trim();
        if !id.is_empty() && id != "unknown" && id.len() >= 8 {
            return Some(id.to_string());
        }
    }
    None
}

/// Deterministic fingerprint from machine data. The server treats this as an
/// opaque id; the format matches the reference prefix.
pub fn enhanced_fingerprint(machine_id: &str, platform: &str, arch: &str) -> String {
    let material = format!("v2|{machine_id}|{platform}|{arch}");
    let digest = Sha256::digest(material.as_bytes());
    format!("enhanced-{}", base64url(&digest))
}

pub(crate) fn random_bytes(len: usize) -> Vec<u8> {
    let mut bytes = vec![0u8; len];
    let filled = fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .is_ok();
    if !filled {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let seed = format!("{nanos}:{}:{len}", std::process::id());
        let digest = Sha256::digest(seed.as_bytes());
        for (index, slot) in bytes.iter_mut().enumerate() {
            *slot = digest[index % digest.len()];
        }
    }
    bytes
}

fn random_legacy_suffix() -> String {
    base64url(&random_bytes(6)).chars().take(8).collect()
}

/// Random UUID v4 for the optional `cli_flow` attribution parameter.
pub fn random_uuid_v4() -> String {
    let mut bytes = random_bytes(16);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15]
    )
}

fn is_cli_flow_id(value: &str) -> bool {
    let value = value.as_bytes();
    if value.len() != 36 {
        return false;
    }
    let hex = |c: u8| c.is_ascii_hexdigit();
    for (index, byte) in value.iter().enumerate() {
        match index {
            8 | 13 | 18 | 23 => {
                if *byte != b'-' {
                    return false;
                }
            }
            14 => {
                if !(b'1'..=b'8').contains(byte) {
                    return false;
                }
            }
            19 => {
                if !matches!(byte.to_ascii_lowercase(), b'8' | b'9' | b'a' | b'b') {
                    return false;
                }
            }
            _ => {
                if !hex(*byte) {
                    return false;
                }
            }
        }
    }
    true
}

/// Add `cli_flow` to a usable login URL. Invalid flow ids and non-web URLs
/// return the URL unchanged.
pub fn with_cli_login_flow(login_url: &str, flow_id: &str) -> String {
    if !is_cli_flow_id(flow_id) {
        return login_url.to_string();
    }
    let Ok(mut url) = url::Url::parse(login_url) else {
        return login_url.to_string();
    };
    if !matches!(url.scheme(), "http" | "https") {
        return login_url.to_string();
    }
    let pairs: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(key, _)| key != "cli_flow")
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    url.set_query(None);
    {
        let mut query = url.query_pairs_mut();
        for (key, value) in pairs {
            query.append_pair(&key, &value);
        }
        query.append_pair("cli_flow", flow_id);
    }
    url.to_string()
}

/// Legacy random fingerprint when the machine id is unavailable.
pub fn legacy_fingerprint() -> String {
    format!("codebuff-cli-{}", random_legacy_suffix())
}

/// The process fingerprint used by login, matching the reference prefix rules.
pub fn compute_fingerprint_id() -> String {
    match read_machine_id() {
        Some(id) => enhanced_fingerprint(&id, env::consts::OS, env::consts::ARCH),
        None => legacy_fingerprint(),
    }
}

// ---------------------------------------------------------------------------
// API
// ---------------------------------------------------------------------------

fn trim_base(base_url: &str) -> &str {
    base_url.trim_end_matches('/')
}

pub fn generate_login_url<E: Fn(&str) -> Option<String>>(
    base_url: &str,
    fingerprint_id: &str,
    client: &ClientConfig,
    get_env: &E,
    cli_flow_id: Option<&str>,
) -> Result<LoginUrl, LoginError> {
    let url = format!("{}/api/auth/cli/code", trim_base(base_url));
    let body = json!({ "fingerprintId": fingerprint_id });
    let (status, text) = post_json(&url, &body, client, get_env)
        .map_err(|error| LoginError::Http(error.to_string()))?;
    if status != 200 {
        return Err(LoginError::LoginUrlStatus(status));
    }
    let value: Value = serde_json::from_str(&text).map_err(|_| LoginError::LoginUrl)?;
    let login_url = value
        .get("loginUrl")
        .and_then(Value::as_str)
        .ok_or(LoginError::LoginUrl)?;
    let fingerprint_hash = value
        .get("fingerprintHash")
        .and_then(Value::as_str)
        .ok_or(LoginError::LoginUrl)?;
    let expires_at = value
        .get("expiresAt")
        .and_then(Value::as_str)
        .ok_or(LoginError::LoginUrl)?;
    let login_url = match cli_flow_id {
        Some(flow_id) => with_cli_login_flow(login_url, flow_id),
        None => login_url.to_string(),
    };
    Ok(LoginUrl {
        login_url,
        fingerprint_hash: fingerprint_hash.to_string(),
        expires_at: expires_at.to_string(),
    })
}

/// Async generate a login URL using the async download client.
pub async fn generate_login_url_async<E: Fn(&str) -> Option<String>>(
    base_url: &str,
    fingerprint_id: &str,
    client: &ClientConfig,
    get_env: &E,
    cli_flow_id: Option<&str>,
) -> Result<LoginUrl, LoginError> {
    let url = format!("{}/api/auth/cli/code", trim_base(base_url));
    let body = json!({ "fingerprintId": fingerprint_id });
    let (status, text) = post_json_async(&url, &body, client, get_env)
        .await
        .map_err(|error| LoginError::Http(error.to_string()))?;
    if status != 200 {
        return Err(LoginError::LoginUrlStatus(status));
    }
    let value: Value = serde_json::from_str(&text).map_err(|_| LoginError::LoginUrl)?;
    let login_url = value
        .get("loginUrl")
        .and_then(Value::as_str)
        .ok_or(LoginError::LoginUrl)?;
    let fingerprint_hash = value
        .get("fingerprintHash")
        .and_then(Value::as_str)
        .ok_or(LoginError::LoginUrl)?;
    let expires_at = value
        .get("expiresAt")
        .and_then(Value::as_str)
        .ok_or(LoginError::LoginUrl)?;
    let login_url = match cli_flow_id {
        Some(flow_id) => with_cli_login_flow(login_url, flow_id),
        None => login_url.to_string(),
    };
    Ok(LoginUrl {
        login_url,
        fingerprint_hash: fingerprint_hash.to_string(),
        expires_at: expires_at.to_string(),
    })
}

pub fn status_url(
    base_url: &str,
    fingerprint_id: &str,
    fingerprint_hash: &str,
    expires_at: &str,
) -> String {
    let mut url = url::Url::parse(&format!("{}/api/auth/cli/status", trim_base(base_url)))
        .expect("login base URL is absolute");
    url.query_pairs_mut()
        .append_pair("fingerprintId", fingerprint_id)
        .append_pair("fingerprintHash", fingerprint_hash)
        .append_pair("expiresAt", expires_at);
    url.to_string()
}

#[allow(clippy::too_many_arguments)]
pub fn poll_login_status<E, S>(
    base_url: &str,
    fingerprint_id: &str,
    fingerprint_hash: &str,
    expires_at: &str,
    client: &ClientConfig,
    get_env: &E,
    interval: Duration,
    timeout: Duration,
    mut sleep: S,
    mut should_continue: impl FnMut() -> bool,
) -> PollResult
where
    E: Fn(&str) -> Option<String>,
    S: FnMut(Duration),
{
    let start = Instant::now();
    let mut attempts = 0u32;
    loop {
        if !should_continue() {
            return PollResult::Aborted;
        }
        if start.elapsed() >= timeout {
            return PollResult::Timeout;
        }
        attempts += 1;
        let url = status_url(base_url, fingerprint_id, fingerprint_hash, expires_at);
        if let Ok((200, body)) = get_text(&url, client, get_env)
            && let Ok(value) = serde_json::from_str::<Value>(&body)
            && let Some(user) = value.get("user")
            && user.is_object()
        {
            return PollResult::Success {
                user: user.clone(),
                attempts,
            };
        }
        sleep(interval);
    }
}

/// Async poll the login status endpoint until it succeeds, times out, or is
/// stopped. Uses Tokio sleep between attempts.
#[allow(clippy::too_many_arguments)]
pub async fn poll_login_status_async<E>(
    base_url: &str,
    fingerprint_id: &str,
    fingerprint_hash: &str,
    expires_at: &str,
    client: &ClientConfig,
    get_env: &E,
    interval: Duration,
    timeout: Duration,
    mut should_continue: impl FnMut() -> bool,
) -> PollResult
where
    E: Fn(&str) -> Option<String>,
{
    let start = Instant::now();
    let mut attempts = 0u32;
    loop {
        if !should_continue() {
            return PollResult::Aborted;
        }
        if start.elapsed() >= timeout {
            return PollResult::Timeout;
        }
        attempts += 1;
        let url = status_url(base_url, fingerprint_id, fingerprint_hash, expires_at);
        if let Ok((200, body)) = get_text_async(&url, client, get_env).await
            && let Ok(value) = serde_json::from_str::<Value>(&body)
            && let Some(user) = value.get("user")
            && user.is_object()
        {
            return PollResult::Success {
                user: user.clone(),
                attempts,
            };
        }
        tokio::time::sleep(interval).await;
    }
}

// ---------------------------------------------------------------------------
// Credentials
// ---------------------------------------------------------------------------

fn credentials_path(config: &Config) -> std::path::PathBuf {
    config.config_dir.join("credentials.json")
}

/// Save the logged-in user as the `default` profile, keeping other profiles
/// and removing the old `chatgptOAuth` key. Atomic rename; owner-only mode.
pub fn save_credentials(config: &Config, user: &Value) -> Result<(), LoginError> {
    let object = user.as_object().ok_or(LoginError::BadCredentials)?;
    let mut normalized = object.clone();
    if normalized.get("name").is_none_or(Value::is_null) {
        normalized.insert("name".to_string(), Value::String(String::new()));
    }

    fs::create_dir_all(&config.config_dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(
            &config.config_dir,
            fs::Permissions::from_mode(0o700),
        );
    }

    let path = credentials_path(config);
    let mut all: Map<String, Value> = fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default();
    all.remove("chatgptOAuth");
    all.insert("default".to_string(), Value::Object(normalized));

    let temp_path = path.with_file_name(format!(
        "credentials.json.{}.tmp",
        std::process::id()
    ));
    let text = serde_json::to_string_pretty(&Value::Object(all))
        .map_err(|error| LoginError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, error)))?;
    let write_result = (|| -> std::io::Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&temp_path)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            let _ = fs::set_permissions(&temp_path, fs::Permissions::from_mode(0o600));
        }
        #[cfg(not(unix))]
        {
            fs::write(&temp_path, text.as_bytes())?;
        }
        fs::rename(&temp_path, &path)
    })();
    if write_result.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    write_result?;
    Ok(())
}

/// Read the `default` profile's auth token, when present.
pub fn read_auth_token(config: &Config) -> Option<String> {
    let text = fs::read_to_string(credentials_path(config)).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    value
        .get("default")?
        .get("authToken")?
        .as_str()
        .filter(|token| !token.is_empty())
        .map(str::to_string)
}

// ---------------------------------------------------------------------------
// Plain-text login
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub fn run_plain_login<E, S>(
    config: &Config,
    base_url: &str,
    client: &ClientConfig,
    get_env: &E,
    fingerprint_id: &str,
    mut sleep: S,
) -> Result<LoginOutcome, LoginError>
where
    E: Fn(&str) -> Option<String>,
    S: FnMut(Duration),
{
    println!();
    println!("Freebuff Login");
    println!();
    println!("Generating login URL...");

    let login = generate_login_url(
        base_url,
        fingerprint_id,
        client,
        get_env,
        Some(&random_uuid_v4()),
    )?;

    println!();
    println!("Open this URL in your browser to log in:");
    println!();
    println!("{}", login.login_url);
    println!();
    println!("Please open the URL above manually to complete login.");
    println!();
    println!("Waiting for login...");

    let result = poll_login_status(
        base_url,
        fingerprint_id,
        &login.fingerprint_hash,
        &login.expires_at,
        client,
        get_env,
        POLL_INTERVAL,
        POLL_TIMEOUT,
        &mut sleep,
        || true,
    );

    match result {
        PollResult::Success { user, .. } => {
            save_credentials(config, &user)?;
            let name = user
                .get("name")
                .and_then(Value::as_str)
                .filter(|name| !name.is_empty());
            let email = user.get("email").and_then(Value::as_str).unwrap_or("");
            println!();
            match name {
                Some(name) => println!("✓ Logged in as {name} ({email})"),
                None => println!("✓ Logged in as {email}"),
            }
            println!();
            println!("You can now run freebuff to start.");
            Ok(LoginOutcome::Success)
        }
        PollResult::Timeout => Ok(LoginOutcome::Timeout),
        PollResult::Aborted => Ok(LoginOutcome::Aborted),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(tag: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "freebuff-login-test-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp root");
        dir
    }

    #[test]
    fn base64url_matches_known_values() {
        assert_eq!(base64url(b"hello"), "aGVsbG8");
        assert_eq!(base64url(b"f"), "Zg");
        assert_eq!(base64url(b"fo"), "Zm8");
        assert_eq!(base64url(&[0xfb, 0xff]), "-_8");
    }

    #[test]
    fn fingerprint_is_stable_and_prefixed() {
        let a = enhanced_fingerprint("machine-id-1234", "linux", "x86_64");
        let b = enhanced_fingerprint("machine-id-1234", "linux", "x86_64");
        assert_eq!(a, b);
        assert!(a.starts_with("enhanced-"));
        assert_ne!(a, enhanced_fingerprint("other-id-5678", "linux", "x86_64"));
        let legacy = legacy_fingerprint();
        assert!(legacy.starts_with("codebuff-cli-"));
        assert_eq!(legacy.trim_start_matches("codebuff-cli-").len(), 8);
    }

    #[test]
    fn cli_flow_attribution_validates_and_appends() {
        let flow = random_uuid_v4();
        assert!(is_cli_flow_id(&flow));
        assert_eq!(
            with_cli_login_flow("https://freebuff.com/auth/login?code=abc", &flow),
            format!("https://freebuff.com/auth/login?code=abc&cli_flow={flow}")
        );
        // Existing cli_flow is replaced; invalid ids and non-web schemes are ignored.
        assert_eq!(
            with_cli_login_flow(
                "https://freebuff.com/auth/login?cli_flow=old&code=abc",
                &flow
            ),
            format!("https://freebuff.com/auth/login?code=abc&cli_flow={flow}")
        );
        assert_eq!(
            with_cli_login_flow("https://freebuff.com/auth/login", "not-a-uuid"),
            "https://freebuff.com/auth/login"
        );
        assert_eq!(
            with_cli_login_flow("file:///tmp/x", &flow),
            "file:///tmp/x"
        );
    }

    #[test]
    fn status_url_encodes_query_parameters() {
        let url = status_url(
            "https://freebuff.com/",
            "fp id",
            "hash/value",
            "2026-01-01T00:00:00Z",
        );
        assert!(url.starts_with("https://freebuff.com/api/auth/cli/status?"));
        assert!(url.contains("fingerprintId=fp+id") || url.contains("fingerprintId=fp%20id"));
        assert!(url.contains("fingerprintHash=hash%2Fvalue"));
    }

    #[test]
    fn save_credentials_merges_profiles_and_normalizes_name() {
        let root = temp_root("save");
        let config = Config::new("freebuff", "linux", &root, 123, false);
        fs::create_dir_all(&config.config_dir).expect("config dir");
        fs::write(
            config.config_dir.join("credentials.json"),
            r###"{"other":{"authToken":"keep"},"chatgptOAuth":{"x":1}}"###,
        )
        .expect("seed credentials");

        let user = json!({"id":"u1","name":null,"email":"a@b.c","authToken":"tok"});
        save_credentials(&config, &user).expect("save credentials");
        let saved: Value = serde_json::from_str(
            &fs::read_to_string(config.config_dir.join("credentials.json")).expect("read"),
        )
        .expect("parse");
        assert_eq!(saved["default"]["name"], "");
        assert_eq!(saved["default"]["authToken"], "tok");
        assert_eq!(saved["other"]["authToken"], "keep");
        assert!(saved.get("chatgptOAuth").is_none());
        assert_eq!(read_auth_token(&config).as_deref(), Some("tok"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(config.config_dir.join("credentials.json"))
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn poll_returns_aborted_when_caller_stops() {
        let client = ClientConfig::default();
        let env = |_name: &str| None;
        let result = poll_login_status(
            "http://127.0.0.1:9",
            "fp",
            "hash",
            "expires",
            &client,
            &env,
            Duration::from_secs(0),
            Duration::from_secs(60),
            |_| {},
            || false,
        );
        assert_eq!(result, PollResult::Aborted);
    }
}
