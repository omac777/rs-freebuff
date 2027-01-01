//! Detect launcher-driven update SIGTERM.
//! Ported from `cli/src/utils/launcher-update-restart.ts`.

pub fn is_launcher_update_termination(
    launcher_pid: i64,
    parent_pid: i64,
    is_process_running: &dyn Fn(i64) -> bool,
) -> bool {
    if launcher_pid <= 0 {
        return false;
    }
    if parent_pid != launcher_pid {
        return false;
    }
    is_process_running(launcher_pid)
}

/// Read `CODEBUFF_LAUNCHER_PID` from the environment.
pub fn launcher_pid_from_env() -> Option<i64> {
    std::env::var("CODEBUFF_LAUNCHER_PID")
        .ok()
        .and_then(|value| value.trim().parse::<i64>().ok())
}

/// Check whether a process with the given PID is alive on Unix.
pub fn is_process_running(pid: i64) -> bool {
    if pid <= 0 {
        return false;
    }
    #[cfg(unix)]
    {
        let Ok(pid) = i32::try_from(pid) else {
            return false;
        };
        // SAFETY: kill(pid, 0) does not send a signal.
        let result = unsafe { libc::kill(pid, 0) };
        if result == 0 {
            return true;
        }
        std::io::Error::last_os_error()
            .raw_os_error()
            .is_some_and(|code| code == libc::EPERM)
    }
    #[cfg(not(unix))]
    {
        false
    }
}

pub fn is_launcher_update_termination_from_env(parent_pid: i64) -> bool {
    let Some(launcher_pid) = launcher_pid_from_env() else {
        return false;
    };
    is_launcher_update_termination(launcher_pid, parent_pid, &is_process_running)
}
