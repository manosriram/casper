//! Machines (this Mac + remote Tailscale/SSH nodes): identity, SSH multiplexing, health/CLI probes, and installs.

use crate::agent::{Info, Provider, own_session};
use crate::store::Machine;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::process::Command;

#[derive(Clone, Serialize, Deserialize)]
pub struct MachineStatus {
    #[serde(flatten)]
    pub machine: Machine,
    pub online: bool,
    pub cpu: Option<String>,
    pub ram: Option<String>,
    pub active_agents: usize,
    pub providers: Vec<Info>,
    pub error: Option<String>,
}

/// POSIX single-quote escaping for safely passing arguments over `ssh`.
pub fn shell_quote(s: &str) -> String {
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_./:@=+".contains(&b)) {
        return s.to_string();
    }
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Short directory for SSH ControlMaster sockets (macOS limits Unix socket paths to 104 bytes).
fn control_path(machine_id: i64) -> PathBuf {
    let dir = PathBuf::from(format!("/tmp/casper-ssh-{}", unsafe { libc::geteuid() }));
    let _ = std::fs::create_dir_all(&dir);
    dir.join(format!("m-{machine_id}"))
}

/// Finds the `ssh` binary: looks in `path` first (so tests can provide a fake `ssh`), then standard locations.
pub fn find_ssh(path: &str) -> PathBuf {
    std::env::split_paths(path)
        .chain(["/usr/bin".into(), "/bin".into()])
        .map(|d| d.join("ssh"))
        .find(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("ssh"))
}

/// Base arguments for a multiplexed, non-interactive SSH connection to `m`.
pub fn ssh_base_args(m: &Machine) -> Vec<String> {
    let mut args = vec![
        "-o".into(), "BatchMode=yes".into(),
        "-o".into(), "ConnectTimeout=8".into(),
        "-o".into(), "ServerAliveInterval=15".into(),
        "-o".into(), "ServerAliveCountMax=3".into(),
        "-o".into(), "StrictHostKeyChecking=accept-new".into(),
        "-o".into(), "ControlMaster=auto".into(),
        "-o".into(), "ControlPersist=60".into(),
        "-o".into(), format!("ControlPath={}", control_path(m.id).display()),
    ];
    if let Some(p) = m.port {
        args.push("-p".into());
        args.push(p.to_string());
    }
    let target = if m.user.trim().is_empty() {
        m.host.trim().to_string()
    } else {
        format!("{}@{}", m.user.trim(), m.host.trim())
    };
    args.push(target);
    args
}

/// Builds an `ssh` `Command` that executes `remote_cmd` on `m`.
pub fn ssh_command(m: &Machine, path: &str, remote_cmd: &str) -> Command {
    ssh_command_with_tunnel(m, path, remote_cmd, None)
}

/// Builds an `ssh` `Command`, optionally forwarding a loopback port (`-R 127.0.0.1:p:127.0.0.1:p`) for the MCP server.
pub fn ssh_command_with_tunnel(m: &Machine, path: &str, remote_cmd: &str, reverse_port: Option<u16>) -> Command {
    let mut cmd = Command::new(find_ssh(path));
    cmd.env("PATH", path);
    let mut base = ssh_base_args(m);
    if let Some(p) = reverse_port {
        // Insert `-R` before the final target argument.
        let target = base.pop();
        base.push("-R".into());
        base.push(format!("127.0.0.1:{p}:127.0.0.1:{p}"));
        if let Some(t) = target {
            base.push(t);
        }
    }
    cmd.args(base)
        .arg(remote_cmd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    own_session(&mut cmd);
    cmd
}

/// Closes any lingering SSH ControlMaster socket for `m`.
pub fn close_control(m: &Machine, path: &str) {
    if m.is_local {
        return;
    }
    let cp = control_path(m.id);
    if !cp.exists() {
        return;
    }
    let target = if m.user.trim().is_empty() {
        m.host.trim().to_string()
    } else {
        format!("{}@{}", m.user.trim(), m.host.trim())
    };
    let _ = std::process::Command::new(find_ssh(path))
        .args(["-O", "exit", "-o", &format!("ControlPath={}", cp.display()), &target])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Default name and icon for this local machine.
pub fn local_identity() -> (String, String) {
    let raw_host = std::process::Command::new("hostname")
        .arg("-s")
        .output()
        .ok()
        .and_then(|o| o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string()))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "this-mac".into());
    let name = sanitize_name(&raw_host);
    let icon = detect_local_icon();
    (name, icon)
}

