//! Chrome extensions: fetched from the Web Store, checked, unpacked and handed to the engine.
//! The engine runs them but has no buttons for them, so Frog shows their pop-ups itself.

use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Component, Path};

use aws_lc_rs::{digest, signature};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{BrowserExtensionEnableCompletedHandler, BrowserExtensionRemoveCompletedHandler, ProfileAddBrowserExtensionCompletedHandler, ProfileGetBrowserExtensionsCompletedHandler};
use windows::core::Interface;
use windows::Win32::Foundation::HWND;

use crate::app::{self, App, Cmd};
use crate::dispatch::{after, from_worker, later, Handle};
use crate::popup;
use crate::util::{h, host_of, read_pwstr, unix_now};
use crate::window::{self, glyph};

#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
pub struct Extension {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    /// Its pop-up and settings pages, inside the extension. Empty if it has none.
    pub popup: String,
    pub options: String,
    pub enabled: bool,
    /// What it may do, in words.
    pub access: Vec<String>,
    /// A newer version that wants to do more than this one, so it needs a yes first.
    #[serde(default)]
    pub newer: Option<Newer>,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
pub struct Newer {
    pub version: String,
    pub access: Vec<String>,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Saved {
    list: Vec<Extension>,
    /// Taken out again, but perhaps still loaded in a profile that isn't open.
    removed: BTreeSet<String>,
    /// Profiles that still run an older version of an extension than the one on the disk.
    stale: BTreeSet<(String, String)>,
    /// When new versions were last looked for, in seconds since 1970.
    checked: i64,
}

#[derive(Default)]
pub struct State {
    pub busy: bool,
    pub checking: bool,
    pub error: String,
    saved: Option<Saved>,
    fetched: Option<(Extension, Vec<u8>)>,
    /// Profiles whose loaded extensions have been compared with the list.
    synced: BTreeSet<String>,
}

/// The extension a Web Store page is about.
pub fn store_id(url: &str) -> Option<&str> {
    let store = host_of(url) == "chromewebstore.google.com" || url.starts_with("https://chrome.google.com/webstore/");
    if !store || !url.starts_with("https://") {
        return None;
    }
    url.split(['/', '?', '#']).find(|p| is_id(p))
}

fn is_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| (b'a'..=b'p').contains(&b))
}

fn saved(app: &mut App) -> &mut Saved {
    let file = app.store.dir.join("extensions.json");
    app.ext.saved.get_or_insert_with(|| std::fs::read(file).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default())
}

fn save(app: &mut App) {
    let json = serde_json::to_vec_pretty(saved(app)).unwrap_or_default();
    if let Err(e) = crate::util::write_atomic(&app.store.dir.join("extensions.json"), &json) {
        app.ext.error = format!("Couldn't save the list of extensions: {e}");
    }
    app.refresh_internal_pages();
}

pub fn list(app: &mut App) -> &[Extension] {
    &saved(app).list
}

// ---- Menu and pop-ups ------------------------------------------------------------------------

pub fn open_menu(app: &mut App, hwnd: HWND) {
    let mut items: Vec<_> = list(app).iter().enumerate().filter(|(_, e)| e.enabled).map(|(i, e)| (glyph::PUZZLE, e.name.clone(), Cmd::OpenExtension(i))).collect();
    let head = items.is_empty().then(|| ("No extensions yet".to_string(), "Add them from the Chrome Web Store".to_string()));
    items.push((glyph::SETTINGS, "Manage Extensions".into(), Cmd::Extensions));
    popup::open_extension_menu(app, hwnd, head, vec![], items);
}

/// Opens an extension's pop-up under the toolbar, or its settings if it has no pop-up.
pub fn open_popup(app: &mut App, hwnd: HWND, i: usize) {
    let Some(e) = list(app).get(i).cloned() else { return };
    if !e.popup.is_empty() {
        app.peek_url(hwnd, &format!("chrome-extension://{}/{}", e.id, e.popup), Some((360.0, 420.0)));
    } else if !e.options.is_empty() {
        app.open_url(hwnd, &format!("chrome-extension://{}/{}", e.id, e.options), app::Target::NewTab);
    } else {
        popup::open_extension_menu(app, hwnd, Some((e.name, "Works on its own, with nothing to open".into())), vec![], vec![(glyph::SETTINGS, "Manage Extensions".into(), Cmd::Extensions)]);
    }
}

// ---- New versions ------------------------------------------------------------------------------

const DAY: i64 = 24 * 3600;

/// Where the Web Store hands out packages. Tests have their own; what comes from there is only
/// used if its author signed it.
fn store() -> String {
    std::env::var("FROG_STORE_FROM").unwrap_or_else(|_| "https://clients2.google.com/service/update2/crx".into())
}

