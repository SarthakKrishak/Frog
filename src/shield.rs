//! Ad and tracker blocking, on Brave's `adblock` engine.
//!
//! The engine lives on the UI thread, where WebView2 raises its events. Lists are
//! downloaded and compiled on a worker, which hands back a ready-to-map buffer.

use std::cell::RefCell;
use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use adblock::lists::{FilterSet, ParseOptions};
use adblock::request::Request;
use adblock::resources::{PermissionMask, Resource};
use adblock::Engine;
use base64::Engine as _;

use crate::{net, util};

const EASYLIST: &[u8] = include_bytes!("../assets/filters/easylist.txt.gz");
const EASYPRIVACY: &[u8] = include_bytes!("../assets/filters/easyprivacy.txt.gz");

const RESOURCES: &str = "https://raw.githubusercontent.com/brave/adblock-resources/master/dist/resources.json";
/// Mirrors the lists Brave turns on by default.
const LISTS: &[(&str, &str)] = &[
    ("easylist", "https://easylist.to/easylist/easylist.txt"),
    ("easyprivacy", "https://easylist.to/easylist/easyprivacy.txt"),
    ("ubo-filters", "https://ublockorigin.github.io/uAssets/filters/filters.min.txt"),
    ("ubo-privacy", "https://ublockorigin.github.io/uAssets/filters/privacy.min.txt"),
    ("ubo-unbreak", "https://ublockorigin.github.io/uAssets/filters/unbreak.min.txt"),
    ("ubo-quick-fixes", "https://ublockorigin.github.io/uAssets/filters/quick-fixes.min.txt"),
    ("brave-unbreak", "https://raw.githubusercontent.com/brave/adblock-lists/master/brave-unbreak.txt"),
    ("brave-unbreak-2", "https://raw.githubusercontent.com/brave/adblock-lists/master/brave-lists/brave-unbreak.txt"),
    ("brave-specific", "https://raw.githubusercontent.com/brave/adblock-lists/master/brave-lists/brave-specific.txt"),
    ("brave-firstparty", "https://raw.githubusercontent.com/brave/adblock-lists/master/brave-lists/brave-firstparty.txt"),
];
const COOKIE_LISTS: &[(&str, &str)] = &[
    ("cookies-fanboy", "https://secure.fanboy.co.nz/fanboy-cookiemonster_ubo.txt"),
    ("cookies-ubo", "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/annoyances-cookies.txt"),
    ("cookies-brave", "https://raw.githubusercontent.com/brave/adblock-lists/master/brave-lists/brave-cookie-specific.txt"),
];

const MAX_AGE: Duration = Duration::from_secs(24 * 3600);

/// What a worker hands to the UI thread.
pub struct Compiled {
    engine: Vec<u8>,
    resources: Vec<Resource>,
}

#[derive(Debug, PartialEq)]
pub enum Verdict {
    Allow,
    Block,
    /// Serve this harmless stand-in, so scripts that expect the original keep working.
    Replace { mime: String, body: Vec<u8> },
}

#[derive(Default)]
pub struct Shield {
    engine: Option<Engine>,
    /// Selectors that apply to every site. Tested once per page instead of being injected
    /// wholesale, because thousands of idle CSS rules slow down every style recalculation.
    everywhere: Vec<String>,
}

/// Per-page data needed to finish element hiding once the DOM exists.
#[derive(Default, Clone)]
pub struct PageRules {
    pub exceptions: HashSet<String>,
    pub allow_generic: bool,
}

thread_local! {
    static SHIELD: RefCell<Shield> = RefCell::default();
}

pub fn install(c: Compiled) -> bool {
    let Some(shield) = Shield::new(c) else { return false };
    SHIELD.with(|s| *s.borrow_mut() = shield);
    true
}

pub fn with<R>(f: impl FnOnce(&Shield) -> R) -> R {
    SHIELD.with(|s| f(&s.borrow()))
}

impl Shield {
    pub fn new(c: Compiled) -> Option<Self> {
        let mut engine = Engine::default();
        engine.deserialize(&c.engine).ok()?;
        engine.use_resources(c.resources);
        // A host no list mentions gets exactly the rules that apply everywhere.
        let everywhere = engine.url_cosmetic_resources("https://no-such-site.invalid/").hide_selectors;
        Some(Self { engine: Some(engine), everywhere: everywhere.into_iter().collect() })
    }

    pub fn check(&self, url: &str, page: &str, kind: &str) -> Verdict {
        let Some(engine) = &self.engine else { return Verdict::Allow };
        let Ok(req) = Request::new(url, page, kind, "get") else { return Verdict::Allow };
        let r = engine.check_network_request(&req);
        if !r.should_block() {
            return Verdict::Allow;
        }
        match r.redirect.as_deref().and_then(parse_data_url) {
            Some((mime, body)) => Verdict::Replace { mime, body },
            None => Verdict::Block,
        }
    }

