//! The card that appears when the pointer rests on a tab or a folded group: what it is,
//! what it's doing, and controls for anything playing.

use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::app::{self, App, Cmd, Tab, TabCmd, TabId};
use crate::dispatch::{after, cancel, later};
use crate::gfx::{Align, Canvas, Font, Rect};
use crate::theme::Theme;
use crate::util::short_host;
use crate::window::{self, glyph, group_name, Hit};

const CLASS: PCWSTR = w!("FrogCard");
const WIDTH: f32 = 272.0;

pub struct Card {
    hwnd: HWND,
    owner: HWND,
    what: Hit,
    title: String,
    lines: Vec<String>,
    /// The tab with media controls.
    media: Option<(TabId, bool, bool)>,
    theme: Theme,
    inside: bool,
    hover: Option<usize>,
}

pub fn register() -> Result<()> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        RegisterClassW(&WNDCLASSW { style: CS_DROPSHADOW, lpfnWndProc: Some(proc), hInstance: instance, hCursor: LoadCursorW(None, IDC_ARROW)?, lpszClassName: CLASS, ..Default::default() });
    }
    Ok(())
}

/// The pointer moved onto `hit`. Cards open after a pause and follow along once one is open.
pub fn on_hover(app: &mut App, hwnd: HWND, hit: Hit) {
    let what = match hit {
        Hit::Tab(id) | Hit::TabClose(id) | Hit::TabSound(id) => Hit::Tab(id),
        Hit::Group(id) | Hit::GroupAdd(id) => Hit::Group(id),
        _ => Hit::None,
    };
    let open = app.card.as_ref().map_or(Hit::None, |c| c.what);
    if what == open && (what != Hit::None || app.card.is_none()) {
        if let Some(t) = app.card_timer.take() {
            cancel(t);
        }
        return;
    }
    if let Some(t) = app.card_timer.take() {
        cancel(t);
    }
    if !app.settings.hover_cards {
        return;
    }
    let wait = match (what, open) {
        (Hit::None, _) => 220,
        (_, Hit::None) => 550,
        _ => 90,
    };
    app.card_timer = Some(after(wait, move || {
        app::try_with(|a| {
            a.card_timer = None;
            if a.card.as_ref().is_some_and(|c| c.inside) {
                return;
            }
            a.close_card();
            if what != Hit::None && a.popup.is_none() {
                open_card(a, hwnd, what);
            }
        });
    }));
}

impl App {
    pub fn close_card(&mut self) {
        if let Some(t) = self.card_timer.take() {
            cancel(t);
        }
        if let Some(c) = self.card.take() {
            later(move || unsafe {
                let _ = DestroyWindow(c.hwnd);
            });
        }
    }
}

fn status(t: &Tab) -> String {
    if t.is_unloaded() {
        "Asleep, using no memory or CPU".into()
    } else if t.asleep {
        "Asleep, using no CPU".into()
    } else if t.muted {
        "Muted".into()
    } else if t.audible {
        "Playing sound".into()
    } else {
        String::new()
    }
}

fn open_card(app: &mut App, owner: HWND, what: Hit) {
    let settings = app.settings.clone();
    let Some(w) = app.win(owner) else { return };
    let l = w.layout(&settings);
    let Some(r) = l.rect_of(what) else { return };
    let (title, mut lines, media) = match what {
        Hit::Tab(id) => {
            let Some(t) = w.tabs.iter().find(|t| t.id == id).filter(|t| !t.is_blank()) else { return };
            (t.label().to_string(), vec![short_host(&t.url).to_string(), status(t)], (t.media && t.web.is_some()).then_some((id, t.audible, t.muted)))
        }
        Hit::Group(id) => {
            let Some(g) = w.groups.iter().find(|g| g.id == id).filter(|g| g.collapsed) else { return };
            let tabs: Vec<&Tab> = w.tabs.iter().filter(|t| t.group == id).collect();
            let mut lines: Vec<String> = tabs.iter().take(8).map(|t| t.label().to_string()).collect();
            if tabs.len() > 8 {
                lines.push(format!("and {} more", tabs.len() - 8));
            }
            (group_name(g).to_string(), lines, None)
        }
        _ => return,
    };
    lines.retain(|s| !s.is_empty());
    let height = 38.0 + lines.len() as f32 * 20.0 + if media.is_some() { 40.0 } else { 0.0 } + 6.0;
    let at = if l.strip.w > 0.0 { (r.x.min(l.size.w - WIDTH - 8.0), r.bottom() + 6.0) } else { (l.sidebar.right() + 2.0, r.y) };
    let theme = w.theme.raised();
    unsafe {
        let px = Rect::new(at.0.max(4.0), at.1, WIDTH, height).to_px(l.dpi);
        let mut p = POINT { x: px.left, y: px.top };
        let _ = ClientToScreen(owner, &mut p);
        let Ok(hwnd) = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, CLASS, w!(""), WS_POPUP, p.x, p.y, px.right - px.left, px.bottom - px.top, Some(owner), None, None, None) else { return };
        let round = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &round as *const _ as _, 4);
        app.card = Some(Card { hwnd, owner, what, title, lines, media, theme, inside: false, hover: None });
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
}

