//! Keeping Frog up to date. The installed copy asks the project's GitHub releases for a newer
//! version now and then, offers it in a toast, and on a yes downloads it, checks it, puts it in
//! place and restarts with the same tabs.

use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::app::{self, App, Target};
use crate::dispatch::{after, cancel, from_worker, later};
use crate::gfx::{Align, Canvas, Font, Rect};
use crate::theme::{rgb, Theme};
use crate::util::{h, unix_now};
use crate::window;
use crate::{net, setup};

/// `owner/name` on GitHub. The build script fills it in; without it a build never updates.
const REPO: &str = env!("FROG_REPO");
const CURRENT: &str = env!("CARGO_PKG_VERSION");

const FIRST_CHECK_MS: u32 = 10_000;
const CHECK_MS: u32 = 4 * 3600 * 1000;
/// How long "Later" lasts.
const QUIET: Duration = Duration::from_secs(24 * 3600);
const MAX_SIZE: u64 = 128 << 20;

/// What `update.json` in a release says about it.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct Release {
    pub version: String,
    #[serde(default)]
    pub title: String,
    size: u64,
    sha256: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Step {
    #[default]
    Idle,
    Checking,
    Offer,
    /// Percent downloaded.
    Getting(u32),
    /// In place, but restarting now would lose something.
    Installed(&'static str),
    Failed(String),
    /// The first start of a new version.
    Fresh,
}

#[derive(Default)]
pub struct State {
    pub step: Step,
    pub found: Option<Release>,
    /// When the last answer came, and what went wrong if it didn't.
    checked: i64,
    error: Option<String>,
    quiet_until: Option<Instant>,
    timer: Option<usize>,
    toast: Option<Toast>,
}

// ---- Deciding ----------------------------------------------------------------------------------

fn numbers(version: &str) -> Option<[u32; 3]> {
    let mut parts = version.split('.');
    let mut out = [0; 3];
    for n in &mut out {
        let p = parts.next()?;
        *n = p.bytes().all(|b| b.is_ascii_digit()).then(|| p.parse().ok()).flatten()?;
    }
    parts.next().is_none().then_some(out)
}

fn is_newer(version: &str, than: &str) -> bool {
    matches!((numbers(version), numbers(than)), (Some(a), Some(b)) if a > b)
}

/// Where the releases are. Tests may point at a server on this computer, and nowhere else.
fn releases() -> Option<String> {
    match std::env::var("FROG_UPDATE_FROM") {
        Ok(u) if net::is_local(&u) => Some(u),
        _ if REPO.is_empty() => None,
        _ => Some(format!("https://github.com/{REPO}/releases")),
    }
}

/// Only an installed copy replaces itself.
pub fn is_able() -> bool {
    releases().is_some() && setup::is_installed()
}

fn parse(text: &str) -> std::result::Result<Release, String> {
    let r: Release = serde_json::from_str(text).map_err(|_| "The update information is damaged")?;
    let good = numbers(&r.version).is_some() && r.size > 0 && r.size <= MAX_SIZE && r.sha256.len() == 64 && r.sha256.bytes().all(|b| b.is_ascii_hexdigit());
    good.then_some(r).ok_or_else(|| "The update information is damaged".into())
}

/// The file is what the release says it is.
fn is_genuine(r: &Release, data: &[u8]) -> bool {
    let sum = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, data);
    let hex: String = sum.as_ref().iter().map(|b| format!("{b:02x}")).collect();
    data.len() as u64 == r.size && hex.eq_ignore_ascii_case(&r.sha256)
}

// ---- Checking ----------------------------------------------------------------------------------

pub fn start(app: &mut App) {
    if !is_able() {
        return;
    }
    let dir = folder(app);
    std::thread::spawn(move || {
        setup::clear_old();
        let _ = std::fs::remove_dir_all(dir);
    });
    let before = std::mem::replace(&mut app.settings.version, CURRENT.into());
    if before != CURRENT {
        app.queue_save();
        if is_newer(CURRENT, &before) {
            app.update.step = Step::Fresh;
            show(app);
            after(15_000, || {
                app::try_with(|a| {
                    if a.update.step == Step::Fresh {
                        dismiss(a);
                    }
                });
            });
        }
    }
    schedule(app, FIRST_CHECK_MS);
}

