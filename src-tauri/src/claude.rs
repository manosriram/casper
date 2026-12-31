//! Claude Code over its stream-json control protocol: what to run, what to send, and what its messages mean.
//! The protocol is undocumented, so everything that knows about it stays in this file.

use serde_json::{Value, json};
use std::path::PathBuf;

pub const MODELS: [&str; 4] = ["opus", "sonnet", "fable", "haiku"];

/// What an agent did, in terms every CLI adapter shares.
#[derive(Debug, PartialEq)]
pub enum Event {
    Session(String),
    /// A new block of text starts.
    TextStart,
    Text(String),
    TextEnd,
    ToolStarted { id: String, name: String, input: Value },
    ToolFinished { id: String, output: String, patch: Value, failed: bool },
    /// The CLI waits until this request is answered.
    Permission { request: String, tool_id: String, tool: String, input: Value, why: String },
    PermissionGone { request: String },
    /// The CLI asked for something casper can't do, and needs to hear so.
    Unsupported { request: String, what: String },
    TurnEnded { error: Option<String> },
}

pub fn args(model: &str, session: Option<&str>) -> Vec<String> {
    let mut a: Vec<String> = [
        "--input-format", "stream-json", "--output-format", "stream-json", "--verbose",
        "--include-partial-messages", "--permission-prompt-tool", "stdio",
        // casper has no card for multiple-choice questions yet; without the tool, Claude asks in plain text.
        "--disallowedTools", "AskUserQuestion", "--model", model,
    ]
    .map(String::from)
    .into();
    if let Some(s) = session {
        a.extend(["--resume".into(), s.into()]);
    }
    a
}

/// Where the CLI is: `PATH` first, then the usual install folders.
pub fn find(path: &str) -> Option<PathBuf> {
    let home = std::env::home_dir().unwrap_or_default();
    std::env::split_paths(path)
        .chain([home.join(".local/bin"), home.join(".claude/local"), "/opt/homebrew/bin".into(), "/usr/local/bin".into()])
        .map(|d| d.join("claude"))
        .find(|p| p.is_file())
}

/// Variables that would make the CLI think it runs inside another Claude Code session. Sign-in and provider settings stay.
pub fn is_session_var(name: &str) -> bool {
    name == "CLAUDECODE"
        || (name.starts_with("CLAUDE_CODE_") && !name.contains("TOKEN") && !name.starts_with("CLAUDE_CODE_USE_"))
}

// ---- Messages to the CLI ----

pub fn initialize() -> Value {
    json!({ "type": "control_request", "request_id": "init", "request": { "subtype": "initialize" } })
}

pub fn user(text: &str) -> Value {
    json!({ "type": "user", "session_id": "", "parent_tool_use_id": null,
        "message": { "role": "user", "content": [{ "type": "text", "text": text }] } })
}

pub fn interrupt() -> Value {
    json!({ "type": "control_request", "request_id": "stop", "request": { "subtype": "interrupt" } })
}

pub fn answer(request: &str, allow: bool, input: &Value) -> Value {
    let response = if allow {
        json!({ "behavior": "allow", "updatedInput": input })
    } else {
        json!({ "behavior": "deny", "message": "The user denied this." })
    };
    json!({ "type": "control_response",
        "response": { "subtype": "success", "request_id": request, "response": response } })
}

pub fn unsupported(request: &str, what: &str) -> Value {
    json!({ "type": "control_response",
        "response": { "subtype": "error", "request_id": request, "error": format!("Not supported: {what}") } })
}

// ---- Messages from the CLI ----

pub fn parse(m: &Value) -> Vec<Event> {
    let main = m["parent_tool_use_id"].is_null(); // otherwise it belongs to a sub-agent
    match text(&m["type"]).as_str() {
        "system" if m["subtype"] == "init" => vec![Event::Session(text(&m["session_id"]))],
        "stream_event" if main => stream(&m["event"]).into_iter().collect(),
        "assistant" if main => blocks(m, "tool_use")
            .map(|b| Event::ToolStarted { id: text(&b["id"]), name: text(&b["name"]), input: b["input"].clone() })
            .collect(),
        "user" if main => blocks(m, "tool_result")
            .map(|b| Event::ToolFinished {
                id: text(&b["tool_use_id"]),
                output: clip(&output(&b["content"])),
                patch: patch(&m["tool_use_result"]),
                failed: b["is_error"] == true,
            })
            .collect(),
        "control_request" => {
            let (r, request) = (&m["request"], text(&m["request_id"]));
            vec![if r["subtype"] == "can_use_tool" {
                Event::Permission {
                    request,
                    tool_id: text(&r["tool_use_id"]),
                    tool: text(&r["tool_name"]),
                    input: r["input"].clone(),
                    why: text(&r["description"]),
                }
            } else {
                Event::Unsupported { request, what: text(&r["subtype"]) }
            }]
        }
        "control_cancel_request" => vec![Event::PermissionGone { request: text(&m["request_id"]) }],
        "result" => {
            let failed = m["is_error"] == true || m["subtype"] != "success";
            vec![Event::TurnEnded { error: failed.then(|| failure(m)) }]
        }
        _ => vec![],
    }
}

fn stream(e: &Value) -> Option<Event> {
    match (e["type"].as_str()?, e["content_block"]["type"].as_str(), e["delta"]["type"].as_str()) {
        ("content_block_start", Some("text"), _) => Some(Event::TextStart),
        ("content_block_delta", _, Some("text_delta")) => Some(Event::Text(text(&e["delta"]["text"]))),
        ("content_block_stop", ..) => Some(Event::TextEnd),
        _ => None,
    }
}

fn failure(m: &Value) -> String {
    let said = m["result"].as_str().map(String::from).or_else(|| {
        let all: Vec<_> = m["errors"].as_array()?.iter().filter_map(Value::as_str).collect();
        (!all.is_empty()).then(|| all.join("\n"))
    });
    said.unwrap_or_else(|| match m["subtype"].as_str() {
        Some(s) if s != "success" => format!("The turn failed: {}", s.replace('_', " ")),
        _ => "The turn failed.".into(),
    })
}

/// The error means the saved session is gone, so resuming can never work.
pub fn session_lost(error: &str) -> bool {
    error.contains("No conversation found")
}

fn blocks<'a>(m: &'a Value, kind: &'static str) -> impl Iterator<Item = &'a Value> {
    m["message"]["content"].as_array().into_iter().flatten().filter(move |b| b["type"] == kind)
}

fn output(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(a) => a
            .iter()
            .map(|b| b["text"].as_str().map_or_else(|| format!("[{}]", text(&b["type"])), String::from))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// The changed lines of an edit, as `[{ oldStart, newStart, lines }]`. A new file is all added lines.
fn patch(result: &Value) -> Value {
    match (&result["structuredPatch"], result["content"].as_str()) {
        (Value::Array(p), _) if !p.is_empty() => json!(p),
        (Value::Array(_), Some(new)) if result["type"] == "create" => {
            json!([{ "oldStart": 0, "newStart": 1, "lines": new.lines().map(|l| format!("+{l}")).collect::<Vec<_>>() }])
        }
        _ => Value::Null,
    }
}

const MAX_OUTPUT: usize = 20_000;

fn clip(s: &str) -> String {
    match s.char_indices().nth(MAX_OUTPUT) {
        Some((i, _)) => format!("{}\n… (cut, {} more bytes)", &s[..i], s.len() - i),
        None => s.into(),
    }
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().into()
}
