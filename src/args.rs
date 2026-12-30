use std::path::PathBuf;

pub const HELP: &str = "\
Usage: freebuff [options] [command]

Freebuff - Free AI coding assistant

Arguments:
  command                       Command to run: login, doctor, or /import to
                                review your local setup (choices: \"login\",
                                \"doctor\", \"/import\")

Options:
  -v, --version                 Print the CLI version
  --continue [conversation-id]  Continue from a previous conversation
                                (optionally specify a conversation id)
  --cwd <directory>             Set the working directory (default: current
                                directory)
  --trust-agents                Load this repository's .agents files and
                                mcp.json without asking (for CI)
  -h, --help                    Show this help message";

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Args {
    pub command: Option<Command>,
    pub continue_flag: bool,
    pub continue_id: Option<String>,
    pub cwd: Option<PathBuf>,
    pub trust_agents: bool,
    pub help: bool,
    pub version: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Login,
    Doctor,
    Import,
}

impl Command {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "login" => Some(Self::Login),
            "doctor" => Some(Self::Doctor),
            "/import" => Some(Self::Import),
            _ => None,
        }
    }
}

fn set_continue_id(parsed: &mut Args, value: &str) {
    let trimmed = value.trim();
    parsed.continue_id = if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    };
}

pub fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Args, String> {
    let mut parsed = Args::default();
    let mut iter = args.into_iter();

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => parsed.help = true,
            "-v" | "--version" => parsed.version = true,
            "--trust-agents" => parsed.trust_agents = true,
            "--cwd" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "option '--cwd <directory>' requires a value".to_string())?;
                parsed.cwd = Some(PathBuf::from(value));
            }
            "--continue" => {
                parsed.continue_flag = true;
                // The conversation id is optional. Take the next arg only when
                // it is not another option.
                if let Some(next) = iter.next()
                    && !next.starts_with('-')
                {
                    set_continue_id(&mut parsed, &next);
                }
            }
            other if other.starts_with("--cwd=") => {
                parsed.cwd = Some(PathBuf::from(&other["--cwd=".len()..]));
            }
            other if other.starts_with("--continue=") => {
                parsed.continue_flag = true;
                set_continue_id(&mut parsed, &other["--continue=".len()..]);
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown option '{other}'"));
            }
            other => {
                if parsed.command.is_some() {
                    return Err(format!("unexpected argument '{other}'"));
                }
                parsed.command = Some(
                    Command::parse(other)
                        .ok_or_else(|| format!("invalid command '{other}'"))?,
                );
            }
        }
    }

    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(values: &[&str]) -> Result<Args, String> {
        parse_args(values.iter().map(|value| (*value).to_string()))
    }

    #[test]
    fn help_flag_prints_help() {
        let args = parse(&["--help"]).expect("valid args");
        assert!(args.help);
    }

    #[test]
    fn version_short_flag_sets_version() {
        let args = parse(&["-v"]).expect("valid args");
        assert!(args.version);
    }

    #[test]
    fn login_command_is_recognized() {
        let args = parse(&["login"]).expect("valid args");
        assert_eq!(args.command, Some(Command::Login));
    }

    #[test]
    fn import_command_is_recognized() {
        let args = parse(&["/import"]).expect("valid args");
        assert_eq!(args.command, Some(Command::Import));
    }

    #[test]
    fn invalid_command_is_rejected() {
        let err = parse(&["nope"]).expect_err("invalid command must fail");
        assert_eq!(err, "invalid command 'nope'");
    }

    #[test]
    fn cwd_takes_separate_value() {
        let args = parse(&["--cwd", "/tmp/project"]).expect("valid args");
        assert_eq!(args.cwd, Some(PathBuf::from("/tmp/project")));
    }

    #[test]
    fn cwd_accepts_equals_form() {
        let args = parse(&["--cwd=/tmp/project"]).expect("valid args");
        assert_eq!(args.cwd, Some(PathBuf::from("/tmp/project")));
    }

    #[test]
    fn cwd_without_value_is_rejected() {
        let err = parse(&["--cwd"]).expect_err("missing value must fail");
        assert_eq!(err, "option '--cwd <directory>' requires a value");
    }

    #[test]
    fn continue_accepts_conversation_id() {
        let args = parse(&["--continue", "2026-12-29T08-30-04.211Z"]).expect("valid args");
        assert!(args.continue_flag);
        assert_eq!(
            args.continue_id.as_deref(),
            Some("2026-12-29T08-30-04.211Z")
        );
    }

    #[test]
    fn continue_without_id_has_no_id() {
        let args = parse(&["--continue"]).expect("valid args");
        assert!(args.continue_flag);
        assert_eq!(args.continue_id, None);
    }

    #[test]
    fn continue_id_is_trimmed_and_blank_is_dropped() {
        let args = parse(&["--continue=  abc  "]).expect("valid args");
        assert_eq!(args.continue_id.as_deref(), Some("abc"));
        let blank = parse(&["--continue="]).expect("valid args");
        assert_eq!(blank.continue_id, None);
    }

    #[test]
    fn continue_before_option_keeps_option_visible() {
        let args = parse(&["--continue", "--trust-agents"]).expect("valid args");
        assert!(args.continue_flag);
        assert!(args.trust_agents);
        assert_eq!(args.continue_id, None);
    }

    #[test]
    fn unknown_option_is_rejected() {
        let err = parse(&["--bogus"]).expect_err("unknown option must fail");
        assert_eq!(err, "unknown option '--bogus'");
    }
}
