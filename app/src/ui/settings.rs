//! The pages of Settings.
use super::machine_form::MachineForm;
use super::picker::{ModelPicker, Models, machine_picker};
use super::{button, item, machine_icon, off, online_dot, provider_icon};
use crate::mentions::{choices, name_of};
use crate::prefs::{Density, Prefs, Theme};
use crate::state::{Page, State, short};
use crate::theme::Palette;
use casper_core::agent::Provider;
use casper_core::machines::MachineStatus;
use casper_core::mcp::IntegrationInfo;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{ButtonVariants, Toggle, ToggleGroup};
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::select::SelectEvent;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, h_flex, v_flex};
use gpui_kit::{prelude::*, *};
use std::sync::{Arc, LazyLock};
use std::time::{SystemTime, UNIX_EPOCH};

const CLIS: [Provider; 3] = Provider::ALL;
/// The width of a CLI's column on the Machines page.
const COLUMN: Pixels = px(104.);
/// In a narrower window, a machine's CLIs go below its name.
const NARROW: Pixels = px(960.);

pub struct Settings {
    state: Entity<State>,
    /// The page that was drawn last.
    page: Option<Page>,
    problem: Option<SharedString>,
    installing: Vec<(i64, Provider)>,
    /// The machine whose Remove was clicked once.
    confirming: Option<i64>,
    start: ModelPicker,
    /// The CLI whose path is being changed, and what's typed for it.
    program: Option<(Provider, Entity<InputState>, Subscription)>,
    integrations: Vec<Integration>,
}

/// An integration, and what's typed for it.
struct Integration {
    info: IntegrationInfo,
    url: Entity<InputState>,
    user: Entity<InputState>,
    /// Emptied once it's in the Keychain, and never kept anywhere else.
    secret: Entity<InputState>,
    /// Whether its fields show.
    open: bool,
    busy: bool,
    said: Option<Result<SharedString, SharedString>>,
}

/// A line of a page: what it's about, then its controls.
fn row(name: impl Into<SharedString>, about: Option<SharedString>, cx: &App) -> Div {
    let about = about.map(|a| div().text_size(px(12.)).text_color(cx.theme().muted_foreground).child(a));
    let text = v_flex().flex_1().min_w_0().child(div().text_size(px(14.)).child(name.into())).children(about);
    h_flex().min_h(px(52.)).gap_2().py_3().border_t_1().border_color(cx.theme().border).child(text)
}

/// `CPU 12% · RAM 8 GB · 2 active`, or why there's none.
fn stats(m: &MachineStatus, asking: bool, now: i64) -> String {
    if m.online {
        let part = |name, value: &Option<String>| value.as_ref().map(|v| format!("{name} {v} · "));
        let parts = [part("CPU", &m.cpu), part("RAM", &m.ram)].into_iter().flatten().collect::<String>();
        return format!("{parts}{} active", m.active_agents);
    }
    match (&m.error, m.machine.last_seen) {
        (Some(e), _) => e.clone(),
        (None, None) if asking => "Connecting…".into(),
        (None, None) => "Offline".into(),
        (None, Some(seen)) => match ((now - seen) / 60).max(1) {
            mins if mins < 60 => format!("Offline, last seen {mins}m ago"),
            mins => format!("Offline, last seen {}h ago", mins / 60),
        },
    }
}

impl Settings {
    pub fn new(state: Entity<State>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let start = ModelPicker::new(window, cx);
        cx.observe_in(&state, window, |this, _, window, cx| this.update(window, cx)).detach();
        cx.subscribe(&start.list, |this, _, e: &SelectEvent<Models>, cx| {
            let SelectEvent::Confirm(Some(model)) = e else { return };
            let model = Some(model.clone());
            this.set(cx, |p| p.start = model);
        })
        .detach();
        let (installing, integrations) = (vec![], vec![]);
        Self { state, page: None, problem: None, installing, confirming: None, start, program: None, integrations }
    }

