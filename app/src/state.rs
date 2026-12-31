//! What the UI knows, and its calls to the core.
//!
//! Every call runs on Tokio: some of the core's plain functions spawn tasks, and others block.
use crate::mentions::Choice;
use crate::prefs::Prefs;
use casper_core::agent::Provider;
use casper_core::machines::MachineStatus;
use casper_core::store::{Item, Store};
use casper_core::threads::{Manager, Status, Summary, Target, Update};
use gpui_kit::{App, AppContext, Context, Entity, EventEmitter, Task};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::runtime::Runtime;
use tokio::sync::mpsc;

/// Development gets its own database, so it can't disturb the installed app's threads.
pub const DB: &str = if cfg!(debug_assertions) { "casper-dev.db" } else { "casper.db" };
const IDLE: Duration = Duration::from_secs(15 * 60);

pub fn tokio() -> &'static Runtime {
    static RUNTIME: OnceLock<Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| Runtime::new().expect("Tokio couldn't start"))
}

fn report<T>(result: Result<T, String>) {
    if let Err(e) = result {
        eprintln!("casper: {e}");
    }
}

/// The pages of Settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Page {
    Appearance,
    General,
    Machines,
    Providers,
    Integrations,
    About,
}

impl Page {
    pub const ALL: [Self; 6] =
        [Self::Appearance, Self::General, Self::Machines, Self::Providers, Self::Integrations, Self::About];
}

/// What happened to `items`. Several changes can be in there by the time the first of them is heard of.
pub enum Change {
    /// They're another thread's, or were just loaded.
    All,
    /// There's one more at the end.
    New,
    /// This one is different.
    Item(usize),
}

type Updates = mpsc::UnboundedSender<Update>;

pub struct State {
    core: Arc<Manager>,
    file: PathBuf,
    /// Threads to open. One task opens them in turn, so that the last one asked for stays open.
    wanted: mpsc::UnboundedSender<(i64, Updates)>,
    /// Reads the open thread's updates. Replacing it drops the ones still on their way.
    updates: Option<Task<()>>,
    pub prefs: Prefs,
    pub threads: Vec<Summary>,
    /// The open thread, or `None` on New Thread.
    pub current: Option<i64>,
    /// The open page of Settings, if any.
    pub settings: Option<Page>,
    /// What's in the open thread.
    pub items: Vec<Item>,
    /// Unsent text, by thread. `None` is New Thread's.
    pub drafts: HashMap<Option<i64>, String>,
    /// The model chosen for the next new thread, if any.
    pub model: Option<(Provider, String)>,
    /// The folder chosen for it.
    pub folder: Option<String>,
}

impl EventEmitter<Change> for State {}

