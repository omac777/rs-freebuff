//! Deterministic validation of comment permalinks on ad platforms.
//! Ported from `common/src/util/ad-comment-url.ts`.

use std::sync::OnceLock;

use regex::Regex;
use url::Url;

fn hosts_for(platform: &str) -> &'static [&'static str] {
    match platform {
        "twitter" => &["twitter.com", "x.com"],
        "linkedin" => &["linkedin.com", "lnkd.in"],
        "reddit" => &["reddit.com", "redd.it"],
        "github" => &["github.com"],
        "youtube" => &["youtube.com", "youtu.be"],
        _ => &[],
    }
}

fn parse(raw: &str) -> Option<Url> {
    let url = Url::parse(raw.trim()).ok()?;
    if url.scheme() != "https" && url.scheme() != "http" {
        return None;
    }
    Some(url)
}

fn host_matches(url: &Url, platform: &str) -> bool {
    let host = url
        .host_str()
        .unwrap_or("")
        .to_ascii_lowercase()
        .trim_start_matches("www.")
        .to_string();
    hosts_for(platform)
        .iter()
        .any(|allowed| host == *allowed || host.ends_with(&format!(".{allowed}")))
}

fn reddit_ids(url: &Url) -> (Option<String>, Option<String>) {
    let parts: Vec<&str> = url
        .path_segments()
        .map(|segments| segments.filter(|s| !s.is_empty()).collect())
        .unwrap_or_default();
    let Some(at) = parts.iter().position(|part| *part == "comments") else {
        return (None, None);
    };
    (
        parts.get(at + 1).map(|s| (*s).to_string()),
        parts.get(at + 3).map(|s| (*s).to_string()),
    )
}

fn tweet_id(url: &Url) -> Option<String> {
    let parts: Vec<&str> = url
        .path_segments()
        .map(|segments| segments.filter(|s| !s.is_empty()).collect())
        .unwrap_or_default();
    let at = parts.iter().position(|part| *part == "status")?;
    parts
        .get(at + 1)
        .map(|part| part.split('?').next().unwrap_or("").to_string())
        .filter(|id| !id.is_empty())
}

fn linkedin_activity_id(url: &Url) -> Option<String> {
    let decoded = format!("{}?{}", url.path(), url.query().unwrap_or(""));
    let decoded = percent_decode(&decoded);
    static URN: OnceLock<Regex> = OnceLock::new();
    static ACTIVITY: OnceLock<Regex> = OnceLock::new();
    let urn = URN.get_or_init(|| Regex::new(r"(?i)urn:li:activity:(\d+)").expect("valid urn"));
    if let Some(captures) = urn.captures(&decoded) {
        return captures.get(1).map(|m| m.as_str().to_string());
    }
    let activity = ACTIVITY
        .get_or_init(|| Regex::new(r"(?i)activity-(\d+)-").expect("valid activity"));
    activity
        .captures(&decoded)
        .and_then(|captures| captures.get(1).map(|m| m.as_str().to_string()))
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[index + 1..index + 3])
            && let Ok(value) = u8::from_str_radix(hex, 16)
        {
            out.push(value);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentUrlCheckOk {
    pub strength: &'static str,
    pub normalized: String,
}

pub fn check_comment_url(
    platform: &str,
    post_url: &str,
    comment_url: &str,
) -> Result<CommentUrlCheckOk, String> {
    let url = parse(comment_url).ok_or_else(|| "That is not a valid link.".to_string())?;
    if !host_matches(&url, platform) {
        return Err("That link is not on the same platform as the post.".to_string());
    }
    let post = parse(post_url);
    let normalized = url.to_string();
    if platform == "github" {
        return Err("GitHub stars are proved with a screenshot, not a link.".to_string());
    }
    if platform == "reddit" {
        let (post_id, comment_id) = reddit_ids(&url);
        let Some(post_id) = post_id else {
            return Err("That is not a link to a Reddit comment.".to_string());
        };
        if comment_id.is_none() {
            return Err(
                "That links to the post, not to your comment. Use the comment’s permalink."
                    .to_string(),
            );
        }
        let target = post.as_ref().and_then(|post| reddit_ids(post).0);
        if let Some(target) = target
            && target != post_id
        {
            return Err("That comment is on a different post.".to_string());
        }
        return Ok(CommentUrlCheckOk {
            strength: "post_confirmed",
            normalized,
        });
    }
    if platform == "twitter" {
        let Some(id) = tweet_id(&url) else {
            return Err("That is not a link to a post or reply.".to_string());
        };
        static DIGITS: OnceLock<Regex> = OnceLock::new();
        if !DIGITS
            .get_or_init(|| Regex::new(r"^\d+$").expect("digits"))
            .is_match(&id)
        {
            return Err("That is not a link to a post or reply.".to_string());
        }
        let target = post.as_ref().and_then(tweet_id);
        if target.as_deref() == Some(id.as_str()) {
            return Err(
                "That links to the post itself. Open your reply and copy its link.".to_string(),
            );
        }
        return Ok(CommentUrlCheckOk {
            strength: "platform_only",
            normalized,
        });
    }
    let activity = linkedin_activity_id(&url)
        .ok_or_else(|| "That is not a link to a LinkedIn comment.".to_string())?;
    let target = post.as_ref().and_then(linkedin_activity_id);
    if let Some(target) = target.as_deref()
        && target != activity
    {
        return Err("That comment is on a different post.".to_string());
    }
    if !url.query().unwrap_or("").to_ascii_lowercase().contains("commenturn") {
        return Err(
            "That links to the post, not to your comment. Open your comment’s menu and copy its link."
                .to_string(),
        );
    }
    Ok(CommentUrlCheckOk {
        strength: if target.is_some() {
            "post_confirmed"
        } else {
            "platform_only"
        },
        normalized,
    })
}
