//! Installing and removing Frog. The same program is the browser and its installer: it's the
//! installer when its name starts with "FrogSetup" or it's started with `--install`.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Instant;

use windows::core::{w, Interface, Result, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{IShellLinkW, SHChangeNotify, SHGetKnownFolderPath, ShellLink, FOLDERID_Desktop, KF_FLAG_DEFAULT, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::gfx::{Align, Canvas, Font, Gfx, Rect};
use crate::theme::{rgb, Color};
use crate::util::h;
use crate::window::glyph;

const CLASS: PCWSTR = w!("FrogSetup");
const SIZE: (f32, f32) = (760.0, 500.0);
const NO_WINDOW: u32 = 0x0800_0000;

/// Where things go. Tests point all of it at a folder and a registry key of their own.
struct Places {
    app: PathBuf,
    start_menu: PathBuf,
    desktop: PathBuf,
    data: PathBuf,
    /// Under HKEY_CURRENT_USER, before `Software\...`.
    registry: String,
}

impl Places {
    fn new() -> Self {
        if let Some(root) = std::env::var_os("FROG_SETUP_ROOT").map(PathBuf::from) {
            return Self { app: root.join("Programs/Frog"), start_menu: root.join("Start"), desktop: root.join("Desktop"), data: root.join("Data"), registry: "Software\\FrogSetupTest\\".into() };
        }
        let var = |n: &str| PathBuf::from(std::env::var_os(n).unwrap_or_default());
        // The desktop is often moved into OneDrive, so ask where it is.
        let desktop = unsafe { SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None) }.ok().map(webview2_com::take_pwstr);
        Self {
            app: var("LOCALAPPDATA").join("Programs/Frog"),
            start_menu: var("APPDATA").join("Microsoft/Windows/Start Menu/Programs"),
            desktop: desktop.map(PathBuf::from).unwrap_or_else(|| var("USERPROFILE").join("Desktop")),
            data: crate::default_profile(),
            registry: String::new(),
        }
    }

    fn exe(&self) -> PathBuf {
        self.app.join("frog.exe")
    }

    fn links(&self) -> [PathBuf; 2] {
        [self.start_menu.join("Frog.lnk"), self.desktop.join("Frog.lnk")]
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Install,
    Uninstall,
}

/// Whether this start is about installing or removing Frog rather than browsing.
pub fn wanted(args: &[String]) -> Option<Mode> {
    let name = std::env::current_exe().ok().and_then(|p| Some(p.file_name()?.to_string_lossy().to_lowercase())).unwrap_or_default();
    if args.iter().any(|a| a == "--uninstall") {
        Some(Mode::Uninstall)
    } else if args.iter().any(|a| a == "--install") || name.starts_with("frogsetup") {
        Some(Mode::Install)
    } else {
        None
    }
}

// ---- The work --------------------------------------------------------------------------------

fn set(p: &Places, key: &str, name: &str, value: &str) -> std::result::Result<(), String> {
    let wide: Vec<u16> = value.encode_utf16().chain([0]).collect();
    let r = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &h(&format!("{}{key}", p.registry)), &h(name), REG_SZ.0, Some(wide.as_ptr() as *const _), wide.len() as u32 * 2) };
    r.ok().map_err(|e| format!("Couldn't write to the registry: {}", e.message()))
}

fn set_number(p: &Places, key: &str, name: &str, value: u32) {
    unsafe {
        let _ = RegSetKeyValueW(HKEY_CURRENT_USER, &h(&format!("{}{key}", p.registry)), &h(name), REG_DWORD.0, Some(&value as *const _ as *const _), 4);
    }
}

const UNINSTALL: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Frog";
const CLIENT: &str = "Software\\Clients\\StartMenuInternet\\Frog";
const PAGE: &str = "Software\\Classes\\FrogHTML";
const APPS: &str = "Software\\RegisteredApplications";

