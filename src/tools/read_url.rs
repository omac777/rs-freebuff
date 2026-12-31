//! Client-side `read_url`, ported from `sdk/src/tools/read-url.ts`,
//! `sdk/src/tools/ssrf.ts`, and `common/src/tools/params/tool/read-url.ts`.
//! Fetches a page with SSRF checks on every hop, manual redirects, a timeout,
//! a response size limit, and HTML/Markdown/JSON text extraction.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, ToSocketAddrs};
use std::time::Duration;

use regex::Regex;
use serde_json::{Map, Value, json};
use url::Url;

use super::{ToolError, ToolOutputPart};
use crate::download::block_on;

const DEFAULT_MAX_CHARS: usize = 20_000;
const MAX_RESPONSE_BYTES: usize = 2_000_000;
const FETCH_TIMEOUT_MS: u64 = 20_000;
const MAX_REDIRECTS: usize = 5;
const USER_AGENT: &str =
    "Mozilla/5.0 (compatible; CodebuffResearchBot/1.0; +https://codebuff.com)";

// -------------------------------------------------------------------- SSRF

fn ipv4_in(ip: Ipv4Addr, network: [u8; 4], bits: u32) -> bool {
    let mask = if bits == 0 { 0 } else { u32::MAX << (32 - bits) };
    (u32::from(ip) & mask) == (u32::from(Ipv4Addr::from(network)) & mask)
}

fn is_blocked_ipv4(ip: Ipv4Addr) -> bool {
    let blocked: [([u8; 4], u32); 15] = [
        ([0, 0, 0, 0], 8),        // unspecified
        ([10, 0, 0, 0], 8),       // private
        ([100, 64, 0, 0], 10),    // carrier-grade NAT
        ([127, 0, 0, 0], 8),      // loopback
        ([169, 254, 0, 0], 16),   // link-local
        ([172, 16, 0, 0], 12),    // private
        ([192, 0, 0, 0], 29),     // reserved
        ([192, 0, 0, 170], 31),   // reserved
        ([192, 0, 2, 0], 24),     // documentation
        ([192, 168, 0, 0], 16),   // private
        ([198, 18, 0, 0], 15),    // benchmarking
        ([198, 51, 100, 0], 24),  // documentation
        ([203, 0, 113, 0], 24),   // documentation
        ([224, 0, 0, 0], 4),      // multicast
        ([240, 0, 0, 0], 4),      // reserved
    ];
    if blocked
        .iter()
        .any(|(network, bits)| ipv4_in(ip, *network, *bits))
    {
        return true;
    }
    ip == Ipv4Addr::new(255, 255, 255, 255)
}

fn ipv6_in(ip: Ipv6Addr, network: u128, bits: u32) -> bool {
    let mask = if bits == 0 {
        0
    } else {
        u128::MAX << (128 - bits)
    };
    (u128::from(ip) & mask) == (network & mask)
}

fn is_blocked_ipv6(ip: Ipv6Addr) -> bool {
    // Only globally routable unicast is allowed. `::/96` covers the deprecated
    // IPv4-compatible form; the rest are special-purpose ranges.
    let blocked: [(u128, u32); 12] = [
        (0, 128),                                    // ::
        (1, 128),                                    // ::1
        (0, 96),                                     // IPv4-compatible ::a.b.c.d
        (0x0064_ff9b_0000_0000_0000_0000_0000_0000, 96),  // NAT64 well-known
        (0x0064_ff9b_0001_0000_0000_0000_0000_0000, 48),  // local-use NAT64
        (0x0100_0000_0000_0000_0000_0000_0000_0000, 64),  // discard
        (0x2001_0000_0000_0000_0000_0000_0000_0000, 32),  // Teredo
        (0x2001_0000_0000_0000_0000_0000_0000_0000, 28),  // ORCHID
        (0x2001_0db8_0000_0000_0000_0000_0000_0000, 32),  // documentation
        (0x2002_0000_0000_0000_0000_0000_0000_0000, 16),  // 6to4
        (0xfc00_0000_0000_0000_0000_0000_0000_0000, 7),   // unique local
        (0xfe80_0000_0000_0000_0000_0000_0000_0000, 10),  // link-local
    ];
    if blocked
        .iter()
        .any(|(network, bits)| ipv6_in(ip, *network, *bits))
    {
        return true;
    }
    let fec0: u128 = 0xfec0_0000_0000_0000_0000_0000_0000_0000;
    if ipv6_in(ip, fec0, 10) {
        return true; // deprecated site-local
    }
    let ff00: u128 = 0xff00_0000_0000_0000_0000_0000_0000_0000;
    if ipv6_in(ip, ff00, 8) {
        return true; // multicast
    }
    // Globally routable unicast lives in 2000::/3.
    let global: u128 = 0x2000_0000_0000_0000_0000_0000_0000_0000;
    if !ipv6_in(ip, global, 3) {
        return true;
    }
    // 3fff::/20 is documentation.
    let documentation: u128 = 0x3fff_0000_0000_0000_0000_0000_0000_0000;
    ipv6_in(ip, documentation, 20)
}

