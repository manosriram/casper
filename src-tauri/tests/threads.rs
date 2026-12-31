//! Runs the backend against `fake-claude.mjs`, and once against the real CLI (`cargo test -- --ignored`).

use casper_lib::store::{Item, Store};
use casper_lib::threads::{Manager, Status, Update};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct Casper {
    dir: PathBuf,
    m: Arc<Manager>,
}

impl Drop for Casper {
    fn drop(&mut self) {
        self.m.shutdown();
    }
}

fn fake() -> Option<PathBuf> {
    Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fake-claude.mjs"))
}

fn launch(dir: &Path, claude: Option<PathBuf>) -> Casper {
    let m = Manager::new(Store::open(&dir.join("test.db")).unwrap(), claude, Box::new(|_| {}));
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
        self.m.create(self.dir.to_str().unwrap(), model, text).await.unwrap().thread.id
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
    c.m.send(id, "two").await.unwrap();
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
    while !c.items(id).iter().any(|i| i.body["text"] == "partial") {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(c.m.send(id, "more").await.is_err(), "one turn at a time");
    c.m.stop(id);
    c.until(id, Status::Idle).await;
    assert!(c.items(id).iter().all(|i| !i.open));
    assert_eq!(c.find(id, "text").body["text"], "partial");
    assert_eq!(c.find(id, "note").body["text"], "Stopped");
    c.m.send(id, "next").await.unwrap();
    c.until(id, Status::Idle).await;
    assert_eq!(c.find(id, "text").body["text"], "You said next");
}

#[tokio::test]
async fn resumes_after_a_restart_an_idle_stop_and_a_model_change() {
    let dir = folder();
    let first = launch(&dir, fake());
    let id = first.create("opus", "hang").await;
    while !first.items(id).iter().any(|i| i.body["text"] == "partial") {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    drop(first); // quit in the middle of a turn

    let c = launch(&dir, fake());
    assert_eq!(c.status(id), Status::Idle);
    assert_eq!(c.find(id, "text").body["text"], "partial");
    c.m.send(id, "a").await.unwrap();
    c.until(id, Status::Idle).await;
    c.m.reap(Duration::ZERO);
    c.m.send(id, "b").await.unwrap();
    c.until(id, Status::Idle).await;
    c.m.set_model(id, "haiku").unwrap();
    c.m.send(id, "c").await.unwrap();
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
    c.m.send(id, "fail").await.unwrap();
    c.until(id, Status::Idle).await;
    assert_eq!(c.find(id, "note").body["text"], "Not logged in · Please run /login");
    c.m.send(id, "ok").await.unwrap();
    c.until(id, Status::Idle).await;
    assert_eq!(c.find(id, "text").body["text"], "You said ok");
}

#[tokio::test]
async fn a_lost_session_starts_over() {
    let dir = folder();
    let id = {
        let store = Store::open(&dir.join("test.db")).unwrap();
        let id = store.add_thread("t", dir.to_str().unwrap(), "opus").unwrap();
        store.set_session(id, Some("lost")).unwrap();
        id
    };
    let c = launch(&dir, fake());
    c.m.send(id, "a").await.unwrap();
    c.until(id, Status::Idle).await;
    assert!(c.find(id, "note").body["text"].as_str().unwrap().contains("no longer has this conversation"));
    c.m.send(id, "b").await.unwrap();
    c.until(id, Status::Idle).await;
    assert_eq!(c.find(id, "text").body["text"], "You said b");
}

#[tokio::test]
async fn bad_input_creates_no_thread() {
    let c = launch(&folder(), fake());
    let dir = c.dir.to_str().unwrap();
    for (folder, model, text) in [("/no/such/folder", "opus", "x"), ("relative", "opus", "x"), (dir, "gpt", "x"), (dir, "opus", " ")] {
        assert!(c.m.create(folder, model, text).await.is_err());
    }
    assert!(c.m.threads().unwrap().is_empty());
}

/// Uses the signed-in Claude account.
#[tokio::test]
#[ignore]
async fn real_claude_edits_stops_and_resumes() {
    let dir = folder();
    let first = launch(&dir, None);
    let id = first
        .create("haiku", "Remember the word tangerine. Then use the Edit tool to change hello to goodbye in a.txt. No other tools except Read.")
        .await;
    first.until(id, Status::Permission).await;
    first.m.answer(id, first.find(id, "permission").id, true).unwrap();
    first.until(id, Status::Idle).await;
    assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "goodbye\n");
    assert!(first.items(id).iter().any(|i| i.body["patch"][0]["lines"][1] == "+goodbye"));

    first.m.send(id, "Count from 1 to 2000, one number per line, as text.").await.unwrap();
    while !first.items(id).iter().any(|i| i.kind == "text" && i.open) {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let asked = std::time::Instant::now();
    first.m.stop(id);
    first.until(id, Status::Idle).await;
    assert!(asked.elapsed() < Duration::from_secs(7), "it stopped by itself, without being killed");
    assert_eq!(first.find(id, "note").body["text"], "Stopped");
    drop(first);

    let c = launch(&dir, None);
    c.m.send(id, "Which word did I ask you to remember? Answer with only that word.").await.unwrap();
    c.until(id, Status::Idle).await;
    assert!(c.find(id, "text").body["text"].as_str().unwrap().to_lowercase().contains("tangerine"));
}
