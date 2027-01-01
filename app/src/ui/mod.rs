//! The window's contents, and the small pieces its parts share.
macro_rules! shortcut {
    ($label:literal, $key:literal) => {
        if cfg!(target_os = "macos") { concat!($label, "⌘", $key) } else { concat!($label, "Ctrl+", $key) }
    };
}

mod cards;
mod composer;
mod folder;
mod machine_form;
mod picker;
mod preview;
mod settings;
mod sidebar;
mod transcript;

use crate::{PreviewAddress, prefs};
use crate::state::{Page, Setup, State, short};
use crate::theme::{self, Palette};
use casper_core::agent::Provider;
use casper_core::threads::Status;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariant, ButtonVariants};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::resizable::{HandleEdge, resize_handle};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, TitleBar, WindowExt, h_flex, v_flex};
use gpui_kit::{prelude::*, *};
use composer::Composer;
use preview::Preview;
use settings::Settings;
use sidebar::Sidebar;
use std::cell::OnceCell;
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use transcript::Transcript;

/// Gets a CLI ready on the machine `id` with one click, and shows that it's at it.
fn set_up(state: &Entity<State>, id: i64, cli: Provider, label: &'static str, thread: Option<i64>, cx: &App) -> AnyElement {
    let s = state.read(cx);
    let on = s.machine(id).map_or("", |m| &m.machine.name);
    let (state, name) = (state.clone(), SharedString::from(format!("set-up-{}", cli.id())));
    if label == "Sign in" && !cli.signs_in_here() {
        let command = cli.login();
        let copy = button(name).outline().xsmall().label("Copy command");
        let copy = copy.tooltip(format!("Run {command} on {on}, then refresh"));
        let copy = copy.accessibility_label(format!("Copy {command}, to sign in to {} on {on}", cli.name()));
        return copy.on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(command.into()))).into_any_element();
    }
    match s.setups.get(&(id, cli)) {
        Some(Setup::Working) => {
            let working = div().id(name).role(Role::Image).aria_label("Setting up");
            working.child(Spinner::new().small()).into_any_element()
        }
        Some(Setup::Browser(_)) => {
            let cancel = button(name).outline().xsmall().label("Cancel").tooltip("Waiting for you to sign in with your browser");
            let cancel = cancel.accessibility_label(format!("Cancel signing in to {} on {on}", cli.name()));
            cancel.on_click(move |_, _, cx| state.update(cx, |s, cx| s.cancel_setup(id, cli, cx))).into_any_element()
        }
        _ => {
            let start = button(name).outline().xsmall().label(label);
            let start = start.accessibility_label(format!("{label}: {} on {on}", cli.name()));
            let start = start.on_click(move |_, _, cx| state.update(cx, |s, cx| s.set_up(id, cli, thread, cx)).detach());
            start.into_any_element()
        }
    }
}

pub struct Shell {
    parts: Result<Parts, String>,
    /// Has the keyboard when nothing else does, so that keys always come by here.
    focus: FocusHandle,
    /// The theme that was applied.
    theme: prefs::Theme,
    /// The edge that's being dragged, and how wide its pane is meanwhile.
    dragged: Option<(Edge, f32)>,
}

/// The edge of a pane that can be made wider.
#[derive(Clone, Copy, PartialEq)]
enum Edge {
    Sidebar,
    Preview,
}

