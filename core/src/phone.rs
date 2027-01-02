//! What the Android app talks to: threads over plain HTTP and JSON, on this Mac's Tailscale address only.
//!
//! Every request carries the pairing code as a bearer token. `GET /api/events` stays open and sends one JSON object per
//! line: the threads, the items of the thread asked for, then whatever changes.
//!
//! Device Bridge: the phone keeps `GET /api/bridge` open while it's willing to answer. casper sends questions about its
//! texts, calls and notifications down it, for agents to ask through casper's MCP server, and the phone posts the answers.
//!
//! Live Preview has a port of its own, one above, that passes everything on to the dev server last opened. A web view
//! can't add a header to each request, so the first one has the code in its query, and casper answers with a cookie.

use crate::agent::Provider;
use crate::mcp::{Request, get_secret, read_request, set_secret, write_http};
use crate::preview::said;
use crate::threads::{Manager, Pushed, Status, Summary, Update};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, mpsc, oneshot, watch};

pub const PORT: u16 = 7420;
/// The Keychain account the pairing code is kept under.
const ACCOUNT: &str = "phone";
/// Letters and digits that can't be read as one another.
const ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";

/// The running server. Dropping it stops the server and every connection to it.
pub struct Server {
    pub addr: SocketAddr,
    pub code: String,
    _stop: watch::Sender<()>,
}

/// What every connection needs.
struct Shared {
    core: Arc<Manager>,
    /// The code without its dashes.
    token: String,
    /// Where Live Preview is.
    preview_addr: SocketAddr,
    /// The dev server it passes requests on to, such as `http://localhost:5173`.
    preview: Mutex<Option<String>>,
    http: reqwest::Client,
}

impl Server {
    /// Listens on this Mac's Tailscale address, with the code from the Keychain or a new one.
    pub async fn start(core: Arc<Manager>) -> Result<Self, String> {
        let ip = tailscale_ip().ok_or("Tailscale isn't connected on this Mac, so your phone can't reach it.")?;
        let code = match get_secret(ACCOUNT) {
            Some(code) => code,
            None => {
                let code = new_code();
                set_secret(ACCOUNT, &code)?;
                code
            }
        };
        Self::start_on(core, SocketAddr::new(IpAddr::V4(ip), PORT), code).await
    }

    /// Listens on `addr`, taking `code`. Tests use a loopback address.
    pub async fn start_on(core: Arc<Manager>, addr: SocketAddr, code: String) -> Result<Self, String> {
        let bind = |addr: SocketAddr| async move {
            let listener = TcpListener::bind(addr).await.map_err(|e| format!("Couldn't listen on {addr}: {e}"))?;
            let addr = listener.local_addr().map_err(|e| e.to_string())?;
            Ok::<_, String>((listener, addr))
        };
        let (api, addr) = bind(addr).await?;
        let (web, preview_addr) = bind(SocketAddr::new(addr.ip(), if addr.port() == PORT { PORT + 1 } else { 0 })).await?;
        let http = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().map_err(|e| e.to_string())?;
        let token = code.replace('-', "");
        let shared = Arc::new(Shared { core, token, preview_addr, preview: Mutex::default(), http });
        let (stop, stopped) = watch::channel(());
        accept(api, shared.clone(), stopped.clone(), |sock, shared, stopped| async move { serve(sock, &shared, stopped).await });
        accept(web, shared, stopped, |sock, shared, _| async move { proxy(sock, &shared).await });
        Ok(Self { addr, code, _stop: stop })
    }

    /// Makes a new code, so phones paired before have to pair again.
    pub fn forget() -> Result<(), String> {
        set_secret(ACCOUNT, "")
    }
}

// ---- Device Bridge ----

