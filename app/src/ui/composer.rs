//! Where the user writes: mention pills, the list that suggests them, who gets the message, and the model.
use super::folder::FolderPicker;
use super::picker::{ModelPicker, Models, machine_picker};
use super::transcript::{ActionFailed, Transcript};
use super::{button, machine_icon, off, provider_icon};
use crate::mentions::{Choice, Piece, choices, find, mentions, name_of, pieces, providers, tidy, typing};
use crate::state::{Change, State, short};
use crate::theme::Palette;
use casper_core::agent::Provider;
use casper_core::threads::{Status, Summary};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::input::{
    Backspace, Enter, Escape, IndentInline, InlineToken, InputContent, InputEvent, InputToken, MoveDown, MoveUp,
    Textarea, TextareaState,
};
use gpui_kit::component::select::SelectEvent;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::{prelude::*, *};
use std::ops::Range;
use std::pin::Pin;

/// Something `@` can name.
#[derive(Clone, PartialEq)]
enum Hit {
    /// With the name of its CLI.
    Model(Choice, SharedString),
    Machine { name: String, icon: String, active: usize },
}

/// The `@…` being typed: where it is, and what it could be.
struct Typed {
    at: Range<usize>,
    hits: Vec<Hit>,
    active: usize,
    /// It's already the whole name of the first one, so Enter sends.
    whole: bool,
}

pub struct Composer {
    state: Entity<State>,
    transcript: Entity<Transcript>,
    input: Entity<TextareaState>,
    /// The thread whose draft is in `input`, or `None` for New Thread's.
    thread: Option<i64>,
    /// Whether Settings hides this.
    hidden: bool,
    typed: Option<Typed>,
    /// Where Escape closed the list.
    dismissed: Option<Range<usize>>,
    error: Option<SharedString>,
    /// The threads whose message is on its way.
    sending: Vec<Option<i64>>,
    picker: ModelPicker,
    /// The list of folders, while it's open.
    folders: Option<(Entity<FolderPicker>, Subscription)>,
    /// What was sent before, last one first.
    past: Vec<String>,
    /// The machine and folder that New Thread's are from.
    place: (i64, String),
    /// Which of them shows, and how it reads there. Once it's changed, it's a draft like any other.
    shown: Option<(usize, SharedString)>,
    /// The draft that it replaced.
    kept: String,
}

/// What the message goes to if it names nobody: the open thread's model, or the one a new thread starts with.
/// That's the chosen one, else the one from Settings, the last one used, or the first there is.
/// The effort levels a model can think at, least first. Other CLIs' models have none.
fn efforts(s: &State, provider: Provider, model: &str, here: i64) -> Vec<String> {
    let cli = providers(&s.prefs, Some(here)).iter().find(|p| p.id == provider);
    let m = cli.and_then(|c| c.models.iter().find(|m| m.id == model || m.alias.as_deref() == Some(model)));
    m.map_or(vec![], |m| m.efforts.clone())
}

/// A button with a menu of the effort levels. The one chosen is for every Claude thread's next message.
fn effort_picker(state: &Entity<State>, chosen: Option<String>, levels: Vec<String>) -> impl IntoElement {
    let name = SharedString::from(chosen.as_ref().map_or("Default effort".into(), |e| format!("{e} effort")));
    let state = state.downgrade();
    button("effort-picker")
        .ghost()
        .small()
        .child(name.clone())
        .dropdown_caret(true)
        .accessibility_label(format!("Effort: {name}"))
        .dropdown_menu(move |menu, _, _| {
            let rows = std::iter::once(None).chain(levels.iter().cloned().map(Some)).map(|level| {
                let label = level.clone().unwrap_or("Default".into());
                let (state, checked) = (state.clone(), level == chosen);
                PopupMenuItem::new(label).checked(checked).on_click(move |_, _, cx| {
                    let level = level.clone();
                    let _ = state.update(cx, |s, cx| s.set(|p| p.effort = level, cx));
                })
            });
            rows.fold(menu.min_w(px(140.)), |menu, row| menu.item(row))
        })
}

