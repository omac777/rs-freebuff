//! Doctor network checks ported from `common/src/doctor/node/network.ts`:
//! reachability, TLS interception, DNS, hosts file, proxy, environment, clock.

use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use regex::Regex;

use crate::doctor::{Finding, Severity};
use crate::download::block_on;

const CLOCK_SKEW_WARN_MS: i64 = 20_000;
const CLOCK_SKEW_ERROR_MS: i64 = 5 * 60_000;
const NETWORK_TIMEOUT: Duration = Duration::from_secs(6);
const PROXY_TIMEOUT: Duration = Duration::from_secs(3);

fn finding(
    id: &str,
    severity: Severity,
    area: &str,
    title: impl Into<String>,
    detail: impl Into<String>,
    steps: &[&str],
) -> Finding {
    Finding {
        id: id.to_string(),
        severity,
        area: area.to_string(),
        title: title.into(),
        detail: detail.into(),
        steps: steps.iter().map(|step| (*step).to_string()).collect(),
    }
}

// ---------------------------------------------------------------- errors

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetworkErrorKind {
    Dns,
    Refused,
    Timeout,
    Reset,
    Tls,
    Offline,
    Other,
}

impl NetworkErrorKind {
    fn why(self) -> &'static str {
        match self {
            Self::Dns => "its name could not be looked up (DNS)",
            Self::Refused => "the connection was refused",
            Self::Timeout => "it did not answer in time",
            Self::Reset => "the connection was cut off",
            Self::Tls => "its security certificate was rejected",
            Self::Offline => "there is no route to it",
            Self::Other => "the request failed",
        }
    }

    fn steps(self) -> &'static [&'static str] {
        match self {
            Self::Dns => &[
                "Check that you are online.",
                "If you use a DNS filter, ad blocker or Pi-hole, allow freebuff.com and codebuff.com.",
                "Check the hosts file finding in this report.",
            ],
            Self::Refused => &[
                "A firewall, VPN or proxy is blocking it. Allow freebuff.com and codebuff.com.",
            ],
            Self::Timeout => &[
                "Check your connection.",
                "If you use a VPN or proxy, try without it.",
            ],
            Self::Reset => &[
                "A firewall, VPN or antivirus web shield may be interrupting it. Allow freebuff.com and codebuff.com.",
            ],
            Self::Tls => &[
                "Turn off HTTPS or SSL scanning in your antivirus, or exclude freebuff.com and codebuff.com.",
                "On a work network, ask IT to exempt freebuff.com and codebuff.com from TLS inspection.",
                "Check that your clock is correct.",
            ],
            Self::Offline => &["Check that you are online."],
            Self::Other => &["Check your connection, VPN and firewall."],
        }
    }
}

pub fn classify_network_error_text(text: &str) -> NetworkErrorKind {
    let tls = Regex::new(r"CERT|certificate|SSL|TLS|self[- ]signed|UNABLE_TO_(?:GET|VERIFY)")
        .expect("tls pattern is valid");
    let dns = Regex::new(r"ENOTFOUND|EAI_AGAIN|getaddrinfo|DNS|resolve host|failed to lookup address")
        .expect("dns pattern is valid");
    let refused =
        Regex::new(r"ECONNREFUSED|ConnectionRefused|connection refused").expect("refused pattern");
    let timeout =
        Regex::new(r"ETIMEDOUT|Timeout|timed out|AbortError|operation timed out").expect("timeout pattern");
    let reset = Regex::new(r"ECONNRESET|socket hang up|ConnectionClosed|EPIPE|connection reset")
        .expect("reset pattern");
    let offline = Regex::new(
        r"ENETUNREACH|EHOSTUNREACH|FailedToOpenSocket|network is unreachable|No route to host",
    )
    .expect("offline pattern");
    if tls.is_match(text) {
        NetworkErrorKind::Tls
    } else if dns.is_match(text) {
        NetworkErrorKind::Dns
    } else if refused.is_match(text) {
        NetworkErrorKind::Refused
    } else if timeout.is_match(text) {
        NetworkErrorKind::Timeout
    } else if reset.is_match(text) {
        NetworkErrorKind::Reset
    } else if offline.is_match(text) {
        NetworkErrorKind::Offline
    } else {
        NetworkErrorKind::Other
    }
}

// ---------------------------------------------------------------- clock

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClockReading {
    Reading { skew_ms: i64, rtt_ms: u64 },
    Error(String),
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

/// Read the HTTP `Date` header with a HEAD request. Redirects are not followed.
pub fn read_clock_skew(url: &str) -> ClockReading {
    block_on(read_clock_skew_async(url))
}

/// Async version of [`read_clock_skew`].
pub async fn read_clock_skew_async(url: &str) -> ClockReading {
    let started = now_ms();
    let client = match reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(NETWORK_TIMEOUT)
        .read_timeout(NETWORK_TIMEOUT)
        .build()
    {
        Ok(client) => client,
        Err(error) => {
            return ClockReading::Error(
                classify_network_error_text(&error.to_string())
                    .why()
                    .to_string(),
            );
        }
    };
    let response = match client.head(url).send().await {
        Ok(response) => response,
        Err(error) => {
            return ClockReading::Error(
                classify_network_error_text(&error.to_string())
                    .why()
                    .to_string(),
            );
        }
    };
    let ended = now_ms();
    let header = response
        .headers()
        .get("date")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    drop(response);
    let Some(header) = header else {
        return ClockReading::Error("no-date".to_string());
    };
    let Ok(server_time) = httpdate::parse_http_date(&header) else {
        return ClockReading::Error("no-date".to_string());
    };
    let server_ms = server_time
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0);
    let skew_ms = (started + ended) / 2 - (server_ms + 500);
    ClockReading::Reading {
        skew_ms,
        rtt_ms: (ended - started).max(0) as u64,
    }
}

