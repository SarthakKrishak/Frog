//! What Frog takes from the computer, process by process, put in terms of the pages and
//! parts people know. A slow check looks for anything that hogs the processor or memory and
//! marks the toolbar button; the panel reads every second, but only while it's open.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::GetProcessExtendedInfosCompletedHandler;
use windows::core::{Interface, BOOL};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap;
use windows::Win32::System::ProcessStatus::*;
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::*;

use crate::app::{self, App, Cmd, TabCmd, TabId};
use crate::budget::Load;
use crate::dispatch::{after, cancel, later};
use crate::ext;
use crate::gfx::{Align, Canvas, Font, Rect};
use crate::popup;
use crate::theme::Theme;
use crate::util::short_host;
use crate::window::{self, glyph, group_digits, site_glyph};

/// How often to look while the panel is closed, and when nothing of Frog is on screen.
const WATCH_MS: u32 = 10_000;
const WATCH_HIDDEN_MS: u32 = 60_000;
/// Something has to be busy this long before it's called out.
const SUSTAINED: Duration = Duration::from_secs(5);
/// What the figures in the panel are averaged over.
const SHOWN: Duration = Duration::from_millis(1800);
/// How busy the whole computer is when it has nothing left to give.
const FULL: f64 = 0.85;

const MB: u64 = 1 << 20;

/// How many processor cores' worth of work is too much for one thing: a twentieth of the
/// computer, but never less than twice what smooth video needs, nor more than one runaway
/// script can use. A hot laptop may give such a script less than half a core. On a computer
/// that is `full`, less already hurts and nothing gets what it asks for.
fn heavy_cores(cores: f64, full: bool) -> f64 {
    (cores / 20.0).clamp(0.35, 0.8) * if full { 0.7 } else { 1.0 }
}

/// More memory than this in one place is worth pointing out: an eighth of the computer's.
fn heavy_memory(ram: u64) -> u64 {
    (ram / 8).clamp(600 * MB, 2048 * MB)
}

// ---- Reading ---------------------------------------------------------------------------------

/// Which part of the browser a process is.
#[derive(Clone, PartialEq, Debug)]
enum Part {
    Frog,
    Engine,
    Graphics,
    Network,
    Sound,
    Helper,
    Extensions,
    /// Runs pages. Which ones is known only once the engine has said so.
    Pages,
}

struct Proc {
    part: Part,
    /// Tells a reused process number from the process that had it before.
    born: u64,
    /// Processor time used so far, in 100 ns units, at a few moments.
    times: VecDeque<(Instant, u64)>,
    mem: u64,
}

/// The frames a process draws: each one's page, and whether it is that page's main frame.
type Frames = HashMap<u32, Vec<(u32, bool)>>;

#[derive(Default)]
pub struct State {
    procs: HashMap<u32, Proc>,
    frames: Frames,
    /// The whole computer's (busy, total) processor time.
    system: VecDeque<(Instant, u64, u64)>,
    /// What is using too much right now.
    flagged: Vec<Owner>,
    timer: Option<usize>,
    pub closed_at: Option<Instant>,
}

impl State {
    pub fn is_flagged(&self) -> bool {
        !self.flagged.is_empty()
    }
}

impl Drop for State {
    fn drop(&mut self) {
        if let Some(t) = self.timer.take() {
            cancel(t);
        }
    }
}

fn ticks(t: FILETIME) -> u64 {
    (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64
}

/// When a process started, its processor time so far, and the memory only it uses.
pub fn read_process(pid: u32) -> Option<(u64, u64, u64)> {
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let (mut born, mut gone, mut kernel, mut user) = Default::default();
        let timed = GetProcessTimes(p, &mut born, &mut gone, &mut kernel, &mut user).is_ok();
        let mut m = PROCESS_MEMORY_COUNTERS_EX2 { cb: size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32, ..Default::default() };
        let sized = GetProcessMemoryInfo(p, &mut m as *mut _ as *mut _, m.cb).is_ok();
        let _ = CloseHandle(p);
        (timed && sized).then(|| (ticks(born), ticks(kernel) + ticks(user), m.PrivateWorkingSetSize as u64))
    }
}

#[link(name = "ntdll")]
extern "system" {
    fn NtQueryInformationProcess(process: HANDLE, class: i32, out: *mut u8, len: u32, needed: *mut u32) -> i32;
}

/// The command line a process was started with, which says what it is for.
fn command_line(pid: u32) -> String {
    const PROCESS_COMMAND_LINE: i32 = 60;
    unsafe {
        let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return String::new() };
        // A counted string: its length in bytes, then after the header the text itself.
        let mut buf = vec![0u64; 8192];
        let mut needed = 0;
        let ok = NtQueryInformationProcess(p, PROCESS_COMMAND_LINE, buf.as_mut_ptr() as *mut u8, (buf.len() * 8) as u32, &mut needed) >= 0;
        let _ = CloseHandle(p);
        if !ok {
            return String::new();
        }
        let bytes = (buf[0] & 0xFFFF) as usize;
        let text = std::slice::from_raw_parts((buf.as_ptr() as *const u8).add(16) as *const u16, (bytes / 2).min(buf.len() * 4 - 8));
        String::from_utf16_lossy(text)
    }
}

fn part_of(kind: COREWEBVIEW2_PROCESS_KIND, pid: u32) -> Part {
    match kind {
        COREWEBVIEW2_PROCESS_KIND_BROWSER => Part::Engine,
        COREWEBVIEW2_PROCESS_KIND_GPU => Part::Graphics,
        COREWEBVIEW2_PROCESS_KIND_RENDERER if command_line(pid).contains("--extension-process") => Part::Extensions,
        COREWEBVIEW2_PROCESS_KIND_RENDERER => Part::Pages,
        COREWEBVIEW2_PROCESS_KIND_UTILITY => {
            let line = command_line(pid);
            if line.contains("network.mojom") {
                Part::Network
            } else if line.contains("audio.mojom") {
                Part::Sound
            } else {
                Part::Helper
            }
        }
        _ => Part::Helper,
    }
}

