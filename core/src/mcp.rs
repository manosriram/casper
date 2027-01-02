//! Shared loopback-only MCP server for casper integrations.
//! Keys stay on this Mac (macOS Keychain); CLIs only see tool results, locally or over an SSH `-R` tunnel.

use crate::{mail, swiggy};
use base64::Engine as _;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot};

/// Something that's typed in Settings.
#[derive(Debug)]
pub struct Field {
    pub label: &'static str,
    /// What it looks like.
    pub hint: &'static str,
    pub required: bool,
}

/// A service casper can connect to, and what it needs for that.
#[derive(Debug)]
pub struct Integration {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    /// What its address looks like, if the user has one of their own.
    pub address: Option<&'static str>,
    pub user: Option<Field>,
    pub secret: Field,
    /// Whether the secret comes from a sign-in with the browser.
    pub sign_in: bool,
}

pub static INTEGRATIONS: [Integration; 5] = [
    Integration {
        id: "backrest",
        name: "Backrest",
        description: "Read-only homelab backup status and recent failure reports.",
        address: Some("http://100.x.y.z:9898"),
        user: Some(Field { label: "Username (optional)", hint: "admin", required: false }),
        secret: Field { label: "Password (optional)", hint: "Enter password", required: false },
        sign_in: false,
    },
    Integration {
        id: "immich",
        name: "Immich",
        description: "Search your photo library by people, scene description, or date.",
        address: Some("http://100.x.y.z:2283"),
        user: None,
        secret: Field { label: "API key", hint: "Enter key", required: true },
        sign_in: false,
    },
    Integration {
        id: "email",
        name: "Email",
        description: "Search and read your mail over IMAP. Nothing is sent, moved or marked as read. Gmail and iCloud \
            need an app password.",
        address: Some("imap.gmail.com"),
        user: Some(Field { label: "Email address", hint: "you@example.com", required: true }),
        secret: Field { label: "Password", hint: "Enter app password", required: true },
        sign_in: false,
    },
    Integration {
        id: "brave",
        name: "Brave Search",
        description: "Search the web and get the matching parts of the pages. Needs a key from \
            api-dashboard.search.brave.com.",
        address: None,
        user: None,
        secret: Field { label: "API key", hint: "Enter key", required: true },
        sign_in: false,
    },
    Integration {
        id: "swiggy",
        name: "Swiggy",
        description: "Order food and groceries, and book tables and events. Agents ask before every step.",
        address: None,
        user: None,
        secret: Field { label: "Sign-in", hint: "", required: true },
        sign_in: true,
    },
];

impl Integration {
    pub fn find(id: &str) -> Result<&'static Self, String> {
        let kind = id.split(':').next().unwrap_or_default();
        INTEGRATIONS.iter().find(|i| i.id == kind).ok_or_else(|| format!("Unknown integration: {id}"))
    }

    /// Whether there can be several of it. The ones after the first have ids like `email:2`.
    pub fn several(&self) -> bool {
        self.id == "email"
    }

    /// What's still missing before it can be used.
    pub fn missing(&self, url: &str, user: &str, has_secret: bool) -> Option<&'static str> {
        let user_missing = self.user.as_ref().filter(|u| u.required && user.trim().is_empty());
        match () {
            () if self.address.is_some() && url.trim().is_empty() => Some("address"),
            () if user_missing.is_some() => user_missing.map(|u| u.label),
            () if self.secret.required && !has_secret => Some(self.secret.label),
            () => None,
        }
    }

    fn ready(&self, c: &IntegrationConfig) -> bool {
        let has_secret = c.secret.as_deref().is_some_and(|s| !s.is_empty());
        c.enabled && self.missing(&c.url, &c.user, has_secret).is_none()
    }
}

#[derive(Clone, Debug)]
pub struct IntegrationInfo {
    pub kind: &'static Integration,
    pub id: String,
    pub enabled: bool,
    pub url: String,
    pub user: String,
    pub has_secret: bool,
}

impl IntegrationInfo {
    /// One that isn't set up yet.
    pub fn new(kind: &'static Integration, id: String) -> Self {
        Self { kind, id, enabled: false, url: String::new(), user: String::new(), has_secret: false }
    }
}

#[derive(Clone, Debug)]
pub struct IntegrationConfig {
    pub enabled: bool,
    pub url: String,
    pub user: String,
    pub secret: Option<String>,
}

/// A tool call that waits for the user, whatever the agent's CLI already asked. Without an answer, it isn't made.
pub struct Ask {
    pub thread: i64,
    pub name: String,
    pub input: Value,
    pub answer: oneshot::Sender<bool>,
    /// Ends when the agent no longer waits for it.
    pub gone: oneshot::Receiver<()>,
}

