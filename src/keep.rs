//! Keeps the user's API keys, encrypted by Windows so that only their account on this PC can
//! read them. A key goes in once and only ever leaves in a request to its own provider.

use std::path::{Path, PathBuf};

use windows::core::w;
use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::Security::Cryptography::*;

use crate::provider::Provider;
use crate::util::write_atomic;

fn path(dir: &Path, p: Provider) -> PathBuf {
    dir.join(format!("key-{}.bin", p.key()))
}

fn crypt(data: &[u8], lock: bool) -> Option<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        if lock {
            CryptProtectData(&input, w!("Frog"), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).ok()?;
        } else {
            CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).ok()?;
        }
        let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out.pbData as *mut _)));
        Some(bytes)
    }
}

/// Keeps `key`, or forgets the one there is if it's empty. False if it can't be a key.
pub fn set(dir: &Path, p: Provider, key: &str) -> bool {
    let key = key.trim();
    if key.is_empty() {
        let _ = std::fs::remove_file(path(dir, p));
        return true;
    }
    if key.len() < 12 || key.len() > 512 || !key.bytes().all(|b| b.is_ascii_graphic()) {
        return false;
    }
    crypt(key.as_bytes(), true).is_some_and(|data| write_atomic(&path(dir, p), &data).is_ok())
}

pub fn get(dir: &Path, p: Provider) -> Option<String> {
    String::from_utf8(crypt(&std::fs::read(path(dir, p)).ok()?, false)?).ok()
}

pub fn has(dir: &Path, p: Provider) -> bool {
    path(dir, p).exists()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_unreadable_on_disk() {
        let dir = std::env::temp_dir().join(format!("frog-test-keep-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(set(&dir, Provider::Gemini, "  test-key-123456 \n") && has(&dir, Provider::Gemini));
        assert_eq!(get(&dir, Provider::Gemini).as_deref(), Some("test-key-123456"));
        let raw = std::fs::read(path(&dir, Provider::Gemini)).unwrap();
        assert!(!raw.windows(8).any(|w| w == b"test-key"));
        assert!(!set(&dir, Provider::Claude, "short") && !set(&dir, Provider::Claude, "has a space in it") && get(&dir, Provider::Claude).is_none());
        assert!(set(&dir, Provider::Gemini, "") && !has(&dir, Provider::Gemini));
    }
}