pub fn clock_finding(reading: &ClockReading, platform: &str) -> Finding {
    let ClockReading::Reading { skew_ms, .. } = reading else {
        return finding(
            "clock.unknown",
            Severity::Info,
            "clock",
            "Could not compare your clock with Freebuff",
            "The server did not answer, so the clock check was skipped. See the network findings.",
            &[],
        );
    };
    let seconds = (skew_ms.abs() as f64 / 1000.0).round() as i64;
    let direction = if *skew_ms > 0 { "ahead" } else { "behind" };
    let amount = if seconds >= 120 {
        format!("{} min", (seconds as f64 / 60.0).round() as i64)
    } else {
        format!("{seconds} s")
    };
    if skew_ms.abs() <= CLOCK_SKEW_WARN_MS {
        return finding(
            "clock.ok",
            Severity::Ok,
            "clock",
            "Your clock is in sync",
            format!("Within {seconds} s of Freebuff's servers."),
            &[],
        );
    }
    let effect = "Sign-in tokens and secure connections carry time limits, and a clock this far off can make them fail.";
    let steps: &[&str] = if platform == "darwin" || platform == "macos" {
        &[
            "Open System Settings > General > Date & Time.",
            "Turn on \"Set time and date automatically\".",
            "Restart Freebuff.",
        ]
    } else {
        &[
            "Turn on automatic time sync: `timedatectl set-ntp true` on most distributions.",
            "Restart Freebuff.",
        ]
    };
    finding(
        "clock.skew",
        if skew_ms.abs() > CLOCK_SKEW_ERROR_MS {
            Severity::Error
        } else {
            Severity::Warning
        },
        "clock",
        format!("Your computer's clock is {amount} {direction}"),
        format!("{effect} Set your clock to sync automatically."),
        steps,
    )
}

// ---------------------------------------------------------------- reachability

#[derive(Debug, Clone)]
pub struct Endpoint {
    pub id: &'static str,
    pub label: &'static str,
    pub url: String,
}

#[derive(Debug, Clone)]
pub enum ProbeOutcome {
    Ok { status: u16 },
    Err(NetworkErrorKind),
}

#[derive(Debug, Clone)]
pub struct EndpointResult {
    pub endpoint: Endpoint,
    pub ms: u64,
    pub outcome: ProbeOutcome,
}

fn probe_client() -> Option<reqwest::Client> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(NETWORK_TIMEOUT)
        .read_timeout(NETWORK_TIMEOUT)
        .user_agent(concat!("freebuff-doctor/", env!("CARGO_PKG_VERSION")))
        .build()
        .ok()
}

pub fn probe_endpoint(endpoint: Endpoint) -> EndpointResult {
    block_on(probe_endpoint_async(endpoint))
}

pub async fn probe_endpoint_async(endpoint: Endpoint) -> EndpointResult {
    let started = now_ms();
    let outcome = match probe_client() {
        Some(client) => match client.get(&endpoint.url).send().await {
            Ok(response) => ProbeOutcome::Ok {
                status: response.status().as_u16(),
            },
            Err(error) => ProbeOutcome::Err(classify_network_error_text(&error.to_string())),
        },
        None => ProbeOutcome::Err(classify_network_error_text("client build failed")),
    };
    EndpointResult {
        endpoint,
        ms: (now_ms() - started).max(0) as u64,
        outcome,
    }
}

pub fn endpoint_findings(results: &[EndpointResult]) -> Vec<Finding> {
    let failed: Vec<&EndpointResult> = results
        .iter()
        .filter(|result| matches!(result.outcome, ProbeOutcome::Err(_)))
        .collect();
    if failed.is_empty() {
        let labels: Vec<&str> = results.iter().map(|r| r.endpoint.label).collect();
        return vec![finding(
            "network.reachable",
            Severity::Ok,
            "network",
            "Freebuff is reachable",
            format!("Reached {}.", labels.join(", ")),
            &[],
        )];
    }
    failed
        .iter()
        .map(|result| {
            let ProbeOutcome::Err(kind) = result.outcome else {
                unreachable!("filtered to failures");
            };
            let title = if kind == NetworkErrorKind::Tls {
                format!("Can't reach {}: HTTPS is being intercepted", result.endpoint.label)
            } else {
                format!("Can't reach {}", result.endpoint.label)
            };
            let detail = format!(
                "Freebuff could not reach {} because {}.{}",
                result.endpoint.label,
                kind.why(),
                if kind == NetworkErrorKind::Tls {
                    " This is what HTTPS scanning by antivirus or a corporate proxy looks like from inside the app."
                } else {
                    ""
                }
            );
            finding(
                &format!("network.unreachable.{}", result.endpoint.id),
                if result.endpoint.id == "api" {
                    Severity::Error
                } else {
                    Severity::Warning
                },
                "network",
                title,
                detail,
                kind.steps(),
            )
        })
        .collect()
}