/// Looks for new versions of extensions once a day, starting a little after Frog has opened.
pub fn start_updates() {
    fn round(wait: u32) {
        after(wait, || {
            app::with(|a| {
                if unix_now() - saved(a).checked >= DAY {
                    update_all(a);
                }
            });
            round(3600_000);
        });
    }
    round(90_000);
}

/// Whether version `a` is newer than `b`. They're up to four numbers with dots.
fn is_newer(a: &str, b: &str) -> bool {
    let parts = |v: &str| {
        let mut n: Vec<u32> = v.split('.').map(|p| p.parse().unwrap_or(0)).collect();
        n.resize(4, 0);
        n
    };
    parts(a) > parts(b)
}

/// The newest version of each extension, from the store's answer.
fn versions(xml: &str) -> Vec<(String, String)> {
    let value = |s: &str, name: &str| Some(s.split_once(&format!(" {name}=\""))?.1.split('"').next()?.to_string());
    xml.split("<app ").skip(1).filter_map(|app| Some((value(&format!(" {app}"), "appid")?, value(app.split_once("<updatecheck")?.1, "version")?))).filter(|(id, _)| is_id(id)).collect()
}

/// Gets new versions of all extensions. One that wants more than before waits for a yes.
pub fn update_all(app: &mut App) {
    let all: Vec<(String, String)> = saved(app).list.iter().map(|e| (e.id.clone(), e.version.clone())).collect();
    if all.is_empty() || std::mem::replace(&mut app.ext.checking, true) {
        return;
    }
    app.refresh_internal_pages();
    let engine = app.engine_version().split(' ').next().unwrap_or_default().to_string();
    std::thread::spawn(move || {
        let ask: String = all.iter().map(|(id, v)| format!("&x=id%3D{id}%26v%3D{v}%26uc")).collect();
        let found = crate::net::get_bytes(&format!("{}?response=updatecheck&prodversion={engine}&acceptformat=crx3{ask}", store()));
        let newer: Vec<_> = found.as_ref().map(|xml| versions(&String::from_utf8_lossy(xml))).unwrap_or_default().into_iter()
            .filter(|(id, v)| all.iter().any(|(i, old)| i == id && is_newer(v, old))).collect();
        let got: Vec<_> = newer.iter().filter_map(|(id, _)| download(id, &engine).ok()).collect();
        from_worker(move || {
            app::with(|a| {
                a.ext.checking = false;
                if found.is_ok() {
                    saved(a).checked = unix_now();
                }
                for (e, data) in got {
                    // What it may do now, from its own files: the words for it may have changed.
                    let now = std::fs::read(a.store.dir.join("extensions").join(&e.id).join("manifest.json")).ok().and_then(|d| json(&d)).map(|m| access(&m)).unwrap_or_default();
                    if e.access.iter().all(|w| now.contains(w) || w == NOTHING) {
                        replace(a, e, data);
                    } else if let Some(old) = saved(a).list.iter_mut().find(|o| o.id == e.id) {
                        old.newer = Some(Newer { version: e.version, access: e.access.into_iter().filter(|w| !now.contains(w)).collect() });
                    }
                }
                save(a);
            });
        });
    });
}

/// The user has read what a new version wants and agrees.
pub fn update_one(app: &mut App, id: &str) {
    if !saved(app).list.iter().any(|e| e.id == id && e.newer.is_some()) || std::mem::replace(&mut app.ext.checking, true) {
        return;
    }
    let shown = saved(app).list.iter().find(|e| e.id == id).and_then(|e| e.newer.clone()).unwrap_or_default();
    let (id, engine) = (id.to_string(), app.engine_version().split(' ').next().unwrap_or_default().to_string());
    app.refresh_internal_pages();
    std::thread::spawn(move || {
        let got = download(&id, &engine);
        from_worker(move || {
            app::with(|a| {
                a.ext.checking = false;
                match got {
                    // Exactly what was agreed to, or it's asked again.
                    Ok((e, data)) if e.version == shown.version => replace(a, e, data),
                    Ok((e, _)) => {
                        if let Some(old) = saved(a).list.iter_mut().find(|o| o.id == e.id) {
                            old.newer = Some(Newer { version: e.version, access: e.access });
                        }
                    }
                    Err(e) => a.ext.error = e,
                }
                save(a);
            });
        });
    });
}

fn download(id: &str, engine: &str) -> Result<(Extension, Vec<u8>), String> {
    let url = format!("{}?response=redirect&prodversion={engine}&acceptformat=crx3&x=id%3D{id}%26uc", store());
    crate::net::get_bytes(&url).and_then(|data| read(&data, id).map(|e| (e, data)))
}

