//! One live page: a WebView2 controller, its event wiring and its sleep/wake cycle.
//!
//! Handlers never touch the app state directly. They either answer from [`Shared`] on the
//! spot (request filtering, navigation) or queue a job with [`dispatch::later`].

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use serde_json::{json, Value};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::*;
use windows::core::{Interface, Result, BOOL};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::{IStream, STREAM_SEEK_SET};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::SHCreateMemStream;

use crate::app::{self, TabId};
use crate::dispatch::{after, later};
use crate::shield::{self, PageRules, Seen, Verdict};
use crate::theme::Color;
use crate::util::{h, host_of, read_pwstr};
use crate::{keys, pages};

/// State the synchronous handlers need, shared between a tab and its page.
#[derive(Default)]
pub struct Shared {
    /// The top-level document's URL.
    pub page: RefCell<String>,
    /// Whether the shield applies to that document.
    pub shielded: Cell<bool>,
    pub blocked: Cell<u32>,
    /// How much of `blocked` is already in the lifetime total.
    pub counted: Cell<u32>,
    pub downloads: Cell<u32>,
    /// Addresses this page wanted to open in new windows without being asked to.
    pub popups: RefCell<Vec<String>>,
    /// Counts navigations, so late callbacks can tell they're for a page that has gone.
    pub visit: Cell<u32>,
    /// The document has been parsed, though trackers and images may still be loading.
    pub ready: Cell<bool>,
    internal: bool,
    rules: RefCell<PageRules>,
    script: RefCell<StartScript>,
    refresh_queued: Cell<bool>,
}

#[derive(Default)]
struct StartScript {
    text: String,
    id: Option<String>,
    generation: u32,
}

impl Shared {
    pub fn new(internal: bool) -> Rc<Self> {
        Rc::new(Self { internal, ..Default::default() })
    }
}

thread_local! {
    /// Tabs that were moved to another window, and which. Their pages' handlers know the first.
    static MOVED: RefCell<HashMap<TabId, isize>> = RefCell::default();
}

pub fn moved(id: TabId, to: HWND) {
    MOVED.with_borrow_mut(|m| m.insert(id, to.0 as isize));
}

/// The window a tab is in now, if it started out in `win`.
fn at(win: HWND, id: TabId) -> HWND {
    MOVED.with_borrow(|m| m.get(&id).map_or(win, |&w| HWND(w as *mut _)))
}

pub struct Web {
    pub controller: ICoreWebView2Controller,
    pub view: ICoreWebView2,
    pub internal: bool,
}

impl Drop for Web {
    fn drop(&mut self) {
        unsafe {
            let _ = self.controller.Close();
        }
    }
}

/// What the filter lists call this kind of request, or `None` for kinds that are almost never
/// ads and aren't worth checking, such as stylesheets and fonts.
fn kind_name(ctx: COREWEBVIEW2_WEB_RESOURCE_CONTEXT) -> Option<&'static str> {
    Some(match ctx {
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT => "sub_frame",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT => "script",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE => "image",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_XML_HTTP_REQUEST | COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FETCH => "xhr",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_PING => "ping",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA => "media",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_WEBSOCKET => "websocket",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_OTHER => "other",
        _ => return None,
    })
}

fn stream(data: &[u8]) -> Option<IStream> {
    unsafe { SHCreateMemStream(Some(data)) }
}

fn read_stream(s: &IStream, limit: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut chunk = [0u8; 8192];
    unsafe {
        let _ = s.Seek(0, STREAM_SEEK_SET, None);
        loop {
            let mut got = 0u32;
            let hr = s.Read(chunk.as_mut_ptr() as *mut _, chunk.len() as u32, Some(&mut got));
            if hr.is_err() || got == 0 || out.len() > limit {
                return out;
            }
            out.extend_from_slice(&chunk[..got as usize]);
        }
    }
}