    /// The script to run before the page's own, and what is needed for [`Self::sweep`].
    pub fn page_start(&self, url: &str) -> (Option<String>, PageRules) {
        let Some(engine) = &self.engine else { return Default::default() };
        let r = engine.url_cosmetic_resources(url);
        let everywhere: HashSet<&str> = self.everywhere.iter().map(String::as_str).collect();
        let own: Vec<&String> = r.hide_selectors.iter().filter(|s| !everywhere.contains(s.as_str())).collect();
        let rules = PageRules { exceptions: r.exceptions, allow_generic: !r.generichide };
        if own.is_empty() && r.injected_script.is_empty() {
            return (None, rules);
        }
        // Frames run this too, but the rules were chosen for the page's own host.
        let host = serde_json::to_string(util::host_of(url)).unwrap_or_default();
        let hide = if own.is_empty() { String::new() } else { hide_js(&own) };
        let script = format!("if(location.hostname==={host}){{{hide}\n{}\n}}", r.injected_script);
        (Some(script), rules)
    }

    /// Given the class names and ids on a page, returns a script hiding the ad slots among them.
    pub fn sweep(&self, seen: &Seen, rules: &PageRules, first: bool) -> Option<String> {
        let engine = self.engine.as_ref()?;
        if !rules.allow_generic {
            return None;
        }
        let known = engine.hidden_class_id_selectors(&seen.classes, &seen.ids, &rules.exceptions);
        let mut js = if known.is_empty() { String::new() } else { hide_js(&known) };
        if first && !self.everywhere.is_empty() {
            let probe: Vec<&String> = self.everywhere.iter().filter(|s| !rules.exceptions.contains(*s)).collect();
            js.push_str(&format!(
                "{{const m={}.filter(s=>{{try{{return document.querySelector(s)}}catch{{return 0}}}});if(m.length){{{}}}}}",
                serde_json::to_string(&probe).ok()?,
                ADD_SHEET.replace("$LIST", "m"),
            ));
        }
        (!js.is_empty()).then_some(js)
    }
}

/// A constructed stylesheet isn't subject to the page's CSP. One rule per selector, so an
/// unsupported selector only loses itself.
const ADD_SHEET: &str = "const c=new CSSStyleSheet;c.replaceSync($LIST.map(s=>s+'{display:none!important}').join('\\n'));document.adoptedStyleSheets=[...document.adoptedStyleSheets,c]";

fn hide_js<S: serde::Serialize>(selectors: &[S]) -> String {
    let list = serde_json::to_string(selectors).unwrap_or_else(|_| "[]".into());
    format!("try{{const l={list};{}}}catch{{}}", ADD_SHEET.replace("$LIST", "l"))
}

#[derive(serde::Deserialize, Default)]
pub struct Seen {
    #[serde(rename = "c")]
    pub classes: Vec<String>,
    #[serde(rename = "i")]
    pub ids: Vec<String>,
}

/// Collects every class and id on the page in one pass.
pub const COLLECT_JS: &str = "(()=>{const c=new Set,i=new Set;for(const e of document.querySelectorAll('[class],[id]')){if(e.id)i.add(String(e.id));for(const k of e.classList)c.add(k);if(c.size>8000)break}return{c:[...c],i:[...i]}})()";

fn parse_data_url(url: &str) -> Option<(String, Vec<u8>)> {
    let (meta, data) = url.strip_prefix("data:")?.split_once(',')?;
    let mime = meta.strip_suffix(";base64")?;
    let body = base64::prelude::BASE64_STANDARD.decode(data).ok()?;
    Some((mime.to_string(), body))
}

// ---- Worker side -------------------------------------------------------------------------

fn cache_file(dir: &Path, cookies: bool) -> PathBuf {
    dir.join(if cookies { "engine-cookies.dat" } else { "engine.dat" })
}

fn lists(cookies: bool) -> impl Iterator<Item = &'static (&'static str, &'static str)> {
    LISTS.iter().chain(COOKIE_LISTS.iter().filter(move |_| cookies))
}

fn is_fresh(path: &Path) -> bool {
    path.metadata()
        .and_then(|m| m.modified())
        .is_ok_and(|t| SystemTime::now().duration_since(t).unwrap_or_default() < MAX_AGE)
}

/// When the lists were last downloaded, if ever.
pub fn last_update(dir: &Path) -> Option<i64> {
    let t = dir.join("easylist.txt").metadata().and_then(|m| m.modified()).ok()?;
    t.duration_since(SystemTime::UNIX_EPOCH).ok().map(|d| d.as_secs() as i64)
}