/// Whether an IP address is anything other than a globally-routable public
/// unicast address. Unparseable input is blocked.
pub fn is_blocked_address(ip: &str) -> bool {
    let Ok(addr) = ip.parse::<IpAddr>() else {
        return true;
    };
    match addr {
        IpAddr::V4(v4) => is_blocked_ipv4(v4),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                is_blocked_ipv4(v4)
            } else {
                is_blocked_ipv6(v6)
            }
        }
    }
}

/// Strip IPv6 brackets that a URL host keeps (`[::1]` -> `::1`).
pub fn unwrap_host(hostname: &str) -> &str {
    hostname
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(hostname)
}

/// One refusal for a hostname that does not resolve or resolves to an address
/// we may not fetch. It names no address.
pub fn unreachable_host_error(host: &str) -> String {
    format!("Could not fetch \"{host}\": it does not resolve to a public address")
}

pub type HostLookup<'a> = &'a dyn Fn(&str) -> Result<Vec<String>, String>;
pub type AddressPolicy<'a> = &'a dyn Fn(&str) -> bool;

/// Default DNS lookup through the system resolver.
pub fn default_lookup_host(host: &str) -> Result<Vec<String>, String> {
    let addresses = (host, 0)
        .to_socket_addrs()
        .map_err(|error| error.to_string())?;
    Ok(addresses.map(|address| address.ip().to_string()).collect())
}

/// Resolve `host` and return its addresses only if every one is allowed;
/// otherwise return the single unreachable-host error.
pub fn resolve_allowed_addresses(
    host: &str,
    lookup_host: HostLookup<'_>,
    is_blocked: AddressPolicy<'_>,
) -> Result<Vec<String>, String> {
    let addresses = lookup_host(host).map_err(|_| unreachable_host_error(host))?;
    if addresses.is_empty() || addresses.iter().any(|ip| is_blocked(ip)) {
        return Err(unreachable_host_error(host));
    }
    Ok(addresses)
}

/// Refuse non-http(s) schemes, IP literals in a private or reserved range, and
/// hostnames that resolve to such a range.
pub fn assert_url_allowed_with(
    url: &Url,
    resolve_dns: bool,
    lookup_host: HostLookup<'_>,
    is_blocked: AddressPolicy<'_>,
) -> Result<(), String> {
    if url.scheme() != "http" && url.scheme() != "https" {
        return Err("Only http:// and https:// URLs are supported".to_string());
    }
    let host = unwrap_host(url.host_str().unwrap_or(""));
    if host.parse::<IpAddr>().is_ok() {
        if is_blocked(host) {
            return Err(format!(
                "Refusing to fetch private or reserved address: {host}"
            ));
        }
        return Ok(());
    }
    if !resolve_dns {
        return Ok(());
    }
    resolve_allowed_addresses(host, lookup_host, is_blocked).map(|_| ())
}

pub fn assert_url_allowed(url: &Url) -> Result<(), String> {
    assert_url_allowed_with(
        url,
        true,
        &default_lookup_host,
        &is_blocked_address,
    )
}

// ------------------------------------------------------------------ fetching

fn error_result(url: Option<&str>, error_message: &str) -> Value {
    let mut map = Map::new();
    if let Some(url) = url {
        map.insert("url".to_string(), json!(url));
    }
    map.insert("errorMessage".to_string(), json!(error_message));
    Value::Object(map)
}