// ---------------------------------------------------------------- TLS

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TlsInspection {
    Inspected {
        authorized: bool,
        issuers: Vec<String>,
    },
    Error(NetworkErrorKind),
}

fn tcp_connect_443(host: &str) -> Result<TcpStream, String> {
    let address = format!("{host}:443");
    let addrs: Vec<_> = address
        .to_socket_addrs()
        .map_err(|error| error.to_string())?
        .collect();
    for addr in addrs {
        if let Ok(stream) = TcpStream::connect_timeout(&addr, NETWORK_TIMEOUT) {
            let _ = stream.set_read_timeout(Some(NETWORK_TIMEOUT));
            let _ = stream.set_write_timeout(Some(NETWORK_TIMEOUT));
            return Ok(stream);
        }
    }
    Err("connection timed out".to_string())
}

// ---------------------------------------------------------------- DER issuer parsing (nom)

/// Read one DER tag-length-value. Returns the tag byte and the content slice.
fn der_tlv(input: &[u8]) -> nom::IResult<&[u8], (u8, &[u8])> {
    use nom::bytes::complete::take;
    use nom::number::complete::be_u8;
    let (rest, tag) = be_u8(input)?;
    let (rest, length_byte) = be_u8(rest)?;
    let (rest, length) = if length_byte & 0x80 == 0 {
        (rest, length_byte as usize)
    } else {
        let count = (length_byte & 0x7f) as usize;
        if count == 0 || count > 4 {
            return Err(nom::Err::Error(nom::error::Error::new(
                input,
                nom::error::ErrorKind::LengthValue,
            )));
        }
        let (rest, bytes) = take(count)(rest)?;
        let mut length = 0usize;
        for byte in bytes {
            length = (length << 8) | usize::from(*byte);
        }
        (rest, length)
    };
    let (rest, content) = take(length)(rest)?;
    Ok((rest, (tag, content)))
}

fn der_children(mut input: &[u8]) -> Option<Vec<(u8, &[u8])>> {
    let mut children = Vec::new();
    while !input.is_empty() {
        let (rest, (tag, content)) = der_tlv(input).ok()?;
        children.push((tag, content));
        input = rest;
    }
    Some(children)
}

fn der_string(tag: u8, content: &[u8]) -> Option<String> {
    match tag {
        0x0c | 0x13 | 0x16 | 0x14 | 0x1a => Some(String::from_utf8_lossy(content).into_owned()),
        0x1e => {
            if content.len() % 2 != 0 {
                return None;
            }
            let units: Vec<u16> = content
                .chunks(2)
                .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
                .collect();
            Some(String::from_utf16_lossy(&units))
        }
        _ => None,
    }
}

/// Issuer organization and common name from a DER certificate, e.g.
/// "Let's Encrypt / R11". A small X.509 walk over TBSCertificate.issuer.
fn certificate_issuer_from_der(der: &[u8]) -> Option<String> {
    let (_, (tag, cert_content)) = der_tlv(der).ok()?;
    if tag != 0x30 {
        return None;
    }
    let cert_fields = der_children(cert_content)?;
    let (tbs_tag, tbs_content) = *cert_fields.first()?;
    if tbs_tag != 0x30 {
        return None;
    }
    let tbs_fields = der_children(tbs_content)?;
    // TBSCertificate: optional [0] version, serialNumber, signature, issuer.
    let mut index = 0;
    if tbs_fields.first().map(|(tag, _)| *tag) == Some(0xa0) {
        index = 1;
    }
    let (issuer_tag, issuer_content) = *tbs_fields.get(index + 2)?;
    if issuer_tag != 0x30 {
        return None;
    }
    let mut organizations = Vec::new();
    let mut common_names = Vec::new();
    for (rdn_tag, rdn_content) in der_children(issuer_content)? {
        if rdn_tag != 0x31 {
            continue;
        }
        for (attr_tag, attr_content) in der_children(rdn_content)? {
            if attr_tag != 0x30 {
                continue;
            }
            let Some(parts) = der_children(attr_content) else {
                continue;
            };
            let Some(&(oid_tag, oid)) = parts.first() else {
                continue;
            };
            let Some(&(value_tag, value)) = parts.get(1) else {
                continue;
            };
            if oid_tag != 0x06 {
                continue;
            }
            let is_organization = oid == [0x55, 0x04, 0x0a];
            let is_common_name = oid == [0x55, 0x04, 0x03];
            if !is_organization && !is_common_name {
                continue;
            }
            if let Some(text) = der_string(value_tag, value).filter(|text| !text.is_empty()) {
                if is_organization {
                    organizations.push(text);
                } else {
                    common_names.push(text);
                }
            }
        }
    }
    let mut parts = organizations;
    parts.extend(common_names);
    let name = parts.join(" / ");
    (!name.is_empty()).then_some(name)
}

