//! OpenCode and Antigravity over the Agent Client Protocol: JSON-RPC 2.0, one message per line.

use crate::agent::{Agent, Event, Provider, SESSION_LOST, clip, hunks, text};
use serde_json::{Map, Value, json};
use std::collections::HashMap;

/// What a pending request of ours was for.
#[derive(Clone, Copy, PartialEq)]
enum Call {
    Initialize,
    New,
    Resume,
    /// Like `Resume`, but the CLI replays the conversation first.
    Load,
    Model,
    Mode,
    /// Auto mode switched on or off while it runs.
    Switch,
    Prompt,
}

struct Ask {
    /// The request's id as the CLI wrote it: a number or a string.
    id: Value,
    options: Value,
}

#[derive(Default)]
struct Tool {
    kind: String,
    name: String,
    title: String,
    input: Map<String, Value>,
    place: String,
}

pub struct Acp {
    provider: Provider,
    folder: String,
    model: String,
    session: Option<String>,
    /// Whether it decides itself which tools are safe to run, as Antigravity's `auto` mode does.
    auto: bool,
    /// The MCP servers its sessions get.
    servers: Value,
    ready: bool,
    calls: HashMap<u64, Call>,
    last_call: u64,
    /// A message that waits for the session.
    queued: Option<String>,
    /// Stopped before the message was sent.
    dropped: bool,
    prompting: bool,
    /// The message the streaming text belongs to.
    streaming: Option<Value>,
    tools: HashMap<String, Tool>,
    asks: HashMap<String, Ask>,
}

impl Acp {
    pub fn new(
        provider: Provider,
        folder: &str,
        model: &str,
        session: Option<&str>,
        mcp: Option<(&str, &str)>,
        auto: bool,
    ) -> Self {
        let server = |(url, token): (&str, &str)| {
            let auth = json!({ "name": "Authorization", "value": format!("Bearer {token}") });
            json!({ "type": "http", "name": "casper", "url": url, "headers": [auth] })
        };
        Self {
            provider,
            folder: folder.into(),
            model: model.into(),
            session: session.map(String::from),
            // OpenCode's modes are only build and plan.
            auto: auto && provider == Provider::Antigravity,
            servers: mcp.into_iter().map(server).collect(),
            ready: false,
            calls: HashMap::new(),
            last_call: 0,
            queued: None,
            dropped: false,
            prompting: false,
            streaming: None,
            tools: HashMap::new(),
            asks: HashMap::new(),
        }
    }

    fn call(&mut self, call: Call, method: &str, params: Value) -> Vec<Value> {
        self.last_call += 1;
        self.calls.insert(self.last_call, call);
        vec![json!({ "jsonrpc": "2.0", "id": self.last_call, "method": method, "params": params })]
    }

    fn enter(&mut self, call: Call, method: &str) -> Vec<Value> {
        let mut params = json!({ "cwd": self.folder, "mcpServers": self.servers });
        if call != Call::New {
            params["sessionId"] = json!(self.session);
        }
        self.call(call, method, params)
    }

    fn send_queued(&mut self) -> Vec<Value> {
        let Some(text) = self.queued.take() else { return vec![] };
        self.prompting = true;
        let params = json!({ "sessionId": self.session, "prompt": [{ "type": "text", "text": text }] });
        self.call(Call::Prompt, "session/prompt", params)
    }

