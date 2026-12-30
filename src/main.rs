use std::env;
use std::io::Write;
use std::process::ExitCode;
use std::time::Duration;

use freebuff::args::{Command as CliCommand, HELP, parse_args};
use freebuff::config::{Config, DEFAULT_PACKAGE_NAME, home_dir_from_env};
use freebuff::display::{format_bytes, progress_bar};
use freebuff::download::{ClientConfig, Progress};
use freebuff::launcher::{LaunchContext, ensure_binary_ready, spawn_installed_binary};
use freebuff::target::{
    arch_from_rust_arch, detect_machine_has_avx2, platform_from_rust_os, probe_cpu_avx2,
};

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn main() -> ExitCode {
    let raw_args: Vec<String> = env::args().skip(1).collect();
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
            eprintln!("login: not implemented yet");
            return ExitCode::from(1);
        }
        Some(CliCommand::Doctor) => {
            eprintln!("doctor: not implemented yet");
            return ExitCode::from(1);
        }
        Some(CliCommand::Import) => {
            eprintln!("/import: not implemented yet");
            return ExitCode::from(1);
        }
        None => {}
    }

    match run_agent(&raw_args) {
        Ok(status) => ExitCode::from(status.code().unwrap_or(1).clamp(0, 255) as u8),
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(1)
        }
    }
}

fn run_agent(raw_args: &[String]) -> Result<std::process::ExitStatus, Box<dyn std::error::Error>> {
    let Some(platform) = platform_from_rust_os(env::consts::OS) else {
        return Err(format!("Unsupported platform: {} {}", env::consts::OS, env::consts::ARCH).into());
    };
    let Some(arch) = arch_from_rust_arch(env::consts::ARCH) else {
        return Err(format!("Unsupported platform: {} {}", env::consts::OS, env::consts::ARCH).into());
    };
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
        timeout: Duration::from_millis(config.download_request_timeout_ms),
        max_redirects: 10,
    };
    let has_avx2 = detect_machine_has_avx2(platform, arch, probe_cpu_avx2);
    let context = LaunchContext {
        config: &config,
        client: &client,
        package_name: DEFAULT_PACKAGE_NAME,
        platform,
        arch,
        wrapper_version: Some(VERSION),
        own_checksums: None,
        has_avx2,
    };

    ensure_binary_ready(&context, &get_env, print_progress)?;
    eprintln!();

    let status = spawn_installed_binary(&config, raw_args)?;
    Ok(status)
}

fn print_progress(progress: Progress) {
    match progress.total_bytes {
        Some(total) if total > 0 => {
            let percent = progress
                .downloaded_bytes
                .saturating_mul(100)
                .checked_div(total)
                .unwrap_or(0)
                .min(100) as u32;
            eprint!(
                "\rDownloading... {} {percent}% of {}",
                progress_bar(percent, 30),
                format_bytes(total)
            );
        }
        _ => eprint!(
            "\rDownloading... {}",
            format_bytes(progress.downloaded_bytes)
        ),
    }
    let _ = std::io::stderr().flush();
}
