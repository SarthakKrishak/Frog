//! What Frog remembers: settings, the open session, history and site icons.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

use crate::util::{self, unix_now};

/// The profile everyone starts with. The engine calls its own first profile the same.
pub const FIRST_PROFILE: &str = "Default";

/// A separate set of tabs, logins and colours.
#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub theme: String,
}

/// A site on the new tab page.
#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
pub struct Site {
    pub title: String,
    pub url: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub profiles: Vec<Profile>,
    /// Where the only theme was kept before there were profiles.
    #[serde(skip_serializing)]
    pub theme: String,
    /// How strong the frame's colour is, in percent.
    pub intensity: u8,
    /// Tabs in a strip along the top instead of the sidebar.
    pub tabs_on_top: bool,
    /// Command to key combination, where it differs from the built-in one.
    pub shortcuts: BTreeMap<String, String>,
    pub hover_cards: bool,
    /// Float a playing video over other windows when leaving its tab.
    pub auto_pip: bool,
    /// Ask video sites for formats this PC decodes in hardware.
    pub video_saver: bool,
    /// The most of the processor Frog may use, in percent. 0 sets no limit.
    pub cpu_limit: u8,
    /// Hours before an unused tab is archived. 0 keeps tabs.
    pub archive_hours: u32,
    /// Sites on the new tab page. Empty shows the most visited.
    pub sites: Vec<Site>,
    /// Which AI provider the assistant uses, and the model picked for each.
    pub ai_provider: String,
    pub ai_models: BTreeMap<String, String>,
    /// Links to AI assistants on the new tab page.
    pub ai_links: bool,
    /// Whether the first-run choices have been made.
    pub welcomed: bool,
    /// `auto`, `light` or `dark`.
    pub appearance: String,
    /// A key of [`SEARCH_ENGINES`], or a URL template containing `%s`.
    pub search: String,
    pub restore: bool,
    /// Seconds before a background tab is frozen. 0 turns sleeping off.
    pub sleep_secs: u32,
    /// Minutes before a sleeping tab's process is released. 0 keeps it.
    pub release_mins: u32,
    pub shields: bool,
    pub block_cookie_notices: bool,
    pub unshielded_sites: BTreeSet<String>,
    /// Sites that may open pop-ups by themselves.
    pub popup_sites: BTreeSet<String>,
    /// Profiles that are gone but whose data hasn't been deleted yet.
    pub removed_profiles: BTreeSet<String>,
    pub blocked_total: u64,
    /// Look for new versions of Frog.
    pub updates: bool,
    /// The version that ran last, to notice an update.
    pub version: String,
    pub sidebar_open: bool,
    pub sidebar_width: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            profiles: Vec::new(),
            theme: "lily".into(),
            intensity: 100,
            tabs_on_top: false,
            shortcuts: BTreeMap::new(),
            hover_cards: true,
            auto_pip: false,
            video_saver: true,
            cpu_limit: 0,
            archive_hours: 0,
            sites: Vec::new(),
            ai_provider: "claude".into(),
            ai_models: BTreeMap::new(),
            ai_links: true,
            welcomed: false,
            appearance: "auto".into(),
            search: "google".into(),
            restore: true,
            sleep_secs: 30,
            release_mins: 30,
            shields: true,
            block_cookie_notices: false,
            unshielded_sites: BTreeSet::new(),
            popup_sites: BTreeSet::new(),
            removed_profiles: BTreeSet::new(),
            blocked_total: 0,
            updates: true,
            version: String::new(),
            sidebar_open: true,
            sidebar_width: 236.0,
        }
    }
}

pub const SEARCH_ENGINES: &[(&str, &str, &str)] = &[
    ("google", "Google", "https://www.google.com/search?q=%s"),
    ("duckduckgo", "DuckDuckGo", "https://duckduckgo.com/?q=%s"),
    ("brave", "Brave Search", "https://search.brave.com/search?q=%s"),
    ("bing", "Bing", "https://www.bing.com/search?q=%s"),
];

