//! Safe href inspection for third-party URLs.
//! Ported from `common/src/util/safe-http-url.ts`.

use url::Url;

const RELATIVE_BASE: &str = "https://relative.invalid";

pub fn safe_http_url(value: Option<&str>, allow_relative: bool) -> Option<String> {
    let value = value?;
    if value.trim().is_empty() {
        return None;
    }
    let parsed = match Url::parse(value) {
        Ok(url) => url,
        Err(_) => {
            if !allow_relative {
                return None;
            }
            let base = Url::parse(RELATIVE_BASE).ok()?;
            base.join(value).ok()?
        }
    };
    if matches!(parsed.scheme(), "http" | "https") {
        Some(value.to_string())
    } else {
        None
    }
}
