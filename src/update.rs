//! Background update check and exit-time install ported from `launcher.js`.
//!
//! The check runs in a thread 100 ms after the binary starts. When a newer
//! release exists it stages the download into the process-specific temp
//! directory and writes `staged.json`, then hands the staged binary back to the
//! main thread to install after the child exits. A download that does not
//! finish before exit is left on disk; the next launch adopts or deletes it.

use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use crate::config::Config;
use crate::deferred::write_staged_manifest;
use crate::download::ClientConfig;
use crate::install::{StageRequest, StagedBinary, stage_binary};
use crate::metadata::read_metadata;
use crate::release::{BinaryChecksums, fetch_registry_release};
use crate::target::download_target_key;
use crate::version::compare_versions;

/// Delay before the background check starts, so a child that dies at startup
/// (the baseline fallback path) does not race the check for the temp directory.
pub const DEFAULT_CHECK_DELAY: Duration = Duration::from_millis(100);

#[derive(Debug, Clone)]
pub struct UpdateContext {
    pub config: Config,
    pub client: ClientConfig,
    pub package_name: String,
    pub platform: String,
    pub arch: String,
    pub wrapper_version: Option<String>,
    pub own_checksums: Option<BinaryChecksums>,
    pub has_avx2: bool,
    pub current_version: Option<String>,
}

/// True when the latest release is newer than the installed version, or when
/// the installed version is unknown.
pub fn should_download_update(current_version: Option<&str>, latest_version: &str) -> bool {
    match current_version {
        None => true,
        Some(current) => compare_versions(current, latest_version) < 0,
    }
}

/// Check the registry and stage a newer release. Returns the staged binary
/// when it is ready and the session is still running. Progress is silent.
pub async fn check_for_updates<E>(
    ctx: &UpdateContext,
    get_env: &E,
    check_delay: Duration,
    session_running: &AtomicBool,
) -> Option<StagedBinary>
where
    E: Fn(&str) -> Option<String>,
{
    if !ctx.config.defer_updates_until_exit {
        return None;
    }
    if !check_delay.is_zero() {
        tokio::time::sleep(check_delay).await;
    }
    if !session_running.load(Ordering::SeqCst) {
        return None;
    }

    let latest = fetch_registry_release(
        &ctx.package_name,
        "latest",
        &ctx.client,
        get_env,
    )
    .await?;
    if !session_running.load(Ordering::SeqCst) {
        return None;
    }
    if !should_download_update(ctx.current_version.as_deref(), &latest.version) {
        return None;
    }

    let metadata_target = read_metadata(&ctx.config.metadata_path)
        .map(|metadata| metadata.target)
        .filter(|target| !target.is_empty());
    let target_key = download_target_key(
        &ctx.platform,
        &ctx.arch,
        |name| get_env(name),
        &ctx.package_name,
        ctx.has_avx2,
        metadata_target.as_deref(),
    );

    let request = StageRequest {
        config: &ctx.config,
        client: &ctx.client,
        package_name: &ctx.package_name,
        platform: &ctx.platform,
        arch: &ctx.arch,
        version: &latest.version,
        target_key: &target_key,
        provided_checksums: latest.binary_checksums.as_ref(),
        wrapper_version: ctx.wrapper_version.as_deref(),
        own_checksums: ctx.own_checksums.as_ref(),
        quiet: true,
    };
    match stage_binary(&request, get_env, |_progress| {}).await {
        Ok(staged) => {
            if !session_running.load(Ordering::SeqCst) {
                let _ = fs::remove_dir_all(&ctx.config.temp_download_dir);
                return None;
            }
            let _ = write_staged_manifest(&staged, &ctx.config);
            Some(staged)
        }
        Err(_) => {
            // A staging failure leaves the current process and binary as they
            // were; best-effort cleanup matches the reference.
            let _ = fs::remove_dir_all(&ctx.config.temp_download_dir);
            None
        }
    }
}

/// Start the background check. Returns a receiver that yields the staged
/// update if it finishes before the child exits.
pub fn spawn_background_update(
    ctx: UpdateContext,
    session_running: std::sync::Arc<AtomicBool>,
    check_delay: Duration,
) -> Option<mpsc::Receiver<StagedBinary>> {
    if !ctx.config.defer_updates_until_exit {
        return None;
    }
    let (tx, rx) = mpsc::channel();
    tokio::spawn(async move {
        let get_env = |name: &str| std::env::var(name).ok();
        if let Some(staged) =
            check_for_updates(&ctx, &get_env, check_delay, &session_running).await
            && session_running.load(Ordering::SeqCst)
        {
            let _ = tx.send(staged);
        }
    });
    Some(rx)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context(running: bool) -> (UpdateContext, Config) {
        let config = Config::new(
            "freebuff",
            "linux",
            std::path::Path::new("/tmp/freebuff-update-test"),
            5150,
            true,
        );
        let ctx = UpdateContext {
            config: config.clone(),
            client: ClientConfig::default(),
            package_name: "freebuff".to_string(),
            platform: "linux".to_string(),
            arch: "x64".to_string(),
            wrapper_version: Some("0.2.39".to_string()),
            own_checksums: None,
            has_avx2: true,
            current_version: Some("0.2.39".to_string()),
        };
        let _ = running;
        (ctx, config)
    }

    #[test]
    fn update_is_downloaded_for_unknown_or_older_version() {
        assert!(should_download_update(None, "1.0.0"));
        assert!(should_download_update(Some("0.9.0"), "1.0.0"));
        assert!(!should_download_update(Some("1.0.0"), "1.0.0"));
        assert!(!should_download_update(Some("1.1.0"), "1.0.0"));
    }

    #[tokio::test]
    async fn stopped_session_skips_check_before_network() {
        let (ctx, _config) = context(false);
        let stopped = AtomicBool::new(false);
        let env = |_name: &str| None;
        let result = check_for_updates(&ctx, &env, Duration::from_secs(0), &stopped).await;
        assert!(result.is_none());
    }

    #[test]
    fn non_deferred_config_has_no_background_thread() {
        let (mut ctx, _config) = context(true);
        ctx.config.defer_updates_until_exit = false;
        let running = std::sync::Arc::new(AtomicBool::new(true));
        assert!(spawn_background_update(ctx, running, Duration::from_secs(0)).is_none());
    }
}
