//! Platform target selection ported from `launcher.js`.
//!
//! Target keys match the published `binaryChecksums` map, with
//! `linux-riscv64` added for the Rust rewrite.

use std::path::Path;

use crate::cpu_record::{
    clear_cpu_feature_record, read_cpu_feature_record, write_cpu_feature_record,
};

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

/// Decide whether an installed target may run on this machine.
pub fn is_target_allowed_for_machine(
    platform: &str,
    arch: &str,
    get_env: impl Fn(&str) -> Option<String>,
    package_name: &str,
    has_avx2: bool,
    target: &str,
) -> bool {
    if let Some(override_target) = target_override(get_env, package_name) {
        return target == override_target;
    }
    let key = platform_key(platform, arch);
    let default_target = default_target_key(platform, arch, |_| None, package_name, has_avx2);
    target == default_target || baseline_fallback_target(&key) == Some(target)
}

/// Pick the target for the next download, honoring an installed target when it
/// is still allowed on this machine.
pub fn download_target_key(
    platform: &str,
    arch: &str,
    get_env: impl Fn(&str) -> Option<String>,
    package_name: &str,
    has_avx2: bool,
    metadata_target: Option<&str>,
) -> String {
    if let Some(override_target) = target_override(&get_env, package_name) {
        return override_target;
    }
    let key = platform_key(platform, arch);
    let fallback = baseline_fallback_target(&key);
    if let Some(target) = metadata_target
        && is_target_allowed_for_machine(
            platform,
            arch,
            &get_env,
            package_name,
            has_avx2,
            target,
        )
    {
        // An installed baseline keeps running, but with evidence that the CPU
        // has AVX2 the next download goes back to the optimized build.
        if Some(target) == fallback && has_avx2 {
            return default_target_key(platform, arch, &get_env, package_name, has_avx2);
        }
        return target.to_string();
    }
    default_target_key(platform, arch, &get_env, package_name, has_avx2)
}

/// Detect AVX2 support. Non-x64 machines are assumed to have it, and because
/// Linux can ask the kernel the read is cheap enough not to cache.
pub fn detect_machine_has_avx2(
    platform: &str,
    arch: &str,
    probe: impl FnOnce() -> Option<bool>,
) -> bool {
    if arch != "x64" {
        return true;
    }
    if platform == "linux" {
        return probe().unwrap_or(true);
    }
    true
}

/// Detect AVX2 support, honoring a persisted CPU record. A record without
/// evidence comes from an older launcher and is re-checked once against the
/// OS probe. Linux probes `/proc/cpuinfo`; other platforms assume AVX2 and
/// rely on the crash fallback to correct them.
pub fn detect_machine_has_avx2_with_record(
    config_dir: &Path,
    platform: &str,
    arch: &str,
    probe: impl Fn() -> Option<bool>,
) -> bool {
    if arch != "x64" {
        return true;
    }

    let probe_evidence = match platform {
        "linux" => "cpuinfo",
        "darwin" => "sysctl",
        _ => "probe",
    };

    if let Some(record) = read_cpu_feature_record(config_dir) {
        if record.avx2 || record.evidence.is_some() {
            return record.avx2;
        }
        let probed = probe();
        if probed != Some(true) {
            let evidence = if probed == Some(false) {
                probe_evidence
            } else {
                "crash"
            };
            let _ = write_cpu_feature_record(config_dir, false, evidence);
            return false;
        }
        let _ = clear_cpu_feature_record(config_dir);
    }

    if platform == "linux" {
        return probe().unwrap_or(true);
    }
    true
}

/// Positive evidence that this CPU runs the optimized build: a recorded
/// verdict with evidence, or the OS probe. The optimistic default does not
/// count.
pub fn known_to_have_avx2(
    config_dir: &Path,
    has_avx2: bool,
    probe: impl FnOnce() -> Option<bool>,
) -> bool {
    if !has_avx2 {
        return false;
    }
    if let Some(record) = read_cpu_feature_record(config_dir)
        && record.avx2
        && record.evidence.is_some()
    {
        return true;
    }
    probe() == Some(true)
}

/// Ask the OS whether this CPU has AVX2: true, false, or None when it cannot
/// tell. Reads `/proc/cpuinfo` on x64 Linux. This is a thin x86_64 wrapper over
/// the architecture-aware probes in `crate::cpu_feature`.
pub fn probe_cpu_avx2() -> Option<bool> {
    crate::cpu_feature::probe_cpu_avx2()
}