/// The phone that answers, as the connection it came in on and what it's called.
// ponytail: one phone, for the one server a process has. Key these by phone if there are more.
static BRIDGE: Mutex<Option<(u64, String, mpsc::UnboundedSender<Value>)>> = Mutex::new(None);
type Answer = oneshot::Sender<Result<Value, String>>;
/// Questions without an answer yet, by their id.
static WAITING: Mutex<Option<HashMap<u64, Answer>>> = Mutex::new(None);
static NEXT: AtomicU64 = AtomicU64::new(1);
/// Whether a phone has answered since casper started. Agents only get its tools then, and keep them if it goes away,
/// as they learn their tools when they start.
static SEEN: AtomicBool = AtomicBool::new(false);

pub fn offers_bridge() -> bool {
    SEEN.load(Ordering::Relaxed)
}

/// What the phone that answers is called, if one does right now.
pub fn bridge_name() -> Option<String> {
    BRIDGE.lock().unwrap_or_else(PoisonError::into_inner).as_ref().map(|b| b.1.clone())
}

/// Asks the phone `what` (`sms`, `calls` or `notifications`), and waits a while for its answer.
pub async fn ask(what: &str, args: &Value) -> Result<Value, String> {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let (answer, answered) = oneshot::channel();
    WAITING.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert_default().insert(id, answer);
    let sent = BRIDGE.lock().unwrap_or_else(PoisonError::into_inner).as_ref().map(|b| b.2.send(json!({ "type": "ask", "id": id, "what": what, "args": args })));
    let result = match sent {
        Some(Ok(())) => match tokio::time::timeout(Duration::from_secs(20), answered).await {
            Ok(Ok(said)) => said,
            _ => Err("The phone didn't answer in time.".into()),
        },
        _ => Err("No phone is answering. Turn on Device Bridge in the casper app on the phone.".into()),
    };
    WAITING.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert_default().remove(&id);
    result
}

/// Sends the phone questions until it hangs up or another phone takes over.
async fn bridge(mut sock: TcpStream, name: String, mut stopped: watch::Receiver<()>) {
    let head = "HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n";
    if send(&mut sock, head, &[json!({ "type": "ready" })]).await.is_err() {
        return;
    }
    let (asks, mut asked) = mpsc::unbounded_channel();
    let me = NEXT.fetch_add(1, Ordering::Relaxed);
    *BRIDGE.lock().unwrap_or_else(PoisonError::into_inner) = Some((me, name, asks));
    SEEN.store(true, Ordering::Relaxed);
    let mut ping = tokio::time::interval(Duration::from_secs(20));
    loop {
        let line = tokio::select! {
            _ = stopped.changed() => break,
            _ = ping.tick() => json!({ "type": "ping" }),
            got = asked.recv() => match got { Some(ask) => ask, None => break },
        };
        if send(&mut sock, "", &[line]).await.is_err() {
            break;
        }
    }
    let mut now = BRIDGE.lock().unwrap_or_else(PoisonError::into_inner);
    if now.as_ref().is_some_and(|b| b.0 == me) {
        *now = None;
    }
}

fn answered(id: u64, req: &Request) -> Result<Value, String> {
    let b = body(req);
    let said = match b["error"].as_str() {
        Some(e) => Err(e.to_string()),
        None => Ok(b["result"].clone()),
    };
    let waiting = WAITING.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert_default().remove(&id);
    waiting.ok_or("Nobody waits for this answer any more.")?.send(said).map_err(|_| "Nobody waits for this answer any more.")?;
    Ok(json!({}))
}

/// Takes connections until the server stops, each in a task of its own.
fn accept<F: Future<Output = ()> + Send + 'static>(
    listener: TcpListener,
    shared: Arc<Shared>,
    mut stopped: watch::Receiver<()>,
    each: fn(TcpStream, Arc<Shared>, watch::Receiver<()>) -> F,
) {
    tokio::spawn(async move {
        loop {
            let sock = tokio::select! {
                _ = stopped.changed() => break,
                accepted = listener.accept() => match accepted { Ok((sock, _)) => sock, Err(_) => continue },
            };
            tokio::spawn(each(sock, shared.clone(), stopped.clone()));
        }
    });
}

