//! Normalize an HTTP User-Agent into a bounded analytics token.
//! Ported from `common/src/util/client-user-agent.ts`.

use std::sync::OnceLock;

use regex::Regex;
use serde_json::{Map, Value, json};

pub const UNRECOGNIZED_CLIENT: &str = "unrecognized";
const MAX_PRODUCT_LEN: usize = 32;
const MAX_VERSION_LEN: usize = 16;

pub struct NormalizedClientUserAgent {
    pub product: String,
    pub version: Option<String>,
}

pub fn normalize_client_user_agent(raw: Option<&str>) -> Option<NormalizedClientUserAgent> {
    static VERSION_RE: OnceLock<Regex> = OnceLock::new();
    let raw = raw?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let first_token = trimmed.split_whitespace().next().unwrap_or("");
    let (raw_product, raw_version) = match first_token.find('/') {
        Some(index) => (&first_token[..index], &first_token[index + 1..]),
        None => (first_token, ""),
    };
    if raw_product.contains('@') {
        return Some(NormalizedClientUserAgent {
            product: UNRECOGNIZED_CLIENT.to_string(),
            version: None,
        });
    }
    let product: String = raw_product
        .to_ascii_lowercase()
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
        .collect();
    if product.is_empty() || product.len() > MAX_PRODUCT_LEN {
        return Some(NormalizedClientUserAgent {
            product: UNRECOGNIZED_CLIENT.to_string(),
            version: None,
        });
    }
    let version_re = VERSION_RE.get_or_init(|| {
        Regex::new(r"^\d[0-9A-Za-z.+-]*$").expect("valid version regex")
    });
    if raw_version.is_empty()
        || raw_version.len() > MAX_VERSION_LEN
        || !version_re.is_match(raw_version)
    {
        return Some(NormalizedClientUserAgent {
            product,
            version: None,
        });
    }
    Some(NormalizedClientUserAgent {
        product,
        version: Some(raw_version.to_string()),
    })
}

pub fn client_user_agent_fields(raw: Option<&str>) -> Value {
    let Some(normalized) = normalize_client_user_agent(raw) else {
        return Value::Object(Map::new());
    };
    let mut out = Map::new();
    out.insert(
        "client_ua_product".to_string(),
        json!(normalized.product),
    );
    if let Some(version) = normalized.version {
        out.insert("client_ua_version".to_string(), json!(version));
    }
    Value::Object(out)
}