impl Settings {
    pub fn search_template(&self) -> &str {
        if self.search.starts_with("https://") && self.search.contains("%s") {
            return &self.search;
        }
        SEARCH_ENGINES.iter().find(|e| e.0 == self.search).unwrap_or(&SEARCH_ENGINES[0]).2
    }

    pub fn search_name(&self) -> &str {
        SEARCH_ENGINES.iter().find(|e| e.0 == self.search).map_or("your search engine", |e| e.1)
    }

    /// Clamps values that came from a file or the settings page.
    pub fn sanitize(mut self) -> Self {
        self.sidebar_width = if self.sidebar_width.is_finite() { self.sidebar_width.clamp(180.0, 420.0) } else { 236.0 };
        if self.sleep_secs != 0 {
            self.sleep_secs = self.sleep_secs.clamp(5, 86_400);
        }
        self.release_mins = self.release_mins.min(10_080);
        self.archive_hours = self.archive_hours.min(24 * 365);
        self.intensity = self.intensity.min(100);
        if self.cpu_limit != 0 {
            self.cpu_limit = self.cpu_limit.clamp(5, 90);
        }
        if !self.profiles.iter().any(|p| p.id == FIRST_PROFILE) {
            self.profiles.insert(0, Profile { id: FIRST_PROFILE.into(), name: "Personal".into(), theme: self.theme.clone() });
        }
        self.theme = Settings::default().theme;
        // Keys Frog can't recognise would leave a command with none that work.
        self.shortcuts.retain(|_, keys| keys.is_empty() || crate::keys::parse(keys).is_some());
        for p in &mut self.profiles {
            p.id.retain(|c| c.is_ascii_alphanumeric());
            p.name = p.name.trim().chars().take(24).collect();
            if p.name.is_empty() {
                p.name = "Profile".into();
            }
        }
        let profiles = &self.profiles;
        self.removed_profiles.retain(|id| is_profile_id(id) && !profiles.iter().any(|p| p.id == *id));
        self
    }
}

/// Whether `id` is one Frog gives to profiles: a "p" and a hexadecimal number.
fn is_profile_id(id: &str) -> bool {
    id.strip_prefix('p').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}

#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
pub struct SavedTab {
    pub url: String,
    pub title: String,
    #[serde(default)]
    pub pinned: bool,
    /// Zero, or the group it's in.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub group: u32,
    /// Zero, or a number shared by the tabs shown side by side with it.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub split: u32,
    #[serde(default)]
    pub profile: String,
    /// When it was last looked at.
    #[serde(default)]
    pub used: i64,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
pub struct Group {
    pub id: u32,
    pub name: String,
    pub color: u8,
    pub collapsed: bool,
    pub profile: String,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
pub struct SavedWindow {
    pub tabs: Vec<SavedTab>,
    pub active: usize,
    /// Left, top, right, bottom of the restored (not maximized) window.
    pub bounds: Option<[i32; 4]>,
    #[serde(default)]
    pub maximized: bool,
    #[serde(default)]
    pub groups: Vec<Group>,
    #[serde(default)]
    pub profile: String,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
pub struct Session {
    pub windows: Vec<SavedWindow>,
}

#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Visit {
    pub url: String,
    pub title: String,
    pub last: i64,
}

pub struct Store {
    pub dir: PathBuf,
    db: Connection,
}

fn read_json<T: serde::de::DeserializeOwned + Default>(path: &Path) -> T {
    let Ok(data) = std::fs::read(path) else { return T::default() };
    serde_json::from_slice(&data).unwrap_or_else(|_| {
        // Keep the unreadable file for recovery instead of overwriting it.
        let _ = std::fs::rename(path, path.with_extension("damaged"));
        T::default()
    })
}

impl Store {
    pub fn open(dir: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        // The sign-in of a chat that older versions had: a secret with no use any more.
        let _ = std::fs::remove_file(dir.join("claude.key"));
        let path = dir.join("history.db");
        let db = Self::open_db(&path).or_else(|_| {
            let _ = std::fs::rename(&path, path.with_extension("damaged"));
            Self::open_db(&path)
        });
        Ok(Self { dir: dir.to_path_buf(), db: db.map_err(|e| e.to_string())? })
    }