impl State {
    /// `path` is where to look for the CLIs. Without it, that's the login shell's `PATH`.
    pub fn open(dir: &Path, path: Option<String>, cx: &mut App) -> Result<Entity<Self>, String> {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let db = dir.join(DB);
        // The core holds its lock during this callback, so all it may do is pass the news on.
        let (tell, mut news) = mpsc::unbounded_channel();
        let store = Store::open(&db).map_err(|e| e.to_string())?;
        let core = Manager::new(store, path, Box::new(move |s| drop(tell.send(s))));
        let threads = core.threads()?;
        let file = db.with_extension("json");
        let mut prefs = Prefs::load(&file);
        if prefs.machines.is_empty() {
            prefs.machines = core.machines()?.into_iter().map(not_asked_yet).collect();
        }
        let (wanted, mut asked) = mpsc::unbounded_channel::<(i64, Updates)>();
        let opener = core.clone();
        tokio().spawn(async move {
            while let Some((id, tell)) = asked.recv().await {
                report(opener.open(id, Box::new(move |u| drop(tell.send(u)))));
            }
        });
        Ok(cx.new(|cx| {
            cx.spawn(async move |this, cx| {
                while let Some(s) = news.recv().await {
                    if this.update(cx, |this: &mut Self, cx| this.put(s, cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
            Self {
                core,
                file,
                wanted,
                updates: None,
                prefs,
                threads,
                current: None,
                settings: None,
                items: vec![],
                drafts: HashMap::new(),
                model: None,
                folder: None,
            }
        }))
    }

    /// Starts the MCP server, ends idle agents from time to time, and asks the machines how they are.
    pub fn start(&self, cx: &mut Context<Self>) {
        let core = self.core.clone();
        tokio().spawn(async move {
            report(core.start_mcp().await);
            loop {
                tokio::time::sleep(Duration::from_secs(60)).await;
                core.reap(IDLE);
            }
        });
        let machines = self.call(|core| async move { core.probe_machines().await });
        cx.spawn(async move |this, cx| match machines.await {
            Ok(list) => drop(this.update(cx, |this, cx| this.set(|p| p.machines = list, cx))),
            Err(e) => report::<()>(Err(e)),
        })
        .detach();
    }

    /// Ends every agent. It returns once they've been told, as nothing runs after the quit handler.
    pub fn shutdown(&self) {
        let _tokio = tokio().enter();
        self.core.shutdown();
    }

    fn call<T, C, F>(&self, f: C) -> impl Future<Output = Result<T, String>> + use<T, C, F>
    where
        T: Send + 'static,
        C: FnOnce(Arc<Manager>) -> F,
        F: Future<Output = Result<T, String>> + Send + 'static,
    {
        let job = tokio().spawn(f(self.core.clone()));
        async move { job.await.unwrap_or_else(|e| Err(e.to_string())) }
    }

    /// Changes preferences and saves them.
    pub fn set(&mut self, change: impl FnOnce(&mut Prefs), cx: &mut Context<Self>) {
        change(&mut self.prefs);
        report(self.prefs.save(&self.file).map_err(|e| format!("couldn't save the preferences: {e}")));
        cx.notify();
    }

    #[cfg(test)]
    pub fn core(&self) -> Arc<Manager> {
        self.core.clone()
    }

    pub fn thread(&self) -> Option<&Summary> {
        self.threads.iter().find(|t| Some(t.thread.id) == self.current)
    }

    pub fn machine(&self, id: i64) -> Option<&MachineStatus> {
        self.prefs.machines.iter().find(|m| m.machine.id == id)
    }

    /// A thread that's new or starts working goes to the top. Otherwise it stays where it is.
    fn put(&mut self, s: Summary, cx: &mut Context<Self>) {
        match self.threads.iter().position(|t| t.thread.id == s.thread.id) {
            Some(i) if self.threads[i].status != Status::Idle || s.status == Status::Idle => self.threads[i] = s,
            found => {
                if let Some(i) = found {
                    self.threads.remove(i);
                }
                self.threads.insert(0, s);
            }
        }
        cx.notify();
    }

    /// The machine this app runs on.
    pub fn local(&self) -> Option<&MachineStatus> {
        self.prefs.machines.iter().find(|m| m.machine.is_local)
    }

    /// Where a new thread works: the chosen folder, or the one used last on this machine.
    pub fn folder(&self) -> Option<&String> {
        let here = self.local().map(|m| m.machine.id);
        let last = || self.threads.iter().find(|t| Some(t.thread.machine_id) == here).map(|t| &t.thread.folder);
        self.folder.as_ref().or_else(last)
    }

    /// Opens a thread, or New Thread for `None`.
    pub fn show(&mut self, id: Option<i64>, cx: &mut Context<Self>) {
        self.settings = None;
        cx.notify();
        if id == self.current {
            return;
        }
        (self.current, self.updates) = (id, None);
        self.items.clear();
        cx.emit(Change::All);
        let Some(id) = id else { return };
        let (tell, mut news) = mpsc::unbounded_channel();
        let _ = self.wanted.send((id, tell));
        self.updates = Some(cx.spawn(async move |this, cx| {
            // Text comes in many small pieces. Everything that's waiting is drawn at once.
            let mut batch = vec![];
            while news.recv_many(&mut batch, usize::MAX).await > 0 {
                let applied = this.update(cx, |this, cx| {
                    for u in batch.drain(..) {
                        this.apply(u, cx);
                    }
                    cx.notify();
                });
                if applied.is_err() {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(8)).await;
            }
        }));
    }

    fn apply(&mut self, u: Update, cx: &mut Context<Self>) {
        let find = |items: &[Item], id| items.iter().rposition(|i| i.id == id);
        cx.emit(match u {
            Update::Items { items } => {
                self.items = items;
                Change::All
            }
            Update::Item { item } => match find(&self.items, item.id) {
                Some(i) => {
                    self.items[i] = item;
                    Change::Item(i)
                }
                None => {
                    self.items.push(item);
                    Change::New
                }
            },
            Update::Text { id, delta } => {
                let Some(i) = find(&self.items, id) else { return };
                let Value::String(text) = &mut self.items[i].body["text"] else { return };
                text.push_str(&delta);
                Change::Item(i)
            }
        });
    }

    /// The open thread's unanswered permission requests, oldest first.
    pub fn asks(&self) -> impl Iterator<Item = &Item> {
        self.items.iter().filter(|i| i.kind == "permission" && i.open)
    }

    /// Starts a thread on this machine. `then` are the models that take over afterwards, in order.
    pub fn create(
        &self,
        folder: String,
        (provider, model): (Provider, String),
        text: String,
        then: &[Choice],
    ) -> impl Future<Output = Result<Summary, String>> + use<> {
        let then = targets(then);
        self.call(move |core| async move { core.create(&folder, provider, &model, &text, then, None).await })
    }

    /// Opens a thread that was just created, which the core may not have announced yet.
    pub fn created(&mut self, s: Summary, cx: &mut Context<Self>) {
        let id = s.thread.id;
        if !self.threads.iter().any(|t| t.thread.id == id) {
            self.put(s, cx); // a newer one may be there already
        }
        self.show(Some(id), cx);
    }

    /// `then` are the models that take over afterwards, in order.
    pub fn send(&self, id: i64, text: String, then: &[Choice]) -> impl Future<Output = Result<(), String>> + use<> {
        let then = targets(then);
        self.call(move |core| async move { core.send(id, &text, then).await })
    }

    /// Opens a linked thread with the first model. Each of the others takes over when the one before is done.
    pub fn hand_over(&self, id: i64, to: &[Choice], text: String) -> impl Future<Output = Result<(), String>> + use<> {
        let to = targets(to);
        self.call(move |core| async move { core.hand_over(id, to, &text).await.map(drop) })
    }

    pub fn answer(&self, id: i64, item: i64, allow: bool) -> impl Future<Output = Result<(), String>> + use<> {
        self.call(move |core| async move { core.answer(id, item, allow) })
    }

    pub fn stop(&self, id: i64) {
        let core = self.core.clone();
        tokio().spawn(async move { core.stop(id) });
    }

    pub fn set_model(&self, id: i64, model: String) -> impl Future<Output = Result<(), String>> + use<> {
        self.call(move |core| async move { core.set_model(id, &model) })
    }

    pub fn show_settings(&mut self, page: Option<Page>, cx: &mut Context<Self>) {
        self.settings = page;
        cx.notify();
    }

    /// The core announces the new title, so there's nothing to update here.
    pub fn rename(&self, id: i64, title: String) {
        let core = self.core.clone();
        tokio().spawn(async move { report(core.rename_thread(id, &title)) });
    }

    pub fn delete(&self, id: i64, cx: &mut Context<Self>) {
        let deleted = self.call(move |core| async move { core.delete_thread(id) });
        cx.spawn(async move |this, cx| match deleted.await {
            Ok(()) => drop(this.update(cx, |this, cx| {
                this.threads.retain(|t| t.thread.id != id);
                this.drafts.remove(&Some(id));
                if this.current == Some(id) {
                    this.show(None, cx);
                }
                cx.notify();
            })),
            e => report(e),
        })
        .detach();
    }
}

fn targets(to: &[Choice]) -> Vec<Target> {
    let target = |c: &Choice| Target {
        provider: c.provider,
        model: c.model.clone(),
        handle: c.handle.clone(),
        machine_id: c.on.as_ref().map(|m| m.0),
    };
    to.iter().map(target).collect()
}

fn not_asked_yet(machine: casper_core::store::Machine) -> MachineStatus {
    MachineStatus {
        online: machine.is_local,
        machine,
        cpu: None,
        ram: None,
        active_agents: 0,
        providers: vec![],
        error: None,
    }
}

/// `/Users/me/code/site` as `~/code/site`.
pub fn short(path: &str) -> String {
    match path.strip_prefix("/Users/").or(path.strip_prefix("/home/")) {
        Some(rest) => format!("~{}", rest.find('/').map_or("", |i| &rest[i..])),
        None => path.into(),
    }
}

pub fn base(path: &str) -> &str {
    path.rsplit('/').find(|p| !p.is_empty()).unwrap_or(path)
}