/// Puts a new version in the old one's place, on the disk and in every profile that runs it.
fn replace(app: &mut App, new: Extension, data: Vec<u8>) {
    let dir = app.store.dir.join("extensions").join(&new.id);
    let profiles: Vec<String> = app.settings.profiles.iter().map(|p| p.id.clone()).collect();
    std::thread::spawn(move || {
        let done = unpack(&data, &dir);
        from_worker(move || {
            app::with(|a| {
                let s = saved(a);
                let Some(old) = s.list.iter_mut().find(|o| o.id == new.id) else { return };
                match done {
                    Ok(()) => {
                        s.stale.extend(profiles.into_iter().map(|p| (p, new.id.clone())));
                        *old = Extension { enabled: old.enabled, ..new };
                        a.ext.error.clear();
                    }
                    Err(e) => {
                        let name = old.name.clone();
                        a.ext.error = format!("Couldn't update {name}: {e}");
                    }
                }
                a.ext.synced.clear();
                save(a);
                let windows: Vec<HWND> = a.windows.iter().map(|w| w.hwnd).collect();
                windows.into_iter().for_each(|w| sync(a, w));
            });
        });
    });
}

// ---- Getting one -----------------------------------------------------------------------------

/// Downloads the extension of the open Web Store page, then asks before adding it.
pub fn fetch(app: &mut App, hwnd: HWND) {
    let Some(id) = app.active_tab(hwnd).and_then(|t| store_id(&t.url).map(str::to_string)) else { return };
    if std::mem::replace(&mut app.ext.busy, true) {
        return;
    }
    window::repaint(hwnd);
    let version = app.engine_version();
    let back = Handle::new(hwnd);
    let version = version.split(' ').next().unwrap_or_default().to_string();
    std::thread::spawn(move || {
        let got = download(&id, &version);
        from_worker(move || {
            let hwnd = back.get();
            app::with(|a| {
                a.ext.busy = false;
                match got {
                    Ok((e, data)) => {
                        let (head, access) = ((format!("Add “{}”?", e.name), "It will be able to:".to_string()), e.access.clone());
                        a.ext.fetched = Some((e, data));
                        popup::open_extension_menu(a, hwnd, Some(head), access, vec![(glyph::ADD, "Add Extension".into(), Cmd::AddExtension)]);
                    }
                    Err(e) => popup::open_extension_menu(a, hwnd, Some(("Couldn't get this extension".into(), e)), vec![], vec![]),
                }
                window::repaint(hwnd);
            });
        });
    });
}

pub fn install_fetched(app: &mut App, hwnd: HWND) {
    let Some((e, data)) = app.ext.fetched.take() else { return };
    let dir = app.store.dir.join("extensions").join(&e.id);
    app.ext.busy = true;
    let back = Handle::new(hwnd);
    std::thread::spawn(move || {
        let done = unpack(&data, &dir);
        from_worker(move || {
            let hwnd = back.get();
            app::with(|a| {
                a.ext.busy = false;
                match done {
                    Ok(()) => {
                        let s = saved(a);
                        s.removed.remove(&e.id);
                        s.list.retain(|o| o.id != e.id);
                        s.list.push(e.clone());
                        save(a);
                        a.ext.synced.clear();
                        sync(a, hwnd);
                        popup::open_extension_menu(a, hwnd, Some((format!("{} is ready", e.name), "Open it from the puzzle button".into())), vec![], vec![]);
                    }
                    Err(e) => popup::open_extension_menu(a, hwnd, Some(("Couldn't add this extension".into(), e)), vec![], vec![]),
                }
                window::repaint(hwnd);
            });
        });
    });
}

pub fn set_enabled(app: &mut App, hwnd: HWND, id: &str, on: bool) {
    if let Some(e) = saved(app).list.iter_mut().find(|e| e.id == id) {
        e.enabled = on;
    }
    app.ext.synced.clear();
    save(app);
    sync(app, hwnd);
}

pub fn remove(app: &mut App, hwnd: HWND, id: &str) {
    let s = saved(app);
    if !s.list.iter().any(|e| e.id == id) {
        return;
    }
    s.list.retain(|e| e.id != id);
    s.removed.insert(id.into());
    app.ext.synced.clear();
    save(app);
    sync(app, hwnd);
    let _ = std::fs::remove_dir_all(app.store.dir.join("extensions").join(id));
}

