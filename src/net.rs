//! Minimal HTTPS over WinHTTP, which brings the system's proxy and TLS stack for free.

use std::ffi::c_void;

use windows::core::{Error, Result, PCWSTR};
use windows::Win32::Networking::WinHttp::*;

use crate::util::h;

struct Handle(*mut c_void);

impl Handle {
    fn new(p: *mut c_void) -> Result<Self> {
        if p.is_null() { Err(Error::from_thread()) } else { Ok(Self(p)) }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

const MAX_BODY: usize = 128 << 20;

pub fn get(url: &str) -> std::result::Result<String, String> {
    String::from_utf8(get_bytes(url)?).map_err(|_| "response is not UTF-8".into())
}

pub fn get_bytes(url: &str) -> std::result::Result<Vec<u8>, String> {
    get_bytes_with(url, &mut |_| {})
}

/// A server on this very computer, for tests.
pub fn is_local(url: &str) -> bool {
    url.strip_prefix("http://127.0.0.1:").is_some_and(|r| r.split('/').next().is_some_and(|p| p.parse::<u16>().is_ok()))
}

/// Like [`get_bytes`], telling `progress` how much has arrived.
pub fn get_bytes_with(url: &str, progress: &mut dyn FnMut(usize)) -> std::result::Result<Vec<u8>, String> {
    let mut body = Vec::new();
    let status = send(url, &[], None, &mut |_, chunk| {
        body.extend_from_slice(chunk);
        progress(body.len());
        body.len() < MAX_BODY
    })?;
    if status != 200 {
        return Err(format!("HTTP {status}"));
    }
    if body.len() >= MAX_BODY {
        return Err("response too large".into());
    }
    Ok(body)
}

/// Sends a request, a POST if there's a body, and hands each piece of the answer to `take`
/// with the status, until that says to stop. Gives back the status.
pub fn send(url: &str, headers: &[(&str, String)], body: Option<&str>, take: &mut dyn FnMut(u32, &[u8]) -> bool) -> std::result::Result<u32, String> {
    let secure = !is_local(url);
    let rest = if secure { url.strip_prefix("https://").ok_or("only https is supported")? } else { &url["http://".len()..] };
    let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let (host, port) = if secure { (host, 443) } else { host.split_once(':').and_then(|(h, p)| Some((h, p.parse().ok()?))).ok_or("no port")? };
    if headers.iter().any(|h| h.1.contains(['\r', '\n'])) {
        return Err("a header can't have line breaks".into());
    }
    let headers: String = headers.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect();
    fetch(host, port, path, secure, &headers, body, take).map_err(|e| e.message())
}

fn fetch(host: &str, port: u16, path: &str, secure: bool, headers: &str, body: Option<&str>, take: &mut dyn FnMut(u32, &[u8]) -> bool) -> Result<u32> {
    unsafe {
        let session = Handle::new(WinHttpOpen(&h("Frog/1.0"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0))?;
        // A model may think for a while before it says anything.
        WinHttpSetTimeouts(session.0, 10_000, 10_000, 15_000, if body.is_some() { 180_000 } else { 20_000 })?;
        let mut gzip = WINHTTP_DECOMPRESSION_FLAG_GZIP | WINHTTP_DECOMPRESSION_FLAG_DEFLATE;
        let _ = WinHttpSetOption(Some(session.0), WINHTTP_OPTION_DECOMPRESSION, Some(std::slice::from_raw_parts(&mut gzip as *mut _ as *const u8, 4)));
        let conn = Handle::new(WinHttpConnect(session.0, &h(host), port, 0))?;
        let req = Handle::new(WinHttpOpenRequest(
            conn.0,
            &h(if body.is_some() { "POST" } else { "GET" }),
            &h(path),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            if secure { WINHTTP_FLAG_SECURE } else { Default::default() },
        ))?;
        if !headers.is_empty() {
            // Keys are for this server only, so a redirect isn't followed.
            let never = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
            WinHttpSetOption(Some(req.0), WINHTTP_OPTION_REDIRECT_POLICY, Some(&never.to_ne_bytes()))?;
            let wide: Vec<u16> = headers.encode_utf16().collect();
            WinHttpAddRequestHeaders(req.0, &wide, WINHTTP_ADDREQ_FLAG_ADD)?;
        }
        let data = body.unwrap_or_default();
        WinHttpSendRequest(req.0, None, body.map(|b| b.as_ptr() as *const c_void), data.len() as u32, data.len() as u32, 0)?;
        WinHttpReceiveResponse(req.0, std::ptr::null_mut())?;

        let mut status = 0u32;
        let mut len = 4u32;
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut _ as *mut c_void),
            &mut len,
            std::ptr::null_mut(),
        )?;

        let mut chunk = vec![0u8; 64 << 10];
        loop {
            // Reading waits until the buffer is full, so only ask for what has come in already.
            let (mut ready, mut got) = (0u32, 0u32);
            WinHttpQueryDataAvailable(req.0, &mut ready)?;
            if ready > 0 {
                WinHttpReadData(req.0, chunk.as_mut_ptr() as *mut c_void, ready.min(chunk.len() as u32), &mut got)?;
            }
            if got == 0 || !take(status, &chunk[..got as usize]) {
                return Ok(status);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_this_computer_goes_without_encryption() {
        assert!(is_local("http://127.0.0.1:8080/x"));
        for url in ["http://127.0.0.1.evil.test:80/", "http://127.0.0.1:80@evil.test/", "http://localhost:80/", "http://127.0.0.1/", "https://127.0.0.1:1/"] {
            assert!(!is_local(url), "{url}");
        }
        assert!(get_bytes("http://example.com/").is_err());
    }
}