fn schedule(app: &mut App, ms: u32) {
    if let Some(t) = app.update.timer.take() {
        cancel(t);
    }
    app.update.timer = Some(after(ms, || {
        app::try_with(|a| {
            a.update.timer = None;
            if a.settings.updates {
                check(a);
            } else {
                schedule(a, CHECK_MS);
            }
        });
    }));
}

/// Asks for the newest release, without disturbing an update that's under way.
pub fn check(app: &mut App) {
    if !matches!(app.update.step, Step::Idle | Step::Offer | Step::Failed(_) | Step::Fresh) {
        return;
    }
    let Some(from) = releases().filter(|_| setup::is_installed()) else { return };
    if app.update.step != Step::Fresh {
        app.update.step = Step::Checking;
    }
    app.refresh_internal_pages();
    std::thread::spawn(move || {
        let found = net::get(&format!("{from}/latest/download/update.json")).and_then(|t| parse(&t));
        from_worker(move || app::with(|a| on_answer(a, found)));
    });
}

fn on_answer(app: &mut App, found: std::result::Result<Release, String>) {
    let u = &mut app.update;
    if u.step == Step::Checking {
        u.step = Step::Idle;
    }
    match found {
        Ok(r) => {
            (u.checked, u.error) = (unix_now(), None);
            u.found = is_newer(&r.version, CURRENT).then_some(r);
        }
        // Offline, or no release yet. Nothing to bother anyone with.
        Err(e) => u.error = Some(e),
    }
    if u.found.is_some() {
        u.step = Step::Offer;
        if u.quiet_until.is_none_or(|t| Instant::now() >= t) {
            show(app);
        }
    }
    schedule(app, CHECK_MS);
    app.refresh_internal_pages();
}

/// For the settings page.
pub fn describe(app: &App) -> serde_json::Value {
    let u = &app.update;
    serde_json::json!({
        "able": is_able(),
        "found": u.found.as_ref().map(|r| &r.version),
        "busy": matches!(u.step, Step::Checking | Step::Getting(_)),
        "ready": matches!(u.step, Step::Installed(_)),
        "percent": if let Step::Getting(n) = u.step { Some(n) } else { None },
        "checked": u.checked,
        "error": match &u.step { Step::Failed(e) => Some(e), _ => u.error.as_ref() },
    })
}

// ---- Updating ----------------------------------------------------------------------------------

fn folder(app: &App) -> PathBuf {
    app.store.dir.join("update")
}

/// The one button: gets the new version, or restarts into it once it's there.
pub fn go(app: &mut App) {
    match app.update.step {
        Step::Getting(_) | Step::Checking => return,
        Step::Installed(_) => return restart(app),
        _ => {}
    }
    let (Some(r), Some(from)) = (app.update.found.clone(), releases()) else { return };
    app.update.step = Step::Getting(0);
    show(app);
    app.refresh_internal_pages();
    let dir = folder(app);
    std::thread::spawn(move || {
        let done = get_and_install(&r, &from, dir);
        from_worker(move || {
            app::with(|a| match done {
                Ok(()) => a.would_lose(|a, what| match what {
                    None => restart(a),
                    Some(what) => {
                        a.update.step = Step::Installed(what);
                        show(a);
                        a.refresh_internal_pages();
                    }
                }),
                Err(e) => {
                    a.update.step = Step::Failed(e);
                    show(a);
                    a.refresh_internal_pages();
                }
            })
        });
    });
}

fn get_and_install(r: &Release, from: &str, dir: PathBuf) -> std::result::Result<(), String> {
    let mut shown = 0;
    // The address comes from the version alone, so the release's own text can't lead elsewhere.
    let data = net::get_bytes_with(&format!("{from}/download/v{}/FrogSetup.exe", r.version), &mut |got| {
        let percent = (got as u64 * 100 / r.size).min(100) as u32;
        if percent > shown {
            shown = percent;
            from_worker(move || {
                app::try_with(|a| {
                    if matches!(a.update.step, Step::Getting(_)) {
                        a.update.step = Step::Getting(percent);
                        if let Some(t) = &a.update.toast {
                            window::repaint(t.hwnd);
                        }
                    }
                });
            });
        }
    })
    .map_err(|e| format!("The download didn't finish: {}", e.trim_end_matches('.')))?;
    if !is_genuine(r, &data) {
        return Err("The download was damaged, so it wasn't used".into());
    }
    let _ = std::fs::create_dir_all(&dir);
    let file = dir.join("FrogSetup.exe");
    std::fs::write(&file, data).map_err(|e| format!("Couldn't save the update: {e}"))?;
    let status = Command::new(&file).args(["--install", "--quiet", "--update"]).status();
    let _ = std::fs::remove_dir_all(&dir);
    match status {
        Ok(s) if s.success() => Ok(()),
        Ok(_) => Err("The new version couldn't be put in place".into()),
        Err(e) => Err(format!("Windows didn't allow the update to run: {e}")),
    }
}

