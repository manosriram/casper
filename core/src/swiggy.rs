//! Swiggy's MCP servers, behind casper's own. The sign-in stays in the Keychain, so agents never have it.
use crate::mcp::random_token;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use reqwest::{Client, StatusCode, Url};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

pub const HOME: &str = "https://mcp.swiggy.com";
/// What a server's tools start with, as several have tools of the same name, and where it is.
const SERVERS: [(&str, &str); 4] =
    [("swiggy_food_", "food"), ("swiggy_instamart_", "im"), ("swiggy_dineout_", "dineout"), ("swiggy_scenes_", "scenes")];
const AGAIN: &str = "Swiggy has signed you out. Sign in again in Settings → Integrations.";
const DAY: u64 = 24 * 60 * 60;

/// What the Keychain has.
#[derive(Serialize, Deserialize)]
struct Tokens {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    /// When they were issued, in Unix seconds.
    #[serde(default)]
    at: u64,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

async fn tokens(client: &Client, home: &str, body: Value) -> Result<String, String> {
    let res = client.post(format!("{home}/auth/token")).json(&body).send().await;
    let res = res.map_err(|e| format!("Couldn't reach Swiggy: {e}"))?;
    if !res.status().is_success() {
        return Err(format!("Swiggy refused the sign-in ({}).", res.status()));
    }
    let mut new: Tokens = res.json().await.map_err(|e| format!("Invalid sign-in from Swiggy: {e}"))?;
    new.at = now();
    serde_json::to_string(&new).map_err(|e| e.to_string())
}

/// New tokens if it's time for them. They last 5 days at first and 30 once renewed, and can't be renewed after that.
pub async fn renew(client: &Client, home: &str, secret: &str) -> Option<String> {
    let old: Tokens = serde_json::from_str(secret).ok()?;
    if now() < old.at + DAY {
        return None;
    }
    let body = json!({ "grant_type": "refresh_token", "refresh_token": old.refresh_token? });
    // Without new ones, the old ones may still do. If not, the next call says so.
    tokens(client, home, body).await.ok()
}

/// Signs in with the browser: `open` gets the page to show. Returns what to keep in the Keychain.
pub async fn sign_in(client: &Client, home: &str, open: oneshot::Sender<String>) -> Result<String, String> {
    let listener = TcpListener::bind("127.0.0.1:0").await.map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let back = format!("http://localhost:{port}/callback");
    let about = json!({
        "client_name": "casper", "redirect_uris": [back], "token_endpoint_auth_method": "none",
        "grant_types": ["authorization_code", "refresh_token"], "response_types": ["code"],
    });
    let res = client.post(format!("{home}/auth/register")).json(&about).send().await;
    let res = res.and_then(|r| r.error_for_status()).map_err(|e| format!("Couldn't reach Swiggy: {e}"))?;
    let about: Value = res.json().await.map_err(|e| e.to_string())?;
    let id = about["client_id"].as_str().ok_or("Swiggy didn't accept casper as an app.")?;

    let (verifier, state) = (random_token() + &random_token(), random_token());
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(&verifier));
    let query = [
        ("response_type", "code"), ("client_id", id), ("redirect_uri", &back), ("scope", "mcp:tools"),
        ("code_challenge", &challenge), ("code_challenge_method", "S256"), ("state", &state),
    ];
    let page = Url::parse_with_params(&format!("{home}/auth/authorize"), query).map_err(|e| e.to_string())?;
    open.send(page.into()).map_err(|_| "The sign-in was cancelled.")?;
    let wait = tokio::time::timeout(Duration::from_secs(300), came_back(&listener, &state));
    let code = wait.await.map_err(|_| "The sign-in took too long. Try again.")??;
    let body = json!({
        "grant_type": "authorization_code", "code": code, "code_verifier": verifier, "redirect_uri": back, "client_id": id,
    });
    tokens(client, home, body).await
}

