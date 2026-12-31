//! The thread list, grouped by status, or the pages of Settings.
use super::{dot, icon_button, provider_icon, title_bar};
use crate::prefs::Density;
use crate::state::{Page, State, base, short};
use crate::theme::Palette;
use casper_core::threads::{Status, Summary};
use gpui_kit::assets::IconName;
use gpui_kit::base::input::Escape;
use gpui_kit::component::button::{ButtonCustomVariant, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::{prelude::*, *};

pub struct Sidebar {
    state: Entity<State>,
    /// The row under the pointer shows its buttons.
    hovered: Option<i64>,
    /// The row whose delete button was clicked once.
    confirming: Option<i64>,
    renaming: Option<(i64, Entity<InputState>, Subscription)>,
}

/// A line that can be clicked, or reached with Tab and pressed with Enter.
fn item<I: Into<ElementId>, L: Into<SharedString>>(
    id: I,
    label: L,
    current: bool,
    cx: &App,
) -> impl StatefulInteractiveElement + ParentElement + Styled + IntoElement + use<I, L> {
    let ring = BoxShadow::new(px(0.), px(0.), cx.theme().ring).spread_radius(px(2.)).inset();
    h_flex()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .aria_selected(current)
        .test_support()
        .tab_index(0)
        .focus_visible(|s| s.shadow(vec![ring]))
        .w_full()
        .h(px(32.))
        .flex_shrink_0()
        .gap_2()
        .px_2()
        .rounded(cx.theme().radius)
        .text_color(cx.theme().muted_foreground)
        .hover(|s| s.bg(cx.theme().accent).text_color(cx.theme().foreground))
        .when(current, |d| d.bg(Palette::of(cx).active).text_color(cx.theme().foreground))
}

impl Sidebar {
    pub fn new(state: Entity<State>, cx: &mut Context<Self>) -> Self {
        cx.observe(&state, |_, _, cx| cx.notify()).detach();
        Self { state, hovered: None, confirming: None, renaming: None }
    }

    fn rename(&mut self, id: i64, title: String, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(title));
        input.update(cx, |i, cx| {
            i.focus(window, cx);
            i.select_all(window, cx);
        });
        let events = cx.subscribe(&input, |this, input, e: &InputEvent, cx| {
            if matches!(e, InputEvent::PressEnter { .. } | InputEvent::Blur)
                && let Some((id, ..)) = this.renaming.take()
            {
                let title = input.read(cx).value().trim().to_string();
                if !title.is_empty() {
                    this.state.read(cx).rename(id, title);
                }
                cx.notify();
            }
        });
        self.renaming = Some((id, input, events));
        cx.notify();
    }

    fn delete(&mut self, id: i64, cx: &mut Context<Self>) {
        if self.confirming.take() == Some(id) {
            self.state.update(cx, |s, cx| s.delete(id, cx));
        } else {
            self.confirming = Some(id);
        }
        cx.notify();
    }

    fn row(&self, t: &Summary, cx: &Context<Self>) -> impl IntoElement + use<> {
        let s = self.state.read(cx);
        let (id, faint) = (t.thread.id, Palette::of(cx).faint);
        let compact = s.prefs.density == Density::Compact;
        let current = s.current == Some(id);
        let title = SharedString::from(&t.thread.title);
        let place = match s.machine(t.thread.machine_id) {
            Some(m) if s.prefs.machines.len() > 1 => format!("@{}", m.machine.name),
            _ => base(&t.thread.folder).to_string(),
        };
        let label = match t.status {
            Status::Permission => format!("{title}, needs permission"),
            Status::Working => format!("{title}, working"),
            Status::Idle => title.to_string(),
        };
        let tip = SharedString::from(format!("{title}\n{}", short(&t.thread.folder)));
        let renaming = self.renaming.as_ref().filter(|r| r.0 == id).map(|r| &r.1);
        let row = item(("thread", id as u64), label, current, cx)
            .h(px(if compact { 28. } else { 44. }))
            .when(t.status != Status::Idle, |d| d.text_color(cx.theme().foreground))
            .on_hover(cx.listener(move |this, over, _, cx| {
                if *over {
                    this.hovered = Some(id);
                } else if this.hovered == Some(id) {
                    (this.hovered, this.confirming) = (None, None);
                }
                cx.notify();
            }))
            .child(provider_icon(t.thread.provider, cx));
        if let Some(input) = renaming {
            let input = Input::new(input).xsmall().aria_label("Thread title");
            let cancel = cx.listener(|this, _: &Escape, _, cx| {
                this.renaming = None;
                cx.notify();
            });
            return row.child(div().flex_1().min_w_0().on_action(cancel).child(input)).into_any_element();
        }
        let linked = t.thread.parent.map(|_| {
            let icon = Icon::default().data(include_bytes!("../../assets/corner-down-right.svg"));
            icon.size(px(12.)).flex_shrink_0().text_color(faint)
        });
        let name = h_flex().min_w_0().gap_1().children(linked).child(div().min_w_0().truncate().child(title.clone()));
        let place = div().text_size(px(11.)).truncate().text_color(faint).child(place);
        let text = if compact {
            h_flex().gap_1p5().child(name.flex_1()).child(place.flex_shrink_0().max_w(px(80.)))
        } else {
            v_flex().line_height(relative(1.35)).child(name).child(place)
        };
        let end = if self.hovered == Some(id) {
            let sure = self.confirming == Some(id);
            let pencil = Icon::default().data(include_bytes!("../../assets/pencil.svg"));
            let trash = Icon::default().data(include_bytes!("../../assets/trash.svg"));
            let rename = icon_button("rename", pencil, "Rename thread", cx).xsmall().tooltip("Rename").on_click(
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.rename(id, title.to_string(), window, cx);
                }),
            );
            let red = ButtonCustomVariant::new(cx)
                .foreground(if sure { cx.theme().danger } else { faint })
                .hover_foreground(cx.theme().danger)
                .hover(Palette::of(cx).del)
                .active(Palette::of(cx).del);
            let delete = icon_button("delete", trash, if sure { "Confirm delete" } else { "Delete thread" }, cx)
                .xsmall()
                .tooltip(if sure { "Click again to delete" } else { "Delete" })
                .custom(red)
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.delete(id, cx);
                }));
            h_flex().flex_shrink_0().gap_0p5().child(rename).child(delete)
        } else {
            h_flex().w_2().flex_shrink_0().justify_center().children(dot(t.status, cx))
        };
        // Not on the whole row, or it would cover the tooltips of the buttons.
        let text = text.id("text").tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx));
        row.on_click(cx.listener(move |this, _, _, cx| this.state.update(cx, |s, cx| s.show(Some(id), cx))))
            .child(text.flex_1().min_w_0())
            .child(end)
            .into_any_element()
    }

    fn threads(&self, cx: &Context<Self>) -> Stateful<Div> {
        let s = self.state.read(cx);
        // shortcut: lays out every row on each draw (4 ms for 500), use the kit's virtual list for thousands.
        let mut list = v_flex().id("threads").role(Role::Navigation).aria_label("Threads").px_2().pb_2();
        for (status, name) in
            [(Status::Permission, "Needs you"), (Status::Working, "Working"), (Status::Idle, "Recent")]
        {
            let rows: Vec<_> = s.threads.iter().filter(|t| t.status == status).collect();
            if rows.is_empty() {
                continue;
            }
            let name = if status == Status::Idle { name.into() } else { format!("{name} {}", rows.len()) };
            let name = SharedString::from(name);
            let heading = div().id(name.clone()).test_support().role(Role::Heading).aria_level(2);
            let heading = heading.aria_label(name.clone()).px_2().pt_3().pb_1().text_size(px(11.));
            list = list.child(heading.text_color(Palette::of(cx).faint).child(name));
            list = list.children(rows.into_iter().map(|t| self.row(t, cx)));
        }
        list
    }
}

