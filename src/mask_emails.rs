//! Linear-time email masking.
//! Ported from `common/src/util/mask-emails.ts`.

fn is_local_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '+' | '-')
}

fn is_domain_label_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-')
}

fn consume_label(text: &str, start: usize) -> Option<usize> {
    let mut end = start;
    let mut found = false;
    while let Some(ch) = text[end..].chars().next() {
        if is_domain_label_char(ch) {
            found = true;
            end += ch.len_utf8();
        } else {
            break;
        }
    }
    found.then_some(end)
}

fn domain_at(text: &str, start: usize) -> Option<usize> {
    if !text[start..].starts_with('@') {
        return None;
    }
    let mut pos = start + 1;
    pos = consume_label(text, pos)?;
    let mut saw_dot = false;
    loop {
        if !text[pos..].starts_with('.') {
            break;
        }
        let after_dot = pos + 1;
        let Some(next_end) = consume_label(text, after_dot) else {
            break;
        };
        saw_dot = true;
        pos = next_end;
    }
    saw_dot.then_some(pos)
}

pub fn mask_emails(text: &str, replacement: &str) -> String {
    let mut out = String::new();
    let mut copied = 0usize;
    let mut i = 0usize;
    while i < text.len() {
        let Some(ch) = text[i..].chars().next() else {
            break;
        };
        if !is_local_char(ch) {
            i += ch.len_utf8();
            continue;
        }
        let mut end = i + ch.len_utf8();
        while let Some(next) = text[end..].chars().next() {
            if is_local_char(next) {
                end += next.len_utf8();
            } else {
                break;
            }
        }
        if let Some(domain_end) = domain_at(text, end) {
            out.push_str(&text[copied..i]);
            out.push_str(replacement);
            copied = domain_end;
            i = domain_end;
            continue;
        }
        i = end;
    }
    if copied == 0 {
        text.to_string()
    } else {
        out.push_str(&text[copied..]);
        out
    }
}
