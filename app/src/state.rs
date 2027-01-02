//! What the UI knows, and its calls to the core.
//!
//! Every call runs on Tokio: some of the core's plain functions spawn tasks, and others block.
use crate::mentions::Choice;
use crate::prefs::Prefs;
use casper_core::agent::{Provider, program};
use casper_core::machines::MachineStatus;
use casper_core::mcp::IntegrationInfo;
use casper_core::phone::Server;
use casper_core::preview::PreviewTarget;
use casper_core::store::{Item, Machine, Store};
use casper_core::threads::{Manager, Status, Summary, Target, Update};
use gpui_kit::{App, AppContext, Context, Entity, EventEmitter, Task};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::runtime::Runtime;
use tokio::sync::{mpsc, oneshot};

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
    General,
    Appearance,
    Machines,
    Providers,
    Integrations,
    About,
}

impl Page {
    pub const ALL: [Self; 6] =
        [Self::General, Self::Appearance, Self::Machines, Self::Providers, Self::Integrations, Self::About];
}

/// What happened to `items`. Several changes can be in there by the time the first of them is heard of.
#[derive(Clone, Copy)]
pub enum Change {
    /// They're another thread's, or were just loaded.
    All,
    /// There's one more at the end.
    New,
    /// This one is different.
    Item(usize),
}

type Updates = mpsc::UnboundedSender<Update>;

/// How far getting a CLI ready on a machine is.
pub enum Setup {
    Working,
    /// Waits for a sign-in with the browser, until this is dropped.
    Browser(#[allow(dead_code)] oneshot::Sender<()>),
    Failed(String),
}

impl Setup {
    /// What the user has to do in the browser, while it waits for that.
    pub fn waiting(&self, cli: Provider) -> Option<String> {
        matches!(self, Self::Browser(_)).then(|| format!("Sign in to {} with your browser.", cli.name()))
    }
}

pub struct State {
    /// Stop listening for summaries when the window state is released.
    _summaries: Task<()>,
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
    /// The server the phone talks to while it's on, or why it couldn't start.
    pub phone: Option<Result<Server, String>>,
    /// The machine chosen for it.
    pub machine: Option<i64>,
    /// The folder chosen for it.
    pub folder: Option<String>,
    /// How many times the machines are being asked how they are.
    pub checking: usize,
    /// The CLIs that are being set up, or couldn't be.
    pub setups: HashMap<(i64, Provider), Setup>,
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
        let file = db.with_extension("json");
        let mut prefs = Prefs::load(&file);
        core.set_auto(prefs.auto_mode);
        core.set_effort(prefs.effort.clone());
        let threads = core.threads()?;
        prefs.programs.iter().for_each(|(cli, file)| cli.choose(Some(file.clone())));
        if prefs.machines.is_empty() {
            prefs.machines = core.machines()?.into_iter().map(not_asked_yet).collect();
        }
        let (wanted, mut asked) = mpsc::unbounded_channel::<(i64, Updates)>();
        let opener = Arc::downgrade(&core);
        tokio().spawn(async move {
            while let Some((id, tell)) = asked.recv().await {
                if tell.is_closed() {
                    continue;
                }
                let Some(opener) = opener.upgrade() else { break };
                report(opener.open(id, Box::new(move |u| drop(tell.send(u)))));
            }
        });
        Ok(cx.new(|cx| {
            let summaries = cx.spawn(async move |this, cx| {
                while let Some(s) = news.recv().await {
                    if this.update(cx, |this: &mut Self, cx| this.put(s, cx)).is_err() {
                        break;
                    }
                }
            });
            Self {
                _summaries: summaries,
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
                phone: None,
                machine: None,
                folder: None,
                checking: 0,
                setups: HashMap::new(),
            }
        }))
    }

    /// Starts the MCP server, ends idle and left behind agents from time to time, and asks the machines how they are.
    pub fn start(&mut self, cx: &mut Context<Self>) {
        let core = self.core.clone();
        tokio().spawn(async move {
            report(core.start_mcp().await);
            loop {
                core.sweep().await;
                tokio::time::sleep(Duration::from_secs(60)).await;
                core.reap(IDLE);
            }
        });
        let checked = self.check(None, cx);
        cx.spawn(async move |_, _| report(checked.await)).detach();
        self.serve_phone(cx);
    }