/// `K7QM-2XPA-9DRT`: about 59 bits, typed on a phone in a few seconds.
fn new_code() -> String {
    let mut bytes = [0u8; 12];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        use std::io::Read as _;
        let _ = f.read_exact(&mut bytes);
    }
    let chars: Vec<char> = bytes.iter().map(|b| ALPHABET[*b as usize % ALPHABET.len()] as char).collect();
    chars.chunks(4).map(|c| c.iter().collect::<String>()).collect::<Vec<_>>().join("-")
}

/// This machine's address in the tailnet, which is in 100.64.0.0/10.
pub fn tailscale_ip() -> Option<Ipv4Addr> {
    let mut found = None;
    // SAFETY: getifaddrs hands us a list we only read, then free.
    unsafe {
        let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut list) != 0 {
            return None;
        }
        let mut at = list;
        while !at.is_null() {
            let addr = (*at).ifa_addr;
            if !addr.is_null() && i32::from((*addr).sa_family) == libc::AF_INET {
                let ip = Ipv4Addr::from(u32::from_be((*addr.cast::<libc::sockaddr_in>()).sin_addr.s_addr));
                if in_tailnet(ip) {
                    found = Some(ip);
                    break;
                }
            }
            at = (*at).ifa_next;
        }
        libc::freeifaddrs(list);
    }
    found
}

fn in_tailnet(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    a == 100 && b & 0xC0 == 64
}

/// Compares in the same time whatever is sent, so the code can't be guessed a letter at a time.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// The code as sent, however it was typed.
fn typed(code: &str) -> String {
    code.replace('-', "").to_uppercase()
}

async fn serve(mut sock: TcpStream, shared: &Shared, stopped: watch::Receiver<()>) {
    let core = &shared.core;
    let Ok(req) = read_request(&mut sock).await else { return };
    if !same(&typed(req.auth.strip_prefix("Bearer ").unwrap_or_default()), &shared.token) {
        return write_http(&mut sock, 401, "Unauthorized", &json!({ "error": "The pairing code is wrong." })).await;
    }
    let (path, query) = req.path.split_once('?').unwrap_or((&req.path, ""));
    let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
    let result = match (req.method.as_str(), parts.as_slice()) {
        ("GET", ["api", "events"]) => {
            let thread = query.split('&').find_map(|q| q.strip_prefix("thread=")).and_then(|t| t.parse().ok());
            return events(sock, core, thread, stopped).await;
        }
        ("GET", ["api", "bridge"]) => {
            let name = query.split('&').find_map(|q| q.strip_prefix("name=")).map(unescape).unwrap_or("Phone".into());
            return bridge(sock, name, stopped).await;
        }
        ("POST", ["api", "bridge", id]) => id.parse().map_err(|_| "No such question.".to_string()).and_then(|id| answered(id, &req)),
        ("GET", ["api", "machines"]) => machines(core).await,
        ("POST", ["api", "threads"]) => create(core, &req).await,
        ("POST", ["api", "threads", id, "preview"]) => match id.parse() {
            Ok(id) => preview(shared, id, &req).await,
            Err(_) => Err("No such thread.".into()),
        },
        ("POST", ["api", "threads", id, what]) => match id.parse() {
            Ok(id) => act(core, id, what, &req).await,
            Err(_) => Err("No such thread.".into()),
        },
        _ => return write_http(&mut sock, 404, "Not Found", &json!({ "error": "Not found" })).await,
    };
    match result {
        Ok(v) => write_http(&mut sock, 200, "OK", &v).await,
        Err(e) => write_http(&mut sock, 400, "Bad Request", &json!({ "error": e })).await,
    }
}