impl Web {
    pub fn attach(controller: ICoreWebView2Controller, env: ICoreWebView2Environment, win: HWND, id: TabId, shared: Rc<Shared>) -> Result<Self> {
        unsafe {
            let view = controller.CoreWebView2()?;
            let web = Self { controller, view, internal: shared.internal };
            web.configure()?;
            web.on_navigation(win, id, &shared)?;
            web.on_requests(env, win, id, &shared)?;
            web.on_page_changes(win, id, &shared)?;
            web.on_window_requests(win, id, &shared)?;
            Ok(web)
        }
    }

    unsafe fn configure(&self) -> Result<()> {
        let s = self.view.Settings()?;
        s.SetIsWebMessageEnabled(self.internal)?;
        s.SetAreHostObjectsAllowed(false)?;
        if let Ok(s) = s.cast::<ICoreWebView2Settings4>() {
            // Never offers to keep an API key as if it were a password.
            s.SetIsPasswordAutosaveEnabled(!self.internal)?;
            s.SetIsGeneralAutofillEnabled(true)?;
        }
        if let Ok(s) = s.cast::<ICoreWebView2Settings6>() {
            s.SetIsSwipeNavigationEnabled(true)?;
        }
        if !self.internal {
            self.spare_cpu();
        }
        Ok(())
    }

