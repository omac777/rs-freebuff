//! Hard-blocked IP privacy signals and Tor refusal copy.
//! Ported from `common/src/util/freebuff-privacy.ts`.

pub const FREEBUFF_HARD_BLOCKED_PRIVACY_SIGNALS: [&str; 4] = ["vpn", "proxy", "tor", "res_proxy"];
pub const FREEBUFF_TOR_BLOCKED_MESSAGE: &str =
    "Freebuff is not available over Tor. Connect without Tor and try again.";

pub fn is_freebuff_hard_blocked_privacy_signal(signal: &str) -> bool {
    FREEBUFF_HARD_BLOCKED_PRIVACY_SIGNALS.contains(&signal)
}

fn signal_label(signal: &str) -> Option<&'static str> {
    match signal {
        "vpn" => Some("VPN"),
        "proxy" | "res_proxy" => Some("proxy"),
        "tor" => Some("Tor"),
        _ => None,
    }
}

pub fn format_freebuff_hard_blocked_privacy_signals(signals: &[String]) -> String {
    let mut labels: Vec<&'static str> = Vec::new();
    for signal in signals {
        if let Some(label) = signal_label(signal)
            && !labels.contains(&label)
        {
            labels.push(label);
        }
    }
    match labels.len() {
        0 => "VPN, proxy, or Tor".to_string(),
        1 => labels[0].to_string(),
        _ => {
            let last = labels[labels.len() - 1];
            format!("{} or {}", labels[..labels.len() - 1].join(", "), last)
        }
    }
}
