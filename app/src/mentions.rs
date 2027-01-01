//! `@model` and `@machine` in a message: which models and machines it names, and who gets it.
//!
//! `here` is the machine the message is written on. `None` is this one.
use crate::prefs::Prefs;
use casper_core::agent::{Info, Provider};
use casper_core::machines::MachineStatus;
use std::collections::HashSet;
use std::ops::Range;

/// A model that can be used now. `handle` is what `@` calls it, `alias` a short name its CLI has for it.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub provider: Provider,
    pub model: String,
    pub name: String,
    pub handle: String,
    pub alias: Option<String>,
    /// The machine named along with it.
    pub on: Option<(i64, String)>,
}

impl Choice {
    /// Threads from before versions were listed are saved under the short name.
    pub fn is(&self, provider: Provider, model: &str) -> bool {
        self.provider == provider && (self.model == model || self.alias.as_deref() == Some(model))
    }
}

/// A part of a message.
#[derive(Clone)]
pub enum Piece<'a> {
    Text(&'a str),
    /// Its `handle` is the name as written.
    Model(Choice),
    Machine(&'a MachineStatus),
}

/// What the CLIs on a machine offer, or those on this one until that machine has answered.
pub fn providers(prefs: &Prefs, here: Option<i64>) -> &[Info] {
    let machines = &prefs.machines;
    let local = machines.iter().find(|m| m.machine.is_local).or(machines.first());
    let m = machines.iter().find(|m| Some(m.machine.id) == here).filter(|m| !m.providers.is_empty());
    m.or(local).map_or(&[], |m| &m.providers)
}

pub fn choices(prefs: &Prefs, here: Option<i64>) -> Vec<Choice> {
    let usable = providers(prefs, here).iter().filter(|p| p.problem.is_none() && !prefs.off.contains(&p.id));
    let mut all: Vec<Choice> = usable
        .flat_map(|p| {
            p.models.iter().map(|m| Choice {
                provider: p.id,
                model: m.id.clone(),
                name: m.name.clone(),
                handle: String::new(),
                alias: m.alias.clone(),
                on: None,
            })
        })
        .collect();
    let mut taken: HashSet<String> = all.iter().filter_map(|c| c.alias.clone()).collect();
    for c in &mut all {
        let id = slug(&c.model);
        let free = [brief(&id), &id].into_iter().find(|h| !taken.contains(*h)).map(String::from);
        c.handle = free.unwrap_or_else(|| format!("{}/{id}", c.provider.id()));
        taken.insert(c.handle.clone());
    }
    all
}

fn word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn in_name(c: char) -> bool {
    word(c) || "./:-".contains(c)
}

/// A model's id in the characters a mention can have.
fn slug(model: &str) -> String {
    let mut out = String::new();
    for c in model.to_lowercase().chars() {
        if in_name(c) {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.truncate(out.trim_end_matches(|c| !word(c)).len());
    out
}

/// `claude-opus-5-6` as `opus-5-6`, `gemini-4-neon-medium` as `neon-medium`.
fn brief(id: &str) -> &str {
    let id = id.rsplit('/').next().unwrap_or(id);
    let id = match id.strip_prefix("gemini-") {
        Some(rest) => match rest.split_once('-') {
            Some((v, name)) if v == "pro" || v.parse::<f32>().is_ok() => name,
            _ => rest,
        },
        None => id.strip_prefix("claude-").unwrap_or(id),
    };
    match id.rsplit_once('-') {
        Some((name, date)) if date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => id,
    }
}

/// `Opus 5.6` and `opus-5.6` as `opus-5-6`.
pub fn tidy(s: &str) -> String {
    let split = |c: char| c.is_whitespace() || c == '.' || c == ':';
    let mut out = String::new();
    let mut gap = false;
    for c in s.to_lowercase().chars() {
        if !split(c) {
            out.push(c);
        } else if !gap {
            out.push('-');
        }
        gap = split(c);
    }
    out
}

/// The name a model shows under.
pub fn name_of(prefs: &Prefs, provider: Provider, model: &str) -> String {
    let models = providers(prefs, None).iter().filter(|p| p.id == provider).flat_map(|p| &p.models);
    let known = models.into_iter().find(|m| m.id == model || m.alias.as_deref() == Some(model));
    known.map_or_else(|| model.rsplit('/').next().unwrap_or(model).into(), |m| m.name.clone())
}

/// The model `@name` means: its handle, a CLI's own short name (`opus`), or any part of its id (`neon`, `opus-5`).
pub fn find(prefs: &Prefs, name: &str, here: Option<i64>) -> Option<Choice> {
    let t = tidy(name);
    let mut all = choices(prefs, here);
    if all.is_empty() {
        all = choices(prefs, None);
    }
    let part = |c: &Choice| {
        // Endings many models share name none of them.
        let ending = matches!(t.as_str(), "low" | "medium" | "high" | "xhigh" | "max" | "free");
        let id = tidy(c.model.rsplit('/').next().unwrap_or_default());
        !ending && t.starts_with(|c: char| c.is_ascii_lowercase()) && format!("-{id}-").contains(&format!("-{t}-"))
    };
    let at = all.iter().position(|c| c.alias.as_ref() == Some(&t));
    let at = at.or_else(|| all.iter().position(|c| tidy(&c.handle) == t)).or_else(|| all.iter().position(part))?;
    Some(all.swap_remove(at))
}

/// Where each `@name` in `text` is. An address such as `me@host` has none.
fn names(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    text.match_indices('@').filter_map(|(at, _)| {
        let starts = text[..at].chars().next_back().is_none_or(|c| c.is_whitespace() || c == '(');
        let rest = &text[at + 1..];
        let name = &rest[..rest.find(|c| !in_name(c)).unwrap_or(rest.len())];
        let name = name.trim_end_matches(|c| !word(c)); // the full stop of a sentence isn't part of it
        (starts && !name.is_empty()).then(|| at..at + 1 + name.len())
    })
}

/// The `@…` being typed right before the end of `text`, without its `@`.
pub fn typing(text: &str) -> Option<&str> {
    let (before, name) = text.rsplit_once('@')?;
    let starts = before.chars().next_back().is_none_or(|c| c.is_whitespace() || c == '(');
    (starts && name.chars().all(in_name)).then_some(name)
}

/// `text` in pieces, with what it mentions apart.
pub fn pieces<'a>(prefs: &'a Prefs, text: &'a str, here: Option<i64>) -> Vec<(Range<usize>, Piece<'a>)> {
    let mut out = vec![];
    let mut end = 0;
    for at in names(text) {
        let name = &text[at.start + 1..at.end];
        let piece = match prefs.machines.iter().find(|m| m.machine.name.eq_ignore_ascii_case(name)) {
            Some(m) => Piece::Machine(m),
            None => match find(prefs, name, here).or_else(|| find(prefs, name, None)) {
                Some(c) => Piece::Model(Choice { handle: name.into(), ..c }),
                None => continue,
            },
        };
        if at.start > end {
            out.push((end..at.start, Piece::Text(&text[end..at.start])));
        }
        end = at.end;
        out.push((at, piece));
    }
    if end < text.len() {
        out.push((end..text.len(), Piece::Text(&text[end..])));
    }
    out
}

/// Who `text` names, in order. A machine goes with the model next to it, whichever comes first:
/// - `ask @neon-medium on @homelab`: `neon-medium` on `homelab`
/// - `on @homelab use @opus`: `opus` on `homelab`
/// - `run the tests on @homelab`: this thread's model, `own`, on `homelab`, or the first one it has
pub fn mentions(
    prefs: &Prefs,
    text: &str,
    own: Option<(Provider, &str)>,
    here: Option<i64>,
) -> Vec<Choice> {
    let mut out: Vec<Choice> = vec![];
    let mut waiting: Option<&MachineStatus> = None;
    let named = pieces(prefs, text, here).into_iter().map(|p| p.1).filter(|p| !matches!(p, Piece::Text(_)));
    let mut named = named.peekable();
    while let Some(piece) = named.next() {
        let c = match piece {
            Piece::Model(c) => c,
            Piece::Machine(m) => {
                waiting = Some(m);
                continue;
            }
            Piece::Text(_) => continue,
        };
        if waiting.is_none()
            && let Some(Piece::Machine(m)) = named.peek()
        {
            waiting = Some(m);
            named.next();
        }
        let c = match waiting.take() {
            Some(m) => {
                let there = find(prefs, &c.handle, Some(m.machine.id)).unwrap_or_else(|| c.clone());
                Choice { handle: c.handle, on: Some((m.machine.id, m.machine.name.clone())), ..there }
            }
            None => c,
        };
        let place = |c: &Choice| c.on.as_ref().map(|m| m.0).or(here);
        if !out.iter().any(|f| f.is(c.provider, &c.model) && place(f) == place(&c)) {
            out.push(c);
        }
    }
    if let Some(m) = waiting {
        let mut all = choices(prefs, Some(m.machine.id));
        let at = own.and_then(|(p, model)| all.iter().position(|c| c.is(p, model))).unwrap_or(0);
        let chosen = if all.is_empty() {
            own.map(|(provider, model)| Choice {
                provider,
                model: model.into(),
                name: model.into(),
                handle: String::new(),
                alias: None,
                on: None,
            })
        } else {
            Some(all.swap_remove(at))
        };
        let on = Some((m.machine.id, m.machine.name.clone()));
        out.extend(chosen.map(|c| Choice { handle: m.machine.name.clone(), on, ..c }));
    }
    out
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use casper_core::agent::Model;
    use casper_core::store::Machine;

    fn cli(id: Provider, models: &[(&str, &str, Option<&str>)]) -> Info {
        let models = models.iter().map(|(id, name, alias)| Model {
            id: id.to_string(),
            name: name.to_string(),
            alias: alias.map(String::from),
            efforts: vec![],
        });
        Info { id, name: id.name().into(), path: None, version: None, models: models.collect(), problem: None }
    }

    pub fn machine(id: i64, name: &str, providers: Vec<Info>) -> MachineStatus {
        MachineStatus {
            machine: Machine {
                id,
                name: name.into(),
                host: String::new(),
                user: String::new(),
                port: None,
                icon: String::new(),
                is_local: id == 1,
                last_seen: None,
            },
            online: true,
            cpu: None,
            ram: None,
            active_agents: 0,
            providers,
            error: None,
        }
    }

    fn machines() -> Prefs {
        let claude = [
            ("claude-opus-5-6", "Opus 5.6", Some("opus")),
            ("claude-sonnet-5-20260101", "Sonnet 5", Some("sonnet")),
        ];
        let far = [("claude-opus-9", "Opus 9", Some("opus")), ("claude-far-1", "Far", None)];
        let gemini = [("gemini-4-neon-medium", "Neon", None), ("gemini-pro", "Pro", None)];
        let open = [("zen/claude-opus-5-6", "Opus", None), ("zen/big pickle (free)", "Pickle", None)];
        let machines = vec![
            machine(1, "laptop", vec![
                cli(Provider::Claude, &claude),
                cli(Provider::Antigravity, &gemini),
                cli(Provider::OpenCode, &open),
            ]),
            machine(2, "homelab", vec![cli(Provider::Claude, &far)]),
            machine(3, "asleep", vec![]),
        ];
        Prefs { machines, ..Prefs::default() }
    }

    /// Each target as `model@machine`, on a thread that runs Opus.
    fn who(text: &str, here: i64) -> Vec<String> {
        let own = Some((Provider::Claude, "claude-opus-5-6"));
        let named = mentions(&machines(), text, own, Some(here)).into_iter();
        named.map(|c| c.model + &c.on.map_or(String::new(), |m| format!("@{}", m.1))).collect()
    }

    #[test]
    fn handles_are_short_and_unique() {
        let handles: Vec<_> = choices(&machines(), None).into_iter().map(|c| c.handle).collect();
        let want = ["opus-5-6", "sonnet-5", "neon-medium", "pro", "zen/claude-opus-5-6", "big-pickle-free"];
        assert_eq!(handles, want);
        let mut broken = machines();
        broken.machines[0].providers[0].problem = Some("Sign in".into());
        assert_eq!(choices(&broken, None).len(), 4, "a CLI with a problem offers nothing");
        broken.off = vec![Provider::OpenCode];
        assert_eq!(choices(&broken, None).len(), 2, "nor does one that's switched off");
    }

    #[test]
    fn a_name_can_be_a_handle_an_alias_or_part_of_an_id() {
        let find = |n| find(&machines(), n, None).map(|c| c.model);
        for (name, model) in [
            ("opus", "claude-opus-5-6"),
            ("Opus-5.6", "claude-opus-5-6"),
            ("opus-5", "claude-opus-5-6"),
            ("neon", "gemini-4-neon-medium"),
            ("zen/claude-opus-5-6", "zen/claude-opus-5-6"),
        ] {
            assert_eq!(find(name).as_deref(), Some(model), "{name}");
        }
        for name in ["medium", "5", "pus", "someone"] {
            assert_eq!(find(name), None, "{name}");
        }
    }

    #[test]
    fn messages_go_to_whom_they_name() {
        for (text, want) in [
            ("just a question", vec![]),
            ("@sonnet check this", vec!["claude-sonnet-5-20260101"]),
            ("@sonnet, then (@neon).", vec!["claude-sonnet-5-20260101", "gemini-4-neon-medium"]),
            ("@sonnet and @sonnet again", vec!["claude-sonnet-5-20260101"]),
            ("mail me@sonnet or @nobody", vec![]),
            ("ask @neon-medium on @homelab", vec!["gemini-4-neon-medium@homelab"]),
            ("ask @opus on @homelab", vec!["claude-opus-9@homelab"]),
            ("on @homelab use @opus", vec!["claude-opus-9@homelab"]),
            ("@opus here and @opus on @homelab", vec!["claude-opus-5-6", "claude-opus-9@homelab"]),
            ("on @homelab use @opus, then @sonnet", vec!["claude-opus-9@homelab", "claude-sonnet-5-20260101"]),
            ("run the tests on @Homelab", vec!["claude-opus-9@homelab"]),
            ("run the tests on @asleep", vec!["claude-opus-5-6@asleep"]),
            ("日本語 @sonnet　お願い", vec!["claude-sonnet-5-20260101"]),
        ] {
            assert_eq!(who(text, 1), want, "{text}");
        }
    }

    #[test]
    fn a_thread_elsewhere_means_the_models_it_has_there() {
        assert_eq!(who("@opus go on", 2), ["claude-opus-9"]);
        assert_eq!(who("@far go on", 2), ["claude-far-1"]);
        assert_eq!(who("@sonnet go on", 2), ["claude-sonnet-5-20260101"], "known here at least");
    }

    #[test]
    fn pieces_put_the_text_back_together() {
        let (machines, text) = (machines(), "ask @opus, é, on @homelab. Or @nobody");
        let pieces = pieces(&machines, text, None);
        assert_eq!(pieces.iter().map(|(at, _)| &text[at.clone()]).collect::<String>(), text);
        let kinds: String = pieces.iter().map(|p| match p.1 {
            Piece::Text(_) => 't',
            Piece::Model(_) => 'm',
            Piece::Machine(_) => 'h',
        }).collect();
        assert_eq!(kinds, "tmtht");
    }

    #[test]
    fn only_a_name_at_the_end_is_being_typed() {
        assert_eq!(typing("ask @op"), Some("op"));
        assert_eq!(typing("@"), Some(""));
        assert_eq!(typing("(@zen/x"), Some("zen/x"));
        assert_eq!(typing("ask @op "), None);
        assert_eq!(typing("me@op"), None);
    }
}
