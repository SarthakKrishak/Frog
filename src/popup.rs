//! Floating surfaces: the command palette (address bar, search and tab switcher in one),
//! menus and the shield panel. One is open at a time.

use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::DefSubclassProc;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::app::{self, App, Cmd, GroupCmd, GroupId, Pane, TabCmd, TabId};
use crate::dispatch::later;
use crate::field;
use crate::gfx::{Align, Canvas, Font, Rect};
use crate::keys;
use crate::theme::{rgb, Color, Theme, GROUPS, PALETTES};
use crate::usage;
use crate::util::{h, is_external, resolve_input, short_host, without_login};
use crate::window::{self, glyph, group_digits, group_name, site_glyph};

const CLASS: PCWSTR = w!("FrogPopup");
const MENU_ROW_H: f32 = 34.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    /// Over the start page; what's picked opens in the blank tab.
    NewTab,
    /// In the toolbar, holding the current address.
    Address,
}

/// The measures of a palette, which is large over the start page and as high as the toolbar in it.
#[derive(Clone, Copy)]
struct Field {
    h: f32,
    row: f32,
    /// Where icons start, and the text beside them.
    icon: f32,
    text: f32,
    letters: f32,
}

const LARGE: Field = Field { h: 56.0, row: 42.0, icon: 18.0, text: 50.0, letters: 16.0 };
const SMALL: Field = Field { h: 36.0, row: 36.0, icon: 11.0, text: 37.0, letters: 14.0 };

/// What a name is being typed for.
#[derive(Clone, PartialEq, Debug)]
pub enum Naming {
    Group(GroupId),
    Profile(String),
}

#[derive(Clone, PartialEq, Debug)]
enum Pick {
    Open(String),
    Switch(HWND, TabId),
    Run(Cmd),
}

struct Suggestion {
    pick: Pick,
    icon: Option<ID2D1Bitmap>,
    glyph: &'static str,
    title: String,
    detail: String,
    hint: &'static str,
}

enum Row {
    Item { glyph: &'static str, label: String, keys: String, cmd: Cmd },
    Text(String),
    /// Colours to pick from.
    Swatches { colors: Vec<Color>, selected: Option<usize>, pick: Box<dyn Fn(u8) -> Cmd> },
    Toggle { glyph: &'static str, label: String, on: bool, cmd: Cmd },
    Head { title: String, detail: String },
    Line,
}

/// Above the first row of a menu and below the last.
const MENU_PAD: f32 = 7.0;

impl Row {
    fn height(&self) -> f32 {
        match self {
            Row::Item { .. } => MENU_ROW_H,
            Row::Toggle { .. } => 38.0,
            Row::Swatches { .. } => 38.0,
            Row::Text(_) => 26.0,
            Row::Head { .. } => 60.0,
            Row::Line => 11.0,
        }
    }
    fn cmd(&self) -> Option<Cmd> {
        match self {
            Row::Item { cmd, .. } | Row::Toggle { cmd, .. } => Some(*cmd),
            _ => None,
        }
    }
}

enum Kind {
    Palette { edit: HWND, field: Field, icon: Option<ID2D1Bitmap>, initial: String, typed: String, written: String, list: Vec<Suggestion>, naming: Option<Naming> },
    Menu { rows: Vec<Row> },
    Usage(usage::Panel),
}

pub struct Popup {
    pub hwnd: HWND,
    owner: HWND,
    theme: Theme,
    kind: Kind,
    selected: Option<usize>,
    /// The colour the keyboard is on, in a selected row of them.
    dot: usize,
    /// How far a menu that's longer than the screen is scrolled.
    scroll: f32,
    size: (f32, f32),
}

pub fn register() -> Result<()> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        RegisterClassW(&WNDCLASSW {
            style: CS_DROPSHADOW,
            lpfnWndProc: Some(proc),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: CLASS,
            ..Default::default()
        });
    }
    Ok(())
}

/// Rounds off a floating window and gives it a fine edge. Windows adds the shadow.
pub fn dress(hwnd: HWND, t: Theme, edge: Color) {
    let round = DWMWCP_ROUND;
    let border = t.card.mix(edge.alpha(1.0), edge.a).colorref();
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &round as *const _ as _, 4);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &border as *const _ as _, 4);
    }
}

/// Creates the popup window at `r`, in the owner's DIPs.
fn create(app: &mut App, owner: HWND, r: Rect) -> Option<(HWND, Theme)> {
    app.close_popup();
    app.close_card();
    let theme = app.win(owner)?.theme.raised();
    unsafe {
        let dpi = GetDpiForWindow(owner).max(96);
        let px = r.to_px(dpi);
        let mut at = POINT { x: px.left, y: px.top };
        let _ = ClientToScreen(owner, &mut at);
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            CLASS,
            w!("Frog"),
            WS_POPUP | WS_CLIPCHILDREN,
            at.x, at.y, px.right - px.left, px.bottom - px.top,
            Some(owner),
            None,
            None,
            None,
        ).ok()?;
        dress(hwnd, theme, theme.text.alpha(0.16));
        Some((hwnd, theme))
    }
}

// ---- Palette -----------------------------------------------------------------------------------

/// Where the search box goes in its window.
fn palette_rect(l: &window::Layout, mode: Mode) -> (Rect, Field) {
    match mode {
        Mode::NewTab => (l.start_box, LARGE),
        // Exactly over the address, or a little wider where that's too narrow to type in.
        Mode::Address => {
            let width = l.address.w.max(300.0).min(l.size.w - 16.0);
            (Rect::new(l.address.x.min(l.size.w - width - 8.0).max(8.0), l.bar.y + (l.bar.h - SMALL.h) / 2.0, width, SMALL.h), SMALL)
        }
    }
}

pub fn open_palette(app: &mut App, owner: HWND, mode: Mode) {
    let settings = app.settings.clone();
    let Some(w) = app.win(owner) else { return };
    let (r, field) = palette_rect(&w.layout(&settings), mode);
    let (url, icon) = w.active_tab().map(|t| (t.url.clone(), t.icon.clone())).unwrap_or_default();
    let (initial, icon) = if mode == Mode::Address { (without_login(&url), icon) } else { Default::default() };
    let hint = format!("Search {} or enter an address", settings.search_name());
    open_field(app, owner, r, field, initial, icon, &hint, None);
}

