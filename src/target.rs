//! Platform target selection ported from `launcher.js`.
//!
//! Target keys match the published `binaryChecksums` map, with
//! `linux-riscv64` added for the Rust rewrite.

pub const PLATFORM_TARGET_KEYS: [&str; 9] = [
    "linux-x64",
    "linux-x64-baseline",
    "linux-arm64",
    "linux-riscv64",
    "darwin-x64",
    "darwin-x64-baseline",
    "darwin-arm64",
    "win32-x64",
    "win32-x64-baseline",
];

const BASELINE_FALLBACK_TARGETS: [(&str, &str); 3] = [
    ("linux-x64", "linux-x64-baseline"),
    ("darwin-x64", "darwin-x64-baseline"),
    ("win32-x64", "win32-x64-baseline"),
];

pub fn is_known_target(target: &str) -> bool {
    PLATFORM_TARGET_KEYS.contains(&target)
}

/// Map Rust's `std::env::consts::OS` names to the Node/launcher names.
pub fn platform_from_rust_os(os: &str) -> Option<&'static str> {
    match os {
        "linux" => Some("linux"),
        "macos" => Some("darwin"),
        "windows" => Some("win32"),
        _ => None,
    }
}

/// Map Rust's `std::env::consts::ARCH` names to the Node/launcher names.
pub fn arch_from_rust_arch(arch: &str) -> Option<&'static str> {
    match arch {
        "x86_64" => Some("x64"),
        "aarch64" => Some("arm64"),
        "riscv64" => Some("riscv64"),
        _ => None,
    }
}

pub fn platform_key(platform: &str, arch: &str) -> String {
    format!("{platform}-{arch}")
}

pub fn platform_key_from_rust(os: &str, arch: &str) -> Option<String> {
    let platform = platform_from_rust_os(os)?;
    let arch = arch_from_rust_arch(arch)?;
    Some(platform_key(platform, arch))
}

pub fn binary_file_name(package_name: &str, platform: &str) -> String {
    if platform == "win32" {
        format!("{package_name}.exe")
    } else {
        package_name.to_string()
    }
}

pub fn archive_file_name(binary_name: &str, target_key: &str) -> String {
    format!("{binary_name}-{target_key}.tar.gz")
}

pub fn baseline_fallback_target(platform_key: &str) -> Option<&'static str> {
    BASELINE_FALLBACK_TARGETS
        .iter()
        .find(|(key, _)| *key == platform_key)
        .map(|(_, fallback)| *fallback)
}

/// Read a target override from the environment. Unknown values are ignored.
pub fn target_override(
    get: impl Fn(&str) -> Option<String>,
    package_name: &str,
) -> Option<String> {
    let package_env = format!("{}_BINARY_TARGET", package_name.to_ascii_uppercase());
    let env_names = [
        package_env.as_str(),
        "CODEBUFF_BINARY_TARGET",
        "CLI_BINARY_TARGET",
    ];

    env_names.into_iter().find_map(|name| {
        get(name).filter(|value| is_known_target(value))
    })
}

/// Pick the default target for this machine.
pub fn default_target_key(
    platform: &str,
    arch: &str,
    get_env: impl Fn(&str) -> Option<String>,
    package_name: &str,
    has_avx2: bool,
) -> String {
    if let Some(override_target) = target_override(get_env, package_name) {
        return override_target;
    }

    let key = platform_key(platform, arch);
    if !has_avx2
        && let Some(fallback) = baseline_fallback_target(&key)
    {
        return fallback.to_string();
    }
    key
}

/// `/proc/cpuinfo` answers for the kernel's view of the CPU: true or false
/// from its `flags` lines, None when it has none to read.
pub fn parse_cpuinfo_avx2(text: &str) -> Option<bool> {
    let mut found_flags = false;
    let mut has_avx2 = false;

    for line in text.lines() {
        let Some(rest) = line.strip_prefix("flags") else {
            continue;
        };
        let Some(flags) = rest.trim_start().strip_prefix(':') else {
            continue;
        };
        found_flags = true;
        if flags
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .any(|token| token == "avx2")
        {
            has_avx2 = true;
        }
    }

    found_flags.then_some(has_avx2)
}