    fn update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let s = self.state.read(cx);
        let page = s.settings;
        if page == Some(Page::General) {
            let all = choices(&s.prefs, s.default_machine());
            let groups = ModelPicker::groups(s, &all);
            // Nothing is chosen while new threads start with the last one used.
            let chosen = s.prefs.start.clone().unwrap_or((Provider::Claude, String::new()));
            self.start.set(groups, &chosen, window, cx);
        }
        if page != self.page {
            (self.page, self.problem, self.confirming, self.program) = (page, None, None, None);
            if page == Some(Page::Integrations) {
                self.load(window, cx);
            }
        }
        cx.notify();
    }

    fn set(&self, cx: &mut Context<Self>, change: impl FnOnce(&mut Prefs)) {
        self.state.update(cx, |s, cx| s.set(change, cx));
    }

    /// Shows why something didn't work.
    fn attempt(&mut self, done: Task<Result<(), String>>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let problem = done.await.err().map(SharedString::from);
            this.update(cx, |this, cx| {
                this.problem = problem;
                cx.notify();
            })
        })
        .detach();
    }

    fn check(&mut self, id: Option<i64>, cx: &mut Context<Self>) {
        let checked = self.state.update(cx, |s, cx| s.check(id, cx));
        self.attempt(checked, cx);
    }

    // ---- Appearance ----

    /// A few choices next to each other.
    fn segments<T: Copy + PartialEq + 'static>(
        &self,
        name: &'static str,
        options: &[(T, &'static str)],
        now: T,
        set: fn(&mut Prefs, T),
        cx: &Context<Self>,
    ) -> impl IntoElement + use<T> {
        let values: Vec<T> = options.iter().map(|o| o.0).collect();
        let t = cx.theme();
        let toggles = options.iter().map(|(value, label)| {
            let on = *value == now;
            let toggle = Toggle::new(*label).label(*label).cursor_pointer().checked(on).px_2p5().border_1();
            let (line, text) = if on { (t.input, t.foreground) } else { (transparent_black(), t.muted_foreground) };
            toggle.border_color(line).text_color(text).when(on, |b| b.bg(t.popover))
        });
        ToggleGroup::new(name)
            .gap_0()
            .p_0p5()
            .rounded(t.radius)
            .bg(Palette::of(cx).active)
            .single()
            .small()
            .accessibility_label(name)
            .children(toggles)
            .on_click(cx.listener(move |this, on: &Vec<bool>, _, cx| {
                // None is on after a click on the one that was. It stays.
                if let Some(i) = on.iter().position(|on| *on) {
                    this.set(cx, |p| set(p, values[i]));
                }
                cx.notify();
            }))
    }

    fn appearance(&self, p: &Prefs, cx: &Context<Self>) -> Div {
        let theme = [(Theme::Light, "Light"), (Theme::Dark, "Dark"), (Theme::System, "System")];
        let theme = self.segments("Theme", &theme, p.theme, |p, v| p.theme = v, cx);
        let size = self.segments("Message size", &[(13, "13"), (14, "14"), (16, "16")], p.size, |p, v| p.size = v, cx);
        let density = [(Density::Compact, "Compact"), (Density::Comfortable, "Comfortable")];
        let density = self.segments("Thread list", &density, p.density, |p, v| p.density = v, cx);
        let about = "Comfortable puts the machine and folder on their own line.";
        v_flex()
            .child(row("Theme", None, cx).child(theme))
            .child(row("Message size", None, cx).child(size))
            .child(row("Thread list", Some(about.into()), cx).child(density))
    }

    // ---- General ----

    fn general(&self, s: &State, cx: &Context<Self>) -> Div {
        let this = cx.weak_entity();
        let machine = machine_picker(s, s.default_machine(), move |id, cx| {
            let _ = this.update(cx, |this, cx| this.set(cx, |p| p.default_machine = Some(id)));
        });
        let boxed = |d: Div| d.flex_shrink_0().rounded(cx.theme().radius).border_1().border_color(cx.theme().input);
        let (about, name) = match &s.prefs.start {
            Some((provider, model)) => (
                "New threads start with this model.",
                format!("{} · {}", provider.name(), name_of(&s.prefs, *provider, model)),
            ),
            None => ("New threads start with the last model you used.", "Last one used".into()),
        };
        let last = s.prefs.start.is_some().then(|| {
            let last = button("use-last").ghost().small().label("Use the last one");
            last.on_click(cx.listener(|this, _, _, cx| this.set(cx, |p| p.start = None)))
        });
        let model = row("Default CLI and model", Some(about.into()), cx).children(last);
        let preview = Switch::new("auto-preview").cursor_pointer().color(cx.theme().success);
        let preview = preview.checked(s.prefs.auto_preview);
        let preview = preview.accessibility_label("Open Live Preview when a dev server starts");
        let preview = preview.on_change(cx.listener(|this, on: &bool, _, cx| {
            let on = *on;
            this.set(cx, |p| p.auto_preview = on);
        }));
        let start = row("Default machine", Some("New threads start on this machine.".into()), cx);
        v_flex()
            .child(start.child(boxed(div()).child(machine)))
            .child(model.child(boxed(div()).child(self.start.draw(name, false))))
            .child(row("Open Live Preview when a dev server starts", None, cx).child(preview))
    }

    // ---- Machines ----

    fn install(&mut self, id: i64, cli: Provider, cx: &mut Context<Self>) {
        if self.installing.contains(&(id, cli)) {
            return;
        }
        self.installing.push((id, cli));
        self.problem = None;
        let installed = self.state.update(cx, |s, cx| s.install(id, cli, cx));
        cx.spawn(async move |this, cx| {
            let problem = installed.await.err().map(SharedString::from);
            this.update(cx, |this, cx| {
                this.installing.retain(|i| *i != (id, cli));
                this.problem = problem;
                cx.notify();
            })
        })
        .detach();
        cx.notify();
    }

    fn remove(&mut self, id: i64, cx: &mut Context<Self>) {
        if self.confirming.take() == Some(id) {
            let deleted = self.state.update(cx, |s, cx| s.delete_machine(id, cx));
            self.attempt(deleted, cx);
        } else {
            self.confirming = Some(id);
        }
        cx.notify();
    }

    fn machine(&self, m: &MachineStatus, asking: bool, narrow: bool, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (id, muted) = (m.machine.id, cx.theme().muted_foreground);
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        let state = if m.online { "Online" } else { "Offline" };
        let here = m.machine.is_local.then(|| {
            div().text_size(px(11.)).text_color(Palette::of(cx).faint).child("this machine")
        });
        let name = h_flex()
            .gap_2()
            .text_size(px(14.))
            .child(div().id("online").role(Role::Image).aria_label(state).child(online_dot(m.online, cx)))
            .child(machine_icon(&m.machine.icon).text_color(muted))
            .child(div().min_w_0().truncate().child(m.machine.name.clone()))
            .children(here);
        let stats = div().pl(px(15.)).truncate().text_size(px(12.)).text_color(muted).child(stats(m, asking, now));
        let clis = CLIS.map(|cli| {
            let found = m.providers.iter().any(|p| p.id == cli && p.path.is_some());
            let says = |label: &'static str| div().id(cli.id()).role(Role::Image).aria_label(label);
            let cell = if self.installing.contains(&(id, cli)) {
                says("Installing").child(Spinner::new().small()).into_any_element()
            } else if found {
                let colour = if m.online { cx.theme().success } else { Palette::of(cx).faint };
                says("Installed").child(Icon::new(IconName::Check).size_4().text_color(colour)).into_any_element()
            } else if m.online && !m.providers.is_empty() {
                let install = button(cli.id()).outline().xsmall().label("Install");
                let install = install.accessibility_label(format!("Install {} on {}", cli.name(), m.machine.name));
                install.on_click(cx.listener(move |this, _, _, cx| this.install(id, cli, cx))).into_any_element()
            } else {
                says("Not installed").text_color(muted).child("–").into_any_element()
            };
            let icon = narrow.then(|| provider_icon(cli, cx));
            let column = h_flex().w(COLUMN).flex_shrink_0().gap_1p5().when(!narrow, |d| d.justify_center());
            column.children(icon).child(cell)
        });
        let sure = self.confirming == Some(id);
        let machine = m.machine.clone();
        let edit = button("edit").ghost().small().label("Edit");
        let edit = edit.accessibility_label(format!("Edit {}", machine.name));
        let state = self.state.clone();
        let remove = (!machine.is_local).then(|| {
            let remove = button("remove").small().label(if sure { "Confirm" } else { "Remove" });
            let label = format!("{} {}", if sure { "Confirm removing" } else { "Remove" }, machine.name);
            let remove = remove.accessibility_label(label);
            let remove = if sure { remove.danger() } else { remove.ghost().text_color(cx.theme().danger) };
            remove.on_click(cx.listener(move |this, _, _, cx| this.remove(id, cx)))
        });
        let actions = h_flex().w(px(136.)).flex_shrink_0().justify_end().gap_1();
        let edit = edit.on_click(move |_, window, cx| MachineForm::open(state.clone(), Some(&machine), window, cx));
        h_flex()
            .id(("machine", id as u64))
            .test_support()
            .min_h(px(64.))
            .border_t_1()
            .border_color(cx.theme().border)
            .on_hover(cx.listener(move |this, over, _, cx| {
                if !over && this.confirming == Some(id) {
                    this.confirming = None;
                    cx.notify();
                }
            }))
            .map(|d| {
                let about = v_flex().flex_1().min_w_0().child(name).child(stats);
                let [below, beside] = if narrow { [Some(clis), None] } else { [None, Some(clis)] };
                let below = below.map(|clis| h_flex().pl(px(15.)).pt_2().children(clis));
                let about = about.when(narrow, |d| d.py_3()).children(below);
                d.child(about).children(beside.into_iter().flatten())
            })
            .child(actions.child(edit).children(remove))
    }

    fn machines(&self, s: &State, narrow: bool, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let head = CLIS.map(|cli| {
            let name = h_flex().w(COLUMN).flex_shrink_0().justify_center().gap_1p5();
            name.child(provider_icon(cli, cx)).child(cli.name())
        });
        let head = h_flex().pb_2().text_size(px(12.)).text_color(muted).child(div().flex_1()).children(head);
        let head = (!narrow).then(|| head.child(div().w(px(136.)).flex_shrink_0()));
        let rows: Vec<_> = s.prefs.machines.iter().map(|m| self.machine(m, s.checking > 0, narrow, cx)).collect();
        v_flex().children(head).children(rows)
    }

    // ---- Providers ----

    /// Shows a field for the CLI's path.
    fn edit_program(&mut self, cli: Provider, now: String, window: &mut Window, cx: &mut Context<Self>) {
        let hint = format!("/path/to/{}", cli.bin());
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(hint).default_value(now));
        input.update(cx, |i, cx| i.focus(window, cx));
        let events = cx.subscribe(&input, move |this, input, e: &InputEvent, cx| {
            if matches!(e, InputEvent::PressEnter { .. }) {
                let path = input.read(cx).value().to_string();
                this.choose_program(cli, Some(path), cx);
            }
        });
        (self.program, self.problem) = (Some((cli, input, events)), None);
        cx.notify();
    }

    /// Keeps the field open if there's no program at `path`. Without one, casper looks for the CLI itself.
    fn choose_program(&mut self, cli: Provider, path: Option<String>, cx: &mut Context<Self>) {
        match self.state.update(cx, |s, cx| s.choose_cli(cli, path.as_deref(), cx)) {
            Ok(checked) => {
                (self.program, self.problem) = (None, None);
                self.attempt(checked, cx);
            }
            Err(e) => self.problem = Some(e.into()),
        }
        cx.notify();
    }

    fn browse_program(&mut self, cli: Provider, cx: &mut Context<Self>) {
        let options = PathPromptOptions { files: true, directories: false, multiple: false, prompt: None };
        let chosen = cx.prompt_for_paths(options);
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update(cx, |this, cx| {
                this.choose_program(cli, Some(path.to_string_lossy().into_owned()), cx);
            });
        })
        .detach();
    }

    fn program(&self, cli: Provider, input: &Entity<InputState>, own: bool, cx: &Context<Self>) -> Div {
        let field = Input::new(input).small().aria_label(format!("Path of {}", cli.name()));
        let cancel = cx.listener(|this, _: &Escape, _, cx| {
            (this.program, this.problem) = (None, None);
            cx.notify();
        });
        let browse = button("browse-program").outline().small().label("Browse…");
        let browse = browse.on_click(cx.listener(move |this, _, _, cx| this.browse_program(cli, cx)));
        let typed = input.clone();
        let save = button("save-program").primary().small().label("Save");
        let save = save.on_click(cx.listener(move |this, _, _, cx| {
            let path = typed.read(cx).value().to_string();
            this.choose_program(cli, Some(path), cx);
        }));
        let reset = own.then(|| {
            let reset = button("find-program").ghost().small().label("Find it for me");
            reset.on_click(cx.listener(move |this, _, _, cx| this.choose_program(cli, None, cx)))
        });
        let field = div().flex_1().min_w_0().on_action(cancel).child(field);
        h_flex().pl(px(28.)).pb_3().gap_2().child(field).child(browse).child(save).children(reset)
    }

    fn providers(&self, s: &State, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let all = s.local().map_or(&[][..], |m| &m.providers);
        if all.is_empty() {
            return v_flex().child(row("Looking for the CLIs on this machine…", None, cx).text_color(muted));
        }
        v_flex().children(all.iter().map(|p| {
            let (id, on) = (p.id, !s.prefs.off.contains(&p.id));
            let (about, colour) = match &p.problem {
                Some(problem) => (problem.clone(), cx.theme().danger),
                None if !on => ("Off".into(), muted),
                None if p.models.len() == 1 => ("1 model".into(), muted),
                None => (format!("{} models", p.models.len()), muted),
            };
            let version = div().text_size(px(12.)).text_color(muted).children(p.version.clone());
            let name = h_flex().gap_1p5().text_size(px(14.)).child(p.name.clone()).child(version);
            let about = div().text_size(px(12.)).text_color(colour).child(about);
            let own = s.prefs.programs.iter().find(|p| p.0 == id).map(|p| &p.1);
            let path = own.or(p.path.as_ref()).map(|path| path.to_string_lossy().into_owned());
            let shown = path.as_ref().map(|path| {
                let path = div().min_w_0().truncate().child(short(path));
                path.font_family(cx.theme().mono_font_family.clone()).text_size(px(12.)).text_color(muted)
            });
            let editing = self.program.as_ref().filter(|e| e.0 == id);
            let form = editing.map(|(_, input, _)| self.program(id, input, own.is_some(), cx));
            let edit = button(SharedString::from(format!("path-{}", id.id()))).ghost().small();
            let edit = edit.label("Change path").toggled(editing.is_some());
            let edit = edit.accessibility_label(format!("Change the path of {}", p.name));
            let edit = edit.on_click(cx.listener(move |this, _, window, cx| {
                match this.program.take().filter(|e| e.0 == id) {
                    Some(_) => cx.notify(),
                    None => this.edit_program(id, path.clone().unwrap_or_default(), window, cx),
                }
            }));
            let switch = Switch::new(id.id()).cursor_pointer().color(cx.theme().success).checked(on);
            let switch = switch.accessibility_label(format!("Use {}", p.name));
            let switch = switch.on_change(cx.listener(move |this, on: &bool, _, cx| {
                let on = *on;
                this.set(cx, |p| {
                    p.off.retain(|off| *off != id);
                    if !on {
                        p.off.push(id);
                    }
                });
            }));
            let line = h_flex()
                .min_h(px(64.))
                .gap_3()
                .child(provider_icon(id, cx).size_4())
                .child(v_flex().flex_1().min_w(px(170.)).child(name).child(about))
                .children(shown)
                .child(edit)
                .child(switch);
            v_flex().border_t_1().border_color(cx.theme().border).child(line).children(form)
        }))
    }

    // ---- Integrations ----

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let all = self.state.read(cx).integrations();
        cx.spawn_in(window, async move |this, cx| {
            let all = all.await;
            this.update_in(cx, |this, window, cx| {
                match all {
                    Ok(all) => {
                        let each = all.into_iter().map(|info| Integration::new(info, window, cx));
                        this.integrations = each.collect();
                    }
                    Err(e) => this.problem = Some(e.into()),
                }
                cx.notify();
            })
        })
        .detach();
    }

    /// Saves what's typed for the `n`th integration, then tries it if asked to.
    fn save(&mut self, n: usize, on: bool, test: bool, window: &mut Window, cx: &mut Context<Self>) {
        let i = &mut self.integrations[n];
        if i.busy {
            return;
        }
        let typed = |input: &Entity<InputState>, cx: &App| input.read(cx).value().trim().to_string();
        if on && typed(&i.url, cx).is_empty() {
            (i.open, i.said) = (true, Some(Err("Enter its address first.".into())));
            i.url.update(cx, |u, cx| u.focus(window, cx));
            return cx.notify();
        }
        (i.busy, i.said) = (true, None);
        let (id, secret) = (i.info.id.clone(), Some(typed(&i.secret, cx)).filter(|s| !s.is_empty()));
        let info = IntegrationInfo { enabled: on, url: typed(&i.url, cx), user: typed(&i.user, cx), ..i.info.clone() };
        let saved = self.state.read(cx).save_integration(info, secret);
        let state = self.state.clone();
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let saved = saved.await;
            let ok = saved.is_ok();
            // The page may have been opened again meanwhile, with new fields.
            let of = |this: &mut Self| this.integrations.iter().position(|i| i.info.id == id);
            let shown = this.update_in(cx, |this, window, cx| {
                let Some(n) = of(this) else { return };
                let i = &mut this.integrations[n];
                match saved {
                    Ok(info) => {
                        i.info = info;
                        i.secret.update(cx, |s, cx| s.set_value("", window, cx));
                        i.said = Some(Ok("Saved.".into()));
                    }
                    Err(e) => i.said = Some(Err(e.into())),
                }
                i.busy = ok && test;
                cx.notify();
            });
            if shown.is_err() || !(ok && test) {
                return;
            }
            let said = state.read_with(cx, |s, _| s.test_integration(id.clone())).await;
            let _ = this.update(cx, |this, cx| {
                let Some(n) = of(this) else { return };
                let i = &mut this.integrations[n];
                (i.busy, i.said) = (false, Some(said.map(SharedString::from).map_err(SharedString::from)));
                cx.notify();
            });
        })
        .detach();
    }

    fn integration(&self, n: usize, i: &Integration, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (info, muted) = (&i.info, cx.theme().muted_foreground);
        let backrest = info.id == "backrest";
        let field = |label: &'static str, input: &Entity<InputState>| {
            let label_ = div().text_size(px(12.)).text_color(muted).child(label);
            v_flex().flex_1().min_w_0().gap_1().child(label_).child(Input::new(input).small().aria_label(label))
        };
        let user = backrest.then(|| field("Username (optional)", &i.user));
        let secret = field(if backrest { "Password (optional)" } else { "API key" }, &i.secret);
        let enabled = info.enabled;
        let address = if info.url.is_empty() { "Not set up".into() } else { info.url.clone() };
        let chevron = if i.open { IconName::ChevronDown } else { IconName::ChevronRight };
        let id = |part: &str| SharedString::from(format!("{part}-{}", info.id));
        let head = item(id("fields"), format!("{}, {address}", info.name), false, cx)
            .aria_expanded(i.open)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.integrations[n].open = !this.integrations[n].open;
                cx.notify();
            }))
            .child(Icon::new(chevron).size(px(14.)).flex_shrink_0())
            .child(div().flex_shrink_0().text_size(px(14.)).text_color(cx.theme().foreground).child(info.name.clone()))
            .child(div().min_w_0().truncate().text_size(px(12.)).child(address));
        let switch = Switch::new(id("enabled")).color(cx.theme().success).checked(enabled).disabled(i.busy);
        let switch = switch.accessibility_label(format!("Enable {}", info.name));
        let switch = switch.when(!i.busy, |s| s.cursor_pointer());
        let switch = switch.on_change(cx.listener(move |this, on: &bool, window, cx| {
            this.save(n, *on, false, window, cx);
        }));
        let save = off(button("save").outline().small().label("Save"), i.busy);
        let save = save.on_click(cx.listener(move |this, _, window, cx| this.save(n, enabled, false, window, cx)));
        let test = off(button("test").ghost().small().label("Test connection"), i.busy).loading(i.busy);
        let test = test.on_click(cx.listener(move |this, _, window, cx| this.save(n, enabled, true, window, cx)));
        let said = i.said.clone().map(|said| {
            let (text, colour) = match said {
                Ok(text) => (text, cx.theme().success),
                Err(text) => (text, cx.theme().danger),
            };
            let said = div().id("said").test_support().role(Role::Status).aria_label(text.clone()).min_w_0();
            said.text_size(px(12.)).text_color(colour).child(text)
        });
        v_flex()
            .id(SharedString::from(&info.id))
            .test_support()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(h_flex().h(px(48.)).gap_3().child(div().flex_1().min_w_0().child(head)).child(switch))
            .when(i.open, |d| {
                let fields = v_flex().gap_3().pl(px(32.)).pt_1().pb_4();
                let fields = fields.child(div().text_color(muted).child(info.description.clone()));
                let fields = fields.child(field("Address", &i.url));
                let fields = fields.child(h_flex().gap_3().children(user).child(secret));
                d.child(fields.child(h_flex().gap_2().child(save).child(test).children(said)))
            })
    }

    fn about(&self, cx: &Context<Self>) -> Div {
        static LOGO: LazyLock<Arc<Image>> = LazyLock::new(|| {
            // Not the SVG, whose blurs take seconds to draw in a debug build.
            Arc::new(Image::from_bytes(ImageFormat::Png, include_bytes!("../../assets/icon.png").to_vec()))
        });
        let name = row("casper", Some("Coding agents on your own machines".into()), cx);
        let logo = img(LOGO.clone()).size(px(64.)).flex_shrink_0();
        let version = div().text_color(cx.theme().muted_foreground).child(env!("CARGO_PKG_VERSION"));
        let line = h_flex().gap_3().border_t_1().border_color(cx.theme().border);
        v_flex().child(line.child(logo).child(name.border_t_0())).child(row("Version", None, cx).child(version))
    }
}

