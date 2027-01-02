//! Process boundary for terminal commands.
//! Ported from the broker types in `sdk/src/tools/run-terminal-command.ts`.

use std::collections::BTreeMap;
use std::future::Future;
use std::os::unix::process::CommandExt;
use std::pin::Pin;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncRead;

#[derive(Debug, Clone, Default)]
pub struct TerminalCommandSpawnRequest {
    pub executable: String,
    pub args: Vec<String>,
    pub cwd: String,
    pub env: BTreeMap<String, String>,
    /// Present only for a broker that owns its shell.
    pub command: Option<String>,
    /// Open descriptors the child receives as fd 3, 4, ... in this order.
    pub extra_fds: Vec<i32>,
}

pub trait TerminalCommandProcess: Send {
    fn pid(&self) -> Option<u32>;
    fn take_stdout(&mut self) -> Option<Box<dyn AsyncRead + Unpin + Send>>;
    fn take_stderr(&mut self) -> Option<Box<dyn AsyncRead + Unpin + Send>>;
    fn completion(&mut self) -> Pin<Box<dyn Future<Output = Option<i32>> + Send + '_>>;
    fn kill(&mut self, signal: &str);
    fn is_alive(&mut self) -> bool;
    fn write(&mut self, _data: &str) {}
    fn resize(&mut self, _cols: u16, _rows: u16) {}
}

pub trait TerminalCommandBroker: Send + Sync {
    fn owns_shell(&self) -> bool {
        false
    }
    fn ends_with_shell(&self) -> bool {
        false
    }
    fn start(
        &self,
        request: TerminalCommandSpawnRequest,
    ) -> Result<Box<dyn TerminalCommandProcess>, String>;
}

fn signal_number(signal: &str) -> i32 {
    match signal {
        "SIGKILL" => libc::SIGKILL,
        "SIGINT" => libc::SIGINT,
        "SIGHUP" => libc::SIGHUP,
        "SIGQUIT" => libc::SIGQUIT,
        _ => libc::SIGTERM,
    }
}

fn group_alive(pid: u32) -> bool {
    unsafe { libc::kill(-(pid as i32), 0) == 0 }
}

fn kill_group(pid: u32, signal: i32) {
    unsafe {
        libc::kill(-(pid as i32), signal);
    }
}

fn kill_pid(pid: u32, signal: i32) {
    unsafe {
        libc::kill(pid as i32, signal);
    }
}

async fn wait_for_group_exit(pid: u32, budget_ms: u64) -> bool {
    let deadline = tokio::time::Instant::now() + Duration::from_millis(budget_ms);
    while tokio::time::Instant::now() < deadline {
        if !group_alive(pid) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    !group_alive(pid)
}

/// Reap what a finished shell left in its process group.
pub async fn reap_sponsored_process_group(pid: u32) {
    if !group_alive(pid) {
        return;
    }
    kill_group(pid, libc::SIGTERM);
    if wait_for_group_exit(pid, 2_000).await {
        return;
    }
    kill_group(pid, libc::SIGKILL);
    wait_for_group_exit(pid, 2_000).await;
}

pub struct TerminalProcessSpawn<'a> {
    pub program: &'a str,
    pub args: &'a [String],
    pub cwd: &'a str,
    pub env: &'a BTreeMap<String, String>,
    pub group_leader: bool,
    pub extra_fds: &'a [i32],
}

/// A spawned child process with optional process-group ownership.
pub struct SpawnedTerminalProcess {
    child: tokio::process::Child,
    pid: Option<u32>,
    group_leader: bool,
    stdout_taken: bool,
    stderr_taken: bool,
    completed: bool,
}

impl SpawnedTerminalProcess {
    pub fn spawn(spec: &TerminalProcessSpawn<'_>) -> Result<Self, String> {
        let mut command = tokio::process::Command::new(spec.program);
        command
            .args(spec.args)
            .current_dir(spec.cwd)
            .env_clear()
            .envs(spec.env.iter())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if spec.group_leader {
            command.as_std_mut().process_group(0);
        }
        if !spec.extra_fds.is_empty() {
            let fds = spec.extra_fds.to_vec();
            // SAFETY: pre_exec runs only dup2 on fds owned by the caller, which
            // stay open until after spawn returns.
            unsafe {
                command.as_std_mut().pre_exec(move || {
                    for (index, fd) in fds.iter().enumerate() {
                        let target = 3 + index as i32;
                        if *fd != target && libc::dup2(*fd, target) < 0 {
                            return Err(std::io::Error::last_os_error());
                        }
                    }
                    Ok(())
                });
            }
        }
        let child = command.spawn().map_err(|error| error.to_string())?;
        let pid = child.id();
        Ok(Self {
            child,
            pid,
            group_leader: spec.group_leader,
            stdout_taken: false,
            stderr_taken: false,
            completed: false,
        })
    }
}

impl TerminalCommandProcess for SpawnedTerminalProcess {
    fn pid(&self) -> Option<u32> {
        self.pid
    }

    fn take_stdout(&mut self) -> Option<Box<dyn AsyncRead + Unpin + Send>> {
        if self.stdout_taken {
            return None;
        }
        self.stdout_taken = true;
        self.child
            .stdout
            .take()
            .map(|stdout| Box::new(stdout) as Box<dyn AsyncRead + Unpin + Send>)
    }

    fn take_stderr(&mut self) -> Option<Box<dyn AsyncRead + Unpin + Send>> {
        if self.stderr_taken {
            return None;
        }
        self.stderr_taken = true;
        self.child
            .stderr
            .take()
            .map(|stderr| Box::new(stderr) as Box<dyn AsyncRead + Unpin + Send>)
    }

    fn completion(&mut self) -> Pin<Box<dyn Future<Output = Option<i32>> + Send + '_>> {
        Box::pin(async move {
            let status = self.child.wait().await.ok().and_then(|status| status.code());
            self.completed = true;
            if self.group_leader
                && let Some(pid) = self.pid
            {
                reap_sponsored_process_group(pid).await;
            }
            status
        })
    }

    fn kill(&mut self, signal: &str) {
        let number = signal_number(signal);
        match self.pid {
            Some(pid) if self.group_leader => kill_group(pid, number),
            Some(pid) => kill_pid(pid, number),
            None => {
                let _ = self.child.start_kill();
            }
        }
    }

    fn is_alive(&mut self) -> bool {
        if self.completed {
            return false;
        }
        if self.group_leader
            && let Some(pid) = self.pid
        {
            return group_alive(pid);
        }
        self.child.try_wait().ok().flatten().is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_defaults_to_empty_args() {
        let request = TerminalCommandSpawnRequest::default();
        assert!(request.args.is_empty());
        assert!(request.command.is_none());
        assert_eq!(signal_number("SIGKILL"), libc::SIGKILL);
    }
}
