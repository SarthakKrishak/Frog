//! Keeps Frog under a share of the processor. Windows can hold a process to a share of the
//! whole computer; pages get what the rest of Frog leaves over, those being watched or heard
//! first. Nothing runs while no limit is set.

use std::collections::HashMap;

use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::System::JobObjects::*;
use windows::Win32::System::Threading::*;

use crate::app::{self, App};
use crate::dispatch::{after, cancel};
use crate::usage;

/// How often to look, and when nothing has been near the limit.
const BUSY_MS: u32 = 2000;
const CALM_MS: u32 = 4000;
/// Nothing is held to less than this, or it would never finish anything.
const LEAST: f64 = 0.005;
/// A page that uses less of its cap than this isn't held back by it. A held page often gets
/// less than its cap, since its threads wait for each other.
const CALM: f64 = 0.3;
const CALM_LOOKS: u8 = 3;

/// What one page's process takes from the computer, from 0 to 1.
#[derive(Clone, Copy, Debug)]
pub struct Load {
    pub pid: u32,
    /// Tells a reused process number from the process that had it before.
    pub born: u64,
    pub cpu: f64,
    /// Someone is watching or listening to it.
    pub seen: bool,
}

/// A process that has been held at some point. It can't leave its job again, but the job's
/// limit can be lifted.
struct Held {
    job: HANDLE,
    born: u64,
    cap: Option<f64>,
    /// What to multiply the cap with for Windows. It reckons with the processor's usual
    /// speed, so a laptop that has sped up or slowed down gets more or less than it was told.
    trim: f64,
    /// How many looks in a row it has hardly used what it's allowed.
    calm: u8,
}

#[derive(Default)]
pub struct State {
    held: HashMap<u32, Held>,
    timer: Option<usize>,
}

impl State {
    pub fn is_held(&self, pid: u32) -> bool {
        self.held.get(&pid).is_some_and(|h| h.cap.is_some())
    }

    pub fn any(&self) -> bool {
        self.held.values().any(|h| h.cap.is_some())
    }

    fn lift(&mut self) {
        for (_, h) in self.held.drain() {
            // A job outlives its handle for as long as it has a process in it.
            let _ = limit(h.job, None);
            unsafe {
                let _ = CloseHandle(h.job);
            }
        }
    }
}

impl Drop for State {
    fn drop(&mut self) {
        if let Some(t) = self.timer.take() {
            cancel(t);
        }
        self.lift();
    }
}

/// Divides `room` between pages. With each comes the cap that holds it back, if one does.
/// `None` lets a page run freely.
fn divide(room: f64, pages: &[(Load, Option<f64>)]) -> Vec<Option<f64>> {
    // A page that's held back wants more than it got, and there's no telling how much.
    let want: Vec<f64> = pages.iter().map(|(l, cap)| match cap {
        Some(c) => c * 2.0,
        None => l.cpu * 1.2,
    }).collect();
    if want.iter().sum::<f64>() <= room {
        return vec![None; pages.len()];
    }
    let weight = |i: usize| if pages[i].0.seen { 5.0 } else { 1.0 };
    let mut out = vec![None; pages.len()];
    let mut open: Vec<usize> = (0..pages.len()).collect();
    let mut left = room;
    // Those that want less than their share get it, and leave the rest to the others.
    loop {
        let level = left.max(0.0) / open.iter().map(|&i| weight(i)).sum::<f64>().max(1.0);
        let Some(at) = open.iter().position(|&i| want[i] <= level * weight(i)) else {
            for &i in &open {
                out[i] = Some((level * weight(i)).max(LEAST));
            }
            return out;
        };
        left -= want[open.remove(at)];
    }
}

fn limit(job: HANDLE, cap: Option<f64>) -> windows::core::Result<()> {
    let mut info = JOBOBJECT_CPU_RATE_CONTROL_INFORMATION::default();
    if let Some(c) = cap {
        info.ControlFlags = JOB_OBJECT_CPU_RATE_CONTROL_ENABLE | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP;
        info.Anonymous.CpuRate = (c * 10_000.0).round().clamp(1.0, 10_000.0) as u32;
    }
    unsafe { SetInformationJobObject(job, JobObjectCpuRateControlInformation, &info as *const _ as *const _, size_of_val(&info) as u32) }
}

fn hold(pid: u32) -> windows::core::Result<HANDLE> {
    unsafe {
        let process = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, false, pid)?;
        let job = CreateJobObjectW(None, PCWSTR::null()).and_then(|job| {
            AssignProcessToJobObject(job, process).map(|_| job).inspect_err(|_| {
                let _ = CloseHandle(job);
            })
        });
        let _ = CloseHandle(process);
        job
    }
}

