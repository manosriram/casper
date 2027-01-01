//! Agents on other machines. Each runs on its own there, with files for what it's told and what it says. So it carries on
//! when the connection drops, such as while this computer sleeps, and casper reads on from where it was.

use crate::machines::{shell_quote, ssh_command, ssh_command_with_tunnel};
use crate::store::Machine;
use serde_json::Value;
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Child;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::{sleep, timeout};

/// Comes before the agent's output, as a login script can print something first.
const ATTACHED: &str = "casper-attached";
/// Comes after the agent's output, before and after its last errors. What it says itself is JSON.
const ENDED: &str = "casper-ended";
/// How long the connection can be gone before the user hears of it. Waking up takes a few seconds.
const PATIENCE: Duration = Duration::from_secs(5);

/// Runs the agent. `$0` is the run's key, which also tells its process from others.
const RUN: &str = r#"d="$HOME/.casper/runs/$0"
tail -c +1 -f "$d/in" > "$d/pipe" &
( AGENT ) < "$d/pipe" >> "$d/out" 2> "$d/err"
{ echo; echo ENDED; tail -c 4096 "$d/err"; echo; echo ENDED; } >> "$d/out"
kill $!"#;

/// Starts the run `$k` if it's new, then passes on what the agent says after the first `$from` bytes, and what it's told.
/// Messages are numbered, so one that's sent again after a dropped connection isn't passed on twice.
const ATTACH: &str = r#"d="$HOME/.casper/runs/$k"
alive() {
  p=$(cat "$d/pid") && kill -0 "$p" || return 1
  case "$(ps -ww -o args= -p "$p" || tr '\0' ' ' < "/proc/$p/cmdline")" in *"$k"*) ;; *) return 1 ;; esac
}
if [ "$from" = 0 ] && (umask 077; mkdir -p "$HOME/.casper/runs" && mkdir "$d") 2>/dev/null; then
  : > "$d/in"; : > "$d/out"; mkfifo "$d/pipe"
  # In a process group of its own, so all of it can be ended. macOS has no setsid, and dash no set -m without a terminal.
  if command -v setsid >/dev/null 2>&1; then
    setsid /bin/sh -c "$run" "$k" </dev/null >/dev/null 2>&1 &
  else
    set -m; /bin/sh -c "$run" "$k" </dev/null >/dev/null 2>&1 &
  fi
  echo $! > "$d/pid"
  set +m
fi
gone() { echo; echo ENDED; echo "The agent isn't running there any more. The machine may have restarted."; echo ENDED; }
if [ ! -f "$d/out" ]; then echo ATTACHED; gone; exit; fi
if ! alive 2>/dev/null && [ "$(tail -n 1 "$d/out")" != ENDED ]; then gone >> "$d/out"; fi
echo ATTACHED
exec 2>/dev/null # or what bash says about ended jobs could end it here, before the last line
tail -c +$((from + 1)) -f "$d/out" &
t=$!
while IFS=' ' read -r n line; do
  [ "$n" -gt $(($(wc -l < "$d/in"))) ] && printf '%s\n' "$line" >> "$d/in"
done
kill $t"#;

/// Ends runs and removes their files. One that's gone already is fine.
const END: &str = r#"for k in $keys; do
  d="$HOME/.casper/runs/$k"
  [ -d "$d" ] || continue
  p=$(cat "$d/pid" 2>/dev/null)
  what=$( (ps -ww -o args= -p "$p" || tr '\0' ' ' < "/proc/$p/cmdline") 2>/dev/null)
  case "$what" in *"$k"*)
    kill -TERM "-$p"
    i=0
    while kill -0 "-$p" 2>/dev/null && [ $i -lt 20 ]; do sleep 0.1; i=$((i + 1)); done
    kill -KILL "-$p" 2>/dev/null ;;
  esac
  rm -rf "$d"
done
exit 0"#;

#[derive(Clone)]
pub struct Run {
    /// Letters and digits that no other run has.
    pub key: String,
    pub machine: Machine,
    /// Where to look for `ssh`.
    pub path: String,
    /// The shell command that is the agent.
    pub agent: String,
    /// casper's MCP server, which the agent reaches through the connection.
    pub port: Option<u16>,
}

pub enum News {
    Said(Value),
    /// The connection is gone, or back.
    Away(bool),
    /// It stopped, and what it said about that.
    Ended(String),
}

enum Over {
    Dropped { attached: bool, error: String },
    Ended(String),
    /// casper let go of it.
    Left,
}

/// What survives a connection.
#[derive(Default)]
struct Talk {
    told: Vec<String>,
    read: usize,
    /// The agent's last errors, once it has ended.
    last: Option<String>,
}

impl Talk {
    fn tell(&mut self, m: &Value) -> &str {
        self.told.push(format!("{} {m}\n", self.told.len() + 1));
        self.told.last().map_or("", |l| l)
    }
}

fn in_sh(script: &str) -> String {
    // The login shell can be one that reads scripts differently.
    format!("/bin/sh -c {}", shell_quote(script))
}

