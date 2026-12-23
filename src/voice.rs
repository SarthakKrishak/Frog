//! Voice commands, understood on this computer by the speech recognition that comes with
//! Windows. The microphone is only on while the key or button is held.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::core::{Interface, IUnknown, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::Media::Speech::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

use crate::app::{self, App, Cmd, TabId, Target, ASSISTANTS};
use crate::dispatch::{after, from_worker, Handle};
use crate::{ai, keys, teach};

#[derive(Default)]
pub struct State {
    /// Set to true when the key is let go.
    session: Option<Arc<AtomicBool>>,
    /// What to show in the toolbar for a moment: what was heard, or why nothing was.
    pub heard: String,
    turn: u32,
}

impl State {
    pub fn is_listening(&self) -> bool {
        self.session.is_some()
    }
}

/// What a spoken sentence means.
#[derive(Clone, Debug, PartialEq)]
pub enum Say {
    Run(Cmd),
    Open(String),
    Search(String),
    /// Searches a site: its address up to the words, then the words.
    SearchOn(&'static str, String),
    Scroll(&'static str),
    Switch(TabId),
    PlayPause,
    Mute,
    Teach(String),
    Ask(String),
    Stop,
}

/// Sentences that are always the same.
const FIXED: &[(&str, Say)] = &[
    ("new tab", Say::Run(Cmd::NewTab)),
    ("close tab", Say::Run(Cmd::CloseTab)),
    ("close this tab", Say::Run(Cmd::CloseTab)),
    ("reopen tab", Say::Run(Cmd::Reopen)),
    ("next tab", Say::Run(Cmd::NextTab)),
    ("previous tab", Say::Run(Cmd::PrevTab)),
    ("go back", Say::Run(Cmd::Back)),
    ("go forward", Say::Run(Cmd::Forward)),
    ("reload", Say::Run(Cmd::Reload)),
    ("reload page", Say::Run(Cmd::Reload)),
    ("scroll down", Say::Scroll("down")),
    ("scroll up", Say::Scroll("up")),
    ("go to the top", Say::Scroll("top")),
    ("go to the bottom", Say::Scroll("bottom")),
    ("play", Say::PlayPause),
    ("pause", Say::PlayPause),
    ("mute tab", Say::Mute),
    ("pin tab", Say::Run(Cmd::TogglePin)),
    ("bookmark this page", Say::Run(Cmd::Bookmark)),
    ("open bookmarks", Say::Run(Cmd::Bookmarks)),
    ("open history", Say::Run(Cmd::History)),
    ("open downloads", Say::Run(Cmd::Downloads)),
    ("open settings", Say::Run(Cmd::Settings)),
    ("open usage", Say::Run(Cmd::Usage)),
    ("open chat", Say::Run(Cmd::Chat)),
    ("close chat", Say::Run(Cmd::Chat)),
    ("new window", Say::Run(Cmd::NewWindow)),
    ("full screen", Say::Run(Cmd::Fullscreen)),
    ("zoom in", Say::Run(Cmd::ZoomIn)),
    ("zoom out", Say::Run(Cmd::ZoomOut)),
    ("pop out video", Say::Run(Cmd::PopOut)),
    ("stop", Say::Stop),
];

/// Beginnings that go on with any words.
const OPEN_ENDED: &[&str] = &["search for", "search youtube for", "search wikipedia for", "ask"];

const SITES: &[(&str, &str)] = &[
    ("youtube", "https://www.youtube.com/"),
    ("google", "https://www.google.com/"),
    ("gmail", "https://mail.google.com/"),
    ("google maps", "https://www.google.com/maps"),
    ("wikipedia", "https://www.wikipedia.org/"),
    ("github", "https://github.com/"),
    ("reddit", "https://www.reddit.com/"),
    ("amazon", "https://www.amazon.com/"),
    ("netflix", "https://www.netflix.com/"),
    ("spotify", "https://open.spotify.com/"),
    ("facebook", "https://www.facebook.com/"),
    ("instagram", "https://www.instagram.com/"),
    ("linkedin", "https://www.linkedin.com/"),
    ("whatsapp", "https://web.whatsapp.com/"),
];

/// The names that can be said right now, besides the fixed sentences.
#[derive(Default)]
pub struct Names {
    pub sites: Vec<(String, String)>,
    pub tabs: Vec<(String, TabId)>,
    pub taught: Vec<String>,
}

/// Only what can be said: lower case words with single spaces.
fn words(s: &str) -> String {
    s.to_lowercase().split(|c: char| !c.is_alphanumeric() && c != '\'').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

impl Names {
    fn of(app: &mut App, hwnd: HWND) -> Self {
        let mut n = Names { taught: teach::names(app), ..Default::default() };
        n.sites.extend(SITES.iter().chain(&ASSISTANTS).map(|s| (words(s.0), s.1.to_string())));
        for (s, _) in &app.sites {
            let host = crate::util::short_host(&s.url);
            n.sites.push((words(host.rsplit('.').nth(1).unwrap_or(host)), s.url.clone()));
        }
        if let Some(w) = app.win(hwnd) {
            for t in w.visible().filter(|t| !t.is_blank()).take(60) {
                let title: Vec<String> = words(t.label()).split(' ').take(4).map(Into::into).collect();
                let host = crate::util::short_host(&t.url);
                n.tabs.push((title.join(" "), t.id));
                n.tabs.push((words(host.rsplit('.').nth(1).unwrap_or(host)), t.id));
            }
        }
        n.sites.retain(|s| !s.0.is_empty());
        n.tabs.retain(|t| !t.0.is_empty());
        n
    }

    /// Every whole sentence there is.
    fn sentences(&self) -> Vec<String> {
        let mut all: Vec<String> = FIXED.iter().map(|f| f.0.to_string()).collect();
        for (s, _) in &self.sites {
            all.extend([format!("open {s}"), format!("go to {s}")]);
        }
        all.extend(self.tabs.iter().map(|t| format!("switch to {}", t.0)));
        all.extend(self.taught.iter().map(|t| format!("do {}", words(t))));
        all.sort();
        all.dedup();
        all
    }
}

/// What `text` means, and the sentence it was taken for.
pub fn understand(text: &str, names: &Names) -> Option<(Say, String)> {
    exactly(text, names).map(|s| (s, words(text))).or_else(|| {
        // One sound off, as in "to" for "do", is still clear enough.
        let said = words(text);
        let sentences = names.sentences();
        let (off, best) = sentences.iter().map(|s| (distance(&said, s), s)).min()?;
        // Names are misheard more than the plain words around them.
        let loose = if ["do ", "open ", "go to ", "switch to "].iter().any(|s| best.starts_with(s)) { 4 } else { 6 };
        if said.len() >= 6 && off * loose <= best.len() {
            return Some((exactly(best, names)?, best.clone()));
        }
        // "Search you two for" something.
        let said: Vec<&str> = said.split(' ').collect();
        OPEN_ENDED.iter().filter(|s| s.len() > 6).find_map(|s| {
            let n = (2..=5).filter(|&n| n < said.len()).find(|&n| said[n - 1] == "for" && distance(&said[..n].join(" "), s) * 4 <= s.len())?;
            let whole = format!("{s} {}", said[n..].join(" "));
            Some((exactly(&whole, names)?, whole))
        })
    })
}

/// How many letters have to change to turn one into the other.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut corner = std::mem::replace(&mut row[0], i + 1);
        for (j, y) in b.iter().enumerate() {
            let cost = (corner + (x != *y) as usize).min(row[j] + 1).min(row[j + 1] + 1);
            corner = std::mem::replace(&mut row[j + 1], cost);
        }
    }
    row[b.len()]
}

fn exactly(text: &str, names: &Names) -> Option<Say> {
    let said = words(text);
    let said = said.strip_prefix("hey frog ").or(said.strip_prefix("frog ")).unwrap_or(&said);
    if let Some(f) = FIXED.iter().find(|f| f.0 == said) {
        return Some(f.1.clone());
    }
    let after = |start: &str| said.strip_prefix(start).map(str::trim).filter(|r| !r.is_empty()).map(String::from);
    if let Some(q) = after("search youtube for ") {
        return Some(Say::SearchOn("https://www.youtube.com/results?search_query=", q));
    }
    if let Some(q) = after("search wikipedia for ") {
        return Some(Say::SearchOn("https://en.wikipedia.org/w/index.php?search=", q));
    }
    if let Some(q) = after("search for ") {
        return Some(Say::Search(q));
    }
    if let Some(name) = after("do ") {
        return names.taught.iter().find(|t| words(t) == name).cloned().map(Say::Teach);
    }
    if let Some(name) = after("switch to ") {
        return names.tabs.iter().find(|t| t.0 == name).map(|t| Say::Switch(t.1));
    }
    if let Some(name) = after("open ").or(after("go to ")) {
        return names.sites.iter().find(|s| s.0 == name).map(|s| Say::Open(s.1.clone()));
    }
    after("ask ").map(Say::Ask)
}

// ---- Listening -------------------------------------------------------------------------------------

/// Starts listening when the button goes down and stops when it's let go. `free` also takes
/// any other words, for typing into the chat.
pub fn press(app: &mut App, hwnd: HWND, on: bool, free: bool) {
    if !on {
        if let Some(s) = &app.voice.session {
            s.store(true, Ordering::Relaxed);
        }
        return;
    }
    if app.voice.session.is_some() {
        return;
    }
    let names = Names::of(app, hwnd);
    let stop = Arc::new(AtomicBool::new(false));
    app.voice.turn += 1;
    app.voice.heard.clear();
    app.voice.session = Some(stop.clone());
    show(app);
    let to = Handle::new(hwnd);
    std::thread::spawn(move || {
        let heard = unsafe { listen(&names, free, &stop) };
        from_worker(move || {
            app::with(|a| {
                a.voice.session = None;
                on_heard(a, to.get(), heard, &names, free);
                show(a);
                ai::tell(a);
                let turn = a.voice.turn;
                after(2600, move || {
                    app::try_with(|a| {
                        if a.voice.turn == turn && !a.voice.is_listening() {
                            a.voice.heard.clear();
                            show(a);
                        }
                    });
                });
            })
        });
    });
    ai::tell(app);
}

/// Listens for as long as the shortcut is held down.
pub fn hold(app: &mut App, hwnd: HWND) {
    if app.voice.is_listening() {
        return;
    }
    let Some(key) = keys::parse(&keys::label(Cmd::Voice)).map(|k| k.0) else { return };
    press(app, hwnd, true, false);
    fn watch(hwnd: HWND, key: u16) {
        after(30, move || {
            // Without an answer the app is only busy for a moment.
            let on = app::try_with(|a| {
                if unsafe { GetAsyncKeyState(key as i32) } < 0 {
                    return a.voice.is_listening();
                }
                press(a, hwnd, false, false);
                false
            });
            if on.unwrap_or(true) {
                watch(hwnd, key);
            }
        });
    }
    watch(hwnd, key);
}

/// Redraws what the toolbars show of this.
fn show(app: &mut App) {
    let all: Vec<HWND> = app.windows.iter().map(|w| w.hwnd).collect();
    for hwnd in all {
        app.relayout(hwnd);
    }
}

fn on_heard(app: &mut App, hwnd: HWND, heard: Result<String, String>, names: &Names, free: bool) {
    let text = match heard {
        Ok(t) => t,
        Err(e) => {
            app.voice.heard = e.clone();
            app.chat.note = e;
            return;
        }
    };
    match understand(&text, names) {
        Some((say, sentence)) => {
            app.voice.heard = format!("“{sentence}”");
            run(app, hwnd, say);
        }
        None if free && !text.is_empty() => ai::fill(app, &text),
        None => app.voice.heard = "Didn’t catch that".into(),
    }
}

fn run(app: &mut App, hwnd: HWND, say: Say) {
    let active = app.win(hwnd).and_then(|w| w.active);
    let open = |app: &mut App, url: &str| {
        let blank = app.active_tab(hwnd).is_some_and(|t| t.is_blank());
        app.open_url(hwnd, url, if blank { Target::Current } else { Target::NewTab });
    };
    match say {
        Say::Run(cmd) => app.run(hwnd, cmd),
        Say::Open(url) => open(app, &url),
        Say::Search(q) => {
            let url = app.settings.search_template().replace("%s", &crate::util::encode_query(&q));
            open(app, &url);
        }
        Say::SearchOn(start, q) => open(app, &format!("{start}{}", crate::util::encode_query(&q))),
        Say::Scroll(to) => {
            if let Some(web) = app.active_tab(hwnd).and_then(|t| t.web.as_ref()).filter(|w| !w.internal) {
                web.agent(&format!("frogAgent.scroll('{to}')"), |_| {});
            }
        }
        Say::Switch(id) => app.activate(hwnd, id),
        Say::PlayPause => {
            if let Some(id) = active {
                app.run(hwnd, Cmd::OnTab(id, app::TabCmd::PlayPause));
            }
        }
        Say::Mute => {
            if let Some(id) = active {
                app.run(hwnd, Cmd::OnTab(id, app::TabCmd::Mute));
            }
        }
        Say::Teach(name) => {
            app.open_chat(hwnd);
            teach::play(app, hwnd, &name);
        }
        Say::Ask(q) => {
            // Any words at all are easily misheard, so they wait for a look and Enter.
            app.open_chat(hwnd);
            ai::fill(app, &q);
        }
        Say::Stop => {
            ai::stop(app);
            teach::stop_running(app);
        }
    }
}

/// Listens until something was said or, once `stop` is set, the last words are worked out.
unsafe fn listen(names: &Names, free: bool, stop: &AtomicBool) -> Result<String, String> {
    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    let r = recognize(names, free, stop);
    CoUninitialize();
    r
}

unsafe fn recognize(names: &Names, free: bool, stop: &AtomicBool) -> Result<String, String> {
    const DICTATION: SPSTATEHANDLE = SPSTATEHANDLE(-3isize as *mut _);
    let end = SPSTATEHANDLE::default();
    let missing = |_| "Windows has no speech recognition for your language".to_string();
    let engine: ISpRecognizer = CoCreateInstance(&SpInprocRecognizer, None, CLSCTX_ALL).map_err(missing)?;

    // Tests speak through a sound file.
    let file = std::env::var("FROG_VOICE_FILE").ok();
    let mut mic: Option<ISpAudio> = None;
    if let Some(f) = &file {
        let s: ISpStream = CoCreateInstance(&SpStream, None, CLSCTX_ALL).map_err(missing)?;
        s.BindToFile(&HSTRING::from(f), SPFM_OPEN_READONLY, None, None, 0).map_err(|e| e.message())?;
        engine.SetInput(&s, true).map_err(missing)?;
    } else {
        let no_mic = |_| "Frog can’t reach a microphone".to_string();
        let m: ISpAudio = CoCreateInstance(&SpMMAudioIn, None, CLSCTX_ALL).map_err(no_mic)?;
        engine.SetInput(&m, true).map_err(no_mic)?;
        mic = Some(m);
    }

    let build = || -> windows::core::Result<(ISpRecoContext, ISpRecoGrammar)> {
        let context = engine.CreateRecoContext()?;
        context.SetNotifyWin32Event()?;
        let events = [SPEI_RECOGNITION, SPEI_HYPOTHESIS, SPEI_FALSE_RECOGNITION, SPEI_END_SR_STREAM].iter().fold((1u64 << 30) | (1 << 33), |all, e| all | (1 << e.0));
        context.SetInterest(events, events)?;
        let grammar = context.CreateGrammar(1)?;
        let mut status = SPRECOGNIZERSTATUS::default();
        engine.GetStatus(&mut status)?;
        grammar.ResetGrammar(status.aLangID[0])?;
        grammar.LoadDictation(PCWSTR::null(), SPLO_STATIC)?;
        let space = HSTRING::from(" ");
        let mut top = SPSTATEHANDLE::default();
        grammar.GetRule(&HSTRING::from("say"), 1, (SPRAF_TopLevel.0 | SPRAF_Active.0) as u32, true, &mut top)?;
        for s in names.sentences() {
            // A name the engine can't pronounce only costs that one sentence.
            let _ = grammar.AddWordTransition(top, end, &HSTRING::from(s), &space, SPWT_LEXICAL, 1.0, std::ptr::null());
        }
        for s in OPEN_ENDED {
            let (mut said, mut more) = (SPSTATEHANDLE::default(), SPSTATEHANDLE::default());
            grammar.CreateNewState(top, &mut said)?;
            grammar.CreateNewState(top, &mut more)?;
            grammar.AddWordTransition(top, said, &HSTRING::from(*s), &space, SPWT_LEXICAL, 1.0, std::ptr::null())?;
            grammar.AddRuleTransition(said, more, DICTATION, 1.0, std::ptr::null())?;
            grammar.AddRuleTransition(more, more, DICTATION, 1.0, std::ptr::null())?;
            grammar.AddWordTransition(more, end, PCWSTR::null(), PCWSTR::null(), SPWT_LEXICAL, 1.0, std::ptr::null())?;
        }
        grammar.Commit(0)?;
        if free {
            grammar.SetDictationState(SPRS_ACTIVE)?;
        }
        grammar.SetRuleState(PCWSTR::null(), std::ptr::null_mut(), SPRS_ACTIVE)?;
        Ok((context, grammar))
    };
    let (context, _grammar) = build().map_err(|e| format!("Listening didn’t work: {}", e.message()))?;
    engine.SetRecoState(SPRST_ACTIVE).map_err(|_| "Frog can’t reach a microphone".to_string())?;

    let began = Instant::now();
    let mut guess = String::new();
    let mut let_go: Option<Instant> = None;
    let mut found = None;
    'listening: while found.is_none() {
        let _ = context.WaitForNotifyEvent(30);
        loop {
            let (mut e, mut got) = (SPEVENT::default(), 0);
            if context.GetEvents(1, &mut e, &mut got).is_err() || got == 0 {
                break;
            }
            let (id, holds) = (SPEVENTENUM(e._bitfield & 0xffff), e._bitfield >> 16);
            // What comes along is either an object or memory, and ours to let go of.
            let object = (holds == SPET_LPARAM_IS_OBJECT.0 && e.lParam.0 != 0).then(|| IUnknown::from_raw(e.lParam.0 as *mut _));
            if (holds == SPET_LPARAM_IS_POINTER.0 || holds == SPET_LPARAM_IS_STRING.0) && e.lParam.0 != 0 {
                CoTaskMemFree(Some(e.lParam.0 as *const _));
            }
            let text = object.and_then(|o| o.cast::<ISpRecoResult>().ok()).and_then(|r| {
                let mut p = PWSTR::null();
                r.GetText(u32::MAX, u32::MAX, true, &mut p, None).ok()?;
                let s = p.to_string().ok();
                CoTaskMemFree(Some(p.0 as *const _));
                s
            }).unwrap_or_default();
            if id == SPEI_RECOGNITION && !text.is_empty() {
                found = Some(text);
                break 'listening;
            } else if id == SPEI_HYPOTHESIS {
                guess = text;
            } else if id == SPEI_END_SR_STREAM {
                break 'listening;
            }
        }
        match let_go {
            None if stop.load(Ordering::Relaxed) && file.is_none() => {
                let_go = Some(Instant::now());
            }
            Some(at) => {
                // The end of the last word is often still on its way when the key comes up.
                if at.elapsed() > Duration::from_millis(200) {
                    if let Some(m) = mic.take() {
                        let _ = m.SetState(SPAS_STOP, 0);
                    }
                }
                if at.elapsed() > Duration::from_millis(1700) {
                    break;
                }
            }
            _ => {}
        }
        if began.elapsed() > Duration::from_secs(30) {
            break;
        }
    }
    let _ = engine.SetRecoState(SPRST_INACTIVE);
    // The microphone closes with this.
    let _ = engine.SetInput(None::<&IUnknown>, false);
    Ok(found.unwrap_or(guess))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Names {
        Names { sites: vec![("youtube".into(), "https://www.youtube.com/".into())], tabs: vec![("tree frogs".into(), 7)], taught: vec!["Check the Weather!".into()] }
    }

