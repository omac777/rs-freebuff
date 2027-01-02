//! The headline accent word markup.
//! Ported from `common/src/ads/accent-span.ts`.

use std::sync::LazyLock;

use regex::Regex;

/// One `*…*` run. Non-greedy by construction: the body may not contain `*`.
static ACCENT_SPAN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\*([^*]+)\*").expect("accent span pattern valid"));

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccentSpanParts {
    pub before: String,
    pub accent: String,
    pub after: String,
    pub plain: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccentWordCandidate {
    pub text: String,
    /// Byte offset of the match in the plain title.
    pub at: usize,
}

/// How many well-formed spans a title carries.
pub fn count_accent_spans(title: &str) -> usize {
    ACCENT_SPAN.find_iter(title).count()
}

/// The title with the markers removed.
pub fn strip_accent_span(title: &str) -> String {
    ACCENT_SPAN.replace_all(title, "$1").into_owned()
}

/// Split a title into its accent parts. Total: never throws.
pub fn split_accent_span(title: &str) -> AccentSpanParts {
    let plain = strip_accent_span(title);
    if count_accent_spans(title) != 1 {
        return AccentSpanParts {
            before: plain.clone(),
            accent: String::new(),
            after: String::new(),
            plain,
        };
    }
    let Some(matches) = ACCENT_SPAN.captures(title) else {
        return AccentSpanParts {
            before: plain.clone(),
            accent: String::new(),
            after: String::new(),
            plain,
        };
    };
    let whole = matches.get(0).expect("whole match");
    let accent = matches.get(1).map(|m| m.as_str()).unwrap_or("");
    AccentSpanParts {
        before: title[..whole.start()].to_string(),
        accent: accent.to_string(),
        after: title[whole.end()..].to_string(),
        plain,
    }
}

/// Whether this title carries exactly one accent a surface may draw.
pub fn has_accent_span(title: &str) -> bool {
    !split_accent_span(title).accent.is_empty()
}

/// Why this title's accent markup is not acceptable, or `None`.
pub fn accent_span_issue(title: &str) -> Option<String> {
    let spans = count_accent_spans(title);
    if spans > 1 {
        return Some(
            "Accent one word only — remove the extra *asterisks* from this title."
                .to_string(),
        );
    }
    if strip_accent_span(title).contains('*') {
        return Some(
            "Close the accent with a second asterisk, like *this*.".to_string(),
        );
    }
    None
}

/// The words of a title an advertiser may accent, in order, with offsets.
pub fn accent_word_candidates(title: &str) -> Vec<AccentWordCandidate> {
    let plain = strip_accent_span(title);
    let pattern = Regex::new(r"\S+").expect("word pattern valid");
    pattern
        .find_iter(&plain)
        .map(|m| AccentWordCandidate {
            text: m.as_str().to_string(),
            at: m.start(),
        })
        .collect()
}

fn accent_word_offset(plain: &str, word: &str) -> Option<usize> {
    accent_word_candidates(plain)
        .into_iter()
        .find(|candidate| candidate.text == word)
        .map(|candidate| candidate.at)
}

/// Apply an accent to `word` inside `title`, or clear it.
pub fn set_accent_word(title: &str, word: Option<&str>) -> String {
    let plain = strip_accent_span(title);
    let Some(word) = word else {
        return plain;
    };
    let target = word.trim();
    if target.is_empty() {
        return plain;
    }
    let Some(at) = accent_word_offset(&plain, target) else {
        return plain;
    };
    format!(
        "{}*{}*{}",
        &plain[..at],
        target,
        &plain[at + target.len()..]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spans_split_strip_and_validate() {
        assert_eq!(count_accent_spans("Your next idea. *Live.*"), 1);
        assert_eq!(strip_accent_span("3 * 4 faster"), "3 * 4 faster");
        assert_eq!(strip_accent_span("a *b* c"), "a b c");
        let parts = split_accent_span("Your next idea. *Live.*");
        assert_eq!(parts.before, "Your next idea. ");
        assert_eq!(parts.accent, "Live.");
        assert_eq!(parts.after, "");
        assert_eq!(parts.plain, "Your next idea. Live.");
        assert!(has_accent_span("Your next idea. *Live.*"));
        assert!(!has_accent_span("*a* and *b*"));
        let fallback = split_accent_span("*a* and *b*");
        assert_eq!(fallback.before, "a and b");
        assert!(fallback.accent.is_empty());
        assert!(accent_span_issue("*a* and *b*").is_some());
        assert!(accent_span_issue("Open *accent").is_some());
        assert_eq!(accent_span_issue("Plain title"), None);
    }

    #[test]
    fn accent_word_candidates_and_setter() {
        let words = accent_word_candidates("Live it *live*");
        assert_eq!(words.len(), 3);
        assert_eq!(words[0].text, "Live");
        assert_eq!(words[0].at, 0);
        assert_eq!(set_accent_word("Live it live", Some("Live")), "*Live* it live");
        assert_eq!(set_accent_word("Live it live", Some("nope")), "Live it live");
        assert_eq!(set_accent_word("*Live* it live", None), "Live it live");
    }
}
