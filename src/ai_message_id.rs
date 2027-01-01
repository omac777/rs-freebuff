//! Streamed AI message identifiers.
//! Ported from `cli/src/utils/ai-message-id.ts`.

use std::sync::atomic::{AtomicU64, Ordering};

pub const AI_MESSAGE_ID_PREFIX: &str = "ai-";

static COUNTER: AtomicU64 = AtomicU64::new(0);

pub fn generate_ai_message_id() -> String {
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    let count = COUNTER.fetch_add(1, Ordering::Relaxed);
    let random = std::collections::hash_map::DefaultHasher::new();
    use std::hash::{Hash, Hasher};
    let mut hasher = random;
    count.hash(&mut hasher);
    millis.hash(&mut hasher);
    format!("{AI_MESSAGE_ID_PREFIX}{millis}-{:x}", hasher.finish())
}