/// Keeps the search box in its place when its window moves or changes size. Menus close.
pub fn follow(app: &mut App, owner: HWND) {
    let settings = app.settings.clone();
    let Some(p) = app.popup.as_ref().filter(|p| p.owner == owner) else { return };
    let Kind::Palette { edit, field, naming: None, .. } = &p.kind else { return app.close_popup() };
    let (hwnd, edit, field) = (p.hwnd, *edit, *field);
    let mode = if field.h == LARGE.h { Mode::NewTab } else { Mode::Address };
    let Some(w) = app.win(owner).filter(|w| !w.minimized && w.fullscreen.is_none()) else { return };
    let (r, _) = palette_rect(&w.layout(&settings), mode);
    if let Some(p) = &mut app.popup {
        p.size.0 = r.w;
    }
    unsafe {
        let dpi = GetDpiForWindow(owner).max(96);
        let px = r.to_px(dpi);
        let mut at = POINT { x: px.left, y: px.top };
        let _ = ClientToScreen(owner, &mut at);
        let _ = SetWindowPos(hwnd, None, at.x, at.y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        let mut line = RECT::default();
        let _ = GetClientRect(edit, &mut line);
        let k = dpi as f32 / 96.0;
        let _ = SetWindowPos(edit, None, 0, 0, ((r.w - 14.0 - field.text) * k).round() as i32, line.bottom, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
    resize_palette(app);
}

/// Asks for the name of a group or profile.
pub fn open_name(app: &mut App, owner: HWND, naming: Naming) {
    let settings = app.settings.clone();
    let Some(w) = app.win(owner) else { return };
    let l = w.layout(&settings);
    let (at, initial, hint) = match &naming {
        Naming::Group(id) => (l.rect_of(window::Hit::Group(*id)), w.groups.iter().find(|g| g.id == *id).map(|g| g.name.clone()), "Name this group"),
        Naming::Profile(id) => (Some(l.profile), settings.profiles.iter().find(|p| p.id == *id).map(|p| p.name.clone()), "Name this profile"),
    };
    let at = at.unwrap_or(l.profile);
    open_field(app, owner, Rect::new(at.x.min(l.size.w - 260.0).max(6.0), at.bottom() + 4.0, 250.0, SMALL.h), SMALL, initial.unwrap_or_default(), None, hint, Some(naming));
}

#[allow(clippy::too_many_arguments)]
fn open_field(app: &mut App, owner: HWND, r: Rect, field: Field, initial: String, icon: Option<ID2D1Bitmap>, hint: &str, naming: Option<Naming>) {
    let Some((hwnd, theme)) = create(app, owner, r) else { return };
    let is_name = naming.is_some();
    if field.h == SMALL.h {
        dress(hwnd, theme, theme.accent.alpha(0.8));
    }
    unsafe {
        let k = GetDpiForWindow(owner).max(96) as f32 / 96.0;
        let px = |v: f32| (v * k).round() as i32;
        let Ok(edit) = field::create(hwnd, px(field.text), px(r.w - 14.0), px(field.h), px(field.letters), &initial, hint, theme, Some(edit_proc)) else { return };
        app.popup = Some(Popup {
            hwnd,
            owner,
            theme,
            selected: None,
            dot: 0,
            scroll: 0.0,
            size: (r.w, r.h),
            kind: Kind::Palette { edit, field, icon, typed: initial.clone(), written: initial.clone(), initial, list: vec![], naming },
        });
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetFocus(Some(edit));
        if is_name {
            field::select(edit, 0, -1);
        } else {
            field::select_all(edit);
        }
    }
}

/// Recomputes the suggestions after an edit.
fn on_typed(app: &mut App) {
    let Some(p) = &mut app.popup else { return };
    let owner = p.owner;
    let Kind::Palette { edit, typed, written, initial, naming, .. } = &mut p.kind else { return };
    if naming.is_some() {
        return;
    }
    let edit = *edit;
    let text = field::text(edit);
    if text == *written {
        return;
    }
    let grew = text.len() > typed.len() && text.starts_with(typed.as_str());
    *typed = text.clone();
    *written = text.clone();
    let unchanged = text == *initial;

    // Finish a known address as it's typed, with the added part selected so typing on replaces it.
    let completed = if grew { app.store.complete_host(&text) } else { None };
    if let Some(full) = completed.as_ref().filter(|f| f.len() > text.len()) {
        let shown = format!("{text}{}", &full[text.len()..]);
        if let Some(Popup { kind: Kind::Palette { written, .. }, .. }) = &mut app.popup {
            *written = shown.clone();
        }
        let from = text.encode_utf16().count();
        unsafe {
            let _ = SetWindowTextW(edit, &h(&shown));
        }
        field::select(edit, from as isize, -1);
    }
    let list = if text.trim().is_empty() || unchanged { vec![] } else { suggest(app, owner, text.trim(), completed) };
    if let Some(first) = list.first() {
        crate::access::say(app.popup.as_ref().map(|p| p.hwnd), &format!("{}, {}. {} results", first.title, if first.hint.is_empty() { &first.detail } else { first.hint }, list.len()));
    }
    if let Some(p) = &mut app.popup {
        p.selected = (!list.is_empty()).then_some(0);
        if let Kind::Palette { list: slot, .. } = &mut p.kind {
            *slot = list;
        }
    }
    resize_palette(app);
}

fn suggest(app: &mut App, owner: HWND, text: &str, completed: Option<String>) -> Vec<Suggestion> {
    let template = app.settings.search_template().to_string();
    let engine = app.settings.search_name().to_string();
    let mut out: Vec<Suggestion> = Vec::new();
    let search = |q: &str| Suggestion {
        pick: Pick::Open(template.replace("%s", &crate::util::encode_query(q))),
        icon: None,
        glyph: glyph::SEARCH,
        title: q.to_string(),
        detail: format!("Search {engine}"),
        hint: "",
    };
    let address = completed.unwrap_or_else(|| text.to_string());
    let url = if is_external(&address) { address.clone() } else { resolve_input(&address, &template) };
    let is_search = url == template.replace("%s", &crate::util::encode_query(&address));
    if is_search {
        out.push(search(text));
    } else {
        out.push(Suggestion {
            icon: app.find_icon(crate::util::host_of(&url)),
            glyph: site_glyph(&url),
            title: address,
            detail: String::new(),
            hint: "Go to site",
            pick: Pick::Open(url.clone()),
        });
        out.push(search(text));
    }

    let words: Vec<String> = text.to_lowercase().split_whitespace().map(String::from).collect();
    let matches = |s: &str| {
        let s = s.to_lowercase();
        words.iter().all(|w| s.contains(w.as_str()))
    };
    let private = app.win(owner).is_some_and(|w| w.private);
    for w in app.windows.iter().filter(|w| w.private == private) {
        for t in w.tabs.iter().filter(|t| !t.is_blank() && !(w.hwnd == owner && w.active == Some(t.id))) {
            if out.iter().filter(|s| matches!(s.pick, Pick::Switch(..))).count() < 3 && matches(&format!("{} {}", t.title, t.url)) {
                out.push(Suggestion {
                    pick: Pick::Switch(w.hwnd, t.id),
                    icon: t.icon.clone(),
                    glyph: site_glyph(&t.url),
                    title: t.label().to_string(),
                    detail: short_host(&t.url).to_string(),
                    hint: "Switch to tab",
                });
            }
        }
    }
    for a in keys::ACTIONS.iter().filter(|a| text.len() >= 3 && matches(a.name)).take(3) {
        out.push(Suggestion { pick: Pick::Run(a.cmd), icon: None, glyph: glyph::RIGHT, title: a.name.into(), detail: keys::label(a.cmd), hint: "Command" });
    }
    let saved: Vec<_> = if text.len() >= 2 { app.store.bookmarks(text, 3) } else { vec![] };
    for (url, title, ..) in saved {
        if !out.iter().any(|s| matches!(&s.pick, Pick::Open(u) if u.trim_end_matches('/') == url.trim_end_matches('/'))) {
            out.push(Suggestion {
                icon: app.find_icon(crate::util::host_of(&url)),
                glyph: glyph::STAR,
                title,
                detail: short_host(&url).to_string(),
                hint: "Bookmark",
                pick: Pick::Open(url),
            });
        }
    }
    for v in app.store.search(text, 8) {
        if out.len() >= 8 {
            break;
        }
        let same = |a: &str| a.trim_end_matches('/') == v.url.trim_end_matches('/');
        let known = out.iter().any(|s| match &s.pick {
            Pick::Open(u) => same(u),
            Pick::Switch(h, id) => app.windows.iter().any(|w| w.hwnd == *h && w.tabs.iter().any(|t| t.id == *id && same(&t.url))),
            Pick::Run(_) => false,
        });
        if !known {
            out.push(Suggestion {
                icon: app.find_icon(crate::util::host_of(&v.url)),
                glyph: glyph::GLOBE,
                title: if v.title.is_empty() { v.url.clone() } else { v.title.clone() },
                detail: short_host(&v.url).to_string(),
                hint: "",
                pick: Pick::Open(v.url),
            });
        }
    }
    out.truncate(8);
    out
}

fn resize_palette(app: &mut App) {
    let Some(p) = &mut app.popup else { return };
    let Kind::Palette { list, field, .. } = &p.kind else { return };
    let rows = list.len() as f32;
    let height = field.h + if rows > 0.0 { rows * field.row + 13.0 } else { 0.0 };
    p.size.1 = height;
    unsafe {
        let px = Rect::new(0.0, 0.0, p.size.0, height).to_px(GetDpiForWindow(p.owner).max(96));
        let _ = SetWindowPos(p.hwnd, None, 0, 0, px.right, px.bottom, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
    window::repaint(p.hwnd);
}

/// A click on row `i`, for screen readers.
pub fn press(app: &mut App, hwnd: HWND, i: usize) {
    if app.popup.as_ref().is_some_and(|p| p.hwnd == hwnd) {
        choose(app, Some(i), false);
    }
}

/// Enter, or a click on row `i`.
fn choose(app: &mut App, i: Option<usize>, new_tab: bool) {
    let Some(p) = &app.popup else { return };
    let (owner, hwnd) = (p.owner, p.hwnd);
    match &p.kind {
        Kind::Palette { edit, naming: Some(naming), .. } => {
            let (naming, name) = (naming.clone(), field::text(*edit));
            app.close_popup();
            app.set_name(owner, &naming, &name);
            app.focus_page(owner);
        }
        Kind::Palette { edit, initial, list, .. } => {
            let pick = match i.and_then(|i| list.get(i)) {
                Some(s) => s.pick.clone(),
                None => {
                    let text = field::text(*edit);
                    if text.trim().is_empty() || text == *initial {
                        app.close_popup();
                        return app.focus_page(owner);
                    }
                    let typed = text.trim();
                    Pick::Open(if is_external(typed) { typed.into() } else { resolve_input(typed, app.settings.search_template()) })
                }
            };
            app.close_popup();
            match pick {
                Pick::Open(url) if is_external(&url) => {
                    crate::app::open_outside(&url);
                    app.focus_page(owner);
                }
                Pick::Open(url) => window::go(app, owner, &url, new_tab),
                Pick::Switch(win, id) => {
                    let blank = app.active_tab(owner).filter(|t| t.is_blank()).map(|t| t.id);
                    app.activate(win, id);
                    if let Some(blank) = blank {
                        app.close_tab(owner, blank);
                    }
                    if win != owner {
                        window::bring_to_front(win);
                    }
                }
                Pick::Run(cmd) => app.run(owner, cmd),
            }
        }
        Kind::Usage(_) => {
            if let Some(i) = i {
                usage::act(app, owner, i, usage::Act::Open);
            }
        }
        Kind::Menu { rows } => {
            let Some((cmd, toggle)) = i.and_then(|i| rows.get(i)).and_then(|r| Some((r.cmd()?, matches!(r, Row::Toggle { .. })))) else { return };
            if toggle {
                // Show the switch flip, then get out of the way.
                if let Some(Popup { kind: Kind::Menu { rows }, .. }) = &mut app.popup {
                    if let Some(Row::Toggle { on, .. }) = i.and_then(|i| rows.get_mut(i)) {
                        *on = !*on;
                    }
                }
                window::repaint(hwnd);
                crate::dispatch::after(180, move || {
                    app::try_with(|a| {
                        if a.popup.as_ref().is_some_and(|p| p.hwnd == hwnd) {
                            a.close_popup();
                        }
                        a.run(owner, cmd);
                    });
                });
            } else {
                app.close_popup();
                app.run(owner, cmd);
            }
        }
    }
}

// ---- Menus -------------------------------------------------------------------------------------

/// The part of the screen a window is on that isn't the taskbar's, seen from the window.
fn screen_of(owner: HWND) -> Rect {
    unsafe {
        let mut m = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST), &mut m);
        let (mut a, mut b) = (POINT { x: m.rcWork.left, y: m.rcWork.top }, POINT { x: m.rcWork.right, y: m.rcWork.bottom });
        let _ = ScreenToClient(owner, &mut a);
        let _ = ScreenToClient(owner, &mut b);
        let k = 96.0 / GetDpiForWindow(owner).max(96) as f32;
        Rect::new(a.x as f32 * k, a.y as f32 * k, (b.x - a.x) as f32 * k, (b.y - a.y) as f32 * k)
    }
}

/// Where a menu goes: inside its window if it fits there, else below it as far as the screen
/// goes. One longer than the screen gets shorter, and scrolls.
fn menu_rect(x: f32, y: f32, width: f32, height: f32, window: Rect, screen: Rect) -> Rect {
    let height = height.min((screen.h - 16.0).max(120.0));
    let y = if y + height > window.h - 8.0 && window.h - height - 8.0 >= 4.0 { window.h - height - 8.0 } else { y };
    let x = x.min(window.w - width - 8.0).max(4.0);
    let within = |v: f32, from: f32, len: f32, size: f32| v.min(from + len - size - 8.0).max(from + 8.0);
    Rect::new(within(x, screen.x, screen.w, width), within(y, screen.y, screen.h, height), width, height)
}

/// Asks before something is lost. Keeping it is what Enter does.
pub fn open_question(app: &mut App, owner: HWND, title: &str, what: &str, yes: &str, cmd: Cmd) {
    let settings = app.settings.clone();
    let Some(l) = app.win(owner).map(|w| w.layout(&settings)) else { return };
    let width = 320.0;
    let rows = vec![
        Row::Head { title: title.into(), detail: what.into() },
        Row::Line,
        Row::Item { glyph: glyph::CHECK, label: "Keep It Open".into(), keys: "Enter".into(), cmd: Cmd::Nothing },
        Row::Item { glyph: glyph::STOP, label: yes.into(), keys: String::new(), cmd },
    ];
    open_menu(app, owner, l.card.x + (l.card.w - width) / 2.0, l.bar.bottom() + 12.0, width, rows);
    if let Some(p) = &mut app.popup {
        p.selected = Some(2);
        unsafe {
            let _ = SetWindowTextW(p.hwnd, &h(&format!("{title} {what}")));
        }
        window::repaint(p.hwnd);
    }
}

/// The pop-ups this page tried to open by itself.
pub fn open_popup_menu(app: &mut App, owner: HWND) {
    let settings = app.settings.clone();
    let Some(w) = app.win(owner) else { return };
    let l = w.layout(&settings);
    let Some(t) = w.active_tab() else { return };
    let (site, all) = (short_host(&t.url).to_string(), t.shared.popups.borrow().clone());
    let title = match all.len() {
        0 => "No pop-ups blocked".to_string(),
        1 => "1 pop-up blocked".to_string(),
        n => format!("{n} pop-ups blocked"),
    };
    let mut rows = vec![Row::Head { title, detail: "Opened by the page, not by you".into() }, Row::Line];
    rows.extend(all.iter().enumerate().map(|(i, u)| item(glyph::POP_OUT, &clipped(&format!("Open {}", without_login(u).split("://").last().unwrap_or_default()), 36), Cmd::OpenPopup(i))));
    rows.push(Row::Line);
    rows.push(Row::Toggle { glyph: glyph::CHECK, label: "Always allow on this site".into(), on: settings.popup_sites.contains(&site), cmd: Cmd::AllowPopups });
    let right = if l.popups.w > 0.0 { l.popups.right() } else { l.card.right() - 8.0 };
    open_menu(app, owner, right - 300.0, l.bar.bottom() + 2.0, 300.0, rows);
}

/// Downloads for when there's no page for the engine's own list to hang on to.
pub fn open_downloads_menu(app: &mut App, owner: HWND) {
    let (x, y) = corner(app, owner);
    let mut rows: Vec<Row> = Vec::new();
    for (i, (file, done)) in app.downloads.iter().take(8).enumerate() {
        let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut row = item(glyph::DOWNLOAD, &clipped(&name, 30), Cmd::ShowDownload(i));
        if let Row::Item { keys, .. } = &mut row {
            *keys = match done { None => "Downloading", Some(true) => "", Some(false) => "Stopped" }.into();
        }
        rows.push(row);
    }
    if rows.is_empty() {
        rows.push(Row::Head { title: "Nothing downloaded yet".into(), detail: "Since Frog was started".into() });
    }
    rows.push(Row::Line);
    rows.push(item(glyph::WINDOW, "Open Downloads Folder", Cmd::DownloadsFolder));
    open_menu(app, owner, x, y, 320.0, rows);
}

fn open_menu(app: &mut App, owner: HWND, x: f32, y: f32, width: f32, mut rows: Vec<Row>) {
    // Rows come and go, so a line may have nothing left to divide.
    rows.dedup_by(|a, b| matches!((a, b), (Row::Line, Row::Line)));
    while matches!(rows.last(), Some(Row::Line)) {
        rows.pop();
    }
    let settings = app.settings.clone();
    let Some(size) = app.win(owner).map(|w| w.layout(&settings).size) else { return };
    let height = rows.iter().map(Row::height).sum::<f32>() + 2.0 * MENU_PAD;
    let r = menu_rect(x, y, width, height, size, screen_of(owner));
    let Some((hwnd, theme)) = create(app, owner, r) else { return };
    app.popup = Some(Popup { hwnd, owner, theme, kind: Kind::Menu { rows }, selected: None, dot: 0, scroll: 0.0, size: (r.w, r.h) });
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetFocus(Some(hwnd));
    }
}

fn item(glyph: &'static str, label: &str, cmd: Cmd) -> Row {
    let keys = match cmd {
        Cmd::Find => "Ctrl+F".into(),
        Cmd::Print => "Ctrl+P".into(),
        Cmd::DevTools => "F12".into(),
        Cmd::OnTab(_, TabCmd::Pin) => keys::label(Cmd::TogglePin),
        Cmd::OnTab(_, TabCmd::CopyLink) => keys::label(Cmd::CopyLink),
        Cmd::OnTab(_, TabCmd::Close) => keys::label(Cmd::CloseTab),
        _ => keys::label(cmd),
    };
    Row::Item { glyph, label: label.into(), keys, cmd }
}

fn clipped(s: &str, max: usize) -> String {
    if s.chars().count() <= max { s.into() } else { s.chars().take(max - 1).chain(['…']).collect() }
}

/// Where menus opened from the top left go.
fn corner(app: &mut App, owner: HWND) -> (f32, f32) {
    let settings = app.settings.clone();
    app.win(owner).map_or((8.0, 48.0), |w| {
        let l = w.layout(&settings);
        if l.profile.w > 0.0 { (l.profile.x, l.profile.bottom() + 4.0) } else { (l.card.x + 8.0, l.bar.bottom()) }
    })
}

pub fn open_profile_menu(app: &mut App, owner: HWND) {
    let Some((private, current)) = app.win(owner).map(|w| (w.private, w.profile.clone())) else { return };
    if private {
        return open_main_menu(app, owner);
    }
    let (x, y) = corner(app, owner);
    let mut rows: Vec<Row> = Vec::new();
    for (i, p) in app.settings.profiles.iter().enumerate() {
        rows.push(item(if p.id == current { glyph::CHECK } else { glyph::PERSON }, &p.name, Cmd::SwitchProfile(i)));
    }
    let theme = app.profile_of(&current).map(|p| p.theme.clone()).unwrap_or_default();
    let dark = app.theme(&current, false).dark;
    rows.push(Row::Line);
    rows.push(Row::Swatches {
        colors: PALETTES.iter().map(|p| rgb(if dark { p.3[2] } else { p.2[2] })).collect(),
        selected: PALETTES.iter().position(|p| p.0 == theme),
        pick: Box::new(Cmd::ProfileTheme),
    });
    rows.push(item(glyph::EDIT, "Rename Profile", Cmd::RenameProfile));
    rows.push(item(glyph::ADD, "New Profile", Cmd::NewProfile));
    rows.push(Row::Line);
    rows.push(item(glyph::PRIVATE, "New Private Window", Cmd::NewPrivateWindow));
    open_menu(app, owner, x, y, 262.0, rows);
}

/// What to put beside the current page.
pub fn open_add_menu(app: &mut App, owner: HWND) {
    let settings = app.settings.clone();
    let Some(w) = app.win(owner) else { return };
    let l = w.layout(&settings);
    let panes = w.panes().len();
    let mut rows = Vec::new();
    if panes < 4 {
        rows.push(item(glyph::TAB, "New Tab", Cmd::AddPane(Pane::Blank)));
        rows.push(item(glyph::NOTE, "Note", Cmd::AddPane(Pane::Note)));
        let shown = w.shown();
        let others: Vec<Row> = w.visible().filter(|t| !shown.contains(&t.id) && !t.is_blank()).take(7)
            .map(|t| item(site_glyph(&t.url), &clipped(t.label(), 30), Cmd::AddPane(Pane::Tab(t.id)))).collect();
        if !others.is_empty() {
            rows.push(Row::Line);
            rows.extend(others);
        }
    }
    if panes > 1 {
        if !rows.is_empty() {
            rows.push(Row::Line);
        }
        rows.push(item(glyph::STOP, "Close Split", Cmd::Unsplit));
    }
    let x = if l.split.w > 0.0 { l.split.right() } else { l.card.right() - 8.0 };
    open_menu(app, owner, x - 262.0, l.bar.bottom() + 2.0, 262.0, rows);
}

pub fn open_closed_menu(app: &mut App, owner: HWND) {
    let (x, y) = corner(app, owner);
    let mut rows: Vec<Row> = app.store.closed(12).into_iter()
        .map(|(id, v)| item(glyph::TAB, &clipped(if v.title.is_empty() { &v.url } else { &v.title }, 36), Cmd::ReopenOne(id))).collect();
    if rows.is_empty() {
        rows.push(Row::Head { title: "Nothing closed yet".into(), detail: "Closed tabs show up here".into() });
    }
    open_menu(app, owner, x, y, 300.0, rows);
}

pub fn open_more_menu(app: &mut App, owner: HWND) {
    let (x, y) = corner(app, owner);
    // What works on a page is only offered where there is one.
    let page = app.active_tab(owner).and_then(|t| t.web.as_ref());
    let zoom = page.map(|w| w.zoom());
    let mut rows = Vec::new();
    if let Some(zoom) = zoom {
        rows.extend([
            item(glyph::SEARCH, "Find in Page", Cmd::Find),
            item(glyph::PRINT, "Print", Cmd::Print),
            Row::Line,
            item(glyph::ZOOM_IN, "Zoom In", Cmd::ZoomIn),
            item(glyph::ZOOM_OUT, "Zoom Out", Cmd::ZoomOut),
        ]);
        if zoom != 100 {
            rows.push(item(glyph::SEARCH, &format!("Back to 100% (now {zoom}%)"), Cmd::ZoomReset));
        }
        rows.push(Row::Line);
    }
    rows.push(item(glyph::EXPAND, "Full Screen", Cmd::Fullscreen));
    if zoom.is_some() {
        rows.push(item(glyph::POP_OUT, "Pop Out Video", Cmd::PopOut));
    }
    rows.extend([Row::Line, item(glyph::COPY, "Copy Tabs as Markdown", Cmd::CopyTabs), item(glyph::NOTE, "Notes", Cmd::Notes)]);
    if zoom.is_some() {
        rows.push(item(glyph::CODE, "Developer Tools", Cmd::DevTools));
    }
    open_menu(app, owner, x, y, 262.0, rows);
}

pub fn open_ai_menu(app: &mut App, owner: HWND) {
    let settings = app.settings.clone();
    let Some(l) = app.win(owner).map(|w| w.layout(&settings)) else { return };
    let rows = crate::app::ASSISTANTS.iter().enumerate().map(|(i, a)| item(glyph::CHAT, a.0, Cmd::Assistant(i))).collect();
    open_menu(app, owner, l.menu.x, l.menu.bottom() + 4.0, 230.0, rows);
}

pub fn open_group_menu(app: &mut App, owner: HWND, id: GroupId, x: f32, y: f32) {
    let Some(g) = app.win(owner).and_then(|w| w.groups.iter().find(|g| g.id == id).cloned()) else { return };
    let on = |c| Cmd::OnGroup(id, c);
    open_menu(app, owner, x, y, 248.0, vec![
        Row::Swatches { colors: GROUPS.to_vec(), selected: Some(g.color as usize), pick: Box::new(move |c| Cmd::OnGroup(id, GroupCmd::Color(c))) },
        Row::Line,
        item(glyph::ADD, "New Tab in Group", on(GroupCmd::NewTab)),
        item(glyph::EDIT, "Rename", on(GroupCmd::Rename)),
        item(glyph::COPY, "Copy as Markdown", on(GroupCmd::Copy)),
        Row::Line,
        item(glyph::GROUP, "Ungroup", on(GroupCmd::Ungroup)),
        item(glyph::STOP, "Close Group", on(GroupCmd::Close)),
    ]);
}

/// Shows an extension menu built by [`crate::ext`], under its toolbar button.
pub fn open_extension_menu(app: &mut App, owner: HWND, head: Option<(String, String)>, notes: Vec<String>, items: Vec<(&'static str, String, Cmd)>) {
    let settings = app.settings.clone();
    let Some(l) = app.win(owner).map(|w| w.layout(&settings)) else { return };
    let mut rows = Vec::new();
    if let Some((title, detail)) = head {
        rows.push(Row::Head { title: clipped(&title, 38), detail });
        rows.extend(notes.into_iter().map(Row::Text));
        if !items.is_empty() {
            rows.push(Row::Line);
        }
    }
    rows.extend(items.into_iter().map(|(g, label, cmd)| item(g, &clipped(&label, 36), cmd)));
    let right = if l.extensions.w > 0.0 { l.extensions.right() } else { l.card.right() - 8.0 };
    open_menu(app, owner, right - 340.0, l.bar.bottom() + 2.0, 340.0, rows);
}

pub fn open_main_menu(app: &mut App, owner: HWND) {
    let mb = usage::memory(app) >> 20;
    let settings = app.settings.clone();
    let Some(w) = app.win(owner) else { return };
    let l = w.layout(&settings);
    let x = l.menu.x;
    let marked = w.active_tab().map(|t| t.url.clone()).filter(|u| u.starts_with("http"));
    let top = settings.tabs_on_top;
    let tabs: usize = app.windows.iter().map(|w| w.tabs.iter().filter(|t| !t.is_blank()).count()).sum();
    let asleep = match (tabs, app.sleeping_count()) {
        (1, 0) => "1 tab".to_string(),
        (n, 0) => format!("{n} tabs"),
        (n, z) => format!("{n} tabs, {z} asleep"),
    };
    let marked = marked.is_some_and(|u| app.store.is_bookmarked(&u));
    let y = l.menu.bottom() + 4.0;
    let newer = app.update.found.as_ref().map(|r| format!("Update to Frog {}", r.version));
    let mut rows = vec![
        Row::Head { title: format!("{} MB in use", group_digits(mb)), detail: asleep },
        Row::Line,
        item(glyph::ADD, "New Tab", Cmd::NewTab),
        item(glyph::WINDOW, "New Window", Cmd::NewWindow),
        item(glyph::PRIVATE, "New Private Window", Cmd::NewPrivateWindow),
        item(glyph::TAB, "Recently Closed…", Cmd::ClosedMenu),
        Row::Line,
        item(glyph::HISTORY, "History", Cmd::History),
        item(glyph::DOWNLOAD, "Downloads", Cmd::Downloads),
        item(glyph::STAR, "Bookmarks", Cmd::Bookmarks),
        item(if marked { glyph::STAR_FULL } else { glyph::STAR }, if marked { "Remove Bookmark" } else { "Bookmark Page" }, Cmd::Bookmark),
        item(glyph::PUZZLE, "Extensions", Cmd::Extensions),
        item(glyph::USAGE, "Usage", Cmd::Usage),
        item(glyph::CHAT, "Ask Frog", Cmd::Chat),
        item(glyph::GLOBE, "AI Websites…", Cmd::AiMenu),
        Row::Line,
        item(glyph::SIDEBAR, if top { "Tabs in Sidebar" } else { "Tabs on Top" }, Cmd::ToggleTabsOnTop),
        item(glyph::RIGHT, "More…", Cmd::MoreMenu),
        item(glyph::SETTINGS, "Settings", Cmd::Settings),
    ];
    if let Some(label) = newer {
        rows.insert(2, item(glyph::DOWNLOAD, &label, Cmd::Update));
        rows.insert(3, Row::Line);
    }
    open_menu(app, owner, x, y, 272.0, rows);
}

pub fn open_tab_menu(app: &mut App, owner: HWND, id: TabId, x: f32, y: f32) {
    let Some(w) = app.win(owner) else { return };
    let (alone, split) = (w.shown().contains(&id), w.active_tab().is_some_and(|a| !a.is_blank()));
    let groups: Vec<(GroupId, String)> = w.groups.iter().filter(|g| g.profile == w.profile).map(|g| (g.id, group_name(g).to_string())).collect();
    let Some(t) = app.tab(owner, id) else { return };
    let on = |c| Cmd::OnTab(id, c);
    let mut rows = Vec::new();
    if !t.is_blank() {
        rows.push(if t.pinned { item(glyph::UNPIN, "Unpin", on(TabCmd::Pin)) } else { item(glyph::PIN, "Pin", on(TabCmd::Pin)) });
        rows.push(item(glyph::COPY, "Copy Link", on(TabCmd::CopyLink)));
        rows.push(item(glyph::TAB, "Duplicate", on(TabCmd::Duplicate)));
        rows.push(item(glyph::WINDOW, "Move to New Window", on(TabCmd::NewWindow)));
        rows.push(item(glyph::ADD, "Add to New Tab Page", on(TabCmd::AddToStart)));
        rows.push(Row::Line);
        if !alone && split {
            rows.push(item(glyph::WINDOW, "Show Side by Side", on(TabCmd::Split)));
        } else if t.split != 0 {
            rows.push(item(glyph::STOP, "Close Split", Cmd::Unsplit));
        }
        rows.push(item(glyph::GROUP, "New Group", on(TabCmd::NewGroup)));
        for (g, name) in groups.iter().filter(|g| g.0 != t.group).take(6) {
            rows.push(item(glyph::RIGHT, &format!("Move to {}", clipped(name, 20)), on(TabCmd::ToGroup(*g))));
        }
        if t.group != 0 {
            rows.push(item(glyph::STOP, "Remove from Group", on(TabCmd::LeaveGroup)));
        }
        rows.push(Row::Line);
        if t.web.is_some() {
            rows.push(item(if t.muted { glyph::SOUND } else { glyph::MUTED }, if t.muted { "Unmute" } else { "Mute" }, on(TabCmd::Mute)));
            rows.push(item(glyph::SLEEP, "Put to Sleep Now", on(TabCmd::Sleep)));
        }
        rows.push(Row::Toggle { glyph: glyph::USAGE, label: "Keep Awake".into(), on: t.keep_awake, cmd: on(TabCmd::KeepAwake) });
        rows.push(Row::Line);
    }
    rows.push(item(glyph::TAB, "Close Other Tabs", on(TabCmd::CloseOthers)));
    rows.push(item(glyph::STOP, if t.pinned && t.is_unloaded() { "Remove" } else { "Close" }, on(TabCmd::Close)));
    open_menu(app, owner, x, y, 252.0, rows);
}

pub fn open_shield_panel(app: &mut App, owner: HWND) {
    let settings = app.settings.clone();
    let Some(w) = app.win(owner) else { return };
    let l = w.layout(&settings);
    let Some(t) = w.active_tab() else { return };
    let site = short_host(&t.url).to_string();
    if !t.url.starts_with("http") {
        return;
    }
    let on = settings.shields && !settings.unshielded_sites.contains(&site);
    let detail = match (on, t.shared.blocked.get()) {
        (false, _) => "Ads and trackers are allowed here".to_string(),
        (true, 0) => "Nothing to block on this page".to_string(),
        (true, 1) => "1 ad or tracker blocked on this page".to_string(),
        (true, n) => format!("{n} ads and trackers blocked on this page"),
    };
    let mut rows = vec![Row::Head { title: site, detail }, Row::Line];
    if settings.shields {
        rows.push(Row::Toggle { glyph: glyph::SHIELD, label: "Shield for this site".into(), on, cmd: Cmd::ToggleShield });
        rows.push(Row::Line);
    }
    rows.push(item(glyph::SETTINGS, "Shield Settings", Cmd::Settings));
    let right = if l.shield.w > 0.0 { l.shield.right() } else { l.card.right() - 8.0 };
    open_menu(app, owner, right - 288.0, l.bar.bottom() + 2.0, 288.0, rows);
}

// ---- Usage -------------------------------------------------------------------------------------

pub fn open_usage(app: &mut App, owner: HWND, panel: usage::Panel) {
    let settings = app.settings.clone();
    let Some(l) = app.win(owner).map(|w| w.layout(&settings)) else { return };
    let top = l.bar.bottom() + 2.0;
    let right = if l.usage.w > 0.0 { l.usage.right() } else { l.card.right() - 8.0 };
    let r = Rect::new((right - usage::WIDTH).max(4.0), top, usage::WIDTH, usage_height(&panel, l.size.h - top));
    let Some((hwnd, theme)) = create(app, owner, r) else { return };
    unsafe {
        let _ = SetWindowTextW(hwnd, &h(&panel.spoken()));
        app.popup = Some(Popup { hwnd, owner, theme, kind: Kind::Usage(panel), selected: None, dot: 0, scroll: 0.0, size: (r.w, r.h) });
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetFocus(Some(hwnd));
    }
}

fn usage_height(panel: &usage::Panel, room: f32) -> f32 {
    panel.height().min((room - 10.0).max(240.0))
}

pub fn usage_is_open(app: &App) -> bool {
    matches!(app.popup.as_ref().map(|p| &p.kind), Some(Kind::Usage(_)))
}

/// Lends out the open panel's contents; [`put_usage`] brings new ones back.
pub fn take_usage(app: &mut App) -> Option<usage::Panel> {
    match &mut app.popup.as_mut()?.kind {
        Kind::Usage(p) => Some(std::mem::take(p)),
        _ => None,
    }
}

pub fn put_usage(app: &mut App, mut panel: usage::Panel) {
    let settings = app.settings.clone();
    let Some(owner) = app.popup.as_ref().map(|p| p.owner) else { return };
    let room = app.win(owner).map_or(600.0, |w| {
        let l = w.layout(&settings);
        l.size.h - l.bar.bottom() - 2.0
    });
    let height = usage_height(&panel, room);
    panel.scroll = panel.scroll.clamp(0.0, panel.height() - height);
    let Some(p) = &mut app.popup else { return };
    unsafe {
        let _ = SetWindowTextW(p.hwnd, &h(&panel.spoken()));
        if p.size.1 != height {
            p.size.1 = height;
            let px = Rect::new(0.0, 0.0, p.size.0, height).to_px(GetDpiForWindow(p.owner).max(96));
            let _ = SetWindowPos(p.hwnd, None, 0, 0, px.right, px.bottom, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
    p.selected = p.selected.filter(|&i| i < panel.len());
    p.kind = Kind::Usage(panel);
    window::repaint(p.hwnd);
}

// ---- Painting ------------------------------------------------------------------------------------

/// The `i`th colour in a row of them.
fn swatch(row: Rect, i: usize) -> Rect {
    Rect::new(row.x + 10.0 + i as f32 * 29.0, row.y + 9.0, 20.0, 20.0)
}

fn paint(p: &Popup, c: &Canvas) {
    let t = p.theme;
    let (width, height) = p.size;
    c.fill(Rect::new(0.0, 0.0, width, height), t.card);
    match &p.kind {
        Kind::Palette { list, naming, field, icon, initial, typed, .. } => {
            // Whose address it is, or what Enter would open.
            let lead = Rect::new(field.icon, field.h / 2.0 - 8.0, 16.0, 16.0);
            let (bmp, sign) = match p.selected.and_then(|i| list.get(i)) {
                _ if naming.is_some() => (&None, glyph::EDIT),
                Some(s) => (&s.icon, s.glyph),
                None if typed == initial && !initial.is_empty() => (icon, site_glyph(initial)),
                None => (&None, glyph::SEARCH),
            };
            match bmp {
                Some(bmp) => c.image(bmp, lead, 1.0),
                None => c.icon(sign, lead, t.dim),
            }
            if !list.is_empty() {
                c.fill(Rect::new(field.icon, field.h, width - 2.0 * field.icon, 1.0), t.line);
            }
            for (i, s) in list.iter().enumerate() {
                let r = Rect::new(6.0, field.h + 7.0 + i as f32 * field.row, width - 12.0, field.row);
                if p.selected == Some(i) {
                    c.round(r, 8.0, t.hover);
                }
                let icon = Rect::new(field.icon, r.y + r.h / 2.0 - 8.0, 16.0, 16.0);
                match &s.icon {
                    Some(bmp) => c.image(bmp, icon, 1.0),
                    None => c.icon(s.glyph, icon, t.dim),
                }
                let hint_w = if s.hint.is_empty() { 0.0 } else { c.measure(s.hint, Font::Small) + 24.0 };
                let end = r.right() - 12.0 - hint_w;
                let mut x = field.text;
                let room = end - x - if s.detail.is_empty() { 0.0 } else { (c.measure(&s.detail, Font::Body) + 14.0).min(200.0) };
                x += c.text(&s.title, Rect::new(x, r.y, room, r.h), Font::Body, t.text, Align::Left) + 10.0;
                c.text(&s.detail, Rect::new(x, r.y, end - x, r.h), Font::Body, t.dim, Align::Left);
                c.text(s.hint, Rect::new(end, r.y, hint_w, r.h), Font::Small, t.dim, Align::Right);
            }
        }
        Kind::Usage(panel) => panel.paint(c, t, height, p.selected),
        Kind::Menu { rows } => {
            let mut y = MENU_PAD - p.scroll;
            for (i, row) in rows.iter().enumerate() {
                let r = Rect::new(6.0, y, width - 12.0, row.height());
                y += r.h;
                if r.bottom() < 0.0 || r.y > height {
                    continue;
                }
                if p.selected == Some(i) && row.cmd().is_some() {
                    c.round(r, 7.0, t.hover);
                }
                match row {
                    Row::Item { glyph, label, keys, .. } => {
                        c.icon(glyph, Rect::new(r.x + 8.0, r.y, 20.0, r.h), t.dim);
                        c.text(label, Rect::new(r.x + 38.0, r.y, r.w - 48.0, r.h), Font::Body, t.text, Align::Left);
                        c.text(keys, Rect::new(r.x, r.y, r.w - 10.0, r.h), Font::Small, t.dim, Align::Right);
                    }
                    Row::Toggle { glyph, label, on, .. } => {
                        c.icon(glyph, Rect::new(r.x + 8.0, r.y, 20.0, r.h), t.dim);
                        c.text(label, Rect::new(r.x + 38.0, r.y, r.w - 92.0, r.h), Font::Body, t.text, Align::Left);
                        let track = Rect::new(r.right() - 48.0, r.y + r.h / 2.0 - 11.0, 38.0, 22.0);
                        c.switch(track, *on, t.main.0, t.text.alpha(0.28));
                    }
                    Row::Text(text) => {
                        c.round(Rect::new(r.x + 13.0, r.y + 11.0, 4.0, 4.0), 2.0, t.dim);
                        c.text(text, Rect::new(r.x + 26.0, r.y, r.w - 34.0, r.h), Font::Body, t.text, Align::Left);
                    }
                    Row::Swatches { colors, selected, .. } => {
                        let on = p.selected == Some(i);
                        for (i, color) in colors.iter().enumerate() {
                            let dot = swatch(r, i);
                            if on && p.dot == i {
                                c.round(dot.inset(-4.0, -4.0), 14.0, t.text.alpha(0.3));
                            }
                            if *selected == Some(i) {
                                c.outline(dot.inset(-3.0, -3.0), 13.0, t.text.alpha(0.7));
                            }
                            c.round(dot, 10.0, *color);
                        }
                    }
                    Row::Head { title, detail } => {
                        c.text(title, Rect::new(r.x + 10.0, r.y + 5.0, r.w - 20.0, 28.0), Font::Title, t.text, Align::Left);
                        c.text(detail, Rect::new(r.x + 10.0, r.y + 33.0, r.w - 20.0, 18.0), Font::Small, t.dim, Align::Left);
                    }
                    Row::Line => c.fill(Rect::new(r.x + 10.0, r.y + 5.0, r.w - 20.0, 1.0), t.line),
                }
            }
            // There's more that way.
            for (more, at, sign) in [(p.scroll > 0.0, 0.0, glyph::UP), (y + MENU_PAD > height + 0.5, height - 20.0, glyph::DOWN)] {
                if more {
                    let r = Rect::new(0.0, at, width, 20.0);
                    c.fill(r, t.card);
                    c.icon_small(sign, r, t.dim);
                }
            }
        }
    }
}

// ---- Input -----------------------------------------------------------------------------------------

impl Popup {
    /// Where a menu's rows are, scrolled as they are.
    fn menu_rows(&self) -> Vec<(Rect, &Row)> {
        let Kind::Menu { rows } = &self.kind else { return vec![] };
        let mut y = MENU_PAD - self.scroll;
        rows.iter()
            .map(|row| {
                let r = Rect::new(6.0, y, self.size.0 - 12.0, row.height());
                y = r.bottom();
                (r, row)
            })
            .collect()
    }

    fn scroll_to(&mut self, at: f32) {
        let long = self.menu_rows().last().map_or(0.0, |r| r.0.bottom() + self.scroll + MENU_PAD);
        let at = at.clamp(0.0, (long - self.size.1).max(0.0));
        if at != self.scroll {
            self.scroll = at;
            window::repaint(self.hwnd);
        }
    }

    /// What a screen reader is told: each thing's name, state and place, and whether it's current.
    pub fn parts(&self) -> Vec<crate::access::Part> {
        use crate::access::{Kind as K, Part};
        let on = |i: usize| self.selected == Some(i);
        match &self.kind {
            Kind::Palette { list, field, .. } => list
                .iter()
                .enumerate()
                .map(|(i, s)| Part {
                    id: i as i32 + 1,
                    name: [s.title.as_str(), s.detail.as_str(), s.hint].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(", "),
                    kind: K::Choice,
                    rect: Rect::new(6.0, field.h + 7.0 + i as f32 * field.row, self.size.0 - 12.0, field.row),
                    current: on(i),
                    ..Default::default()
                })
                .collect(),
            Kind::Usage(panel) => vec![Part { id: 1, name: panel.spoken(), kind: K::Text, rect: Rect::new(0.0, 0.0, self.size.0, self.size.1), ..Default::default() }],
            Kind::Menu { .. } => self
                .menu_rows()
                .into_iter()
                .enumerate()
                .filter_map(|(i, (rect, row))| {
                    let part = Part { id: i as i32 + 1, rect, current: on(i), ..Default::default() };
                    Some(match row {
                        Row::Item { label, keys, .. } => Part { name: label.clone(), keys: keys.clone(), kind: K::Item, ..part },
                        Row::Toggle { label, on, .. } => Part { name: label.clone(), kind: K::Item, checked: Some(*on), ..part },
                        Row::Text(s) => Part { name: s.clone(), kind: K::Text, ..part },
                        Row::Head { title, detail } => Part { name: format!("{title}. {detail}"), kind: K::Text, ..part },
                        Row::Swatches { colors, .. } => Part { name: format!("Colour {} of {}, choose with left and right", self.dot + 1, colors.len()), kind: K::Item, ..part },
                        Row::Line => return None,
                    })
                })
                .collect(),
        }
    }

    fn row_at(&self, y: f32) -> Option<usize> {
        match &self.kind {
            Kind::Palette { list, field, .. } => {
                let i = ((y - field.h - 7.0) / field.row).floor();
                (i >= 0.0 && (i as usize) < list.len()).then_some(i as usize)
            }
            Kind::Usage(panel) => panel.line_at(y),
            Kind::Menu { .. } => self.menu_rows().iter().position(|(r, row)| y >= r.y && y < r.bottom() && row.cmd().is_some()),
        }
    }

    /// The command of the colour at a point, if there's one.
    fn swatch_at(&self, x: f32, y: f32) -> Option<Cmd> {
        self.menu_rows().into_iter().find_map(|(r, row)| {
            let Row::Swatches { colors, pick, .. } = row else { return None };
            (0..colors.len()).find(|&i| swatch(r, i).inset(-5.0, -8.0).contains(x, y)).map(|i| pick(i as u8))
        })
    }

    /// The colour the keyboard is on, if it's in a row of them.
    fn swatch_on(&self) -> Option<Cmd> {
        let Kind::Menu { rows } = &self.kind else { return None };
        match rows.get(self.selected?)? {
            Row::Swatches { pick, .. } => Some(pick(self.dot as u8)),
            _ => None,
        }
    }

    fn step_swatch(&mut self, right: bool) {
        let Kind::Menu { rows } = &self.kind else { return };
        if let Some(Row::Swatches { colors, .. }) = self.selected.and_then(|i| rows.get(i)) {
            let n = colors.len();
            self.dot = (self.dot + if right { 1 } else { n - 1 }) % n;
            window::repaint(self.hwnd);
            crate::access::focus(self.hwnd, self.selected);
        }
    }

    fn step(&mut self, down: bool) {
        let usable: Vec<usize> = match &self.kind {
            Kind::Palette { list, .. } => (0..list.len()).collect(),
            Kind::Usage(panel) => (0..panel.len()).collect(),
            Kind::Menu { rows } => (0..rows.len()).filter(|&i| rows[i].cmd().is_some() || matches!(rows[i], Row::Swatches { .. })).collect(),
        };
        if usable.is_empty() {
            return;
        }
        let at = self.selected.and_then(|s| usable.iter().position(|&i| i == s));
        let n = usable.len();
        self.selected = Some(usable[match (at, down) {
            (Some(i), true) => (i + 1) % n,
            (Some(i), false) => (i + n - 1) % n,
            (None, true) => 0,
            (None, false) => n - 1,
        }]);
        if let Some(r) = self.selected.and_then(|i| Some(self.menu_rows().get(i)?.0)) {
            // Clear of the arrows at both ends.
            let at = self.scroll;
            self.scroll_to(if r.y < 24.0 { at + r.y - 24.0 } else if r.bottom() > self.size.1 - 24.0 { at + r.bottom() - self.size.1 + 24.0 } else { at });
        }
        window::repaint(self.hwnd);
        crate::access::focus(self.hwnd, self.selected);
    }
}

fn on_key(vk: VIRTUAL_KEY) -> bool {
    let alt = unsafe { GetKeyState(VK_MENU.0 as i32) } < 0;
    let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
    match vk {
        VK_DOWN | VK_UP | VK_TAB => later(move || {
            app::try_with(|a| {
                if let Some(p) = &mut a.popup {
                    p.step(if vk == VK_TAB { !shift } else { vk == VK_DOWN });
                }
            });
        }),
        VK_LEFT | VK_RIGHT if app::try_with(|a| a.popup.as_ref().is_some_and(|p| p.swatch_on().is_some())) == Some(true) => {
            app::try_with(|a| {
                if let Some(p) = &mut a.popup {
                    p.step_swatch(vk == VK_RIGHT);
                }
            });
        }
        VK_RETURN => later(move || {
            app::try_with(|a| {
                if let Some((owner, cmd)) = a.popup.as_ref().and_then(|p| Some((p.owner, p.swatch_on()?))) {
                    a.close_popup();
                    return a.run(owner, cmd);
                }
                let i = a.popup.as_ref().and_then(|p| p.selected);
                choose(a, i, alt);
            });
        }),
        VK_ESCAPE => later(|| {
            app::try_with(|a| {
                let owner = a.popup.as_ref().map(|p| p.owner);
                let empty = matches!(a.popup.as_ref().map(|p| &p.kind), Some(Kind::Palette { edit, naming: None, .. }) if field::text(*edit).is_empty());
                a.close_popup();
                if let Some(owner) = owner {
                    if empty {
                        a.close_empty_tab(owner);
                    }
                    a.focus_page(owner);
                }
            });
        }),
        _ => return false,
    }
    true
}

unsafe extern "system" fn edit_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _: usize, _: usize) -> LRESULT {
    match msg {
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let vk = VIRTUAL_KEY(wp.0 as u16);
            if on_key(vk) {
                return LRESULT(0);
            }
            let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
            if ctrl && vk == VK_A {
                field::select_all(hwnd);
                return LRESULT(0);
            }
            // Browser shortcuts keep working while the palette is open.
            if let Some(cmd) = crate::keys::command(vk.0).filter(|c| !matches!(c, Cmd::Address | Cmd::Back | Cmd::Forward)) {
                later(move || {
                    app::try_with(|a| {
                        if let Some(owner) = a.popup.as_ref().map(|p| p.owner) {
                            a.close_popup();
                            a.run(owner, cmd);
                        }
                    });
                });
                return LRESULT(0);
            }
        }
        // Keys handled above would beep, and Ctrl+Backspace would type a control character.
        WM_CHAR if matches!(wp.0, 1 | 9 | 13 | 27) => return LRESULT(0),
        WM_CHAR if wp.0 == 127 => {
            field::delete_word(hwnd);
            return LRESULT(0);
        }
        _ => {}
    }
    DefSubclassProc(hwnd, msg, wp, lp)
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let y = || (lp.0 >> 16) as i16 as f32 * 96.0 / GetDpiForWindow(hwnd).max(96) as f32;
    let select = |i: Option<usize>| {
        app::try_with(|a| {
            if let Some(p) = a.popup.as_mut().filter(|p| p.hwnd == hwnd) {
                if p.selected != i && (i.is_some() || !matches!(p.kind, Kind::Palette { .. })) {
                    p.selected = i;
                    window::repaint(hwnd);
                }
            }
        });
    };
    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            app::try_with(|a| {
                if let Some(p) = a.popup.as_ref().filter(|p| p.hwnd == hwnd) {
                    let _ = a.gfx.paint(hdc, ps.rcPaint, GetDpiForWindow(hwnd).max(96), |c| paint(p, c));
                }
            });
            let _ = EndPaint(hwnd, &ps);
        }
        WM_CTLCOLOREDIT => return field::color(HDC(wp.0 as *mut _)),
        WM_GETOBJECT => {
            if let Some(r) = crate::access::provide(hwnd, wp, lp) {
                return r;
            }
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        WM_CLOSE => later(move || {
            app::try_with(|a| {
                if let Some(owner) = a.popup.as_ref().filter(|p| p.hwnd == hwnd).map(|p| p.owner) {
                    a.close_popup();
                    a.focus_page(owner);
                }
            });
        }),
        WM_COMMAND if (wp.0 >> 16) as u32 == EN_CHANGE => later(|| {
            app::try_with(on_typed);
        }),
        WM_MOUSEWHEEL => {
            app::try_with(|a| {
                let by = (wp.0 >> 16) as i16 as f32 / 120.0 * 63.0;
                if let Some(mut panel) = take_usage(a) {
                    panel.scroll -= by;
                    put_usage(a, panel);
                } else if let Some(p) = a.popup.as_mut().filter(|p| p.hwnd == hwnd) {
                    p.scroll_to(p.scroll - by);
                }
            });
        }
        WM_MOUSEMOVE => {
            let x = lp.0 as i16 as f32 * 96.0 / GetDpiForWindow(hwnd).max(96) as f32;
            app::try_with(|a| {
                if let Some(Popup { kind: Kind::Usage(panel), .. }) = &mut a.popup {
                    let over = panel.act_at(x, y()).map(|h| h.1);
                    if std::mem::replace(&mut panel.over, over) != over {
                        window::repaint(hwnd);
                    }
                }
            });
            let row = app::try_with(|a| a.popup.as_ref().filter(|p| p.hwnd == hwnd).and_then(|p| p.row_at(y()))).flatten();
            select(row);
            let _ = TrackMouseEvent(&mut TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 });
        }
        WM_MOUSELEAVE => select(None),
        WM_LBUTTONUP | WM_MBUTTONUP => {
            let at = y();
            let x = lp.0 as i16 as f32 * 96.0 / GetDpiForWindow(hwnd).max(96) as f32;
            later(move || {
                app::try_with(|a| {
                    if let Some((owner, cmd)) = a.popup.as_ref().filter(|p| p.hwnd == hwnd).and_then(|p| Some((p.owner, p.swatch_at(x, at)?))) {
                        a.close_popup();
                        return a.run(owner, cmd);
                    }
                    if let Some(Popup { kind: Kind::Usage(panel), owner, .. }) = &a.popup {
                        let (hit, owner) = (panel.act_at(x, at), *owner);
                        if let Some((i, act)) = hit {
                            usage::act(a, owner, i, act);
                        }
                        return;
                    }
                    let row = a.popup.as_ref().filter(|p| p.hwnd == hwnd).and_then(|p| p.row_at(at));
                    if row.is_some() {
                        choose(a, row, msg == WM_MBUTTONUP);
                    }
                });
            });
        }
        WM_KEYDOWN => {
            on_key(VIRTUAL_KEY(wp.0 as u16));
        }
        WM_ACTIVATE if wp.0 as u16 == 0 => later(move || {
            app::try_with(|a| {
                if a.popup.as_ref().is_some_and(|p| p.hwnd == hwnd) {
                    if usage_is_open(a) {
                        a.usage.closed_at = Some(std::time::Instant::now());
                    }
                    a.close_popup();
                }
            });
        }),
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}
