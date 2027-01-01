//! Signs a CLI in with the browser on this Mac, wherever the CLI runs.

use crate::agent::{Provider, own_session};
use crate::machines;
use crate::store::Machine;
use reqwest::Url;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::TcpStream;
use tokio::process::{Child, Command};
use tokio::sync::oneshot;
use tokio::time::{sleep, timeout};

/// Runs the CLI it's given with stand-ins for what opens a browser, which say the page instead. The CLI mustn't notice
/// SSH, or it asks for a code to be pasted. It ends when stdin does, so none is left behind when casper stops waiting.
const SCRIPT: &str = r#"
unset SSH_CONNECTION SSH_CLIENT SSH_TTY CLAUDECODE
d=$(mktemp -d) || exit 1
: > "$d/page"
printf '#!/bin/sh\nfor page; do :; done\nprintf "\\n__PAGE__%%s\\n" "$page" >> "%s/page"\n' "$d" > "$d/open"
chmod +x "$d/open" && cp "$d/open" "$d/xdg-open"
export BROWSER="$d/open" PATH="$d:$PATH"
exec 3<&0
tail -f "$d/page" & t=$!
"$@" </dev/null 2>&1 & p=$!
(cat <&3 >/dev/null; kill $p 2>/dev/null) &
wait $p; s=$?
kill $t; rm -rf "$d"
printf '\n__DONE__%s\n' $s
"#;

fn args(cli: Provider) -> &'static [&'static str] {
    match cli {
        Provider::Claude => &["auth", "login", "--claudeai"],
        Provider::OpenCode => &["auth", "login", "--standalone", "opencode", "--method", "device"],
        Provider::Antigravity => &["login"],
    }
}

/// The page to sign in on, if `said` is one that belongs to the CLI. Another machine doesn't get to open any other.
fn page(cli: Provider, said: &str) -> Option<Url> {
    let url = Url::parse(said).ok().filter(|u| u.scheme() == "https")?;
    let homes: &[&str] = match cli {
        Provider::Claude => &["claude.ai", "claude.com"],
        Provider::OpenCode => &["opencode.ai"],
        Provider::Antigravity => &["accounts.google.com"],
    };
    let host = url.host_str()?;
    homes.iter().any(|h| host == *h || host.strip_suffix(h).is_some_and(|sub| sub.ends_with('.'))).then_some(url)
}

/// The port on the CLI's machine where it waits for the browser to come back, if it does.
fn port(page: &Url) -> Option<u16> {
    let back = page.query_pairs().find(|q| q.0 == "redirect_uri")?.1;
    let back = Url::parse(&back).ok()?;
    matches!(back.host_str(), Some("localhost" | "127.0.0.1")).then(|| back.port()).flatten()
}

/// Makes `port` here lead to the same one on `m`, until it's dropped.
async fn forward(m: &Machine, path: &str, port: u16) -> Result<Child, String> {
    let mut cmd = Command::new(machines::find_ssh(path));
    // A connection of its own, as a shared one would keep the port open afterwards.
    cmd.env("PATH", path).args(["-o", "ControlPath=none", "-N", "-o", "ExitOnForwardFailure=yes"]);
    cmd.args(["-L", &format!("127.0.0.1:{port}:localhost:{port}")]).args(machines::ssh_base_args(m));
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
    own_session(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| format!("Couldn't start ssh: {e}"))?;
    for _ in 0..100 {
        if child.try_wait().ok().flatten().is_some() {
            break;
        }
        if TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
            return Ok(child);
        }
        sleep(Duration::from_millis(100)).await;
    }
    Err(format!("Couldn't connect the browser to {}. Try again.", m.name))
}

/// `open` gets the page to show. Returns once the CLI says it's done, which doesn't have to mean it's signed in.
pub async fn sign_in(m: &Machine, path: &str, cli: Provider, open: oneshot::Sender<String>) -> Result<(), String> {
    let name = cli.name();
    let found = if m.is_local { cli.find(path) } else { Some(cli.bin().into()) };
    let bin = found.ok_or_else(|| format!("{name} isn't installed."))?.to_string_lossy().into_owned();
    let words = ["-c", SCRIPT, "sh", &bin].into_iter().chain(args(cli).iter().copied()).map(String::from);
    let words: Vec<String> = words.collect();
    let mut cmd = if m.is_local {
        let mut cmd = Command::new("/bin/sh");
        cmd.env("PATH", path).args(words).stdin(Stdio::piped()).stdout(Stdio::piped());
        own_session(&mut cmd);
        cmd
    } else {
        machines::ssh_command(m, path, &machines::remote_exec_script(None, &[], "/bin/sh", &words))
    };
    let mut child = cmd.stderr(Stdio::null()).spawn().map_err(|e| e.to_string())?;
    // Dropped at the end, whichever that is, so the script ends the CLI and cleans up. Killing it wouldn't.
    let _stdin = child.stdin.take();
    let mut lines = BufReader::new(child.stdout.take().ok_or("No output.")?).lines();

    let (mut open, mut tunnel, mut last) = (Some(open), None, String::new());
    loop {
        let wait = Duration::from_secs(if open.is_some() { 60 } else { 300 });
        let line = timeout(wait, lines.next_line()).await;
        let line = line.map_err(|_| format!("Signing in to {name} took too long. Try again."))?;
        let Some(line) = line.map_err(|e| e.to_string())? else {
            return Err(format!("The connection to {} was lost. Try again.", m.name));
        };
        if let Some(code) = line.strip_prefix("__DONE__") {
            // The browser may still be getting its answer.
            tokio::spawn(async move {
                sleep(Duration::from_secs(2)).await;
                drop(tunnel);
            });
            return if code == "0" { Ok(()) } else { Err(format!("{name} couldn't sign in. {last}").trim().into()) };
        }
        let said = match cli {
            // It only says the page, with the code already in it.
            Provider::OpenCode => line.find("https://").and_then(|at| line[at..].split_whitespace().next()),
            _ => line.strip_prefix("__PAGE__"),
        };
        if let Some(page) = said.and_then(|s| page(cli, s)) {
            if let Some(open) = open.take() {
                if let Some(port) = port(&page).filter(|_| !m.is_local) {
                    tunnel = Some(forward(m, path, port).await?);
                }
                open.send(page.into()).map_err(|_| "The sign-in was cancelled.")?;
            }
        } else if line.chars().any(char::is_alphabetic) && !line.contains("://") {
            last = line.trim().into();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_clis_own_pages_open() {
        let back = "https://claude.com/cai/oauth/authorize?code=true&redirect_uri=http%3A%2F%2Flocalhost%3A64810%2Fcallback";
        assert_eq!(page(Provider::Claude, back).as_ref().and_then(port), Some(64810));
        let device = "https://opencode.ai/console/device?user_code=AB-CD";
        assert_eq!(page(Provider::OpenCode, device).as_ref().map(port), Some(None));
        for other in ["http://claude.ai/x", "https://claude.ai.evil.com/x", "https://evilclaude.ai/x", "file:///etc", device] {
            assert!(page(Provider::Claude, other).is_none(), "{other}");
        }
    }
}
