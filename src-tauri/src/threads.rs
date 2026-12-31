//! Threads and the CLI processes behind them. Knows nothing about Tauri, so tests can run it against a fake CLI.

use crate::claude::{self, Event};
use crate::store::{Item, Store, Thread};
use serde::Serialize;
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
    stdin: mpsc::UnboundedSender<Value>,
    busy: bool,
    stopping: bool,
    idle_since: Instant,
    text: Option<Item>,
    tools: HashMap<String, Item>,
    /// Unanswered permission requests, by the CLI's request id.
    asks: HashMap<String, Item>,
}

struct State {
    store: Store,
    live: HashMap<i64, Live>,
    open: Option<(i64, Sink)>,
    generation: u64,
}

pub struct Manager {
    state: Mutex<State>,
    on_status: OnStatus,
    /// Set in tests; otherwise found on the login shell's `PATH`.
    claude: Option<PathBuf>,
    path: OnceCell<String>,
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
        if stopped {
            self.add(id, "note", false, json!({ "text": "Stopped" }))?;
        } else if let Some(e) = error {
            let text = if claude::session_lost(&e) {
                self.store.set_session(id, None).map_err(err)?;
                "Claude Code no longer has this conversation. Your next message starts a new one.".into()
            } else {
                e
            };
            self.add(id, "note", false, json!({ "text": text, "error": true }))?;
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
        if matches!(event, Event::TextStart | Event::ToolStarted { .. } | Event::Permission { .. }) {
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
            Event::ToolStarted { id: tool, name, input } => {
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
            Event::Permission { request, tool_id, tool, input, why } => {
                let body = json!({ "tool_id": tool_id, "name": tool, "input": input, "why": why });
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
            Event::Unsupported { request, what } => {
                let _ = l.stdin.send(claude::unsupported(&request, &what));
            }
            Event::TurnEnded { error } => self.finish(id, error)?,
        }
        Ok(())
    }
}

impl Manager {
    pub fn new(store: Store, claude: Option<PathBuf>, on_status: OnStatus) -> Arc<Self> {
        let state = State { store, live: HashMap::new(), open: None, generation: 0 };
        Arc::new(Self { state: Mutex::new(state), on_status, claude, path: OnceCell::new() })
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
            (self.on_status)(Summary { thread, status: s.status(id) });
        }
    }

    pub fn threads(&self) -> Res<Vec<Summary>> {
        let s = self.lock();
        let all = s.store.threads().map_err(err)?;
        Ok(all.into_iter().map(|thread| Summary { status: s.status(thread.id), thread }).collect())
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

    pub async fn create(self: &Arc<Self>, folder: &str, model: &str, text: &str) -> Res<Summary> {
        let folder = resolve(folder)?;
        check_model(model)?;
        let title: String = text.trim().lines().next().unwrap_or_default().chars().take(60).collect();
        let id = self.lock().store.add_thread(&title, &folder, model).map_err(err)?;
        if let Err(e) = self.send(id, text).await {
            let _ = self.lock().store.delete_thread(id);
            return Err(e);
        }
        let s = self.lock();
        Ok(Summary { thread: s.thread(id)?, status: s.status(id) })
    }

    pub async fn send(self: &Arc<Self>, id: i64, text: &str) -> Res<()> {
        let text = text.trim();
        if text.is_empty() {
            return Err("Write a message first.".into());
        }
        let path = self.path().await;
        let mut s = self.lock();
        if s.live.get(&id).is_some_and(|l| l.busy) {
            return Err("Claude Code is still working on the last message.".into());
        }
        if !s.live.contains_key(&id) {
            self.start(&mut s, id, path)?;
        }
        s.add(id, "user", false, json!({ "text": text }))?;
        s.store.touch(id).map_err(err)?;
        if let Some(l) = s.live.get_mut(&id) {
            l.busy = true;
            let _ = l.stdin.send(claude::user(text)); // if the process just died, `exited` ends the turn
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
            let _ = l.stdin.send(claude::answer(&request, allow, &item.body["input"]));
            item.body["allowed"] = allow.into();
            s.close(id, item)
        })
    }

    pub fn stop(self: &Arc<Self>, id: i64) {
        let mut s = self.lock();
        let Some(l) = s.live.get_mut(&id).filter(|l| l.busy && !l.stopping) else { return };
        l.stopping = true;
        let _ = l.stdin.send(claude::interrupt());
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
    }

    fn start(self: &Arc<Self>, s: &mut State, id: i64, path: &str) -> Res<()> {
        let t = s.thread(id)?;
        if !Path::new(&t.folder).is_dir() {
            return Err(format!("The folder {} no longer exists.", t.folder));
        }
        let bin = self.claude.clone().or_else(|| claude::find(path)).ok_or("Claude Code isn't installed on this Mac.")?;
        let mut cmd = Command::new(bin);
        cmd.args(claude::args(&t.model, t.session.as_deref()))
            .current_dir(&t.folder)
            .env("PATH", path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (name, _) in std::env::vars_os() {
            if name.to_str().is_some_and(claude::is_session_var) {
                cmd.env_remove(name);
            }
        }
        own_session(&mut cmd);
        let mut child = cmd.spawn().map_err(|e| format!("Couldn't start Claude Code: {e}"))?;
        let (Some(mut stdin), Some(stdout), Some(mut stderr), Some(pid)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take(), child.id())
        else {
            return Err("Couldn't start Claude Code.".into());
        };

        let (tx, mut rx) = mpsc::unbounded_channel::<Value>();
        tokio::spawn(async move {
            while let Some(m) = rx.recv().await {
                if stdin.write_all(format!("{m}\n").as_bytes()).await.is_err() {
                    break;
                }
            }
        });
        let _ = tx.send(claude::initialize());

        s.generation += 1;
        let generation = s.generation;
        let live = Live {
            generation,
            pid: pid as i32,
            stdin: tx,
            busy: false,
            stopping: false,
            idle_since: Instant::now(),
            text: None,
            tools: HashMap::new(),
            asks: HashMap::new(),
        };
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
            this.exited(id, generation, &said);
        });
        Ok(())
    }

