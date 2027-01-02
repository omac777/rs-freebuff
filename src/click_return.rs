//! The post-click RETURN label: after an ad click, did the user come back, and
//! how long were they away? Ported from `common/src/ads/click-return.ts`.

use std::collections::HashMap;
use std::future::Future;
use std::hash::Hash;

use serde::Serialize;
use serde_json::Value;

pub const CLICK_RETURN_CLIENTS: &[&str] = &["cli", "desktop", "web"];
pub const CLICK_RETURN_OUTCOMES: &[&str] = &["returned", "not_returned", "never_left"];
pub const CLICK_RETURN_SIGNALS: &[&str] = &[
    "next_turn",
    "next_click",
    "focus",
    "visibility",
    "watch_expired",
    "leave_grace_expired",
];
const RETURN_SIGNALS: &[&str] = &["next_turn", "next_click", "focus", "visibility"];

pub const CLICK_RETURN_WATCH_MS: i64 = 30 * 60_000;
pub const CLICK_RETURN_LEAVE_GRACE_MS: i64 = 5_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ClickReturnClient {
    Cli,
    Desktop,
    Web,
}

impl ClickReturnClient {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "cli" => Some(Self::Cli),
            "desktop" => Some(Self::Desktop),
            "web" => Some(Self::Web),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cli => "cli",
            Self::Desktop => "desktop",
            Self::Web => "web",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClickReturnOutcome {
    Returned,
    NotReturned,
    NeverLeft,
}

impl ClickReturnOutcome {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "returned" => Some(Self::Returned),
            "not_returned" => Some(Self::NotReturned),
            "never_left" => Some(Self::NeverLeft),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Returned => "returned",
            Self::NotReturned => "not_returned",
            Self::NeverLeft => "never_left",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClickReturnSignal {
    NextTurn,
    NextClick,
    Focus,
    Visibility,
    WatchExpired,
    LeaveGraceExpired,
}

impl ClickReturnSignal {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "next_turn" => Some(Self::NextTurn),
            "next_click" => Some(Self::NextClick),
            "focus" => Some(Self::Focus),
            "visibility" => Some(Self::Visibility),
            "watch_expired" => Some(Self::WatchExpired),
            "leave_grace_expired" => Some(Self::LeaveGraceExpired),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::NextTurn => "next_turn",
            Self::NextClick => "next_click",
            Self::Focus => "focus",
            Self::Visibility => "visibility",
            Self::WatchExpired => "watch_expired",
            Self::LeaveGraceExpired => "leave_grace_expired",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClickReturnBody {
    pub client: ClickReturnClient,
    pub outcome: ClickReturnOutcome,
    pub signal: ClickReturnSignal,
    pub away_ms: Option<i64>,
}

pub type ClickReturnReport = ClickReturnBody;

/// The report body without the impression reference.
pub struct ParsedClickReturn {
    pub client: ClickReturnClient,
    pub outcome: ClickReturnOutcome,
    pub signal: ClickReturnSignal,
    pub away_ms: Option<i64>,
}

fn is_js_integer_number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64().filter(|value| value.fract() == 0.0),
        _ => None,
    }
}

/// The report, or None when it is not internally consistent. Rejects rather
/// than clamps: a clamped `awayMs` would be a fabricated label value.
pub fn parse_click_return_body(body: &Value) -> Option<ParsedClickReturn> {
    let raw = body.as_object()?;
    let client = raw.get("client")?.as_str().and_then(ClickReturnClient::parse)?;
    let outcome = raw
        .get("outcome")?
        .as_str()
        .and_then(ClickReturnOutcome::parse)?;
    let signal = raw
        .get("signal")?
        .as_str()
        .and_then(ClickReturnSignal::parse)?;
    let away_value = raw.get("awayMs");
    match outcome {
        ClickReturnOutcome::Returned => {
            if !RETURN_SIGNALS.contains(&signal.as_str()) {
                return None;
            }
            if signal == ClickReturnSignal::NextTurn && client != ClickReturnClient::Cli {
                return None;
            }
            if (signal == ClickReturnSignal::Focus || signal == ClickReturnSignal::Visibility)
                && client == ClickReturnClient::Cli
            {
                return None;
            }
            let away = away_value.and_then(is_js_integer_number)?;
            if away < 0.0 || away > CLICK_RETURN_WATCH_MS as f64 {
                return None;
            }
            Some(ParsedClickReturn {
                client,
                outcome,
                signal,
                away_ms: Some(away as i64),
            })
        }
        ClickReturnOutcome::NotReturned => {
            if !matches!(away_value, None | Some(Value::Null)) {
                return None;
            }
            if signal != ClickReturnSignal::WatchExpired {
                return None;
            }
            Some(ParsedClickReturn {
                client,
                outcome,
                signal,
                away_ms: None,
            })
        }
        ClickReturnOutcome::NeverLeft => {
            if !matches!(away_value, None | Some(Value::Null)) {
                return None;
            }
            if signal != ClickReturnSignal::LeaveGraceExpired || client == ClickReturnClient::Cli {
                return None;
            }
            Some(ParsedClickReturn {
                client,
                outcome,
                signal,
                away_ms: None,
            })
        }
    }
}

struct Pending<Key> {
    key: Key,
    clicked_at: i64,
    has_left: bool,
}

/// One pending click at a time, clock injected. Timers are scheduled by the
/// caller from the deadline methods and pass the generation they armed with.
pub struct ClickReturnWatcher<Key> {
    client: ClickReturnClient,
    watch_ms: i64,
    leave_grace_ms: i64,
    requires_leave: bool,
    generation: u64,
    pending: Option<Pending<Key>>,
}

impl<Key> ClickReturnWatcher<Key> {
    pub fn new(client: ClickReturnClient) -> Self {
        Self::with_timing(client, None, None)
    }

