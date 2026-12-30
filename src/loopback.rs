//! CLI login loopback proof ported from `common/src/util/cli-login-loopback.ts`
//! and `cli/src/login/loopback-server.ts`.
//!
//! The loopback server lets a browser on this machine approve a CLI login
//! without the Connect click. It listens on 127.0.0.1, redirects the launch
//! URL to the hosted login with `loopback_port`, and answers the hosted page's
//! challenge with an HMAC proof keyed by the code's `fingerprintHash`.

use std::fs::File;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use hmac::{Hmac, Mac};
use sha2::Sha256;

use crate::login::{base64url, random_bytes};

pub const CLI_LOGIN_LOOPBACK_PORT_PARAM: &str = "loopback_port";
pub const CLI_LOGIN_BIND_PARAM: &str = "cli_bind";
pub const CLI_LOGIN_CHALLENGE_PARAM: &str = "challenge";
pub const CLI_LOGIN_CONFIRM_PATH: &str = "/auth/login/confirm";
pub const LAUNCH_PREFIX: &str = "/auth/login/launch/";
const DOMAIN: &str = "freebuff-cli-login-bind:v1";

type HmacSha256 = Hmac<Sha256>;

pub fn hmac_sha256_base64url(key: &str, message: &str) -> String {
    let mut mac = HmacSha256::new_from_slice(key.as_bytes()).expect("HMAC accepts any key size");
    mac.update(message.as_bytes());
    base64url(&mac.finalize().into_bytes())
}

pub fn is_cli_login_challenge(value: &str) -> bool {
    value.len() == 43
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

pub fn cli_login_bind_proof(fingerprint_hash: &str, challenge: &str) -> String {
    hmac_sha256_base64url(fingerprint_hash, &format!("{DOMAIN}\n{challenge}"))
}

pub fn verify_cli_login_bind_proof(
    fingerprint_hash: &str,
    challenge: Option<&str>,
    proof: Option<&str>,
) -> bool {
    if fingerprint_hash.is_empty() {
        return false;
    }
    let Some(challenge) = challenge.filter(|value| is_cli_login_challenge(value)) else {
        return false;
    };
    let Some(proof) = proof.filter(|value| is_cli_login_challenge(value)) else {
        return false;
    };
    let expected = cli_login_bind_proof(fingerprint_hash, challenge);
    constant_time_eq(expected.as_bytes(), proof.as_bytes())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b) {
        diff |= x ^ y;
    }
    diff == 0
}

/// The port a login URL names: 1024..=65535, no leading zero.
pub fn cli_login_loopback_port(value: &str) -> Option<u16> {
    if value.len() < 4 || value.len() > 5 || !value.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    if value.starts_with('0') {
        return None;
    }
    value.parse::<u16>().ok().filter(|port| *port >= 1024)
}

/// Where `/onboard` sends the browser after the app answers a challenge.
pub fn cli_login_confirm_redirect(
    hosted_login_url: &str,
    fingerprint_hash: &str,
    challenge: &str,
) -> Option<String> {
    let mut url = url::Url::parse(hosted_login_url).ok()?;
    url.set_path("/onboard");
    url.set_fragment(None);
    let proof = cli_login_bind_proof(fingerprint_hash, challenge);
    let pairs: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(key, _)| key != CLI_LOGIN_BIND_PARAM)
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    url.set_query(None);
    {
        let mut query = url.query_pairs_mut();
        for (key, value) in pairs {
            query.append_pair(&key, &value);
        }
        query.append_pair(CLI_LOGIN_BIND_PARAM, &proof);
    }
    Some(url.to_string())
}

/// Whether the loopback should be used: macOS only (Unix desktop), and never
/// on Linux (containers, WSL and forwarded X sessions open a browser that
/// cannot reach the loopback) or in SSH/cloud IDE sessions. Windows is not
/// supported by this rewrite.
pub fn login_loopback_supported<E: Fn(&str) -> Option<String>>(
    get_env: &E,
    platform: &str,
) -> bool {
    if platform != "darwin" && platform != "macos" {
        return false;
    }
    for name in ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"] {
        if get_env(name).is_some_and(|value| !value.is_empty()) {
            return false;
        }
    }
    cloud_ide_of(get_env) == "none"
}