    /// Has video sites send formats the graphics chip decodes.
    pub fn spare_cpu(&self) {
        if let Some(js) = crate::video::script() {
            let done = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(|_, _| Ok(())));
            unsafe {
                let _ = self.view.AddScriptToExecuteOnDocumentCreated(&h(&js), &done);
            }
        }
    }

    unsafe fn on_navigation(&self, win: HWND, id: TabId, shared: &Rc<Shared>) -> Result<()> {
        let mut token = 0;
        let sh = shared.clone();
        self.view.add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(move |view, args| {
                let (Some(view), Some(args)) = (view, args) else { return Ok(()) };
                let url = read_pwstr(|p| args.Uri(p));
                // Frog's own pages run with extra powers, so the web can't navigate to them
                // and they can't turn into a web page.
                if url.starts_with("frog:") != sh.internal {
                    args.SetCancel(true)?;
                    if sh.internal && url.starts_with("http") {
                        later(move || app::with(|a| a.open_url(at(win, id), &url, app::Target::NewTab)));
                    }
                    return Ok(());
                }
                sh.ready.set(false);
                begin_page(&view, &sh, &url);
                later(move || app::with(|a| a.on_loading(at(win, id), id, true)));
                Ok(())
            })),
            &mut token,
        )?;
        self.view.add_NavigationCompleted(
            &NavigationCompletedEventHandler::create(Box::new(move |_, args| {
                let mut ok = BOOL(0);
                if let Some(args) = args {
                    let _ = args.IsSuccess(&mut ok);
                }
                later(move || app::with(|a| a.on_loaded(at(win, id), id, ok.as_bool())));
                Ok(())
            })),
            &mut token,
        )?;
        self.view.add_ContentLoading(
            &ContentLoadingEventHandler::create(Box::new(move |_, _| {
                later(move || app::with(|a| a.on_arrived(at(win, id), id)));
                Ok(())
            })),
            &mut token,
        )?;
        let sh = shared.clone();
        self.view.cast::<ICoreWebView2_2>()?.add_DOMContentLoaded(
            &DOMContentLoadedEventHandler::create(Box::new(move |view, _| {
                let Some(view) = view else { return Ok(()) };
                sh.ready.set(true);
                sweep(&view, &sh, true);
                read_page_color(&view, win, id);
                // Many ad slots are added by scripts a moment later.
                let (visit, sh) = (sh.visit.get(), sh.clone());
                after(2500, move || {
                    if sh.visit.get() == visit {
                        sweep(&view, &sh, false);
                        read_page_color(&view, win, id);
                    }
                });
                Ok(())
            })),
            &mut token,
        )?;
        let changed = move |view: Option<ICoreWebView2>| {
            let Some(view) = view else { return };
            let url = read_pwstr(|p| view.Source(p));
            let title = read_pwstr(|p| view.DocumentTitle(p));
            let (mut back, mut fwd) = (BOOL(0), BOOL(0));
            let _ = view.CanGoBack(&mut back);
            let _ = view.CanGoForward(&mut fwd);
            later(move || app::with(|a| a.on_page(at(win, id), id, url, title, back.as_bool(), fwd.as_bool())));
        };
        self.view.add_SourceChanged(&SourceChangedEventHandler::create(Box::new(move |v, _| { changed(v); Ok(()) })), &mut token)?;
        self.view.add_HistoryChanged(&HistoryChangedEventHandler::create(Box::new(move |v, _| { changed(v); Ok(()) })), &mut token)?;
        self.view.add_DocumentTitleChanged(&DocumentTitleChangedEventHandler::create(Box::new(move |v, _| { changed(v); Ok(()) })), &mut token)?;
        Ok(())
    }

    unsafe fn on_requests(&self, env: ICoreWebView2Environment, win: HWND, id: TabId, shared: &Rc<Shared>) -> Result<()> {
        let mut token = 0;
        if self.internal {
            self.view.AddWebResourceRequestedFilter(&h("frog://*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?;
            self.view.add_WebResourceRequested(
                &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let url = args.Request().map(|r| read_pwstr(|p| r.Uri(p)))?;
                    if let Some(host) = pages::icon_host(&url) {
                        let png = app::try_with(|a| a.store.icon(host)).flatten();
                        let response = match &png {
                            Some(png) => env.CreateWebResourceResponse(stream(png).as_ref(), 200, &h("OK"), &h("Content-Type: image/png"))?,
                            None => env.CreateWebResourceResponse(None, 404, &h("Not Found"), &h(""))?,
                        };
                        return args.SetResponse(&response);
                    }
                    let response = match pages::content(&url) {
                        Some((mime, body)) => env.CreateWebResourceResponse(
                            stream(body).as_ref(),
                            200,
                            &h("OK"),
                            &h(&format!("Content-Type: {mime}\nContent-Security-Policy: {}", pages::CSP)),
                        )?,
                        None => env.CreateWebResourceResponse(None, 404, &h("Not Found"), &h(""))?,
                    };
                    args.SetResponse(&response)
                })),
                &mut token,
            )?;
            return self.view.add_WebMessageReceived(
                &WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
                    if let Some(args) = args.filter(|a| read_pwstr(|p| a.Source(p)).starts_with("frog://")) {
                        let json = read_pwstr(|p| args.WebMessageAsJson(p));
                        later(move || app::with(|a| pages::on_message(a, at(win, id), id, &json)));
                    }
                    Ok(())
                })),
                &mut token,
            );
        }

        // One catch-all filter: WebView2 keeps only the last filter registered per pattern, so
        // a filter for each kind would leave just one of them working.
        let (all, everything) = (COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL, windows::core::w!("*"));
        match self.view.cast::<ICoreWebView2_22>() {
            // "All" sources is what reaches cross-site iframes, where most ads live.
            Ok(v) => v.AddWebResourceRequestedFilterWithRequestSourceKinds(everything, all, COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL)?,
            Err(_) => self.view.AddWebResourceRequestedFilter(everything, all)?,
        }
        let sh = shared.clone();
        self.view.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                if !sh.shielded.get() {
                    return Ok(());
                }
                let mut ctx = Default::default();
                args.ResourceContext(&mut ctx)?;
                let Some(kind) = kind_name(ctx) else { return Ok(()) };
                let url = args.Request().map(|r| read_pwstr(|p| r.Uri(p)))?;
                let page = sh.page.borrow();
                if ctx == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT && host_of(&url) == host_of(&page) {
                    return Ok(());
                }
                let response = match shield::with(|s| s.check(&url, &page, kind)) {
                    Verdict::Allow => return Ok(()),
                    Verdict::Block => env.CreateWebResourceResponse(None, 403, &h("Blocked by Frog"), &h(""))?,
                    Verdict::Replace { mime, body } => env.CreateWebResourceResponse(
                        stream(&body).as_ref(),
                        200,
                        &h("OK"),
                        &h(&format!("Content-Type: {mime}\nAccess-Control-Allow-Origin: *")),
                    )?,
                };
                args.SetResponse(&response)?;
                sh.blocked.set(sh.blocked.get() + 1);
                // Coalesced: a burst of blocked requests repaints the counter once.
                if !sh.refresh_queued.replace(true) {
                    let sh = sh.clone();
                    after(400, move || {
                        sh.refresh_queued.set(false);
                        app::with(|a| a.on_blocked(at(win, id), id));
                    });
                }
                Ok(())
            })),
            &mut token,
        )
    }

    unsafe fn on_page_changes(&self, win: HWND, id: TabId, shared: &Rc<Shared>) -> Result<()> {
        let mut token = 0;
        if let Ok(v) = self.view.cast::<ICoreWebView2_15>() {
            v.add_FaviconChanged(
                &FaviconChangedEventHandler::create(Box::new(move |view, _| {
                    let Some(v) = view.and_then(|v| v.cast::<ICoreWebView2_15>().ok()) else { return Ok(()) };
                    if read_pwstr(|p| v.FaviconUri(p)).is_empty() {
                        return Ok(());
                    }
                    let page = read_pwstr(|p| v.Source(p));
                    v.GetFavicon(
                        COREWEBVIEW2_FAVICON_IMAGE_FORMAT_PNG,
                        &GetFaviconCompletedHandler::create(Box::new(move |_, s| {
                            let png = s.map(|s| read_stream(&s, 1 << 20)).unwrap_or_default();
                            if !png.is_empty() {
                                later(move || app::with(|a| a.on_favicon(at(win, id), id, &page, &png)));
                            }
                            Ok(())
                        })),
                    )
                })),
                &mut token,
            )?;
        }
        if let Ok(v) = self.view.cast::<ICoreWebView2_8>() {
            let audio = move |view: Option<ICoreWebView2>| {
                let Some(v) = view.and_then(|v| v.cast::<ICoreWebView2_8>().ok()) else { return };
                let (mut playing, mut muted) = (BOOL(0), BOOL(0));
                let _ = v.IsDocumentPlayingAudio(&mut playing);
                let _ = v.IsMuted(&mut muted);
                later(move || app::with(|a| a.on_audio(at(win, id), id, playing.as_bool(), muted.as_bool())));
            };
            v.add_IsDocumentPlayingAudioChanged(&IsDocumentPlayingAudioChangedEventHandler::create(Box::new(move |v, _| { audio(v); Ok(()) })), &mut token)?;
            v.add_IsMutedChanged(&IsMutedChangedEventHandler::create(Box::new(move |v, _| { audio(v); Ok(()) })), &mut token)?;
        }
        if let Ok(v) = self.view.cast::<ICoreWebView2_4>() {
            let sh = shared.clone();
            v.add_DownloadStarting(
                &DownloadStartingEventHandler::create(Box::new(move |_, args| {
                    let Some(op) = args.and_then(|a| a.DownloadOperation().ok()) else { return Ok(()) };
                    sh.downloads.set(sh.downloads.get() + 1);
                    let file = std::path::PathBuf::from(read_pwstr(|p| op.ResultFilePath(p)));
                    let started = file.clone();
                    later(move || app::with(|a| a.on_download(started, None)));
                    let (sh, done) = (sh.clone(), Cell::new(false));
                    op.add_StateChanged(
                        &StateChangedEventHandler::create(Box::new(move |op, _| {
                            let mut state = COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS;
                            if let Some(op) = op {
                                op.State(&mut state)?;
                            }
                            if state != COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS && !done.replace(true) {
                                sh.downloads.set(sh.downloads.get().saturating_sub(1));
                                let (file, ok) = (file.clone(), state == COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED);
                                later(move || app::with(|a| a.on_download(file, Some(ok))));
                            }
                            Ok(())
                        })),
                        &mut 0,
                    )
                })),
                &mut token,
            )?;
        }
        self.view.add_ProcessFailed(
            &ProcessFailedEventHandler::create(Box::new(move |_, args| {
                let mut kind = Default::default();
                if let Some(args) = args {
                    args.ProcessFailedKind(&mut kind)?;
                }
                match kind {
                    COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => later(|| app::with(|a| a.on_engine_exit())),
                    COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED => later(move || app::with(|a| a.on_crash(at(win, id), id))),
                    _ => {}
                }
                Ok(())
            })),
            &mut token,
        )
    }

    unsafe fn on_window_requests(&self, win: HWND, id: TabId, shared: &Rc<Shared>) -> Result<()> {
        let mut token = 0;
        let sh = shared.clone();
        self.view.add_NewWindowRequested(
            &NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut by_user = BOOL(0);
                args.IsUserInitiated(&mut by_user)?;
                args.SetHandled(true)?;
                let url = read_pwstr(|p| args.Uri(p));
                if !by_user.as_bool() && !app::popups_allowed(host_of(&sh.page.borrow())) {
                    // A pop-up nobody asked for. The toolbar says so and offers it.
                    let mut all = sh.popups.borrow_mut();
                    if url.starts_with("http") && all.len() < 8 && !all.contains(&url) {
                        all.push(url);
                        later(move || app::with(|a| a.relayout(at(win, id))));
                    }
                    return Ok(());
                }
                if url.starts_with("frog:") {
                    return Ok(());
                }
                let down = |k: VIRTUAL_KEY| GetAsyncKeyState(k.0 as i32) < 0;
                let background = (down(VK_CONTROL) || down(VK_MBUTTON)) && !down(VK_SHIFT);
                // Shift+click peeks at the link.
                let peek = down(VK_SHIFT) && !down(VK_CONTROL);
                let opener = Opener { deferral: args.GetDeferral()?, args };
                later(move || app::with(|a| a.open_child(at(win, id), id, url, opener, background, peek)));
                Ok(())
            })),
            &mut token,
        )?;
        self.view.add_WindowCloseRequested(
            &WindowCloseRequestedEventHandler::create(Box::new(move |_, _| {
                later(move || app::with(|a| a.close_tab(at(win, id), id)));
                Ok(())
            })),
            &mut token,
        )?;
        self.view.add_ContainsFullScreenElementChanged(
            &ContainsFullScreenElementChangedEventHandler::create(Box::new(move |v, _| {
                let mut on = BOOL(0);
                if let Some(v) = v {
                    v.ContainsFullScreenElement(&mut on)?;
                }
                later(move || app::with(|a| a.set_fullscreen(at(win, id), on.as_bool())));
                Ok(())
            })),
            &mut token,
        )?;
        self.controller.add_AcceleratorKeyPressed(
            &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let (mut kind, mut key) = (Default::default(), 0);
                args.KeyEventKind(&mut kind)?;
                args.VirtualKey(&mut key)?;
                if kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN || kind == COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN {
                    if key as u16 == VK_ESCAPE.0 {
                        later(move || app::with(|a| a.on_escape(at(win, id), id)));
                    } else if let Some(cmd) = keys::command(key as u16) {
                        args.SetHandled(true)?;
                        later(move || app::with(|a| a.run(at(win, id), cmd)));
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;
        self.controller.add_GotFocus(
            &FocusChangedEventHandler::create(Box::new(move |_, _| {
                later(move || app::with(|a| a.on_page_focus(at(win, id), id)));
                Ok(())
            })),
            &mut token,
        )
    }

    pub fn navigate(&self, url: &str) {
        unsafe {
            let _ = self.view.Navigate(&h(url));
        }
    }

    pub fn set_visible(&self, on: bool) {
        unsafe {
            // Showing a suspended page also resumes it.
            let _ = self.controller.SetIsVisible(on);
        }
    }

    /// What shows before a page has painted.
    pub fn set_background(&self, c: crate::theme::Color) {
        if let Ok(k) = self.controller.cast::<ICoreWebView2Controller2>() {
            unsafe {
                let _ = k.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR { A: 255, R: c.r, G: c.g, B: c.b });
            }
        }
    }

    pub fn set_bounds(&self, r: RECT) {
        unsafe {
            let _ = self.controller.SetBounds(r);
        }
    }

    pub fn focus(&self) {
        unsafe {
            let _ = self.controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
        }
    }

    pub fn eval(&self, js: &str, done: impl FnOnce(String) + 'static) {
        eval(&self.view, js, done);
    }

    /// Runs a script as if the user had clicked, which picture in picture and playing need.
    pub fn eval_as_user(&self, js: &str) {
        let args = serde_json::json!({ "expression": js, "userGesture": true }).to_string();
        unsafe {
            let _ = self.view.CallDevToolsProtocolMethod(windows::core::w!("Runtime.evaluate"), &h(&args), None);
        }
    }

    /// Runs `js` next to [`AGENT`] and hands back what it gives, or nothing if it fails.
    pub fn agent(&self, js: &str, done: impl FnOnce(Option<Value>) + 'static) {
        agent(&self.view, js, done);
    }

    pub fn watch_user(&self, told: impl Fn(String) + 'static) -> Option<Watcher> {
        Watcher::new(&self.view, told).ok()
    }

    /// Wakes a page that was put to sleep, without showing it.
    pub fn resume(&self) {
        if let Ok(v) = self.view.cast::<ICoreWebView2_3>() {
            unsafe {
                let _ = v.Resume();
            }
        }
    }

    pub fn profile(&self) -> Option<ICoreWebView2Profile> {
        unsafe { self.view.cast::<ICoreWebView2_13>().ok()?.Profile().ok() }
    }

    /// Tells the page's profile whether to use light or dark styles.
    pub fn set_scheme(&self, appearance: &str) {
        let scheme = match appearance {
            "dark" => COREWEBVIEW2_PREFERRED_COLOR_SCHEME_DARK,
            "light" => COREWEBVIEW2_PREFERRED_COLOR_SCHEME_LIGHT,
            _ => COREWEBVIEW2_PREFERRED_COLOR_SCHEME_AUTO,
        };
        if let Some(p) = self.profile() {
            unsafe {
                let _ = p.SetPreferredColorScheme(scheme);
            }
        }
    }

    /// Moves the page to another window.
    pub fn set_parent(&self, hwnd: HWND) {
        unsafe {
            let _ = self.controller.SetParentWindow(hwnd);
        }
    }

    pub fn post_json(&self, json: &str) {
        unsafe {
            let _ = self.view.PostWebMessageAsJson(&h(json));
        }
    }

    /// Freezes the page: no scripts, timers or rendering until it's shown again.
    pub fn suspend(&self, done: impl FnOnce(bool) + 'static) {
        let Ok(v) = self.view.cast::<ICoreWebView2_3>() else { return done(false) };
        let handler = TrySuspendCompletedHandler::create(Box::new(move |r, ok| {
            done(r.is_ok() && ok);
            Ok(())
        }));
        unsafe {
            let _ = v.TrySuspend(&handler);
        }
    }

    pub fn toggle_mute(&self) {
        if let Ok(v) = self.view.cast::<ICoreWebView2_8>() {
            let mut muted = BOOL(0);
            unsafe {
                let _ = v.IsMuted(&mut muted);
                let _ = v.SetIsMuted(!muted.as_bool());
            }
        }
    }

    /// In percent.
    pub fn zoom(&self) -> i32 {
        let mut z = 1.0;
        unsafe {
            let _ = self.controller.ZoomFactor(&mut z);
        }
        (z * 100.0).round() as i32
    }

    pub fn show_downloads(&self) {
        if let Ok(v) = self.view.cast::<ICoreWebView2_9>() {
            unsafe {
                let _ = v.OpenDefaultDownloadDialog();
            }
        }
    }
}

