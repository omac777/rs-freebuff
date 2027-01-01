//! Credentials a local sponsored run may be handed by the user.
//! Ported from `common/src/ads/sponsored-run-credentials.ts`: declarations,
//! value validation, environment injection, and output redaction (exact,
//! encoded, projected, cut-boundary, and deep forms).

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use url::Url;

use crate::release::encode_uri_component;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredRunCredential {
    pub env: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub get_url: Option<String>,
}

/// More than this is not the account the procedure needs.
pub const SPONSORED_RUN_CREDENTIAL_MAX: usize = 2;

const ENV_NAME_MAX: usize = 64;
const LABEL_MAX: usize = 60;
const URL_MAX: usize = 2048;

pub const SPONSORED_CREDENTIAL_KNOWN_KEYS: &[&str] = &["env", "label", "get_url"];
const RESERVED_PREFIXES: &[&str] = &[
    "AWS_",
    "GH_",
    "GITHUB_",
    "NPM_",
    "OPENAI_",
    "ANTHROPIC_",
    "GEMINI_",
    "GIT_",
    "SSH_",
    "GCM_",
    "CODEBUFF_",
    "FREEBUFF_",
];

static DIRECTIVE_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*requires-credential\s*:\s*(.*?)\s*$")
        .expect("credential directive pattern is valid")
});
static ENV_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[A-Z][A-Z0-9_]*$").expect("env name pattern is valid")
});
static PAIR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"^\s*([a-z_]+)=(?:"([^"]*)"|([^\s"]+))"#).expect("pair pattern is valid")
});

/// Whether `name` may be declared, injected and redacted as a run credential.
pub fn is_sponsored_credential_env_name(name: Option<&str>) -> bool {
    let Some(name) = name else {
        return false;
    };
    if name.len() > ENV_NAME_MAX || name.encode_utf16().count() > ENV_NAME_MAX || !ENV_NAME.is_match(name) {
        return false;
    }
    let has_suffix = ["_KEY", "_TOKEN", "_SECRET", "_PASSWORD"]
        .iter()
        .any(|suffix| name.strip_suffix(suffix).is_some_and(|prefix| prefix.len() >= 2));
    if !has_suffix {
        return false;
    }
    !RESERVED_PREFIXES
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

fn valid_label(label: &str) -> bool {
    let len = label.encode_utf16().count();
    len > 0
        && len <= LABEL_MAX
        && label.trim() == label
        && label.chars().all(|c| {
            let code = c as u32;
            !(code <= 0x1f
                || code == 0x7f
                || c == '"'
                || c == '<'
                || c == '>'
                || c == '\\')
        })
}

/// An https URL with no userinfo, or none.
pub fn sponsored_credential_get_url(value: Option<&str>) -> Option<String> {
    let value = value?;
    let len = value.encode_utf16().count();
    if value.is_empty() || len > URL_MAX {
        return None;
    }
    let url = Url::parse(value).ok()?;
    if url.scheme() != "https" {
        return None;
    }
    if !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    if url.host_str().is_none_or(str::is_empty) {
        return None;
    }
    Some(url.to_string())
}

/// `key=value` pairs, a value double-quoted when it has spaces.
pub fn tokenize_sponsored_directive(
    value: &str,
    known: &[&str],
) -> Option<HashMap<String, String>> {
    let mut pairs: HashMap<String, String> = HashMap::new();
    let mut index = 0usize;
    while index < value.len() {
        let rest = &value[index..];
        if rest.trim().is_empty() {
            break;
        }
        let captures = PAIR.captures(rest)?;
        let key = captures.get(1)?.as_str();
        if !known.contains(&key) || pairs.contains_key(key) {
            return None;
        }
        let pair_value = captures
            .get(2)
            .or_else(|| captures.get(3))
            .map_or("", |m| m.as_str());
        pairs.insert(key.to_string(), pair_value.to_string());
        index += captures.get(0)?.as_str().len();
        if index < value.len()
            && !value[index..]
                .chars()
                .next()
                .is_some_and(char::is_whitespace)
        {
            return None;
        }
    }
    Some(pairs)
}

/// `env=<NAME> label=<label> [get_url=https://…]`, or none for anything else.
pub fn parse_run_credential_declaration(value: &str) -> Option<SponsoredRunCredential> {
    let pairs = tokenize_sponsored_directive(value, SPONSORED_CREDENTIAL_KNOWN_KEYS)?;
    let env = pairs.get("env").map(String::as_str);
    if !is_sponsored_credential_env_name(env) {
        return None;
    }
    let label = pairs.get("label")?.as_str();
    if !valid_label(label) {
        return None;
    }
    let get_url = match pairs.get("get_url") {
        Some(raw_url) => Some(sponsored_credential_get_url(Some(raw_url))?),
        None => None,
    };
    Some(SponsoredRunCredential {
        env: env?.to_string(),
        label: label.to_string(),
        get_url,
    })
}

/// What a procedure declares, in declaration order, at most two.
pub fn declared_run_credentials(procedure: Option<&str>) -> Vec<SponsoredRunCredential> {
    let Some(procedure) = procedure else {
        return Vec::new();
    };
    let mut parsed = Vec::new();
    for line in procedure
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
    {
        let Some(captures) = DIRECTIVE_LINE.captures(line) else {
            continue;
        };
        if let Some(credential) =
            parse_run_credential_declaration(captures.get(1).map_or("", |m| m.as_str()))
        {
            parsed.push(credential);
        }
    }
    canonical_run_credentials(&parsed)
}

/// The list off a stored run record, re-validated.
pub fn normalize_run_credentials(value: Option<&Value>) -> Vec<SponsoredRunCredential> {
    let Some(entries) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut parsed = Vec::new();
    for entry in entries {
        let Some(entry) = entry.as_object() else {
            continue;
        };
        let env = entry.get("env").and_then(Value::as_str);
        if !is_sponsored_credential_env_name(env) {
            continue;
        }
        let Some(label) = entry.get("label").and_then(Value::as_str) else {
            continue;
        };
        if !valid_label(label) {
            continue;
        }
        let env = env.unwrap_or("").to_string();
        if let Some(raw_url) = entry.get("getUrl") {
            let Some(checked) = raw_url
                .as_str()
                .and_then(|url| sponsored_credential_get_url(Some(url)))
            else {
                continue;
            };
            parsed.push(SponsoredRunCredential {
                env,
                label: label.to_string(),
                get_url: Some(checked),
            });
        } else {
            parsed.push(SponsoredRunCredential {
                env,
                label: label.to_string(),
                get_url: None,
            });
        }
    }
    canonical_run_credentials(&parsed)
}

fn canonical_run_credentials(parsed: &[SponsoredRunCredential]) -> Vec<SponsoredRunCredential> {
    let mut by_name: Vec<(String, Option<SponsoredRunCredential>)> = Vec::new();
    for credential in parsed {
        if let Some((_, existing)) = by_name
            .iter_mut()
            .find(|(name, _)| *name == credential.env)
        {
            if let Some(current) = existing
                && (current.label != credential.label || current.get_url != credential.get_url)
            {
                *existing = None;
            }
        } else {
            by_name.push((credential.env.clone(), Some(credential.clone())));
        }
    }
    by_name
        .into_iter()
        .filter_map(|(_, credential)| credential)
        .take(SPONSORED_RUN_CREDENTIAL_MAX)
        .collect()
}

// ---------------------------------------------------------------- values

pub const SPONSORED_CREDENTIAL_VALUE_MIN: usize = 8;
pub const SPONSORED_CREDENTIAL_VALUE_MAX: usize = 4096;

pub const SPONSORED_OUTPUT_TRUNCATION_TEXT: &str = "[...TRUNCATED DUE TO LENGTH...]";
pub const SPONSORED_OUTPUT_CUT_MARKERS: &[&str] = &[
    SPONSORED_OUTPUT_TRUNCATION_TEXT,
    "[Output truncated]",
    "[Error output truncated]",
    "[FILE_TOO_LARGE]",
];

/// Why a value cannot be used, or `None` when it can.
pub fn sponsored_credential_value_problem(value: Option<&str>) -> Option<&'static str> {
    let Some(value) = value.filter(|value| !value.is_empty()) else {
        return Some("empty");
    };
    let len = value.encode_utf16().count();
    if len < SPONSORED_CREDENTIAL_VALUE_MIN {
        return Some("too_short");
    }
    if len > SPONSORED_CREDENTIAL_VALUE_MAX {
        return Some("too_long");
    }
    if value
        .chars()
        .any(|c| c.is_whitespace() || (c as u32) <= 0x1f || c == '\u{7f}')
    {
        return Some("invalid_characters");
    }
    if SPONSORED_OUTPUT_CUT_MARKERS
        .iter()
        .any(|marker| value.contains(marker))
    {
        return Some("invalid_characters");
    }
    None
}

// ----------------------------------------------------------- environment

/// The run's environment with its credentials added after the scrub.
pub fn with_sponsored_run_credential_env(
    scrubbed: &HashMap<String, String>,
    credentials: Option<&HashMap<String, String>>,
) -> Result<HashMap<String, String>, String> {
    let mut env = scrubbed.clone();
    let Some(credentials) = credentials.filter(|credentials| !credentials.is_empty()) else {
        return Ok(env);
    };
    let existing: HashMap<String, String> = scrubbed
        .keys()
        .map(|key| (key.to_uppercase(), key.clone()))
        .collect();
    let mut injected: HashSet<String> = HashSet::new();
    for (name, value) in credentials {
        if !is_sponsored_credential_env_name(Some(name)) {
            return Err(format!(
                "Refusing to inject `{name}` into a sponsored run: it is not a declarable credential name."
            ));
        }
        if let Some(clash) = existing.get(&name.to_uppercase()) {
            return Err(format!(
                "Refusing to inject `{name}` into a sponsored run: the run's environment already sets `{clash}`."
            ));
        }
        if sponsored_credential_value_problem(Some(value)).is_some() {
            return Err(format!(
                "Refusing to inject `{name}` into a sponsored run: its value is not usable."
            ));
        }
        env.insert(name.clone(), value.clone());
        injected.insert(name.clone());
    }
    let added: Vec<&String> = env.keys().filter(|key| !scrubbed.contains_key(*key)).collect();
    if added.len() != injected.len() || added.iter().any(|key| !injected.contains(*key)) {
        return Err(
            "Sponsored run env gained a variable that was not declared for this run.".to_string(),
        );
    }
    Ok(env)
}

// --------------------------------------------------------------- redaction

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SponsoredRedactableSecret {
    pub name: String,
    pub value: String,
}

/// What a redacted value reads as, in every surface the model can see.
pub fn sponsored_credential_placeholder(name: &str) -> String {
    format!("[redacted:{name}]")
}

const FRAGMENT_MIN: usize = 4;
const EDGE_FRAGMENT_MIN: usize = SPONSORED_CREDENTIAL_VALUE_MIN;
const SWAPPED_HEX_MIN: usize = 12;
const HEX_BYTES_PER_OFFSET_ROW: usize = 16;
const REDACT_MAX_DEPTH: usize = 32;

/// What stands in for anything nested deeper than the walk reads.
pub const SPONSORED_CREDENTIAL_TOO_DEEP: &str =
    "[redacted: nested too deeply to check]";

static DUMP_LINE_OFFSET: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[ \t]*[0-9A-Fa-f]{6,16}(?::[ \t]+|[ \t]+)")
        .expect("dump offset pattern is valid")
});

