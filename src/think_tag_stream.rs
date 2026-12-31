//! Incremental think-tag classifier for model content streams, ported from
//! `packages/agent-runtime/src/util/think-tag-stream.ts`.

use crate::think_tags::{IMPLICIT_OPEN_BUDGET_CHARS, history_leaks_think_tags};

const OPEN_TAG: &str = " thinking";
const CLOSE_TAG: &str = "</think>";

/// How much content to hold after a ` thinking` that follows visible text.
pub const MID_PROSE_THINK_BUDGET_CHARS: usize = 1000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThinkStreamSegment {
    Text(String),
    Reasoning(String),
}

impl ThinkStreamSegment {
    pub fn is_reasoning(&self) -> bool {
        matches!(self, Self::Reasoning(_))
    }

    pub fn text(&self) -> &str {
        match self {
            Self::Text(text) | Self::Reasoning(text) => text,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExplicitBlock {
    Head,
    MidProse,
}

/// Incremental classifier over one step's content stream.
#[derive(Debug)]
pub struct ThinkTagStream {
    partial: String,
    held: String,
    implicit_open: bool,
    in_think_block: bool,
    explicit_block: Option<ExplicitBlock>,
    head_thought: String,
    mid_prose: String,
    saw_text: bool,
}

/// Longest suffix of `text` that is a proper prefix of either tag.
fn partial_tag_suffix_length(text: &str) -> usize {
    let max = text.len().min(CLOSE_TAG.len() - 1);
    for len in (1..=max).rev() {
        let split = text.len() - len;
        if !text.is_char_boundary(split) {
            continue;
        }
        let suffix = &text[split..];
        if OPEN_TAG.starts_with(suffix) || CLOSE_TAG.starts_with(suffix) {
            return len;
        }
    }
    0
}

fn push_segment(segments: &mut Vec<ThinkStreamSegment>, reasoning: bool, text: String) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = segments.last_mut() {
        match (last, reasoning) {
            (ThinkStreamSegment::Text(existing), false)
            | (ThinkStreamSegment::Reasoning(existing), true) => {
                existing.push_str(&text);
                return;
            }
            _ => {}
        }
    }
    if reasoning {
        segments.push(ThinkStreamSegment::Reasoning(text));
    } else {
        segments.push(ThinkStreamSegment::Text(text));
    }
}

fn has_non_whitespace(text: &str) -> bool {
    text.chars().any(|ch| !ch.is_whitespace())
}

impl ThinkTagStream {
    pub fn new(implicit_open: bool) -> Self {
        Self {
            partial: String::new(),
            held: String::new(),
            implicit_open,
            in_think_block: implicit_open,
            explicit_block: None,
            head_thought: String::new(),
            mid_prose: String::new(),
            saw_text: false,
        }
    }

    /// Whether pushed content is still withheld: a partial tag, a held head,
    /// or a block held after visible text.
    pub fn holding(&self) -> bool {
        !self.partial.is_empty() || !self.held.is_empty() || !self.mid_prose.is_empty()
    }

    /// Give up on `implicit_open` and release anything held as text.
    pub fn disarm_implicit_open(&mut self) -> Vec<ThinkStreamSegment> {
        if !self.implicit_open {
            return Vec::new();
        }
        self.abandon_implicit_open()
    }

    fn next_position(tag: &str, at: i64, pos: usize, buffer: &str) -> i64 {
        if at == -1 || at >= pos as i64 {
            return at;
        }
        match buffer[pos..].find(tag) {
            Some(index) => (pos + index) as i64,
            None => -1,
        }
    }

    pub fn push(&mut self, chunk: &str) -> Vec<ThinkStreamSegment> {
        if chunk.is_empty() {
            return Vec::new();
        }
        let mut segments = Vec::new();
        let buffer = format!("{}{chunk}", self.partial);
        self.partial.clear();
        let mut pos = 0usize;
        let mut open: i64 = -2;
        let mut close: i64 = -2;

        while pos < buffer.len() {
            if self.in_think_block {
                close = Self::next_position(CLOSE_TAG, close, pos, &buffer);
                if close == -1 {
                    break;
                }
                let close_index = close as usize;
                let inside = buffer[pos..close_index].to_string();
                pos = close_index + CLOSE_TAG.len();
                if self.explicit_block == Some(ExplicitBlock::MidProse) {
                    let held = format!("{}{inside}", self.mid_prose).replace(OPEN_TAG, "");
                    self.mid_prose.clear();
                    if !held.is_empty() {
                        push_segment(&mut segments, true, held);
                    }
                } else {
                    self.add_reasoning(&mut segments, &inside);
                }
                self.in_think_block = false;
                self.explicit_block = None;
                self.head_thought.clear();
                self.confirm_implicit_open(&mut segments);
                continue;
            }

            open = Self::next_position(OPEN_TAG, open, pos, &buffer);
            close = Self::next_position(CLOSE_TAG, close, pos, &buffer);
            if open == -1 && close == -1 {
                break;
            }
            if open != -1 && (close == -1 || open < close) {
                let open_index = open as usize;
                self.add_text(&mut segments, &buffer[pos..open_index]);
                pos = open_index + OPEN_TAG.len();
                self.in_think_block = true;
                self.explicit_block = Some(if self.saw_text {
                    ExplicitBlock::MidProse
                } else {
                    ExplicitBlock::Head
                });
                continue;
            }
            let close_index = close as usize;
            self.add_text(&mut segments, &buffer[pos..close_index]);
            pos = close_index + CLOSE_TAG.len();
        }

        let remaining = &buffer[pos..];
        let hold = partial_tag_suffix_length(remaining);
        let split = remaining.len() - hold;
        self.partial = remaining[split..].to_string();
        let rest = &remaining[..split];
        if self.in_think_block {
            self.add_think_content(&mut segments, rest);
        } else {
            self.add_text(&mut segments, rest);
        }
        segments
    }

    /// Emit everything withheld. A partial tag that never completed was always
    /// just text, and content held for a close that never came is the answer.
    pub fn flush(&mut self, step_completed: bool) -> Vec<ThinkStreamSegment> {
        let mut segments = Vec::new();
        let trailing = std::mem::take(&mut self.partial);
        if !trailing.is_empty() {
            if self.in_think_block {
                self.add_think_content(&mut segments, &trailing);
            } else {
                self.add_text(&mut segments, &trailing);
            }
        }
        if self.implicit_open {
            let held = self.abandon_implicit_open();
            segments.extend(held);
        }
        if self.explicit_block == Some(ExplicitBlock::MidProse) {
            self.release_mid_prose(&mut segments);
        }
        if self.explicit_block == Some(ExplicitBlock::Head) && step_completed {
            let answer = std::mem::take(&mut self.head_thought);
            self.explicit_block = None;
            self.in_think_block = false;
            if !answer.trim().is_empty() {
                self.add_text(&mut segments, &answer);
            }
        }
        segments
    }

    fn add_think_content(&mut self, segments: &mut Vec<ThinkStreamSegment>, text: &str) {
        if self.explicit_block != Some(ExplicitBlock::MidProse) {
            self.add_reasoning(segments, text);
            return;
        }
        self.mid_prose.push_str(text);
        if self.mid_prose.len() >= MID_PROSE_THINK_BUDGET_CHARS {
            self.release_mid_prose(segments);
        }
    }

    fn release_mid_prose(&mut self, segments: &mut Vec<ThinkStreamSegment>) {
        let held = std::mem::take(&mut self.mid_prose);
        self.explicit_block = None;
        self.in_think_block = false;
        self.add_text(segments, &format!("{OPEN_TAG}{held}"));
    }

    fn confirm_implicit_open(&mut self, segments: &mut Vec<ThinkStreamSegment>) {
        if !self.implicit_open {
            return;
        }
        self.implicit_open = false;
        let held = std::mem::take(&mut self.held);
        if !held.is_empty() {
            push_segment(segments, true, held);
        }
    }

    fn abandon_implicit_open(&mut self) -> Vec<ThinkStreamSegment> {
        self.implicit_open = false;
        self.in_think_block = false;
        let held = std::mem::take(&mut self.held);
        if has_non_whitespace(&held) {
            self.saw_text = true;
        }
        if held.is_empty() {
            Vec::new()
        } else {
            vec![ThinkStreamSegment::Text(held)]
        }
    }

    fn add_reasoning(&mut self, segments: &mut Vec<ThinkStreamSegment>, text: &str) {
        let cleaned = text.replace(OPEN_TAG, "");
        if cleaned.is_empty() {
            return;
        }
        if !self.implicit_open {
            push_segment(segments, true, cleaned.clone());
            if self.explicit_block == Some(ExplicitBlock::Head) {
                self.head_thought.push_str(&cleaned);
            }
            return;
        }
        self.held.push_str(&cleaned);
        if self.held.len() >= IMPLICIT_OPEN_BUDGET_CHARS {
            let released = self.abandon_implicit_open();
            segments.extend(released);
        }
    }

    fn add_text(&mut self, segments: &mut Vec<ThinkStreamSegment>, text: &str) {
        if text.is_empty() {
            return;
        }
        if has_non_whitespace(text) {
            self.saw_text = true;
        }
        push_segment(segments, false, text.to_string());
    }
}

/// Arm the stream from the history: true when an earlier assistant turn leaked
/// a think marker into its visible content.
pub fn implicit_open_for_history(messages: &[serde_json::Value]) -> bool {
    history_leaks_think_tags(messages)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn merged(segments: &[ThinkStreamSegment]) -> Vec<(bool, &str)> {
        segments
            .iter()
            .map(|segment| (segment.is_reasoning(), segment.text()))
            .collect()
    }

    #[test]
    fn paired_tags_split_reasoning_and_text() {
        let mut stream = ThinkTagStream::new(false);
        let mut segments = stream.push("a ");
        segments.extend(stream.push(" thinkingsec"));
        segments.extend(stream.push("ret"));
        segments.extend(stream.push("</think>b"));
        segments.extend(stream.flush(true));
        assert_eq!(merged(&segments), vec![(false, "a "), (true, "secret"), (false, "b")]);
    }

    #[test]
    fn orphan_close_is_stripped_when_not_armed() {
        let mut stream = ThinkTagStream::new(false);
        let mut segments = stream.push("hello");
        segments.extend(stream.push(" world"));
        segments.extend(stream.flush(true));
        assert_eq!(merged(&segments), vec![(false, "hello world")]);
    }

    #[test]
    fn armed_stream_holds_until_orphan_close_confirms_reasoning() {
        let mut stream = ThinkTagStream::new(true);
        assert!(stream.push("thinking").is_empty());
        assert!(stream.holding());
        let segments = stream.push(" more");
        assert_eq!(merged(&segments), vec![(true, "thinking more")]);
        let out = stream.push("answer");
        assert_eq!(merged(&out), vec![(false, "answer")]);
    }

    #[test]
    fn armed_stream_releases_text_when_no_close_comes() {
        let mut stream = ThinkTagStream::new(true);
        assert!(stream.push("just an answer").is_empty());
        let out = stream.flush(true);
        assert_eq!(merged(&out), vec![(false, "just an answer")]);
    }

    #[test]
    fn head_thought_is_reemitted_as_answer_only_when_step_completed() {
        let mut stream = ThinkTagStream::new(false);
        stream.push(" thinkingmy answer");
        let out = stream.flush(true);
        assert_eq!(merged(&out), vec![(false, "my answer")]);

        let mut cut = ThinkTagStream::new(false);
        cut.push(" thinkingcut off");
        assert!(cut.flush(false).is_empty());
    }

    #[test]
    fn mid_prose_open_is_released_as_text_without_a_close() {
        let mut stream = ThinkTagStream::new(false);
        let mut segments = stream.push("text  thinkingtag in prose");
        segments.extend(stream.flush(true));
        assert_eq!(
            merged(&segments),
            vec![(false, "text  thinkingtag in prose")]
        );
    }
}