pub fn needs_update(dir: &Path, cookies: bool) -> bool {
    lists(cookies).any(|(name, _)| !is_fresh(&dir.join(format!("{name}.txt"))))
}

/// The fastest engine available right now: the cached one, or one built from what's on disk.
pub fn load(dir: &Path, cookies: bool) -> Compiled {
    if let Ok(engine) = std::fs::read(cache_file(dir, cookies)) {
        if Engine::default().deserialize(&engine).is_ok() {
            return Compiled { engine, resources: read_resources(dir) };
        }
    }
    build(dir, cookies)
}

pub fn build(dir: &Path, cookies: bool) -> Compiled {
    let mut set = FilterSet::new(false);
    let mut add = |text: &str| {
        let opts = ParseOptions { permissions: PermissionMask::from_bits(1), ..Default::default() };
        set.add_filter_list(preprocess(text), opts);
    };
    let mut have_downloads = false;
    for (name, _) in lists(cookies) {
        match std::fs::read_to_string(dir.join(format!("{name}.txt"))) {
            Ok(text) => {
                have_downloads = true;
                add(&text);
            }
            Err(_) => match *name {
                "easylist" => add(&gunzip(EASYLIST)),
                "easyprivacy" => add(&gunzip(EASYPRIVACY)),
                _ => {}
            },
        }
    }
    let engine = Engine::new_with_filter_set(set).serialize();
    if have_downloads {
        let _ = util::write_atomic(&cache_file(dir, cookies), &engine);
    }
    Compiled { engine, resources: read_resources(dir) }
}

/// Downloads every list that is missing or stale. Keeps the old copy of any that fail.
pub fn update(dir: &Path, cookies: bool, force: bool) -> Result<usize, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut wanted: Vec<(PathBuf, &str)> = lists(cookies).map(|(n, u)| (dir.join(format!("{n}.txt")), *u)).collect();
    wanted.push((dir.join("resources.json"), RESOURCES));
    let (mut updated, mut last_error) = (0, None);
    for (path, url) in wanted {
        if !force && is_fresh(&path) {
            continue;
        }
        let valid = |t: &str| if url == RESOURCES { serde_json::from_str::<Vec<Resource>>(t).is_ok() } else { looks_like_list(t) };
        match net::get(url) {
            Ok(text) if valid(&text) => {
                util::write_atomic(&path, text.as_bytes()).map_err(|e| e.to_string())?;
                updated += 1;
            }
            Ok(_) => last_error = Some(format!("{url}: not a filter list")),
            Err(e) => last_error = Some(format!("{url}: {e}")),
        }
    }
    match last_error {
        Some(e) if updated == 0 => Err(e),
        _ => Ok(updated),
    }
}

/// Guards against captive portals and error pages served with a 200.
fn looks_like_list(text: &str) -> bool {
    let start = text.trim_start_matches('\u{feff}').trim_start();
    !start.is_empty() && !start.starts_with('<') && !start.starts_with('{')
}