/// `Pixel%209` as `Pixel 9`.
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| s.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(h, 16).ok());
        match (hex, b[i]) {
            (Some(v), _) => (out.push(v), i += 3),
            (None, b'+') => (out.push(b' '), i += 1),
            (None, c) => (out.push(c), i += 1),
        };
    }
    String::from_utf8_lossy(&out).into()
}

fn body(req: &Request) -> Value {
    serde_json::from_slice(&req.body).unwrap_or(Value::Null)
}

fn text<'a>(v: &'a Value, key: &str) -> Result<&'a str, String> {
    v[key].as_str().ok_or_else(|| format!("Missing {key}."))
}

async fn act(core: &Arc<Manager>, id: i64, what: &str, req: &Request) -> Result<Value, String> {
    let b = body(req);
    match what {
        "messages" => core.send(id, text(&b, "text")?, vec![]).await?,
        "answer" => {
            let item = b["item"].as_i64().ok_or("Missing item.")?;
            core.answer(id, item, b["allow"].as_bool().unwrap_or(false))?;
        }
        "stop" => core.stop(id),
        _ => return Err("Not found".into()),
    }
    Ok(json!({}))
}

async fn create(core: &Arc<Manager>, req: &Request) -> Result<Value, String> {
    let b = body(req);
    let provider = Provider::from_id(text(&b, "provider")?).ok_or("No such CLI.")?;
    let (folder, model, said) = (text(&b, "folder")?, text(&b, "model")?, text(&b, "text")?);
    let summary = core.create(folder, provider, model, said, vec![], b["machine"].as_i64()).await?;
    Ok(thread(&summary, &names(core)))
}

/// Opens the dev server of a thread's machine for Live Preview: the port asked for, else the last one the thread
/// mentioned, else one that's listening. Answers with the address the phone loads, code included.
async fn preview(shared: &Shared, id: i64, req: &Request) -> Result<Value, String> {
    let b = body(req);
    let (all, items, _) = shared.core.follow(Some(id))?;
    let machine = all.iter().find(|s| s.thread.id == id).ok_or("No such thread.")?.thread.machine_id;
    let asked = b["port"].as_u64().and_then(|p| u16::try_from(p).ok()).map(|p| (p, b["path"].as_str().unwrap_or("").to_string()));
    let found = || items.unwrap_or_default().iter().rev().find_map(said);
    let (port, path) = match asked.or_else(found) {
        Some(a) => a,
        None => match shared.core.detect_ports(Some(machine)).await.first() {
            Some(&p) => (p, String::new()),
            None => return Err("No dev server is running for this thread yet.".into()),
        },
    };
    let target = shared.core.open_preview(Some(machine), port, &path).await?;
    let base = target.url.find("://").and_then(|at| target.url[at + 3..].find('/').map(|end| at + 3 + end));
    let (base, path) = target.url.split_at(base.unwrap_or(target.url.len()));
    *shared.preview.lock().unwrap_or_else(PoisonError::into_inner) = Some(base.to_string());
    let path = if path.is_empty() { "/" } else { path };
    let sep = if path.contains('?') { '&' } else { '?' };
    let url = format!("http://{}{path}{sep}casper={}", shared.preview_addr, shared.token);
    Ok(json!({ "url": url, "display": target.display }))
}

