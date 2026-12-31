//! Threads and the CLI processes behind them. Knows nothing about Tauri, so tests can run it against a fake CLI.

use crate::agent::{Agent, Event, Info, Provider, SESSION_LOST, own_session};
use crate::machines::{self, MachineStatus};
use crate::mcp::{self, IntegrationConfig, IntegrationInfo, McpServer};
use crate::preview::{self, PreviewCapabilities, PreviewTarget, Previews};
use crate::store::{Item, Machine, Store, Thread};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{OnceCell, mpsc};
use tokio::time::{sleep, timeout};

const STOP_GRACE: Duration = Duration::from_secs(8);

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Permission,
    Working,
    Idle,
}

#[derive(Clone, Serialize)]
pub struct Summary {
    #[serde(flatten)]
    pub thread: Thread,
    pub status: Status,
    /// What a linked thread said last, for the card in the thread it came from.
    pub last: Option<String>,
    /// Whether a linked thread ended with an error, which `last` then is.
    pub failed: bool,
}

/// A model a message is addressed to with `@handle`, optionally targeting another machine.
#[derive(Clone, Deserialize)]
pub struct Target {
    pub provider: Provider,
    pub model: String,
    pub handle: String,
    #[serde(default)]
    pub machine_id: Option<i64>,
}

/// Who gets the conversation, one after the other, once a thread's turn has ended.
struct Next {
    text: String,
    to: Vec<Target>,
}

/// What the open thread streams to the UI. The first message is always `Items`.
#[derive(Clone, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Update {
    Items { items: Vec<Item> },
    /// A new item, or a newer version of one.
    Item { item: Item },
    Text { id: i64, delta: String },
}

type Sink = Box<dyn Fn(Update) + Send>;
type OnStatus = Box<dyn Fn(Summary) + Send + Sync>;
type Res<T> = Result<T, String>;

struct Live {
    /// Tells this process from an earlier one of the same thread.
    generation: u64,
    pid: i32,
    agent: Box<dyn Agent>,
    stdin: mpsc::UnboundedSender<Value>,
    busy: bool,
    stopping: bool,
    idle_since: Instant,
    text: Option<Item>,
    tools: HashMap<String, Item>,
    /// Unanswered permission requests, by the CLI's request id.
    asks: HashMap<String, Item>,
}

impl Live {
    /// Sends what `f` has the agent say. If the process just died, `exited` ends the turn.
    fn tell(&mut self, f: impl FnOnce(&mut dyn Agent) -> Vec<Value>) {
        for m in f(self.agent.as_mut()) {
            let _ = self.stdin.send(m);
        }
    }
}

struct State {
    store: Store,
    live: HashMap<i64, Live>,
    open: Option<(i64, Sink)>,
    generation: u64,
    // ponytail: in memory, so a crash forgets who was next. Move to the store if chains get long.
    next: HashMap<i64, Next>,
    /// Threads whose turn ended with someone waiting.
    ready: Vec<(i64, Next)>,
}

pub struct Manager {
    state: Mutex<State>,
    on_status: OnStatus,
    path: OnceCell<String>,
    mcp: OnceCell<McpServer>,
    previews: Previews,
}

fn err(e: impl ToString) -> String {
    e.to_string()
}

impl State {
    fn thread(&self, id: i64) -> Res<Thread> {
        self.store.thread(id).map_err(err)?.ok_or_else(|| "This thread no longer exists.".into())
    }

    fn status(&self, id: i64) -> Status {
        match self.live.get(&id) {
            Some(l) if !l.asks.is_empty() => Status::Permission,
            Some(l) if l.busy => Status::Working,
            _ => Status::Idle,
        }
    }

    fn summary(&self, thread: Thread) -> Summary {
        let failure = thread.parent.and_then(|_| self.store.failure(thread.id).ok().flatten());
        let failed = failure.is_some();
        let last = failure.or_else(|| thread.parent.and_then(|_| self.store.last_text(thread.id).ok().flatten()));
        Summary { status: self.status(thread.id), last: last.map(|t| t.chars().take(300).collect()), failed, thread }
    }

    fn show(&self, id: i64, update: Update) {
        if let Some((open, sink)) = &self.open
            && *open == id
        {
            sink(update);
        }
    }

    fn add(&self, id: i64, kind: &str, open: bool, body: Value) -> Res<Item> {
        let item = self.store.add_item(id, kind, open, body).map_err(err)?;
        self.show(id, Update::Item { item: item.clone() });
        Ok(item)
    }

    fn close(&self, id: i64, mut item: Item) -> Res<()> {
        item.open = false;
        self.store.save_item(&item).map_err(err)?;
        self.show(id, Update::Item { item });
        Ok(())
    }