fn register(p: &Places) -> std::result::Result<(), String> {
    let exe = p.exe().to_string_lossy().replace('/', "\\");
    let (open, icon) = (format!("\"{exe}\" \"%1\""), format!("{exe},0"));
    let size = std::fs::metadata(p.exe()).map(|m| m.len() / 1024).unwrap_or(0) as u32;
    for (name, value) in [
        ("DisplayName", "Frog"),
        ("DisplayVersion", env!("CARGO_PKG_VERSION")),
        ("Publisher", "Frog"),
        ("DisplayIcon", &icon),
        ("InstallLocation", &p.app.to_string_lossy()),
        ("UninstallString", &format!("\"{exe}\" --uninstall")),
    ] {
        set(p, UNINSTALL, name, value)?;
    }
    set_number(p, UNINSTALL, "NoModify", 1);
    set_number(p, UNINSTALL, "NoRepair", 1);
    set_number(p, UNINSTALL, "EstimatedSize", size);

    // Offers Frog in Windows' list of browsers. Choosing it stays up to the user.
    let abilities = format!("{CLIENT}\\Capabilities");
    set(p, CLIENT, "", "Frog")?;
    set(p, &format!("{CLIENT}\\DefaultIcon"), "", &icon)?;
    set(p, &format!("{CLIENT}\\shell\\open\\command"), "", &format!("\"{exe}\""))?;
    set(p, &abilities, "ApplicationName", "Frog")?;
    set(p, &abilities, "ApplicationIcon", &icon)?;
    set(p, &abilities, "ApplicationDescription", "A quiet, quick browser")?;
    set(p, &format!("{abilities}\\StartMenu"), "StartMenuInternet", "Frog")?;
    for scheme in ["http", "https"] {
        set(p, &format!("{abilities}\\URLAssociations"), scheme, "FrogHTML")?;
    }
    for file in [".htm", ".html"] {
        set(p, &format!("{abilities}\\FileAssociations"), file, "FrogHTML")?;
    }
    set(p, PAGE, "", "Frog page")?;
    set(p, &format!("{PAGE}\\DefaultIcon"), "", &icon)?;
    set(p, &format!("{PAGE}\\shell\\open\\command"), "", &open)?;
    set(p, APPS, "Frog", &format!("{}{abilities}", p.registry))
}

fn unregister(p: &Places) {
    unsafe {
        for key in [UNINSTALL, CLIENT, PAGE] {
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &h(&format!("{}{key}", p.registry)));
        }
        let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, &h(&format!("{}{APPS}", p.registry)), w!("Frog"));
    }
}

fn shortcut(link: &Path, exe: &Path) -> Result<()> {
    // Ties the shortcut to Frog's windows, so both share one button on the taskbar.
    const APP_ID: PROPERTYKEY = PROPERTYKEY { fmtid: windows::core::GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3), pid: 5 };
    unsafe {
        let s: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        s.SetPath(&h(&exe.to_string_lossy().replace('/', "\\")))?;
        s.SetDescription(w!("A quiet, quick browser"))?;
        let store: IPropertyStore = s.cast()?;
        store.SetValue(&APP_ID, &windows::Win32::System::Com::StructuredStorage::PROPVARIANT::from("Frog.Browser"))?;
        store.Commit()?;
        s.cast::<IPersistFile>()?.Save(&h(&link.to_string_lossy().replace('/', "\\")), true)
    }
}

fn has_engine() -> bool {
    let mut v = windows::core::PWSTR::null();
    let found = unsafe { webview2_com::Microsoft::Web::WebView2::Win32::GetAvailableCoreWebView2BrowserVersionString(PCWSTR::null(), &mut v) }.is_ok();
    !webview2_com::take_pwstr(v).is_empty() && found
}

/// Windows 11 comes with the engine. Older systems may need it from Microsoft.
fn get_engine() -> std::result::Result<(), String> {
    let data = crate::net::get_bytes("https://go.microsoft.com/fwlink/p/?LinkId=2124703").map_err(|e| format!("Couldn't download the engine from Microsoft: {e}"))?;
    let file = std::env::temp_dir().join(format!("frog-engine-{}.exe", std::process::id()));
    std::fs::write(&file, data).map_err(|e| e.to_string())?;
    let done = Command::new(&file).args(["/silent", "/install"]).creation_flags(NO_WINDOW).status();
    let _ = std::fs::remove_file(&file);
    if !done.is_ok_and(|s| s.success()) && !has_engine() {
        return Err("The engine's installer from Microsoft didn't finish".into());
    }
    Ok(())
}

