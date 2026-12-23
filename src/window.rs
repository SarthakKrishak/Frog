//! The browser window: layout, painting and input. The caption is drawn by Frog, while
//! Windows still provides resizing, snapping, shadows and rounded corners.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;

use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Controls::{HOVER_DEFAULT, WM_MOUSELEAVE};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::app::{self, App, ASSISTANTS, Cmd, GroupCmd, GroupId, Tab, TabCmd, TabId, Target};
use crate::dispatch::{after, cancel, later};
use crate::gfx::{paint_corner, Align, Canvas, Font, Rect};
use crate::peek::Peek;
use crate::popup;
use crate::store::{Group, SavedWindow, Settings};
use crate::theme::{rgb, Color, Theme, GROUPS};
use crate::util::{h, short_host};

pub const CLASS: PCWSTR = w!("FrogWindow");
const CORNER_CLASS: PCWSTR = w!("FrogCorner");

/// Gap between the page card and the window edge.
const GAP: f32 = 6.0;
const RADIUS: f32 = 10.0;
pub const BAR: f32 = 42.0;
/// Height of the tab strip when tabs are on top.
const STRIP: f32 = 44.0;
const TAB_H: f32 = 34.0;
const TILE_H: f32 = 42.0;
/// Title bar of each page in a split.
const HEAD: f32 = 34.0;
const CAPTION_W: f32 = 44.0;
const CHAT_W: f32 = 380.0;
/// Below this width a window has no room for the sidebar next to a page.
const NARROW: f32 = 640.0;

pub mod glyph {
    pub const BACK: &str = "\u{E72B}";
    pub const FORWARD: &str = "\u{E72A}";
    pub const RELOAD: &str = "\u{E72C}";
    pub const STOP: &str = "\u{E711}";
    pub const ADD: &str = "\u{E710}";
    pub const DOWN: &str = "\u{E70D}";
    pub const UP: &str = "\u{E70E}";
    pub const SHIELD: &str = "\u{EA18}";
    pub const SEARCH: &str = "\u{E721}";
    pub const SETTINGS: &str = "\u{E713}";
    pub const HISTORY: &str = "\u{E81C}";
    pub const DOWNLOAD: &str = "\u{E896}";
    pub const GLOBE: &str = "\u{E774}";
    pub const PIN: &str = "\u{E718}";
    pub const UNPIN: &str = "\u{E77A}";
    pub const USAGE: &str = "\u{E9D9}";
    pub const SCREEN: &str = "\u{E7F4}";
    pub const SOUND: &str = "\u{E767}";
    pub const MUTED: &str = "\u{E74F}";
    pub const MINIMIZE: &str = "\u{E921}";
    pub const MAXIMIZE: &str = "\u{E922}";
    pub const RESTORE: &str = "\u{E923}";
    pub const CLOSE: &str = "\u{E8BB}";
    pub const SIDEBAR: &str = "\u{E90C}";
    pub const WINDOW: &str = "\u{E78B}";
    pub const PRIVATE: &str = "\u{E727}";
    pub const SLEEP: &str = "\u{E708}";
    pub const COPY: &str = "\u{E8C8}";
    pub const WARNING: &str = "\u{E7BA}";
    pub const TAB: &str = "\u{E737}";
    pub const RIGHT: &str = "\u{E76C}";
    pub const MORE: &str = "\u{E712}";
    pub const PUZZLE: &str = "\u{EA86}";
    pub const STAR: &str = "\u{E734}";
    pub const STAR_FULL: &str = "\u{E735}";
    pub const NOTE: &str = "\u{E70B}";
    pub const CHAT: &str = "\u{E8BD}";
    pub const PLAY: &str = "\u{E768}";
    pub const PAUSE: &str = "\u{E769}";
    pub const POP_OUT: &str = "\u{E8A7}";
    pub const EXPAND: &str = "\u{E740}";
    pub const PRINT: &str = "\u{E749}";
    pub const CODE: &str = "\u{E943}";
    pub const ZOOM_IN: &str = "\u{E8A3}";
    pub const ZOOM_OUT: &str = "\u{E71F}";
    pub const GROUP: &str = "\u{F168}";
    pub const PERSON: &str = "\u{E77B}";
    pub const MIC: &str = "\u{E720}";
    pub const CHECK: &str = "\u{E73E}";
    pub const EDIT: &str = "\u{E70F}";
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Hit {
    #[default]
    None,
    Drag,
    Tab(TabId),
    TabClose(TabId),
    TabSound(TabId),
    Group(GroupId),
    GroupAdd(GroupId),
    NewTab,
    Profile,
    Menu,
    Sidebar,
    SidebarEdge,
    Back,
    Forward,
    Reload,
    Address,
    Shield,
    Extensions,
    Split,
    /// "Add to Frog" on a Web Store page.
    GetExtension,
    /// The page tried to open windows by itself.
    Popups,
    Usage,
    Ask,
    Minimize,
    Maximize,
    Close,
    /// The title bar of a page in a split.
    Head(TabId),
    HeadClose(TabId),
    SplitEdge,
    StartBox,
    Site(usize),
    Assistant(usize),
    Retry,
}

pub struct Browser {
    pub hwnd: HWND,
    pub private: bool,
    /// Tabs of every profile. Only those of `profile` are listed.
    pub tabs: Vec<Tab>,
    pub active: Option<TabId>,
    pub profile: String,
    pub last_active: HashMap<String, TabId>,
    pub groups: Vec<Group>,
    /// A link being previewed over the page.
    pub peek: Option<Peek>,
    /// The assistant's page beside the others. It stays a while after it's closed.
    pub panel: Option<Tab>,
    pub chat_open: bool,
    /// The keyboard is in the assistant's panel.
    pub in_chat: bool,
    pub minimized: bool,
    /// The user knows what closing it loses, or nothing is.
    pub closing: bool,
    /// The sidebar was asked for although the window is too narrow to have it all the time.
    pub sidebar_anyway: bool,
    /// Where it was when it closed.
    pub placement: Option<(Option<[i32; 4]>, bool)>,
    pub fullscreen: Option<WINDOWPLACEMENT>,
    pub theme: Theme,
    pub scroll_to_active: bool,
    /// How much of the width the first of two panes gets.
    split_at: f32,
    scroll: f32,
    hover: Hit,
    pressed: Hit,
    dragging: bool,
    /// The dragged tab is over the page, where letting go shows both side by side.
    over_page: bool,
    /// The tab that was active before the press, to split with.
    before_press: Option<TabId>,
    press_at: (f32, f32),
    tracking: bool,
    corners: Vec<HWND>,
    /// How much of the toolbar the address takes, as last painted.
    address_w: Cell<f32>,
}

/// One page of a split: the whole card, its title bar and where the page goes.
#[derive(Clone, Copy)]
pub struct PaneRect {
    pub id: TabId,
    pub card: Rect,
    pub head: Rect,
    pub page: Rect,
}

pub struct Layout {
    pub dpi: u32,
    pub size: Rect,
    pub sidebar: Rect,
    pub strip: Rect,
    pub card: Rect,
    pub bar: Rect,
    /// Where pages go, before it's divided between them.
    pub page: Rect,
    pub panes: Vec<PaneRect>,
    tiles: Vec<(TabId, Rect)>,
    /// Visible part of the scrolling tab list.
    list: Rect,
    tabs: Vec<(TabId, Rect)>,
    /// Each group's whole block and its name.
    groups: Vec<(GroupId, Rect, Rect)>,
    new_tab: Rect,
    /// Length of the whole list along its scrolling direction.
    list_len: f32,
    pub profile: Rect,
    pub menu: Rect,
    toggle: Rect,
    back: Rect,
    forward: Rect,
    reload: Rect,
    pub address: Rect,
    pub shield: Rect,
    pub popups: Rect,
    pub extensions: Rect,
    pub split: Rect,
    get_extension: Rect,
    pub usage: Rect,
    ask: Rect,
    /// The assistant's panel, right of the pages.
    chat: Rect,
    caption: [Rect; 3],
    pub start_box: Rect,
    sites: Vec<Rect>,
    assistants: Vec<Rect>,
}

impl Browser {
    pub fn new(hwnd: HWND, private: bool, theme: Theme) -> Self {
        Self {
            hwnd,
            private,
            tabs: Vec::new(),
            active: None,
            profile: String::new(),
            last_active: HashMap::new(),
            groups: Vec::new(),
            peek: None,
            panel: None,
            chat_open: false,
            in_chat: false,
            minimized: false,
            closing: false,
            sidebar_anyway: false,
            placement: None,
            fullscreen: None,
            theme,
            scroll_to_active: false,
            split_at: 0.5,
            scroll: 0.0,
            hover: Hit::None,
            pressed: Hit::None,
            dragging: false,
            over_page: false,
            before_press: None,
            press_at: (0.0, 0.0),
            tracking: false,
            corners: Vec::new(),
            address_w: Cell::new(200.0),
        }
    }

    /// 1 with the mouse over `hit`, 2 while it's pressed.
    fn look(&self, hit: Hit) -> u8 {
        if self.hover != hit { 0 } else if self.pressed == hit { 2 } else { 1 }
    }

    pub fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
        dress(self.hwnd, theme);
        if let Some(p) = &mut self.peek {
            p.theme = theme;
            repaint(p.hwnd);
        }
    }

    /// Small windows that round off the corners of pages, made as they're needed.
    fn corner(&mut self, i: usize) -> HWND {
        while self.corners.len() <= i {
            let c = unsafe {
                CreateWindowExW(
                    WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOPARENTNOTIFY,
                    CORNER_CLASS,
                    w!(""),
                    WS_CHILD,
                    0, 0, 1, 1,
                    Some(self.hwnd),
                    None,
                    None,
                    None,
                )
            };
            self.corners.push(c.unwrap_or_default());
        }
        self.corners[i]
    }

