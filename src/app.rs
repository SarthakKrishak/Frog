//! The browser's state and everything that can happen to it. Lives on the UI thread.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::*;
use windows::core::{w, Interface, Result, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::dispatch::{self, after, later};
use crate::gfx::Gfx;
use crate::popup::{self, Popup};
use crate::card::Card;
use crate::peek::Peek;
use crate::store::{Group, Profile, SavedTab, SavedWindow, Session, Settings, Site, Store, FIRST_PROFILE};
use crate::theme::{Color, Theme};
use crate::util::{h, host_of, resolve_input, short_host, unix_now};
use crate::web::{Opener, Shared, Web};
use crate::window::{self, Browser};
use crate::{ai, budget, ext, keys, shield, teach, update, usage, voice};

pub type TabId = u32;
pub type GroupId = u32;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cmd {
    NewTab,
    NewWindow,
    NewPrivateWindow,
    CloseTab,
    CloseWindow,
    Reopen,
    NextTab,
    PrevTab,
    GoToTab(usize),
    Address,
    Back,
    Forward,
    Reload,
    HardReload,
    ToggleSidebar,
    Usage,
    Update,
    CopyLink,
    TogglePin,
    Downloads,
    History,
    Settings,
    Fullscreen,
    ToggleShield,
    Menu,
    ShieldPanel,
    OnTab(TabId, TabCmd),
    OnGroup(GroupId, GroupCmd),
    /// Puts the current tab in a group of its own.
    GroupTab,
    AddMenu,
    AddPane(Pane),
    Unsplit,
    NextPane,
    ToggleTabsOnTop,
    ProfileMenu,
    SwitchProfile(usize),
    NextProfile,
    NewProfile,
    RenameProfile,
    ProfileTheme(u8),
    ClosedMenu,
    ReopenOne(i64),
    Bookmark,
    Bookmarks,
    Notes,
    NewNote,
    CopyTabs,
    PopOut,
    MoreMenu,
    Find,
    Print,
    DevTools,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    Extensions,
    ExtensionMenu,
    OpenExtension(usize),
    /// Fetches the extension shown on the open Web Store page.
    GetExtension,
    /// Installs the fetched one, after the user has agreed.
    AddExtension,
    /// Opens one of [`ASSISTANTS`].
    Assistant(usize),
    AiMenu,
    /// Opens or closes the assistant's panel.
    Chat,
    /// Listens while its keys are held.
    Voice,
    /// Opens a site on the new tab page.
    OpenSite(usize),
    RemoveSite(usize),
    /// Closes a tab or window although something in it is lost: the user has been asked.
    CloseTabNow(TabId),
    CloseWindowNow,
    /// What pop-ups this page tried to open.
    PopupMenu,
    OpenPopup(usize),
    /// Lets this site open pop-ups by itself, or no longer.
    AllowPopups,
    ShowDownload(usize),
    DownloadsFolder,
    Nothing,
}

/// AI assistants to open with one click.
pub const ASSISTANTS: [(&str, &str); 5] = [
    ("Claude", "https://claude.ai/new"),
    ("ChatGPT", "https://chatgpt.com/"),
    ("Gemini", "https://gemini.google.com/app"),
    ("Perplexity", "https://www.perplexity.ai/"),
    ("Copilot", "https://copilot.microsoft.com/"),
];

/// What to show beside the current page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pane {
    Blank,
    Note,
    Tab(TabId),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GroupCmd {
    Toggle,
    NewTab,
    Rename,
    Color(u8),
    Ungroup,
    Copy,
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TabCmd {
    Close,
    CloseOthers,
    Pin,
    Mute,
    KeepAwake,
    Sleep,
    Duplicate,
    CopyLink,
    NewGroup,
    ToGroup(GroupId),
    LeaveGroup,
    /// Side by side with the current tab.
    Split,
    PlayPause,
    PopOut,
    AddToStart,
    NewWindow,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Target {
    Current,
    NewTab,
    Background,
}

pub struct Tab {
    pub id: TabId,
    pub url: String,
    pub title: String,
    pub icon: Option<ID2D1Bitmap>,
    icon_host: String,
    pub pinned: bool,
    /// Zero, or the group it's in.
    pub group: GroupId,
    /// Zero, or a number shared by the tabs shown side by side with it.
    pub split: u32,
    pub profile: String,
    pub web: Option<Web>,
    pub shared: Rc<Shared>,
    pub starting: bool,
    pub loading: bool,
    /// The page has something to show. Until then a frog hops in its place.
    pub arrived: bool,
    pub asleep: bool,
    pub crashed: bool,
    pub audible: bool,
    /// Has played sound since it was opened, so it gets media controls.
    pub media: bool,
    pub muted: bool,
    /// Seconds since 1970 when it was last looked at.
    pub used: i64,
    pub keep_awake: bool,
    /// Has unsaved typing, so its process must not be released.
    dirty: bool,
    pub can_back: bool,
    pub can_forward: bool,
    pub color: Option<Color>,
    /// When a hidden page is next considered for sleep or release.
    due: Option<Instant>,
    hidden_since: Instant,
}

impl Tab {
    pub fn new(id: TabId, url: &str) -> Self {
        Self {
            id,
            url: url.into(),
            title: String::new(),
            icon: None,
            icon_host: String::new(),
            pinned: false,
            group: 0,
            split: 0,
            profile: String::new(),
            web: None,
            shared: Shared::new(url.starts_with("frog:")),
            starting: false,
            loading: false,
            arrived: false,
            asleep: false,
            crashed: false,
            audible: false,
            media: false,
            muted: false,
            used: unix_now(),
            keep_awake: false,
            dirty: false,
            can_back: false,
            can_forward: false,
            color: None,
            due: None,
            hidden_since: Instant::now(),
        }
    }

    pub fn is_blank(&self) -> bool {
        self.url.is_empty()
    }

    pub fn label(&self) -> &str {
        if self.is_blank() {
            "New Tab"
        } else if !self.title.is_empty() {
            &self.title
        } else if host_of(&self.url).is_empty() {
            &self.url
        } else {
            short_host(&self.url)
        }
    }

    pub fn is_unloaded(&self) -> bool {
        self.web.is_none() && !self.starting && !self.is_blank()
    }

    /// Drops the page's process but keeps the tab.
    fn unload(&mut self) {
        self.web = None;
        self.shared = Shared::new(self.url.starts_with("frog:"));
        (self.asleep, self.loading, self.audible, self.starting, self.dirty) = (false, false, false, false, false);
        (self.can_back, self.can_forward, self.arrived) = (false, false, false);
        self.due = None;
    }

    /// Waiting for its page's first content.
    pub fn is_arriving(&self) -> bool {
        !self.arrived && !self.crashed && (self.starting || self.web.is_some())
    }

    fn saved(&self) -> SavedTab {
        SavedTab {
            url: self.url.clone(),
            title: self.title.clone(),
            pinned: self.pinned,
            group: self.group,
            split: self.split,
            profile: self.profile.clone(),
            used: self.used,
        }
    }
}

/// The frog hopping where a page is about to appear.
pub struct Hop {
    pub frames: ID2D1Bitmap,
    pub frame: u32,
    since: Instant,
}

pub struct App {
    pub store: Store,
    pub settings: Settings,
    pub gfx: Gfx,
    pub logo: Option<ID2D1Bitmap>,
    pub windows: Vec<Browser>,
    pub popup: Option<Popup>,
    pub card: Option<Card>,
    pub card_timer: Option<usize>,
    pub hop: Option<Hop>,
    hop_queued: bool,
    /// The new tab page's picture, while one is showing.
    pub pond: Option<window::Pond>,
    /// The new tab page's sites with their icons.
    pub sites: Vec<(Site, Option<ID2D1Bitmap>)>,
    /// Icons of [`ASSISTANTS`] that have been visited.
    pub ai_icons: Vec<Option<ID2D1Bitmap>>,
    pub ext: ext::State,
    pub usage: usage::State,
    pub budget: budget::State,
    pub update: update::State,
    pub chat: ai::Chat,
    pub voice: voice::State,
    pub teach: teach::State,
    /// What became of the last import from another browser.
    pub import_note: String,
    /// Files downloaded since Frog started, newest first, and whether they're complete.
    pub downloads: Vec<(PathBuf, Option<bool>)>,
    system_dark: bool,
    env: Option<ICoreWebView2Environment>,
    env_starting: bool,
    /// Pages held until the engine and the shield are both up.
    waiting: Vec<(HWND, TabId)>,
    shield_ready: bool,
    openers: HashMap<TabId, Opener>,
    next_tab: TabId,
    save_queued: bool,
    sleeper: Option<(Instant, usize)>,
    pub updating_lists: bool,
    pub list_error: Option<String>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    /// What navigation handlers need from the settings, readable while the app is borrowed.
    static SHIELD_SCOPE: RefCell<(bool, BTreeSet<String>)> = const { RefCell::new((true, BTreeSet::new())) };
    static POPUP_SITES: RefCell<BTreeSet<String>> = const { RefCell::new(BTreeSet::new()) };
}

/// Runs `f` on the app from a queued job.
pub fn with(f: impl FnOnce(&mut App)) {
    if try_with(f).is_none() {
        debug_assert!(false, "app is busy or gone");
    }
}

/// `None` if the app is already in use further up the stack: Windows sends some messages
/// from inside other calls.
pub fn try_with<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok()?.as_mut().map(f))
}

pub fn install(app: App) {
    dispatch::wait_while(|| APP.with(|a| a.try_borrow_mut().is_err()));
    APP.with(|a| *a.borrow_mut() = Some(app));
}

/// Takes the app down in an order COM is happy with.
pub fn uninstall() {
    let app = APP.with(|a| a.borrow_mut().take());
    drop(app);
}

pub fn shield_applies(host: &str) -> bool {
    let host = host.strip_prefix("www.").unwrap_or(host);
    SHIELD_SCOPE.with(|s| {
        let s = s.borrow();
        s.0 && !s.1.contains(host)
    })
}

/// Whether this site may open pop-ups nobody clicked for.
pub fn popups_allowed(host: &str) -> bool {
    POPUP_SITES.with_borrow(|s| s.contains(host.strip_prefix("www.").unwrap_or(host)))
}

/// Whether closing the page would lose something: text in a large field, or the page itself
/// asks to be asked. Search boxes don't count, as they stay filled in on many sites.
const LOSES_JS: &str = "(()=>{const typed=[...document.querySelectorAll('textarea')].some(e=>e.value!==e.defaultValue&&e.value.trim().length>9&&e.getAttribute('role')!=='combobox'&&!e.closest('[role=search]')&&e.checkVisibility());\
if(typed)return true;if(!navigator.userActivation?.hasBeenActive)return false;\
const e=document.createEvent('BeforeUnloadEvent');e.initEvent('beforeunload',false,true);dispatchEvent(e);return e.defaultPrevented||(typeof e.returnValue==='string'&&e.returnValue!=='')})()";

const DIRTY_JS: &str = "[...document.querySelectorAll('input,textarea,[contenteditable=\"true\"]')].some(e=>e.isContentEditable?e.textContent.trim():/^(hidden|submit|button|checkbox|radio)$/.test(e.type)?0:e.value!==e.defaultValue)";

/// Writes tabs and settings to disk, but not while a window is being dragged: it would stutter.
fn save_now() {
    if window::is_moving() {
        after(1000, save_now);
        return;
    }
    try_with(|a| {
        a.save_queued = false;
        a.save_session();
        a.store.save_settings(&a.settings);
    });
}

impl App {
    pub fn new(dir: PathBuf) -> std::result::Result<Self, String> {
        let store = Store::open(&dir)?;
        let mut settings = store.load_settings();
        // Versions before 0.4.1 left the data of removed profiles behind. A settings file that
        // couldn't be read has no version, and then nothing is known to be left over.
        if !settings.version.is_empty() && settings.version != env!("CARGO_PKG_VERSION") {
            settings.removed_profiles.extend(store.leftover_profiles(&settings));
        }
        let gfx = Gfx::new().map_err(|e| e.message())?;
        // As large as the update notice shows it, so it stays smooth.
        let logo = gfx.decode(include_bytes!("../assets/logo-256.png"), 38 * unsafe { windows::Win32::UI::HiDpi::GetDpiForSystem() } / 96).ok();
        let app = Self {
            store,
            settings,
            gfx,
            logo,
            windows: Vec::new(),
            popup: None,
            card: None,
            card_timer: None,
            hop: None,
            hop_queued: false,
            pond: None,
            sites: Vec::new(),
            ai_icons: Vec::new(),
            ext: ext::State::default(),
            usage: usage::State::default(),
            budget: budget::State::default(),
            update: update::State::default(),
            chat: ai::Chat::default(),
            voice: voice::State::default(),
            teach: teach::State::default(),
            import_note: String::new(),
            downloads: Vec::new(),
            system_dark: window::system_is_dark(),
            env: None,
            env_starting: false,
            waiting: Vec::new(),
            shield_ready: false,
            openers: HashMap::new(),
            next_tab: 1,
            save_queued: false,
            sleeper: None,
            updating_lists: false,
            list_error: None,
        };
        app.publish_shield_scope();
        keys::set_custom(&app.settings.shortcuts);
        Ok(app)
    }

    pub fn theme(&self, profile: &str, private: bool) -> Theme {
        let dark = match self.settings.appearance.as_str() {
            "dark" => true,
            "light" => false,
            _ => self.system_dark,
        };
        let key = self.profile_of(profile).map_or("", |p| p.theme.as_str());
        Theme::new(key, dark, private, self.settings.intensity)
    }

    pub fn profile_of(&self, id: &str) -> Option<&Profile> {
        self.settings.profiles.iter().find(|p| p.id == id).or(self.settings.profiles.first())
    }

    pub fn win(&mut self, hwnd: HWND) -> Option<&mut Browser> {
        self.windows.iter_mut().find(|w| w.hwnd == hwnd)
    }

    pub fn tab(&mut self, hwnd: HWND, id: TabId) -> Option<&mut Tab> {
        let w = self.win(hwnd)?;
        if w.peek.as_ref().is_some_and(|p| p.tab.id == id) {
            return w.peek.as_mut().map(|p| &mut p.tab);
        }
        if w.panel.as_ref().is_some_and(|p| p.id == id) {
            return w.panel.as_mut();
        }
        w.tabs.iter_mut().find(|t| t.id == id)
    }

    fn new_id(&mut self) -> TabId {
        self.next_tab += 1;
        self.next_tab
    }

    // ---- Start-up and shutdown -----------------------------------------------------------

    /// `again` brings the tabs back whatever the settings say: Frog restarted itself.
    pub fn start(&mut self, url: Option<String>, private: bool, again: bool) {
        self.start_engine();
        self.start_shield();
        self.start_video();
        usage::watch(self);
        budget::watch(self);
        let mut url = url;
        if private || self.bring_back(again, &mut url).is_none() {
            if let Some(hwnd) = self.new_window(private, None) {
                match url {
                    Some(url) => self.open_url(hwnd, &url, Target::Current),
                    None if !self.settings.welcomed && !private => self.open_url(hwnd, "frog://welcome", Target::Current),
                    None => popup::open_palette(self, hwnd, popup::Mode::NewTab),
                }
            }
        }
        update::start(self);
        ext::start_updates();
    }

    /// Opens the windows from last time again, if there were any. `url` goes in as the active
    /// tab of the last one, so the tab active last time isn't loaded for nothing.
    fn bring_back(&mut self, again: bool, url: &mut Option<String>) -> Option<HWND> {
        if !self.settings.restore && !again {
            return None;
        }
        let mut windows: Vec<SavedWindow> = self.store.load_session().windows.into_iter().filter(|w| !w.tabs.is_empty()).collect();
        if let (Some(last), Some(url)) = (windows.last_mut(), url.as_ref().cloned()) {
            last.active = last.tabs.len();
            last.tabs.push(SavedTab { url, ..Default::default() });
        }
        let mut hwnd = None;
        for saved in windows {
            hwnd = self.new_window(false, Some(saved)).or(hwnd);
        }
        self.archive_old();
        hwnd
    }

    /// Opens a window because the user asked for one. If only private ones are left, the tabs
    /// of the normal one closed before are still saved, and come back with it.
    fn open_window(&mut self, private: bool, mut url: Option<String>) -> Option<HWND> {
        if !private && self.windows.iter().all(|w| w.private) {
            if let Some(hwnd) = self.bring_back(false, &mut url) {
                return Some(hwnd);
            }
        }
        let hwnd = self.new_window(private, None)?;
        if let Some(url) = url {
            self.open_url(hwnd, &url, Target::Current);
        }
        Some(hwnd)
    }

    /// Calls `done` with what a restart now would lose, if anything.
    pub fn would_lose(&mut self, done: impl FnOnce(&mut Self, Option<&'static str>) + 'static) {
        let mut tabs = self.windows.iter().flat_map(|w| &w.tabs).chain(self.windows.iter().filter_map(|w| w.peek.as_ref()).map(|p| &p.tab));
        let known = if self.windows.iter().any(|w| w.private) {
            Some("a private window")
        } else if tabs.clone().any(|t| t.shared.downloads.get() > 0) {
            Some("a download")
        } else if tabs.any(|t| t.dirty) {
            Some("something you typed")
        } else {
            None
        };
        if known.is_some() {
            return done(self, known);
        }
        // Sleeping pages were asked when they fell asleep. The rest are asked now, and one
        // that doesn't answer isn't risked.
        let done = Rc::new(std::cell::Cell::new(Some(done)));
        let left = Rc::new(std::cell::Cell::new(1usize));
        let finish = {
            let done = done.clone();
            move |lost| {
                if let Some(f) = done.take() {
                    later(move || with(|a| f(a, lost)));
                }
            }
        };
        for web in self.windows.iter().flat_map(|w| &w.tabs).filter(|t| !t.asleep).filter_map(|t| t.web.as_ref()).filter(|w| !w.internal) {
            left.set(left.get() + 1);
            let (left, finish) = (left.clone(), finish.clone());
            web.eval(DIRTY_JS, move |dirty| {
                left.set(left.get() - 1);
                if dirty == "true" {
                    finish(Some("something you typed"));
                } else if left.get() == 0 {
                    finish(None);
                }
            });
        }
        left.set(left.get() - 1);
        if left.get() == 0 {
            return finish(None);
        }
        after(4000, move || finish(Some("a page that's still busy")));
    }

    /// Hands over to `exe`, which waits for this process to end and brings the tabs back.
    pub fn restart(&mut self, exe: &std::path::Path) -> std::result::Result<(), String> {
        self.close_popup();
        self.close_card();
        self.save_session();
        self.store.save_settings(&self.settings);
        let kept = std::env::args().skip(1).filter(|a| a.starts_with("--profile-dir="));
        std::process::Command::new(exe).args(kept).arg(format!("--after={}", std::process::id())).spawn().map_err(|e| e.to_string())?;
        unsafe {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
        }
        // All at once: closing them one by one would save a session with fewer each time.
        let windows: Vec<HWND> = std::mem::take(&mut self.windows).into_iter().map(|w| w.hwnd).collect();
        later(move || unsafe {
            for hwnd in windows {
                let _ = DestroyWindow(hwnd);
            }
            PostQuitMessage(0);
        });
        Ok(())
    }

    fn start_video(&mut self) {
        crate::video::ENABLED.store(self.settings.video_saver, std::sync::atomic::Ordering::Relaxed);
        let file = self.store.dir.join("video.txt");
        std::thread::spawn(move || {
            crate::video::detect(file);
            dispatch::from_worker(|| {
                // Pages that opened before the answer came.
                with(|a| {
                    for w in &a.windows {
                        w.tabs.iter().filter_map(|t| t.web.as_ref()).filter(|w| !w.internal).for_each(|w| w.spare_cpu());
                    }
                })
            });
        });
    }

    /// A second launch: `--private`, a URL, both, or nothing.
    pub fn on_second_launch(&mut self, arg: &str) {
        let (private, arg) = arg.strip_prefix("--private").map_or((false, arg), |rest| (true, rest.trim()));
        let existing = self.windows.iter().rev().find(|w| w.private == private).map(|w| w.hwnd);
        let url = Some(resolve_input(arg, self.settings.search_template())).filter(|u| !u.is_empty());
        let hwnd = match (existing, url) {
            (Some(hwnd), Some(url)) => {
                self.open_url(hwnd, &url, Target::NewTab);
                Some(hwnd)
            }
            (_, url) => self.open_window(private, url),
        };
        if let Some(hwnd) = hwnd {
            window::bring_to_front(hwnd);
        }
    }

    pub fn new_window(&mut self, private: bool, saved: Option<SavedWindow>) -> Option<HWND> {
        self.make_window(private, saved, None)
    }

    /// `first` is a tab from another window, whose page comes along as it is.
    fn make_window(&mut self, private: bool, saved: Option<SavedWindow>, first: Option<Tab>) -> Option<HWND> {
        let near = self.windows.last().map(|w| w.hwnd);
        let known = |id: &str| self.settings.profiles.iter().any(|p| p.id == id);
        let profile = match (&saved, self.windows.last()) {
            (Some(s), _) if known(&s.profile) => s.profile.clone(),
            _ if first.is_some() => first.as_ref().map(|t| t.profile.clone()).unwrap_or_default(),
            (None, Some(w)) if !private => w.profile.clone(),
            _ => FIRST_PROFILE.to_string(),
        };
        let theme = self.theme(&profile, private);
        let hwnd = window::create(theme, saved.as_ref(), near).ok()?;
        let mut b = Browser::new(hwnd, private, theme);
        b.profile = profile.clone();
        let mut active = 0;
        if let Some(saved) = &saved {
            // Saved numbers are kept, so new ones have to start above them.
            let top = saved.groups.iter().map(|g| g.id).chain(saved.tabs.iter().map(|t| t.split)).max().unwrap_or(0);
            self.next_tab = self.next_tab.max(top);
            b.groups = saved.groups.clone();
            for (i, t) in saved.tabs.iter().enumerate() {
                let mut tab = Tab::new(self.new_id(), &t.url);
                tab.title = t.title.clone();
                (tab.pinned, tab.group, tab.split) = (t.pinned, t.group, t.split);
                tab.profile = if self.settings.profiles.iter().any(|p| p.id == t.profile) { t.profile.clone() } else { profile.clone() };
                if t.used > 0 {
                    tab.used = t.used;
                }
                self.load_icon(&mut tab);
                if i == saved.active {
                    active = tab.id;
                }
                b.tabs.push(tab);
            }
            b.tidy();
        }
        if let Some(tab) = first {
            if let Some(web) = &tab.web {
                web.set_parent(hwnd);
            }
            crate::web::moved(tab.id, hwnd);
            active = tab.id;
            b.tabs.push(tab);
        }
        if !b.tabs.iter().any(|t| t.profile == profile) {
            let mut tab = Tab::new(self.new_id(), "");
            tab.profile = profile.clone();
            active = tab.id;
            b.tabs.push(tab);
        }
        if active == 0 {
            active = b.tabs.iter().find(|t| t.profile == profile).map_or(0, |t| t.id);
        }
        self.load_sites();
        self.windows.push(b);
        // Restored tabs stay unloaded until they're clicked; only the active one starts.
        self.activate(hwnd, active);
        window::show(hwnd, saved.is_some_and(|s| s.maximized));
        Some(hwnd)
    }

    pub fn close_window(&mut self, hwnd: HWND) {
        self.close_popup();
        let normal_left = self.windows.iter().filter(|w| !w.private && w.hwnd != hwnd).count();
        // Closing the last window is quitting: remember its tabs. Otherwise the user is
        // done with this window.
        if normal_left == 0 {
            self.save_session();
        }
        let Some(i) = self.windows.iter().position(|w| w.hwnd == hwnd) else { return };
        let b = self.windows.remove(i);
        // Tabs that won't come back by themselves can be reopened one by one.
        if !b.private && (normal_left > 0 || !self.settings.restore) {
            for t in b.tabs.iter().filter(|t| t.url.starts_with("http")) {
                self.store.push_closed(&t.url, t.label(), &t.profile);
            }
        }
        for t in &b.tabs {
            self.openers.remove(&t.id);
        }
        if normal_left > 0 && !b.private {
            self.save_session();
        }
        drop(b);
        if self.chat.window() == Some(hwnd) {
            ai::stop(self);
        }
        teach::on_window_closed(self, hwnd);
        update::on_window_closed(self, hwnd);
        self.store.save_settings(&self.settings);
        let last = self.windows.is_empty();
        later(move || unsafe {
            let _ = DestroyWindow(hwnd);
            if last {
                PostQuitMessage(0);
            }
        });
    }

    fn snapshot(&self) -> Session {
        let windows = self.windows.iter().filter(|w| !w.private).map(|w| {
            let tabs: Vec<&Tab> = w.tabs.iter().filter(|t| !t.is_blank()).collect();
            let (bounds, maximized) = w.placement.unwrap_or_else(|| window::placement(w.hwnd));
            SavedWindow {
                active: tabs.iter().position(|t| Some(t.id) == w.active).unwrap_or(0),
                tabs: tabs.iter().map(|t| t.saved()).collect(),
                bounds,
                maximized,
                groups: w.groups.clone(),
                profile: w.profile.clone(),
            }
        });
        Session { windows: windows.collect() }
    }

    pub fn save_session(&mut self) {
        if self.windows.iter().any(|w| !w.private) {
            self.store.save_session(&self.snapshot());
        }
    }

    /// Saves soon, once, however many changes come in.
    pub fn queue_save(&mut self) {
        if !std::mem::replace(&mut self.save_queued, true) {
            after(2000, save_now);
        }
    }

    /// A window has come to rest somewhere else.
    pub fn on_moved(&mut self, hwnd: HWND) {
        self.queue_save();
        let Some(w) = self.win(hwnd) else { return };
        let (active, split) = (w.active, w.active_tab().map_or(0, |t| t.split));
        // Every page that shows, so their own menus open in the right place.
        let shown = w.tabs.iter().filter(|t| Some(t.id) == active || split != 0 && t.split == split);
        for web in shown.chain(&w.panel).filter_map(|t| t.web.as_ref()) {
            unsafe {
                let _ = web.controller.NotifyParentWindowPositionChanged();
            }
        }
    }

    // ---- Engine --------------------------------------------------------------------------

    fn start_engine(&mut self) {
        if self.env.is_some() || std::mem::replace(&mut self.env_starting, true) {
            return;
        }
        let options = CoreWebView2EnvironmentOptions::default();
        unsafe {
            let scheme = CoreWebView2CustomSchemeRegistration::new("frog".into());
            scheme.set_treat_as_secure(true);
            scheme.set_has_authority_component(true);
            options.set_scheme_registrations(vec![Some(scheme.into())]);
            options.set_are_browser_extensions_enabled(true);
            // Edge's own tracker blocking would check every request a second time.
            options.set_enable_tracking_prevention(false);
            let options: ICoreWebView2EnvironmentOptions = options.into();
            let handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(|r, env| {
                later(move || with(|a| a.on_engine(r.and_then(|_| env.ok_or_else(|| E_POINTER.into())))));
                Ok(())
            }));
            let data = h(&self.store.dir.join("engine").to_string_lossy());
            if let Err(e) = CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &data, &options, &handler) {
                self.on_engine(Err(e));
            }
        }
    }

    fn on_engine(&mut self, env: Result<ICoreWebView2Environment>) {
        self.env_starting = false;
        match env {
            Ok(env) => {
                self.env = Some(env);
                self.start_waiting();
                // Once the first pages have had their turn.
                after(5000, || {
                    try_with(|a| a.purge_profiles());
                });
            }
            Err(e) => {
                let text = h(&format!(
                    "Frog couldn't start the Chromium engine (Microsoft Edge WebView2 Runtime).\n\nInstall or repair it from:\nhttps://developer.microsoft.com/microsoft-edge/webview2\n\n{}",
                    e.message()
                ));
                later(move || unsafe {
                    MessageBoxW(None, &text, w!("Frog"), MB_ICONERROR | MB_OK);
                });
            }
        }
    }

    fn start_waiting(&mut self) {
        if self.env.is_some() && self.shield_ready {
            for (hwnd, id) in std::mem::take(&mut self.waiting) {
                self.start_page(hwnd, id);
            }
        }
    }

    pub fn on_engine_exit(&mut self) {
        self.env = None;
        let mut reload = Vec::new();
        for w in &mut self.windows {
            w.peek = None;
            for t in w.tabs.iter_mut().chain(&mut w.panel) {
                t.unload();
            }
            reload.extend(w.shown().into_iter().map(|id| (w.hwnd, id)));
        }
        for (hwnd, id) in reload {
            self.start_page(hwnd, id);
        }
    }

    pub fn engine_version(&self) -> String {
        let Some(env) = &self.env else { return String::new() };
        crate::util::read_pwstr(|p| unsafe { env.BrowserVersionString(p) })
    }

    /// Gives a tab a live page, creating the engine first if need be.
    fn start_page(&mut self, hwnd: HWND, id: TabId) {
        let Some(tab) = self.tab(hwnd, id) else { return };
        if tab.web.is_some() || tab.is_blank() {
            return;
        }
        tab.crashed = false;
        let already = std::mem::replace(&mut tab.starting, true);
        // The first page must not load before the shield can check its requests.
        let Some(env) = self.env.clone().filter(|_| self.shield_ready) else {
            if !already {
                self.waiting.push((hwnd, id));
            }
            self.start_engine();
            return;
        };
        let private = self.win(hwnd).is_some_and(|w| w.private);
        let shared = self.tab(hwnd, id).map(|t| t.shared.clone());
        let profile = self.tab(hwnd, id).map(|t| t.profile.clone()).filter(|p| !p.is_empty() && p != FIRST_PROFILE);
        // A peeked page lives in its own small window.
        let parent = self.win(hwnd).and_then(|w| w.peek.as_ref()).filter(|p| p.tab.id == id).map_or(hwnd, |p| p.hwnd);
        self.start_hop();
        let env2 = env.clone();
        let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |r, controller| {
            later(move || {
                let web = r.ok().and(controller).and_then(|c| Web::attach(c, env2, hwnd, id, shared?).ok());
                with(|a| a.on_page_ready(hwnd, id, web));
            });
            Ok(())
        }));
        let r = (|| unsafe {
            let env = env.cast::<ICoreWebView2Environment10>()?;
            let options = env.CreateCoreWebView2ControllerOptions()?;
            options.SetIsInPrivateModeEnabled(private)?;
            if let Some(name) = profile.filter(|_| !private) {
                options.SetProfileName(&h(&name))?;
            }
            env.CreateCoreWebView2ControllerWithOptions(parent, &options, &handler)
        })();
        if r.is_err() {
            self.on_page_ready(hwnd, id, None);
        }
    }

    fn on_page_ready(&mut self, hwnd: HWND, id: TabId, web: Option<Web>) {
        let paper = self.win(hwnd).map_or(crate::theme::rgb(0xFFFFFF), |w| w.theme.card);
        let opener = self.openers.remove(&id);
        // The tab may have been closed, or sent to a page of the other kind, meanwhile.
        let Some(tab) = self.tab(hwnd, id) else { return };
        tab.starting = false;
        let Some(web) = web else {
            tab.crashed = true;
            tab.loading = false;
            return window::repaint(hwnd);
        };
        if web.internal != tab.url.starts_with("frog:") {
            tab.shared = Shared::new(tab.url.starts_with("frog:"));
            return self.start_page(hwnd, id);
        }
        // A window opened by a script may stay empty for good, so it doesn't wait to be shown.
        tab.arrived = opener.is_some() || web.internal;
        if web.internal {
            web.set_background(paper);
        }
        if !opener.is_some_and(|o| o.give(&web)) {
            web.navigate(&tab.url);
        }
        web.set_scheme(self.settings.appearance.as_str());
        let Some(tab) = self.tab(hwnd, id) else { return };
        tab.web = Some(web);
        tab.loading = true;
        let arrived = tab.arrived;
        let shown = self.is_shown(hwnd, id);
        if let Some(web) = self.tab(hwnd, id).and_then(|t| t.web.as_ref()) {
            web.set_visible(shown && arrived);
        }
        if !arrived {
            // Shown after a while even if it never announces itself.
            after(10_000, move || {
                try_with(|a| a.on_arrived(hwnd, id));
            });
        }
        if !shown {
            // The size it would have, so it lays itself out as if it were seen.
            let settings = self.settings.clone();
            if let Some(l) = self.win(hwnd).map(|w| w.layout(&settings)) {
                if let Some(web) = self.tab(hwnd, id).and_then(|t| t.web.as_ref()) {
                    web.set_bounds(l.page.to_px(l.dpi));
                }
            }
            self.on_hidden(hwnd, id);
        }
        if let Some(w) = self.win(hwnd) {
            w.raise_corners();
        }
        self.relayout(hwnd);
        teach::on_page_ready(self, hwnd, id);
        if self.win(hwnd).is_some_and(|w| w.chat_open && w.panel.as_ref().is_some_and(|p| p.id == id)) {
            return self.focus_chat(hwnd);
        }
        ext::sync(self, hwnd);
        if self.popup.is_none() && self.win(hwnd).is_some_and(|w| w.active == Some(id)) {
            self.focus_page(hwnd);
        }
    }

    /// The page's first content is there: swap the hopping frog for it.
    pub fn on_arrived(&mut self, hwnd: HWND, id: TabId) {
        let shown = self.is_shown(hwnd, id);
        let Some(tab) = self.tab(hwnd, id) else { return };
        if tab.web.is_none() || std::mem::replace(&mut tab.arrived, true) {
            return;
        }
        if let Some(web) = tab.web.as_ref().filter(|_| shown) {
            web.set_visible(true);
        }
        if self.popup.is_none() && self.win(hwnd).is_some_and(|w| w.active == Some(id)) {
            self.focus_page(hwnd);
        }
        window::repaint(hwnd);
    }

    /// The engine's profile behind this window's tabs, if any of them is live.
    pub fn profile(&mut self, hwnd: HWND) -> Option<ICoreWebView2Profile> {
        let w = self.win(hwnd)?;
        let web = w.tabs.iter().filter(|t| t.profile == w.profile).find_map(|t| t.web.as_ref())?;
        web.profile()
    }

    // ---- Loader --------------------------------------------------------------------------

    /// Starts the frog hopping if a page is still on its way in a moment. Fast pages never
    /// see it, and only the frog's own small area is redrawn.
    pub fn start_hop(&mut self) {
        if !std::mem::replace(&mut self.hop_queued, true) {
            after(260, || {
                try_with(|a| a.on_hop());
            });
        }
    }

    fn on_hop(&mut self) {
        self.hop_queued = false;
        let waiting: Vec<HWND> = self.windows.iter().filter(|w| !w.minimized && w.panes().iter().any(|t| t.is_arriving())).map(|w| w.hwnd).collect();
        if waiting.is_empty() {
            self.hop = None;
            return;
        }
        match &mut self.hop {
            Some(hop) => hop.frame += 1,
            None => {
                let Ok(frames) = self.gfx.decode(include_bytes!("../assets/hop.png"), 4096) else { return };
                self.hop = Some(Hop { frames, frame: 0, since: Instant::now() });
            }
        }
        for hwnd in waiting {
            window::repaint_hop(self, hwnd);
        }
        // A page this slow may never come. The frog sits down and waits.
        if self.hop.as_ref().is_some_and(|h| h.since.elapsed() < Duration::from_secs(12) || h.frame % 16 != 0) {
            self.hop_queued = true;
            after(62, || {
                try_with(|a| a.on_hop());
            });
        }
    }

    // ---- Shield --------------------------------------------------------------------------

    fn publish_shield_scope(&self) {
        POPUP_SITES.with_borrow_mut(|s| s.clone_from(&self.settings.popup_sites));
        SHIELD_SCOPE.with(|s| *s.borrow_mut() = (self.settings.shields, self.settings.unshielded_sites.clone()));
    }

    pub fn shield_dir(&self) -> PathBuf {
        self.store.dir.join("shield")
    }

    fn start_shield(&mut self) {
        let (dir, cookies) = (self.shield_dir(), self.settings.block_cookie_notices);
        std::thread::spawn(move || {
            let compiled = shield::load(&dir, cookies);
            dispatch::from_worker(move || {
                shield::install(compiled);
                with(|a| {
                    a.shield_ready = true;
                    a.start_waiting();
                });
                // Leave the network to the first page before fetching lists.
                lists_in(8000);
            });
        });
    }

    pub fn update_lists(&mut self, force: bool) {
        let (dir, cookies) = (self.shield_dir(), self.settings.block_cookie_notices);
        if !force && !shield::needs_update(&dir, cookies) {
            return lists_in(6 * 3600 * 1000);
        }
        if std::mem::replace(&mut self.updating_lists, true) {
            return;
        }
        std::thread::spawn(move || {
            unsafe {
                // Low CPU, disk and network priority.
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
            }
            let result = shield::update(&dir, cookies, force);
            let compiled = matches!(result, Ok(n) if n > 0).then(|| shield::build(&dir, cookies));
            dispatch::from_worker(move || {
                if let Some(c) = compiled {
                    shield::install(c);
                }
                with(|a| {
                    a.updating_lists = false;
                    a.list_error = result.err();
                    a.refresh_internal_pages();
                });
                lists_in(6 * 3600 * 1000);
            });
        });
    }

    pub fn on_blocked(&mut self, hwnd: HWND, id: TabId) {
        let Some(tab) = self.tab(hwnd, id) else { return };
        let now = tab.shared.blocked.get();
        let new = now.saturating_sub(tab.shared.counted.replace(now));
        self.settings.blocked_total += new as u64;
        self.queue_save();
        if self.is_shown(hwnd, id) {
            window::repaint_toolbar(self, hwnd);
        }
    }

    fn toggle_shield(&mut self, hwnd: HWND) {
        let Some(url) = self.active_tab(hwnd).map(|t| t.url.clone()) else { return };
        let site = short_host(&url).to_string();
        if site.is_empty() || !url.starts_with("http") {
            return;
        }
        if !self.settings.unshielded_sites.remove(&site) {
            self.settings.unshielded_sites.insert(site);
        }
        self.publish_shield_scope();
        self.queue_save();
        self.run(hwnd, Cmd::Reload);
    }

    // ---- Tabs ----------------------------------------------------------------------------

    pub fn active_tab(&mut self, hwnd: HWND) -> Option<&mut Tab> {
        let id = self.win(hwnd)?.active?;
        self.win(hwnd)?.tabs.iter_mut().find(|t| t.id == id)
    }

    /// Whether the page is on screen, in a window that isn't minimized.
    pub fn is_shown(&mut self, hwnd: HWND, id: TabId) -> bool {
        self.win(hwnd).is_some_and(|w| !w.minimized && w.shown().contains(&id))
    }

    pub fn activate(&mut self, hwnd: HWND, id: TabId) {
        let pip = self.settings.auto_pip;
        let Some(w) = self.win(hwnd) else { return };
        let Some(profile) = w.tabs.iter().find(|t| t.id == id).map(|t| t.profile.clone()) else { return };
        let before = w.shown();
        w.active = Some(id);
        w.last_active.insert(profile.clone(), id);
        w.scroll_to_active = true;
        // A group folded away opens for the tab that was picked.
        if let Some(g) = w.group_of(id) {
            if let Some(g) = w.groups.iter_mut().find(|x| x.id == g) {
                g.collapsed = false;
            }
        }
        if w.profile != profile {
            w.profile = profile.clone();
            let private = w.private;
            let theme = self.theme(&profile, private);
            if let Some(w) = self.win(hwnd) {
                w.set_theme(theme);
            }
        }
        let after = self.win(hwnd).map(|w| w.shown()).unwrap_or_default();
        for &t in after.iter().filter(|t| !before.contains(t)) {
            self.start_page(hwnd, t);
            self.on_shown(hwnd, t);
        }
        self.start_page(hwnd, id);
        self.relayout(hwnd);
        if !before.contains(&id) {
            let url = self.tab(hwnd, id).map(|t| t.url.clone()).unwrap_or_default();
            teach::on_go(self, hwnd, id, &url);
        }
        // Hide the old page only once the new one is up, so there's no flash between them.
        for &old in before.iter().filter(|t| !after.contains(t)) {
            if pip && self.tab(hwnd, old).is_some_and(|t| t.audible) {
                self.pop_out(hwnd, old);
            }
            // Once the new one has had its turn to show.
            later(move || {
                try_with(|a| {
                    if !a.is_shown(hwnd, old) {
                        a.on_hidden(hwnd, old);
                    }
                });
            });
        }
        window::update_title(self, hwnd);
        if self.popup.is_none() {
            self.focus_page(hwnd);
        }
        self.queue_save();
    }

    fn on_shown(&mut self, hwnd: HWND, id: TabId) {
        let shown = self.is_shown(hwnd, id);
        let Some(tab) = self.tab(hwnd, id) else { return };
        tab.due = None;
        tab.asleep = false;
        tab.used = unix_now();
        if let Some(web) = tab.web.as_ref().filter(|_| shown && tab.arrived) {
            web.set_visible(true);
            if tab.media {
                web.eval("document.pictureInPictureElement&&document.exitPictureInPicture()", |_| {});
            }
        }
    }

    fn on_hidden(&mut self, hwnd: HWND, id: TabId) {
        let sleep = self.settings.sleep_secs;
        let Some(tab) = self.tab(hwnd, id) else { return };
        tab.hidden_since = Instant::now();
        tab.used = unix_now();
        if let Some(web) = &tab.web {
            web.set_visible(false);
            tab.due = (sleep > 0).then(|| Instant::now() + Duration::from_secs(sleep as u64));
        }
        self.arm_sleeper();
    }

    pub fn on_minimized(&mut self, hwnd: HWND, minimized: bool) {
        let Some(w) = self.win(hwnd) else { return };
        if std::mem::replace(&mut w.minimized, minimized) == minimized {
            return;
        }
        usage::watch(self);
        let Some(w) = self.win(hwnd) else { return };
        for id in w.shown() {
            if minimized {
                self.on_hidden(hwnd, id);
            } else {
                self.on_shown(hwnd, id);
            }
        }
    }

    /// Finds out which of these pages would lose something if they closed. Pages that are awake
    /// are asked, and one that doesn't answer isn't waited for.
    fn losses(&mut self, hwnd: HWND, ids: &[TabId], done: impl FnOnce(&mut Self, Vec<(TabId, &'static str)>) + 'static) {
        type Lost = Vec<(TabId, &'static str)>;
        let lost: Rc<RefCell<Lost>> = Rc::default();
        let left = Rc::new(std::cell::Cell::new(0usize));
        let done = Rc::new(std::cell::Cell::new(Some(done)));
        let finish = {
            let (lost, done) = (lost.clone(), done.clone());
            move || {
                if let Some(f) = done.take() {
                    let lost = lost.take();
                    later(move || with(|a| f(a, lost)));
                }
            }
        };
        let Some(w) = self.win(hwnd) else { return };
        for t in w.tabs.iter().filter(|t| ids.contains(&t.id)) {
            if t.shared.downloads.get() > 0 {
                lost.borrow_mut().push((t.id, "A download from here isn't finished yet."));
                continue;
            }
            let Some(web) = t.web.as_ref().filter(|w| !w.internal && (!t.asleep || t.dirty)) else { continue };
            if t.asleep {
                web.resume();
            }
            left.set(left.get() + 1);
            let (id, lost, left, finish) = (t.id, lost.clone(), left.clone(), finish.clone());
            web.eval(LOSES_JS, move |loses| {
                if loses == "true" {
                    lost.borrow_mut().push((id, "What you typed here would be lost."));
                }
                left.set(left.get() - 1);
                if left.get() == 0 {
                    finish();
                }
            });
        }
        if left.get() == 0 {
            if let Some(f) = done.take() {
                f(self, lost.take());
            }
            return;
        }
        after(600, finish);
    }

    /// Closes tabs for the user, who's asked first about one that would lose something.
    pub fn ask_close(&mut self, hwnd: HWND, ids: Vec<TabId>) {
        if self.win(hwnd).is_some_and(|w| w.peek.as_ref().is_some_and(|p| ids.contains(&p.tab.id))) {
            return self.close_peek(hwnd);
        }
        let all = ids.clone();
        self.losses(hwnd, &ids, move |a, lost| {
            for &id in all.iter().filter(|id| !lost.iter().any(|l| l.0 == **id)) {
                a.close_tab(hwnd, id);
            }
            if let Some(&(id, what)) = lost.first() {
                a.activate(hwnd, id);
                popup::open_question(a, hwnd, "Close this tab?", what, "Close Tab", Cmd::CloseTabNow(id));
            }
        });
    }

    /// Whether the window can close right now. If not it closes itself in a moment, or asks.
    pub fn may_close(&mut self, hwnd: HWND) -> bool {
        let Some(w) = self.win(hwnd).filter(|w| !w.closing) else { return true };
        let ids: Vec<TabId> = w.tabs.iter().filter(|t| t.web.is_some()).map(|t| t.id).collect();
        if ids.is_empty() {
            return true;
        }
        self.losses(hwnd, &ids, move |a, lost| match lost.first() {
            None => a.run(hwnd, Cmd::CloseWindowNow),
            Some(&(id, what)) => {
                window::bring_to_front(hwnd);
                a.activate(hwnd, id);
                popup::open_question(a, hwnd, "Close this window?", what, "Close Window", Cmd::CloseWindowNow);
            }
        });
        false
    }

    pub fn close_tab(&mut self, hwnd: HWND, id: TabId) {
        self.openers.remove(&id);
        let Some(w) = self.win(hwnd) else { return };
        if w.peek.as_ref().is_some_and(|p| p.tab.id == id) {
            return self.close_peek(hwnd);
        }
        let Some(i) = w.tabs.iter().position(|t| t.id == id) else { return };
        if w.tabs[i].pinned && !w.tabs[i].is_unloaded() {
            // Closing a pinned tab puts it away; it stays in place, ready to reopen.
            w.tabs[i].unload();
            if w.active == Some(id) {
                self.activate_neighbour(hwnd, i);
            }
            return self.relayout(hwnd);
        }
        if w.tabs[i].is_blank() && w.visible().count() == 1 {
            return window::request_close(hwnd);
        }
        let private = w.private;
        self.take_out(hwnd, id, |a, tab| {
            if !private && tab.url.starts_with("http") {
                a.store.push_closed(&tab.url, tab.label(), &tab.profile);
            }
        });
    }

    /// Takes a tab out of its window and hands it to `f`, then shows what was next to it.
    fn take_out<R>(&mut self, hwnd: HWND, id: TabId, f: impl FnOnce(&mut Self, Tab) -> R) -> Option<R> {
        let w = self.win(hwnd)?;
        let i = w.tabs.iter().position(|t| t.id == id)?;
        let tab = w.tabs.remove(i);
        // The rest of a split stays up.
        let beside = w.tabs.iter().find(|t| tab.split != 0 && t.split == tab.split).map(|t| t.id);
        w.tidy();
        let out = f(self, tab);
        if self.win(hwnd).is_some_and(|w| w.active == Some(id)) {
            match beside {
                Some(other) => self.activate(hwnd, other),
                None => {
                    if let Some(w) = self.win(hwnd) {
                        w.active = None;
                    }
                    self.activate_neighbour(hwnd, i);
                }
            }
        }
        self.relayout(hwnd);
        self.queue_save();
        Some(out)
    }

    /// Moves a tab to a window of its own, with its page as it is.
    fn move_out(&mut self, hwnd: HWND, id: TabId) {
        let Some(w) = self.win(hwnd).filter(|w| w.visible().count() > 1) else { return };
        let private = w.private;
        self.openers.remove(&id);
        let tab = self.take_out(hwnd, id, |_, mut tab| {
            if let Some(web) = &tab.web {
                web.set_visible(false);
            }
            (tab.pinned, tab.group, tab.split, tab.starting, tab.due) = (false, 0, 0, false, None);
            tab
        });
        if tab.is_some() {
            self.make_window(private, None, tab);
        }
    }

    /// Selects the closest loaded, unpinned tab to position `i`, or opens a blank one.
    fn activate_neighbour(&mut self, hwnd: HWND, i: usize) {
        let Some(w) = self.win(hwnd) else { return };
        let next = w.tabs.iter().enumerate()
            .filter(|(_, t)| t.profile == w.profile && Some(t.id) != w.active && !(t.pinned && t.web.is_none()))
            .min_by_key(|(j, _)| if *j >= i { (j - i) * 2 } else { (i - j) * 2 - 1 })
            .map(|(_, t)| t.id);
        match next {
            Some(id) => self.activate(hwnd, id),
            None => self.new_blank_tab(hwnd),
        }
    }

    fn insert_tab(&mut self, hwnd: HWND, mut tab: Tab, after: Option<TabId>) {
        let Some(w) = self.win(hwnd) else { return };
        if tab.profile.is_empty() {
            tab.profile = w.profile.clone();
        }
        let parent = after.and_then(|a| w.tabs.iter().position(|t| t.id == a));
        if let Some(p) = parent.map(|i| &w.tabs[i]).filter(|p| tab.group == 0 && !p.pinned) {
            tab.group = p.group;
        }
        // Past the whole split, not into the middle of it.
        let at = parent.map_or(w.tabs.len(), |i| {
            let s = w.tabs[i].split;
            i + 1 + w.tabs[i + 1..].iter().take_while(|t| s != 0 && t.split == s && tab.split != s).count()
        });
        w.tabs.insert(at, tab);
        w.tidy();
    }

    fn new_blank_tab(&mut self, hwnd: HWND) {
        self.load_sites();
        // Reuse a blank tab instead of piling them up.
        if let Some(id) = self.win(hwnd).and_then(|w| w.visible().find(|t| t.is_blank() && t.split == 0 && t.group == 0).map(|t| t.id)) {
            self.activate(hwnd, id);
        } else {
            let tab = Tab::new(self.new_id(), "");
            let id = tab.id;
            self.insert_tab(hwnd, tab, None);
            self.activate(hwnd, id);
        }
        popup::open_palette(self, hwnd, popup::Mode::NewTab);
    }

    pub fn open_url(&mut self, hwnd: HWND, url: &str, target: Target) {
        // Frog's own pages open once. The engine reports them with a slash at the end.
        if url.starts_with("frog:") {
            if let Some(id) = self.win(hwnd).and_then(|w| w.visible().find(|t| t.url.trim_end_matches('/') == url).map(|t| t.id)) {
                return self.activate(hwnd, id);
            }
        }
        let reuse = self.active_tab(hwnd).filter(|t| target == Target::Current || (target == Target::NewTab && t.is_blank())).map(|t| t.id);
        if let Some(id) = reuse {
            self.navigate(hwnd, id, url);
            return self.focus_page(hwnd);
        }
        let mut tab = Tab::new(self.new_id(), url);
        self.load_icon(&mut tab);
        let (id, current) = (tab.id, self.win(hwnd).and_then(|w| w.active));
        self.insert_tab(hwnd, tab, if target == Target::Background { current } else { None });
        if target == Target::Background {
            self.start_page(hwnd, id);
            self.relayout(hwnd);
            self.queue_save();
        } else {
            self.activate(hwnd, id);
        }
    }

    pub fn open_child(&mut self, hwnd: HWND, parent: TabId, url: String, opener: Opener, background: bool, peek: bool) {
        let mut tab = Tab::new(self.new_id(), if url.is_empty() { "about:blank" } else { &url });
        if peek && url.starts_with("http") {
            drop(opener);
            return self.open_peek(hwnd, tab, None);
        }
        let parent = match self.win(hwnd).and_then(|w| w.peek.as_ref()) {
            Some(p) if p.tab.id == parent => self.win(hwnd).and_then(|w| w.active).unwrap_or(0),
            _ => parent,
        };
        self.load_icon(&mut tab);
        let id = tab.id;
        self.openers.insert(id, opener);
        self.insert_tab(hwnd, tab, Some(parent));
        if background {
            self.start_page(hwnd, id);
            self.relayout(hwnd);
        } else {
            teach::on_child(self, hwnd);
            self.activate(hwnd, id);
        }
    }

    /// Loads an address in a tab that's already there.
    pub fn go(&mut self, hwnd: HWND, id: TabId, url: &str) {
        self.navigate(hwnd, id, url);
    }

    /// Has a tab's page ready to be read, without showing it.
    pub fn wake(&mut self, hwnd: HWND, id: TabId) {
        let shown = self.is_shown(hwnd, id);
        self.start_page(hwnd, id);
        let Some(tab) = self.tab(hwnd, id) else { return };
        if tab.asleep && !shown {
            tab.asleep = false;
            tab.due = Some(Instant::now() + Duration::from_secs(60));
            if let Some(web) = &tab.web {
                web.resume();
            }
            self.arm_sleeper();
        }
    }

    // ---- The assistant's panel -------------------------------------------------------------

    pub fn toggle_chat(&mut self, hwnd: HWND) {
        if self.win(hwnd).is_some_and(|w| w.chat_open) {
            self.close_chat(hwnd);
        } else {
            self.open_chat(hwnd);
        }
    }

    pub fn open_chat(&mut self, hwnd: HWND) {
        let id = self.new_id();
        let Some(w) = self.win(hwnd) else { return };
        w.chat_open = true;
        let id = w.panel.get_or_insert_with(|| Tab::new(id, "frog://chat/")).id;
        self.start_page(hwnd, id);
        self.relayout(hwnd);
        self.on_shown(hwnd, id);
        if let Some(w) = self.win(hwnd) {
            w.raise_corners();
        }
        self.focus_chat(hwnd);
    }

    fn focus_chat(&mut self, hwnd: HWND) {
        if let Some(web) = self.win(hwnd).and_then(|w| w.panel.as_ref()?.web.as_ref()) {
            web.focus();
            web.post_json(r#"{"type":"focus"}"#);
        }
    }

    fn close_chat(&mut self, hwnd: HWND) {
        let Some(w) = self.win(hwnd) else { return };
        (w.chat_open, w.in_chat) = (false, false);
        if let Some(web) = w.panel.as_ref().and_then(|p| p.web.as_ref()) {
            web.set_visible(false);
        }
        self.relayout(hwnd);
        self.focus_page(hwnd);
        // Kept for a minute, so opening it again takes no time.
        after(60_000, move || {
            try_with(|a| {
                if let Some(w) = a.win(hwnd).filter(|w| !w.chat_open) {
                    w.panel = None;
                }
            });
        });
    }

    fn navigate(&mut self, hwnd: HWND, id: TabId, url: &str) {
        if self.win(hwnd).is_some_and(|w| w.active == Some(id)) {
            teach::on_go(self, hwnd, id, url);
        }
        let Some(tab) = self.tab(hwnd, id) else { return };
        let internal = url.starts_with("frog:");
        tab.url = url.to_string();
        tab.title.clear();
        if tab.web.as_ref().is_some_and(|w| w.internal != internal) {
            tab.unload();
        }
        match &tab.web {
            Some(web) => web.navigate(url),
            None => {
                if !tab.starting {
                    tab.shared = Shared::new(internal);
                }
                self.start_page(hwnd, id);
            }
        }
        let host = host_of(url);
        if self.tab(hwnd, id).is_some_and(|t| t.icon_host != host) {
            let icon = self.find_icon(host);
            if let Some(t) = self.tab(hwnd, id) {
                (t.icon, t.icon_host) = (icon, host.to_string());
            }
        }
        self.relayout(hwnd);
        self.queue_save();
    }

    /// Shows the remembered icon for a tab's site until the page provides one.
    fn load_icon(&self, tab: &mut Tab) {
        let host = host_of(&tab.url);
        tab.icon = self.find_icon(host);
        tab.icon_host = host.to_string();
    }

    pub fn find_icon(&self, host: &str) -> Option<ID2D1Bitmap> {
        self.gfx.decode(&self.store.icon(host)?, 32).ok()
    }

    /// Moves a dragged tab to where `over` is, joining its group. Pinned tabs stay among
    /// themselves, and tabs side by side move together.
    pub fn move_tab(&mut self, hwnd: HWND, id: TabId, over: TabId) {
        let Some(w) = self.win(hwnd) else { return };
        let at = |w: &Browser, id| w.tabs.iter().position(|t| t.id == id);
        let (Some(from), Some(to)) = (at(w, id), at(w, over)) else { return };
        let (split, group) = (w.tabs[from].split, w.tabs[to].group);
        if from == to || w.tabs[from].pinned != w.tabs[to].pinned || (split != 0 && split == w.tabs[to].split) {
            return;
        }
        // Coming from above it lands below, as the others move up to fill the gap.
        let down = from < to;
        let moving = |t: &Tab| t.id == id || (split != 0 && t.split == split);
        let mut taken = Vec::new();
        while let Some(i) = w.tabs.iter().position(moving) {
            let mut t = w.tabs.remove(i);
            t.group = group;
            taken.push(t);
        }
        let Some(to) = at(w, over) else { return };
        let mates = w.tabs[to].split;
        let to = if down { to + 1 + w.tabs[to + 1..].iter().take_while(|t| mates != 0 && t.split == mates).count() } else { to };
        w.tabs.splice(to..to, taken);
        w.tidy();
        window::repaint(hwnd);
        self.queue_save();
    }

    /// Takes a dragged tab out of its group and to the end.
    pub fn move_to_end(&mut self, hwnd: HWND, id: TabId) {
        let Some(w) = self.win(hwnd) else { return };
        let Some(i) = w.tabs.iter().position(|t| t.id == id && !t.pinned && t.split == 0) else { return };
        let mut tab = w.tabs.remove(i);
        tab.group = 0;
        w.tabs.push(tab);
        window::repaint(hwnd);
        self.queue_save();
    }

    // ---- Groups --------------------------------------------------------------------------

    /// Puts a tab, and the ones beside it, in a new group and asks for its name.
    fn new_group(&mut self, hwnd: HWND, id: TabId) {
        let g = self.new_id();
        let Some(w) = self.win(hwnd) else { return };
        // The next colour that's not in use.
        let color = (0..8).find(|c| !w.groups.iter().any(|g| g.color == *c)).unwrap_or(0);
        w.groups.push(Group { id: g, color, profile: w.profile.clone(), ..Default::default() });
        self.set_group(hwnd, id, g);
        popup::open_name(self, hwnd, popup::Naming::Group(g));
    }

    fn set_group(&mut self, hwnd: HWND, id: TabId, group: GroupId) {
        let Some(w) = self.win(hwnd) else { return };
        let split = w.tabs.iter().find(|t| t.id == id).map_or(0, |t| t.split);
        for t in w.tabs.iter_mut().filter(|t| t.id == id || (split != 0 && t.split == split)) {
            (t.group, t.pinned) = (group, false);
        }
        w.tidy();
        self.relayout(hwnd);
        self.queue_save();
    }

    fn on_group(&mut self, hwnd: HWND, id: GroupId, cmd: GroupCmd) {
        let Some(w) = self.win(hwnd) else { return };
        let members: Vec<TabId> = w.tabs.iter().filter(|t| t.group == id).map(|t| t.id).collect();
        let Some(g) = w.groups.iter_mut().find(|g| g.id == id) else { return };
        match cmd {
            GroupCmd::Toggle => g.collapsed = !g.collapsed,
            GroupCmd::Color(c) => g.color = c,
            GroupCmd::Rename => return popup::open_name(self, hwnd, popup::Naming::Group(id)),
            GroupCmd::NewTab => {
                g.collapsed = false;
                let mut tab = Tab::new(self.new_id(), "");
                tab.group = id;
                let new = tab.id;
                self.insert_tab(hwnd, tab, members.last().copied());
                self.activate(hwnd, new);
                return popup::open_palette(self, hwnd, popup::Mode::NewTab);
            }
            GroupCmd::Ungroup => {
                for t in w.tabs.iter_mut().filter(|t| t.group == id) {
                    t.group = 0;
                }
                w.tidy();
            }
            GroupCmd::Copy => {
                let name = g.name.clone();
                let text = markdown(w.tabs.iter().filter(|t| t.group == id));
                copy_text(hwnd, &if name.is_empty() { text } else { format!("## {name}\n\n{text}") });
            }
            GroupCmd::Close => {
                self.ask_close(hwnd, members);
            }
        }
        self.relayout(hwnd);
        self.queue_save();
    }

    // ---- Splits --------------------------------------------------------------------------

    /// Shows `other` beside `base`, up to four pages in all.
    pub fn split(&mut self, hwnd: HWND, base: TabId, other: TabId) {
        let new = self.new_id();
        let Some(w) = self.win(hwnd) else { return };
        let Some(b) = w.tabs.iter().find(|t| t.id == base) else { return };
        let (sid, group) = (if b.split != 0 { b.split } else { new }, b.group);
        let full = b.split != 0 && w.tabs.iter().filter(|t| t.split == sid).count() >= 4;
        if base == other || full || w.tabs.iter().any(|t| t.id == other && t.split == sid) {
            return;
        }
        let Some(i) = w.tabs.iter().position(|t| t.id == other) else { return };
        let mut tab = w.tabs.remove(i);
        (tab.split, tab.group, tab.pinned) = (sid, group, false);
        if let Some(b) = w.tabs.iter_mut().find(|t| t.id == base) {
            (b.split, b.pinned) = (sid, false);
        }
        let last = w.tabs.iter().rposition(|t| t.split == sid).unwrap_or(0);
        w.tabs.insert(last + 1, tab);
        w.tidy();
        // The new pane has to be brought up even though the split is already on screen.
        w.active = Some(base);
        self.start_page(hwnd, other);
        self.on_shown(hwnd, other);
        self.activate(hwnd, other);
    }

    fn add_pane(&mut self, hwnd: HWND, pane: Pane) {
        let Some(base) = self.win(hwnd).and_then(|w| w.active) else { return };
        let url = match pane {
            Pane::Tab(id) => return self.split(hwnd, base, id),
            Pane::Blank => String::new(),
            Pane::Note => self.new_note(),
        };
        let tab = Tab::new(self.new_id(), &url);
        let id = tab.id;
        self.insert_tab(hwnd, tab, Some(base));
        self.split(hwnd, base, id);
        if pane == Pane::Blank {
            popup::open_palette(self, hwnd, popup::Mode::NewTab);
        }
    }

    fn unsplit(&mut self, hwnd: HWND) {
        let Some(w) = self.win(hwnd) else { return };
        let before = w.shown();
        let split = w.active_tab().map_or(0, |t| t.split);
        for t in w.tabs.iter_mut().filter(|t| split != 0 && t.split == split) {
            t.split = 0;
        }
        let after = w.shown();
        self.relayout(hwnd);
        for id in before.into_iter().filter(|t| !after.contains(t)) {
            self.on_hidden(hwnd, id);
        }
        self.queue_save();
    }

    /// The user clicked into one of the pages shown side by side.
    pub fn on_page_focus(&mut self, hwnd: HWND, id: TabId) {
        if let Some(w) = self.win(hwnd) {
            w.in_chat = w.panel.as_ref().is_some_and(|p| p.id == id);
            if w.active != Some(id) && w.panes().iter().any(|t| t.id == id) {
                w.active = Some(id);
                window::update_title(self, hwnd);
                self.relayout(hwnd);
            }
        }
    }

    // ---- Peek ----------------------------------------------------------------------------

    /// Shows a page in a small window over the current one. `size` is for extension pop-ups.
    pub fn open_peek(&mut self, hwnd: HWND, mut tab: Tab, size: Option<(f32, f32)>) {
        self.close_peek(hwnd);
        self.load_icon(&mut tab);
        let Some(w) = self.win(hwnd) else { return };
        tab.profile = w.profile.clone();
        let (id, theme) = (tab.id, w.theme);
        let Ok(peek) = Peek::new(hwnd, tab, theme, size) else { return };
        w.peek = Some(peek);
        crate::peek::place(self, hwnd);
        update::place(self, hwnd);
        self.start_page(hwnd, id);
    }

    pub fn peek_url(&mut self, hwnd: HWND, url: &str, size: Option<(f32, f32)>) {
        let tab = Tab::new(self.new_id(), url);
        self.open_peek(hwnd, tab, size);
    }

    pub fn close_peek(&mut self, hwnd: HWND) {
        if let Some(p) = self.win(hwnd).and_then(|w| w.peek.take()) {
            p.close();
            self.focus_page(hwnd);
        }
    }

    /// Turns the peeked page into a tab, or a pane beside the current one, without reloading.
    pub fn keep_peek(&mut self, hwnd: HWND, split: bool) {
        let Some(w) = self.win(hwnd) else { return };
        let (Some(p), active) = (w.peek.take(), w.active) else { return };
        let tab = p.take_tab(hwnd);
        let id = tab.id;
        self.insert_tab(hwnd, tab, active);
        match active.filter(|_| split) {
            Some(base) => self.split(hwnd, base, id),
            None => self.activate(hwnd, id),
        }
        if let Some(w) = self.win(hwnd) {
            w.raise_corners();
        }
    }

    /// Escape on an empty new tab closes it, if there's something to go back to.
    pub fn close_empty_tab(&mut self, hwnd: HWND) {
        let more = self.win(hwnd).is_some_and(|w| w.visible().any(|t| !t.is_blank() && !(t.pinned && t.is_unloaded())));
        if let Some(id) = self.active_tab(hwnd).filter(|t| more && t.is_blank()).map(|t| t.id) {
            self.close_tab(hwnd, id);
        }
    }

    pub fn on_escape(&mut self, hwnd: HWND, id: TabId) {
        if self.win(hwnd).is_some_and(|w| w.peek.as_ref().is_some_and(|p| p.tab.id == id)) {
            self.close_peek(hwnd);
        }
    }

    // ---- Media ---------------------------------------------------------------------------

    /// Floats the page's playing video over other windows.
    pub fn pop_out(&mut self, hwnd: HWND, id: TabId) {
        if let Some(web) = self.tab(hwnd, id).and_then(|t| t.web.as_ref()) {
            web.eval_as_user(
                "(()=>{const v=[...document.querySelectorAll('video')].filter(v=>v.readyState>1).sort((a,b)=>(a.paused-b.paused)||b.clientWidth-a.clientWidth)[0];\
                 if(document.pictureInPictureElement)document.exitPictureInPicture();else if(v){v.disablePictureInPicture=false;v.requestPictureInPicture()}})()",
            );
        }
    }

    fn play_pause(&mut self, hwnd: HWND, id: TabId) {
        if let Some(web) = self.tab(hwnd, id).and_then(|t| t.web.as_ref()) {
            web.eval_as_user(
                "(()=>{const m=[...document.querySelectorAll('video,audio')],on=m.filter(e=>!e.paused&&!e.ended);\
                 if(on.length){on.forEach(e=>e.pause());window.__frogPaused=on}\
                 else{const p=(window.__frogPaused||[]).filter(e=>e.isConnected);const b=document.querySelector('[data-testid=control-button-playpause]');\
                 if(p.length)p.forEach(e=>e.play());else if(b)b.click();else if(m[0])m[0].play()}})()",
            );
        }
    }

    // ---- Profiles ------------------------------------------------------------------------

    pub fn switch_profile(&mut self, hwnd: HWND, i: usize) {
        let Some(id) = self.settings.profiles.get(i).map(|p| p.id.clone()) else { return };
        let Some(w) = self.win(hwnd).filter(|w| !w.private && w.profile != id) else { return };
        let last = w.last_active.get(&id).copied().filter(|l| w.tabs.iter().any(|t| t.id == *l));
        match last.or_else(|| w.tabs.iter().find(|t| t.profile == id && !t.pinned).map(|t| t.id)) {
            Some(tab) => self.activate(hwnd, tab),
            None => {
                let mut tab = Tab::new(self.new_id(), "");
                tab.profile = id;
                let new = tab.id;
                self.insert_tab(hwnd, tab, None);
                self.activate(hwnd, new);
            }
        }
    }

    fn new_profile(&mut self, hwnd: HWND) {
        let n = (2..).find(|n| !self.settings.profiles.iter().any(|p| p.name == format!("Profile {n}"))).unwrap_or(2);
        // Never the name of an earlier one, whose logins might still be there.
        let id = format!("p{:x}", crate::util::unix_ms());
        let theme = crate::theme::PALETTES[(self.settings.profiles.len() * 3) % crate::theme::PALETTES.len()].0;
        self.settings.profiles.push(Profile { id: id.clone(), name: format!("Profile {n}"), theme: theme.into() });
        self.queue_save();
        self.switch_profile(hwnd, self.settings.profiles.len() - 1);
        popup::open_name(self, hwnd, popup::Naming::Profile(id));
    }

    /// Sets a group's or profile's name.
    pub fn set_name(&mut self, hwnd: HWND, what: &popup::Naming, name: &str) {
        let name: String = name.trim().chars().take(40).collect();
        match what {
            popup::Naming::Group(id) => {
                if let Some(g) = self.win(hwnd).and_then(|w| w.groups.iter_mut().find(|g| g.id == *id)) {
                    g.name = name;
                }
            }
            popup::Naming::Profile(id) => {
                if let Some(p) = self.settings.profiles.iter_mut().find(|p| p.id == *id && !name.is_empty()) {
                    p.name = name;
                }
                self.refresh_internal_pages();
            }
        }
        self.relayout(hwnd);
        self.queue_save();
    }

    // ---- New tab page, archive, notes ----------------------------------------------------

    /// Sites for the new tab page: the chosen ones, or those visited most.
    pub fn load_sites(&mut self) {
        let sites = if self.settings.sites.is_empty() { self.store.top_sites(8) } else { self.settings.sites.clone() };
        self.sites = sites.into_iter().map(|s| (s.clone(), self.find_icon(host_of(&s.url)))).collect();
        self.ai_icons = ASSISTANTS.iter().map(|a| self.find_icon(host_of(a.1))).collect();
    }

    /// Puts away tabs that weren't looked at for the chosen time. They stay in the history page.
    fn archive_old(&mut self) {
        if self.settings.archive_hours == 0 {
            return;
        }
        let limit = unix_now() - self.settings.archive_hours as i64 * 3600;
        // A private tab would be gone for good.
        for w in self.windows.iter_mut().filter(|w| !w.private) {
            let shown = w.shown();
            let old = |t: &Tab| t.used < limit && !t.pinned && !t.keep_awake && !t.audible && !t.dirty && !t.is_blank() && !shown.contains(&t.id);
            for t in w.tabs.extract_if(.., |t| old(t)) {
                self.store.push_closed(&t.url, t.label(), &t.profile);
            }
            w.tidy();
            window::repaint(w.hwnd);
        }
    }

    fn new_note(&self) -> String {
        format!("frog://note/{:x}", crate::util::unix_ms())
    }

    fn on_tab(&mut self, hwnd: HWND, id: TabId, cmd: TabCmd) {
        match cmd {
            TabCmd::Close => {
                // From the menu, closing a pinned tab that's already put away removes it.
                self.ask_close(hwnd, vec![id]);
            }
            TabCmd::CloseOthers => {
                let ids: Vec<TabId> = self.win(hwnd).map(|w| w.visible().filter(|t| t.id != id && !t.pinned).map(|t| t.id).collect()).unwrap_or_default();
                self.activate(hwnd, id);
                self.ask_close(hwnd, ids);
            }
            TabCmd::Pin => {
                if let Some(w) = self.win(hwnd) {
                    if let Some(i) = w.tabs.iter().position(|t| t.id == id && !t.is_blank() && t.split == 0) {
                        let mut tab = w.tabs.remove(i);
                        tab.pinned = !tab.pinned;
                        tab.group = 0;
                        let at = w.tabs.iter().filter(|t| t.pinned).count();
                        w.tabs.insert(at, tab);
                    }
                }
                self.relayout(hwnd);
                self.queue_save();
            }
            TabCmd::Mute => {
                if let Some(web) = self.tab(hwnd, id).and_then(|t| t.web.as_ref()) {
                    web.toggle_mute();
                }
            }
            TabCmd::KeepAwake => {
                if let Some(t) = self.tab(hwnd, id) {
                    t.keep_awake = !t.keep_awake;
                    if !t.keep_awake && t.hidden_since.elapsed() > Duration::ZERO && t.web.is_some() {
                        t.due = Some(Instant::now());
                    }
                }
                if let Some(active) = self.win(hwnd).and_then(|w| w.active) {
                    if let Some(t) = self.tab(hwnd, active) {
                        t.due = None;
                    }
                }
                self.arm_sleeper();
            }
            TabCmd::Sleep => {
                if self.win(hwnd).is_some_and(|w| w.active == Some(id)) {
                    let i = self.win(hwnd).and_then(|w| w.tabs.iter().position(|t| t.id == id)).unwrap_or(0);
                    self.activate_neighbour(hwnd, i);
                }
                self.put_to_sleep(hwnd, id);
            }
            TabCmd::Duplicate => {
                if let Some((url, profile)) = self.tab(hwnd, id).map(|t| (t.url.clone(), t.profile.clone())).filter(|t| !t.0.is_empty()) {
                    let mut tab = Tab::new(self.new_id(), &url);
                    tab.profile = profile;
                    let new = tab.id;
                    self.insert_tab(hwnd, tab, Some(id));
                    self.activate(hwnd, new);
                }
            }
            TabCmd::CopyLink => {
                if let Some(url) = self.tab(hwnd, id).map(|t| t.url.clone()) {
                    copy_text(hwnd, &url);
                }
            }
            TabCmd::NewGroup => self.new_group(hwnd, id),
            TabCmd::ToGroup(g) => self.set_group(hwnd, id, g),
            TabCmd::LeaveGroup => self.set_group(hwnd, id, 0),
            TabCmd::Split => {
                if let Some(base) = self.win(hwnd).and_then(|w| w.active) {
                    self.split(hwnd, base, id);
                }
            }
            TabCmd::PlayPause => self.play_pause(hwnd, id),
            TabCmd::PopOut => self.pop_out(hwnd, id),
            TabCmd::AddToStart => {
                if let Some((title, url)) = self.tab(hwnd, id).map(|t| (t.label().to_string(), t.url.clone())) {
                    // The first choice keeps the sites that were showing.
                    if self.settings.sites.is_empty() {
                        self.load_sites();
                        self.settings.sites = self.sites.iter().map(|s| s.0.clone()).take(7).collect();
                    }
                    self.settings.sites.retain(|s| s.url != url);
                    self.settings.sites.push(Site { title, url });
                    self.settings.sites.truncate(16);
                    self.load_sites();
                    self.queue_save();
                }
            }
            TabCmd::NewWindow => {
                if self.tab(hwnd, id).is_some_and(|t| !t.is_blank()) {
                    self.move_out(hwnd, id);
                }
            }
        }
    }

    // ---- Sleep ---------------------------------------------------------------------------

    /// Lets go of a page now. One with something typed in it is only frozen, and one with a
    /// download goes on until that's done.
    fn put_to_sleep(&mut self, hwnd: HWND, id: TabId) {
        let Some(t) = self.tab(hwnd, id) else { return };
        if t.shared.downloads.get() > 0 {
            t.due = Some(Instant::now() + Duration::from_secs(30));
            return self.arm_sleeper();
        }
        match t.web.as_ref().filter(|w| !w.internal && !t.asleep) {
            Some(web) => web.eval(DIRTY_JS, move |dirty| {
                later(move || {
                    try_with(|a| {
                        if dirty == "true" {
                            a.freeze(hwnd, id, true, Duration::ZERO);
                        } else if !a.is_shown(hwnd, id) {
                            if let Some(t) = a.tab(hwnd, id) {
                                t.unload();
                            }
                        }
                        window::repaint(hwnd);
                    });
                });
            }),
            None if t.asleep && t.dirty => {}
            None => t.unload(),
        }
        window::repaint(hwnd);
    }

    /// Sets one timer for the next tab that is due, or none if nothing is waiting.
    fn arm_sleeper(&mut self) {
        let next = self.windows.iter().flat_map(|w| w.tabs.iter()).filter_map(|t| t.due).min();
        if next == self.sleeper.map(|s| s.0) {
            return;
        }
        if let Some((_, timer)) = self.sleeper.take() {
            dispatch::cancel(timer);
        }
        if let Some(at) = next {
            let ms = at.saturating_duration_since(Instant::now()).as_millis() as u32 + 50;
            let timer = after(ms, || {
                try_with(|a| {
                    a.sleeper = None;
                    a.sleep_due_tabs();
                });
            });
            self.sleeper = Some((at, timer));
        }
    }

    fn sleep_due_tabs(&mut self) {
        let now = Instant::now();
        let release = Duration::from_secs(self.settings.release_mins as u64 * 60);
        // A page still arriving gets some more time. One that only waits for its last trackers
        // doesn't, since those may never answer.
        let patience = Duration::from_secs(self.settings.sleep_secs as u64 * 2);
        let mut freeze = Vec::new();
        let used: Vec<TabId> = self.windows.iter().flat_map(|w| &w.tabs).map(|t| t.id).filter(|&id| self.chat.is_using(id) || teach::is_using(self, id)).collect();
        for w in &mut self.windows {
            let hwnd = w.hwnd;
            for t in w.tabs.iter_mut() {
                if t.due.is_none_or(|d| d > now) {
                    continue;
                }
                if used.contains(&t.id) {
                    t.due = Some(now + Duration::from_secs(30));
                    continue;
                }
                t.due = None;
                if t.asleep {
                    if !t.dirty && !t.keep_awake && t.shared.downloads.get() == 0 {
                        t.unload();
                    }
                } else if t.keep_awake || t.audible {
                    // Reconsidered when that changes.
                } else if t.shared.downloads.get() > 0 {
                    t.due = Some(now + Duration::from_secs(30));
                } else if t.loading && !t.shared.ready.get() && t.hidden_since.elapsed() < patience {
                    t.due = Some(now + Duration::from_secs(5));
                } else {
                    freeze.push((hwnd, t.id));
                }
            }
            window::repaint(hwnd);
        }
        for (hwnd, id) in freeze {
            if let Some(web) = self.tab(hwnd, id).and_then(|t| t.web.as_ref()) {
                web.eval(DIRTY_JS, move |dirty| {
                    later(move || {
                        try_with(|a| a.freeze(hwnd, id, dirty == "true", release));
                    });
                });
            }
        }
        self.arm_sleeper();
    }

    fn freeze(&mut self, hwnd: HWND, id: TabId, dirty: bool, release: Duration) {
        if self.is_shown(hwnd, id) {
            return;
        }
        let Some(tab) = self.tab(hwnd, id) else { return };
        tab.dirty = dirty;
        if let Some(web) = &tab.web {
            web.suspend(move |ok| {
                later(move || {
                    try_with(|a| {
                        if a.is_shown(hwnd, id) {
                            return;
                        }
                        let Some(tab) = a.tab(hwnd, id) else { return };
                        tab.asleep = ok;
                        tab.due = match (ok, release.is_zero()) {
                            (true, true) => None,
                            (true, false) => Some(Instant::now() + release),
                            // Something on the page is still busy; try again later.
                            (false, _) => Some(Instant::now() + Duration::from_secs(15)),
                        };
                        a.arm_sleeper();
                        window::repaint(hwnd);
                    });
                });
            });
        }
    }

    pub fn sleeping_count(&self) -> usize {
        self.windows.iter().flat_map(|w| &w.tabs).filter(|t| t.asleep || (t.is_unloaded() && !t.crashed && !t.is_blank())).count()
    }

    pub fn engine(&self) -> Option<&ICoreWebView2Environment> {
        self.env.as_ref()
    }

    // ---- Page events ---------------------------------------------------------------------

    pub fn on_loading(&mut self, hwnd: HWND, id: TabId, on: bool) {
        if let Some(t) = self.tab(hwnd, id) {
            t.loading = on;
            t.shared.counted.set(0);
        }
        window::repaint(hwnd);
    }

    pub fn on_loaded(&mut self, hwnd: HWND, id: TabId, ok: bool) {
        let private = self.win(hwnd).is_none_or(|w| w.private);
        let Some(t) = self.tab(hwnd, id) else { return };
        t.loading = false;
        let (url, title) = (t.url.clone(), t.title.clone());
        crate::peek::fit(self, hwnd, id);
        if ok && !private {
            self.store.record_visit(&url, &title);
        }
        window::repaint(hwnd);
        self.queue_save();
    }

    pub fn on_page(&mut self, hwnd: HWND, id: TabId, url: String, title: String, back: bool, forward: bool) {
        let private = self.win(hwnd).is_none_or(|w| w.private);
        let Some(t) = self.tab(hwnd, id) else { return };
        (t.can_back, t.can_forward) = (back, forward);
        // The engine reports about:blank before the first real navigation.
        let real = !url.is_empty() && !(url == "about:blank" && !t.url.is_empty());
        let moved = real && t.url != url;
        let retitled = !title.is_empty() && t.title != title && real;
        if moved {
            t.url = url.clone();
        }
        if retitled {
            t.title = title.clone();
        }
        let in_page = moved && !t.loading;
        if !private {
            if in_page {
                self.store.record_visit(&url, &title);
            } else if retitled {
                self.store.update_title(&url, &title);
            }
        }
        if self.win(hwnd).is_some_and(|w| w.active == Some(id)) {
            window::update_title(self, hwnd);
        }
        window::repaint(hwnd);
        if moved || retitled {
            self.queue_save();
        }
    }

    pub fn on_favicon(&mut self, hwnd: HWND, id: TabId, page: &str, png: &[u8]) {
        let host = host_of(page).to_string();
        let Ok(icon) = self.gfx.decode(png, 32) else { return };
        if self.win(hwnd).is_some_and(|w| !w.private) {
            self.store.save_icon(&host, png);
        }
        if let Some(t) = self.tab(hwnd, id) {
            t.icon = Some(icon);
            t.icon_host = host;
        }
        window::repaint(hwnd);
    }

    pub fn on_page_color(&mut self, hwnd: HWND, id: TabId, color: Option<Color>) {
        let Some(t) = self.tab(hwnd, id) else { return };
        if t.color != color {
            t.color = color;
            window::repaint(hwnd);
        }
    }

    pub fn on_audio(&mut self, hwnd: HWND, id: TabId, audible: bool, muted: bool) {
        let shown = self.is_shown(hwnd, id);
        let sleep = self.settings.sleep_secs;
        let Some(t) = self.tab(hwnd, id) else { return };
        (t.audible, t.muted) = (audible, muted);
        t.media |= audible;
        if !audible && !shown && sleep > 0 {
            t.due = Some(Instant::now() + Duration::from_secs(sleep as u64));
            self.arm_sleeper();
        }
        window::repaint(hwnd);
    }

    pub fn on_crash(&mut self, hwnd: HWND, id: TabId) {
        if let Some(t) = self.tab(hwnd, id) {
            t.unload();
            t.crashed = true;
        }
        window::repaint(hwnd);
    }

    // ---- Commands ------------------------------------------------------------------------

    pub fn run(&mut self, hwnd: HWND, cmd: Cmd) {
        let Some(active) = self.win(hwnd).map(|w| w.active) else { return };
        let on_view = |a: &mut App, f: &dyn Fn(&ICoreWebView2)| {
            if let Some(web) = a.active_tab(hwnd).and_then(|t| t.web.as_ref()) {
                f(&web.view);
            }
        };
        match cmd {
            Cmd::NewTab => self.new_blank_tab(hwnd),
            Cmd::NewWindow | Cmd::NewPrivateWindow => {
                if let Some(new) = self.open_window(cmd == Cmd::NewPrivateWindow, None) {
                    if self.active_tab(new).is_some_and(|t| t.is_blank()) {
                        popup::open_palette(self, new, popup::Mode::NewTab);
                    }
                }
            }
            Cmd::CloseTab => {
                if let Some(id) = active {
                    self.ask_close(hwnd, vec![id]);
                }
            }
            Cmd::CloseTabNow(id) => self.close_tab(hwnd, id),
            Cmd::CloseWindowNow => {
                if let Some(w) = self.win(hwnd) {
                    w.closing = true;
                }
                window::request_close(hwnd);
            }
            Cmd::Nothing => self.focus_page(hwnd),
            Cmd::PopupMenu => popup::open_popup_menu(self, hwnd),
            Cmd::OpenPopup(i) => {
                if let Some(url) = self.active_tab(hwnd).and_then(|t| t.shared.popups.borrow().get(i).cloned()) {
                    self.open_url(hwnd, &url, Target::NewTab);
                }
            }
            Cmd::AllowPopups => {
                let Some(site) = self.active_tab(hwnd).map(|t| short_host(&t.url).to_string()).filter(|s| !s.is_empty()) else { return };
                if !self.settings.popup_sites.remove(&site) {
                    self.settings.popup_sites.insert(site);
                }
                self.publish_shield_scope();
                self.queue_save();
                self.refresh_internal_pages();
                self.run(hwnd, Cmd::Reload);
            }
            Cmd::ShowDownload(i) => {
                if let Some((file, _)) = self.downloads.get(i) {
                    show_in_folder(file);
                }
            }
            Cmd::DownloadsFolder => open_folder("shell:Downloads", ""),
            Cmd::CloseWindow => window::request_close(hwnd),
            Cmd::Reopen => {
                self.reopen(hwnd, None);
            }
            Cmd::NextTab | Cmd::PrevTab => {
                let Some(w) = self.win(hwnd) else { return };
                let ids: Vec<TabId> = w.visible().filter(|t| !(t.pinned && t.is_unloaded())).map(|t| t.id).collect();
                if let Some(i) = ids.iter().position(|&i| Some(i) == active) {
                    let step = if cmd == Cmd::NextTab { 1 } else { ids.len() - 1 };
                    self.activate(hwnd, ids[(i + step) % ids.len()]);
                }
            }
            Cmd::GoToTab(n) => {
                let Some(w) = self.win(hwnd) else { return };
                // Ctrl+9 is always the last tab.
                let t = if n == 8 { w.visible().last() } else { w.visible().nth(n) };
                if let Some(id) = t.map(|t| t.id) {
                    self.activate(hwnd, id);
                }
            }
            Cmd::Address => {
                let blank = self.active_tab(hwnd).is_none_or(|t| t.is_blank());
                popup::open_palette(self, hwnd, if blank { popup::Mode::NewTab } else { popup::Mode::Address });
            }
            Cmd::Back if self.active_tab(hwnd).is_some_and(|t| t.can_back) => {
                teach::on_back(self, hwnd);
                on_view(self, &|v| unsafe { let _ = v.GoBack(); })
            }
            Cmd::Back => on_view(self, &|v| unsafe { let _ = v.GoBack(); }),
            Cmd::Forward => on_view(self, &|v| unsafe { let _ = v.GoForward(); }),
            Cmd::Reload => {
                let (loading, live) = self.active_tab(hwnd).map_or((false, false), |t| (t.loading, t.web.is_some()));
                if !live {
                    if let Some(id) = active {
                        self.start_page(hwnd, id);
                        self.relayout(hwnd);
                    }
                } else if loading {
                    on_view(self, &|v| unsafe { let _ = v.Stop(); });
                } else {
                    on_view(self, &|v| unsafe { let _ = v.Reload(); });
                }
            }
            Cmd::HardReload => on_view(self, &|v| unsafe {
                let _ = v.CallDevToolsProtocolMethod(w!("Page.reload"), w!("{\"ignoreCache\":true}"), None);
            }),
            Cmd::ToggleSidebar if self.win(hwnd).is_some_and(|w| w.is_narrow()) => {
                // There's no room for it by itself, so it comes and goes in this window only.
                if let Some(w) = self.win(hwnd) {
                    w.sidebar_anyway = !w.sidebar_anyway;
                }
                self.relayout(hwnd);
            }
            Cmd::ToggleSidebar => {
                self.settings.sidebar_open = !self.settings.sidebar_open;
                self.queue_save();
                for hwnd in self.windows.iter().map(|w| w.hwnd).collect::<Vec<_>>() {
                    self.relayout(hwnd);
                }
            }
            Cmd::Usage => usage::open(self, hwnd),
            Cmd::Update => update::go(self),
            Cmd::CopyLink => {
                if let Some(id) = active {
                    self.on_tab(hwnd, id, TabCmd::CopyLink);
                }
            }
            Cmd::TogglePin => {
                if let Some(id) = active {
                    self.on_tab(hwnd, id, TabCmd::Pin);
                }
            }
            Cmd::Downloads => {
                // The engine's own list hangs on to a page.
                match self.active_tab(hwnd).and_then(|t| t.web.as_ref()) {
                    Some(web) => web.show_downloads(),
                    None => popup::open_downloads_menu(self, hwnd),
                }
            }
            Cmd::History => self.open_url(hwnd, "frog://history", Target::NewTab),
            Cmd::Settings => self.open_url(hwnd, "frog://settings", Target::NewTab),
            Cmd::Fullscreen => {
                let on = self.win(hwnd).is_some_and(|w| w.fullscreen.is_none());
                self.set_fullscreen(hwnd, on);
            }
            Cmd::ToggleShield => self.toggle_shield(hwnd),
            Cmd::Menu => popup::open_main_menu(self, hwnd),
            Cmd::ShieldPanel => popup::open_shield_panel(self, hwnd),
            Cmd::OnTab(id, cmd) => self.on_tab(hwnd, id, cmd),
            Cmd::OnGroup(id, cmd) => self.on_group(hwnd, id, cmd),
            Cmd::GroupTab => {
                if let Some(id) = active {
                    self.new_group(hwnd, id);
                }
            }
            Cmd::AddMenu => popup::open_add_menu(self, hwnd),
            Cmd::AddPane(pane) => self.add_pane(hwnd, pane),
            Cmd::Unsplit => self.unsplit(hwnd),
            Cmd::NextPane => {
                if let Some(w) = self.win(hwnd) {
                    let ids: Vec<TabId> = w.panes().iter().map(|t| t.id).collect();
                    if let Some(i) = ids.iter().position(|&i| Some(i) == active) {
                        self.activate(hwnd, ids[(i + 1) % ids.len()]);
                    }
                }
            }
            Cmd::ToggleTabsOnTop => {
                self.settings.tabs_on_top = !self.settings.tabs_on_top;
                self.queue_save();
                for hwnd in self.windows.iter().map(|w| w.hwnd).collect::<Vec<_>>() {
                    self.relayout(hwnd);
                }
                self.refresh_internal_pages();
            }
            Cmd::ProfileMenu => popup::open_profile_menu(self, hwnd),
            Cmd::SwitchProfile(i) => self.switch_profile(hwnd, i),
            Cmd::NextProfile => {
                if let Some(at) = self.win(hwnd).map(|w| w.profile.clone()).and_then(|p| self.settings.profiles.iter().position(|q| q.id == p)) {
                    self.switch_profile(hwnd, (at + 1) % self.settings.profiles.len());
                }
            }
            Cmd::NewProfile => self.new_profile(hwnd),
            Cmd::RenameProfile => {
                if let Some(id) = self.win(hwnd).map(|w| w.profile.clone()) {
                    popup::open_name(self, hwnd, popup::Naming::Profile(id));
                }
            }
            Cmd::ProfileTheme(i) => {
                let id = self.win(hwnd).map(|w| w.profile.clone());
                if let Some(p) = self.settings.profiles.iter_mut().find(|p| Some(&p.id) == id.as_ref()) {
                    p.theme = crate::theme::PALETTES[i as usize % crate::theme::PALETTES.len()].0.into();
                }
                self.retheme();
                self.queue_save();
                self.refresh_internal_pages();
            }
            Cmd::ClosedMenu => popup::open_closed_menu(self, hwnd),
            Cmd::ReopenOne(id) => self.reopen(hwnd, Some(id)),
            Cmd::Bookmark => {
                if let Some((url, title)) = self.active_tab(hwnd).filter(|t| t.url.starts_with("http")).map(|t| (t.url.clone(), t.label().to_string())) {
                    self.store.toggle_bookmark(&url, &title);
                    self.refresh_internal_pages();
                    window::repaint(hwnd);
                }
            }
            Cmd::Bookmarks => self.open_url(hwnd, "frog://bookmarks", Target::NewTab),
            Cmd::Notes => self.open_url(hwnd, "frog://notes", Target::NewTab),
            Cmd::NewNote => {
                let url = self.new_note();
                self.open_url(hwnd, &url, Target::NewTab);
            }
            Cmd::CopyTabs => {
                if let Some(w) = self.win(hwnd) {
                    let mut text = String::new();
                    for g in w.groups.iter().filter(|g| g.profile == w.profile) {
                        let name = if g.name.is_empty() { "Group" } else { &g.name };
                        text.push_str(&format!("## {name}\n\n{}\n", markdown(w.visible().filter(|t| t.group == g.id))));
                    }
                    text.push_str(&markdown(w.visible().filter(|t| t.group == 0)));
                    copy_text(hwnd, &text);
                }
            }
            Cmd::PopOut => {
                if let Some(id) = active {
                    self.pop_out(hwnd, id);
                }
            }
            Cmd::MoreMenu => popup::open_more_menu(self, hwnd),
            Cmd::Find => {
                self.focus_page(hwnd);
                window::press_ctrl(b'F');
            }
            Cmd::Print => on_view(self, &|v| unsafe {
                if let Ok(v) = v.cast::<ICoreWebView2_16>() {
                    let _ = v.ShowPrintUI(COREWEBVIEW2_PRINT_DIALOG_KIND_BROWSER);
                }
            }),
            Cmd::DevTools => on_view(self, &|v| unsafe { let _ = v.OpenDevToolsWindow(); }),
            Cmd::ZoomReset => {
                if let Some(web) = self.active_tab(hwnd).and_then(|t| t.web.as_ref()) {
                    unsafe {
                        let _ = web.controller.SetZoomFactor(1.0);
                    }
                }
            }
            Cmd::ZoomIn | Cmd::ZoomOut => {
                if let Some(web) = self.active_tab(hwnd).and_then(|t| t.web.as_ref()) {
                    let mut z = 1.0;
                    unsafe {
                        let _ = web.controller.ZoomFactor(&mut z);
                        let _ = web.controller.SetZoomFactor((z + if cmd == Cmd::ZoomIn { 0.1 } else { -0.1 }).clamp(0.3, 4.0));
                    }
                }
            }
            Cmd::Extensions => self.open_url(hwnd, "frog://extensions", Target::NewTab),
            Cmd::ExtensionMenu => ext::open_menu(self, hwnd),
            Cmd::OpenExtension(i) => ext::open_popup(self, hwnd, i),
            Cmd::GetExtension => ext::fetch(self, hwnd),
            Cmd::AddExtension => ext::install_fetched(self, hwnd),
            Cmd::AiMenu => popup::open_ai_menu(self, hwnd),
            Cmd::Chat => self.toggle_chat(hwnd),
            Cmd::Voice => voice::hold(self, hwnd),
            Cmd::Assistant(i) => {
                if let Some((_, url)) = ASSISTANTS.get(i) {
                    let blank = self.active_tab(hwnd).is_some_and(|t| t.is_blank());
                    self.open_url(hwnd, url, if blank { Target::Current } else { Target::NewTab });
                }
            }
            Cmd::OpenSite(i) => {
                if let Some(url) = self.sites.get(i).map(|s| s.0.url.clone()) {
                    self.open_url(hwnd, &url, Target::Current);
                }
            }
            Cmd::RemoveSite(i) => {
                self.settings.sites = self.sites.iter().map(|s| s.0.clone()).collect();
                if i < self.settings.sites.len() {
                    self.settings.sites.remove(i);
                }
                self.load_sites();
                self.queue_save();
                window::repaint(hwnd);
            }
        }
    }

    pub fn reopen(&mut self, hwnd: HWND, id: Option<i64>) {
        let Some((url, profile)) = self.store.take_closed(id) else { return };
        if let Some(i) = self.settings.profiles.iter().position(|p| p.id == profile) {
            self.switch_profile(hwnd, i);
        }
        self.open_url(hwnd, &url, Target::NewTab);
    }

    pub fn set_fullscreen(&mut self, hwnd: HWND, on: bool) {
        let Some(w) = self.win(hwnd) else { return };
        if on == w.fullscreen.is_some() {
            return;
        }
        w.fullscreen = if on { Some(window::enter_fullscreen(hwnd)) } else { w.fullscreen.take().and_then(|p| { window::leave_fullscreen(hwnd, p); None }) };
        self.relayout(hwnd);
    }

    pub fn close_popup(&mut self) {
        if let Some(p) = self.popup.take() {
            let hwnd = p.hwnd;
            later(move || unsafe {
                let _ = DestroyWindow(hwnd);
            });
        }
    }

    pub fn focus_page(&mut self, hwnd: HWND) {
        // Whoever is typing in the chat goes on typing there while pages come and go.
        if self.popup.is_some() || self.win(hwnd).is_some_and(|w| w.in_chat && w.chat_open) {
            return;
        }
        if let Some(web) = self.active_tab(hwnd).and_then(|t| t.web.as_ref()) {
            web.focus();
        }
    }

    pub fn relayout(&mut self, hwnd: HWND) {
        window::relayout(self, hwnd);
    }

    pub fn on_system_theme(&mut self) {
        let dark = window::system_is_dark();
        if dark != self.system_dark {
            self.system_dark = dark;
            self.retheme();
        }
    }

    fn retheme(&mut self) {
        for i in 0..self.windows.len() {
            let w = &self.windows[i];
            let (hwnd, theme) = (w.hwnd, self.theme(&w.profile, w.private));
            self.windows[i].set_theme(theme);
            for web in self.windows[i].tabs.iter().chain(&self.windows[i].panel).filter_map(|t| t.web.as_ref()) {
                web.set_scheme(&self.settings.appearance);
            }
            self.relayout(hwnd);
        }
    }

    pub fn apply_settings(&mut self, new: Settings) {
        let new = new.sanitize();
        if new == self.settings {
            return;
        }
        let old = std::mem::replace(&mut self.settings, new);
        self.publish_shield_scope();
        crate::video::ENABLED.store(self.settings.video_saver, std::sync::atomic::Ordering::Relaxed);
        keys::set_custom(&self.settings.shortcuts);
        let removed: Vec<String> = old.profiles.iter().filter(|p| p.id != FIRST_PROFILE && !self.settings.profiles.iter().any(|q| q.id == p.id)).map(|p| p.id.clone()).collect();
        let purge = !removed.is_empty();
        self.settings.removed_profiles.extend(removed);
        let gone = |id: &str| !self.settings.profiles.iter().any(|p| p.id == id);
        if self.windows.iter().any(|w| gone(&w.profile) || w.tabs.iter().any(|t| gone(&t.profile))) {
            // Tabs of a removed profile go to the first one, without its logins.
            for w in &mut self.windows {
                for t in w.tabs.iter_mut().filter(|t| !self.settings.profiles.iter().any(|p| p.id == t.profile)) {
                    t.unload();
                    t.profile = FIRST_PROFILE.into();
                }
                w.groups.iter_mut().filter(|g| !self.settings.profiles.iter().any(|p| p.id == g.profile)).for_each(|g| g.profile = FIRST_PROFILE.into());
                if !self.settings.profiles.iter().any(|p| p.id == w.profile) {
                    w.profile = FIRST_PROFILE.into();
                }
            }
            let actives: Vec<_> = self.windows.iter().filter_map(|w| Some((w.hwnd, w.active?))).collect();
            for (hwnd, id) in actives {
                self.activate(hwnd, id);
            }
        }
        if purge {
            self.purge_profiles();
        }
        if (&old.profiles, &old.appearance, old.intensity, old.tabs_on_top) != (&self.settings.profiles, &self.settings.appearance, self.settings.intensity, self.settings.tabs_on_top) {
            self.retheme();
        }
        if old.sites != self.settings.sites {
            self.load_sites();
        }
        if old.cpu_limit != self.settings.cpu_limit {
            budget::watch(self);
        }
        if old.archive_hours != self.settings.archive_hours {
            self.archive_old();
        }
        if old.block_cookie_notices != self.settings.block_cookie_notices {
            self.start_shield();
        }
        self.store.save_settings(&self.settings);
    }

    /// Pages that are open are told when it's done.
    pub fn clear_browsing_data(&mut self) {
        self.store.clear_history();
        self.load_sites();
        // Every profile, and the private windows too. Counted down as each one finishes.
        let left = Rc::new(std::cell::Cell::new(1usize));
        let failed = Rc::new(std::cell::Cell::new(false));
        let done = {
            let (left, failed) = (left.clone(), failed.clone());
            move |ok: bool| {
                if left.get() == 0 {
                    return;
                }
                failed.set(failed.get() || !ok);
                left.set(left.get() - 1);
                if left.get() == 0 {
                    let failed = failed.get();
                    later(move || with(|a| a.tell_pages(&serde_json::json!({ "type": "cleared", "failed": failed }).to_string())));
                }
            }
        };
        let give_up = done.clone();
        let mut live: Vec<ICoreWebView2Profile> = Vec::new();
        live.extend(self.windows.iter().filter(|w| w.private).flat_map(|w| &w.tabs).find_map(|t| t.web.as_ref()?.profile()));
        let mut closed = Vec::new();
        for p in &self.settings.profiles {
            match self.windows.iter().filter(|w| !w.private).flat_map(|w| &w.tabs).filter(|t| t.profile == p.id).find_map(|t| t.web.as_ref()?.profile()) {
                Some(p) => live.push(p),
                None => closed.push(p.id.clone()),
            }
        }
        for p in live {
            left.set(left.get() + 1);
            clear_profile(&p, done.clone());
        }
        for name in closed {
            left.set(left.get() + 1);
            let done = done.clone();
            self.hidden_page(&name, move |page| {
                let Some((page, p)) = page.and_then(|c| Some((c.clone(), profile_of(&c)?))) else { return done(false) };
                clear_profile(&p, move |ok| {
                    // Not from inside its own callback.
                    later(move || unsafe {
                        let _ = page.Close();
                    });
                    done(ok);
                });
            });
        }
        done(true);
        // It mustn't say it's still at it forever.
        let (left, failed) = (left.clone(), failed.clone());
        after(60_000, move || {
            if left.get() > 0 {
                failed.set(true);
                left.set(1);
                give_up(true);
            }
        });
    }

    /// Opens an empty page of a profile out of sight, for work on a profile that isn't in use.
    fn hidden_page(&self, name: &str, done: impl FnOnce(Option<ICoreWebView2Controller>) + 'static) {
        let done = Rc::new(std::cell::Cell::new(Some(done)));
        let give = done.clone();
        let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |_, page| {
            // A profile whose page has never loaded anything doesn't answer.
            let loading = page.as_ref().map(|page| unsafe {
                let (give, loaded, mut token) = (give.clone(), page.clone(), 0);
                let web = page.CoreWebView2()?;
                web.add_NavigationCompleted(&NavigationCompletedEventHandler::create(Box::new(move |_, _| {
                    if let Some(f) = give.take() {
                        f(Some(loaded.clone()));
                    }
                    Ok(())
                })), &mut token)?;
                web.Navigate(w!("about:blank"))
            });
            if !matches!(loading, Some(Ok(()))) {
                if let Some(f) = give.take() {
                    f(None);
                }
            }
            Ok(())
        }));
        let made = self.env.as_ref().ok_or(()).and_then(|env| unsafe {
            let env = env.cast::<ICoreWebView2Environment10>().map_err(|_| ())?;
            let options = env.CreateCoreWebView2ControllerOptions().map_err(|_| ())?;
            if name != FIRST_PROFILE {
                options.SetProfileName(&h(name)).map_err(|_| ())?;
            }
            env.CreateCoreWebView2ControllerWithOptions(HWND_MESSAGE, &options, &handler).map_err(|_| ())
        });
        if made.is_err() {
            if let Some(f) = done.take() {
                f(None);
            }
        }
    }

    /// Deletes what removed profiles have left on the disk: logins, cookies and the rest.
    fn purge_profiles(&mut self) {
        if self.env.is_none() {
            return;
        }
        for name in self.settings.removed_profiles.clone() {
            self.hidden_page(&name.clone(), move |page| {
                let Some(p) = page.as_ref().and_then(profile_of) else { return };
                // The engine closes the page with it, and deletes the folder when it next ends.
                clear_profile(&p.clone(), move |cleared| {
                    later(move || {
                        let deleted = p.cast::<ICoreWebView2Profile8>().is_ok_and(|p| unsafe { p.Delete() }.is_ok());
                        if !deleted {
                            unsafe {
                                let _ = page.map(|c| c.Close());
                            }
                        }
                        if cleared || deleted {
                            with(|a| {
                                a.settings.removed_profiles.remove(&name);
                                a.queue_save();
                            });
                        }
                    });
                });
            });
        }
    }

    fn tell_pages(&mut self, json: &str) {
        for web in self.windows.iter().flat_map(|w| &w.tabs).filter_map(|t| t.web.as_ref()).filter(|w| w.internal) {
            web.post_json(json);
        }
    }

    // ---- Downloads -------------------------------------------------------------------------

    /// `done` is empty while it's running, and then whether it worked.
    pub fn on_download(&mut self, file: PathBuf, done: Option<bool>) {
        self.downloads.retain(|d| d.0 != file);
        self.downloads.insert(0, (file, done));
        self.downloads.truncate(12);
    }

    /// Lets open settings pages pick up a change made elsewhere.
    pub fn refresh_internal_pages(&mut self) {
        let json = crate::pages::state(self);
        for t in self.windows.iter().flat_map(|w| w.tabs.iter().chain(&w.panel)) {
            if let Some(web) = t.web.as_ref().filter(|w| w.internal) {
                web.post_json(&json);
            }
        }
    }
}

/// Looks for new block lists after a while. There's only ever one such wait.
fn lists_in(ms: u32) {
    thread_local!(static LAST: std::cell::Cell<u32> = const { std::cell::Cell::new(0) });
    let me = LAST.get().wrapping_add(1);
    LAST.set(me);
    after(ms, move || {
        if LAST.get() == me {
            try_with(|a| a.update_lists(false));
        }
    });
}

fn profile_of(page: &ICoreWebView2Controller) -> Option<ICoreWebView2Profile> {
    unsafe { page.CoreWebView2().ok()?.cast::<ICoreWebView2_13>().ok()?.Profile().ok() }
}

fn clear_profile(p: &ICoreWebView2Profile, done: impl FnOnce(bool) + 'static) {
    let done = Rc::new(std::cell::Cell::new(Some(done)));
    // The answer only comes while someone holds on to the profile.
    let (tell, held) = (done.clone(), std::cell::Cell::new(Some(p.clone())));
    let handler = ClearBrowsingDataCompletedHandler::create(Box::new(move |r| {
        let held = held.take();
        later(move || drop(held));
        if let Some(f) = tell.take() {
            f(r.is_ok());
        }
        Ok(())
    }));
    let started = p.cast::<ICoreWebView2Profile2>().and_then(|p| unsafe { p.ClearBrowsingDataAll(&handler) });
    if started.is_err() {
        if let Some(f) = done.take() {
            f(false);
        }
    }
}

/// Hands an address to the program Windows has for it.
pub fn open_outside(url: &str) {
    open_folder(url, "");
}

fn open_folder(what: &str, args: &str) {
    use windows::Win32::UI::Shell::ShellExecuteW;
    unsafe { ShellExecuteW(None, w!("open"), &h(what), &h(args), None, SW_SHOWNORMAL) };
}

fn show_in_folder(file: &std::path::Path) {
    if file.exists() {
        open_folder("explorer.exe", &format!("/select,\"{}\"", file.display()));
    } else {
        open_folder("shell:Downloads", "");
    }
}

/// Tabs as a Markdown list of links.
fn markdown<'a>(tabs: impl Iterator<Item = &'a Tab>) -> String {
    tabs.filter(|t| !t.is_blank()).map(|t| format!("- [{}]({})\n", t.label().replace(['[', ']'], ""), t.url)).collect()
}

pub fn copy_text(hwnd: HWND, text: &str) {
    let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        if let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2) {
            let p = GlobalLock(mem) as *mut u16;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
                let _ = GlobalUnlock(mem);
                const CF_UNICODETEXT: u32 = 13;
                let _ = SetClipboardData(CF_UNICODETEXT, Some(HANDLE(mem.0)));
            }
        }
        let _ = CloseClipboard();
    }
}
