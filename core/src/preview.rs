//! Live Preview backend: local/SSH port forwarding for web apps and dev-port discovery.

use crate::agent::own_session;
use crate::machines;
use crate::store::{Item, Machine};
use std::collections::HashMap;
use std::net::TcpListener;
use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;
use tokio::process::{Child, Command};

/// A port, and the path after it.
pub type Address = (u16, String);

pub const LOCAL_HOSTS: [&str; 5] = ["localhost", "127.0.0.1", "0.0.0.0", "[::1]", "[::]"];

/// The first dev server's address in `text`.
pub fn dev_url(text: &str) -> Option<Address> {
    text.match_indices("://").find_map(|(at, _)| {
        let prefix = &text.as_bytes()[..at];
        if !prefix.last_chunk::<4>().is_some_and(|s| s.eq_ignore_ascii_case(b"http"))
            && !prefix.last_chunk::<5>().is_some_and(|s| s.eq_ignore_ascii_case(b"https"))
        {
            return None;
        }
        let rest = &text[at + 3..];
        let host = LOCAL_HOSTS.iter().find(|h| rest.get(..h.len()).is_some_and(|r| r.eq_ignore_ascii_case(h)))?;
        let rest = rest[host.len()..].strip_prefix(':')?;
        let digits = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
        let port = rest[..digits].parse().ok().filter(|p| *p >= 1000)?;
        let path = Some(&rest[digits..]).filter(|p| p.starts_with('/')).unwrap_or_default();
        let ends = |c: char| c.is_whitespace() || c.is_control() || "\"'`)]<>*".contains(c);
        let path = path[..path.find(ends).unwrap_or(path.len())].trim_end_matches(['.', ',', ';', ':', '!', '?']);
        Some((port, path.into()))
    })
}

/// The dev server an item mentions, once it's done.
pub fn said(i: &Item) -> Option<Address> {
    let field = match i.kind.as_str() {
        _ if i.open => return None, // half a port could be there
        "text" => "text",
        "tool" => "output",
        _ => return None,
    };
    i.body[field].as_str().and_then(dev_url)
}

#[derive(Clone, Debug)]
pub struct PreviewTarget {
    pub url: String,
    pub display: String,
    pub port: u16,
    pub forwarded: bool,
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
                if matches!(f.child.try_wait(), Ok(None)) {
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
        let target = args.pop().expect("SSH arguments end with the destination");
        args.extend([
            "-N".into(),
            "-o".into(),
            "ExitOnForwardFailure=yes".into(),
            "-L".into(),
            format!("127.0.0.1:{local_port}:localhost:{port}"),
        ]);
        args.push(target);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .kill_on_drop(true);
        own_session(&mut cmd);

        let mut child = cmd.spawn().map_err(|e| format!("Couldn't start SSH port forward: {e}"))?;

        // Give the forward up to 2s to bind `127.0.0.1:{local_port}` or fail fast.
        let ready = async {
            loop {
                if let Some(status) = child.try_wait().map_err(|e| format!("Couldn't check SSH port forward: {e}"))? {
                    return Err(format!("SSH port forward to {}:{port} exited ({status}).", machine.name));
                }
                if tokio::net::TcpStream::connect(("127.0.0.1", local_port)).await.is_ok() {
                    return Ok(());
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(2), ready)
            .await
            .map_err(|_| format!("SSH port forward to {}:{port} timed out.", machine.name))??;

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

#[cfg(test)]
mod tests {
    use super::dev_url;

    #[test]
    fn dev_servers_are_found() {
        let is = |text: &str, port, path: &str| assert_eq!(dev_url(text), Some((port, path.into())), "{text}");
        is(&format!("{}éHtTp://localhost:5000", "abc://".repeat(10000)), 5000, "");
        is("  ➜  Local:   http://localhost:5173/", 5173, "/");
        is("See **HTTP://127.0.0.1:3000**.", 3000, "");
        is("(http://0.0.0.0:8000/a?b=1#c)", 8000, "/a?b=1#c");
        is("Open http://localhost:4321/docs.", 4321, "/docs");
        is("Docs: https://a.b:4000 and https://[::1]:8443/x", 8443, "/x");
        for text in ["http://localhost", "http://localhost:80", "http://a.b:5173", "ftp://localhost:5173", "é://", ""] {
            assert_eq!(dev_url(text), None, "{text}");
        }
    }
}