/// `sysctl -n hw.optional.avx2_0` prints 1 or 0 on an Intel Mac.
pub fn parse_sysctl_avx2(output: &str) -> Option<bool> {
    match output.trim() {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_keys_cover_the_targets() {
        assert_eq!(PLATFORM_TARGET_KEYS.len(), 9);
        assert!(is_known_target("linux-riscv64"));
        assert!(!is_known_target("linux-mips"));
    }

    #[test]
    fn rust_names_map_to_launcher_names() {
        assert_eq!(
            platform_key_from_rust("linux", "x86_64").as_deref(),
            Some("linux-x64")
        );
        assert_eq!(
            platform_key_from_rust("linux", "aarch64").as_deref(),
            Some("linux-arm64")
        );
        assert_eq!(
            platform_key_from_rust("linux", "riscv64").as_deref(),
            Some("linux-riscv64")
        );
        assert_eq!(
            platform_key_from_rust("macos", "aarch64").as_deref(),
            Some("darwin-arm64")
        );
        assert_eq!(
            platform_key_from_rust("windows", "x86_64").as_deref(),
            Some("win32-x64")
        );
        assert_eq!(platform_key_from_rust("linux", "sparc64"), None);
    }

    #[test]
    fn binary_name_has_exe_suffix_on_windows() {
        assert_eq!(binary_file_name("freebuff", "linux"), "freebuff");
        assert_eq!(binary_file_name("freebuff", "win32"), "freebuff.exe");
    }

    #[test]
    fn archive_name_includes_target() {
        assert_eq!(
            archive_file_name("freebuff", "linux-riscv64"),
            "freebuff-linux-riscv64.tar.gz"
        );
    }

    #[test]
    fn baseline_fallback_exists_only_for_x64_targets() {
        assert_eq!(
            baseline_fallback_target("linux-x64"),
            Some("linux-x64-baseline")
        );
        assert_eq!(
            baseline_fallback_target("darwin-x64"),
            Some("darwin-x64-baseline")
        );
        assert_eq!(
            baseline_fallback_target("win32-x64"),
            Some("win32-x64-baseline")
        );
        assert_eq!(baseline_fallback_target("linux-arm64"), None);
        assert_eq!(baseline_fallback_target("linux-riscv64"), None);
    }

    #[test]
    fn target_override_uses_first_known_variable() {
        let env = |name: &str| match name {
            "FREEBUFF_BINARY_TARGET" => Some("darwin-arm64".to_string()),
            "CODEBUFF_BINARY_TARGET" => Some("linux-x64".to_string()),
            _ => None,
        };
        assert_eq!(
            target_override(env, "freebuff").as_deref(),
            Some("darwin-arm64")
        );
    }

    #[test]
    fn target_override_ignores_unknown_target() {
        let env = |name: &str| match name {
            "CLI_BINARY_TARGET" => Some("linux-mips".to_string()),
            _ => None,
        };
        assert_eq!(target_override(env, "freebuff"), None);
    }

    #[test]
    fn default_target_is_platform_key_with_avx2() {
        let env = |_name: &str| None;
        assert_eq!(
            default_target_key("linux", "x64", env, "freebuff", true),
            "linux-x64"
        );
    }

    #[test]
    fn default_target_uses_baseline_without_avx2() {
        let env = |_name: &str| None;
        assert_eq!(
            default_target_key("linux", "x64", env, "freebuff", false),
            "linux-x64-baseline"
        );
        assert_eq!(
            default_target_key("linux", "riscv64", env, "freebuff", false),
            "linux-riscv64"
        );
    }

    #[test]
    fn cpuinfo_avx2_is_detected_by_flag_token() {
        let with_avx2 = "processor\t: 0\nflags\t\t: fpu sse avx avx2\n";
        assert_eq!(parse_cpuinfo_avx2(with_avx2), Some(true));

        let without_avx2 = "processor\t: 0\nflags\t\t: fpu sse avx\n";
        assert_eq!(parse_cpuinfo_avx2(without_avx2), Some(false));

        let no_flags_line = "processor\t: 0\nmodel name\t: Test CPU\n";
        assert_eq!(parse_cpuinfo_avx2(no_flags_line), None);
    }

    #[test]
    fn cpuinfo_avx2_does_not_match_lookalike_token() {
        let text = "flags : avx2x notavx2 avx2_extra\n";
        assert_eq!(parse_cpuinfo_avx2(text), Some(false));
    }

    #[test]
    fn sysctl_avx2_parses_one_and_zero() {
        assert_eq!(parse_sysctl_avx2("1\n"), Some(true));
        assert_eq!(parse_sysctl_avx2("0\n"), Some(false));
        assert_eq!(parse_sysctl_avx2("unknown"), None);
    }
}
