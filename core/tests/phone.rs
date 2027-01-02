//! The phone's API, against the fake CLIs: pair, start a thread, follow it and answer it.

use casper_core::phone::Server;
use casper_core::store::Store;
use casper_core::threads::Manager;
use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

const CODE: &str = "K7QM-2XPA-9DRT";

async fn ask(addr: std::net::SocketAddr, method: &str, path: &str, code: &str, body: Value) -> (u16, Value) {
    let mut sock = TcpStream::connect(addr).await.unwrap();
    let body = body.to_string();
    let req = format!(
        "{method} {path} HTTP/1.1\r\nAuthorization: Bearer {code}\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    sock.write_all(req.as_bytes()).await.unwrap();
    let mut out = String::new();
    sock.read_to_string(&mut out).await.unwrap();
    let (head, body) = out.split_once("\r\n\r\n").unwrap();
    (head[9..12].parse().unwrap(), serde_json::from_str(body).unwrap())
}

#[tokio::test]
async fn a_phone_follows_and_answers_a_thread() {
    let dir = std::env::temp_dir().join(format!("casper-phone-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.txt"), "hello\n").unwrap();
    let bin = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/bin");
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let m = Manager::new(Store::open(&dir.join("test.db")).unwrap(), Some(path), Box::new(|_| {}));
    let server = Server::start_on(m.clone(), "127.0.0.1:0".parse().unwrap(), CODE.into()).await.unwrap();
    let addr = server.addr;

    let (status, _) = ask(addr, "GET", "/api/machines", "WRONG-CODE-0000", json!(null)).await;
    assert_eq!(status, 401);
    // Typed in lowercase and without dashes, it still counts.
    let (status, machines) = ask(addr, "GET", "/api/machines", "k7qm2xpa9drt", json!(null)).await;
    assert_eq!(status, 200);
    assert_eq!(machines["machines"][0]["local"], true);

    let new = json!({ "folder": dir.to_str().unwrap(), "provider": "claude", "model": "opus", "text": "edit" });
    let (status, thread) = ask(addr, "POST", "/api/threads", CODE, new).await;
    assert_eq!(status, 200, "{thread}");
    let id = thread["id"].as_i64().unwrap();

    let mut sock = TcpStream::connect(addr).await.unwrap();
    let req = format!("GET /api/events?thread={id} HTTP/1.1\r\nAuthorization: Bearer {CODE}\r\n\r\n");
    sock.write_all(req.as_bytes()).await.unwrap();
    let mut lines = BufReader::new(sock).lines();
    let mut next = async || -> Value {
        loop {
            let line = tokio::time::timeout(Duration::from_secs(30), lines.next_line()).await.unwrap().unwrap().unwrap();
            if line.starts_with('{') {
                return serde_json::from_str(&line).unwrap();
            }
        }
    };
    assert_eq!(next().await["type"], "threads");
    assert_eq!(next().await["type"], "items");
    let ask_item = loop {
        let e = next().await;
        if e["type"] == "item" && e["item"]["kind"] == "permission" && e["item"]["open"] == true {
            break e["item"]["id"].as_i64().unwrap();
        }
    };
    let (status, _) = ask(addr, "POST", &format!("/api/threads/{id}/answer"), CODE, json!({ "item": ask_item, "allow": true })).await;
    assert_eq!(status, 200);
    loop {
        let e = next().await;
        if e["type"] == "status" && e["thread"]["id"] == id && e["thread"]["status"] == "idle" {
            break;
        }
    }
    assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "goodbye\n");
    m.shutdown();
}