pub fn sanitize_name(s: &str) -> String {
    let cleaned: String = s
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect();
    let trimmed = cleaned.trim_matches('-').to_string();
    if trimmed.is_empty() { "machine".into() } else { trimmed }
}

pub fn detect_icon(os: &str, model: &str) -> &'static str {
    let os_l = os.to_lowercase();
    let m_l = model.to_lowercase();
    if os_l.contains("darwin") || os_l.contains("mac") {
        if m_l.contains("macmini") || m_l.contains("mac mini") {
            "mac-mini"
        } else if m_l.contains("macbook") {
            "macbook"
        } else {
            "mac-mini"
        }
    } else if os_l.contains("android") {
        "android"
    } else if os_l.contains("linux") {
        "server"
    } else {
        "node"
    }
}

fn detect_local_icon() -> String {
    #[cfg(target_os = "macos")]
    {
        let model = std::process::Command::new("sysctl")
            .args(["-n", "hw.model"])
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();
        detect_icon("Darwin", &model).into()
    }
    #[cfg(not(target_os = "macos"))]
    {
        detect_icon(std::env::consts::OS, "").into()
    }
}

pub fn now_secs() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Shell snippet that works on both macOS and Linux to report OS, hardware model, CPU%, RAM, and PATH.
const HEALTH_SCRIPT: &str = r#"
OS=$(uname -s 2>/dev/null || echo unknown)
echo "__OS__$OS"
if [ "$OS" = "Darwin" ]; then
  echo "__MODEL__$(sysctl -n hw.model 2>/dev/null)"
  NCPU=$(sysctl -n hw.ncpu 2>/dev/null || echo 1)
  CPU=$(ps -A -o %cpu= 2>/dev/null | awk -v n="$NCPU" '{s+=$1} END {if(n<1) n=1; v=int(s/n+0.5); if(v>100) v=100; printf "%d%%", v}')
  echo "__CPU__$CPU"
  TOTAL=$(sysctl -n hw.memsize 2>/dev/null || echo 0)
  PAGESZ=$(pagesize 2>/dev/null || echo 16384)
  RAM=$(vm_stat 2>/dev/null | awk -v tot="$TOTAL" -v ps="$PAGESZ" '
    /Pages active:/ {gsub(/\./,"",$3); a=$3}
    /Pages wired down:/ {gsub(/\./,"",$4); w=$4}
    /Pages occupied by compressor:/ {gsub(/\./,"",$5); c=$5}
    END {
      used=(a+w+c)*ps/1073741824;
      total=tot/1073741824;
      if (total > 0) printf "%.0f of %.0f GB", used, total;
    }')
  echo "__RAM__$RAM"
else
  MODEL=$(cat /sys/devices/virtual/dmi/id/product_name 2>/dev/null || true)
  echo "__MODEL__$MODEL"
  CPU=$(awk '{print $1}' /proc/loadavg 2>/dev/null | awk -v n="$(nproc 2>/dev/null || echo 1)" '{v=int(($1/n)*100+0.5); if(v>100) v=100; printf "%d%%", v}')
  echo "__CPU__$CPU"
  RAM=$(awk '
    /^MemTotal:/ {t=$2}
    /^MemAvailable:/ {a=$2}
    END {
      if (t > 0) printf "%.0f of %.0f GB", (t-a)/1048576, t/1048576;
    }' /proc/meminfo 2>/dev/null)
  echo "__RAM__$RAM"
fi
"#;

pub struct Health {
    pub os: String,
    pub model: String,
    pub cpu: Option<String>,
    pub ram: Option<String>,
}

fn parse_health(out: &str) -> Health {
    let mut h = Health { os: String::new(), model: String::new(), cpu: None, ram: None };
    for line in out.lines() {
        if let Some(v) = line.strip_prefix("__OS__") {
            h.os = v.trim().into();
        } else if let Some(v) = line.strip_prefix("__MODEL__") {
            h.model = v.trim().into();
        } else if let Some(v) = line.strip_prefix("__CPU__") && !v.trim().is_empty() {
            h.cpu = Some(v.trim().into());
        } else if let Some(v) = line.strip_prefix("__RAM__") && !v.trim().is_empty() {
            h.ram = Some(v.trim().into());
        }
    }
    h
}

/// Probes CPU and RAM on this local machine.
pub async fn probe_local_health() -> Health {
    let mut cmd = Command::new("/bin/sh");
    cmd.args(["-c", HEALTH_SCRIPT]).stdin(Stdio::null()).kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(5), cmd.output()).await;
    match out {
        Ok(Ok(o)) if o.status.success() => parse_health(&String::from_utf8_lossy(&o.stdout)),
        _ => Health { os: std::env::consts::OS.into(), model: String::new(), cpu: None, ram: None },
    }
}

/// Probes a remote machine over SSH for reachability, OS/model, CPU, and RAM.
pub async fn probe_remote_health(m: &Machine, path: &str) -> Result<Health, String> {
    let mut cmd = ssh_command(m, path, HEALTH_SCRIPT);
    cmd.stdin(Stdio::null()).kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(12), cmd.output())
        .await
        .map_err(|_| format!("Timed out connecting to {}.", m.name))?
        .map_err(|e| format!("Couldn't start ssh: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let msg = err.trim().lines().last().filter(|l| !l.is_empty()).unwrap_or("Couldn't connect over SSH.");
        return Err(msg.into());
    }
    Ok(parse_health(&String::from_utf8_lossy(&out.stdout)))
}

/// Lists matching subdirectories on a remote machine over SSH, starting from `/` when empty or relative.
pub async fn complete_remote_folder(m: &Machine, path: &str, prefix: &str) -> Vec<String> {
    let raw = prefix.trim();
    let inner = format!(
        r#"p={p}
if [ -z "$p" ]; then p="/";
elif [ "$p" = "~" ]; then p="$HOME/";
elif [ "${{p#~/}}" != "$p" ]; then p="$HOME/${{p#~/}}";
elif [ "${{p#/}}" = "$p" ]; then p="/$p"; fi
case "$p" in
  */) dir="$p"; needle="" ;;
  *) dir="${{p%/*}}"; [ -z "$dir" ] && dir="/"; needle="${{p##*/}}" ;;
esac
[ -d "$dir" ] || exit 0
dir="${{dir%/}}"
case "$needle" in
  .*) hidden=1 ;;
  *) hidden=0 ;;
