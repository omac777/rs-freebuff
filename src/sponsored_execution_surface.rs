//! Sponsored execution surfaces and the helpers that read them.
//! Ported from `common/src/ads/sponsored-execution-surface.ts`.

use serde_json::Value;

pub const SPONSORED_EXECUTION_SURFACES: [&str; 6] = [
    "desktop_macos",
    "desktop_linux",
    "desktop_windows",
    "cli_macos",
    "cli_linux",
    "cli_wsl",
];

/// Whether a value is one of the local execution surfaces.
pub fn is_sponsored_execution_surface(value: Option<&str>) -> bool {
    value.is_some_and(|v| SPONSORED_EXECUTION_SURFACES.contains(&v))
}

/// Where a Freebuff Web sponsored run executes; server-assigned only.
pub const SPONSORED_CLOUD_EXECUTION_SURFACE: &str = "cloud_linux";

/// The client a browser-workspace run's Accept is recorded under.
pub const SPONSORED_CLOUD_EXECUTION_CLIENT: &str = "web";

/// Whether a recorded execution surface is one this codebase knows.
pub fn is_sponsored_run_execution_surface(value: Option<&str>) -> bool {
    value == Some(SPONSORED_CLOUD_EXECUTION_SURFACE) || is_sponsored_execution_surface(value)
}

pub const SPONSORED_DESKTOP_EXECUTION_SURFACES: [&str; 3] =
    ["desktop_macos", "desktop_linux", "desktop_windows"];

pub const SPONSORED_CLI_EXECUTION_SURFACES: [&str; 3] = ["cli_macos", "cli_linux", "cli_wsl"];

/// Whether a recorded or reported execution surface is one of the CLI's.
pub fn is_sponsored_cli_execution_surface(surface: Option<&str>) -> bool {
    surface.is_some_and(|v| SPONSORED_CLI_EXECUTION_SURFACES.contains(&v))
}

/// The CLI execution surface a request proves it can run a paid procedure on.
pub fn sponsored_cli_execution_surface_for_request(
    reported_os: Option<&str>,
    capability: Option<&Value>,
) -> Option<&'static str> {
    let execution = capability?.get("execution")?.as_object()?;
    if execution.get("status").and_then(Value::as_str) != Some("available") {
        return None;
    }
    if execution.contains_key("reason") {
        return None;
    }
    let surface = execution.get("surface").and_then(Value::as_str)?;
    match reported_os {
        Some("macos") => (surface == "cli_macos").then_some("cli_macos"),
        Some("linux") => match surface {
            "cli_linux" => Some("cli_linux"),
            "cli_wsl" => Some("cli_wsl"),
            _ => None,
        },
        _ => None,
    }
}

/// The Desktop execution surface of the OS a Desktop process runs on.
pub fn sponsored_desktop_execution_surface_for_platform(
    platform: &str,
) -> Option<&'static str> {
    match platform {
        "darwin" => Some("desktop_macos"),
        "linux" => Some("desktop_linux"),
        "win32" => Some("desktop_windows"),
        _ => None,
    }
}

pub const SUPABASE_FOUNDATION_MODES: [&str; 5] = [
    "foundation-mac",
    "foundation-desktop",
    "foundation-backend-desktop",
    "foundation-local",
    "foundation-all",
];

pub fn supabase_foundation_mode(raw: Option<&str>) -> Option<&'static str> {
    let raw = raw?;
    SUPABASE_FOUNDATION_MODES
        .iter()
        .copied()
        .find(|mode| *mode == raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cloud_surface_is_not_a_local_surface() {
        assert!(!is_sponsored_execution_surface(Some("cloud_linux")));
        assert!(is_sponsored_run_execution_surface(Some("cloud_linux")));
    }

    #[test]
    fn cli_surface_needs_matching_os_and_no_reason() {
        let ok = json!({"execution": {"surface": "cli_wsl", "status": "available"}});
        assert_eq!(
            sponsored_cli_execution_surface_for_request(Some("linux"), Some(&ok)),
            Some("cli_wsl")
        );
        let reason = json!({"execution": {"surface": "cli_linux", "status": "available", "reason": null}});
        assert_eq!(
            sponsored_cli_execution_surface_for_request(Some("linux"), Some(&reason)),
            None
        );
    }
}
