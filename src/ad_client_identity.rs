//! Ad route client identity: product User-Agent and device facts.
//! Ported from `cli/src/utils/ad-client-identity.ts`.

use chrono_like::local_date_parts;

mod chrono_like {
    // Local timezone and locale peers without external locale crates.
    pub fn local_date_parts() -> (String, String) {
        let timezone = std::env::var("TZ").unwrap_or_else(|_| "UTC".to_string());
        let timezone = timezone.trim_start_matches(':').to_string();
        let locale = std::env::var("LC_ALL")
            .or_else(|_| std::env::var("LC_MESSAGES"))
            .or_else(|_| std::env::var("LANG"))
            .unwrap_or_else(|_| "en-US".to_string());
        let locale = locale
            .split(['.', '@'])
            .next()
            .unwrap_or("en-US")
            .replace('_', "-");
        let locale = if locale.is_empty() {
            "en-US".to_string()
        } else {
            locale
        };
        (timezone, locale)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdDeviceInfo {
    pub os: String,
    pub timezone: String,
    pub locale: String,
}

pub fn get_ad_device_info() -> AdDeviceInfo {
    let os = match std::env::consts::OS {
        "macos" => "macos",
        "windows" => "windows",
        _ => "linux",
    };
    let (timezone, locale) = local_date_parts();
    AdDeviceInfo {
        os: os.to_string(),
        timezone,
        locale,
    }
}

pub fn get_cli_ad_request_user_agent() -> String {
    let version = std::env::var("CODEBUFF_CLI_VERSION").unwrap_or_else(|_| "dev".to_string());
    format!("Freebuff-CLI/{}", version.trim())
}
