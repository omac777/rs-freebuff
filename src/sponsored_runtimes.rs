//! Which runtimes a sponsored run can use, asked of the run's own sandbox.
//! Ported from `sdk/src/tools/sponsored-runtimes.ts`.

use std::collections::BTreeMap;
use std::time::Duration;

use async_trait::async_trait;

use crate::sponsored_capability::SPONSORED_RUNTIMES;

pub const SPONSORED_RUNTIME_PROBE_TIMEOUT_MS: u64 = 4_000;

/// POSIX sh: prints one runtime name per line for each that runs. Ends with a
/// sentinel so a cut-off probe is told apart from one that found nothing.
pub const SPONSORED_RUNTIME_PROBE_SCRIPT: &str = "for c in node npx bun; do\n  command -v \"$c\" >/dev/null 2>&1 && \"$c\" --version >/dev/null 2>&1 && echo \"$c\"\ndone\nfor c in python3 python; do\n  if command -v \"$c\" >/dev/null 2>&1; then\n    p=$(command -v \"$c\")\n    if [ \"$p\" = \"/usr/bin/$c\" ] && [ \"$(uname -s)\" = \"Darwin\" ]; then\n      d=$(xcode-select -p 2>/dev/null) || continue\n      [ -n \"$d\" ] && [ -x \"$d/usr/bin/$c\" ] || continue\n      p=\"$d/usr/bin/$c\"\n    fi\n    if \"$p\" --version >/dev/null 2>&1; then echo python; break; fi\n  fi\ndone\necho __freebuff_runtimes_done__";

const DONE: &str = "__freebuff_runtimes_done__";

/// The probe's stdout, parsed; `None` when it did not run to the end.
pub fn parse_sponsored_runtime_probe(stdout: &str) -> Option<Vec<&'static str>> {
    let lines: Vec<&str> = stdout
        .split(['\r', '\n'])
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if !lines.contains(&DONE) {
        return None;
    }
    Some(
        SPONSORED_RUNTIMES
            .into_iter()
            .filter(|runtime| lines.contains(runtime))
            .collect(),
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SponsoredRuntimeProbeRequest {
    pub executable: String,
    pub args: Vec<String>,
    pub cwd: String,
    pub env: BTreeMap<String, String>,
}

/// A running probe process. `stdout` returns what was captured before wait.
pub trait SponsoredRuntimeProbeRun: Send {
    fn stdout(&self) -> String;
    fn wait(&mut self) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<i32>> + Send + '_>>;
    fn kill(&mut self);
}

#[async_trait]
pub trait SponsoredRuntimeProbeBroker: Send + Sync {
    fn owns_shell(&self) -> bool {
        false
    }
    async fn start_probe(
        &self,
        request: SponsoredRuntimeProbeRequest,
    ) -> Result<Box<dyn SponsoredRuntimeProbeRun>, String>;
}

pub struct SponsoredRuntimeProbeInput {
    pub cwd: String,
    pub env: BTreeMap<String, String>,
    pub timeout_ms: Option<u64>,
}

/// Run the probe through `broker` (a sponsored terminal broker built exactly
/// as the run's is). Never fails.
pub async fn probe_sponsored_runtimes(
    broker: &dyn SponsoredRuntimeProbeBroker,
    request: &SponsoredRuntimeProbeInput,
) -> Option<Vec<&'static str>> {
    // The Windows floor runs PowerShell, which this script is not.
    if broker.owns_shell() {
        return None;
    }
    let probe = SponsoredRuntimeProbeRequest {
        executable: "/bin/sh".to_string(),
        args: vec!["-c".to_string(), SPONSORED_RUNTIME_PROBE_SCRIPT.to_string()],
        cwd: request.cwd.clone(),
        env: request.env.clone(),
    };
    let Ok(mut child) = broker.start_probe(probe).await else {
        return None;
    };
    let timeout_ms = request
        .timeout_ms
        .unwrap_or(SPONSORED_RUNTIME_PROBE_TIMEOUT_MS);
    let waited = tokio::time::timeout(Duration::from_millis(timeout_ms), child.wait()).await;
    match waited {
        Err(_) => {
            child.kill();
            None
        }
        Ok(exit_code) => {
            if exit_code != Some(0) {
                return None;
            }
            let stdout = child.stdout();
            parse_sponsored_runtime_probe(&stdout)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_parse_needs_sentinel_and_known_names() {
        assert_eq!(
            parse_sponsored_runtime_probe("__freebuff_runtimes_done__"),
            Some(vec![])
        );
        assert_eq!(parse_sponsored_runtime_probe("node\n"), None);
        assert_eq!(
            parse_sponsored_runtime_probe("nodejs\nv20.1.0\n__freebuff_runtimes_done__"),
            Some(vec![])
        );
        assert_eq!(
            parse_sponsored_runtime_probe("node\npython\n__freebuff_runtimes_done__"),
            Some(vec!["node", "python"])
        );
        assert!(SPONSORED_RUNTIME_PROBE_SCRIPT.ends_with(DONE));
    }
}
