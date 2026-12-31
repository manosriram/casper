//! Where the user writes: mention pills, the list that suggests them, who gets the message, and the model.
use super::transcript::Transcript;
use super::{machine_icon, provider_icon};
use crate::mentions::{Choice, Piece, choices, find, mentions, name_of, pieces, providers, tidy, typing};
use crate::state::{Change, State};
use crate::theme::Palette;
use casper_core::agent::Provider;
use casper_core::threads::Status;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{
    Backspace, Enter, Escape, IndentInline, InlineToken, InputContent, InputEvent, InputToken, MoveDown, MoveUp,
    Textarea, TextareaState,
};
use gpui_kit::component::searchable_list::{SearchableGroup, SearchableListItem, SearchableVec};
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, h_flex, v_flex};
use gpui_kit::{prelude::*, *};
use std::ops::Range;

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

/// A row of the model list.
#[derive(Clone, PartialEq)]
struct Model {
    id: String,
    name: SharedString,
    provider: Provider,
    /// All it can be found by.
    names: String,
}

type Models = SearchableVec<SearchableGroup<Model>>;

impl SearchableListItem for Model {
    type Value = String;

    fn title(&self) -> SharedString {
        format!("{} · {}", self.provider.name(), self.name).into()
    }

    fn display_title(&self) -> Option<AnyElement> {
        Some(self.title().into_any_element())
    }

    fn render(&self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let name = div().min_w_0().truncate().child(self.name.clone());
        h_flex().gap_2().text_size(px(13.)).child(provider_icon(self.provider, cx)).child(name)
    }

    fn value(&self) -> &String {
        &self.id
    }

    fn matches(&self, query: &str) -> bool {
        self.names.contains(&tidy(query.trim()))
    }
}

pub struct Composer {
    state: Entity<State>,
    transcript: Entity<Transcript>,
    input: Entity<TextareaState>,
    /// The thread whose draft is in `input`.
    thread: Option<i64>,
    typed: Option<Typed>,
    /// Where Escape closed the list.
    dismissed: Option<Range<usize>>,
    error: Option<SharedString>,
    /// The threads whose message is on its way.
    sending: Vec<i64>,
    picker: Entity<SelectState<Models>>,
    /// What's in the picker.
    models: Vec<(SharedString, Vec<Model>)>,
}

/// Who gets the message.
struct Route {
    /// The models that take over, in order.
    to: Vec<Choice>,
    /// Whether this thread gets it first.
    starts: bool,
}

impl Route {
    fn of(s: &State, text: &str) -> Self {
        let Some(t) = s.thread().map(|t| &t.thread) else { return Self { to: vec![], starts: true } };
        let (own, here) = ((t.provider, t.model.as_str()), t.machine_id);
        let mut to = mentions(&s.prefs.machines, text, Some(own), Some(here));
        let first = to.first().is_some_and(|c| c.is(own.0, own.1) && c.on.as_ref().is_none_or(|m| m.0 == here));
        if first {
            to.remove(0);
        }
        Self { starts: first || to.is_empty(), to }
    }

    fn describe(&self) -> String {
        let name = |c: &Choice| c.on.as_ref().map_or(c.name.clone(), |m| format!("{} on {}", c.name, m.1));
        let names = self.to.iter().map(name).collect::<Vec<_>>().join(", then ");
        match self.to.len() {
            0 => names,
            _ if self.starts => format!("Then goes to {names}"),
            1 => format!("Opens a linked thread with {names}"),
            _ => format!("Goes to {names}"),
        }
    }
}

