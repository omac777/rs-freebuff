//! Local terminal command runner and file-change-hook stub, ported from
//! `sdk/src/tools/run-terminal-command.ts` and
//! `common/src/util/shell-mismatch-hint.ts`.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use regex::Regex;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::{Child, Command};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::terminal_broker::{
    TerminalCommandBroker, TerminalCommandProcess, TerminalCommandSpawnRequest,
};
use crate::tools::paths::{normalize_path, resolve_file_path};

use super::{ToolError, ToolOutputPart};

pub const COMMAND_OUTPUT_LIMIT: usize = 50_000;
const TRUNCATION_MARKER: &str = "\n[...TRUNCATED DUE TO LENGTH...]\n";
const MAX_PENDING_COLOR_SEQUENCE_LENGTH: usize = 32;
const KILL_ESCALATION: Duration = Duration::from_millis(1_500);
const POLL_INTERVAL: Duration = Duration::from_millis(10);

pub const MAX_TERMINAL_TIMEOUT_SECONDS: i64 = 600;
pub const COMMAND_TIMEOUT_HINT: &str = "For long-running work, run it with process_type BACKGROUND, redirecting its output to a log, then read the log.";

/// Clamp a model-supplied timeout, preserving the -1 sentinel.
pub fn clamp_terminal_timeout_seconds(seconds: Option<i64>) -> i64 {
    match seconds {
        None => 30,
        Some(-1) => -1,
        Some(value) if value <= 0 => 30,
        Some(value) => value.min(MAX_TERMINAL_TIMEOUT_SECONDS),
    }
}

fn ansi_color_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| Regex::new(r###"(?:\x1b)\[[0-9;]*m"###).expect("valid regex"))
}

fn incomplete_color_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| Regex::new(r###"(?:\x1b)\[[0-9;]*$"###).expect("valid regex"))
}

fn strip_colors(text: &str) -> String {
    ansi_color_regex().replace_all(text, "").into_owned()
}

fn take_chars(text: &str, count: usize) -> String {
    text.chars().take(count).collect()
}

fn tail_chars(text: &str, count: usize) -> String {
    if count == 0 {
        return String::new();
    }
    let chars: Vec<char> = text.chars().collect();
    let start = chars.len().saturating_sub(count);
    chars[start..].iter().collect()
}

/// Retains a bounded prefix and suffix while draining a child's output.
pub struct BoundedOutputBuffer {
    max_length: usize,
    head_limit: usize,
    tail_limit: usize,
    head: String,
    tail: String,
    truncated: bool,
    pending_color_sequence: String,
}

impl Default for BoundedOutputBuffer {
    fn default() -> Self {
        Self::new(COMMAND_OUTPUT_LIMIT)
    }
}

impl BoundedOutputBuffer {
    pub fn new(max_length: usize) -> Self {
        let retained = max_length.saturating_sub(TRUNCATION_MARKER.len());
        Self {
            max_length,
            head_limit: retained.div_ceil(2),
            tail_limit: retained / 2,
            head: String::new(),
            tail: String::new(),
            truncated: false,
            pending_color_sequence: String::new(),
        }
    }

    pub fn append(&mut self, value: &str) {
        if value.is_empty() {
            return;
        }
        let mut normalized = format!("{}{value}", self.pending_color_sequence);
        self.pending_color_sequence.clear();
        if let Some(matched) = incomplete_color_regex().find(&normalized) {
            let sequence = matched.as_str();
            if sequence.chars().count() <= MAX_PENDING_COLOR_SEQUENCE_LENGTH {
                self.pending_color_sequence = sequence.to_string();
                normalized.truncate(matched.start());
            }
        }
        let normalized = strip_colors(&normalized);
        if normalized.is_empty() {
            return;
        }
        if !self.truncated {
            let combined = format!("{}{normalized}", self.head);
            if combined.chars().count() <= self.max_length {
                self.head = combined;
                return;
            }
            self.truncated = true;
            self.head = take_chars(&combined, self.head_limit);
            self.tail = tail_chars(&combined, self.tail_limit);
            return;
        }
        self.tail = tail_chars(&format!("{}{normalized}", self.tail), self.tail_limit);
    }