fn restart(app: &mut App) {
    if let Err(e) = app.restart(&setup::installed_exe()) {
        app.update.step = Step::Failed(format!("Frog is updated, but couldn't restart: {e}"));
        show(app);
    }
}

// ---- The toast ---------------------------------------------------------------------------------

const CLASS: PCWSTR = w!("FrogToast");
const WIDTH: f32 = 372.0;
const LEFT: f32 = 68.0;

struct Toast {
    hwnd: HWND,
    owner: HWND,
    theme: Theme,
    hover: Option<Button>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Button {
    Go,
    Later,
    News,
}

/// What the toast says right now.
struct Words {
    title: String,
    lines: Vec<String>,
    buttons: Vec<(Button, &'static str)>,
    percent: Option<u32>,
}

fn words(u: &State) -> Option<Words> {
    let version = u.found.as_ref().map_or(CURRENT, |r| &r.version);
    let make = |title: String, lines: Vec<String>, buttons: &[(Button, &'static str)]| Some(Words { title, lines, buttons: buttons.to_vec(), percent: None });
    match &u.step {
        Step::Idle | Step::Checking => None,
        Step::Offer => {
            let title = u.found.as_ref().map(|r| r.title.trim()).filter(|t| !t.is_empty());
            let lines = title.map(|t| t.chars().take(44).collect()).into_iter().chain(["Takes a moment. Your tabs come back.".to_string()]).collect();
            make(format!("Frog {version} is here"), lines, &[(Button::Go, "Update"), (Button::Later, "Later"), (Button::News, "What's new")])
        }
        Step::Getting(n) => Some(Words { title: format!("Getting Frog {version}"), lines: vec![if *n < 100 { format!("{n}%") } else { "Putting it in place…".into() }], buttons: vec![], percent: Some(*n) }),
        Step::Installed(what) => make(format!("Frog {version} is ready"), vec![format!("Restarting now would lose {what}."), "Otherwise it starts the next time you open Frog.".into()], &[(Button::Go, "Restart now"), (Button::Later, "Later")]),
        Step::Failed(e) => {
            let mut lines = setup::wrap(e, 46);
            lines.truncate(3);
            make("The update didn't work".into(), lines, &[(Button::Go, "Try again"), (Button::Later, "Close"), (Button::News, "Get it yourself")])
        }
        Step::Fresh => make(format!("You're on Frog {CURRENT}"), vec!["Updated, with your tabs where you left them.".into()], &[(Button::News, "What's new"), (Button::Later, "Close")]),
    }
}

impl Words {
    fn height(&self) -> f32 {
        44.0 + self.lines.len() as f32 * 20.0 + if self.percent.is_some() { 26.0 } else { 0.0 } + if self.buttons.is_empty() { 0.0 } else { 56.0 }
    }

    fn rects(&self, measure: impl Fn(&str) -> f32) -> Vec<(Rect, Button, &'static str)> {
        let (y, mut x) = (self.height() - 48.0, LEFT);
        self.buttons
            .iter()
            .map(|&(b, label)| {
                let r = Rect::new(x, y, measure(label) + 28.0, 32.0);
                x = r.right() + 6.0;
                (r, b, label)
            })
            .collect()
    }

    /// For screen readers and tests, as the window's title.
    fn spoken(&self) -> String {
        format!("{}. {}", self.title, self.lines.join(" "))
    }
}

pub fn register() -> Result<()> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        RegisterClassW(&WNDCLASSW { style: CS_DROPSHADOW, lpfnWndProc: Some(proc), hInstance: instance, hCursor: LoadCursorW(None, IDC_ARROW)?, lpszClassName: CLASS, ..Default::default() });
    }
    Ok(())
}

/// Shows the toast in the corner of the window in use, or brings it up to date.
fn show(app: &mut App) {
    if words(&app.update).is_none() {
        return close(app);
    }
    if app.update.toast.as_ref().is_none_or(|t| app.windows.iter().all(|w| w.hwnd != t.owner)) {
        close(app);
        let front = unsafe { GetForegroundWindow() };
        let Some(w) = app.windows.iter().find(|w| w.hwnd == front).or(app.windows.last()) else { return };
        let (owner, theme) = (w.hwnd, w.theme.raised());
        let made = unsafe { CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, CLASS, w!(""), WS_POPUP, 0, 0, 10, 10, Some(owner), None, None, None) };
        let Ok(hwnd) = made else { return };
        unsafe {
            let round = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &round as *const _ as _, 4);
        }
        app.update.toast = Some(Toast { hwnd, owner, theme, hover: None });
    }
    if let Some(t) = &app.update.toast {
        place(app, t.owner);
    }
}