fn certificate_issuer_name(cert: &native_tls::Certificate) -> Option<String> {
    let der = cert.to_der().ok()?;
    certificate_issuer_from_der(&der)
}

/// Attempt the verified handshake first. If it fails with a certificate
/// error, open an unverified connection just to read the issuer name.
pub fn inspect_tls(host: &str) -> TlsInspection {
    let stream = match tcp_connect_443(host) {
        Ok(stream) => stream,
        Err(error) => return TlsInspection::Error(classify_network_error_text(&error)),
    };
    let verified = match native_tls::TlsConnector::new() {
        Ok(connector) => connector.connect(host, stream),
        Err(_) => return TlsInspection::Error(NetworkErrorKind::Other),
    };
    match verified {
        Ok(tls_stream) => {
            let mut issuers = Vec::new();
            if let Ok(Some(cert)) = tls_stream.peer_certificate()
                && let Some(name) = certificate_issuer_name(&cert)
            {
                issuers.push(name);
            }
            TlsInspection::Inspected {
                authorized: true,
                issuers,
            }
        }
        Err(error) => {
            let text = error.to_string();
            let kind = classify_network_error_text(&text);
            if kind != NetworkErrorKind::Tls && !text.to_ascii_lowercase().contains("handshake") {
                return TlsInspection::Error(kind);
            }
            let mut issuers = Vec::new();
            if let Ok(connector) = native_tls::TlsConnector::builder()
                .danger_accept_invalid_certs(true)
                .danger_accept_invalid_hostnames(true)
                .build()
            {
                match tcp_connect_443(host) {
                    Ok(stream) => {
                        if let Ok(tls_stream) = connector.connect(host, stream)
                            && let Ok(Some(cert)) = tls_stream.peer_certificate()
                            && let Some(name) = certificate_issuer_name(&cert)
                        {
                            issuers.push(name);
                        }
                    }
                    Err(inner) => {
                        return TlsInspection::Error(classify_network_error_text(&inner));
                    }
                }
            }
            TlsInspection::Inspected {
                authorized: false,
                issuers,
            }
        }
    }
}

pub fn is_interceptor_issuer(name: &str) -> bool {
    Regex::new(r"Avast|AVG|Kaspersky|ESET|Bitdefender|Norton|Symantec|McAfee|Sophos|Trend ?Micro|Webroot|F-Secure|Malwarebytes|Zscaler|Netskope|Fortinet|FortiGate|Palo Alto|Cisco Umbrella|Blue ?Coat|Forcepoint|Barracuda|Check ?Point|Cloudflare Gateway|mitmproxy|Charles Proxy|Fiddler|DO_NOT_TRUST|Proxy")
        .expect("interceptor pattern is valid")
        .is_match(name)
}

pub fn tls_finding(host: &str, inspection: &TlsInspection) -> Finding {
    let TlsInspection::Inspected { authorized, issuers } = inspection else {
        return finding(
            "tls.unknown",
            Severity::Info,
            "network",
            format!("Could not inspect the secure connection to {host}"),
            "The connection failed before its certificate could be read. See the network findings.",
            &[],
        );
    };
    let interceptor = issuers.iter().find(|name| is_interceptor_issuer(name));
    if !authorized || interceptor.is_some() {
        let by = interceptor
            .map(|name| format!(" The certificate was issued by \"{name}\", not by a public authority."))
            .unwrap_or_default();
        return finding(
            "tls.intercepted",
            if *authorized {
                Severity::Warning
            } else {
                Severity::Error
            },
            "network",
            "HTTPS to Freebuff is being intercepted",
            format!(
                "Something between this computer and {host} replaces Freebuff's certificate.{by} Antivirus HTTPS scanning and corporate proxies do this, and it makes Freebuff fail with \"Can't reach Freebuff\"."
            ),
            NetworkErrorKind::Tls.steps(),
        );
    }
    finding(
        "tls.ok",
        Severity::Ok,
        "network",
        "Secure connections are not intercepted",
        format!("{host} presented a certificate from a public authority."),
        &[],
    )
}

// ---------------------------------------------------------------- DNS and hosts

const FREEBUFF_DOMAINS: [&str; 2] = ["freebuff.com", "codebuff.com"];

pub fn is_local_address(address: &str) -> bool {
    Regex::new(r"^(?:0\.0\.0\.0|127\.|10\.|192\.168\.|172\.(?:1[6-9]|2\d|3[01])\.|169\.254\.|::1?$|::ffff:127\.|f[cd][0-9a-f]{2}:|fe80:)")
        .expect("local address pattern is valid")
        .is_match(address)
}

pub fn resolve_host(host: &str) -> Result<Vec<String>, NetworkErrorKind> {
    let mut addresses = Vec::new();
    let resolved = (host, 0u16)
        .to_socket_addrs()
        .map_err(|error| classify_network_error_text(&error.to_string()))?;
    for addr in resolved {
        addresses.push(addr.ip().to_string());
    }
    Ok(addresses)
}