    fn open_db(path: &Path) -> rusqlite::Result<Connection> {
        let db = Connection::open(path)?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA cache_size=-512;
             CREATE TABLE IF NOT EXISTS history(url TEXT PRIMARY KEY, title TEXT NOT NULL, visits INTEGER NOT NULL, last INTEGER NOT NULL) WITHOUT ROWID;
             CREATE INDEX IF NOT EXISTS history_last ON history(last);
             CREATE TABLE IF NOT EXISTS bookmarks(url TEXT PRIMARY KEY, title TEXT NOT NULL, folder TEXT NOT NULL, added INTEGER NOT NULL) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS closed(id INTEGER PRIMARY KEY, url TEXT NOT NULL, title TEXT NOT NULL, profile TEXT NOT NULL, at INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS notes(id TEXT PRIMARY KEY, body TEXT NOT NULL, at INTEGER NOT NULL) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS costs(day INTEGER NOT NULL, model TEXT NOT NULL, usd REAL NOT NULL, tasks INTEGER NOT NULL, PRIMARY KEY(day, model)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS icons(host TEXT PRIMARY KEY, png BLOB NOT NULL) WITHOUT ROWID;",
        )?;
        db.execute("DELETE FROM history WHERE last < ?", [unix_now() - 180 * 86_400])?;
        db.execute("DELETE FROM closed WHERE id <= (SELECT max(id) FROM closed) - 200", [])?;
        Ok(db)
    }

    pub fn load_settings(&self) -> Settings {
        read_json::<Settings>(&self.dir.join("settings.json")).sanitize()
    }

    /// Profiles the engine still has data of, but that aren't in the settings any more.
    pub fn leftover_profiles(&self, s: &Settings) -> Vec<String> {
        let Ok(all) = std::fs::read_dir(self.dir.join("engine").join("EBWebView")) else { return vec![] };
        all.flatten()
            .filter(|d| d.path().join("Preferences").exists())
            // The engine puts its own word in front of the name it was given.
            .filter_map(|d| d.file_name().to_str()?.strip_prefix("WV2Profile_").map(String::from))
            .filter(|n| is_profile_id(n) && !s.profiles.iter().any(|p| p.id == *n))
            .collect()
    }

    pub fn save_settings(&self, s: &Settings) {
        if let Ok(data) = serde_json::to_vec_pretty(s) {
            let _ = util::write_atomic(&self.dir.join("settings.json"), &data);
        }
    }

    pub fn load_session(&self) -> Session {
        let mut s: Session = read_json(&self.dir.join("session.json"));
        // Pages of Frog's own that an older version had.
        for w in &mut s.windows {
            // The assistant only lives in its panel.
            let gone = |t: &SavedTab| t.url.starts_with("frog://") && (crate::pages::content(&t.url).is_none() || t.url.starts_with("frog://chat"));
            w.active -= w.tabs.iter().take(w.active).filter(|t| gone(t)).count();
            w.tabs.retain(|t| !gone(t));
            w.active = w.active.min(w.tabs.len().saturating_sub(1));
        }
        s
    }

    pub fn save_session(&self, s: &Session) {
        if let Ok(data) = serde_json::to_vec(s) {
            let _ = util::write_atomic(&self.dir.join("session.json"), &data);
        }
    }

    pub fn record_visit(&self, url: &str, title: &str) {
        if !url.starts_with("http") || url.len() > 4096 {
            return;
        }
        let _ = self.db.prepare_cached(
            "INSERT INTO history VALUES(?1, ?2, 1, ?3)
             ON CONFLICT(url) DO UPDATE SET visits = visits + 1, last = ?3, title = CASE WHEN ?2 = '' THEN title ELSE ?2 END",
        ).and_then(|mut q| q.execute(params![url, title, unix_now()]));
    }

    pub fn update_title(&self, url: &str, title: &str) {
        let _ = self.db.prepare_cached("UPDATE history SET title = ?2 WHERE url = ?1").and_then(|mut q| q.execute(params![url, title]));
    }

    /// Pages matching every word, best first: often visited, recent, and matching in the host.
    pub fn search(&self, query: &str, limit: usize) -> Vec<Visit> {
        let words: Vec<String> = query.split_whitespace().take(6).map(|w| {
            let escaped = w.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
            format!("%{escaped}%")
        }).collect();
        let mut sql = String::from("SELECT url, title, last FROM history");
        for i in 0..words.len() {
            sql.push_str(if i == 0 { " WHERE " } else { " AND " });
            sql.push_str(&format!("(url LIKE ?{0} ESCAPE '\\' OR title LIKE ?{0} ESCAPE '\\')", i + 1));
        }
        if words.is_empty() {
            sql.push_str(" ORDER BY last DESC");
        } else {
            let n = words.len();
            sql.push_str(&format!(
                " ORDER BY (min(visits, 40) + 12 * (url LIKE '%//' || substr(?1, 2) ESCAPE '\\' OR url LIKE '%//www.' || substr(?1, 2) ESCAPE '\\')) * 1.0 / (1 + (?{} - last) / 604800.0) DESC",
                n + 1
            ));
        }
        sql.push_str(&format!(" LIMIT {limit}"));
        let run = || -> rusqlite::Result<Vec<Visit>> {
            let mut q = self.db.prepare_cached(&sql)?;
            let mut args: Vec<Box<dyn rusqlite::ToSql>> = words.iter().map(|w| Box::new(w.clone()) as _).collect();
            if !words.is_empty() {
                args.push(Box::new(unix_now()));
            }
            let rows = q.query_map(rusqlite::params_from_iter(args.iter()), |r| Ok(Visit { url: r.get(0)?, title: r.get(1)?, last: r.get(2)? }))?;
            rows.collect()
        };
        run().unwrap_or_default()
    }

    /// The most visited host starting with `prefix`, to complete an address as it's typed.
    pub fn complete_host(&self, prefix: &str) -> Option<String> {
        if prefix.len() < 2 || !prefix.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-') {
            return None;
        }
        let mut q = self.db.prepare_cached(
            "SELECT url FROM history WHERE url LIKE 'https://' || ?1 || '%' OR url LIKE 'https://www.' || ?1 || '%' ORDER BY visits DESC, last DESC LIMIT 1",
        ).ok()?;
        let url: String = q.query_row([prefix], |r| r.get(0)).ok()?;
        let host = util::short_host(&url);
        host.starts_with(&prefix.to_ascii_lowercase()).then(|| host.to_string())
    }

