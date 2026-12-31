//! Live Preview backend: local/SSH port forwarding for web apps, dev-port discovery, and tool capability checks.

use crate::agent::own_session;
use crate::machines;
use crate::store::Machine;
use serde::Serialize;
use std::collections::HashMap;
use std::net::TcpListener;
use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;
use tokio::process::{Child, Command};

#[derive(Clone, Debug, Serialize)]
pub struct PreviewTarget {
    pub url: String,
    pub display: String,
    pub port: u16,
    pub forwarded: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct PreviewCapabilities {
    pub web: bool,
    pub android: bool,
    pub desktop: bool,
}

struct Forward {
    local_port: u16,
    child: Child,
}

pub struct Previews {
    forwards: Mutex<HashMap<(i64, u16), Forward>>,
}

impl Default for Previews {
    fn default() -> Self {
        Self::new()
    }
}

impl Previews {
    pub fn new() -> Self {
        Self { forwards: Mutex::new(HashMap::new()) }
    }

    /// Opens a web preview for `port` on `machine`. Local machines connect directly; remote machines use an SSH `-L` forward.
    pub async fn open_web(&self, machine: &Machine, path: &str, port: u16, sub_path: &str) -> Result<PreviewTarget, String> {
        let suffix = if sub_path.is_empty() || sub_path == "/" {
            String::new()
        } else if sub_path.starts_with('/') {
            sub_path.to_string()
        } else {
            format!("/{sub_path}")
        };
        // `localhost`, as many dev servers listen on only one of 127.0.0.1 and ::1.
        if machine.is_local {
            // A server that was just announced can need a moment.
            let mut tries = 0;
            while tokio::net::TcpStream::connect(("localhost", port)).await.is_err() {
                tries += 1;
                if tries == 10 {
                    return Err(format!("Nothing is listening on port {port} of {}.", machine.name));
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            return Ok(PreviewTarget {
                url: format!("http://localhost:{port}{suffix}"),
                display: format!("{}:{port}{suffix}", machine.name),
                port,
                forwarded: false,
            });
        }

        // Reuse an active forward if still running.
        {
            let mut map = self.forwards.lock().unwrap();
            if let Some(f) = map.get_mut(&(machine.id, port)) {
                if f.child.try_wait().ok().flatten().is_none() {
                    return Ok(PreviewTarget {
                        url: format!("http://127.0.0.1:{}{suffix}", f.local_port),
                        display: format!("{}:{port}{suffix}", machine.name),
                        port,
                        forwarded: true,
                    });
                }
                map.remove(&(machine.id, port));
            }
        }

        let local_port = free_port()?;
        let mut cmd = Command::new(machines::find_ssh(path));
        cmd.env("PATH", path);
        let mut args = machines::ssh_base_args(machine);
        let target = args.pop();
        args.extend([
            "-N".into(),
            "-o".into(),
            "ExitOnForwardFailure=yes".into(),
            "-L".into(),
            format!("127.0.0.1:{local_port}:localhost:{port}"),
        ]);
        if let Some(t) = target {
            args.push(t);
        }
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        own_session(&mut cmd);

        let mut child = cmd.spawn().map_err(|e| format!("Couldn't start SSH port forward: {e}"))?;

        // Give the forward up to 2s to bind `127.0.0.1:{local_port}` or fail fast.
        for _ in 0..20 {
            if let Ok(Some(status)) = child.try_wait() {
                return Err(format!("SSH port forward to {}:{} exited ({status}).", machine.name, port));
            }
            if tokio::net::TcpStream::connect(("127.0.0.1", local_port)).await.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }

        self.forwards.lock().unwrap().insert((machine.id, port), Forward { local_port, child });
        Ok(PreviewTarget {
            url: format!("http://127.0.0.1:{local_port}{suffix}"),
            display: format!("{}:{port}{suffix}", machine.name),
            port,
            forwarded: true,
        })
    }

    pub fn close_all(&self) {
        if let Ok(mut map) = self.forwards.lock() {
            for (_, mut f) in map.drain() {
                let _ = f.child.start_kill();
            }
        }
    }
}

fn free_port() -> Result<u16, String> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("Couldn't reserve local port: {e}"))?;
    listener.local_addr().map(|a| a.port()).map_err(|e| e.to_string())
}

const DETECT_PORTS_SCRIPT: &str = r#"
if command -v lsof >/dev/null 2>&1; then
  lsof -nP -iTCP -sTCP:LISTEN 2>/dev/null | awk 'NR>1 {print $9}' | sed -n 's/.*:\([0-9][0-9]*\)$/\1/p'
elif command -v ss >/dev/null 2>&1; then
  ss -tlnH 2>/dev/null | awk '{print $4}' | sed -n 's/.*:\([0-9][0-9]*\)$/\1/p'
fi | sort -nu
"#;

/// Detects listening dev server ports (3000–9999) locally or on a remote machine.
pub async fn detect_ports(machine: &Machine, path: &str) -> Vec<u16> {
    let mut cmd = if machine.is_local {
        let mut c = Command::new("/bin/sh");
        c.env("PATH", path).args(["-c", DETECT_PORTS_SCRIPT]).stdin(Stdio::null());
        c
    } else {
        let mut c = machines::ssh_command(machine, path, &format!("/bin/sh -c {}", machines::shell_quote(DETECT_PORTS_SCRIPT)));
        c.stdin(Stdio::null());
        c
    };
    cmd.kill_on_drop(true);
    let Ok(Ok(out)) = tokio::time::timeout(Duration::from_secs(5), cmd.output()).await else {
        return vec![];
    };
    if !out.status.success() {
        return vec![];
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.trim().parse::<u16>().ok())
        .filter(|&p| (3000..=9999).contains(&p))
        .collect()
}

/// Checks which Live Preview backends are ready on this Mac.
pub fn capabilities(path: &str) -> PreviewCapabilities {
    let has = |bin: &str| {
        std::env::split_paths(path)
            .chain(["/opt/homebrew/bin".into(), "/usr/local/bin".into(), "/usr/bin".into()])
            .any(|d| d.join(bin).is_file())
    };
    PreviewCapabilities {
        web: true,
        android: has("scrcpy") && has("adb"),
        desktop: has("websockify") || has("novnc_proxy"),
    }
}
