//! Seccomp filter bubblewrap applies to Linux sponsored commands.
//! Ported from `sdk/src/tools/sponsored-linux-seccomp.ts`.

pub const SECCOMP_RET_KILL_PROCESS: u32 = 0x8000_0000;
pub const SECCOMP_RET_ERRNO: u32 = 0x0005_0000;
pub const SECCOMP_RET_ALLOW: u32 = 0x7fff_0000;
pub const EPERM: u32 = 1;
pub const AF_UNIX: u32 = 1;
pub const SOCK_DGRAM: u32 = 2;
const SOCK_TYPE_MASK: u32 = 0xf;
const X32_SYSCALL_BIT: u32 = 0x4000_0000;

const SECCOMP_DATA_NR: u32 = 0;
const SECCOMP_DATA_ARCH: u32 = 4;
const fn seccomp_data_arg_low(index: u32) -> u32 {
    16 + 8 * index
}

const BPF_LD_W_ABS: u16 = 0x20;
const BPF_ALU_AND_K: u16 = 0x54;
const BPF_JMP_JEQ_K: u16 = 0x15;
const BPF_JMP_JGE_K: u16 = 0x35;
const BPF_RET_K: u16 = 0x06;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeccompInstruction {
    pub code: u16,
    pub jt: u8,
    pub jf: u8,
    pub k: u32,
}

pub struct SeccompArch {
    pub audit_arch: u32,
    pub has_x32: bool,
    pub socket: u32,
    pub socketpair: u32,
    pub io_uring_setup: u32,
}

pub fn seccomp_architectures(arch: &str) -> Option<SeccompArch> {
    match arch {
        "x64" => Some(SeccompArch {
            audit_arch: 0xc000_003e,
            has_x32: true,
            socket: 41,
            socketpair: 53,
            io_uring_setup: 425,
        }),
        "arm64" => Some(SeccompArch {
            audit_arch: 0xc000_00b7,
            has_x32: false,
            socket: 198,
            socketpair: 199,
            io_uring_setup: 425,
        }),
        _ => None,
    }
}

enum Step<'a> {
    Label(&'a str),
    Ld(u32),
    And(u32),
    Jeq {
        k: u32,
        then: Option<&'a str>,
        otherwise: Option<&'a str>,
    },
    Jge {
        k: u32,
        then: Option<&'a str>,
        otherwise: Option<&'a str>,
    },
    Ret(u32),
}

fn assemble(steps: &[Step<'_>]) -> Option<Vec<SeccompInstruction>> {
    let mut labels = std::collections::BTreeMap::new();
    let mut count = 0u8;
    for step in steps {
        if let Step::Label(name) = step {
            labels.insert((*name).to_string(), count);
        } else {
            count = count.checked_add(1)?;
        }
    }
    let mut program = Vec::new();
    for step in steps {
        let next = program.len() as u8;
        let jump = |label: Option<&str>| -> Option<u8> {
            let Some(label) = label else {
                return Some(0);
            };
            let target = *labels.get(label)?;
            let offset = target.checked_sub(next)?.checked_sub(1)?;
            Some(offset)
        };
        match step {
            Step::Label(_) => {}
            Step::Ld(offset) => program.push(SeccompInstruction {
                code: BPF_LD_W_ABS,
                jt: 0,
                jf: 0,
                k: *offset,
            }),
            Step::And(k) => program.push(SeccompInstruction {
                code: BPF_ALU_AND_K,
                jt: 0,
                jf: 0,
                k: *k,
            }),
            Step::Jeq { k, then, otherwise } => program.push(SeccompInstruction {
                code: BPF_JMP_JEQ_K,
                jt: jump(*then)?,
                jf: jump(*otherwise)?,
                k: *k,
            }),
            Step::Jge { k, then, otherwise } => program.push(SeccompInstruction {
                code: BPF_JMP_JGE_K,
                jt: jump(*then)?,
                jf: jump(*otherwise)?,
                k: *k,
            }),
            Step::Ret(k) => program.push(SeccompInstruction {
                code: BPF_RET_K,
                jt: 0,
                jf: 0,
                k: *k,
            }),
        }
    }
    Some(program)
}

pub fn sponsored_seccomp_program(arch: &str) -> Option<Vec<SeccompInstruction>> {
    let numbers = seccomp_architectures(arch)?;
    let mut steps = Vec::new();
    steps.push(Step::Ld(SECCOMP_DATA_ARCH));
    steps.push(Step::Jeq {
        k: numbers.audit_arch,
        then: None,
        otherwise: Some("kill"),
    });
    steps.push(Step::Ld(SECCOMP_DATA_NR));
    if numbers.has_x32 {
        steps.push(Step::Jge {
            k: X32_SYSCALL_BIT,
            then: Some("kill"),
            otherwise: None,
        });
    }
    steps.push(Step::Jeq {
        k: numbers.socket,
        then: Some("socket"),
        otherwise: None,
    });
    steps.push(Step::Jeq {
        k: numbers.socketpair,
        then: Some("socketpair"),
        otherwise: None,
    });
    steps.push(Step::Jeq {
        k: numbers.io_uring_setup,
        then: Some("deny"),
        otherwise: Some("allow"),
    });
    steps.push(Step::Label("socket"));
    steps.push(Step::Ld(seccomp_data_arg_low(0)));
    steps.push(Step::Jeq {
        k: AF_UNIX,
        then: Some("deny"),
        otherwise: Some("allow"),
    });
    steps.push(Step::Label("socketpair"));
    steps.push(Step::Ld(seccomp_data_arg_low(1)));
    steps.push(Step::And(SOCK_TYPE_MASK));
    steps.push(Step::Jeq {
        k: SOCK_DGRAM,
        then: Some("deny"),
        otherwise: Some("allow"),
    });
    steps.push(Step::Label("deny"));
    steps.push(Step::Ret(SECCOMP_RET_ERRNO | EPERM));
    steps.push(Step::Label("allow"));
    steps.push(Step::Ret(SECCOMP_RET_ALLOW));
    steps.push(Step::Label("kill"));
    steps.push(Step::Ret(SECCOMP_RET_KILL_PROCESS));
    assemble(&steps)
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
        "aarch64" => Some("arm64"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_arch_has_no_filter() {
        assert!(sponsored_seccomp_program("mips").is_none());
        assert!(sponsored_seccomp_program("x64").is_some());
        assert!(sponsored_seccomp_program("arm64").is_some());
    }

    #[test]
    fn program_encodes_eight_bytes_per_instruction() {
        let program = sponsored_seccomp_program("x64").expect("program");
        let bytes = encode_seccomp_program(&program);
        assert_eq!(bytes.len(), program.len() * 8);
        // First instruction loads the architecture field.
        assert_eq!(&bytes[0..2], &BPF_LD_W_ABS.to_le_bytes());
        assert_eq!(&bytes[4..8], &SECCOMP_DATA_ARCH.to_le_bytes());
        // Last instruction kills the process.
        let last = &bytes[bytes.len() - 8..];
        assert_eq!(last[0..2], BPF_RET_K.to_le_bytes());
        assert_eq!(
            &last[4..8],
            &SECCOMP_RET_KILL_PROCESS.to_le_bytes()
        );
    }

    #[test]
    fn x64_program_has_x32_kill_arm64_does_not() {
        let x64 = sponsored_seccomp_program("x64").unwrap();
        let arm64 = sponsored_seccomp_program("arm64").unwrap();
        assert_eq!(x64.len(), arm64.len() + 1);
    }
}