fn install(p: &Places, on_desktop: bool, progress: &dyn Fn(u32)) -> std::result::Result<(), String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe = p.exe();
    progress(10);
    if !has_engine() {
        get_engine()?;
    }
    progress(50);
    std::fs::create_dir_all(&p.app).map_err(|e| format!("Couldn't create {}: {e}", p.app.display()))?;
    // A running Frog can't be overwritten, but it can be renamed out of the way.
    clear_old_in(p);
    let old = (0..).map(|n| p.app.join(if n == 0 { "frog.old.exe".into() } else { format!("frog.old{n}.exe") })).find(|f| !f.exists()).unwrap_or_default();
    let new = p.app.join("frog.new.exe");
    std::fs::copy(&me, &new).map_err(|e| format!("Couldn't copy Frog: {e}"))?;
    if exe.exists() {
        std::fs::rename(&exe, &old).map_err(|e| format!("Couldn't replace the older Frog: {e}"))?;
    }
    if let Err(e) = std::fs::rename(&new, &exe) {
        let _ = std::fs::rename(&old, &exe);
        return Err(format!("Couldn't put Frog in place: {e}"));
    }
    let _ = std::fs::remove_file(&old);
    progress(75);
    register(p)?;
    for link in p.links().iter().take(1 + on_desktop as usize) {
        if let Some(dir) = link.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        shortcut(link, &exe).map_err(|e| format!("Couldn't create a shortcut: {}", e.message()))?;
    }
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
    progress(100);
    Ok(())
}

/// Removes the older copies that were still running when they were replaced.
fn clear_old_in(p: &Places) {
    for f in std::fs::read_dir(&p.app).into_iter().flatten().flatten() {
        let name = f.file_name().to_string_lossy().to_lowercase();
        if name.starts_with("frog.old") && name.ends_with(".exe") {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

pub fn clear_old() {
    clear_old_in(&Places::new());
}

pub fn installed_exe() -> PathBuf {
    Places::new().exe()
}

/// Whether this very program is the installed copy, and not one run from a folder.
pub fn is_installed() -> bool {
    static IS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *IS.get_or_init(|| {
        let real = |p: PathBuf| p.canonicalize().ok();
        std::env::current_exe().ok().and_then(real).is_some_and(|me| real(installed_exe()) == Some(me))
    })
}

/// Whether a browser window of the installed Frog is open.
fn is_open(p: &Places) -> bool {
    let Ok(ours) = p.exe().canonicalize() else { return false };
    let mut last = None;
    unsafe {
        while let Ok(hwnd) = FindWindowExW(None, last, w!("FrogWindow"), None) {
            last = Some(hwnd);
            let mut id = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut id));
            let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id) else { continue };
            let (mut path, mut len) = ([0u16; 1024], 1024);
            let known = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, windows::core::PWSTR(path.as_mut_ptr()), &mut len).is_ok();
            let _ = CloseHandle(process);
            if known && Path::new(&String::from_utf16_lossy(&path[..len as usize])).canonicalize().is_ok_and(|p| p == ours) {
                return true;
            }
        }
    }
    false
}

fn uninstall(p: &Places, data_too: bool) -> std::result::Result<(), String> {
    if is_open(p) {
        return Err("Frog is still open. Close its windows, then try again.".into());
    }
    for link in p.links() {
        let _ = std::fs::remove_file(link);
    }
    unregister(p);
    if data_too {
        // Only what Frog itself writes there.
        for name in ["engine", "extensions", "shield"] {
            let _ = std::fs::remove_dir_all(p.data.join(name));
        }
        for f in std::fs::read_dir(&p.data).into_iter().flatten().flatten().filter(|f| f.path().is_file()) {
            let _ = std::fs::remove_file(f.path());
        }
        let _ = std::fs::remove_dir(&p.data);
    }
    clear_old_in(p);
    let exe = p.exe();
    if std::fs::remove_file(&exe).is_err() && exe.exists() {
        // This very program: a small command finishes once it has closed.
        let (exe, dir) = (exe.to_string_lossy().replace('/', "\\"), p.app.to_string_lossy().replace('/', "\\"));
        let line = format!("/d /c ping -n 3 127.0.0.1 >nul & del /q \"{exe}\" & rmdir \"{dir}\"");
        Command::new("cmd.exe").raw_arg(line).current_dir(std::env::temp_dir()).creation_flags(NO_WINDOW).spawn().map_err(|e| e.to_string())?;
    } else {
        let _ = std::fs::remove_dir(&p.app);
    }
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
    Ok(())
}

// ---- The window ------------------------------------------------------------------------------

#[derive(Clone, PartialEq)]
enum Step {
    Ask,
    Busy,
    Done,
    Failed(String),
}