    /// The front pages of the sites visited most, for the new tab page.
    pub fn top_sites(&self, limit: usize) -> Vec<Site> {
        let run = || -> rusqlite::Result<Vec<(String, String, i64)>> {
            let mut q = self.db.prepare_cached("SELECT url, title, visits FROM history WHERE url NOT LIKE '%/search?%' ORDER BY visits DESC, last DESC LIMIT 200")?;
            let rows = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            rows.collect()
        };
        let mut sites: Vec<(Site, i64)> = Vec::new();
        for (url, title, visits) in run().unwrap_or_default() {
            let host = util::host_of(&url).to_string();
            match sites.iter_mut().find(|(s, _)| util::host_of(&s.url) == host) {
                Some((_, n)) => *n += visits,
                None => {
                    let scheme = if url.starts_with("http://") { "http" } else { "https" };
                    let front = url.trim_end_matches('/').ends_with(&host);
                    let title = if front && !title.is_empty() { title } else { util::short_host(&url).to_string() };
                    sites.push((Site { title, url: format!("{scheme}://{host}/") }, visits));
                }
            }
        }
        sites.sort_by_key(|(_, n)| -n);
        sites.into_iter().take(limit).map(|(s, _)| s).collect()
    }

    // ---- Closed and archived tabs ---------------------------------------------------------

    pub fn push_closed(&self, url: &str, title: &str, profile: &str) {
        let _ = self.db.execute("INSERT INTO closed(url, title, profile, at) VALUES(?, ?, ?, ?)", params![url, title, profile, unix_now()]);
    }