/// Makes the engine's profile behind this window match the list.
pub fn sync(app: &mut App, hwnd: HWND) {
    let Some(w) = app.win(hwnd).filter(|w| !w.private) else { return };
    let name = w.profile.clone();
    if app.ext.synced.contains(&name) {
        return;
    }
    let s = saved(app);
    let (wanted, removed) = (s.list.clone(), s.removed.clone());
    if wanted.is_empty() && removed.is_empty() {
        app.ext.synced.insert(name);
        return;
    }
    let Some(profile) = app.profile(hwnd).and_then(|p| p.cast::<ICoreWebView2Profile7>().ok()) else { return };
    // One that's turned off stays as it is until it's turned on.
    let on: BTreeSet<&str> = wanted.iter().filter(|w| w.enabled).map(|w| w.id.as_str()).collect();
    let stale: BTreeSet<String> = saved(app).stale.extract_if(.., |(p, id)| *p == name && on.contains(id.as_str())).map(|s| s.1).collect();
    if !stale.is_empty() {
        save(app);
    }
    app.ext.synced.insert(name);
    let dir = app.store.dir.join("extensions");
    let p = profile.clone();
    let handler = ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(move |_, all| {
        let mut loaded = Vec::new();
        if let Some(all) = all {
            unsafe {
                let mut n = 0;
                all.Count(&mut n)?;
                loaded = (0..n).filter_map(|i| all.GetValueAtIndex(i).ok()).map(|e| (read_pwstr(|p| e.Id(p)), e)).collect();
            }
        }
        // Outside the callback, since adding calls back into the engine.
        later(move || {
            for (id, e) in &loaded {
                unsafe {
                    if removed.contains(id) {
                        let _ = e.Remove(&BrowserExtensionRemoveCompletedHandler::create(Box::new(|_| Ok(()))));
                    } else if let Some(want) = wanted.iter().find(|w| w.id == *id) {
                        let _ = e.Enable(want.enabled, &BrowserExtensionEnableCompletedHandler::create(Box::new(|_| Ok(()))));
                    }
                }
            }
            // Adding one that's there already has the engine read it again, and keeps its data.
            for w in wanted.iter().filter(|w| w.enabled && (stale.contains(&w.id) || !loaded.iter().any(|l| l.0 == w.id))) {
                add(&p, &dir.join(&w.id), w.name.clone());
            }
        });
        Ok(())
    }));
    unsafe {
        let _ = profile.GetBrowserExtensions(&handler);
    }
}

fn add(profile: &ICoreWebView2Profile7, folder: &Path, name: String) {
    let handler = ProfileAddBrowserExtensionCompletedHandler::create(Box::new(move |r, _| {
        let error = r.err().map(|e| format!("The engine refused {name}: {}", e.message())).unwrap_or_default();
        later(move || {
            app::with(|a| {
                a.ext.error = error;
                a.refresh_internal_pages();
            })
        });
        Ok(())
    }));
    unsafe {
        let _ = profile.AddBrowserExtension(&h(&folder.to_string_lossy()), &handler);
    }
}

// ---- Packages --------------------------------------------------------------------------------

fn sha256(data: &[u8]) -> Vec<u8> {
    digest::digest(&digest::SHA256, data).as_ref().to_vec()
}

/// An extension's id is the start of its key's hash, written with the letters a to p.
fn id_of(hash: &[u8]) -> String {
    hash[..16].iter().flat_map(|b| [b >> 4, b & 15]).map(|n| (b'a' + n) as char).collect()
}

/// The length-delimited fields of a protocol buffer message.
fn fields(mut data: &[u8]) -> Option<Vec<(u64, &[u8])>> {
    fn varint(data: &mut &[u8]) -> Option<u64> {
        let mut n = 0u64;
        for shift in (0..64).step_by(7) {
            let (&b, rest) = data.split_first()?;
            *data = rest;
            n |= ((b & 127) as u64) << shift;
            if b < 128 {
                return Some(n);
            }
        }
        None
    }
    let mut out = Vec::new();
    while !data.is_empty() {
        let tag = varint(&mut data)?;
        if tag & 7 != 2 {
            return None;
        }
        let len = varint(&mut data)? as usize;
        let (value, rest) = data.split_at_checked(len)?;
        data = rest;
        out.push((tag >> 3, value));
    }
    Some(out)
}

