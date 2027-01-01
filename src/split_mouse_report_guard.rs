//! Guard that keeps split SGR mouse reports out of the input box.
//!
//! Port of `cli/src/utils/split-mouse-report-guard.ts`. The renderer input
//! handler hooks are not available in this crate; only the guard state machine
//! and parser timeout helper are ported.

const FLUSHED_CSI: &str = "\u{1b}[";
const REST_OF_REPORT_WINDOW_MS: i64 = 2_000;
pub const STDIN_PARSER_TIMEOUT_MS: f64 = 100.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ReportBody {
    field: u8,
    digits: bool,
}

type NowFn = Box<dyn FnMut() -> i64>;

pub struct SplitMouseReportGuard {
    now: NowFn,
    armed_at: Option<i64>,
    body: Option<ReportBody>,
}

impl Default for SplitMouseReportGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl SplitMouseReportGuard {
    pub fn new() -> Self {
        Self::with_clock(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_millis() as i64)
                .unwrap_or(0)
        })
    }

    pub fn with_clock(now: impl FnMut() -> i64 + 'static) -> Self {
        Self {
            now: Box::new(now),
            armed_at: None,
            body: None,
        }
    }

    /// True when the input is part of a split mouse report and must not be typed.
    pub fn handle_input(&mut self, sequence: &str) -> bool {
        if sequence == FLUSHED_CSI {
            self.armed_at = Some((self.now)());
            self.body = None;
            return false;
        }
        if self.body.is_some() {
            return self.continue_body(sequence);
        }
        let Some(armed_at) = self.armed_at.take() else {
            return false;
        };
        if sequence != "<" || (self.now)() - armed_at > REST_OF_REPORT_WINDOW_MS {
            return false;
        }
        self.body = Some(ReportBody {
            field: 0,
            digits: false,
        });
        true
    }

    fn continue_body(&mut self, sequence: &str) -> bool {
        let Some(body) = self.body else {
            return false;
        };
        if sequence.len() == 1
            && let Some(ch) = sequence.chars().next()
            && ch.is_ascii_digit()
        {
            self.body = Some(ReportBody {
                field: body.field,
                digits: true,
            });
            return true;
        }
        if sequence == ";" && body.digits && body.field < 2 {
            self.body = Some(ReportBody {
                field: body.field + 1,
                digits: false,
            });
            return true;
        }
        self.body = None;
        matches!(sequence, "M" | "m") && body.digits && body.field == 2
    }
}

/// Give split sequences longer to arrive before the parser flushes them.
pub fn effective_parser_timeout_ms(current: Option<f64>) -> f64 {
    match current {
        Some(value) if value.is_finite() => value.max(STDIN_PARSER_TIMEOUT_MS),
        _ => STDIN_PARSER_TIMEOUT_MS,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swallows_split_report() {
        let mut guard = SplitMouseReportGuard::with_clock(|| 1_000);
        assert!(!guard.handle_input("\u{1b}["));
        assert!(guard.handle_input("<"));
        assert!(guard.handle_input("3"));
        assert!(guard.handle_input("5"));
        assert!(guard.handle_input(";"));
        assert!(guard.handle_input("7"));
        assert!(guard.handle_input("6"));
        assert!(guard.handle_input(";"));
        assert!(guard.handle_input("4"));
        assert!(guard.handle_input("0"));
        assert!(guard.handle_input("M"));
        assert!(!guard.handle_input("a"));
        assert_eq!(effective_parser_timeout_ms(Some(20.0)), 100.0);
        assert_eq!(effective_parser_timeout_ms(Some(200.0)), 200.0);
    }
}