impl Render for Edge {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

struct Parts {
    state: Entity<State>,
    sidebar: Entity<Sidebar>,
    transcript: Entity<Transcript>,
    composer: Entity<Composer>,
    settings: OnceCell<Entity<Settings>>,
    preview: Entity<Preview>,
}

impl Shell {
    /// `state` is the reason there's none if the threads couldn't be loaded.
    pub fn new(state: Result<Entity<State>, String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let theme = state.as_ref().map_or(prefs::Theme::System, |s| s.read(cx).prefs.theme);
        theme::apply(theme, window.appearance(), cx);
        cx.observe_window_appearance(window, |this, w, cx| theme::apply(this.theme, w.appearance(), cx)).detach();
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        cx.on_focus_lost(window, |this, window, cx| this.focus.focus(window, cx)).detach();
        let parts = state.map(|state| {
            cx.observe_in(&state, window, |this, state, window, cx| {
                let theme = state.read(cx).prefs.theme;
                if theme != this.theme {
                    this.theme = theme;
                    theme::apply(theme, window.appearance(), cx);
                }
                cx.notify();
            })
            .detach();
            let sidebar = cx.new(|cx| Sidebar::new(state.clone(), cx));
            let transcript = cx.new(|cx| Transcript::new(state.clone(), cx));
            let composer = cx.new(|cx| Composer::new(state.clone(), transcript.clone(), window, cx));
            let settings = OnceCell::new();
            let preview = cx.new(|cx| Preview::new(state.clone(), window, cx));
            cx.observe(&preview, |_, _, cx| cx.notify()).detach();
            Parts { state, sidebar, transcript, composer, settings, preview }
        });
        Self { parts, focus, theme, dragged: None }
    }

    /// ⌥A and ⌥D answer the oldest request. Holding them doesn't answer the next one too.
    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(p) = &self.parts else { return };
        let allow = match e.keystroke.key.as_str() {
            "a" => true,
            "d" => false,
            _ => return,
        };
        let s = p.state.read(cx);
        let ask = s.asks().next().map(|i| i.id).filter(|_| s.settings.is_none());
        let Some(ask) = ask.filter(|_| e.keystroke.modifiers == Modifiers::alt()) else { return };
        window.prevent_default(); // ⌥A would type å
        cx.stop_propagation();
        if !e.is_held {
            p.transcript.update(cx, |t, cx| t.answer(ask, allow, cx));
        }
    }
}

impl Shell {
    fn preview_address(&mut self, _: &PreviewAddress, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(p) = &self.parts else { return };
        let s = p.state.read(cx);
        if s.current.is_some() && s.settings.is_none() {
            p.preview.update(cx, |p, cx| p.edit_address(window, cx));
        }
    }

    /// Keeps the width that a pane's edge was dragged to, or moved to with the arrow keys.
    fn keep_width(&mut self, set: Option<(Edge, f32)>, cx: &mut Context<Self>) {
        self.dragged = None;
        if let (Some((edge, width)), Ok(p)) = (set, &self.parts) {
            let change = |p: &mut prefs::Prefs| match edge {
                Edge::Sidebar => p.sidebar_width = width,
                Edge::Preview => p.preview_width = width,
            };
            p.state.update(cx, |s, cx| s.set(change, cx));
        }
    }

    /// How wide a pane is, between `least` and `most`.
    fn width(&self, edge: Edge, kept: f32, (least, most): (f32, f32)) -> f32 {
        self.dragged.filter(|d| d.0 == edge).map_or(kept, |d| d.1).clamp(least, most)
    }