/// How busy something was since `at_least` ago, from its time counter. `None` until two
/// readings are far enough apart.
fn rate(times: &VecDeque<(Instant, u64)>, at_least: Duration) -> Option<f64> {
    let &(now, last) = times.back()?;
    let &(then, first) = times.iter().rev().find(|t| now - t.0 >= at_least)?;
    Some(last.saturating_sub(first) as f64 / 1e7 / (now - then).as_secs_f64())
}

fn remember(times: &mut VecDeque<(Instant, u64)>, now: Instant, value: u64) {
    // A few quick calls in a row would leave too little time between readings.
    if times.back().is_some_and(|t| now - t.0 < Duration::from_millis(300)) {
        return;
    }
    times.push_back((now, value));
    while times.len() > 2 && now - times[1].0 >= SUSTAINED {
        times.pop_front();
    }
}

fn cores() -> f64 {
    std::thread::available_parallelism().map_or(1, |n| n.get()) as f64
}

/// (in use, installed), in bytes.
fn computer_memory() -> (u64, u64) {
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    let _ = unsafe { GlobalMemoryStatusEx(&mut m) };
    (m.ullTotalPhys - m.ullAvailPhys, m.ullTotalPhys)
}

/// Takes a reading of every process Frog has.
fn read(app: &mut App) {
    let now = Instant::now();
    let mut found = vec![(std::process::id(), None)];
    if let Some(env) = app.engine().and_then(|e| e.cast::<ICoreWebView2Environment8>().ok()) {
        unsafe {
            if let Ok(list) = env.GetProcessInfos() {
                let mut n = 0;
                let _ = list.Count(&mut n);
                for p in (0..n).filter_map(|i| list.GetValueAtIndex(i).ok()) {
                    let (mut pid, mut kind) = (0, COREWEBVIEW2_PROCESS_KIND_UTILITY);
                    if p.ProcessId(&mut pid).is_ok() && p.Kind(&mut kind).is_ok() {
                        found.push((pid as u32, Some(kind)));
                    }
                }
            }
        }
    }
    let u = &mut app.usage;
    u.procs.retain(|pid, _| found.iter().any(|f| f.0 == *pid));
    for (pid, kind) in found {
        let Some((born, time, mem)) = read_process(pid) else {
            u.procs.remove(&pid);
            continue;
        };
        if u.procs.get(&pid).is_none_or(|p| p.born != born) {
            let part = kind.map_or(Part::Frog, |k| part_of(k, pid));
            u.procs.insert(pid, Proc { part, born, times: VecDeque::new(), mem });
        }
        if let Some(p) = u.procs.get_mut(&pid) {
            p.mem = mem;
            remember(&mut p.times, now, time);
        }
    }
    let (mut idle, mut kernel, mut user) = Default::default();
    if unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.is_ok() {
        // Kernel time includes idling.
        let total = ticks(kernel) + ticks(user);
        if u.system.back().is_none_or(|s| now - s.0 >= Duration::from_millis(300)) {
            u.system.push_back((now, total - ticks(idle), total));
        }
        while u.system.len() > 2 && now - u.system[1].0 >= SHOWN {
            u.system.pop_front();
        }
    }
}

/// The whole computer's processor use, from 0 to 1.
fn computer_cpu(u: &State) -> Option<f64> {
    let (a, b) = (u.system.front()?, u.system.back()?);
    (b.2 > a.2).then(|| b.1.saturating_sub(a.1) as f64 / (b.2 - a.2) as f64)
}

/// Asks the engine which process draws which frame, then runs `done`.
fn ask_frames(app: &App, done: impl FnOnce(&mut App) + 'static) {
    let Some(env) = app.engine().and_then(|e| e.cast::<ICoreWebView2Environment13>().ok()) else { return };
    let handler = GetProcessExtendedInfosCompletedHandler::create(Box::new(move |_, list| {
        let frames = list.map(|l| read_frames(&l)).unwrap_or_default();
        later(move || {
            app::try_with(|a| {
                a.usage.frames = frames;
                done(a);
            });
        });
        Ok(())
    }));
    let _ = unsafe { env.GetProcessExtendedInfos(&handler) };
}

fn read_frames(list: &ICoreWebView2ProcessExtendedInfoCollection) -> Frames {
    let id_of = |f: &ICoreWebView2FrameInfo2| {
        let mut id = 0;
        unsafe { f.FrameId(&mut id) }.map(|_| id)
    };
    let mut out = Frames::new();
    unsafe {
        let mut n = 0;
        let _ = list.Count(&mut n);
        for info in (0..n).filter_map(|i| list.GetValueAtIndex(i).ok()) {
            let mut pid = 0;
            if info.ProcessInfo().and_then(|p| p.ProcessId(&mut pid)).is_err() {
                continue;
            }
            let Ok(frames) = info.AssociatedFrameInfos().and_then(|f| f.GetIterator()) else { continue };
            let mut here = Vec::new();
            let mut more = BOOL(0);
            while frames.HasCurrent(&mut more).is_ok() && more.as_bool() {
                if let Ok(frame) = frames.GetCurrent().and_then(|f| f.cast::<ICoreWebView2FrameInfo2>()) {
                    let own = id_of(&frame);
                    let mut top = frame;
                    while let Some(up) = top.ParentFrameInfo().ok().and_then(|p| p.cast::<ICoreWebView2FrameInfo2>().ok()) {
                        top = up;
                    }
                    if let (Ok(own), Ok(top)) = (own, id_of(&top)) {
                        here.push((top, own == top));
                    }
                }
                if frames.MoveNext(&mut more).is_err() {
                    break;
                }
            }
            out.insert(pid as u32, here);
        }
    }
    out
}