esac
nl=$(printf '%s' "$needle" | tr '[:upper:]' '[:lower:]')
count=0
for entry in "$dir"/* "$dir"/.*; do
  [ -d "$entry" ] || continue
  base="${{entry##*/}}"
  [ "$base" = "." ] || [ "$base" = ".." ] && continue
  if [ "$hidden" = "0" ]; then
    case "$base" in .*) continue ;; esac
  fi
  if [ -n "$nl" ]; then
    bl=$(printf '%s' "$base" | tr '[:upper:]' '[:lower:]')
    case "$bl" in "$nl"*) ;; *) continue ;; esac
  fi
  printf '%s\n' "$entry"
  count=$((count + 1))
  [ "$count" -ge 50 ] && break
done"#,
        p = shell_quote(raw),
    );
    // Run via `/bin/sh -c` so remote zsh login shells don't abort on unmatched globs.
    let remote_cmd = format!("/bin/sh -c {}", shell_quote(&inner));
    let mut cmd = ssh_command(m, path, &remote_cmd);
    cmd.stdin(Stdio::null()).kill_on_drop(true);
    let Ok(Ok(out)) = tokio::time::timeout(Duration::from_secs(10), cmd.output()).await else {
        return vec![];
    };
    if !out.status.success() {
        return vec![];
    }
    let mut list: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect();
    list.sort_by_key(|a| a.to_lowercase());
    list.dedup();
    list.truncate(50);
    list
}

/// One-click install shell command for a supported CLI.
pub fn install_script(provider: Provider) -> &'static str {
    match provider {
        Provider::Claude => "curl -fsSL https://claude.ai/install.sh | bash",
        Provider::OpenCode => "curl -fsSL https://opencode.ai/install | bash",
        Provider::Antigravity => "curl -fsSL https://antigravity.google/install.sh | bash",
    }
}

