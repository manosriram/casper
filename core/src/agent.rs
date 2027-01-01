//! The CLIs casper runs, and what every adapter has in common.

use crate::{acp::Acp, claude, machines};
use crate::store::Machine;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use similar::{ChangeTag, TextDiff};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::RwLock;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

/// What an agent did, in the terms the UI knows.
#[derive(Debug, PartialEq)]
pub enum Event {
    Session(String),
    /// A new block of text starts.
    TextStart,
    Text(String),
    TextEnd,
    /// A tool call, or a fuller version of one that already started.
    Tool { id: String, name: String, input: Value },
    ToolFinished { id: String, output: String, patch: Value, failed: bool },
    /// The CLI waits until this request is answered.
    Permission { request: String, tool_id: String, name: String, input: Value, patch: Value, why: String },
    PermissionGone { request: String },
    TurnEnded { error: Option<String> },
    /// The session couldn't be set up, so this process is of no use.
    Broken { error: String },
}

/// Speaks one CLI's protocol. It does no I/O itself: every call returns the messages to send.
pub trait Agent: Send {
    fn begin(&mut self) -> Vec<Value>;
    fn prompt(&mut self, text: &str) -> Vec<Value>;
    fn interrupt(&mut self) -> Vec<Value>;
    fn answer(&mut self, request: &str, allow: bool, input: &Value) -> Vec<Value>;
    fn receive(&mut self, message: &Value) -> (Vec<Event>, Vec<Value>);
}

/// Part of the error when the saved session is gone, so resuming can never work.
pub const SESSION_LOST: &str = "No conversation found";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Claude,
    OpenCode,
    Antigravity,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Model {
    pub id: String,
    pub name: String,
    /// A short name the CLI has for it, such as `opus`.
    pub alias: Option<String>,
}

/// What's known about a CLI on this machine.
#[derive(Clone, Serialize, Deserialize)]
pub struct Info {
    pub id: Provider,
    pub name: String,
    pub path: Option<PathBuf>,
    pub version: Option<String>,
    pub models: Vec<Model>,
    /// Why it can't be used, and what to do about it.
    pub problem: Option<String>,
}

/// OpenCode runs everything without asking unless told otherwise. Reading and searching inside the folder stay free.
const OPENCODE_CONFIG: &str = r#"{"permission":{"*":"ask","read":{"*":"allow","*.env":"ask","*.env.*":"ask"},"glob":"allow","grep":"allow","list":"allow","todowrite":"allow","skill":"allow","task":"allow"}}"#;

/// Antigravity's data folder for casper, inside `~/.gemini`. Its own folder would do, but over ACP it edits files in the
/// workspace without asking, and the only thing that changes that is a rule in this folder's `settings.json`.
const ANTIGRAVITY_DATA: &str = "casper";

fn opencode_config(mcp: Option<(&str, &str)>) -> String {
    let Some((url, token)) = mcp else {
        return OPENCODE_CONFIG.to_string();
    };
    let mut v: Value = serde_json::from_str(OPENCODE_CONFIG).unwrap_or_else(|_| json!({}));
    v["mcp"] = json!({
        "casper": {
            "type": "remote",
            "url": url,
            "headers": { "Authorization": format!("Bearer {token}") }
        }
    });
    v.to_string()
}

fn antigravity_asks(mcp: Option<(&str, &str)>) -> Result<(), String> {
    let dir = std::env::home_dir().ok_or("There's no home folder.")?.join(".gemini").join(ANTIGRAVITY_DATA);
    let file = dir.join("settings.json");
    let mut settings: Value =
        std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).filter(Value::is_object).unwrap_or(json!({}));
    let permissions = json!({ "ask": ["write_file(*)"] });
    settings["permissions"] = permissions;
    if let Some((url, token)) = mcp {
        settings["mcpServers"] = json!({
            "casper": {
                "httpUrl": url,
                "headers": { "Authorization": format!("Bearer {token}") }
            }
        });
    } else if let Some(obj) = settings.as_object_mut() {
        obj.remove("mcpServers");
    }
    std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::write(&file, settings.to_string()))
        .map_err(|e| format!("Couldn't configure Antigravity: {e}"))
}