    #[test]
    fn sentences_mean_what_they_say() {
        let n = names();
        let u = |s: &str| understand(s, &n).map(|u| u.0);
        assert_eq!(u("Close tab."), Some(Say::Run(Cmd::CloseTab)));
        assert_eq!(u("search for tree frogs"), Some(Say::Search("tree frogs".into())));
        assert_eq!(u("Search YouTube for lo-fi music"), Some(Say::SearchOn("https://www.youtube.com/results?search_query=", "lo fi music".into())));
        assert_eq!(u("open YouTube"), Some(Say::Open("https://www.youtube.com/".into())));
        assert_eq!(u("switch to tree frogs"), Some(Say::Switch(7)));
        assert_eq!(u("do check the weather"), Some(Say::Teach("Check the Weather!".into())));
        assert_eq!(u("ask which of these is cheapest"), Some(Say::Ask("which of these is cheapest".into())));
        assert_eq!(u("to check the weather"), Some(Say::Teach("Check the Weather!".into())));
        assert_eq!(u("search you two for piano"), Some(Say::SearchOn("https://www.youtube.com/results?search_query=", "piano".into())));
        assert_eq!((u("the search is on for the best"), u("do the dishes for me")), (None, None));
        assert_eq!((distance("tab", "tap"), distance("", "ab"), distance("newts", "new")), (1, 2, 2));
        assert_eq!((u("open sesame"), u("hello there"), u(""), u("ask")), (None, None, None, None));
    }

    #[test]
    fn every_sentence_offered_is_understood() {
        let n = names();
        for s in n.sentences() {
            assert!(understand(&s, &n).is_some(), "{s}");
        }
    }
}
