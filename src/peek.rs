//! A small window over the page: a link opened with Shift+click, or an extension's pop-up.

use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::app::{self, App, Tab};
use crate::dispatch::later;
use crate::gfx::{Align, Canvas, Font, Rect};
use crate::theme::Theme;
use crate::util::short_host;
use crate::window::{self, glyph};

const CLASS: PCWSTR = w!("FrogPeek");
const HEAD: f32 = 42.0;

pub struct Peek {
    pub hwnd: HWND,
    pub tab: Tab,
    pub theme: Theme,
    owner: HWND,
    /// Set for an extension's pop-up, which has no title bar.
    fixed: Option<(f32, f32)>,
    hover: Option<Button>,
}

#[derive(Clone, Copy, PartialEq)]
enum Button {
    Split,
    Expand,
    Close,
}

pub fn register() -> Result<()> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        RegisterClassW(&WNDCLASSW { style: CS_DROPSHADOW, lpfnWndProc: Some(proc), hInstance: instance, hCursor: LoadCursorW(None, IDC_ARROW)?, lpszClassName: CLASS, ..Default::default() });
    }
    Ok(())
}

impl Peek {
    pub fn new(owner: HWND, tab: Tab, theme: Theme, fixed: Option<(f32, f32)>) -> Result<Self> {
        let hwnd = unsafe { CreateWindowExW(WS_EX_TOOLWINDOW, CLASS, w!("Frog"), WS_POPUP | WS_CLIPCHILDREN, 0, 0, 10, 10, Some(owner), None, None, None)? };
        crate::popup::dress(hwnd, theme.raised(), theme.text.alpha(0.16));
        Ok(Self { hwnd, tab, theme, owner, fixed, hover: None })
    }

    pub fn close(self) {
        let hwnd = self.hwnd;
        drop(self);
        later(move || unsafe {
            let _ = DestroyWindow(hwnd);
        });
    }

    /// Hands the live page over to the main window.
    pub fn take_tab(self, to: HWND) -> Tab {
        if let Some(web) = &self.tab.web {
            web.set_visible(false);
            web.set_parent(to);
        }
        let hwnd = self.hwnd;
        later(move || unsafe {
            let _ = DestroyWindow(hwnd);
        });
        self.tab
    }

    fn head(&self) -> f32 {
        if self.fixed.is_some() { 0.0 } else { HEAD }
    }
}

fn button_rect(width: f32, b: Button) -> Rect {
    let i = match b {
        Button::Close => 1.0,
        Button::Expand => 2.0,
        Button::Split => 3.0,
    };
    Rect::new(width - 6.0 - i * 32.0, 6.0, 30.0, 30.0)
}

/// Shrinks or grows an extension's pop-up to its content.
pub fn fit(app: &mut App, owner: HWND, id: crate::app::TabId) {
    let Some(p) = app.win(owner).and_then(|w| w.peek.as_ref()).filter(|p| p.tab.id == id && p.fixed.is_some()) else { return };
    let Some(web) = &p.tab.web else { return };
    // Pop-ups often build themselves after loading, so give them a moment.
    let js = "new Promise(r=>setTimeout(()=>{const b=document.body.getBoundingClientRect();r([Math.ceil(b.width),Math.ceil(document.compatMode==='BackCompat'?b.height:Math.max(b.height,document.body.scrollHeight))])},150))";
    let view = web.view.clone();
    web.eval(&format!("window.__frogSize=[0,0];{js}.then(s=>window.__frogSize=s)"), move |_| {
        crate::dispatch::after(260, move || {
            crate::web::eval(&view, "window.__frogSize", move |out| {
                let Ok([width, height]) = serde_json::from_str::<[f32; 2]>(&out) else { return };
                later(move || {
                    app::try_with(|a| {
                        if let Some(p) = a.win(owner).and_then(|w| w.peek.as_mut()).filter(|p| p.tab.id == id && width > 0.0 && height > 0.0) {
                            p.fixed = Some((width.clamp(120.0, 800.0), height.clamp(60.0, 600.0)));
                            place(a, owner);
                        }
                    });
                });
            });
        });
    });
}

/// Centres the window over the page, or hangs a pop-up below the toolbar.
pub fn place(app: &mut App, owner: HWND) {
    let settings = app.settings.clone();
    let Some(w) = app.win(owner) else { return };
    let l = w.layout(&settings);
    let Some(p) = &w.peek else { return };
    let r = match p.fixed {
        Some((width, height)) => {
            let height = height.min(l.page.h - 12.0);
            Rect::new((l.extensions.right() - width).max(4.0), l.bar.bottom() + 2.0, width, height)
        }
        None => l.page.center((l.page.w - 96.0).min(1100.0).max(300.0), (l.page.h - 48.0).max(200.0)),
    };
    let px = r.to_px(l.dpi);
    unsafe {
        let mut at = POINT { x: px.left, y: px.top };
        let _ = ClientToScreen(owner, &mut at);
        let (width, height) = (px.right - px.left, px.bottom - px.top);
        let shown = IsWindowVisible(p.hwnd).as_bool();
        let _ = SetWindowPos(p.hwnd, None, at.x, at.y, width, height, SWP_NOZORDER | SWP_SHOWWINDOW | if shown { SWP_NOACTIVATE } else { Default::default() });
        if let Some(web) = &p.tab.web {
            let head = (p.head() * l.dpi as f32 / 96.0).round() as i32;
            web.set_bounds(RECT { left: 0, top: head, right: width, bottom: height });
        }
    }
    window::repaint(p.hwnd);
}