fn own(s: &State) -> Option<(Provider, String, i64)> {
    if s.current.is_some() {
        return s.thread().map(|t| (t.thread.provider, t.thread.model.clone(), t.thread.machine_id));
    }
    let all = choices(&s.prefs, s.here());
    let usable = |provider, model: &str| all.iter().find(|c| c.is(provider, model));
    let chosen = s.model.as_ref().and_then(|m| usable(m.0, &m.1));
    let chosen = chosen.or_else(|| s.prefs.start.as_ref().and_then(|m| usable(m.0, &m.1)));
    // A linked thread has the model that was mentioned, which isn't the one the user works with.
    let last = || {
        let own = s.threads.iter().find(|t| t.thread.parent.is_none());
        own.and_then(|t| usable(t.thread.provider, &t.thread.model))
    };
    let start = chosen.or_else(last).or(all.first())?;
    Some((start.provider, start.model.clone(), s.here()?))
}

/// Who gets the message.
struct Route {
    /// The ones who do a part of it, for the agent of this thread.
    to: Vec<Choice>,
    /// Whether this thread gets it first.
    starts: bool,
}

impl Route {
    fn of(s: &State, text: &str) -> Self {
        let Some((provider, model, here)) = own(s) else { return Self { to: vec![], starts: true } };
        let own = (provider, model.as_str());
        let mut to = mentions(&s.prefs, text, Some(own), Some(here));
        let first = to.first().is_some_and(|c| c.is(own.0, own.1) && c.on.as_ref().is_none_or(|m| m.0 == here));
        if first {
            to.remove(0);
        }
        // A new thread starts with its own model, whoever is named.
        Self { starts: first || to.is_empty() || s.current.is_none(), to }
    }

    fn describe(&self) -> String {
        let name = |c: &Choice| c.on.as_ref().map_or(c.name.clone(), |m| format!("{} on {}", c.name, m.1));
        let names = self.to.iter().map(name).collect::<Vec<_>>().join(", ");
        match self.to.len() {
            0 => names,
            1 if !self.starts => format!("Opens a linked thread with {names}"),
            _ => format!("Can ask {names}"),
        }
    }
}

/// `text` with pills for what it mentions.
fn with_pills(s: &State, text: &str) -> InputContent {
    let here = s.here();
    let mut out = InputContent::new(text.to_string());
    for (at, piece) in pieces(&s.prefs, text, here) {
        let token = match piece {
            Piece::Text(_) => continue,
            Piece::Model(c) => pill(&Hit::Model(c, SharedString::default())),
            Piece::Machine(m) => {
                let (name, icon) = (text[at.start + 1..at.end].to_string(), m.machine.icon.clone());
                pill(&Hit::Machine { name, icon, active: 0 })
            }
        };
        // It can't fail for a piece of `text`. If it does, that's text without a pill.
        out = out.clone().with_token(at, token).unwrap_or(out);
    }
    out
}

/// Its ID says which icon it has.
fn pill(hit: &Hit) -> InlineToken {
    let (id, name) = match hit {
        Hit::Model(c, _) => (c.provider.id().to_string(), &c.handle),
        Hit::Machine { name, icon, .. } => (format!("machine:{icon}"), name),
    };
    InlineToken::new(id, format!("@{name}")).with_label(name.clone())
}

/// What `query` could mean, best first.
fn hits(s: &State, query: &str) -> Vec<Hit> {
    let (prefs, here) = (&s.prefs, s.here());
    let (q, meant) = (tidy(query), find(prefs, query, here));
    let clis = providers(prefs, here);
    let cli = |c: &Choice| clis.iter().find(|p| p.id == c.provider).map_or("", |p| &p.name);
    let fit = |c: &Choice| {
        if meant.as_ref() == Some(c) {
            return Some(0);
        }
        let names = [c.alias.as_deref().unwrap_or_default(), &c.handle, &c.name, cli(c)].map(tidy);
        let starts = names.iter().any(|n| n.starts_with(&q));
        if starts { Some(1) } else { names.iter().any(|n| n.contains(&q)).then_some(2) }
    };
    // The ones used last come first.
    let used = |c: &Choice| {
        let last = s.threads.iter().position(|t| c.is(t.thread.provider, &t.thread.model));
        last.unwrap_or(usize::MAX)
    };
    let all = choices(prefs, here).into_iter();
    let mut models: Vec<_> = all.filter_map(|c| Some(((fit(&c)?, used(&c)), c))).collect();
    models.sort_by_key(|m| m.0);
    let models = models.into_iter().take(7).map(|(_, c)| {
        let cli = SharedString::from(cli(&c).to_string());
        Hit::Model(c, cli)
    });
    let q = query.to_lowercase();
    let machines = prefs.machines.iter().filter(|m| m.online && m.machine.name.to_lowercase().contains(&q)).take(5);
    let machines = machines.map(|m| Hit::Machine {
        name: m.machine.name.clone(),
        icon: m.machine.icon.clone(),
        active: m.active_agents,
    });
    models.chain(machines).collect()
}