    pub fn raise_corners(&self) {
        for &c in &self.corners {
            unsafe {
                let _ = SetWindowPos(c, Some(HWND_TOP), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
    }

    pub fn active_tab(&self) -> Option<&Tab> {
        self.tabs.iter().find(|t| Some(t.id) == self.active)
    }

    /// The tabs of the current profile.
    pub fn visible(&self) -> impl Iterator<Item = &Tab> {
        self.tabs.iter().filter(|t| t.profile == self.profile)
    }

    /// The tabs whose pages share the window right now: the active one and those beside it.
    pub fn panes(&self) -> Vec<&Tab> {
        let split = self.active_tab().map_or(0, |t| t.split);
        self.tabs.iter().filter(|t| Some(t.id) == self.active || (split != 0 && t.split == split)).collect()
    }

    /// Every tab with its page on screen.
    pub fn shown(&self) -> Vec<TabId> {
        self.panes().iter().map(|t| t.id).chain(self.peek.as_ref().map(|p| p.tab.id)).chain(self.panel.as_ref().filter(|_| self.chat_open).map(|p| p.id)).collect()
    }

    pub fn group_of(&self, id: TabId) -> Option<GroupId> {
        self.tabs.iter().find(|t| t.id == id).map(|t| t.group).filter(|&g| g != 0)
    }

    /// Restores the order everything relies on: pinned tabs first, then groups and splits
    /// each in one piece. Drops groups and splits that have emptied.
    pub fn tidy(&mut self) {
        let ids: Vec<GroupId> = self.groups.iter().map(|g| g.id).collect();
        for t in &mut self.tabs {
            if t.pinned {
                (t.group, t.split) = (0, 0);
            } else if !ids.contains(&t.group) {
                t.group = 0;
            }
        }
        // A split belongs to one group and has at least two pages.
        let splits: Vec<(u32, GroupId)> = self.tabs.iter().filter(|t| t.split != 0).map(|t| (t.split, t.group)).collect();
        for t in self.tabs.iter_mut().filter(|t| t.split != 0) {
            if splits.iter().filter(|s| s.0 == t.split).count() < 2 {
                t.split = 0;
            } else if let Some(s) = splits.iter().find(|s| s.0 == t.split) {
                t.group = s.1;
            }
        }
        let key = |t: &Tab, i: usize, tabs: &[Tab]| {
            let first = |f: &dyn Fn(&Tab) -> bool| tabs.iter().position(f).unwrap_or(i);
            let split = if t.split != 0 { first(&|o| o.split == t.split) } else { i };
            let group = if t.group != 0 { first(&|o| o.group == t.group) } else { split };
            (!t.pinned, group, split, i)
        };
        let mut order: Vec<_> = self.tabs.iter().enumerate().map(|(i, t)| (key(t, i, &self.tabs), i)).collect();
        order.sort();
        let mut old: Vec<Option<Tab>> = std::mem::take(&mut self.tabs).into_iter().map(Some).collect();
        self.tabs = order.into_iter().filter_map(|(_, i)| old[i].take()).collect();
        let tabs = &self.tabs;
        self.groups.retain(|g| tabs.iter().any(|t| t.group == g.id));
    }

    /// What the list shows below the pinned tabs, in order.
    fn rows(&self) -> Vec<Row<'_>> {
        let mut rows = Vec::new();
        let (mut group, mut split) = (0, 0);
        for t in self.visible().filter(|t| !t.pinned) {
            if t.group != group {
                group = t.group;
                rows.extend(self.groups.iter().find(|g| g.id == group).map(Row::Group));
            }
            let folded = self.groups.iter().any(|g| g.id == group && g.collapsed);
            if t.split != 0 && t.split == split {
                if let Some(Row::Tabs(_, tabs)) = rows.last_mut() {
                    tabs.push(t.id);
                }
                continue;
            }
            split = t.split;
            if !folded {
                rows.push(Row::Tabs(group, vec![t.id]));
            }
        }
        rows
    }

    pub fn is_narrow(&self) -> bool {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
            (rc.right as f32) * 96.0 / (GetDpiForWindow(self.hwnd).max(96) as f32) < NARROW
        }
    }

    pub fn layout(&self, s: &Settings) -> Layout {
        let dpi = unsafe { GetDpiForWindow(self.hwnd) }.max(96);
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let k = 96.0 / dpi as f32;
        let maximized = unsafe { IsZoomed(self.hwnd) }.as_bool();
        self.layout_in(s, Rect::new(0.0, 0.0, rc.right as f32 * k, rc.bottom as f32 * k), dpi, maximized)
    }

    fn layout_in(&self, s: &Settings, size: Rect, dpi: u32, maximized: bool) -> Layout {
        let zero = Rect::default();
        let mut l = Layout {
            dpi, size, sidebar: zero, strip: zero, card: size, bar: zero, page: size, panes: vec![], tiles: vec![], list: zero,
            tabs: vec![], groups: vec![], new_tab: zero, list_len: 0.0, profile: zero, menu: zero, toggle: zero, back: zero, forward: zero,
            reload: zero, address: zero, shield: zero, popups: zero, extensions: zero, split: zero, get_extension: zero, usage: zero, ask: zero, chat: zero, caption: [zero; 3],
            start_box: zero, sites: vec![], assistants: vec![],
        };
        if self.fullscreen.is_some() {
            l.panes = self.active.map(|id| PaneRect { id, card: size, head: zero, page: size }).into_iter().collect();
            return l;
        }
        // Maximized, the card touches the screen edge so the close button is easy to hit.
        let gap = if maximized { 0.0 } else { GAP };
        let top = s.tabs_on_top;
        let open = !top && if size.w < NARROW { self.sidebar_anyway } else { s.sidebar_open };
        let side = if open { s.sidebar_width.min(if size.w < NARROW { 200.0 } else { size.w * 0.5 }) } else { gap };
        let above = if top { STRIP } else { gap };
        l.card = Rect::new(side, above, (size.w - side - gap).max(0.0), (size.h - above - gap).max(0.0));
        l.bar = Rect::new(l.card.x, l.card.y, l.card.w, BAR);
        l.page = Rect::new(l.card.x, l.card.y + BAR, l.card.w, (l.card.h - BAR).max(0.0));
        let name_w = |s: &str, max: f32| NAMES.with_borrow(|n| n.get(s).copied()).unwrap_or(7.4 * s.chars().count() as f32).min(max);

        // Window buttons sit in whichever row is topmost.
        let row = if top { Rect::new(0.0, 0.0, size.w, STRIP - 4.0) } else { l.bar };
        let mut r = row.right();
        for c in l.caption.iter_mut().rev() {
            r -= CAPTION_W;
            *c = Rect::new(r, row.y, CAPTION_W, if top { STRIP - 6.0 } else { BAR });
        }
        let profile_name = if self.private { "Private" } else { s.profiles.iter().find(|p| p.id == self.profile).map_or("", |p| p.name.as_str()) };

        if open {
            l.sidebar = Rect::new(0.0, 0.0, side, size.h);
            l.toggle = Rect::new(side - 8.0 - 28.0, gap + 7.0, 28.0, 28.0);
            l.menu = Rect::new(l.toggle.x - 28.0, l.toggle.y, 28.0, 28.0);
            l.profile = Rect::new(8.0, l.toggle.y - 1.0, (54.0 + name_w(profile_name, 200.0)).min(l.menu.x - 12.0), 30.0);
            let mut y = gap + BAR + 4.0;
            let inner = side - 16.0;
            let pinned: Vec<&Tab> = self.visible().filter(|t| t.pinned).collect();
            if !pinned.is_empty() {
                let cols = (((inner + 6.0) / 66.0).floor().max(1.0) as usize).min(pinned.len().max(3));
                let w = (inner - 6.0 * (cols - 1) as f32) / cols as f32;
                for (i, t) in pinned.iter().enumerate() {
                    let (row, col) = (i / cols, i % cols);
                    l.tiles.push((t.id, Rect::new(8.0 + col as f32 * (w + 6.0), y + row as f32 * (TILE_H + 6.0), w, TILE_H)));
                }
                y += pinned.len().div_ceil(cols) as f32 * (TILE_H + 6.0) + 6.0;
            }
            l.list = Rect::new(0.0, y, side, (size.h - y - 8.0).max(0.0));
            let mut ty = y - self.scroll;
            let mut block: Option<(GroupId, f32, Rect)> = None;
            let mut close = |block: &mut Option<(GroupId, f32, Rect)>, ty: &mut f32| {
                if let Some((id, from, head)) = block.take() {
                    *ty += 2.0;
                    l.groups.push((id, Rect::new(8.0, from, inner, *ty - from), head));
                    *ty += 6.0;
                }
            };
            for row in self.rows() {
                match row {
                    Row::Group(g) => {
                        close(&mut block, &mut ty);
                        let head = Rect::new(8.0, ty, inner, TAB_H);
                        block = Some((g.id, ty, head));
                        ty += TAB_H;
                    }
                    Row::Tabs(group, ids) => {
                        if group == 0 {
                            close(&mut block, &mut ty);
                        }
                        let pad = if group != 0 { 4.0 } else { 0.0 };
                        let w = (inner - 2.0 * pad) / ids.len() as f32;
                        for (i, id) in ids.into_iter().enumerate() {
                            l.tabs.push((id, Rect::new(8.0 + pad + i as f32 * w, ty, w, TAB_H)));
                        }
                        ty += TAB_H + 2.0;
                    }
                }
            }
            close(&mut block, &mut ty);
            l.new_tab = Rect::new(8.0, ty, inner, TAB_H);
            l.list_len = ty + TAB_H + self.scroll - y;
        } else if top {
            l.strip = row;
            // In a narrow window the tabs need the room more than the profile's name does.
            let name = if l.size.w < 620.0 { -18.0 } else { name_w(profile_name, 110.0) };
            l.profile = Rect::new(8.0, 7.0, 54.0 + name, 30.0);
            l.menu = Rect::new(l.profile.right() + 2.0, 8.0, 28.0, 28.0);
            let mut x = l.menu.right() + 8.0;
            let end = l.caption[0].x - 44.0;
            // Many pinned tabs move closer together, and leave room for one that isn't.
            let pinned = self.visible().filter(|t| t.pinned).count().max(1) as f32;
            let each = ((end - x - 70.0) / pinned).clamp(4.0, 34.0);
            for t in self.visible().filter(|t| t.pinned) {
                l.tiles.push((t.id, Rect::new(x, 7.0, each, 30.0)));
                x += each;
            }
            if !l.tiles.is_empty() {
                x += 10.0;
            }
            l.list = Rect::new(x, 0.0, (end - x).max(0.0), STRIP - 4.0);
            let rows = self.rows();
            let heads: f32 = rows.iter().map(|r| if let Row::Group(g) = r { 46.0 + name_w(group_name(g), 120.0) } else { 0.0 }).sum();
            let n = rows.iter().filter(|r| matches!(r, Row::Tabs(..))).count().max(1) as f32;
            let room = l.list.w - heads - 8.0 * self.groups.len() as f32 - 36.0;
            let w = (room / n - 2.0).clamp(46.0, 210.0);
            // With many tabs, the current one stays wide enough to read.
            let wide = w.max(150.0).min(l.list.w.max(46.0));
            let w = if w < wide { ((room - wide) / (n - 1.0).max(1.0) - 2.0).clamp(46.0, 210.0) } else { w };
            let mut tx = x - self.scroll;
            let mut block: Option<(GroupId, f32, Rect)> = None;
            let mut close = |block: &mut Option<(GroupId, f32, Rect)>, tx: &mut f32| {
                if let Some((id, from, head)) = block.take() {
                    l.groups.push((id, Rect::new(from, 6.0, *tx - from + 2.0, 32.0), head));
                    *tx += 8.0;
                }
            };
            for row in rows {
                match row {
                    Row::Group(g) => {
                        close(&mut block, &mut tx);
                        let head = Rect::new(tx, 6.0, 38.0 + name_w(group_name(g), 120.0), 32.0);
                        block = Some((g.id, tx, head));
                        tx = head.right();
                    }
                    Row::Tabs(group, ids) => {
                        if group == 0 {
                            close(&mut block, &mut tx);
                        }
                        let w = if self.active.is_some_and(|a| ids.contains(&a)) { wide } else { w };
                        let part = w / ids.len() as f32;
                        for (i, id) in ids.into_iter().enumerate() {
                            l.tabs.push((id, Rect::new(tx + i as f32 * part, 7.0, part, 30.0)));
                        }
                        tx += w + 2.0;
                    }
                }
            }
            close(&mut block, &mut tx);
            l.list_len = tx + self.scroll - x;
            l.new_tab = Rect::new(tx.min(end) + 2.0, 8.0, 28.0, 28.0);
        }

        // Toolbar, from both ends towards the address in the middle.
        let b = l.bar;
        let btn = |x: f32| Rect::new(x, b.y + 6.0, 30.0, 30.0);
        let mut x = b.x + 8.0;
        if !open && !top {
            l.toggle = btn(x);
            l.menu = btn(x + 30.0);
            x += 66.0;
        }
        let mut r = if top { b.right() - 8.0 } else { l.caption[0].x - 8.0 };
        let narrow = l.card.w < NARROW;
        let tab = self.active_tab().filter(|t| !t.is_blank());
        // Says what it's hearing while someone talks to it.
        let ask_w = if narrow { 32.0 } else { VOICE.with_borrow(|v| if v.is_empty() { 64.0 } else { (46.0 + 7.0 * v.chars().count() as f32).clamp(64.0, 250.0) }) };
        let shield_w = tab.map_or(0.0, |t| match t.shared.blocked.get() {
            0 => 32.0,
            n => 34.0 + 7.5 * count_label(n).len() as f32,
        });
        let popups_w = if tab.is_some_and(|t| !t.shared.popups.borrow().is_empty()) { 32.0 } else { 0.0 };
        let store_w = if tab.is_some_and(|t| crate::ext::store_id(&t.url).is_some()) { 104.0 } else { 0.0 };
        // How wide each is with the gap after it, in the order they go when there isn't room for all.
        const SPLIT: usize = 0;
        const EXT: usize = 1;
        const USAGE: usize = 2;
        const FORWARD: usize = 3;
        const ASK: usize = 4;
        const SHIELD: usize = 5;
        const RELOAD: usize = 6;
        const BACK: usize = 7;
        const POPUPS: usize = 8;
        const STORE: usize = 9;
        let gap_after = |w: f32, gap: f32| if w > 0.0 { w + gap } else { 0.0 };
        let mut wide = [
            if narrow { 0.0 } else { 30.0 },
            if narrow { 0.0 } else { 32.0 },
            if narrow { 38.0 } else { 86.0 },
            32.0,
            ask_w + 4.0,
            gap_after(shield_w, 4.0),
            32.0,
            32.0,
            gap_after(popups_w, 2.0),
            gap_after(store_w, 6.0),
        ];
        let room = r - x - 6.0 - if tab.is_some() { 110.0 } else { 0.0 };
        for i in 0..wide.len() {
            if wide.iter().sum::<f32>() <= room {
                break;
            }
            wide[i] = 0.0;
        }
        for (i, slot) in [(BACK, &mut l.back), (FORWARD, &mut l.forward), (RELOAD, &mut l.reload)] {
            if wide[i] > 0.0 {
                *slot = btn(x);
                x += 32.0;
            }
        }
        let left = x + 6.0;
        for (i, slot, gap) in [
            (USAGE, &mut l.usage, 6.0),
            (ASK, &mut l.ask, 4.0),
            (SPLIT, &mut l.split, 0.0),
            (EXT, &mut l.extensions, 2.0),
            (POPUPS, &mut l.popups, 2.0),
            (SHIELD, &mut l.shield, 4.0),
            (STORE, &mut l.get_extension, 6.0),
        ] {
            if wide[i] > 0.0 {
                let w = wide[i] - gap;
                *slot = Rect::new(r - w, b.y + 6.0, w, 30.0);
                r -= wide[i];
            }
        }
        if tab.is_some() {
            l.address = Rect::new(left, b.y + 6.0, (r - left).max(0.0), 30.0);
        }

        let panes = self.panes();
        let apart = panes.len() > 1;
        // Pages side by side are cards of their own, below a toolbar that's also one.
        if apart {
            l.page.y += GAP;
            l.page.h = (l.page.h - GAP).max(0.0);
        }
        if self.chat_open {
            // Half of the page at most, but in a small window enough for its buttons.
            let w = CHAT_W.min((l.page.w / 2.0).max((l.page.w * 0.68).min(300.0)).round());
            l.chat = Rect::new(l.page.right() - w, l.page.y, w, l.page.h);
            l.page.w -= w + if apart { GAP } else { 1.0 };
        }
        let area = l.page;
        let half = (area.h - GAP) / 2.0;
        for (i, t) in panes.iter().enumerate() {
            let card = match panes.len() {
                1 => area,
                2 => {
                    let w = ((area.w - GAP) * self.split_at).round();
                    if i == 0 { Rect { w, ..area } } else { Rect::new(area.x + w + GAP, area.y, area.w - w - GAP, area.h) }
                }
                3 => {
                    let w = (area.w - 2.0 * GAP) / 3.0;
                    Rect::new(area.x + i as f32 * (w + GAP), area.y, w, area.h)
                }
                _ => {
                    let w = (area.w - GAP) / 2.0;
                    Rect::new(area.x + (i % 2) as f32 * (w + GAP), area.y + (i / 2 % 2) as f32 * (half + GAP), w, half)
                }
            };
            let head = if apart { Rect { h: HEAD, ..card } } else { zero };
            // An outline in the accent colour marks the active one.
            let page = if apart { Rect::new(card.x + 1.5, card.y + HEAD, card.w - 3.0, (card.h - HEAD - 1.5).max(0.0)) } else { card };
            l.panes.push(PaneRect { id: t.id, card, head, page });
        }

        let start = l.panes.iter().find(|p| Some(p.id) == self.active).map_or(l.page, |p| p.page);
        let w = (start.w - 48.0).clamp(0.0, 620.0);
        l.start_box = Rect::new((start.x + (start.w - w) / 2.0).round(), (start.y + (start.h * 0.34).max(110.0)).round(), w, 56.0);
        if self.active_tab().is_some_and(|t| t.is_blank()) && !self.private {
            let cols = ((w + 12.0) / 90.0).floor().clamp(1.0, 8.0) as usize;
            let mut y = l.start_box.bottom() + 26.0;
            if s.ai_links && w > 200.0 {
                // Just their icons where there's no room for names.
                let n = ASSISTANTS.len() as f32;
                let each = if w >= n * 112.0 { ((w + 8.0) / n - 8.0).min(118.0) } else { 40.0 };
                let from = start.x + (start.w - n * (each + 8.0) + 8.0) / 2.0;
                l.assistants = (0..ASSISTANTS.len()).map(|i| Rect::new((from + i as f32 * (each + 8.0)).round(), y - 8.0, each, 36.0)).filter(|r| r.bottom() < start.bottom() - 30.0).collect();
                y += 48.0;
            }
            let n = SITES.with(|s| s.get());
            for i in 0..n {
                let (row, col) = (i / cols, i % cols);
                let in_row = (n - row * cols).min(cols) as f32;
                let x = start.x + start.w / 2.0 - in_row * 45.0 + col as f32 * 90.0;
                let r = Rect::new(x, y + row as f32 * 92.0, 90.0, 86.0);
                if r.bottom() < start.bottom() - 30.0 {
                    l.sites.push(r);
                }
            }
        }
        l
    }

    fn hit(&self, l: &Layout, x: f32, y: f32) -> Hit {
        let on = |r: &Rect| r.contains(x, y);
        // Caption buttons reach the window's top and right edges.
        for (r, hit) in l.caption.iter().zip([Hit::Minimize, Hit::Maximize, Hit::Close]) {
            if x >= r.x && y < r.bottom() && (x < r.right() || hit == Hit::Close) && r.w > 0.0 {
                return hit;
            }
        }
        for (r, hit) in [
            (&l.profile, Hit::Profile), (&l.toggle, Hit::Sidebar), (&l.menu, Hit::Menu), (&l.back, Hit::Back), (&l.forward, Hit::Forward),
            (&l.reload, Hit::Reload), (&l.usage, Hit::Usage), (&l.ask, Hit::Ask), (&l.shield, Hit::Shield), (&l.extensions, Hit::Extensions), (&l.split, Hit::Split),
            (&l.get_extension, Hit::GetExtension), (&l.popups, Hit::Popups),
        ] {
            if on(r) {
                return hit;
            }
        }
        if on(&l.address) {
            // Only the text itself opens the address bar; the rest of the strip drags the window.
            return if x < l.address.x + self.address_w.get() { Hit::Address } else { Hit::Drag };
        }
        if l.sidebar.w > 0.0 && (x - l.sidebar.right() + 2.0).abs() < 4.0 && y > BAR {
            return Hit::SidebarEdge;
        }
        if let Some((id, _)) = l.tiles.iter().find(|(_, r)| on(r)) {
            return Hit::Tab(*id);
        }
        if on(&l.new_tab) && (l.strip.w > 0.0 || on(&l.list)) {
            return Hit::NewTab;
        }
        if on(&l.list) {
            if let Some((id, r)) = l.tabs.iter().find(|(_, r)| on(r)) {
                // Tabs too narrow for buttons are only for picking.
                let active = Some(*id) == self.active;
                if x > r.right() - 28.0 && (r.w > 90.0 || (active && r.w > 60.0)) {
                    return Hit::TabClose(*id);
                }
                let sound = self.tabs.iter().any(|t| t.id == *id && (t.audible || t.muted));
                return if sound && r.w > 90.0 && x > r.right() - 52.0 { Hit::TabSound(*id) } else { Hit::Tab(*id) };
            }
            if let Some((id, _, head)) = l.groups.iter().find(|(_, _, head)| on(head)) {
                return if l.strip.w == 0.0 && x > head.right() - 56.0 && x < head.right() - 30.0 { Hit::GroupAdd(*id) } else { Hit::Group(*id) };
            }
        }
        if let [a, b] = l.panes[..] {
            if x >= a.card.right() && x < b.card.x && y > a.card.y {
                return Hit::SplitEdge;
            }
        }
        if on(&l.chat) {
            return Hit::None;
        }
        if let Some(p) = l.panes.iter().find(|p| on(&p.head)) {
            return if head_close(p.head).contains(x, y) { Hit::HeadClose(p.id) } else { Hit::Head(p.id) };
        }
        if on(&l.start_box) && self.active_tab().is_some_and(|t| t.is_blank()) {
            return Hit::StartBox;
        }
        if let Some(i) = l.sites.iter().position(on) {
            return Hit::Site(i);
        }
        if let Some(i) = l.assistants.iter().position(on) {
            return Hit::Assistant(i);
        }
        if let Some(p) = l.panes.iter().find(|p| on(&p.page)) {
            let crashed = self.tabs.iter().any(|t| t.id == p.id && t.crashed);
            return if Some(p.id) != self.active { Hit::Head(p.id) } else if crashed && retry_rect(p.page).contains(x, y) { Hit::Retry } else { Hit::None };
        }
        if on(&l.bar) || !on(&l.card) { Hit::Drag } else { Hit::None }
    }
}

impl Layout {
    /// What changes when the mouse is over `hit`. `None` if that isn't one place.
    fn lit(&self, hit: Hit) -> Option<Rect> {
        let tab = |id: TabId| self.tiles.iter().chain(&self.tabs).find(|t| t.0 == id).map(|t| t.1);
        Some(match hit {
            Hit::None | Hit::Drag | Hit::SidebarEdge | Hit::SplitEdge | Hit::Head(_) => Rect::default(),
            Hit::Tab(id) | Hit::TabClose(id) | Hit::TabSound(id) => tab(id)?,
            Hit::Group(id) | Hit::GroupAdd(id) => self.groups.iter().find(|g| g.0 == id)?.2,
            Hit::HeadClose(id) => self.panes.iter().find(|p| p.id == id)?.head,
            Hit::NewTab => self.new_tab,
            Hit::Profile => self.profile,
            Hit::Menu => self.menu,
            Hit::Sidebar => self.toggle,
            Hit::Site(i) => *self.sites.get(i)?,
            Hit::Assistant(i) => *self.assistants.get(i)?,
            Hit::StartBox => self.start_box,
            Hit::Minimize => self.caption[0],
            Hit::Maximize => self.caption[1],
            Hit::Close => self.caption[2],
            Hit::Retry => return None,
            _ => self.bar,
        })
    }