    pub fn with_timing(
        client: ClickReturnClient,
        watch_ms: Option<i64>,
        leave_grace_ms: Option<i64>,
    ) -> Self {
        Self {
            client,
            watch_ms: watch_ms.unwrap_or(CLICK_RETURN_WATCH_MS),
            leave_grace_ms: leave_grace_ms.unwrap_or(CLICK_RETURN_LEAVE_GRACE_MS),
            requires_leave: client != ClickReturnClient::Cli,
            generation: 0,
            pending: None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn body(
        &self,
        outcome: ClickReturnOutcome,
        signal: ClickReturnSignal,
        away_ms: Option<i64>,
    ) -> ClickReturnBody {
        ClickReturnBody {
            client: self.client,
            outcome,
            signal,
            away_ms,
        }
    }

    fn settle_return(
        &mut self,
        clicked_at: i64,
        signal: ClickReturnSignal,
        now: i64,
    ) -> ClickReturnBody {
        if now - clicked_at >= self.watch_ms {
            return self.body(
                ClickReturnOutcome::NotReturned,
                ClickReturnSignal::WatchExpired,
                None,
            );
        }
        let elapsed = (now - clicked_at).clamp(0, self.watch_ms);
        self.body(ClickReturnOutcome::Returned, signal, Some(elapsed))
    }

    /// A click happened. Any click still pending resolves as `next_click`
    /// (or `watch_expired` if its deadline already passed).
    pub fn click(
        &mut self,
        key: Key,
        now: i64,
    ) -> Option<(Key, ClickReturnReport)> {
        let previous = self.pending.take().map(|pending| {
            let body =
                self.settle_return(pending.clicked_at, ClickReturnSignal::NextClick, now);
            (pending.key, body)
        });
        self.generation += 1;
        self.pending = Some(Pending {
            key,
            clicked_at: now,
            has_left: !self.requires_leave,
        });
        previous
    }

    /// Desktop/Web: the window blurred or the document hid.
    pub fn left(&mut self) {
        if let Some(pending) = self.pending.as_mut()
            && !pending.has_left
        {
            pending.has_left = true;
        }
    }

    /// The user is back. On Desktop/Web a return before any leave is ignored.
    pub fn back(
        &mut self,
        signal: ClickReturnSignal,
        now: i64,
    ) -> Option<(Key, ClickReturnReport)> {
        let pending = self.pending.as_ref()?;
        if !pending.has_left {
            return None;
        }
        let is_next_turn = signal == ClickReturnSignal::NextTurn;
        if is_next_turn == self.requires_leave {
            return None;
        }
        if signal == ClickReturnSignal::WatchExpired
            || signal == ClickReturnSignal::LeaveGraceExpired
        {
            return None;
        }
        let clicked_at = pending.clicked_at;
        let body = self.settle_return(clicked_at, signal, now);
        let pending = self.pending.take()?;
        Some((pending.key, body))
    }

    /// The watch timer fired. `generation` is the value from
    /// [`ClickReturnWatcher::generation`] when the timer was armed.
    pub fn watch_expired(
        &mut self,
        generation: u64,
        _now: i64,
    ) -> Option<(Key, ClickReturnReport)> {
        if self.generation != generation {
            return None;
        }
        let pending = self.pending.take()?;
        Some((
            pending.key,
            self.body(
                ClickReturnOutcome::NotReturned,
                ClickReturnSignal::WatchExpired,
                None,
            ),
        ))
    }

    /// The leave-grace timer fired.
    pub fn grace_expired(
        &mut self,
        generation: u64,
        _now: i64,
    ) -> Option<(Key, ClickReturnReport)> {
        if self.generation != generation {
            return None;
        }
        let pending = self.pending.as_ref()?;
        if pending.has_left || !self.requires_leave {
            return None;
        }
        let pending = self.pending.take()?;
        Some((
            pending.key,
            self.body(
                ClickReturnOutcome::NeverLeft,
                ClickReturnSignal::LeaveGraceExpired,
                None,
            ),
        ))
    }

    /// Drop the pending click without reporting it (unmount, logout).
    pub fn dispose(&mut self) {
        self.pending = None;
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn watch_deadline(&self) -> Option<i64> {
        self.pending
            .as_ref()
            .map(|pending| pending.clicked_at + self.watch_ms)
    }

    pub fn grace_deadline(&self) -> Option<i64> {
        let pending = self.pending.as_ref()?;
        if !self.requires_leave || pending.has_left {
            return None;
        }
        Some(pending.clicked_at + self.leave_grace_ms)
    }
}

/// Holds a return report until that click's own acknowledgement has settled.
pub struct ClickAckGate<Key: Eq + Hash + Clone + Send + 'static> {
    acks: HashMap<Key, tokio::sync::watch::Receiver<bool>>,
}

impl<Key: Eq + Hash + Clone + Send + 'static> Default for ClickAckGate<Key> {
    fn default() -> Self {
        Self::new()
    }
}

impl<Key: Eq + Hash + Clone + Send + 'static> ClickAckGate<Key> {
    pub fn new() -> Self {
        Self {
            acks: HashMap::new(),
        }
    }