    /// Starts or stops the server the phone talks to, as the preferences say. Dropping it stops it.
    pub fn serve_phone(&mut self, cx: &mut Context<Self>) {
        self.phone = None;
        cx.notify();
        if !self.prefs.phone {
            return;
        }
        let started = self.call(|core| async move { Server::start(core).await });
        cx.spawn(async move |this, cx| {
            let started = started.await;
            this.update(cx, |this, cx| {
                if this.prefs.phone {
                    this.phone = Some(started);
                }
                cx.notify();
            })
        })
        .detach();
    }

    /// A new pairing code. Phones paired with the old one have to pair again.
    pub fn new_phone_code(&mut self, cx: &mut Context<Self>) {
        self.phone = None;
        report(Server::forget());
        self.serve_phone(cx);
    }

    /// Runs `f`, which can change the machines and returns how some of them are, and brings the list up to date.
    fn machines<F>(
        &self,
        f: impl FnOnce(Arc<Manager>) -> F + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), String>>
    where
        F: Future<Output = Result<Vec<MachineStatus>, String>> + Send + 'static,
    {
        let done = self.call(move |core| async move {
            let new = f(core.clone()).await?;
            Ok((core.machines()?, new))
        });
        cx.spawn(async move |this, cx| {
            // Machines can come and go while others are asked, which takes seconds. So the database says which
            // there are.
            let (all, new) = done.await?;
            let change = |p: &mut Prefs| {
                let known: Vec<_> = new.into_iter().chain(p.machines.drain(..)).collect();
                let status = |m: Machine| match known.iter().find(|k| k.machine.id == m.id) {
                    Some(known) => MachineStatus { machine: m, ..known.clone() },
                    None => not_asked_yet(m),
                };
                p.machines = all.into_iter().map(status).collect();
                p.default_machine = p.default_machine.filter(|id| p.machines.iter().any(|m| m.machine.id == *id));
            };
            this.update(cx, |this, cx| this.set(change, cx)).map_err(|e| e.to_string())
        })
    }

    /// Asks a machine how it is and which CLIs it has, or all of them for `None`.
    pub fn check(&mut self, id: Option<i64>, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        self.checking += 1;
        cx.notify();
        let ask = move |core: Arc<Manager>| async move {
            match id {
                Some(id) => core.probe_machine(id).await.map(|m| vec![m]),
                None => core.probe_machines().await,
            }
        };
        let checked = self.machines(ask, cx);
        cx.spawn(async move |this, cx| {
            let checked = checked.await;
            let _ = this.update(cx, |this, cx| {
                this.checking -= 1;
                cx.notify();
            });
            checked
        })
    }

    /// Adds a machine if `m` has no ID yet (0), or changes one. Then asks it how it is and which CLIs it has, without
    /// waiting for that. Its row offers to install or sign in to the ones it needs.
    pub fn save_machine(&self, m: Machine, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        let (tell, saved) = oneshot::channel();
        let save = move |core: Arc<Manager>| async move {
            let m = match m.id {
                0 => core.add_machine(&m.name, &m.host, &m.user, m.port, &m.icon)?,
                id => core.update_machine(id, &m.name, &m.host, &m.user, m.port, &m.icon)?,
            };
            let _ = tell.send(m.id);
            Ok(vec![])
        };
        let done = self.machines(save, cx);
        cx.spawn(async move |this, cx| {
            done.await?;
            let id = saved.await.map_err(|e| e.to_string())?;
            if let Ok(checked) = this.update(cx, |this, cx| this.check(Some(id), cx)) {
                cx.spawn(async move |_| report(checked.await)).detach();
            }
            Ok(())
        })
    }

    pub fn delete_machine(&self, id: i64, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        self.machines(move |core| async move { core.delete_machine(id).map(|()| vec![]) }, cx)
    }