impl Composer {
    pub fn new(
        state: Entity<State>,
        transcript: Entity<Transcript>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx).submit_on_enter(true).auto_grow(1, 9)
        });
        let picker = ModelPicker::new(window, cx);
        cx.observe(&input, |this, _, cx| this.look(cx)).detach();
        cx.subscribe_in(&input, window, |this, _, e: &InputEvent, window, cx| match e {
            InputEvent::PressEnter { shift: false, .. } => this.go(window, cx),
            InputEvent::Blur => {
                this.typed = None;
                cx.notify();
            }
            _ => {}
        })
        .detach();
        cx.subscribe_in(&state, window, |this, _, _: &Change, window, cx| this.switch(window, cx)).detach();
        cx.observe_in(&state, window, |this, state, window, cx| {
            let hidden = state.read(cx).settings.is_some();
            if this.hidden && !hidden {
                this.input.update(cx, |i, cx| i.focus(window, cx));
            }
            this.hidden = hidden;
            let s = state.read(cx);
            if s.current.is_none() && this.thread.is_none() && s.place() != this.place {
                (this.past, this.shown) = (vec![], None);
                this.remember(cx);
            }
            this.offer(window, cx);
        })
        .detach();
        // It says when a model couldn't be set, and then the old one is right again.
        cx.subscribe_in(
            &transcript,
            window,
            |this, _, _: &ActionFailed, window, cx| this.offer(window, cx),
        )
        .detach();
        cx.subscribe(&picker.list, |this, _, e: &SelectEvent<Models>, cx| {
            let SelectEvent::Confirm(Some(model)) = e else { return };
            let s = this.state.read(cx);
            if s.current.is_none() {
                let model = Some(model.clone());
                this.state.update(cx, |s, cx| {
                    s.model = model;
                    cx.notify();
                });
            } else if let Some(t) = s.thread().filter(|t| t.thread.model != model.1) {
                let set = s.set_model(t.thread.id, model.1.clone());
                this.transcript.update(cx, |t, cx| t.attempt(set, cx));
            }
        })
        .detach();
        let mut this = Self {
            state,
            transcript,
            input,
            thread: None,
            hidden: false,
            typed: None,
            dismissed: None,
            error: None,
            sending: vec![],
            picker,
            folders: None,
            past: vec![],
            place: Default::default(),
            shown: None,
            kept: String::new(),
        };
        this.load(window, cx);
        this
    }

    /// Brings the draft of the thread that's open now.
    fn switch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.read(cx).current != self.thread {
            self.load(window, cx);
        }
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let s = self.state.read(cx);
        self.thread = s.current;
        let draft = with_pills(s, s.drafts.get(&s.current).map_or("", |d| d));
        (self.typed, self.dismissed, self.error, self.folders) = (None, None, None, None);
        (self.past, self.shown) = (vec![], None);
        self.fill(draft, window, cx);
        self.remember(cx);
        let hint = match self.thread {
            Some(_) => "Reply, or type @ for a model or machine",
            None => "What should casper do?",
        };
        self.input.update(cx, |i, cx| {
            i.set_placeholder(hint, window, cx);
            i.focus(window, cx);
        });
        self.offer(window, cx);
    }

    fn fill(&self, text: InputContent, window: &mut Window, cx: &mut Context<Self>) {
        let end = text.text().len();
        self.input.update(cx, |i, cx| {
            i.set_value(text, window, cx);
            i.set_selected_range(end..end, cx);
        });
    }

    /// Lists the models this thread can have. A conversation can't move to another CLI, but a new one can
    /// start with any.
    fn offer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let s = self.state.read(cx);
        let Some((provider, model, here)) = own(s) else {
            // Every CLI can be switched off while this is open.
            self.picker.set(vec![], &(Provider::Claude, String::new()), window, cx);
            return cx.notify();
        };
        let any = s.current.is_none();
        let mut all = choices(&s.prefs, Some(here));
        all.retain(|c| any || c.provider == provider);
        // Older threads have a model's short name.
        let model = all.iter().find(|c| c.is(provider, &model)).map_or(model, |c| c.model.clone());
        let groups = ModelPicker::groups(s, &all);
        self.picker.set(groups, &(provider, model), window, cx);
        cx.notify();
    }

    /// Keeps the draft, and looks whether something is being mentioned.
    fn look(&mut self, cx: &mut Context<Self>) {
        let i = self.input.read(cx);
        let (text, at) = (i.value(), i.cursor());
        let after_pill = i.tokens().iter().any(|t| t.range().end == at);
        let writing = i.selected_range().is_empty() && !i.is_composing() && !after_pill;
        let query = typing(&text[..at]).filter(|_| writing).map(String::from);
        let thread = self.thread;
        self.state.update(cx, |s, _| drop(s.drafts.insert(thread, text.to_string())));
        let was = self.typed.take();
        self.typed = query.and_then(|q| {
            let at = at - q.len() - 1..at;
            if self.dismissed.as_ref() == Some(&at) {
                return None;
            }
            let hits = hits(self.state.read(cx), &q);
            let active = was.filter(|w| w.at == at && w.hits == hits).map_or(0, |w| w.active);
            let q = tidy(&q);
            let named = |c: &Choice| c.alias.as_ref() == Some(&q) || tidy(&c.handle) == q;
            let whole = matches!(hits.first(), Some(Hit::Model(c, _)) if named(c));
            (!hits.is_empty()).then_some(Typed { at, hits, active, whole })
        });
        cx.notify();
    }

    /// Up and Down walk through the suggestions, or else through what was sent before.
    fn step(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = &mut self.typed else { return self.recall(back, window, cx) };
        let n = t.hits.len();
        t.active = (t.active + if back { n - 1 } else { 1 }) % n;
        cx.stop_propagation();
        cx.notify();
    }

    fn remember(&mut self, cx: &mut Context<Self>) {
        let s = self.state.read(cx);
        let (thread, place, past) = (self.thread, s.place(), s.prompts(self.thread));
        self.place = place.clone();
        cx.spawn(async move |this, cx| {
            let past = past.await;
            this.update(cx, |this, _| match past {
                Ok(past) if this.thread == thread && this.place == place => this.past = past,
                Ok(_) => {}
                Err(e) => eprintln!("casper: {e}"),
            })
        })
        .detach();
    }

    /// Shows an earlier message, or a later one and in the end the draft. Inside a text, the keys move the cursor.
    fn recall(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let i = self.input.read(cx);
        let (text, at) = (i.value(), i.cursor());
        let shown = self.shown.as_ref().filter(|s| s.1 == text).map(|s| s.0);
        if !i.selected_range().is_empty() || i.is_composing() || !(at == 0 || shown.is_some() && at == text.len()) {
            return;
        }
        let next = match (shown, back) {
            (None, true) => Some(0),
            (Some(n), true) => Some(n + 1),
            (Some(n), false) => n.checked_sub(1),
            (None, false) => return,
        };
        cx.stop_propagation();
        let new = match next {
            Some(n) => match self.past.get(n) {
                Some(past) => past.clone(),
                None => return,
            },
            None => std::mem::take(&mut self.kept),
        };
        if shown.is_none() {
            self.kept = text.to_string();
        }
        self.fill(with_pills(self.state.read(cx), &new), window, cx);
        self.shown = next.map(|n| (n, self.input.read(cx).value()));
    }

    /// Puts the active suggestion in, as a pill.
    fn pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.typed.take() else { return };
        self.input.update(cx, |i, cx| {
            if i.replace_range_with_token(t.at, pill(&t.hits[t.active]), window, cx).is_ok() {
                i.insert(" ", window, cx);
            }
        });
        cx.stop_propagation();
        cx.notify();
    }

    /// One Backspace takes a pill and the space after it.
    fn backspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let i = self.input.read(cx);
        let (at, text) = (i.cursor(), i.value());
        if !i.selected_range().is_empty() || !text[..at].ends_with(' ') {
            return;
        }
        let Some(start) = i.tokens().iter().find(|t| t.range().end == at - 1).map(|t| t.range().start) else { return };
        self.input.update(cx, |i, cx| {
            i.set_selected_range(start..at, cx);
            i.replace("", window, cx);
        });
        cx.stop_propagation();
    }

    fn sending(&self) -> bool {
        self.sending.contains(&self.thread)
    }

    fn can_send(&self, text: &str, route: &Route, cx: &App) -> bool {
        let s = self.state.read(cx);
        let busy = self.thread.is_some() && s.thread().is_none_or(|t| t.status != Status::Idle);
        !self.sending() && !text.trim().is_empty() && !(busy && route.starts)
    }

    fn go(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // It goes out when the folder being typed turns out to be there.
        if let Some((folders, _)) = &self.folders
            && folders.clone().update(cx, |f, cx| f.take(cx))
        {
            return;
        }
        let text = self.input.read(cx).value().to_string();
        let s = self.state.read(cx);
        let route = Route::of(s, &text);
        if !self.can_send(&text, &route, cx) {
            return;
        }
        let (thread, own) = (self.thread, own(s));
        let (prefs, here) = (&s.prefs, s.here());
        let says = |p: &Piece| matches!(p, Piece::Text(t) if !t.trim().is_empty());
        if !pieces(prefs, &text, here).iter().any(|p| says(&p.1)) {
            let own = own.map(|o| name_of(prefs, o.0, &o.1));
            let who = if route.starts { own } else { route.to.first().map(|c| c.name.clone()) };
            self.error = Some(format!("Add what {} should do.", who.unwrap_or_default()).into());
            return cx.notify();
        }
        let sent: Pin<Box<dyn Future<Output = Result<Option<Summary>, String>>>> = match thread {
            Some(id) if route.starts => {
                let sent = s.send(id, text, &route.to);
                Box::pin(async { sent.await.map(|()| None) })
            }
            Some(id) => {
                let sent = s.hand_over(id, &route.to, text);
                Box::pin(async { sent.await.map(|()| None) })
            }
            None => {
                let Some((provider, model, _)) = own else {
                    self.error = Some("No model is ready. Is one of the CLIs installed and signed in?".into());
                    return cx.notify();
                };
                let Some(folder) = s.folder().cloned() else {
                    self.error = Some("Choose the folder to work in.".into());
                    return self.choose_folder(window, cx);
                };
                let created = s.create(folder, (provider, model), text, &route.to);
                Box::pin(async { created.await.map(Some) })
            }
        };
        self.sending.push(thread);
        self.error = None;
        self.transcript.update(cx, |t, cx| t.follow(cx));
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let sent = sent.await;
            this.update_in(cx, |this, window, cx| {
                this.sending.retain(|t| *t != thread);
                let here = this.thread == thread;
                match sent {
                    // The draft is kept if it wasn't sent.
                    Err(e) if here => this.error = Some(e.into()),
                    Err(e) => eprintln!("casper: {e}"),
                    Ok(new) => {
                        this.state.update(cx, |s, _| drop(s.drafts.remove(&thread)));
                        if here {
                            this.fill(InputContent::new(""), window, cx);
                            this.remember(cx);
                        }
                        // Not if the user went elsewhere meanwhile.
                        if let Some(new) = new.filter(|_| here && !this.hidden) {
                            this.state.update(cx, |s, cx| s.created(new, cx));
                        }
                    }
                }
                cx.notify();
            })
        })
        .detach();
    }

    /// Opens the list of folders for a new thread.
    fn choose_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let folders = cx.new(|cx| FolderPicker::new(self.state.clone(), window, cx));
        let done = cx.subscribe_in(&folders, window, |this, folders, _: &DismissEvent, window, cx| {
            (this.folders, this.error) = (None, None);
            this.input.update(cx, |i, cx| i.focus(window, cx));
            if folders.read(cx).send {
                this.go(window, cx);
            }
            cx.notify();
        });
        self.folders = Some((folders, done));
        cx.notify();
    }

    fn suggestions(&self, t: &Typed, cx: &Context<Self>) -> impl IntoElement + use<> {
        let faint = Palette::of(cx).faint;
        let muted = cx.theme().muted_foreground;
        let row = |(n, hit): (usize, &Hit)| {
            let (icon, name, note) = match hit {
                Hit::Model(c, cli) => (provider_icon(c.provider, cx), &c.handle, cli.clone()),
                Hit::Machine { name, icon, active } => (machine_icon(icon), name, format!("{active} active").into()),
            };
            let name = SharedString::from(name);
            h_flex()
                .id(("hit", n))
                .role(Role::ListBoxOption)
                .aria_selected(n == t.active)
                .aria_label(format!("{name}, {note}"))
                .test_support()
                .cursor_pointer()
                .h(px(28.))
                .gap_2()
                .px_3()
                .rounded(cx.theme().radius)
                .when(n == t.active, |d| d.bg(Palette::of(cx).active))
                .on_mouse_move(cx.listener(move |this, _, _, cx| {
                    if let Some(t) = this.typed.as_mut().filter(|t| t.active != n) {
                        t.active = n;
                        cx.notify();
                    }
                }))
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, window, cx| {
                    window.prevent_default(); // the keyboard stays with the text
                    if let Some(t) = &mut this.typed {
                        t.active = n;
                    }
                    this.pick(window, cx);
                }))
                .child(icon)
                .child(div().flex_1().min_w_0().truncate().child(name))
                .child(div().flex_shrink_0().text_size(px(12.)).text_color(muted).child(note))
        };
        let group = |name: &'static str, machines: bool| {
            let rows = t.hits.iter().enumerate().filter(|h| matches!(h.1, Hit::Machine { .. }) == machines);
            let rows: Vec<_> = rows.map(row).collect();
            let heading = div().px_3().py_1().text_size(px(11.)).text_color(faint).child(name);
            (!rows.is_empty()).then(|| v_flex().flex_1().min_w_0().child(heading).children(rows))
        };
        let list = div().id("hits").test_support().role(Role::ListBox).aria_label("Models and machines");
        let list = list.flex().items_start().gap_1().p_1().border_color(cx.theme().border);
        let (list, models) = match self.thread {
            Some(_) => (list.border_b_1(), "Hand over to"),
            None => (list.border_t_1(), "Models"),
        };
        list.children(group(models, false)).children(group("Machines", true))
    }
}