impl Card {
    fn buttons(&self) -> Vec<(Rect, &'static str, TabCmd)> {
        let Some((_, playing, muted)) = self.media else { return vec![] };
        let y = 38.0 + self.lines.len() as f32 * 20.0;
        [(if playing { glyph::PAUSE } else { glyph::PLAY }, TabCmd::PlayPause), (if muted { glyph::SOUND } else { glyph::MUTED }, TabCmd::Mute), (glyph::POP_OUT, TabCmd::PopOut)]
            .into_iter()
            .enumerate()
            .map(|(i, (g, cmd))| (Rect::new(10.0 + i as f32 * 40.0, y + 4.0, 34.0, 32.0), g, cmd))
            .collect()
    }

    fn paint(&self, c: &Canvas) {
        let t = self.theme;
        c.fill(Rect::new(0.0, 0.0, WIDTH, 400.0), t.card);
        c.text(&self.title, Rect::new(14.0, 8.0, WIDTH - 28.0, 26.0), Font::Strong, t.text, Align::Left);
        for (i, line) in self.lines.iter().enumerate() {
            c.text(line, Rect::new(14.0, 34.0 + i as f32 * 20.0, WIDTH - 28.0, 20.0), Font::Small, t.dim, Align::Left);
        }
        for (i, (r, g, _)) in self.buttons().into_iter().enumerate() {
            if self.hover == Some(i) {
                c.round(r, 8.0, t.hover);
            }
            c.icon(g, r, t.text);
        }
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let k = 96.0 / GetDpiForWindow(hwnd).max(96) as f32;
    let (x, y) = (lp.0 as i16 as f32 * k, (lp.0 >> 16) as i16 as f32 * k);
    let over = |c: &Card| c.buttons().iter().position(|b| b.0.contains(x, y));
    match msg {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            app::try_with(|a| {
                if let Some(card) = a.card.as_ref().filter(|c| c.hwnd == hwnd) {
                    let _ = a.gfx.paint(hdc, ps.rcPaint, GetDpiForWindow(hwnd).max(96), |c| card.paint(c));
                }
            });
            let _ = EndPaint(hwnd, &ps);
        }
        WM_MOUSEMOVE => {
            app::try_with(|a| {
                if let Some(c) = a.card.as_mut().filter(|c| c.hwnd == hwnd) {
                    let hover = over(c);
                    if !std::mem::replace(&mut c.inside, true) || c.hover != hover {
                        c.hover = hover;
                        window::repaint(hwnd);
                    }
                }
            });
            let _ = TrackMouseEvent(&mut TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 });
        }
        WM_MOUSELEAVE => {
            app::try_with(|a| {
                if let Some(c) = a.card.as_mut().filter(|c| c.hwnd == hwnd) {
                    c.inside = false;
                    let owner = c.owner;
                    on_hover(a, owner, Hit::None);
                }
            });
        }
        WM_LBUTTONUP => {
            app::try_with(|a| {
                let Some(c) = a.card.as_ref().filter(|c| c.hwnd == hwnd) else { return };
                let (owner, picked, id) = (c.owner, over(c).map(|i| c.buttons()[i].2), c.media.map(|m| m.0));
                if let (Some(cmd), Some(id)) = (picked, id) {
                    a.run(owner, Cmd::OnTab(id, cmd));
                    if let Some(c) = &mut a.card {
                        c.media = c.media.map(|(id, playing, muted)| (id, playing ^ (cmd == TabCmd::PlayPause), muted ^ (cmd == TabCmd::Mute)));
                    }
                    window::repaint(hwnd);
                }
            });
        }
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}