    /// An edge to drag, or to reach with Tab and move with the arrow keys.
    fn edge(&self, edge: Edge, now: f32, (least, most): (f32, f32), cx: &Context<Self>) -> impl IntoElement + use<> {
        let (id, label, at, wider) = match edge {
            Edge::Sidebar => ("sidebar-edge", "Resize sidebar", HandleEdge::Leading, "right"),
            Edge::Preview => ("preview-edge", "Resize Live Preview", HandleEdge::Trailing, "left"),
        };
        resize_handle(id, Axis::Horizontal)
            .inside(at)
            .on_drag(edge, |edge, _, _, cx| cx.new(|_| *edge))
            .role(Role::Splitter)
            .aria_label(label)
            .tab_index(0)
            .focus_visible(|s| s.bg(cx.theme().ring))
            // It covers the page, which then doesn't hear of a button that's let go here.
            .capture_any_mouse_up(cx.listener(|this, _, _, cx| this.keep_width(this.dragged, cx)))
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                let by = match e.keystroke.key.as_str() {
                    key if key == wider => 24.,
                    "left" | "right" => -24.,
                    _ => return,
                };
                this.keep_width(Some((edge, (now + by).clamp(least, most))), cx);
            }))
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = h_flex().id("page").track_focus(&self.focus).capture_key_down(cx.listener(Self::key));
        let page = page.size_full().items_start().text_size(px(13.)).line_height(relative(1.5));
        let Parts { state, sidebar, transcript, composer, settings, preview } = match &self.parts {
            Ok(it) => it,
            Err(e) => {
                let text = SharedString::from(format!("casper couldn't load its threads: {e}"));
                let alert = div().id("failed").role(Role::Alert).aria_label(text.clone()).child(text);
                return page.child(alert.p(px(64.)).text_color(cx.theme().danger));
            }
        };
        let panel = state.read(cx).settings.map(|_| {
            let view =
                settings.get_or_init(|| cx.new(|cx| Settings::new(state.clone(), window, cx)));
            div().flex_1().min_h_0().child(view.clone())
        });
        let s = state.read(cx);
        let beside = s.thread().is_some() && s.settings.is_none() && preview.read(cx).open;
        let covered = window.has_active_dialog(cx);
        preview.update(cx, |p, cx| p.show_page(beside && !covered, cx));
        let s = state.read(cx);
        let open = s.prefs.sidebar;
        let thread = s.thread().filter(|_| s.settings.is_none());
        let show = (!open).then(|| {
            let state = state.clone();
            icon_button("show-sidebar", IconName::PanelLeftOpen, "Show sidebar", cx)
                .tooltip(shortcut!("Show sidebar (", "B)"))
                .on_click(move |_, _, cx| state.update(cx, |s, cx| s.set(|p| p.sidebar = true, cx)))
        });
        let bar = title_bar(cx.theme().background)
            .when(thread.is_some(), |b| b.border_color(cx.theme().border))
            .pl(px(if open || window.is_fullscreen() { 24. } else { 80. }));
        let title = thread.map(|t| {
            let title = SharedString::from(&t.thread.title);
            let h1 = div().id("title").role(Role::Heading).aria_level(1).aria_label(title.clone());
            h1.min_w_0().truncate().text_size(px(14.)).font_weight(FontWeight(550.)).child(title)
        });
        let about = h_flex().flex_1().min_w_0().gap_2().children(show).children(title);
        // Where the thread runs: the machine's card, whether it's online, and its folder when the pointer is on it.
        let place = thread.and_then(|t| s.machine(t.thread.machine_id).map(|m| (t, m))).map(|(t, m)| {
            let online = m.online && !t.away;
            let state = state.clone();
            let folder = SharedString::from(short(&t.thread.folder));
            let said = format!("{}, {}, {folder}", m.machine.name, if online { "online" } else { "offline" });
            let card = machine_card("machine", &m.machine.name, &m.machine.icon, online, cx)
                .role(Role::Button)
                .aria_label(said)
                .tab_index(0)
                .cursor_pointer()
                .tooltip(move |window, cx| Tooltip::new(folder.clone()).build(window, cx))
                .on_click(move |_, _, cx| state.update(cx, |s, cx| s.show_settings(Some(Page::Machines), cx)));
            card.max_w(px(152.)).text_size(px(12.))
        });
        // Live Preview is in the View menu and on ⌘L. The bar offers it only for a dev server the thread mentioned.
        let toggle = thread.filter(|_| !beside && preview.read(cx).found()).map(|_| {
            let preview = preview.clone();
            icon_button("toggle-preview", IconName::Globe, "Live Preview", cx)
                .tooltip(shortcut!("Live Preview (", "L)"))
                .on_click(move |_, window, cx| preview.update(cx, |p, cx| p.toggle(window, cx)))
        });
        let end = h_flex().flex_shrink_0().ml_4().mr_3().gap_2().children(toggle).children(place);
        let bar = bar.child(about).child(end);
        let chat = thread.map(|_| {
            let composer = div().px_6().pt_2().pb_4().flex().justify_center().child(composer.clone());
            v_flex().flex_1().min_h_0().child(div().flex_1().min_h_0().child(transcript.clone())).child(composer)
        });
        let new = (s.current.is_none() && s.settings.is_none()).then(|| {
            // The logo's own line ends where the space did, so the message stays where it was.
            let logo = h_flex().flex_1().items_end().pb_4().child(logo(px(72.)));
            let above = div().flex_shrink_1().flex_basis(relative(0.34)).flex().flex_col().items_center().child(logo);
            v_flex().id("new").flex_1().min_h_0().items_center().p_6().child(above).child(composer.clone())
        });
        let main = v_flex().id("main").flex_1().min_w_0().h_full().child(bar).children(chat).children(new);
        let main = main.children(panel);
        // The chat keeps 320, or 480 without a preview, as the controls of a new thread need that.
        let space = window.viewport_size().width.as_f32() - 320.;
        let sides = (180., (space - 160.).clamp(180., 420.));
        let side = self.width(Edge::Sidebar, s.prefs.sidebar_width, sides);
        let wides = (160., (space - if open { side } else { 0. }).max(160.));
        let wide = self.width(Edge::Preview, s.prefs.preview_width, wides);
        let side_edge = open.then(|| self.edge(Edge::Sidebar, side, sides, cx));
        let wide_edge = beside.then(|| self.edge(Edge::Preview, wide, wides, cx));
        let pane = |width| div().w(px(width)).h_full().flex_shrink_0();
        let left = open.then(|| pane(side).child(sidebar.clone()));
        let right = beside.then(|| pane(wide).child(preview.clone()));
        page.on_action(cx.listener(Self::preview_address))
            .on_drag_move(cx.listener(move |this, e: &DragMoveEvent<Edge>, window, cx| {
                let (edge, x) = (*e.drag(cx), e.event.position.x.as_f32());
                let width = match edge {
                    Edge::Sidebar => x.clamp(sides.0, sides.1),
                    Edge::Preview => (window.viewport_size().width.as_f32() - x).clamp(wides.0, wides.1),
                };
                this.dragged = Some((edge, width));
                cx.notify();
            }))
            .capture_any_mouse_up(cx.listener(|this, _, _, cx| this.keep_width(this.dragged, cx)))
            .children(left)
            .child(main.relative().children(side_edge).children(wide_edge))
            .children(right)
    }
}

