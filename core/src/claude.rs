//! Claude Code over its stream-json control protocol: what to run, what to send, and what its messages mean.
//! The protocol is undocumented, so everything that knows about it stays in this file.

use crate::agent::{Agent, Event, Model, clip, text};
use serde_json::{Value, json};

pub struct Claude;

impl Agent for Claude {
    fn begin(&mut self) -> Vec<Value> {
        vec![initialize()]
    }

    fn prompt(&mut self, text: &str) -> Vec<Value> {
        vec![json!({ "type": "user", "session_id": "", "parent_tool_use_id": null,
            "message": { "role": "user", "content": [{ "type": "text", "text": text }] } })]
    }

    fn set_auto(&mut self, on: bool) -> Vec<Value> {
        let mode = if on { "auto" } else { "default" };
        vec![json!({ "type": "control_request", "request_id": "mode",
            "request": { "subtype": "set_permission_mode", "mode": mode } })]
    }

    fn interrupt(&mut self) -> Vec<Value> {
        vec![json!({ "type": "control_request", "request_id": "stop", "request": { "subtype": "interrupt" } })]
    }

    fn answer(&mut self, request: &str, allow: bool, input: &Value) -> Vec<Value> {
        let response = if allow {
            json!({ "behavior": "allow", "updatedInput": input })
        } else {
            json!({ "behavior": "deny", "message": "The user denied this." })
        };
        vec![json!({ "type": "control_response",
            "response": { "subtype": "success", "request_id": request, "response": response } })]
    }

    fn receive(&mut self, m: &Value) -> (Vec<Event>, Vec<Value>) {
        if m["type"] == "control_request" && m["request"]["subtype"] != "can_use_tool" {
            let error = format!("Not supported: {}", m["request"]["subtype"]);
            let response = json!({ "subtype": "error", "request_id": m["request_id"], "error": error });
            return (vec![], vec![json!({ "type": "control_response", "response": response })]);
        }
        (parse(m), vec![])
    }
}

/// With `auto`, Claude runs what its classifier deems safe and asks casper only for the rest. Without `effort`, it thinks
/// at its default effort. A model without the level falls back to one it has.
pub fn args(model: &str, effort: Option<&str>, session: Option<&str>, mcp: Option<(&str, &str)>, auto: bool) -> Vec<String> {
    let mut a: Vec<String> = [
        "--input-format", "stream-json", "--output-format", "stream-json", "--verbose",
        "--include-partial-messages", "--permission-prompt-tool", "stdio",
        // casper has no card for multiple-choice questions yet; without the tool, Claude asks in plain text.
        "--disallowedTools", "AskUserQuestion", "--model", model,
    ]
    .map(String::from)
    .into();
    if auto {
        a.extend(["--permission-mode".into(), "auto".into()]);
    }
    if let Some(e) = effort {
        a.extend(["--effort".into(), e.into()]);
    }
    if let Some(s) = session {
        a.extend(["--resume".into(), s.into()]);
    }
    if let Some((url, token)) = mcp {
        let server = json!({ "type": "http", "url": url, "headers": { "Authorization": format!("Bearer {token}") } });
        a.extend(["--mcp-config".into(), json!({ "mcpServers": { "casper": server } }).to_string()]);
        // casper wants an approval for these anyway. Claude can wait longer for one it asked for itself.
        let ask = json!({ "permissions": { "ask": ["mcp__casper__swiggy_*"] } });
        a.extend(["--settings".into(), ask.to_string()]);
    }
    a
}

/// Variables that would make the CLI think it runs inside another Claude Code session. Sign-in and provider settings stay.
pub fn is_session_var(name: &str) -> bool {
    name == "CLAUDECODE"
        || (name.starts_with("CLAUDE_CODE_") && !name.contains("TOKEN") && !name.starts_with("CLAUDE_CODE_USE_"))
}

pub fn initialize() -> Value {
    json!({ "type": "control_request", "request_id": "init", "request": { "subtype": "initialize" } })
}

/// Only to ask what it offers: without the user's hooks and servers.
pub fn probe_args() -> [&'static str; 7] {
    ["--input-format", "stream-json", "--output-format", "stream-json", "--verbose", "--setting-sources", ""]
}

