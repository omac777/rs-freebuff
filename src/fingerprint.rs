//! Hardware-derived CLI fingerprint with legacy fallback.
//!
//! Port of `cli/src/utils/fingerprint.ts`, using native system files instead
//! of optional Node packages.

use std::collections::BTreeMap;
use std::fs;
use std::process::Command;
use std::sync::OnceLock;

use base64::Engine;
use serde_json::json;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FingerprintType {
    EnhancedCli,
    Legacy,
    Unknown,
}

pub fn get_fingerprint_type(fingerprint_id: &str) -> FingerprintType {
    if fingerprint_id.starts_with("enhanced-") {
        FingerprintType::EnhancedCli
    } else if fingerprint_id.starts_with("codebuff-cli-")
        || fingerprint_id.starts_with("legacy-")
    {
        FingerprintType::Legacy
    } else {
        FingerprintType::Unknown
    }
}

fn random_bytes(count: usize) -> Vec<u8> {
    let mut bytes = vec![0u8; count];
    if let Ok(data) = fs::read("/dev/urandom")
        && data.len() >= count
    {
        bytes.copy_from_slice(&data[..count]);
        return bytes;
    }
    let seed = format!(
        "{}:{}:{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0),
        uuid::Uuid::new_v4()
    );
    let digest = Sha256::digest(seed.as_bytes());
    bytes.copy_from_slice(&digest[..count]);
    bytes
}

fn base64_url(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

pub fn generate_fingerprint_id_sync() -> String {
    let random = base64_url(&random_bytes(6));
    format!("codebuff-cli-{}", &random[..random.len().min(8)])
}

fn read_machine_id() -> Option<String> {
    let mut candidates: Vec<String> = Vec::new();
    if cfg!(target_os = "linux") {
        for path in ["/etc/machine-id", "/var/lib/dbus/machine-id"] {
            if let Ok(value) = fs::read_to_string(path) {
                candidates.push(value.trim().to_string());
            }
        }
    }
    if cfg!(target_os = "macos")
        && let Ok(output) = Command::new("ioreg")
            .args(["-rd1", "-c", "IOPlatformExpertDevice"])
            .output()
    {
        let text = String::from_utf8_lossy(&output.stdout);
        for line in text.lines() {
            if line.contains("IOPlatformUUID")
                && let Some(start) = line.find('"')
            {
                let rest = &line[start + 1..];
                if let Some(end) = rest.find('"') {
                    candidates.push(rest[..end].to_string());
                }
            }
        }
    }
    candidates
        .into_iter()
        .find(|id| !id.is_empty() && id != "unknown" && id.len() >= 8)
}

fn read_cpu_info() -> (String, String, usize) {
    let mut brand = String::new();
    if let Ok(text) = fs::read_to_string("/proc/cpuinfo") {
        for line in text.lines() {
            if line.starts_with("model name") {
                if let Some((_, value)) = line.split_once(':') {
                    brand = value.trim().to_string();
                }
                break;
            }
        }
    }
    let cores = std::thread::available_parallelism()
        .map(|count| count.get())
        .unwrap_or(0);
    (String::new(), brand, cores)
}

fn read_os_info() -> (String, String, String, String) {
    let distro = fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|text| {
            text.lines()
                .find(|line| line.starts_with("PRETTY_NAME="))
                .map(|line| {
                    line.trim_start_matches("PRETTY_NAME=")
                        .trim_matches('"')
                        .to_string()
                })
        })
        .unwrap_or_default();
    let hostname = fs::read_to_string("/etc/hostname")
        .map(|text| text.trim().to_string())
        .ok()
        .or_else(|| std::env::var("HOSTNAME").ok())
        .unwrap_or_default();
    let platform = match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    };
    (platform.to_string(), distro, arch.to_string(), hostname)
}

fn read_mac_addresses() -> (Vec<String>, usize) {
    let mut addresses: Vec<String> = Vec::new();
    let mut interface_count = 0usize;
    if let Ok(entries) = fs::read_dir("/sys/class/net") {
        for entry in entries.flatten() {
            interface_count += 1;
            let address_path = entry.path().join("address");
            if let Ok(address) = fs::read_to_string(address_path) {
                let address = address.trim().to_string();
                if !address.is_empty() && address != "00:00:00:00:00:00" {
                    addresses.push(address);
                }
            }
        }
    }
    addresses.sort();
    (addresses, interface_count)
}

fn calculate_enhanced_fingerprint() -> Option<String> {
    let machine_id = read_machine_id()?;
    let (manufacturer, brand, cores) = read_cpu_info();
    let (platform, distro, arch, hostname) = read_os_info();
    let (mac_addresses, interface_count) = read_mac_addresses();
    let shell = std::env::var("SHELL").unwrap_or_default();
    let info = json!({
        "system": { "manufacturer": manufacturer, "model": "", "serial": "", "uuid": "" },
        "cpu": { "manufacturer": "", "brand": brand, "cores": cores, "physicalCores": 0 },
        "os": { "platform": platform, "distro": distro, "arch": arch, "hostname": hostname },
        "runtime": {
            "nodeVersion": "",
            "platform": platform,
            "arch": arch,
            "shell": shell,
            "cpuCount": cores,
        },
        "network": {
            "macAddresses": mac_addresses,
            "interfaceCount": interface_count,
        },
        "machineId": machine_id,
        "fingerprintVersion": "2.0",
    });
    let text = serde_json::to_string(&info).ok()?;
    let digest = Sha256::digest(text.as_bytes());
    Some(format!("enhanced-{}", base64_url(&digest)))
}

/// Compute the process-wide fingerprint on first call and cache it.
pub fn get_fingerprint_id() -> String {
    static FINGERPRINT: OnceLock<String> = OnceLock::new();
    FINGERPRINT
        .get_or_init(|| calculate_enhanced_fingerprint().unwrap_or_else(generate_fingerprint_id_sync))
        .clone()
}

pub fn calculate_fingerprint() -> String {
    calculate_enhanced_fingerprint().unwrap_or_else(generate_fingerprint_id_sync)
}

pub fn reset_fingerprint_cache_for_tests() {
    // The `OnceLock` cannot be cleared; tests should call `calculate_fingerprint`.
}

/// Probe CPU detail readability; returns false when the reader fails.
pub fn can_read_cpu_details(mut read_cpus: impl FnMut() -> Option<Vec<String>>) -> bool {
    read_cpus().is_some()
}

pub fn safe_cpu_count(env: &BTreeMap<String, String>) -> usize {
    let _ = env;
    std::thread::available_parallelism()
        .map(|count| count.get())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifies_fingerprint_types() {
        assert_eq!(
            get_fingerprint_type("enhanced-abc"),
            FingerprintType::EnhancedCli
        );
        assert_eq!(
            get_fingerprint_type("codebuff-cli-abcd1234"),
            FingerprintType::Legacy
        );
        assert_eq!(get_fingerprint_type("other"), FingerprintType::Unknown);
        let legacy = generate_fingerprint_id_sync();
        assert!(legacy.starts_with("codebuff-cli-"));
        assert!(legacy.len() <= 22);
        assert!(can_read_cpu_details(|| Some(vec!["cpu".into()])));
        assert!(!can_read_cpu_details(|| None));
    }
}
