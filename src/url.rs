//! Small URL parser for the launcher's security checks.
//!
//! It covers only what the port needs: scheme, host, port, userinfo, path,
//! query and fragment. It is not a full WHATWG URL implementation.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Url {
    pub scheme: String,
    pub username: String,
    pub password: String,
    pub host: String,
    pub port: Option<u16>,
    pub path: String,
    pub query: Option<String>,
    pub fragment: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidUrl;

impl Url {
    pub fn parse_absolute(input: &str) -> Result<Self, InvalidUrl> {
        let trimmed = input.trim_matches(|c: char| c <= ' ');
        if trimmed.is_empty()
            || trimmed
                .chars()
                .any(|c| c.is_ascii_control() || c.is_whitespace())
        {
            return Err(InvalidUrl);
        }

        let (scheme, rest) = split_scheme(trimmed).ok_or(InvalidUrl)?;

        if !rest.starts_with("//") {
            let (before_fragment, fragment) = split_once_nonempty(rest, '#');
            let (path, query) = split_once_nonempty(before_fragment, '?');
            return Ok(Self {
                scheme,
                username: String::new(),
                password: String::new(),
                host: String::new(),
                port: None,
                path: path.to_string(),
                query: query.map(str::to_string),
                fragment: fragment.map(str::to_string),
            });
        }

        let after_slashes = &rest[2..];
        let authority_end = after_slashes
            .find(['/', '?', '#'])
            .unwrap_or(after_slashes.len());
        let authority = &after_slashes[..authority_end];
        let tail = &after_slashes[authority_end..];

        let (userinfo, hostport) = match authority.rsplit_once('@') {
            Some((userinfo, hostport)) => (Some(userinfo), hostport),
            None => (None, authority),
        };

        let (username, password) = match userinfo {
            None => (String::new(), String::new()),
            Some(info) => match info.split_once(':') {
                Some((user, pass)) => (user.to_string(), pass.to_string()),
                None => (info.to_string(), String::new()),
            },
        };

        let (host, port) = parse_host_port(hostport, &scheme)?;

        let (before_fragment, fragment) = split_once_nonempty(tail, '#');
        let (path_part, query) = split_once_nonempty(before_fragment, '?');

        let path = if path_part.is_empty() {
            "/".to_string()
        } else if path_part.starts_with('/') {
            remove_dot_segments(path_part)
        } else {
            path_part.to_string()
        };

        Ok(Self {
            scheme,
            username,
            password,
            host,
            port,
            path,
            query: query.map(str::to_string),
            fragment: fragment.map(str::to_string),
        })
    }

    pub fn authority(&self) -> String {
        let mut out = String::new();
        if !self.username.is_empty() || !self.password.is_empty() {
            out.push_str(&self.username);
            out.push(':');
            out.push_str(&self.password);
            out.push('@');
        }
        out.push_str(&self.host);
        if let Some(port) = self.port {
            out.push(':');
            out.push_str(&port.to_string());
        }
        out
    }

    pub fn host_with_port(&self) -> String {
        match self.port {
            Some(port) => format!("{}:{port}", self.host),
            None => self.host.clone(),
        }
    }

    pub fn is_bare_origin(&self) -> bool {
        self.username.is_empty()
            && self.password.is_empty()
            && self.query.is_none()
            && self.fragment.is_none()
    }

    pub fn href(&self) -> String {
        let mut out = format!("{}://{}", self.scheme, self.authority());
        out.push_str(&self.path);
        if let Some(query) = &self.query {
            out.push('?');
            out.push_str(query);
        }
        if let Some(fragment) = &self.fragment {
            out.push('#');
            out.push_str(fragment);
        }
        out
    }

    /// Resolve `reference` against this URL, like `new URL(reference, base)`.
    pub fn resolve(&self, reference: &str) -> Result<Self, InvalidUrl> {
        let reference = reference.trim();
        if reference.is_empty() {
            return Ok(Self {
                fragment: None,
                ..self.clone()
            });
        }

        if let Some(fragment) = reference.strip_prefix('#') {
            let mut resolved = self.clone();
            resolved.fragment = if fragment.is_empty() {
                None
            } else {
                Some(fragment.to_string())
            };
            return Ok(resolved);
        }

        if has_scheme(reference) {
            return Self::parse_absolute(reference);
        }

        let scheme = &self.scheme;
        if let Some(rest) = reference.strip_prefix("//") {
            return Self::parse_absolute(&format!("{scheme}://{rest}"));
        }

        let origin = format!("{scheme}://{}", self.authority());

        if reference.starts_with('/') {
            return Self::parse_absolute(&format!("{origin}{reference}"));
        }
        if reference.starts_with('?') {
            return Self::parse_absolute(&format!("{origin}{}{reference}", self.path));
        }

        let directory = match self.path.rfind('/') {
            Some(index) => &self.path[..=index],
            None => "/",
        };
        Self::parse_absolute(&format!("{origin}{directory}{reference}"))
    }
}

fn split_scheme(input: &str) -> Option<(String, &str)> {
    let colon = input.find(':')?;
    let scheme = &input[..colon];
    let mut chars = scheme.chars();
    let first = chars.next()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
        return None;
    }
    Some((scheme.to_ascii_lowercase(), &input[colon + 1..]))
}

fn has_scheme(input: &str) -> bool {
    split_scheme(input).is_some()
}

fn split_once_nonempty(input: &str, delimiter: char) -> (&str, Option<&str>) {
    match input.split_once(delimiter) {
        Some((before, after)) => (
            before,
            if after.is_empty() { None } else { Some(after) },
        ),
        None => (input, None),
    }
}

