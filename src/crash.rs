//! Crash classification, AVX2 evidence parsing, and the baseline fallback plan
//! ported from `launcher.js`.

use regex::Regex;
use std::sync::LazyLock;

use crate::target::{baseline_fallback_target, platform_key};

pub const STARTUP_CRASH_WINDOW_MS: u64 = 10_000;
pub const STDERR_TAIL_BYTES: usize = 8192;

static CSI_SEQUENCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\x1b\[[0-9;:?<>=]*[ -/]*[@-~]").expect("CSI pattern is valid")
});
static CONTROL_BYTES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]").expect("control pattern is valid"));
static TRAILING_WHITESPACE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s+$").expect("whitespace pattern is valid"));
static BUN_NO_AVX2_FEATURE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^Features:[^\n]*\bno_avx2\b").expect("no_avx2 pattern is valid")
});
static BUN_ILLEGAL_INSTRUCTION_PANIC: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?im)^panic(?:\([^)\n]*\))?: Illegal instruction at address 0x[0-9a-f]+")
        .expect("panic pattern is valid")
});
static BUN_CPU_LINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^CPU:([^\n]*)$").expect("CPU line pattern is valid"));
static AVX2_WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(?:^|\s)avx2(?:\s|$)").expect("avx2 pattern is valid"));

pub fn unsigned_exit_code(code: Option<i32>) -> Option<u32> {
    // Negative codes are Windows NTSTATUS values; keep their bit pattern.
    code.map(|code| code as u32)
}

pub fn is_windows_native_crash_code(platform: &str, code: Option<i32>) -> bool {
    platform == "win32"
        && matches!(
            unsigned_exit_code(code),
            Some(0xc000001d | 0xc0000005 | 0xc0000409)
        )
}

pub fn should_exit_alternate_screen(
    platform: &str,
    code: Option<i32>,
    signal: Option<&str>,
) -> bool {
    signal.is_some() || is_windows_native_crash_code(platform, code)
}

pub fn is_illegal_instruction_exit(
    platform: &str,
    code: Option<i32>,
    signal: Option<&str>,
) -> bool {
    signal == Some("SIGILL")
        || (platform == "win32" && unsigned_exit_code(code) == Some(0xc000001d))
}

/// A Windows startup death reported as STATUS_STACK_BUFFER_OVERRUN, which is
/// how a CPU without AVX2 can die when a Zig panic aborts during startup.
pub fn is_startup_cpu_feature_crash(
    platform: &str,
    code: Option<i32>,
    signal: Option<&str>,
    ms_alive: u64,
) -> bool {
    platform == "win32"
        && unsigned_exit_code(code) == Some(0xc0000409)
        && signal.is_none()
        && ms_alive < STARTUP_CRASH_WINDOW_MS
}

/// Make captured output safe to print back to the terminal: strip escape
/// sequences and control bytes, keep the words.
pub fn sanitize_for_replay(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let stripped = CSI_SEQUENCE.replace_all(&normalized, "");
    let cleaned = CONTROL_BYTES.replace_all(&stripped, "");
    TRAILING_WHITESPACE.replace(&cleaned, "").into_owned()
}

/// Bun's `CPU:` header line lists the features it detected. avx2 in that list
/// says the CPU has it, so an illegal instruction is not missing AVX2.
pub fn stderr_reports_avx2_present(stderr_tail: &str) -> bool {
    if stderr_tail.is_empty() {
        return false;
    }
    let text = sanitize_for_replay(stderr_tail);
    BUN_CPU_LINE
        .captures(&text)
        .is_some_and(|captures| captures.get(1).is_some_and(|line| AVX2_WORD.is_match(line.as_str())))
}