    /// Where a tab or group is listed.
    pub fn rect_of(&self, what: Hit) -> Option<Rect> {
        match what {
            Hit::Tab(id) => self.tiles.iter().chain(&self.tabs).find(|t| t.0 == id).map(|t| t.1),
            Hit::Group(id) => self.groups.iter().find(|g| g.0 == id).map(|g| g.2),
            Hit::Address => Some(self.address),
            Hit::Back => Some(self.back),
            Hit::Forward => Some(self.forward),
            Hit::Reload => Some(self.reload),
            Hit::Shield => Some(self.shield),
            Hit::Popups => Some(self.popups),
            Hit::Extensions => Some(self.extensions),
            Hit::Split => Some(self.split),
            Hit::GetExtension => Some(self.get_extension),
            Hit::Usage => Some(self.usage),
            Hit::Ask => Some(self.ask),
            Hit::NewTab | Hit::Profile | Hit::Menu | Hit::Sidebar | Hit::Minimize | Hit::Maximize | Hit::Close | Hit::StartBox | Hit::Site(_) | Hit::Assistant(_) => self.lit(what),
            _ => None,
        }
        .filter(|r| r.w > 0.0)
    }
}

enum Row<'a> {
    Group(&'a Group),
    /// A tab, or several side by side, with the group they're in.
    Tabs(GroupId, Vec<TabId>),
}

thread_local! {
    /// What the assistant's button says while someone talks to it.
    static VOICE: RefCell<String> = const { RefCell::new(String::new()) };
    /// How many sites the new tab page has, which the layout needs.
    pub static SITES: Cell<usize> = const { Cell::new(0) };
    /// What each corner window looks like: its size and colour.
    static CORNERS: RefCell<HashMap<isize, (i32, u32)>> = RefCell::default();
    /// How wide the names of profiles and groups are.
    static NAMES: RefCell<HashMap<String, f32>> = RefCell::default();
}

pub fn group_name(g: &Group) -> &str {
    if g.name.is_empty() { "Group" } else { &g.name }
}

fn retry_rect(page: Rect) -> Rect {
    Rect::new((page.x + page.w / 2.0 - 56.0).round(), (page.y + page.h * 0.42 + 52.0).round(), 112.0, 38.0)
}

fn hop_rect(page: Rect) -> Rect {
    let w = (page.w - 8.0).clamp(20.0, 150.0);
    Rect::new(page.x + (page.w - w) / 2.0, page.y + page.h * 0.42 - w * 0.43, w, w * 0.86)
}

fn head_close(h: Rect) -> Rect {
    Rect::new(h.right() - 32.0, h.y + 4.0, 26.0, 26.0)
}

pub fn count_label(n: u32) -> String {
    if n < 1000 { n.to_string() } else { format!("{}k", n / 1000) }
}

pub fn group_digits(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

// ---- Window management ---------------------------------------------------------------------

pub fn register() -> Result<()> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let icon = LoadIconW(Some(instance), PCWSTR(1 as *const u16)).unwrap_or_default();
        RegisterClassExW(&WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(proc),
            hInstance: instance,
            hIcon: icon,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: CLASS,
            ..Default::default()
        });
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(corner_proc), hInstance: instance, lpszClassName: CORNER_CLASS, ..Default::default() });
    }
    Ok(())
}

unsafe extern "system" fn corner_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    DefWindowProcW(hwnd, msg, wp, lp)
}

pub fn system_is_dark() -> bool {
    let (mut v, mut n) = (1u32, 4u32);
    unsafe {
        let _ = RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut v as *mut _ as *mut c_void),
            Some(&mut n),
        );
    }
    v == 0
}

fn dress(hwnd: HWND, t: Theme) {
    let dark: windows::core::BOOL = t.dark.into();
    let border = t.top.mix(rgb(0), 0.18).colorref();
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as _, 4);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &border as *const _ as _, 4);
    }
}

pub fn create(theme: Theme, saved: Option<&SavedWindow>, near: Option<HWND>) -> Result<HWND> {
    unsafe {
        let mut work = RECT::default();
        SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut work as *mut _ as *mut c_void), Default::default())?;
        let (sw, sh) = (work.right - work.left, work.bottom - work.top);
        let dpi = GetDpiForSystem() as i32;
        let (width, height) = ((1280 * dpi / 96).min(sw * 92 / 100), (840 * dpi / 96).min(sh * 92 / 100));
        let mut r = [work.left + (sw - width) / 2, work.top + (sh - height) / 2, 0, 0];
        if let Some(near) = near {
            let mut n = RECT::default();
            GetWindowRect(near, &mut n)?;
            (r[0], r[1]) = (n.left + 28, n.top + 28);
        }
        (r[2], r[3]) = (r[0] + width, r[1] + height);
        if let Some(b) = saved.and_then(|s| s.bounds) {
            // Ignore a position on a monitor that's no longer there.
            let title = RECT { left: b[0] + 40, top: b[1], right: b[2] - 40, bottom: b[1] + 40 };
            if b[2] - b[0] >= 320 && b[3] - b[1] >= 240 && !MonitorFromRect(&title, MONITOR_DEFAULTTONULL).is_invalid() {
                r = b;
            }
        }
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let hwnd = CreateWindowExW(
            Default::default(),
            CLASS,
            w!("Frog"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            r[0], r[1], r[2] - r[0], r[3] - r[1],
            None,
            None,
            Some(instance),
            None,
        )?;
        dress(hwnd, theme);
        // Apply our own frame metrics now that the window procedure is in place.
        SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE)?;
        Ok(hwnd)
    }
}

pub fn show(hwnd: HWND, maximized: bool) {
    unsafe {
        let _ = ShowWindow(hwnd, if maximized { SW_SHOWMAXIMIZED } else { SW_SHOWNORMAL });
        let _ = SetForegroundWindow(hwnd);
    }
}

pub fn bring_to_front(hwnd: HWND) {
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}

pub fn placement(hwnd: HWND) -> (Option<[i32; 4]>, bool) {
    let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    unsafe {
        if GetWindowPlacement(hwnd, &mut p).is_err() {
            return (None, false);
        }
    }
    let r = p.rcNormalPosition;
    let maximized = p.showCmd == SW_SHOWMAXIMIZED.0 as u32 || (p.showCmd == SW_SHOWMINIMIZED.0 as u32 && p.flags.contains(WPF_RESTORETOMAXIMIZED));
    (Some([r.left, r.top, r.right, r.bottom]), maximized)
}

pub fn enter_fullscreen(hwnd: HWND) -> WINDOWPLACEMENT {
    let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    unsafe {
        let _ = GetWindowPlacement(hwnd, &mut p);
        let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut m);
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        SetWindowLongPtrW(hwnd, GWL_STYLE, style & !(WS_OVERLAPPEDWINDOW.0 as isize));
        let r = m.rcMonitor;
        let _ = SetWindowPos(hwnd, Some(HWND_TOP), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_FRAMECHANGED | SWP_NOOWNERZORDER);
    }
    p
}

pub fn leave_fullscreen(hwnd: HWND, p: WINDOWPLACEMENT) {
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        SetWindowLongPtrW(hwnd, GWL_STYLE, style | WS_OVERLAPPEDWINDOW.0 as isize);
        let _ = SetWindowPlacement(hwnd, &p);
        let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER);
    }
}