fn parse_host_port(hostport: &str, scheme: &str) -> Result<(String, Option<u16>), InvalidUrl> {
    let (host, port_text) = if let Some(rest) = hostport.strip_prefix('[') {
        let close = rest.find(']').ok_or(InvalidUrl)?;
        let inside = &rest[..close];
        if inside.is_empty() || !inside.contains(':') {
            return Err(InvalidUrl);
        }
        let after_bracket = &rest[close + 1..];
        let port_text = if after_bracket.is_empty() {
            None
        } else if let Some(port) = after_bracket.strip_prefix(':') {
            Some(port)
        } else {
            return Err(InvalidUrl);
        };
        (format!("[{inside}]"), port_text)
    } else if let Some((host, port)) = hostport.rsplit_once(':') {
        if host.contains(':') {
            return Err(InvalidUrl);
        }
        (host.to_string(), Some(port))
    } else {
        (hostport.to_string(), None)
    };

    if host.is_empty() || host.chars().any(is_forbidden_host_char) {
        return Err(InvalidUrl);
    }

    let host = host.to_ascii_lowercase();

    let port = match port_text {
        None | Some("") => None,
        Some(text) => {
            if !text.bytes().all(|b| b.is_ascii_digit()) {
                return Err(InvalidUrl);
            }
            let parsed: u32 = text.parse().map_err(|_| InvalidUrl)?;
            if parsed > u16::MAX as u32 {
                return Err(InvalidUrl);
            }
            let parsed = parsed as u16;
            let default_port = match scheme {
                "http" => 80,
                "https" => 443,
                _ => 0,
            };
            if parsed == default_port {
                None
            } else {
                Some(parsed)
            }
        }
    };

    Ok((host, port))
}

fn is_forbidden_host_char(c: char) -> bool {
    c.is_ascii_control()
        || c.is_whitespace()
        || matches!(
            c,
            '/' | '\\' | '?' | '#' | '@' | '<' | '>' | '"' | '{' | '}' | '|' | '^' | '`' | '%'
        )
}

fn remove_dot_segments(path: &str) -> String {
    let trailing_slash = path.ends_with('/')
        || path.ends_with("/.")
        || path.ends_with("/..")
        || path == "."
        || path == "..";

    let mut segments: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            value => segments.push(value),
        }
    }

    let mut result = String::from("/");
    result.push_str(&segments.join("/"));
    if trailing_slash && !result.ends_with('/') {
        result.push('/');
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_absolute_url_with_path_and_query() {
        let url = Url::parse_absolute("https://example.com:8443/a/b?x=1#frag").expect("valid url");
        assert_eq!(url.scheme, "https");
        assert_eq!(url.host, "example.com");
        assert_eq!(url.port, Some(8443));
        assert_eq!(url.path, "/a/b");
        assert_eq!(url.query.as_deref(), Some("x=1"));
        assert_eq!(url.fragment.as_deref(), Some("frag"));
    }

    #[test]
    fn default_port_is_dropped() {
        let url = Url::parse_absolute("https://example.com:443/").expect("valid url");
        assert_eq!(url.port, None);
        assert_eq!(url.host_with_port(), "example.com");
    }

    #[test]
    fn empty_path_becomes_root() {
        let url = Url::parse_absolute("https://example.com").expect("valid url");
        assert_eq!(url.path, "/");
        assert_eq!(url.href(), "https://example.com/");
    }

    #[test]
    fn ipv6_host_keeps_brackets() {
        let url = Url::parse_absolute("http://[::1]:8080/x").expect("valid url");
        assert_eq!(url.host, "[::1]");
        assert_eq!(url.port, Some(8080));
    }

    #[test]
    fn bare_origin_rejects_credentials_query_and_fragment() {
        let bare = Url::parse_absolute("https://freebuff.com").expect("valid url");
        assert!(bare.is_bare_origin());

        let creds = Url::parse_absolute("https://user:pass@freebuff.com").expect("valid url");
        assert!(!creds.is_bare_origin());

        let query = Url::parse_absolute("https://freebuff.com/?x=1").expect("valid url");
        assert!(!query.is_bare_origin());

        let fragment = Url::parse_absolute("https://freebuff.com/#frag").expect("valid url");
        assert!(!fragment.is_bare_origin());
    }

    #[test]
    fn resolve_relative_path_against_base_directory() {
        let base = Url::parse_absolute("https://codebuff.com/releases/v1/index.html").expect("base");
        let resolved = base.resolve("download.tar.gz").expect("resolve");
        assert_eq!(resolved.href(), "https://codebuff.com/releases/v1/download.tar.gz");
    }

    #[test]
    fn resolve_absolute_path_keeps_origin() {
        let base = Url::parse_absolute("https://codebuff.com/a/b").expect("base");
        let resolved = base.resolve("/c/d").expect("resolve");
        assert_eq!(resolved.href(), "https://codebuff.com/c/d");
    }

    #[test]
    fn resolve_scheme_relative_url_uses_base_scheme() {
        let base = Url::parse_absolute("https://codebuff.com/a").expect("base");
        let resolved = base.resolve("//github.com/x/y").expect("resolve");
        assert_eq!(resolved.href(), "https://github.com/x/y");
    }

    #[test]
    fn resolve_dot_segments_are_removed() {
        let base = Url::parse_absolute("https://codebuff.com/a/b/c").expect("base");
        let resolved = base.resolve("../d").expect("resolve");
        assert_eq!(resolved.href(), "https://codebuff.com/a/d");
    }

    #[test]
    fn whitespace_in_url_is_rejected() {
        assert!(Url::parse_absolute("https://codebuff.com/a b").is_err());
    }

    #[test]
    fn invalid_port_is_rejected() {
        assert!(Url::parse_absolute("https://codebuff.com:99999/").is_err());
        assert!(Url::parse_absolute("https://codebuff.com:abc/").is_err());
    }
}
