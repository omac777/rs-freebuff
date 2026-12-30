//! Helpers on top of the `url` crate for the launcher's security checks.

use url::{Host, ParseError, Url};

pub fn parse_absolute(input: &str) -> Result<Url, ParseError> {
    Url::parse(input.trim())
}

pub fn resolve(base: &Url, reference: &str) -> Result<Url, ParseError> {
    base.join(reference.trim())
}

pub fn hostname(url: &Url) -> String {
    match url.host() {
        Some(Host::Domain(domain)) => domain.to_ascii_lowercase(),
        Some(Host::Ipv4(address)) => address.to_string(),
        Some(Host::Ipv6(address)) => format!("[{address}]"),
        None => String::new(),
    }
}

pub fn host_with_port(url: &Url) -> String {
    match url.port() {
        Some(port) => format!("{}:{port}", hostname(url)),
        None => hostname(url),
    }
}

pub fn is_bare_origin(url: &Url) -> bool {
    url.username().is_empty()
        && url.password().is_none_or(str::is_empty)
        && url.query().is_none_or(str::is_empty)
        && url.fragment().is_none_or(str::is_empty)
}