/// Splits a package into the author's public key and the zip archive, after checking that
/// the author signed it and that it's the extension that was asked for.
fn open_crx<'a>(crx: &'a [u8], id: Option<&str>) -> Option<(Vec<u8>, &'a [u8])> {
    let body = crx.strip_prefix(b"Cr24\x03\x00\x00\x00")?;
    let (len, body) = body.split_first_chunk::<4>()?;
    let (head, zip) = body.split_at_checked(u32::from_le_bytes(*len) as usize)?;
    let head = fields(head)?;
    let signed = head.iter().find(|f| f.0 == 10000)?.1;
    let hash = fields(signed)?.into_iter().find(|f| f.0 == 1 && f.1.len() == 16)?.1;
    if id.is_some_and(|id| id_of(hash) != id) {
        return None;
    }
    let mut message = b"CRX3 SignedData\0".to_vec();
    message.extend((signed.len() as u32).to_le_bytes());
    message.extend(signed);
    message.extend(zip);
    for (kind, proof) in head.iter().filter(|f| f.0 == 2 || f.0 == 3) {
        let proof = fields(proof)?;
        let get = |n| proof.iter().find(|f| f.0 == n).map(|f| f.1);
        let (key, sig) = (get(1)?, get(2)?);
        if !sha256(key).starts_with(hash) {
            continue; // The store's own signature comes along with the author's.
        }
        let how: &dyn signature::VerificationAlgorithm = if *kind == 2 { &signature::RSA_PKCS1_2048_8192_SHA256 } else { &signature::ECDSA_P256_SHA256_ASN1 };
        return signature::UnparsedPublicKey::new(how, key).verify(&message, sig).ok().map(|_| (key.to_vec(), zip));
    }
    None
}

struct Entry<'a> {
    name: String,
    deflated: bool,
    size: usize,
    data: &'a [u8],
}

const MAX_SIZE: usize = 400 << 20;

fn unzip(zip: &[u8]) -> Option<Vec<Entry<'_>>> {
    let u16_at = |i: usize| Some(u16::from_le_bytes(zip.get(i..i + 2)?.try_into().ok()?) as usize);
    let u32_at = |i: usize| Some(u32::from_le_bytes(zip.get(i..i + 4)?.try_into().ok()?) as usize);
    let end = (0..=zip.len().checked_sub(22)?).rev().take(66_000).find(|&i| zip[i..].starts_with(b"PK\x05\x06"))?;
    let (count, mut at) = (u16_at(end + 10)?, u32_at(end + 16)?);
    let mut out = Vec::with_capacity(count);
    let mut total = 0usize;
    for _ in 0..count {
        if !zip.get(at..)?.starts_with(b"PK\x01\x02") {
            return None;
        }
        let (method, packed, size, name_len, local) = (u16_at(at + 10)?, u32_at(at + 20)?, u32_at(at + 24)?, u16_at(at + 28)?, u32_at(at + 42)?);
        let name = String::from_utf8(zip.get(at + 46..at + 46 + name_len)?.to_vec()).ok()?;
        at += 46 + name_len + u16_at(at + 30)? + u16_at(at + 32)?;
        let start = local + 30 + u16_at(local + 26)? + u16_at(local + 28)?;
        total = total.checked_add(size)?;
        if total > MAX_SIZE || !matches!(method, 0 | 8) {
            return None;
        }
        if !name.ends_with('/') {
            out.push(Entry { name, deflated: method == 8, size, data: zip.get(start..start + packed)? });
        }
    }
    Some(out)
}

impl Entry<'_> {
    fn read(&self) -> Option<Vec<u8>> {
        if !self.deflated {
            return Some(self.data.to_vec());
        }
        let mut out = Vec::with_capacity(self.size);
        flate2::read::DeflateDecoder::new(self.data).take(self.size as u64 + 1).read_to_end(&mut out).ok()?;
        (out.len() == self.size).then_some(out)
    }
}

/// Reads JSON the way Chrome does: with an optional byte order mark and `//` comments.
fn json(data: &[u8]) -> Option<Value> {
    let text = String::from_utf8_lossy(data.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(data));
    serde_json::from_str(&text).ok().or_else(|| {
        let clean: Vec<&str> = text.lines().filter(|l| !l.trim_start().starts_with("//")).collect();
        serde_json::from_str(&clean.join("\n")).ok()
    })
}

const DAMAGED: &str = "The package is damaged or isn't signed by its author";