/// Lets the agent of one thread in, until it's dropped.
pub struct Access {
    pub token: String,
    threads: Arc<RwLock<HashMap<String, i64>>>,
}

impl Drop for Access {
    fn drop(&mut self) {
        self.threads.write().unwrap_or_else(PoisonError::into_inner).remove(&self.token);
    }
}

/// Calls that wait for the user, by thread and request id. Without its sender, a call is taken back.
type Waiting = HashMap<(i64, String), oneshot::Sender<()>>;

/// Live handle to the running loopback MCP server.
#[derive(Clone)]
pub struct McpServer {
    pub port: u16,
    /// The thread each token is for.
    threads: Arc<RwLock<HashMap<String, i64>>>,
    asks: mpsc::UnboundedSender<Ask>,
    waiting: Arc<Mutex<Waiting>>,
    configs: Configs,
    /// Swiggy's tools, once all of its servers have listed theirs.
    swiggy: Arc<RwLock<Vec<Value>>>,
}

type Configs = Arc<RwLock<HashMap<String, IntegrationConfig>>>;

impl McpServer {
    /// Starts the loopback MCP HTTP server on `127.0.0.1:0`. `asks` gets the calls that need the user's approval.
    pub async fn start(
        initial: HashMap<String, IntegrationConfig>,
        asks: mpsc::UnboundedSender<Ask>,
    ) -> Result<Self, String> {
        let listener = TcpListener::bind("127.0.0.1:0").await.map_err(|e| format!("MCP bind failed: {e}"))?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let configs = Arc::new(RwLock::new(initial));
        let server = Self {
            port,
            threads: Arc::default(),
            asks,
            waiting: Arc::default(),
            configs,
            swiggy: Arc::default(),
        };
        let this = server.clone();

        tokio::spawn(async move {
            let client = reqwest::Client::builder().timeout(Duration::from_secs(20)).build().unwrap_or_default();
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { continue };
                let (this, http) = (this.clone(), client.clone());
                tokio::spawn(async move {
                    let _ = handle_conn(&mut sock, &this, &http).await;
                });
            }
        });
        Ok(server)
    }

    /// A token of its own for the agent of a thread.
    pub fn grant(&self, thread: i64) -> Access {
        let token = random_token();
        self.threads.write().unwrap_or_else(PoisonError::into_inner).insert(token.clone(), thread);
        Access { token, threads: self.threads.clone() }
    }

    fn waiting(&self) -> std::sync::MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the user lets a thread make this call. `hung_up` ends when its agent is gone: nobody would hear how the call
    /// went, and the agent might make it again.
    async fn approved(&self, call: (i64, String), name: &str, args: &Value, hung_up: impl Future<Output = ()>) -> bool {
        let (answer, answered) = oneshot::channel();
        let (_waits, gone) = oneshot::channel();
        let (keep, taken_back) = oneshot::channel();
        self.waiting().insert(call.clone(), keep);
        let ask = Ask { thread: call.0, name: name.into(), input: args.clone(), answer, gone };
        let yes = self.asks.send(ask).is_ok()
            && tokio::select! {
                biased;
                () = hung_up => false,
                _ = taken_back => false,
                yes = answered => yes.unwrap_or(false),
            };
        self.waiting().remove(&call);
        yes
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/mcp", self.port)
    }

    pub fn has_enabled(&self) -> bool {
        let all = self.configs.read().unwrap_or_else(PoisonError::into_inner);
        crate::phone::offers_bridge() || all.iter().any(|(id, c)| Integration::find(id).is_ok_and(|i| i.ready(c)))
    }

    pub fn set_config(&self, id: &str, cfg: IntegrationConfig) {
        if let Ok(mut map) = self.configs.write() {
            map.insert(id.to_string(), cfg);
        }
        if let Ok(mut tools) = self.swiggy.write() {
            tools.clear(); // another account can have others
        }
    }

    pub fn remove_config(&self, id: &str) {
        self.configs.write().unwrap_or_else(PoisonError::into_inner).remove(id);
    }

    /// The email accounts that can be used.
    fn accounts(&self) -> Vec<IntegrationConfig> {
        let all = self.configs.read().unwrap_or_else(PoisonError::into_inner);
        let usable = |(id, c): &(&String, &IntegrationConfig)| {
            Integration::find(id).is_ok_and(|i| i.id == "email" && i.ready(c))
        };
        let mut all: Vec<_> = all.iter().filter(usable).map(|(_, c)| c.clone()).collect();
        all.sort_by(|a, b| a.user.cmp(&b.user));
        all
    }

    fn config(&self, id: &str) -> Option<IntegrationConfig> {
        self.configs.read().ok()?.get(id).cloned()
    }

    /// How an integration is set up, if it's on and has all it needs.
    fn ready(&self, id: &str) -> Option<IntegrationConfig> {
        self.config(id).filter(|c| Integration::find(id).is_ok_and(|i| i.ready(c)))
    }

    /// Swiggy's address and sign-in, which is renewed in time.
    async fn swiggy(&self, client: &reqwest::Client, c: IntegrationConfig) -> (String, String) {
        // One at a time, as each renewal replaces the sign-in that the next one needs.
        static RENEWING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let _renewing = RENEWING.lock().await;
        let c = self.config("swiggy").unwrap_or(c);
        let home = if c.url.is_empty() { swiggy::HOME.to_string() } else { c.url.clone() };
        let mut secret = c.secret.clone().unwrap_or_default();
        if let Some(new) = swiggy::renew(client, &home, &secret).await {
            if let Err(e) = set_secret("swiggy", &new) {
                eprintln!("casper: {e}");
            }
            if let Ok(mut map) = self.configs.write() {
                map.insert("swiggy".into(), IntegrationConfig { secret: Some(new.clone()), ..c });
            }
            secret = new;
        }
        (home, secret)
    }

    async fn swiggy_tools(&self, client: &reqwest::Client, c: IntegrationConfig) -> Result<Vec<Value>, (Vec<Value>, String)> {
        let known = self.swiggy.read().map(|t| t.clone()).unwrap_or_default();
        if !known.is_empty() {
            return Ok(known);
        }
        let (home, secret) = self.swiggy(client, c).await;
        let (tools, all) = swiggy::tools(client, &home, &secret).await;
        all.map_err(|e| (tools.clone(), e))?;
        if let Ok(mut known) = self.swiggy.write() {
            known.clone_from(&tools);
        }
        Ok(tools)
    }

    /// Signs in with the browser: `open` gets the page to show. Returns the secret.
    pub async fn sign_in(&self, id: &str, open: oneshot::Sender<String>) -> Result<String, String> {
        if !Integration::find(id)?.sign_in {
            return Err(format!("{id} has no sign-in."));
        }
        let client = reqwest::Client::builder().timeout(Duration::from_secs(20)).build().map_err(|e| e.to_string())?;
        swiggy::sign_in(&client, swiggy::HOME, open).await
    }

    pub async fn test(&self, id: &str) -> Result<String, String> {
        let cfg = self.config(id).ok_or_else(|| format!("Unknown integration: {id}"))?;
        let has_secret = cfg.secret.as_deref().is_some_and(|s| !s.is_empty());
        if let Some(missing) = Integration::find(id)?.missing(&cfg.url, &cfg.user, has_secret) {
            return Err(format!("This is missing: {missing}."));
        }
        let client = reqwest::Client::builder().timeout(Duration::from_secs(12)).build().map_err(|e| e.to_string())?;
        match Integration::find(id)?.id {
            "backrest" => test_backrest(&client, &cfg).await,
            "immich" => test_immich(&client, &cfg).await,
            "email" => mail::run(&cfg, None, &Value::Null).await,
            "brave" => run_brave(&client, &cfg, &json!({ "query": "brave search" })).await.map(|_| "Connected.".into()),
            "swiggy" => match self.swiggy_tools(&client, cfg).await {
                Ok(tools) => Ok(format!("Connected — {} tools.", tools.len())),
                Err((_, e)) => Err(e),
            },
            _ => Err(format!("Unknown integration: {id}")),
        }
    }
}

