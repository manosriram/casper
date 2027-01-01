//! The window on the real core, with the core's fake CLIs. Run inside Claude Code, these need `env -u CLAUDECODE`.
use crate::prefs::{Density, Theme};
use crate::state::{DB, Page, Setup, State, base, short, tokio};
use crate::{menus, shortcuts, ui::Shell};
use casper_core::agent::Provider;
use casper_core::store::{Item, Store};
use casper_core::threads::Status;
use gpui_kit::base::{Root, TextSelection};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    AnyWindowHandle, App, AppContext, Entity, KeyDownEvent, Keystroke, PlatformInput, TestAppContext, Window, point,
    px, size,
};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

fn folder() -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("casper-app-test-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.txt"), "hello\n").unwrap();
    dir
}

fn fake() -> Option<String> {
    let bin = Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/tests/bin");
    Some(format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()))
}

struct Casper<'a> {
    cx: &'a mut TestAppContext,
    window: AnyWindowHandle,
    state: Entity<State>,
    dir: PathBuf,
}

fn launch(dir: PathBuf, cx: &mut TestAppContext) -> Casper<'_> {
    cx.executor().allow_parking(); // the core answers from Tokio's threads
    cx.update(gpui_kit::init);
    let state = cx.update(|cx| {
        let state = State::open(&dir, fake(), cx).unwrap();
        shortcuts(&state, cx);
        menus(cx);
        state
    });
    let s = state.clone();
    let window = cx.open_window(size(px(1200.), px(780.)), |window, cx| {
        let shell = cx.new(|cx| Shell::new(Ok(s), window, cx));
        Root::new(shell, window, cx)
    });
    Casper { cx, window: window.into(), state, dir }
}