/// Reads and works pages, in a world of its own that the page can't reach into.
const AGENT: &str = include_str!("../assets/agent.js");
const WORLD: &str = "frog";

/// Calls the engine's DevTools protocol. `done` gets nothing if it failed.
fn cdp(view: &ICoreWebView2, method: &str, params: &Value, done: impl FnOnce(Option<Value>) + 'static) {
    let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |r, json| {
        done(r.ok().and_then(|_| serde_json::from_str(&json).ok()));
        Ok(())
    }));
    unsafe {
        let _ = view.CallDevToolsProtocolMethod(&h(method), &h(&params.to_string()), &handler);
    }
}

fn agent(view: &ICoreWebView2, js: &str, done: impl FnOnce(Option<Value>) + 'static) {
    let done: Rc<RefCell<Option<Box<dyn FnOnce(Option<Value>)>>>> = Rc::new(RefCell::new(Some(Box::new(done))));
    let give = move |v: Option<Value>| {
        let f = done.borrow_mut().take();
        if let Some(f) = f {
            f(v);
        }
    };
    // A page may hang, or go away before it answers.
    let late = give.clone();
    after(20_000, move || late(None));
    let (view2, js) = (view.clone(), format!("{AGENT};\n{js}"));
    cdp(view, "Page.getFrameTree", &json!({}), move |tree| {
        let Some(frame) = tree.map(|t| t["frameTree"]["frame"]["id"].clone()).filter(Value::is_string) else { return give(None) };
        let view3 = view2.clone();
        cdp(&view2, "Page.createIsolatedWorld", &json!({ "frameId": frame, "worldName": WORLD }), move |world| {
            let Some(world) = world.map(|w| w["executionContextId"].clone()).filter(Value::is_number) else { return give(None) };
            let ask = json!({ "expression": js, "contextId": world, "returnByValue": true, "awaitPromise": true, "userGesture": true });
            cdp(&view3, "Runtime.evaluate", &ask, move |r| give(r.filter(|r| r["exceptionDetails"].is_null()).map(|r| r["result"]["value"].clone()).filter(|v| !v.is_null())));
        });
    });
}