    /// Installs a CLI on a machine and signs it in, whichever it needs. `thread` is where it turned out to be signed out.
    pub fn set_up(&mut self, id: i64, cli: Provider, thread: Option<i64>, cx: &mut Context<Self>) -> Task<()> {
        let at = (id, cli);
        if matches!(self.setups.get(&at), Some(Setup::Working | Setup::Browser(_))) {
            return Task::ready(());
        }
        self.setups.insert(at, Setup::Working);
        cx.notify();
        let (open, page) = oneshot::channel::<String>();
        let (stop, stopped) = oneshot::channel::<()>();
        let set_up = move |core: Arc<Manager>| async move {
            tokio::select! {
                ready = core.set_up(id, cli, thread, open) => ready.map(|m| vec![m]),
                _ = stopped => Ok(vec![]),
            }
        };
        let ready = self.machines(set_up, cx);
        cx.spawn(async move |this, cx| {
            // `stop` has to last as long as the work, also when no page comes.
            let _stop = match page.await {
                Ok(page) => {
                    let _ = this.update(cx, |this, cx| {
                        cx.open_url(&page);
                        this.setups.insert(at, Setup::Browser(stop));
                        cx.notify();
                    });
                    None
                }
                Err(_) => Some(stop),
            };
            let ready = ready.await;
            let _ = this.update(cx, |this, cx| {
                match ready {
                    Ok(()) => this.setups.remove(&at),
                    Err(e) => this.setups.insert(at, Setup::Failed(e)),
                };
                cx.notify();
            });
        })
    }

    /// Stops waiting for the browser.
    pub fn cancel_setup(&mut self, id: i64, cli: Provider, cx: &mut Context<Self>) {
        // It's gone from the list once the CLI has ended too.
        self.setups.insert((id, cli), Setup::Working);
        cx.notify();
    }

    pub fn integrations(&self) -> impl Future<Output = Result<Vec<IntegrationInfo>, String>> + use<> {
        self.call(|core| async move { core.integrations() })
    }

    /// `secret` goes to the Keychain and nowhere else. Without one, the one that's there stays.
    pub fn save_integration(
        &self,
        i: IntegrationInfo,
        secret: Option<String>,
    ) -> impl Future<Output = Result<IntegrationInfo, String>> + use<> {
        self.call(move |core| async move { core.save_integration(&i.id, i.enabled, &i.url, &i.user, secret).await })
    }

    /// Signs in to an integration with the browser, and switches it on.
    pub fn sign_in(&self, id: &'static str, cx: &mut Context<Self>) -> Task<Result<IntegrationInfo, String>> {
        let (open, page) = oneshot::channel::<String>();
        let signed_in = self.call(move |core| async move { core.sign_in(id, open).await });
        cx.spawn(async move |_, cx| {
            // Without a page, the sign-in says why.
            if let Ok(page) = page.await {
                cx.update(|cx| cx.open_url(&page));
            }
            signed_in.await
        })
    }

    pub fn test_integration(&self, id: String) -> impl Future<Output = Result<String, String>> + use<> {
        self.call(move |core| async move { core.test_integration(&id).await })
    }

    pub fn delete_integration(&self, id: String) -> impl Future<Output = Result<(), String>> + use<> {
        self.call(move |core| async move { core.delete_integration(&id).await })
    }

    /// Makes a dev server on a machine reachable from here.
    pub fn preview(
        &self,
        machine: i64,
        (port, path): (u16, String),
    ) -> impl Future<Output = Result<PreviewTarget, String>> + use<> {
        self.query(move |core| async move { core.open_preview(Some(machine), port, &path).await })
    }

    /// The ports of a machine that dev servers could be on.
    pub fn ports(&self, machine: i64) -> impl Future<Output = Result<Vec<u16>, String>> + use<> {
        self.query(move |core| async move { Ok(core.detect_ports(Some(machine)).await) })
    }

    /// Folders on a new thread's machine that `path` could go on to.
    pub fn complete(&self, path: String) -> impl Future<Output = Result<Vec<String>, String>> + use<> {
        let here = self.here();
        self.query(move |core| async move { Ok(core.complete_folder_on(here, &path).await) })
    }

    /// The full path of a folder on a new thread's machine, if it's there.
    pub fn find_folder(&self, path: String) -> impl Future<Output = Result<String, String>> + use<> {
        let here = self.here();
        self.query(move |core| async move { core.find_folder(here, &path).await })
    }

