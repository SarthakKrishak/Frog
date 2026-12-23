//! Teach Frog: do something once, and Frog can do it again on its own. It remembers what was
//! clicked and typed, never what goes into private fields, and needs no AI to repeat it.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use windows::Win32::Foundation::HWND;

use crate::ai::{self, risk, Look};
use crate::app::{self, App, TabId, Target};
use crate::dispatch::{after, later};
use crate::util::{short_host, write_atomic};
use crate::web::Watcher;

/// How to find something on a page again. The page script fills it in and reads it back.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Spot {
    kind: String,
    tag: String,
    label: String,
    name: String,
    path: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "do", rename_all = "lowercase")]
pub enum Step {
    Go { url: String },
    Back,
    Click { on: Spot },
    Type { on: Spot, text: String, #[serde(default)] enter: bool },
    /// A password or the like, which the user types each time.
    Private { on: Spot },
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Lesson {
    pub name: String,
    pub steps: Vec<Step>,
}

struct Recording {
    hwnd: HWND,
    tab: TabId,
    steps: Vec<Step>,
    /// A click is opening the next tab, so arriving there isn't a step of its own.
    follows: bool,
    watching: Vec<(TabId, Watcher)>,
}

struct Play {
    hwnd: HWND,
    tab: TabId,
    active: Option<TabId>,
    lesson: Lesson,
    at: usize,
    /// Waiting for the user's yes before this step.
    asking: bool,
    started: Instant,
}

#[derive(Default)]
pub struct State {
    lessons: Option<Vec<Lesson>>,
    recording: Option<Recording>,
    play: Option<Play>,
    turn: u32,
}

// ---- What was taught ---------------------------------------------------------------------------------

fn lessons(app: &mut App) -> &mut Vec<Lesson> {
    let file = app.store.dir.join("taught.json");
    app.teach.lessons.get_or_insert_with(|| std::fs::read(file).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default())
}

fn save(app: &mut App) {
    if let Ok(data) = serde_json::to_vec_pretty(lessons(app)) {
        let _ = write_atomic(&app.store.dir.join("taught.json"), &data);
    }
}

pub fn names(app: &mut App) -> Vec<String> {
    lessons(app).iter().map(|l| l.name.clone()).collect()
}

/// One step in words.
fn describe(s: &Step) -> String {
    let name = |s: &Spot| if s.label.is_empty() { format!("a {}", s.kind) } else { format!("“{}”", s.label.chars().take(50).collect::<String>()) };
    match s {
        Step::Go { url } => format!("Open {}", short_host(url)),
        Step::Back => "Go back".into(),
        Step::Click { on } => format!("Press {}", name(on)),
        Step::Type { on, text, .. } => format!("Type “{}” into {}", text.chars().take(60).collect::<String>(), name(on)),
        Step::Private { on } => format!("You fill in {}", name(on)),
    }
}

pub fn list(app: &mut App) -> Value {
    json!(lessons(app).iter().map(|l| json!({ "name": l.name, "steps": l.steps.iter().map(describe).collect::<Vec<_>>() })).collect::<Vec<_>>())
}

/// The steps so far while something is being taught, else null.
pub fn teaching(app: &App) -> Value {
    app.teach.recording.as_ref().map_or(Value::Null, |r| json!(r.steps.iter().map(describe).collect::<Vec<_>>()))
}

pub fn on_message(app: &mut App, hwnd: HWND, cmd: &str, msg: &Value) {
    let name: String = msg["name"].as_str().unwrap_or_default().trim().chars().take(60).collect();
    match cmd {
        "teach-start" => start(app, hwnd),
        "teach-cancel" => app.teach.recording = None,
        "teach-save" => {
            let Some(r) = app.teach.recording.take() else { return };
            if !name.is_empty() && !r.steps.is_empty() {
                let all = lessons(app);
                all.retain(|l| l.name != name);
                all.push(Lesson { name, steps: r.steps });
                save(app);
            }
        }
        "teach-play" => return play(app, hwnd, &name),
        "teach-forget" => {
            lessons(app).retain(|l| l.name != name);
            save(app);
        }
        _ => {}
    }
    ai::tell(app);
}

// ---- Teaching --------------------------------------------------------------------------------------------

fn start(app: &mut App, hwnd: HWND) {
    if app.teach.play.is_some() {
        return;
    }
    let Some((id, url)) = app.active_tab(hwnd).map(|t| (t.id, t.url.clone())) else { return };
    let steps = if url.starts_with("http") { vec![Step::Go { url }] } else { vec![] };
    app.teach.recording = Some(Recording { hwnd, tab: id, steps, follows: false, watching: vec![] });
    on_page_ready(app, hwnd, id);
}

/// Watches a page that is part of what's being taught.
pub fn on_page_ready(app: &mut App, hwnd: HWND, id: TabId) {
    if app.teach.recording.as_ref().is_none_or(|r| r.hwnd != hwnd || r.tab != id || r.watching.iter().any(|w| w.0 == id)) {
        return;
    }
    let Some(web) = app.tab(hwnd, id).and_then(|t| t.web.as_ref()).filter(|w| !w.internal) else { return };
    let watcher = web.watch_user(move |json| {
        later(move || app::with(|a| on_step(a, hwnd, id, &json)));
    });
    if let (Some(w), Some(r)) = (watcher, &mut app.teach.recording) {
        r.watching.push((id, w));
    }
}

fn on_step(app: &mut App, hwnd: HWND, id: TabId, json: &str) {
    let Ok(step) = serde_json::from_str::<Step>(json) else { return };
    let Some(r) = app.teach.recording.as_mut().filter(|r| r.hwnd == hwnd && r.tab == id) else { return };
    add(&mut r.steps, step);
    ai::tell(app);
}

fn add(steps: &mut Vec<Step>, step: Step) {
    // Typing on in the same field, or the same page twice, is one step.
    let again = match (steps.last(), &step) {
        (Some(Step::Type { on: a, enter: false, .. }), Step::Type { on: b, .. }) => a == b,
        (Some(Step::Private { on: a }), Step::Private { on: b }) => a == b,
        (Some(Step::Go { .. }), Step::Go { .. }) => true,
        _ => false,
    };
    if again {
        steps.pop();
    }
    if steps.len() < 200 {
        steps.push(step);
    }
}

/// The user went to an address themselves, or picked another tab.
pub fn on_go(app: &mut App, hwnd: HWND, id: TabId, url: &str) {
    let Some(r) = app.teach.recording.as_mut().filter(|r| r.hwnd == hwnd) else { return };
    let moved = std::mem::replace(&mut r.tab, id) != id;
    if !std::mem::take(&mut r.follows) && url.starts_with("http") {
        add(&mut r.steps, Step::Go { url: url.into() });
    }
    if moved {
        on_page_ready(app, hwnd, id);
    }
    ai::tell(app);
}

/// A click in the page opened another tab.
pub fn on_child(app: &mut App, hwnd: HWND) {
    if let Some(r) = app.teach.recording.as_mut().filter(|r| r.hwnd == hwnd) {
        r.follows = true;
    }
}

pub fn on_back(app: &mut App, hwnd: HWND) {
    if let Some(r) = app.teach.recording.as_mut().filter(|r| r.hwnd == hwnd) {
        add(&mut r.steps, Step::Back);
        ai::tell(app);
    }
}

pub fn on_window_closed(app: &mut App, hwnd: HWND) {
    app.teach.recording.take_if(|r| r.hwnd == hwnd);
    if app.teach.play.take_if(|p| p.hwnd == hwnd).is_some() {
        app.teach.turn += 1;
    }
}

// ---- Doing it again ---------------------------------------------------------------------------------------

pub fn is_running(app: &App) -> bool {
    app.teach.play.is_some()
}

pub fn is_using(app: &App, id: TabId) -> bool {
    app.teach.play.as_ref().is_some_and(|p| p.tab == id) || app.teach.recording.as_ref().is_some_and(|r| r.tab == id)
}

pub fn play(app: &mut App, hwnd: HWND, name: &str) {
    let Some(lesson) = lessons(app).iter().find(|l| l.name == name).cloned() else { return };
    if app.teach.play.is_some() || app.teach.recording.is_some() || app.chat.is_busy() {
        return;
    }
    app.chat.log("you", format!("Do “{name}”"));
    // On a page of its own, so whatever is open stays as it is.
    match lesson.steps.first() {
        Some(Step::Go { url }) => app.open_url(hwnd, url, Target::NewTab),
        _ => app.run(hwnd, app::Cmd::NewTab),
    }
    let at = matches!(lesson.steps.first(), Some(Step::Go { .. })) as usize;
    let Some(tab) = app.win(hwnd).and_then(|w| w.active) else { return };
    app.teach.turn += 1;
    app.teach.play = Some(Play { hwnd, tab, active: Some(tab), at, asking: false, started: Instant::now(), lesson });
    settle(app);
}

fn end(app: &mut App, trouble: Option<String>) {
    let Some(p) = app.teach.play.take() else { return };
    app.teach.turn += 1;
    match trouble {
        Some(t) => app.chat.log("trouble", t),
        None => {
            app.chat.log("frog", format!("Done: {}.", p.lesson.name));
            app.chat.log("cost", format!("No AI, no cost · {} s", p.started.elapsed().as_secs().max(1)));
        }
    }
    ai::tell(app);
}

pub fn stop_running(app: &mut App) {
    app.chat.answered(false);
    end(app, Some("Stopped.".into()));
}

pub fn answer(app: &mut App, yes: bool) {
    let Some(p) = app.teach.play.as_mut().filter(|p| p.asking) else { return };
    p.asking = false;
    if !yes {
        return stop_running(app);
    }
    app.chat.answered(true);
    match app.teach.play.as_ref().and_then(|p| p.lesson.steps.get(p.at)) {
        Some(Step::Private { .. }) => next(app),
        _ => act(app),
    }
}

/// Waits for the page, then goes on with the current step.
fn settle(app: &mut App) {
    let turn = app.teach.turn;
    let Some((hwnd, tab)) = app.teach.play.as_ref().map(|p| (p.hwnd, p.tab)) else { return };
    ai::tell(app);
    ai::settle(app, hwnd, tab, move |a| {
        if a.teach.turn != turn {
            return;
        }
        // A click may have opened a tab of its own.
        let active = a.win(hwnd).and_then(|w| w.active);
        if let (Some(p), Some(id)) = (&mut a.teach.play, active) {
            if p.active != active {
                (p.active, p.tab) = (active, id);
                return settle(a);
            }
        }
        step(a);
    });
}

fn next(app: &mut App) {
    if let Some(p) = &mut app.teach.play {
        p.at += 1;
    }
    settle(app);
}

fn step(app: &mut App) {
    let Some(p) = &app.teach.play else { return };
    let (hwnd, tab) = (p.hwnd, p.tab);
    let Some(step) = p.lesson.steps.get(p.at).cloned() else { return end(app, None) };
    match step {
        Step::Go { url } => {
            app.chat.log("step", describe(&Step::Go { url: url.clone() }));
            app.go(hwnd, tab, &url);
            next(app);
        }
        Step::Back => {
            app.chat.log("step", "Went back");
            if let Some(web) = app.tab(hwnd, tab).and_then(|t| t.web.as_ref()) {
                unsafe {
                    let _ = web.view.GoBack();
                }
            }
            next(app);
        }
        Step::Click { on } | Step::Type { on, .. } | Step::Private { on } => find(app, on, Instant::now()),
    }
}

/// Looks for the step's place on the page until it's there, for a few seconds.
fn find(app: &mut App, on: Spot, since: Instant) {
    let turn = app.teach.turn;
    let Some((hwnd, tab)) = app.teach.play.as_ref().map(|p| (p.hwnd, p.tab)) else { return };
    let Some(web) = app.tab(hwnd, tab).and_then(|t| t.web.as_ref()) else { return end(app, Some("The page is gone.".into())) };
    web.agent(&format!("frogAgent.look(frogAgent.locate({}))", json!(on)), move |v| {
        later(move || {
            app::with(|a| {
                if a.teach.turn != turn {
                    return;
                }
                match v.and_then(|v| serde_json::from_value::<Look>(v).ok()) {
                    Some(look) => found(a, &look),
                    None if since.elapsed() < Duration::from_secs(8) => {
                        after(250, move || {
                            app::with(|a| if a.teach.turn == turn { find(a, on, since) });
                        });
                    }
                    None => {
                        let what = a.teach.play.as_ref().and_then(|p| p.lesson.steps.get(p.at)).map(describe).unwrap_or_default();
                        end(a, Some(format!("Frog couldn’t find the place for this step any more: {what}. The page may have changed. Teach it again to fix that.")));
                    }
                }
            })
        });
    });
}

fn found(app: &mut App, look: &Look) {
    let Some(p) = &mut app.teach.play else { return };
    let Some(step) = p.lesson.steps.get(p.at) else { return };
    let ask = match step {
        Step::Click { .. } => risk(look, None, false),
        Step::Type { text, enter, .. } if !look.secret => risk(look, Some(text), *enter),
        _ => Some(format!("Fill in “{}” yourself, then press Yes to go on.", look.label)),
    };
    match ask {
        Some(q) => {
            p.asking = true;
            app.chat.log("ask", q);
            ai::tell(app);
            crate::window::get_attention(app);
        }
        None => act(app),
    }
}

fn act(app: &mut App) {
    let turn = app.teach.turn;
    let Some(p) = &app.teach.play else { return };
    let (hwnd, tab) = (p.hwnd, p.tab);
    let Some(step) = p.lesson.steps.get(p.at).cloned() else { return };
    let js = match &step {
        Step::Click { on } => format!("frogAgent.act(frogAgent.locate({}),'click')", json!(on)),
        Step::Type { on, text, enter } => format!("frogAgent.act(frogAgent.locate({}),'type',{},{enter})", json!(on), json!(text)),
        _ => return,
    };
    app.chat.log("step", describe(&step));
    let Some(web) = app.tab(hwnd, tab).and_then(|t| t.web.as_ref()) else { return end(app, Some("The page is gone.".into())) };
    web.agent(&js, move |v| {
        later(move || {
            app::with(|a| {
                if a.teach.turn != turn {
                    return;
                }
                match v.as_ref().and_then(Value::as_str) {
                    Some(e) if !e.is_empty() => end(a, Some(e.to_string())),
                    _ => next(a),
                }
            })
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_from_the_page() {
        let on = json!({ "kind": "field", "tag": "INPUT", "label": "Search", "name": "q", "path": "input" });
        let typed = |text: &str, enter| serde_json::from_str::<Step>(&json!({ "do": "type", "on": on, "text": text, "enter": enter }).to_string()).unwrap();
        let mut steps = vec![];
        add(&mut steps, Step::Go { url: "https://a.test/".into() });
        add(&mut steps, Step::Go { url: "https://b.test/".into() });
        add(&mut steps, typed("tree", false));
        add(&mut steps, typed("tree frogs", true));
        add(&mut steps, serde_json::from_str(&json!({ "do": "private", "on": on }).to_string()).unwrap());
        assert_eq!(steps.iter().map(describe).collect::<Vec<_>>(), ["Open b.test", "Type “tree frogs” into “Search”", "You fill in “Search”"]);
        let kept: Vec<Step> = serde_json::from_slice(&serde_json::to_vec(&steps).unwrap()).unwrap();
        assert_eq!(kept, steps);
        assert!(serde_json::from_str::<Step>(r#"{"do":"private","on":{},"text":"hunter2"}"#).is_ok_and(|s| !json!(s).to_string().contains("hunter2")));
    }
}
