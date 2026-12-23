//! Brings bookmarks and history over from Chrome, Edge and Brave. Passwords stay where they
//! are: those browsers encrypt them for themselves.

use std::path::{Path, PathBuf};

use serde_json::Value;

const BROWSERS: &[(&str, &str, &str)] = &[
    ("chrome", "Google Chrome", "Google/Chrome/User Data"),
    ("edge", "Microsoft Edge", "Microsoft/Edge/User Data"),
    ("brave", "Brave", "BraveSoftware/Brave-Browser/User Data"),
];

#[derive(Default)]
pub struct Found {
    /// Address, title, folder.
    pub bookmarks: Vec<(String, String, String)>,
    /// Address, title, visits, last visit.
    pub history: Vec<(String, String, i64, i64)>,
}

fn root() -> PathBuf {
    std::env::var_os("FROG_IMPORT_FROM").or_else(|| std::env::var_os("LOCALAPPDATA")).unwrap_or_default().into()
}

/// The browsers on this PC that can be read: key and name.
pub fn sources() -> Vec<(&'static str, &'static str)> {
    BROWSERS.iter().filter(|b| root().join(b.2).join("Local State").exists()).map(|b| (b.0, b.1)).collect()
}

pub fn read(key: &str) -> Result<Found, String> {
    let (_, name, dir) = BROWSERS.iter().find(|b| b.0 == key).ok_or("Unknown browser")?;
    let dir = root().join(dir);
    let mut found = Found::default();
    for p in std::fs::read_dir(&dir).map_err(|e| format!("Couldn't read {name}: {e}"))?.flatten().map(|e| e.path()) {
        let file = p.file_name().unwrap_or_default().to_string_lossy().to_string();
        if file == "Default" || file.starts_with("Profile ") {
            read_bookmarks(&p.join("Bookmarks"), &mut found);
            read_history(&p.join("History"), &mut found);
        }
    }
    if found.bookmarks.is_empty() && found.history.is_empty() {
        return Err(format!("Nothing to bring over from {name}. If it's open, close it and try again."));
    }
    Ok(found)
}

fn read_bookmarks(file: &Path, found: &mut Found) {
    fn walk(v: &Value, folder: &str, out: &mut Vec<(String, String, String)>) {
        let name = v["name"].as_str().unwrap_or_default();
        if let Some(url) = v["url"].as_str() {
            out.push((url.into(), name.into(), folder.into()));
        }
        for c in v["children"].as_array().into_iter().flatten() {
            walk(c, name, out);
        }
    }
    let Some(all) = std::fs::read(file).ok().and_then(|d| serde_json::from_slice::<Value>(&d).ok()) else { return };
    for (_, v) in all["roots"].as_object().into_iter().flatten() {
        walk(v, "", &mut found.bookmarks);
    }
}

/// Reads a copy, since the browser keeps the original locked while it runs.
fn read_history(file: &Path, found: &mut Found) {
    let copy = std::env::temp_dir().join(format!("frog-import-{}.db", std::process::id()));
    if std::fs::copy(file, &copy).is_err() {
        return;
    }
    let run = || -> rusqlite::Result<Vec<_>> {
        let db = rusqlite::Connection::open(&copy)?;
        // Chrome counts microseconds from 1601.
        let mut q = db.prepare("SELECT url, title, visit_count, last_visit_time / 1000000 - 11644473600 FROM urls WHERE hidden = 0 ORDER BY last_visit_time DESC LIMIT 20000")?;
        let rows = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        rows.collect()
    };
    found.history.extend(run().unwrap_or_default());
    let _ = std::fs::remove_file(&copy);
}