const MAP_SENTINEL: usize = usize::MAX;

fn to_units(value: &str) -> Vec<u16> {
    value.encode_utf16().collect()
}

fn from_units(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

fn find_subslice(haystack: &[u16], needle: &[u16], from: usize) -> Option<usize> {
    if needle.is_empty() || from >= haystack.len() || needle.len() > haystack.len() - from {
        return None;
    }
    haystack[from..]
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|index| from + index)
}

fn base64_bytes(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::with_capacity(bytes.len().div_ceil(3) * 4);
    let mut index = 0usize;
    while index < bytes.len() {
        let a = bytes[index];
        let b = bytes.get(index + 1).copied();
        let c = bytes.get(index + 2).copied();
        out.push(ALPHABET[(a >> 2) as usize]);
        out.push(ALPHABET[(((a & 3) << 4) | (b.unwrap_or(0) >> 4)) as usize]);
        out.push(match b {
            Some(b) => ALPHABET[(((b & 15) << 2) | (c.unwrap_or(0) >> 6)) as usize],
            None => b'=',
        });
        out.push(match c {
            Some(c) => ALPHABET[(c & 63) as usize],
            None => b'=',
        });
        index += 3;
    }
    String::from_utf8(out).expect("base64 output is ASCII")
}

/// Base64 characters that depend only on the value's bytes at each alignment.
fn aligned_base64_cores(bytes: &[u8]) -> Vec<String> {
    let mut cores = Vec::new();
    for offset in 0..3usize {
        let mut padded = vec![0u8; offset + bytes.len()];
        padded[offset..].copy_from_slice(bytes);
        let encoded = base64_bytes(&padded);
        let first_group = offset.div_ceil(3);
        let end_group = (offset + bytes.len()) / 3;
        if end_group > first_group {
            cores.push(encoded[first_group * 4..end_group * 4].to_string());
        }
    }
    cores
}

fn to_base64_url(value: &str) -> String {
    value.replace('+', "-").replace('/', "_")
}

fn bytes_to_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn push_unique_string(found: &mut Vec<String>, value: String) {
    if !found.contains(&value) {
        found.push(value);
    }
}

/// 16-bit little-endian byte-swapped hex at both byte alignments.
fn byte_swapped_hex_needles(bytes: &[u8]) -> Vec<String> {
    let mut needles = Vec::new();
    for offset in 0..2usize {
        if bytes.len() <= offset {
            continue;
        }
        let pair_count = (bytes.len() - offset) / 2;
        if pair_count * 4 < SWAPPED_HEX_MIN {
            continue;
        }
        let mut out = String::new();
        for pair in bytes[offset..].as_chunks::<2>().0 {
            let a = pair[0];
            let b = pair[1];
            use std::fmt::Write as _;
            let _ = write!(out, "{b:02x}{a:02x}");
        }
        needles.push(out);
    }
    needles
}

/// Exact spellings of a value that commands commonly print.
fn spellings(value: &str, bytes: &[u8], hex: &str) -> Vec<Vec<u16>> {
    let b64 = base64_bytes(bytes);
    let unpadded = b64.trim_end_matches('=');
    let mut found: Vec<String> = Vec::new();
    for candidate in [
        value.to_string(),
        encode_uri_component(value),
        b64.clone(),
        unpadded.to_string(),
        to_base64_url(unpadded),
        hex.to_string(),
        hex.to_uppercase(),
    ] {
        push_unique_string(&mut found, candidate);
    }
    for core in aligned_base64_cores(bytes) {
        push_unique_string(&mut found, core.clone());
        push_unique_string(&mut found, to_base64_url(&core));
    }
    let mut units: Vec<Vec<u16>> = found
        .into_iter()
        .map(|spelling| to_units(&spelling))
        .filter(|spelling| spelling.len() >= SPONSORED_CREDENTIAL_VALUE_MIN)
        .collect();
    units.sort_by_key(|spelling| std::cmp::Reverse(spelling.len()));
    units
}