fn paint(app: &App, p: &Peek, width: f32, height: f32, c: &Canvas) {
    let t = p.theme.raised();
    c.fill(Rect::new(0.0, 0.0, width, height), t.card);
    if p.tab.crashed {
        c.text("This page couldn't be shown.", Rect::new(0.0, height * 0.4, width, 30.0), Font::Body, t.dim, Align::Center);
    } else if let Some(hop) = app.hop.as_ref().filter(|_| p.tab.is_arriving()) {
        c.frame(&hop.frames, 16, hop.frame, Rect::new(width / 2.0 - 75.0, height * 0.4 - 64.0, 150.0, 129.0));
    }
    if p.fixed.is_some() {
        return;
    }
    window::tab_icon(c, &p.tab, Rect::new(15.0, 13.0, 16.0, 16.0), t);
    let mut x = 42.0;
    x += c.text(short_host(&p.tab.url), Rect::new(x, 0.0, width - 180.0, HEAD), Font::Strong, t.text, Align::Left);
    if !p.tab.title.is_empty() {
        x += c.text("  /  ", Rect::new(x, 0.0, 30.0, HEAD), Font::Body, t.text.alpha(0.35), Align::Left);
        c.text(&p.tab.title, Rect::new(x, 0.0, (width - 112.0 - x).max(0.0), HEAD), Font::Body, t.dim, Align::Left);
    }
    for b in [Button::Split, Button::Expand, Button::Close] {
        let r = button_rect(width, b);
        if p.hover == Some(b) {
            c.round(r, 8.0, t.hover);
        }
        match b {
            Button::Split => {
                let r = r.center(16.0, 13.0);
                c.outline(Rect::new(r.x, r.y, 7.5, r.h), 2.5, t.dim);
                c.outline(Rect::new(r.right() - 7.5, r.y, 7.5, r.h), 2.5, t.dim);
            }
            Button::Expand => c.icon(glyph::EXPAND, r, t.dim),
            Button::Close => c.icon_small(glyph::CLOSE, r, t.dim),
        }
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let size = || {
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        let k = 96.0 / GetDpiForWindow(hwnd).max(96) as f32;
        (rc.right as f32 * k, rc.bottom as f32 * k, k)
    };
    let button = || {
        let (width, _, k) = size();
        let (x, y) = (lp.0 as i16 as f32 * k, (lp.0 >> 16) as i16 as f32 * k);
        [Button::Split, Button::Expand, Button::Close].into_iter().find(|b| button_rect(width, *b).contains(x, y))
    };
    fn mine(a: &mut App, hwnd: HWND) -> Option<&mut Peek> {
        a.windows.iter_mut().filter_map(|w| w.peek.as_mut()).find(|p| p.hwnd == hwnd)
    }
    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let (width, height, _) = size();
            app::try_with(|a| {
                let a: &App = a;
                if let Some(p) = a.windows.iter().filter_map(|w| w.peek.as_ref()).find(|p| p.hwnd == hwnd) {
                    let _ = a.gfx.paint(hdc, ps.rcPaint, GetDpiForWindow(hwnd).max(96), |c| paint(a, p, width, height, c));
                }
            });
            let _ = EndPaint(hwnd, &ps);
        }
        WM_MOUSEMOVE => {
            let b = button();
            app::try_with(|a| {
                if let Some(p) = mine(a, hwnd).filter(|p| p.hover != b) {
                    p.hover = b;
                    window::repaint(hwnd);
                }
            });
        }
        WM_LBUTTONUP => {
            let b = button();
            app::try_with(|a| {
                let Some(owner) = mine(a, hwnd).map(|p| p.owner) else { return };
                match b {
                    Some(Button::Close) => a.close_peek(owner),
                    Some(Button::Expand) => a.keep_peek(owner, false),
                    Some(Button::Split) => a.keep_peek(owner, true),
                    None => {}
                }
            });
        }
        WM_CLOSE => later(move || {
            app::try_with(|a| {
                if let Some(owner) = mine(a, hwnd).map(|p| p.owner) {
                    a.close_peek(owner);
                }
            });
        }),
        WM_SETFOCUS => later(move || {
            app::try_with(|a| {
                if let Some(web) = mine(a, hwnd).and_then(|p| p.tab.web.as_ref()) {
                    web.focus();
                }
            });
        }),
        WM_KEYDOWN if wp.0 as u16 == windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE.0 => {
            app::try_with(|a| {
                if let Some(owner) = mine(a, hwnd).map(|p| p.owner) {
                    a.close_peek(owner);
                }
            });
        }
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}