impl Render for Composer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.state.read(cx);
        let text = self.input.read(cx).value();
        let route = Route::of(s, &text);
        let busy = s.thread().is_some_and(|t| t.status != Status::Idle);
        let focused = self.input.focus_handle(cx).is_focused(window);
        let to = SharedString::from(route.describe());
        let new = self.thread.is_none();
        let levels = own(s).map_or(vec![], |(provider, model, here)| efforts(s, provider, &model, here));
        let effort = (!levels.is_empty()).then(|| effort_picker(&self.state, s.prefs.effort.clone(), levels));
        let model = match own(s) {
            Some((provider, model, _)) => {
                format!("{} · {}", provider.name(), name_of(&s.prefs, provider, &model))
            }
            None => "No models found yet".into(),
        };
        let picker = self.picker.draw(model, busy);
        let input = Textarea::new(&self.input).aria_label("Message").appearance(false).readonly(self.sending());
        let input = input.text_size(px(if new { 16. } else { 14. }));
        let input = input.token(|token, _, cx| {
            let icon = match token.token().id().strip_prefix("machine:") {
                Some(icon) => machine_icon(icon),
                None => Provider::from_id(token.token().id()).map_or(Icon::default(), |p| provider_icon(p, cx)),
            };
            InputToken::new(token).icon(icon)
        });
        let square = |b: Button| b.with_size(px(28.)).rounded(cx.theme().radius);
        let stop = busy.then(|| {
            let stop = square(button("stop")).icon(Icon::new(IconName::Square).size(px(12.)));
            let stop = if route.starts { stop.primary() } else { stop.outline() };
            stop.accessibility_label("Stop").tooltip("Stop").on_click(cx.listener(|this, _, _, cx| {
                let s = this.state.read(cx);
                s.current.into_iter().for_each(|id| s.stop(id));
            }))
        });
        let send = (!busy || !route.starts).then(|| {
            let send = square(button("send")).primary().icon(IconName::ArrowUp).accessibility_label("Send");
            let send = off(send, !self.can_send(&text, &route, cx));
            send.on_click(cx.listener(|this, _, window, cx| this.go(window, cx)))
        });
        let error = self.error.clone().map(|e| {
            let alert = div().id("error").test_support().role(Role::Alert).aria_label(e.clone()).px_4().py_1();
            alert.text_size(px(12.)).text_color(cx.theme().danger).child(e)
        });
        let status = div().id("route").test_support().role(Role::Status).aria_label(to.clone());
        let status = status.flex_1().min_w_0().truncate().mr_2().text_right().text_size(px(12.));
        let status = status.text_color(cx.theme().muted_foreground).child(to);
        let folder = new.then(|| {
            let name = s.folder().map_or("Choose folder".into(), |f| short(f));
            // A long path gives way to the rest of the bar.
            let button = button("folder").ghost().small().icon(IconName::Folder).min_w(px(36.)).flex_shrink(1.);
            let button = button.child(div().min_w_0().truncate().child(name.clone()));
            let button = button.accessibility_label(format!("Folder: {name}"));
            button.on_click(cx.listener(|this, _, window, cx| match this.folders.take() {
                Some(_) => cx.notify(),
                None => this.choose_folder(window, cx),
            }))
        });
        let machine = new.then(|| {
            let this = cx.weak_entity();
            let pick = move |id, cx: &mut App| {
                let _ = this.update(cx, |this, cx| {
                    this.folders = None; // it lists the other machine's
                    this.state.update(cx, |s, cx| {
                        (s.machine, s.folder) = (Some(id), None);
                        cx.notify();
                    });
                });
            };
            machine_picker(s, s.here(), pick)
        });
        let model = div().min_w_0().max_w(relative(if new { 0.34 } else { 0.60 })).child(picker);
        let bar = h_flex().gap_1().px_2().pt_1().pb_2().child(model).children(effort);
        let bar = bar.children(machine).children(folder).child(status);
        let list = self.typed.as_ref().map(|t| self.suggestions(t, cx));
        let (above, below) = if new { (None, list) } else { (list, None) };
        let message = div().id("message").test_support().px_1().pt_1();
        let message = message.when(new, |d| d.min_h(px(48.)).pt_2()).child(input);
        // Only here: the lists in the bar and below have keys of their own.
        let message = message
            .capture_action(cx.listener(|this, _: &MoveDown, window, cx| this.step(false, window, cx)))
            .capture_action(cx.listener(|this, _: &MoveUp, window, cx| this.step(true, window, cx)))
            .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                if this.typed.as_ref().is_some_and(|t| !(t.whole && t.active == 0)) {
                    this.pick(window, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &IndentInline, window, cx| this.pick(window, cx)))
            .capture_action(cx.listener(|this, _: &Escape, _, cx| {
                if let Some(t) = this.typed.take() {
                    this.dismissed = Some(t.at);
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .capture_action(cx.listener(|this, _: &Backspace, window, cx| this.backspace(window, cx)));
        // All of the empty space is there to click on, not only the first line.
        let message = message.on_click(cx.listener(|this, _, window, cx| {
            this.input.update(cx, |i, cx| i.focus(window, cx));
        }));
        v_flex()
            .id("composer")
            .w_full()
            .max_w(px(680.))
            .rounded(cx.theme().radius_lg)
            .border_1()
            .border_color(if focused { Palette::of(cx).faint } else { cx.theme().input })
            .bg(cx.theme().popover)
            .children(above)
            .child(message)
            .children(error)
            .child(bar.children(stop).children(send))
            .children(below)
            .children(self.folders.as_ref().map(|f| f.0.clone()))
    }
}