/// Starts keeping to the limit in the settings, or stops if there is none.
pub fn watch(app: &mut App) {
    if let Some(t) = app.budget.timer.take() {
        cancel(t);
    }
    if app.settings.cpu_limit == 0 {
        return app.budget.lift();
    }
    look(app);
}

fn look(app: &mut App) {
    let room = app.settings.cpu_limit as f64 / 100.0;
    let used = usage::total(app);
    let near = app.budget.any() || used > room * 0.7;
    if near {
        // Which page is in which process changes as people browse.
        usage::loads(app, |a, others, loads| keep(a, others, &loads));
    }
    app.budget.timer = Some(after(if near { BUSY_MS } else { CALM_MS }, || {
        app::try_with(|a| {
            a.budget.timer = None;
            if a.settings.cpu_limit != 0 {
                look(a);
            }
        });
    }));
}

fn keep(app: &mut App, others: f64, loads: &[Load]) {
    let limit_at = app.settings.cpu_limit as f64 / 100.0;
    if limit_at == 0.0 {
        return;
    }
    let held = &mut app.budget.held;
    held.retain(|pid, h| {
        let still = loads.iter().any(|l| l.pid == *pid && l.born == h.born);
        if !still {
            unsafe {
                let _ = limit(h.job, None);
                let _ = CloseHandle(h.job);
            }
        }
        still
    });
    // Drawing and networking are shared by every page and can't be held, but they calm down
    // with the pages that keep them busy.
    let room = (limit_at - others).max(limit_at / 4.0);
    let pages: Vec<_> = loads.iter().map(|l| {
        let Some((h, c)) = held.get_mut(&l.pid).and_then(|h| h.cap.map(|c| (h, c))) else { return (*l, None) };
        if l.cpu < c * CALM {
            h.calm += 1;
        } else {
            h.calm = 0;
            h.trim = (h.trim * (c / l.cpu).clamp(0.75, 1.25)).clamp(0.3, 2.0);
        }
        (*l, Some(c).filter(|_| h.calm < CALM_LOOKS))
    }).collect();
    for ((l, _), cap) in pages.iter().zip(divide(room, &pages)) {
        if !held.contains_key(&l.pid) {
            if cap.is_none() {
                continue;
            }
            let Ok(job) = hold(l.pid) else { continue };
            held.insert(l.pid, Held { job, born: l.born, cap: None, trim: 0.85, calm: 0 });
        }
        if let Some(h) = held.get_mut(&l.pid) {
            if h.cap.is_none() && cap.is_none() {
                continue;
            }
            if limit(h.job, cap.map(|c| c * h.trim)).is_ok() {
                (h.cap, h.calm) = (cap, if cap.is_none() { 0 } else { h.calm });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(cpu: f64, seen: bool, cap: Option<f64>) -> (Load, Option<f64>) {
        (Load { pid: 1, born: 0, cpu, seen }, cap)
    }

    #[test]
    fn pages_share_what_there_is() {
        assert_eq!(divide(0.2, &[page(0.05, true, None), page(0.05, false, None)]), [None, None], "nothing is held for no reason");
        let got = divide(0.18, &[page(0.3, true, None), page(0.3, false, None), page(0.001, false, None)]);
        let (seen, hidden) = (got[0].unwrap(), got[1].unwrap());
        assert!(seen > hidden * 4.9 && seen + hidden <= 0.18, "what's being watched comes first: {got:?}");
        assert_eq!(got[2], None, "a quiet page is left alone");
    }

    #[test]
    fn a_page_that_is_held_back_stays_held() {
        assert_eq!(divide(0.2, &[page(0.08, true, Some(0.2))]), [Some(0.2)], "even when it gets less than its cap");
        assert_eq!(divide(0.2, &[page(0.02, true, None)]), [None]);
        assert!(divide(-1.0, &[page(0.5, false, None)])[0].unwrap() >= LEAST);
    }

    #[test]
    fn windows_keeps_a_process_to_its_share() {
        // A process of its own that does nothing but work.
        let mut busy = std::process::Command::new("powershell").args(["-NoProfile", "-Command", "while(1){}"]).spawn().unwrap();
        let time = |id: u32| usage::read_process(id).unwrap().1 as f64 / 1e7;
        let job = hold(busy.id()).unwrap();
        limit(job, Some(0.02)).unwrap();
        let (from, at) = (time(busy.id()), std::time::Instant::now());
        std::thread::sleep(std::time::Duration::from_secs(2));
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
        let share = (time(busy.id()) - from) / at.elapsed().as_secs_f64() / cores;
        busy.kill().unwrap();
        unsafe { CloseHandle(job).unwrap() };
        assert!(share < 0.035, "{share}");
    }
}