    fn answered(&mut self, call: Call, m: &Value) -> (Vec<Event>, Vec<Value>) {
        let result = &m["result"];
        let error = m.get("error").filter(|e| !e.is_null()).map(|e| self.explain(e));
        let broken = |error| (vec![Event::Broken { error }], vec![]);
        match (call, error) {
            (Call::Initialize, None) => match self.session {
                Some(_) => (vec![], self.enter(Call::Resume, "session/resume")),
                None => (vec![], self.enter(Call::New, "session/new")),
            },
            (Call::Resume, Some(_)) => (vec![], self.enter(Call::Load, "session/load")),
            (Call::Load, Some(e)) if e != self.provider.sign_in() => broken(format!("{SESSION_LOST}: {e}")),
            (Call::New | Call::Resume | Call::Load, None) => {
                if let Some(id) = result["sessionId"].as_str() {
                    self.session = Some(id.into());
                }
                let set = json!({ "sessionId": self.session });
                let out = if self.provider == Provider::OpenCode {
                    let mut p = set;
                    (p["configId"], p["value"]) = (json!("model"), json!(self.model));
                    self.call(Call::Model, "session/set_config_option", p)
                } else {
                    let mut p = set;
                    p["modelId"] = json!(self.model);
                    self.call(Call::Model, "session/set_model", p)
                };
                (self.session.clone().map(Event::Session).into_iter().collect(), out)
            }
            (Call::Model, None) if self.auto => {
                let p = json!({ "sessionId": self.session, "modeId": "auto" });
                (vec![], self.call(Call::Mode, "session/set_mode", p))
            }
            // Without its auto mode, it asks for every tool, which is how it would be anyway.
            (Call::Model | Call::Mode, None) | (Call::Mode, Some(_)) => {
                self.ready = true;
                let ended = std::mem::take(&mut self.dropped).then_some(Event::TurnEnded { error: None });
                (ended.into_iter().collect(), self.send_queued())
            }
            (Call::Model, Some(e)) => broken(format!("{} can't use {}: {e}", self.provider.name(), self.model)),
            (Call::Prompt, error) => {
                self.prompting = false;
                self.streaming = None;
                self.tools.clear();
                self.asks.clear();
                let error = error.or_else(|| match result["stopReason"].as_str() {
                    Some("refusal") => Some("The model refused to answer this.".into()),
                    Some("max_tokens" | "max_turn_requests") => {
                        Some("The reply reached its limit. Ask it to carry on.".into())
                    }
                    _ => None,
                });
                (vec![Event::TurnEnded { error }], vec![])
            }
            // It carries on in the mode it had.
            (Call::Switch, _) => (vec![], vec![]),
            (_, Some(e)) => broken(e),
        }
    }

    fn explain(&self, e: &Value) -> String {
        let said = e["message"].as_str().unwrap_or("The request failed.");
        let auth = e["code"] == -32000 || ["not logged in", "sign in", "unauthenticated"].iter().any(|w| said.to_lowercase().contains(w));
        if auth { self.provider.sign_in() } else { said.into() }
    }

    fn update(&mut self, u: &Value) -> Vec<Event> {
        match u["sessionUpdate"].as_str() {
            Some("agent_message_chunk") if u["content"]["type"] == "text" => {
                let mut out = vec![];
                if self.streaming.as_ref() != Some(&u["messageId"]) {
                    out = self.end_text();
                    self.streaming = Some(u["messageId"].clone());
                    out.push(Event::TextStart);
                }
                out.push(Event::Text(text(&u["content"]["text"])));
                out
            }
            Some("tool_call" | "tool_call_update") => {
                let mut out = self.end_text();
                let id = text(&u["toolCallId"]);
                self.merge(&id, u);
                let tool = &self.tools[&id];
                let status = u["status"].as_str().unwrap_or_default();
                // OpenCode announces a call before its input is known.
                if !tool.input.is_empty() || status != "pending" {
                    let (name, input) = tool.normal(&self.folder);
                    out.push(Event::Tool { id: id.clone(), name, input });
                }
                if status == "completed" || status == "failed" {
                    self.tools.remove(&id);
                    out.push(Event::ToolFinished { id, output: output(u), patch: patch(u), failed: status == "failed" });
                }
                out
            }
            _ => vec![],
        }
    }

    fn end_text(&mut self) -> Vec<Event> {
        self.streaming.take().map(|_| Event::TextEnd).into_iter().collect()
    }

