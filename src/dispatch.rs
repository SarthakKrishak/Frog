//! Runs closures on the UI thread: from workers, after a delay, or once the current
//! message has unwound. Everything is driven by posted messages, so idle costs nothing.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::Mutex;

use windows::core::{w, Result, HSTRING};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

type Job = Box<dyn FnOnce()>;
type RemoteJob = Box<dyn FnOnce() + Send>;

const WM_RUN: u32 = WM_APP + 1;

static WINDOW: AtomicIsize = AtomicIsize::new(0);
static REMOTE: Mutex<Vec<RemoteJob>> = Mutex::new(Vec::new());

thread_local! {
    static LOCAL: RefCell<VecDeque<Job>> = RefCell::default();
    static TIMERS: RefCell<HashMap<usize, Job>> = RefCell::default();
    static NEXT_TIMER: Cell<usize> = const { Cell::new(1) };
    static BUSY: Cell<fn() -> bool> = const { Cell::new(|| false) };
    static ON_OPEN: RefCell<Option<Box<dyn Fn(String)>>> = RefCell::default();
}

/// The timer that comes back for work which arrived while the app was busy.
const RETRY: usize = usize::MAX;
const RETRY_MS: u32 = 8;

pub const CLASS: windows::core::PCWSTR = w!("FrogDispatch");

/// `name` identifies the profile, so a second launch can find this process.
pub fn init(name: &HSTRING) -> Result<()> {
    unsafe {
        let instance = GetModuleHandleW(None)?.into();
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), hInstance: instance, lpszClassName: CLASS, ..Default::default() });
        let hwnd = CreateWindowExW(Default::default(), CLASS, name, Default::default(), 0, 0, 0, 0, Some(HWND_MESSAGE), None, Some(instance), None)?;
        WINDOW.store(hwnd.0 as isize, Ordering::Release);
    }
    Ok(())
}

/// Tells the queue how to see that the app is in use. Engine calls can deliver messages from
/// inside themselves, and a job run at that moment couldn't reach the app and would be lost.
pub fn wait_while(busy: fn() -> bool) {
    BUSY.with(|b| b.set(busy));
}

fn is_busy() -> bool {
    BUSY.with(|b| b.get())()
}

pub fn on_open_request(f: impl Fn(String) + 'static) {
    ON_OPEN.with(|o| *o.borrow_mut() = Some(Box::new(f)));
}

fn hwnd() -> HWND {
    HWND(WINDOW.load(Ordering::Acquire) as *mut _)
}

fn wake() {
    unsafe {
        let _ = PostMessageW(Some(hwnd()), WM_RUN, WPARAM(0), LPARAM(0));
    }
}

/// A window's handle, for carrying through a worker and back.
#[derive(Clone, Copy)]
pub struct Handle(isize);

impl Handle {
    pub fn new(hwnd: HWND) -> Self {
        Self(hwnd.0 as isize)
    }

    pub fn get(self) -> HWND {
        HWND(self.0 as *mut _)
    }
}

/// Runs `f` on the UI thread. Callable from any thread.
pub fn from_worker(f: impl FnOnce() + Send + 'static) {
    REMOTE.lock().unwrap_or_else(|e| e.into_inner()).push(Box::new(f));
    wake();
}

/// Runs `f` after the current message. UI thread only.
pub fn later(f: impl FnOnce() + 'static) {
    let was_empty = LOCAL.with(|q| {
        let mut q = q.borrow_mut();
        q.push_back(Box::new(f));
        q.len() == 1
    });
    if was_empty {
        wake();
    }
}

/// Runs `f` once after roughly `ms`. The tolerance lets Windows batch the wake-up with others.
pub fn after(ms: u32, f: impl FnOnce() + 'static) -> usize {
    let id = NEXT_TIMER.with(|n| n.replace(n.get() + 1));
    TIMERS.with(|t| t.borrow_mut().insert(id, Box::new(f)));
    unsafe { SetCoalescableTimer(Some(hwnd()), id, ms, None, if ms >= 1000 { ms / 4 } else { 0 }) };
    id
}

pub fn cancel(id: usize) {
    if TIMERS.with(|t| t.borrow_mut().remove(&id)).is_some() {
        unsafe {
            let _ = KillTimer(Some(hwnd()), id);
        }
    }
}

fn drain() {
    if is_busy() {
        // Not another message: the call that is pumping them would spin on it.
        unsafe { SetTimer(Some(hwnd()), RETRY, RETRY_MS, None) };
        return;
    }
    let remote = std::mem::take(&mut *REMOTE.lock().unwrap_or_else(|e| e.into_inner()));
    for job in remote {
        job();
    }
    // Only what is queued now: jobs that queue more jobs must not starve input.
    for _ in 0..LOCAL.with(|q| q.borrow().len()) {
        let Some(job) = LOCAL.with(|q| q.borrow_mut().pop_front()) else { break };
        job();
    }
    if LOCAL.with(|q| !q.borrow().is_empty()) {
        wake();
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_RUN => drain(),
        WM_TIMER if wp.0 == RETRY => {
            let _ = KillTimer(Some(hwnd), RETRY);
            drain();
        }
        WM_TIMER if is_busy() => {
            SetTimer(Some(hwnd), wp.0, RETRY_MS, None);
        }
        WM_TIMER => {
            let _ = KillTimer(Some(hwnd), wp.0);
            if let Some(job) = TIMERS.with(|t| t.borrow_mut().remove(&wp.0)) {
                job();
            }
        }
        WM_COPYDATA => {
            let data = &*(lp.0 as *const windows::Win32::System::DataExchange::COPYDATASTRUCT);
            if data.lpData.is_null() || data.cbData > 64 << 10 {
                return LRESULT(0);
            }
            let bytes = std::slice::from_raw_parts(data.lpData as *const u8, data.cbData as usize);
            let text = String::from_utf8_lossy(bytes).into_owned();
            later(move || ON_OPEN.with(|o| o.borrow().as_ref().map(|f| f(text)).unwrap_or(())));
            return LRESULT(1);
        }
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    fn pump(ms: u64) {
        let end = Instant::now() + Duration::from_millis(ms);
        let mut msg = MSG::default();
        while Instant::now() < end {
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                unsafe { DispatchMessageW(&msg) };
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn work_that_arrives_while_busy_is_kept() {
        thread_local!(static HELD: Cell<bool> = const { Cell::new(true) });
        init(&HSTRING::from("frog-dispatch-test")).unwrap();
        wait_while(|| HELD.with(|h| h.get()));
        let ran = Rc::new(RefCell::new(Vec::new()));
        for (i, delay) in [(1, None), (2, None), (3, Some(1))] {
            let ran = ran.clone();
            let job = move || ran.borrow_mut().push(i);
            match delay {
                None => later(job),
                Some(ms) => drop(after(ms, job)),
            }
        }
        pump(60);
        assert!(ran.borrow().is_empty(), "ran while the app was in use");
        HELD.with(|h| h.set(false));
        pump(120);
        ran.borrow_mut().sort();
        assert_eq!(*ran.borrow(), [1, 2, 3]);
        pump(40);
        assert_eq!(ran.borrow().len(), 3, "each runs once");
    }
}