    /// Ends the turn: nothing in it stays open.
    fn finish(&mut self, id: i64, error: Option<String>) -> Res<()> {
        let Some(l) = self.live.get_mut(&id).filter(|l| l.busy) else { return Ok(()) };
        let stopped = l.stopping;
        (l.busy, l.stopping, l.idle_since) = (false, false, Instant::now());
        let left: Vec<Item> =
            l.text.take().into_iter().chain(l.tools.drain().map(|t| t.1)).chain(l.asks.drain().map(|a| a.1)).collect();
        for item in left {
            self.close(id, item)?;
        }
        let next = self.next.remove(&id);
        let missed = next.as_ref().map(|n| format!("Not passed on to {}.", handles(&n.to)));
        if stopped {
            let text = missed.map_or("Stopped".into(), |m| format!("Stopped. {m}"));
            self.add(id, "note", false, json!({ "text": text }))?;
        } else if let Some(e) = error {
            let text = if e.contains(SESSION_LOST) {
                self.store.set_session(id, None).map_err(err)?;
                let name = self.thread(id)?.provider.name();
                format!("{name} no longer has this conversation. Your next message starts a new one.")
            } else {
                e
            };
            let text = missed.map_or(text.clone(), |m| format!("{text}\n{m}"));
            self.add(id, "note", false, json!({ "text": text, "error": true }))?;
        } else if let Some(n) = next {
            self.ready.push((id, n));
        }
        Ok(())
    }

    fn kill(&mut self, id: i64) {
        if let Some(l) = self.live.remove(&id) {
            signal(l.pid, libc::SIGTERM);
            tokio::spawn(async move {
                sleep(Duration::from_secs(3)).await;
                signal(l.pid, libc::SIGKILL);
            });
        }
    }

    fn handle(&mut self, id: i64, event: Event) -> Res<()> {
        let Some(l) = self.live.get_mut(&id) else { return Ok(()) };
        // The CLI can also start a turn itself, for example when a background command finishes.
        if matches!(event, Event::TextStart | Event::Tool { .. } | Event::Permission { .. }) {
            l.busy = true;
        }
        match event {
            Event::Session(s) => self.store.set_session(id, Some(&s)).map_err(err)?,
            Event::TextStart => {
                let item = self.add(id, "text", true, json!({ "text": "" }))?;
                if let Some(l) = self.live.get_mut(&id) {
                    l.text = Some(item);
                }
            }
            Event::Text(delta) => {
                if let Some(item) = &mut l.text
                    && let Value::String(s) = &mut item.body["text"]
                {
                    s.push_str(&delta);
                    let item = item.id;
                    self.show(id, Update::Text { id: item, delta });
                }
            }
            Event::TextEnd => {
                if let Some(item) = l.text.take() {
                    self.close(id, item)?;
                }
            }
            Event::Tool { id: tool, name, input } => {
                if let Some(item) = l.tools.get_mut(&tool) {
                    if item.body["name"] != name.as_str() || item.body["input"] != input {
                        (item.body["name"], item.body["input"]) = (name.into(), input);
                        let item = item.clone();
                        self.store.save_item(&item).map_err(err)?;
                        self.show(id, Update::Item { item });
                    }
                    return Ok(());
                }
                let item = self.add(id, "tool", true, json!({ "tool_id": tool, "name": name, "input": input }))?;
                if let Some(l) = self.live.get_mut(&id) {
                    l.tools.insert(tool, item);
                }
            }
            Event::ToolFinished { id: tool, output, patch, failed } => {
                if let Some(mut item) = l.tools.remove(&tool) {
                    item.body["output"] = output.into();
                    item.body["patch"] = patch;
                    item.body["failed"] = failed.into();
                    self.close(id, item)?;
                }
            }
            Event::Permission { request, tool_id, name, input, patch, why } => {
                let body = json!({ "tool_id": tool_id, "name": name, "input": input, "patch": patch, "why": why });
                let item = self.add(id, "permission", true, body)?;
                if let Some(l) = self.live.get_mut(&id) {
                    l.asks.insert(request, item);
                }
            }
            Event::PermissionGone { request } => {
                if let Some(item) = l.asks.remove(&request) {
                    self.close(id, item)?;
                }
            }
            Event::TurnEnded { error } => self.finish(id, error)?,
            Event::Broken { error } => {
                self.finish(id, Some(error))?;
                self.kill(id);
            }
        }
        Ok(())
    }
}

impl Manager {
    /// `path` is where to look for the CLIs. Without it, that's the login shell's `PATH`.
    pub fn new(store: Store, path: Option<String>, on_status: OnStatus) -> Arc<Self> {
        let state = State { store, live: HashMap::new(), open: None, generation: 0, next: HashMap::new(), ready: vec![] };
        Arc::new(Self {
            state: Mutex::new(state),
            on_status,
            path: OnceCell::new_with(path),
            mcp: OnceCell::new(),
            previews: Previews::new(),
        })
    }

    pub async fn open_preview(&self, machine_id: Option<i64>, port: u16, sub_path: &str) -> Res<PreviewTarget> {
        let path = self.path().await;
        let machine = {
            let s = self.lock();
            let mid = match machine_id {
                Some(id) => id,
                None => s.store.local_machine_id().map_err(err)?,
            };
            s.store.machine(mid).map_err(err)?.ok_or_else(|| "This machine no longer exists.".to_string())?
        };
        self.previews.open_web(&machine, path, port, sub_path).await
    }

