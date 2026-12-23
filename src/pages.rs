//! `frog://` pages: settings, history and the rest. They talk to the browser over
//! WebView2's message channel, which exists only in tabs created for them.

use serde_json::{json, Value};
use windows::core::w;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::app::{App, Cmd, TabId, Target};
use crate::dispatch::from_worker;
use crate::store::SEARCH_ENGINES;
use crate::theme::{Theme, PALETTES};
use crate::{ext, import, keys, shield, update};

pub const CSP: &str = "default-src 'none'; script-src frog:; style-src frog:; img-src frog:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

const HTML: &str = "text/html; charset=utf-8";
const JS: &str = "text/javascript; charset=utf-8";

pub fn content(url: &str) -> Option<(&'static str, &'static [u8])> {
    let path = url.strip_prefix("frog://")?.split(['?', '#']).next()?.trim_end_matches('/');
    // Relative links resolve under the page's host, as in frog://settings/page.css.
    let (page, file) = path.split_once('/').unwrap_or((path, ""));
    Some(match file {
        "page.css" => ("text/css; charset=utf-8", include_bytes!("../assets/pages/page.css")),
        "pond.css" => ("text/css; charset=utf-8", include_bytes!("../assets/pages/pond.css")),
        "pond.js" => (JS, include_bytes!("../assets/pages/pond.js")),
        "page.js" => (JS, include_bytes!("../assets/pages/page.js")),
        "settings.js" => (JS, include_bytes!("../assets/pages/settings.js")),
        "chat.css" => ("text/css; charset=utf-8", include_bytes!("../assets/pages/chat.css")),
        "chat.js" => (JS, include_bytes!("../assets/pages/chat.js")),
        "lists.js" => (JS, include_bytes!("../assets/pages/lists.js")),
        "note.js" => (JS, include_bytes!("../assets/pages/note.js")),
        "welcome.js" => (JS, include_bytes!("../assets/pages/welcome.js")),
        "logo.svg" => ("image/svg+xml", include_bytes!("../assets/logo.svg")),
        "pond.jpg" => ("image/jpeg", include_bytes!("../assets/pond.jpg")),
        "hop.png" => ("image/png", include_bytes!("../assets/hop.png")),
        _ if !file.is_empty() && page != "note" => return None,
        _ => match page {
            "settings" => (HTML, include_bytes!("../assets/pages/settings.html")),
            "history" => (HTML, include_bytes!("../assets/pages/history.html")),
            "bookmarks" => (HTML, include_bytes!("../assets/pages/bookmarks.html")),
            "notes" => (HTML, include_bytes!("../assets/pages/notes.html")),
            "note" => (HTML, include_bytes!("../assets/pages/note.html")),
            "chat" => (HTML, include_bytes!("../assets/pages/chat.html")),
            "extensions" => (HTML, include_bytes!("../assets/pages/extensions.html")),
            "welcome" => (HTML, include_bytes!("../assets/pages/welcome.html")),
            _ => return None,
        },
    })
}

/// The host whose icon `url` asks for, as in `frog://bookmarks/icon/example.com`.
pub fn icon_host(url: &str) -> Option<&str> {
    url.strip_prefix("frog://")?.split_once("/icon/").map(|p| p.1).filter(|h| !h.is_empty() && !h.contains(['/', '?', '#']))
}

pub fn state(app: &mut App) -> String {
    let profile = app.windows.first().map(|w| w.profile.clone()).unwrap_or_default();
    let theme = app.theme(&profile, false);
    let pond = Theme::pond(app.profile_of(&profile).map_or("", |p| p.theme.as_str()), false, app.settings.intensity);
    let css = |c: crate::theme::Color| format!("rgb({} {} {})", c.r, c.g, c.b);
    let extensions = ext::list(app).to_vec();
    json!({
        "type": "state",
        "settings": app.settings,
        "themes": PALETTES.iter().map(|p| {
            let c = if theme.dark { p.3 } else { p.2 };
            json!({ "key": p.0, "name": p.1, "from": format!("#{:06x}", c[0]), "to": format!("#{:06x}", c[1]), "accent": format!("#{:06x}", c[2]) })
        }).collect::<Vec<_>>(),
        "engines": SEARCH_ENGINES.iter().map(|e| json!({ "key": e.0, "name": e.1 })).collect::<Vec<_>>(),
        "actions": keys::ACTIONS.iter().map(|a| json!({ "id": a.id, "name": a.name, "keys": keys::label(a.cmd), "standard": a.keys })).collect::<Vec<_>>(),
        "look": { "dark": theme.dark, "card": css(theme.card), "raised": css(theme.raised().card), "text": css(theme.text), "accent": css(theme.accent), "top": css(theme.top), "bottom": css(theme.bottom),
            "main1": css(theme.main.0), "main2": css(theme.main.1), "turn": format!("{}deg", pond.0), "colour": pond.1 },
        "lists": { "updated": shield::last_update(&app.shield_dir()), "updating": app.updating_lists, "error": app.list_error },
        "extensions": extensions,
        "extension_error": app.ext.error,
        "extension_checking": app.ext.checking,
        "imports": import::sources().iter().map(|s| json!({ "key": s.0, "name": s.1 })).collect::<Vec<_>>(),
        "import_note": app.import_note,
        "version": env!("CARGO_PKG_VERSION"),
        "update": update::describe(app),
        "engine": app.engine_version(),
    })
    .to_string()
}