fn is_redirect_status(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

async fn fetch_once_async(
    url: &Url,
    client: &reqwest::Client,
) -> Result<(u16, String, String, String, Vec<u8>), String> {
    let response = client
        .get(url.as_str())
        .header(
            "accept",
            "text/html,application/xhtml+xml,application/json,text/plain;q=0.9,*/*;q=0.8",
        )
        .header("accept-language", "en-US,en;q=0.9")
        .header("user-agent", USER_AGENT)
        .send()
        .await
        .map_err(|error| {
            if error.is_timeout() {
                format!("Timed out after {FETCH_TIMEOUT_MS} ms")
            } else {
                error.to_string()
            }
        })?;
    let status = response.status().as_u16();
    let status_text = response
        .status()
        .canonical_reason()
        .unwrap_or("")
        .to_string();
    let header_string = |name: &str| {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
            .to_string()
    };
    let location = header_string("location");
    let content_type = header_string("content-type");
    let content_length = response
        .headers()
        .get("content-length")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<usize>().ok());
    if let Some(length) = content_length
        && length > MAX_RESPONSE_BYTES
    {
        return Err(format!("Response is too large ({length} bytes)"));
    }
    if is_redirect_status(status) {
        // The redirect's own body is never read.
        return Ok((status, status_text, location, content_type, Vec::new()));
    }
    let mut response = response;
    let mut body = Vec::new();
    loop {
        let chunk = response
            .chunk()
            .await
            .map_err(|error| error.to_string())?;
        let Some(chunk) = chunk else {
            break;
        };
        if body.len() + chunk.len() > MAX_RESPONSE_BYTES {
            return Err(format!("Response exceeded {MAX_RESPONSE_BYTES} bytes"));
        }
        body.extend_from_slice(&chunk);
    }
    Ok((status, status_text, location, content_type, body))
}

// ---------------------------------------------------------------- extraction

fn decode_named_entity(name: &str) -> Option<&'static str> {
    Some(match name {
        "amp" => "&",
        "apos" => "'",
        "copy" => "(c)",
        "hellip" => "...",
        "gt" => ">",
        "lt" => "<",
        "mdash" => "-",
        "middot" => "*",
        "nbsp" => " ",
        "ndash" => "-",
        "quot" => "\"",
        "rsquo" => "'",
        _ => return None,
    })
}

pub fn decode_html_entities(text: &str) -> String {
    let pattern = Regex::new(r"&(#x?[0-9a-fA-F]+|[a-zA-Z]+);").expect("valid regex");
    pattern
        .replace_all(text, |captures: &regex::Captures<'_>| {
            let entity = captures.get(0).map_or("", |m| m.as_str());
            let body = captures.get(1).map_or("", |m| m.as_str());
            if let Some(rest) = body.strip_prefix('#') {
                let (digits, radix) = match rest.strip_prefix(['x', 'X']) {
                    Some(hex) => (hex, 16),
                    None => (rest, 10),
                };
                return match u32::from_str_radix(digits, radix) {
                    Ok(value) if value <= 0x10ffff => char::from_u32(value)
                        .map(|ch| ch.to_string())
                        .unwrap_or_else(|| entity.to_string()),
                    _ => entity.to_string(),
                };
            }
            decode_named_entity(body)
                .map(str::to_string)
                .unwrap_or_else(|| entity.to_string())
        })
        .into_owned()
}