    /// Updates only carry what changed.
    fn merge(&mut self, id: &str, u: &Value) {
        let t = self.tools.entry(id.into()).or_default();
        for (field, key) in [(&mut t.kind, "kind"), (&mut t.name, "name"), (&mut t.title, "title")] {
            if let Some(v) = u[key].as_str() {
                *field = v.into();
            }
        }
        if let Some(input) = u["rawInput"].as_object().filter(|o| !o.is_empty()) {
            t.input = input.clone();
        }
        if let Some(places) = u["locations"].as_array().filter(|a| !a.is_empty()) {
            t.place = places.iter().filter_map(|l| l["path"].as_str()).collect::<Vec<_>>().join(", ");
        }
    }

    fn permission(&mut self, m: &Value) -> Vec<Event> {
        let mut out = self.end_text();
        let (call, request) = (&m["params"]["toolCall"], m["id"].to_string());
        let id = text(&call["toolCallId"]);
        self.merge(&id, call);
        let (name, input) = self.tools[&id].normal(&self.folder);
        self.asks.insert(request.clone(), Ask { id: m["id"].clone(), options: m["params"]["options"].clone() });
        // What's proposed can be just a part of the file, so its line numbers mean nothing.
        let mut patch = patch(call);
        for h in patch.as_array_mut().into_iter().flatten().filter_map(Value::as_object_mut) {
            h.remove("oldStart");
            h.remove("newStart");
        }
        out.push(Event::Permission { request, tool_id: id, name, input, patch, why: String::new() });
        out
    }
}

impl Agent for Acp {
    fn set_auto(&mut self, on: bool) -> Vec<Value> {
        if self.provider != Provider::Antigravity || self.auto == on {
            return vec![];
        }
        self.auto = on;
        // Until then, starting sets the mode.
        if !self.ready {
            return vec![];
        }
        let p = json!({ "sessionId": self.session, "modeId": if on { "auto" } else { "default" } });
        self.call(Call::Switch, "session/set_mode", p)
    }

    fn begin(&mut self) -> Vec<Value> {
        let params = json!({
            "protocolVersion": 1,
            "clientCapabilities": { "fs": { "readTextFile": false, "writeTextFile": false }, "terminal": false },
            "clientInfo": { "name": "casper", "version": env!("CARGO_PKG_VERSION") },
        });
        self.call(Call::Initialize, "initialize", params)
    }

    fn prompt(&mut self, text: &str) -> Vec<Value> {
        self.queued = Some(text.into());
        if self.ready { self.send_queued() } else { vec![] }
    }

    fn interrupt(&mut self) -> Vec<Value> {
        if !self.prompting {
            self.dropped = self.queued.take().is_some();
            return vec![];
        }
        // The protocol wants open requests answered as cancelled.
        let mut out = vec![json!({ "jsonrpc": "2.0", "method": "session/cancel", "params": { "sessionId": self.session } })];
        out.extend(self.asks.drain().map(|(_, a)| reply(&a.id, None)));
        out
    }

    fn answer(&mut self, request: &str, allow: bool, _input: &Value) -> Vec<Value> {
        let Some(ask) = self.asks.remove(request) else { return vec![] };
        // Never "always": casper asks each time.
        let want = if allow { "allow_once" } else { "reject_once" };
        let option = ask.options.as_array().into_iter().flatten().find(|o| o["kind"] == want);
        vec![reply(&ask.id, option.map(|o| &o["optionId"]))]
    }

    fn receive(&mut self, m: &Value) -> (Vec<Event>, Vec<Value>) {
        match (m["method"].as_str(), m.get("id")) {
            (None, Some(id)) => match id.as_u64().and_then(|id| self.calls.remove(&id)) {
                Some(call) => self.answered(call, m),
                None => (vec![], vec![]),
            },
            // Anything outside a turn is a replay of what's already in the thread.
            (Some("session/update"), _) if self.prompting => (self.update(&m["params"]["update"]), vec![]),
            (Some("session/request_permission"), Some(id)) => {
                if self.prompting { (self.permission(m), vec![]) } else { (vec![], vec![reply(id, None)]) }
            }
            (Some(method), Some(id)) => {
                let error = json!({ "code": -32601, "message": format!("Not supported: {method}") });
                (vec![], vec![json!({ "jsonrpc": "2.0", "id": id, "error": error })])
            }
            _ => (vec![], vec![]),
        }
    }
}