// ---- OS Keychain helpers (macOS Keychain via `security`, never stored in SQLite) ----

pub fn get_secret(account: &str) -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let out = std::process::Command::new("/usr/bin/security")
            .args(["find-generic-password", "-s", "casper", "-a", account, "-w"])
            .output()
            .ok()?;
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            return (!s.is_empty()).then_some(s);
        }
        None
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = account;
        None
    }
}

pub fn set_secret(account: &str, value: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        if value.is_empty() {
            let _ = std::process::Command::new("/usr/bin/security")
                .args(["delete-generic-password", "-s", "casper", "-a", account])
                .output();
            return Ok(());
        }
        let out = std::process::Command::new("/usr/bin/security")
            .args(["add-generic-password", "-U", "-s", "casper", "-a", account, "-w", value])
            .output()
            .map_err(|e| format!("Couldn't access Keychain: {e}"))?;
        if !out.status.success() {
            return Err(format!("Keychain rejected saving {account}."));
        }
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (account, value);
        Ok(())
    }
}

pub(crate) fn random_token() -> String {
    let mut buf = [0u8; 16];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        use std::io::Read as _;
        let _ = f.read_exact(&mut buf);
    } else {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        buf.copy_from_slice(&nanos.to_le_bytes());
    }
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

// ---- Minimal HTTP/1.1 + MCP JSON-RPC 2.0 handler ----