/// `/proc/cpuinfo` answers for the kernel's view of the CPU: true or false
/// from its `flags` lines, None when it has none to read. Kept as an x86_64
/// helper; `crate::cpu_feature` covers aarch64 and riscv64 too.
pub fn parse_cpuinfo_avx2(text: &str) -> Option<bool> {
    crate::cpu_feature::parse_cpuinfo_flags_token(text, "flags", "avx2")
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
    fn mobile_and_riscv_targets_assume_capable_without_avx2() {
        let env = |_name: &str| None;
        // aarch64 and riscv64 have no baseline artifacts, so they always get
        // the architecture's optimized target and never consult the AVX2 probe.
        assert_eq!(
            default_target_key("linux", "arm64", env, "freebuff", false),
            "linux-arm64"
        );
        assert_eq!(
            default_target_key("linux", "riscv64", env, "freebuff", false),
            "linux-riscv64"
        );
        assert!(detect_machine_has_avx2("linux", "arm64", || None));
        assert!(detect_machine_has_avx2("linux", "riscv64", || None));
    }

    #[test]
    fn machine_avx2_detection_matches_platform_rules() {
        assert!(detect_machine_has_avx2("linux", "arm64", || None));
        assert!(!detect_machine_has_avx2("linux", "x64", || Some(false)));
        assert!(detect_machine_has_avx2("linux", "x64", || Some(true)));
        assert!(detect_machine_has_avx2("linux", "x64", || None));
        assert!(detect_machine_has_avx2("darwin", "x64", || Some(false)));
    }

    #[test]
    fn allowed_targets_respect_baseline_fallback() {
        let env = |_name: &str| None;
        assert!(is_target_allowed_for_machine(
            "linux",
            "x64",
            env,
            "freebuff",
            false,
            "linux-x64-baseline"
        ));
        assert!(!is_target_allowed_for_machine(
            "linux",
            "x64",
            env,
            "freebuff",
            false,
            "linux-x64"
        ));
        assert!(is_target_allowed_for_machine(
            "linux",
            "x64",
            env,
            "freebuff",
            true,
            "linux-x64"
        ));
        assert!(!is_target_allowed_for_machine(
            "linux",
            "x64",
            env,
            "freebuff",
            true,
            "darwin-arm64"
        ));
    }

    #[test]
    fn installed_baseline_returns_to_optimized_with_avx2_evidence() {
        let env = |_name: &str| None;
        assert_eq!(
            download_target_key(
                "linux",
                "x64",
                env,
                "freebuff",
                true,
                Some("linux-x64-baseline")
            ),
            "linux-x64"
        );
        assert_eq!(
            download_target_key(
                "linux",
                "x64",
                env,
                "freebuff",
                false,
                Some("linux-x64-baseline")
            ),
            "linux-x64-baseline"
        );
        assert_eq!(
            download_target_key(
                "linux",
                "x64",
                env,
                "freebuff",
                true,
                Some("darwin-arm64")
            ),
            "linux-x64"
        );
    }

    #[test]
    fn cpu_record_overrides_probe_and_old_record_is_rechecked() {
        let dir = std::env::temp_dir().join(format!(
            "freebuff-target-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        crate::cpu_record::write_cpu_feature_record(&dir, false, "crash").expect("write record");
        assert!(!detect_machine_has_avx2_with_record(&dir, "linux", "x64", || {
            Some(true)
        }));

        crate::cpu_record::clear_cpu_feature_record(&dir).expect("clear record");
        crate::cpu_record::write_cpu_feature_record(&dir, false, "crash").expect("write record");
        // A record with evidence wins even when the probe disagrees.
        assert!(!known_to_have_avx2(&dir, true, || Some(true)));

        // Old record without evidence: probe true drops it.
        crate::cpu_record::clear_cpu_feature_record(&dir).expect("clear record");
        std::fs::write(
            crate::cpu_record::cache_path(&dir),
            r###"{"avx2":false}"###,
        )
        .expect("write old record");
        assert!(detect_machine_has_avx2_with_record(&dir, "linux", "x64", || {
            Some(true)
        }));
        assert!(crate::cpu_record::read_cpu_feature_record(&dir).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sysctl_avx2_parses_one_and_zero() {
        assert_eq!(parse_sysctl_avx2("1\n"), Some(true));
        assert_eq!(parse_sysctl_avx2("0\n"), Some(false));
        assert_eq!(parse_sysctl_avx2("unknown"), None);
    }
}