impl Render for Sidebar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.state.read(cx);
        let hide = icon_button("hide-sidebar", IconName::PanelLeftClose, "Hide sidebar", cx)
            .tooltip("Hide sidebar (⌘B)")
            .on_click(cx.listener(|this, _, _, cx| {
                this.state.update(cx, |s, cx| s.set(|p| p.sidebar = false, cx));
            }));
        let top = title_bar(cx.theme().sidebar).window_controls(false).pr_2().child(div().flex_1()).child(hide);
        let settings = |page| {
            cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                this.state.update(cx, |s, cx| s.show_settings(page, cx))
            })
        };
        let side = v_flex().id("sidebar").w(px(240.)).h_full().flex_shrink_0().bg(cx.theme().sidebar).child(top);
        if let Some(open) = s.settings {
            let back = item("back", "Threads", false, cx).on_click(settings(None));
            let pages = v_flex().id("pages").role(Role::Navigation).aria_label("Settings").mt_2();
            let pages = pages.children(Page::ALL.map(|page| {
                let name = SharedString::from(format!("{page:?}"));
                item(name.clone(), name.clone(), page == open, cx).on_click(settings(Some(page))).child(name)
            }));
            let back = back.child(Icon::new(IconName::ArrowLeft).size_4()).child("Threads");
            return side.child(v_flex().px_2().child(back).child(pages));
        }
        let new = item("new-thread", "New Thread", s.current.is_none(), cx)
            .on_click(cx.listener(|this, _, _, cx| this.state.update(cx, |s, cx| s.show(None, cx))))
            .child(Icon::new(IconName::Plus).size_4())
            .child(div().flex_1().child("New Thread"))
            .child(div().text_size(px(11.)).text_color(Palette::of(cx).faint).child("⌘N"));
        let gear = item("settings", "Settings", false, cx)
            .on_click(settings(Some(Page::Appearance)))
            .tooltip(|window, cx| Tooltip::new("Settings (⌘,)").build(window, cx))
            .child(Icon::new(IconName::Settings2).size_4())
            .child("Settings");
        side.child(div().px_2().child(new))
            .child(div().flex_1().min_h_0().mt_1().child(self.threads(cx).size_full().overflow_y_scrollbar()))
            .child(div().p_2().child(gear))
    }
}