#[derive(Clone, Copy, PartialEq)]
enum Hit {
    None,
    Go,
    Tick,
    Close,
}

struct Window {
    mode: Mode,
    step: Step,
    gfx: Gfx,
    logo: Option<ID2D1Bitmap>,
    frog: Option<ID2D1Bitmap>,
    /// "Put Frog on the desktop" or "Also delete my browsing data".
    tick: bool,
    hover: Hit,
    since: Instant,
    /// Shown progress, which glides after the real one.
    shown: f32,
}

static PROGRESS: AtomicU32 = AtomicU32::new(0);
const WM_FINISHED: u32 = WM_APP + 1;

const GO: Rect = Rect { x: 60.0, y: 340.0, w: 176.0, h: 50.0 };
const TICK: Rect = Rect { x: 60.0, y: 408.0, w: 290.0, h: 30.0 };
const CLOSE: Rect = Rect { x: 706.0, y: 14.0, w: 40.0, h: 36.0 };

pub fn run(mode: Mode, quiet: bool, update: bool) -> std::result::Result<(), String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    if quiet {
        let p = Places::new();
        return if mode == Mode::Install { install(&p, !update, &|_| {}) } else { uninstall(&p, false) };
    }
    let open = || -> Result<()> {
        unsafe {
            let instance: HINSTANCE = GetModuleHandleW(None)?.into();
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), hInstance: instance, hCursor: LoadCursorW(None, IDC_ARROW)?, hIcon: LoadIconW(Some(instance), PCWSTR(1 as _)).unwrap_or_default(), lpszClassName: CLASS, ..Default::default() });
            let gfx = Gfx::new()?;
            let window = Box::new(Window {
                mode,
                step: Step::Ask,
                logo: gfx.decode(include_bytes!("../assets/logo-256.png"), 256).ok(),
                frog: gfx.decode(include_bytes!("../assets/hop.png"), 2400).ok(),
                gfx,
                tick: mode == Mode::Install,
                hover: Hit::None,
                since: Instant::now(),
                shown: 0.0,
            });
            let title = if mode == Mode::Install { w!("Install Frog") } else { w!("Remove Frog") };
            let dpi = GetDpiForSystem() as f32 / 96.0;
            let (width, height) = ((SIZE.0 * dpi) as i32, (SIZE.1 * dpi) as i32);
            let (x, y) = ((GetSystemMetrics(SM_CXSCREEN) - width) / 2, (GetSystemMetrics(SM_CYSCREEN) - height) / 2);
            let hwnd = CreateWindowExW(WS_EX_APPWINDOW, CLASS, title, WS_POPUP | WS_SYSMENU | WS_MINIMIZEBOX, x, y, width, height, None, None, Some(instance), None)?;
            let round = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &round as *const _ as _, 4);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(window) as isize);
            // The frog hops about while it waits, at a relaxed 15 frames a second.
            SetTimer(Some(hwnd), 1, 66, None);
            let _ = ShowWindow(hwnd, SW_SHOW);
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        Ok(())
    };
    open().map_err(|e| e.message())
}

impl Window {
    fn hit(&self, x: f32, y: f32) -> Hit {
        let busy = self.step == Step::Busy;
        if CLOSE.contains(x, y) && !busy {
            Hit::Close
        } else if GO.contains(x, y) && !busy {
            Hit::Go
        } else if TICK.contains(x, y) && self.step == Step::Ask {
            Hit::Tick
        } else {
            Hit::None
        }
    }

