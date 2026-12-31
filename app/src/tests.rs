//! The window on the real core, with the core's fake CLIs. Run inside Claude Code, these need `env -u CLAUDECODE`.
use crate::state::{DB, State, base, short, tokio};
use crate::{menus, shortcuts, ui::Shell};
use casper_core::agent::Provider;
use casper_core::threads::Status;
use gpui_kit::base::Root;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, App, AppContext, Entity, TestAppContext, Window, px, size};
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

    fn until(&mut self, what: &str, done: impl Fn(&State) -> bool) {
        for _ in 0..600 {
            self.cx.run_until_parked();
            if self.state.read_with(self.cx, |s, _| done(s)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("never happened: {what}");
    }

    fn create(&mut self, text: &'static str) -> i64 {
        let (core, dir) = (self.state.read_with(self.cx, |s, _| s.core()), self.dir.clone());
        let new = async move { core.create(dir.to_str().unwrap(), Provider::Claude, "opus", text, vec![], None).await };
        tokio().block_on(new).unwrap().thread.id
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
    c.with(|w, cx| w.hover(row(second), cx)); // changed my mind
    c.with(|w, cx| w.hover(row(first), cx));
    c.click("delete");
    assert_eq!(c.order().len(), 2, "one click only asks");
    c.click("delete");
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
    c.command("w");
    assert!(c.cx.windows().is_empty());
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
