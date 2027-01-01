//! Runs the backend against the fake CLIs in `tests/bin`, and against the real ones with `cargo test -- --ignored`.

use casper_core::agent::Provider;
use casper_core::machines::MachineStatus;
use casper_core::store::{Item, Store};
use casper_core::threads::{Manager, Status, Target, Update};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::oneshot;

struct Casper {
    dir: PathBuf,
    m: Arc<Manager>,
}

impl Drop for Casper {
    fn drop(&mut self) {
        self.m.shutdown();
    }
}

fn fake() -> Option<String> {
    let bin = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/bin");
    Some(format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()))
}

fn to(provider: Provider, handle: &str) -> Target {
    Target { provider, model: handle.into(), handle: handle.into(), machine_id: None }
}

fn launch(dir: &Path, path: Option<String>) -> Casper {
    let m = Manager::new(Store::open(&dir.join("test.db")).unwrap(), path, Box::new(|_| {}));
    Casper { dir: dir.into(), m }
}

fn folder() -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!("casper-test-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.txt"), "hello\n").unwrap();
    dir
}

impl Casper {
    async fn create(&self, model: &str, text: &str) -> i64 {
        self.create_on(Provider::Claude, model, text).await
    }

    async fn create_on(&self, provider: Provider, model: &str, text: &str) -> i64 {
        self.m.create(self.dir.to_str().unwrap(), provider, model, text, vec![], None).await.unwrap().thread.id
    }