/// Checks a package and describes what's in it.
fn read(crx: &[u8], id: &str) -> Result<Extension, String> {
    let (_, zip) = open_crx(crx, Some(id)).ok_or(DAMAGED)?;
    let files = unzip(zip).ok_or(DAMAGED)?;
    let file = |name: &str| files.iter().find(|f| f.name == name).and_then(|f| json(&f.read()?));
    let m = file("manifest.json").ok_or("The package has no readable manifest")?;
    if m["manifest_version"].as_i64() != Some(3) {
        return Err("It's made for an older kind of browser (Manifest V2)".into());
    }
    let words = m["default_locale"].as_str().and_then(|l| file(&format!("_locales/{l}/messages.json"))).unwrap_or_default();
    let text = |v: &Value| {
        let s = v.as_str().unwrap_or_default();
        let Some(key) = s.strip_prefix("__MSG_").and_then(|s| s.strip_suffix("__")) else { return s.to_string() };
        words.as_object().and_then(|o| o.iter().find(|(k, _)| k.eq_ignore_ascii_case(key))).and_then(|(_, v)| v["message"].as_str()).unwrap_or(key).to_string()
    };
    let page = |v: &Value| v.as_str().unwrap_or_default().trim_start_matches('/').to_string();
    let options = page(&m["options_ui"]["page"]);
    Ok(Extension {
        id: id.into(),
        name: text(&m["name"]).chars().take(60).collect(),
        version: m["version"].as_str().unwrap_or_default().into(),
        description: text(&m["description"]).chars().take(200).collect(),
        popup: page(&m["action"]["default_popup"]),
        options: if options.is_empty() { page(&m["options_page"]) } else { options },
        enabled: true,
        access: access(&m),
        newer: None,
    })
}

const NOTHING: &str = "Nothing that needs your permission";

/// What a manifest asks for, in words, with what it may still ask for later at the end.
fn access(m: &Value) -> Vec<String> {
    let mut out = words(m, "permissions", "host_permissions", true);
    let later: Vec<String> = words(m, "optional_permissions", "optional_host_permissions", false).into_iter().filter(|w| !out.contains(w)).collect();
    if out.is_empty() {
        out.push(NOTHING.into());
    }
    out.extend(later.iter().map(|w| format!("If you agree later: {}{}", w[..1].to_lowercase(), &w[1..])));
    out
}

/// Permissions that don't get at anything of the user's.
const HARMLESS: &[&str] = &[
    "activeTab", "alarms", "background", "commands", "contextMenus", "declarativeContent", "favicon", "fontSettings", "gcm", "idle", "menus", "notifications", "offscreen",
    "power", "search", "sidePanel", "storage", "tabGroups", "tts", "unlimitedStorage",
];

fn words(m: &Value, permissions: &str, host_permissions: &str, scripts: bool) -> Vec<String> {
    let strings = |v: &Value| v.as_array().into_iter().flatten().filter_map(|s| s.as_str().map(str::to_string)).collect::<Vec<_>>();
    // Older packages list sites among the permissions.
    let (more, asked): (Vec<String>, Vec<String>) = strings(&m[permissions]).into_iter().partition(|p| p.contains("://") || p == "<all_urls>");
    let mut hosts = strings(&m[host_permissions]);
    hosts.extend(more);
    hosts.extend(m["content_scripts"].as_array().filter(|_| scripts).map(|_| &m["content_scripts"]).unwrap_or(&Value::Null).as_array().into_iter().flatten().flat_map(|s| strings(&s["matches"])));
    let everywhere = hosts.iter().any(|h| h == "<all_urls>" || h.split("://").nth(1).is_some_and(|r| r.starts_with("*/")));
    let mut out = Vec::new();
    if everywhere {
        out.push("Read and change data on every site".to_string());
    } else {
        let sites: BTreeSet<&str> = hosts.iter().filter_map(|h| h.split("://").nth(1)?.split('/').next()).map(|h| h.trim_start_matches("*.")).collect();
        match sites.len() {
            0 => {}
            1..=3 => out.push(format!("Read and change data on {}", sites.into_iter().collect::<Vec<_>>().join(", "))),
            n => out.push(format!("Read and change data on {n} sites")),
        }
    }
    let groups = [
        (&["tabs", "webNavigation", "history", "topSites", "sessions", "readingList", "processes"][..], "See which pages you visit"),
        (&["webRequest", "webRequestBlocking", "webRequestAuthProvider"], "Watch what pages load"),
        (&["declarativeNetRequest", "declarativeNetRequestWithHostAccess", "declarativeNetRequestFeedback"], "Block or change what pages load"),
        (&["cookies"], "Read and change cookies, such as logins"),
        (&["scripting", "userScripts"], "Run its own code in pages"),
        (&["bookmarks"], "Read and change bookmarks"),
        (&["downloads", "downloads.open", "downloads.shelf", "downloads.ui"], "Manage downloads"),
        (&["clipboardRead"], "Read what you copy"),
        (&["clipboardWrite"], "Change what you've copied"),
        (&["identity", "identity.email"], "Ask who you're signed in as"),
        (&["tabCapture", "desktopCapture", "pageCapture"], "Record tabs or your screen"),
        (&["browsingData"], "Delete browsing data"),
        (&["system.cpu", "system.memory", "system.storage", "system.display"], "See details of this PC"),
        (&["nativeMessaging"], "Talk to programs on this PC"),
        (&["proxy"], "Route your traffic"),
        (&["management"], "Manage other extensions"),
        (&["debugger"], "Control pages like developer tools"),
        (&["geolocation"], "Know where you are"),
        (&["privacy", "contentSettings"], "Change privacy settings"),
    ];
    for (names, words) in groups {
        if asked.iter().any(|a| names.contains(&a.as_str())) {
            out.push(words.to_string());
        }
    }
    // Better a word nobody knows than leaving it out.
    let rest: Vec<&str> = asked.iter().map(String::as_str).filter(|a| !HARMLESS.contains(a) && !groups.iter().any(|g| g.0.contains(a))).collect();
    if !rest.is_empty() {
        out.push(format!("Use {}", rest.join(", ")).chars().take(60).collect());
    }
    out
}