    pub fn closed(&self, limit: usize) -> Vec<(i64, Visit)> {
        let run = || -> rusqlite::Result<Vec<(i64, Visit)>> {
            let mut q = self.db.prepare_cached("SELECT id, url, title, at FROM closed ORDER BY id DESC LIMIT ?")?;
            let rows = q.query_map([limit as i64], |r| Ok((r.get(0)?, Visit { url: r.get(1)?, title: r.get(2)?, last: r.get(3)? })))?;
            rows.collect()
        };
        run().unwrap_or_default()
    }

    /// Takes a closed tab off the list to reopen it: the given one, or the latest.
    pub fn take_closed(&self, id: Option<i64>) -> Option<(String, String)> {
        let id = match id {
            Some(id) => id,
            None => self.closed(1).first()?.0,
        };
        let row = self.db.query_row("SELECT url, profile FROM closed WHERE id = ?", [id], |r| Ok((r.get(0)?, r.get(1)?))).ok();
        let _ = self.db.execute("DELETE FROM closed WHERE id = ?", [id]);
        row
    }

    // ---- Bookmarks and notes ---------------------------------------------------------------

    /// Adds a bookmark, or removes it if it's there. True if it was added.
    pub fn toggle_bookmark(&self, url: &str, title: &str) -> bool {
        if self.db.execute("DELETE FROM bookmarks WHERE url = ?", [url]).unwrap_or(0) > 0 {
            return false;
        }
        self.add_bookmarks(&[(url.into(), title.into(), String::new())]) == 1
    }

    /// Adds many bookmarks at once (address, title, folder). Known addresses are left alone.
    pub fn add_bookmarks(&self, all: &[(String, String, String)]) -> usize {
        let run = || -> rusqlite::Result<usize> {
            let tx = self.db.unchecked_transaction()?;
            let mut n = 0;
            for (url, title, folder) in all.iter().filter(|b| b.0.starts_with("http")) {
                n += tx.prepare_cached("INSERT OR IGNORE INTO bookmarks VALUES(?, ?, ?, ?)")?.execute(params![url, title, folder, unix_now()])?;
            }
            tx.commit()?;
            Ok(n)
        };
        run().unwrap_or(0)
    }

    /// Adds visits from another browser (address, title, visits, last).
    pub fn add_history(&self, all: &[(String, String, i64, i64)]) -> usize {
        let run = || -> rusqlite::Result<usize> {
            let tx = self.db.unchecked_transaction()?;
            let mut n = 0;
            for (url, title, visits, last) in all.iter().filter(|v| v.0.starts_with("http") && v.0.len() <= 4096) {
                n += tx.prepare_cached("INSERT OR IGNORE INTO history VALUES(?, ?, ?, ?)")?.execute(params![url, title, visits, last])?;
            }
            tx.commit()?;
            Ok(n)
        };
        run().unwrap_or(0)
    }

    pub fn is_bookmarked(&self, url: &str) -> bool {
        self.db.prepare_cached("SELECT 1 FROM bookmarks WHERE url = ?").and_then(|mut q| q.exists([url])).unwrap_or(false)
    }

    pub fn move_bookmark(&self, url: &str, folder: &str) {
        let _ = self.db.execute("UPDATE bookmarks SET folder = ?2 WHERE url = ?1", params![url, folder]);
    }

    pub fn rename_folder(&self, from: &str, to: &str) {
        if !from.is_empty() && !to.is_empty() {
            let _ = self.db.execute("UPDATE bookmarks SET folder = ?2 WHERE folder = ?1", [from, to]);
        }
    }