    fn received(&self, id: i64, generation: u64, m: &Value) {
        let mut s = self.lock();
        if s.live.get(&id).is_none_or(|l| l.generation != generation) {
            return;
        }
        self.watch(&mut s, id, |s| {
            for event in claude::parse(m) {
                report(s.handle(id, event));
            }
        });
    }

    fn exited(&self, id: i64, generation: u64, said: &str) {
        let mut s = self.lock();
        if s.live.get(&id).is_none_or(|l| l.generation != generation) {
            return; // casper ended it
        }
        self.watch(&mut s, id, |s| {
            let error = if said.is_empty() { "Claude Code stopped unexpectedly." } else { said };
            report(s.finish(id, Some(error.into())));
            s.live.remove(&id);
        });
    }

    /// The login shell's `PATH`. An app started from the Dock only gets the system's.
    pub async fn path(&self) -> &str {
        self.path
            .get_or_init(|| async {
                let fallback = std::env::var("PATH").unwrap_or_default();
                if self.claude.is_some() {
                    return fallback;
                }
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

/// Puts the child in its own session, so its whole process group can be signalled and it never touches our terminal.
fn own_session(cmd: &mut Command) {
    // SAFETY: setsid is async-signal-safe and touches no memory of the parent.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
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

fn check_model(model: &str) -> Res<()> {
    if claude::MODELS.contains(&model) { Ok(()) } else { Err(format!("Unknown model: {model}")) }
}

/// A typed path as a full one. `~` is the home folder.
fn resolve(folder: &str) -> Res<String> {
    let folder = folder.trim();
    let path = match folder.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => {
            std::env::home_dir().unwrap_or_default().join(rest.trim_start_matches('/'))
        }
        _ => PathBuf::from(folder),
    };
    if !path.is_absolute() {
        return Err("Enter a full path, starting with / or ~.".into());
    }
    match path.canonicalize() {
        Ok(p) if p.is_dir() => Ok(p.to_string_lossy().into_owned()),
        _ => Err(format!("There's no folder at {folder}.")),
    }
}
