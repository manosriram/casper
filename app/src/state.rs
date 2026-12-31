//! What the UI knows, and its calls to the core.
//!
//! Every call runs on Tokio: some of the core's plain functions spawn tasks, and others block.
use crate::prefs::Prefs;
use casper_core::machines::MachineStatus;
use casper_core::store::Store;
use casper_core::threads::{Manager, Status, Summary};
use gpui_kit::{App, AppContext, Context, Entity};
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

pub struct State {
    core: Arc<Manager>,
    file: PathBuf,
    pub prefs: Prefs,
    pub threads: Vec<Summary>,
    /// The open thread, or `None` on New Thread.
    pub current: Option<i64>,
    /// The open page of Settings, if any.
    pub settings: Option<Page>,
}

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
        Ok(cx.new(|cx| {
            cx.spawn(async move |this, cx| {
                while let Some(s) = news.recv().await {
                    if this.update(cx, |this: &mut Self, cx| this.put(s, cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
            Self { core, file, prefs, threads, current: None, settings: None }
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

    /// Opens a thread, or New Thread for `None`.
    pub fn show(&mut self, id: Option<i64>, cx: &mut Context<Self>) {
        (self.current, self.settings) = (id, None);
        cx.notify();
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
                if this.current == Some(id) {
                    this.current = None;
                }
                cx.notify();
            })),
            e => report(e),
        })
        .detach();
    }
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