/// Installs a CLI locally or on a remote machine over SSH.
pub async fn install_cli(m: &Machine, path: &str, provider: Provider) -> Result<(), String> {
    let script = install_script(provider);
    let mut cmd = if m.is_local {
        let mut c = Command::new("/bin/bash");
        c.env("PATH", path).args(["-lc", script]).stdin(Stdio::null());
        own_session(&mut c);
        c
    } else {
        let mut c = ssh_command(m, path, &format!("bash -lc {}", shell_quote(script)));
        c.stdin(Stdio::null());
        c
    };
    cmd.kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(180), cmd.output())
        .await
        .map_err(|_| format!("Installing {} timed out.", provider.name()))?
        .map_err(|e| format!("Couldn't run installer: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let msg = err.trim().lines().last().filter(|l| !l.is_empty()).unwrap_or("Install failed.");
        return Err(msg.into());
    }
    Ok(())
}

/// Wraps a command line to run inside `folder` with standard user PATHs on a remote machine.
pub fn remote_exec_script(folder: Option<&str>, env: &[(&str, &str)], bin: &str, args: &[String]) -> String {
    let mut parts = vec![
        r#"export PATH="$PATH:$HOME/.local/bin:$HOME/.claude/bin:$HOME/.opencode/bin:$HOME/.agy/bin:/opt/homebrew/bin:/usr/local/bin""#.to_string(),
        // As when casper signed them in, which has to hide SSH. agy keeps its login elsewhere over SSH, so it would
        // say it's signed out.
        "unset SSH_CONNECTION SSH_CLIENT SSH_TTY".to_string(),
    ];
    if let Some(dir) = folder {
        parts.push(format!("cd {} || exit 1", shell_quote(dir)));
    }
    for (k, v) in env {
        parts.push(format!("export {k}={}", shell_quote(v)));
    }
    let mut cmd = String::from("exec ");
    cmd.push_str(&shell_quote(bin));
    for a in args {
        cmd.push(' ');
        cmd.push_str(&shell_quote(a));
    }
    parts.push(cmd);
    parts.join("; ")
}

/// Validates a remote path string (must be absolute or start with `~`) without hitting local fs.
pub fn normalize_remote_folder(folder: &str) -> Result<String, String> {
    let f = folder.trim();
    if f.starts_with('/') || f == "~" || f.starts_with("~/") {
        Ok(f.to_string())
    } else {
        Err("Enter a full path, starting with / or ~.".into())
    }
}

/// The full path of `folder` on `m`, if there is one. Agents need it: they quote it, or get it without a shell.
pub async fn resolve_remote_folder(m: &Machine, path: &str, folder: &str) -> Result<String, String> {
    let to = match folder.strip_prefix('~') {
        Some(rest) => format!("~/{}", shell_quote(rest.trim_start_matches('/'))),
        None => shell_quote(folder),
    };
    let mut cmd = ssh_command(m, path, &format!("cd {to} && pwd"));
    cmd.stdin(Stdio::null()).kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(12), cmd.output())
        .await
        .map_err(|_| format!("Timed out connecting to {}.", m.name))?
        .map_err(|e| format!("Couldn't start ssh: {e}"))?;
    let (said, wrong) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    // A login script can print something first.
    let full = said.lines().rfind(|l| l.starts_with('/')).filter(|_| out.status.success());
    let why = wrong.trim().lines().last().unwrap_or("it didn't say where it is.");
    full.map(String::from).ok_or_else(|| format!("Couldn't open {folder} on {}: {why}", m.name))
}

/// Checks if a local path exists and is a directory (used when validating local threads).
pub fn resolve_local_folder(folder: &str) -> Result<String, String> {
    let folder = folder.trim();
    let path = match folder.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => {
            std::env::home_dir().unwrap_or_default().join(rest.trim_start_matches('/'))
        }
        _ => PathBuf::from(folder),
    };
    if !path.is_absolute() {
        return Err("Enter a full path, starting with / or ~.".into());
    }
    match Path::new(&path).canonicalize() {
        Ok(p) if p.is_dir() => Ok(p.to_string_lossy().into_owned()),
        _ => Err(format!("There's no folder at {folder}.")),
    }
}
