//! Per-OS rollout switches for paid agentic serving on Desktop.
//! Ported from `common/src/ads/sponsored-os-policy.ts`.

use serde_json::Value;

pub const SPONSORED_WINDOWS_ENV: &str = "FREEBUFF_SPONSORED_WINDOWS";
pub const SPONSORED_LINUX_ENV: &str = "FREEBUFF_SPONSORED_LINUX";
pub const SPONSORED_WINDOWS_SURFACE: &str = "desktop_windows";
pub const SPONSORED_LINUX_SURFACE: &str = "desktop_linux";
pub const SPONSORED_UNRECOGNISED_SWITCH_INTERVAL_MS: u64 = 10 * 60_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SponsoredSwitchedOs {
    Windows,
    Linux,
}

impl SponsoredSwitchedOs {
    pub fn from_reported_os(reported_os: Option<&str>) -> Option<Self> {
        match reported_os {
            Some("windows") => Some(Self::Windows),
            Some("linux") => Some(Self::Linux),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::Linux => "linux",
        }
    }

    pub fn env(self) -> &'static str {
        match self {
            Self::Windows => SPONSORED_WINDOWS_ENV,
            Self::Linux => SPONSORED_LINUX_ENV,
        }
    }

    pub fn surface(self) -> &'static str {
        match self {
            Self::Windows => SPONSORED_WINDOWS_SURFACE,
            Self::Linux => SPONSORED_LINUX_SURFACE,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SponsoredOsPolicy {
    pub switch: &'static str,
}

pub const SPONSORED_OS_ON: SponsoredOsPolicy = SponsoredOsPolicy { switch: "on" };

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SponsoredOsSwitchState {
    On,
    Off,
    Unrecognised,
}

/// `off` is unset, empty or exactly `off`; `on` is exactly `on`; else unknown.
pub fn sponsored_os_switch_state(raw: Option<&str>) -> SponsoredOsSwitchState {
    match raw {
        None | Some("") | Some("off") => SponsoredOsSwitchState::Off,
        Some("on") => SponsoredOsSwitchState::On,
        Some(_) => SponsoredOsSwitchState::Unrecognised,
    }
}

pub fn read_sponsored_os_policy(
    os: SponsoredSwitchedOs,
    env: &dyn Fn(&str) -> Option<String>,
    mut on_unrecognised: Option<&mut dyn FnMut(&str)>,
) -> Option<SponsoredOsPolicy> {
    let raw = env(os.env());
    let state = sponsored_os_switch_state(raw.as_deref());
    if state == SponsoredOsSwitchState::Unrecognised
        && let Some(value) = raw.as_deref()
        && let Some(report) = on_unrecognised.as_mut()
    {
        report(value);
    }
    (state == SponsoredOsSwitchState::On).then_some(SPONSORED_OS_ON)
}

fn json_quoted_truncated(value: &str) -> String {
    let truncated: String = value.chars().take(32).collect();
    serde_json::to_string(&truncated).unwrap_or_else(|_| "\"\"".to_string())
}

/// Reports an unrecognised value once per value per interval.
pub fn throttled_unrecognised_switch_reporter(
    mut report: impl FnMut(&str),
    interval_ms: u64,
    mut now: impl FnMut() -> u64,
) -> impl FnMut(&str) {
    let mut last: Option<(String, u64)> = None;
    move |value: &str| {
        let at = now();
        if let Some((last_value, last_at)) = &last
            && last_value == value
            && at.saturating_sub(*last_at) < interval_ms
        {
            return;
        }
        last = Some((value.to_string(), at));
        report(&json_quoted_truncated(value));
    }
}

pub fn sponsored_switched_os(reported_os: Option<&str>) -> Option<SponsoredSwitchedOs> {
    SponsoredSwitchedOs::from_reported_os(reported_os)
}

pub fn sponsored_switched_os_for_surface(surface: Option<&str>) -> Option<SponsoredSwitchedOs> {
    match surface {
        Some(SPONSORED_WINDOWS_SURFACE) => Some(SponsoredSwitchedOs::Windows),
        Some(SPONSORED_LINUX_SURFACE) => Some(SponsoredSwitchedOs::Linux),
        _ => None,
    }
}

/// A v2 capability whose execution names this OS's surface and is available.
pub fn sponsored_os_execution_capable(
    os: SponsoredSwitchedOs,
    capability: Option<&Value>,
) -> bool {
    let Some(execution) = capability
        .and_then(|value| value.get("execution"))
        .and_then(Value::as_object)
    else {
        return false;
    };
    execution.get("surface").and_then(Value::as_str) == Some(os.surface())
        && execution.get("status").and_then(Value::as_str) == Some("available")
        && !execution.contains_key("reason")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_states_accept_only_exact_on() {
        assert_eq!(sponsored_os_switch_state(Some("on")), SponsoredOsSwitchState::On);
        assert_eq!(sponsored_os_switch_state(Some("off")), SponsoredOsSwitchState::Off);
        assert_eq!(sponsored_os_switch_state(None), SponsoredOsSwitchState::Off);
        assert_eq!(
            sponsored_os_switch_state(Some("ON")),
            SponsoredOsSwitchState::Unrecognised
        );
    }

    #[test]
    fn capability_requires_matching_surface_without_reason() {
        let ok = serde_json::json!({
            "execution": {"surface": "desktop_linux", "status": "available"}
        });
        assert!(sponsored_os_execution_capable(
            SponsoredSwitchedOs::Linux,
            Some(&ok)
        ));
        let failed = serde_json::json!({
            "execution": {"surface": "desktop_linux", "status": "available", "reason": null}
        });
        assert!(!sponsored_os_execution_capable(
            SponsoredSwitchedOs::Linux,
            Some(&failed)
        ));
    }
}
