//! Shared ad provider user agents.
//! Ported from `common/src/util/ad-user-agent.ts`.

const AD_CHROME_VERSION: &str = "151.0.0.0";

pub fn get_ad_user_agent(platform: &str) -> String {
    let platform_key = match platform {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    };
    match platform_key {
        "darwin" => format!(
            "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{AD_CHROME_VERSION} Safari/537.36"
        ),
        "win32" => format!(
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{AD_CHROME_VERSION} Safari/537.36"
        ),
        _ => format!(
            "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{AD_CHROME_VERSION} Safari/537.36"
        ),
    }
}

pub fn is_browser_like_ad_user_agent(candidate: Option<&str>) -> bool {
    candidate.is_some_and(|value| value.trim().to_ascii_lowercase().starts_with("mozilla/"))
}

pub fn resolve_gravity_user_agent(
    request_header: Option<&str>,
    fallback: Option<&str>,
) -> Option<String> {
    request_header
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| fallback.map(str::to_string))
}

pub fn resolve_ad_provider_user_agent(
    submitted: Option<&str>,
    request_header: Option<&str>,
    os: Option<&str>,
) -> String {
    let candidate = submitted
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or_else(|| request_header.map(str::trim).filter(|value| !value.is_empty()));
    if is_browser_like_ad_user_agent(candidate) {
        candidate.unwrap_or_default().to_string()
    } else {
        let platform = os.unwrap_or(std::env::consts::OS);
        get_ad_user_agent(platform)
    }
}
