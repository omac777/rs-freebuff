//! Architecture-aware CPU feature detection.
//!
//! The optimized build of each architecture is gated on one CPU feature:
//! AVX2 on x86_64, ASIMD on aarch64, and the Vector extension on riscv64.
//! Only x86_64 ships a baseline build today; the aarch64 and riscv64 probes
//! are here so a baseline build needs only a target-map entry, not new
//! detection code.

use std::env::consts::{ARCH, OS};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CpuFeature {
    /// x86_64: Advanced Vector Extensions 2.
    Avx2,
    /// aarch64: Advanced SIMD (NEON), mandatory on ARMv8-A.
    Asimd,
    /// riscv64: the standard Vector extension (`v`).
    Vector,
    /// riscv64: the Milk-V Titan CP100 set (Zba, Zbb, Zbc, Zbs, Zicbom,
    /// Zicboz, Zicbop, Zihintpause).
    RiscvRva22,
}

impl CpuFeature {
    /// Map a launcher target arch name or a Rust arch name to its feature.
    pub fn for_arch(arch: &str) -> Option<Self> {
        match arch {
            "x64" | "x86_64" => Some(Self::Avx2),
            "arm64" | "aarch64" => Some(Self::Asimd),
            "riscv64" => Some(Self::Vector),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Avx2 => "avx2",
            Self::Asimd => "asimd",
            Self::Vector => "vector",
            Self::RiscvRva22 => "rva22u64",
        }
    }

    /// Parse the feature from Linux `/proc/cpuinfo` text.
    pub fn from_cpuinfo(self, text: &str) -> Option<bool> {
        match self {
            Self::Avx2 => parse_cpuinfo_flags_token(text, "flags", "avx2"),
            Self::Asimd => parse_cpuinfo_flags_token(text, "Features", "asimd"),
            Self::Vector => parse_riscv_cpuinfo_vector(text),
            Self::RiscvRva22 => RiscvFeatures::from_cpuinfo(text).map(|features| features.rva22_u64()),
        }
    }

    /// Probe this machine. Returns None when the platform is not Linux, the
    /// running architecture does not match, or `/proc/cpuinfo` has no answer.
    pub fn probe(self) -> Option<bool> {
        if OS != "linux" {
            return None;
        }
        let machine_feature = Self::for_arch(ARCH)?;
        let matches_machine = machine_feature == self
            || (machine_feature == Self::Vector && self == Self::RiscvRva22);
        if !matches_machine {
            return None;
        }
        let text = std::fs::read_to_string("/proc/cpuinfo").ok()?;
        self.from_cpuinfo(&text)
    }
}

/// Parse a `key : tokens` line from `/proc/cpuinfo`. Returns None when the
/// key is absent, and whether the token appears as a whole word on any line.
pub fn parse_cpuinfo_flags_token(text: &str, key: &str, token: &str) -> Option<bool> {
    let mut found_key = false;
    let mut found_token = false;

    for line in text.lines() {
        let Some(rest) = line.strip_prefix(key) else {
            continue;
        };
        let Some(value) = rest.trim_start().strip_prefix(':') else {
            continue;
        };
        found_key = true;
        if value
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .any(|candidate| candidate.eq_ignore_ascii_case(token))
        {
            found_token = true;
        }
    }

    found_key.then_some(found_token)
}

/// RISC-V extensions parsed from `/proc/cpuinfo` (`isa` and `extensions`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RiscvFeatures {
    pub vector: bool,
    pub zba: bool,
    pub zbb: bool,
    pub zbc: bool,
    pub zbs: bool,
    pub zicbom: bool,
    pub zicboz: bool,
    pub zicbop: bool,
    pub zihintpause: bool,
}

impl RiscvFeatures {
    pub fn from_cpuinfo(text: &str) -> Option<Self> {
        let mut found = false;
        let mut features = Self::default();

        for line in text.lines() {
            let Some((key, value)) = line.split_once(':') else {
                continue;
            };
            let key = key.trim();
            if key != "isa" && key != "extensions" {
                continue;
            }
            found = true;
            let lowered = value.trim().to_ascii_lowercase();
            for token in lowered.split(|c: char| c.is_whitespace() || c == '_') {
                if token.is_empty() {
                    continue;
                }
                // The base token looks like `rv64imafdcv`; its letters after
                // the `rv64`/`rv32` prefix are the standard single-letter
                // extensions.
                let base = token.strip_prefix("rv64").or_else(|| token.strip_prefix("rv32"));
                if let Some(base) = base {
                    if base.contains('v') {
                        features.vector = true;
                    }
                    if base.contains('b') {
                        // The B extension implies Zba, Zbb and Zbs (not Zbc).
                        features.zba = true;
                        features.zbb = true;
                        features.zbs = true;
                    }
                }
                match token {
                    "v" => features.vector = true,
                    "zba" => features.zba = true,
                    "zbb" => features.zbb = true,
                    "zbc" => features.zbc = true,
                    "zbs" => features.zbs = true,
                    "zicbom" => features.zicbom = true,
                    "zicboz" => features.zicboz = true,
                    "zicbop" => features.zicbop = true,
                    "zihintpause" => features.zihintpause = true,
                    _ => {}
                }
            }
        }

        found.then_some(features)
    }

