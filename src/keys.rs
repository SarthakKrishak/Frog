//! Keyboard shortcuts, shared by the page and the window around it. Each can be changed in
//! the settings.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};

use windows::Win32::UI::Input::KeyboardAndMouse::*;

use crate::app::Cmd;

pub struct Action {
    pub id: &'static str,
    pub name: &'static str,
    pub cmd: Cmd,
    pub keys: &'static str,
}

const fn a(id: &'static str, name: &'static str, cmd: Cmd, keys: &'static str) -> Action {
    Action { id, name, cmd, keys }
}

pub const ACTIONS: &[Action] = &[
    a("new-tab", "New Tab", Cmd::NewTab, "Ctrl+T"),
    a("close-tab", "Close Tab", Cmd::CloseTab, "Ctrl+W"),
    a("reopen", "Reopen Closed Tab", Cmd::Reopen, "Ctrl+Shift+T"),
    a("next-tab", "Next Tab", Cmd::NextTab, "Ctrl+Tab"),
    a("previous-tab", "Previous Tab", Cmd::PrevTab, "Ctrl+Shift+Tab"),
    a("pin", "Pin Tab", Cmd::TogglePin, "Ctrl+D"),
    a("group", "Group Tab", Cmd::GroupTab, "Ctrl+Shift+G"),
    a("split", "Add Split", Cmd::AddMenu, "Ctrl+Shift+S"),
    a("unsplit", "Close Split", Cmd::Unsplit, "Ctrl+Shift+X"),
    a("next-pane", "Next Split Pane", Cmd::NextPane, "Ctrl+Shift+E"),
    a("address", "Search or Enter Address", Cmd::Address, "Ctrl+L"),
    a("copy-link", "Copy Link", Cmd::CopyLink, "Ctrl+Shift+C"),
    a("back", "Back", Cmd::Back, "Alt+Left"),
    a("forward", "Forward", Cmd::Forward, "Alt+Right"),
    a("reload", "Reload", Cmd::Reload, "Ctrl+R"),
    a("hard-reload", "Reload Without Cache", Cmd::HardReload, "Ctrl+Shift+R"),
    a("usage", "Usage", Cmd::Usage, "Ctrl+Shift+U"),
    a("ask", "Ask Frog", Cmd::Chat, "Ctrl+Shift+A"),
    a("voice", "Talk to Frog (hold)", Cmd::Voice, "Ctrl+Shift+Space"),
    a("sidebar", "Toggle Sidebar", Cmd::ToggleSidebar, "Ctrl+Shift+B"),
    a("tabs-on-top", "Switch Tabs Between Top and Side", Cmd::ToggleTabsOnTop, "Ctrl+Shift+Y"),
    a("next-profile", "Next Profile", Cmd::NextProfile, "Ctrl+Shift+P"),
    a("new-window", "New Window", Cmd::NewWindow, "Ctrl+N"),
    a("private-window", "New Private Window", Cmd::NewPrivateWindow, "Ctrl+Shift+N"),
    a("close-window", "Close Window", Cmd::CloseWindow, "Ctrl+Shift+W"),
    a("bookmark", "Bookmark Page", Cmd::Bookmark, "Ctrl+Shift+D"),
    a("bookmarks", "Bookmarks", Cmd::Bookmarks, "Ctrl+Shift+O"),
    a("history", "History", Cmd::History, "Ctrl+H"),
    a("downloads", "Downloads", Cmd::Downloads, "Ctrl+J"),
    a("extensions", "Extensions", Cmd::Extensions, ""),
    a("note", "New Note", Cmd::NewNote, "Ctrl+Shift+M"),
    a("pop-out", "Pop Out Video", Cmd::PopOut, "Ctrl+Shift+V"),
    a("copy-tabs", "Copy Tabs as Markdown", Cmd::CopyTabs, ""),
    a("claude", "Open Claude", Cmd::Assistant(0), ""),
    a("chatgpt", "Open ChatGPT", Cmd::Assistant(1), ""),
    a("gemini", "Open Gemini", Cmd::Assistant(2), ""),
    a("perplexity", "Open Perplexity", Cmd::Assistant(3), ""),
    a("copilot", "Open Copilot", Cmd::Assistant(4), ""),
    a("settings", "Settings", Cmd::Settings, "Ctrl+,"),
    a("fullscreen", "Full Screen", Cmd::Fullscreen, "F11"),
    a("menu", "Menu", Cmd::Menu, "Alt+F"),
    a("zoom-reset", "Normal Size", Cmd::ZoomReset, "Ctrl+0"),
    a("shield", "Shield for This Site", Cmd::ShieldPanel, ""),
];

