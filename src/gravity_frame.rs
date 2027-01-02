//! Gravity frames: the `gfb-1` handshake for rich HTML sidebar units.
//! Ported from `common/src/ads/gravity-frame.ts` (protocol and pure helpers).

use serde_json::{Value, json};
use url::Url;

pub const GRAVITY_SIDEBAR_FRAMES: bool = true;
pub const GFB_PROTOCOL: &str = "gfb-1";
pub const GFB_READY_TIMEOUT_MS: i64 = 4_000;
pub const GFB_MIN_HEIGHT: i64 = 40;
pub const GFB_MAX_HEIGHT: i64 = 1200;
pub const GFB_SIDEBAR_CARD_MAX_HEIGHT: i64 = 390;
pub const GFB_CLICK_COOLDOWN_MS: i64 = 1_000;

const MAX_FRAME_URL_LENGTH: usize = 2048;

pub fn gfb_ack() -> Value {
    json!({
        "__gravity": 1,
        "protocol": GFB_PROTOCOL,
        "type": "ack"
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GravitySidebarRender {
    pub mode: &'static str,
    pub frame_url: String,
}

/// A frame URL we will load: https, port 443, no credentials, bounded length.
pub fn is_safe_frame_url(value: Option<&Value>) -> bool {
    let Some(Value::String(text)) = value else {
        return false;
    };
    if text.encode_utf16().count() > MAX_FRAME_URL_LENGTH {
        return false;
    }
    let Ok(url) = Url::parse(text) else {
        return false;
    };
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return false;
    }
    url.port().map(|port| port == 443).unwrap_or(true)
}

/// Projects Gravity's `render` envelope onto the only shape the sidebar draws.
pub fn gravity_sidebar_render(value: &Value) -> Option<GravitySidebarRender> {
    let object = value.as_object()?;
    let mode = object.get("mode").and_then(Value::as_str)?;
    if mode != "iframe" {
        return None;
    }
    let frame_url = object.get("frameUrl").and_then(Value::as_str)?;
    if !is_safe_frame_url(Some(&Value::String(frame_url.to_string()))) {
        return None;
    }
    Some(GravitySidebarRender {
        mode: "iframe",
        frame_url: frame_url.to_string(),
    })
}

pub const GRAVITY_RENDER_MODES: &[&str] = &["iframe", "spec", "native", "none"];

/// What Gravity offered for a sidebar fill, before any sanitizing.
pub fn gravity_render_mode_of(value: &Value) -> &'static str {
    let Some(object) = value.as_object() else {
        return "none";
    };
    match object.get("mode").and_then(Value::as_str) {
        Some("iframe") => "iframe",
        Some("spec") => "spec",
        Some("native") => "native",
        _ => "none",
    }
}

/// `ad_impression.provider_meta` for a Gravity sidebar fill.
pub fn gravity_sidebar_provider_meta(mode: &str) -> String {
    json!({ "gravityRender": mode }).to_string()
}

pub fn clamp_frame_height(height: f64, max: Option<f64>) -> i64 {
    let ceiling = max.unwrap_or(GFB_MAX_HEIGHT as f64);
    let rounded = height.round();
    let clamped = rounded.max(GFB_MIN_HEIGHT as f64).min(ceiling);
    clamped as i64
}

#[derive(Debug, Clone, PartialEq)]
pub enum GfbMessage {
    Ready {
        height: Option<f64>,
    },
    Resize {
        height: Option<f64>,
    },
    Click {
        action: Option<String>,
    },
}

/// Reads a `gfb-1` message, or `None` unless it came from `frameWindow`.
pub fn parse_gfb_message(
    event: &Value,
    frame_window: Option<&Value>,
) -> Option<GfbMessage> {
    let frame_window = frame_window?;
    let source = event.get("source")?;
    if source != frame_window {
        return None;
    }
    let msg = event.get("data")?.as_object()?;
    if msg.get("__gravity").and_then(Value::as_i64) != Some(1)
        || msg.get("protocol").and_then(Value::as_str) != Some(GFB_PROTOCOL)
    {
        return None;
    }
    match msg.get("type").and_then(Value::as_str) {
        Some("ready") => Some(GfbMessage::Ready {
            height: finite_height(msg.get("height")),
        }),
        Some("resize") => Some(GfbMessage::Resize {
            height: finite_height(msg.get("height")),
        }),
        Some("click") => Some(GfbMessage::Click {
            action: msg
                .get("action")
                .and_then(Value::as_str)
                .map(str::to_string),
        }),
        _ => None,
    }
}

fn finite_height(value: Option<&Value>) -> Option<f64> {
    match value {
        Some(Value::Number(number)) => number.as_f64().filter(|value| value.is_finite()),
        _ => None,
    }
}

/// Decides whether a posted `click` is honoured. One gate per frame.
#[derive(Debug, Clone)]
pub struct GravityFrameClickGate {
    cooldown_ms: i64,
    last_click_at: Option<i64>,
}

impl Default for GravityFrameClickGate {
    fn default() -> Self {
        Self::new(GFB_CLICK_COOLDOWN_MS)
    }
}

impl GravityFrameClickGate {
    pub fn new(cooldown_ms: i64) -> Self {
        Self {
            cooldown_ms,
            last_click_at: None,
        }
    }

    /// `frame_focused_is_active` is true when the document's active element is
    /// the frame; `doc_has_focus` is the document focus state.
    pub fn allow(
        &mut self,
        frame_focused_is_active: bool,
        doc_has_focus: bool,
        now_ms: i64,
    ) -> bool {
        if !frame_focused_is_active || !doc_has_focus {
            return false;
        }
        if let Some(last) = self.last_click_at
            && now_ms - last < self.cooldown_ms
        {
            return false;
        }
        self.last_click_at = Some(now_ms);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_urls_and_render_envelopes() {
        assert!(is_safe_frame_url(Some(&json!("https://x.trygravity.ai/frame"))));
        assert!(!is_safe_frame_url(Some(&json!("http://x.trygravity.ai/frame"))));
        assert!(!is_safe_frame_url(Some(&json!(
            "https://user@x.trygravity.ai/frame"
        ))));
        assert!(!is_safe_frame_url(Some(&json!(42))));
        let render = gravity_sidebar_render(&json!({
            "mode": "iframe",
            "frameUrl": "https://x.trygravity.ai/f"
        }))
        .expect("render");
        assert_eq!(render.mode, "iframe");
        assert!(gravity_sidebar_render(&json!({ "mode": "iframe", "frameUrl": "http://a" })).is_none());
        assert!(gravity_sidebar_render(&json!({ "mode": "spec" })).is_none());
        assert_eq!(gravity_render_mode_of(&json!({ "mode": "native" })), "native");
        assert_eq!(gravity_render_mode_of(&json!({ "mode": "other" })), "none");
        assert_eq!(
            gravity_sidebar_provider_meta("iframe"),
            "{\"gravityRender\":\"iframe\"}"
        );
        assert_eq!(clamp_frame_height(10.4, None), GFB_MIN_HEIGHT);
        assert_eq!(clamp_frame_height(5000.6, None), GFB_MAX_HEIGHT);
        assert_eq!(clamp_frame_height(200.2, Some(150.0)), 150);
        assert_eq!(gfb_ack()["type"], "ack");
    }

    #[test]
    fn messages_require_source_and_protocol() {
        let frame = json!("window-1");
        let event = json!({
            "source": "window-1",
            "data": { "__gravity": 1, "protocol": "gfb-1", "type": "resize", "height": 120 }
        });
        assert_eq!(
            parse_gfb_message(&event, Some(&frame)),
            Some(GfbMessage::Resize {
                height: Some(120.0)
            })
        );
        let click = json!({
            "source": "window-1",
            "data": { "__gravity": 1, "protocol": "gfb-1", "type": "click", "action": "open" }
        });
        assert_eq!(
            parse_gfb_message(&click, Some(&frame)),
            Some(GfbMessage::Click {
                action: Some("open".to_string())
            })
        );
        assert_eq!(parse_gfb_message(&event, None), None);
        assert_eq!(parse_gfb_message(&event, Some(&json!("other"))), None);
        let bad = json!({
            "source": "window-1",
            "data": { "__gravity": 1, "protocol": "gfb-2", "type": "ready" }
        });
        assert_eq!(parse_gfb_message(&bad, Some(&frame)), None);
    }

    #[test]
    fn click_gate_enforces_focus_and_cooldown() {
        let mut gate = GravityFrameClickGate::default();
        assert!(!gate.allow(false, true, 1000));
        assert!(!gate.allow(true, false, 1000));
        assert!(gate.allow(true, true, 1000));
        assert!(!gate.allow(true, true, 1500));
        assert!(gate.allow(true, true, 2000));
    }
}