    pub fn retained_length(&self) -> usize {
        self.head.chars().count() + self.tail.chars().count()
    }

    pub fn format(&self) -> String {
        if !self.truncated {
            self.head.clone()
        } else {
            format!("{}{TRUNCATION_MARKER}{}", self.head, self.tail)
        }
    }
}

fn kill_process_group(pid: i32, signal: i32) {
    // Negative pid signals the whole process group.
    unsafe {
        libc::kill(-pid, signal);
    }
}

async fn stop_process_group(child: &mut Child, pid: i32) {
    kill_process_group(pid, libc::SIGTERM);
    let deadline = Instant::now() + KILL_ESCALATION;
    loop {
        if let Ok(Some(_)) = child.try_wait() {
            return;
        }
        if Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    kill_process_group(pid, libc::SIGKILL);
    let _ = child.kill().await;
    let _ = child.wait().await;
}

fn missing_directory_message(error: &std::io::Error, directory: &Path, label: &str) -> Option<String> {
    if error.kind() != std::io::ErrorKind::NotFound
        && error.raw_os_error() != Some(libc::ENOTDIR)
    {
        return None;
    }
    match fs::metadata(directory) {
        Ok(metadata) if metadata.is_dir() => None,
        Ok(_) => Some(format!(
            "{label} \"{}\" is not a directory.",
            directory.display()
        )),
        Err(stat_error) if stat_error.kind() == std::io::ErrorKind::NotFound => Some(format!(
            "{label} \"{}\" does not exist.",
            directory.display()
        )),
        Err(_) => None,
    }
}

// ----------------------------------------------------------------- bash hint

const BASH_HEREDOC: &str =
    r###"here-document at line \d+ delimited by end-of-file \(wanted [`'"]([^`'"]+)[`'"]\)"###;

fn bash_heredoc_hint(command: &str, output: &str) -> Option<String> {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    let regex = REGEX.get_or_init(|| Regex::new(BASH_HEREDOC).expect("valid regex"));
    let delimiter = regex.captures(output)?.get(1)?.as_str().to_string();
    if command
        .split('\n')
        .any(|line| line != delimiter && line.trim() == delimiter)
    {
        return Some(format!(
            "Hint: the heredoc's closing {delimiter} line has spaces around it, so bash never saw it and ran the rest as script. Put {delimiter} alone at the start of its line."
        ));
    }
    Some(format!(
        "Hint: the heredoc never reached its closing {delimiter} line, so bash ran a cut-off script (the command was probably truncated). Write the script to a file, then run that file."
    ))
}

fn shell_mismatch_hint(command: &str, stdout: &str, stderr: &str, exit_code: Option<i32>) -> Option<String> {
    let exit_code = exit_code?;
    if exit_code == 0 {
        return None;
    }
    bash_heredoc_hint(command, &format!("{stderr}\n{stdout}"))
}

// --------------------------------------------------------------- run command

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalCommandInput {
    pub command: String,
    pub process_type: String,
    pub cwd: Option<String>,
    pub timeout_seconds: Option<i64>,
}

fn parse_input(input: &Value) -> Result<TerminalCommandInput, ToolError> {
    let command = input
        .get("command")
        .and_then(Value::as_str)
        .filter(|command| !command.is_empty())
        .ok_or_else(|| ToolError::new("Command cannot be empty"))?;
    let process_type = match input.get("process_type").and_then(Value::as_str) {
        None => "SYNC".to_string(),
        Some("SYNC") => "SYNC".to_string(),
        Some("BACKGROUND") => "BACKGROUND".to_string(),
        Some(other) => {
            return Err(ToolError::new(format!(
                "Invalid process_type: {other}. Use SYNC or BACKGROUND."
            )));
        }
    };
    let cwd = match input.get("cwd") {
        None | Some(Value::Null) => None,
        Some(Value::String(cwd)) => Some(cwd.clone()),
        Some(_) => return Err(ToolError::new("Invalid cwd: must be a string.")),
    };
    let timeout_seconds = match input.get("timeout_seconds") {
        None | Some(Value::Null) => None,
        Some(value) => match value.as_i64() {
            Some(seconds) => Some(seconds),
            None => match value.as_f64() {
                Some(seconds) => Some(seconds as i64),
                None => return Err(ToolError::new("Invalid timeout_seconds: must be a number.")),
            },
        },
    };
    Ok(TerminalCommandInput {
        command: command.to_string(),
        process_type,
        cwd,
        timeout_seconds,
    })
}

pub async fn run_terminal_command(
    project_root: &Path,
    input: &Value,
) -> Result<Vec<ToolOutputPart>, ToolError> {
    let parsed = parse_input(input)?;
    let resolved_cwd: PathBuf = match &parsed.cwd {
        Some(cwd) => resolve_file_path(project_root, cwd).full_path,
        None => normalize_path(project_root),
    };
    let timeout_seconds = clamp_terminal_timeout_seconds(parsed.timeout_seconds);

    if parsed.process_type == "BACKGROUND" {
        return start_background_command(&parsed.command, &resolved_cwd);
    }

    let mut child = match Command::new("bash")
        .arg("-c")
        .arg(&parsed.command)
        .current_dir(&resolved_cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
    {
        Ok(child) => child,
        Err(error) => {
            let message = missing_directory_message(&error, &resolved_cwd, "Working directory")
                .unwrap_or_else(|| format!("Failed to spawn command: {error}"));
            return Err(ToolError::new(message));
        }
    };
    let pid = child.id().map(|id| id as i32).unwrap_or(0);
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_task = tokio::spawn(read_bounded(stdout_pipe));
    let stderr_task = tokio::spawn(read_bounded(stderr_pipe));

    let mut timed_out = false;
    let mut exit_code: Option<i32> = None;
    if timeout_seconds >= 0 {
        match tokio::time::timeout(
            Duration::from_secs(timeout_seconds as u64),
            child.wait(),
        )
        .await
        {
            Ok(Ok(status)) => exit_code = status.code(),
            Ok(Err(_)) => {}
            Err(_) => {
                timed_out = true;
                stop_process_group(&mut child, pid).await;
            }
        }
    } else {
        exit_code = child.wait().await.ok().and_then(|status| status.code());
    }

    let stdout = stdout_task.await.unwrap_or_default();
    let stderr = stderr_task.await.unwrap_or_default();
    let stop_message = timed_out
        .then(|| format!("Command timed out after {timeout_seconds} seconds. {COMMAND_TIMEOUT_HINT}"));
    Ok(command_output(
        &parsed.command,
        &stdout,
        &stderr,
        exit_code,
        stop_message,
    ))
}

fn command_output(
    command: &str,
    stdout: &BoundedOutputBuffer,
    stderr: &BoundedOutputBuffer,
    exit_code: Option<i32>,
    stop_message: Option<String>,
) -> Vec<ToolOutputPart> {
    let stdout_text = stdout.format();
    let stderr_text = stderr.format();
    if let Some(message) = stop_message {
        let mut value = json!({
            "command": command,
            "stdout": stdout_text,
            "message": message,
        });
        if stderr.retained_length() > 0 {
            value["stderr"] = json!(stderr_text);
        }
        return vec![ToolOutputPart::Json(value)];
    }
    let hint = shell_mismatch_hint(command, &stdout_text, &stderr_text, exit_code);
    let mut value = json!({
        "command": command,
        "stdout": stdout_text,
    });
    if !stderr_text.is_empty() {
        value["stderr"] = json!(stderr_text);
    }
    if let Some(code) = exit_code {
        value["exitCode"] = json!(code);
    }
    if let Some(hint) = hint {
        value["hint"] = json!(hint);
    }
    vec![ToolOutputPart::Json(value)]
}

fn broker_request(
    broker: &dyn TerminalCommandBroker,
    command: &str,
    cwd: &Path,
) -> TerminalCommandSpawnRequest {
    let env: BTreeMap<String, String> = std::env::vars().collect();
    if broker.owns_shell() {
        TerminalCommandSpawnRequest {
            executable: String::new(),
            args: Vec::new(),
            cwd: cwd.to_string_lossy().to_string(),
            env,
            command: Some(command.to_string()),
            extra_fds: Vec::new(),
        }
    } else {
        TerminalCommandSpawnRequest {
            executable: "bash".to_string(),
            args: vec!["-c".to_string(), command.to_string()],
            cwd: cwd.to_string_lossy().to_string(),
            env,
            command: None,
            extra_fds: Vec::new(),
        }
    }
}

fn broker_start_error(error: String) -> ToolError {
    ToolError::new(format!("Failed to start terminal command broker: {error}"))
}

async fn stop_broker_process(process: &mut Box<dyn TerminalCommandProcess>) {
    process.kill("SIGTERM");
    if tokio::time::timeout(KILL_ESCALATION, process.completion())
        .await
        .is_ok()
    {
        return;
    }
    process.kill("SIGKILL");
    let _ = tokio::time::timeout(Duration::from_secs(2), process.completion()).await;
}

const ABORT_POLL_INTERVAL: Duration = Duration::from_millis(25);
const COMMAND_ABORTED_MESSAGE: &str =
    "Command cancelled: the run was aborted by the user.";
const COMMAND_INTERRUPTED_MESSAGE: &str =
    "Command interrupted: the run was aborted by the user and the process was killed before it completed.";
const BACKGROUND_CANCELLED_MESSAGE: &str = "Background command cancelled: the run was aborted.";

async fn wait_for_abort(signal: Option<&crate::sponsored_run::SponsoredAbortHandle>) {
    match signal {
        Some(signal) => {
            while !signal.is_aborted() {
                tokio::time::sleep(ABORT_POLL_INTERVAL).await;
            }
        }
        None => std::future::pending::<()>().await,
    }
}

enum BrokerStop {
    Exited(Option<i32>),
    TimedOut,
    Aborted,
}

/// Run a command through a terminal broker when one is given: the broker
/// bounds the process, owns the shell when it says so, and supplies its own
/// environment. A run abort cancels the wait. Without a broker this is
/// `run_terminal_command`.
pub async fn run_terminal_command_with_broker(
    project_root: &Path,
    input: &Value,
    broker: Option<&dyn TerminalCommandBroker>,
    signal: Option<&crate::sponsored_run::SponsoredAbortHandle>,
) -> Result<Vec<ToolOutputPart>, ToolError> {
    let Some(broker) = broker else {
        return run_terminal_command(project_root, input).await;
    };
    let parsed = parse_input(input)?;
    let resolved_cwd: PathBuf = match &parsed.cwd {
        Some(cwd) => resolve_file_path(project_root, cwd).full_path,
        None => normalize_path(project_root),
    };
    if signal.is_some_and(|signal| signal.is_aborted()) {
        return Ok(vec![ToolOutputPart::Json(json!({
            "command": parsed.command,
            "message": COMMAND_ABORTED_MESSAGE,
        }))]);
    }
    let timeout_seconds = clamp_terminal_timeout_seconds(parsed.timeout_seconds);
    let request = broker_request(broker, &parsed.command, &resolved_cwd);
    if parsed.process_type == "BACKGROUND" {
        return start_background_command_with_broker(broker, request, &parsed.command, signal);
    }
    let mut process = broker.start(request).map_err(broker_start_error)?;
    let stdout_pipe = process.take_stdout();
    let stderr_pipe = process.take_stderr();
    let stdout_task = tokio::spawn(read_bounded(stdout_pipe));
    let stderr_task = tokio::spawn(read_bounded(stderr_pipe));
    let stop = {
        let completion = process.completion();
        let timeout = async {
            if timeout_seconds >= 0 {
                tokio::time::sleep(Duration::from_secs(timeout_seconds as u64)).await;
            } else {
                std::future::pending::<()>().await;
            }
        };
        let abort = wait_for_abort(signal);
        tokio::pin!(completion);
        tokio::pin!(timeout);
        tokio::pin!(abort);
        tokio::select! {
            code = &mut completion => BrokerStop::Exited(code),
            _ = &mut timeout => BrokerStop::TimedOut,
            _ = &mut abort => BrokerStop::Aborted,
        }
    };
    let mut exit_code = match stop {
        BrokerStop::Exited(code) => code,
        BrokerStop::TimedOut => {
            stop_broker_process(&mut process).await;
            None
        }
        BrokerStop::Aborted => {
            stop_broker_process(&mut process).await;
            None
        }
    };
    let _ = &mut exit_code;
    let stdout = stdout_task.await.unwrap_or_default();
    let stderr = stderr_task.await.unwrap_or_default();
    let stop_message = match stop {
        BrokerStop::Exited(_) => None,
        BrokerStop::TimedOut => Some(format!(
            "Command timed out after {timeout_seconds} seconds. {COMMAND_TIMEOUT_HINT}"
        )),
        BrokerStop::Aborted => Some(COMMAND_INTERRUPTED_MESSAGE.to_string()),
    };
    Ok(command_output(
        &parsed.command,
        &stdout,
        &stderr,
        exit_code,
        stop_message,
    ))
}

fn start_background_command_with_broker(
    broker: &dyn TerminalCommandBroker,
    request: TerminalCommandSpawnRequest,
    command: &str,
    signal: Option<&crate::sponsored_run::SponsoredAbortHandle>,
) -> Result<Vec<ToolOutputPart>, ToolError> {
    let log_directory =
        std::env::temp_dir().join(format!("codebuff-process-{}", Uuid::new_v4()));
    fs::create_dir_all(&log_directory)
        .map_err(|error| ToolError::new(format!("Failed to create log directory: {error}")))?;
    let _ = fs::set_permissions(
        &log_directory,
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    );
    let stdout_path = log_directory.join("stdout.log");
    let stderr_path = log_directory.join("stderr.log");
    let mut process = broker.start(request).map_err(broker_start_error)?;
    let process_id = process.pid().unwrap_or(0);
    let cancelled = signal.is_some_and(|signal| signal.is_aborted());
    if cancelled {
        process.kill("SIGKILL");
    }
    for (pipe, path) in [
        (process.take_stdout(), stdout_path.clone()),
        (process.take_stderr(), stderr_path.clone()),
    ] {
        let Some(mut pipe) = pipe else {
            continue;
        };
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)
            .map_err(|error| ToolError::new(format!("Failed to open background log: {error}")))?;
        tokio::spawn(async move {
            let mut file = file;
            let mut chunk = [0u8; 8192];
            loop {
                match pipe.read(&mut chunk).await {
                    Ok(0) => break,
                    Ok(read) => {
                        let _ = file.write_all(&chunk[..read]);
                        let _ = file.flush();
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
        });
    }
    let exit_file = log_directory.join("exit.json");
    let signal = signal.cloned();
    tokio::spawn(async move {
        let exit_code = wait_background_completion(&mut process, signal.as_ref()).await;
        let payload = json!({"exitCode": exit_code});
        let _ = fs::write(&exit_file, payload.to_string());
    });
    let started = format!(
        "Started background command. Check readiness and logs at {} and {}; starting is not proof of success. When its shell exits, {} is written with the exit code: to wait for it, poll for that file in a bounded loop instead of sleeping a fixed time. Use subsequent terminal calls to inspect or stop PID {process_id}.",
        stdout_path.display(),
        stderr_path.display(),
        log_directory.join("exit.json").display()
    );
    let (status, message) = if cancelled {
        ("error", BACKGROUND_CANCELLED_MESSAGE.to_string())
    } else {
        ("running", started)
    };
    Ok(vec![ToolOutputPart::Json(json!({
        "command": command,
        "processId": process_id,
        "backgroundProcessStatus": status,
        "stdoutPath": stdout_path.to_string_lossy(),
        "stderrPath": stderr_path.to_string_lossy(),
        "message": message,
    }))])
}

async fn wait_background_completion(
    process: &mut Box<dyn TerminalCommandProcess>,
    signal: Option<&crate::sponsored_run::SponsoredAbortHandle>,
) -> Option<i32> {
    let mut killed = false;
    loop {
        enum Step {
            Done(Option<i32>),
            Abort,
        }
        let step = {
            let completion = process.completion();
            let abort = async {
                if killed {
                    std::future::pending::<()>().await;
                } else {
                    wait_for_abort(signal).await;
                }
            };
            tokio::pin!(completion);
            tokio::pin!(abort);
            tokio::select! {
                code = &mut completion => Step::Done(code),
                _ = &mut abort => Step::Abort,
            }
        };
        match step {
            Step::Done(code) => return code,
            Step::Abort => {
                killed = true;
                process.kill("SIGKILL");
            }
        }
    }
}

async fn read_bounded<R: AsyncRead + Unpin + Send + 'static>(
    reader: Option<R>,
) -> BoundedOutputBuffer {
    let mut buffer = BoundedOutputBuffer::new(COMMAND_OUTPUT_LIMIT);
    let Some(mut reader) = reader else {
        return buffer;
    };
    let mut chunk = [0u8; 8192];
    loop {
        match reader.read(&mut chunk).await {
            Ok(0) => break,
            Ok(read) => {
                let text = String::from_utf8_lossy(&chunk[..read]);
                buffer.append(&text);
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    buffer
}

fn start_background_command(
    command: &str,
    cwd: &Path,
) -> Result<Vec<ToolOutputPart>, ToolError> {
    let log_directory =
        std::env::temp_dir().join(format!("codebuff-process-{}", Uuid::new_v4()));
    fs::create_dir_all(&log_directory)
        .map_err(|error| ToolError::new(format!("Failed to create log directory: {error}")))?;
    let _ = fs::set_permissions(&log_directory, std::os::unix::fs::PermissionsExt::from_mode(0o700));
    let stdout_path = log_directory.join("stdout.log");
    let stderr_path = log_directory.join("stderr.log");
    let stdout_file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&stdout_path)
        .map_err(|error| ToolError::new(format!("Failed to open stdout log: {error}")))?;
    let stderr_file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&stderr_path)
        .map_err(|error| ToolError::new(format!("Failed to open stderr log: {error}")))?;
    let mut child = match Command::new("bash")
        .arg("-c")
        .arg(command)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout_file))
        .stderr(Stdio::from(stderr_file))
        .process_group(0)
        .spawn()
    {
        Ok(child) => child,
        Err(error) => {
            let message = missing_directory_message(&error, cwd, "Working directory")
                .unwrap_or_else(|| format!("Failed to spawn command: {error}"));
            return Err(ToolError::new(message));
        }
    };
    let process_id = child.id().unwrap_or(0);
    let exit_file = log_directory.join("exit.json");
    tokio::spawn(async move {
        let exit_code = child.wait().await.ok().and_then(|status| status.code());
        let payload = json!({"exitCode": exit_code});
        let write_result = (|| -> std::io::Result<()> {
            let mut file = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&exit_file)?;
            file.write_all(payload.to_string().as_bytes())?;
            Ok(())
        })();
        let _ = write_result;
    });

    let message = format!(
        "Started background command. Check readiness and logs at {} and {}; starting is not proof of success. When its shell exits, {} is written with the exit code: to wait for it, poll for that file in a bounded loop instead of sleeping a fixed time. Use subsequent terminal calls to inspect or stop PID {process_id}.",
        stdout_path.display(),
        stderr_path.display(),
        log_directory.join("exit.json").display()
    );
    Ok(vec![ToolOutputPart::Json(json!({
        "command": command,
        "processId": process_id,
        "backgroundProcessStatus": "running",
        "stdoutPath": stdout_path.to_string_lossy(),
        "stderrPath": stderr_path.to_string_lossy(),
        "message": message,
    }))])
}

pub fn run_file_change_hooks(_input: &Value) -> Vec<ToolOutputPart> {
    vec![ToolOutputPart::Json(json!({
        "message": "File change hooks are not supported in SDK mode"
    }))]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeout_clamp_keeps_sentinel_and_caps_long_waits() {
        assert_eq!(clamp_terminal_timeout_seconds(None), 30);
        assert_eq!(clamp_terminal_timeout_seconds(Some(-1)), -1);
        assert_eq!(clamp_terminal_timeout_seconds(Some(0)), 30);
        assert_eq!(clamp_terminal_timeout_seconds(Some(3_600)), 600);
        assert_eq!(clamp_terminal_timeout_seconds(Some(45)), 45);
    }

    #[test]
    fn bounded_buffer_keeps_head_tail_and_strips_colors() {
        let mut buffer = BoundedOutputBuffer::new(100);
        buffer.append("\u{1b}[31mhello\u{1b}[0m");
        assert_eq!(buffer.format(), "hello");
        let mut buffer = BoundedOutputBuffer::new(80);
        buffer.append(&"a".repeat(60));
        buffer.append(&"b".repeat(60));
        let text = buffer.format();
        assert!(text.contains(TRUNCATION_MARKER));
        assert!(text.starts_with('a'));
        assert!(text.ends_with('b'));
        assert_eq!(text.chars().count(), 80);
    }

    #[test]
    fn partial_ansi_sequence_is_held_until_next_chunk() {
        let mut buffer = BoundedOutputBuffer::new(100);
        buffer.append("ok\u{1b}[3");
        buffer.append("2mred\u{1b}[0m");
        assert_eq!(buffer.format(), "okred");
    }

    #[test]
    fn heredoc_mismatch_hint_names_the_delimiter() {
        let output = "bash: warning: here-document at line 1 delimited by end-of-file (wanted `EOF')";
        let hint = bash_heredoc_hint("cat <<EOF\nhi\n EOF\n", output).unwrap();
        assert!(hint.contains("closing EOF line has spaces around it"));
        let hint = bash_heredoc_hint("cat <<EOF\nhi\n", output).unwrap();
        assert!(hint.contains("never reached its closing EOF line"));
    }

    #[tokio::test]
    async fn sync_command_runs_and_reports_exit_code() {
        let dir = std::env::temp_dir();
        let parts = run_terminal_command(&dir,
        &json!({"command": "printf 'hello'; printf 'oops' >&2; exit 3"}),).await
        .unwrap();
        let ToolOutputPart::Json(value) = &parts[0] else { panic!() };
        assert_eq!(value["stdout"], "hello");
        assert_eq!(value["stderr"], "oops");
        assert_eq!(value["exitCode"], 3);
    }

    #[tokio::test]
    async fn sync_command_times_out_and_keeps_output() {
        let dir = std::env::temp_dir();
        let parts = run_terminal_command(&dir,
        &json!({"command": "printf 'started'; sleep 5", "timeout_seconds": 1}),).await
        .unwrap();
        let ToolOutputPart::Json(value) = &parts[0] else { panic!() };
        assert_eq!(value["stdout"], "started");
        assert!(value["message"].as_str().unwrap().contains("Command timed out after 1 seconds."));
        assert!(value["message"].as_str().unwrap().contains(COMMAND_TIMEOUT_HINT));
    }

    #[tokio::test]
    async fn missing_working_directory_is_named() {
        let dir = std::env::temp_dir();
        let error = run_terminal_command(&dir,
        &json!({"command": "pwd", "cwd": "definitely-not-a-directory-here"}),).await
        .unwrap_err();
        assert!(error.message.contains("Working directory"));
        assert!(error.message.contains("does not exist."));
    }

    #[test]
    fn empty_command_is_rejected() {
        assert!(parse_input(&json!({"command": ""})).is_err());
    }
}