fn reply(id: &Value, option: Option<&Value>) -> Value {
    let outcome = match option {
        Some(o) => json!({ "outcome": "selected", "optionId": o }),
        None => json!({ "outcome": "cancelled" }),
    };
    json!({ "jsonrpc": "2.0", "id": id, "result": { "outcome": outcome } })
}

impl Tool {
    /// The call with Claude Code's names for tools and inputs, so the UI has one vocabulary. Unknown tools stay as they are.
    fn normal(&self, folder: &str) -> (String, Value) {
        let mut input = self.input.clone();
        let mut take = |to: &str, from: &[&str]| {
            if let Some(v) = from.iter().find_map(|k| input.remove(*k)) {
                input.insert(to.into(), v);
            }
        };
        let name = match self.kind.as_str() {
            "execute" => {
                take("command", &["command", "CommandLine"]);
                for k in ["WaitMsBeforeAsync", "toolSummary", "toolAction", "description", "timeout"] {
                    input.remove(k);
                }
                for k in ["cwd", "Cwd", "workdir"] {
                    if input.get(k).is_some_and(|v| v == folder) {
                        input.remove(k);
                    }
                }
                input.entry("command").or_insert_with(|| self.title.clone().into());
                "Bash"
            }
            "read" | "edit" => {
                take("file_path", &["path", "Path", "filePath", "file_path"]);
                take("old_string", &["oldString", "Target"]);
                take("new_string", &["newString", "Replacement"]);
                input.entry("file_path").or_insert_with(|| self.place.clone().into());
                match self.name.as_str() {
                    _ if self.kind == "read" => "Read",
                    n if n.contains("write") || n.contains("create") => "Write",
                    _ => "Edit",
                }
            }
            "search" => {
                take("pattern", &["pattern", "Pattern", "query", "Query"]);
                "Grep"
            }
            "fetch" => {
                take("url", &["url", "Url", "query", "Query"]);
                "WebFetch"
            }
            _ if self.name.is_empty() => &self.title,
            _ => &self.name,
        };
        (name.into(), input.into())
    }
}

fn contents<'a>(u: &'a Value, kind: &'static str) -> impl Iterator<Item = &'a Value> {
    u["content"].as_array().into_iter().flatten().filter(move |c| c["type"] == kind)
}

fn output(u: &Value) -> String {
    let said: Vec<&str> = contents(u, "content").filter_map(|c| c["content"]["text"].as_str()).collect();
    clip(&said.join("\n"))
}

/// The diffs of an edit. Each hunk names its file when there is more than one.
fn patch(u: &Value) -> Value {
    let files: Vec<&Value> = contents(u, "diff").collect();
    let all: Vec<Value> = files
        .iter()
        .flat_map(|d| {
            let mut h = hunks(d["oldText"].as_str().unwrap_or(""), d["newText"].as_str().unwrap_or(""));
            if files.len() > 1 {
                h.iter_mut().for_each(|h| h["path"] = d["path"].clone());
            }
            h
        })
        .collect();
    if all.is_empty() { Value::Null } else { all.into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_mode_switches_while_it_runs() {
        let mut a = Acp::new(Provider::Antigravity, "/", "m", None, None, false);
        assert!(a.set_auto(true).is_empty(), "starting sets it");
        a.ready = true;
        assert!(a.set_auto(true).is_empty(), "it's on already");
        let sent = a.set_auto(false);
        assert_eq!((sent[0]["method"].as_str(), sent[0]["params"]["modeId"].as_str()), (Some("session/set_mode"), Some("default")));
        let failed = json!({ "id": a.last_call, "error": { "message": "Method not found" } });
        assert!(a.answered(Call::Switch, &failed).0.is_empty(), "a failed switch doesn't end the thread");
        let mut o = Acp::new(Provider::OpenCode, "/", "m", None, None, false);
        o.ready = true;
        assert!(o.set_auto(true).is_empty(), "OpenCode has no auto mode");
    }
}