pub fn request_close(hwnd: HWND) {
    unsafe {
        let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

thread_local! {
    /// The user is dragging a window or its edge.
    static MOVING: Cell<bool> = const { Cell::new(false) };
    /// Something else is moving it, such as the keyboard, and the page will hear about it in a moment.
    static SETTLING: Cell<bool> = const { Cell::new(false) };
}

pub fn is_moving() -> bool {
    MOVING.get()
}

pub fn repaint(hwnd: HWND) {
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

pub fn repaint_toolbar(app: &mut App, hwnd: HWND) {
    let settings = app.settings.clone();
    if let Some(w) = app.win(hwnd) {
        let l = w.layout(&settings);
        unsafe {
            let _ = InvalidateRect(Some(hwnd), Some(&l.bar.to_px(l.dpi)), false);
        }
    }
}

pub fn update_title(app: &mut App, hwnd: HWND) {
    let Some(title) = app.win(hwnd).and_then(|w| {
        let label = w.active_tab()?.label().to_string();
        Some(if w.private { format!("{label} - Frog (Private)") } else { format!("{label} - Frog") })
    }) else { return };
    unsafe {
        let _ = SetWindowTextW(hwnd, &h(&title));
    }
}

/// Redraws only the hopping frogs.
pub fn repaint_hop(app: &mut App, hwnd: HWND) {
    let settings = app.settings.clone();
    let Some(w) = app.win(hwnd) else { return };
    let l = w.layout(&settings);
    for p in l.panes.iter().filter(|p| w.tabs.iter().any(|t| t.id == p.id && t.is_arriving())) {
        unsafe {
            let _ = InvalidateRect(Some(hwnd), Some(&hop_rect(p.page).to_px(l.dpi)), false);
        }
    }
}

/// The least scrolling that shows something `len` long at `at`, or its start where the whole
/// doesn't fit.
fn into_view(scroll: f32, at: f32, len: f32, view: f32, max: f32) -> f32 {
    let to = at.clamp(0.0, max);
    scroll.clamp((at + len - view).clamp(0.0, max).min(to), to)
}

/// Moves the pages to where the layout wants them.
pub fn relayout(app: &mut App, hwnd: HWND) {
    SITES.with(|s| s.set(app.sites.len()));
    measure_names(app);
    VOICE.set(if app.voice.is_listening() { "Listening…".into() } else { app.voice.heard.clone() });
    let settings = app.settings.clone();
    let Some(w) = app.win(hwnd) else { return };
    // Asked for in a narrow window. It's there by itself again when there's room.
    w.sidebar_anyway &= w.is_narrow();
    let mut l = w.layout(&settings);
    // Keep the scroll position in range, and the active tab in view when it changes.
    let across = l.strip.w > 0.0;
    let (view, start) = if across { (l.list.w, l.list.x) } else { (l.list.h, l.list.y) };
    let max = (l.list_len - view).max(0.0);
    let mut scroll = w.scroll.clamp(0.0, max);
    if std::mem::take(&mut w.scroll_to_active) {
        if let Some((_, r)) = l.tabs.iter().find(|(id, _)| Some(*id) == w.active) {
            let (at, len) = if across { (r.x, r.w) } else { (r.y, r.h) };
            let at = at - start + w.scroll;
            scroll = into_view(scroll, at, len, view, max);
        }
    }
    if scroll != w.scroll {
        w.scroll = scroll;
        l = w.layout(&settings);
    }
    for p in &l.panes {
        if let Some(web) = w.tabs.iter().find(|t| t.id == p.id).and_then(|t| t.web.as_ref()) {
            web.set_bounds(p.page.to_px(l.dpi));
        }
    }

    if let Some(web) = w.panel.as_ref().filter(|_| l.chat.w > 0.0).and_then(|p| p.web.as_ref()) {
        web.set_bounds(l.chat.to_px(l.dpi));
    }

    // Round off the bottom of every card that ends above the window's edge.
    let px = (RADIUS * l.dpi as f32 / 96.0).round() as i32;
    let mut cards = Vec::new();
    if w.fullscreen.is_none() && l.card.bottom() < l.size.h {
        if l.panes.len() > 1 {
            cards.extend(l.panes.iter().map(|p| p.card));
            cards.extend((l.chat.w > 0.0).then_some(l.chat));
        } else {
            cards.push(l.card);
        }
    }
    let used = cards.len() * 2;
    for (i, r) in cards.iter().enumerate() {
        let color = w.theme.frame(r.bottom() / l.size.h);
        let r = r.to_px(l.dpi);
        for right in [false, true] {
            let c = w.corner(i * 2 + right as usize);
            let x = if right { r.right - px } else { r.left };
            unsafe {
                // Already on top once it's up.
                let more = if IsWindowVisible(c).as_bool() { SWP_NOZORDER } else { SWP_SHOWWINDOW };
                let _ = SetWindowPos(c, Some(HWND_TOP), x, r.bottom - px, px, px, SWP_NOACTIVATE | more);
                // Each is a picture handed to Windows, and rarely changes.
                let look = (px, color.colorref().0);
                if CORNERS.with_borrow_mut(|k| k.insert(c.0 as isize, look)) != Some(look) {
                    let _ = paint_corner(c, px, right, color);
                }
            }
        }
    }
    for &c in w.corners.iter().skip(used) {
        unsafe {
            let _ = ShowWindow(c, SW_HIDE);
        }
    }
    keep_pond(app, hwnd, &l);
    crate::peek::place(app, hwnd);
    crate::update::place(app, hwnd);
    crate::access::changed(hwnd);
    repaint(hwnd);
}

/// Measures the names the layout leaves room for, once each.
fn measure_names(app: &App) {
    let private = std::iter::once("Private");
    let profiles = app.settings.profiles.iter().map(|p| p.name.as_str());
    let groups = app.windows.iter().flat_map(|w| w.groups.iter().map(group_name));
    NAMES.with_borrow_mut(|known| {
        if known.len() > 500 {
            known.clear();
        }
        for name in private.chain(profiles).chain(groups) {
            if !known.contains_key(name) {
                known.insert(name.to_string(), app.gfx.measure(name, Font::Strong).ceil() + 1.0);
            }
        }
    });
}

/// The picture behind the new tab page, already at the size it's shown.
pub struct Pond {
    picture: ID2D1Bitmap,
    size: (u32, u32),
    /// Theme, private and dark.
    look: (String, bool, bool, u8),
    timer: Option<usize>,
}

/// Has the pond ready while a window shows a new tab, and lets go of it when none does.
fn keep_pond(app: &mut App, hwnd: HWND, l: &Layout) {
    let blank = |w: &Browser| !w.minimized && w.panes().iter().any(|t| t.is_blank());
    if !app.windows.iter().any(blank) {
        // Kept a little while, as new tabs tend to come in a row and it takes time to make.
        if let Some(p) = app.pond.as_mut().filter(|p| p.timer.is_none()) {
            p.timer = Some(after(60_000, || {
                app::try_with(|a| {
                    if let Some(p) = &mut a.pond {
                        p.timer = None;
                    }
                    if !a.windows.iter().any(|w| !w.minimized && w.panes().iter().any(|t| t.is_blank())) {
                        a.pond = None;
                    }
                });
            }));
        }
        return;
    }
    let Some(w) = app.windows.iter().find(|w| w.hwnd == hwnd && blank(w)) else { return };
    let r = if l.panes.len() > 1 { l.panes.iter().find(|p| w.tabs.iter().any(|t| t.id == p.id && t.is_blank())).map_or(l.card, |p| p.page) } else { l.card }.to_px(l.dpi);
    let size = ((r.right - r.left).max(1) as u32, (r.bottom - r.top).max(1) as u32);
    let look = (app.profile_of(&w.profile).map(|p| p.theme.clone()).unwrap_or_default(), w.private, w.theme.dark, app.settings.intensity);
    if let Some(p) = &mut app.pond {
        if p.look == look && p.size == size {
            return;
        }
        // While the window is being resized the old one is stretched.
        if p.look == look {
            if let Some(t) = p.timer.take() {
                cancel(t);
            }
            p.timer = Some(after(150, move || {
                app::try_with(|a| {
                    if let Some(p) = &mut a.pond {
                        (p.timer, p.look.0) = (None, String::from("-"));
                        a.relayout(hwnd);
                    }
                });
            }));
            return;
        }
    }
    let light = if w.private { 0.62 } else if w.theme.dark { 0.7 } else { 1.0 };
    match app.gfx.photo(include_bytes!("../assets/pond.jpg"), size.0, size.1, Theme::pond(&look.0, look.1, look.3), light, if l.panes.len() > 1 { 0 } else { l.dpi }) {
        Ok(picture) => app.pond = Some(Pond { picture, size, look, timer: None }),
        Err(_) => app.pond = None,
    }
}

/// The colours of what's written on the pond.
fn on_pond(t: Theme) -> Theme {
    Theme { dim: rgb(0xFFFFFF).alpha(0.82), ..t.on(rgb(0x1B5234)) }
}

// ---- Painting --------------------------------------------------------------------------------

fn paint(app: &App, w: &Browser, c: &Canvas) {
    let l = w.layout(&app.settings);
    let t = w.theme;
    if w.fullscreen.is_some() {
        return c.fill(l.size, rgb(0));
    }
    c.fill_vertical(l.size, t.top, t.bottom);
    if l.sidebar.w > 0.0 {
        paint_sidebar(app, w, &l, c);
    } else if l.strip.w > 0.0 {
        paint_strip(app, w, &l, c);
    }

    let tab = w.active_tab();
    let apart = l.panes.len() > 1;
    // The page's own colour runs up into the toolbar.
    let pond = !apart && tab.is_some_and(|t| t.is_blank());
    let bar = match tab.and_then(|t| t.color) {
        _ if pond => on_pond(t),
        Some(color) if !apart && tab.is_some_and(|t| !t.is_blank() && t.arrived) => t.on(color),
        _ => t,
    };
    if apart {
        c.round(l.bar, RADIUS, t.card);
        for p in &l.panes {
            paint_pane(app, w, p, c);
        }
    } else if pond {
        // The water reaches up behind the toolbar.
        paint_pond(app, w, l.card, if l.card.bottom() < l.size.h || l.strip.w > 0.0 { RADIUS } else { 0.0 }, c);
        paint_start(app, w, l.page, &l, true, c);
    } else {
        if l.card.bottom() < l.size.h || l.strip.w > 0.0 {
            c.round(l.card, RADIUS, t.card);
            c.round(l.bar, RADIUS, bar.card);
            c.fill(Rect::new(l.bar.x, l.bar.y + RADIUS, l.bar.w, l.bar.h - RADIUS), bar.card);
        } else {
            c.fill(l.card, t.card);
            c.fill(l.bar, bar.card);
        }
        if let (Some(p), Some(tab)) = (l.panes.first(), tab) {
            paint_page(app, w, tab, p.page, &l, c);
        }
    }
    if l.chat.w > 0.0 {
        if apart {
            c.round(l.chat, RADIUS, t.card);
        } else {
            c.fill(Rect::new(l.chat.x - 1.0, l.chat.y, l.chat.w + 1.0, l.chat.h - if l.card.bottom() < l.size.h { RADIUS } else { 0.0 }), t.card);
            c.fill(Rect::new(l.chat.x - 1.0, l.chat.y, 1.0, l.chat.h), t.line);
        }
    }
    paint_toolbar(app, w, &l, bar, c);
}

fn paint_pond(app: &App, w: &Browser, r: Rect, radius: f32, c: &Canvas) {
    match &app.pond {
        Some(p) => c.photo(&p.picture, r, radius),
        None => c.round(r, radius, w.theme.on(rgb(0x1B5234)).card),
    }
}

/// What Frog draws where a page isn't there: a new tab, a crash, or the wait.
fn paint_page(app: &App, w: &Browser, tab: &Tab, page: Rect, l: &Layout, c: &Canvas) {
    let t = w.theme;
    if tab.is_blank() {
        paint_pond(app, w, page, 0.0, c);
        paint_start(app, w, page, l, w.active == Some(tab.id), c);
    } else if tab.crashed {
        let r = retry_rect(page);
        c.text("This page stopped working", Rect::new(page.x, r.y - 104.0, page.w, 48.0), if page.w > 480.0 { Font::Display } else { Font::Title }, t.text, Align::Center);
        c.text("Your other tabs are fine. Reloading usually fixes it.", Rect::new(page.x, r.y - 50.0, page.w, 24.0), Font::Body, t.dim, Align::Center);
        c.main_button(r, "Reload", Font::Strong, t.main, w.hover == Hit::Retry);
    } else if let Some(hop) = app.hop.as_ref().filter(|_| tab.is_arriving()) {
        c.frame(&hop.frames, 16, hop.frame, hop_rect(page));
    }
}

fn paint_pane(app: &App, w: &Browser, p: &PaneRect, c: &Canvas) {
    let Some(tab) = w.tabs.iter().find(|t| t.id == p.id) else { return };
    let t = w.theme;
    let active = w.active == Some(p.id);
    c.round(p.card, RADIUS, t.card);
    let bar = tab.color.filter(|_| tab.arrived && !tab.is_blank()).map_or(t, |color| t.on(color));
    c.round(p.head, RADIUS, bar.card);
    c.fill(Rect::new(p.head.x, p.head.y + RADIUS, p.head.w, p.head.h - RADIUS), bar.card);
    let l = w.layout(&app.settings);
    c.clip(p.page, || paint_page(app, w, tab, p.page, &l, c));
    tab_icon(c, tab, Rect::new(p.head.x + 11.0, p.head.y + 9.0, 16.0, 16.0), bar);
    let x = head_close(p.head);
    c.text(tab.label(), Rect::new(p.head.x + 35.0, p.head.y, x.x - p.head.x - 41.0, p.head.h), if active { Font::Strong } else { Font::Body }, if active { bar.text } else { bar.dim }, Align::Left);
    if w.hover == Hit::HeadClose(p.id) {
        c.round(x, 7.0, bar.hover);
    }
    c.icon_small(glyph::CLOSE, x, bar.dim);
    if active {
        c.outline(p.card, RADIUS, t.accent.alpha(0.75));
    }
}

fn paint_profile(app: &App, w: &Browser, l: &Layout, c: &Canvas) {
    let t = w.theme;
    let r = l.profile;
    if w.hover == Hit::Profile {
        c.round(r, 9.0, t.hover);
    }
    if let Some(logo) = &app.logo {
        c.image(logo, Rect::new(r.x + 5.0, r.y + 4.0, 22.0, 22.0), 1.0);
    }
    if r.w < 40.0 {
        return;
    }
    let name = if w.private { "Private" } else { app.profile_of(&w.profile).map_or("", |p| p.name.as_str()) };
    let used = c.text(name, Rect::new(r.x + 34.0, r.y, (r.w - 50.0).max(0.0), r.h), Font::Strong, t.text, Align::Left);
    if !w.private {
        c.icon_small(glyph::DOWN, Rect::new(r.x + 36.0 + used, r.y + 1.0, 14.0, r.h), t.dim);
    }
}

fn tile_base(t: Theme) -> Color {
    rgb(0xFFFFFF).alpha(if t.dark { 0.07 } else { 0.42 })
}

fn paint_sidebar(app: &App, w: &Browser, l: &Layout, c: &Canvas) {
    let t = w.theme;
    paint_profile(app, w, l, c);
    button(c, l.toggle, glyph::SIDEBAR, w.look(Hit::Sidebar), true, t);
    button(c, l.menu, glyph::MORE, w.look(Hit::Menu), true, t);

    let find = |id: TabId| w.tabs.iter().find(|t| t.id == id);
    for (id, r) in &l.tiles {
        let Some(tab) = find(*id) else { continue };
        let active = w.active == Some(*id);
        if active && !t.dark {
            c.lift(*r, 10.0, 0.5);
        }
        c.round(*r, 10.0, if active { t.tab } else { tile_base(t) });
        if w.hover == Hit::Tab(*id) && !active {
            c.round(*r, 10.0, t.hover);
        }
        if active {
            c.outline(*r, 10.0, t.accent.alpha(0.6));
        }
        tab_icon(c, tab, r.center(18.0, 18.0), t);
    }

    c.clip(l.list, || {
        for (id, block, head) in &l.groups {
            let Some(g) = w.groups.iter().find(|g| g.id == *id) else { continue };
            let color = GROUPS[g.color as usize % GROUPS.len()];
            c.round(*block, 10.0, tile_base(t));
            c.outline(*block, 10.0, color.alpha(if t.dark { 0.6 } else { 0.45 }));
            let hovered = matches!(w.hover, Hit::Group(i) | Hit::GroupAdd(i) if i == *id);
            c.round(Rect::new(head.x + 13.0, head.y + 12.0, 10.0, 10.0), 3.5, color);
            c.text(group_name(g), Rect::new(head.x + 33.0, head.y, head.w - 92.0, head.h), Font::Strong, t.text, Align::Left);
            if hovered {
                let add = Rect::new(head.right() - 56.0, head.y + 5.0, 24.0, 24.0);
                if w.hover == Hit::GroupAdd(*id) {
                    c.round(add, 6.0, t.hover);
                }
                c.icon_small(glyph::ADD, add, t.dim);
            }
            c.icon_small(if g.collapsed { glyph::RIGHT } else { glyph::DOWN }, Rect::new(head.right() - 30.0, head.y + 5.0, 24.0, 24.0), t.dim);
        }
        for (id, r) in &l.tabs {
            if r.bottom() < l.list.y || r.y > l.list.bottom() {
                continue;
            }
            if let Some(tab) = find(*id) {
                paint_tab(w, tab, *r, l, c);
            }
        }
        let r = l.new_tab;
        if w.hover == Hit::NewTab {
            c.round(r, 9.0, t.hover);
        }
        c.icon_small(glyph::ADD, Rect::new(r.x + 10.0, r.y + 9.0, 16.0, 16.0), t.dim);
        c.text("New Tab", Rect::new(r.x + 35.0, r.y, r.w - 40.0, r.h), Font::Body, t.dim, Align::Left);
    });
}

fn paint_strip(app: &App, w: &Browser, l: &Layout, c: &Canvas) {
    let t = w.theme;
    paint_profile(app, w, l, c);
    button(c, l.menu, glyph::MORE, w.look(Hit::Menu), true, t);
    if let (Some(a), Some(b)) = (l.tiles.first(), l.tiles.last()) {
        c.round(Rect::new(a.1.x, a.1.y, b.1.right() - a.1.x, a.1.h), 10.0, tile_base(t));
    }
    for (id, r) in &l.tiles {
        let Some(tab) = w.tabs.iter().find(|t| t.id == *id) else { continue };
        if w.active == Some(*id) {
            c.round(*r, 10.0, t.tab);
        } else if w.hover == Hit::Tab(*id) {
            c.round(*r, 10.0, t.hover);
        }
        tab_icon(c, tab, r.center(16.0, 16.0), t);
    }
    c.clip(Rect { x: l.list.x - 5.0, w: l.list.w + 10.0, h: STRIP, ..l.list }, || {
        for (id, block, head) in &l.groups {
            let Some(g) = w.groups.iter().find(|g| g.id == *id) else { continue };
            let color = GROUPS[g.color as usize % GROUPS.len()];
            c.round(*block, 10.0, tile_base(t));
            c.outline(*block, 10.0, color.alpha(if t.dark { 0.6 } else { 0.45 }));
            if w.hover == Hit::Group(*id) {
                c.round(*head, 10.0, t.hover);
            }
            c.round(Rect::new(head.x + 12.0, head.y + 11.0, 10.0, 10.0), 3.5, color);
            c.text(group_name(g), Rect::new(head.x + 29.0, head.y, head.w - 34.0, head.h), Font::Strong, t.text, Align::Left);
        }
        for (id, r) in &l.tabs {
            if let Some(tab) = w.tabs.iter().find(|t| t.id == *id) {
                paint_tab(w, tab, *r, l, c);
            }
        }
    });
    button(c, l.new_tab, glyph::ADD, w.look(Hit::NewTab), true, t);
}

fn paint_tab(w: &Browser, tab: &Tab, r: Rect, l: &Layout, c: &Canvas) {
    let t = w.theme;
    let active = w.active == Some(tab.id);
    let beside = !active && tab.split != 0 && w.active_tab().is_some_and(|a| a.split == tab.split);
    let hovered = matches!(w.hover, Hit::Tab(i) | Hit::TabClose(i) | Hit::TabSound(i) if i == tab.id);
    let dragged = w.dragging && w.pressed == Hit::Tab(tab.id);
    if active || beside {
        if active && !t.dark {
            c.lift(r, 9.0, 0.5);
        }
        c.round(r, 9.0, if active { t.tab } else { t.tab.alpha(t.tab.a * 0.5) });
    } else if hovered || dragged {
        c.round(r, 9.0, t.hover);
    } else if tab.split != 0 {
        c.round(r.inset(1.0, 1.0), 9.0, tile_base(t));
    }
    let roomy = r.w > 90.0;
    // Too little room for even a word: just the icon.
    let tiny = r.w < 76.0;
    let pad = if tiny { (r.w - 16.0) / 2.0 } else { 10.0 };
    tab_icon(c, tab, Rect::new(r.x + pad, r.y + r.h / 2.0 - 8.0, 16.0, 16.0), t);
    let mut right = r.right() - 9.0;
    if (hovered && roomy) || (active && !roomy && r.w > 60.0 && l.strip.w > 0.0) {
        let x = Rect::new(r.right() - 27.0, r.y + r.h / 2.0 - 11.0, 22.0, 22.0);
        if w.hover == Hit::TabClose(tab.id) {
            c.round(x, 6.0, t.hover);
        }
        c.icon_small(glyph::CLOSE, x, t.dim);
        right = x.x - 2.0;
    }
    if (tab.audible || tab.muted) && roomy {
        let s = Rect::new(r.right() - 52.0, r.y + r.h / 2.0 - 11.0, 22.0, 22.0);
        c.icon_small(if tab.muted { glyph::MUTED } else { glyph::SOUND }, s, t.dim);
        right = s.x - 2.0;
    }
    let quiet = tab.asleep || tab.is_unloaded();
    let label = if dragged && w.over_page { "Drop to show side by side" } else { tab.label() };
    if tiny {
        return;
    }
    let x = r.x + pad + 24.0;
    c.text(label, Rect::new(x, r.y, (right - x).max(0.0), r.h), Font::Body, if active || !quiet { t.text } else { t.dim }, Align::Left);
}

pub fn tab_icon(c: &Canvas, tab: &Tab, r: Rect, t: Theme) {
    if tab.loading || tab.starting {
        // Three still dots. A spinner would repaint 60 times a second to say the same thing.
        for i in 0..3 {
            c.round(Rect::new(r.x + r.w / 2.0 - 7.0 + i as f32 * 5.5, r.y + r.h / 2.0 - 1.5, 3.0, 3.0), 1.5, t.accent);
        }
        return;
    }
    let quiet = tab.asleep || tab.is_unloaded();
    match &tab.icon {
        Some(icon) => c.image(icon, r, if quiet { 0.5 } else { 1.0 }),
        None => c.icon(site_glyph(&tab.url), r, t.dim),
    }
}

pub fn site_glyph(url: &str) -> &'static str {
    let Some(page) = url.strip_prefix("frog://") else { return if url.is_empty() { glyph::TAB } else { glyph::GLOBE } };
    match page.split('/').next().unwrap_or_default() {
        "history" => glyph::HISTORY,
        "bookmarks" => glyph::STAR,
        "note" | "notes" => glyph::NOTE,
        "extensions" => glyph::PUZZLE,
        _ => glyph::SETTINGS,
    }
}

/// `look` is 1 under the mouse and 2 while pressed.
fn button(c: &Canvas, r: Rect, glyph: &str, look: u8, enabled: bool, t: Theme) {
    if look > 0 && enabled {
        c.round(r, 8.0, if look == 2 { t.text.alpha(0.2) } else { t.hover });
    }
    c.icon(glyph, r, if enabled { t.dim } else { t.text.alpha(0.24) });
}

fn paint_toolbar(app: &App, w: &Browser, l: &Layout, t: Theme, c: &Canvas) {
    let tab = w.active_tab();
    if l.sidebar.w == 0.0 && l.strip.w == 0.0 {
        button(c, l.toggle, glyph::SIDEBAR, w.look(Hit::Sidebar), true, t);
        button(c, l.menu, glyph::MORE, w.look(Hit::Menu), true, t);
    }
    let live = tab.is_some_and(|t| !t.is_blank());
    let loading = tab.is_some_and(|t| t.loading);
    for (r, sign, hit, on) in [
        (l.back, glyph::BACK, Hit::Back, tab.is_some_and(|t| t.can_back)),
        (l.forward, glyph::FORWARD, Hit::Forward, tab.is_some_and(|t| t.can_forward)),
        (l.reload, if loading { glyph::STOP } else { glyph::RELOAD }, Hit::Reload, live),
    ] {
        if r.w > 0.0 {
            button(c, r, sign, w.look(hit), on, t);
        }
    }

    if let Some(tab) = tab.filter(|_| live) {
        // "Group / site / Page title", with the site always strongest.
        if w.hover == Hit::Address {
            c.round(Rect { w: w.address_w.get(), ..l.address }, 8.0, t.hover);
        }
        let mut x = l.address.x + 11.0;
        let end = l.address.right() - 8.0;
        let put = |s: &str, font, color, x: &mut f32| {
            *x += c.text(s, Rect::new(*x, l.address.y, end - *x, l.address.h), font, color, Align::Left);
        };
        if let Some(g) = w.groups.iter().find(|g| g.id == tab.group) {
            c.round(Rect::new(x, l.address.y + 10.0, 10.0, 10.0), 3.5, GROUPS[g.color as usize % GROUPS.len()]);
            x += 16.0;
            put(group_name(g), Font::Body, t.dim, &mut x);
            put("  /  ", Font::Body, t.text.alpha(0.35), &mut x);
        }
        if tab.url.starts_with("http://") {
            c.icon(glyph::WARNING, Rect::new(x, l.address.y, 16.0, l.address.h), t.text);
            x += 22.0;
            // In a small window the site's name needs the room more than the words do.
            if l.address.w > 260.0 {
                put("Not secure   ", Font::Strong, t.text, &mut x);
            }
        }
        let site = if tab.url.starts_with("frog:") { "Frog" } else { short_host(&tab.url) };
        let title = if tab.title.is_empty() || tab.title == site { "" } else { tab.title.as_str() };
        put(if site.is_empty() { &tab.url } else { site }, Font::Strong, t.text, &mut x);
        if !title.is_empty() && !site.is_empty() {
            put("  /  ", Font::Body, t.text.alpha(0.35), &mut x);
            put(title, Font::Body, t.dim, &mut x);
        }
        w.address_w.set((x + 11.0 - l.address.x).max(160.0).min(l.address.w));

        let n = tab.shared.blocked.get();
        let on = tab.shared.shielded.get();
        if w.hover == Hit::Shield {
            c.round(l.shield, 8.0, t.hover);
        }
        let icon = Rect::new(l.shield.x + 1.0, l.shield.y, 30.0, 30.0);
        if l.shield.w > 0.0 {
            c.icon(glyph::SHIELD, icon, if on { t.dim } else { t.text.alpha(0.24) });
        }
        if n > 0 && l.shield.w > 0.0 {
            c.text(&count_label(n), Rect::new(icon.right() - 3.0, icon.y, l.shield.right() - icon.right(), 30.0), Font::Small, t.dim, Align::Left);
        }
        if l.get_extension.w > 0.0 {
            c.main_button(l.get_extension, if app.ext.busy { "Fetching…" } else { "Add to Frog" }, Font::Strong, t.main, w.hover == Hit::GetExtension);
        }
    }

    if l.split.w > 0.0 {
        button(c, l.extensions, glyph::PUZZLE, w.look(Hit::Extensions), true, t);
        if w.hover == Hit::Split {
            c.round(l.split, 8.0, t.hover);
        }
        let r = l.split.center(16.0, 13.0);
        c.outline(Rect::new(r.x, r.y, 7.5, r.h), 2.5, t.dim);
        c.outline(Rect::new(r.right() - 7.5, r.y, 7.5, r.h), 2.5, t.dim);
    }
    if l.popups.w > 0.0 {
        let (back, ink) = t.warning();
        c.round(l.popups, 8.0, if w.hover == Hit::Popups { ink.alpha(0.3) } else { back });
        c.icon(glyph::POP_OUT, l.popups, ink);
    }
    // Turns amber when something in Frog is working the computer hard.
    if l.usage.w > 0.0 {
        let alert = app.usage.is_flagged();
        let (back, ink) = if alert { t.warning() } else { (t.hover, t.text) };
        c.round(l.usage, 9.0, if w.hover == Hit::Usage && !alert { t.text.alpha(0.13) } else { back });
        c.icon(glyph::USAGE, Rect::new(l.usage.x + 1.0, l.usage.y, 30.0, 30.0), if alert { ink } else { t.dim });
        if l.usage.w > 40.0 {
            c.text("Usage", Rect::new(l.usage.x + 31.0, l.usage.y, 46.0, 30.0), Font::Body, ink, Align::Left);
        }
    }

    let live = app.voice.is_listening();
    let ask = match w.look(Hit::Ask) {
        _ if live => t.accent.alpha(0.28),
        2 => t.text.alpha(0.2),
        1 => t.text.alpha(0.13),
        _ if w.chat_open => t.accent.alpha(0.2),
        _ => t.hover,
    };
    if l.ask.w > 0.0 {
        c.round(l.ask, 9.0, ask);
        c.icon(if live { glyph::MIC } else { glyph::CHAT }, Rect::new(l.ask.x + 1.0, l.ask.y, 30.0, 30.0), if live { t.text } else { t.dim });
    }
    if l.ask.w > 40.0 {
        VOICE.with_borrow(|v| c.text(if v.is_empty() { "Ask" } else { v }, Rect::new(l.ask.x + 31.0, l.ask.y, l.ask.w - 37.0, 30.0), Font::Body, t.text, Align::Left));
    }

    let t = if l.strip.w > 0.0 { w.theme } else { t };
    let maximized = unsafe { IsZoomed(w.hwnd) }.as_bool();
    for (r, (g, hit)) in l.caption.iter().zip([
        (glyph::MINIMIZE, Hit::Minimize),
        (if maximized { glyph::RESTORE } else { glyph::MAXIMIZE }, Hit::Maximize),
        (glyph::CLOSE, Hit::Close),
    ]) {
        let hover = w.hover == hit;
        let red = hover && hit == Hit::Close;
        if hover {
            let bg = if red { rgb(0xC42B1C) } else { t.hover };
            if red && l.card.bottom() < l.size.h && l.strip.w == 0.0 {
                c.round(*r, RADIUS, bg);
                c.fill(Rect::new(r.x, r.y, r.w - RADIUS, r.h), bg);
                c.fill(Rect::new(r.x, r.y + RADIUS, r.w, r.h - RADIUS), bg);
            } else {
                c.fill(*r, bg);
            }
        }
        c.icon_small(g, *r, if red { rgb(0xFFFFFF) } else { t.text });
    }
}

fn paint_start(app: &App, w: &Browser, page: Rect, l: &Layout, active: bool, c: &Canvas) {
    let t = on_pond(w.theme);
    let paper = w.theme.raised();
    if !active {
        c.text("New Tab", Rect::new(page.x, page.y + page.h * 0.4, page.w, 40.0), Font::Display, t.dim, Align::Center);
        return;
    }

    let b = l.start_box;
    let greeting = if w.private { "Browsing privately" } else { greeting() };
    c.text(greeting, Rect::new(page.x, b.y - 88.0, page.w, 60.0), Font::Display, t.text, Align::Center);
    // The palette opens right over this, and Windows rounds its corners by eight.
    c.lift(b, 8.0, 1.6);
    c.round(b, 8.0, paper.card);
    if paper.dark {
        c.outline(b, 8.0, paper.line);
    }
    c.icon(glyph::SEARCH, Rect::new(b.x + 18.0, b.y, 16.0, b.h), paper.dim);
    let hint = format!("Search {} or enter an address", app.settings.search_name());
    c.text(&hint, Rect::new(b.x + 50.0, b.y, b.w - 64.0, b.h), Font::Input, paper.dim, Align::Left);

    for (i, (r, (name, _))) in l.assistants.iter().zip(&ASSISTANTS).enumerate() {
        let over = w.hover == Hit::Assistant(i);
        c.lift(*r, 18.0, if over { 2.0 } else { 1.0 });
        c.round(*r, 18.0, paper.card);
        if over || paper.dark {
            c.outline(*r, 18.0, if over { paper.accent } else { paper.line });
        }
        let named = r.w > 60.0;
        let icon = app.ai_icons.get(i).and_then(|i| i.as_ref());
        let mark = if named { Rect::new(r.x + 11.0, r.y + 9.0, 18.0, 18.0) } else { r.center(18.0, 18.0) };
        match icon {
            Some(icon) => c.image(icon, mark, 1.0),
            // Two letters tell them apart where there are no names.
            None if !named => {
                c.text(&name[..2], *r, Font::Strong, paper.accent, Align::Center);
            }
            None => {
                c.round(mark, 6.0, paper.accent.alpha(0.16));
                c.text(&name[..1], mark, Font::Small, paper.accent, Align::Center);
            }
        }
        if named {
            c.text(name, Rect::new(r.x + 36.0, r.y, r.w - 42.0, r.h), Font::Body, paper.text, Align::Left);
        }
    }

    for (i, (r, (site, icon))) in l.sites.iter().zip(&app.sites).enumerate() {
        let tile = Rect::new(r.x + 19.0, r.y + 6.0, 52.0, 52.0);
        let over = w.hover == Hit::Site(i);
        c.lift(tile, 15.0, if over { 2.4 } else { 1.2 });
        c.round(tile, 15.0, paper.card);
        if over || paper.dark {
            c.outline(tile, 15.0, if over { paper.accent } else { paper.line });
        }
        match icon {
            Some(icon) => c.image(icon, tile.center(24.0, 24.0), 1.0),
            // Its initial, until the site has been seen and its icon kept.
            None => {
                let first: String = site.title.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
                c.text(&first, tile, Font::Title, paper.accent, Align::Center);
            }
        }
        c.text(&site.title, Rect::new(r.x + 4.0, tile.bottom() + 4.0, r.w - 8.0, 20.0), Font::Small, t.text, Align::Center);
    }

    let note = if w.private {
        "History and cookies are forgotten when you close your last private window.".to_string()
    } else {
        let mut parts = Vec::new();
        if app.settings.blocked_total > 0 {
            let n = app.settings.blocked_total;
            parts.push(format!("{} blocked", if n == 1 { "1 ad or tracker".into() } else { format!("{} ads and trackers", group_digits(n)) }));
        }
        match app.sleeping_count() {
            0 => {}
            1 => parts.push("1 tab asleep".into()),
            n => parts.push(format!("{n} tabs asleep")),
        }
        parts.join("   ·   ")
    };
    c.text(&note, Rect::new(page.x, page.bottom() - 34.0, page.w, 20.0), Font::Small, t.dim, Align::Center);
}

fn greeting() -> &'static str {
    match unsafe { windows::Win32::System::SystemInformation::GetLocalTime() }.wHour {
        5..=11 => "Good morning",
        12..=16 => "Good afternoon",
        _ => "Good evening",
    }
}

// ---- Input -----------------------------------------------------------------------------------

fn point(hwnd: HWND, lp: LPARAM) -> (f32, f32) {
    let k = 96.0 / unsafe { GetDpiForWindow(hwnd) }.max(96) as f32;
    ((lp.0 as i16) as f32 * k, ((lp.0 >> 16) as i16) as f32 * k)
}

fn screen_to_dip(hwnd: HWND, lp: LPARAM) -> (f32, f32) {
    let mut p = POINT { x: lp.0 as i16 as i32, y: (lp.0 >> 16) as i16 as i32 };
    unsafe {
        let _ = ScreenToClient(hwnd, &mut p);
    }
    let k = 96.0 / unsafe { GetDpiForWindow(hwnd) }.max(96) as f32;
    (p.x as f32 * k, p.y as f32 * k)
}

fn hit_at(app: &mut App, hwnd: HWND, x: f32, y: f32) -> Hit {
    app.windows.iter().find(|w| w.hwnd == hwnd).map_or(Hit::None, |w| w.hit(&w.layout(&app.settings), x, y))
}

fn set_hover(app: &mut App, hwnd: HWND, hit: Hit) {
    let Some(i) = app.windows.iter().position(|w| w.hwnd == hwnd) else { return };
    let was = std::mem::replace(&mut app.windows[i].hover, hit);
    if was == hit {
        return;
    }
    // Only what lights up or goes out, not the whole window.
    let l = app.windows[i].layout(&app.settings);
    for hit in [was, hit] {
        match l.lit(hit) {
            Some(r) if r.w > 0.0 => unsafe {
                let _ = InvalidateRect(Some(hwnd), Some(&r.inset(-8.0, -8.0).to_px(l.dpi)), false);
            },
            Some(_) => {}
            None => repaint(hwnd),
        }
    }
}

/// Shows a button going down or coming up, right away.
fn relight(app: &App, hwnd: HWND, hit: Hit) {
    let Some(w) = app.windows.iter().find(|w| w.hwnd == hwnd) else { return };
    let l = w.layout(&app.settings);
    if let Some(r) = l.lit(hit).filter(|r| r.w > 0.0) {
        unsafe {
            let _ = InvalidateRect(Some(hwnd), Some(&r.inset(-8.0, -8.0).to_px(l.dpi)), false);
            let _ = UpdateWindow(hwnd);
        }
    }
}

fn track_leave(app: &mut App, hwnd: HWND, non_client: bool) {
    let Some(w) = app.win(hwnd) else { return };
    if !std::mem::replace(&mut w.tracking, true) {
        let flags = if non_client { TME_LEAVE | TME_NONCLIENT } else { TME_LEAVE };
        unsafe {
            let _ = TrackMouseEvent(&mut TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: flags, hwndTrack: hwnd, dwHoverTime: HOVER_DEFAULT });
        }
    }
}