/// The code the browser brings back. Anything else that asks gets nothing.
async fn came_back(listener: &TcpListener, state: &str) -> Result<String, String> {
    loop {
        let (mut sock, _) = listener.accept().await.map_err(|e| e.to_string())?;
        let mut buf = vec![0; 8192];
        // A browser can open a connection ahead of time and say nothing on it.
        let read = tokio::time::timeout(Duration::from_secs(2), sock.read(&mut buf)).await;
        let Ok(Ok(n)) = read else { continue };
        let head = String::from_utf8_lossy(&buf[..n]).into_owned();
        let path = head.strip_prefix("GET ").and_then(|h| h.split(' ').next()).unwrap_or_default();
        let url = Url::parse(&format!("http://localhost{path}")).ok().filter(|u| u.path() == "/callback");
        let value = |name| url.as_ref()?.query_pairs().find(|q| q.0 == name).map(|q| q.1.into_owned());
        let ours = value("state").as_deref() == Some(state);
        let (status, text) = match (ours, value("code")) {
            (true, Some(_)) => ("200 OK", "You're signed in. You can close this tab and go back to casper."),
            (true, None) => ("200 OK", "Swiggy didn't sign you in. Go back to casper to try again."),
            _ => ("404 Not Found", "Nothing here."),
        };
        let page = format!(
            "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
            text.len()
        );
        let _ = sock.write_all(page.as_bytes()).await;
        if ours {
            return value("code").ok_or_else(|| "Swiggy didn't sign you in.".into());
        }
    }
}

/// One request to one of the servers, which keep no sessions.
async fn ask(client: &Client, home: &str, secret: &str, server: &str, method: &str, params: Value) -> Result<Value, String> {
    let t: Tokens = serde_json::from_str(secret).map_err(|_| AGAIN)?;
    let req = client.post(format!("{home}/{server}")).bearer_auth(t.access_token);
    let req = req.header("Accept", "application/json, text/event-stream").timeout(Duration::from_secs(60));
    let req = req.json(&json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }));
    let res = req.send().await.map_err(|e| format!("Couldn't reach Swiggy: {e}"))?;
    let status = res.status();
    if status == StatusCode::UNAUTHORIZED || status.as_u16() == 419 {
        return Err(AGAIN.into());
    }
    let body = res.text().await.map_err(|e| format!("Couldn't read Swiggy's answer: {e}"))?;
    let Some(mut answer) = answer(&body) else { return Err(format!("Swiggy answered {status}.")) };
    if answer["error"]["code"] == -32001 {
        return Err(AGAIN.into());
    }
    if let Some(e) = answer["error"]["message"].as_str() {
        return Err(format!("Swiggy: {e}"));
    }
    match answer["result"].take() {
        Value::Null => Err(format!("Swiggy answered {status}.")),
        result => Ok(result),
    }
}

/// The JSON-RPC response, which can come as JSON or as an event after others.
fn answer(body: &str) -> Option<Value> {
    let is = |v: &Value| v.get("result").is_some() || v.get("error").is_some();
    if let Ok(v) = serde_json::from_str(body) {
        return Some(v).filter(is);
    }
    let data = body.lines().filter_map(|l| l.strip_prefix("data:"));
    data.filter_map(|d| serde_json::from_str(d.trim()).ok()).find(is)
}

/// Every server's tools, and whether all of them answered. One after the other, as Swiggy asks for.
pub async fn tools(client: &Client, home: &str, secret: &str) -> (Vec<Value>, Result<(), String>) {
    let (mut all, mut ok) = (vec![], Ok(()));
    for (prefix, server) in SERVERS {
        // The agent waits for this before it starts.
        let asked = tokio::time::timeout(Duration::from_secs(4), ask(client, home, secret, server, "tools/list", json!({})));
        match asked.await.unwrap_or_else(|_| Err("Swiggy took too long to answer.".into())) {
            Ok(mut found) => {
                for mut tool in found["tools"].as_array_mut().map(std::mem::take).unwrap_or_default() {
                    tool["name"] = format!("{prefix}{}", tool["name"].as_str().unwrap_or_default()).into();
                    all.push(tool);
                }
            }
            Err(e) => ok = Err(e),
        }
    }
    (all, ok)
}

