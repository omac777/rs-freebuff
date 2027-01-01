//! Detection of a controlling terminal that went away.
//!
//! Port of `cli/src/utils/terminal-gone.ts`.

const TERMINAL_GONE_MESSAGE: &str = r###"^(EIO|ENXIO|EPIPE): [^,']+, (write|read)$"###;
const RAW_MODE_EIO_MESSAGE: &str = "setRawMode failed with errno: 5";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TerminalGoneError {
    pub code: Option<String>,
    pub syscall: Option<String>,
    pub path: Option<String>,
    pub message: String,
}

pub fn is_terminal_gone_error(error: &TerminalGoneError) -> bool {
    if error
        .path
        .as_deref()
        .is_some_and(|path| !path.is_empty())
    {
        return false;
    }
    if error.message == RAW_MODE_EIO_MESSAGE {
        return true;
    }
    if let (Some(code), Some(syscall)) = (error.code.as_deref(), error.syscall.as_deref())
        && !code.is_empty()
        && !syscall.is_empty()
    {
        return matches!(code, "EIO" | "ENXIO" | "EPIPE")
            && matches!(syscall, "write" | "read");
    }
    regex::Regex::new(TERMINAL_GONE_MESSAGE)
        .map(|regex| regex.is_match(&error.message))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_terminal_gone_errors() {
        assert!(is_terminal_gone_error(&TerminalGoneError {
            code: Some("EIO".into()),
            syscall: Some("write".into()),
            ..Default::default()
        }));
        assert!(is_terminal_gone_error(&TerminalGoneError {
            message: "setRawMode failed with errno: 5".into(),
            ..Default::default()
        }));
        assert!(!is_terminal_gone_error(&TerminalGoneError {
            code: Some("EIO".into()),
            syscall: Some("write".into()),
            path: Some("/tmp/file".into()),
            ..Default::default()
        }));
    }
}