/// The ghost by itself. Not the SVG, whose blurs take seconds to draw in a debug build.
fn logo(size: Pixels) -> impl IntoElement {
    static LOGO: LazyLock<Arc<Image>> = LazyLock::new(|| {
        Arc::new(Image::from_bytes(ImageFormat::Png, include_bytes!("../../assets/logo.png").to_vec()))
    });
    div().id("logo").test_support().role(Role::Image).aria_label("casper").child(img(LOGO.clone()).size(size))
}

/// An empty strip at the top of the window that moves it.
fn title_bar(bg: Hsla) -> TitleBar {
    TitleBar::new().h(px(44.)).bg(bg).border_color(transparent_black())
}

/// A button that shows a hand, which the kit leaves out.
fn button(id: impl Into<ElementId>) -> Button {
    Button::new(id).cursor_pointer()
}

/// Asks in a dialog before `then` deletes something. Cancel has the focus, so Enter doesn't delete.
fn confirm_delete(
    title: impl Into<SharedString>,
    about: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut App,
    then: impl Fn(&mut Window, &mut App) + 'static,
) {
    let (title, about) = (title.into(), about.into());
    let then = std::rc::Rc::new(then);
    window.open_alert_dialog(cx, move |alert, _, _| {
        let then = then.clone();
        alert
            .confirm()
            .title(title.clone())
            .description(about.clone())
            .ok_text("Delete")
            .ok_variant(ButtonVariant::Danger)
            .on_ok(move |_, window, cx| {
                then(window, cx);
                true
            })
    });
}

/// `b`, which can't be pressed if `off`.
fn off(b: Button, off: bool) -> Button {
    if off { b.disabled(true).cursor_default() } else { b }
}

fn icon_button(id: &'static str, icon: impl Into<Icon>, label: &'static str, cx: &App) -> Button {
    let look = ButtonCustomVariant::new(cx)
        .foreground(Palette::of(cx).faint)
        .hover_foreground(cx.theme().foreground)
        .hover(cx.theme().accent)
        .active(Palette::of(cx).active);
    button(id).custom(look).small().icon(icon.into()).accessibility_label(label)
}