fn on_mouse_move(app: &mut App, hwnd: HWND, x: f32, y: f32) {
    track_leave(app, hwnd, false);
    let settings = app.settings.clone();
    let Some(w) = app.win(hwnd) else { return };
    match w.pressed {
        Hit::SidebarEdge => {
            app.settings.sidebar_width = x.clamp(180.0, 420.0).round();
            app.queue_save();
            return app.relayout(hwnd);
        }
        Hit::SplitEdge => {
            let l = w.layout(&settings);
            w.split_at = ((x - l.page.x) / l.page.w.max(1.0)).clamp(0.2, 0.8);
            return app.relayout(hwnd);
        }
        Hit::Tab(id) => {
            let moved = (x - w.press_at.0).abs().max((y - w.press_at.1).abs());
            w.dragging |= moved > 6.0;
            if w.dragging {
                let l = w.layout(&settings);
                let over_page = l.page.contains(x, y) && w.before_press != Some(id);
                if std::mem::replace(&mut w.over_page, over_page) != over_page {
                    repaint(hwnd);
                }
                let below = if l.strip.w > 0.0 { x > l.new_tab.x && y < STRIP } else { x < l.sidebar.w && y > l.new_tab.y };
                if let Some((over, _)) = l.tiles.iter().chain(&l.tabs).find(|(_, r)| r.contains(x, y)) {
                    app.move_tab(hwnd, id, *over);
                } else if below {
                    app.move_to_end(hwnd, id);
                }
            }
            return;
        }
        _ => {}
    }
    let hit = hit_at(app, hwnd, x, y);
    set_hover(app, hwnd, hit);
    crate::card::on_hover(app, hwnd, hit);
}

