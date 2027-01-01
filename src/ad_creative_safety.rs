//! Terminal-safe normalization for advertiser creative copy.
//! Ported from `common/src/util/ad-creative-safety.ts`.

use url::Url;

use crate::terminal_safe_text::sanitize_terminal_text;

pub fn sanitize_ad_text(input: &str) -> String {
    sanitize_terminal_text(input).trim().to_string()
}

pub fn is_ad_text_safe(input: &str) -> bool {
    sanitize_ad_text(input) == input.trim()
}

pub fn sanitize_ad_url(raw: &str) -> Result<String, String> {
    let cleaned = sanitize_ad_text(raw);
    let parsed = Url::parse(&cleaned).map_err(|_| "creative url is not a valid absolute URL".to_string())?;
    if parsed.scheme() != "https" {
        return Err(format!(
            "creative url protocol not allowed: {}",
            parsed.scheme()
        ));
    }
    Ok(parsed.to_string())
}