fn online_dot(online: bool, cx: &App) -> Div {
    let dot = div().size(px(7.)).flex_shrink_0().rounded_full();
    if online { dot.bg(cx.theme().success) } else { dot.border_1().border_color(Palette::of(cx).faint) }
}

fn provider_icon(provider: Provider, cx: &App) -> Icon {
    let (svg, color): (&[u8], _) = match provider {
        Provider::Claude => (include_bytes!("../../assets/claude.svg"), Some(Palette::of(cx).claude)),
        Provider::OpenCode => (include_bytes!("../../assets/opencode.svg"), None),
        Provider::Antigravity => (include_bytes!("../../assets/antigravity.svg"), Some(cx.theme().info)),
    };
    Icon::default().data(svg).size(px(14.)).flex_shrink_0().when_some(color, |i, c| i.text_color(c))
}

fn dot(status: Status, cx: &App) -> Option<AnyElement> {
    let dot = div().size(px(7.)).flex_shrink_0().rounded_full();
    match status {
        Status::Idle => None,
        Status::Permission => {
            let ring = h_flex().size(px(13.)).m(px(-3.)).justify_center().rounded_full().bg(Palette::of(cx).wait_line);
            Some(ring.flex_shrink_0().child(dot.bg(cx.theme().warning)).into_any_element())
        }
        Status::Working => {
            // Every step draws the window again, and this runs for as long as an agent does.
            let pulse = Animation::new(Duration::from_secs(2)).repeat_synced().with_max_fps(12.);
            let pulse = pulse.with_easing(|t| 0.65 + 0.35 * (t * std::f32::consts::TAU).cos());
            Some(dot.bg(cx.theme().info).with_animation("pulse", pulse, |d, o| d.opacity(o)).into_any_element())
        }
    }
}

/// A line that can be clicked, or reached with Tab and pressed with Enter.
fn item<I: Into<ElementId>, L: Into<SharedString>>(
    id: I,
    label: L,
    current: bool,
    cx: &App,
) -> impl StatefulInteractiveElement + ParentElement + Styled + IntoElement + use<I, L> {
    let ring = BoxShadow::new(px(0.), px(0.), cx.theme().ring).spread_radius(px(2.)).inset();
    let hovered = if current { Palette::of(cx).active } else { cx.theme().accent };
    h_flex()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .aria_selected(current)
        .test_support()
        .tab_index(0)
        .focus_visible(|s| s.shadow(vec![ring]))
        .cursor_pointer()
        .w_full()
        .h(px(32.))
        .flex_shrink_0()
        .gap_2()
        .px_2()
        .rounded(cx.theme().radius)
        .text_color(cx.theme().muted_foreground)
        .hover(|s| s.bg(hovered).text_color(cx.theme().foreground))
        .when(current, |d| d.bg(Palette::of(cx).active).text_color(cx.theme().foreground))
}

/// A machine as messages show one they mention: its icon and name in a small card, drawn as the kit draws `InputToken`.
/// A dot inside says whether it's online: green or red.
fn machine_card(id: impl Into<ElementId>, name: &str, icon: &str, online: bool, cx: &App) -> Stateful<Div> {
    let dot = div().size(px(6.)).flex_shrink_0().rounded_full();
    let dot = dot.bg(if online { cx.theme().success } else { cx.theme().danger });
    h_flex()
        .id(id)
        .flex_shrink_0()
        .gap_1()
        .px_1()
        .rounded(cx.theme().radius)
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted)
        .text_color(cx.theme().foreground)
        .child(machine_icon(icon).size_3())
        .child(div().min_w_0().truncate().child(name.to_string()))
        .child(dot)
}

fn machine_icon(icon: &str) -> Icon {
    let svg: &[u8] = match icon {
        "mac-mini" => include_bytes!("../../assets/mac-mini.svg"),
        "macbook" => include_bytes!("../../assets/macbook.svg"),
        "server" => include_bytes!("../../assets/server.svg"),
        "android" => include_bytes!("../../assets/android.svg"),
        _ => include_bytes!("../../assets/computer.svg"),
    };
    Icon::default().data(svg).size(px(14.)).flex_shrink_0()
}