pub fn cloud_ide_of<E: Fn(&str) -> Option<String>>(get_env: &E) -> &'static str {
    let value = |name: &str| get_env(name).map(|v| v.trim().to_string());
    if value("CODESPACES").is_some_and(|v| v.eq_ignore_ascii_case("true")) {
        return "codespaces";
    }
    if value("GITPOD_WORKSPACE_ID").is_some_and(|v| !v.is_empty()) {
        return "gitpod";
    }
    if value("CLOUD_SHELL").is_some_and(|v| v.eq_ignore_ascii_case("true")) {
        return "cloudshell";
    }
    if value("CODER").is_some_and(|v| v.eq_ignore_ascii_case("true")) {
        return "coder";
    }
    "none"
}

pub struct LoginLoopback {
    launch_url: String,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl LoginLoopback {
    pub fn launch_url(&self) -> &str {
        &self.launch_url
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for LoginLoopback {
    fn drop(&mut self) {
        self.stop();
    }
}

fn respond(mut stream: TcpStream, status: u16, reason: &str, headers: &[(&str, &str)], body: &str) {
    let mut response = format!("HTTP/1.1 {status} {reason}\r\n");
    for (name, value) in headers {
        response.push_str(&format!("{name}: {value}\r\n"));
    }
    if !headers.iter().any(|(name, _)| name.eq_ignore_ascii_case("content-type")) {
        response.push_str("content-type: text/plain; charset=utf-8\r\n");
    }
    response.push_str(&format!("content-length: {}\r\n", body.len()));
    response.push_str("connection: close\r\n\r\n");
    response.push_str(body);
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

fn text(stream: TcpStream, status: u16, reason: &str, body: &str) {
    respond(stream, status, reason, &[], body);
}

fn redirect(stream: TcpStream, location: &str) {
    respond(
        stream,
        302,
        "Found",
        &[
            ("location", location),
            ("referrer-policy", "no-referrer"),
            ("cache-control", "no-store"),
        ],
        "",
    );
}

fn read_request(stream: &mut TcpStream) -> Option<(String, String, String)> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let mut data = Vec::new();
    let mut buffer = [0u8; 1024];
    loop {
        let read = stream.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        data.extend_from_slice(&buffer[..read]);
        if data.windows(4).any(|window| window == b"\r\n\r\n") || data.len() > 16 * 1024 {
            break;
        }
    }
    let text = String::from_utf8_lossy(&data);
    let mut lines = text.split("\r\n");
    let request_line = lines.next()?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();
    let mut host = String::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("host")
        {
            host = value.trim().to_string();
            break;
        }
    }
    Some((method, target, host))
}

fn handle_connection(
    stream: TcpStream,
    port: u16,
    launch_token: &str,
    hosted_with_port: &str,
    fingerprint_hash: &str,
) {
    let mut reader = match stream.try_clone() {
        Ok(clone) => clone,
        Err(_) => return,
    };
    let Some((method, target, host)) = read_request(&mut reader) else {
        return;
    };
    let own_host = host == format!("127.0.0.1:{port}") || host == format!("localhost:{port}");
    if method != "GET" || !own_host {
        text(stream, 403, "Forbidden", "forbidden");
        return;
    }
    let (path, query) = target.split_once('?').unwrap_or((target.as_str(), ""));
    if let Some(token) = path.strip_prefix(LAUNCH_PREFIX) {
        if token == launch_token {
            redirect(stream, hosted_with_port);
        } else {
            text(
                stream,
                410,
                "Gone",
                "This sign-in link has expired. Start again from the terminal.",
            );
        }
        return;
    }
    if path == CLI_LOGIN_CONFIRM_PATH {
        let challenge = url::form_urlencoded::parse(query.as_bytes())
            .find(|(key, _)| key == CLI_LOGIN_CHALLENGE_PARAM)
            .map(|(_, value)| value.into_owned());
        match challenge {
            Some(challenge) if is_cli_login_challenge(&challenge) => {
                if let Some(location) =
                    cli_login_confirm_redirect(hosted_with_port, fingerprint_hash, &challenge)
                {
                    redirect(stream, &location);
                } else {
                    text(stream, 410, "Gone", "Start again from the terminal.");
                }
            }
            _ => text(stream, 410, "Gone", "Start again from the terminal."),
        }
        return;
    }
    text(stream, 404, "Not Found", "not found");
}

/// Start the loopback server for one login attempt. Returns None when it
/// cannot listen; the caller then opens the hosted URL as before.
pub fn start_login_loopback(
    hosted_login_url: &str,
    fingerprint_hash: &str,
    lifetime: Duration,
) -> Option<LoginLoopback> {
    let launch_token = base64url(&random_bytes(32));
    let listener = TcpListener::bind(("127.0.0.1", 0)).ok()?;
    let port = listener.local_addr().ok()?.port();
    let port = crate::loopback::cli_login_loopback_port(&port.to_string())?;
    let mut hosted = url::Url::parse(hosted_login_url).ok()?;
    hosted
        .query_pairs_mut()
        .append_pair(CLI_LOGIN_LOOPBACK_PORT_PARAM, &port.to_string());
    let hosted_with_port = hosted.to_string();
    listener.set_nonblocking(true).ok()?;

    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);
    let hosted_for_thread = hosted_with_port.clone();
    let hash_for_thread = fingerprint_hash.to_string();
    let token_for_thread = launch_token.clone();
    let thread = thread::spawn(move || {
        let started = Instant::now();
        while !stop_flag.load(Ordering::SeqCst) && started.elapsed() < lifetime {
            match listener.accept() {
                Ok((stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    handle_connection(
                        stream,
                        port,
                        &token_for_thread,
                        &hosted_for_thread,
                        &hash_for_thread,
                    );
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });

    Some(LoginLoopback {
        launch_url: format!("http://127.0.0.1:{port}{LAUNCH_PREFIX}{launch_token}"),
        stop,
        thread: Some(thread),
    })
}

#[allow(dead_code)]
fn open_dev_urandom() -> Option<File> {
    File::open("/dev/urandom").ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_challenge() -> String {
        base64url(&[7u8; 32])
    }

    #[test]
    fn challenge_and_port_validation_match_rules() {
        assert!(is_cli_login_challenge(&test_challenge()));
        assert!(!is_cli_login_challenge("short"));
        assert!(!is_cli_login_challenge(&"!".repeat(43)));
        assert_eq!(cli_login_loopback_port("1024"), Some(1024));
        assert_eq!(cli_login_loopback_port("65535"), Some(65535));
        assert_eq!(cli_login_loopback_port("1023"), None);
        assert_eq!(cli_login_loopback_port("0124"), None);
        assert_eq!(cli_login_loopback_port("65536"), None);
    }

    #[test]
    fn bind_proof_is_hmac_and_verifies() {
        let hash = "fingerprint-hash";
        let challenge = test_challenge();
        let proof = cli_login_bind_proof(hash, &challenge);
        assert_eq!(proof.len(), 43);
        assert!(verify_cli_login_bind_proof(hash, Some(&challenge), Some(&proof)));
        assert!(!verify_cli_login_bind_proof(hash, Some(&challenge), Some("bad")));
        assert!(!verify_cli_login_bind_proof("other", Some(&challenge), Some(&proof)));
        assert!(!verify_cli_login_bind_proof("", Some(&challenge), Some(&proof)));
    }

    #[test]
    fn confirm_redirect_moves_to_onboard_and_sets_bind() {
        let hosted = "https://freebuff.com/auth/login?code=abc&loopback_port=12345&cli_bind=old";
        let challenge = test_challenge();
        let redirect = cli_login_confirm_redirect(hosted, "fp-hash", &challenge).expect("redirect");
        assert!(redirect.starts_with("https://freebuff.com/onboard?"));
        assert!(redirect.contains("code=abc"));
        assert!(redirect.contains("loopback_port=12345"));
        assert!(!redirect.contains("cli_bind=old"));
        assert!(redirect.contains(&format!(
            "cli_bind={}",
            cli_login_bind_proof("fp-hash", &challenge)
        )));
    }

    #[test]
    fn loopback_support_and_cloud_ide_detection() {
        let none = |_name: &str| None;
        assert!(login_loopback_supported(&none, "darwin"));
        assert!(login_loopback_supported(&none, "macos"));
        assert!(!login_loopback_supported(&none, "linux"));
        assert!(!login_loopback_supported(&none, "win32"));
        let ssh = |name: &str| (name == "SSH_TTY").then(|| "x".to_string());
        assert!(!login_loopback_supported(&ssh, "darwin"));
        assert_eq!(cloud_ide_of(&none), "none");
        let codespaces = |name: &str| (name == "CODESPACES").then(|| "true".to_string());
        assert_eq!(cloud_ide_of(&codespaces), "codespaces");
        let gitpod = |name: &str| (name == "GITPOD_WORKSPACE_ID").then(|| "ws-1".to_string());
        assert_eq!(cloud_ide_of(&gitpod), "gitpod");
        assert!(!login_loopback_supported(&codespaces, "darwin"));
    }

    #[test]
    fn loopback_server_redirects_launch_confirms_and_refuses_foreign_host() {
        use std::io::{Read, Write};
        use std::net::TcpStream;

        let hosted = "https://freebuff.com/auth/login?code=abc";
        let hash = "fp-hash";
        let server = start_login_loopback(hosted, hash, Duration::from_secs(30)).expect("server");
        let launch_url = server.launch_url().to_string();
        let port: u16 = launch_url
            .strip_prefix("http://127.0.0.1:")
            .and_then(|rest| rest.split('/').next())
            .and_then(|port| port.parse().ok())
            .expect("port");

        let request = |target: &str, host: &str| {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
            let raw = format!("GET {target} HTTP/1.1\r\nHost: {host}\r\n\r\n");
            stream.write_all(raw.as_bytes()).expect("write");
            let mut response = String::new();
            stream.read_to_string(&mut response).expect("read");
            response
        };

        // Launch redirects to the hosted URL carrying loopback_port.
        let response = request(
            &launch_url["http://127.0.0.1:".len() + port.to_string().len()..],
            &format!("127.0.0.1:{port}"),
        );
        assert!(response.starts_with("HTTP/1.1 302"));
        assert!(response.contains("location: https://freebuff.com/auth/login?code=abc&amp;loopback_port=") || response.contains("loopback_port="));
        assert!(response.contains("loopback_port="));

        // Wrong launch token is 410.
        let response = request("/auth/login/launch/wrong", &format!("127.0.0.1:{port}"));
        assert!(response.starts_with("HTTP/1.1 410"));

        // Foreign Host is refused.
        let response = request("/auth/login/launch/wrong", "evil.example:80");
        assert!(response.starts_with("HTTP/1.1 403"));

        // Confirm with a valid challenge redirects with cli_bind.
        let challenge = test_challenge();
        let response = request(
            &format!("{CLI_LOGIN_CONFIRM_PATH}?challenge={challenge}"),
            &format!("localhost:{port}"),
        );
        assert!(response.starts_with("HTTP/1.1 302"));
        assert!(response.contains("location: https://freebuff.com/onboard?"));
        assert!(response.contains("cli_bind="));

        // Unknown path is 404.
        let response = request("/nope", &format!("127.0.0.1:{port}"));
        assert!(response.starts_with("HTTP/1.1 404"));

        drop(server);
    }
}