/// Keeps the toast in its window's corner, and out of the way of full-screen video.
pub fn place(app: &mut App, owner: HWND) {
    let settings = app.settings.clone();
    let Some(words) = words(&app.update) else { return };
    let Some(hwnd) = app.update.toast.as_ref().filter(|t| t.owner == owner).map(|t| t.hwnd) else { return };
    let Some(w) = app.win(owner) else { return };
    let l = w.layout(&settings);
    let hidden = w.fullscreen.is_some() || w.minimized;
    let r = Rect::new((l.page.right() - WIDTH - 18.0).max(4.0), (l.page.bottom() - words.height() - 18.0).max(4.0), WIDTH, words.height()).to_px(l.dpi);
    unsafe {
        let _ = SetWindowTextW(hwnd, &h(&words.spoken()));
        let mut at = POINT { x: r.left, y: r.top };
        let _ = ClientToScreen(owner, &mut at);
        let _ = SetWindowPos(hwnd, None, at.x, at.y, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE | if hidden { SWP_HIDEWINDOW } else { SWP_SHOWWINDOW });
    }
    window::repaint(hwnd);
}

fn close(app: &mut App) {
    if let Some(t) = app.update.toast.take() {
        later(move || unsafe {
            let _ = DestroyWindow(t.hwnd);
        });
    }
}

fn dismiss(app: &mut App) {
    close(app);
    let u = &mut app.update;
    match u.step {
        // Still offered in the menu and the settings.
        Step::Offer | Step::Failed(_) if u.found.is_some() => {
            u.step = Step::Offer;
            u.quiet_until = Some(Instant::now() + QUIET);
        }
        Step::Fresh => u.step = Step::Idle,
        _ => {}
    }
}

/// The toast goes with its window. If others are left, one of them takes it over.
pub fn on_window_closed(app: &mut App, owner: HWND) {
    if app.update.toast.as_ref().is_some_and(|t| t.owner == owner) {
        app.update.toast = None;
        show(app);
    }
}

fn press(app: &mut App, owner: HWND, b: Button) {
    match b {
        Button::Go => go(app),
        Button::Later => dismiss(app),
        Button::News => {
            let version = app.update.found.as_ref().map_or(CURRENT, |r| &r.version).to_string();
            if let Some(from) = releases() {
                app.open_url(owner, &format!("{from}/tag/v{version}"), Target::NewTab);
            }
            if app.update.step == Step::Fresh {
                dismiss(app);
            }
        }
    }
}