fn read_resources(dir: &Path) -> Vec<Resource> {
    std::fs::read_to_string(dir.join("resources.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn gunzip(data: &[u8]) -> String {
    let mut out = String::new();
    let _ = flate2::read::GzDecoder::new(data).read_to_string(&mut out);
    out
}

/// Applies uBlock Origin's `!#if` blocks, which the engine would otherwise read as comments
/// and so load rules meant for other browsers.
fn preprocess(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut stack: Vec<bool> = Vec::new();
    for line in text.lines() {
        if let Some(directive) = line.strip_prefix("!#") {
            if let Some(cond) = directive.strip_prefix("if ") {
                stack.push(eval_condition(cond));
            } else if directive.starts_with("else") {
                if let Some(top) = stack.last_mut() {
                    *top = !*top;
                }
            } else if directive.starts_with("endif") {
                stack.pop();
            }
        } else if stack.iter().all(|&on| on) {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

fn eval_condition(cond: &str) -> bool {
    cond.split("||").any(|any| {
        any.split("&&").all(|term| {
            let term = term.trim().trim_matches(['(', ')']).trim();
            let (negated, name) = term.strip_prefix('!').map_or((false, term), |n| (true, n.trim()));
            matches!(name, "env_chromium" | "ext_ublock" | "cap_user_stylesheet" | "true") != negated
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shield(rules: &str, resources: Vec<Resource>) -> Shield {
        let mut set = FilterSet::new(false);
        set.add_filter_list(rules.into(), ParseOptions::default());
        Shield::new(Compiled { engine: Engine::new_with_filter_set(set).serialize(), resources }).unwrap()
    }

    #[test]
    fn bundled_lists_block_ads_and_spare_content() {
        let dir = std::env::temp_dir().join("frog-no-lists-here");
        let s = Shield::new(build(&dir, false)).unwrap();
        let page = "https://news.example.com/story";
        for (url, kind) in [
            ("https://securepubads.g.doubleclick.net/tag/js/gpt.js", "script"),
            ("https://pagead2.googlesyndication.com/pagead/js/adsbygoogle.js", "script"),
            ("https://www.google-analytics.com/analytics.js", "script"),
            ("https://static.criteo.net/js/ld/publishertag.js", "script"),
        ] {
            assert_ne!(s.check(url, page, kind), Verdict::Allow, "{url}");
        }
        for (url, kind) in [
            ("https://news.example.com/app.js", "script"),
            ("https://cdn.jsdelivr.net/npm/react@18/index.js", "script"),
            ("https://upload.wikimedia.org/a.png", "image"),
        ] {
            assert_eq!(s.check(url, page, kind), Verdict::Allow, "{url}");
        }
    }

    #[test]
    fn exceptions_and_replacements() {
        let noop = serde_json::from_str(r#"[{"name":"noop.js","aliases":[],"kind":{"mime":"application/javascript"},"content":"KCgpPT57fSkoKQ=="}]"#).unwrap();
        let s = shield("||ads.test^\n@@||ads.test/ok.js\n||swap.test^$script,redirect=noop.js", noop);
        assert_eq!(s.check("https://ads.test/a.js", "https://p.test/", "script"), Verdict::Block);
        assert_eq!(s.check("https://ads.test/ok.js", "https://p.test/", "script"), Verdict::Allow);
        assert_eq!(
            s.check("https://swap.test/a.js", "https://p.test/", "script"),
            Verdict::Replace { mime: "application/javascript".into(), body: b"(()=>{})()".to_vec() }
        );
    }

    #[test]
    fn element_hiding_is_scoped() {
        let s = shield("##.ad-slot\n##div[data-ad]\nshop.test##.promo\nplain.test#@#.ad-slot", vec![]);
        let (script, _) = s.page_start("https://shop.test/x");
        let script = script.unwrap();
        assert!(script.contains(".promo") && script.contains("\"shop.test\""));
        assert!(!script.contains("data-ad"), "generic rules must not be injected wholesale");

        let seen = Seen { classes: vec!["ad-slot".into(), "nav".into()], ids: vec![] };
        let (none, rules) = s.page_start("https://other.test/");
        assert!(none.is_none());
        let js = s.sweep(&seen, &rules, true).unwrap();
        assert!(js.contains(".ad-slot") && js.contains("data-ad") && !js.contains(".nav"));

        let (_, rules) = s.page_start("https://plain.test/");
        assert!(!s.sweep(&seen, &rules, false).unwrap_or_default().contains(".ad-slot"));
    }

    #[test]
    fn bundled_lists_hide_ad_slots() {
        let s = Shield::new(build(&std::env::temp_dir().join("frog-no-lists-here"), false)).unwrap();
        let seen = Seen { classes: vec!["ad-slot".into(), "story".into()], ids: vec![] };
        let (_, rules) = s.page_start("https://news.example.com/story");
        let js = s.sweep(&seen, &rules, false).unwrap();
        assert!(js.contains(".ad-slot") && !js.contains(".story"), "{js}");
        // EasyList leaves developers' own machines alone.
        let (_, rules) = s.page_start("http://localhost:1234/");
        assert!(s.sweep(&seen, &rules, true).is_none());
    }

    #[test]
    fn conditional_blocks() {
        let text = "a\n!#if env_firefox\nb\n!#else\nc\n!#endif\n!#if env_chromium && !env_mv3\nd\n!#endif\n! note";
        assert_eq!(preprocess(text), "a\nc\nd\n! note\n");
    }

    /// Prints real costs. Run with: cargo test --profile fast costs -- --nocapture
    #[test]
    fn costs() {
        let dir = std::env::temp_dir().join("frog-no-lists-here");
        let t = std::time::Instant::now();
        let c = build(&dir, false);
        let built = t.elapsed();
        let size = c.engine.len();
        let t = std::time::Instant::now();
        let s = Shield::new(c).unwrap();
        let loaded = t.elapsed();
        let urls = ["https://www.example.com/static/js/main.4f3a.js?v=12", "https://securepubads.g.doubleclick.net/tag/js/gpt.js", "https://i.ytimg.com/vi/abc/hq720.jpg"];
        let n = 30_000;
        let t = std::time::Instant::now();
        for i in 0..n {
            std::hint::black_box(s.check(urls[i % urls.len()], "https://www.example.com/", "script"));
        }
        println!("compile {built:?}, {} KB, load {loaded:?}, {} generic selectors, {:?} per request", size / 1024, s.everywhere.len(), t.elapsed() / n as u32);
    }
}