    /// The machine and folder a new thread starts in.
    pub fn place(&self) -> (i64, String) {
        (self.here().unwrap_or_default(), self.folder().cloned().unwrap_or_default())
    }

    /// What the user wrote in a thread, or for `None` in all that work where a new one would. The last one comes first.
    pub fn prompts(&self, thread: Option<i64>) -> impl Future<Output = Result<Vec<String>, String>> + use<> {
        let (machine, folder) = self.place();
        self.call(move |core| async move { core.prompts(thread, machine, &folder) })
    }

    /// Uses the file at `path` for a CLI on this machine, or looks for the CLI again for `None`.
    pub fn choose_cli(
        &mut self,
        cli: Provider,
        path: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Result<Task<Result<(), String>>, String> {
        let file = path.map(program).transpose()?;
        cli.choose(file.clone());
        let change = |p: &mut Prefs| {
            p.programs.retain(|p| p.0 != cli);
            p.programs.extend(file.map(|f| (cli, f)));
        };
        self.set(change, cx);
        Ok(self.check(self.local().map(|m| m.machine.id), cx))
    }

    /// Ends every agent. It returns once they've been told, as nothing runs after the quit handler.
    pub fn shutdown(&self) {
        let _tokio = tokio().enter();
        self.core.shutdown();
    }

    /// Superseded lookups should stop their SSH commands. Writes in call() still run to completion.
    fn query<T, C, F>(&self, f: C) -> impl Future<Output = Result<T, String>> + use<T, C, F>
    where
        T: Send + 'static,
        C: FnOnce(Arc<Manager>) -> F,
        F: Future<Output = Result<T, String>> + Send + 'static,
    {
        struct Cancel(tokio::task::AbortHandle);
        impl Drop for Cancel {
            fn drop(&mut self) {
                self.0.abort();
            }
        }
        let job = tokio().spawn(f(self.core.clone()));
        let cancel = Cancel(job.abort_handle());
        async move {
            let _cancel = cancel;
            job.await.unwrap_or_else(|e| Err(e.to_string()))
        }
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
        self.core.set_auto(self.prefs.auto_mode);
        self.core.set_effort(self.prefs.effort.clone());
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

    /// The machine a new thread starts on: the default one, or this one.
    pub fn default_machine(&self) -> Option<i64> {
        self.prefs.default_machine.or_else(|| self.local().map(|m| m.machine.id))
    }

    /// The machine of the open thread, or the one a new thread would be on.
    pub fn here(&self) -> Option<i64> {
        if self.current.is_some() {
            return self.thread().map(|t| t.thread.machine_id);
        }
        self.machine.filter(|id| self.machine(*id).is_some()).or_else(|| self.default_machine())
    }

    /// The folders used on a new thread's machine, last one first.
    pub fn folders(&self) -> Vec<&String> {
        let here = self.here();
        let mut out = vec![];
        for t in self.threads.iter().filter(|t| Some(t.thread.machine_id) == here) {
            if !out.contains(&&t.thread.folder) {
                out.push(&t.thread.folder);
            }
        }
        out
    }

    /// Where a new thread works: the chosen folder, or the one used last on its machine.
    pub fn folder(&self) -> Option<&String> {
        self.folder.as_ref().or_else(|| self.folders().first().copied())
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
        self.reveal(id, cx);
        let (tell, mut news) = mpsc::unbounded_channel();
        let _ = self.wanted.send((id, tell));
        self.updates = Some(cx.spawn(async move |this, cx| {
            // Text comes in many small pieces. Everything that's waiting is drawn at once.
            let mut batch = vec![];
            while news.recv_many(&mut batch, usize::MAX).await > 0 {
                let applied = this.update(cx, |this, cx| this.apply_batch(&mut batch, cx));
                if applied.is_err() {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(8)).await;
            }
        }));
    }

    fn apply_batch(&mut self, batch: &mut Vec<Update>, cx: &mut Context<Self>) {
        // Text deltas only affect the transcript. Rebuilding the sidebar and model picker
        // for every token is unnecessary. Item completion still updates the whole window.
        if batch.iter().any(|u| !matches!(u, Update::Text { .. })) {
            cx.notify();
        }
        let mut updates = batch.drain(..).peekable();
        while let Some(mut update) = updates.next() {
            if let Update::Text { id, delta } = &mut update {
                while let Some(Update::Text { delta: more, .. }) = updates
                    .next_if(|next| matches!(next, Update::Text { id: other, .. } if other == id))
                {
                    delta.push_str(&more);
                }
            }
            self.apply(update, cx);
        }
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

    /// Starts a thread on the chosen machine. `then` are the ones its agent can give jobs to.
    pub fn create(
        &self,
        folder: String,
        (provider, model): (Provider, String),
        text: String,
        then: &[Choice],
    ) -> impl Future<Output = Result<Summary, String>> + use<> {
        let (then, here) = (targets(then), self.here());
        self.call(move |core| async move { core.create(&folder, provider, &model, &text, then, here).await })
    }

    /// Opens a thread that was just created, which the core may not have announced yet.
    pub fn created(&mut self, s: Summary, cx: &mut Context<Self>) {
        let id = s.thread.id;
        if !self.threads.iter().any(|t| t.thread.id == id) {
            self.put(s, cx); // a newer one may be there already
        }
        self.show(Some(id), cx);
    }

    /// `then` are the ones the agent can give jobs to.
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

    /// Lists the threads linked to `id` in the sidebar, or hides them.
    pub fn expand(&mut self, id: i64, show: bool, cx: &mut Context<Self>) {
        self.set(
            |p| {
                p.expanded.retain(|e| *e != id);
                p.expanded.extend(show.then_some(id));
            },
            cx,
        );
    }

    /// Lists a thread that's hidden under the one it came from.
    fn reveal(&mut self, mut id: i64, cx: &mut Context<Self>) {
        while let Some(parent) = self.threads.iter().find(|t| t.thread.id == id).and_then(|t| t.thread.parent) {
            if !self.prefs.expanded.contains(&parent) {
                self.expand(parent, true, cx);
            }
            id = parent;
        }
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
                if this.prefs.expanded.contains(&id) {
                    this.expand(id, false, cx); // a new thread can get the same number
                }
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

fn not_asked_yet(machine: Machine) -> MachineStatus {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui_kit::test]
    fn streaming_coalesces_adjacent_deltas_only(cx: &mut gpui_kit::TestAppContext) {
        cx.executor().allow_parking();
        let dir = std::env::temp_dir().join(format!("casper-stream-{}", std::process::id()));
        let state = cx.update(|cx| State::open(&dir, Some(String::new()), cx).unwrap());
        let mut changes = cx.events::<Change, _>(&state);
        let delta = |id, text: &str| Update::Text {
            id,
            delta: text.into(),
        };
        let item = |id| Item {
            id,
            kind: "text".into(),
            open: true,
            body: serde_json::json!({"text": ""}),
        };
        state.update(cx, |s, cx| {
            s.items = vec![item(1), item(2)];
            let mut batch = vec![
                delta(1, "hé"),
                delta(1, "llo"),
                delta(2, "two"),
                delta(1, "!"),
            ];
            s.apply_batch(&mut batch, cx);
            assert_eq!(s.items[0].body["text"], "héllo!");
            assert_eq!(s.items[1].body["text"], "two");
        });
        for index in [0, 1, 0] {
            assert!(matches!(changes.try_recv(), Ok(Change::Item(i)) if i == index));
        }
        assert!(changes.try_recv().is_err());
    }

    #[gpui_kit::test]
    fn dropping_a_query_stops_its_worker(cx: &mut gpui_kit::TestAppContext) {
        cx.executor().allow_parking(); // Tokio wakes the GPUI executor from a worker thread.
        let dir = std::env::temp_dir().join(format!("casper-query-{}", std::process::id()));
        let state = cx.update(|cx| State::open(&dir, Some(String::new()), cx).unwrap());
        let (sender, receiver) = oneshot::channel::<()>();
        let query = state.read_with(cx, |s, _| {
            s.query(move |_| async move {
                std::future::pending::<()>().await;
                Ok(sender)
            })
        });
        drop(query);
        tokio().block_on(async {
            assert!(tokio::time::timeout(Duration::from_secs(2), receiver).await.unwrap().is_err());
        });
    }
}
