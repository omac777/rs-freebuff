//! Consent rule for the Android app's extra ad signals.
//! Ported from `common/src/ads/android-ad-signals.ts`.

pub const AD_SIGNALS_CONSENT_HEADER: &str = "x-freebuff-ad-signals";
pub const AD_SIGNALS_CONSENT_VALUES: &[&str] = &["granted", "denied", "unknown"];

/// EEA (27) + EFTA EEA members (IS, LI, NO) + UK + CH.
pub const AD_SIGNALS_CONSENT_COUNTRIES: &[&str] = &[
    "AT", "BE", "BG", "HR", "CY", "CZ", "DK", "EE", "FI", "FR", "DE", "GR",
    "HU", "IE", "IT", "LV", "LT", "LU", "MT", "NL", "PL", "PT", "RO", "SK",
    "SI", "ES", "SE", "IS", "LI", "NO", "GB", "CH",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdSignalsConsent {
    Granted,
    Denied,
    Unknown,
}

impl AdSignalsConsent {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Granted => "granted",
            Self::Denied => "denied",
            Self::Unknown => "unknown",
        }
    }
}

pub fn read_ad_signals_consent(value: Option<&str>) -> AdSignalsConsent {
    match value.map(|text| text.trim().to_lowercase()).as_deref() {
        Some("granted") => AdSignalsConsent::Granted,
        Some("denied") => AdSignalsConsent::Denied,
        _ => AdSignalsConsent::Unknown,
    }
}

pub fn ad_signals_allowed(country: Option<&str>, consent: AdSignalsConsent) -> bool {
    if consent == AdSignalsConsent::Denied {
        return false;
    }
    if consent == AdSignalsConsent::Granted {
        return true;
    }
    let Some(country) = country.map(str::trim).filter(|value| !value.is_empty()) else {
        return false;
    };
    let upper = country.to_uppercase();
    !AD_SIGNALS_CONSENT_COUNTRIES.contains(&upper.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consent_parsing_and_region_rule() {
        assert_eq!(read_ad_signals_consent(Some(" GRANTED ")), AdSignalsConsent::Granted);
        assert_eq!(read_ad_signals_consent(Some("denied")), AdSignalsConsent::Denied);
        assert_eq!(read_ad_signals_consent(Some("maybe")), AdSignalsConsent::Unknown);
        assert_eq!(read_ad_signals_consent(None), AdSignalsConsent::Unknown);
        assert!(!ad_signals_allowed(Some("US"), AdSignalsConsent::Denied));
        assert!(ad_signals_allowed(Some("DE"), AdSignalsConsent::Granted));
        assert!(ad_signals_allowed(Some("US"), AdSignalsConsent::Unknown));
        assert!(!ad_signals_allowed(Some("DE"), AdSignalsConsent::Unknown));
        assert!(!ad_signals_allowed(Some(" gb "), AdSignalsConsent::Unknown));
        assert!(!ad_signals_allowed(None, AdSignalsConsent::Unknown));
        assert!(!ad_signals_allowed(Some("  "), AdSignalsConsent::Unknown));
    }
}