/// Extra keys that always work, as in other browsers.
const ALIASES: &[(&str, Cmd)] = &[
    ("Ctrl+K", Cmd::Address),
    ("Ctrl+E", Cmd::Address),
    ("F6", Cmd::Address),
    ("Alt+D", Cmd::Address),
    ("Ctrl+F4", Cmd::CloseTab),
    ("Ctrl+PageDown", Cmd::NextTab),
    ("Ctrl+PageUp", Cmd::PrevTab),
    ("F5", Cmd::Reload),
    ("Ctrl+F5", Cmd::HardReload),
    ("F10", Cmd::Menu),
];

type Combo = (u16, bool, bool, bool);

const NAMED: &[(&str, VIRTUAL_KEY)] = &[
    ("Tab", VK_TAB), ("Left", VK_LEFT), ("Right", VK_RIGHT), ("Up", VK_UP), ("Down", VK_DOWN), ("PageUp", VK_PRIOR), ("PageDown", VK_NEXT),
    ("Home", VK_HOME), ("End", VK_END), ("Space", VK_SPACE), (",", VK_OEM_COMMA), (".", VK_OEM_PERIOD), ("/", VK_OEM_2), (";", VK_OEM_1),
    ("'", VK_OEM_7), ("[", VK_OEM_4), ("]", VK_OEM_6), ("\\", VK_OEM_5), ("`", VK_OEM_3), ("-", VK_OEM_MINUS), ("=", VK_OEM_PLUS),
    ("Enter", VK_RETURN), ("Backspace", VK_BACK), ("Delete", VK_DELETE), ("Insert", VK_INSERT), ("Num0", VK_NUMPAD0), ("Num1", VK_NUMPAD1), ("Num2", VK_NUMPAD2),
    ("Num3", VK_NUMPAD3), ("Num4", VK_NUMPAD4), ("Num5", VK_NUMPAD5), ("Num6", VK_NUMPAD6), ("Num7", VK_NUMPAD7), ("Num8", VK_NUMPAD8), ("Num9", VK_NUMPAD9),
];

/// Reads `Ctrl+Shift+T`. A letter or digit needs Ctrl or Alt, or it couldn't be typed any more.
pub fn parse(text: &str) -> Option<Combo> {
    let (mut ctrl, mut shift, mut alt, mut key) = (false, false, false, None);
    for part in text.split('+') {
        match part {
            "Ctrl" => ctrl = true,
            "Shift" => shift = true,
            "Alt" => alt = true,
            k if key.is_none() => {
                let b = k.as_bytes();
                key = if b.len() == 1 && (b[0].is_ascii_uppercase() || b[0].is_ascii_digit()) {
                    Some(b[0] as u16)
                } else if let Some(n) = k.strip_prefix('F').and_then(|n| n.parse::<u16>().ok()).filter(|n| (1..=24).contains(n)) {
                    Some(VK_F1.0 + n - 1)
                } else {
                    Some(NAMED.iter().find(|n| n.0 == k)?.1 .0)
                };
            }
            _ => return None,
        }
    }
    let key = key?;
    let function = (VK_F1.0..=VK_F24.0).contains(&key);
    (ctrl || alt || function).then_some((key, ctrl, shift, alt))
}

