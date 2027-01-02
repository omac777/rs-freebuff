//! Whether a sponsored task can run on THIS machine, asked from the render
//! path. Ported from `cli/src/utils/sponsored-availability.ts`.
//!
//! The answer is a property of the operating system and, on Linux, of whether
//! `bwrap` is installed, so it is probed once and memoized.

use std::sync::Mutex;

use crate::sponsored_containment::sponsored_containment;
use crate::sponsored_local_execution::{
    SPONSORED_LOCAL_UNAVAILABLE_COPY, sponsored_local_availability,
    sponsored_local_unavailable_reason,
};

static CACHED: Mutex<Option<String>> = Mutex::new(None);

/// The memoized availability string, e.g. `available` or
/// `unavailable:bubblewrap-missing`.
pub fn sponsored_cli_availability() -> String {
    if let Ok(cached) = CACHED.lock()
        && let Some(value) = cached.as_ref()
    {
        return value.clone();
    }
    let value = sponsored_local_availability(&sponsored_containment(), false);
    if let Ok(mut cached) = CACHED.lock() {
        *cached = Some(value.clone());
    }
    value
}

pub fn sponsored_cli_can_run() -> bool {
    sponsored_cli_availability() == "available"
}

/// The sentence to show instead of an Accept, or `None` when there is one.
pub fn sponsored_cli_unavailable_copy() -> Option<&'static str> {
    let availability = sponsored_cli_availability();
    let reason = sponsored_local_unavailable_reason(&availability)?;
    SPONSORED_LOCAL_UNAVAILABLE_COPY
        .iter()
        .find(|(name, _)| *name == reason)
        .map(|(_, copy)| *copy)
}

/// Test-only: pin the answer, or (with `None`) forget the probe.
pub fn set_sponsored_cli_availability(value: Option<&str>) {
    if let Ok(mut cached) = CACHED.lock() {
        *cached = value.map(str::to_string);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_availability_reports_copy() {
        set_sponsored_cli_availability(Some("available"));
        assert!(sponsored_cli_can_run());
        assert!(sponsored_cli_unavailable_copy().is_none());
        set_sponsored_cli_availability(Some("unavailable:bubblewrap-missing"));
        assert!(!sponsored_cli_can_run());
        assert!(
            sponsored_cli_unavailable_copy()
                .expect("copy")
                .contains("bubblewrap")
        );
        set_sponsored_cli_availability(None);
    }
}
