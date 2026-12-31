use std::env;
use std::io::{IsTerminal, Write};
use std::process::ExitCode;
use std::time::Duration;

use freebuff::agent_session::{AgentSession, AgentSessionConfig, resolve_credentials};
use freebuff::args::{Args, Command as CliCommand, HELP, parse_args};
use freebuff::config::{Config, DEFAULT_PACKAGE_NAME, home_dir_from_env};
use freebuff::doctor::{
    DoctorArgs, DoctorFormat, build_report, doctor_help, format_report, parse_doctor_args,
};
use freebuff::download::ClientConfig;
use freebuff::login::{
    DEFAULT_FREEBUFF_WEB_URL, LoginOutcome, compute_fingerprint_id, read_auth_token,
    run_plain_login,
};
use freebuff::normal_login::run_normal_login;
use freebuff::target::{arch_from_rust_arch, platform_from_rust_os};
use freebuff::version::compare_versions;

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[tokio::main]
async fn main() -> ExitCode {
    let raw_args: Vec<String> = env::args().skip(1).collect();

    // `doctor` takes its own flags and must run before the normal parser.
    if raw_args.first().map(String::as_str) == Some("doctor") {
        return run_doctor_cli(&raw_args[1..]).await;
    }

    let args = match parse_args(raw_args.iter().cloned()) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("error: {message}");
            eprintln!("Run 'freebuff --help' for usage.");
            return ExitCode::from(2);
        }
    };

    if args.help {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    if args.version {
        println!("{VERSION}");
        return ExitCode::SUCCESS;
    }

    match args.command {
        Some(CliCommand::Login) => {
            return run_login_cli().await;
        }
        Some(CliCommand::Doctor) => {
            // Already handled above; keep this arm for completeness.
            return run_doctor_cli(&[]).await;
        }
        Some(CliCommand::Import) => {
            return run_import_command().await;
        }
        None => {}
    }

    match run_agent(&args).await {
        Ok(code) => code,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(1)
        }
    }
}

async fn run_import_command() -> ExitCode {
    let Ok((platform, _arch)) = platform_and_arch() else {
        eprintln!("Unsupported platform: {} {}", env::consts::OS, env::consts::ARCH);
        return ExitCode::from(1);
    };
    let get_env = |name: &str| env::var(name).ok();
    let Some(home_dir) = home_dir_from_env(get_env) else {
        eprintln!("Could not determine home directory");
        return ExitCode::from(1);
    };
    let config = Config::new(
        DEFAULT_PACKAGE_NAME,
        platform,
        &home_dir,
        std::process::id(),
        false,
    );
    let client = ClientConfig {
        user_agent: config.user_agent.clone(),
        timeout: Duration::from_millis(20_000),
        max_redirects: 10,
    };
    println!(
        "{}",
        freebuff::setup_import_local::run_import_cli(&config, &client).await
    );
    ExitCode::SUCCESS
}

async fn run_login_cli() -> ExitCode {
    let Ok((platform, _arch)) = platform_and_arch() else {
        eprintln!("Unsupported platform: {} {}", env::consts::OS, env::consts::ARCH);
        return ExitCode::from(1);
    };
    let get_env = |name: &str| env::var(name).ok();
    let Some(home_dir) = home_dir_from_env(get_env) else {
        eprintln!("Could not determine home directory");
        return ExitCode::from(1);
    };
    let config = Config::new(
        DEFAULT_PACKAGE_NAME,
        platform,
        &home_dir,
        std::process::id(),
        false,
    );
    let client = ClientConfig {
        user_agent: config.user_agent.clone(),
        timeout: Duration::from_millis(config.request_timeout_ms),
        max_redirects: 10,
    };
    let base_url = env::var("NEXT_PUBLIC_FREEBUFF_APP_URL")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_FREEBUFF_WEB_URL.to_string());
    let fingerprint_id = compute_fingerprint_id();
    match run_plain_login(
        &config,
        &base_url,
        &client,
        &get_env,
        &fingerprint_id,
    )
    .await
    {
        Ok(LoginOutcome::Success) => ExitCode::SUCCESS,
        Ok(LoginOutcome::Timeout) => {
            eprintln!("Login timed out. Please try again.");
            ExitCode::from(1)
        }
        Ok(LoginOutcome::Aborted) => {
            eprintln!("Login was aborted.");
            ExitCode::from(1)
        }
        Err(error) => {
            eprintln!("Failed to generate login URL: {error}");
            ExitCode::from(1)
        }
    }
}

fn platform_and_arch() -> Result<(&'static str, &'static str), String> {
    let platform = platform_from_rust_os(env::consts::OS)
        .ok_or_else(|| format!("Unsupported platform: {} {}", env::consts::OS, env::consts::ARCH))?;
    let arch = arch_from_rust_arch(env::consts::ARCH)
        .ok_or_else(|| format!("Unsupported platform: {} {}", env::consts::OS, env::consts::ARCH))?;
    Ok((platform, arch))
}