/// An HTTP/1.1 request, read in full.
pub(crate) struct Request {
    pub method: String,
    pub path: String,
    /// The `Authorization` header.
    pub auth: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

pub(crate) async fn read_request(sock: &mut tokio::net::TcpStream) -> Result<Request, ()> {
    let mut raw = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        let n = sock.read(&mut chunk).await.map_err(|_| ())?;
        if n == 0 {
            return Err(());
        }
        raw.extend_from_slice(&chunk[..n]);
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        if raw.len() > 65_536 {
            return Err(());
        }
    };

    let head = String::from_utf8_lossy(&raw[..header_end]);
    let mut lines = head.lines();
    let req_line = lines.next().unwrap_or_default();
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let path = parts.next().unwrap_or_default().to_string();

    let mut content_len: usize = 0;
    let mut auth = String::new();
    let mut headers = vec![];
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                content_len = v.trim().parse().unwrap_or(0);
            } else if k.eq_ignore_ascii_case("authorization") {
                auth = v.trim().to_string();
            }
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }

    let mut body = raw[header_end + 4..].to_vec();
    while body.len() < content_len && body.len() < 1_048_576 {
        let n = sock.read(&mut chunk).await.map_err(|_| ())?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    Ok(Request { method, path, auth, headers, body })
}

async fn handle_conn(
    sock: &mut tokio::net::TcpStream,
    server: &McpServer,
    client: &reqwest::Client,
) -> Result<(), ()> {
    let Request { method, path, auth, body, .. } = read_request(sock).await?;
    let mut chunk = [0u8; 4096];

    let thread = {
        let threads = server.threads.read().unwrap_or_else(PoisonError::into_inner);
        auth.strip_prefix("Bearer ").and_then(|token| threads.get(token).copied())
    };
    let Some(thread) = thread else {
        write_http(sock, 401, "Unauthorized", &json!({ "error": "Unauthorized" })).await;
        return Ok(());
    };
    if method != "POST" || !path.starts_with("/mcp") {
        write_http(sock, 404, "Not Found", &json!({ "error": "Not found" })).await;
        return Ok(());
    }

    let req: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => {
            write_http(sock, 400, "Bad Request", &json!({ "jsonrpc": "2.0", "error": { "code": -32700, "message": "Invalid JSON" } })).await;
            return Ok(());
        }
    };

    let id = req.get("id").cloned();
    let rpc_method = req["method"].as_str().unwrap_or_default();
    let params = &req["params"];

    if rpc_method == "notifications/cancelled" {
        server.waiting().remove(&(thread, params["requestId"].to_string()));
    }
    if id.is_none() || rpc_method.starts_with("notifications/") {
        let resp = "HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let _ = sock.write_all(resp.as_bytes()).await;
        return Ok(());
    }

    let result = match rpc_method {
        "initialize" => Ok(json!({
            "protocolVersion": "2025-03-26",
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "casper", "version": env!("CARGO_PKG_VERSION") }
        })),
        "tools/list" => Ok(json!({ "tools": list_tools(server, client).await })),
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or_default();
            let none = json!({});
            let args = Some(&params["arguments"]).filter(|a| !a.is_null()).unwrap_or(&none);
            let call = (thread, id.as_ref().unwrap_or(&Value::Null).to_string());
            let hung_up = async { while sock.read(&mut chunk).await.is_ok_and(|n| n > 0) {} };
            Ok(call_tool(name, args, server, client, server.approved(call, name, args, hung_up)).await)
        }
        _ => Err((-32601, format!("Method not found: {rpc_method}"))),
    };

    let payload = match result {
        Ok(res) => json!({ "jsonrpc": "2.0", "id": id, "result": res }),
        Err((code, message)) => json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }),
    };
    write_http(sock, 200, "OK", &payload).await;
    Ok(())
}

pub(crate) async fn write_http(sock: &mut tokio::net::TcpStream, status: u16, reason: &str, body: &Value) {
    let bytes = body.to_string();
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bytes}",
        bytes.len()
    );
    let _ = sock.write_all(resp.as_bytes()).await;
}