    fn paint(&self, c: &Canvas) {
        let ink = rgb(0x12351F);
        let soft = ink.alpha(0.66);
        let all = Rect::new(0.0, 0.0, SIZE.0, SIZE.1);
        c.fill_vertical(all, rgb(0xDDF3A8), rgb(0xFFF3CF));

        // The pond: a wide pool with lily pads, where the frog hops from one to the next.
        let pool = |x: f32, y: f32, w: f32, hgt: f32, color: Color| c.ellipse(Rect::new(x, y, w, hgt), color, true);
        c.round(Rect::new(392.0, 76.0, 420.0, 520.0), 200.0, rgb(0x9FDCC4));
        c.round(Rect::new(424.0, 112.0, 420.0, 520.0), 180.0, rgb(0x86CFB6));
        for (x, y, w, light) in [(436.0, 372.0, 128.0, true), (596.0, 372.0, 128.0, true), (520.0, 214.0, 84.0, false), (650.0, 268.0, 70.0, false), (560.0, 442.0, 92.0, false)] {
            pool(x, y, w, w * 0.32, if light { rgb(0x4FA05A) } else { rgb(0x63B26C) });
            pool(x + w * 0.1, y + 3.0, w * 0.8, w * 0.2, if light { rgb(0x7CC36A) } else { rgb(0x86CB78) });
        }
        // One hop a second: over to the right pad, then back again.
        let time = self.since.elapsed().as_secs_f32();
        let beat = time % 1.6;
        let (frame, along) = if beat < 0.96 { ((beat / 0.06) as u32, beat / 0.96) } else { (0, 1.0) };
        if let Some(frog) = &self.frog {
            let smooth = along * along * (3.0 - 2.0 * along);
            // It leaves on the right and comes back in from the left, like a loop of film.
            c.clip(Rect::new(400.0, 60.0, 360.0, 440.0), || {
                let start = 418.0;
                c.frame(frog, 16, frame, Rect::new(start + 160.0 * smooth, 252.0, 165.0, 142.0));
                if along > 0.55 && beat < 0.96 {
                    // Its splash of ripples where it lands.
                    let r = (along - 0.55) * 120.0;
                    c.ellipse(Rect::new(660.0 - r, 392.0 - r * 0.2, r * 2.0, r * 0.4), rgb(0xFFFFFF).alpha(0.55), false);
                }
            });
        }

        if let Some(logo) = &self.logo {
            c.image(logo, Rect::new(60.0, 62.0, 64.0, 64.0), 1.0);
        }
        let install = self.mode == Mode::Install;
        let (title, text) = match (&self.step, install) {
            (Step::Ask, true) => ("Meet Frog", ["A quiet, quick browser that blocks ads and", "lets the tabs you aren't using sleep."]),
            (Step::Ask, false) => ("Remove Frog?", ["This takes the browser off this PC.", "Your bookmarks and history can stay."]),
            (Step::Busy, true) => ("Hopping in…", ["This takes a moment.", ""]),
            (Step::Busy, false) => ("Hopping off…", ["This takes a moment.", ""]),
            (Step::Done, true) => ("Frog is ready", ["You'll find it in the Start menu.", ""]),
            (Step::Done, false) => ("Frog is gone", ["Thanks for giving it a try.", ""]),
            (Step::Failed(_), _) => ("That didn't work", ["", ""]),
        };
        c.text(title, Rect::new(58.0, 150.0, 340.0, 64.0), Font::Display, ink, Align::Left);
        for (i, line) in text.iter().enumerate() {
            c.text(line, Rect::new(60.0, 222.0 + i as f32 * 25.0, 330.0, 25.0), Font::Input, soft, Align::Left);
        }
        if let Step::Failed(why) = &self.step {
            for (i, line) in wrap(why, 44).iter().take(4).enumerate() {
                c.text(line, Rect::new(60.0, 222.0 + i as f32 * 24.0, 330.0, 24.0), Font::Body, soft, Align::Left);
            }
        }
        if self.step == Step::Busy {
            let track = Rect::new(60.0, 360.0, 280.0, 8.0);
            c.round(track, 4.0, ink.alpha(0.13));
            c.round(Rect { w: (track.w * self.shown / 100.0).max(8.0), ..track }, 4.0, ink);
        } else {
            let label = match (&self.step, install) {
                (Step::Ask, true) => "Install",
                (Step::Ask, false) => "Remove",
                (Step::Done, true) => "Open Frog",
                (Step::Done, false) => "Close",
                (Step::Failed(_), _) => "Try again",
                _ => "",
            };
            c.round(GO, 16.0, if self.hover == Hit::Go { rgb(0x1E5232) } else { ink });
            c.text(label, GO, Font::Input, rgb(0xF4FBE4), Align::Center);
        }
        if self.step == Step::Ask {
            let mark = Rect::new(TICK.x, TICK.y + 6.0, 18.0, 18.0);
            if self.tick {
                c.round(mark, 5.0, ink);
                c.icon_small(glyph::CHECK, mark, rgb(0xF4FBE4));
            } else {
                c.outline(mark, 5.0, ink.alpha(0.5));
            }
            c.text(if install { "Put Frog on the desktop" } else { "Also delete my browsing data" }, Rect::new(TICK.x + 28.0, TICK.y, 250.0, TICK.h), Font::Body, ink, Align::Left);
        }
        if self.step != Step::Busy {
            if self.hover == Hit::Close {
                c.round(CLOSE, 9.0, ink.alpha(0.1));
            }
            c.icon_small(glyph::CLOSE, CLOSE, ink);
        }
        c.text(&format!("Version {}", env!("CARGO_PKG_VERSION")), Rect::new(60.0, 456.0, 200.0, 20.0), Font::Small, ink.alpha(0.5), Align::Left);
    }