    /// True when the extensions needed for the Milk-V Titan CP100 RVA22U64
    /// target are present.
    pub fn rva22_u64(&self) -> bool {
        self.zba
            && self.zbb
            && self.zbc
            && self.zbs
            && self.zicbom
            && self.zicboz
            && self.zicbop
            && self.zihintpause
    }
}

/// RISC-V `/proc/cpuinfo` has `isa : rv64imafdcv...`, where the standard
/// extensions are single letters after the base (`rv64` or `rv32`). A `v`
/// among them means the Vector extension is present.
pub fn parse_riscv_cpuinfo_vector(text: &str) -> Option<bool> {
    RiscvFeatures::from_cpuinfo(text).map(|features| features.vector)
}

pub fn probe_cpu_avx2() -> Option<bool> {
    CpuFeature::Avx2.probe()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arch_mapping_covers_the_three_targets() {
        assert_eq!(CpuFeature::for_arch("x64"), Some(CpuFeature::Avx2));
        assert_eq!(CpuFeature::for_arch("x86_64"), Some(CpuFeature::Avx2));
        assert_eq!(CpuFeature::for_arch("arm64"), Some(CpuFeature::Asimd));
        assert_eq!(CpuFeature::for_arch("aarch64"), Some(CpuFeature::Asimd));
        assert_eq!(CpuFeature::for_arch("riscv64"), Some(CpuFeature::Vector));
        assert_eq!(CpuFeature::for_arch("mips64"), None);
    }

    #[test]
    fn x86_flags_line_detects_avx2() {
        let with = "flags\t\t: fpu sse avx avx2\n";
        assert_eq!(CpuFeature::Avx2.from_cpuinfo(with), Some(true));
        let without = "flags\t\t: fpu sse avx\n";
        assert_eq!(CpuFeature::Avx2.from_cpuinfo(without), Some(false));
        assert_eq!(CpuFeature::Avx2.from_cpuinfo("no flags here\n"), None);
    }

    #[test]
    fn arm64_features_line_detects_asimd() {
        let with = "processor\t: 0\nFeatures\t: fp asimd evtstrm aes\n";
        assert_eq!(CpuFeature::Asimd.from_cpuinfo(with), Some(true));
        let without = "Features\t: fp evtstrm\n";
        assert_eq!(CpuFeature::Asimd.from_cpuinfo(without), Some(false));
        assert_eq!(CpuFeature::Asimd.from_cpuinfo(""), None);
    }

    #[test]
    fn riscv_isa_line_detects_vector() {
        let with = "processor\t: 0\nisa\t\t: rv64imafdcv_zicsr_zifencei\n";
        assert_eq!(CpuFeature::Vector.from_cpuinfo(with), Some(true));
        let without = "isa\t\t: rv64imafdc_zicsr\n";
        assert_eq!(CpuFeature::Vector.from_cpuinfo(without), Some(false));
        // A multi-letter extension containing "v" must not count as the
        // single-letter Vector extension.
        let multi = "isa\t\t: rv64imafdc_zve64d\n";
        assert_eq!(CpuFeature::Vector.from_cpuinfo(multi), Some(false));
        assert_eq!(CpuFeature::Vector.from_cpuinfo("processor : 0\n"), None);
    }

    #[test]
    fn lookalike_tokens_do_not_match() {
        assert_eq!(
            parse_cpuinfo_flags_token("flags : avx2x notavx2 avx2_extra\n", "flags", "avx2"),
            Some(false)
        );
    }

    #[test]
    fn riscv_rva22_extensions_are_detected() {
        let titan = "isa\t: rv64imafdc_zicbom_zicboz_zihintpause_zba_zbb_zbc_zbs\nextensions : zicbop\n";
        let features = RiscvFeatures::from_cpuinfo(titan).expect("riscv features");
        assert!(features.zba && features.zbb && features.zbc && features.zbs);
        assert!(features.zicbom && features.zicboz && features.zicbop && features.zihintpause);
        assert!(features.rva22_u64());
        assert_eq!(CpuFeature::RiscvRva22.from_cpuinfo(titan), Some(true));

        let bare = "isa\t: rv64imafdc\n";
        let features = RiscvFeatures::from_cpuinfo(bare).expect("riscv features");
        assert!(!features.rva22_u64());
        assert_eq!(CpuFeature::RiscvRva22.from_cpuinfo(bare), Some(false));
    }

    #[test]
    fn riscv_b_extension_implies_zba_zbb_zbs_but_not_zbc() {
        let text = "isa : rv64imafdcb_zicbom_zicboz_zicbop_zihintpause\n";
        let features = RiscvFeatures::from_cpuinfo(text).expect("riscv features");
        assert!(features.zba && features.zbb && features.zbs);
        assert!(!features.zbc);
        assert!(!features.rva22_u64());
    }
}