/// Bun's own crash report saying this CPU cannot run the optimized build.
pub fn stderr_reports_missing_cpu_feature(
    code: Option<i32>,
    signal: Option<&str>,
    stderr_tail: &str,
) -> bool {
    if stderr_tail.is_empty() || (code == Some(0) && signal.is_none()) {
        return false;
    }
    let text = sanitize_for_replay(stderr_tail);
    BUN_NO_AVX2_FEATURE.is_match(&text) || BUN_ILLEGAL_INSTRUCTION_PANIC.is_match(&text)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrashAvx2Verdict {
    pub avx2: Option<bool>,
    pub evidence: Option<&'static str>,
}

/// What the evidence says about AVX2 after a crash: Bun's own verdict that
/// AVX2 is missing wins, then the OS probe, then avx2 in Bun's `CPU:` line.
pub fn crash_avx2_verdict(
    code: Option<i32>,
    signal: Option<&str>,
    stderr_tail: &str,
    probed_avx2: Option<bool>,
    probe_evidence: &'static str,
) -> CrashAvx2Verdict {
    if !stderr_tail.is_empty()
        && !(code == Some(0) && signal.is_none())
        && BUN_NO_AVX2_FEATURE.is_match(&sanitize_for_replay(stderr_tail))
    {
        return CrashAvx2Verdict {
            avx2: Some(false),
            evidence: Some("bun-report"),
        };
    }
    if let Some(avx2) = probed_avx2 {
        return CrashAvx2Verdict {
            avx2: Some(avx2),
            evidence: Some(probe_evidence),
        };
    }
    if stderr_reports_avx2_present(stderr_tail) {
        return CrashAvx2Verdict {
            avx2: Some(true),
            evidence: Some("bun-report"),
        };
    }
    CrashAvx2Verdict {
        avx2: None,
        evidence: None,
    }
}

pub struct FallbackInput<'a> {
    pub platform: &'a str,
    pub arch: &'a str,
    pub code: Option<i32>,
    pub signal: Option<&'a str>,
    pub ms_alive: u64,
    pub stderr_tail: &'a str,
    pub probe_avx2: Option<bool>,
    pub probe_evidence: &'static str,
    /// An explicit target override is the user's decision; do not replace it.
    pub explicit_target: Option<&'a str>,
    pub current_target: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaselineFallbackPlan {
    pub target: String,
    pub cpu_has_avx2: bool,
    pub confirmed: bool,
    pub record_avx2: Option<bool>,
    pub record_evidence: Option<&'static str>,
}

/// Decide whether a crash should switch the machine to the baseline build,
/// and what CPU evidence to record for later downloads.
pub fn plan_baseline_fallback(input: &FallbackInput<'_>) -> Option<BaselineFallbackPlan> {
    let mut confirmed = is_illegal_instruction_exit(input.platform, input.code, input.signal)
        || stderr_reports_missing_cpu_feature(input.code, input.signal, input.stderr_tail);
    if !confirmed
        && !is_startup_cpu_feature_crash(
            input.platform,
            input.code,
            input.signal,
            input.ms_alive,
        )
    {
        return None;
    }

    let fallback_target =
        baseline_fallback_target(&platform_key(input.platform, input.arch))?;
    if input.explicit_target.is_some() || input.current_target == fallback_target {
        return None;
    }

    let verdict = crash_avx2_verdict(
        input.code,
        input.signal,
        input.stderr_tail,
        input.probe_avx2,
        input.probe_evidence,
    );

    let (record_avx2, record_evidence, cpu_has_avx2) = if verdict.avx2 == Some(true) {
        confirmed = false;
        (Some(true), verdict.evidence, true)
    } else if verdict.avx2 == Some(false) {
        confirmed = true;
        (Some(false), verdict.evidence, false)
    } else if confirmed {
        (Some(false), Some("crash"), false)
    } else {
        (None, None, false)
    };

    Some(BaselineFallbackPlan {
        target: fallback_target.to_string(),
        cpu_has_avx2,
        confirmed,
        record_avx2,
        record_evidence,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input<'a>(platform: &'a str, arch: &'a str) -> FallbackInput<'a> {
        FallbackInput {
            platform,
            arch,
            code: None,
            signal: Some("SIGILL"),
            ms_alive: 100,
            stderr_tail: "",
            probe_avx2: None,
            probe_evidence: "cpuinfo",
            explicit_target: None,
            current_target: "linux-x64",
        }
    }

    #[test]
    fn illegal_instruction_signal_is_detected() {
        assert!(is_illegal_instruction_exit("linux", None, Some("SIGILL")));
        assert!(is_illegal_instruction_exit("win32", Some(0xc000001du32 as i32), None));
        assert!(!is_illegal_instruction_exit("linux", Some(1), None));
    }

    #[test]
    fn windows_abort_within_startup_window_is_startup_crash() {
        assert!(is_startup_cpu_feature_crash(
            "win32",
            Some(0xc0000409u32 as i32),
            None,
            5_000
        ));
        assert!(!is_startup_cpu_feature_crash(
            "win32",
            Some(0xc0000409u32 as i32),
            None,
            20_000
        ));
        assert!(!is_startup_cpu_feature_crash(
            "linux",
            Some(0xc0000409u32 as i32),
            None,
            5_000
        ));
    }

    #[test]
    fn alternate_screen_exit_follows_signal_or_windows_crash() {
        assert!(should_exit_alternate_screen("linux", Some(0), Some("SIGTERM")));
        assert!(should_exit_alternate_screen("win32", Some(0xc0000005u32 as i32), None));
        assert!(!should_exit_alternate_screen("linux", Some(0), None));
    }

    #[test]
    fn sanitize_strips_escape_sequences_and_control_bytes() {
        let raw = "\x1b[?1049hhello\x1b[0m\r\nworld\x07   \n";
        assert_eq!(sanitize_for_replay(raw), "hello\nworld\n");
    }

    #[test]
    fn bun_stderr_missing_avx2_is_detected() {
        let stderr = "CPU: sse42 avx\nFeatures: no_avx2\n";
        assert!(stderr_reports_missing_cpu_feature(Some(3), None, stderr));
        assert!(!stderr_reports_missing_cpu_feature(Some(0), None, stderr));
        assert!(!stderr_reports_missing_cpu_feature(Some(3), None, ""));
    }

    #[test]
    fn bun_illegal_instruction_panic_is_detected() {
        let stderr = "panic: Illegal instruction at address 0x7FF61902F82C\n";
        assert!(stderr_reports_missing_cpu_feature(Some(3), None, stderr));
    }

    #[test]
    fn bun_cpu_line_reports_avx2_present() {
        assert!(stderr_reports_avx2_present("CPU: sse42 popcnt avx avx2\n"));
        assert!(!stderr_reports_avx2_present("CPU: sse42 popcnt avx\n"));
        assert!(!stderr_reports_avx2_present("no cpu line\n"));
    }

    #[test]
    fn crash_verdict_prefers_bun_report_then_probe_then_cpu_line() {
        let missing = "Features: no_avx2\n";
        let verdict = crash_avx2_verdict(Some(3), None, missing, Some(true), "cpuinfo");
        assert_eq!(verdict.avx2, Some(false));
        assert_eq!(verdict.evidence, Some("bun-report"));

        let verdict = crash_avx2_verdict(Some(1), Some("SIGILL"), "", Some(true), "cpuinfo");
        assert_eq!(verdict.avx2, Some(true));
        assert_eq!(verdict.evidence, Some("cpuinfo"));

        let verdict = crash_avx2_verdict(
            Some(1),
            Some("SIGILL"),
            "CPU: sse42 avx avx2\n",
            None,
            "cpuinfo",
        );
        assert_eq!(verdict.avx2, Some(true));
        assert_eq!(verdict.evidence, Some("bun-report"));

        let verdict = crash_avx2_verdict(Some(1), Some("SIGILL"), "plain", None, "cpuinfo");
        assert_eq!(verdict.avx2, None);
    }

    #[test]
    fn sigill_plans_baseline_fallback_and_records_evidence() {
        let plan = plan_baseline_fallback(&input("linux", "x64")).expect("fallback planned");
        assert_eq!(plan.target, "linux-x64-baseline");
        assert_eq!(plan.record_avx2, Some(false));
        assert_eq!(plan.record_evidence, Some("crash"));
        assert!(!plan.cpu_has_avx2);
    }

    #[test]
    fn fallback_is_skipped_for_clean_exit_foreign_target_and_override() {
        let clean = FallbackInput {
            code: Some(0),
            signal: None,
            ..input("linux", "x64")
        };
        assert_eq!(plan_baseline_fallback(&clean), None);

        let arm = input("linux", "arm64");
        assert_eq!(plan_baseline_fallback(&arm), None);

        let override_target = FallbackInput {
            explicit_target: Some("linux-x64"),
            ..input("linux", "x64")
        };
        assert_eq!(plan_baseline_fallback(&override_target), None);

        let already_baseline = FallbackInput {
            current_target: "linux-x64-baseline",
            ..input("linux", "x64")
        };
        assert_eq!(plan_baseline_fallback(&already_baseline), None);
    }

    #[test]
    fn avx2_probe_evidence_keeps_optimized_build_for_next_update() {
        let probed = FallbackInput {
            probe_avx2: Some(true),
            ..input("linux", "x64")
        };
        let plan = plan_baseline_fallback(&probed).expect("fallback tried");
        assert_eq!(plan.target, "linux-x64-baseline");
        assert!(plan.cpu_has_avx2);
        assert!(!plan.confirmed);
        assert_eq!(plan.record_avx2, Some(true));
        assert_eq!(plan.record_evidence, Some("cpuinfo"));
    }
}