    fn go(&mut self, hwnd: HWND) {
        match self.step {
            Step::Ask | Step::Failed(_) => {
                self.step = Step::Busy;
                self.shown = 0.0;
                PROGRESS.store(0, Ordering::Relaxed);
                let (mode, tick, target) = (self.mode, self.tick, hwnd.0 as isize);
                std::thread::spawn(move || {
                    unsafe {
                        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                    }
                    let p = Places::new();
                    let r = match mode {
                        Mode::Install => install(&p, tick, &|n| PROGRESS.store(n, Ordering::Relaxed)),
                        Mode::Uninstall => uninstall(&p, tick),
                    };
                    PROGRESS.store(100, Ordering::Relaxed);
                    let r = Box::into_raw(Box::new(r)) as isize;
                    unsafe {
                        let _ = PostMessageW(Some(HWND(target as *mut _)), WM_FINISHED, WPARAM(0), LPARAM(r));
                    }
                });
            }
            Step::Done => {
                if self.mode == Mode::Install {
                    let _ = Command::new(Places::new().exe()).spawn();
                }
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
            Step::Busy => {}
        }
    }
}

pub fn wrap(text: &str, max: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    for word in text.split_whitespace() {
        let last = lines.last_mut().unwrap();
        if !last.is_empty() && last.chars().count() + word.chars().count() >= max {
            lines.push(word.into());
        } else {
            if !last.is_empty() {
                last.push(' ');
            }
            last.push_str(word);
        }
    }
    lines
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let this = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Window;
    if this.is_null() {
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    let dpi = GetDpiForWindow(hwnd).max(96);
    let k = 96.0 / dpi as f32;
    let (x, y) = (lp.0 as i16 as f32 * k, (lp.0 >> 16) as i16 as f32 * k);
    let redraw = || {
        let _ = InvalidateRect(Some(hwnd), None, false);
    };
    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let _ = (*this).gfx.paint(hdc, ps.rcPaint, dpi, |c| (*this).paint(c));
            let _ = EndPaint(hwnd, &ps);
        }
        WM_TIMER => {
            let real = PROGRESS.load(Ordering::Relaxed) as f32;
            (*this).shown += (real - (*this).shown) * 0.2;
            redraw();
        }
        WM_MOUSEMOVE => {
            let hit = (*this).hit(x, y);
            if (*this).hover != hit {
                (*this).hover = hit;
                redraw();
            }
        }
        WM_LBUTTONDOWN if (*this).hit(x, y) == Hit::None => {
            // The window has no title bar, so any empty spot moves it.
            let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
            SendMessageW(hwnd, WM_NCLBUTTONDOWN, Some(WPARAM(HTCAPTION as usize)), Some(lp));
        }
        WM_LBUTTONUP => match (*this).hit(x, y) {
            Hit::Go => {
                (*this).go(hwnd);
                redraw();
            }
            Hit::Tick => {
                (*this).tick = !(*this).tick;
                redraw();
            }
            Hit::Close => {
                let _ = DestroyWindow(hwnd);
            }
            Hit::None => {}
        },
        WM_KEYDOWN if wp.0 == 13 => {
            (*this).go(hwnd);
            redraw();
        }
        WM_KEYDOWN if wp.0 == 32 && (*this).step == Step::Ask => {
            (*this).tick = !(*this).tick;
            redraw();
        }
        WM_KEYDOWN if wp.0 == 27 && (*this).step != Step::Busy => {
            let _ = DestroyWindow(hwnd);
        }
        WM_FINISHED => {
            let r = *Box::from_raw(lp.0 as *mut std::result::Result<(), String>);
            (*this).step = match r {
                Ok(()) => Step::Done,
                Err(e) => Step::Failed(e),
            };
            redraw();
        }
        WM_CLOSE if (*this).step == Step::Busy => {}
        WM_DESTROY => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Box::from_raw(this));
            PostQuitMessage(0);
        }
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