/// The files the user chose for the CLIs on this machine, in the order of `Provider::ALL`.
static CHOSEN: RwLock<[Option<PathBuf>; 3]> = RwLock::new([None, None, None]);

/// The full path of a program, if `typed` is one.
pub fn program(typed: &str) -> Result<PathBuf, String> {
    let typed = typed.trim();
    let path = match typed.strip_prefix("~/") {
        Some(rest) => std::env::home_dir().unwrap_or_default().join(rest),
        None => PathBuf::from(typed),
    };
    if !path.is_absolute() {
        return Err("Enter a full path, starting with / or ~.".into());
    }
    if !path.is_file() {
        return Err(format!("There's no file at {typed}."));
    }
    if !can_run(&path) {
        return Err(format!("{typed} isn't a program that can be run."));
    }
    Ok(path)
}

#[cfg(unix)]
fn can_run(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata().is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn can_run(_: &Path) -> bool {
    true
}

impl Provider {
    pub const ALL: [Self; 3] = [Self::Claude, Self::OpenCode, Self::Antigravity];

    pub fn id(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::OpenCode => "opencode",
            Self::Antigravity => "antigravity",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.id() == id)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::OpenCode => "OpenCode",
            Self::Antigravity => "Antigravity",
        }
    }

    pub fn bin(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::OpenCode => "opencode",
            Self::Antigravity => "agy",
        }
    }

    /// Uses this file on this machine from now on, or looks for the CLI again for `None`.
    pub fn choose(self, file: Option<PathBuf>) {
        CHOSEN.write().unwrap_or_else(|e| e.into_inner())[self as usize] = file;
    }

    fn chosen(self) -> Option<PathBuf> {
        CHOSEN.read().unwrap_or_else(|e| e.into_inner())[self as usize].clone()
    }

    /// Where the CLI is: the file the user chose, or `path` first and then the usual install folders.
    pub fn find(self, path: &str) -> Option<PathBuf> {
        if let Some(file) = self.chosen() {
            return Some(file).filter(|f| f.is_file());
        }
        let home = std::env::home_dir().unwrap_or_default();
        std::env::split_paths(path)
            .chain([home.join(".local/bin"), home.join(format!(".{}/bin", self.bin()))])
            .chain(["/opt/homebrew/bin".into(), "/usr/local/bin".into()])
            .map(|d| d.join(self.bin()))
            .find(|p| p.is_file())
    }

    /// The CLI, ready to be given its arguments.
    pub fn command(self, path: &str) -> Result<Command, String> {
        let bin = self.find(path).ok_or_else(|| self.missing())?;
        let mut cmd = Command::new(bin);
        cmd.env("PATH", path).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        for (name, _) in std::env::vars_os() {
            if name.to_str().is_some_and(claude::is_session_var) {
                cmd.env_remove(name);
            }
        }
        match self {
            Self::Claude => {}
            Self::OpenCode => drop(cmd.env("OPENCODE_CONFIG_CONTENT", OPENCODE_CONFIG)),
            Self::Antigravity => antigravity_asks(None)?,
        }
        own_session(&mut cmd);
        Ok(cmd)
    }

    /// The arguments that start a conversation, and the adapter that holds it.
    pub fn agent(self, folder: &str, model: &str, session: Option<&str>) -> (Vec<String>, Box<dyn Agent>) {
        match self {
            Self::Claude => (claude::args(model, session), Box::new(claude::Claude)),
            Self::OpenCode => (vec!["acp".into()], Box::new(Acp::new(self, folder, model, session))),
            Self::Antigravity => {
                let args = ["acp", "--app-data-dir", ANTIGRAVITY_DATA].map(String::from).into();
                (args, Box::new(Acp::new(self, folder, model, session)))
            }
        }
    }

    /// The CLI's arguments, with casper's MCP server, as its address and token, for the one that gets it there.
    fn with_mcp(self, args: &[String], mcp: Option<(&str, &str)>) -> Vec<String> {
        let mut all = args.to_vec();
        if self == Self::Claude
            && let Some((url, token)) = mcp
        {
            let cfg = json!({
                "mcpServers": {
                    "casper": {
                        "type": "http",
                        "url": url,
                        "headers": { "Authorization": format!("Bearer {token}") }
                    }
                }
            });
            all.push("--mcp-config".into());
            all.push(cfg.to_string());
        }
        all
    }

    /// The CLI, ready to run here inside `folder`.
    pub fn command_in(
        self,
        path: &str,
        folder: &str,
        args: &[String],
        mcp: Option<(&str, &str)>,
    ) -> Result<Command, String> {
        let mut cmd = self.command(path)?;
        match self {
            Self::Claude => {}
            Self::OpenCode => drop(cmd.env("OPENCODE_CONFIG_CONTENT", opencode_config(mcp))),
            Self::Antigravity => antigravity_asks(mcp)?,
        }
        cmd.args(self.with_mcp(args, mcp)).current_dir(folder);
        Ok(cmd)
    }

    /// The shell command that runs the CLI inside `folder` on another machine.
    pub fn remote_script(self, folder: &str, args: &[String], mcp: Option<(&str, &str)>) -> String {
        let oc_cfg = opencode_config(mcp);
        let mut env: Vec<(&str, &str)> = vec![];
        let mut pre = String::new();
        match self {
            Self::Claude => {}
            Self::OpenCode => env.push(("OPENCODE_CONFIG_CONTENT", &oc_cfg)),
            Self::Antigravity => {
                let mut settings = json!({ "permissions": { "ask": ["write_file(*)"] } });
                if let Some((url, token)) = mcp {
                    settings["mcpServers"] = json!({
                        "casper": {
                            "httpUrl": url,
                            "headers": { "Authorization": format!("Bearer {token}") }
                        }
                    });
                }
                pre = format!(
                    r#"mkdir -p "$HOME/.gemini/{ANTIGRAVITY_DATA}"; printf '%s' {} > "$HOME/.gemini/{ANTIGRAVITY_DATA}/settings.json"; "#,
                    machines::shell_quote(&settings.to_string())
                );
            }
        }
        let args = self.with_mcp(args, mcp);
        format!("{pre}{}", machines::remote_exec_script(Some(folder), &env, self.bin(), &args))
    }

    /// Asks the CLI on `machine` for its version and models.
    pub async fn probe_on(self, machine: &Machine, path: &str) -> Info {
        if machine.is_local {
            return self.probe(path).await;
        }
        let mut info =
            Info { id: self, name: self.name().into(), path: None, version: None, models: vec![], problem: None };
        let find_script = format!(
            r#"export PATH="$PATH:$HOME/.local/bin:$HOME/.claude/bin:$HOME/.opencode/bin:$HOME/.agy/bin:/opt/homebrew/bin:/usr/local/bin"; command -v {}"#,
            self.bin()
        );
        let Ok(bin_path) = self.remote_output(machine, path, &find_script).await else {
            info.problem = Some("Not installed".into());
            return info;
        };
        let bin_path = bin_path.trim().to_string();
        if bin_path.is_empty() {
            info.problem = Some("Not installed".into());
            return info;
        }
        info.path = Some(PathBuf::from(&bin_path));
        let ver_script = machines::remote_exec_script(None, &[], self.bin(), &["--version".into()]);
        let (version, models) = tokio::join!(
            self.remote_output(machine, path, &ver_script),
            self.remote_models(machine, path)
        );
        info.version = version.ok().and_then(|v| {
            v.split_whitespace()
                .map(|w| w.trim_start_matches('v'))
                .find(|w| w.starts_with(|c: char| c.is_ascii_digit()))
                .map(String::from)
        });
        match models {
            Ok(m) if m.is_empty() => info.problem = Some(self.sign_in()),
            Ok(m) => info.models = m,
            Err(e) => info.problem = Some(e),
        }
        info
    }

    async fn remote_models(self, machine: &Machine, path: &str) -> Result<Vec<Model>, String> {
        match self {
            Self::Claude => {
                let auth_script = machines::remote_exec_script(None, &[], self.bin(), &["auth".into(), "status".into()]);
                let (auth, models) = tokio::join!(
                    self.remote_output(machine, path, &auth_script),
                    self.remote_claude_models(machine, path)
                );
                if auth.is_ok_and(|a| serde_json::from_str::<Value>(&a).is_ok_and(|a| a["loggedIn"] == false)) {
                    return Err(self.sign_in());
                }
                models
            }
            Self::OpenCode => {
                let script = machines::remote_exec_script(None, &[], self.bin(), &["models".into(), "--standalone".into()]);
                Ok(self
                    .remote_output(machine, path, &script)
                    .await?
                    .lines()
                    .map(str::trim)
                    .filter(|l| l.contains('/') && !l.contains(char::is_whitespace))
                    .map(|id| Model { id: id.into(), name: id.rsplit('/').next().unwrap_or(id).into(), alias: None })
                    .collect())
            }
            Self::Antigravity => {
                let script = machines::remote_exec_script(None, &[], self.bin(), &["models".into()]);
                Ok(self
                    .remote_output(machine, path, &script)
                    .await?
                    .lines()
                    .filter_map(|l| l.split_once('\t'))
                    .map(|(id, name)| Model { id: id.trim().into(), name: name.trim().into(), alias: None })
                    .collect())
            }
        }
    }

    async fn remote_claude_models(self, machine: &Machine, path: &str) -> Result<Vec<Model>, String> {
        let probe: Vec<String> = claude::probe_args().into_iter().map(String::from).collect();
        let script = machines::remote_exec_script(None, &[], self.bin(), &probe);
        let mut cmd = machines::ssh_command(machine, path, &script);
        cmd.stderr(Stdio::null()).kill_on_drop(true);
        let ask = async {
            let mut child = cmd.spawn().ok()?;
            let mut stdin = child.stdin.take()?;
            stdin.write_all(format!("{}\n", claude::initialize()).as_bytes()).await.ok()?;
            let mut lines = BufReader::new(child.stdout.take()?).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(models) = serde_json::from_str(&line).ok().as_ref().and_then(claude::models) {
                    return Some(models);
                }
            }
            None
        };
        let found = tokio::time::timeout(Duration::from_secs(20), ask).await;
        found.ok().flatten().ok_or_else(|| "Claude Code didn't answer.".into())
    }

    async fn remote_output(self, machine: &Machine, path: &str, script: &str) -> Result<String, String> {
        let mut cmd = machines::ssh_command(machine, path, script);
        cmd.stdin(Stdio::null()).kill_on_drop(true);
        let out = tokio::time::timeout(Duration::from_secs(30), cmd.output()).await;
        let out = out.map_err(|_| format!("{} didn't answer.", self.name()))?.map_err(|e| e.to_string())?;
        if out.status.success() {
            return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
        }
        let said = String::from_utf8_lossy(&out.stderr);
        Err(said.trim().lines().last().filter(|l| !l.is_empty()).unwrap_or("It stopped with an error.").into())
    }

    /// Asks the CLI for its version and models. Takes a few seconds.
    pub async fn probe(self, path: &str) -> Info {
        let mut info =
            Info { id: self, name: self.name().into(), path: self.find(path), version: None, models: vec![], problem: None };
        if info.path.is_none() {
            info.problem = Some(self.chosen().map_or("Not installed".into(), |_| self.missing()));
            return info;
        }
        let version = self.output(path, &["--version"]);
        let (version, models) = tokio::join!(version, self.models(path));
        info.version = version.ok().and_then(|v| {
            v.split_whitespace().map(|w| w.trim_start_matches('v')).find(|w| w.starts_with(|c: char| c.is_ascii_digit())).map(String::from)
        });
        match models {
            Ok(m) if m.is_empty() => info.problem = Some(self.sign_in()),
            Ok(m) => info.models = m,
            Err(e) => info.problem = Some(e),
        }
        info
    }

    fn missing(self) -> String {
        match self.chosen() {
            Some(file) => format!("There's no file at {}. Change the path in Settings.", file.display()),
            None => format!("{} isn't installed on this Mac.", self.name()),
        }
    }

    pub fn sign_in(self) -> String {
        let how = match self {
            Self::Claude => "claude auth login",
            Self::OpenCode => "opencode auth login",
            Self::Antigravity => "agy login",
        };
        format!("Not signed in. Run {how} in a terminal.")
    }

    async fn models(self, path: &str) -> Result<Vec<Model>, String> {
        match self {
            Self::Claude => {
                let (auth, models) = tokio::join!(self.output(path, &["auth", "status"]), self.claude_models(path));
                if auth.is_ok_and(|a| serde_json::from_str::<Value>(&a).is_ok_and(|a| a["loggedIn"] == false)) {
                    return Err(self.sign_in());
                }
                models
            }
            // One id per line, such as `opencode-go/glm-5.4`. `--standalone` keeps it from starting a background service.
            Self::OpenCode => Ok(self
                .output(path, &["models", "--standalone"])
                .await?
                .lines()
                .map(str::trim)
                .filter(|l| l.contains('/') && !l.contains(char::is_whitespace))
                .map(|id| Model { id: id.into(), name: id.rsplit('/').next().unwrap_or(id).into(), alias: None })
                .collect()),
            // `id<tab>name` per line.
            Self::Antigravity => Ok(self
                .output(path, &["models"])
                .await?
                .lines()
                .filter_map(|l| l.split_once('\t'))
                .map(|(id, name)| Model { id: id.trim().into(), name: name.trim().into(), alias: None })
                .collect()),
        }
    }

    async fn claude_models(self, path: &str) -> Result<Vec<Model>, String> {
        let mut cmd = self.command(path)?;
        cmd.args(claude::probe_args()).stderr(Stdio::null()).kill_on_drop(true);
        let ask = async {
            let mut child = cmd.spawn().ok()?;
            let mut stdin = child.stdin.take()?;
            stdin.write_all(format!("{}\n", claude::initialize()).as_bytes()).await.ok()?;
            let mut lines = BufReader::new(child.stdout.take()?).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(models) = serde_json::from_str(&line).ok().as_ref().and_then(claude::models) {
                    return Some(models);
                }
            }
            None
        };
        let found = tokio::time::timeout(Duration::from_secs(20), ask).await;
        found.ok().flatten().ok_or_else(|| "Claude Code didn't answer.".into())
    }

    async fn output(self, path: &str, args: &[&str]) -> Result<String, String> {
        let mut cmd = self.command(path)?;
        cmd.args(args).stdin(Stdio::null()).kill_on_drop(true);
        let out = tokio::time::timeout(Duration::from_secs(30), cmd.output()).await;
        let out = out.map_err(|_| format!("{} didn't answer.", self.name()))?.map_err(|e| e.to_string())?;
        if out.status.success() {
            return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
        }
        let said = String::from_utf8_lossy(&out.stderr);
        Err(said.trim().lines().last().filter(|l| !l.is_empty()).unwrap_or("It stopped with an error.").into())
    }
}

