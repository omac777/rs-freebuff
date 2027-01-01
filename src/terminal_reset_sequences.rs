//! Terminal reset escape sequences shared by cleanup handlers.

pub const TERMINAL_RESET_SEQUENCES: &str = concat!(
    "\u{1b}[?1049l",
    "\u{1b}[?1000l",
    "\u{1b}[?1002l",
    "\u{1b}[?1003l",
    "\u{1b}[?1006l",
    "\u{1b}[?1004l",
    "\u{1b}[?2004l",
    "\u{1b}[<u",
    "\u{1b}[>4;0m",
    "\u{1b}[?25h"
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resets_modes_and_shows_cursor() {
        assert!(TERMINAL_RESET_SEQUENCES.ends_with("\u{1b}[?25h"));
        assert!(TERMINAL_RESET_SEQUENCES.contains("\u{1b}[?1049l"));
    }
}