    async fn until_text(&self, id: i64, text: &str) {
        for _ in 0..600 {
            if self.items(id).iter().any(|i| i.kind == "text" && i.body["text"].as_str().unwrap().contains(text)) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("never said {text}");
    }

    fn status(&self, id: i64) -> Status {
        self.m.threads().unwrap().iter().find(|t| t.thread.id == id).unwrap().status
    }

    async fn until(&self, id: i64, status: Status) {
        for _ in 0..1200 {
            if self.status(id) == status {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("never became {status:?}, still {:?}", self.status(id));
    }

    fn items(&self, id: i64) -> Vec<Item> {
        let got = Arc::new(Mutex::new(vec![]));
        let g = got.clone();
        self.m
            .open(id, Box::new(move |u| if let Update::Items { items } = u { *g.lock().unwrap() = items }))
            .unwrap();
        got.lock().unwrap().clone()
    }

    fn kinds(&self, id: i64) -> Vec<String> {
        self.items(id).into_iter().map(|i| i.kind).collect()
    }

    fn find(&self, id: i64, kind: &str) -> Item {
        self.items(id).into_iter().rfind(|i| i.kind == kind).unwrap()
    }

    fn starts(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.join("starts.log")).unwrap().lines().map(String::from).collect()
    }
}

#[tokio::test]
async fn streams_a_reply_and_reuses_the_process() {
    let c = launch(&folder(), fake());
    let id = c.create("opus", "one").await;
    c.until(id, Status::Idle).await;
    assert_eq!(c.find(id, "text").body["text"], "You said one");

    let seen = Arc::new(Mutex::new(vec![]));
    let s = seen.clone();
    c.m.open(id, Box::new(move |u| s.lock().unwrap().push(serde_json::to_value(u).unwrap()))).unwrap();
    c.m.send(id, "two", vec![]).await.unwrap();
    c.until(id, Status::Idle).await;
    let seen = seen.lock().unwrap();
    assert_eq!(seen[0]["type"], "items");
    let streamed: String = seen.iter().filter_map(|u| u["delta"].as_str()).collect();
    assert_eq!(streamed, "You said two");
    assert_eq!(c.kinds(id), ["user", "text", "user", "text"], "a sub-agent's tools stay out");
    assert_eq!(c.starts().len(), 1);
}

#[tokio::test]
async fn approve_edits_the_file_and_shows_the_diff() {
    let c = launch(&folder(), fake());
    let id = c.create("opus", "edit").await;
    c.until(id, Status::Permission).await;
    let ask = c.find(id, "permission");
    assert!(ask.open);
    assert_eq!(std::fs::read_to_string(c.dir.join("a.txt")).unwrap(), "hello\n", "nothing changes before the answer");
    c.m.answer(id, ask.id, true).unwrap();
    assert!(c.m.answer(id, ask.id, true).is_err(), "only one answer counts");
    c.until(id, Status::Idle).await;
    assert_eq!(std::fs::read_to_string(c.dir.join("a.txt")).unwrap(), "goodbye\n");
    assert_eq!(c.find(id, "tool").body["patch"][0]["lines"][1], "+goodbye");
    assert_eq!(c.find(id, "permission").body["allowed"], true);
}

#[tokio::test]
async fn deny_leaves_the_file_alone() {
    let c = launch(&folder(), fake());
    let id = c.create("opus", "edit").await;
    c.until(id, Status::Permission).await;
    c.m.answer(id, c.find(id, "permission").id, false).unwrap();
    c.until(id, Status::Idle).await;
    assert_eq!(std::fs::read_to_string(c.dir.join("a.txt")).unwrap(), "hello\n");
    assert_eq!(c.find(id, "tool").body["failed"], true);
}

#[tokio::test]
async fn stop_ends_the_turn_and_keeps_partial_text() {
    let c = launch(&folder(), fake());
    let id = c.create("opus", "hang").await;
    c.until_text(id, "partial").await;
    assert!(c.m.send(id, "more", vec![]).await.is_err(), "one turn at a time");
    c.m.stop(id);
    c.until(id, Status::Idle).await;
    assert!(c.items(id).iter().all(|i| !i.open));
    assert_eq!(c.find(id, "text").body["text"], "partial");
    assert_eq!(c.find(id, "note").body["text"], "Stopped");
    c.m.send(id, "next", vec![]).await.unwrap();
    c.until(id, Status::Idle).await;
    assert_eq!(c.find(id, "text").body["text"], "You said next");
}

#[tokio::test]
async fn resumes_after_a_restart_an_idle_stop_and_a_model_change() {
    let dir = folder();
    let first = launch(&dir, fake());
    let id = first.create("opus", "hang").await;
    first.until_text(id, "partial").await;
    drop(first); // quit in the middle of a turn

    let c = launch(&dir, fake());
    assert_eq!(c.status(id), Status::Idle);
    assert_eq!(c.find(id, "text").body["text"], "partial");
    c.m.send(id, "a", vec![]).await.unwrap();
    c.until(id, Status::Idle).await;
    c.m.reap(Duration::ZERO);
    c.m.send(id, "b", vec![]).await.unwrap();
    c.until(id, Status::Idle).await;
    c.m.set_model(id, "haiku").unwrap();
    c.m.send(id, "c", vec![]).await.unwrap();
    c.until(id, Status::Idle).await;
    let resumed = |m: &str| format!(r#"{{"resumed":"session-1","model":"{m}"}}"#);
    assert_eq!(c.starts()[1..], [resumed("opus"), resumed("opus"), resumed("haiku")]);
}

#[tokio::test]
async fn failures_are_shown_and_the_thread_goes_on() {
    let c = launch(&folder(), fake());
    let id = c.create("opus", "crash").await;
    c.until(id, Status::Idle).await;
    assert_eq!(c.find(id, "note").body["text"], "out of memory");
    c.m.send(id, "fail", vec![]).await.unwrap();
    c.until(id, Status::Idle).await;
    assert_eq!(c.find(id, "note").body["text"], "Claude Code isn't signed in.");
    c.m.send(id, "ok", vec![]).await.unwrap();
    c.until(id, Status::Idle).await;
    assert_eq!(c.find(id, "text").body["text"], "You said ok");
}

#[tokio::test]
async fn a_lost_session_starts_over() {
    let dir = folder();
    let id = {
        let store = Store::open(&dir.join("test.db")).unwrap();
        let id = store.add_thread("t", dir.to_str().unwrap(), Provider::Claude, "opus", None, 1).unwrap();
        store.set_session(id, Some("lost")).unwrap();
        id
    };
    let c = launch(&dir, fake());
    c.m.send(id, "a", vec![]).await.unwrap();
    c.until(id, Status::Idle).await;
    assert!(c.find(id, "note").body["text"].as_str().unwrap().contains("no longer has this conversation"));
    c.m.send(id, "b", vec![]).await.unwrap();
    c.until(id, Status::Idle).await;
    assert_eq!(c.find(id, "text").body["text"], "You said b");
}

#[tokio::test]
async fn bad_input_creates_no_thread() {
    let c = launch(&folder(), fake());
    let dir = c.dir.to_str().unwrap();
    for (folder, model, text) in [("/no/such/folder", "opus", "x"), ("relative", "opus", "x"), (dir, "--resume", "x"), (dir, "opus", " ")] {
        assert!(c.m.create(folder, Provider::Claude, model, text, vec![], None).await.is_err());
    }
    assert!(c.m.threads().unwrap().is_empty());
}

const ACP: [Provider; 2] = [Provider::OpenCode, Provider::Antigravity];

#[tokio::test]
async fn acp_asks_before_an_edit_and_shows_the_diff() {
    for provider in ACP {
        let c = launch(&folder(), fake());
        let id = c.create_on(provider, "x/one", "edit").await;
        c.until(id, Status::Permission).await;
        let ask = c.find(id, "permission");
        assert_eq!(ask.body["name"], "Edit");
        assert_eq!(ask.body["patch"][0]["lines"], serde_json::json!(["-hello", "+goodbye"]));
        assert!(ask.body["patch"][0]["newStart"].is_null(), "a proposal has no line numbers");
        c.m.answer(id, ask.id, true).unwrap();
        c.until(id, Status::Idle).await;
        assert_eq!(std::fs::read_to_string(c.dir.join("a.txt")).unwrap(), "goodbye\n");
        let tool = c.find(id, "tool");
        assert_eq!((&tool.body["input"]["file_path"], &tool.body["patch"][0]["newStart"]), (&"a.txt".into(), &1.into()));
        assert_eq!(c.kinds(id), ["user", "text", "tool", "permission", "text"]);
        assert_eq!(c.find(id, "text").body["text"], "All done with x/one");

        c.m.send(id, "edit", vec![]).await.unwrap();
        c.until(id, Status::Permission).await;
        c.m.answer(id, c.find(id, "permission").id, false).unwrap();
        c.until(id, Status::Idle).await;
        assert_eq!(c.find(id, "tool").body["failed"], true);
    }
}

#[tokio::test]
async fn acp_stops_during_a_turn_a_question_and_the_start() {
    let c = launch(&folder(), fake());
    let id = c.create_on(Provider::OpenCode, "x/one", "hang").await;
    c.until_text(id, "partial").await;
    c.m.stop(id);
    c.until(id, Status::Idle).await;
    assert_eq!(c.find(id, "note").body["text"], "Stopped");

    c.m.send(id, "edit", vec![]).await.unwrap();
    c.until(id, Status::Permission).await;
    c.m.stop(id);
    c.until(id, Status::Idle).await;
    assert!(c.items(id).iter().all(|i| !i.open));

    let other = c.create_on(Provider::OpenCode, "x/one", "never sent").await;
    c.m.stop(other); // the session isn't up yet
    c.until(other, Status::Idle).await;
    assert_eq!(c.kinds(other), ["user", "note"]);
    c.m.send(other, "hi", vec![]).await.unwrap();
    c.until(other, Status::Idle).await;
    assert_eq!(c.find(other, "text").body["text"], "You said hi");
}

#[tokio::test]
async fn acp_resumes_without_repeating_the_conversation() {
    let dir = folder();
    let first = launch(&dir, fake());
    let id = first.create_on(Provider::Antigravity, "one", "a").await;
    first.until(id, Status::Idle).await;
    drop(first);
    let c = launch(&dir, fake());
    c.m.set_model(id, "two").unwrap();
    c.m.send(id, "b", vec![]).await.unwrap();
    c.until(id, Status::Idle).await;
    assert_eq!(c.kinds(id), ["user", "text", "user", "text"]);
    assert_eq!(c.starts(), ["session/new", "session/resume"]);

    // `resume` fails, `load` replays the conversation.
    std::fs::write(dir.join("no-resume"), "").unwrap();
    c.m.reap(Duration::ZERO);
    c.m.send(id, "c", vec![]).await.unwrap();
    c.until(id, Status::Idle).await;
    assert_eq!(c.kinds(id).len(), 6, "the replay stays out");
    assert_eq!(c.starts()[2..], ["session/resume", "session/load"]);
}

#[tokio::test]
async fn acp_failures_are_explained() {
    let c = launch(&folder(), fake());
    let id = c.create_on(Provider::OpenCode, "bad", "a").await;
    c.until(id, Status::Idle).await;
    assert_eq!(c.find(id, "note").body["text"], "OpenCode can't use bad: Unknown model");
    c.m.set_model(id, "good").unwrap();
    c.m.send(id, "a", vec![]).await.unwrap();
    c.until(id, Status::Idle).await;
    assert_eq!(c.find(id, "text").body["text"], "You said a");

    std::fs::write(c.dir.join("signed-out"), "").unwrap();
    let id = c.create_on(Provider::Antigravity, "one", "a").await;
    c.until(id, Status::Idle).await;
    assert_eq!(c.find(id, "note").body["text"], "Antigravity isn't signed in.");
}

#[tokio::test]
async fn hand_over_opens_a_linked_thread_that_knows_the_conversation() {
    let c = launch(&folder(), fake());
    let from = c.create_on(Provider::OpenCode, "x/one", "the word is tangerine").await;
    c.until(from, Status::Idle).await;
    let child = c.m.hand_over(from, vec![to(Provider::Claude, "opus")], "carry on").await.unwrap();
    let id = child.thread.id;
    assert_eq!((child.thread.parent, child.thread.title.as_str()), (Some(from), "carry on"));
    c.until(id, Status::Idle).await;
    assert_eq!(c.find(id, "user").body["text"], "carry on", "the transcript isn't shown");
    let got = c.find(id, "text").body["text"].as_str().unwrap().to_string();
    assert!(got.contains("User: the word is tangerine") && got.contains("Agent: You said") && got.ends_with("carry on"));
    let card = c.find(from, "handoff");
    assert_eq!((&card.body["thread"], &card.body["text"]), (&id.into(), &"carry on".into()));
    let all = c.m.threads().unwrap();
    assert!(all.iter().find(|t| t.thread.id == id).unwrap().last.is_some());
    assert!(c.m.hand_over(from, vec![to(Provider::Claude, "opus")], " ").await.is_err());
    assert_eq!(c.m.threads().unwrap().len(), 2);

    // One that fails says so on its card.
    std::fs::write(c.dir.join("signed-out"), "").unwrap();
    let id = c.m.hand_over(from, vec![to(Provider::Antigravity, "one")], "go on").await.unwrap().thread.id;
    c.until(id, Status::Idle).await;
    let card = c.m.threads().unwrap().into_iter().find(|t| t.thread.id == id).unwrap();
    assert!(card.failed && card.last.unwrap().ends_with("isn't signed in."));
}

#[tokio::test]
async fn an_agent_gives_jobs_and_answers_with_the_results() {
    let c = launch(&folder(), fake());
    let dir = c.dir.to_str().unwrap().to_string();
    let two = || vec![to(Provider::OpenCode, "glm"), to(Provider::Antigravity, "neon")];
    let all = |id, kind: &str| -> Vec<String> {
        c.items(id).iter().filter(|i| i.kind == kind).map(|i| i.body["text"].as_str().unwrap().into()).collect()
    };
    let (said, jobs) = (|id| all(id, "text"), |id| all(id, "handoff"));
    for provider in Provider::ALL {
        // Both at once. It's working until it has both results, and only its own words show.
        let id = c.m.create(&dir, provider, "one", "ask @glm and @neon", two(), None).await.unwrap().thread.id;
        c.until(id, Status::Idle).await;
        let texts = said(id);
        assert_eq!((texts.len(), texts[0].as_str()), (2, "Asking."));
        assert!(texts[1].starts_with("Results: ask @glm and @neon"));
        for name in ["glm", "neon"] {
            assert!(texts[1].contains(&format!("<result from=\"{name}\">\nThe job: job for {name}")), "{}", texts[1]);
        }
        let mut asked = jobs(id);
        asked.sort();
        assert_eq!(asked, ["job for glm", "job for neon"]);
        let child = c.find(id, "handoff").body["thread"].as_i64().unwrap();
        assert!(said(child)[0].contains("waits for your result") && said(child)[0].contains("User: ask @glm and @neon"));

        // One after the other, when it wants the first result before it goes on.
        c.m.send(id, "in order: @glm, @neon", two()).await.unwrap();
        c.until(id, Status::Idle).await;
        assert_eq!(jobs(id)[2..], ["job for glm", "job for neon"]);
        assert_eq!(said(id)[2..4], ["Asking.", "Next."]);
        assert!(said(id)[4].contains("<result from=\"neon\">"));

        // Two jobs for the same one are two agents.
        c.m.send(id, "split @glm", two()[..1].to_vec()).await.unwrap();
        c.until(id, Status::Idle).await;
        let parts = c.m.threads().unwrap().into_iter().filter(|t| t.thread.parent == Some(id));
        let mut parts: Vec<_> = parts.map(|t| t.thread.title).filter(|t| t.starts_with("Part")).collect();
        parts.sort();
        assert_eq!(parts, ["Part 1", "Part 2"]);
        let both = said(id).pop().unwrap();
        assert!(both.contains("The job: Part 1") && both.contains("The job: Part 2"));

        // One that does nothing doesn't keep the others from being asked.
        c.m.send(id, "quietly @glm", two()[..1].to_vec()).await.unwrap();
        c.until(id, Status::Idle).await;
        assert_eq!(jobs(id)[6..], ["quietly @glm"]);
        assert!(said(id).last().unwrap().starts_with("Results: quietly @glm"));

        // A name that isn't there fails, and that's a result too.
        c.m.send(id, "wrongly @glm", two()[..1].to_vec()).await.unwrap();
        c.until(id, Status::Idle).await;
        assert!(said(id).last().unwrap().contains("It couldn't start: Nobody here is called that. There's glm."));
        c.m.send(id, "thanks", vec![]).await.unwrap();
        c.until(id, Status::Idle).await;
        assert_eq!(said(id).last().unwrap(), "You said thanks");
    }
}

#[tokio::test]
async fn a_message_straight_to_a_model_comes_back_with_its_result() {
    let c = launch(&folder(), fake());
    let from = c.create_on(Provider::OpenCode, "x/one", "the word is tangerine").await;
    c.until(from, Status::Idle).await;
    let ask = "then @opus: @neon writes, @opus approves";
    let both = vec![to(Provider::Antigravity, "neon"), to(Provider::Claude, "opus")];
    let neon = c.m.hand_over(from, both, ask).await.unwrap().thread.id;
    assert_eq!(c.status(from), Status::Working, "it's not done until the result is there");
    c.until(from, Status::Idle).await;
    assert_eq!(c.find(neon, "user").body["text"], ask);
    let got = c.find(neon, "text").body["text"].as_str().unwrap().to_string();
    assert!(got.contains("You are @neon") && got.contains("User: the word is tangerine"));
    let opus = c.find(from, "handoff");
    assert_eq!((&opus.body["text"], &opus.body["asked"]), (&"job for opus".into(), &true.into()));
    assert!(c.find(from, "text").body["text"].as_str().unwrap().contains("<result from=\"opus\">"));
    assert_eq!(c.m.threads().unwrap().len(), 3);
    // What the agent asked for isn't among the user's own messages.
    let t = c.m.threads().unwrap().into_iter().find(|t| t.thread.id == from).unwrap().thread;
    let prompts = |thread, machine, folder: &str| c.m.prompts(thread, machine, folder).unwrap();
    assert_eq!(prompts(Some(from), t.machine_id, &t.folder), [ask, "the word is tangerine"]);
    // A new thread gets those from its own machine and folder.
    assert_eq!(prompts(None, t.machine_id, &t.folder), [ask, "the word is tangerine"]);
    assert!(prompts(None, t.machine_id + 1, &t.folder).is_empty() && prompts(None, t.machine_id, "/").is_empty());
}

#[tokio::test]
async fn jobs_that_are_stopped_deleted_or_fail_are_results_too() {
    let c = launch(&folder(), fake());
    let dir = c.dir.to_str().unwrap().to_string();
    let from = c.create("opus", "one").await;
    c.until(from, Status::Idle).await;
    let last = || c.find(from, "text").body["text"].as_str().unwrap().to_string();

    let slow = async || {
        let id = c.m.hand_over(from, vec![to(Provider::Claude, "opus")], "hang").await.unwrap().thread.id;
        c.until_text(id, "partial").await;
        assert_eq!((c.status(from), c.status(id)), (Status::Working, Status::Working));
        assert!(c.m.send(from, "and?", vec![]).await.is_err(), "it's waiting");
        id
    };
    c.m.stop(slow().await);
    c.until(from, Status::Idle).await;
    assert!(last().contains("The user stopped it") && last().contains("partial"));
    c.m.delete_thread(slow().await).unwrap();
    c.until(from, Status::Idle).await;
    assert!(last().contains("It was ended before it was done."));

    // Stopping the one that waits stops the job.
    let id = slow().await;
    c.m.stop(from);
    c.until(id, Status::Idle).await;
    assert_eq!((c.status(from), c.find(from, "note").body["text"].as_str()), (Status::Idle, Some("Stopped")));
    assert_eq!(c.find(id, "note").body["text"], "Stopped");

    let glm = || vec![to(Provider::OpenCode, "glm")];
    c.m.send(from, "@glm hang", glm()).await.unwrap();
    c.until(from, Status::Working).await;
    c.m.stop(from);
    c.until(from, Status::Idle).await;
    assert_eq!(c.find(from, "note").body["text"], "Stopped. Not passed on to @glm.");

    std::fs::write(c.dir.join("signed-out"), "").unwrap();
    c.m.send(from, "ask @glm", glm()).await.unwrap();
    c.until(from, Status::Idle).await;
    assert!(last().contains("It failed: "), "{}", last());
    let id = c.m.create(&dir, Provider::Antigravity, "one", "a @glm", glm(), None).await.unwrap().thread.id;
    c.until(id, Status::Idle).await;
    assert!(c.find(id, "note").body["text"].as_str().unwrap().ends_with("\nNot passed on to @glm."));
}

#[tokio::test]
async fn thirty_threads_run_at_once() {
    let c = launch(&folder(), fake());
    let mut ids = vec![];
    for i in 0..30 {
        ids.push(c.create_on(Provider::ALL[i % 3], "one", &format!("number {i}")).await);
    }
    for (i, id) in ids.into_iter().enumerate() {
        c.until(id, Status::Idle).await;
        assert_eq!(c.find(id, "text").body["text"], format!("You said number {i}"));
    }
}

#[tokio::test]
async fn lists_what_each_cli_offers() {
    let c = launch(&folder(), fake());
    let found = c.m.providers().await;
    let ids: Vec<Vec<&str>> = found.iter().map(|p| p.models.iter().map(|m| m.id.as_str()).collect()).collect();
    assert_eq!(ids, [vec!["claude-opus-9", "claude-opus-8"], vec!["x/one", "x/two"], vec!["one", "two"]]);
    assert_eq!(found[0].models[0].alias.as_deref(), Some("opus"));
    assert!(found.iter().all(|p| p.version.as_deref() == Some("9.9.9") && p.problem.is_none()));
}

/// A machine whose connections can be cut.
struct Far {
    host: String,
    machine: i64,
}

impl Far {
    fn new(c: &Casper, name: &str) -> Self {
        let host = format!("{name}-{}.ts.net", std::process::id());
        let machine = c.m.add_machine(name, &host, "dev", None, "server").unwrap().id;
        Self { host, machine }
    }

    fn home() -> PathBuf {
        std::env::temp_dir().join("casper-remote-home")
    }

    fn down(&self) -> PathBuf {
        Self::home().join(format!("down-{}", self.host))
    }

    /// Ends the connections there are, and refuses new ones.
    fn cut(&self) {
        std::fs::write(self.down(), "").unwrap();
        let found = std::process::Command::new("pgrep").args(["-f", &format!("ssh-to-{}", self.host)]).output().unwrap();
        let found = String::from_utf8(found.stdout).unwrap();
        assert!(!found.is_empty(), "there's a connection to cut");
        for pid in found.lines() {
            std::process::Command::new("/bin/kill").args(["-9", "--", &format!("-{pid}")]).status().unwrap();
        }
    }

    fn back(&self) {
        std::fs::remove_file(self.down()).unwrap();
    }

    async fn start(&self, c: &Casper, text: &str) -> i64 {
        let dir = c.dir.to_str().unwrap();
        c.m.create(dir, Provider::Claude, "opus", text, vec![], Some(self.machine)).await.unwrap().thread.id
    }
}

/// How many fake CLIs run in `dir`. Nothing else does.
fn running(dir: &Path) -> usize {
    let out = std::process::Command::new("lsof").args(["-a", "-d", "cwd", "-Fn", "-c", "node"]).output().unwrap();
    let name = dir.file_name().unwrap().to_str().unwrap();
    String::from_utf8_lossy(&out.stdout).lines().filter(|l| l.ends_with(name)).count()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_remote_agent_carries_on_without_a_connection() {
    let c = launch(&folder(), fake());
    let far = Far::new(&c, "far");
    let id = far.start(&c, "slow").await;
    c.until_text(id, "one").await;
    far.cut();
    tokio::time::sleep(Duration::from_millis(2500)).await; // it says the rest meanwhile
    assert_eq!(c.status(id), Status::Working, "casper doesn't know yet");
    far.back();
    c.until(id, Status::Idle).await;
    assert_eq!(c.find(id, "text").body["text"], "one two three", "nothing is missing or there twice");

    // What's decided without a connection gets there later, once.
    c.m.send(id, "edit", vec![]).await.unwrap();
    c.until(id, Status::Permission).await;
    far.cut();
    c.m.answer(id, c.find(id, "permission").id, true).unwrap();
    let away = |c: &Casper| c.m.threads().unwrap()[0].away;
    for _ in 0..300 {
        if away(&c) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(away(&c), "after a while, the user hears of it");
    assert_eq!(std::fs::read_to_string(c.dir.join("a.txt")).unwrap(), "hello\n");
    far.back();
    c.until(id, Status::Idle).await;
    assert!(!away(&c));
    assert_eq!(std::fs::read_to_string(c.dir.join("a.txt")).unwrap(), "goodbye\n");
    assert_eq!(c.find(id, "text").body["text"], "All done.");
    assert_eq!(c.starts().len(), 1, "it was the same process all along");
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_agents_are_ended_even_if_that_has_to_wait() {
    let dir = folder();
    let c = launch(&dir, fake());
    let far = Far::new(&c, "farther");
    let id = far.start(&c, "hang").await;
    c.until_text(id, "partial").await;
    far.cut();
    c.m.delete_thread(id).unwrap();
    c.m.sweep().await;
    assert_eq!(running(&dir), 1, "it can't be reached");

    // Not even by the next casper, until the machine is back.
    drop(c);
    let c = launch(&dir, fake());
    far.back();
    c.m.sweep().await;
    assert_eq!(running(&dir), 0);

    // One that stops by itself says why, and quitting ends the others.
    let id = far.start(&c, "crash").await;
    c.until(id, Status::Idle).await;
    assert_eq!(c.find(id, "note").body["text"], "out of memory");
    let id = far.start(&c, "hang").await;
    c.until_text(id, "partial").await;
    assert_eq!(running(&dir), 1);
    c.m.shutdown();
    assert_eq!(running(&dir), 0);
}

#[test]
fn opens_a_database_from_before_other_clis() {
    let file = folder().join("old.db");
    let db = rusqlite::Connection::open(&file).unwrap();
    db.execute_batch(
        "CREATE TABLE threads (id INTEGER PRIMARY KEY, title TEXT NOT NULL, folder TEXT NOT NULL, model TEXT NOT NULL,
            session TEXT, used INTEGER NOT NULL DEFAULT 0);
         CREATE TABLE items (id INTEGER PRIMARY KEY, thread INTEGER NOT NULL, kind TEXT NOT NULL, open INTEGER NOT NULL,
            body TEXT NOT NULL);
         INSERT INTO threads VALUES (1, 'old', '/tmp', 'opus', 's', 3);
         PRAGMA user_version = 1;",
    )
    .unwrap();
    drop(db);
    for _ in 0..2 {
        let t = Store::open(&file).unwrap().threads().unwrap().remove(0);
        assert_eq!((t.title.as_str(), t.provider, t.parent), ("old", Provider::Claude, None));
    }
}

/// Edits, runs a command, stops and resumes with a real CLI, using its signed-in account.
async fn real(provider: Provider, model: &str) {
    let dir = folder();
    let first = launch(&dir, None);
    let ask = "Remember the word tangerine. Read a.txt, then change hello to goodbye in it with your edit tool, not the shell. \
        Then run the shell command `touch b.txt`. Then say done.";
    let id = first.create_on(provider, model, ask).await;
    let mut asked = vec![];
    loop {
        while first.status(id) == Status::Working {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        if first.status(id) == Status::Idle {
            break;
        }
        for i in first.items(id).into_iter().filter(|i| i.kind == "permission" && i.open) {
            asked.push(i.body["name"].as_str().unwrap().to_string());
            first.m.answer(id, i.id, true).unwrap();
        }
    }
    let all = first.items(id);
    let shown = serde_json::to_string_pretty(&all).unwrap();
    assert!(asked.contains(&"Edit".into()) && asked.contains(&"Bash".into()), "asked for {asked:?}\n{shown}");
    assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "goodbye\n");
    assert!(dir.join("b.txt").exists());
    assert!(all.iter().any(|i| i.kind == "tool" && i.body["patch"][0]["lines"][1] == "+goodbye"), "{shown}");
    assert!(all.iter().any(|i| i.kind == "tool" && i.body["input"]["command"] == "touch b.txt"), "{shown}");

    first.m.send(id, "Without any tools, write out the numbers from 1 to 1000, one per line.", vec![]).await.unwrap();
    let asked = first.items(id).last().unwrap().id;
    while !first.items(id).iter().any(|i| i.kind == "text" && i.id > asked && i.open) {
        assert_ne!(first.status(id), Status::Idle);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let since = std::time::Instant::now();
    first.m.stop(id);
    first.until(id, Status::Idle).await;
    assert!(since.elapsed() < Duration::from_secs(7), "it stopped by itself, without being killed");
    assert_eq!(first.find(id, "note").body["text"], "Stopped");
    drop(first);

    let c = launch(&dir, None);
    c.m.send(id, "Which word did I ask you to remember? Answer with only that word.", vec![]).await.unwrap();
    c.until(id, Status::Idle).await;
    let said = c.find(id, "text").body["text"].as_str().unwrap().to_lowercase();
    assert!(said.contains("tangerine"), "{said}");
}

#[tokio::test]
async fn missing_machines_never_suggest_local_folders() {
    let core = launch(&folder(), None);
    assert!(!core.m.complete_folder_on(None, "/").await.is_empty());
    assert!(core.m.complete_folder_on(Some(i64::MAX), "/").await.is_empty());
    assert!(core.m.find_folder(Some(i64::MAX), "/").await.is_err());
}

#[test]
fn folder_completions() {
    use casper_core::threads::complete_folder;

    let root = complete_folder("");
    assert!(!root.is_empty());
    assert_eq!(root, complete_folder("/"));
    assert!(root.iter().all(|p| p.starts_with('/') && !p.starts_with("//") && !p[1..].starts_with('.')));

    let base = folder();
    std::fs::create_dir_all(base.join("alpha")).unwrap();
    std::fs::create_dir_all(base.join("AlphaTwo")).unwrap();
    std::fs::create_dir_all(base.join("beta")).unwrap();
    std::fs::create_dir_all(base.join(".secret")).unwrap();
    std::fs::write(base.join("file.txt"), "hi").unwrap();

    let s = base.to_string_lossy();
    let all = complete_folder(&format!("{s}/"));
    assert_eq!(all, vec![format!("{s}/alpha"), format!("{s}/AlphaTwo"), format!("{s}/beta")]);

    let matched = complete_folder(&format!("{s}/Al"));
    assert_eq!(matched, vec![format!("{s}/AlphaTwo"), format!("{s}/alpha")]);

    let hidden = complete_folder(&format!("{s}/."));
    assert_eq!(hidden, vec![format!("{s}/.secret")]);

    assert!(complete_folder("/definitely-not-a-real-folder-casper").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cli_on_another_machine_is_signed_in_with_the_browser_here() {
    let c = launch(&folder(), fake());
    let m = c.m.add_machine("mini", "signs-in.ts.net", "dev", None, "").unwrap();
    let out = std::env::temp_dir().join("casper-remote-home/signed-out-signs-in.ts.net");
    std::fs::create_dir_all(out.parent().unwrap()).unwrap();
    std::fs::write(&out, "").unwrap();
    let problem = |m: MachineStatus| m.providers.into_iter().find(|p| p.id == Provider::Claude).unwrap().problem;
    assert_eq!(problem(c.m.probe_machine(m.id).await.unwrap()).unwrap(), "Claude Code isn't signed in.");

    // The browser comes back through a port here. If that didn't sign it in, casper says so.
    for (code, works) in [("bad", false), ("good", true)] {
        let (open, page) = oneshot::channel::<String>();
        let browser = async {
            let page = reqwest::Url::parse(&page.await.expect("a page")).unwrap();
            assert_eq!(page.host_str(), Some("claude.com"));
            let back = page.query_pairs().find(|q| q.0 == "redirect_uri").unwrap().1.replace("localhost", "127.0.0.1");
            assert_eq!(reqwest::get(format!("{back}?code={code}")).await.unwrap().text().await.unwrap(), "Signed in");
        };
        let (ready, ()) = tokio::join!(c.m.set_up(m.id, Provider::Claude, None, open), browser);
        match ready {
            Ok(m) => assert!(works && problem(m).is_none()),
            Err(e) => assert!(!works && e.contains("still isn't signed in"), "{e}"),
        }
    }

    // It needs nothing now, so no page opens.
    let (open, page) = oneshot::channel::<String>();
    assert!(c.m.set_up(m.id, Provider::Claude, None, open).await.is_ok() && page.await.is_err());
    c.m.delete_machine(m.id).unwrap();
}

#[tokio::test]
async fn remote_machine_probe_run_and_resume() {
    let dir = folder();
    let c = launch(&dir, fake());

    // Local machine is auto-seeded, and cannot be removed.
    let list = c.m.machines().unwrap();
    assert_eq!(list.len(), 1);
    assert!(list[0].is_local);
    assert!(c.m.delete_machine(list[0].id).is_err());

    // Add an online remote machine (handled by fake tests/bin/ssh) and an offline one.
    let remote = c.m.add_machine("linux-dev", "linux-dev.ts.net", "dev", None, "").unwrap();
    let offline = c.m.add_machine("sleepy-box", "offline.ts.net", "dev", Some(2222), "macbook").unwrap();

    let st = c.m.probe_machine(remote.id).await.unwrap();
    assert!(st.online, "remote should be online: {:?}", st.error);
    assert!(!st.machine.icon.is_empty(), "icon should be auto-detected");
    assert_eq!(st.providers.len(), 3);
    assert!(st.providers.iter().all(|p| p.problem.is_none()), "fake CLIs should probe over fake ssh");

    let off = c.m.probe_machine(offline.id).await.unwrap();
    assert!(!off.online);
    assert!(off.error.is_some());

    // Remote folder completion works over fake ssh.
    let sub = dir.join("remote-proj");
    std::fs::create_dir_all(&sub).unwrap();
    let hits = c.m.complete_folder_on(Some(remote.id), &format!("{}/rem", dir.display())).await;
    assert_eq!(hits, vec![sub.to_string_lossy().to_string()]);

    // Only folders that are there count, here and over ssh.
    let full = sub.canonicalize().unwrap().to_string_lossy().to_string();
    for on in [None, Some(remote.id)] {
        assert_eq!(c.m.find_folder(on, &full).await, Ok(full.clone()));
        assert!(c.m.find_folder(on, &format!("{full}/nope")).await.is_err());
        assert!(c.m.find_folder(on, "remote-proj").await.unwrap_err().starts_with("Enter a full path"));
    }
    assert!(c.m.find_folder(Some(remote.id), "~").await.unwrap().ends_with("casper-remote-home"));

    // Run a thread on the remote machine, then simulate a disconnect/restart and resume it.
    let id = c
        .m
        .create(dir.to_str().unwrap(), Provider::Claude, "opus", "hello remote", vec![], Some(remote.id))
        .await
        .unwrap()
        .thread
        .id;
    c.until(id, Status::Idle).await;
    assert!(c.find(id, "text").body["text"].as_str().unwrap().contains("hello remote"));

    // Rename thread works.
    let renamed = c.m.rename_thread(id, "Remote work").unwrap();
    assert_eq!(renamed.thread.title, "Remote work");

    // Simulate connection drop / restart by creating a new Manager on the same DB and sending a follow-up.
    drop(c);
    let c2 = launch(&dir, fake());
    c2.m.send(id, "still there", vec![]).await.unwrap();
    c2.until(id, Status::Idle).await;
    let items = c2.items(id);
    assert!(items.iter().any(|i| i.kind == "text" && i.body["text"].as_str().unwrap_or("").contains("still there")));

    // Delete thread & remote machine cleanly.
    c2.m.delete_thread(id).unwrap();
    assert!(c2.m.threads().unwrap().is_empty());

    // `~` is the home folder there, also for the CLIs that get it without a shell. One that's missing starts nothing.
    let from = c2.create_on(Provider::Claude, "opus", "the word is tangerine").await;
    c2.until(from, Status::Idle).await;
    let there = Target { machine_id: Some(remote.id), ..to(Provider::OpenCode, "linux-dev") };
    let child = c2.m.hand_over(from, vec![there], "ask @linux-dev").await.unwrap().thread;
    assert!(child.folder.starts_with('/') && child.folder.ends_with("casper-remote-home"), "{}", child.folder);
    c2.until(child.id, Status::Idle).await;
    assert!(c2.find(child.id, "text").body["text"].as_str().unwrap().contains("another agent on another machine"));
    c2.m.delete_thread(child.id).unwrap();
    c2.m.delete_thread(from).unwrap();
    let missing = c2.m.create("~/no-such-folder-casper", Provider::Claude, "opus", "hi", vec![], Some(remote.id)).await;
    assert!(missing.err().unwrap().starts_with("Couldn't open ~/no-such-folder-casper on linux-dev"));

    c2.m.delete_machine(remote.id).unwrap();
    c2.m.delete_machine(offline.id).unwrap();
    assert_eq!(c2.m.machines().unwrap().len(), 1);
}

#[tokio::test]
async fn web_search_gives_the_text_of_the_pages_brave_finds() {
    use casper_core::mcp::{IntegrationConfig, McpServer};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let mock = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", mock.local_addr().unwrap());
    tokio::spawn(async move {
        let (mut s, _) = mock.accept().await.unwrap();
        let mut buf = [0u8; 4096];
        let n = s.read(&mut buf).await.unwrap();
        let asked = String::from_utf8_lossy(&buf[..n]).to_lowercase();
        let ok = asked.starts_with("post /res/v1/llm/context") && asked.contains("x-subscription-token: key");
        let (status, body) = if ok {
            (200, r#"{"grounding":{"generic":[{"url":"https://a.dev","title":"A","snippets":["one","two"]}]},"sources":{}}"#)
        } else {
            (400, r#"{"error":{"detail":"wrong request"}}"#)
        };
        let head = format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
        s.write_all(format!("{head}{body}").as_bytes()).await.unwrap();
    });

    let cfg = IntegrationConfig { enabled: true, url, user: String::new(), secret: Some("key".into()) };
    let srv = McpServer::start([("brave".into(), cfg)].into(), tokio::sync::mpsc::unbounded_channel().0).await.unwrap();
    let access = srv.grant(1);
    let call = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"web_search","arguments":{"query":"a"}}});
    let req = reqwest::Client::new().post(srv.url()).bearer_auth(&access.token).json(&call);
    let got: serde_json::Value = req.send().await.unwrap().json().await.unwrap();
    assert_eq!(got["result"]["content"][0]["text"], "## A\nhttps://a.dev\none\n…\ntwo");
}

#[tokio::test]
async fn swiggy_only_hears_of_calls_the_user_approved() {
    use casper_core::mcp::{IntegrationConfig, McpServer};
    use serde_json::{Value, json};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let swiggy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", swiggy.local_addr().unwrap());
    let calls = Arc::new(AtomicU32::new(0));
    let count = calls.clone();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = swiggy.accept().await {
            count.fetch_add(1, Ordering::SeqCst);
            let _ = s.read(&mut [0u8; 4096]).await;
            let body = r#"{"jsonrpc":"2.0","id":1,"result":{"content":[]}}"#;
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            s.write_all((head + body).as_bytes()).await.unwrap();
        }
    });
    let secret = Some(r#"{"access_token":"t"}"#.to_string());
    let cfg = IntegrationConfig { enabled: true, url, user: String::new(), secret };
    let (asks, mut asked) = tokio::sync::mpsc::unbounded_channel();
    let srv = McpServer::start([("swiggy".into(), cfg)].into(), asks).await.unwrap();
    let (one, two) = (srv.grant(1), srv.grant(2));
    assert_ne!(one.token, two.token);
    let (client, home) = (reqwest::Client::new(), srv.url());
    let send = |token: &str, body: Value| client.post(&home).bearer_auth(token).json(&body).send();
    let order = |id: u32| {
        json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": { "name": "swiggy_food_order", "arguments": { "n": id } } })
    };

    let (made, ask) = tokio::join!(send(&two.token, order(1)), async {
        let ask = asked.recv().await.unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 0, "it waits for the user");
        let about = (ask.thread, ask.name.clone(), ask.input.clone());
        ask.answer.send(true).unwrap();
        about
    });
    assert_eq!(ask, (2, "swiggy_food_order".into(), json!({ "n": 1 })));
    assert_eq!(made.unwrap().json::<Value>().await.unwrap()["result"], json!({ "content": [] }));
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    let (denied, _) = tokio::join!(send(&one.token, order(2)), async { asked.recv().await.unwrap().answer.send(false) });
    assert_eq!(denied.unwrap().json::<Value>().await.unwrap()["result"]["isError"], true);

    // Taken back by the agent, but not by another thread's.
    let back = json!({ "jsonrpc": "2.0", "method": "notifications/cancelled", "params": { "requestId": 3 } });
    let (late, _) = tokio::join!(send(&one.token, order(3)), async {
        let mut ask = asked.recv().await.unwrap();
        send(&two.token, back.clone()).await.unwrap();
        assert!(ask.gone.try_recv().is_err_and(|e| e == tokio::sync::oneshot::error::TryRecvError::Empty));
        send(&one.token, back.clone()).await.unwrap();
        assert!(ask.gone.await.is_err());
        assert!(ask.answer.send(true).is_err(), "too late to approve it");
    });
    assert_eq!(late.unwrap().json::<Value>().await.unwrap()["result"]["isError"], true);

    // The agent hangs up.
    let hung = tokio::time::timeout(Duration::from_millis(300), send(&one.token, order(4))).await;
    assert!(hung.is_err());
    assert!(asked.recv().await.unwrap().gone.await.is_err());
    assert_eq!(calls.load(Ordering::SeqCst), 1, "nothing but the approved one got through");

    let token = one.token.clone();
    drop(one);
    assert_eq!(send(&token, order(5)).await.unwrap().status(), 401, "its token ends with the agent");
}

#[tokio::test]
async fn mcp_server_auth_and_backrest_tool() {
    use casper_core::mcp::{IntegrationConfig, McpServer};
    use std::collections::HashMap;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    // Spin up a tiny mock Backrest HTTP server.
    let mock = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mock_port = mock.local_addr().unwrap().port();
    tokio::spawn(async move {
        let body = r#"{"planSummaries":[{"id":"homelab","backupsSuccessLast30days":29,"backupsFailed30days":0,"recentBackups":{"timestampMs":[1735600000000],"status":["STATUS_SUCCESS"]}}]}"#;
        let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        while let Ok((mut s, _)) = mock.accept().await {
            let mut buf = [0u8; 2048];
            let _ = s.read(&mut buf).await;
            let _ = s.write_all(resp.as_bytes()).await;
        }
    });

    let mut cfg = HashMap::new();
    cfg.insert(
        "backrest".into(),
        IntegrationConfig {
            enabled: true,
            url: format!("http://127.0.0.1:{mock_port}"),
            user: String::new(),
            secret: None,
        },
    );
    let srv = McpServer::start(cfg, tokio::sync::mpsc::unbounded_channel().0).await.unwrap();
    let access = srv.grant(1);
    let client = reqwest::Client::new();

    // Missing token is rejected with 401.
    let unauth = client
        .post(srv.url())
        .json(&serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status().as_u16(), 401);

    // tools/list returns `backups`.
    let listed: serde_json::Value = client
        .post(srv.url())
        .header("Authorization", format!("Bearer {}", access.token))
        .json(&serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(listed["result"]["tools"][0]["name"], "backups");

    // tools/call runs Backrest summary report.
    let called: serde_json::Value = client
        .post(srv.url())
        .header("Authorization", format!("Bearer {}", access.token))
        .json(&serde_json::json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"backups","arguments":{}}}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let text = called["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("homelab") && text.contains("29 worked"), "{text}");
}

#[tokio::test]
#[ignore]
async fn real_claude() {
    real(Provider::Claude, "haiku").await;
}

#[tokio::test]
#[ignore]
async fn real_opencode() {
    real(Provider::OpenCode, "opencode-go/glm-5.3-flash").await;
}

#[tokio::test]
#[ignore]
async fn real_antigravity() {
    real(Provider::Antigravity, "gemini-4-neon-low").await;
}

#[tokio::test]
#[ignore]
async fn real_models() {
    let c = launch(&folder(), None);
    for p in c.m.providers().await {
        println!("{} {:?} {} models, {:?}", p.name, p.version, p.models.len(), p.problem);
        assert!(p.problem.is_none() && p.version.is_some() && p.models.len() > 2);
    }
}
