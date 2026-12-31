//! The window's contents, and the small pieces its parts share.
mod sidebar;

use crate::prefs;
use crate::state::State;
use crate::theme::{self, Palette};
use casper_core::agent::Provider;
use casper_core::threads::Status;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, TitleBar, h_flex};
use gpui_kit::{prelude::*, *};
use sidebar::Sidebar;
use std::time::Duration;

pub struct Shell(Result<(Entity<State>, Entity<Sidebar>), String>);

impl Shell {
    /// `state` is the reason there's none if the threads couldn't be loaded.
    pub fn new(state: Result<Entity<State>, String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let pref = state.as_ref().map_or(prefs::Theme::System, |s| s.read(cx).prefs.theme);
        theme::apply(pref, window.appearance(), cx);
        window.observe_window_appearance(move |w, cx| theme::apply(pref, w.appearance(), cx)).detach();
        Self(state.map(|state| {
            cx.observe(&state, |_, _, cx| cx.notify()).detach();
            let sidebar = cx.new(|cx| Sidebar::new(state.clone(), cx));
            (state, sidebar)
        }))
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = h_flex().size_full().items_start().text_size(px(13.)).line_height(relative(1.5));
        let (state, sidebar) = match &self.0 {
            Ok(it) => it,
            Err(e) => {
                let text = SharedString::from(format!("casper couldn't load its threads: {e}"));
                let alert = div().id("failed").role(Role::Alert).aria_label(text.clone()).child(text);
                return page.child(alert.p(px(64.)).text_color(cx.theme().danger));
            }
        };
        let s = state.read(cx);
        let open = s.prefs.sidebar;
        let title = s.thread().filter(|_| s.settings.is_none()).map(|t| SharedString::from(&t.thread.title));
        let show = (!open).then(|| {
            let state = state.clone();
            icon_button("show-sidebar", IconName::PanelLeftOpen, "Show sidebar", cx)
                .tooltip("Show sidebar (⌘B)")
                .on_click(move |_, _, cx| state.update(cx, |s, cx| s.set(|p| p.sidebar = true, cx)))
        });
        let bar = title_bar(cx.theme().background)
            .when(title.is_some(), |b| b.border_color(cx.theme().border))
            .pl(px(if open || window.is_fullscreen() { 24. } else { 80. }))
            .child(h_flex().min_w_0().gap_2().children(show).children(title.map(|t| {
                let h1 = div().id("title").role(Role::Heading).aria_level(1).aria_label(t.clone());
                h1.min_w_0().truncate().text_size(px(14.)).font_weight(FontWeight(550.)).child(t)
            })));
        page.when(open, |d| d.child(sidebar.clone())).child(div().id("main").flex_1().min_w_0().h_full().child(bar))
    }
}

/// An empty strip at the top of the window that moves it.
fn title_bar(bg: Hsla) -> TitleBar {
    TitleBar::new().h(px(44.)).bg(bg).border_color(transparent_black())
}

fn icon_button(id: &'static str, icon: impl Into<Icon>, label: &'static str, cx: &App) -> Button {
    let look = ButtonCustomVariant::new(cx)
        .foreground(Palette::of(cx).faint)
        .hover_foreground(cx.theme().foreground)
        .hover(cx.theme().accent)
        .active(Palette::of(cx).active);
    Button::new(id).custom(look).small().icon(icon.into()).accessibility_label(label)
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