/// Puts the child in its own session, so its whole process group can be signalled and it never touches our terminal.
pub fn own_session(cmd: &mut Command) {
    // SAFETY: setsid is async-signal-safe and touches no memory of the parent.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
}

/// The changed lines between two texts, as `[{ oldStart, newStart, lines }]`.
pub fn hunks(old: &str, new: &str) -> Vec<Value> {
    let diff = TextDiff::configure().timeout(Duration::from_millis(300)).diff_lines(old, new);
    diff.grouped_ops(3)
        .iter()
        .map(|group| {
            let lines: Vec<String> = group
                .iter()
                .flat_map(|op| diff.iter_changes(op))
                .map(|c| {
                    let sign = match c.tag() {
                        ChangeTag::Delete => '-',
                        ChangeTag::Insert => '+',
                        ChangeTag::Equal => ' ',
                    };
                    format!("{sign}{}", c.value().trim_end_matches(['\n', '\r']))
                })
                .collect();
            let (old, new) = group.first().map_or((0, 0), |op| (op.old_range().start, op.new_range().start));
            json!({ "oldStart": old + 1, "newStart": new + 1, "lines": lines })
        })
        .collect()
}

const MAX_OUTPUT: usize = 20_000;

/// Keeps a tool's output to a size worth storing and showing.
pub fn clip(s: &str) -> String {
    match s.char_indices().nth(MAX_OUTPUT) {
        Some((i, _)) => format!("{}\n… (cut, {} more bytes)", &s[..i], s.len() - i),
        None => s.into(),
    }
}

pub fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().into()
}
