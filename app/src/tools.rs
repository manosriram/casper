//! How a tool call reads.
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use serde_json::{Value, json};

pub struct Look {
    pub icon: Icon,
    pub doing: String,
    pub done: String,
    pub what: String,
}

/// A tool call in one line. Paths inside the thread's folder are shown without it.
pub fn look(body: &Value, folder: &str) -> Look {
    let input = &body["input"];
    let text = |key: &str| input[key].as_str().unwrap_or_default().to_string();
    let path = ["file_path", "notebook_path", "path"].into_iter().find_map(|k| input[k].as_str()).unwrap_or_default();
    let path = path.strip_prefix(folder).and_then(|p| p.strip_prefix('/')).unwrap_or(path).to_string();
    let svg = |svg: &'static [u8]| Icon::default().data(svg);
    let pencil = || svg(include_bytes!("../assets/pencil.svg"));
    let (icon, doing, done, what) = match body["name"].as_str().unwrap_or_default() {
        "Bash" => (Icon::new(IconName::SquareTerminal), "Running", "Ran", text("command")),
        "Read" => (Icon::new(IconName::File), "Reading", "Read", path),
        "Edit" | "NotebookEdit" => (pencil(), "Editing", "Edited", path),
        "Write" => (pencil(), "Writing", "Wrote", path),
        "Grep" | "Glob" => (Icon::new(IconName::Search), "Searching", "Searched", text("pattern")),
        "WebFetch" | "WebSearch" => {
            let what = input["url"].as_str().or(input["query"].as_str()).unwrap_or_default();
            (Icon::new(IconName::Globe), "Looking up", "Looked up", what.into())
        }
        "Task" | "Agent" => {
            (svg(include_bytes!("../assets/workflow.svg")), "Sub-agent", "Sub-agent", text("description"))
        }
        name => {
            let first = input.as_object().and_then(|o| o.values().find_map(Value::as_str)).unwrap_or_default();
            let label = name.strip_prefix("mcp__").unwrap_or(name).replace("__", ": ");
            let icon = svg(include_bytes!("../assets/wrench.svg"));
            return Look { icon, doing: label.clone(), done: label, what: first.into() };
        }
    };
    Look { icon, doing: doing.into(), done: done.into(), what }
}

/// The change an edit asks to make, before there is a real diff. In the form the core has diffs in.
pub fn proposed(body: &Value) -> Option<Value> {
    let input = &body["input"];
    let lines = |key: &str, sign: &str| {
        let text = input[key].as_str().unwrap_or_default();
        text.lines().map(|l| format!("{sign}{l}")).collect::<Vec<_>>()
    };
    let lines = match body["name"].as_str()? {
        "Edit" if input.get("new_string").is_some() => [lines("old_string", "-"), lines("new_string", "+")].concat(),
        "Write" if input.get("content").is_some() => lines("content", "+"),
        _ => return None,
    };
    Some(json!([{ "lines": lines }]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_read_as_a_line() {
        for (name, input, want) in [
            ("Bash", json!({ "command": "ls -l", "description": "list" }), ("Running", "Ran", "ls -l")),
            ("Edit", json!({ "file_path": "/site/src/a.rs" }), ("Editing", "Edited", "src/a.rs")),
            ("Read", json!({ "file_path": "/sites/a.rs" }), ("Reading", "Read", "/sites/a.rs")),
            ("WebSearch", json!({ "query": "gpui" }), ("Looking up", "Looked up", "gpui")),
            ("mcp__casper__logs", json!({ "n": 3, "host": "pi" }), ("casper: logs", "casper: logs", "pi")),
        ] {
            let l = look(&json!({ "name": name, "input": input }), "/site");
            assert_eq!((l.doing.as_str(), l.done.as_str(), l.what.as_str()), want);
        }
    }

    #[test]
    fn edits_show_what_they_would_change() {
        let edit = json!({ "name": "Edit", "input": { "old_string": "a\nb\n", "new_string": "" } });
        assert_eq!(proposed(&edit), Some(json!([{ "lines": ["-a", "-b"] }])));
        let write = json!({ "name": "Write", "input": { "content": "x\n\ny" } });
        assert_eq!(proposed(&write), Some(json!([{ "lines": ["+x", "+", "+y"] }])));
        assert_eq!(proposed(&json!({ "name": "Bash", "input": { "command": "ls" } })), None);
    }
}
