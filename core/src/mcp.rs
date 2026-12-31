//! Shared loopback-only MCP server for casper integrations (Backrest, Immich).
//! Keys stay on this Mac (macOS Keychain); CLIs only see tool results, locally or over an SSH `-R` tunnel.

use base64::Engine as _;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[derive(Clone, Debug, Serialize)]
pub struct IntegrationInfo {
    pub id: String,
    pub name: String,
    pub description: String,
    pub enabled: bool,
    pub url: String,
    pub user: String,
    pub has_secret: bool,
}

#[derive(Clone, Debug)]
pub struct IntegrationConfig {
    pub enabled: bool,
    pub url: String,
    pub user: String,
    pub secret: Option<String>,
}

/// Live handle to the running loopback MCP server.
#[derive(Clone)]
pub struct McpServer {
    pub port: u16,
    pub token: String,
    configs: Arc<RwLock<HashMap<String, IntegrationConfig>>>,
}

impl McpServer {
    /// Starts the loopback MCP HTTP server on `127.0.0.1:0` with a random bearer token.
    pub async fn start(initial: HashMap<String, IntegrationConfig>) -> Result<Self, String> {
        let listener = TcpListener::bind("127.0.0.1:0").await.map_err(|e| format!("MCP bind failed: {e}"))?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let token = random_token();
        let configs = Arc::new(RwLock::new(initial));
        let server = Self { port, token: token.clone(), configs: configs.clone() };

        tokio::spawn(async move {
            let client = reqwest::Client::builder().timeout(Duration::from_secs(20)).build().unwrap_or_default();
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { continue };
                let (tok, cfgs, http) = (token.clone(), configs.clone(), client.clone());
                tokio::spawn(async move {
                    let _ = handle_conn(&mut sock, &tok, &cfgs, &http).await;
                });
            }
        });
        Ok(server)
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/mcp", self.port)
    }

    pub fn has_enabled(&self) -> bool {
        self.configs
            .read()
            .map(|c| c.values().any(|v| v.enabled && !v.url.trim().is_empty()))
            .unwrap_or(false)
    }

    pub fn set_config(&self, id: &str, cfg: IntegrationConfig) {
        if let Ok(mut map) = self.configs.write() {
            map.insert(id.to_string(), cfg);
        }
    }

    pub async fn test(&self, id: &str) -> Result<String, String> {
        let cfg = self
            .configs
            .read()
            .ok()
            .and_then(|m| m.get(id).cloned())
            .ok_or_else(|| format!("Unknown integration: {id}"))?;
        let client = reqwest::Client::builder().timeout(Duration::from_secs(12)).build().map_err(|e| e.to_string())?;
        match id {
            "backrest" => test_backrest(&client, &cfg).await,
            "immich" => test_immich(&client, &cfg).await,
            _ => Err(format!("Unknown integration: {id}")),
        }
    }
}

pub fn known_integrations() -> [(&'static str, &'static str, &'static str); 2] {
    [
        ("backrest", "Backrest", "Read-only homelab backup status and recent failure reports."),
        ("immich", "Immich", "Search your photo library by people, scene description, or date."),
    ]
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

fn random_token() -> String {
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

async fn handle_conn(
    sock: &mut tokio::net::TcpStream,
    token: &str,
    configs: &Arc<RwLock<HashMap<String, IntegrationConfig>>>,
    client: &reqwest::Client,
) -> Result<(), ()> {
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
    let method = parts.next().unwrap_or_default();
    let path = parts.next().unwrap_or_default();

    let mut content_len: usize = 0;
    let mut auth = String::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                content_len = v.trim().parse().unwrap_or(0);
            } else if k.eq_ignore_ascii_case("authorization") {
                auth = v.trim().to_string();
            }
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

    if auth != format!("Bearer {token}") {
        write_http(sock, 401, "Unauthorized", &json!({ "error": "Unauthorized" })).await;
        return Ok(());
    }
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
        "tools/list" => Ok(json!({ "tools": list_tools(configs) })),
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or_default();
            let args = &params["arguments"];
            let (text, is_error) = call_tool(name, args, configs, client).await;
            Ok(json!({
                "content": [{ "type": "text", "text": text }],
                "isError": is_error
            }))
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

async fn write_http(sock: &mut tokio::net::TcpStream, status: u16, reason: &str, body: &Value) {
    let bytes = body.to_string();
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bytes}",
        bytes.len()
    );
    let _ = sock.write_all(resp.as_bytes()).await;
}

fn list_tools(configs: &Arc<RwLock<HashMap<String, IntegrationConfig>>>) -> Vec<Value> {
    let map = configs.read().map(|m| m.clone()).unwrap_or_default();
    let mut tools = vec![];
    if map.get("backrest").is_some_and(|c| c.enabled && !c.url.trim().is_empty()) {
        tools.push(json!({
            "name": "backups",
            "description": "Check homelab backups (Backrest/restic): each plan's last run, status, bytes added, next scheduled run, 30-day counts, and latest failure reason. Read-only.",
            "inputSchema": { "type": "object", "properties": {} }
        }));
    }
    if map.get("immich").is_some_and(|c| c.enabled && !c.url.trim().is_empty() && c.secret.as_deref().is_some_and(|s| !s.is_empty())) {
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
    tools
}

async fn call_tool(
    name: &str,
    args: &Value,
    configs: &Arc<RwLock<HashMap<String, IntegrationConfig>>>,
    client: &reqwest::Client,
) -> (String, bool) {
    let cfg = configs.read().ok().and_then(|m| match name {
        "backups" => m.get("backrest").cloned(),
        "photos" => m.get("immich").cloned(),
        _ => None,
    });
    match (name, cfg) {
        ("backups", Some(c)) if c.enabled && !c.url.trim().is_empty() => match run_backrest(client, &c).await {
            Ok(s) => (s, false),
            Err(e) => (format!("Error: {e}"), true),
        },
        ("photos", Some(c)) if c.enabled && !c.url.trim().is_empty() => match run_immich(client, &c, args).await {
            Ok(s) => (s, false),
            Err(e) => (format!("Error: {e}"), true),
        },
        _ => (format!("Tool '{name}' is not enabled in casper Settings → Integrations."), true),
    }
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
    if cfg.url.trim().is_empty() {
        return Err("Enter Backrest's URL first.".into());
    }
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
    if cfg.url.trim().is_empty() {
        return Err("Enter Immich's URL first.".into());
    }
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