impl Run {
    fn attach(&self, from: usize) -> String {
        let run = RUN.replace("ENDED", ENDED).replace("AGENT", &self.agent);
        let attach = ATTACH.replace("ATTACHED", ATTACHED).replace("ENDED", ENDED);
        in_sh(&format!("k={} from={from} run={}\n{attach}", self.key, shell_quote(&run)))
    }

    /// Passes on what the agent says until it ends, or until `told` closes. That leaves it running: see `end`.
    pub async fn follow(self, mut told: UnboundedReceiver<Value>, mut news: impl FnMut(News)) {
        let (mut talk, mut wait) = (Talk::default(), Duration::from_secs(1));
        let (mut known, mut away, mut since) = (false, false, Instant::now());
        loop {
            let mut ssh = ssh_command_with_tunnel(&self.machine, &self.path, &self.attach(talk.read), self.port);
            let over = match ssh.kill_on_drop(true).spawn() {
                Ok(child) => listen(child, &mut talk, &mut told, &mut away, &mut news).await,
                Err(e) => Over::Dropped { attached: false, error: format!("Couldn't start ssh: {e}") },
            };
            match over {
                Over::Left => return,
                Over::Ended(error) => return news(News::Ended(error)),
                Over::Dropped { attached: false, error } if !known => return news(News::Ended(error)),
                Over::Dropped { attached: true, .. } => {
                    (known, since, wait) = (true, Instant::now(), Duration::from_secs(1));
                }
                Over::Dropped { .. } => {}
            }
            if !away && since.elapsed() > PATIENCE {
                away = true;
                news(News::Away(true));
            }
            let pause = sleep(wait);
            tokio::pin!(pause);
            loop {
                tokio::select! {
                    () = &mut pause => break,
                    m = told.recv() => match m {
                        Some(m) => drop(talk.tell(&m)),
                        None => return,
                    },
                }
            }
            wait = (wait * 2).min(Duration::from_secs(10));
        }
    }
}

/// One connection, from start to end.
async fn listen(
    mut ssh: Child,
    talk: &mut Talk,
    told: &mut UnboundedReceiver<Value>,
    away: &mut bool,
    news: &mut impl FnMut(News),
) -> Over {
    let (Some(mut stdin), Some(stdout), Some(stderr)) = (ssh.stdin.take(), ssh.stdout.take(), ssh.stderr.take()) else {
        return Over::Dropped { attached: false, error: String::new() };
    };
    let errors = tokio::spawn(tail(stderr));
    // If this or a later write fails, so does reading, and the next connection sends it again.
    let _ = stdin.write_all(talk.told.concat().as_bytes()).await;
    let (mut out, mut line, mut attached) = (BufReader::new(stdout), Vec::new(), false);
    loop {
        tokio::select! {
            m = told.recv() => match m {
                Some(m) => drop(stdin.write_all(talk.tell(&m).as_bytes()).await),
                None => return Over::Left,
            },
            // If the other branch wins, what was read so far stays in `line`.
            _ = out.read_until(b'\n', &mut line) => {
                if !line.ends_with(b"\n") {
                    break; // half a line is read again next time
                }
                let text = String::from_utf8_lossy(&line);
                if !attached {
                    attached = text.trim() == ATTACHED;
                    if attached && std::mem::take(away) {
                        news(News::Away(false));
                    }
                } else {
                    talk.read += line.len();
                    match (&mut talk.last, text.trim() == ENDED) {
                        (None, true) => talk.last = Some(String::new()),
                        (Some(error), true) => return Over::Ended(error.trim().into()),
                        (Some(error), false) => error.push_str(&text),
                        (None, false) => {
                            if let Ok(m) = serde_json::from_slice(&line) {
                                news(News::Said(m));
                            }
                        }
                    }
                }
                line.clear();
            }
        }
    }
    let error = timeout(Duration::from_secs(1), errors).await.ok().and_then(Result::ok).unwrap_or_default();
    Over::Dropped { attached, error }
}

/// The last of what a program says, once it's done.
pub async fn tail(mut from: impl AsyncRead + Unpin) -> String {
    let (mut tail, mut buf) = (Vec::new(), [0; 4096]);
    while let Ok(n @ 1..) = from.read(&mut buf).await {
        tail.extend_from_slice(&buf[..n]);
        tail.drain(..tail.len().saturating_sub(4096));
    }
    String::from_utf8_lossy(&tail).trim().to_string()
}

/// Ends runs on `machine`, and says whether that's certain. It isn't if the machine can't be reached `within` this time.
/// Blocks, as quitting has to wait for it.
pub fn end(machine: &Machine, path: &str, keys: &[String], within: Duration) -> bool {
    let script = in_sh(&format!("keys={}\n{END}", shell_quote(&keys.join(" "))));
    let mut ssh = ssh_command(machine, path, &script).into_std();
    let Ok(mut ssh) = ssh.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else { return false };
    let start = Instant::now();
    while start.elapsed() < within {
        match ssh.try_wait() {
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            done => return done.ok().flatten().is_some_and(|s| s.success()),
        }
    }
    let _ = ssh.kill();
    let _ = ssh.wait();
    false
}