async fn list_tools(server: &McpServer, client: &reqwest::Client) -> Vec<Value> {
    let mut tools = vec![];
    if server.ready("backrest").is_some() {
        tools.push(json!({
            "name": "backups",
            "description": "Check homelab backups (Backrest/restic): each plan's last run, status, bytes added, next scheduled run, 30-day counts, and latest failure reason. Read-only.",
            "inputSchema": { "type": "object", "properties": {} }
        }));
    }
    if server.ready("immich").is_some() {
        tools.push(json!({
            "name": "photos",
            "description": "Search the user's Immich photo library by people, scene description, or date range. Read-only.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "people": { "type": "array", "items": { "type": "string" }, "description": "Names of people who must be in the photos" },
                    "query": { "type": "string", "description": "Plain-text description of what's in the photos (e.g. 'beach at sunset')" },
                    "only": { "type": "boolean", "description": "True to match photos containing only the listed people" },
                    "taken_after": { "type": "string", "description": "YYYY-MM-DD" },
                    "taken_before": { "type": "string", "description": "YYYY-MM-DD" },
                    "limit": { "type": "number", "description": "1-30 (default 12)" }
                }
            }
        }));
    }
    let accounts: Vec<String> = server.accounts().into_iter().map(|a| a.user).collect();
    if !accounts.is_empty() {
        let first = tools.len();
        let folder = json!({ "type": "string", "description": "Default INBOX. Gmail has everything in '[Gmail]/All Mail'" });
        tools.push(json!({
            "name": "emails",
            "description": "Search the user's email, newest first. Returns ids to read with `email`. Without arguments, lists the latest. Read-only.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Text anywhere in the email" },
                    "from": { "type": "string", "description": "Part of the sender's name or address" },
                    "subject": { "type": "string", "description": "Part of the subject" },
                    "since": { "type": "string", "description": "YYYY-MM-DD" },
                    "before": { "type": "string", "description": "YYYY-MM-DD" },
                    "unread": { "type": "boolean", "description": "True for unread ones only" },
                    "folder": folder,
                    "limit": { "type": "number", "description": "1-50 (default 20)" }
                }
            }
        }));
        tools.push(json!({
            "name": "email",
            "description": "Read one of the user's emails. Doesn't mark it as read.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "number", "description": "From `emails`" },
                    "folder": folder
                },
                "required": ["id"]
            }
        }));
        if accounts.len() > 1 {
            let account = json!({ "type": "string", "enum": accounts, "description": "`emails` searches all of them without it" });
            for tool in &mut tools[first..] {
                tool["inputSchema"]["properties"]["account"] = account.clone();
            }
            tools[first + 1]["inputSchema"]["required"] = json!(["id", "account"]);
        }
    }
    if server.ready("brave").is_some() {
        tools.push(json!({
            "name": "web_search",
            "description": "Search the web with Brave. Returns the parts of the pages that match, so there's often no need to fetch them.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "At most 600 characters" },
                    "freshness": { "type": "string", "description": "pd, pw, pm or py for the past day, week, month or year, or YYYY-MM-DDtoYYYY-MM-DD" }
                },
                "required": ["query"]
            }
        }));
    }
    if crate::phone::offers_bridge() {
        tools.extend(phone_tools(&crate::phone::bridge_name().unwrap_or("the user's phone".into())));
    }
    if let Some(c) = server.ready("swiggy") {
        tools.extend(server.swiggy_tools(client, c).await.unwrap_or_else(|(some, e)| {
            eprintln!("casper: {e}");
            some
        }));
    }
    tools
}

/// What agents can ask the phone. Nothing here can send or change anything on it.
fn phone_tools(phone: &str) -> Vec<Value> {
    let days = json!({ "type": "number", "description": "How many days back to look (default 7)" });
    let limit = json!({ "type": "number", "description": "1-50 (default 20)" });
    vec![
        json!({
            "name": "phone_sms",
            "description": format!("Read text messages on {phone}, newest first: sender, text and time. Good for sign-in codes and deliveries. Read-only."),
            "inputSchema": { "type": "object", "properties": {
                "query": { "type": "string", "description": "Only messages whose text or sender contains this" },
                "days": days, "limit": limit,
            } }
        }),
        json!({
            "name": "phone_calls",
            "description": format!("Read the call log of {phone}, newest first: who, incoming, outgoing or missed, when and how long. Read-only."),
            "inputSchema": { "type": "object", "properties": {
                "query": { "type": "string", "description": "Only calls whose number or contact name contains this" },
                "days": days, "limit": limit,
            } }
        }),
        json!({
            "name": "phone_notifications",
            "description": format!("Read recent notifications on {phone}, newest first: app, title, text and time. Read-only."),
            "inputSchema": { "type": "object", "properties": {
                "query": { "type": "string", "description": "Only notifications whose app, title or text contains this" },
                "hours": { "type": "number", "description": "How many hours back to look (default 24)" },
                "limit": limit,
            } }
        }),
    ]
}

