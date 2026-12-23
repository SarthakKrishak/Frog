#![windows_subsystem = "windows"]

mod access;
mod ai;
mod app;
mod budget;
mod card;
mod dispatch;
mod ext;
mod field;
mod import;
mod gfx;
mod keys;
mod keep;
mod net;
mod pages;
mod peek;
mod popup;
mod provider;
mod setup;
mod shield;
mod store;
mod teach;
mod theme;
mod update;
mod usage;
mod util;
mod video;
mod voice;
mod web;
mod window;

use std::path::PathBuf;

use windows::core::{w, Result, HSTRING};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::{SetDefaultDllDirectories, SetDllDirectoryW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows::Win32::System::Threading::{CreateMutexW, OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
use windows::Win32::UI::WindowsAndMessaging::*;

struct Args {
    url: Option<String>,
    private: bool,
    profile: Option<PathBuf>,
    /// The older Frog this one takes over from after an update, by process id.
    after: Option<u32>,
}

fn parse_args(args: impl Iterator<Item = String>) -> Args {
    let mut out = Args { url: None, private: false, profile: None, after: None };
    for a in args {
        if a == "--private" {
            out.private = true;
        } else if let Some(dir) = a.strip_prefix("--profile-dir=") {
            out.profile = Some(PathBuf::from(dir));
        } else if let Some(id) = a.strip_prefix("--after=") {
            out.after = id.parse().ok();
        } else if !a.starts_with("--") {
            out.url = Some(a);
        }
    }
    out
}

fn default_profile() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("Frog")
}

fn fail(text: &str) {
    unsafe {
        MessageBoxW(None, &HSTRING::from(text), w!("Frog"), MB_ICONERROR | MB_OK);
    }
}

fn main() {
    unsafe {
        // Files Windows is asked for later come from its own folder too, not from where Frog lies.
        let _ = SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32);
        let _ = SetDllDirectoryW(w!(""));
    }
    let raw: Vec<String> = std::env::args().skip(1).collect();
    if let Some(mode) = setup::wanted(&raw) {
        let quiet = raw.iter().any(|a| a == "--quiet");
        if let Err(e) = setup::run(mode, quiet, raw.iter().any(|a| a == "--update")) {
            if !quiet {
                fail(&e);
            }
            std::process::exit(1);
        }
        return;
    }
    let args = parse_args(std::env::args().skip(1));
    let dir = args.profile.clone().unwrap_or_else(default_profile);
    if let Err(e) = run(args, dir) {
        fail(&format!("Frog couldn't start.\n\n{e}"));
    }
}

/// Lets the older Frog finish saving and closing first.
fn wait_for(id: u32) {
    unsafe {
        if let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, id) {
            WaitForSingleObject(process, 15_000);
            let _ = CloseHandle(process);
        }
    }
}

fn run(args: Args, dir: PathBuf) -> std::result::Result<(), String> {
    if let Some(id) = args.after {
        wait_for(id);
    }
    let text = |e: windows::core::Error| e.message();
    // One process per profile: a second launch hands over what it was asked to open.
    let name = HSTRING::from(format!("Frog:{}", dir.to_string_lossy().to_lowercase()));
    let mutex_name = HSTRING::from(name.to_string().replace('\\', "/"));
    let _mutex = unsafe { CreateMutexW(None, false, &mutex_name) }.map_err(text)?;
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS && hand_over(&name, &args) {
        return Ok(());
    }

    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().map_err(text)?;
        let _ = SetCurrentProcessExplicitAppUserModelID(w!("Frog.Browser"));
    }
    start(&name, args, dir)?;

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    app::uninstall();
    Ok(())
}

fn start(name: &HSTRING, args: Args, dir: PathBuf) -> std::result::Result<(), String> {
    let register = || -> Result<()> {
        dispatch::init(name)?;
        window::register()?;
        peek::register()?;
        card::register()?;
        update::register()?;
        popup::register()
    };
    register().map_err(|e| e.message())?;
    app::install(app::App::new(dir)?);
    dispatch::on_open_request(|arg| {
        app::try_with(|a| a.on_second_launch(&arg));
    });
    app::with(move |a| {
        let url = args.url.map(|u| util::resolve_input(&u, a.settings.search_template()));
        a.start(url, args.private, args.after.is_some());
    });
    Ok(())
}

/// Passes the request to the running process. False if it doesn't answer.
fn hand_over(name: &HSTRING, args: &Args) -> bool {
    let url = args.url.as_deref().unwrap_or_default();
    let text = if args.private { format!("--private {url}") } else { url.to_string() };
    for _ in 0..40 {
        unsafe {
            if let Ok(hwnd) = FindWindowExW(Some(HWND_MESSAGE), None, dispatch::CLASS, name) {
                let _ = AllowSetForegroundWindow(ASFW_ANY);
                let data = COPYDATASTRUCT { dwData: 1, cbData: text.len() as u32, lpData: text.as_ptr() as *mut _ };
                let mut result = 0;
                let sent = SendMessageTimeoutW(hwnd, WM_COPYDATA, WPARAM(0), LPARAM(&data as *const _ as isize), SMTO_ABORTIFHUNG, 3000, Some(&mut result));
                return sent.0 != 0 && result == 1;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments() {
        let parse = |a: &[&str]| parse_args(a.iter().map(|s| s.to_string()));
        let a = parse(&["--private", "--profile-dir=C:\\p", "https://a.test/"]);
        assert!(a.private && a.profile == Some(PathBuf::from("C:\\p")) && a.url.as_deref() == Some("https://a.test/"));
        assert!(parse(&["--unknown"]).url.is_none());
        assert!(parse(&["--after=12"]).after == Some(12) && parse(&["--after=x"]).after.is_none());
    }
}