fn normalize_text(text: &str) -> String {
    let horizontal = Regex::new(r"[ \t\x0c\x0b]+").expect("valid regex");
    let spaces_around_newline = Regex::new(r" *\n *").expect("valid regex");
    let many_newlines = Regex::new(r"\n{3,}").expect("valid regex");
    let text = text.replace('\r', "");
    let text = horizontal.replace_all(&text, " ");
    let text = spaces_around_newline.replace_all(&text, "\n");
    let text = many_newlines.replace_all(&text, "\n\n");
    text.split('\n')
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

fn strip_tags(html: &str) -> String {
    let pattern = Regex::new(r"<[^>]*>").expect("valid regex");
    pattern.replace_all(html, " ").into_owned()
}

fn extract_first_match(html: &str, pattern: &Regex) -> Option<String> {
    let captures = pattern.captures(html)?;
    let inner = captures.get(1)?.as_str();
    if inner.is_empty() {
        return None;
    }
    Some(normalize_text(&decode_html_entities(&strip_tags(inner))))
}

fn remove_element(html: &str, tag_name: &str) -> String {
    let pattern = Regex::new(&format!(
        r###"(?is)<{tag_name}\b[^>]*>.*?</{tag_name}>"###
    ))
    .expect("valid regex");
    pattern.replace_all(html, "\n").into_owned()
}

fn extract_element_contents(html: &str, tag_name: &str) -> Vec<String> {
    let pattern =
        Regex::new(&format!(r###"(?is)<{tag_name}\b[^>]*>([\s\S]*?)</{tag_name}>"###))
            .expect("valid regex");
    pattern
        .captures_iter(html)
        .filter_map(|captures| captures.get(1).map(|m| m.as_str().to_string()))
        .filter(|content| !content.is_empty())
        .collect()
}

fn select_readable_html(html: &str) -> String {
    let articles = extract_element_contents(html, "article");
    if !articles.is_empty() {
        return articles
            .into_iter()
            .max_by_key(|candidate| strip_tags(candidate).chars().count())
            .unwrap_or_else(|| html.to_string());
    }
    let mains = extract_element_contents(html, "main");
    if !mains.is_empty() {
        return mains
            .into_iter()
            .max_by_key(|candidate| strip_tags(candidate).chars().count())
            .unwrap_or_else(|| html.to_string());
    }
    html.to_string()
}

fn extract_meta_content(html: &str, name: &str) -> Option<String> {
    let meta = Regex::new(r###"(?is)<meta\b[^>]*>"###).expect("valid regex");
    let attr = Regex::new(r###"(?is)([a-zA-Z_:][-a-zA-Z0-9_:.]*)\s*=\s*["']([^"']*)["']"###)
        .expect("valid regex");
    for tag in meta.find_iter(html) {
        let tag = tag.as_str();
        let mut key_matches = false;
        let mut content: Option<String> = None;
        for captures in attr.captures_iter(tag) {
            let key = captures.get(1).map_or("", |m| m.as_str()).to_lowercase();
            let value = captures.get(2).map_or("", |m| m.as_str());
            if (key == "name" || key == "property") && value == name {
                key_matches = true;
            } else if key == "content" {
                content = Some(value.to_string());
            }
        }
        if key_matches
            && let Some(content) = content
            && !content.is_empty()
        {
            return Some(normalize_text(&decode_html_entities(&content)));
        }
    }
    None
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExtractedText {
    pub title: Option<String>,
    pub description: Option<String>,
    pub text: String,
}

pub fn extract_html(html: &str) -> ExtractedText {
    let title_pattern = Regex::new(r###"(?is)<title\b[^>]*>([\s\S]*?)</title>"###)
        .expect("valid regex");
    let title = extract_first_match(html, &title_pattern);
    let description = extract_meta_content(html, "description")
        .or_else(|| extract_meta_content(html, "og:description"));

    let comment = Regex::new(r###"(?s)<!--[\s\S]*?-->"###).expect("valid regex");
    let doctype = Regex::new(r###"(?is)<!doctype[^>]*>"###).expect("valid regex");
    let mut readable = comment.replace_all(html, "\n").into_owned();
    readable = doctype.replace_all(&readable, "\n").into_owned();
    for tag in [
        "script", "style", "svg", "canvas", "iframe", "noscript", "nav", "header", "footer",
        "form", "button", "select",
    ] {
        readable = remove_element(&readable, tag);
    }
    readable = select_readable_html(&readable);
    let br = Regex::new(r###"(?i)<br\s*/?>"###).expect("valid regex");
    let closing_block = Regex::new(
        r###"(?i)</(p|div|section|article|main|aside|li|tr|td|th|h[1-6]|blockquote|pre)>"###,
    )
    .expect("valid regex");
    let opening_block =
        Regex::new(r###"(?i)<(li|tr|h[1-6])\b[^>]*>"###).expect("valid regex");
    let any_tag = Regex::new(r###"<[^>]*>"###).expect("valid regex");
    readable = br.replace_all(&readable, "\n").into_owned();
    readable = closing_block.replace_all(&readable, "\n").into_owned();
    readable = opening_block.replace_all(&readable, "\n").into_owned();
    readable = any_tag.replace_all(&readable, "").into_owned();
    let text = normalize_text(&decode_html_entities(&readable));
    ExtractedText {
        title,
        description,
        text,
    }
}

pub fn extract_markdown_frontmatter(body: &str) -> ExtractedText {
    let frontmatter = Regex::new(r###"(?s)^---\s*\r?\n([\s\S]*?)\r?\n---\s*\r?\n?"###)
        .expect("valid regex");
    let Some(captures) = frontmatter.captures(body) else {
        return ExtractedText {
            title: None,
            description: None,
            text: normalize_text(&decode_html_entities(body)),
        };
    };
    let block = captures.get(1).map_or("", |m| m.as_str());
    let get_value = |key: &str| -> Option<String> {
        let pattern = Regex::new(&format!(
            r###"(?m)^{key}:\s*(?:"([^"]*)"|'([^']*)'|(.+))\s*$"###
        ))
        .expect("valid regex");
        let value = pattern.captures(block).and_then(|captures| {
            captures
                .get(1)
                .or_else(|| captures.get(2))
                .or_else(|| captures.get(3))
                .map(|m| m.as_str().to_string())
        })?;
        let normalized = normalize_text(&decode_html_entities(&value));
        (!normalized.is_empty()).then_some(normalized)
    };
    let rest_start = captures.get(0).map_or(0, |m| m.end());
    ExtractedText {
        title: get_value("title"),
        description: get_value("description"),
        text: normalize_text(&decode_html_entities(&body[rest_start..])),
    }
}

fn is_json_content_type(content_type: &str) -> bool {
    content_type.contains("application/json") || content_type.contains("+json")
}

fn is_markdown_content_type(content_type: &str) -> bool {
    content_type.contains("text/markdown")
}

pub fn is_supported_content_type(content_type: &str) -> bool {
    let pattern = Regex::new(
        r###"(?i)^(text/|application/(json|[^;\s/]+\+json|xhtml\+xml|xml|rss\+xml|atom\+xml)\b)"###,
    )
    .expect("valid regex");
    pattern.is_match(content_type)
}

pub fn extract_text_by_content_type(content_type: &str, body: &str) -> ExtractedText {
    let lower = content_type.to_lowercase();
    if lower.contains("text/html") || lower.contains("application/xhtml") {
        return extract_html(body);
    }
    if is_json_content_type(&lower) {
        return match serde_json::from_str::<Value>(body) {
            Ok(value) => ExtractedText {
                title: None,
                description: None,
                text: serde_json::to_string_pretty(&value).unwrap_or_default(),
            },
            Err(_) => ExtractedText {
                title: None,
                description: None,
                text: normalize_text(body),
            },
        };
    }
    if is_markdown_content_type(&lower) {
        return extract_markdown_frontmatter(body);
    }
    ExtractedText {
        title: None,
        description: None,
        text: normalize_text(body),
    }
}

fn truncate_text(text: &str, max_chars: usize) -> (String, bool) {
    if text.chars().count() <= max_chars {
        return (text.to_string(), false);
    }
    let prefix: String = text.chars().take(max_chars).collect();
    (
        format!("{}\n\n[Content truncated]", prefix.trim_end()),
        true,
    )
}

// ------------------------------------------------------------------- readUrl

/// Fetch and read one URL. Transport, SSRF, and content failures come back as
/// `{"url": ..., "errorMessage": ...}` like the runtime.
pub fn read_url(url: &str, max_chars: usize) -> Value {
    read_url_with(url, max_chars, true, &default_lookup_host, &is_blocked_address)
}

pub fn read_url_with(
    url: &str,
    max_chars: usize,
    resolve_dns: bool,
    lookup_host: HostLookup<'_>,
    is_blocked: AddressPolicy<'_>,
) -> Value {
    block_on(read_url_with_async(
        url, max_chars, resolve_dns, lookup_host, is_blocked,
    ))
}

/// Async version of [`read_url_with`].
pub async fn read_url_with_async(
    url: &str,
    max_chars: usize,
    resolve_dns: bool,
    lookup_host: HostLookup<'_>,
    is_blocked: AddressPolicy<'_>,
) -> Value {
    let Ok(mut current) = Url::parse(url) else {
        return error_result(Some(url), "Invalid URL");
    };
    let client = match reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_millis(FETCH_TIMEOUT_MS))
        .read_timeout(Duration::from_millis(FETCH_TIMEOUT_MS))
        .user_agent(USER_AGENT)
        .build()
    {
        Ok(client) => client,
        Err(error) => return error_result(Some(url), &error.to_string()),
    };

    let mut redirects = 0usize;
    loop {
        // Every hop is re-validated against the SSRF policy: a public URL must
        // not be able to 30x its way to an internal one.
        if let Err(error) =
            assert_url_allowed_with(&current, resolve_dns, lookup_host, is_blocked)
        {
            return error_result(Some(url), &error);
        }
        let (status, status_text, location, content_type, body) = match fetch_once_async(&current, &client).await
        {
            Ok(result) => result,
            Err(error) => return error_result(Some(url), &error),
        };
        if !is_redirect_status(status) || location.is_empty() {
            if !(200..300).contains(&status) {
                return error_result(
                    Some(url),
                    &format!("Failed to fetch URL: {status} {status_text}"),
                );
            }
            if !content_type.is_empty() && !is_supported_content_type(&content_type) {
                return error_result(
                    Some(url),
                    &format!(
                        "Unsupported content type: {}",
                        if content_type.is_empty() {
                            "unknown"
                        } else {
                            content_type.as_str()
                        }
                    ),
                );
            }
            let final_url = current.to_string();
            let body_text = String::from_utf8_lossy(&body).into_owned();
            let extracted = extract_text_by_content_type(&content_type, &body_text);
            let (text, truncated) = truncate_text(&extracted.text, max_chars);
            if text.is_empty() {
                return error_result(Some(url), "No readable text found at URL");
            }
            let mut map = Map::new();
            map.insert("url".to_string(), json!(url));
            map.insert("finalUrl".to_string(), json!(final_url));
            map.insert("status".to_string(), json!(status));
            if !content_type.is_empty() {
                map.insert("contentType".to_string(), json!(content_type));
            }
            if let Some(title) = extracted.title {
                map.insert("title".to_string(), json!(title));
            }
            if let Some(description) = extracted.description {
                map.insert("description".to_string(), json!(description));
            }
            map.insert("text".to_string(), json!(text));
            map.insert("truncated".to_string(), json!(truncated));
            return Value::Object(map);
        }

        if redirects >= MAX_REDIRECTS {
            return error_result(Some(url), &format!("Too many redirects (>{MAX_REDIRECTS})"));
        }
        match current.join(&location) {
            Ok(next) => current = next,
            Err(_) => {
                return error_result(
                    Some(url),
                    &format!("Invalid redirect location: {location}"),
                );
            }
        }
        redirects += 1;
    }
}

// -------------------------------------------------------------------- handler

fn invalid(message: &str) -> ToolError {
    ToolError::new(format!("Invalid parameters for read_url: {message}"))
}

pub fn read_url_call(input: &Value) -> Result<Vec<ToolOutputPart>, ToolError> {
    let url = input
        .get("url")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("url must be a string."))?;
    let parsed = Url::parse(url).map_err(|_| invalid("URL must use http:// or https://"))?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return Err(invalid("URL must use http:// or https://"));
    }
    if let Some(objective) = input.get("objective")
        && !objective.is_null()
    {
        let Some(objective) = objective.as_str() else {
            return Err(invalid("objective must be a string."));
        };
        let trimmed = objective.trim();
        if trimmed.is_empty() || trimmed.chars().count() > 5000 {
            return Err(invalid("objective must be 1 to 5000 characters."));
        }
    }
    if let Some(live) = input.get("live")
        && !live.is_null()
        && !live.is_boolean()
    {
        return Err(invalid("live must be a boolean."));
    }
    let max_chars = match input.get("max_chars") {
        None | Some(Value::Null) => DEFAULT_MAX_CHARS,
        Some(value) => match value.as_u64() {
            Some(chars) if (1_000..=50_000).contains(&chars) => chars as usize,
            _ => return Err(invalid("max_chars must be an integer from 1000 to 50000.")),
        },
    };
    Ok(vec![ToolOutputPart::Json(read_url(url, max_chars))])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssrf_blocks_private_reserved_and_non_global_addresses() {
        for blocked in [
            "127.0.0.1",
            "10.0.0.1",
            "172.16.5.4",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "198.18.0.1",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "::",
            "fe80::1",
            "fc00::1",
            "fd12:3456::1",
            "ff02::1",
            "::ffff:127.0.0.1",
            "2001:db8::1",
            "64:ff9b::7f00:1",
            "fec0::1",
            "not-an-ip",
        ] {
            assert!(is_blocked_address(blocked), "{blocked} should be blocked");
        }
        for allowed in [
            "93.184.216.34",
            "8.8.8.8",
            "1.1.1.1",
            "2606:2800:220:1:248:1893:25c8:1946",
            "::ffff:8.8.8.8",
        ] {
            assert!(!is_blocked_address(allowed), "{allowed} should be allowed");
        }
    }

    #[test]
    fn url_policy_checks_schemes_literals_and_resolved_hosts() {
        let allowed = |_: &str| Ok(Vec::new());
        let blocked = |ip: &str| is_blocked_address(ip);
        let url = Url::parse("ftp://example.com/").unwrap();
        assert_eq!(
            assert_url_allowed_with(&url, false, &allowed, &blocked).unwrap_err(),
            "Only http:// and https:// URLs are supported"
        );
        let private = Url::parse("http://127.0.0.1/").unwrap();
        assert!(
            assert_url_allowed_with(&private, false, &allowed, &blocked)
                .unwrap_err()
                .contains("Refusing to fetch private or reserved address")
        );
        let lookup_rebind = |_: &str| Ok(vec!["10.0.0.5".to_string()]);
        let host = Url::parse("https://internal.example/").unwrap();
        assert_eq!(
            assert_url_allowed_with(&host, true, &lookup_rebind, &blocked).unwrap_err(),
            "Could not fetch \"internal.example\": it does not resolve to a public address"
        );
        let lookup_public = |_: &str| Ok(vec!["93.184.216.34".to_string()]);
        assert!(assert_url_allowed_with(&host, true, &lookup_public, &blocked).is_ok());
        assert!(assert_url_allowed_with(&host, false, &lookup_rebind, &blocked).is_ok());
    }

    #[test]
    fn html_extraction_reads_title_meta_and_text() {
        let html = r###"<!doctype html><html><head><title>Hello &amp; World</title>
            <meta content="A page about things" name="description">
            <style>body { color: red; }</style></head>
            <body><nav>menu</nav><article><h1>Heading</h1><p>First   paragraph.</p>
            <script>alert(1)</script><p>Second&nbsp;paragraph.</p></article></body></html>"###;
        let extracted = extract_html(html);
        assert_eq!(extracted.title.as_deref(), Some("Hello & World"));
        assert_eq!(extracted.description.as_deref(), Some("A page about things"));
        assert_eq!(extracted.text, "Heading\nFirst paragraph.\nSecond paragraph.");
        assert!(!extracted.text.contains("menu"));
    }

    #[test]
    fn markdown_frontmatter_and_json_extraction() {
        let markdown = "---\ntitle: \"My Doc\"\ndescription: 'Short one'\n---\n# Body\n\nText";
        let extracted = extract_markdown_frontmatter(markdown);
        assert_eq!(extracted.title.as_deref(), Some("My Doc"));
        assert_eq!(extracted.description.as_deref(), Some("Short one"));
        assert_eq!(extracted.text, "# Body\nText");

        let json_text = extract_text_by_content_type(
            "application/json; charset=utf-8",
            "{\"a\":1}",
        );
        assert_eq!(json_text.text, "{\n  \"a\": 1\n}");
        assert!(is_supported_content_type("text/plain; charset=utf-8"));
        assert!(is_supported_content_type("application/atom+xml"));
        assert!(!is_supported_content_type("image/png"));
    }

    #[test]
    fn text_is_truncated_with_a_marker() {
        let (text, truncated) = truncate_text("abcdef", 3);
        assert!(truncated);
        assert_eq!(text, "abc\n\n[Content truncated]");
        let (same, truncated) = truncate_text("abc", 3);
        assert!(!truncated);
        assert_eq!(same, "abc");
    }

    #[test]
    fn handler_validates_inputs() {
        assert!(read_url_call(&json!({})).is_err());
        assert!(read_url_call(&json!({"url": "ftp://example.com"})).is_err());
        assert!(read_url_call(&json!({"url": "https://example.com", "max_chars": 5})).is_err());
        assert!(read_url_call(&json!({"url": "https://example.com", "objective": " "})).is_err());
    }
}
