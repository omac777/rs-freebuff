//! Interactive normal login screen ported from `cli/src/components/login-modal.tsx`
//! and its hooks. Linux and macOS only; Windows/WSL open is not supported.
//!
//! The screen waits for Enter, asks for a login URL, opens the browser, shows
//! the URL, copies it with `c`, and polls until the user approves or the code
//! expires. `freebuff login` stays the plain-text fallback.

use std::io::{self, IsTerminal, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use crossterm::cursor::{Hide, MoveTo, Show};
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::queue;
use crossterm::style::{Color, Print, ResetColor, SetForegroundColor};
use crossterm::terminal::{
    Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode,
    enable_raw_mode, size,
};

use crate::clipboard::{
    CopyResult, copy_text_to_clipboard, failure_message, is_remote_session, unverified_message,
};
use crate::config::Config;
use crate::download::ClientConfig;
use crate::login::{
    LoginError, LoginOutcome, LoginUrl, POLL_INTERVAL, POLL_TIMEOUT, PollResult,
    generate_login_url, poll_login_status, random_uuid_v4, save_credentials,
};
use crate::loopback::{start_login_loopback, login_loopback_supported};
use crate::open_url::safe_open;

enum WorkerEvent {
    LoginReady(LoginUrl),
    LoginFailed(String),
    Poll(PollResult),
}

struct TerminalGuard;

impl TerminalGuard {
    fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        execute!(io::stdout(), EnterAlternateScreen, Hide)?;
        Ok(Self)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = execute!(io::stdout(), ResetColor, Show, LeaveAlternateScreen);
        let _ = disable_raw_mode();
    }
}

struct ScreenState<'a> {
    loading: bool,
    error: Option<String>,
    login: Option<LoginUrl>,
    has_opened_browser: bool,
    has_invalid_credentials: bool,
    copy_message: Option<String>,
    just_copied: bool,
    copy_deadline: Option<Instant>,
    timed_out: bool,
    remote: bool,
    _marker: std::marker::PhantomData<&'a ()>,
}

impl ScreenState<'_> {
    fn copy_text(&mut self) -> &str {
        self.login
            .as_ref()
            .map(|login| login.login_url.as_str())
            .unwrap_or("")
    }
}

fn draw(state: &mut ScreenState<'_>, out: &mut impl Write) -> io::Result<()> {
    if state
        .copy_deadline
        .is_some_and(|deadline| Instant::now() >= deadline)
    {
        state.copy_message = None;
        state.just_copied = false;
        state.copy_deadline = None;
    }
    let (cols, _) = size().unwrap_or((80, 24));
    queue!(out, MoveTo(0, 0), Clear(ClearType::All))?;

    if state.has_invalid_credentials {
        queue!(
            out,
            SetForegroundColor(Color::Yellow),
            Print("⚠ We found an API key but it appears to be invalid. Please log in again to continue.\n\n"),
            ResetColor
        )?;
    }
    queue!(
        out,
        SetForegroundColor(Color::Cyan),
        Print("Freebuff"),
        ResetColor,
        Print("\n\n")
    )?;

    if state.loading {
        queue!(out, Print("Loading...\n"))?;
    }
    if let Some(error) = &state.error {
        queue!(
            out,
            SetForegroundColor(Color::Red),
            Print(format!("Error: {error}\n")),
            ResetColor,
            Print("Please restart the CLI and try again\n")
        )?;
    }
    if !state.loading && state.error.is_none() && !state.has_opened_browser {
        queue!(
            out,
            SetForegroundColor(Color::Green),
            Print("Press ENTER to login...\n"),
            ResetColor
        )?;
    }
    if !state.loading && state.error.is_none() && state.has_opened_browser && state.login.is_some()
    {
        let login_url = state.login.as_ref().map(|l| l.login_url.clone()).unwrap_or_default();
        queue!(out, Print("Open this URL in your browser to login:\n\n"))?;
        queue!(
            out,
            SetForegroundColor(if state.just_copied {
                Color::Green
            } else {
                Color::Cyan
            }),
            Print(format!("{login_url}\n")),
            ResetColor
        )?;
        if login_url.len() as u16 > cols {
            queue!(
                out,
                SetForegroundColor(Color::Yellow),
                Print("⚠ The link wraps across lines — clicking it will cut it off. Press c to copy the full link instead.\n"),
                ResetColor
            )?;
        }
        if state.just_copied {
            queue!(out, Print("[ ✓ Copied! ]\n\n"))?;
        } else {
            queue!(out, Print("[ Copy link (c) ]\n\n"))?;
        }
        queue!(out, Print("Waiting for login...\n"))?;
        if state.remote {
            queue!(out, Print("Tip: Can't copy? Exit and run freebuff login instead.\n"))?;
        }
        if let Some(message) = &state.copy_message {
            queue!(out, SetForegroundColor(Color::Yellow), Print(format!("{message}\n")), ResetColor)?;
        }
    }
    out.flush()
}

fn is_ctrl_c(code: KeyCode, modifiers: KeyModifiers) -> bool {
    modifiers.contains(KeyModifiers::CONTROL) && code == KeyCode::Char('c')
}

fn is_plain_enter(code: KeyCode) -> bool {
    code == KeyCode::Enter
}

fn is_copy_key(code: KeyCode, modifiers: KeyModifiers) -> bool {
    code == KeyCode::Char('c') && modifiers.is_empty()
}