/// Reports what the user does in a page, for as long as it's kept.
pub struct Watcher {
    view: ICoreWebView2,
    receiver: ICoreWebView2DevToolsProtocolEventReceiver,
    token: i64,
    script: Rc<RefCell<Option<Value>>>,
}

impl Watcher {
    fn new(view: &ICoreWebView2, told: impl Fn(String) + 'static) -> Result<Self> {
        let mut token = 0;
        let receiver = unsafe { view.GetDevToolsProtocolEventReceiver(&h("Runtime.bindingCalled"))? };
        let handler = DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, args| {
            let call = args.map(|a| read_pwstr(|p| unsafe { a.ParameterObjectAsJson(p) })).and_then(|j| serde_json::from_str::<Value>(&j).ok());
            if let Some(step) = call.filter(|c| c["name"] == "frogTell").as_ref().and_then(|c| c["payload"].as_str()) {
                told(step.to_string());
            }
            Ok(())
        }));
        unsafe { receiver.add_DevToolsProtocolEventReceived(&handler, &mut token)? };
        let js = "frogAgent.watch(s=>frogTell(JSON.stringify(s)))";
        let script = Rc::new(RefCell::new(None));
        let kept = script.clone();
        cdp(view, "Page.enable", &json!({}), |_| {});
        cdp(view, "Runtime.enable", &json!({}), |_| {});
        cdp(view, "Runtime.addBinding", &json!({ "name": "frogTell", "executionContextName": WORLD }), |_| {});
        cdp(view, "Page.addScriptToEvaluateOnNewDocument", &json!({ "source": format!("{AGENT};\n{js}"), "worldName": WORLD }), move |r| *kept.borrow_mut() = r.map(|r| r["identifier"].clone()));
        agent(view, js, |_| {});
        Ok(Self { view: view.clone(), receiver, token, script })
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        unsafe {
            let _ = self.receiver.remove_DevToolsProtocolEventReceived(self.token);
        }
        if let Some(id) = self.script.take() {
            cdp(&self.view, "Page.removeScriptToEvaluateOnNewDocument", &json!({ "identifier": id }), |_| {});
        }
        cdp(&self.view, "Runtime.removeBinding", &json!({ "name": "frogTell" }), |_| {});
        cdp(&self.view, "Runtime.disable", &json!({}), |_| {});
        cdp(&self.view, "Page.disable", &json!({}), |_| {});
    }
}