/// Never tried twice, as that could order twice.
pub async fn call(client: &Client, home: &str, secret: &str, name: &str, args: &Value) -> Result<Value, String> {
    let server = SERVERS.iter().find_map(|(prefix, server)| Some((name.strip_prefix(prefix)?, server)));
    let (tool, server) = server.ok_or_else(|| format!("Swiggy has no tool called {name}."))?;
    ask(client, home, secret, server, "tools/call", json!({ "name": tool, "arguments": args })).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// Swiggy, as far as its docs say. Remembers what it was asked.
    async fn fake() -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let home = format!("http://{}", listener.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(vec![]));
        let log = asked.clone();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut req = String::new();
                let mut buf = [0; 4096];
                let length = |r: &str| r.to_lowercase().split("content-length: ").nth(1)?.split("\r\n").next()?.parse().ok();
                while req.split_once("\r\n\r\n").is_none_or(|(_, body)| body.len() < length(&req).unwrap_or(0)) {
                    let n = sock.read(&mut buf).await.unwrap();
                    req.push_str(&String::from_utf8_lossy(&buf[..n]));
                }
                let path = req.split(' ').nth(1).unwrap().to_string();
                let (status, body) = match path.as_str() {
                    "/auth/register" => (200, r#"{"client_id":"swiggy-mcp"}"#.to_string()),
                    "/auth/token" => (200, r#"{"access_token":"new","refresh_token":"more","expires_in":432000}"#.into()),
                    _ if !req.contains("Bearer new") && !req.contains("bearer new") => (401, "{}".into()),
                    _ if req.contains("tools/list") => {
                        (200, r#"{"jsonrpc":"2.0","id":1,"result":{"tools":[{"name":"get_addresses"}]}}"#.into())
                    }
                    _ => (200, "event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"content\":[]}}\n\n".into()),
                };
                log.lock().unwrap().push(req);
                let head = format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                sock.write_all((head + &body).as_bytes()).await.unwrap();
            }
        });
        (home, asked)
    }

    #[tokio::test]
    async fn signs_in_with_the_browser_and_calls_tools() {
        let (home, asked) = fake().await;
        let client = Client::new();
        let (open, page) = oneshot::channel::<String>();
        let browser = async {
            let page = Url::parse(&page.await.unwrap()).unwrap();
            let query: std::collections::HashMap<_, _> = page.query_pairs().into_owned().collect();
            let back = query["redirect_uri"].replace("localhost", "127.0.0.1");
            // Someone else's answer doesn't count.
            let wrong = reqwest::get(format!("{back}?code=theirs&state=x")).await.unwrap();
            assert_eq!(wrong.status(), 404);
            let right = reqwest::get(format!("{back}?code=ours&state={}", query["state"])).await.unwrap();
            assert!(right.text().await.unwrap().starts_with("You're signed in"));
            query["code_challenge"].clone()
        };
        let (secret, challenge) = tokio::join!(sign_in(&client, &home, open), browser);
        let secret = secret.unwrap();
        let sent = asked.lock().unwrap()[1].clone();
        let sent: Value = serde_json::from_str(sent.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(sent["code"], "ours");
        let verifier = sent["code_verifier"].as_str().unwrap();
        assert_eq!(URL_SAFE_NO_PAD.encode(Sha256::digest(verifier)), challenge);

        assert!(renew(&client, &home, &secret).await.is_none(), "they're new");
        let old = r#"{"access_token":"old","refresh_token":"r","at":1}"#;
        assert!(renew(&client, &home, old).await.unwrap().contains("new"));

        let (tools, ok) = tools(&client, &home, &secret).await;
        assert!(ok.is_ok() && tools.len() == 4 && tools[1]["name"] == "swiggy_instamart_get_addresses");
        let called = call(&client, &home, &secret, "swiggy_instamart_get_addresses", &json!({})).await.unwrap();
        assert_eq!(called, json!({ "content": [] }));
        let last = asked.lock().unwrap().last().unwrap().clone();
        assert!(last.starts_with("POST /im ") && last.contains(r#""name":"get_addresses""#));
        assert_eq!(call(&client, &home, old, "swiggy_food_x", &json!({})).await.unwrap_err(), AGAIN);
    }
}