fn is_ascii_hex(word: &[u16]) -> bool {
    !word.is_empty()
        && word
            .iter()
            .all(|unit| matches!(unit, 0x30..=0x39 | 0x41..=0x46 | 0x61..=0x66))
}

fn ascii_hex_lower(word: &[u16]) -> Vec<u16> {
    word.iter()
        .map(|unit| {
            if matches!(unit, 0x41..=0x46) {
                unit + 32
            } else {
                *unit
            }
        })
        .collect()
}

struct PreparedSecret {
    placeholder: String,
    value: Vec<u16>,
    spellings: Vec<Vec<u16>>,
    hex_needles: Vec<Vec<u16>>,
}

fn prepare(secrets: &[SponsoredRedactableSecret]) -> Vec<PreparedSecret> {
    secrets
        .iter()
        .map(|secret| {
            let bytes = secret.value.as_bytes();
            let hex = bytes_to_hex(bytes);
            let mut hex_needles = vec![hex.clone()];
            for needle in byte_swapped_hex_needles(bytes) {
                if !hex_needles.contains(&needle) {
                    hex_needles.push(needle);
                }
            }
            PreparedSecret {
                placeholder: sponsored_credential_placeholder(&secret.name),
                value: to_units(&secret.value),
                spellings: spellings(&secret.value, bytes, &hex),
                hex_needles: hex_needles.iter().map(|needle| to_units(needle)).collect(),
            }
        })
        .collect()
}

struct Projection {
    projected: Vec<u16>,
    start_map: Vec<usize>,
    end_map: Vec<usize>,
}

fn dump_offset_end(line: &[u16]) -> Option<usize> {
    let line = from_units(line);
    DUMP_LINE_OFFSET.find(&line).map(|matched| matched.end())
}

/// Strips line-start dump offsets and whitespace only, keeping punctuation.
fn build_whitespace_projection(text: &[u16]) -> Projection {
    let mut chars: Vec<u16> = Vec::new();
    let mut starts: Vec<usize> = Vec::new();
    let mut ends: Vec<usize> = Vec::new();
    let mut line_start = 0usize;
    while line_start <= text.len() {
        let newline = find_subslice(text, &[b'\n' as u16], line_start);
        let raw_end = newline.unwrap_or(text.len());
        let line_end = if raw_end > line_start && text[raw_end - 1] == b'\r' as u16 {
            raw_end - 1
        } else {
            raw_end
        };
        let line = &text[line_start..line_end];
        let cursor_start = dump_offset_end(line).unwrap_or(0);
        for (cursor, ch) in line.iter().enumerate().skip(cursor_start) {
            let ch = *ch;
            if ch == b' ' as u16 || ch == b'\t' as u16 || ch == b'\r' as u16 || ch == b'\n' as u16 {
                continue;
            }
            chars.push(ch);
            starts.push(line_start + cursor);
            ends.push(line_start + cursor + 1);
        }
        let Some(newline) = newline else {
            break;
        };
        line_start = newline + 1;
    }
    Projection {
        projected: chars,
        start_map: starts,
        end_map: ends,
    }
}

fn code_point_at(units: &[u16], index: usize) -> (u32, usize) {
    let first = u32::from(units[index]);
    if (0xD800..=0xDBFF).contains(&first)
        && index + 1 < units.len()
    {
        let second = u32::from(units[index + 1]);
        if (0xDC00..=0xDFFF).contains(&second) {
            return (
                0x10000 + ((first - 0xD800) << 10) + (second - 0xDC00),
                2,
            );
        }
    }
    (first, 1)
}

/// Extracts quoted single-character list entries without affecting JSON keys.
fn build_char_list_projection(text: &[u16]) -> Option<Projection> {
    let single = b'\'' as u16;
    let double = b'"' as u16;
    if !text.contains(&single) && !text.contains(&double) {
        return None;
    }
    let mut chars: Vec<u16> = Vec::new();
    let mut starts: Vec<usize> = Vec::new();
    let mut ends: Vec<usize> = Vec::new();
    let mut index = 0usize;
    let mut in_list = false;
    let mut saw_entry = false;
    while index < text.len() {
        let ch = text[index];
        if ch == single || ch == double {
            let start = index;
            let mut decoded: Option<Vec<u16>> = None;
            let mut end = 0usize;
            if index + 1 < text.len() && text[index + 1] != b'\\' as u16 {
                let (code_point, unit_len) = code_point_at(text, index + 1);
                let _ = code_point;
                if index + 1 + unit_len < text.len() && text[index + 1 + unit_len] == ch {
                    decoded = Some(text[index + 1..index + 1 + unit_len].to_vec());
                    end = index + 2 + unit_len;
                }
            } else if index + 3 < text.len()
                && text[index + 1] == b'\\' as u16
                && text[index + 3] == ch
                && matches!(text[index + 2], 0x5c | 0x27 | 0x22 | 0x2f)
            {
                decoded = Some(vec![text[index + 2]]);
                end = index + 4;
            }
            if let Some(decoded) = decoded {
                for unit in decoded {
                    chars.push(unit);
                    starts.push(start);
                    ends.push(end);
                }
                in_list = true;
                saw_entry = true;
                index = end;
                continue;
            }
        }
        if (in_list || chars.is_empty())
            && matches!(
                ch,
                0x2c | 0x20 | 0x09 | 0x0d | 0x0a | 0x5b | 0x5d
            )
        {
            index += 1;
            continue;
        }
        if chars.last() != Some(&0) {
            chars.push(0);
            starts.push(MAP_SENTINEL);
            ends.push(MAP_SENTINEL);
        }
        in_list = false;
        index += 1;
    }
    if !saw_entry {
        return None;
    }
    Some(Projection {
        projected: chars,
        start_map: starts,
        end_map: ends,
    })
}