/// Writes a checked package into `dir`, replacing an older version.
fn unpack(crx: &[u8], dir: &Path) -> Result<(), String> {
    let (key, zip) = open_crx(crx, None).ok_or(DAMAGED)?;
    let files = unzip(zip).ok_or(DAMAGED)?;
    let tmp = dir.with_extension("new");
    let _ = std::fs::remove_dir_all(&tmp);
    for f in &files {
        let path = Path::new(&f.name);
        if f.name.contains(['\\', ':']) || !path.components().all(|c| matches!(c, Component::Normal(_))) {
            return Err(format!("The package has a file with a forbidden name: {}", f.name));
        }
        // The store's own checksums, which the engine rejects in a folder.
        if path.starts_with("_metadata") {
            continue;
        }
        let mut data = f.read().ok_or(DAMAGED)?;
        if f.name == "manifest.json" {
            // With its key in place the extension keeps the id it has in the store.
            let mut m = json(&data).ok_or(DAMAGED)?;
            m["key"] = base64::Engine::encode(&base64::prelude::BASE64_STANDARD, &key).into();
            data = serde_json::to_vec_pretty(&m).map_err(|e| e.to_string())?;
        }
        let to = tmp.join(path);
        to.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(&to, data)).map_err(|e| e.to_string())?;
    }
    // The old version is only gone once the new one is in its place.
    let old = dir.with_extension("old");
    let _ = std::fs::remove_dir_all(&old);
    let had = std::fs::rename(dir, &old).is_ok();
    let moved = std::fs::rename(&tmp, dir).map_err(|e| e.to_string());
    if moved.is_err() && had {
        let _ = std::fs::rename(&old, dir);
    }
    let _ = std::fs::remove_dir_all(&old);
    moved
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_lc_rs::encoding::{AsDer, PublicKeyX509Der};
    use aws_lc_rs::rsa::{KeyPair, KeySize};
    use aws_lc_rs::signature::KeyPair as _;

    fn field(n: u64, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for mut v in [n << 3 | 2, data.len() as u64] {
            while v > 127 {
                out.push(v as u8 | 128);
                v >>= 7;
            }
            out.push(v as u8);
        }
        out.extend(data);
        out
    }

    fn zip(files: &[(&str, &str)]) -> Vec<u8> {
        let (mut out, mut index) = (Vec::new(), Vec::new());
        for (name, body) in files {
            let sizes: Vec<u8> = [0u32, body.len() as u32, body.len() as u32].iter().flat_map(|n| n.to_le_bytes()).collect();
            let at = out.len() as u32;
            out.extend(b"PK\x03\x04\x14\0\0\0\0\0\0\0\0\0");
            out.extend(&sizes);
            out.extend([name.len() as u8, 0, 0, 0]);
            out.extend(name.bytes().chain(body.bytes()));
            index.extend(b"PK\x01\x02\x14\0\x14\0\0\0\0\0\0\0\0\0");
            index.extend(&sizes);
            index.extend([name.len() as u8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            index.extend(at.to_le_bytes());
            index.extend(name.bytes());
        }
        let at = out.len() as u32;
        out.extend(&index);
        out.extend(b"PK\x05\x06\0\0\0\0");
        out.extend([files.len() as u8, 0, files.len() as u8, 0]);
        out.extend((index.len() as u32).to_le_bytes());
        out.extend(at.to_le_bytes());
        out.extend([0, 0]);
        out
    }

    fn crx(files: &[(&str, &str)]) -> (String, Vec<u8>) {
        let pair = KeyPair::generate(KeySize::Rsa2048).unwrap();
        let key: PublicKeyX509Der = pair.public_key().as_der().unwrap();
        let zip = zip(files);
        let hash = sha256(key.as_ref());
        let signed = field(1, &hash[..16]);
        let mut message = b"CRX3 SignedData\0".to_vec();
        message.extend((signed.len() as u32).to_le_bytes());
        message.extend(signed.iter().chain(&zip));
        let mut sig = vec![0; pair.public_modulus_len()];
        pair.sign(&signature::RSA_PKCS1_SHA256, &aws_lc_rs::rand::SystemRandom::new(), &message, &mut sig).unwrap();
        let head = [field(2, &[field(1, key.as_ref()), field(2, &sig)].concat()), field(10000, &signed)].concat();
        let mut out = b"Cr24\x03\0\0\0".to_vec();
        out.extend((head.len() as u32).to_le_bytes());
        out.extend(head.iter().chain(&zip));
        (id_of(&hash), out)
    }

    const MANIFEST: &str = r#"{ "manifest_version": 3, "name": "__MSG_appName__", "version": "1.2", "default_locale": "en",
        "action": { "default_popup": "popup.html" }, "permissions": ["tabs", "storage"], "host_permissions": ["https://*/*"] }"#;

    #[test]
    fn signed_packages_open_and_changed_ones_do_not() {
        let (id, good) = crx(&[("manifest.json", MANIFEST), ("_locales/en/messages.json", r#"{"appname":{"message":"Lily"}}"#), ("_metadata/x", "1"), ("popup.html", "hi")]);
        let e = read(&good, &id).unwrap();
        assert_eq!((e.name.as_str(), e.popup.as_str(), e.version.as_str()), ("Lily", "popup.html", "1.2"));
        assert_eq!(e.access, ["Read and change data on every site", "See which pages you visit"]);

        let mut bad = good.clone();
        let at = bad.len() - 200;
        bad[at] ^= 1;
        assert!(read(&bad, &id).is_err(), "changed after signing");
        assert!(read(&good, &"a".repeat(32)).is_err(), "another extension");
        for n in [0, 5, 11, 60, good.len() / 2] {
            assert!(read(&good[..n], &id).is_err(), "cut short");
        }

        let dir = std::env::temp_dir().join(format!("frog-ext-{}", std::process::id())).join(&id);
        unpack(&good, &dir).unwrap();
        let m = json(&std::fs::read(dir.join("manifest.json")).unwrap()).unwrap();
        let key = base64::Engine::decode(&base64::prelude::BASE64_STANDARD, m["key"].as_str().unwrap()).unwrap();
        assert_eq!(id_of(&sha256(&key)), id);
        assert!(dir.join("popup.html").exists() && !dir.join("_metadata").exists());

        let (_, escape) = crx(&[("manifest.json", MANIFEST), ("../out.txt", "x")]);
        assert!(unpack(&escape, &dir).is_err());
        assert!(!dir.parent().unwrap().join("out.txt").exists());
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn every_permission_is_mentioned() {
        let m = |s: &str| access(&serde_json::from_str(s).unwrap());
        assert_eq!(m(r#"{"permissions":["storage","alarms"]}"#), [NOTHING]);
        let all = m(r#"{"permissions":["cookies","webRequest","scripting","somethingNew"],"content_scripts":[{"matches":["https://a.test/*"]}],
            "optional_permissions":["downloads","cookies"],"optional_host_permissions":["<all_urls>"]}"#);
        assert_eq!(all, [
            "Read and change data on a.test", "Watch what pages load", "Read and change cookies, such as logins", "Run its own code in pages", "Use somethingNew",
            "If you agree later: read and change data on every site", "If you agree later: manage downloads",
        ]);
    }

    #[test]
    fn new_versions_are_found() {
        assert!(is_newer("1.10", "1.9.9") && is_newer("2026.1.2.3", "2026.1.2") && !is_newer("1.0", "1") && !is_newer("1.2", "1.3"));
        let (a, b) = ("a".repeat(32), "b".repeat(32));
        let xml = format!(r#"<?xml version="1.0"?><gupdate protocol="2.0"><daystart/><app appid="{a}" cohort="1::" status="ok"><updatecheck codebase="https://x/y.crx" status="ok" version="1.62.0"/></app><app appid="{b}" status="ok"><updatecheck status="noupdate"/></app></gupdate>"#);
        assert_eq!(versions(&xml), [(a, "1.62.0".to_string())]);
    }

    #[test]
    fn store_pages() {
        let id = "ddkjiahejlhfcafbddmgiahcphecmpfh";
        assert_eq!(store_id(&format!("https://chromewebstore.google.com/detail/ublock-origin-lite/{id}?hl=en")), Some(id));
        assert_eq!(store_id(&format!("https://example.com/detail/x/{id}")), None);
        assert_eq!(store_id("https://chromewebstore.google.com/category/extensions"), None);
    }
}
