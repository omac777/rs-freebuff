//! Launcher configuration layout ported from `launcher.js`.

use std::path::{Path, PathBuf};

use crate::target::binary_file_name;

pub const DEFAULT_PACKAGE_NAME: &str = "freebuff";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub package_name: String,
    pub home_dir: PathBuf,
    pub config_dir: PathBuf,
    pub binary_name: String,
    pub binary_path: PathBuf,
    pub metadata_path: PathBuf,
    pub temp_download_dir: PathBuf,
    pub user_agent: String,
    pub request_timeout_ms: u64,
    pub download_request_timeout_ms: u64,
    pub download_max_attempts: u32,
    pub defer_updates_until_exit: bool,
}

pub fn home_dir_from_env(get: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    ["HOME", "USERPROFILE"]
        .iter()
        .find_map(|key| get(key).filter(|value| !value.is_empty()).map(PathBuf::from))
}

impl Config {
    pub fn new(
        package_name: &str,
        platform: &str,
        home_dir: &Path,
        process_id: u32,
        defer_updates_until_exit: bool,
    ) -> Self {
        let config_dir = home_dir.join(".config").join("manicode");
        let binary_name = binary_file_name(package_name, platform);
        let binary_path = config_dir.join(&binary_name);
        let metadata_path = config_dir.join(format!("{package_name}-metadata.json"));
        let temp_name = format!(".{package_name}-download-temp");
        let temp_download_dir = if defer_updates_until_exit {
            config_dir.join(format!("{temp_name}-{process_id}"))
        } else {
            config_dir.join(temp_name)
        };

        Self {
            package_name: package_name.to_string(),
            home_dir: home_dir.to_path_buf(),
            config_dir,
            binary_name,
            binary_path,
            metadata_path,
            temp_download_dir,
            user_agent: format!("{package_name}-cli"),
            request_timeout_ms: 20_000,
            download_request_timeout_ms: 120_000,
            download_max_attempts: 3,
            defer_updates_until_exit,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_config_paths_match_reference() {
        let config = Config::new("freebuff", "linux", Path::new("/home/test"), 42, false);
        assert_eq!(config.config_dir, PathBuf::from("/home/test/.config/manicode"));
        assert_eq!(config.binary_name, "freebuff");
        assert_eq!(
            config.binary_path,
            PathBuf::from("/home/test/.config/manicode/freebuff")
        );
        assert_eq!(
            config.metadata_path,
            PathBuf::from("/home/test/.config/manicode/freebuff-metadata.json")
        );
        assert_eq!(
            config.temp_download_dir,
            PathBuf::from("/home/test/.config/manicode/.freebuff-download-temp")
        );
        assert_eq!(config.user_agent, "freebuff-cli");
        assert_eq!(config.download_max_attempts, 3);
    }

    #[test]
    fn deferred_updates_use_process_specific_temp_dir() {
        let config = Config::new("freebuff", "linux", Path::new("/home/test"), 4242, true);
        assert_eq!(
            config.temp_download_dir,
            PathBuf::from("/home/test/.config/manicode/.freebuff-download-temp-4242")
        );
    }

    #[test]
    fn windows_binary_has_exe_suffix() {
        let config = Config::new("freebuff", "win32", Path::new("C:/Users/test"), 1, false);
        assert_eq!(config.binary_name, "freebuff.exe");
    }

    #[test]
    fn home_dir_prefers_home_then_userprofile() {
        let env = |key: &str| match key {
            "HOME" => Some("/home/test".to_string()),
            _ => None,
        };
        assert_eq!(
            home_dir_from_env(env),
            Some(PathBuf::from("/home/test"))
        );

        let env = |key: &str| match key {
            "HOME" => Some(String::new()),
            "USERPROFILE" => Some("C:/Users/test".to_string()),
            _ => None,
        };
        assert_eq!(
            home_dir_from_env(env),
            Some(PathBuf::from("C:/Users/test"))
        );
    }
}