fn table(custom: &BTreeMap<String, String>) -> HashMap<Combo, Cmd> {
    let mut map: HashMap<Combo, Cmd> = ALIASES.iter().filter_map(|(k, c)| Some((parse(k)?, *c))).collect();
    // Where Chrome keeps its task manager.
    map.insert((VK_ESCAPE.0, false, true, false), Cmd::Usage);
    // Keys that can't be read don't take away the ones that work.
    let chosen = |id: &str| custom.get(id).is_some_and(|k| k.is_empty() || parse(k).is_some());
    for a in ACTIONS.iter().filter(|a| !chosen(a.id)) {
        map.extend(parse(a.keys).map(|k| (k, a.cmd)));
    }
    // Chosen keys win over built-in ones.
    for a in ACTIONS {
        map.extend(custom.get(a.id).and_then(|k| parse(k)).map(|k| (k, a.cmd)));
    }
    map
}

thread_local! {
    static KEYS: RefCell<(HashMap<Combo, Cmd>, BTreeMap<String, String>)> = RefCell::new((table(&BTreeMap::new()), BTreeMap::new()));
}

pub fn set_custom(custom: &BTreeMap<String, String>) {
    KEYS.with(|k| *k.borrow_mut() = (table(custom), custom.clone()));
}

/// What to press for `cmd`, for menus.
pub fn label(cmd: Cmd) -> String {
    let Some(a) = ACTIONS.iter().find(|a| a.cmd == cmd) else { return String::new() };
    KEYS.with(|k| k.borrow().1.get(a.id).cloned()).unwrap_or_else(|| a.keys.into())
}

/// The command for `key` with the modifiers held right now.
pub fn command(key: u16) -> Option<Cmd> {
    let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
    lookup(key, down(VK_CONTROL), down(VK_SHIFT), down(VK_MENU))
}

fn lookup(key: u16, ctrl: bool, shift: bool, alt: bool) -> Option<Cmd> {
    if ctrl && !shift && !alt && (VK_1.0..=VK_9.0).contains(&key) {
        return Some(Cmd::GoToTab((key - VK_1.0) as usize));
    }
    KEYS.with(|k| k.borrow().0.get(&(key, ctrl, shift, alt)).copied())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts() {
        assert_eq!(lookup(VK_T.0, true, false, false), Some(Cmd::NewTab));
        assert_eq!(lookup(VK_T.0, true, true, false), Some(Cmd::Reopen));
        assert_eq!(lookup(VK_9.0, true, false, false), Some(Cmd::GoToTab(8)));
        // AltGr arrives as Ctrl+Alt and types characters on many layouts.
        assert_eq!(lookup(VK_E.0, true, false, true), None);
        // Left for the page: find, print, save, bold.
        for k in [VK_F, VK_P, VK_S, VK_B] {
            assert_eq!(lookup(k.0, true, false, false), None);
        }
    }

    #[test]
    fn built_in_keys_are_valid_and_unique() {
        let mut seen = std::collections::HashSet::new();
        for k in ACTIONS.iter().map(|a| a.keys).chain(ALIASES.iter().map(|a| a.0)).filter(|k| !k.is_empty()) {
            assert!(seen.insert(parse(k).unwrap_or_else(|| panic!("{k}"))), "{k} is used twice");
        }
    }

    #[test]
    fn custom_keys_replace_and_win() {
        let custom = BTreeMap::from([("new-tab".to_string(), "Ctrl+R".to_string()), ("usage".to_string(), String::new())]);
        let t = table(&custom);
        assert_eq!(t.get(&parse("Ctrl+R").unwrap()), Some(&Cmd::NewTab));
        assert_eq!(t.get(&parse("Ctrl+T").unwrap()), None);
        assert_eq!(t.get(&parse("Ctrl+Shift+U").unwrap()), None, "cleared");
        let broken = table(&BTreeMap::from([("new-tab".to_string(), "Ctrl+VolumeUp".to_string())]));
        assert_eq!(broken.get(&parse("Ctrl+T").unwrap()), Some(&Cmd::NewTab), "keys that can't work change nothing");
        assert!(parse("Ctrl+Enter").is_some() && parse("Ctrl+Num5").is_some() && parse("Shift+Enter").is_none());
        assert!(parse("T").is_none() && parse("Shift+T").is_none() && parse("Ctrl+Nope").is_none() && parse("F11").is_some());
    }
}