    pub async fn detect_ports(&self, machine_id: Option<i64>) -> Vec<u16> {
        let path = self.path().await;
        let machine = {
            let s = self.lock();
            let mid = machine_id.or_else(|| s.store.local_machine_id().ok());
            mid.and_then(|id| s.store.machine(id).ok().flatten())
        };
        match machine {
            Some(m) => preview::detect_ports(&m, path).await,
            None => vec![],
        }
    }

    pub async fn preview_capabilities(&self) -> PreviewCapabilities {
        preview::capabilities(self.path().await)
    }

    pub async fn start_mcp(&self) -> Res<McpServer> {
        self.mcp
            .get_or_try_init(|| async {
                let rows = self.lock().store.integrations().map_err(err)?;
                let mut initial = HashMap::new();
                for (id, _, _) in mcp::known_integrations() {
                    let row = rows.iter().find(|r| r.id == id);
                    let secret = mcp::get_secret(id);
                    initial.insert(
                        id.to_string(),
                        IntegrationConfig {
                            enabled: row.is_some_and(|r| r.enabled),
                            url: row.map(|r| r.url.clone()).unwrap_or_default(),
                            user: row.map(|r| r.user.clone()).unwrap_or_default(),
                            secret,
                        },
                    );
                }
                McpServer::start(initial).await
            })
            .await
            .cloned()
    }

    pub fn integrations(&self) -> Res<Vec<IntegrationInfo>> {
        let rows = self.lock().store.integrations().map_err(err)?;
        Ok(mcp::known_integrations()
            .into_iter()
            .map(|(id, name, description)| {
                let row = rows.iter().find(|r| r.id == id);
                IntegrationInfo {
                    id: id.into(),
                    name: name.into(),
                    description: description.into(),
                    enabled: row.is_some_and(|r| r.enabled),
                    url: row.map(|r| r.url.clone()).unwrap_or_default(),
                    user: row.map(|r| r.user.clone()).unwrap_or_default(),
                    has_secret: mcp::get_secret(id).is_some(),
                }
            })
            .collect())
    }

    pub async fn save_integration(
        &self,
        id: &str,
        enabled: bool,
        url: &str,
        user: &str,
        secret: Option<String>,
    ) -> Res<IntegrationInfo> {
        if !mcp::known_integrations().iter().any(|(k, _, _)| *k == id) {
            return Err(format!("Unknown integration: {id}"));
        }
        let url = url.trim().trim_end_matches('/');
        let user = user.trim();
        self.lock().store.save_integration(id, enabled, url, user).map_err(err)?;
        let stored_secret = match secret {
            Some(s) => {
                let trimmed = s.trim();
                mcp::set_secret(id, trimmed)?;
                (!trimmed.is_empty()).then(|| trimmed.to_string())
            }
            None => mcp::get_secret(id),
        };
        if let Ok(srv) = self.start_mcp().await {
            srv.set_config(
                id,
                IntegrationConfig { enabled, url: url.into(), user: user.into(), secret: stored_secret.clone() },
            );
        }
        let (_, name, description) = mcp::known_integrations().into_iter().find(|(k, _, _)| *k == id).unwrap();
        Ok(IntegrationInfo {
            id: id.into(),
            name: name.into(),
            description: description.into(),
            enabled,
            url: url.into(),
            user: user.into(),
            has_secret: stored_secret.is_some(),
        })
    }