/// `approved` asks the user, for the tools that need it.
async fn call_tool(
    name: &str,
    args: &Value,
    server: &McpServer,
    client: &reqwest::Client,
    approved: impl Future<Output = bool>,
) -> Value {
    let of = match name {
        "backups" => "backrest",
        "photos" => "immich",
        "web_search" => "brave",
        n if n.starts_with("swiggy_") => "swiggy",
        _ => "",
    };
    let accounts = if matches!(name, "emails" | "email") { server.accounts() } else { vec![] };
    let said = match (of, server.ready(of)) {
        _ if !accounts.is_empty() => mail::call(&accounts, name, args).await,
        _ if name.starts_with("phone_") => crate::phone::ask(&name["phone_".len()..], args)
            .await
            .map(|v| serde_json::to_string_pretty(&v).unwrap_or_default()),
        ("backrest", Some(c)) => run_backrest(client, &c).await,
        ("immich", Some(c)) => run_immich(client, &c, args).await,
        ("brave", Some(c)) => run_brave(client, &c, args).await,
        ("swiggy", Some(_)) if !approved.await => {
            Err("The user didn't approve this, so nothing was done. Don't try it again unless they ask you to.".into())
        }
        ("swiggy", Some(c)) => {
            let (home, secret) = server.swiggy(client, c).await;
            match swiggy::call(client, &home, &secret, name, args).await {
                Ok(result) => return result,
                Err(e) => Err(e),
            }
        }
        _ => Err(format!("Tool '{name}' is not enabled in casper Settings → Integrations.")),
    };
    let (text, failed) = said.map_or_else(|e| (format!("Error: {e}"), true), |s| (s, false));
    json!({ "content": [{ "type": "text", "text": text }], "isError": failed })
}

// ---- Brave Search ----