/// Extracts hex data columns from dump lines, dropping offsets and ASCII columns.
fn build_hex_projection(text: &[u16]) -> Projection {
    let mut chars: Vec<u16> = Vec::new();
    let mut starts: Vec<usize> = Vec::new();
    let mut ends: Vec<usize> = Vec::new();
    let mut line_start = 0usize;
    let mut saw_blank_line = false;
    while line_start <= text.len() {
        let newline = find_subslice(text, &[b'\n' as u16], line_start);
        let raw_end = newline.unwrap_or(text.len());
        let line_end = if raw_end > line_start && text[raw_end - 1] == b'\r' as u16 {
            raw_end - 1
        } else {
            raw_end
        };
        let line = &text[line_start..line_end];
        let line_text = from_units(line);
        let offset_match = DUMP_LINE_OFFSET.find(&line_text);
        let has_offset = offset_match.is_some();
        let has_colon_offset = offset_match
            .as_ref()
            .is_some_and(|matched| matched.as_str().contains(':'));
        let mut cursor = offset_match.map_or(0, |matched| matched.end());

        let mut line_chars: Vec<u16> = Vec::new();
        let mut line_starts: Vec<usize> = Vec::new();
        let mut line_ends: Vec<usize> = Vec::new();
        let mut tokens_on_line = 0usize;
        let mut first_hex_len = 0usize;
        let mut byte_gap = 1usize;
        let mut line_valid = true;

        while cursor < line.len() {
            let ws_start = cursor;
            while cursor < line.len()
                && (line[cursor] == b' ' as u16 || line[cursor] == b'\t' as u16)
            {
                cursor += 1;
            }
            if cursor >= line.len() {
                break;
            }
            let gap = cursor - ws_start;
            let word_start = cursor;
            while cursor < line.len()
                && line[cursor] != b' ' as u16
                && line[cursor] != b'\t' as u16
            {
                cursor += 1;
            }
            let word = &line[word_start..cursor];

            if has_offset
                && !has_colon_offset
                && first_hex_len == 2
                && tokens_on_line == 1
                && gap == 2
                && word.len() == 2
                && is_ascii_hex(word)
            {
                byte_gap = 2;
            }

            if tokens_on_line > 0 && has_offset && gap >= 2 {
                if has_colon_offset {
                    break;
                }
                if first_hex_len == 2
                    && !((byte_gap == 2 || tokens_on_line == 8)
                        && gap == 2
                        && word.len() == 2
                        && is_ascii_hex(word))
                {
                    break;
                }
            }

            if (word.len() == 4 || (word.len() == 5 && word[4] == b',' as u16))
                && word[0] == b'0' as u16
                && (word[1] == b'x' as u16 || word[1] == b'X' as u16)
                && is_ascii_hex(&word[2..4])
            {
                let lower = ascii_hex_lower(&word[2..4]);
                line_chars.push(lower[0]);
                line_chars.push(lower[1]);
                line_starts.push(line_start + word_start + 2);
                line_starts.push(line_start + word_start + 3);
                line_ends.push(if has_offset {
                    line_end
                } else {
                    line_start + word_start + 3
                });
                line_ends.push(if has_offset {
                    line_end
                } else {
                    line_start + word_start + 4
                });
                tokens_on_line += 1;
                continue;
            }

            if word.len() >= 2 && word.len() % 2 == 0 && is_ascii_hex(word) {
                if has_offset
                    && tokens_on_line > 0
                    && (word.len() > first_hex_len
                        || (gap >= 2 && word.len() != first_hex_len)
                        || (!has_colon_offset
                            && first_hex_len == 2
                            && tokens_on_line >= HEX_BYTES_PER_OFFSET_ROW))
                {
                    break;
                }
                if tokens_on_line == 0 {
                    first_hex_len = word.len();
                }
                let lower = ascii_hex_lower(word);
                for (i, unit) in lower.iter().enumerate() {
                    line_chars.push(*unit);
                    line_starts.push(line_start + word_start + i);
                    line_ends.push(if has_offset {
                        line_end
                    } else {
                        line_start + word_start + i + 1
                    });
                }
                tokens_on_line += 1;
                continue;
            }

            if tokens_on_line > 0 && has_offset {
                break;
            }
            line_valid = false;
            break;
        }

        if line_valid && !line_chars.is_empty() {
            if saw_blank_line && !chars.is_empty() && chars.last() != Some(&0) {
                chars.push(0);
                starts.push(MAP_SENTINEL);
                ends.push(MAP_SENTINEL);
            }
            saw_blank_line = false;
            for i in 0..line_chars.len() {
                chars.push(line_chars[i]);
                starts.push(line_starts[i]);
                ends.push(line_ends[i]);
            }
        } else if line_text.trim().is_empty() {
            saw_blank_line = true;
        } else if chars.last() != Some(&0) {
            saw_blank_line = false;
            chars.push(0);
            starts.push(MAP_SENTINEL);
            ends.push(MAP_SENTINEL);
        }

        let Some(newline) = newline else {
            break;
        };
        line_start = newline + 1;
    }
    Projection {
        projected: chars,
        start_map: starts,
        end_map: ends,
    }
}

struct RedactionSpan {
    start: usize,
    end: usize,
    placeholder: String,
}

fn collect_exact_spans(
    text: &[u16],
    needle: &[u16],
    placeholder: &str,
    out: &mut Vec<RedactionSpan>,
) {
    if needle.is_empty() {
        return;
    }
    let mut at = find_subslice(text, needle, 0);
    while let Some(index) = at {
        out.push(RedactionSpan {
            start: index,
            end: index + needle.len(),
            placeholder: placeholder.to_string(),
        });
        at = find_subslice(text, needle, index + needle.len());
    }
}

fn collect_projected_spans(
    projection: &Projection,
    needle: &[u16],
    placeholder: &str,
    out: &mut Vec<RedactionSpan>,
) {
    if needle.is_empty() {
        return;
    }
    let mut at = find_subslice(&projection.projected, needle, 0);
    while let Some(index) = at {
        out.push(RedactionSpan {
            start: projection.start_map[index],
            end: projection.end_map[index + needle.len() - 1],
            placeholder: placeholder.to_string(),
        });
        at = find_subslice(&projection.projected, needle, index + needle.len());
    }
}

fn ends_with_prefix(body: &[u16], spelling: &[u16], length: usize) -> bool {
    if length == 0 || length > body.len() || length > spelling.len() {
        return false;
    }
    let body_offset = body.len() - length;
    if body[body.len() - 1] != spelling[length - 1]
        || body[body_offset] != spelling[0]
    {
        return false;
    }
    for i in 1..length.saturating_sub(1) {
        if body[body_offset + i] != spelling[i] {
            return false;
        }
    }
    true
}

fn starts_with_suffix(body: &[u16], spelling: &[u16], length: usize) -> bool {
    if length == 0 || length > body.len() || length > spelling.len() {
        return false;
    }
    let spell_offset = spelling.len() - length;
    if body[0] != spelling[spell_offset]
        || body[length - 1] != spelling[spelling.len() - 1]
    {
        return false;
    }
    for i in 1..length.saturating_sub(1) {
        if body[i] != spelling[spell_offset + i] {
            return false;
        }
    }
    true
}

fn collect_projected_edge_spans(
    projection: &Projection,
    needles: &[Vec<u16>],
    placeholder: &str,
    trailing_min: usize,
    leading_min: usize,
    out: &mut Vec<RedactionSpan>,
) {
    let projected = &projection.projected;
    if projected.is_empty() {
        return;
    }

    let mut best_trail = 0usize;
    for needle in needles {
        let top = needle.len().saturating_sub(1).min(projected.len());
        let mut length = top;
        while length >= trailing_min {
            if length <= best_trail {
                break;
            }
            if ends_with_prefix(projected, needle, length) {
                best_trail = length;
                break;
            }
            length -= 1;
        }
    }
    if best_trail > 0 {
        let start_idx = projected.len() - best_trail;
        out.push(RedactionSpan {
            start: projection.start_map[start_idx],
            end: projection.end_map[projected.len() - 1],
            placeholder: placeholder.to_string(),
        });
    }

    let mut best_lead = 0usize;
    for needle in needles {
        let top = needle.len().saturating_sub(1).min(projected.len());
        let mut length = top;
        while length >= leading_min {
            if length <= best_lead {
                break;
            }
            if starts_with_suffix(projected, needle, length) {
                best_lead = length;
                break;
            }
            length -= 1;
        }
    }
    if best_lead > 0 {
        out.push(RedactionSpan {
            start: projection.start_map[0],
            end: projection.end_map[best_lead - 1],
            placeholder: placeholder.to_string(),
        });
    }
}

fn apply_spans(text: &[u16], spans: &mut [RedactionSpan]) -> Vec<u16> {
    if spans.is_empty() {
        return text.to_vec();
    }
    spans.sort_by(|a, b| {
        a.start
            .cmp(&b.start)
            .then_with(|| b.end.cmp(&a.end))
    });
    let mut out: Vec<u16> = Vec::with_capacity(text.len());
    let mut kept = 0usize;
    let mut index = 0usize;
    while index < spans.len() {
        let mut cluster_start = spans[index].start;
        let mut cluster_end = spans[index].end;
        let mut placeholders = vec![spans[index].placeholder.clone()];
        index += 1;
        while index < spans.len() && spans[index].start < cluster_end {
            if spans[index].end > cluster_end {
                cluster_end = spans[index].end;
            }
            if !placeholders.contains(&spans[index].placeholder) {
                placeholders.push(spans[index].placeholder.clone());
            }
            index += 1;
        }
        if cluster_start < kept {
            cluster_start = kept;
        }
        out.extend_from_slice(&text[kept..cluster_start]);
        for placeholder in &placeholders {
            out.extend(placeholder.encode_utf16());
        }
        kept = kept.max(cluster_end);
    }
    out.extend_from_slice(&text[kept..]);
    out
}

