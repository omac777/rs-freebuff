//! Package version parsing and comparison ported from `launcher.js`, using
//! the `semver` crate for the rules.

pub use semver::Version;

pub fn parse_version(version: &str) -> Option<Version> {
    Version::parse(version).ok()
}

/// Compare two versions. Returns -1, 0, or 1.
///
/// Malformed cached versions sort as stale: an invalid first version is
/// treated as older, and an invalid second version is treated as newer.
pub fn compare_versions(left: &str, right: &str) -> i8 {
    use std::cmp::Ordering;

    let Some(left) = parse_version(left) else {
        return -1;
    };
    let Some(right) = parse_version(right) else {
        return 1;
    };

    match left.cmp(&right) {
        Ordering::Less => -1,
        Ordering::Equal => 0,
        Ordering::Greater => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_release_version() {
        let version = parse_version("1.2.3").expect("valid version");
        assert_eq!((version.major, version.minor, version.patch), (1, 2, 3));
        assert!(version.pre.is_empty());
    }

    #[test]
    fn parses_prerelease_and_build_metadata() {
        let version = parse_version("1.2.3-rc.1+build.7").expect("valid version");
        assert_eq!(version.pre.as_str(), "rc.1");
        assert_eq!(version.build.as_str(), "build.7");
    }

    #[test]
    fn rejects_malformed_versions() {
        for value in ["", "1", "1.2", "1.2.3.4", "01.2.3", "1.2.3-", "1.2.3-01", "v1.2.3"] {
            assert!(parse_version(value).is_none(), "{value}");
        }
    }

    #[test]
    fn compares_core_numbers() {
        assert_eq!(compare_versions("1.2.3", "1.2.4"), -1);
        assert_eq!(compare_versions("1.10.0", "1.9.9"), 1);
        assert_eq!(compare_versions("2.0.0", "2.0.0"), 0);
    }

    #[test]
    fn release_sorts_after_prerelease() {
        assert_eq!(compare_versions("1.2.3-rc.1", "1.2.3"), -1);
        assert_eq!(compare_versions("1.2.3", "1.2.3-rc.1"), 1);
    }

    #[test]
    fn prerelease_identifiers_follow_semver_order() {
        assert_eq!(compare_versions("1.0.0-alpha", "1.0.0-alpha.1"), -1);
        assert_eq!(compare_versions("1.0.0-alpha.1", "1.0.0-alpha.beta"), -1);
        assert_eq!(compare_versions("1.0.0-beta.2", "1.0.0-beta.11"), -1);
        assert_eq!(compare_versions("1.0.0-rc.1", "1.0.0-beta.11"), 1);
    }

    #[test]
    fn malformed_versions_sort_as_stale() {
        assert_eq!(compare_versions("not-a-version", "1.0.0"), -1);
        assert_eq!(compare_versions("1.0.0", "not-a-version"), 1);
    }
}
