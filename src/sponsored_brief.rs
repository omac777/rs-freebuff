//! Pending note carried into the next ordinary turn after a sponsored run.
//! Ported from `cli/src/utils/sponsored-brief.ts`.

use std::sync::Mutex;

static PENDING: Mutex<Option<String>> = Mutex::new(None);

pub fn set_pending_sponsored_brief(brief: Option<&str>) {
    if let Ok(mut pending) = PENDING.lock() {
        *pending = brief.map(str::to_string);
    }
}

pub fn take_pending_sponsored_brief() -> Option<String> {
    PENDING.lock().ok().and_then(|mut pending| pending.take())
}