fn on_press(app: &mut App, hwnd: HWND, x: f32, y: f32) {
    let hit = hit_at(app, hwnd, x, y);
    app.close_card();
    let Some(w) = app.win(hwnd) else { return };
    w.pressed = hit;
    w.press_at = (x, y);
    (w.dragging, w.over_page) = (false, false);
    w.before_press = w.active;
    unsafe { SetCapture(hwnd) };
    let button = !matches!(hit, Hit::Tab(_) | Hit::Head(_) | Hit::StartBox);
    if button {
        later(move || {
            app::try_with(|a| relight(a, hwnd, hit));
        });
    }
    match hit {
        Hit::Tab(id) | Hit::Head(id) => app.activate(hwnd, id),
        Hit::StartBox => app.run(hwnd, Cmd::Address),
        _ => {}
    }
}

fn on_release(app: &mut App, hwnd: HWND, x: f32, y: f32) {
    let hit = hit_at(app, hwnd, x, y);
    let Some(w) = app.win(hwnd) else { return };
    let pressed = std::mem::take(&mut w.pressed);
    let dragged = std::mem::take(&mut w.dragging);
    let over_page = std::mem::take(&mut w.over_page);
    let before = w.before_press.take();
    if pressed != Hit::None {
        later(move || {
            app::try_with(|a| relight(a, hwnd, pressed));
        });
    }
    if let (Hit::Tab(id), true) = (pressed, dragged) {
        // Dropped on the page: show it beside what was there.
        if let Some(base) = before.filter(|&b| over_page && b != id) {
            app.split(hwnd, base, id);
        }
        return repaint(hwnd);
    }
    if pressed != hit {
        return;
    }
    let cmd = match hit {
        Hit::TabClose(id) | Hit::HeadClose(id) => return app.ask_close(hwnd, vec![id]),
        Hit::TabSound(id) => Cmd::OnTab(id, TabCmd::Mute),
        Hit::Group(id) => Cmd::OnGroup(id, GroupCmd::Toggle),
        Hit::GroupAdd(id) => Cmd::OnGroup(id, GroupCmd::NewTab),
        Hit::NewTab => Cmd::NewTab,
        Hit::Profile => Cmd::ProfileMenu,
        Hit::Menu => Cmd::Menu,
        Hit::Sidebar => Cmd::ToggleSidebar,
        Hit::Back => Cmd::Back,
        Hit::Forward => Cmd::Forward,
        Hit::Reload | Hit::Retry => Cmd::Reload,
        Hit::Address => Cmd::Address,
        Hit::Shield => Cmd::ShieldPanel,
        Hit::Extensions => Cmd::ExtensionMenu,
        Hit::GetExtension => Cmd::GetExtension,
        Hit::Split => Cmd::AddMenu,
        Hit::Usage => Cmd::Usage,
        Hit::Ask => Cmd::Chat,
        Hit::Popups => Cmd::PopupMenu,
        Hit::Site(i) => Cmd::OpenSite(i),
        Hit::Assistant(i) => Cmd::Assistant(i),
        Hit::Minimize => {
            return later(move || unsafe {
                let _ = ShowWindow(hwnd, SW_MINIMIZE);
            })
        }
        Hit::Close => return request_close(hwnd),
        _ => return,
    };
    app.run(hwnd, cmd);
}