/// Run the interactive login screen. Returns when login succeeds, the code
/// times out (after the user closes the screen), or the user cancels.
pub async fn run_normal_login<E>(
    config: &Config,
    base_url: &str,
    client: &ClientConfig,
    get_env: E,
    fingerprint_id: &str,
    has_invalid_credentials: bool,
) -> Result<LoginOutcome, LoginError>
where
    E: Fn(&str) -> Option<String> + Send + Sync + 'static,
{
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(LoginError::NotInteractive);
    }
    let env = Arc::new(get_env);
    let env_for_state = Arc::clone(&env);
    let remote = is_remote_session(&*env);
    let platform = if std::env::consts::OS == "macos" {
        "darwin"
    } else {
        std::env::consts::OS
    };
    let confirm_base = base_url.trim_end_matches('/').to_string();

    let guard = TerminalGuard::enter().map_err(LoginError::Io)?;
    let (tx, rx) = mpsc::channel::<WorkerEvent>();
    let cancel = Arc::new(AtomicBool::new(false));
    let mut loopback = None;
    let mut poll_started = false;
    let mut state = ScreenState {
        loading: false,
        error: None,
        login: None,
        has_opened_browser: false,
        has_invalid_credentials,
        copy_message: None,
        just_copied: false,
        copy_deadline: None,
        timed_out: false,
        remote,
        _marker: std::marker::PhantomData,
    };

    let mut out = io::stdout();
    draw(&mut state, &mut out).map_err(LoginError::Io)?;

    loop {
        // Worker messages first, then keyboard.
        while let Ok(event) = rx.try_recv() {
            match event {
                WorkerEvent::LoginReady(login) => {
                    state.loading = false;
                    state.has_opened_browser = true;
                    state.error = None;
                    if login_loopback_supported(&*env, platform) {
                        loopback = start_login_loopback(
                            &login.login_url,
                            &login.fingerprint_hash,
                            POLL_TIMEOUT,
                        );
                    }
                    let launch_url = loopback
                        .as_ref()
                        .map(|server| server.launch_url().to_string())
                        .unwrap_or_else(|| login.login_url.clone());
                    let _ = safe_open(&launch_url, &*env);
                    if !poll_started {
                        poll_started = true;
                        let poll_tx = tx.clone();
                        let poll_base = confirm_base.clone();
                        let poll_fp = fingerprint_id.to_string();
                        let poll_hash = login.fingerprint_hash.clone();
                        let poll_expires = login.expires_at.clone();
                        let poll_client = client.clone();
                        let poll_env = Arc::clone(&env);
                        let poll_cancel = Arc::clone(&cancel);
                        tokio::spawn(async move {
                            let result = poll_login_status(
                                &poll_base,
                                &poll_fp,
                                &poll_hash,
                                &poll_expires,
                                &poll_client,
                                &*poll_env,
                                POLL_INTERVAL,
                                POLL_TIMEOUT,
                                || !poll_cancel.load(Ordering::SeqCst),
                            )
                            .await;
                            let _ = poll_tx.send(WorkerEvent::Poll(result));
                        });
                    }
                    state.login = Some(login);
                }
                WorkerEvent::LoginFailed(message) => {
                    state.loading = false;
                    state.error = Some(message);
                }
                WorkerEvent::Poll(PollResult::Success { user, .. }) => {
                    save_credentials(config, &user)?;
                    drop(loopback);
                    drop(guard);
                    return Ok(LoginOutcome::Success);
                }
                WorkerEvent::Poll(PollResult::Timeout) => {
                    state.error = Some("Login timed out. Please try again.".to_string());
                    state.timed_out = true;
                }
                WorkerEvent::Poll(PollResult::Aborted) => {}
            }
        }
        draw(&mut state, &mut out).map_err(LoginError::Io)?;

        if event::poll(Duration::from_millis(100)).map_err(LoginError::Io)?
            && let Event::Key(key) = event::read().map_err(LoginError::Io)?
            && key.kind == KeyEventKind::Press
        {
            if is_ctrl_c(key.code, key.modifiers) {
                cancel.store(true, Ordering::SeqCst);
                drop(loopback);
                return if state.timed_out {
                    Ok(LoginOutcome::Timeout)
                } else {
                    Ok(LoginOutcome::Aborted)
                };
            }
            if is_plain_enter(key.code)
                && !state.has_opened_browser
                && !state.loading
                && state.error.is_none()
            {
                state.loading = true;
                state.error = None;
                let gen_tx = tx.clone();
                let gen_base = confirm_base.clone();
                let gen_fp = fingerprint_id.to_string();
                let gen_client = client.clone();
                let gen_env = Arc::clone(&env);
                let flow_id = random_uuid_v4();
                tokio::spawn(async move {
                    match generate_login_url(
                        &gen_base,
                        &gen_fp,
                        &gen_client,
                        &*gen_env,
                        Some(&flow_id),
                    )
                    .await
                    {
                        Ok(login) => {
                            let _ = gen_tx.send(WorkerEvent::LoginReady(login));
                        }
                        Err(error) => {
                            let _ = gen_tx.send(WorkerEvent::LoginFailed(error.to_string()));
                        }
                    }
                });
            }
            if is_copy_key(key.code, key.modifiers)
                && state.login.is_some()
                && state.has_opened_browser
            {
                let login_url = state.copy_text().to_string();
                let result = copy_text_to_clipboard(&login_url, &*env_for_state);
                let (message, seconds) = match result {
                    CopyResult::Copied => ("✓ URL copied to clipboard!".to_string(), 3),
                    CopyResult::Unverified => {
                        (unverified_message(&*env_for_state).to_string(), 6)
                    }
                    CopyResult::Failed => (failure_message(&*env_for_state).to_string(), 6),
                };
                state.just_copied = result == CopyResult::Copied;
                state.copy_message = Some(message);
                state.copy_deadline = Some(Instant::now() + Duration::from_secs(seconds));
            }
        }
    }
}