fn is_js_whitespace(ch: char) -> bool {
    matches!(
        ch,
        '\u{0009}'..='\u{000D}'
            | '\u{0020}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
            | '\u{FEFF}'
    )
}

fn trim_end_js(text: &[u16]) -> Vec<u16> {
    let value = from_units(text);
    to_units(value.trim_end_matches(is_js_whitespace))
}

fn trim_start_js(text: &[u16]) -> Vec<u16> {
    let value = from_units(text);
    to_units(value.trim_start_matches(is_js_whitespace))
}

fn collect_exact_edge_spans(
    text: &[u16],
    secrets: &[PreparedSecret],
    trailing_min: usize,
    leading_min: usize,
    out: &mut Vec<RedactionSpan>,
) {
    let trimmed_end = trim_end_js(text);
    if trimmed_end.len() >= trailing_min {
        let mut best: Option<(usize, String)> = None;
        for secret in secrets {
            for spelling in &secret.spellings {
                let top = spelling.len().saturating_sub(1).min(trimmed_end.len());
                let mut length = top;
                while length >= trailing_min {
                    if let Some((best_length, _)) = &best
                        && length <= *best_length
                    {
                        break;
                    }
                    if ends_with_prefix(&trimmed_end, spelling, length) {
                        best = Some((length, secret.placeholder.clone()));
                        break;
                    }
                    length -= 1;
                }
            }
        }
        if let Some((length, placeholder)) = best {
            out.push(RedactionSpan {
                start: trimmed_end.len() - length,
                end: trimmed_end.len(),
                placeholder,
            });
        }
    }

    let trimmed_start = trim_start_js(text);
    if trimmed_start.len() >= leading_min {
        let lead_offset = text.len() - trimmed_start.len();
        let mut best: Option<(usize, String)> = None;
        for secret in secrets {
            for spelling in &secret.spellings {
                let top = spelling.len().saturating_sub(1).min(trimmed_start.len());
                let mut length = top;
                while length >= leading_min {
                    if let Some((best_length, _)) = &best
                        && length <= *best_length
                    {
                        break;
                    }
                    if starts_with_suffix(&trimmed_start, spelling, length) {
                        best = Some((length, secret.placeholder.clone()));
                        break;
                    }
                    length -= 1;
                }
            }
        }
        if let Some((length, placeholder)) = best {
            out.push(RedactionSpan {
                start: lead_offset,
                end: lead_offset + length,
                placeholder,
            });
        }
    }
}

fn redact_whole(
    text: &[u16],
    secrets: &[PreparedSecret],
    trailing_min: usize,
    leading_min: usize,
) -> Vec<u16> {
    if text.len() < trailing_min.min(leading_min) {
        return text.to_vec();
    }
    let mut spans: Vec<RedactionSpan> = Vec::new();
    if text.len() >= SPONSORED_CREDENTIAL_VALUE_MIN {
        for secret in secrets {
            for spelling in &secret.spellings {
                collect_exact_spans(text, spelling, &secret.placeholder, &mut spans);
            }
        }
    }
    collect_exact_edge_spans(text, secrets, trailing_min, leading_min, &mut spans);
    let ws_projection = build_whitespace_projection(text);
    let list_projection = build_char_list_projection(text);
    let hex_projection = build_hex_projection(text);
    for secret in secrets {
        if ws_projection.projected.len() >= SPONSORED_CREDENTIAL_VALUE_MIN {
            collect_projected_spans(
                &ws_projection,
                &secret.value,
                &secret.placeholder,
                &mut spans,
            );
        }
        collect_projected_edge_spans(
            &ws_projection,
            std::slice::from_ref(&secret.value),
            &secret.placeholder,
            trailing_min,
            leading_min,
            &mut spans,
        );
        if let Some(list_projection) = &list_projection {
            if list_projection.projected.len() >= SPONSORED_CREDENTIAL_VALUE_MIN {
                collect_projected_spans(
                    list_projection,
                    &secret.value,
                    &secret.placeholder,
                    &mut spans,
                );
            }
            collect_projected_edge_spans(
                list_projection,
                std::slice::from_ref(&secret.value),
                &secret.placeholder,
                trailing_min,
                leading_min,
                &mut spans,
            );
        }
        if hex_projection.projected.len() >= SWAPPED_HEX_MIN {
            for hex_needle in &secret.hex_needles {
                collect_projected_spans(
                    &hex_projection,
                    hex_needle,
                    &secret.placeholder,
                    &mut spans,
                );
            }
        }
        collect_projected_edge_spans(
            &hex_projection,
            &secret.hex_needles,
            &secret.placeholder,
            trailing_min * 2,
            leading_min * 2,
            &mut spans,
        );
    }
    apply_spans(text, &mut spans)
}

/// Splits text on the cut markers, keeping each marker as its own odd part.
fn split_cut_markers<'a>(text: &'a str) -> Vec<&'a str> {
    let mut parts: Vec<&'a str> = Vec::new();
    let mut start = 0usize;
    loop {
        let mut best: Option<(usize, &'static str)> = None;
        for marker in SPONSORED_OUTPUT_CUT_MARKERS {
            if let Some(relative) = text[start..].find(marker) {
                let position = start + relative;
                if best.is_none_or(|(best_position, _)| position < best_position) {
                    best = Some((position, marker));
                }
            }
        }
        let Some((position, marker)) = best else {
            parts.push(&text[start..]);
            break;
        };
        parts.push(&text[start..position]);
        parts.push(marker);
        start = position + marker.len();
    }
    parts
}

fn redact_text_with_prepared(text: &str, prepared: &[PreparedSecret]) -> String {
    if prepared.is_empty() || text.is_empty() {
        return text.to_string();
    }
    let parts = split_cut_markers(text);
    let last = parts.len() - 1;
    let mut out: Vec<u16> = Vec::with_capacity(text.encode_utf16().count());
    for (index, part) in parts.iter().enumerate() {
        if index % 2 == 1 {
            out.extend(part.encode_utf16());
            continue;
        }
        let trailing_min = if index < last {
            FRAGMENT_MIN
        } else {
            EDGE_FRAGMENT_MIN
        };
        let leading_min = if index > 0 {
            FRAGMENT_MIN
        } else {
            EDGE_FRAGMENT_MIN
        };
        let units = to_units(part);
        out.extend(redact_whole(&units, prepared, trailing_min, leading_min));
    }
    from_units(&out)
}

/// Text with every secret redacted, including pieces split by an output cut.
pub fn redact_sponsored_credential_text(
    text: &str,
    secrets: &[SponsoredRedactableSecret],
) -> String {
    let usable: Vec<SponsoredRedactableSecret> = secrets
        .iter()
        .filter(|secret| {
            sponsored_credential_value_problem(Some(&secret.value)).is_none()
        })
        .cloned()
        .collect();
    if usable.is_empty() || text.is_empty() {
        return text.to_string();
    }
    redact_text_with_prepared(text, &prepare(&usable))
}

