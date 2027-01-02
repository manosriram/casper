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

/// Sends a raw request and returns the whole response.
async fn raw(addr: std::net::SocketAddr, req: String) -> String {
    let mut sock = TcpStream::connect(addr).await.unwrap();
    sock.write_all(req.as_bytes()).await.unwrap();
    let mut out = String::new();
    sock.read_to_string(&mut out).await.unwrap();
    out
}

#[tokio::test]
async fn live_preview_passes_through_once_the_phone_has_the_cookie() {
    // A dev server that says what it was asked and which cookies it got.
    let dev = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = dev.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (mut sock, _) = dev.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let path = req.split_whitespace().nth(1).unwrap_or_default().to_string();
            let cookie = req.lines().find_map(|l| l.strip_prefix("cookie: ").or(l.strip_prefix("Cookie: "))).unwrap_or("none");
            let body = format!("dev:{path} cookie:{cookie}");
            let out = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len());
            sock.write_all(out.as_bytes()).await.unwrap();
        }
    });

    let dir = std::env::temp_dir().join(format!("casper-phone-preview-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let bin = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/bin");
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let m = Manager::new(Store::open(&dir.join("test.db")).unwrap(), Some(path), Box::new(|_| {}));
    let server = Server::start_on(m.clone(), "127.0.0.1:0".parse().unwrap(), CODE.into()).await.unwrap();
    let addr = server.addr;

    // The fake CLI says it back, so the thread mentions the dev server.
    let text = format!("see http://localhost:{port}/app");
    let new = json!({ "folder": dir.to_str().unwrap(), "provider": "claude", "model": "opus", "text": text });
    let (_, thread) = ask(addr, "POST", "/api/threads", CODE, new).await;
    let id = thread["id"].as_i64().unwrap();
    for _ in 0..200 {
        if m.threads().unwrap().iter().any(|t| t.thread.id == id && t.status == casper_core::threads::Status::Idle) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let (status, opened) = ask(addr, "POST", &format!("/api/threads/{id}/preview"), CODE, json!({})).await;
    assert_eq!(status, 200, "{opened}");
    let url = opened["url"].as_str().unwrap();
    let rest = url.strip_prefix("http://").unwrap();
    let (web, path) = rest.split_at(rest.find('/').unwrap());
    let web: std::net::SocketAddr = web.parse().unwrap();
    assert_eq!(path, "/app?casper=K7QM2XPA9DRT");

    let first = raw(web, format!("GET {path} HTTP/1.1\r\n\r\n")).await;
    assert!(first.starts_with("HTTP/1.1 302"), "{first}");
    assert!(first.contains("Location: /app\r\n") && first.contains("Set-Cookie: casper=K7QM2XPA9DRT"), "{first}");

    let page = raw(web, "GET /app HTTP/1.1\r\nCookie: casper=K7QM2XPA9DRT; theirs=1\r\n\r\n".into()).await;
    assert!(page.ends_with("dev:/app cookie:theirs=1"), "casper's cookie stays with casper: {page}");
    let stranger = raw(web, "GET /app HTTP/1.1\r\n\r\n".into()).await;
    assert!(stranger.starts_with("HTTP/1.1 401"), "{stranger}");
    m.shutdown();
}

#[tokio::test]
async fn agents_ask_the_phone_through_the_bridge() {
    let dir = std::env::temp_dir().join(format!("casper-phone-bridge-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let m = Manager::new(Store::open(&dir.join("test.db")).unwrap(), None, Box::new(|_| {}));
    let server = Server::start_on(m.clone(), "127.0.0.1:0".parse().unwrap(), CODE.into()).await.unwrap();
    let addr = server.addr;
    let err = casper_core::phone::ask("sms", &json!({})).await.unwrap_err();
    assert!(err.contains("No phone is answering"), "{err}");

    let mut sock = TcpStream::connect(addr).await.unwrap();
    let req = format!("GET /api/bridge?name=Pixel%209 HTTP/1.1\r\nAuthorization: Bearer {CODE}\r\n\r\n");
    sock.write_all(req.as_bytes()).await.unwrap();
    let mut lines = BufReader::new(sock).lines();
    while lines.next_line().await.unwrap().unwrap() != r#"{"type":"ready"}"# {}
    assert_eq!(casper_core::phone::bridge_name().as_deref(), Some("Pixel 9"));
    assert!(casper_core::phone::offers_bridge());

    let asked = tokio::spawn(async { casper_core::phone::ask("sms", &json!({ "query": "AWS" })).await });
    let ask: Value = loop {
        let line = lines.next_line().await.unwrap().unwrap();
        if line.contains(r#""ask""#) {
            break serde_json::from_str(&line).unwrap();
        }
    };
    assert_eq!((ask["what"].as_str(), ask["args"]["query"].as_str()), (Some("sms"), Some("AWS")));
    let answer = json!({ "result": [{ "from": "AWS", "text": "Your code is 123456" }] });
    let (status, _) = ask_(addr, &format!("/api/bridge/{}", ask["id"]), answer).await;
    assert_eq!(status, 200);
    assert_eq!(asked.await.unwrap().unwrap()[0]["text"], "Your code is 123456");

    drop(lines);
    tokio::time::sleep(Duration::from_millis(100)).await;
    // casper only notices a phone hung up when it next writes to it; a ping does that within 20 seconds.
    m.shutdown();
}

async fn ask_(addr: std::net::SocketAddr, path: &str, body: Value) -> (u16, Value) {
    ask(addr, "POST", path, CODE, body).await
}