pub fn on_message(app: &mut App, hwnd: HWND, id: TabId, text: &str) {
    let Ok(msg) = serde_json::from_str::<Value>(text) else { return };
    let arg = |k: &str| msg[k].as_str().unwrap_or_default().to_string();
    let cmd = arg("cmd");
    if crate::ai::on_message(app, hwnd, &cmd, &msg) {
        return;
    }
    let reply = match cmd.as_str() {
        "state" => state(app),
        "set" => {
            // Merge one key and let the settings type reject anything malformed.
            let Ok(mut all) = serde_json::to_value(&app.settings) else { return };
            let key = arg("key");
            if all.get(&key).is_none() {
                return;
            }
            all[&key] = msg["value"].clone();
            if let Ok(new) = serde_json::from_value(all) {
                app.apply_settings(new);
            }
            return app.refresh_internal_pages();
        }
        "history" => json!({ "type": "history", "query": arg("query"), "visits": app.store.search(&arg("query"), 300) }).to_string(),
        "closed" => json!({ "type": "closed", "tabs": app.store.closed(20).into_iter().map(|(id, v)| json!({ "id": id, "url": v.url, "title": v.title })).collect::<Vec<_>>() }).to_string(),
        "reopen" => return app.reopen(hwnd, msg["id"].as_i64()),
        "forget" => return app.store.forget(&arg("url")),
        "bookmarks" => json!({ "type": "bookmarks", "query": arg("query"), "all": app.store.bookmarks(&arg("query"), 2000) }).to_string(),
        "move-bookmark" => return app.store.move_bookmark(&arg("url"), arg("folder").trim()),
        "rename-folder" => return app.store.rename_folder(&arg("from"), arg("to").trim()),
        "unbookmark" => {
            if app.store.is_bookmarked(&arg("url")) {
                app.store.toggle_bookmark(&arg("url"), "");
            }
            return;
        }
        "notes" => json!({ "type": "notes", "all": app.store.notes() }).to_string(),
        "new-note" => return app.run(hwnd, Cmd::NewNote),
        "note" => json!({ "type": "note", "body": app.store.note(&arg("id")) }).to_string(),
        "save-note" => {
            let note = arg("id");
            if !note.is_empty() && note.len() <= 40 {
                app.store.save_note(&note, &arg("body"));
            }
            return;
        }
        "open" => {
            let url = arg("url");
            let own = ["frog://bookmarks", "frog://note/", "frog://notes", "frog://settings", "frog://extensions"].iter().any(|p| url.starts_with(p));
            return if url.starts_with("http://") || url.starts_with("https://") || own { app.open_url(hwnd, &url, Target::NewTab) };
        }
        "extension" => {
            let which = arg("id");
            return match arg("do").as_str() {
                "on" => ext::set_enabled(app, hwnd, &which, true),
                "off" => ext::set_enabled(app, hwnd, &which, false),
                "remove" => ext::remove(app, hwnd, &which),
                "check" => ext::update_all(app),
                "update" => ext::update_one(app, &which),
                "options" => {
                    if let Some(e) = ext::list(app).iter().find(|e| e.id == which && !e.options.is_empty()) {
                        let url = format!("chrome-extension://{}/{}", e.id, e.options);
                        app.open_url(hwnd, &url, Target::NewTab);
                    }
                }
                _ => {}
            };
        }
        "import" => {
            app.import_note = "Bringing things over…".into();
            let from = arg("from");
            std::thread::spawn(move || {
                let found = import::read(&from);
                from_worker(move || {
                    crate::app::with(|a| {
                        a.import_note = match found {
                            Ok(f) => {
                                let (b, h) = (a.store.add_bookmarks(&f.bookmarks), a.store.add_history(&f.history));
                                a.load_sites();
                                format!("Brought over {b} new bookmarks and {h} new pages of history.")
                            }
                            Err(e) => e,
                        };
                        a.refresh_internal_pages();
                    })
                });
            });
            state(app)
        }
        "usage" => return app.run(hwnd, Cmd::Usage),
        "ask" => return app.open_chat(hwnd),
        "check-update" => return update::check(app),
        "update" => return app.run(hwnd, Cmd::Update),
        "welcomed" => {
            let mut s = app.settings.clone();
            s.welcomed = true;
            app.apply_settings(s);
            app.run(hwnd, Cmd::NewTab);
            return app.close_tab(hwnd, id);
        }
        "update-lists" => {
            app.update_lists(true);
            state(app)
        }
        "clear-data" => {
            return app.clear_browsing_data();
        }
        "default-browser" => {
            unsafe { ShellExecuteW(None, w!("open"), w!("ms-settings:defaultapps"), None, None, SW_SHOWNORMAL) };
            return;
        }
        _ => return,
    };
    if let Some(web) = app.tab(hwnd, id).and_then(|t| t.web.as_ref()) {
        web.post_json(&reply);
    }
}

#[cfg(test)]
mod tests {
    use super::content;

    #[test]
    fn every_linked_file_exists() {
        for page in ["settings", "history", "bookmarks", "notes", "note/1a2b", "extensions", "welcome", "chat"] {
            let html = std::str::from_utf8(content(&format!("frog://{page}/")).unwrap().1).unwrap();
            let links: Vec<_> = html
                .split_whitespace()
                .filter_map(|w| w.strip_prefix("href=\"").or(w.strip_prefix("src=\"")))
                .filter_map(|w| w.split('"').next())
                .collect();
            assert!(links.len() >= 3, "{page}: {links:?}");
            let host = page.split('/').next().unwrap();
            for l in links {
                // Browsers treat "settings" as the host, so links resolve right under it.
                assert!(!l.contains('/') && !content(&format!("frog://{host}/{l}")).unwrap().0.starts_with("text/html"), "{page}: {l}");
            }
        }
        assert!(content("frog://settings/other").is_none());
    }
}