impl Integration {
    fn new(info: IntegrationInfo, window: &mut Window, cx: &mut Context<Settings>) -> Self {
        let mut field = |hint: &'static str, value: &str, secret: bool| {
            let value = value.to_string();
            cx.new(|cx| InputState::new(window, cx).placeholder(hint).default_value(value).masked(secret))
        };
        let port = if info.id == "backrest" { "http://100.x.y.z:9898" } else { "http://100.x.y.z:2283" };
        let hint = if info.has_secret { "Saved in Keychain, leave blank to keep" } else { "Enter secret" };
        let (url, user) = (field(port, &info.url, false), field("admin", &info.user, false));
        let secret = field(hint, "", true);
        Self { info, url, user, secret, open: false, busy: false, said: None }
    }
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.state.read(cx);
        let Some(page) = s.settings else { return div() };
        let checking = s.checking > 0;
        let again = || {
            let again = off(button("check").small(), checking).loading(checking);
            again.icon(IconName::RefreshCw)
        };
        let actions = match page {
            Page::Machines => {
                let state = self.state.clone();
                let add = button("add-machine").outline().small().icon(IconName::Plus).label("Add Machine");
                let add = add.on_click(move |_, window, cx| MachineForm::open(state.clone(), None, window, cx));
                let again = again().ghost().accessibility_label("Refresh machines").tooltip("Refresh machines");
                let again = again.on_click(cx.listener(|this, _, _, cx| this.check(None, cx)));
                Some(h_flex().gap_2().child(again).child(add))
            }
            Page::Providers => {
                let here = s.local().map(|m| m.machine.id);
                let again = again().outline().label("Check again");
                let again = again.on_click(cx.listener(move |this, _, _, cx| this.check(here, cx)));
                Some(h_flex().child(again))
            }
            _ => None,
        };
        let title = SharedString::from(format!("{page:?}"));
        let h1 = div().id("page-title").role(Role::Heading).aria_level(1).aria_label(title.clone());
        let head = h_flex().mb_4().min_h(px(28.)).justify_between();
        let head = head.child(h1.text_size(px(20.)).font_weight(FontWeight(550.)).child(title)).children(actions);
        let problem = self.problem.clone().map(|e| {
            let alert = div().id("settings-problem").test_support().role(Role::Alert).aria_label(e.clone());
            alert.pb_3().text_color(cx.theme().danger).child(e)
        });
        let body = match page {
            Page::Appearance => self.appearance(&s.prefs, cx),
            Page::General => self.general(s, cx),
            Page::Machines => self.machines(s, window.viewport_size().width < NARROW, cx),
            Page::Providers => self.providers(s, cx),
            Page::Integrations => {
                let about = "casper runs a local MCP server shared by all CLIs, and tunneled over SSH to other \
                    machines. Keys stay in your Keychain.";
                let about = div().pb_3().text_size(px(12.)).text_color(cx.theme().muted_foreground).child(about);
                let each = self.integrations.iter().enumerate().map(|(n, i)| self.integration(n, i, cx));
                v_flex().child(about).children(each.collect::<Vec<_>>())
            }
            Page::About => self.about(cx),
        };
        let page = v_flex().w_full().max_w(px(720.)).child(head).children(problem).child(body);
        let page = div().px_8().pb_12().flex().justify_center().child(page);
        div().size_full().child(div().id("page-body").size_full().child(page).overflow_y_scrollbar())
    }
}

#[cfg(test)]
mod tests {
    use super::stats;
    use crate::mentions::tests::machine;

    #[test]
    fn a_machine_says_how_it_is() {
        let mut m = machine(2, "homelab", vec![]);
        (m.cpu, m.active_agents) = (Some("12%".into()), 2);
        assert_eq!(stats(&m, true, 0), "CPU 12% · 2 active");
        m.online = false;
        assert_eq!((stats(&m, true, 0), stats(&m, false, 0)), ("Connecting…".into(), "Offline".into()));
        m.machine.last_seen = Some(1000);
        assert_eq!(stats(&m, false, 1010), "Offline, last seen 1m ago");
        assert_eq!(stats(&m, false, 1000 + 3 * 3600), "Offline, last seen 3h ago");
        m.error = Some("Timed out".into());
        assert_eq!(stats(&m, false, 2000), "Timed out");
    }
}
