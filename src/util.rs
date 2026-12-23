//! Small helpers: wide strings, URLs, files, time.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use windows::core::{HSTRING, PWSTR};

pub fn h(s: &str) -> HSTRING {
    HSTRING::from(s)
}

/// Reads a string out-parameter from a WebView2 getter and frees it.
pub fn read_pwstr(get: impl FnOnce(*mut PWSTR) -> windows::core::Result<()>) -> String {
    let mut p = PWSTR::null();
    match get(&mut p) {
        Ok(()) => webview2_com::take_pwstr(p),
        Err(_) => String::new(),
    }
}

pub fn unix_now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Writes through a temporary file so a crash can't leave a half-written one.
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path)
}

/// The host of a URL, lower-cased, without credentials or port.
pub fn host_of(url: &str) -> &str {
    let Some(at) = url.find("://") else { return "" };
    let rest = &url[at + 3..];
    let rest = &rest[..rest.find(['/', '?', '#', '\\']).unwrap_or(rest.len())];
    let rest = rest.rfind('@').map_or(rest, |i| &rest[i + 1..]);
    if rest.starts_with('[') {
        return rest.find(']').map_or(rest, |i| &rest[..=i]);
    }
    rest.split(':').next().unwrap_or("")
}

/// The host as people say it: without a leading `www.`.
pub fn short_host(url: &str) -> &str {
    let host = host_of(url);
    host.strip_prefix("www.").unwrap_or(host)
}

pub fn encode_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Turns what was typed into a URL: an address if it looks like one, a search otherwise.
pub fn resolve_input(input: &str, search_template: &str) -> String {
    let s = input.trim();
    if s.is_empty() {
        return String::new();
    }
    let lower = s.to_ascii_lowercase();
    if !s.contains(char::is_whitespace) {
        for scheme in ["https://", "http://", "file:///", "frog://"] {
            if lower.starts_with(scheme) && s.len() > scheme.len() {
                return s.to_string();
            }
        }
        for scheme in ["about:", "data:", "view-source:"] {
            if lower.starts_with(scheme) {
                return s.to_string();
            }
        }
        let b = s.as_bytes();
        if b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/') {
            return format!("file:///{}", s.replace('\\', "/"));
        }
        let authority = s.split(['/', '?', '#']).next().unwrap_or("");
        if let Some(local) = looks_like_host(authority) {
            return format!("{}://{s}", if local { "http" } else { "https" });
        }
    }
    search_template.replace("%s", &encode_query(s))
}

/// `Some(true)` for local hosts (which rarely have TLS), `Some(false)` for public ones.
fn looks_like_host(authority: &str) -> Option<bool> {
    if authority.contains('@') {
        return None;
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => (h, true),
        Some(_) => return None,
        None => (authority, false),
    };
    if host.eq_ignore_ascii_case("localhost") || host.to_ascii_lowercase().ends_with(".localhost") {
        return Some(true);
    }
    if host.parse::<std::net::Ipv4Addr>().is_ok() {
        return Some(true);
    }
    if host.is_empty() || host.starts_with('.') || host.contains("..") {
        return None;
    }
    let valid = host.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '.');
    if !valid {
        return None;
    }
    match host.trim_end_matches('.').rsplit_once('.') {
        Some((_, tld)) if tld.chars().count() >= 2 && tld.chars().all(|c| c.is_alphabetic() || c == '-') || host.contains("xn--") => {
            Some(false)
        }
        None if port => Some(true),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: &str = "https://s.test/?q=%s";

    #[test]
    fn typed_text_becomes_address_or_search() {
        for (typed, want) in [
            ("github.com", "https://github.com"),
            ("github.com/rust-lang?tab=x", "https://github.com/rust-lang?tab=x"),
            ("localhost:3000/a", "http://localhost:3000/a"),
            ("127.0.0.1", "http://127.0.0.1"),
            ("devbox:8080", "http://devbox:8080"),
            ("HTTP://Example.com", "HTTP://Example.com"),
            ("münchen.de", "https://münchen.de"),
            ("C:\\a\\b.html", "file:///C:/a/b.html"),
            ("rust lang", "https://s.test/?q=rust+lang"),
            ("what is 3.14", "https://s.test/?q=what+is+3.14"),
            ("3.14", "https://s.test/?q=3.14"),
            ("node.js?", "https://node.js?"),
            ("c++", "https://s.test/?q=c%2B%2B"),
            ("me@example.com", "https://s.test/?q=me%40example.com"),
            ("frog", "https://s.test/?q=frog"),
            ("javascript:alert(1)", "https://s.test/?q=javascript%3Aalert%281%29"),
        ] {
            assert_eq!(resolve_input(typed, S), want, "typed {typed:?}");
        }
    }

    #[test]
    fn hosts() {
        assert_eq!(host_of("https://user:pw@www.a.com:81/x@y"), "www.a.com");
        assert_eq!(host_of("https://a.com?x=//b"), "a.com");
        assert_eq!(host_of("http://[::1]:80/"), "[::1]");
        assert_eq!(host_of("about:blank"), "");
        assert_eq!(short_host("https://www.a.com/"), "a.com");
    }
}
