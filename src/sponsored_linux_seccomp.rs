//! Seccomp filter bubblewrap applies to Linux sponsored commands.
//! Ported from `sdk/src/tools/sponsored-linux-seccomp.ts`.
//!
//! The filter is built with the pure-Rust `uu-linux-kernel-seccomp` crate.
//! It emits an x86_64-only policy that kills `x32` syscalls, kills non-x86_64
//! architectures, denies `socket(AF_UNIX, ...)`, `socketpair(..., SOCK_DGRAM,
//! ...)` and `io_uring_setup` with `EPERM`, and allows everything else.

pub const EPERM: u32 = 1;
pub const AF_UNIX: u32 = 1;
pub const SOCK_DGRAM: u32 = 2;
const SOCK_TYPE_MASK: u32 = 0xf;

pub type SeccompInstruction = libc::sock_filter;

/// Return the BPF program for a supported architecture key ("x64").
///
/// The current pure-Rust builder supports x86_64 only. Other architectures
/// return `None`, so the containment probe stays unavailable there.
pub fn sponsored_seccomp_program(arch: &str) -> Option<Vec<SeccompInstruction>> {
    match arch {
        "x64" => build_x64_program(),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
fn build_x64_program() -> Option<Vec<SeccompInstruction>> {
    use uu_linux_kernel_seccomp::rust::{ACTION, ArgCmp, Cmp, Policy};

    let action = ACTION::Errno(EPERM as u16);
    let policy = Policy::denylist()
        .deny_args(
            "socket",
            &[ArgCmp {
                arg: 0,
                op: Cmp::Eq(u64::from(AF_UNIX)),
            }],
            action,
        )
        .ok()?
        .deny_args(
            "socketpair",
            &[ArgCmp {
                arg: 1,
                op: Cmp::MaskedEq {
                    mask: u64::from(SOCK_TYPE_MASK),
                    val: u64::from(SOCK_DGRAM),
                },
            }],
            action,
        )
        .ok()?
        .deny("io_uring_setup", action)
        .ok()?;
    policy.compile().ok()
}

#[cfg(not(target_os = "linux"))]
fn build_x64_program() -> Option<Vec<SeccompInstruction>> {
    None
}

pub fn encode_seccomp_program(program: &[SeccompInstruction]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(program.len() * 8);
    for instruction in program {
        bytes.extend_from_slice(&instruction.code.to_le_bytes());
        bytes.push(instruction.jt);
        bytes.push(instruction.jf);
        bytes.extend_from_slice(&instruction.k.to_le_bytes());
    }
    bytes
}

pub fn sponsored_seccomp_filter(arch: &str) -> Option<Vec<u8>> {
    let program = sponsored_seccomp_program(arch)?;
    Some(encode_seccomp_program(&program))
}

/// Map a Rust `std::env::consts::ARCH` value to the filter's architecture key.
pub fn arch_key() -> Option<&'static str> {
    match std::env::consts::ARCH {
        "x86_64" => Some("x64"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_arch_has_no_filter() {
        assert!(sponsored_seccomp_program("mips").is_none());
        assert!(sponsored_seccomp_program("arm64").is_none());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn x64_program_encodes_eight_bytes_per_instruction() {
        let program = sponsored_seccomp_program("x64").expect("program");
        let bytes = encode_seccomp_program(&program);
        assert_eq!(bytes.len(), program.len() * 8);
        // First instruction loads the architecture field.
        assert_eq!(&bytes[0..2], &0x20u16.to_le_bytes());
        assert_eq!(&bytes[4..8], &4u32.to_le_bytes());
    }
}