async fn run_brave(client: &reqwest::Client, cfg: &IntegrationConfig, args: &Value) -> Result<String, String> {
    let query = args["query"].as_str().map(str::trim).filter(|q| !q.is_empty()).ok_or("Provide a query.")?;
    let home = if cfg.url.is_empty() { "https://api.search.brave.com" } else { &cfg.url };
    // Unlike its plain search, this has text from the pages. Both cost the same.
    let mut body = json!({ "q": query });
    if let Some(f) = args["freshness"].as_str().filter(|f| !f.is_empty()) {
        body["freshness"] = f.into();
    }
    let req = client.post(format!("{home}/res/v1/llm/context")).json(&body);
    let req = req.header("X-Subscription-Token", cfg.secret.as_deref().unwrap_or_default());
    let res = req.send().await.map_err(|e| format!("Couldn't reach Brave: {e}"))?;
    let status = res.status();
    let found: Value = res.json().await.map_err(|e| format!("Invalid response from Brave ({status}): {e}"))?;
    if !status.is_success() {
        let why = found["error"]["detail"].as_str().or(found["error"]["code"].as_str()).unwrap_or_default();
        return Err(format!("Brave answered {status}. {why}"));
    }
    let pages = found["grounding"]["generic"].as_array().into_iter().flatten().map(|p| {
        let url = p["url"].as_str().unwrap_or_default();
        let age = found["sources"][url]["age"][1].as_str().map(|d| format!(" ({d})")).unwrap_or_default();
        let parts: Vec<_> = p["snippets"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        format!("## {}{age}\n{url}\n{}", p["title"].as_str().unwrap_or_default(), parts.join("\n…\n"))
    });
    let pages: Vec<_> = pages.collect();
    Ok(if pages.is_empty() { "Nothing found.".into() } else { pages.join("\n\n") })
}

// ---- Backrest (read-only) ----

async fn backrest_post(client: &reqwest::Client, cfg: &IntegrationConfig, method: &str, body: Value) -> Result<Value, String> {
    let base = cfg.url.trim().trim_end_matches('/');
    let mut req = client.post(format!("{base}/v1.Backrest/{method}")).json(&body);
    if !cfg.user.trim().is_empty()
        && let Some(pass) = cfg.secret.as_deref()
        && !pass.is_empty()
    {
        let creds = base64::engine::general_purpose::STANDARD.encode(format!("{}:{pass}", cfg.user.trim()));
        req = req.header("Authorization", format!("Basic {creds}"));
    }
    let res = req.send().await.map_err(|e| format!("Couldn't reach Backrest at {base}: {e}"))?;
    if res.status().as_u16() == 401 || res.status().as_u16() == 403 {
        return Err("Backrest rejected the login. Check username and password in Settings → Integrations.".into());
    }
    if !res.status().is_success() {
        return Err(format!("Backrest answered {}", res.status()));
    }
    res.json::<Value>().await.map_err(|e| format!("Invalid Backrest response: {e}"))
}

async fn test_backrest(client: &reqwest::Client, cfg: &IntegrationConfig) -> Result<String, String> {
    let dash = backrest_post(client, cfg, "GetSummaryDashboard", json!({})).await?;
    let count = dash["planSummaries"].as_array().map_or(0, Vec::len);
    Ok(format!("Connected — {count} backup {}.", if count == 1 { "plan" } else { "plans" }))
}

fn fmt_size(b: f64) -> String {
    if b >= 1e12 {
        format!("{:.1} TB", b / 1e12)
    } else if b >= 1e9 {
        format!("{:.1} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{} MB", (b / 1e6).round() as u64)
    } else {
        format!("{} KB", (b / 1e3).round() as u64)
    }
}

fn fmt_ago(ms: i64, now_ms: i64) -> String {
    let h = ((now_ms - ms).abs() as f64 / 3_600_000.0).round() as i64;
    let s = if h < 1 {
        "under an hour".to_string()
    } else if h < 48 {
        format!("{h}h")
    } else {
        format!("{} days", (h as f64 / 24.0).round() as i64)
    };
    if ms <= now_ms { format!("{s} ago") } else { format!("in {s}") }
}

async fn run_backrest(client: &reqwest::Client, cfg: &IntegrationConfig) -> Result<String, String> {
    let dash = backrest_post(client, cfg, "GetSummaryDashboard", json!({})).await?;
    let plans = dash["planSummaries"].as_array().cloned().unwrap_or_default();
    if plans.is_empty() {
        return Ok("Backrest has no backup plans.".into());
    }
    let now_ms = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
    let mut out = vec![];
    let mut problems = vec![];

    for p in plans {
        let id = p["id"].as_str().unwrap_or("unknown");
        let rb = &p["recentBackups"];
        let ts: Vec<i64> = rb["timestampMs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
            .collect();
        let next = p["nextBackupTimeMs"].as_i64().or_else(|| p["nextBackupTimeMs"].as_str()?.parse().ok()).unwrap_or(0);
        let ok = p["backupsSuccessLast30days"].as_i64().unwrap_or(0);
        let failed = p["backupsFailed30days"].as_i64().unwrap_or(0);
        if ts.is_empty() && next == 0 {
            out.push(format!("- {id}: not scheduled, never run."));
            continue;
        }
        let mut lines = vec![format!("- {id}:")];
        if let Some(&last_ts) = ts.first() {
            let status = rb["status"][0].as_str().unwrap_or("");
            let word = match status {
                "STATUS_SUCCESS" => "worked",
                "STATUS_ERROR" => "FAILED",
                "STATUS_WARNING" => "finished with warnings",
                "STATUS_INPROGRESS" => "running now",
                "STATUS_PENDING" => "waiting to start",
                "STATUS_USER_CANCELLED" => "cancelled",
                _ => status,
            };
            let avg = p["bytesAddedAvg"].as_f64().unwrap_or(0.0);
            let added = if avg > 0.0 { format!("; adds about {} a run", fmt_size(avg)) } else { String::new() };
            lines.push(format!("  Last run: {}, {word}{added}.", fmt_ago(last_ts, now_ms)));
            if status == "STATUS_ERROR" {
                problems.push(format!("{id}'s last run failed"));
            }
        }
        if next > 0 {
            lines.push(format!("  Next run: {}.", fmt_ago(next, now_ms)));
            if next < now_ms - 3_600_000 {
                problems.push(format!("{id} is overdue"));
            }
        } else {
            lines.push("  Not scheduled.".into());
        }
        lines.push(format!("  Last 30 days: {ok} worked, {failed} failed."));

        if let Some(statuses) = rb["status"].as_array()
            && let Some(idx) = statuses.iter().position(|s| s.as_str() == Some("STATUS_ERROR"))
            && let Some(flow) = rb["flowId"][idx].as_str().map(String::from).or_else(|| rb["flowId"][idx].as_i64().map(|n| n.to_string()))
            && let Ok(ops) = backrest_post(client, cfg, "GetOperations", json!({ "selector": { "flowId": flow } })).await
            && let Some(msg) = ops["operations"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|o| o["status"].as_str() == Some("STATUS_ERROR") && o["displayMessage"].as_str().is_some())
                .and_then(|o| o["displayMessage"].as_str())
        {
            let short: String = msg.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(400).collect();
            lines.push(format!("  Latest failure: {short}"));
        }
        out.push(lines.join("\n"));
    }

    let head = if problems.is_empty() {
        "All scheduled backups are on track.".to_string()
    } else {
        format!("Needs attention: {}.", problems.join("; "))
    };
    Ok(std::iter::once(head).chain(out).collect::<Vec<_>>().join("\n"))
}

// ---- Immich (read-only photo search) ----

async fn immich_req(
    client: &reqwest::Client,
    cfg: &IntegrationConfig,
    path: &str,
    body: Option<Value>,
) -> Result<Value, String> {
    let base = cfg.url.trim().trim_end_matches('/');
    let key = cfg.secret.as_deref().filter(|s| !s.is_empty()).ok_or("Immich API key isn't set.")?;
    let url = format!("{base}/api{path}");
    let req = match body {
        Some(b) => client.post(&url).header("x-api-key", key).json(&b),
        None => client.get(&url).header("x-api-key", key),
    };
    let res = req.send().await.map_err(|e| format!("Couldn't reach Immich at {base}: {e}"))?;
    if !res.status().is_success() {
        return Err(format!("Immich answered {}", res.status()));
    }
    res.json::<Value>().await.map_err(|e| format!("Invalid Immich response: {e}"))
}

async fn test_immich(client: &reqwest::Client, cfg: &IntegrationConfig) -> Result<String, String> {
    let res = immich_req(client, cfg, "/people?size=1000&withHidden=false", None).await?;
    let named = res["people"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["name"].as_str().is_some_and(|n| !n.is_empty()))
        .count();
    Ok(format!("Connected — {named} named {}.", if named == 1 { "person" } else { "people" }))
}

async fn run_immich(client: &reqwest::Client, cfg: &IntegrationConfig, args: &Value) -> Result<String, String> {
    let names: Vec<String> = args["people"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from))
        .take(5)
        .collect();
    let query = args["query"].as_str().map(str::trim).unwrap_or("");
    let only = args["only"].as_bool().unwrap_or(false) && !names.is_empty();
    let limit = args["limit"].as_u64().unwrap_or(12).clamp(1, 30) as usize;

    let mut person_ids = vec![];
    for name in &names {
        let encoded: String = name.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
        let found = immich_req(client, cfg, &format!("/search/person?name={encoded}"), None).await?;
        let people = found.as_array().cloned().unwrap_or_default();
        let picked = people
            .iter()
            .find(|p| p["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name)))
            .or_else(|| people.iter().find(|p| p["name"].as_str().is_some_and(|n| !n.is_empty())));
        let Some(id) = picked.and_then(|p| p["id"].as_str()) else {
            return Err(format!("No one called \"{name}\" in Immich."));
        };
        person_ids.push(id.to_string());
    }

    let mut filter = serde_json::Map::new();
    if !person_ids.is_empty() {
        filter.insert("personIds".into(), json!(person_ids));
    }
    if let Some(d) = args["taken_after"].as_str().filter(|s| s.len() == 10) {
        filter.insert("takenAfter".into(), json!(format!("{d}T00:00:00.000Z")));
    }
    if let Some(d) = args["taken_before"].as_str().filter(|s| s.len() == 10) {
        filter.insert("takenBefore".into(), json!(format!("{d}T23:59:59.999Z")));
    }
    if query.is_empty() && person_ids.is_empty() && !filter.contains_key("takenAfter") && !filter.contains_key("takenBefore") {
        return Err("Provide at least people, a query, or a date range.".into());
    }
    filter.insert("size".into(), json!(if only { 200 } else { limit }));
    filter.insert("withExif".into(), json!(true));

    let res = if !query.is_empty() && !only {
        filter.insert("query".into(), json!(query));
        immich_req(client, cfg, "/search/smart", Some(Value::Object(filter))).await?
    } else {
        filter.insert("order".into(), json!("desc"));
        filter.insert("withPeople".into(), json!(true));
        immich_req(client, cfg, "/search/metadata", Some(Value::Object(filter))).await?
    };

    let mut items = res["assets"]["items"].as_array().cloned().unwrap_or_default();
    if only {
        items.retain(|p| p["people"].as_array().map_or(0, Vec::len) == person_ids.len());
        items.truncate(limit);
    }
    if items.is_empty() {
        return Ok("No photos found.".into());
    }
    let lines: Vec<String> = items
        .iter()
        .map(|p| {
            let date = p["localDateTime"].as_str().or_else(|| p["fileCreatedAt"].as_str()).unwrap_or("").chars().take(10).collect::<String>();
            let place = [p["exifInfo"]["city"].as_str(), p["exifInfo"]["country"].as_str()]
                .into_iter()
                .flatten()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(", ");
            let who = p["people"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| x["name"].as_str())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(", ");
            let kind = if p["type"].as_str() == Some("VIDEO") { " (video)" } else { "" };
            let place_s = if place.is_empty() { String::new() } else { format!(", {place}") };
            let who_s = if who.is_empty() { String::new() } else { format!(", with {who}") };
            format!("- {date}{place_s}{who_s}{kind}")
        })
        .collect();
    Ok(format!("Found {} photos:\n{}", items.len(), lines.join("\n")))
}