    pub async fn test_integration(&self, id: &str) -> Res<String> {
        let srv = self.start_mcp().await?;
        srv.test(id).await
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs `f`, then tells the UI if the thread's status changed.
    fn watch<T>(&self, s: &mut State, id: i64, f: impl FnOnce(&mut State) -> T) -> T {
        let before = s.status(id);
        let out = f(s);
        if s.status(id) != before {
            self.announce(s, id);
        }
        out
    }

    fn announce(&self, s: &State, id: i64) {
        if let Ok(thread) = s.thread(id) {
            (self.on_status)(s.summary(thread));
        }
    }

    pub fn threads(&self) -> Res<Vec<Summary>> {
        let s = self.lock();
        let all = s.store.threads().map_err(err)?;
        Ok(all.into_iter().map(|t| s.summary(t)).collect())
    }

    /// Streams this thread to `sink`, in place of the one that was open.
    pub fn open(&self, id: i64, sink: Sink) -> Res<()> {
        let mut s = self.lock();
        s.thread(id)?;
        let mut items = s.store.items(id).map_err(err)?;
        // Streaming text is saved when its block ends; until then the newest version is in memory.
        if let Some(text) = s.live.get(&id).and_then(|l| l.text.as_ref())
            && let Some(item) = items.iter_mut().find(|i| i.id == text.id)
        {
            *item = text.clone();
        }
        sink(Update::Items { items });
        s.open = Some((id, sink));
        Ok(())
    }

    /// `then` are the models that take over afterwards, in order.
    pub async fn create(
        self: &Arc<Self>,
        folder: &str,
        provider: Provider,
        model: &str,
        text: &str,
        then: Vec<Target>,
        machine_id: Option<i64>,
    ) -> Res<Summary> {
        let machine = {
            let s = self.lock();
            let mid = match machine_id {
                Some(id) => id,
                None => s.store.local_machine_id().map_err(err)?,
            };
            s.store.machine(mid).map_err(err)?.ok_or_else(|| "This machine no longer exists.".to_string())?
        };
        let resolved = if machine.is_local {
            machines::resolve_local_folder(folder)?
        } else {
            machines::normalize_remote_folder(folder)?
        };
        let to = Target { provider, model: model.into(), handle: String::new(), machine_id: Some(machine.id) };
        let id = self.add(&resolved, &to, None, machine.id, text, "", then).await?;
        let s = self.lock();
        Ok(s.summary(s.thread(id)?))
    }

    /// Opens a linked thread with the first of `to`, which gets this conversation and `text`. When its turn ends, it hands
    /// over to the next one in the same way.
    pub async fn hand_over(self: &Arc<Self>, from: i64, mut to: Vec<Target>, text: &str) -> Res<Summary> {
        if to.is_empty() {
            return Err("Choose a model to hand over to.".into());
        }
        let then = to.split_off(1);
        let (parent, seed, target_machine_id, target_folder) = {
            let s = self.lock();
            let parent = s.thread(from)?;
            let mid = to[0].machine_id.unwrap_or(parent.machine_id);
            let seed = transcript(&history(&s.store, from)?, mid != parent.machine_id);
            let folder = if mid == parent.machine_id {
                parent.folder.clone()
            } else {
                // Moving to another machine: reuse its most recent thread folder if any, else `~`.
                let prev = s
                    .store
                    .threads()
                    .ok()
                    .and_then(|list| list.into_iter().find(|t| t.machine_id == mid).map(|t| t.folder));
                prev.unwrap_or_else(|| {
                    let is_local = s.store.machine(mid).ok().flatten().is_some_and(|m| m.is_local);
                    if is_local {
                        std::env::home_dir()
                            .map(|p| p.to_string_lossy().into_owned())
                            .unwrap_or_else(|| "/".into())
                    } else {
                        "~".into()
                    }
                })
            };
            (parent, seed, mid, folder)
        };
        let _ = parent;
        let id = self.add(&target_folder, &to[0], Some(from), target_machine_id, text, &format!("{seed}\n\n"), then).await?;
        let s = self.lock();
        s.add(from, "handoff", false, json!({ "text": text.trim(), "thread": id }))?;
        Ok(s.summary(s.thread(id)?))
    }

    /// A new thread that shows `text`, and sends it after `seed`. Nothing is kept if it can't start.
    #[allow(clippy::too_many_arguments)]
    async fn add(
        self: &Arc<Self>,
        folder: &str,
        to: &Target,
        parent: Option<i64>,
        machine_id: i64,
        text: &str,
        seed: &str,
        then: Vec<Target>,
    ) -> Res<i64> {
        check_model(&to.model)?;
        let ask = text.trim();
        let title = ask.strip_prefix(&format!("@{} ", to.handle)).unwrap_or(ask);
        let title: String = title.trim().lines().next().unwrap_or_default().chars().take(60).collect();
        let id = self.lock().store.add_thread(&title, folder, to.provider, &to.model, parent, machine_id).map_err(err)?;
        if let Err(e) = self.say(id, text, &format!("{seed}{}", brief(text, &to.handle, &then)), then).await {
            let _ = self.lock().store.delete_thread(id);
            return Err(e);
        }
        Ok(id)
    }

    pub async fn send(self: &Arc<Self>, id: i64, text: &str, then: Vec<Target>) -> Res<()> {
        self.say(id, text, &brief(text, "", &then), then).await
    }

    async fn say(self: &Arc<Self>, id: i64, text: &str, prompt: &str, then: Vec<Target>) -> Res<()> {
        let text = text.trim();
        if text.is_empty() {
            return Err("Write a message first.".into());
        }
        then.iter().try_for_each(|t| check_model(&t.model))?;
        let path = self.path().await;
        let away = {
            let s = self.lock();
            let t = s.thread(id)?;
            let machine = s.store.machine(t.machine_id).map_err(err)?.filter(|m| !m.is_local && t.folder.starts_with('~'));
            machine.map(|m| (m, t.folder))
        };
        if let Some((machine, folder)) = away {
            let full = machines::resolve_remote_folder(&machine, path, &folder).await?;
            self.lock().store.set_folder(id, &full).map_err(err)?;
        }
        let mut s = self.lock();
        if s.live.get(&id).is_some_and(|l| l.busy) {
            return Err("The agent is still working on the last message.".into());
        }
        if !s.live.contains_key(&id) {
            self.start(&mut s, id, path)?;
        }
        s.add(id, "user", false, json!({ "text": text }))?;
        s.store.touch(id).map_err(err)?;
        if let Some(l) = s.live.get_mut(&id) {
            l.busy = true;
            l.tell(|a| a.prompt(prompt.trim()));
        }
        if !then.is_empty() {
            s.next.insert(id, Next { text: text.into(), to: then });
        }
        self.announce(&s, id);
        Ok(())
    }

    pub fn answer(&self, id: i64, item: i64, allow: bool) -> Res<()> {
        let mut s = self.lock();
        self.watch(&mut s, id, |s| {
            let gone = || "This request is no longer waiting for an answer.".to_string();
            let l = s.live.get_mut(&id).ok_or_else(gone)?;
            let request = l.asks.iter().find(|(_, i)| i.id == item).map(|(r, _)| r.clone()).ok_or_else(gone)?;
            let mut item = l.asks.remove(&request).ok_or_else(gone)?;
            l.tell(|a| a.answer(&request, allow, &item.body["input"]));
            item.body["allowed"] = allow.into();
            s.close(id, item)
        })
    }

    pub fn stop(self: &Arc<Self>, id: i64) {
        let mut s = self.lock();
        let Some(l) = s.live.get_mut(&id).filter(|l| l.busy && !l.stopping) else { return };
        l.stopping = true;
        l.tell(|a| a.interrupt());
        // If it doesn't settle, end the process. The next message resumes the session.
        let (this, generation) = (self.clone(), l.generation);
        tokio::spawn(async move {
            sleep(STOP_GRACE).await;
            let mut s = this.lock();
            if s.live.get(&id).is_some_and(|l| l.generation == generation && l.stopping) {
                this.watch(&mut s, id, |s| {
                    report(s.finish(id, None));
                    s.kill(id);
                });
            }
        });
    }

    pub fn set_model(&self, id: i64, model: &str) -> Res<()> {
        check_model(model)?;
        let mut s = self.lock();
        if s.live.get(&id).is_some_and(|l| l.busy) {
            return Err("Wait for this turn to end before changing the model.".into());
        }
        s.store.set_model(id, model).map_err(err)?;
        s.kill(id); // the next message resumes the session on the new model
        self.announce(&s, id);
        Ok(())
    }

    pub fn rename_thread(&self, id: i64, title: &str) -> Res<Summary> {
        let title = title.trim();
        if title.is_empty() {
            return Err("Enter a title.".into());
        }
        let s = self.lock();
        s.store.rename_thread(id, title).map_err(err)?;
        self.announce(&s, id);
        Ok(s.summary(s.thread(id)?))
    }

    pub fn delete_thread(&self, id: i64) -> Res<()> {
        let mut s = self.lock();
        s.kill(id);
        s.next.remove(&id);
        if s.open.as_ref().is_some_and(|(o, _)| *o == id) {
            s.open = None;
        }
        s.store.delete_thread(id).map_err(err)
    }

    pub fn machines(&self) -> Res<Vec<Machine>> {
        self.lock().store.machines().map_err(err)
    }

    pub fn add_machine(&self, name: &str, host: &str, user: &str, port: Option<u16>, icon: &str) -> Res<Machine> {
        let name = machines::sanitize_name(name);
        let host = host.trim();
        if host.is_empty() {
            return Err("Enter a Tailscale hostname or IP.".into());
        }
        self.lock().store.add_machine(&name, host, user.trim(), port, icon.trim()).map_err(|e| {
            if e.to_string().contains("UNIQUE") {
                format!("A machine named {name} already exists.")
            } else {
                e.to_string()
            }
        })
    }

    pub fn update_machine(
        &self,
        id: i64,
        name: &str,
        host: &str,
        user: &str,
        port: Option<u16>,
        icon: &str,
    ) -> Res<Machine> {
        let name = machines::sanitize_name(name);
        let s = self.lock();
        let existing = s.store.machine(id).map_err(err)?.ok_or_else(|| "This machine no longer exists.".to_string())?;
        let host = if existing.is_local { "" } else { host.trim() };
        if !existing.is_local && host.is_empty() {
            return Err("Enter a Tailscale hostname or IP.".into());
        }
        s.store.update_machine(id, &name, host, user.trim(), port, icon.trim()).map_err(|e| {
            if e.to_string().contains("UNIQUE") {
                format!("A machine named {name} already exists.")
            } else {
                e.to_string()
            }
        })
    }

    pub fn delete_machine(&self, id: i64) -> Res<()> {
        let path = self.path.get().cloned().unwrap_or_default();
        let mut s = self.lock();
        let Some(m) = s.store.machine(id).map_err(err)? else {
            return Ok(());
        };
        if m.is_local {
            return Err("You can't remove this machine.".into());
        }
        let ids: Vec<i64> = s
            .store
            .threads()
            .map_err(err)?
            .into_iter()
            .filter(|t| t.machine_id == id)
            .map(|t| t.id)
            .collect();
        for tid in ids {
            s.kill(tid);
        }
        s.store.delete_machine(id).map_err(err)?;
        drop(s);
        machines::close_control(&m, &path);
        Ok(())
    }

    fn active_count(&self, machine_id: i64) -> usize {
        let s = self.lock();
        let Ok(all) = s.store.threads() else { return 0 };
        all.into_iter().filter(|t| t.machine_id == machine_id && s.live.contains_key(&t.id)).count()
    }

    pub async fn probe_machine(&self, id: i64) -> Res<MachineStatus> {
        let path = self.path().await;
        let machine = self.lock().store.machine(id).map_err(err)?.ok_or_else(|| "This machine no longer exists.".to_string())?;
        Ok(self.probe_one(machine, path).await)
    }

    pub async fn probe_machines(&self) -> Res<Vec<MachineStatus>> {
        let path = self.path().await;
        let list = self.lock().store.machines().map_err(err)?;
        let mut out = Vec::with_capacity(list.len());
        let futs = list.into_iter().map(|m| self.probe_one(m, path));
        for f in futs {
            out.push(f.await);
        }
        Ok(out)
    }

    async fn probe_one(&self, mut machine: Machine, path: &str) -> MachineStatus {
        let active_agents = self.active_count(machine.id);
        if machine.is_local {
            let (health, providers) = tokio::join!(machines::probe_local_health(), self.providers());
            let ts = machines::now_secs();
            let det = machines::detect_icon(&health.os, &health.model);
            let _ = self.lock().store.mark_machine_seen(machine.id, ts, Some(det));
            machine.last_seen = Some(ts);
            if machine.icon.is_empty() {
                machine.icon = det.into();
            }
            return MachineStatus {
                machine,
                online: true,
                cpu: health.cpu,
                ram: health.ram,
                active_agents,
                providers,
                error: None,
            };
        }
        match machines::probe_remote_health(&machine, path).await {
            Ok(health) => {
                let ts = machines::now_secs();
                let det = machines::detect_icon(&health.os, &health.model);
                let _ = self.lock().store.mark_machine_seen(machine.id, ts, Some(det));
                machine.last_seen = Some(ts);
                if machine.icon.is_empty() {
                    machine.icon = det.into();
                }
                let [a, b, c] = Provider::ALL;
                let (a, b, c) = tokio::join!(
                    a.probe_on(&machine, path),
                    b.probe_on(&machine, path),
                    c.probe_on(&machine, path)
                );
                MachineStatus {
                    machine,
                    online: true,
                    cpu: health.cpu,
                    ram: health.ram,
                    active_agents,
                    providers: vec![a, b, c],
                    error: None,
                }
            }
            Err(error) => MachineStatus {
                machine,
                online: false,
                cpu: None,
                ram: None,
                active_agents,
                providers: vec![],
                error: Some(error),
            },
        }
    }

    pub async fn install_cli(&self, machine_id: i64, provider: Provider) -> Res<MachineStatus> {
        let path = self.path().await;
        let machine = self
            .lock()
            .store
            .machine(machine_id)
            .map_err(err)?
            .ok_or_else(|| "This machine no longer exists.".to_string())?;
        machines::install_cli(&machine, path, provider).await?;
        self.probe_machine(machine_id).await
    }

    pub async fn complete_folder_on(&self, machine_id: Option<i64>, prefix: &str) -> Vec<String> {
        let machine = {
            let s = self.lock();
            let mid = machine_id.or_else(|| s.store.local_machine_id().ok());
            mid.and_then(|id| s.store.machine(id).ok().flatten())
        };
        match machine {
            Some(m) if !m.is_local => {
                let path = self.path().await;
                machines::complete_remote_folder(&m, path, prefix).await
            }
            _ => {
                let p = prefix.to_string();
                tokio::task::spawn_blocking(move || complete_folder(&p)).await.unwrap_or_default()
            }
        }
    }

    /// What each CLI on this machine offers.
    pub async fn providers(&self) -> Vec<Info> {
        let path = self.path().await;
        let [a, b, c] = Provider::ALL;
        let (a, b, c) = tokio::join!(a.probe(path), b.probe(path), c.probe(path));
        vec![a, b, c]
    }

    /// Ends processes that have been idle for `max`.
    pub fn reap(&self, max: Duration) {
        let mut s = self.lock();
        let old: Vec<i64> =
            s.live.iter().filter(|(_, l)| !l.busy && l.idle_since.elapsed() >= max).map(|(id, _)| *id).collect();
        for id in old {
            s.kill(id);
        }
    }

    /// Ends every process, keeping what the turns had produced so far.
    pub fn shutdown(&self) {
        self.previews.close_all();
        let path = self.path.get().cloned().unwrap_or_default();
        let remotes = {
            let mut s = self.lock();
            for id in s.live.keys().copied().collect::<Vec<_>>() {
                if let Some(l) = s.live.get_mut(&id) {
                    l.stopping = true;
                }
                report(s.finish(id, None));
                if let Some(l) = s.live.remove(&id) {
                    signal(l.pid, libc::SIGTERM);
                }
            }
            s.store.machines().unwrap_or_default().into_iter().filter(|m| !m.is_local).collect::<Vec<_>>()
        };
        for m in remotes {
            machines::close_control(&m, &path);
        }
    }

    fn start(self: &Arc<Self>, s: &mut State, id: i64, path: &str) -> Res<()> {
        let t = s.thread(id)?;
        let machine = s
            .store
            .machine(t.machine_id)
            .map_err(err)?
            .ok_or_else(|| "This thread's machine no longer exists.".to_string())?;
        if machine.is_local && !Path::new(&t.folder).is_dir() {
            return Err(format!("The folder {} no longer exists.", t.folder));
        }
        let name = t.provider.name();
        let (args, agent) = t.provider.agent(&t.folder, &t.model, t.session.as_deref());
        let mcp_conn = self
            .mcp
            .get()
            .filter(|m| m.has_enabled())
            .map(|m| (m.url(), m.token.clone(), m.port));
        let mcp_ref = mcp_conn.as_ref().map(|(u, tok, p)| (u.as_str(), tok.as_str(), *p));
        let mut child = t
            .provider
            .command_on(&machine, path, &t.folder, &args, mcp_ref)?
            .spawn()
            .map_err(|e| format!("Couldn't start {name}: {e}"))?;
        let (Some(mut stdin), Some(stdout), Some(mut stderr), Some(pid)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take(), child.id())
        else {
            return Err(format!("Couldn't start {name}."));
        };

        let (tx, mut rx) = mpsc::unbounded_channel::<Value>();
        tokio::spawn(async move {
            while let Some(m) = rx.recv().await {
                if stdin.write_all(format!("{m}\n").as_bytes()).await.is_err() {
                    break;
                }
            }
        });
        s.generation += 1;
        let generation = s.generation;
        let mut live = Live {
            generation,
            agent,
            pid: pid as i32,
            stdin: tx,
            busy: false,
            stopping: false,
            idle_since: Instant::now(),
            text: None,
            tools: HashMap::new(),
            asks: HashMap::new(),
        };
        live.tell(|a| a.begin());
        s.live.insert(id, live);

        let this = self.clone();
        let out = tokio::spawn(async move {
            let (mut out, mut line) = (BufReader::new(stdout), Vec::new());
            while out.read_until(b'\n', &mut line).await.is_ok_and(|n| n > 0) {
                if let Ok(m) = serde_json::from_slice::<Value>(&line) {
                    this.received(id, generation, &m);
                }
                line.clear();
            }
        });
        let errors = tokio::spawn(async move {
            let (mut tail, mut buf) = (Vec::new(), [0; 4096]);
            while let Ok(n @ 1..) = stderr.read(&mut buf).await {
                tail.extend_from_slice(&buf[..n]);
                tail.drain(..tail.len().saturating_sub(4096));
            }
            String::from_utf8_lossy(&tail).trim().to_string()
        });
        let this = self.clone();
        tokio::spawn(async move {
            let _ = child.wait().await;
            // Read what it said last, without waiting for anything it left running.
            let _ = timeout(Duration::from_secs(1), out).await;
            let said = timeout(Duration::from_secs(1), errors).await.ok().and_then(Result::ok).unwrap_or_default();
            let error = if said.is_empty() { format!("{name} stopped unexpectedly.") } else { said };
            this.exited(id, generation, error);
        });
        Ok(())
    }

    fn received(self: &Arc<Self>, id: i64, generation: u64, m: &Value) {
        let mut s = self.lock();
        if s.live.get(&id).is_none_or(|l| l.generation != generation) {
            return;
        }
        self.watch(&mut s, id, |s| {
            let Some(l) = s.live.get_mut(&id) else { return };
            let (events, replies) = l.agent.receive(m);
            l.tell(|_| replies);
            for event in events {
                report(s.handle(id, event));
            }
        });
        for (from, next) in std::mem::take(&mut s.ready) {
            let this = self.clone();
            tokio::spawn(async move {
                if let Err(e) = this.hand_over(from, next.to, &next.text).await {
                    report(this.lock().add(from, "note", false, json!({ "text": e, "error": true })).map(drop));
                }
            });
        }
    }

    fn exited(&self, id: i64, generation: u64, error: String) {
        let mut s = self.lock();
        if s.live.get(&id).is_none_or(|l| l.generation != generation) {
            return; // casper ended it
        }
        self.watch(&mut s, id, |s| {
            report(s.finish(id, Some(error)));
            s.live.remove(&id);
        });
    }

    /// The login shell's `PATH`. An app started from the Dock only gets the system's.
    pub async fn path(&self) -> &str {
        self.path
            .get_or_init(|| async {
                let fallback = std::env::var("PATH").unwrap_or_default();
                let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
                let mut cmd = Command::new(shell);
                cmd.args(["-ilc", "printf '\\n__PATH__%s\\n' \"$PATH\""])
                    .stdin(Stdio::null())
                    .stderr(Stdio::null())
                    .kill_on_drop(true);
                own_session(&mut cmd);
                let out = timeout(Duration::from_secs(5), cmd.output()).await;
                let found = out.ok().and_then(Result::ok).and_then(|o| {
                    let text = String::from_utf8_lossy(&o.stdout).into_owned();
                    text.lines().find_map(|l| l.strip_prefix("__PATH__")).map(String::from)
                });
                found.filter(|p| !p.is_empty()).unwrap_or(fallback)
            })
            .await
    }
}

fn signal(pid: i32, sig: i32) {
    // SAFETY: plain system call. `pid` leads its own process group (see `own_session`); if it's gone this does nothing.
    unsafe {
        libc::kill(-pid, sig);
    }
}

fn report(r: Res<()>) {
    if let Err(e) = r {
        eprintln!("casper: {e}");
    }
}

/// Model ids go on a command line, so they can't look like an option.
fn check_model(model: &str) -> Res<()> {
    let fine = |c: char| c.is_ascii_alphanumeric() || "-_./:[]@".contains(c);
    if model.starts_with(|c: char| c.is_ascii_alphanumeric()) && model.chars().all(fine) {
        return Ok(());
    }
    Err(format!("Not a model: {model}"))
}

fn handles(to: &[Target]) -> String {
    to.iter().map(|t| format!("@{}", t.handle)).collect::<Vec<_>>().join(", ")
}

/// What a model gets to read: `text`, and which part of it is meant for it when the text names models.
fn brief(text: &str, handle: &str, then: &[Target]) -> String {
    let text = text.trim();
    if handle.is_empty() && then.is_empty() {
        return text.into();
    }
    let mut note = match handle {
        "" => "You are the first to work on the message below.".into(),
        h => format!("You are @{h} in the message below."),
    };
    if !then.is_empty() {
        note += &format!(" When your turn ends, casper hands the conversation over to {}, in that order.", handles(then));
    }
    note += " Do only your own part. The other @names in it are models and machines that have had their turn or get it after \
        you, so don't call them, write to them or answer for them. If no part is yours, say so in a few words and stop.";
    format!("<casper>\n{note}\n</casper>\n\n{text}")
}

/// A thread's items, after those of the threads it was handed over from.
fn history(store: &Store, id: i64) -> Res<Vec<Item>> {
    let mut all = store.items(id).map_err(err)?;
    let mut child = id;
    while let Some(parent) = store.thread(child).map_err(err)?.and_then(|t| t.parent) {
        let mut before = store.items(parent).map_err(err)?;
        if let Some(i) = before.iter().position(|i| i.kind == "handoff" && i.body["thread"] == child) {
            before.truncate(i);
        }
        before.append(&mut all);
        (all, child) = (before, parent);
    }
    Ok(all)
}

const TRANSCRIPT: usize = 24_000;

/// The conversation so far for a model that wasn't there: as many of the latest messages as fit.
/// `moved` is whether it was on another machine.
fn transcript(items: &[Item], moved: bool) -> String {
    let mut lines = vec![];
    let mut size = 0;
    for i in items.iter().rev() {
        let (b, text) = (&i.body, i.body["text"].as_str().unwrap_or_default());
        let line = match i.kind.as_str() {
            "user" | "handoff" => format!("User: {text}"),
            "text" if !text.is_empty() => format!("Agent: {text}"),
            "tool" => {
                let what = ["command", "file_path", "pattern", "url"].iter().find_map(|k| b["input"][k].as_str());
                format!("(used {} {})", b["name"].as_str().unwrap_or("a tool"), what.unwrap_or_default())
            }
            _ => continue,
        };
        size += line.len();
        if size > TRANSCRIPT && !lines.is_empty() {
            break;
        }
        lines.push(line.chars().take(TRANSCRIPT).collect::<String>());
    }
    lines.reverse();
    let place = if moved { "on another machine, so its files may not be on yours" } else { "in this folder" };
    format!(
        "<conversation_so_far>\nYou are taking over from another agent {place}. What was said so far:\n\n{}\n</conversation_so_far>",
        lines.join("\n\n")
    )
}

/// Subfolders matching a typed path prefix, starting from `/` when empty or relative.
pub fn complete_folder(prefix: &str) -> Vec<String> {
    let raw = prefix.trim();
    let expanded = if raw.is_empty() {
        "/".to_string()
    } else if raw == "~" {
        let home = std::env::home_dir().unwrap_or_else(|| PathBuf::from("/"));
        let mut s = home.to_string_lossy().into_owned();
        if !s.ends_with('/') {
            s.push('/');
        }
        s
    } else if let Some(rest) = raw.strip_prefix("~/") {
        let home = std::env::home_dir().unwrap_or_else(|| PathBuf::from("/"));
        let base = home.to_string_lossy();
        format!("{}/{}", base.trim_end_matches('/'), rest)
    } else if raw.starts_with('/') {
        raw.to_string()
    } else {
        format!("/{raw}")
    };

    let (dir, needle) = if expanded.ends_with('/') {
        (PathBuf::from(&expanded), "")
    } else {
        let idx = expanded.rfind('/').unwrap_or(0);
        let parent = if idx == 0 { "/" } else { &expanded[..idx] };
        (PathBuf::from(parent), &expanded[idx + 1..])
    };

    let Ok(entries) = std::fs::read_dir(&dir) else {
        return vec![];
    };
    let show_hidden = needle.starts_with('.');
    let needle_lower = needle.to_lowercase();

    let mut found: Vec<(bool, String, String)> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if !show_hidden && name.starts_with('.') {
                return None;
            }
            let lower = name.to_lowercase();
            if !needle.is_empty() && !lower.starts_with(&needle_lower) {
                return None;
            }
            let path = e.path();
            if !path.is_dir() {
                return None;
            }
            Some((!name.starts_with(needle), lower, path.to_string_lossy().into_owned()))
        })
        .collect();

    found.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    found.into_iter().take(50).map(|(_, _, p)| p).collect()
}