async fn run_agent(args: &Args) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let (platform, _arch) = platform_and_arch()?;
    let get_env = |name: &str| env::var(name).ok();
    let Some(home_dir) = home_dir_from_env(get_env) else {
        return Err("Could not determine home directory".into());
    };

    let config = Config::new(
        DEFAULT_PACKAGE_NAME,
        platform,
        &home_dir,
        std::process::id(),
        true,
    );
    let client = ClientConfig {
        user_agent: config.user_agent.clone(),
        timeout: Duration::from_millis(config.request_timeout_ms),
        max_redirects: 10,
    };

    // Normal login gate, as the reference TUI shows its modal when no login
    // exists.
    let has_token = read_auth_token(&config).is_some()
        || env::var("CODEBUFF_API_KEY")
            .ok()
            .is_some_and(|value| !value.is_empty());
    if !has_token && std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
        let base_url = env::var("NEXT_PUBLIC_FREEBUFF_APP_URL")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_FREEBUFF_WEB_URL.to_string());
        let fingerprint_id = compute_fingerprint_id();
        match run_normal_login(
            &config,
            &base_url,
            &client,
            |name: &str| env::var(name).ok(),
            &fingerprint_id,
            false,
        )
        .await
        {
            Ok(LoginOutcome::Success) => {}
            Ok(LoginOutcome::Timeout) => {
                return Err("Login timed out. Please try again.".into());
            }
            Ok(LoginOutcome::Aborted) => return Err("Login was aborted.".into()),
            Err(error) => {
                return Err(format!("Failed to generate login URL: {error}").into());
            }
        }
    }

    let Some((base_url, api_key)) = resolve_credentials(read_auth_token(&config), get_env) else {
        return Err("Not logged in. Run 'freebuff login' to sign in.".into());
    };

    let cwd = match &args.cwd {
        Some(path) if path.is_absolute() => path.clone(),
        Some(path) => env::current_dir()?.join(path),
        None => env::current_dir()?,
    };
    if !cwd.is_dir() {
        return Err(format!("Working directory does not exist: {}", cwd.display()).into());
    }

    let session_config = AgentSessionConfig::new(api_key, cwd, compute_fingerprint_id())
        .with_base_url(base_url);
    let mut session = AgentSession::new(session_config).await?;

    let stdin = std::io::stdin();
    let interactive = stdin.is_terminal();
    loop {
        if interactive {
            print!("> ");
            std::io::stdout().flush()?;
        }
        let mut line = String::new();
        let read = stdin.read_line(&mut line)?;
        if read == 0 {
            break;
        }
        let prompt = line.trim();
        if prompt.is_empty() {
            continue;
        }
        if matches!(prompt, "/exit" | "/quit") {
            break;
        }
        let result = session
            .prompt_with_callback(prompt, &mut render_agent_action)
            .await;
        if let Err(error) = result {
            eprintln!("Error: {error}");
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn render_agent_action(action: &serde_json::Value) {
    let action_type = action.get("type").and_then(serde_json::Value::as_str);
    if action_type == Some("response-chunk") {
        let Some(chunk) = action.get("chunk") else {
            return;
        };
        if let Some(text) = chunk.as_str() {
            print!("{text}");
            let _ = std::io::stdout().flush();
            return;
        }
        match chunk.get("type").and_then(serde_json::Value::as_str) {
            Some("finish") => println!(),
            Some("error") => {
                if let Some(message) = chunk.get("message").and_then(serde_json::Value::as_str) {
                    eprintln!("\nError: {message}");
                }
            }
            Some("tool_call") => {
                if let Some(name) = chunk.get("toolName").and_then(serde_json::Value::as_str) {
                    eprintln!("\n[tool] {name}");
                }
            }
            _ => {}
        }
    }
}

async fn run_doctor_cli(args: &[String]) -> ExitCode {
    let options = match parse_doctor_args(args) {
        DoctorArgs::Help => {
            print!("{}", doctor_help(DEFAULT_PACKAGE_NAME));
            return ExitCode::SUCCESS;
        }
        DoctorArgs::Options(options) => options,
    };

    let Ok((platform, _arch)) = platform_and_arch() else {
        eprintln!("Unsupported platform: {} {}", env::consts::OS, env::consts::ARCH);
        return ExitCode::from(1);
    };
    let get_env = |name: &str| env::var(name).ok();
    let Some(home_dir) = home_dir_from_env(get_env) else {
        eprintln!("Could not determine home directory");
        return ExitCode::from(1);
    };

    let config = Config::new(
        DEFAULT_PACKAGE_NAME,
        platform,
        &home_dir,
        std::process::id(),
        false,
    );

    // Use the installed binary version when known; otherwise the launcher's.
    let installed_version = freebuff::metadata::read_metadata(&config.metadata_path)
        .and_then(|metadata| metadata.version().map(str::to_string));
    let version = installed_version.as_deref().unwrap_or(VERSION);
    let launcher_version = if compare_versions(version, VERSION) < 0 {
        Some(VERSION)
    } else {
        None
    };

    let app_version = version.to_string();

    if options.format == DoctorFormat::Text {
        println!("Checking this computer (read-only)…\n");
    }

    let client = ClientConfig {
        user_agent: config.user_agent.clone(),
        timeout: Duration::from_millis(config.download_request_timeout_ms),
        max_redirects: 10,
    };
    let report = build_report(
        &config,
        platform,
        &app_version,
        launcher_version,
        &options,
        &client,
        &get_env,
    )
    .await;
    print!("{}", format_report(&report, &options, DEFAULT_PACKAGE_NAME));

    let has_error = report
        .findings
        .iter()
        .any(|item| item.severity == freebuff::doctor::Severity::Error);
    if has_error {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

