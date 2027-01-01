//! Yield to the async runtime so pending updates can flush.
//! Ported from `cli/src/utils/yield-to-event-loop.ts`.

pub async fn yield_to_event_loop() {
    tokio::task::yield_now().await;
}