/// Flashes the taskbar button if Frog needs an answer while something else is in front.
pub fn get_attention(app: &App) {
    let front = unsafe { GetForegroundWindow() };
    if let Some(w) = app.windows.iter().find(|w| w.chat_open).filter(|_| !app.windows.iter().any(|w| w.hwnd == front)) {
        unsafe {
            let _ = FlashWindowEx(&FLASHWINFO { cbSize: size_of::<FLASHWINFO>() as u32, hwnd: w.hwnd, dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG, uCount: 3, dwTimeout: 0 });
        }
    }
}

/// Presses Ctrl and a letter in the page, for things only the engine can start.
pub fn press_ctrl(letter: u8) {
    let key = |vk: u16, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk), dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() }, ..Default::default() } },
    };
    let ctrl = VK_CONTROL.0;
    unsafe {
        SendInput(&[key(ctrl, false), key(letter as u16, false), key(letter as u16, true), key(ctrl, true)], size_of::<INPUT>() as i32);
    }
}

/// What a part of the window is called, and the command whose keys go with it.
pub fn describe(app: &App, w: &Browser, hit: Hit) -> Option<(String, Option<Cmd>)> {
    let tab = w.active_tab();
    let (name, cmd) = match hit {
        Hit::Back => ("Back", Some(Cmd::Back)),
        Hit::Forward => ("Forward", Some(Cmd::Forward)),
        Hit::Reload if tab.is_some_and(|t| t.loading) => ("Stop loading", None),
        Hit::Reload => ("Reload", Some(Cmd::Reload)),
        Hit::NewTab => ("New tab", Some(Cmd::NewTab)),
        Hit::Menu => ("Menu", Some(Cmd::Menu)),
        Hit::Sidebar => ("Show or hide the sidebar", Some(Cmd::ToggleSidebar)),
        Hit::Extensions => ("Extensions", None),
        Hit::Split => ("Show pages side by side", Some(Cmd::AddMenu)),
        Hit::Usage if app.usage.is_flagged() => ("Something is working this PC hard", Some(Cmd::Usage)),
        Hit::Usage => ("What Frog uses of this PC", Some(Cmd::Usage)),
        Hit::Ask => ("Ask Frog", Some(Cmd::Chat)),
        Hit::GetExtension => ("Add to Frog", None),
        Hit::Address => ("Address", Some(Cmd::Address)),
        Hit::StartBox => ("Search or enter an address", Some(Cmd::Address)),
        Hit::Minimize => ("Minimize", None),
        Hit::Maximize => (if unsafe { IsZoomed(w.hwnd) }.as_bool() { "Restore" } else { "Maximize" }, None),
        Hit::Close => ("Close", Some(Cmd::CloseWindow)),
        Hit::Site(i) => return Some((app.sites.get(i)?.0.title.clone(), None)),
        Hit::Assistant(i) => (ASSISTANTS.get(i)?.0, None),
        Hit::Profile if w.private => ("Private window", None),
        Hit::Profile => return Some((format!("Profile: {}", app.profile_of(&w.profile).map_or("", |p| &p.name)), Some(Cmd::NextProfile))),
        Hit::Popups => {
            let n = tab?.shared.popups.borrow().len();
            return Some((if n == 1 { "1 pop-up blocked".into() } else { format!("{n} pop-ups blocked") }, None));
        }
        Hit::Shield => {
            let t = tab?;
            return Some((
                match t.shared.blocked.get() {
                    _ if !t.shared.shielded.get() => "Shield is off here".into(),
                    0 => "Shield: nothing blocked".into(),
                    n => format!("Shield: {n} blocked"),
                },
                Some(Cmd::ShieldPanel),
            ));
        }
        _ => return None,
    };
    Some((name.into(), cmd))
}

/// Everything in the window that can be used, for screen readers.
pub fn parts(app: &App, w: &Browser) -> Vec<crate::access::Part> {
    use crate::access::{Kind, Part};
    let l = w.layout(&app.settings);
    let mut out = Vec::new();
    let fixed = [
        Hit::Profile, Hit::Menu, Hit::Sidebar, Hit::Back, Hit::Forward, Hit::Reload, Hit::Address, Hit::GetExtension, Hit::Shield, Hit::Popups, Hit::Extensions, Hit::Split,
        Hit::Ask, Hit::Usage, Hit::Minimize, Hit::Maximize, Hit::Close, Hit::NewTab, Hit::StartBox,
    ];
    let blank = w.active_tab().is_some_and(|t| t.is_blank());
    let button = |id: i32, hit: Hit| {
        let rect = l.rect_of(hit)?;
        let (mut name, cmd) = describe(app, w, hit)?;
        if hit == Hit::Address {
            let url = w.active_tab().map(|t| crate::util::without_login(&t.url)).unwrap_or_default();
            name = format!("Address: {}{url}", if url.starts_with("http://") { "not secure, " } else { "" });
        }
        let enabled = match hit {
            Hit::Back => w.active_tab().is_some_and(|t| t.can_back),
            Hit::Forward => w.active_tab().is_some_and(|t| t.can_forward),
            Hit::Reload => !blank,
            _ => true,
        };
        Some(Part { id, name, kind: Kind::Button, rect, enabled, keys: cmd.map(crate::keys::label).unwrap_or_default(), hit, ..Default::default() })
    };
    let state = |t: &Tab| {
        let more = [(t.pinned, "pinned"), (t.audible, "playing sound"), (t.muted, "muted"), (t.asleep || t.is_unloaded(), "asleep"), (t.crashed, "stopped working"), (t.loading, "loading")];
        std::iter::once(t.label()).chain(more.iter().filter(|m| m.0).map(|m| m.1)).collect::<Vec<_>>().join(", ")
    };
    for (id, r) in l.tiles.iter().chain(&l.tabs) {
        if let Some(t) = w.tabs.iter().find(|t| t.id == *id) {
            out.push(Part { id: 1000 + *id as i32, name: state(t), kind: Kind::Tab, rect: *r, current: w.active == Some(*id), hit: Hit::Tab(*id), ..Default::default() });
        }
    }
    for (id, _, r) in &l.groups {
        if let Some(g) = w.groups.iter().find(|g| g.id == *id) {
            out.push(Part { id: -1000 - *id as i32, name: format!("Group {}, {}", group_name(g), if g.collapsed { "folded" } else { "open" }), kind: Kind::Button, rect: *r, hit: Hit::Group(*id), ..Default::default() });
        }
    }
    // As they're read.
    out.sort_by(|a, b| (a.rect.y, a.rect.x).partial_cmp(&(b.rect.y, b.rect.x)).unwrap_or(std::cmp::Ordering::Equal));
    out.extend(fixed.iter().enumerate().filter(|(_, h)| **h != Hit::StartBox || blank).filter_map(|(i, h)| button(1 + i as i32, *h)));
    if blank {
        out.extend((0..l.assistants.len()).filter_map(|i| button(100 + i as i32, Hit::Assistant(i))));
        out.extend((0..l.sites.len()).filter_map(|i| button(200 + i as i32, Hit::Site(i))));
    }
    out
}

/// Does what a click on it does, for screen readers.
pub fn press(app: &mut App, hwnd: HWND, hit: Hit) {
    let Some(r) = app.win(hwnd).map(|w| w.hwnd).and_then(|_| app.windows.iter().find(|w| w.hwnd == hwnd)).and_then(|w| w.layout(&app.settings).rect_of(hit)) else { return };
    match hit {
        Hit::Tab(id) => app.activate(hwnd, id),
        Hit::Address | Hit::StartBox => app.run(hwnd, Cmd::Address),
        Hit::Maximize => toggle_maximized(hwnd),
        _ => {
            if let Some(w) = app.win(hwnd) {
                w.pressed = hit;
            }
            on_release(app, hwnd, r.x + r.w / 2.0, r.y + r.h / 2.0);
        }
    }
}

fn toggle_maximized(hwnd: HWND) {
    later(move || unsafe {
        let _ = ShowWindow(hwnd, if IsZoomed(hwnd).as_bool() { SW_RESTORE } else { SW_MAXIMIZE });
    });
}

/// How far a maximized window's frame hangs over the screen edge.
fn frame_overhang(hwnd: HWND) -> i32 {
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
    }
}

/// A taskbar that hides itself comes up when the pointer reaches its edge of the screen, which
/// it can't if a maximized window covers that edge.
unsafe fn leave_edge(hwnd: HWND, r: &mut RECT) {
    use windows::Win32::UI::Shell::*;
    let mut bar = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, ..Default::default() };
    if SHAppBarMessage(ABM_GETSTATE, &mut bar) as u32 & ABS_AUTOHIDE == 0 {
        return;
    }
    let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut m);
    for edge in [ABE_BOTTOM, ABE_TOP, ABE_LEFT, ABE_RIGHT] {
        (bar.uEdge, bar.rc) = (edge, m.rcMonitor);
        if SHAppBarMessage(ABM_GETAUTOHIDEBAREX, &mut bar) != 0 {
            match edge {
                ABE_BOTTOM => r.bottom -= 1,
                ABE_TOP => r.top += 1,
                ABE_LEFT => r.left += 1,
                _ => r.right -= 1,
            }
        }
    }
}