/// Passes a request on to the dev server, once the phone has the cookie. HMR's web socket doesn't get through.
// ponytail: one preview at a time, for the whole tailnet's one phone. Keep one per phone if there are more.
async fn proxy(mut sock: TcpStream, shared: &Shared) {
    let Ok(req) = read_request(&mut sock).await else { return };
    let (path, query) = req.path.split_once('?').unwrap_or((&req.path, ""));
    let (ours, theirs): (Vec<&str>, Vec<&str>) = query.split('&').filter(|q| !q.is_empty()).partition(|q| q.starts_with("casper="));
    if let Some(code) = ours.first().and_then(|q| q.strip_prefix("casper=")) {
        if !same(&typed(code), &shared.token) {
            return write_http(&mut sock, 401, "Unauthorized", &json!({ "error": "The pairing code is wrong." })).await;
        }
        let back = if theirs.is_empty() { path.to_string() } else { format!("{path}?{}", theirs.join("&")) };
        let head = format!(
            "HTTP/1.1 302 Found\r\nLocation: {back}\r\nSet-Cookie: casper={}; Path=/; HttpOnly; SameSite=Lax\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            shared.token
        );
        let _ = sock.write_all(head.as_bytes()).await;
        return;
    }
    let header = |name: &str| req.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str());
    let cookies: Vec<&str> = header("cookie").unwrap_or_default().split(';').map(str::trim).collect();
    let (ours, theirs): (Vec<&str>, Vec<&str>) = cookies.into_iter().partition(|c| c.starts_with("casper="));
    if !ours.iter().any(|c| same(&typed(&c["casper=".len()..]), &shared.token)) {
        return write_http(&mut sock, 401, "Unauthorized", &json!({ "error": "Open Live Preview from the casper app." })).await;
    }
    let Some(base) = shared.preview.lock().unwrap_or_else(PoisonError::into_inner).clone() else {
        return write_http(&mut sock, 404, "Not Found", &json!({ "error": "No preview is open." })).await;
    };
    let Ok(method) = reqwest::Method::from_bytes(req.method.as_bytes()) else { return };
    let mut out = shared.http.request(method, format!("{base}{}", req.path)).body(req.body.clone());
    let skip = ["host", "connection", "content-length", "cookie", "accept-encoding", "upgrade"];
    for (k, v) in req.headers.iter().filter(|(k, _)| !skip.iter().any(|s| k.eq_ignore_ascii_case(s))) {
        out = out.header(k, v);
    }
    if !theirs.iter().all(|c| c.is_empty()) {
        out = out.header("cookie", theirs.join("; "));
    }
    let answer = match out.send().await {
        Ok(a) => a,
        Err(e) => return write_http(&mut sock, 502, "Bad Gateway", &json!({ "error": format!("The dev server didn't answer: {e}") })).await,
    };
    let mut head = format!("HTTP/1.1 {} {}\r\n", answer.status().as_u16(), answer.status().canonical_reason().unwrap_or(""));
    let drop = ["transfer-encoding", "connection", "content-length", "keep-alive"];
    for (k, v) in answer.headers().iter().filter(|(k, _)| !drop.contains(&k.as_str())) {
        head.push_str(&format!("{k}: {}\r\n", v.to_str().unwrap_or_default()));
    }
    let body = answer.bytes().await.unwrap_or_default();
    head.push_str(&format!("Content-Length: {}\r\nConnection: close\r\n\r\n", body.len()));
    let _ = sock.write_all(head.as_bytes()).await;
    let _ = sock.write_all(&body).await;
}

/// The machines, and the CLIs and models of this one.
// ponytail: models are this Mac's. Ask each machine, as the desktop does, if their CLIs differ.
async fn machines(core: &Arc<Manager>) -> Result<Value, String> {
    let machines = core.machines()?;
    let clis = core.providers().await;
    let clis: Vec<Value> = clis
        .iter()
        .filter(|i| i.problem.is_none())
        .map(|i| json!({ "id": i.id, "name": i.name, "models": i.models.iter().map(|m| json!({ "id": m.id, "name": m.name, "alias": m.alias })).collect::<Vec<_>>() }))
        .collect();
    let machines: Vec<Value> =
        machines.iter().map(|m| json!({ "id": m.id, "name": m.name, "local": m.is_local, "icon": m.icon })).collect();
    Ok(json!({ "machines": machines, "clis": clis }))
}

fn names(core: &Manager) -> HashMap<i64, String> {
    core.machines().unwrap_or_default().into_iter().map(|m| (m.id, m.name)).collect()
}