    pub fn track<F>(&mut self, key: Key, ack: F)
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let (sender, receiver) = tokio::sync::watch::channel(false);
        self.acks.insert(key, receiver);
        tokio::spawn(async move {
            ack.await;
            let _ = sender.send(true);
        });
    }

    pub fn after<F>(&mut self, key: Key, report: F)
    where
        F: FnOnce() + Send + 'static,
    {
        let ack = self.acks.remove(&key);
        match ack {
            None => report(),
            Some(mut receiver) => {
                tokio::spawn(async move {
                    if !*receiver.borrow() {
                        let _ = receiver.changed().await;
                    }
                    report();
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_consistent_reports_only() {
        let returned = json!({
            "client": "cli",
            "outcome": "returned",
            "signal": "next_turn",
            "awayMs": 1200
        });
        let parsed = parse_click_return_body(&returned).expect("valid");
        assert_eq!(parsed.away_ms, Some(1200));
        assert_eq!(parsed.signal, ClickReturnSignal::NextTurn);

        let mut wrong_client = returned.clone();
        wrong_client["client"] = json!("web");
        assert!(parse_click_return_body(&wrong_client).is_none());

        let mut bad_away = returned.clone();
        bad_away["awayMs"] = json!(CLICK_RETURN_WATCH_MS + 1);
        assert!(parse_click_return_body(&bad_away).is_none());

        let mut fractional = returned.clone();
        fractional["awayMs"] = json!(12.5);
        assert!(parse_click_return_body(&fractional).is_none());

        let expired = json!({
            "client": "desktop",
            "outcome": "not_returned",
            "signal": "watch_expired",
            "awayMs": null
        });
        assert!(parse_click_return_body(&expired).is_some());

        let never_left = json!({
            "client": "web",
            "outcome": "never_left",
            "signal": "leave_grace_expired"
        });
        assert!(parse_click_return_body(&never_left).is_some());
    }

    #[test]
    fn watcher_resolves_next_click_and_deadline() {
        let mut watcher = ClickReturnWatcher::new(ClickReturnClient::Cli);
        assert!(watcher.click("a", 1_000).is_none());
        let generation = watcher.generation();
        let (key, report) = watcher.click("b", 2_000).expect("previous click settled");
        assert_eq!(key, "a");
        assert_eq!(report.outcome, ClickReturnOutcome::Returned);
        assert_eq!(report.signal, ClickReturnSignal::NextClick);
        assert_eq!(report.away_ms, Some(1_000));
        assert!(watcher.back(ClickReturnSignal::NextTurn, 3_000).is_some());
        assert!(watcher.click("c", 10_000).is_none());
        let (key, report) = watcher
            .watch_expired(watcher.generation(), 10_000 + CLICK_RETURN_WATCH_MS)
            .expect("watch expiry");
        assert_eq!(key, "c");
        assert_eq!(report.outcome, ClickReturnOutcome::NotReturned);
        assert!(watcher.watch_expired(generation, 0).is_none());
    }

    #[test]
    fn desktop_requires_leave_and_reports_never_left() {
        let mut watcher = ClickReturnWatcher::new(ClickReturnClient::Desktop);
        watcher.click("k", 1_000);
        // Returning before leaving is ignored.
        assert!(watcher.back(ClickReturnSignal::Focus, 1_200).is_none());
        let grace_gen = watcher.generation();
        let (key, report) = watcher
            .grace_expired(grace_gen, 1_000 + CLICK_RETURN_LEAVE_GRACE_MS)
            .expect("never left");
        assert_eq!(key, "k");
        assert_eq!(report.outcome, ClickReturnOutcome::NeverLeft);
        watcher.click("k2", 2_000);
        watcher.left();
        assert!(watcher.grace_expired(watcher.generation(), 2_100).is_none());
        let (key, report) = watcher.back(ClickReturnSignal::Focus, 2_500).expect("back");
        assert_eq!(key, "k2");
        assert_eq!(report.outcome, ClickReturnOutcome::Returned);
        assert_eq!(report.signal, ClickReturnSignal::Focus);
    }
}
