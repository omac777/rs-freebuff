//! Send-message timer controller.
//!
//! Port of `cli/src/utils/send-message-timer.ts`.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendMessageTimerOutcome {
    Success,
    Error,
    Aborted,
}

impl SendMessageTimerOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            SendMessageTimerOutcome::Success => "success",
            SendMessageTimerOutcome::Error => "error",
            SendMessageTimerOutcome::Aborted => "aborted",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendMessageTimerEvent {
    Start {
        started_at: i64,
        message_id: String,
        agent_id: Option<String>,
    },
    Stop {
        started_at: i64,
        finished_at: i64,
        elapsed_ms: i64,
        message_id: String,
        agent_id: Option<String>,
        outcome: SendMessageTimerOutcome,
    },
}

pub trait ElapsedTimeTracker {
    fn start(&mut self);
    fn stop(&mut self);
    fn pause(&mut self);
    fn resume(&mut self);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SendMessageTimerStop {
    pub finished_at: i64,
    pub elapsed_ms: i64,
}

type NowFn = Box<dyn FnMut() -> i64>;

pub struct SendMessageTimerController {
    main_agent_timer: Box<dyn ElapsedTimeTracker>,
    on_timer_event: Box<dyn FnMut(SendMessageTimerEvent)>,
    agent_id: Option<String>,
    now: NowFn,
    timer_started_at: Option<i64>,
    timer_message_id: Option<String>,
    timer_active: bool,
}

impl SendMessageTimerController {
    pub fn new(
        main_agent_timer: Box<dyn ElapsedTimeTracker>,
        on_timer_event: impl FnMut(SendMessageTimerEvent) + 'static,
        agent_id: Option<String>,
        now: impl FnMut() -> i64 + 'static,
    ) -> Self {
        Self {
            main_agent_timer,
            on_timer_event: Box::new(on_timer_event),
            agent_id,
            now: Box::new(now),
            timer_started_at: None,
            timer_message_id: None,
            timer_active: false,
        }
    }

    pub fn start(&mut self, message_id: &str) {
        if self.timer_active {
            return;
        }
        self.timer_active = true;
        self.timer_message_id = Some(message_id.to_string());
        let started_at = (self.now)();
        self.timer_started_at = Some(started_at);
        self.main_agent_timer.start();
        let event = SendMessageTimerEvent::Start {
            started_at,
            message_id: message_id.to_string(),
            agent_id: self.agent_id.clone(),
        };
        (self.on_timer_event)(event);
    }

    pub fn stop(&mut self, outcome: SendMessageTimerOutcome) -> Option<SendMessageTimerStop> {
        if !self.timer_active {
            return None;
        }
        let started_at = self.timer_started_at?;
        let message_id = self.timer_message_id.clone()?;
        self.timer_active = false;
        self.main_agent_timer.stop();
        let finished_at = (self.now)();
        let elapsed_ms = (finished_at - started_at).max(0);
        let event = SendMessageTimerEvent::Stop {
            started_at,
            finished_at,
            elapsed_ms,
            message_id,
            agent_id: self.agent_id.clone(),
            outcome,
        };
        (self.on_timer_event)(event);
        self.timer_started_at = None;
        self.timer_message_id = None;
        Some(SendMessageTimerStop {
            finished_at,
            elapsed_ms,
        })
    }

    pub fn pause(&mut self) {
        self.main_agent_timer.pause();
    }

    pub fn resume(&mut self) {
        self.main_agent_timer.resume();
    }

    pub fn is_active(&self) -> bool {
        self.timer_active
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeTimer {
        started: bool,
        paused: bool,
    }

    impl ElapsedTimeTracker for FakeTimer {
        fn start(&mut self) {
            self.started = true;
            self.paused = false;
        }
        fn stop(&mut self) {
            self.started = false;
            self.paused = false;
        }
        fn pause(&mut self) {
            self.paused = true;
        }
        fn resume(&mut self) {
            self.paused = false;
        }
    }

    #[test]
    fn emits_start_and_stop_events() {
        let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let sink = events.clone();
        let mut controller = SendMessageTimerController::new(
            Box::new(FakeTimer {
                started: false,
                paused: false,
            }),
            move |event| sink.borrow_mut().push(event),
            None,
            || 1_000,
        );
        controller.start("ai-1");
        assert!(controller.is_active());
        let stop = controller.stop(SendMessageTimerOutcome::Success).unwrap();
        assert_eq!(stop.elapsed_ms, 0);
        assert!(!controller.is_active());
        assert_eq!(events.borrow().len(), 2);
        assert!(controller.stop(SendMessageTimerOutcome::Success).is_none());
    }
}