/// A `window.open` waiting for the page it should load into, so `window.opener` works.
pub struct Opener {
    args: ICoreWebView2NewWindowRequestedEventArgs,
    deferral: ICoreWebView2Deferral,
}

impl Opener {
    pub fn give(&self, web: &Web) -> bool {
        unsafe { self.args.SetNewWindow(&web.view).is_ok() }
    }
}

impl Drop for Opener {
    fn drop(&mut self) {
        unsafe {
            let _ = self.deferral.Complete();
        }
    }
}

pub fn eval(view: &ICoreWebView2, js: &str, done: impl FnOnce(String) + 'static) {
    unsafe {
        let _ = view.ExecuteScript(
            &h(js),
            &ExecuteScriptCompletedHandler::create(Box::new(move |r, json| {
                if r.is_ok() {
                    done(json);
                }
                Ok(())
            })),
        );
    }
}

/// Runs before the browser commits a navigation: resets counters, and swaps in the element
/// hiding and scriptlets for the new page so they run before any of its own scripts.
fn begin_page(view: &ICoreWebView2, sh: &Rc<Shared>, url: &str) {
    sh.visit.set(sh.visit.get().wrapping_add(1));
    sh.blocked.set(0);
    sh.popups.borrow_mut().clear();
    *sh.page.borrow_mut() = url.to_string();
    if sh.internal {
        return;
    }
    let shielded = url.starts_with("http") && app::shield_applies(host_of(url));
    sh.shielded.set(shielded);
    let (text, rules) = if shielded { shield::with(|s| s.page_start(url)) } else { Default::default() };
    *sh.rules.borrow_mut() = rules;
    let text = text.unwrap_or_default();

    let mut script = sh.script.borrow_mut();
    if script.text == text {
        return;
    }
    script.generation += 1;
    let generation = script.generation;
    unsafe {
        if let Some(old) = script.id.take() {
            let _ = view.RemoveScriptToExecuteOnDocumentCreated(&h(&old));
        }
        if !text.is_empty() {
            let (sh, view2) = (sh.clone(), view.clone());
            let _ = view.AddScriptToExecuteOnDocumentCreated(
                &h(&text),
                &AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(move |_, id| {
                    let mut script = sh.script.borrow_mut();
                    if script.generation == generation {
                        script.id = Some(id);
                    } else {
                        // The page moved on before this was registered.
                        let _ = view2.RemoveScriptToExecuteOnDocumentCreated(&h(&id));
                    }
                    Ok(())
                })),
            );
        }
    }
    script.text = text;
}