/// `text` with pills for what it mentions.
fn with_pills(s: &State, text: &str) -> InputContent {
    let here = s.thread().map(|t| t.thread.machine_id);
    let mut out = InputContent::new(text.to_string());
    for (at, piece) in pieces(&s.prefs.machines, text, here) {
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
    let (machines, here) = (&s.prefs.machines, s.thread().map(|t| t.thread.machine_id));
    let (q, meant) = (tidy(query), find(machines, query, here));
    let clis = providers(machines, here);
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
    let all = choices(machines, here).into_iter();
    let mut models: Vec<_> = all.filter_map(|c| Some(((fit(&c)?, used(&c)), c))).collect();
    models.sort_by_key(|m| m.0);
    let models = models.into_iter().take(7).map(|(_, c)| {
        let cli = SharedString::from(cli(&c).to_string());
        Hit::Model(c, cli)
    });
    let q = query.to_lowercase();
    let machines = machines.iter().filter(|m| m.online && m.machine.name.to_lowercase().contains(&q)).take(5);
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
            let hint = "Reply, or type @ for a model or machine";
            TextareaState::new(window, cx).placeholder(hint).submit_on_enter(true).auto_grow(1, 9)
        });
        let picker = cx.new(|cx| SelectState::new(Models::new(vec![]), None, window, cx).searchable(true));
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
        cx.observe_in(&state, window, |this, _, window, cx| this.offer(window, cx)).detach();
        // It says when a model couldn't be set, and then the old one is right again.
        cx.observe_in(&transcript, window, |this, _, window, cx| this.offer(window, cx)).detach();
        cx.subscribe(&picker, |this, _, e: &SelectEvent<Models>, cx| {
            let SelectEvent::Confirm(Some(model)) = e else { return };
            let s = this.state.read(cx);
            if let Some(t) = s.thread().filter(|t| t.thread.model != *model) {
                let set = s.set_model(t.thread.id, model.clone());
                this.transcript.update(cx, |t, cx| t.attempt(set, cx));
            }
        })
        .detach();
        let mut this = Self {
            state,
            transcript,
            input,
            thread: None,
            typed: None,
            dismissed: None,
            error: None,
            sending: vec![],
            picker,
            models: vec![],
        };
        this.switch(window, cx);
        this
    }

    /// Brings the draft of the thread that's open now.
    fn switch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let s = self.state.read(cx);
        if s.current == self.thread {
            return;
        }
        self.thread = s.current;
        let draft = with_pills(s, s.drafts.get(&s.current).map_or("", |d| d));
        (self.typed, self.dismissed, self.error) = (None, None, None);
        self.fill(draft, window, cx);
        if self.thread.is_some() {
            self.input.update(cx, |i, cx| i.focus(window, cx));
        }
        self.offer(window, cx);
    }

    fn fill(&self, text: InputContent, window: &mut Window, cx: &mut Context<Self>) {
        let end = text.text().len();
        self.input.update(cx, |i, cx| {
            i.set_value(text, window, cx);
            i.set_selected_range(end..end, cx);
        });
    }

    /// Lists the models this thread can have: a conversation can't move to another CLI.
    fn offer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let s = self.state.read(cx);
        let Some(t) = s.thread().map(|t| &t.thread) else { return };
        let (provider, here) = (t.provider, Some(t.machine_id));
        let row = |c: &Choice| Model {
            id: c.model.clone(),
            name: c.name.clone().into(),
            provider,
            names: [&c.name, &c.handle, &c.model, c.alias.as_ref().unwrap_or(&c.name)].map(|n| tidy(n)).join(" "),
        };
        let all: Vec<_> = choices(&s.prefs.machines, here).into_iter().filter(|c| c.provider == provider).collect();
        let mut recent: Vec<Model> = vec![];
        for t in &s.threads {
            let used = all.iter().find(|c| c.is(t.thread.provider, &t.thread.model)).map(row);
            if let Some(used) = used.filter(|m| recent.len() < 4 && !recent.contains(m)) {
                recent.push(used);
            }
        }
        // Older threads have a model's short name.
        let model = all.iter().find(|c| c.is(provider, &t.model)).map_or(&t.model, |c| &c.model).clone();
        let rows = all.iter().map(row).collect();
        let groups = [(SharedString::from("Recent"), recent), (SharedString::from(provider.name()), rows)];
        let groups: Vec<_> = groups.into_iter().filter(|g| !g.1.is_empty()).collect();
        let new = groups != self.models;
        if new {
            self.models = groups.clone();
        }
        self.picker.update(cx, |p, cx| {
            if new {
                let groups = groups.into_iter().map(|(name, rows)| SearchableGroup::new(name).items(rows));
                p.set_items(Models::new(groups.collect::<Vec<_>>()), window, cx);
            }
            if new || p.selected_value() != Some(&model) {
                p.set_selected_value(&model, window, cx);
            }
        });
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

    fn step(&mut self, back: bool, cx: &mut Context<Self>) {
        if let Some(t) = &mut self.typed {
            let n = t.hits.len();
            t.active = (t.active + if back { n - 1 } else { 1 }) % n;
            cx.stop_propagation();
            cx.notify();
        }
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
        self.thread.is_some_and(|id| self.sending.contains(&id))
    }

    fn can_send(&self, text: &str, route: &Route, cx: &App) -> bool {
        let busy = self.state.read(cx).thread().is_none_or(|t| t.status != Status::Idle);
        !self.sending() && !text.trim().is_empty() && !(busy && route.starts)
    }

    fn go(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().to_string();
        let s = self.state.read(cx);
        let route = Route::of(s, &text);
        let (Some(id), true) = (self.thread, self.can_send(&text, &route, cx)) else { return };
        let (machines, here) = (&s.prefs.machines, s.thread().map(|t| t.thread.machine_id));
        let says = |p: &Piece| matches!(p, Piece::Text(t) if !t.trim().is_empty());
        if !pieces(machines, &text, here).iter().any(|p| says(&p.1)) {
            let own = s.thread().map(|t| name_of(machines, t.thread.provider, &t.thread.model));
            let who = if route.starts { own } else { route.to.first().map(|c| c.name.clone()) };
            self.error = Some(format!("Add what {} should do.", who.unwrap_or_default()).into());
            return cx.notify();
        }
        let sent: std::pin::Pin<Box<dyn Future<Output = Result<(), String>>>> = if route.starts {
            Box::pin(s.send(id, text, &route.to))
        } else {
            Box::pin(s.hand_over(id, &route.to, text))
        };
        self.sending.push(id);
        self.error = None;
        self.transcript.update(cx, |t, cx| t.follow(cx));
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let sent = sent.await;
            this.update_in(cx, |this, window, cx| {
                this.sending.retain(|t| *t != id);
                let here = this.thread == Some(id);
                match sent {
                    // The draft is kept if it wasn't sent.
                    Err(e) if here => this.error = Some(e.into()),
                    Err(e) => eprintln!("casper: {e}"),
                    Ok(()) => {
                        this.state.update(cx, |s, _| drop(s.drafts.remove(&Some(id))));
                        if here {
                            this.fill(InputContent::new(""), window, cx);
                        }
                    }
                }
                cx.notify();
            })
        })
        .detach();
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
        let list = list.flex().items_start().gap_1().p_1().border_b_1().border_color(cx.theme().border);
        list.children(group("Hand over to", false)).children(group("Machines", true))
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
        let model = s.thread().map(|t| {
            let t = &t.thread;
            format!("{} · {}", t.provider.name(), name_of(&s.prefs.machines, t.provider, &t.model))
        });
        let picker = Select::new(&self.picker)
            .small()
            .appearance(false)
            .placeholder(model.unwrap_or_default())
            .accessibility_label("Model")
            .search_placeholder("Search models…")
            .menu_width(px(288.))
            .disabled(busy || self.models.is_empty());
        let input = Textarea::new(&self.input).aria_label("Message").appearance(false).readonly(self.sending());
        let input = input.token(|token, _, cx| {
            let icon = match token.token().id().strip_prefix("machine:") {
                Some(icon) => machine_icon(icon),
                None => Provider::from_id(token.token().id()).map_or(Icon::default(), |p| provider_icon(p, cx)),
            };
            InputToken::new(token).icon(icon)
        });
        let square = |b: Button| b.with_size(px(28.)).rounded(cx.theme().radius);
        let stop = busy.then(|| {
            let stop = square(Button::new("stop")).icon(Icon::new(IconName::Square).size(px(12.)));
            let stop = if route.starts { stop.primary() } else { stop.outline() };
            stop.accessibility_label("Stop").tooltip("Stop").on_click(cx.listener(|this, _, _, cx| {
                let s = this.state.read(cx);
                s.current.into_iter().for_each(|id| s.stop(id));
            }))
        });
        let send = (!busy || !route.starts).then(|| {
            let send = square(Button::new("send")).primary().icon(IconName::ArrowUp).accessibility_label("Send");
            let send = send.disabled(!self.can_send(&text, &route, cx));
            send.on_click(cx.listener(|this, _, window, cx| this.go(window, cx)))
        });
        let error = self.error.clone().map(|e| {
            let alert = div().id("error").test_support().role(Role::Alert).aria_label(e.clone()).px_4().py_1();
            alert.text_size(px(12.)).text_color(cx.theme().danger).child(e)
        });
        let status = div().id("route").test_support().role(Role::Status).aria_label(to.clone());
        let status = status.flex_1().min_w_0().truncate().mr_2().text_right().text_size(px(12.));
        let status = status.text_color(cx.theme().muted_foreground).child(to);
        let bar = h_flex().gap_1().px_2().pt_1().pb_2().child(div().flex_shrink_0().child(picker)).child(status);
        v_flex()
            .id("composer")
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.step(false, cx)))
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.step(true, cx)))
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
            .capture_action(cx.listener(|this, _: &Backspace, window, cx| this.backspace(window, cx)))
            .w_full()
            .max_w(px(680.))
            .rounded(cx.theme().radius_lg)
            .border_1()
            .border_color(if focused { Palette::of(cx).faint } else { cx.theme().input })
            .bg(cx.theme().popover)
            .children(self.typed.as_ref().map(|t| self.suggestions(t, cx)))
            .child(div().id("message").test_support().px_1().pt_1().text_size(px(14.)).child(input))
            .children(error)
            .child(bar.children(stop).children(send))
    }
}
