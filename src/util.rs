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

/// Milliseconds since 1970, and never the same twice while Frog runs.
pub fn unix_ms() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static LAST: AtomicU64 = AtomicU64::new(0);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let last = LAST.try_update(Ordering::Relaxed, Ordering::Relaxed, |last| Some(now.max(last + 1))).unwrap_or(0);
    now.max(last + 1)
}

/// Writes through a temporary file so a crash can't leave a half-written one.
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    let mut file = std::fs::File::create(&tmp)?;
    std::io::Write::write_all(&mut file, data)?;
    // On the disk before it takes the old one's place, or a power cut could leave neither.
    file.sync_all()?;
    drop(file);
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

/// An address without the name and password in front of the host. In `http://bank.example@site.example/`
/// that part looks like the site and isn't.
pub fn without_login(url: &str) -> String {
    let Some(from) = url.find("://").map(|i| i + 3) else { return url.into() };
    let to = url[from..].find(['/', '?', '#', '\\']).map_or(url.len(), |i| from + i);
    match url[from..to].rfind('@') {
        Some(i) => format!("{}{}", &url[..from], &url[from + i + 1..]),
        None => url.into(),
    }
}

/// Whether it's for another program: writing mail or calling a number.
pub fn is_external(s: &str) -> bool {
    !s.contains(char::is_whitespace) && ["mailto:", "tel:"].iter().any(|p| s.get(..p.len()).is_some_and(|q| q.eq_ignore_ascii_case(p)) && s.len() > p.len())
}

/// Endings of files that no website has.
const FILES: &[&str] = &[
    "js", "jsx", "mjs", "ts", "tsx", "txt", "json", "css", "scss", "html", "htm", "xml", "yml", "yaml", "toml", "lock", "ini", "log", "cfg", "conf", "csv", "sql",
    "exe", "dll", "msi", "iso", "bat", "cmd", "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "png", "jpg", "jpeg", "gif", "svg", "webp", "psd", "mp3", "wav",
    "mkv", "avi", "rar", "tar", "gz", "java", "jar", "cpp", "hpp", "php", "rb", "go", "kt", "vue", "svelte", "ipynb",
];

/// `node.js` and `readme.md` are things to look up. Some endings belong to countries too, so for
/// those only names that files usually have count.
fn is_file_name(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    let Some((name, end)) = host.split_once('.') else { return false };
    let usual = ["readme", "changelog", "contributing", "license", "security", "main", "lib", "mod", "build", "setup", "init", "index", "install", "test", "tests", "app", "manage", "run", "config"];
    FILES.contains(&end) || (matches!(end, "md" | "rs" | "py" | "sh") && usual.contains(&name))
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
        // Mail addresses aren't logins.
        let authority = if is_external(s) { "" } else { s.split(['/', '?', '#']).next().unwrap_or("") };
        let alone = s.trim_end_matches('?') == authority;
        if let Some(local) = looks_like_host(authority).filter(|_| !(alone && is_file_name(authority))) {
            return format!("{}://{s}", if local { "http" } else { "https" });
        }
    }
    search_template.replace("%s", &encode_query(s))
}

/// `Some(true)` for local hosts (which rarely have TLS), `Some(false)` for public ones.
fn looks_like_host(authority: &str) -> Option<bool> {
    if let Some((login, host)) = authority.rsplit_once('@') {
        // With a password it's a login. Without one it's a mail address, unless it's a device.
        return looks_like_host(host).filter(|&local| !login.is_empty() && (local || login.contains(':')));
    }
    if let Some((host, port)) = authority.strip_prefix('[').and_then(|s| s.split_once(']')) {
        let port = port.is_empty() || port.strip_prefix(':').is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
        return (port && host.parse::<std::net::Ipv6Addr>().is_ok()).then_some(true);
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
            ("node.js?", "https://s.test/?q=node.js%3F"),
            ("node.js", "https://s.test/?q=node.js"),
            ("README.md", "https://s.test/?q=README.md"),
            ("docs.rs", "https://docs.rs"),
            ("node.js/en", "https://node.js/en"),
            ("site.md", "https://site.md"),
            ("admin:pass@192.168.1.1/x", "http://admin:pass@192.168.1.1/x"),
            ("admin:pass@router.example", "https://admin:pass@router.example"),
            ("pi@192.168.1.7", "http://pi@192.168.1.7"),
            ("[::1]:3000", "http://[::1]:3000"),
            ("[::1]:", "https://s.test/?q=%5B%3A%3A1%5D%3A"),
            ("mailto:me@example.com", "https://s.test/?q=mailto%3Ame%40example.com"),
            ("c++", "https://s.test/?q=c%2B%2B"),
            ("me@example.com", "https://s.test/?q=me%40example.com"),
            ("frog", "https://s.test/?q=frog"),
            ("javascript:alert(1)", "https://s.test/?q=javascript%3Aalert%281%29"),
        ] {
            assert_eq!(resolve_input(typed, S), want, "typed {typed:?}");
        }
    }

    #[test]
    fn logins_are_not_shown() {
        for (url, want) in [
            ("http://www.bank.example@site.example/a@b", "http://site.example/a@b"),
            ("https://u:p@site.example", "https://site.example"),
            ("https://site.example/@me", "https://site.example/@me"),
            ("about:blank", "about:blank"),
            ("", ""),
        ] {
            assert_eq!(without_login(url), want);
        }
    }

    #[test]
    fn times_are_never_the_same() {
        let all: std::collections::HashSet<u64> = (0..1000).map(|_| unix_ms()).collect();
        assert_eq!(all.len(), 1000);
    }

    #[test]
    fn mail_goes_to_another_program() {
        assert!(is_external("mailto:me@example.com") && is_external("TEL:+123") && !is_external("mailto:") && !is_external("mailto: how") && !is_external("télé"));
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