fn paint(app: &App, t: &Toast, words: &Words, c: &Canvas) {
    let theme = t.theme;
    c.fill(Rect::new(0.0, 0.0, WIDTH, 400.0), theme.card);
    if let Some(logo) = &app.logo {
        c.image(logo, Rect::new(16.0, 16.0, 38.0, 38.0), 1.0);
    }
    c.text(&words.title, Rect::new(LEFT, 13.0, WIDTH - LEFT - 14.0, 24.0), Font::Strong, theme.text, Align::Left);
    for (i, line) in words.lines.iter().enumerate() {
        c.text(line, Rect::new(LEFT, 37.0 + i as f32 * 20.0, WIDTH - LEFT - 12.0, 20.0), Font::Small, theme.dim, Align::Left);
    }
    if let Some(n) = words.percent {
        let track = Rect::new(LEFT, words.height() - 28.0, WIDTH - LEFT - 20.0, 6.0);
        c.round(track, 3.0, theme.hover);
        c.round(Rect { w: (track.w * n as f32 / 100.0).max(6.0), ..track }, 3.0, theme.accent);
    }
    for (i, (r, b, label)) in words.rects(|s| c.measure(s, Font::Strong)).into_iter().enumerate() {
        let hover = t.hover == Some(b);
        if i == 0 {
            c.round(r, 9.0, if hover { theme.accent.mix(theme.text, 0.12) } else { theme.accent });
            let ink = if theme.accent.luminance() > 0.45 { rgb(0x14201A) } else { rgb(0xFFFFFF) };
            c.text(label, r, Font::Strong, ink, Align::Center);
        } else {
            if hover {
                c.round(r, 9.0, theme.hover);
            }
            c.text(label, r, Font::Body, theme.text, Align::Center);
        }
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let k = 96.0 / GetDpiForWindow(hwnd).max(96) as f32;
    let (x, y) = (lp.0 as i16 as f32 * k, (lp.0 >> 16) as i16 as f32 * k);
    let over = |a: &App| words(&a.update).and_then(|w| w.rects(|s| a.gfx.measure(s, Font::Strong)).into_iter().find(|b| b.0.contains(x, y))).map(|b| b.1);
    let set_hover = |hover: Option<Button>, a: &mut App| {
        if let Some(t) = a.update.toast.as_mut().filter(|t| t.hwnd == hwnd && t.hover != hover) {
            t.hover = hover;
            window::repaint(hwnd);
        }
    };
    match msg {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            app::try_with(|a| {
                if let (Some(t), Some(words)) = (a.update.toast.as_ref().filter(|t| t.hwnd == hwnd), words(&a.update)) {
                    let _ = a.gfx.paint(hdc, ps.rcPaint, GetDpiForWindow(hwnd).max(96), |c| paint(a, t, &words, c));
                }
            });
            let _ = EndPaint(hwnd, &ps);
        }
        WM_MOUSEMOVE => {
            app::try_with(|a| {
                let hover = over(a);
                set_hover(hover, a);
            });
            let _ = TrackMouseEvent(&mut TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 });
        }
        WM_MOUSELEAVE => {
            app::try_with(|a| set_hover(None, a));
        }
        WM_LBUTTONUP => {
            app::try_with(|a| {
                let owner = a.update.toast.as_ref().filter(|t| t.hwnd == hwnd).map(|t| t.owner);
                if let (Some(owner), Some(b)) = (owner, over(a)) {
                    press(a, owner, b);
                }
            });
        }
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_newer_versions_count() {
        assert!(is_newer("0.2.0", "0.1.9") && is_newer("0.10.0", "0.9.0") && is_newer("1.0.0", "0.99.99"));
        for v in ["0.1.0", "0.0.9", "", "1.0", "1.0.0.0", "1.0.x", "v2.0.0", "+2.0.0", "2.0.0-beta"] {
            assert!(!is_newer(v, "0.1.0"), "{v}");
        }
    }

    #[test]
    fn damaged_information_is_refused() {
        let sum = "a".repeat(64);
        let text = |v: &str, size: u64, sum: &str| format!(r#"{{"version":"{v}","size":{size},"sha256":"{sum}"}}"#);
        assert!(parse(&text("1.2.3", 5, &sum)).is_ok());
        for bad in [text("../1", 5, &sum), text("1.2.3", 0, &sum), text("1.2.3", MAX_SIZE + 1, &sum), text("1.2.3", 5, "abc"), text("1.2.3", 5, &"z".repeat(64)), "<html>".into()] {
            assert!(parse(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_changed_file_is_refused() {
        let r = Release { version: "1.0.0".into(), title: String::new(), size: 3, sha256: "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD".into() };
        assert!(is_genuine(&r, b"abc"));
        assert!(!is_genuine(&r, b"abd") && !is_genuine(&r, b"abcd"));
    }
}