/// The models in the answer to `initialize`, one per version. A short name such as `opus` comes along as the alias of the
/// version it stands for, and `default` only counts if nothing else names its version.
pub fn models(m: &Value) -> Option<Vec<Model>> {
    let all = m["response"]["response"]["models"].as_array()?;
    let (default, named): (Vec<_>, Vec<_>) = all.iter().partition(|m| m["value"] == "default");
    let mut found: Vec<Model> = vec![];
    for m in named.into_iter().chain(default) {
        let value = text(&m["value"]);
        let id = m["resolvedModel"].as_str().unwrap_or(&value).to_string();
        let alias = (value != id && value != "default").then(|| value.clone());
        let efforts = m["supportedEffortLevels"].as_array().into_iter().flatten().map(text).collect();
        if let Some(known) = found.iter_mut().find(|k| k.id == id) {
            known.alias = known.alias.take().or(alias);
        } else if value != "default" {
            found.push(Model { id, name: text(&m["displayName"]), alias, efforts });
        } else if let Some((name, _)) = m["description"].as_str().and_then(|d| d.split_once(" · ")) {
            found.push(Model { id, name: name.into(), alias, efforts }); // its display name is only "Default"
        }
    }
    Some(found)
}

// ---- Messages from the CLI ----

fn parse(m: &Value) -> Vec<Event> {
    let main = m["parent_tool_use_id"].is_null(); // otherwise it belongs to a sub-agent
    match text(&m["type"]).as_str() {
        "system" if m["subtype"] == "init" => vec![Event::Session(text(&m["session_id"]))],
        "stream_event" if main => stream(&m["event"]).into_iter().collect(),
        "assistant" if main => blocks(m, "tool_use")
            .map(|b| Event::Tool { id: text(&b["id"]), name: text(&b["name"]), input: b["input"].clone() })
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
            let r = &m["request"];
            vec![Event::Permission {
                request: text(&m["request_id"]),
                tool_id: text(&r["tool_use_id"]),
                name: text(&r["tool_name"]),
                input: r["input"].clone(),
                patch: Value::Null,
                why: text(&r["description"]),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_mode_is_asked_for() {
        let mode = |auto| super::args("opus", None, None, None, auto).windows(2).any(|w| w == ["--permission-mode", "auto"]);
        assert!(mode(true) && !mode(false));
    }

    #[test]
    fn effort_is_asked_for_and_listed() {
        let has = |e| super::args("opus", e, None, None, false).windows(2).any(|w| w == ["--effort", "high"]);
        assert!(has(Some("high")) && !has(None));
        let m = json!({ "response": { "response": { "models": [
            { "value": "opus", "resolvedModel": "claude-opus-5-6", "displayName": "Opus 5.6", "supportedEffortLevels": ["low", "high"] },
            { "value": "claude-haiku-4-5", "displayName": "Haiku 4.5" },
        ] } } });
        let efforts: Vec<_> = super::models(&m).unwrap().into_iter().map(|m| m.efforts).collect();
        assert_eq!(efforts, [vec!["low".to_string(), "high".into()], vec![]]);
    }

    fn listed(models: Value) -> Vec<(String, String, Option<String>)> {
        let m = json!({ "response": { "response": { "models": models } } });
        super::models(&m).unwrap().into_iter().map(|m| (m.id, m.name, m.alias)).collect()
    }

    #[test]
    fn lists_each_version_once() {
        let got = listed(json!([
            { "value": "default", "resolvedModel": "claude-opus-5-6", "displayName": "Default (recommended)", "description": "Opus 5.6 · For complex work" },
            { "value": "opus", "resolvedModel": "claude-opus-5-6", "displayName": "Opus 5.6" },
            { "value": "claude-opus-5-6", "resolvedModel": "claude-opus-5-6", "displayName": "Opus 5.6" },
            { "value": "claude-opus-5-5", "resolvedModel": "claude-opus-5-5", "displayName": "Opus 5.5" },
        ]));
        let want = [("claude-opus-5-6", "Opus 5.6", Some("opus")), ("claude-opus-5-5", "Opus 5.5", None)];
        assert_eq!(got, want.map(|(id, name, alias)| (id.into(), name.into(), alias.map(String::from))));
    }

    #[test]
    fn default_is_named_after_its_version_when_nothing_else_is() {
        let got = listed(json!([
            { "value": "default", "resolvedModel": "claude-opus-5-6", "displayName": "Default", "description": "Opus 5.6 · For complex work" },
            { "value": "haiku", "displayName": "Haiku" },
        ]));
        assert_eq!(got, [("haiku".into(), "Haiku".into(), None), ("claude-opus-5-6".into(), "Opus 5.6".into(), None)]);
    }
}