    /// Address, title, folder and time of each bookmark whose text contains `query`.
    pub fn bookmarks(&self, query: &str, limit: usize) -> Vec<(String, String, String, i64)> {
        let run = || -> rusqlite::Result<Vec<_>> {
            let mut q = self.db.prepare_cached(
                "SELECT url, title, folder, added FROM bookmarks WHERE instr(lower(url || ' ' || title || ' ' || folder), lower(?1)) ORDER BY folder, added DESC, title LIMIT ?2",
            )?;
            let rows = q.query_map(params![query, limit as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
            rows.collect()
        };
        run().unwrap_or_default()
    }

    pub fn note(&self, id: &str) -> String {
        self.db.query_row("SELECT body FROM notes WHERE id = ?", [id], |r| r.get(0)).unwrap_or_default()
    }

    pub fn save_note(&self, id: &str, body: &str) {
        let _ = if body.trim().is_empty() {
            self.db.execute("DELETE FROM notes WHERE id = ?", [id])
        } else {
            self.db.execute("INSERT OR REPLACE INTO notes VALUES(?, ?, ?)", params![id, body, unix_now()])
        };
    }

    /// Every note, newest first: its id, first line and time.
    pub fn notes(&self) -> Vec<(String, String, i64)> {
        let run = || -> rusqlite::Result<Vec<_>> {
            let mut q = self.db.prepare_cached("SELECT id, substr(body, 1, 200), at FROM notes ORDER BY at DESC LIMIT 200")?;
            let rows = q.query_map([], |r| Ok((r.get(0)?, r.get::<_, String>(1)?.trim().lines().next().unwrap_or_default().to_string(), r.get(2)?)))?;
            rows.collect()
        };
        run().unwrap_or_default()
    }

    /// Adds what a request to an AI provider cost, in dollars.
    pub fn add_ai_cost(&self, model: &str, usd: f64, new_task: bool) {
        let _ = self.db.execute(
            "INSERT INTO costs VALUES(?1, ?2, ?3, ?4) ON CONFLICT(day, model) DO UPDATE SET usd = usd + ?3, tasks = tasks + ?4",
            params![unix_now() / 86_400, model, usd, new_task as i64],
        );
    }

    /// Model, dollars and number of tasks over the last `days`, dearest first.
    pub fn ai_costs(&self, days: i64) -> Vec<(String, f64, i64)> {
        let Ok(mut q) = self.db.prepare_cached("SELECT model, sum(usd), sum(tasks) FROM costs WHERE day > ? GROUP BY model ORDER BY sum(usd) DESC") else { return vec![] };
        q.query_map([unix_now() / 86_400 - days], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map(|rows| rows.flatten().collect()).unwrap_or_default()
    }

    pub fn ai_cost(&self, days: i64) -> f64 {
        self.ai_costs(days).iter().map(|c| c.1).sum()
    }

    pub fn forget(&self, url: &str) {
        let _ = self.db.execute("DELETE FROM history WHERE url = ?", [url]);
    }

    pub fn clear_history(&self) {
        let _ = self.db.execute_batch("DELETE FROM history; DELETE FROM closed; DELETE FROM icons; VACUUM;");
    }

    pub fn icon(&self, host: &str) -> Option<Vec<u8>> {
        self.db.prepare_cached("SELECT png FROM icons WHERE host = ?").ok()?.query_row([host], |r| r.get(0)).ok()
    }

    pub fn save_icon(&self, host: &str, png: &[u8]) {
        if !host.is_empty() && png.len() < 64 << 10 {
            let _ = self.db.prepare_cached("INSERT OR REPLACE INTO icons VALUES(?, ?)").and_then(|mut q| q.execute(params![host, png]));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(name: &str) -> Store {
        let dir = std::env::temp_dir().join(format!("frog-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Store::open(&dir).unwrap()
    }

    #[test]
    fn history_ranks_and_completes() {
        let s = store("history");
        for _ in 0..5 {
            s.record_visit("https://github.com/", "GitHub");
        }
        s.record_visit("https://www.example.com/github-tips", "Tips");
        s.record_visit("https://a.test/100%_off", "Sale");
        s.record_visit("frog://settings", "Settings");
        let urls: Vec<_> = s.search("github", 9).into_iter().map(|v| v.url).collect();
        assert_eq!(urls, ["https://github.com/", "https://www.example.com/github-tips"]);
        assert_eq!(s.search("100%_", 9).len(), 1, "wildcards are literal");
        assert_eq!(s.search("", 9).len(), 3);
        assert_eq!(s.complete_host("gi").as_deref(), Some("github.com"));
        assert_eq!(s.complete_host("exam").as_deref(), Some("example.com"));
        assert_eq!(s.complete_host("g%"), None);
        s.forget("https://github.com/");
        assert_eq!(s.complete_host("gi"), None);
    }

    #[test]
    fn damaged_files_are_set_aside() {
        let s = store("damaged");
        std::fs::write(s.dir.join("settings.json"), "{oops").unwrap();
        assert_eq!(s.load_settings(), Settings::default().sanitize());
        assert!(s.dir.join("settings.damaged").exists());
        std::fs::write(s.dir.join("settings.json"), r#"{"theme":"sky","sidebar_width":9000,"sleep_secs":1}"#).unwrap();
        let loaded = s.load_settings();
        assert_eq!((loaded.profiles[0].theme.as_str(), loaded.sidebar_width, loaded.sleep_secs), ("sky", 420.0, 5));
    }

    #[test]
    fn bookmarks_notes_and_closed_tabs() {
        let s = store("library");
        assert!(s.toggle_bookmark("https://a.test/", "Alpha"));
        assert_eq!(s.add_bookmarks(&[("https://a.test/".into(), "Again".into(), String::new()), ("https://b.test/".into(), "Beta".into(), "Work".into()), ("javascript:x".into(), "No".into(), String::new())]), 1);
        assert_eq!(s.bookmarks("WORK", 9).len(), 1);
        s.rename_folder("Work", "Jobs");
        s.move_bookmark("https://a.test/", "Jobs");
        assert_eq!(s.bookmarks("jobs", 9).len(), 2);
        assert!(s.is_bookmarked("https://a.test/") && !s.toggle_bookmark("https://a.test/", "Alpha") && !s.is_bookmarked("https://a.test/"));
        s.push_closed("https://one.test/", "One", "Default");
        s.push_closed("https://two.test/", "Two", "p2");
        assert_eq!(s.take_closed(None), Some(("https://two.test/".into(), "p2".into())));
        assert_eq!(s.closed(9).len(), 1);
        s.save_note("n1", "First line\nmore");
        assert_eq!((s.note("n1").as_str(), s.notes()[0].1.as_str()), ("First line\nmore", "First line"));
        s.save_note("n1", " ");
        assert!(s.notes().is_empty());
    }

    #[test]
    fn costs_add_up() {
        let s = store("costs");
        s.add_ai_cost("a", 0.25, true);
        s.add_ai_cost("a", 0.5, false);
        s.add_ai_cost("b", 1.0, true);
        assert_eq!(s.ai_costs(30), [("b".to_string(), 1.0, 1), ("a".to_string(), 0.75, 1)]);
        assert_eq!(s.ai_cost(30), 1.75);
    }

    #[test]
    fn top_sites_add_up_by_host() {
        let s = store("top");
        s.record_visit("https://news.test/a", "Story");
        s.record_visit("https://news.test/b", "Other story");
        s.record_visit("https://shop.test/", "Shop");
        let top = s.top_sites(5);
        assert_eq!((top[0].url.as_str(), top[0].title.as_str(), top[1].title.as_str()), ("https://news.test/", "news.test", "Shop"));
    }

    #[test]
    fn session_round_trips() {
        let s = store("session");
        let session = Session { windows: vec![SavedWindow { tabs: vec![SavedTab { url: "https://a.test/".into(), title: "A".into(), pinned: true, group: 7, ..Default::default() }], active: 0, bounds: Some([1, 2, 3, 4]), maximized: true, groups: vec![Group { id: 7, name: "Work".into(), ..Default::default() }], profile: "p2".into() }] };
        s.save_session(&session);
        assert_eq!(s.load_session(), session);
        let tab = |url: &str| SavedTab { url: url.into(), ..Default::default() };
        s.save_session(&Session { windows: vec![SavedWindow { tabs: vec![tab("frog://chat"), tab("frog://settings"), tab("https://b.test/")], active: 2, ..Default::default() }] });
        let w = &s.load_session().windows[0];
        assert_eq!((w.tabs.len(), w.tabs[w.active].url.as_str()), (2, "https://b.test/"), "pages Frog no longer has are dropped");
    }
}
