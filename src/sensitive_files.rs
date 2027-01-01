//! Sensitive-file policy used by run configuration file filters.
//!
//! Port of `isSensitiveFile` in `cli/src/utils/create-run-config.ts`.

use crate::tools::files::is_sensitive_env_file_path;

const SENSITIVE_EXTENSIONS: [&str; 8] = [
    ".pem", ".key", ".p12", ".pfx", ".jks", ".keystore", ".crt", ".cer",
];
const SENSITIVE_BASENAMES: [&str; 12] = [
    ".htpasswd",
    ".netrc",
    "credentials",
    "credentials.json",
    "device-key.json",
    ".npmrc",
    ".yarnrc",
    ".yarnrc.yml",
    "auth.json",
    ".pypirc",
    "terraform.tfvars",
    ".terraformrc",
];
const SENSITIVE_PREFIXES: [&str; 4] = ["id_rsa", "id_ed25519", "id_dsa", "id_ecdsa"];
const SENSITIVE_SUFFIXES: [&str; 1] = ["_credentials"];
const SENSITIVE_SUBSTRINGS: [&str; 2] = ["kubeconfig", ".tfstate"];

fn basename(file_path: &str) -> &str {
    file_path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(file_path)
}

fn extension(file_path: &str) -> String {
    let name = basename(file_path);
    let Some(index) = name.rfind('.') else {
        return String::new();
    };
    if index == 0 {
        return String::new();
    }
    name[index..].to_lowercase()
}

fn matches_pattern(name_lower: &str) -> bool {
    let prefix = SENSITIVE_PREFIXES.iter().any(|prefix| {
        name_lower.starts_with(prefix) && !name_lower.ends_with(".pub")
    });
    let suffix = SENSITIVE_SUFFIXES
        .iter()
        .any(|suffix| name_lower.ends_with(suffix));
    let substring = SENSITIVE_SUBSTRINGS
        .iter()
        .any(|substring| name_lower.contains(substring));
    prefix || suffix || substring
}

/// Check if a file is sensitive and must be blocked from reading.
pub fn is_sensitive_file(file_path: &str) -> bool {
    let name_lower = basename(file_path).to_lowercase();
    let ext = extension(file_path);
    is_sensitive_env_file_path(file_path)
        || SENSITIVE_EXTENSIONS.contains(&ext.as_str())
        || SENSITIVE_BASENAMES.contains(&name_lower.as_str())
        || matches_pattern(&name_lower)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_sensitive_files() {
        assert!(is_sensitive_file(".env"));
        assert!(is_sensitive_file("certs/server.pem"));
        assert!(is_sensitive_file("/home/u/.ssh/id_ed25519"));
        assert!(is_sensitive_file("device-key.json"));
        assert!(is_sensitive_file("foo_credentials"));
        assert!(!is_sensitive_file("id_ed25519.pub"));
        assert!(!is_sensitive_file("src/main.rs"));
    }
}