pub fn dns_findings<F>(hosts: &[&str], resolve: F) -> Vec<Finding>
where
    F: Fn(&str) -> Result<Vec<String>, NetworkErrorKind>,
{
    let mut out = Vec::new();
    for host in hosts {
        let Ok(addresses) = resolve(host) else {
            // Reachability reports why the lookup failed.
            continue;
        };
        if addresses.iter().any(|address| is_local_address(address)) {
            out.push(finding(
                &format!("dns.blocked.{host}"),
                Severity::Error,
                "network",
                format!("{host} points at this computer or your local network"),
                format!(
                    "Your system resolves {host} to a local address, so Freebuff's requests never leave your network. A hosts file entry, ad blocker, Pi-hole or DNS filter does this."
                ),
                &[
                    "Remove the entry from your hosts file, or allow the domain in your DNS filter.",
                    "Restart Freebuff.",
                ],
            ));
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostsEntry {
    pub address: String,
    pub host: String,
}

/// Hosts-file lines that name one of our domains (or a subdomain), comments ignored.
pub fn hosts_file_entries(text: &str) -> Vec<HostsEntry> {
    let mut entries = Vec::new();
    let comment = Regex::new(r"#.*").expect("comment pattern is valid");
    let whitespace = Regex::new(r"\s+").expect("whitespace pattern is valid");
    for raw in text.lines() {
        let without_comment = comment.replace(raw, "");
        let line = without_comment.trim();
        if line.is_empty() {
            continue;
        }
        let fields: Vec<&str> = whitespace.split(line).filter(|part| !part.is_empty()).collect();
        let Some((address, names)) = fields.split_first() else {
            continue;
        };
        for name in names {
            let host = name.to_ascii_lowercase();
            if FREEBUFF_DOMAINS
                .iter()
                .any(|domain| host == *domain || host.ends_with(&format!(".{domain}")))
            {
                entries.push(HostsEntry {
                    address: (*address).to_string(),
                    host,
                });
            }
        }
    }
    entries
}

pub fn hosts_finding(entries: &[HostsEntry]) -> Finding {
    if entries.is_empty() {
        return finding(
            "hosts.ok",
            Severity::Ok,
            "network",
            "Your hosts file does not redirect Freebuff",
            "No entries for Freebuff domains.",
            &[],
        );
    }
    let mut hosts: Vec<&str> = Vec::new();
    for entry in entries {
        if !hosts.contains(&entry.host.as_str()) {
            hosts.push(&entry.host);
        }
    }
    let count = entries.len();
    finding(
        "hosts.pinned",
        Severity::Error,
        "network",
        "Your hosts file redirects Freebuff",
        format!(
            "It has {count} {} for {}. Freebuff's addresses change, so a pinned or blocked entry breaks it.",
            if count == 1 { "entry" } else { "entries" },
            hosts.join(", ")
        ),
        &[
            "Open the hosts file as an administrator and delete those lines.",
            "Restart Freebuff.",
        ],
    )
}

// ---------------------------------------------------------------- proxy and environment

const PROXY_VARS: [&str; 6] = [
    "HTTPS_PROXY",
    "https_proxy",
    "HTTP_PROXY",
    "http_proxy",
    "ALL_PROXY",
    "all_proxy",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfiguredProxy {
    pub variable: String,
    pub host: String,
    pub port: u16,
}

/// Unique proxy hosts, preserving first-variable order. Host and port only: a
/// proxy URL can carry a user name and password.
pub fn configured_proxies<E: Fn(&str) -> Option<String>>(get_env: &E) -> Vec<ConfiguredProxy> {
    let mut seen: Vec<ConfiguredProxy> = Vec::new();
    for variable in PROXY_VARS {
        let Some(value) = get_env(variable).filter(|value| !value.is_empty()) else {
            continue;
        };
        let candidate = if value.contains("://") {
            value
        } else {
            format!("http://{value}")
        };
        let parsed = url::Url::parse(&candidate).ok().and_then(|url| {
            let host = url.host_str()?.to_string();
            let port = url
                .port_or_known_default()
                .unwrap_or(if url.scheme() == "https" { 443 } else { 80 });
            Some((host, port))
        });
        match parsed {
            Some((host, port)) => {
                let key = format!("{host}:{port}");
                if !seen
                    .iter()
                    .any(|proxy| format!("{}:{}", proxy.host, proxy.port) == key)
                {
                    seen.push(ConfiguredProxy {
                        variable: variable.to_string(),
                        host,
                        port,
                    });
                }
            }
            None => seen.push(ConfiguredProxy {
                variable: variable.to_string(),
                host: String::new(),
                port: 0,
            }),
        }
    }
    seen
}

fn tcp_reachable(host: &str, port: u16) -> bool {
    let Ok(addrs) = (host, port).to_socket_addrs() else {
        return false;
    };
    for addr in addrs {
        if TcpStream::connect_timeout(&addr, PROXY_TIMEOUT).is_ok() {
            return true;
        }
    }
    false
}

pub fn proxy_findings<E: Fn(&str) -> Option<String>>(get_env: &E) -> Vec<Finding> {
    proxy_findings_with(get_env, tcp_reachable)
}

pub fn proxy_findings_with<E, R>(get_env: &E, reachable: R) -> Vec<Finding>
where
    E: Fn(&str) -> Option<String>,
    R: Fn(&str, u16) -> bool,
{
    let proxies = configured_proxies(get_env);
    let mut out = Vec::new();
    for proxy in &proxies {
        if proxy.host.is_empty() {
            out.push(finding(
                &format!("proxy.invalid.{}", proxy.variable.to_lowercase()),
                Severity::Warning,
                "network",
                format!("{} is not a valid proxy address", proxy.variable),
                "Freebuff sends its requests through this setting, and it cannot be read.",
                &[&format!(
                    "Fix or remove the {} environment variable.",
                    proxy.variable
                )],
            ));
            continue;
        }
        if !reachable(&proxy.host, proxy.port) {
            out.push(finding(
                &format!("proxy.down.{}", proxy.variable.to_lowercase()),
                Severity::Error,
                "network",
                format!("The proxy in {} does not answer", proxy.variable),
                format!(
                    "{} sends Freebuff's requests through {}:{}, which refused or ignored a connection.",
                    proxy.variable, proxy.host, proxy.port
                ),
                &[
                    "Start the proxy, or remove the variable if you no longer use it.",
                    "Restart Freebuff (and your terminal) after changing it.",
                ],
            ));
        }
    }
    if !proxies.is_empty() && out.is_empty() {
        let list: Vec<String> = proxies
            .iter()
            .map(|proxy| format!("{}:{}", proxy.host, proxy.port))
            .collect();
        out.push(finding(
            "proxy.ok",
            Severity::Info,
            "network",
            "A proxy is configured",
            format!(
                "Requests go through {}, which answers. If it inspects HTTPS, see the secure-connection finding.",
                list.join(", ")
            ),
            &[],
        ));
    }
    out
}

pub fn environment_findings<E: Fn(&str) -> Option<String>>(get_env: &E) -> Vec<Finding> {
    let mut out = Vec::new();
    if get_env("NODE_TLS_REJECT_UNAUTHORIZED").as_deref() == Some("0") {
        out.push(finding(
            "env.tls-verification-off",
            Severity::Warning,
            "environment",
            "Certificate checking is turned off",
            "NODE_TLS_REJECT_UNAUTHORIZED=0 makes JavaScript tools accept any certificate, including an attacker's. It is usually left over from working around a proxy.",
            &[
                "Remove NODE_TLS_REJECT_UNAUTHORIZED from your environment.",
                "If a corporate proxy needs it, point NODE_EXTRA_CA_CERTS at the proxy's root certificate instead.",
            ],
        ));
    }
    if get_env("NODE_EXTRA_CA_CERTS").is_some_and(|v| !v.is_empty())
        || get_env("SSL_CERT_FILE").is_some_and(|v| !v.is_empty())
    {
        out.push(finding(
            "env.extra-ca",
            Severity::Info,
            "environment",
            "Extra trusted certificates are configured",
            "NODE_EXTRA_CA_CERTS or SSL_CERT_FILE adds certificates JavaScript tools trust. This is normal behind a corporate proxy.",
            &[],
        ));
    }
    if let Some(options) = get_env("NODE_OPTIONS")
        && Regex::new(r"--(?:require|import|loader|experimental-loader)\b|-r\s")
            .expect("node options pattern is valid")
            .is_match(&options)
    {
        out.push(finding(
            "env.node-options-preload",
            Severity::Warning,
            "environment",
            "NODE_OPTIONS loads extra code into every Node process",
            "A preload in NODE_OPTIONS runs inside Freebuff's tools too and can break them.",
            &["Remove the preload from NODE_OPTIONS, or unset it before starting Freebuff."],
        ));
    }
    out
}

// ---------------------------------------------------------------- report wiring

pub fn api_base_url<E: Fn(&str) -> Option<String>>(get_env: &E) -> String {
    get_env("NEXT_PUBLIC_CODEBUFF_APP_URL")
        .or_else(|| get_env("NEXT_PUBLIC_FREEBUFF_APP_URL"))
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "https://codebuff.com".to_string())
        .trim_end_matches('/')
        .to_string()
}

pub fn network_findings<E: Fn(&str) -> Option<String>>(api_url: &str, get_env: &E) -> Vec<Finding> {
    let mut out = Vec::new();
    let endpoints = vec![
        Endpoint {
            id: "api",
            label: "the Freebuff API",
            url: api_url.to_string(),
        },
        Endpoint {
            id: "web",
            label: "freebuff.com",
            url: "https://freebuff.com".to_string(),
        },
        Endpoint {
            id: "npm",
            label: "the npm registry (updates)",
            url: "https://registry.npmjs.org/".to_string(),
        },
    ];
    let results: Vec<EndpointResult> = endpoints.into_iter().map(probe_endpoint).collect();
    out.extend(endpoint_findings(&results));

    let host = url::Url::parse(api_url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_string))
        .unwrap_or_else(|| "codebuff.com".to_string());
    out.push(tls_finding(&host, &inspect_tls(&host)));

    let hosts: Vec<&str> = if host == "freebuff.com" {
        vec!["freebuff.com"]
    } else {
        vec![host.as_str(), "freebuff.com"]
    };
    out.extend(dns_findings(&hosts, resolve_host));

    if let Ok(text) = std::fs::read_to_string("/etc/hosts") {
        out.push(hosts_finding(&hosts_file_entries(&text)));
    }

    out.extend(proxy_findings(get_env));
    out.extend(environment_findings(get_env));

    let reading = read_clock_skew(api_url);
    out.push(clock_finding(&reading, std::env::consts::OS));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_env(_name: &str) -> Option<String> {
        None
    }

    #[test]
    fn network_errors_are_classified() {
        assert_eq!(classify_network_error_text("certificate verify failed"), NetworkErrorKind::Tls);
        assert_eq!(
            classify_network_error_text("getaddrinfo ENOTFOUND freebuff.com"),
            NetworkErrorKind::Dns
        );
        assert_eq!(
            classify_network_error_text("connect ECONNREFUSED 127.0.0.1:9"),
            NetworkErrorKind::Refused
        );
        assert_eq!(classify_network_error_text("operation timed out"), NetworkErrorKind::Timeout);
        assert_eq!(
            classify_network_error_text("socket hang up"),
            NetworkErrorKind::Reset
        );
        assert_eq!(
            classify_network_error_text("network is unreachable"),
            NetworkErrorKind::Offline
        );
        assert_eq!(classify_network_error_text("weird"), NetworkErrorKind::Other);
    }

    #[test]
    fn clock_finding_matches_thresholds() {
        let ok = clock_finding(
            &ClockReading::Reading {
                skew_ms: 10_000,
                rtt_ms: 50,
            },
            "linux",
        );
        assert_eq!(ok.id, "clock.ok");
        assert_eq!(ok.severity, Severity::Ok);

        let warn = clock_finding(
            &ClockReading::Reading {
                skew_ms: 60_000,
                rtt_ms: 50,
            },
            "linux",
        );
        assert_eq!(warn.id, "clock.skew");
        assert_eq!(warn.severity, Severity::Warning);
        assert!(warn.title.contains("min ahead"));

        let error = clock_finding(
            &ClockReading::Reading {
                skew_ms: -600_000,
                rtt_ms: 50,
            },
            "linux",
        );
        assert_eq!(error.severity, Severity::Error);
        assert!(error.title.contains("behind"));

        let unknown = clock_finding(&ClockReading::Error("timeout".to_string()), "linux");
        assert_eq!(unknown.id, "clock.unknown");
        assert_eq!(unknown.severity, Severity::Info);
    }

    #[test]
    fn endpoint_findings_report_all_pass_or_failures() {
        let ok = vec![EndpointResult {
            endpoint: Endpoint {
                id: "api",
                label: "the Freebuff API",
                url: "https://example.test".to_string(),
            },
            ms: 10,
            outcome: ProbeOutcome::Ok { status: 404 },
        }];
        let findings = endpoint_findings(&ok);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].id, "network.reachable");

        let failed = vec![
            EndpointResult {
                endpoint: Endpoint {
                    id: "api",
                    label: "the Freebuff API",
                    url: "https://example.test".to_string(),
                },
                ms: 10,
                outcome: ProbeOutcome::Err(NetworkErrorKind::Tls),
            },
            EndpointResult {
                endpoint: Endpoint {
                    id: "web",
                    label: "freebuff.com",
                    url: "https://freebuff.com".to_string(),
                },
                ms: 10,
                outcome: ProbeOutcome::Err(NetworkErrorKind::Dns),
            },
        ];
        let findings = endpoint_findings(&failed);
        assert_eq!(findings.len(), 2);
        assert_eq!(findings[0].id, "network.unreachable.api");
        assert_eq!(findings[0].severity, Severity::Error);
        assert!(findings[0].title.contains("HTTPS is being intercepted"));
        assert_eq!(findings[1].severity, Severity::Warning);
    }

    fn der_encode(tag: u8, content: &[u8]) -> Vec<u8> {
        let mut out = vec![tag];
        if content.len() < 0x80 {
            out.push(content.len() as u8);
        } else {
            out.push(0x82);
            out.push((content.len() >> 8) as u8);
            out.push(content.len() as u8);
        }
        out.extend_from_slice(content);
        out
    }

    fn der_sequence(items: &[Vec<u8>]) -> Vec<u8> {
        let mut content = Vec::new();
        for item in items {
            content.extend_from_slice(item);
        }
        der_encode(0x30, &content)
    }

    #[test]
    fn der_issuer_parser_reads_organization_and_common_name() {
        let oid_org = der_encode(0x06, &[0x55, 0x04, 0x0a]);
        let val_org = der_encode(0x0c, b"Zscaler");
        let attr_org = der_sequence(&[oid_org, val_org]);
        let rdn_org = der_encode(0x31, &attr_org);

        let oid_cn = der_encode(0x06, &[0x55, 0x04, 0x03]);
        let val_cn = der_encode(0x13, b"Root CA");
        let attr_cn = der_sequence(&[oid_cn, val_cn]);
        let rdn_cn = der_encode(0x31, &attr_cn);

        let mut issuer_content = Vec::new();
        issuer_content.extend_from_slice(&rdn_org);
        issuer_content.extend_from_slice(&rdn_cn);
        let issuer = der_encode(0x30, &issuer_content);

        let serial = der_encode(0x02, &[0x01]);
        let signature = der_sequence(&[]);
        let tbs = der_sequence(&[serial, signature, issuer]);
        let cert = der_sequence(&[tbs]);
        assert_eq!(
            certificate_issuer_from_der(&cert).as_deref(),
            Some("Zscaler / Root CA")
        );
        assert!(certificate_issuer_from_der(&[0x30, 0x00]).is_none());
    }

    #[test]
    fn tls_finding_detects_interception_and_reports_ok() {
        let ok = tls_finding(
            "codebuff.com",
            &TlsInspection::Inspected {
                authorized: true,
                issuers: vec!["Let's Encrypt".to_string()],
            },
        );
        assert_eq!(ok.id, "tls.ok");

        let intercepted = tls_finding(
            "codebuff.com",
            &TlsInspection::Inspected {
                authorized: true,
                issuers: vec!["Zscaler Root CA".to_string()],
            },
        );
        assert_eq!(intercepted.id, "tls.intercepted");
        assert_eq!(intercepted.severity, Severity::Warning);
        assert!(intercepted.detail.contains("Zscaler Root CA"));

        let unauthorized = tls_finding(
            "codebuff.com",
            &TlsInspection::Inspected {
                authorized: false,
                issuers: vec![],
            },
        );
        assert_eq!(unauthorized.severity, Severity::Error);
        assert_eq!(
            tls_finding("x", &TlsInspection::Error(NetworkErrorKind::Timeout)).id,
            "tls.unknown"
        );
    }

    #[test]
    fn dns_local_addresses_are_blocked_findings() {
        assert!(is_local_address("127.0.0.1"));
        assert!(is_local_address("192.168.1.2"));
        assert!(is_local_address("::1"));
        assert!(is_local_address("fd00::1"));
        assert!(!is_local_address("104.21.0.1"));

        let findings = dns_findings(&["codebuff.com", "freebuff.com"], |host| {
            if host == "codebuff.com" {
                Ok(vec!["127.0.0.1".to_string()])
            } else {
                Err(NetworkErrorKind::Dns)
            }
        });
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].id, "dns.blocked.codebuff.com");
        assert_eq!(findings[0].severity, Severity::Error);
    }

    #[test]
    fn hosts_entries_ignore_comments_and_match_subdomains() {
        let text = "\n# comment 127.0.0.1 freebuff.com\n127.0.0.1 localhost api.freebuff.com  # inline\n::1 CODEFUFF.COM\n10.0.0.1 example.com\n";
        let entries = hosts_file_entries(text);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].host, "api.freebuff.com");
        assert_eq!(entries[1].host, "codebuff.com");
        let finding = hosts_finding(&entries);
        assert_eq!(finding.id, "hosts.pinned");
        assert_eq!(finding.severity, Severity::Error);
        assert_eq!(hosts_finding(&[]).id, "hosts.ok");
    }

    #[test]
    fn proxy_and_environment_findings_match_reference() {
        let env = |name: &str| match name {
            "HTTPS_PROXY" => Some("http://proxy.local:8080".to_string()),
            "https_proxy" => Some("http://proxy.local:8080".to_string()),
            "HTTP_PROXY" => Some("not a url".to_string()),
            _ => None,
        };
        let proxies = configured_proxies(&env);
        assert_eq!(proxies.len(), 2);
        let findings = proxy_findings_with(&env, |host, port| host == "proxy.local" && port == 8080);
        assert!(findings.iter().any(|f| f.id == "proxy.invalid.http_proxy"));
        assert!(!findings.iter().any(|f| f.id.starts_with("proxy.down")));

        let down = proxy_findings_with(&env, |_h, _p| false);
        assert!(down.iter().any(|f| f.id == "proxy.down.https_proxy"));

        let env_findings = environment_findings(&|name| match name {
            "NODE_TLS_REJECT_UNAUTHORIZED" => Some("0".to_string()),
            "NODE_EXTRA_CA_CERTS" => Some("/ca.pem".to_string()),
            "NODE_OPTIONS" => Some("--require ./x.js".to_string()),
            _ => None,
        });
        assert_eq!(env_findings.len(), 3);
        assert_eq!(env_findings[0].id, "env.tls-verification-off");
        assert_eq!(env_findings[1].id, "env.extra-ca");
        assert_eq!(env_findings[2].id, "env.node-options-preload");
        assert!(environment_findings(&no_env).is_empty());
    }

    #[test]
    fn api_base_url_prefers_codebuff_env() {
        let env = |name: &str| match name {
            "NEXT_PUBLIC_CODEBUFF_APP_URL" => Some("https://example.test/".to_string()),
            _ => None,
        };
        assert_eq!(api_base_url(&env), "https://example.test");
        assert_eq!(api_base_url(&no_env), "https://codebuff.com");
    }
}