// ---- Making sense of it -------------------------------------------------------------------------

/// Where a process's use is counted.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
enum Owner {
    /// One process can hold several pages, usually of the same site.
    Tabs(Vec<TabId>),
    /// Frames, mostly of ads and players, that several pages have in common.
    Shared,
    Extensions,
    Spare,
    Frog,
    Engine,
    Graphics,
    Network,
    Sound,
    Helper,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Flag {
    Cpu,
    Memory,
}

#[derive(Clone, Debug, PartialEq)]
struct Use {
    owner: Owner,
    /// Share of the whole computer's processor, from 0 to 1. `None` until it's been measured.
    cpu: Option<f64>,
    mem: u64,
    flag: Option<Flag>,
    held: bool,
}

/// One process, ready to be counted.
struct Taken {
    pid: u32,
    part: Part,
    /// In cores: now, and over the last few seconds.
    now: Option<f64>,
    lately: Option<f64>,
    mem: u64,
    /// Slowed down to keep Frog under its limit.
    held: bool,
}

/// The computer it all runs on.
struct Computer {
    cores: f64,
    full: bool,
    ram: u64,
}

/// Adds processes up by owner. `tab_of` finds the tab with a given main frame, and what
/// `was` flagged stays so until it has calmed down well below the limit. Pages that are
/// `quiet`, neither seen nor heard, have less reason to be busy and are allowed half.
fn add_up(taken: &[Taken], frames: &Frames, tab_of: &HashMap<u32, TabId>, computer: &Computer, was: &[Owner], quiet: &HashSet<TabId>) -> Vec<Use> {
    let none = Vec::new();
    let of = |pid: &u32| frames.get(pid).unwrap_or(&none);
    let tabs = |pid: &u32, main_only: bool| {
        let mut ids: Vec<TabId> = of(pid).iter().filter(|f| f.1 || !main_only).filter_map(|f| tab_of.get(&f.0).copied()).collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    };
    // A page that is just moving to another process can have a main frame in both.
    let mut homes: Vec<Vec<TabId>> = Vec::new();
    for t in taken.iter().filter(|t| t.part == Part::Pages) {
        let mut home = tabs(&t.pid, true);
        if home.is_empty() {
            continue;
        }
        homes.retain(|h| {
            let meets = h.iter().any(|id| home.contains(id));
            if meets {
                home.extend(h);
            }
            !meets
        });
        home.sort_unstable();
        home.dedup();
        homes.push(home);
    }
    let home_of = |id: &TabId| homes.iter().find(|h| h.contains(id)).cloned().unwrap_or_else(|| vec![*id]);

    let mut order = Vec::new();
    let mut sums: HashMap<Owner, (Option<f64>, f64, u64, bool)> = HashMap::new();
    for t in taken {
        let owner = match t.part {
            Part::Frog => Owner::Frog,
            Part::Engine => Owner::Engine,
            Part::Graphics => Owner::Graphics,
            Part::Network => Owner::Network,
            Part::Sound => Owner::Sound,
            Part::Helper => Owner::Helper,
            Part::Extensions => Owner::Extensions,
            Part::Pages => {
                let mut owners: Vec<Vec<TabId>> = tabs(&t.pid, false).iter().map(home_of).collect();
                owners.dedup();
                match (owners.len(), tabs(&t.pid, true).first()) {
                    (_, Some(main)) => Owner::Tabs(home_of(main)),
                    (0, None) => Owner::Spare,
                    (1, None) => Owner::Tabs(owners.remove(0)),
                    _ => Owner::Shared,
                }
            }
        };
        let sum = sums.entry(owner.clone()).or_insert_with(|| {
            order.push(owner);
            (None, 0.0, 0, false)
        });
        if let Some(now) = t.now {
            sum.0 = Some(sum.0.unwrap_or(0.0) + now);
        }
        sum.1 += t.lately.unwrap_or(0.0);
        sum.2 += t.mem;
        sum.3 |= t.held;
    }
    order
        .into_iter()
        .map(|owner| {
            let (now, lately, mem, held) = sums[&owner];
            let slack = if was.contains(&owner) { 0.75 } else { 1.0 };
            let share = if matches!(&owner, Owner::Tabs(ids) if ids.iter().all(|id| quiet.contains(id))) { 0.5 } else { 1.0 };
            let flag = if lately >= heavy_cores(computer.cores, computer.full) * slack * share {
                Some(Flag::Cpu)
            } else {
                (mem as f64 >= heavy_memory(computer.ram) as f64 * slack).then_some(Flag::Memory)
            };
            Use { owner, cpu: now.map(|n| (n / computer.cores).min(1.0)), mem, flag, held }
        })
        .collect()
}

/// The pages nobody sees or hears.
fn quiet(app: &App) -> HashSet<TabId> {
    let mut quiet = HashSet::new();
    for w in &app.windows {
        let shown = w.shown();
        quiet.extend(w.tabs.iter().filter(|t| !t.audible && (w.minimized || !shown.contains(&t.id))).map(|t| t.id));
    }
    quiet
}

/// Which tab each main frame belongs to.
fn main_frames(app: &App) -> HashMap<u32, TabId> {
    let mut tab_of = HashMap::new();
    for t in app.windows.iter().flat_map(|w| w.tabs.iter().chain(w.peek.iter().map(|p| &p.tab)).chain(&w.panel)) {
        let mut id = 0;
        if t.web.as_ref().and_then(|w| w.view.cast::<ICoreWebView2_20>().ok()).is_some_and(|v| unsafe { v.FrameId(&mut id) }.is_ok()) {
            tab_of.insert(id, t.id);
        }
    }
    tab_of
}

/// What Frog takes of the whole computer's processor right now.
pub fn total(app: &mut App) -> f64 {
    read(app);
    app.usage.procs.values().filter_map(|p| rate(&p.times, SHOWN)).sum::<f64>() / cores()
}

/// Works out what each page's process takes, and all the rest of Frog together.
pub fn loads(app: &mut App, done: impl FnOnce(&mut App, f64, Vec<Load>) + 'static) {
    ask_frames(app, move |a| {
        let (quiet, tab_of) = (quiet(a), main_frames(a));
        let (mut others, mut pages) = (0.0, Vec::new());
        for (&pid, p) in &a.usage.procs {
            let cpu = rate(&p.times, SHOWN).unwrap_or(0.0) / cores();
            if p.part != Part::Pages {
                others += cpu;
                continue;
            }
            let here = a.usage.frames.get(&pid).map(Vec::as_slice).unwrap_or_default();
            // One the engine hasn't placed yet may well be the page being opened.
            let seen = here.is_empty() || here.iter().any(|f| tab_of.get(&f.0).is_none_or(|t| !quiet.contains(t)));
            pages.push(Load { pid, born: p.born, cpu, seen });
        }
        pages.sort_by_key(|l| l.pid);
        done(a, others, pages);
    });
}

fn uses(app: &App) -> Vec<Use> {
    let (quiet, tab_of) = (quiet(app), main_frames(app));
    let mut taken: Vec<Taken> = app.usage.procs.iter()
        .map(|(&pid, p)| Taken { pid, part: p.part.clone(), now: rate(&p.times, SHOWN).or_else(|| rate(&p.times, Duration::from_millis(500))), lately: rate(&p.times, SUSTAINED), mem: p.mem, held: app.budget.is_held(pid) })
        .collect();
    taken.sort_by_key(|t| t.pid);
    add_up(&taken, &app.usage.frames, &tab_of, &computer(&app.usage), &app.usage.flagged, &quiet)
}

fn computer(u: &State) -> Computer {
    Computer { cores: cores(), full: computer_cpu(u).is_some_and(|c| c >= FULL), ram: computer_memory().1 }
}

fn flagged(uses: &[Use]) -> Vec<Owner> {
    uses.iter().filter(|u| u.flag.is_some()).map(|u| u.owner.clone()).collect()
}

// ---- The slow check ------------------------------------------------------------------------------

/// Starts looking out for anything that hogs the computer, for as long as Frog runs.
pub fn watch(app: &mut App) {
    if let Some(t) = app.usage.timer.take() {
        cancel(t);
    }
    let hidden = !app.windows.is_empty() && app.windows.iter().all(|w| w.minimized);
    app.usage.timer = Some(after(if hidden { WATCH_HIDDEN_MS } else { WATCH_MS }, || {
        app::try_with(|a| {
            a.usage.timer = None;
            if !popup::usage_is_open(a) {
                read(a);
                let c = computer(&a.usage);
                let suspect = a.usage.is_flagged() || a.usage.procs.values().any(|p| p.mem >= heavy_memory(c.ram) / 2 || rate(&p.times, SUSTAINED).is_some_and(|r| r >= heavy_cores(c.cores, true) / 2.0));
                // Only then is it worth asking the engine what belongs together.
                if suspect {
                    ask_frames(a, |a| {
                        let now = flagged(&uses(a));
                        set_flagged(a, now);
                    });
                }
            }
            watch(a);
        });
    }));
}

fn set_flagged(app: &mut App, now: Vec<Owner>) {
    let any = !now.is_empty();
    if app.usage.is_flagged() != any {
        app.windows.iter().for_each(|w| window::repaint(w.hwnd));
    }
    app.usage.flagged = now;
}

// ---- The panel --------------------------------------------------------------------------------------

pub const WIDTH: f32 = 404.0;
const HEAD_H: f32 = 112.0;
const VERDICT_H: f32 = 44.0;
const TITLE_H: f32 = 28.0;
const LINE_H: f32 = 42.0;
const FOOT_H: f32 = 34.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Act {
    Open,
    Sleep,
    Close,
    Manage,
}

struct Line {
    owner: Owner,
    icon: Option<ID2D1Bitmap>,
    glyph: &'static str,
    title: String,
    detail: String,
    cpu: Option<f64>,
    mem: u64,
    flag: Option<Flag>,
    tabs: Vec<(HWND, TabId)>,
    acts: Vec<Act>,
}

impl Line {
    fn is_page(&self) -> bool {
        matches!(self.owner, Owner::Tabs(_) | Owner::Shared | Owner::Extensions)
    }
}

/// What the open panel shows.
#[derive(Default)]
pub struct Panel {
    lines: Vec<Line>,
    cpu: Option<f64>,
    mem: u64,
    computer_cpu: Option<f64>,
    computer_mem: (u64, u64),
    /// The most Frog may use, in percent, while that holds pages back.
    holding: Option<u8>,
    asleep: usize,
    pub over: Option<Act>,
    pub scroll: f32,
}

fn percent(x: Option<f64>) -> String {
    match x.map(|x| x * 100.0) {
        None => "–".into(),
        Some(p) if p < 0.05 => "0%".into(),
        Some(p) if p < 9.95 => format!("{p:.1}%"),
        Some(p) => format!("{p:.0}%"),
    }
}

fn size(bytes: u64) -> String {
    match bytes / MB {
        mb if mb >= 1000 => format!("{:.1} GB", bytes as f64 / (1u64 << 30) as f64),
        mb => format!("{} MB", group_digits(mb)),
    }
}

pub fn open(app: &mut App, owner: HWND) {
    // The click that closed the panel is the same one that landed on its button.
    if popup::usage_is_open(app) || app.usage.closed_at.take().is_some_and(|t| t.elapsed() < Duration::from_millis(350)) {
        return app.close_popup();
    }
    read(app);
    let panel = describe(app, None);
    popup::open_usage(app, owner, panel);
    ask_frames(app, refresh);
    tick();
}

fn tick() {
    after(1000, || {
        app::try_with(|a| {
            if popup::usage_is_open(a) {
                read(a);
                ask_frames(a, refresh);
                tick();
            }
        });
    });
}

fn refresh(app: &mut App) {
    let Some(old) = popup::take_usage(app) else { return };
    let new = describe(app, Some(old));
    let now = new.lines.iter().filter(|l| l.flag.is_some()).map(|l| l.owner.clone()).collect();
    popup::put_usage(app, new);
    set_flagged(app, now);
}

/// Turns the readings into lines. Lines keep the order they had, so nothing jumps about
/// under the pointer, except that anything newly flagged goes to the top.
fn describe(app: &mut App, old: Option<Panel>) -> Panel {
    let uses = uses(app);
    let names: Vec<String> = ext::list(app).iter().filter(|e| e.enabled).map(|e| e.name.clone()).collect();
    let mut lines: Vec<Line> = Vec::new();
    let mut counted = HashSet::new();
    for u in &uses {
        lines.push(match &u.owner {
            Owner::Tabs(ids) => {
                counted.extend(ids.iter().copied());
                page_line(app, ids, u)
            }
            other => {
                let (glyph, title, detail) = match other {
                    Owner::Shared => (glyph::GLOBE, "Shared by your pages", "Frames that several pages have in common".into()),
                    Owner::Extensions => (glyph::PUZZLE, "Extensions", names.join(", ")),
                    Owner::Spare => (glyph::TAB, "Ready pages", "Kept warm so new tabs open at once".into()),
                    Owner::Frog => (glyph::TAB, "Frog's window", "Tabs, toolbar and the ad shield".into()),
                    Owner::Engine => (glyph::SETTINGS, "Engine", "Starts and looks after every other part".into()),
                    Owner::Graphics => (glyph::SCREEN, "Graphics and video", "Draws every page and decodes video".into()),
                    Owner::Network => (glyph::GLOBE, "Network", "Loads everything pages ask for".into()),
                    Owner::Sound => (glyph::SOUND, "Sound", "Plays audio from every page".into()),
                    _ => (glyph::CODE, "Helpers", "Storage and other small jobs".into()),
                };
                let acts = if *other == Owner::Extensions { vec![Act::Manage] } else { vec![] };
                Line { owner: other.clone(), icon: None, glyph, title: title.into(), detail, cpu: u.cpu, mem: u.mem, flag: u.flag, tabs: vec![], acts }
            }
        });
    }
    // Open pages the engine hasn't placed yet.
    let waiting: Vec<TabId> = app.windows.iter().flat_map(|w| &w.tabs).filter(|t| t.web.is_some() && !counted.contains(&t.id)).map(|t| t.id).collect();
    for id in waiting {
        let owner = Owner::Tabs(vec![id]);
        lines.push(page_line(app, &[id], &Use { owner, cpu: None, mem: 0, flag: None, held: false }));
    }

    let before: Vec<Owner> = old.as_ref().map(|o| o.lines.iter().map(|l| l.owner.clone()).collect()).unwrap_or_default();
    // The first full reading sets the order.
    let settled = old.as_ref().is_some_and(|o| o.lines.iter().filter(|l| l.is_page()).any(|l| l.mem > 0) || !lines.iter().any(Line::is_page));
    lines.sort_by_key(|l| {
        let place = before.iter().position(|o| *o == l.owner).filter(|_| settled).unwrap_or(usize::MAX);
        (!l.is_page(), l.flag.is_none(), place, std::cmp::Reverse(l.mem))
    });

    let known = uses.iter().filter_map(|u| u.cpu);
    let asleep = app.windows.iter().flat_map(|w| &w.tabs).filter(|t| t.is_unloaded()).count();
    Panel {
        cpu: known.clone().next().is_some().then(|| known.sum::<f64>().min(1.0)),
        mem: uses.iter().map(|u| u.mem).sum(),
        computer_cpu: computer_cpu(&app.usage),
        computer_mem: computer_memory(),
        holding: app.budget.any().then_some(app.settings.cpu_limit),
        asleep,
        over: old.as_ref().and_then(|o| o.over),
        scroll: old.map_or(0.0, |o| o.scroll),
        lines,
    }
}

fn page_line(app: &App, ids: &[TabId], u: &Use) -> Line {
    let mut found = Vec::new();
    for w in &app.windows {
        let shown = w.shown();
        found.extend(w.tabs.iter().chain(w.peek.iter().map(|p| &p.tab)).chain(&w.panel).filter(|t| ids.contains(&t.id)).map(|t| (w.hwnd, shown.contains(&t.id) && !w.minimized, w.private, t)));
    }
    // Named after the one being looked at, if there is one.
    found.sort_by_key(|f| !f.1);
    let Some(&(_, shown, private, first)) = found.first() else {
        return Line { owner: u.owner.clone(), icon: None, glyph: glyph::TAB, title: "A page that just closed".into(), detail: String::new(), cpu: u.cpu, mem: u.mem, flag: u.flag, tabs: vec![], acts: vec![] };
    };
    let site = if first.url.starts_with("frog:") { "Part of Frog" } else { short_host(&first.url) };
    let state = match (found.len(), shown, first.asleep) {
        (1, true, _) => "on screen",
        (1, false, true) => "asleep",
        (1, false, false) if first.audible => "playing sound",
        (1, false, false) if private => "in a private window",
        (1, false, false) => "in the background",
        _ => "",
    };
    let detail = match u.flag {
        _ if u.held => format!("{site}, held back to keep Frog under {}%", app.settings.cpu_limit),
        Some(Flag::Cpu) => "Using a lot of CPU".to_string(),
        Some(Flag::Memory) => "Using a lot of memory".to_string(),
        None if found.len() == 2 => format!("{site}, with 1 more tab"),
        None if found.len() > 2 => format!("{site}, with {} more tabs", found.len() - 1),
        None => format!("{site}, {state}"),
    };
    let mut acts = Vec::new();
    if found.iter().any(|f| !f.1) {
        acts.push(Act::Sleep);
    }
    if found.len() == 1 {
        acts.push(Act::Close);
    }
    Line {
        owner: u.owner.clone(),
        icon: first.icon.clone(),
        glyph: site_glyph(&first.url),
        title: first.label().to_string(),
        detail,
        cpu: u.cpu,
        mem: u.mem,
        flag: u.flag,
        tabs: found.iter().map(|f| (f.0, f.3.id)).collect(),
        acts,
    }
}

impl Panel {
    /// How tall everything is, before any scrolling.
    pub fn height(&self) -> f32 {
        let titles = self.lines.iter().any(Line::is_page) as u8 as f32 + 1.0;
        HEAD_H + VERDICT_H + titles * TITLE_H + self.lines.len() as f32 * LINE_H + if self.asleep > 0 { FOOT_H } else { 10.0 }
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    /// Everything the panel says in a sentence or two, for screen readers.
    pub fn spoken(&self) -> String {
        let mut s = format!("Frog usage: {} of the CPU, {}.", percent(self.cpu), size(self.mem));
        for l in self.lines.iter().filter(|l| l.flag.is_some()) {
            s += &format!(" {}: {}.", l.title, if l.flag == Some(Flag::Cpu) { "high CPU use" } else { "high memory use" });
        }
        s
    }

    /// Whether something is wrong, and what to say about it.
    fn verdict(&self) -> (bool, String) {
        if let Some(n) = self.holding {
            return (false, format!("Keeping Frog under {n}% of the CPU"));
        }
        let flagged: Vec<&Line> = self.lines.iter().filter(|l| l.flag.is_some()).collect();
        let (_, ram) = self.computer_mem;
        match flagged[..] {
            [one] => return (true, format!("{} is using too much {}", one.title, if one.flag == Some(Flag::Cpu) { "CPU" } else { "memory" })),
            [_, _, ..] => return (true, format!("{} things are using too much", flagged.len())),
            [] => {}
        }
        if self.mem > ram / 5 * 2 {
            return (true, "Frog's pages add up to a lot of memory".into());
        }
        if let (Some(all), Some(own)) = (self.computer_cpu, self.cpu) {
            if all > 0.75 && own < all / 3.0 {
                return (false, "This PC is busy, but not because of Frog".into());
            }
        }
        (false, if self.cpu.is_none() { "Measuring…" } else { "Nothing is using too much" }.into())
    }

    fn line_rect(&self, i: usize) -> Rect {
        let pages = self.lines.iter().filter(|l| l.is_page()).count();
        let titles = if pages == 0 || i < pages { 1.0 } else { 2.0 };
        Rect::new(6.0, HEAD_H + VERDICT_H + titles * TITLE_H + i as f32 * LINE_H - self.scroll, WIDTH - 12.0, LINE_H)
    }

    pub fn line_at(&self, y: f32) -> Option<usize> {
        if y < HEAD_H + VERDICT_H {
            return None;
        }
        (0..self.lines.len()).find(|&i| {
            let r = self.line_rect(i);
            y >= r.y && y < r.bottom()
        })
    }

    fn act_rects(&self, i: usize) -> Vec<(Act, Rect)> {
        let r = self.line_rect(i);
        let l = &self.lines[i];
        let mut x = r.right() - 128.0;
        let mut out = Vec::new();
        for &a in l.acts.iter().rev() {
            let w = if a == Act::Manage { 62.0 } else if l.flag.is_some() { 50.0 } else { 26.0 };
            x -= w + 4.0;
            out.push((a, Rect::new(x, r.y + 8.0, w, 26.0)));
        }
        out
    }

    pub fn act_at(&self, x: f32, y: f32) -> Option<(usize, Act)> {
        let i = self.line_at(y)?;
        let on = self.act_rects(i).into_iter().find(|a| a.1.contains(x, y)).map(|a| a.0);
        on.or((!self.lines[i].tabs.is_empty()).then_some(Act::Open)).map(|a| (i, a))
    }

    pub fn paint(&self, c: &Canvas, t: Theme, height: f32, selected: Option<usize>) {
        let (warn_back, warn) = t.warning();
        let (used, ram) = self.computer_mem;
        let half = (WIDTH - 48.0) / 2.0;
        let share = |part: u64| (part as f64 / ram.max(1) as f64).min(1.0);
        let shown_all = self.computer_cpu.zip(self.cpu).map(|(all, own)| all.max(own));
        for (i, (name, figure, own, all, note)) in [
            ("CPU", percent(self.cpu), self.cpu.unwrap_or(0.0), shown_all.unwrap_or(0.0), format!("{} in use on this PC", percent(shown_all))),
            ("Memory", size(self.mem), share(self.mem), share(used), format!("{:.1} of {:.1} GB in use on this PC", used as f64 / (1u64 << 30) as f64, ram as f64 / (1u64 << 30) as f64)),
        ].into_iter().enumerate() {
            let x = 16.0 + i as f32 * (half + 16.0);
            c.text(name, Rect::new(x, 12.0, half, 18.0), Font::Small, t.dim, Align::Left);
            c.text(&figure, Rect::new(x, 28.0, half, 38.0), Font::Figure, t.text, Align::Left);
            // Frog's part of what the whole computer is using.
            let bar = Rect::new(x, 73.0, half, 6.0);
            c.round(bar, 3.0, t.text.alpha(0.08));
            c.round(Rect { w: (half * all as f32).max(6.0), ..bar }, 3.0, t.text.alpha(0.2));
            c.round(Rect { w: (half * own as f32).max(6.0), ..bar }, 3.0, t.accent);
            c.text(&note, Rect::new(x, 82.0, half + 10.0, 20.0), Font::Small, t.dim, Align::Left);
        }

        let (bad, text) = self.verdict();
        let v = Rect::new(10.0, HEAD_H, WIDTH - 20.0, VERDICT_H - 8.0);
        c.round(v, 9.0, if bad { warn_back } else { t.hover });
        c.icon(if bad { glyph::WARNING } else { glyph::CHECK }, Rect::new(v.x + 10.0, v.y, 18.0, v.h), if bad { warn } else { t.accent });
        c.text(&text, Rect::new(v.x + 36.0, v.y, v.w - 46.0, v.h), Font::Strong, if bad { warn } else { t.text }, Align::Left);

        let top = HEAD_H + VERDICT_H;
        c.clip(Rect::new(0.0, top, WIDTH, height - top), || {
            let pages = self.lines.iter().filter(|l| l.is_page()).count();
            let mut heads = vec![];
            if pages > 0 {
                heads.push((0, "Pages"));
            }
            if pages < self.lines.len() {
                heads.push((pages, "Frog itself"));
            }
            for (i, name) in heads {
                let r = self.line_rect(i);
                let h = Rect::new(16.0, r.y - TITLE_H, WIDTH - 32.0, TITLE_H);
                c.text(name, h, Font::Small, t.dim, Align::Left);
                if i == 0 {
                    c.text("CPU", Rect { w: h.w - 66.0, ..h }, Font::Small, t.dim, Align::Right);
                    c.text("Memory", h, Font::Small, t.dim, Align::Right);
                }
            }
            for (i, l) in self.lines.iter().enumerate() {
                let r = self.line_rect(i);
                let picked = selected == Some(i);
                if l.flag.is_some() {
                    c.round(r.inset(0.0, 1.0), 8.0, warn_back);
                } else if picked && !l.acts.is_empty() {
                    c.round(r.inset(0.0, 1.0), 8.0, t.hover);
                }
                let icon = Rect::new(r.x + 10.0, r.y + 13.0, 16.0, 16.0);
                match &l.icon {
                    Some(bmp) => c.image(bmp, icon, 1.0),
                    None => c.icon(l.glyph, icon, t.dim),
                }
                let mut end = r.right() - 126.0;
                if l.flag.is_some() || picked {
                    for (a, b) in self.act_rects(i) {
                        end = b.x - 8.0;
                        let over = picked && self.over == Some(a);
                        let word = match a {
                            Act::Sleep => "Sleep",
                            Act::Manage => "Manage",
                            _ => "Close",
                        };
                        if l.flag.is_some() || a == Act::Manage {
                            c.round(b, 8.0, if over { t.text.alpha(0.16) } else { t.text.alpha(0.08) });
                            c.text(word, b, Font::Small, t.text, Align::Center);
                        } else {
                            if over {
                                c.round(b, 7.0, t.text.alpha(0.12));
                            }
                            if a == Act::Sleep { c.icon(glyph::SLEEP, b, t.dim) } else { c.icon_small(glyph::CLOSE, b, t.dim) }
                        }
                    }
                }
                let x = r.x + 38.0;
                c.text(&l.title, Rect::new(x, r.y + 3.0, end - x, 20.0), Font::Body, t.text, Align::Left);
                c.text(&l.detail, Rect::new(x, r.y + 20.0, end - x, 17.0), Font::Small, if l.flag.is_some() { warn } else { t.dim }, Align::Left);
                let ink = |f| if l.flag == Some(f) { (Font::Strong, warn) } else { (Font::Body, t.text) };
                let (f, k) = ink(Flag::Cpu);
                c.text(&percent(l.cpu), Rect::new(r.right() - 126.0, r.y, 50.0, r.h), f, k, Align::Right);
                let (f, k) = ink(Flag::Memory);
                c.text(&if l.mem == 0 { "–".into() } else { size(l.mem) }, Rect::new(r.right() - 74.0, r.y, 64.0, r.h), f, k, Align::Right);
            }
            if self.asleep > 0 {
                let y = self.line_rect(self.lines.len().saturating_sub(1)).bottom();
                let text = if self.asleep == 1 { "1 more tab is asleep, using nothing".into() } else { format!("{} more tabs are asleep, using nothing", self.asleep) };
                c.icon(glyph::SLEEP, Rect::new(16.0, y + 5.0, 16.0, 20.0), t.dim);
                c.text(&text, Rect::new(44.0, y + 5.0, WIDTH - 60.0, 20.0), Font::Small, t.dim, Align::Left);
            }
        });
    }

    /// The commands behind a click, and the window each is for.
    fn commands(&self, i: usize, act: Act) -> Vec<(HWND, Cmd)> {
        let Some(l) = self.lines.get(i) else { return vec![] };
        match act {
            Act::Open => vec![],
            Act::Manage => vec![(HWND::default(), Cmd::Extensions)],
            Act::Sleep => l.tabs.iter().map(|&(w, id)| (w, Cmd::OnTab(id, TabCmd::Sleep))).collect(),
            Act::Close => l.tabs.iter().map(|&(w, id)| (w, Cmd::OnTab(id, TabCmd::Close))).collect(),
        }
    }

    fn first_tab(&self, i: usize) -> Option<(HWND, TabId)> {
        self.lines.get(i)?.tabs.first().copied()
    }
}

/// Carries out what was clicked. The panel stays open unless it leads somewhere else.
pub fn act(app: &mut App, owner: HWND, i: usize, act: Act) {
    let Some(panel) = popup::take_usage(app) else { return };
    let (commands, first) = (panel.commands(i, act), panel.first_tab(i));
    popup::put_usage(app, panel);
    match act {
        Act::Open => {
            let Some((win, id)) = first else { return };
            app.close_popup();
            app.activate(win, id);
            if win != owner {
                window::bring_to_front(win);
            }
        }
        Act::Manage => {
            app.close_popup();
            app.run(owner, Cmd::Extensions);
        }
        _ => {
            for (win, cmd) in commands {
                // A page on screen can't sleep, so one that shares its process is left alone.
                if let Cmd::OnTab(id, TabCmd::Sleep) = cmd {
                    if app.is_shown(win, id) {
                        continue;
                    }
                }
                app.run(win, cmd);
            }
            read(app);
            ask_frames(app, refresh);
        }
    }
}

/// Frog's memory as last read or, if that was a while ago, read now.
pub fn memory(app: &mut App) -> u64 {
    read(app);
    app.usage.procs.values().map(|p| p.mem).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PC: Computer = Computer { cores: 4.0, full: false, ram: 8 << 30 };

    fn page(pid: u32, cores: f64, mb: u64) -> Taken {
        Taken { pid, part: Part::Pages, now: Some(cores), lately: Some(cores), mem: mb * MB, held: false }
    }

    #[test]
    fn processes_are_counted_where_they_belong() {
        // Tab 1 has its own process and an ad's; tabs 2 and 3 are one site in one process;
        // an ad process serves tabs 1 and 2; one page is kept ready.
        let tab_of = HashMap::from([(10, 1), (20, 2), (30, 3)]);
        let frames = Frames::from([(100, vec![(10, true)]), (101, vec![(10, false)]), (200, vec![(20, true), (30, true)]), (300, vec![(10, false), (20, false)]), (400, vec![])]);
        let taken = [page(100, 0.5, 100), page(101, 0.3, 50), page(200, 0.1, 80), page(300, 0.0, 30), page(400, 0.0, 20), Taken { part: Part::Frog, ..page(1, 0.02, 40) }];
        let got = add_up(&taken, &frames, &tab_of, &PC, &[], &HashSet::new());
        let find = |o: Owner| got.iter().find(|u| u.owner == o).unwrap_or_else(|| panic!("no {o:?} in {got:?}"));
        let one = find(Owner::Tabs(vec![1]));
        assert_eq!((one.mem, one.flag), (150 * MB, Some(Flag::Cpu)), "its frames count towards a page");
        assert!((one.cpu.unwrap() - 0.2).abs() < 1e-9, "as a share of the whole computer");
        assert_eq!((find(Owner::Tabs(vec![2, 3])).mem, find(Owner::Tabs(vec![2, 3])).flag), (80 * MB, None));
        assert_eq!((find(Owner::Shared).mem, find(Owner::Spare).mem, find(Owner::Frog).mem), (30 * MB, 20 * MB, 40 * MB));
        assert_eq!(got.iter().map(|u| u.mem).sum::<u64>(), 320 * MB, "nothing is lost or counted twice");
    }

    #[test]
    fn a_page_between_two_processes_is_one_line() {
        let frames = Frames::from([(1, vec![(10, true)]), (2, vec![(10, true), (20, true)])]);
        let got = add_up(&[page(1, 0.0, 10), page(2, 0.0, 10)], &frames, &HashMap::from([(10, 1), (20, 2)]), &PC, &[], &HashSet::new());
        assert_eq!(got.iter().map(|u| u.owner.clone()).collect::<Vec<_>>(), [Owner::Tabs(vec![1, 2])]);
    }

    #[test]
    fn what_is_too_much_depends_on_the_computer() {
        let flag = |used, cores, full, was: &[Owner]| add_up(&[page(1, used, 10)], &Frames::new(), &HashMap::new(), &Computer { cores, full, ..PC }, was, &HashSet::new())[0].flag.is_some();
        // On four cores: smooth video, a runaway script on a hot laptop, and one on a cool one.
        assert_eq!([0.2, 0.42, 1.0].map(|u| flag(u, 4.0, false, &[])), [false, true, true]);
        assert_eq!([0.42, 1.0].map(|u| flag(u, 32.0, false, &[])), [false, true]);
        assert!(flag(0.27, 4.0, true, &[]) && !flag(0.2, 4.0, true, &[]), "less is too much when nothing is left");
        assert!(flag(0.3, 4.0, false, &[Owner::Spare]) && !flag(0.3, 4.0, false, &[]), "it doesn't flicker");
        let background = |used| add_up(&[page(1, used, 10)], &Frames::from([(1, vec![(10, true)])]), &HashMap::from([(10, 7)]), &PC, &[], &HashSet::from([7]))[0].flag.is_some();
        assert!(background(0.24) && !background(0.1), "a page nobody sees or hears is allowed less");
    }

    #[test]
    fn memory_is_flagged_by_what_the_computer_has() {
        let one = |mb, ram_gb: u64| add_up(&[page(1, 0.0, mb)], &Frames::new(), &HashMap::new(), &Computer { ram: ram_gb << 30, ..PC }, &[], &HashSet::new())[0].flag;
        assert_eq!((one(500, 4), one(700, 4), one(700, 16), one(2100, 64)), (None, Some(Flag::Memory), None, Some(Flag::Memory)));
    }

    #[test]
    fn rates_need_time_between_readings() {
        let start = Instant::now();
        let mut times = VecDeque::new();
        for s in 0..20u64 {
            // Half a core for ten seconds, then nothing.
            remember(&mut times, start + Duration::from_secs(s), s.min(10) * 5_000_000);
            if s == 0 {
                assert_eq!(rate(&times, SHOWN), None);
            }
            if s == 9 {
                assert!((rate(&times, SUSTAINED).unwrap() - 0.5).abs() < 1e-9);
            }
        }
        assert_eq!(rate(&times, SUSTAINED), Some(0.0));
        assert!(times.len() <= 7, "old readings are dropped");
    }

    #[test]
    fn this_process_can_be_read() {
        let (_, _, mem) = read_process(std::process::id()).unwrap();
        assert!(mem > MB / 2 && command_line(std::process::id()).contains("frog"));
        assert_eq!((percent(Some(0.034)), percent(Some(0.5)), percent(None), size(1500 * MB)), ("3.4%".into(), "50%".into(), "–".into(), "1.5 GB".into()));
    }
}