thread_local! {
    /// The mouse button came up, so losing the mouse is as it should be.
    static LET_GO: Cell<bool> = const { Cell::new(false) };
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let done = LRESULT(0);
    match msg {
        WM_NCCALCSIZE if wp.0 != 0 => {
            // Keep the system's side and bottom borders, and take over the caption.
            let params = &mut *(lp.0 as *mut NCCALCSIZE_PARAMS);
            let top = params.rgrc[0].top;
            let framed = GetWindowLongPtrW(hwnd, GWL_STYLE) & WS_THICKFRAME.0 as isize != 0;
            if !framed {
                return done;
            }
            let r = DefWindowProcW(hwnd, msg, wp, lp);
            params.rgrc[0].top = if IsZoomed(hwnd).as_bool() { top + frame_overhang(hwnd) } else { top };
            if IsZoomed(hwnd).as_bool() {
                leave_edge(hwnd, &mut params.rgrc[0]);
            }
            r
        }
        WM_NCHITTEST => {
            let hit = DefWindowProcW(hwnd, msg, wp, lp);
            if hit.0 != HTCLIENT as isize {
                return hit;
            }
            let (x, y) = screen_to_dip(hwnd, lp);
            let state = app::try_with(|a| {
                let full = a.win(hwnd).is_some_and(|w| w.fullscreen.is_some());
                (full, hit_at(a, hwnd, x, y))
            });
            let Some((full, hit)) = state else { return LRESULT(HTCLIENT as isize) };
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let right = rc.right as f32 * 96.0 / GetDpiForWindow(hwnd).max(96) as f32;
            if !full && y < 4.0 && !IsZoomed(hwnd).as_bool() {
                return LRESULT(if x < 8.0 { HTTOPLEFT } else if x > right - 8.0 { HTTOPRIGHT } else { HTTOP } as isize);
            }
            LRESULT(match hit {
                Hit::Drag => HTCAPTION,
                // Lets Windows 11 show its snap layouts.
                Hit::Maximize => HTMAXBUTTON,
                _ => HTCLIENT,
            } as isize)
        }
        WM_NCMOUSEMOVE => {
            let hit = if wp.0 == HTMAXBUTTON as usize { Hit::Maximize } else { Hit::None };
            app::try_with(|a| {
                track_leave(a, hwnd, true);
                set_hover(a, hwnd, hit);
            });
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_NCLBUTTONDOWN if wp.0 == HTMAXBUTTON as usize => done,
        WM_NCLBUTTONUP if wp.0 == HTMAXBUTTON as usize => {
            toggle_maximized(hwnd);
            done
        }
        // Tests send moves without a real pointer there, which Windows sees as it leaving.
        WM_MOUSELEAVE | WM_NCMOUSELEAVE if std::env::var_os("FROG_TEST_POINTER").is_none() => {
            app::try_with(|a| {
                if let Some(w) = a.win(hwnd) {
                    w.tracking = false;
                }
                set_hover(a, hwnd, Hit::None);
                crate::card::on_hover(a, hwnd, Hit::None);
            });
            done
        }
        WM_MOUSEMOVE => {
            let (x, y) = point(hwnd, lp);
            app::try_with(|a| on_mouse_move(a, hwnd, x, y));
            done
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let (x, y) = point(hwnd, lp);
            app::try_with(|a| on_press(a, hwnd, x, y));
            done
        }
        WM_CAPTURECHANGED => {
            // Something else took the mouse in the middle of a press or drag, so there won't be an end to it.
            if !LET_GO.get() {
                app::try_with(|a| {
                    if let Some(w) = a.win(hwnd).filter(|w| w.pressed != Hit::None) {
                        (w.pressed, w.dragging, w.over_page, w.before_press) = (Hit::None, false, false, None);
                        repaint(hwnd);
                    }
                });
            }
            done
        }
        WM_GETOBJECT => crate::access::provide(hwnd, wp, lp).unwrap_or_else(|| DefWindowProcW(hwnd, msg, wp, lp)),
        WM_LBUTTONUP => {
            LET_GO.set(true);
            let _ = ReleaseCapture();
            LET_GO.set(false);
            let (x, y) = point(hwnd, lp);
            app::try_with(|a| on_release(a, hwnd, x, y));
            done
        }
        WM_MBUTTONUP => {
            let (x, y) = point(hwnd, lp);
            app::try_with(|a| match hit_at(a, hwnd, x, y) {
                Hit::Tab(id) | Hit::TabClose(id) | Hit::TabSound(id) => a.ask_close(hwnd, vec![id]),
                _ => {}
            });
            done
        }
        WM_RBUTTONUP => {
            let (x, y) = point(hwnd, lp);
            app::try_with(|a| match hit_at(a, hwnd, x, y) {
                Hit::Tab(id) | Hit::TabClose(id) | Hit::TabSound(id) | Hit::Head(id) => popup::open_tab_menu(a, hwnd, id, x, y),
                Hit::Group(id) | Hit::GroupAdd(id) => popup::open_group_menu(a, hwnd, id, x, y),
                Hit::Site(i) => a.run(hwnd, Cmd::RemoveSite(i)),
                _ => {}
            });
            done
        }
        WM_MOUSEWHEEL => {
            let delta = (wp.0 >> 16) as i16 as f32 / 120.0;
            app::try_with(|a| {
                if let Some(w) = a.win(hwnd) {
                    w.scroll -= delta * 3.0 * TAB_H;
                }
                a.relayout(hwnd);
            });
            done
        }
        WM_XBUTTONUP => {
            let cmd = if (wp.0 >> 16) & 1 != 0 { Cmd::Back } else { Cmd::Forward };
            app::try_with(|a| a.run(hwnd, cmd));
            LRESULT(1)
        }
        WM_SETCURSOR => {
            if lp.0 as u16 as u32 == HTCLIENT {
                let hover = app::try_with(|a| a.win(hwnd).map(|w| if matches!(w.pressed, Hit::SidebarEdge | Hit::SplitEdge) { w.pressed } else { w.hover })).flatten();
                if matches!(hover, Some(Hit::SidebarEdge | Hit::SplitEdge)) {
                    if let Ok(c) = LoadCursorW(None, IDC_SIZEWE) {
                        SetCursor(Some(c));
                        return LRESULT(1);
                    }
                }
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let painted = app::try_with(|a| {
                let a: &App = a;
                if let Some(w) = a.windows.iter().find(|w| w.hwnd == hwnd) {
                    let _ = a.gfx.paint_visible(hwnd, hdc, ps.rcPaint, GetDpiForWindow(hwnd).max(96), |c| paint(a, w, c));
                }
            });
            let _ = EndPaint(hwnd, &ps);
            if painted.is_none() {
                later(move || repaint(hwnd));
            }
            done
        }
        WM_SIZE => {
            let minimized = wp.0 == SIZE_MINIMIZED as usize;
            if minimized {
                // Windows shrinks the window over a quarter of a second, and it should have the
                // page in it all the way down.
                after(400, move || {
                    if IsIconic(hwnd).as_bool() {
                        app::try_with(|a| a.on_minimized(hwnd, true));
                    }
                });
                return done;
            }
            let update = move |a: &mut App| {
                a.on_minimized(hwnd, false);
                if let Some(w) = a.win(hwnd) {
                    w.scroll_to_active = true;
                }
                a.relayout(hwnd);
                a.queue_save();
                crate::popup::follow(a, hwnd);
            };
            if app::try_with(update).is_none() {
                later(move || {
                    app::try_with(update);
                });
            }
            // Drawn before Windows shows the new size, so nothing old is stretched into it.
            let _ = UpdateWindow(hwnd);
            done
        }
        WM_QUERYOPEN => {
            // About to come back up: have the page there from the first frame.
            app::try_with(|a| a.on_minimized(hwnd, false));
            LRESULT(1)
        }
        WM_ENTERSIZEMOVE => {
            MOVING.set(true);
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_EXITSIZEMOVE => {
            MOVING.set(false);
            app::try_with(|a| a.on_moved(hwnd));
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_MOVE => {
            app::try_with(|a| {
                // The page only needs to know where it ends up.
                if !is_moving() && !SETTLING.replace(true) {
                    after(60, move || {
                        SETTLING.set(false);
                        app::try_with(|a| a.on_moved(hwnd));
                    });
                }
                crate::peek::place(a, hwnd);
                crate::update::place(a, hwnd);
                crate::popup::follow(a, hwnd);
            });
            done
        }
        WM_GETMINMAXINFO => {
            let k = GetDpiForWindow(hwnd).max(96) as i32;
            let info = &mut *(lp.0 as *mut MINMAXINFO);
            info.ptMinTrackSize = POINT { x: 480 * k / 96, y: 320 * k / 96 };
            done
        }
        WM_DPICHANGED => {
            // Its letters were made for the other screen.
            app::try_with(|a| a.close_popup());
            let r = &*(lp.0 as *const RECT);
            let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            done
        }
        WM_SETTINGCHANGE => {
            later(|| {
                app::try_with(|a| a.on_system_theme());
            });
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_ACTIVATE => {
            set_efficiency_mode(wp.0 as u16 == 0);
            // Clicking the window behind a peeked page closes it.
            let from = HWND(lp.0 as *mut _);
            later(move || {
                app::try_with(|a| {
                    if wp.0 as u16 == 2 && a.win(hwnd).is_some_and(|w| w.peek.as_ref().is_some_and(|p| p.hwnd == from)) {
                        a.close_peek(hwnd);
                    }
                });
            });
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_SETFOCUS => {
            later(move || {
                app::try_with(|a| a.focus_page(hwnd));
            });
            done
        }
        WM_KEYDOWN if wp.0 as u16 == VK_ESCAPE.0 => {
            app::try_with(|a| a.close_empty_tab(hwnd));
            done
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if let Some(cmd) = crate::keys::command(wp.0 as u16) {
                app::try_with(|a| a.run(hwnd, cmd));
                return done;
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_CLOSE => {
            match app::try_with(|a| a.may_close(hwnd)) {
                Some(true) => {}
                Some(false) => return done,
                None => {
                    later(move || request_close(hwnd));
                    return done;
                }
            }
            // Out of sight at once. Saving and closing its pages can take a moment.
            app::try_with(|a| {
                if let Some(w) = a.win(hwnd) {
                    w.placement = Some(placement(hwnd));
                }
                a.close_popup();
                a.close_card();
            });
            let _ = ShowWindow(hwnd, SW_HIDE);
            later(move || {
                app::try_with(|a| a.close_window(hwnd));
            });
            done
        }
        WM_ENDSESSION if wp.0 != 0 => {
            app::try_with(|a| {
                a.save_session();
                a.store.save_settings(&a.settings);
            });
            done
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// Asks Windows to run Frog's own process on efficient cores at low clocks while it's in the
/// background. The engine manages its own processes the same way.
fn set_efficiency_mode(on: bool) {
    use windows::Win32::System::Threading::*;
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: if on { PROCESS_POWER_THROTTLING_EXECUTION_SPEED } else { 0 },
    };
    unsafe {
        let _ = SetProcessInformation(GetCurrentProcess(), ProcessPowerThrottling, &state as *const _ as _, size_of_val(&state) as u32);
    }
}

/// Opens a picked address, from the palette.
pub fn go(app: &mut App, hwnd: HWND, url: &str, new_tab: bool) {
    app.open_url(hwnd, url, if new_tab { Target::NewTab } else { Target::Current });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn browser(tabs: &[(TabId, bool, GroupId, u32)]) -> Browser {
        let mut b = Browser::new(HWND::default(), false, Theme::new("lily", false, false, 100));
        for &(id, pinned, group, split) in tabs {
            let mut t = Tab::new(id, "https://a.test/");
            (t.pinned, t.group, t.split) = (pinned, group, split);
            b.tabs.push(t);
        }
        b.active = b.tabs.first().map(|t| t.id);
        b.groups = vec![Group { id: 1, name: "Work".into(), ..Default::default() }, Group { id: 2, ..Default::default() }];
        b
    }

    fn ids(b: &Browser) -> Vec<TabId> {
        b.tabs.iter().map(|t| t.id).collect()
    }

    #[test]
    fn tidy_keeps_groups_and_splits_together() {
        // 11 and 14 share a group, 12 and 15 a split, 16 is pinned, 13's split has lost its other half.
        let mut b = browser(&[(11, false, 1, 0), (12, false, 0, 7), (13, false, 9, 8), (14, false, 1, 0), (15, false, 1, 7), (16, true, 1, 0)]);
        b.tidy();
        assert_eq!(ids(&b), [16, 11, 14, 12, 15, 13]);
        assert_eq!(b.tabs[4].group, 0, "a split is in one group");
        assert_eq!((b.tabs[5].split, b.tabs[5].group, b.tabs[0].group), (0, 0, 0));
        assert_eq!(b.groups.len(), 1, "empty groups go");
        let before = ids(&b);
        b.tidy();
        assert_eq!(ids(&b), before, "settled");
    }

    #[test]
    fn the_active_tab_scrolls_into_view() {
        assert_eq!(into_view(0.0, 500.0, 100.0, 300.0, 900.0), 300.0);
        assert_eq!(into_view(700.0, 500.0, 100.0, 300.0, 900.0), 500.0);
        assert_eq!(into_view(400.0, 500.0, 100.0, 300.0, 900.0), 400.0);
        // A window so narrow that the tab is longer than the list.
        assert_eq!(into_view(0.0, 500.0, 150.0, 90.0, 900.0), 500.0);
        assert_eq!(into_view(0.0, 0.0, 150.0, 0.0, 150.0), 0.0);
    }

    #[test]
    fn layouts_do_not_overlap() {
        let size = Rect::new(0.0, 0.0, 1200.0, 800.0);
        for top in [false, true] {
            for n in 1..=4u32 {
                let tabs: Vec<_> = (1..=n).map(|i| (i, false, if i < 3 { 1 } else { 0 }, if n > 1 { 5 } else { 0 })).chain([(20, true, 0, 0), (21, false, 2, 0)]).collect();
                let mut b = browser(&tabs);
                b.tidy();
                b.active = Some(1);
                let l = b.layout_in(&Settings { tabs_on_top: top, ..Default::default() }.sanitize(), size, 96, false);
                assert_eq!(l.panes.len(), n as usize);
                assert_eq!(l.tabs.len(), n as usize + 1);
                let mut all: Vec<Rect> = l.panes.iter().map(|p| p.card).chain(l.tabs.iter().map(|t| t.1)).chain(l.tiles.iter().map(|t| t.1)).collect();
                all.extend([l.new_tab, l.profile, l.menu, l.back, l.reload, l.usage, l.split, l.extensions, l.shield, l.address]);
                all.extend(l.caption);
                for (i, a) in all.iter().enumerate() {
                    assert!(a.x >= 0.0 && a.y >= 0.0 && a.right() <= 1200.5 && a.bottom() <= 800.5, "top={top} n={n} #{i} {a:?}");
                    for b in &all[i + 1..] {
                        let apart = a.right() <= b.x + 0.01 || b.right() <= a.x + 0.01 || a.bottom() <= b.y + 0.01 || b.bottom() <= a.y + 0.01;
                        assert!(apart, "top={top} n={n}: {a:?} overlaps {b:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn toolbars_fit_any_window() {
        for top in [false, true] {
            for (sidebar, anyway) in [(false, false), (true, false), (true, true)] {
                for width in (480..1300).step_by(20) {
                    for (url, blocked, popups) in [("", 0, false), ("https://a.test/", 1234, true), ("https://chromewebstore.google.com/detail/x/ddkjiahejlhfcafbddmgiahcphecmpfh", 3, false)] {
                        let mut b = browser(&[(1, false, 1, 0), (2, false, 0, 0), (3, true, 0, 0), (4, true, 0, 0), (5, true, 0, 0), (6, true, 0, 0)]);
                        b.tabs[0].url = url.into();
                        b.tabs[0].shared.blocked.set(blocked);
                        if popups {
                            b.tabs[0].shared.popups.borrow_mut().push("https://b.test/".into());
                        }
                        b.tidy();
                        b.active = Some(1);
                        b.sidebar_anyway = anyway;
                        let s = Settings { tabs_on_top: top, sidebar_open: sidebar, ..Default::default() }.sanitize();
                        let l = b.layout_in(&s, Rect::new(0.0, 0.0, width as f32, 500.0), 96, false);
                        let why = format!("{width} wide, top={top} sidebar={sidebar} anyway={anyway} {url}");
                        let mut all = vec![l.profile, l.menu, l.toggle, l.back, l.forward, l.reload, l.address, l.shield, l.popups, l.get_extension, l.extensions, l.split, l.ask, l.usage];
                        all.extend(l.caption.iter().chain(l.tiles.iter().map(|t| &t.1)));
                        if top {
                            all.push(l.new_tab);
                        }
                        all.retain(|r| r.w > 0.0);
                        for (i, a) in all.iter().enumerate() {
                            assert!(a.x >= 0.0 && a.right() <= width as f32 + 0.5, "{why}: {a:?}");
                            for b in &all[i + 1..] {
                                assert!(a.right() <= b.x + 0.5 || b.right() <= a.x + 0.5 || a.bottom() <= b.y + 0.5 || b.bottom() <= a.y + 0.5, "{why}: {a:?} overlaps {b:?}");
                            }
                        }
                        assert!(l.menu.w > 0.0, "{why}: no menu");
                        assert!(url.is_empty() || l.address.w > 80.0, "{why}: address is {} wide", l.address.w);
                        assert!(!popups || l.popups.w > 0.0 || l.card.w < 400.0, "{why}: nothing says a pop-up was blocked");
                    }
                }
            }
        }
    }

    #[test]
    fn folded_groups_hide_their_tabs() {
        let mut b = browser(&[(1, false, 1, 0), (2, false, 1, 0), (3, false, 0, 0)]);
        b.groups[0].collapsed = true;
        b.tidy();
        let l = b.layout_in(&Settings::default().sanitize(), Rect::new(0.0, 0.0, 1200.0, 800.0), 96, false);
        assert_eq!(l.tabs.iter().map(|t| t.0).collect::<Vec<_>>(), [3]);
        let head = l.groups[0].2;
        assert_eq!(b.hit(&l, head.x + 40.0, head.y + 10.0), Hit::Group(1));
    }
}