fn thread(s: &Summary, names: &HashMap<i64, String>) -> Value {
    let t = &s.thread;
    let status = match s.status {
        Status::Permission => "permission",
        Status::Working => "working",
        Status::Idle => "idle",
    };
    json!({
        "id": t.id, "title": t.title, "folder": t.folder, "provider": t.provider, "model": t.model,
        "machine": t.machine_id, "machine_name": names.get(&t.machine_id), "parent": t.parent,
        "status": status, "away": s.away,
    })
}

/// Streams until the phone hangs up, falls behind, or the server stops. The phone then connects again and starts over.
async fn events(mut sock: TcpStream, core: &Arc<Manager>, id: Option<i64>, mut stopped: watch::Receiver<()>) {
    let (all, items, mut news) = match core.follow(id) {
        Ok(f) => f,
        Err(e) => return write_http(&mut sock, 400, "Bad Request", &json!({ "error": e })).await,
    };
    let head = "HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n";
    let mut names = names(core);
    let mut first = vec![json!({ "type": "threads", "threads": all.iter().map(|s| thread(s, &names)).collect::<Vec<_>>() })];
    first.extend(items.map(|items| json!({ "type": "items", "thread": id, "items": items })));
    if send(&mut sock, head, &first).await.is_err() {
        return;
    }
    let mut ping = tokio::time::interval(Duration::from_secs(20));
    loop {
        let line = tokio::select! {
            _ = stopped.changed() => return,
            _ = ping.tick() => json!({ "type": "ping" }),
            got = news.recv() => match got {
                Ok(Pushed::Status(s)) => {
                    if !names.contains_key(&s.thread.machine_id) {
                        names = self::names(core);
                    }
                    json!({ "type": "status", "thread": thread(&s, &names) })
                }
                Ok(Pushed::Update(of, update)) if Some(of) == id => match update {
                    Update::Item { item } => json!({ "type": "item", "thread": of, "item": item }),
                    Update::Text { id: item, delta } => json!({ "type": "text", "thread": of, "id": item, "delta": delta }),
                    Update::Items { .. } => continue,
                },
                Ok(Pushed::Update(..)) => continue,
                Err(broadcast::error::RecvError::Lagged(_)) | Err(broadcast::error::RecvError::Closed) => return,
            },
        };
        if send(&mut sock, "", &[line]).await.is_err() {
            return;
        }
    }
}

async fn send(sock: &mut TcpStream, head: &str, lines: &[Value]) -> std::io::Result<()> {
    let mut out = head.to_string();
    lines.iter().for_each(|l| {
        out.push_str(&l.to_string());
        out.push('\n');
    });
    sock.write_all(out.as_bytes()).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_easy_to_type() {
        let code = new_code();
        assert_eq!(code.len(), 14);
        assert!(code.split('-').all(|g| g.len() == 4 && g.bytes().all(|b| ALPHABET.contains(&b))));
        assert_ne!(code, new_code());
    }

    #[test]
    fn only_the_tailnet_is_the_tailnet() {
        assert!(in_tailnet(Ipv4Addr::new(100, 64, 0, 9)));
        assert!(in_tailnet(Ipv4Addr::new(100, 127, 255, 1)));
        assert!(!in_tailnet(Ipv4Addr::new(100, 128, 0, 1)));
        assert!(!in_tailnet(Ipv4Addr::new(192, 168, 1, 2)));
    }

    #[test]
    fn names_come_unescaped() {
        assert_eq!(unescape("Pixel%209"), "Pixel 9");
        assert_eq!(unescape("Mano%27s+phone"), "Mano's phone");
        assert_eq!(unescape("50%"), "50%");
    }

    #[test]
    fn the_code_must_match() {
        assert!(same("K7QM2XPA9DRT", "K7QM2XPA9DRT"));
        assert!(!same("K7QM2XPA9DRT", "K7QM2XPA9DRX"));
        assert!(!same("K7QM", "K7QM2XPA9DRT"));
    }
}
