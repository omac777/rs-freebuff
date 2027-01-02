//! Pacing for the composer intent request, shared by Desktop and the CLI.
//! Ported from `common/src/ads/composer-intent-scheduler.ts`.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const COMPOSER_INTENT_IDLE_MS: u64 = 1_000;
pub const COMPOSER_INTENT_MIN_CHARS: usize = 3;
pub const COMPOSER_INTENT_MAX_DRAFT_CHARS: usize = 4_000;
const MAX_REMEMBERED: usize = 32;

type RequestFuture<Ad> = Pin<Box<dyn Future<Output = Option<Ad>> + Send>>;
type RequestFn<Ad> = Arc<dyn Fn(String) -> RequestFuture<Ad> + Send + Sync>;
type AnswerFn<Ad> = Arc<dyn Fn(Option<Ad>) + Send + Sync>;

struct SchedulerState<Ad> {
    answered: Vec<(String, Option<Ad>)>,
    current: String,
    generation: u64,
    in_flight: bool,
    trailing: Option<String>,
    disposed: bool,
}

impl<Ad> SchedulerState<Ad> {
    fn remember(&mut self, draft: String, ad: Option<Ad>) {
        self.answered.retain(|(key, _)| *key != draft);
        self.answered.push((draft, ad));
        if self.answered.len() > MAX_REMEMBERED {
            self.answered.remove(0);
        }
    }

    fn cached(&self, draft: &str) -> Option<Option<Ad>>
    where
        Ad: Clone,
    {
        self.answered
            .iter()
            .find(|(key, _)| key == draft)
            .map(|(_, ad)| ad.clone())
    }
}

pub struct ComposerIntentScheduler<Ad: Clone + Send + Sync + 'static> {
    state: Arc<Mutex<SchedulerState<Ad>>>,
    request: RequestFn<Ad>,
    on_answer: AnswerFn<Ad>,
    idle_ms: u64,
    min_chars: usize,
}

impl<Ad: Clone + Send + Sync + 'static> ComposerIntentScheduler<Ad> {
    pub fn new(
        request: impl Fn(String) -> RequestFuture<Ad> + Send + Sync + 'static,
        on_answer: impl Fn(Option<Ad>) + Send + Sync + 'static,
    ) -> Self {
        Self::with_timing(
            Arc::new(request),
            Arc::new(on_answer),
            COMPOSER_INTENT_IDLE_MS,
            COMPOSER_INTENT_MIN_CHARS,
        )
    }

    pub fn with_timing(
        request: RequestFn<Ad>,
        on_answer: AnswerFn<Ad>,
        idle_ms: u64,
        min_chars: usize,
    ) -> Self {
        Self {
            state: Arc::new(Mutex::new(SchedulerState {
                answered: Vec::new(),
                current: String::new(),
                generation: 0,
                in_flight: false,
                trailing: None,
                disposed: false,
            })),
            request,
            on_answer,
            idle_ms,
            min_chars,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, SchedulerState<Ad>> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// The draft changed.
    pub fn update(self: &Arc<Self>, draft: &str) {
        let next = draft.trim().to_string();
        let generation = {
            let mut state = self.lock();
            if state.disposed || next == state.current {
                return;
            }
            state.current = next.clone();
            state.generation += 1;
            let generation = state.generation;
            if next.encode_utf16().count() < self.min_chars {
                state.trailing = None;
                drop(state);
                (self.on_answer)(None);
                return;
            }
            generation
        };
        let scheduler = Arc::clone(self);
        let expected = next;
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                tokio::time::sleep(Duration::from_millis(scheduler.idle_ms)).await;
                let ready = {
                    let mut state = scheduler.lock();
                    if state.disposed
                        || state.generation != generation
                        || state.current != expected
                    {
                        false
                    } else {
                        state.generation += 1;
                        true
                    }
                };
                if ready {
                    scheduler.settle(expected).await;
                }
            });
        }
    }

    /// Stop: no timer fires and no late answer is shown.
    pub fn dispose(&self) {
        let mut state = self.lock();
        state.disposed = true;
        state.generation += 1;
        state.trailing = None;
    }

    async fn settle(self: &Arc<Self>, mut draft: String) {
        loop {
            let cached = {
                let mut state = self.lock();
                if state.disposed {
                    return;
                }
                if let Some(answer) = state.cached(&draft) {
                    Some(answer)
                } else if state.in_flight {
                    state.trailing = Some(draft.clone());
                    return;
                } else {
                    state.in_flight = true;
                    None
                }
            };
            if let Some(answer) = cached {
                (self.on_answer)(answer);
                return;
            }
            let ad = (self.request)(draft.clone()).await;
            let next = {
                let mut state = self.lock();
                state.in_flight = false;
                if state.disposed {
                    return;
                }
                state.remember(draft.clone(), ad.clone());
                let current = state.current.clone();
                let show = draft == current;
                let trailing = state.trailing.take();
                (ad, show, current, trailing)
            };
            let (ad, show, current, trailing) = next;
            if show {
                (self.on_answer)(ad);
            }
            match trailing {
                Some(next_draft) if next_draft == current => {
                    draft = next_draft;
                }
                _ => return,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constants_match_reference() {
        assert_eq!(COMPOSER_INTENT_IDLE_MS, 1_000);
        assert_eq!(COMPOSER_INTENT_MIN_CHARS, 3);
        assert_eq!(COMPOSER_INTENT_MAX_DRAFT_CHARS, 4_000);
        assert_eq!(MAX_REMEMBERED, 32);
    }

    #[test]
    fn caches_at_most_thirty_two_drafts() {
        let mut state = SchedulerState::<u8> {
            answered: Vec::new(),
            current: String::new(),
            generation: 0,
            in_flight: false,
            trailing: None,
            disposed: false,
        };
        for index in 0..40u32 {
            state.remember(index.to_string(), Some(index as u8));
        }
        assert_eq!(state.answered.len(), MAX_REMEMBERED);
        assert!(state.cached("0").is_none());
        assert_eq!(state.cached("39"), Some(Some(39)));
        state.remember("39".to_string(), None);
        assert_eq!(state.answered.last().map(|(key, _)| key.as_str()), Some("39"));
        assert_eq!(state.cached("39"), Some(None));
    }
}