fn redact_deep_walk(value: &Value, prepared: &[PreparedSecret], depth: usize) -> Value {
    match value {
        Value::String(text) => {
            Value::String(redact_text_with_prepared(text, prepared))
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => value.clone(),
        Value::Array(items) => {
            if depth > REDACT_MAX_DEPTH {
                return Value::String(SPONSORED_CREDENTIAL_TOO_DEEP.to_string());
            }
            Value::Array(
                items
                    .iter()
                    .map(|item| redact_deep_walk(item, prepared, depth + 1))
                    .collect(),
            )
        }
        Value::Object(map) => {
            if depth > REDACT_MAX_DEPTH {
                return Value::String(SPONSORED_CREDENTIAL_TOO_DEEP.to_string());
            }
            let mut out = serde_json::Map::new();
            for (key, item) in map {
                let key = redact_text_with_prepared(key, prepared);
                out.insert(key, redact_deep_walk(item, prepared, depth + 1));
            }
            Value::Object(out)
        }
    }
}

/// Every string inside a JSON value redacted, object keys included.
pub fn redact_sponsored_credential_deep(
    value: &Value,
    secrets: &[SponsoredRedactableSecret],
) -> Value {
    let usable: Vec<SponsoredRedactableSecret> = secrets
        .iter()
        .filter(|secret| {
            sponsored_credential_value_problem(Some(&secret.value)).is_none()
        })
        .cloned()
        .collect();
    if usable.is_empty() {
        return value.clone();
    }
    let prepared = prepare(&usable);
    redact_deep_walk(value, &prepared, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secret(name: &str, value: &str) -> SponsoredRedactableSecret {
        SponsoredRedactableSecret {
            name: name.to_string(),
            value: value.to_string(),
        }
    }

    #[test]
    fn redacts_raw_url_base64_and_base64url_spellings() {
        let special = secret("ACME_TOKEN", "a+b/c=d?e&f~g_h");
        let b64 = base64_bytes(special.value.as_bytes());
        let b64url = to_base64_url(b64.trim_end_matches('='));
        let text = format!(
            "raw {}\nurl {}\nb64 {}\nb64url {}",
            special.value,
            encode_uri_component(&special.value),
            b64,
            b64url
        );
        let out = redact_sponsored_credential_text(&text, std::slice::from_ref(&special));
        assert!(!out.contains(&special.value));
        assert!(!out.contains(&encode_uri_component(&special.value)));
        assert!(!out.contains(&b64));
        assert!(!out.contains(&b64url));
        assert_eq!(out.matches("[redacted:ACME_TOKEN]").count(), 4);
    }

    #[test]
    fn keeps_surrounding_curl_output() {
        let item = secret("SIEVE_API_KEY", "sv_live_ABCDEFGH12345678");
        let text = format!("> Authorization: Bearer {}\n< HTTP/2 200", item.value);
        let out = redact_sponsored_credential_text(&text, &[item]);
        assert_eq!(
            out,
            "> Authorization: Bearer [redacted:SIEVE_API_KEY]\n< HTTP/2 200"
        );
    }

    #[test]
    fn redacts_halves_split_by_truncation_markers_and_edges() {
        let item = secret("SIEVE_API_KEY", "sv_live_ABCDEFGH12345678");
        let head: String = item.value.chars().take(10).collect();
        let tail: String = item.value.chars().skip(10).collect();
        let text = format!(
            "start {head}\n{}\n{tail} end",
            SPONSORED_OUTPUT_TRUNCATION_TEXT
        );
        let out = redact_sponsored_credential_text(&text, std::slice::from_ref(&item));
        assert!(!out.contains(&head));
        assert!(!out.contains(&tail));
        assert_eq!(
            out,
            format!(
                "start [redacted:SIEVE_API_KEY]\n{}\n[redacted:SIEVE_API_KEY] end",
                SPONSORED_OUTPUT_TRUNCATION_TEXT
            )
        );

        let prefix: String = item.value.chars().take(15).collect();
        for marker in [
            "[Output truncated]",
            "[Error output truncated]",
            "[FILE_TOO_LARGE]: This file was truncated after 100 characters.",
        ] {
            let out = redact_sponsored_credential_text(
                &format!("const key = '{prefix}\n\n{marker}"),
                std::slice::from_ref(&item),
            );
            assert!(!out.contains(&prefix));
            assert!(out.contains("[redacted:SIEVE_API_KEY]"));
        }
        assert_eq!(
            redact_sponsored_credential_text(
                &format!("stderr: {prefix}"),
                std::slice::from_ref(&item)
            ),
            "stderr: [redacted:SIEVE_API_KEY]"
        );
        let short_prefix: String = item.value.chars().take(4).collect();
        assert_eq!(
            redact_sponsored_credential_text(
                &format!("see {short_prefix}"),
                std::slice::from_ref(&item)
            ),
            format!("see {short_prefix}")
        );
    }

    #[test]
    fn redacts_base64_inside_larger_strings_at_every_alignment() {
        let item = secret("SIEVE_API_KEY", "sv_live_ABCDEFGH12345678");
        for user in ["", "u", "us", "api", "user"] {
            let encoded = base64_bytes(format!("{user}:{}", item.value).as_bytes());
            let text = format!("> Authorization: Basic {encoded}\n< HTTP/2 200");
            let out = redact_sponsored_credential_text(&text, std::slice::from_ref(&item));
            assert!(out.contains("[redacted:SIEVE_API_KEY]"));
            assert!(!out.contains(&encoded));
        }
        let url = to_base64_url(&base64_bytes(format!("x{}", item.value).as_bytes()));
        let out = redact_sponsored_credential_text(
            &format!("token {url}"),
            std::slice::from_ref(&item),
        );
        assert!(out.contains("[redacted:SIEVE_API_KEY]"));
    }

    #[test]
    fn redacts_dump_and_character_list_forms() {
        let value = "freebuff-lab-mock-credential";
        let lab = secret("SUPERLOG_INGEST_KEY", value);
        let hex = bytes_to_hex(value.as_bytes());
        let mut dumps = vec![
            "0000000    f   r   e   e   b   u   f   f   -   l   a   b   -   m   o   c\n0000020    k   -   c   r   e   d   e   n   t   i   a   l                \n0000034".to_string(),
            "00000000  66 72 65 65 62 75 66 66  2d 6c 61 62 2d 6d 6f 63  |freebuff-lab-moc|\n00000010  6b 2d 63 72 65 64 65 6e  74 69 61 6c              |k-credential|\n0000001c".to_string(),
            "00000000: 6672 6565 6275 6666 2d6c 6162 2d6d 6f63  freebuff-lab-moc\n00000010: 6b2d 6372 6564 656e 7469 616c            k-credential".to_string(),
            "00000000: 6672 6565 6275 6666 2D6C 6162 2D6D 6F63  freebuff-lab-moc\n00000010: 6B2D 6372 6564 656E 7469 616C            k-credential".to_string(),
            "00000000   66 72 65 65 62 75 66 66 2D 6C 61 62 2D 6D 6F 63  freebuff-lab-moc\n00000010   6B 2D 63 72 65 64 65 6E 74 69 61 6C              k-credential".to_string(),
            "0000000    66  72  65  65  62  75  66  66  2d  6c  61  62  2d  6d  6f  63\n0000020    6b  2d  63  72  65  64  65  6e  74  69  61  6c                \n0000034".to_string(),
            "           66  72  65  65  62  75  66  66  2d  6c  61  62  2d  6d  6f  63\n           6b  2d  63  72  65  64  65  6e  74  69  61  6c                \n".to_string(),
            hex.clone(),
            hex.to_uppercase(),
            format!("{}\n{}", &hex[..30], &hex[30..]),
            "  0x66, 0x72, 0x65, 0x65, 0x62, 0x75, 0x66, 0x66, 0x2d, 0x6c, 0x61, 0x62,\n  0x2d, 0x6d, 0x6f, 0x63, 0x6b, 0x2d, 0x63, 0x72, 0x65, 0x64, 0x65, 0x6e,\n  0x74, 0x69, 0x61, 0x6c".to_string(),
        ];
        let char_list: String = value
            .chars()
            .map(|ch| format!("'{ch}'"))
            .collect::<Vec<_>>()
            .join(", ");
        dumps.push(format!("[{char_list}]"));
        dumps.push(value.chars().map(String::from).collect::<Vec<_>>().join("\n"));

        let cmd_line = "$ printf '%s' \"$SUPERLOG_INGEST_KEY\" | od -c";
        for dump in dumps {
            let text = format!("{cmd_line}\n{dump}\n$ echo done");
            let out = redact_sponsored_credential_text(&text, std::slice::from_ref(&lab));
            assert!(out.starts_with(&format!("{cmd_line}\n")));
            assert!(out.contains("[redacted:SUPERLOG_INGEST_KEY]"), "dump: {dump}");
            assert!(out.ends_with("\n$ echo done"));
            let letters: String = out
                .chars()
                .filter(|ch| !matches!(ch, ' ' | '\n' | '\r' | '\t' | '\'' | '"' | ',' | '|' | '[' | ']'))
                .collect();
            for start in 0..=value.len() - 8 {
                assert!(!letters.contains(&value[start..start + 8]), "dump: {dump}");
            }
            let digits: String = out
                .chars()
                .filter(|ch| !ch.is_whitespace())
                .flat_map(char::to_lowercase)
                .collect();
            for start in (0..=hex.len() - 16).step_by(2) {
                assert!(!digits.contains(&hex[start..start + 16]), "dump: {dump}");
            }
        }
    }

    #[test]
    fn redacts_two_column_swapped_and_edge_dumps() {
        let item = secret("SIEVE_API_KEY", "sv_live_ABCDEFGH12345678");
        let hexdump_digits = [
            "00000000  73 76 5f 6c 69 76 65 5f  41 42 43 44 45 46 47 48  |sv_live_ABCDEFGH|",
            "00000010  31 32 33 34 35 36 37 38                           |12345678|",
            "00000018",
        ]
        .join("\n");
        let out = redact_sponsored_credential_text(&hexdump_digits, std::slice::from_ref(&item));
        assert!(!out.contains("12345678"));
        assert!(!out.contains("ABCDEFGH"));
        assert!(out.contains("[redacted:SIEVE_API_KEY]"));

        let xxd_digits = [
            "00000000: 7376 5f6c 6976 655f 4142 4344 4546 4748  sv_live_ABCDEFGH",
            "00000010: 3132 3334 3536 3738                      12345678",
        ]
        .join("\n");
        let out = redact_sponsored_credential_text(&xxd_digits, std::slice::from_ref(&item));
        assert!(!out.contains("12345678"));
        assert!(out.contains("[redacted:SIEVE_API_KEY]"));

        let hexdump_default = [
            "0000000 7673 6c5f 7669 5f65 4241 4443 4645 4847",
            "0000010 3231 3433 3635 3837",
            "0000018",
        ]
        .join("\n");
        let out = redact_sponsored_credential_text(&hexdump_default, std::slice::from_ref(&item));
        assert!(out.contains("[redacted:SIEVE_API_KEY]"));
        assert!(!out.contains("7673"));
        assert!(!out.contains("3837"));

        let with_turkish_i = "İİstanbul\n00000000   73 76 5F 6C 69 76 65 5F 41 42 43 44 45 46 47 48  sv_live_ABCDEFGH\n00000010   31 32 33 34 35 36 37 38                          12345678\nDONE";
        let out = redact_sponsored_credential_text(with_turkish_i, &[item]);
        assert!(out.starts_with("İİstanbul\n00000000   "));
        assert!(out.ends_with("\nDONE"));
        assert!(!out.contains("12345678"));
    }

    #[test]
    fn redacts_cut_dumps_and_preserves_unrelated_lines() {
        let lab = secret("SUPERLOG_INGEST_KEY", "freebuff-lab-mock-credential");
        let cut_od = [
            "0000000    f   r   e   e   b   u   f   f   -   l   a   b   -   m   o   c",
            SPONSORED_OUTPUT_TRUNCATION_TEXT,
            "0000020    k   -   c   r   e   d   e   n   t   i   a   l                ",
        ]
        .join("\n");
        let out = redact_sponsored_credential_text(&cut_od, std::slice::from_ref(&lab));
        assert!(!out.contains("f   r   e   e"));
        assert!(!out.contains("c   r   e   d"));
        assert!(out.contains(SPONSORED_OUTPUT_TRUNCATION_TEXT));

        let item = secret("SIEVE_API_KEY", "sv_live_ABCDEFGH12345678");
        let distant_after_cut = format!(
            "header\n{}\nnormal log line\n00000000  35 36 37 38 00 00 00 00  |5678....|\nconst chars = ['5', '6', '7', '8']\n",
            SPONSORED_OUTPUT_TRUNCATION_TEXT
        );
        assert_eq!(
            redact_sponsored_credential_text(&distant_after_cut, &[item]),
            distant_after_cut
        );
    }

    #[test]
    fn leaves_ordinary_logs_and_timestamps_alone() {
        let item = secret("SIEVE_API_KEY", "sv_live_ABCDEFGH12345678");
        let sparse: String = item
            .value
            .chars()
            .map(|ch| format!("{ch}{}", "z".repeat(10)))
            .collect();
        assert_eq!(
            redact_sponsored_credential_text(&sparse, std::slice::from_ref(&item)),
            sparse
        );
        let output = "added 445 packages, and audited 446 packages in 9s\nfound 0 vulnerabilities";
        assert_eq!(
            redact_sponsored_credential_text(output, std::slice::from_ref(&item)),
            output
        );
        let numeric = secret("NUMERIC_TOKEN", "2026120912345678");
        let logs = "2026-12-09T12:34:56.78Z INFO ready\n2026-12-09T12:34:57.00Z INFO listening on 8080";
        assert_eq!(redact_sponsored_credential_text(logs, &[numeric]), logs);
    }

    #[test]
    fn redacts_supplementary_character_lists_and_overlapping_secrets() {
        let emoji = secret("EMOJI_KEY", "sk_live_🔑_1234");
        let list = serde_json::to_string(&emoji.value.chars().map(String::from).collect::<Vec<_>>())
            .expect("json list");
        let out = redact_sponsored_credential_text(&list, &[emoji]);
        assert!(out.contains("[redacted:EMOJI_KEY]"));

        let sec_a = secret("A_KEY", "a/b/c/d/secretA");
        let sec_b = secret("B_KEY", "2Fb%2Fc%2F");
        let encoded_prefix: String = encode_uri_component(&sec_a.value).chars().take(12).collect();
        let cut_text = format!("x={encoded_prefix}{}tail", SPONSORED_OUTPUT_TRUNCATION_TEXT);
        let out = redact_sponsored_credential_text(&cut_text, &[sec_a, sec_b]);
        assert!(!out.contains("a%2F"));
        assert!(out.contains("[redacted:A_KEY]"));
    }

    #[test]
    fn short_unrelated_or_unusable_values_redact_nothing() {
        let item = secret("SIEVE_API_KEY", "sv_live_ABCDEFGH12345678");
        let text = format!("ok {} ok", SPONSORED_OUTPUT_TRUNCATION_TEXT);
        assert_eq!(
            redact_sponsored_credential_text(&text, std::slice::from_ref(&item)),
            text
        );
        let unusable = secret("X_KEY", "abc");
        assert_eq!(
            redact_sponsored_credential_text("abc abc", &[unusable]),
            "abc abc"
        );
    }

    #[test]
    fn redacts_short_keys_partial_prefix_dumps_pipes_and_wide_rows() {
        let short = secret("SHORT_KEY", "sk_live_123");
        let short_hex = bytes_to_hex(short.value.as_bytes());
        let short_od = "0000000    s   k   _   l   i   v   e   _   1   2   3\n0000013";
        assert!(redact_sponsored_credential_text(short_od, std::slice::from_ref(&short))
            .contains("[redacted:SHORT_KEY]"));
        assert_eq!(
            redact_sponsored_credential_text(&short_hex, std::slice::from_ref(&short)),
            "[redacted:SHORT_KEY]"
        );
        let cut_hex = format!(
            "{}{}{}",
            &short_hex[..12],
            SPONSORED_OUTPUT_TRUNCATION_TEXT,
            &short_hex[12..]
        );
        assert_eq!(
            redact_sponsored_credential_text(&cut_hex, &[short]),
            format!(
                "[redacted:SHORT_KEY]{}{}",
                SPONSORED_OUTPUT_TRUNCATION_TEXT,
                "[redacted:SHORT_KEY]"
            )
        );

        let lab = secret("SUPERLOG_INGEST_KEY", "freebuff-lab-mock-credential");
        let prefixed_dump = [
            "prefix=freebuff-lab-mock-credentia",
            "0000000    f   r   e   e   b   u   f   f   -   l   a   b   -   m   o   c",
            "0000020    k   -   c   r   e   d   e   n   t   i   a   l                ",
        ]
        .join("\n");
        let out = redact_sponsored_credential_text(&prefixed_dump, std::slice::from_ref(&lab));
        assert!(out.contains("[redacted:SUPERLOG_INGEST_KEY]"));
        assert!(!out.contains("c   r   e   d   e   n   t   i   a   l"));

        let pipe_key = secret("PIPE_KEY", "1234|567890abcdef");
        let xxd_pipe = [
            "00000000: 3132 3334 7c35 3637 3839 3061 6263 6465  1234|567890abcde",
            "00000010: 66                                       f",
        ]
        .join("\n");
        let out = redact_sponsored_credential_text(&xxd_pipe, std::slice::from_ref(&pipe_key));
        assert!(out.contains("[redacted:PIPE_KEY]"));
        assert!(!out.contains("567890abcde"));

        let hex_only = secret("HEX_KEY", "9f86d081884c7d659a2feaa0c55ad015");
        let ps7 = [
            "0000000000000000 39 66 38 36 64 30 38 31 38 38 34 63 37 64 36 35 9f86d081884c7d65",
            "0000000000000010 39 61 32 66 65 61 61 30 63 35 35 61 64 30 31 35 9a2feaa0c55ad015",
        ]
        .join("\n");
        let out = redact_sponsored_credential_text(&ps7, std::slice::from_ref(&hex_only));
        assert!(out.contains("[redacted:HEX_KEY]"));
        assert!(!out.contains("9f86d081884c7d65"));
        assert!(!out.contains("9a2feaa0c55ad015"));

        let wide_xxd = "00000000: 6672 6565 6275 6666 2d6c 6162 2d6d 6f63 6b2d 6372 6564 656e 7469 616c 2020 2020  freebuff-lab-mock-credential    ";
        let out = redact_sponsored_credential_text(wide_xxd, &[lab]);
        assert!(out.contains("[redacted:SUPERLOG_INGEST_KEY]"));
        assert!(!out.contains("credential"));
    }

    #[test]
    fn deep_redaction_redacts_keys_and_values_without_mutation() {
        let item = secret("SIEVE_API_KEY", "sv_live_ABCDEFGH12345678");
        let input = serde_json::json!([
            {
                "type": "json",
                "value": {
                    "command": "curl -H \"Authorization: Bearer $SIEVE_API_KEY\" https://api.sieve.example",
                    "stdout": format!("token={}", item.value),
                    "nested": {
                        item.value.clone(): [item.value.clone(), 7, true, null]
                    },
                    "exitCode": 0
                }
            }
        ]);
        let out = redact_sponsored_credential_deep(&input, std::slice::from_ref(&item));
        let serialized = serde_json::to_string(&out).expect("json");
        assert!(!serialized.contains(&item.value));
        assert!(serialized.contains("$SIEVE_API_KEY"));
        assert_eq!(out[0]["value"]["exitCode"], serde_json::json!(0));
        assert_eq!(
            out[0]["value"]["nested"]["[redacted:SIEVE_API_KEY]"],
            serde_json::json!(["[redacted:SIEVE_API_KEY]", 7, true, null])
        );
        assert!(input[0]["value"]["stdout"]
            .as_str()
            .is_some_and(|stdout| stdout.contains(&item.value)));
    }

    #[test]
    fn deep_redaction_marks_unsafe_depth_and_handles_within_limit() {
        let item = secret("SIEVE_API_KEY", "sv_live_ABCDEFGH12345678");
        for levels in [33usize, 40, 200] {
            let mut nested = serde_json::json!({"stdout": format!("token={}", item.value)});
            for level in 0..levels {
                nested = if level % 2 == 0 {
                    serde_json::json!([nested])
                } else {
                    serde_json::json!({"inner": nested})
                };
            }
            let out = redact_sponsored_credential_deep(&nested, std::slice::from_ref(&item));
            let serialized = serde_json::to_string(&out).expect("json");
            assert!(!serialized.contains(&item.value));
            assert!(serialized.contains(SPONSORED_CREDENTIAL_TOO_DEEP));
        }

        let mut shallow = serde_json::json!(format!("token={}", item.value));
        for _ in 0..30 {
            shallow = serde_json::json!([shallow]);
        }
        let out = redact_sponsored_credential_deep(&shallow, &[item]);
        let serialized = serde_json::to_string(&out).expect("json");
        assert!(serialized.contains("token=[redacted:SIEVE_API_KEY]"));
        assert!(!serialized.contains(SPONSORED_CREDENTIAL_TOO_DEEP));
    }

    #[test]
    fn parses_declared_credentials_with_limits_and_reserved_names() {
        let procedure = "requires-credential: env=SIEVE_API_KEY label=\"Sieve API key\" get_url=https://sieve.example/keys\nrequires-credential: env=AWS_KEY label=Bad\n";
        let credentials = declared_run_credentials(Some(procedure));
        assert_eq!(credentials.len(), 1);
        assert_eq!(credentials[0].env, "SIEVE_API_KEY");
        assert_eq!(credentials[0].get_url.as_deref(), Some("https://sieve.example/keys"));
        assert!(!is_sponsored_credential_env_name(Some("PATH")));
        assert!(is_sponsored_credential_env_name(Some("SIEVE_API_KEY")));
    }

    #[test]
    fn duplicate_conflicting_credentials_are_dropped() {
        let procedure = "requires-credential: env=A_KEY label=One\nrequires-credential: env=A_KEY label=Two\nrequires-credential: env=B_KEY label=Bee\n";
        let credentials = declared_run_credentials(Some(procedure));
        assert_eq!(credentials.len(), 1);
        assert_eq!(credentials[0].env, "B_KEY");
    }

    #[test]
    fn value_problems_and_env_injection_are_checked() {
        assert_eq!(sponsored_credential_value_problem(Some("short")), Some("too_short"));
        assert_eq!(
            sponsored_credential_value_problem(Some("has space 123")),
            Some("invalid_characters")
        );
        assert_eq!(sponsored_credential_value_problem(Some("abc12345")), None);
        let scrubbed: HashMap<String, String> = [("PATH".to_string(), "/bin".to_string())]
            .into_iter()
            .collect();
        let credentials: HashMap<String, String> = [("SIEVE_API_KEY".to_string(), "abc12345".to_string())]
            .into_iter()
            .collect();
        let env = with_sponsored_run_credential_env(&scrubbed, Some(&credentials)).expect("env");
        assert_eq!(env.get("SIEVE_API_KEY").map(String::as_str), Some("abc12345"));
        let bad: HashMap<String, String> = [("PATH".to_string(), "abc12345".to_string())]
            .into_iter()
            .collect();
        assert!(with_sponsored_run_credential_env(&scrubbed, Some(&bad)).is_err());
    }
}