impl Casper<'_> {
    /// Each step is its own update, as GPUI delivers events when an update ends.
    fn with<T>(&mut self, f: impl FnOnce(&mut Window, &mut App) -> T) -> T {
        let out = self.cx.update_window(self.window, |_, w, cx| {
            w.render_frame(cx);
            f(w, cx)
        });
        self.cx.run_until_parked();
        out.unwrap()
    }

    fn click(&mut self, id: impl Into<gpui_kit::ElementId>) {
        self.with(|w, cx| w.click(id, cx));
    }

    fn press(&mut self, key: &str) {
        self.with(|w, cx| w.press(key, cx));
    }

    fn command(&mut self, key: &str) {
        self.press(&format!("{}-{key}", if cfg!(target_os = "macos") { "cmd" } else { "ctrl" }));
    }

    fn sees(&mut self, id: &'static str) -> bool {
        self.with(|w, _| w.try_find(id).is_some())
    }

    /// Waits until it's there.
    fn appears(&mut self, id: &'static str) {
        for _ in 0..500 {
            if self.sees(id) {
                return;
            }
            self.cx.executor().advance_clock(Duration::from_millis(10));
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("never appeared: {id}");
    }

    fn vanishes(&mut self, id: &'static str) {
        for _ in 0..500 {
            if !self.sees(id) {
                return;
            }
            self.cx.executor().advance_clock(Duration::from_millis(10));
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("never went away: {id}");
    }

    fn until(&mut self, what: &str, done: impl Fn(&State) -> bool) {
        for _ in 0..600 {
            self.cx.executor().advance_clock(Duration::from_millis(25)); // timers don't run by themselves here
            self.cx.run_until_parked();
            if self.state.read_with(self.cx, |s, _| done(s)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("never happened: {what}");
    }

    /// Asks the CLIs which models they have, which `main` does at the start.
    fn models(&mut self) {
        let core = self.state.read_with(self.cx, |s, _| s.core());
        let machines = tokio().block_on(core.probe_machines()).unwrap();
        self.state.update(self.cx, |s, cx| s.set(|p| p.machines = machines, cx));
    }

    fn create(&mut self, text: &'static str) -> i64 {
        self.create_with(Provider::Claude, "opus", text)
    }

    fn create_with(&mut self, provider: Provider, model: &'static str, text: &'static str) -> i64 {
        let (core, dir) = (self.state.read_with(self.cx, |s, _| s.core()), self.dir.clone());
        let new = async move { core.create(dir.to_str().unwrap(), provider, model, text, vec![], None).await };
        tokio().block_on(new).unwrap().thread.id
    }

    fn show(&mut self, id: i64) {
        self.state.update(self.cx, |s, cx| s.show(Some(id), cx));
    }

    /// Types it key by key, as the suggestions follow the text.
    fn write(&mut self, text: &str) {
        for c in text.chars() {
            self.with(|w, cx| w.input(&c.to_string(), cx));
        }
    }

    fn draft(&self) -> String {
        self.state.read_with(self.cx, |s, _| s.drafts.get(&s.current).cloned().unwrap_or_default())
    }

    fn label(&mut self, id: &'static str) -> String {
        self.with(|w, _| w.find(id).label().unwrap_or_default().to_string())
    }

    /// The open thread's items, as their kind and what they say.
    fn items(&self) -> Vec<(String, String)> {
        let text = |i: &Item| i.body["text"].as_str().unwrap_or_default().to_string();
        self.state.read_with(self.cx, |s, _| s.items.iter().map(|i| (i.kind.clone(), text(i))).collect())
    }

    fn file(&self) -> String {
        std::fs::read_to_string(self.dir.join("a.txt")).unwrap()
    }

    fn status(&mut self, id: i64, status: Status) {
        self.until(&format!("{id} is {status:?}"), |s| {
            s.threads.iter().any(|t| t.thread.id == id && t.status == status)
        });
    }

    fn order(&self) -> Vec<i64> {
        self.state.read_with(self.cx, |s, _| s.threads.iter().map(|t| t.thread.id).collect())
    }
}

#[gpui_kit::test]
fn threads_move_between_groups_and_quit_ends_every_agent(cx: &mut TestAppContext) {
    let mut c = launch(folder(), cx);
    let (first, second) = (c.create("one"), c.create("two"));
    c.status(first, Status::Idle);
    c.status(second, Status::Idle);
    assert_eq!(c.order(), [second, first]);
    assert!(c.sees("Recent") && !c.sees("Working 1") && !c.sees("Needs you 1"));

    let core = c.state.read_with(c.cx, |s, _| s.core());
    tokio().block_on(core.send(first, "edit", vec![])).unwrap();
    c.status(first, Status::Permission);
    assert_eq!(c.order(), [first, second]);
    tokio().block_on(core.send(second, "hang", vec![])).unwrap();
    c.status(second, Status::Working);
    assert!(c.sees("Needs you 1") && c.sees("Working 1") && !c.sees("Recent"));

    // The fake CLIs run in the thread's folder, which nothing else does.
    let running = |dir: &Path| {
        let out = std::process::Command::new("lsof").args(["-a", "-d", "cwd", "-Fn", "-c", "node"]).output().unwrap();
        let name = dir.file_name().unwrap().to_str().unwrap();
        String::from_utf8_lossy(&out.stdout).lines().filter(|l| l.ends_with(name)).count()
    };
    assert_eq!(running(&c.dir), 2);
    c.state.read_with(c.cx, |s, _| s.shutdown());
    for _ in 0..100 {
        if running(&c.dir) == 0 {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("an agent survived");
}

#[gpui_kit::test]
fn the_keyboard_zooms_while_typing(cx: &mut TestAppContext) {
    let mut c = launch(folder(), cx);
    let size = |c: &Casper| c.state.read_with(c.cx, |s, _| s.prefs.size);
    c.command("=");
    c.command("=");
    assert_eq!(size(&c), 18);
    c.command("-");
    assert_eq!(size(&c), 16);
    c.command("0");
    assert_eq!(size(&c), 14);
    assert_eq!(c.draft(), "", "the keys don't go into the message");
}

#[gpui_kit::test]
fn clicks_open_rename_and_delete(cx: &mut TestAppContext) {
    let mut c = launch(folder(), cx);
    let (first, second) = (c.create("one"), c.create("two"));
    c.status(first, Status::Idle);
    c.status(second, Status::Idle);
    let row = |id: i64| ("thread", id as u64);
    let current = |c: &Casper| c.state.read_with(c.cx, |s, _| s.current);
    let title = |c: &Casper, id: i64| {
        c.state.read_with(c.cx, |s, _| s.threads.iter().find(|t| t.thread.id == id).unwrap().thread.title.clone())
    };

    c.click(row(first));
    assert_eq!(current(&c), Some(first));

    c.with(|w, cx| w.hover(row(second), cx));
    c.click("rename");
    assert_eq!(current(&c), Some(first), "renaming a thread doesn't open it");
    c.with(|w, cx| w.input("fresh name", cx)); // replaces the old one, as all of it is selected
    c.press("enter");
    c.until("renamed", |s| s.threads.iter().any(|t| t.thread.title == "fresh name"));
    assert_eq!(title(&c, second), "fresh name");

    c.with(|w, cx| w.hover(row(second), cx));
    c.click("rename");
    c.with(|w, cx| w.input("oops", cx));
    c.press("escape");
    assert_eq!(title(&c, second), "fresh name");

    c.with(|w, cx| w.hover(row(first), cx));
    c.click("delete");
    c.click("cancel"); // changed my mind
    assert_eq!(c.order().len(), 2, "the click only asks");
    c.with(|w, cx| w.hover(row(first), cx));
    c.click("delete");
    c.click("ok");
    c.until("deleted", |s| s.threads.len() == 1);
    assert_eq!((c.order(), current(&c)), (vec![second], None));
}

#[gpui_kit::test]
fn shortcuts_work_without_focus_and_preferences_are_kept(cx: &mut TestAppContext) {
    let dir = folder();
    let mut c = launch(dir.clone(), cx);
    c.command(",");
    assert!(c.sees("Appearance") && !c.sees("new-thread"));
    c.command("n");
    assert!(!c.sees("Appearance") && c.sees("new-thread"));
    c.command("b");
    assert!(!c.sees("new-thread"));
    let again = c.cx.update(|cx| State::open(&dir, fake(), cx).unwrap());
    assert!(!c.cx.update(|cx| again.read(cx).prefs.sidebar));
    c.click("show-sidebar");
    assert!(c.sees("new-thread"));
    let width = |c: &Casper| c.state.read_with(c.cx, |s, _| s.prefs.sidebar_width);
    c.with(|w, cx| w.drag(point(px(241.), px(400.)), point(px(300.), px(400.)), cx));
    assert_eq!(width(&c), 300.);
    c.with(|w, cx| w.drag(point(px(301.), px(400.)), point(px(20.), px(400.)), cx));
    assert_eq!(width(&c), 180., "it stays wide enough to use");
    c.click("settings");
    assert!(c.sees("Appearance"));
    c.command("w");
    assert!(c.cx.windows().is_empty());
}

#[gpui_kit::test]
fn up_and_down_walk_through_earlier_messages(cx: &mut TestAppContext) {
    let mut c = launch(folder(), cx);
    let id = c.create("one");
    c.status(id, Status::Idle);
    c.show(id);
    c.write("more");
    c.press("enter");
    c.until("the reply", |s| s.items.last().is_some_and(|i| i.body["text"] == "You said more"));
    c.status(id, Status::Idle);
    c.until("sent", |s| s.drafts.get(&Some(id)).is_none_or(|d| d.is_empty()));
    // They're read from the database, which takes a moment.
    for _ in 0..500 {
        c.press("up");
        if c.draft() == "more" {
            break;
        }
        c.press("down"); // only the older one was there yet
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(c.draft(), "more");
    c.press("down");
    assert_eq!(c.draft(), "");

    let start = if cfg!(target_os = "macos") { "cmd-left" } else { "home" };
    c.write("draft");
    c.press(start);
    for (key, shows) in [("up", "more"), ("up", "one"), ("up", "one"), ("down", "more"), ("down", "draft")] {
        c.press(key);
        assert_eq!(c.draft(), shows, "after {key}");
    }
    c.press("down");
    assert_eq!(c.draft(), "draft");
    c.press(start);
    c.press("up");
    c.write("!");
    c.press("up");
    assert_eq!(c.draft(), "more!", "a changed one is a draft");

    c.command("n");
    c.appears("message");
    for _ in 0..500 {
        c.press("up");
        if !c.draft().is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(c.draft(), "more", "a new thread has those from its folder");

    // Another folder has its own, or none.
    c.press("down");
    let other = folder().canonicalize().unwrap().to_str().unwrap().to_string();
    c.state.update(c.cx, |s, cx| {
        s.folder = Some(other);
        cx.notify();
    });
    for _ in 0..20 {
        c.press("up");
        assert_eq!(c.draft(), "");
        std::thread::sleep(Duration::from_millis(10));
    }
    c.state.update(c.cx, |s, cx| {
        s.folder = None;
        cx.notify();
    });
    for _ in 0..500 {
        c.press("up");
        if !c.draft().is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(c.draft(), "more", "back in the first folder");
}

#[gpui_kit::test]
fn text_on_cards_can_be_selected_without_opening_them(cx: &mut TestAppContext) {
    let mut c = launch(folder(), cx);
    let id = c.create("edit");
    c.status(id, Status::Permission);
    c.show(id);
    c.until("the request", |s| s.asks().next().is_some());
    let selected = |c: &mut Casper| c.with(TextSelection::selected_text);
    c.click("approve");
    c.status(id, Status::Idle);
    c.until("the tool is done", |s| s.items.iter().any(|i| i.kind == "tool" && !i.open));
    let line = c.with(|w, _| w.find("summary").bounds());
    let at = |x: f32| point(line.origin.x + px(x), line.center().y);
    c.with(|w, cx| w.drag(at(32.), at(200.), cx));
    let text = selected(&mut c);
    assert!(text.contains("dited") && text.contains("a.txt"), "{text:?}");
    c.command("c");
    assert_eq!(c.cx.read_from_clipboard().and_then(|i| i.text()), Some(text));
    let open = |c: &mut Casper| c.with(|w, _| w.find("summary").expanded());
    assert_eq!(open(&mut c), Some(false));
    c.click("summary");
    assert_eq!((open(&mut c), selected(&mut c)), (Some(true), String::new()));
}

/// Each CLI with a model of its fake.
const CLIS: [(Provider, &str); 3] =
    [(Provider::Claude, "opus"), (Provider::OpenCode, "x/one"), (Provider::Antigravity, "one")];

#[gpui_kit::test]
fn requests_are_answered_with_the_mouse_and_the_keyboard(cx: &mut TestAppContext) {
    let mut c = launch(folder(), cx);
    for (provider, model) in CLIS {
        for (allow, key) in [(true, None), (true, Some("alt-a")), (false, None), (false, Some("alt-d"))] {
            std::fs::write(c.dir.join("a.txt"), "hello\n").unwrap();
            let id = c.create_with(provider, model, "edit");
            c.show(id);
            c.until("asked", |s| s.asks().count() == 1);
            assert!(c.sees("permission") && !c.sees("summary"), "the tool that asks is only on the card");
            if let Some(key) = key {
                c.with(|w, cx| {
                    let keystroke = Keystroke::parse(key).unwrap();
                    let held = KeyDownEvent { keystroke, is_held: true, prefer_character_input: false };
                    w.dispatch_event(PlatformInput::KeyDown(held), cx);
                });
                std::thread::sleep(Duration::from_millis(50));
                c.until("still asked", |s| s.asks().count() == 1);
                c.press(key);
            } else {
                c.click(if allow { "approve" } else { "deny" });
            }
            c.until("done", |s| s.asks().count() == 0 && s.thread().unwrap().status == Status::Idle);
            assert_eq!(c.file(), if allow { "goodbye\n" } else { "hello\n" }, "{provider:?} {key:?}");
            assert!(c.items().last().unwrap().1.starts_with("All done"));
            c.click("summary");
        }
    }
}

#[gpui_kit::test]
fn only_the_open_thread_streams_in(cx: &mut TestAppContext) {
    let mut c = launch(folder(), cx);
    let (first, second) = (c.create("hang"), c.create("two"));
    c.status(second, Status::Idle);
    c.show(first);
    c.until("partial text", |s| s.items.last().is_some_and(|i| i.body["text"] == "partial"));
    assert!(!c.sees("working"), "the tool says so");
    // Back and forth without waiting: only the last one may arrive.
    for id in [second, first, second, first, second] {
        c.show(id);
        assert!(c.items().is_empty());
    }
    c.until("loaded", |s| !s.items.is_empty());
    let want = [("user".into(), "two".into()), ("text".into(), "You said two".into())];
    assert_eq!(c.items(), want);
    let core = c.state.read_with(c.cx, |s, _| s.core());
    tokio().block_on(async { core.stop(first) });
    c.status(first, Status::Idle);
    assert_eq!(c.items(), want);
    tokio().block_on(core.send(second, "more", vec![])).unwrap();
    c.until("the reply", |s| s.items.last().unwrap().body["text"] == "You said more" && s.items.len() == 4);
    c.command("n");
    assert!(c.items().is_empty() && !c.sees("transcript"));
}

#[gpui_kit::test]
fn the_keyboard_picks_suggestions_and_drafts_stay_with_their_thread(cx: &mut TestAppContext) {
    let mut c = launch(folder(), cx);
    let (first, second) = (c.create("one"), c.create("two"));
    c.status(first, Status::Idle);
    c.status(second, Status::Idle);
    c.models();
    c.show(first);
    c.write("ask @op"); // opening a thread puts the keyboard in the message
    assert!(c.sees("hits"));
    c.press("down");
    c.press("enter");
    assert_eq!((c.draft(), c.sees("hits")), ("ask @opus-8 ".into(), false));
    assert_eq!(c.label("route"), "Opens a linked thread with Opus 8");
    c.write("@one");
    c.press("escape");
    assert!(!c.sees("hits"));
    c.press("shift-enter");
    assert_eq!(c.draft(), "ask @opus-8 @one\n");

    c.show(second);
    assert_eq!(c.draft(), "");
    c.write("@tw");
    c.press("tab");
    assert_eq!(c.draft(), "@two ");
    c.press("enter");
    assert!(c.label("error").starts_with("Add what"));
    assert_eq!((c.draft(), c.items().iter().any(|i| i.0 == "handoff")), ("@two ".into(), false));

    c.show(first);
    assert_eq!(c.draft(), "ask @opus-8 @one\n");
    assert!(!c.sees("error"));
    for left in ["ask @opus-8 @one", "ask @opus-8 ", "ask "] {
        c.press("backspace"); // they're pills again, which go as a whole
        assert_eq!(c.draft(), left);
    }
    c.write("@opus-9");
    assert!(c.sees("hits"));
    c.press("enter");
    c.until("sent, as the name was typed in full", |s| s.items.iter().any(|i| i.body["text"] == "ask @opus-9"));
}

#[gpui_kit::test]
fn a_turn_streams_stops_and_is_handed_over(cx: &mut TestAppContext) {
    let mut c = launch(folder(), cx);
    c.models();
    for (n, (provider, model)) in CLIS.into_iter().enumerate() {
        let id = c.create_with(provider, model, "one");
        c.status(id, Status::Idle);
        c.show(id);
        c.write("more");
        c.press("enter");
        c.until("the reply", |s| s.items.last().is_some_and(|i| i.body["text"] == "You said more"));
        c.status(id, Status::Idle);
        assert_eq!(c.draft(), "");

        c.write("hang");
        c.click("send");
        c.until("partial text", |s| s.items.last().is_some_and(|i| i.body["text"] == "partial"));
        c.write("later");
        c.press("enter");
        assert_eq!((c.draft(), c.sees("send")), ("later".into(), false), "it's busy");
        c.click("stop");
        c.status(id, Status::Idle);

        // Every CLI hands over to the next one.
        let (to, name) = [("two", "two"), ("antigravity/one", "One"), ("opus", "Opus 9")][n];
        c.press(if cfg!(target_os = "macos") { "cmd-a" } else { "ctrl-a" });
        c.write(&format!("@{to} look again"));
        assert_eq!(c.label("route"), format!("Opens a linked thread with {name}"));
        c.press("enter");
        c.until("handed over", |s| s.items.last().is_some_and(|i| i.kind == "handoff"));
        c.until("a linked thread", |s| s.threads.iter().any(|t| t.thread.parent == Some(id)));
        c.until("sent", |s| s.drafts.get(&Some(id)).is_none_or(|d| d.is_empty()));
    }
}

#[gpui_kit::test]
fn linked_threads_can_be_hidden_under_their_parent(cx: &mut TestAppContext) {
    let dir = folder();
    let mut c = launch(dir.clone(), cx);
    c.models();
    let parent = c.create("one");
    c.status(parent, Status::Idle);
    assert!(!c.sees("linked"), "there's nothing to hide");
    c.show(parent);
    c.write("@two edit");
    c.press("enter");
    c.until("a linked thread", |s| s.threads.iter().any(|t| t.thread.parent == Some(parent)));
    let child = c.state.read_with(c.cx, |s, _| s.threads.iter().find(|t| t.thread.parent == Some(parent)).unwrap().thread.id);
    let listed = |c: &mut Casper, id: i64| c.with(|w, _| w.try_find(("thread", id as u64)).is_some());
    assert!(listed(&mut c, parent) && !listed(&mut c, child), "they're hidden at first");

    assert_eq!(c.label("linked"), "Show 1 linked thread");
    c.click("linked");
    assert!(listed(&mut c, parent) && listed(&mut c, child));
    assert_eq!(c.label("linked"), "Hide 1 linked thread");
    assert_eq!(c.state.read_with(c.cx, |s, _| s.current), Some(parent), "showing them opens nothing");
    let again = c.cx.update(|cx| State::open(&dir, fake(), cx).unwrap());
    assert_eq!(c.cx.update(|cx| again.read(cx).prefs.expanded.clone()), [parent]);

    // Opening one from a card in the chat lists it again.
    c.click("linked");
    assert!(!listed(&mut c, child));
    c.show(child);
    assert!(listed(&mut c, child));

    // It has the model that was mentioned. The next new thread doesn't start with that one.
    c.status(child, Status::Idle);
    c.command("n");
    assert!(c.sees("logo"));
    c.write("hello");
    c.press("enter");
    c.until("a new thread", |s| s.thread().is_some_and(|t| t.thread.parent.is_none() && t.thread.id != parent));
    assert_eq!(c.state.read_with(c.cx, |s, _| s.thread().unwrap().thread.model.clone()), "claude-opus-9");

    c.state.update(c.cx, |s, cx| s.delete(parent, cx));
    c.until("deleted", |s| s.threads.len() == 2);
    assert!(listed(&mut c, child), "it stands on its own now");
    assert!(c.state.read_with(c.cx, |s, _| s.prefs.expanded.is_empty()));
}

#[gpui_kit::test]
fn the_folder_picker_is_reachable_at_minimum_width(cx: &mut TestAppContext) {
    let mut c = launch(folder(), cx);
    c.cx.simulate_window_resize(c.window, size(px(720.), px(480.)));
    c.with(|w, _| {
        let folder = w.find("folder").bounds();
        assert!(folder.size.width >= px(36.), "{folder:?}");
        assert!(folder.right() <= w.find("send").bounds().left());
    });
    c.click("folder");
    c.appears("folder-picker");
}

#[gpui_kit::test]
fn the_first_thread_starts_from_an_empty_window(cx: &mut TestAppContext) {
    let mut c = launch(folder(), cx);
    assert!(c.sees("message") && !c.sees("transcript"));
    c.write("hello");
    c.press("enter");
    assert!(c.label("error").starts_with("No model"), "the CLIs haven't answered yet");
    c.models();
    c.press("enter");
    assert!(c.label("error").starts_with("Choose the folder"));
    c.click("browse");
    c.cx.simulate_path_prompt_response(|_| None);
    c.cx.run_until_parked();
    assert!(c.sees("folder-picker"), "cancelling the dialog changes nothing");
    let dir = c.dir.clone();
    c.click("browse");
    c.cx.simulate_path_prompt_response(|_| Some(vec![dir]));
    c.until("picked", |s| s.folder.is_some());
    assert!(!c.sees("error") && !c.sees("folder-picker"));
    assert_eq!((c.draft(), c.order().len()), ("hello".into(), 0));

    // A model named here gets a job, and the answer comes back here.
    c.write(" @two");
    c.press("enter");
    c.until("open, with the message", |s| s.items.iter().any(|i| i.body["text"] == "hello @two"));
    assert!(c.sees("transcript"));
    c.until("the answer", |s| {
        let last = s.items.last().and_then(|i| i.body["text"].as_str());
        last.is_some_and(|t| t.starts_with("Results: hello")) && s.items.iter().any(|i| i.kind == "handoff" && i.body["asked"] == true)
    });

    // The next one starts in the same folder, and the keyboard is back in the message.
    c.command(",");
    c.command("n");
    c.write("again");
    assert_eq!(c.draft(), "again");
    c.state.update(c.cx, |s, _| s.folder = None);
    c.press("enter");
    c.until("a second one", |s| s.items.iter().any(|i| i.body["text"] == "You said again"));
}

/// Signs in on the page that opens, once it isn't `last` any more. Returns it.
fn sign_in(c: &mut Casper, last: Option<String>) -> Option<String> {
    c.until("the browser", |s| s.setups.values().any(|s| matches!(s, Setup::Browser(_))));
    let page = c.cx.opened_url();
    assert_ne!(page, last);
    let back = page.as_ref().unwrap().split_once("localhost%3A").unwrap().1;
    let port: u16 = back.split_once('%').unwrap().0.parse().unwrap();
    let mut browser = TcpStream::connect(("localhost", port)).unwrap();
    browser.write_all(b"GET /callback?code=good HTTP/1.0\r\n\r\n").unwrap();
    let _ = browser.read_to_string(&mut String::new());
    page
}

#[gpui_kit::test]
fn a_new_machine_is_set_up_and_a_signed_out_cli_is_signed_in(cx: &mut TestAppContext) {
    let mut c = launch(folder(), cx);
    c.models();
    let out = std::env::temp_dir().join("casper-remote-home/signed-out-mini.app.test");
    std::fs::create_dir_all(out.parent().unwrap()).unwrap();
    std::fs::write(&out, "").unwrap();
    c.state.update(c.cx, |s, cx| s.show_settings(Some(Page::Machines), cx));
    c.click("add-machine");
    c.write("mini");
    c.click("host");
    c.write("mini.app.test");
    c.press("enter");
    let claude = |s: &State, name: &str| {
        let m = s.prefs.machines.iter().find(|m| m.machine.name == name);
        m.and_then(|m| m.providers.iter().find(|p| p.id == Provider::Claude)).map(|p| p.problem.is_none())
    };
    // Its row says what's signed out, and nothing starts by itself. A cancelled sign-in can be started again.
    c.until("checked", |s| claude(s, "mini") == Some(false));
    assert!(c.state.read_with(c.cx, |s, _| s.setups.is_empty()));
    c.click("set-up-claude");
    c.until("the browser", |s| s.setups.values().any(|s| matches!(s, Setup::Browser(_))));
    let page = c.cx.opened_url();
    c.click("set-up-claude");
    c.until("cancelled", |s| s.setups.is_empty());
    c.click("set-up-claude");
    let page = sign_in(&mut c, page);
    c.until("signed in", |s| s.setups.is_empty() && claude(s, "mini") == Some(true));
    assert!(!c.sees("set-up-claude"));

    // A login that ran out shows in the thread, and that's where it's renewed.
    let id = c.create("fail");
    c.show(id);
    c.until("the problem", |s| s.items.last().is_some_and(|i| i.body["text"] == "Claude Code isn't signed in."));
    c.click("set-up-claude");
    sign_in(&mut c, page);
    c.until("signed in", |s| s.items.last().is_some_and(|i| i.body["text"] == "Signed in. Send your message again."));
    assert!(!c.sees("set-up-claude"));
}

#[gpui_kit::test]
fn a_machine_is_added_and_gets_a_thread(cx: &mut TestAppContext) {
    let mut c = launch(folder(), cx);
    c.models();
    c.state.update(c.cx, |s, cx| s.show_settings(Some(Page::Machines), cx));
    let add = |c: &mut Casper, name: &str, host: &str| {
        c.click("add-machine");
        c.write(name); // the keyboard is in the first field
        c.click("host");
        c.write(host);
    };
    add(&mut c, "homelab", "100.1.2.3");
    c.click("port");
    c.write("99999");
    c.press("enter");
    assert!(c.label("form-error").starts_with("Port must be"));
    c.press("backspace");
    c.click("save-machine");
    let find = |s: &State, name: &str| s.prefs.machines.iter().find(|m| m.machine.name == name).cloned();
    c.until("online", |s| find(s, "homelab").is_some_and(|m| m.online && m.providers.len() == 3));
    assert!(!c.sees("form-error") && !c.sees("save-machine"), "the dialog is gone");
    let added = c.state.read_with(c.cx, |s, _| find(s, "homelab")).unwrap().machine;
    assert_eq!((added.host.as_str(), added.port), ("100.1.2.3", Some(9999)));

    add(&mut c, "homelab", "100.1.2.4");
    c.press("enter");
    c.appears("form-error");
    assert!(c.label("form-error").contains("already exists"));
    c.press("escape");
    c.vanishes("host"); // The outgoing dialog stays mounted during its exit transition.
    add(&mut c, "asleep", "offline.example");
    c.press("enter");
    c.until("why it's offline", |s| find(s, "asleep").is_some_and(|m| !m.online && m.error.is_some()));

    // The menu opens on this machine. The next one is the new one, and the one after it can't be picked.
    c.command("n");
    c.click("machine-picker");
    c.press("down");
    c.press("enter");
    c.until("picked", |s| s.here() == Some(added.id));
    c.click("folder");
    let dir = c.dir.canonicalize().unwrap().to_str().unwrap().to_string();
    c.write(&format!("{dir}/nope"));
    c.press("enter");
    c.appears("folder-problem");
    assert!(c.label("folder-problem").contains("on homelab"));
    assert!(c.state.read_with(c.cx, |s, _| s.folder.is_none()));
    (0.."/nope".len()).for_each(|_| c.press("backspace"));
    c.press("enter");
    c.until("the folder is picked", |s| s.folder.as_ref() == Some(&dir));
    assert!(!c.sees("folder-picker"));
    c.write("hello");
    c.press("enter");
    c.until("the reply", |s| s.items.last().is_some_and(|i| i.body["text"] == "You said hello"));
    assert_eq!(c.state.read_with(c.cx, |s, _| s.thread().unwrap().thread.machine_id), added.id);

    // Removing it takes two clicks, and forgets that it's the default.
    c.state.update(c.cx, |s, cx| {
        s.set(|p| p.default_machine = Some(added.id), cx);
        s.set(|p| p.machines.retain(|m| m.machine.name != "asleep"), cx);
        s.show_settings(Some(Page::Machines), cx);
    });
    c.click("remove");
    c.click("cancel");
    assert!(c.state.read_with(c.cx, |s, _| find(s, "homelab")).is_some());
    c.click("remove");
    c.click("ok");
    c.until("removed", |s| find(s, "homelab").is_none() && s.prefs.default_machine.is_none());
}

#[gpui_kit::test]
fn settings_change_what_new_threads_start_with(cx: &mut TestAppContext) {
    let dir = folder();
    let mut c = launch(dir.clone(), cx);
    c.models();
    let id = c.create("one");
    c.status(id, Status::Idle);
    c.command(",");
    c.click("Appearance");
    c.click("Dark");
    c.click("16");
    c.click("16"); // it stays on
    c.click("Comfortable");
    c.click("General");
    assert!(c.sees("machine-picker"));
    c.state.update(c.cx, |s, cx| s.set(|p| p.start = Some((Provider::OpenCode, "x/two".into())), cx));
    c.command("n");
    c.write("on @one ");
    let handles = |c: &mut Casper| c.state.read_with(c.cx, |s, _| crate::mentions::choices(&s.prefs, None).len());
    assert_eq!(handles(&mut c), 6);
    c.state.update(c.cx, |s, cx| s.show_settings(Some(Page::Providers), cx));
    c.click("antigravity");
    assert_eq!(handles(&mut c), 4, "a CLI that's off offers nothing");
    c.click("antigravity");
    assert_eq!(handles(&mut c), 6);
    // Another file for a CLI, which has to be a program.
    let own = dir.join("my-opencode");
    let fake_cli = Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/tests/bin/opencode");
    std::os::unix::fs::symlink(fake_cli.canonicalize().unwrap(), &own).unwrap();
    let programs = |c: &Casper| c.state.read_with(c.cx, |s, _| s.prefs.programs.clone());
    let all = if cfg!(target_os = "macos") { "cmd-a" } else { "ctrl-a" };
    c.click("path-opencode");
    for (path, wrong) in [("opencode", "Enter a full path"), ("/no/opencode", "There's no file")] {
        c.press(all);
        c.write(path);
        c.click("save-program");
        assert!(c.label("settings-problem").starts_with(wrong), "{}", c.label("settings-problem"));
    }
    c.press(all);
    c.write(dir.join("a.txt").to_str().unwrap());
    c.press("enter");
    assert!(c.label("settings-problem").ends_with("can be run.") && programs(&c).is_empty());
    c.press(all);
    c.write(own.to_str().unwrap());
    c.press("enter");
    assert_eq!(programs(&c), [(Provider::OpenCode, own.clone())]);
    let path = |s: &State| {
        let found = s.local().unwrap().providers.iter().find(|p| p.id == Provider::OpenCode);
        found.unwrap().path.clone()
    };
    c.until("it's used", |s| path(s).as_ref() == Some(&own));
    c.click("path-opencode");
    c.click("find-program");
    c.until("it's found again", |s| path(s).is_some_and(|p| p != own) && s.prefs.programs.is_empty());

    // An integration shows its fields when asked to, or when it can't be switched on without them.
    // These ids, so no real password in the Keychain is ever touched.
    let store = Store::open(&dir.join(DB)).unwrap();
    store.save_integration("email:98", false, "imap.a.b", "me@a.b").unwrap();
    store.save_integration("email:99", false, "imap.c.d", "work@c.d").unwrap();
    c.click("Integrations");
    c.appears("fields-immich");
    assert!(!c.sees("test"));
    c.click("fields-immich");
    assert!(c.sees("test"));
    c.click("fields-immich");
    c.click("enabled-immich");
    assert_eq!(c.label("said"), "This is missing: address.");
    c.click("fields-immich");
    c.click("enabled-brave");
    assert_eq!(c.label("said"), "This is missing: API key.");
    c.click("fields-brave");
    c.click("fields-swiggy");
    assert!(c.sees("sign-in") && !c.sees("save"));
    // One of several emails goes once that's confirmed, and the last one stays.
    c.click("fields-swiggy");
    c.click("fields-email:99");
    c.click("remove");
    c.click("cancel");
    assert!(c.sees("fields-email:99") && store.integrations().unwrap().iter().any(|i| i.id == "email:99"));
    c.click("remove");
    c.click("ok");
    c.vanishes("fields-email:99");
    c.click("fields-email:98");
    assert!(c.sees("save") && !c.sees("remove") && !c.sees("add-another"));
    assert!(store.integrations().unwrap().iter().all(|i| i.id != "email:99"));
    c.click("Providers");
    c.click("claude");

    let again = c.cx.update(|cx| State::open(&dir, fake(), cx).unwrap());
    c.cx.update(|cx| {
        let p = &again.read(cx).prefs;
        assert!(p.theme == Theme::Dark && p.density == Density::Comfortable && p.size == 16);
        assert_eq!(p.start, Some((Provider::OpenCode, "x/two".into())));
        assert_eq!(p.off, [Provider::Claude]);
    });

    // It starts with the default, not with the last one used.
    c.command("n");
    c.press("enter");
    c.until("a thread", |s| s.thread().is_some_and(|t| t.thread.model == "x/two"));
}

/// A server that says "hi" to everyone. Like Node's, it's only on one of the two addresses `localhost` has.
fn server() -> u16 {
    let listener = TcpListener::bind("[::1]:0").or_else(|_| TcpListener::bind("127.0.0.1:0")).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || listener.incoming().for_each(|c| drop(c.unwrap().write_all(b"hi"))));
    port
}

#[gpui_kit::test]
fn a_dev_server_opens_the_preview(cx: &mut TestAppContext) {
    let mut c = launch(folder(), cx);
    c.models();
    let connected = |c: &mut Casper, what: &str| {
        for _ in 0..300 {
            c.cx.executor().advance_clock(Duration::from_millis(25));
            if c.sees("connected") && c.label("connected") == "Connected" {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("never connected: {what}");
    };
    let id = c.create("hello");
    c.show(id);
    c.status(id, Status::Idle);
    assert!(!c.sees("preview"));
    let (one, two) = (server(), server());
    c.click("message");
    c.write(&format!("it's on http://localhost:{one}/a"));
    c.press("enter");
    connected(&mut c, "the server it mentioned");

    // Settings covers it, and it's still there afterwards.
    c.command(",");
    assert!(!c.sees("preview"));
    c.command(",");
    assert_eq!(c.label("connected"), "Connected");

    // Closing it isn't undone by the next message, and opening it goes back to the last server.
    c.click("close-preview");
    c.status(id, Status::Idle);
    c.click("message");
    c.write(&format!("now on http://localhost:{two}"));
    c.press("enter");
    let reply = format!("You said now on http://localhost:{two}");
    c.until("the reply", |s| s.items.iter().any(|i| !i.open && i.body["text"] == reply));
    assert!(!c.sees("preview"));
    c.click("toggle-preview");
    connected(&mut c, "the last server");

    // The shortcut selects the address, so typing replaces it.
    c.command("l");
    c.write("example.com");
    c.press("enter");
    assert!(c.label("preview-error").contains("not on example.com"));
    c.command("l");
    c.write(&one.to_string());
    c.press("enter");
    assert!(!c.sees("preview-error"));
    connected(&mut c, "the port that was typed");

    // A server that isn't up yet can be tried again without typing it again.
    let late = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    c.command("l");
    c.write(&late.to_string());
    c.press("enter");
    for _ in 0..300 {
        if c.sees("preview-error") {
            break;
        }
        c.cx.executor().advance_clock(Duration::from_millis(25));
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(c.label("preview-error").contains(&late.to_string()));
    let listener = TcpListener::bind(("127.0.0.1", late)).unwrap();
    std::thread::spawn(move || listener.incoming().for_each(|c| drop(c.unwrap().write_all(b"hi"))));
    c.click("reload");
    assert!(!c.sees("preview-error"));
    connected(&mut c, "the server that came up late");

    // Its edge can be dragged, and the width is kept.
    let width = |c: &mut Casper| c.state.read_with(c.cx, |s, _| s.prefs.preview_width);
    assert_eq!(width(&mut c), 432.);
    c.with(|w, cx| w.click("preview-edge", cx));
    c.with(|w, cx| w.drag(point(px(767.), px(400.)), point(px(700.), px(400.)), cx));
    assert_eq!(width(&mut c), 500.);

    for (width, height, scale) in [(720., 480., 1.), (960., 600., 1.5), (1440., 900., 2.)] {
        c.cx.simulate_window_resize(c.window, size(px(width), px(height)));
        c.cx.simulate_window_scale_factor_change(c.window, scale);
        c.with(|w, _| {
            let pane = w.find("preview").bounds();
            assert_eq!(pane.right(), px(width));
            assert_eq!(pane.size.height, px(height));
            assert!(w.find("close-preview").bounds().right() <= pane.right());
        });
    }

    // An old thread that mentions a server doesn't open anything.
    c.click("close-preview");
    c.command("n");
    c.show(id);
    c.until("loaded", |s| !s.items.is_empty());
    assert!(!c.sees("preview"));
}

#[gpui_kit::test]
fn a_server_on_another_machine_is_reached_through_ssh(cx: &mut TestAppContext) {
    let c = launch(folder(), cx);
    let (core, port) = (c.state.read_with(c.cx, |s, _| s.core()), server());
    let added = core.add_machine("homelab", "100.1.2.3", "", None, "").unwrap().id;
    let get = |machine, port| {
        let open = c.state.read_with(c.cx, |s, _| s.preview(machine, (port, "/x".into())));
        let target = tokio().block_on(open)?;
        let mut said = String::new();
        let host = target.url.strip_prefix("http://").unwrap().split('/').next().unwrap();
        TcpStream::connect(host).unwrap().read_to_string(&mut said).unwrap();
        Ok((target.forwarded, target.display, said))
    };
    assert_eq!(get(added, port), Ok((true, format!("homelab:{port}/x"), "hi".into())));
    let here = core.machines().unwrap().into_iter().find(|m| m.is_local).unwrap();
    assert_eq!(get(here.id, port), Ok((false, format!("{}:{port}/x", here.name), "hi".into())));
    let free = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let stalled = core.add_machine("stalled", "stalled.example", "", None, "").unwrap().id;
    let error = tokio().block_on(core.open_preview(Some(stalled), port, "")).unwrap_err();
    assert!(error.contains("timed out"), "{error}");
    let nothing: Result<_, String> = get(here.id, free);
    assert!(nothing.unwrap_err().starts_with("Nothing is listening"));
}

#[gpui_kit::test]
fn a_failed_send_keeps_the_draft(cx: &mut TestAppContext) {
    let mut c = launch(folder(), cx);
    c.dir = c.dir.join("site");
    std::fs::create_dir(&c.dir).unwrap();
    let id = c.create("one");
    c.status(id, Status::Idle);
    c.models();
    c.show(id);
    std::fs::rename(&c.dir, c.dir.with_extension("gone")).unwrap();
    c.write("@two look");
    c.press("enter");
    for _ in 0..200 {
        if c.sees("error") {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
        c.cx.run_until_parked();
    }
    assert!(c.sees("error"), "{:?} {:?}", c.draft(), c.items());
    assert_eq!(c.draft(), "@two look");
    std::fs::rename(c.dir.with_extension("gone"), &c.dir).unwrap();
    c.press("enter");
    c.until("handed over", |s| s.items.last().is_some_and(|i| i.kind == "handoff"));
}

#[gpui_kit::test]
fn a_broken_database_is_explained(cx: &mut TestAppContext) {
    let dir = folder();
    std::fs::write(dir.join(DB), "not a database, but long enough to look like one".repeat(9)).unwrap();
    assert!(cx.update(|cx| State::open(&dir, fake(), cx).err()).is_some());
}

#[test]
fn folders_are_shortened() {
    assert_eq!(short("/Users/me/code/site"), "~/code/site");
    assert_eq!(short("/home/me"), "~");
    assert_eq!(short("/tmp/site"), "/tmp/site");
    assert_eq!((base("/tmp/site/"), base("/")), ("site", "/"));
}