fn sweep(view: &ICoreWebView2, sh: &Rc<Shared>, first: bool) {
    if !sh.shielded.get() || !sh.rules.borrow().allow_generic {
        return;
    }
    let (v, sh2, visit) = (view.clone(), sh.clone(), sh.visit.get());
    eval(view, shield::COLLECT_JS, move |json| {
        let Ok(seen) = serde_json::from_str::<Seen>(&json) else { return };
        if sh2.visit.get() != visit {
            return;
        }
        if let Some(js) = shield::with(|s| s.sweep(&seen, &sh2.rules.borrow(), first)) {
            eval(&v, &js, |_| {});
        }
    });
}

/// The colour along the page's top edge, which the toolbar continues.
const PAGE_COLOR_JS: &str = "(()=>{const s=e=>getComputedStyle(e).backgroundColor,o=c=>c.startsWith('rgb(');\
for(let e=document.elementFromPoint(innerWidth/2,3);e;e=e.parentElement){if(o(s(e)))return s(e)}\
const b=document.body;return b&&o(s(b))?s(b):o(s(document.documentElement))?s(document.documentElement):\
getComputedStyle(document.documentElement).colorScheme.includes('dark')&&matchMedia('(prefers-color-scheme:dark)').matches?'rgb(18, 18, 18)':'rgb(255, 255, 255)'})()";

fn read_page_color(view: &ICoreWebView2, win: HWND, id: TabId) {
    eval(view, PAGE_COLOR_JS, move |json| {
        let color = serde_json::from_str::<String>(&json).ok().and_then(|s| Color::from_css(&s));
        later(move || app::with(|a| a.on_page_color(at(win, id), id, color)));
    });
}
