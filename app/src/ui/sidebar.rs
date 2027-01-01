//! The thread list, grouped by status with linked threads under the one they came from, or the pages of Settings.
use super::transcript::pilled;
use super::{dot, icon_button, item, machine_card, provider_icon, title_bar};
use crate::mentions::pieces;
use crate::prefs::{Density, Theme};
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
use std::collections::{HashMap, HashSet};

/// A thread and the ones that came out of it, oldest first.
struct Family<'a> {
    top: &'a Summary,
    linked: Vec<Family<'a>>,
    /// The most urgent status among them, which decides the group they're in.
    status: Status,
    /// The place in the list of the one that's highest.
    at: usize,
}

impl Family<'_> {
    /// How many there are with one of these statuses.
    fn count(&self, of: &[Status]) -> usize {
        usize::from(of.contains(&self.top.status)) + self.linked.iter().map(|f| f.count(of)).sum::<usize>()
    }
}

/// A thread whose parent was deleted stands on its own.
fn families(threads: &[Summary]) -> Vec<Family<'_>> {
    type Linked<'a> = HashMap<Option<i64>, Vec<(usize, &'a Summary)>>;
    fn under<'a>(parent: Option<i64>, all: &mut Linked<'a>) -> Vec<Family<'a>> {
        let own = all.remove(&parent).unwrap_or_default();
        let family = |(at, top): (usize, &'a Summary)| {
            let mut linked = under(Some(top.thread.id), all);
            linked.sort_by_key(|f| f.top.thread.id);
            let status = linked.iter().map(|f| f.status).chain([top.status]).min_by_key(|s| *s as u8);
            let at = linked.iter().map(|f| f.at).fold(at, usize::min);
            Family { top, linked, status: status.unwrap_or(top.status), at }
        };
        own.into_iter().map(family).collect()
    }
    let known: HashSet<_> = threads.iter().map(|t| t.thread.id).collect();
    let mut all = Linked::new();
    for (at, t) in threads.iter().enumerate() {
        all.entry(t.thread.parent.filter(|p| known.contains(p))).or_default().push((at, t));
    }
    let mut families = under(None, &mut all);
    families.sort_by_key(|f| f.at);
    families
}

pub struct Sidebar {
    state: Entity<State>,
    /// The row under the pointer shows its buttons.
    hovered: Option<i64>,
    /// The row whose delete button was clicked once.
    confirming: Option<i64>,
    renaming: Option<(i64, Entity<InputState>, Subscription)>,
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

    /// What the row says about where the thread runs: its folder. Its machine is in the tooltip.
    fn place(&self, t: &Summary) -> String {
        base(&t.thread.folder).to_string()
    }

    /// The row of a thread and, unless they're hidden, those of its linked threads. `above` is its parent's place.
    fn family(&self, f: &Family, above: Option<&str>, cx: &Context<Self>) -> Div {
        let place = self.place(f.top);
        let open = self.state.read(cx).prefs.expanded.contains(&f.top.thread.id);
        let shown = (above != Some(&place)).then(|| div().truncate().child(place.clone()).into_any_element());
        let rows = v_flex().flex_shrink_0().child(self.row(f, open, shown, cx));
        if !open || f.linked.is_empty() {
            return rows;
        }
        // The line starts under the middle of the parent's icon.
        let linked = v_flex().ml(px(14.)).pl_1().border_l_1().border_color(cx.theme().input);
        rows.child(linked.children(f.linked.iter().map(|l| self.family(l, Some(&place), cx))))
    }

    fn row(&self, f: &Family, open: bool, place: Option<AnyElement>, cx: &Context<Self>) -> impl IntoElement + use<> {
        let s = self.state.read(cx);
        let t = f.top;
        // What needs attention shows on the parent when the thread itself is hidden.
        let status = if open { t.status } else { f.status };
        let (id, faint) = (t.thread.id, Palette::of(cx).faint);
        let compact = s.prefs.density == Density::Compact;
        let current = s.current == Some(id);
        let title = SharedString::from(&t.thread.title);
        let label = match status {
            Status::Permission => format!("{title}, needs permission"),
            Status::Working => format!("{title}, working"),
            Status::Idle => title.to_string(),
        };
        let (state, machine, said) = (self.state.clone(), t.thread.machine_id, title.clone());
        let (folder, away) = (SharedString::from(short(&t.thread.folder)), t.away);
        let renaming = self.renaming.as_ref().filter(|r| r.0 == id).map(|r| &r.1);
        let row = item(("thread", id as u64), label, current, cx)
            .h(px(if compact { 28. } else { 44. }))
            .when(status != Status::Idle, |d| d.text_color(cx.theme().foreground))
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
        let name = div().min_w_0().truncate().child(title.clone());
        // Beside the toggle, the buttons that come with the pointer leave no room for it.
        let crowded = compact && !f.linked.is_empty() && self.hovered == Some(id);
        let place = place.filter(|_| !crowded);
        let place = place.map(|place| h_flex().min_w_0().text_size(px(11.)).text_color(faint).child(place));
        let text = if compact {
            // The name comes first. A place that doesn't fit beside it goes to a second line, which is cut off.
            let place = place.map(|p| p.h_full().flex_grow(1.).flex_shrink_0().justify_end());
            h_flex().h(px(20.)).line_height(px(20.)).flex_wrap().overflow_hidden().gap_x_1p5().child(name.max_w_full()).children(place)
        } else {
            v_flex().line_height(relative(1.35)).child(name).children(place)
        };
        let fold = (!f.linked.is_empty()).then(|| {
            let count = f.count(&[Status::Permission, Status::Working, Status::Idle]) - 1;
            let threads = if count == 1 { "linked thread" } else { "linked threads" };
            let (icon, verb) = if open { (IconName::ChevronDown, "Hide") } else { (IconName::ChevronRight, "Show") };
            let says = SharedString::from(format!("{verb} {count} {threads}"));
            icon_button("linked", icon, "Linked threads", cx)
                .xsmall()
                .when(!open, |b| b.label(count.to_string()))
                .accessibility_label(says.clone())
                .aria_expanded(open)
                .tooltip(says)
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.state.update(cx, |s, cx| s.expand(id, !open, cx));
                }))
        });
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
            h_flex().flex_shrink_0().children(dot(status, cx))
        };
        // Not on the whole row, or it would cover the tooltips of the buttons.
        // The title's mentions are cards there, as in messages.
        let text = text.id("text").tooltip(move |window, cx| {
            let (state, said, folder) = (state.clone(), said.clone(), folder.clone());
            Tooltip::element(move |_, cx| {
                let s = state.read(cx);
                let title = pilled(&said, pieces(&s.prefs, &said, Some(machine)), cx);
                // Below it, where it runs: the machine's card, as in the title bar, and the folder.
                let m = s.machine(machine);
                let card = m.map(|m| machine_card("machine", &m.machine.name, &m.machine.icon, m.online && !away, cx).max_w(relative(0.65)));
                let name = m.map_or(0, |m| m.machine.name.chars().count() + 4);
                let folder_ = div().min_w_0().truncate().text_color(cx.theme().muted_foreground).child(folder.clone());
                let where_ = h_flex().gap_1p5().text_size(px(12.)).children(card).child(folder_);
                // Words that wrap only ask for the widest of them, so it's as wide as the title would be.
                // ponytail: ~7 px a character at this size, measure the text if titles look off.
                let widest = said.chars().count().max(name + folder.chars().count());
                let width = (widest as f32 * 7. + 16.).clamp(80., 320.);
                v_flex().w(px(width)).gap_1().child(title).child(where_)
            })
            .build(window, cx)
        });
        row.on_click(cx.listener(move |this, _, _, cx| this.state.update(cx, |s, cx| s.show(Some(id), cx))))
            .child(text.flex_1().min_w_0())
            .child(end)
            .children(fold) // last, so the buttons that come with the pointer don't move it
            .into_any_element()
    }

    fn threads(&self, cx: &Context<Self>) -> Stateful<Div> {
        let s = self.state.read(cx);
        // shortcut: lays out every row on each draw (4 ms for 500), use the kit's virtual list for thousands.
        let mut list = v_flex().id("threads").role(Role::Navigation).aria_label("Threads").px_2().pb_2();
        let families = families(&s.threads);
        for (status, name) in
            [(Status::Permission, "Needs you"), (Status::Working, "Working"), (Status::Idle, "Recent")]
        {
            let rows: Vec<_> = families.iter().filter(|f| f.status == status).collect();
            if rows.is_empty() {
                continue;
            }
            let count: usize = rows.iter().map(|f| f.count(&[status])).sum();
            let name = if status == Status::Idle { name.into() } else { format!("{name} {count}") };
            let name = SharedString::from(name);
            let heading = div().id(name.clone()).test_support().role(Role::Heading).aria_level(2);
            let heading = heading.aria_label(name.clone()).px_2().pt_3().pb_1().text_size(px(11.));
            list = list.child(heading.text_color(Palette::of(cx).faint).child(name));
            list = list.children(rows.into_iter().map(|f| self.family(f, None, cx)));
        }
        list
    }
}

impl Render for Sidebar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.state.read(cx);
        let hide = icon_button("hide-sidebar", IconName::PanelLeftClose, "Hide sidebar", cx)
            .tooltip(shortcut!("Hide sidebar (", "B)"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.state.update(cx, |s, cx| s.set(|p| p.sidebar = false, cx));
            }));
        let top = title_bar(cx.theme().sidebar).window_controls(false).pr_2().child(div().flex_1()).child(hide);
        let settings = |page| {
            cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                this.state.update(cx, |s, cx| s.show_settings(page, cx))
            })
        };
        let side = v_flex().id("sidebar").size_full().bg(cx.theme().sidebar).child(top);
        if let Some(open) = s.settings {
            let back = item("back", "Threads", false, cx).on_click(settings(None));
            let pages = v_flex().id("pages").role(Role::Navigation).aria_label("Settings").mt_2().gap_px();
            let pages = pages.children(Page::ALL.map(|page| {
                let name = SharedString::from(format!("{page:?}"));
                let icon = match page {
                    Page::General => IconName::Settings2,
                    Page::Appearance => IconName::Palette,
                    Page::Machines => IconName::HardDrive,
                    Page::Providers => IconName::SquareTerminal,
                    Page::Integrations => IconName::Network,
                    Page::About => IconName::Info,
                };
                item(name.clone(), name.clone(), page == open, cx)
                    .h(px(28.))
                    .on_click(settings(Some(page)))
                    .child(Icon::new(icon).size(px(14.)))
                    .child(name)
            }));
            let back = back.child(Icon::new(IconName::ArrowLeft).size_4()).child("Threads");
            return side.child(v_flex().px_2().child(back).child(pages));
        }
        let new = item("new-thread", "New Thread", s.current.is_none(), cx)
            .on_click(cx.listener(|this, _, _, cx| this.state.update(cx, |s, cx| s.show(None, cx))))
            .child(Icon::new(IconName::Plus).size_4())
            .child(div().flex_1().child("New Thread"))
            .child(div().text_size(px(11.)).text_color(Palette::of(cx).faint).child(shortcut!("", "N")));
        let gear = icon_button("settings", IconName::Settings, "Settings", cx)
            .tooltip(shortcut!("Settings (", ",)"))
            .on_click(settings(Some(Page::General)));
        let dark = cx.theme().is_dark();
        let (icon, label) = if dark { (IconName::Sun, "Light theme") } else { (IconName::Moon, "Dark theme") };
        let theme = icon_button("theme", icon, label, cx).tooltip(label).on_click(cx.listener(move |this, _, _, cx| {
            let theme = if dark { Theme::Light } else { Theme::Dark };
            this.state.update(cx, |s, cx| s.set(|p| p.theme = theme, cx));
        }));
        side.child(div().px_2().child(new))
            .child(div().flex_1().min_h_0().mt_1().child(self.threads(cx).size_full().overflow_y_scrollbar()))
            .child(h_flex().p_2().gap_0p5().justify_end().child(theme).child(gear))
    }
}

#[cfg(test)]
mod tests {
    use super::{Family, families};
    use casper_core::agent::Provider;
    use casper_core::store::Thread;
    use casper_core::threads::{Status, Summary};

    #[test]
    fn linked_threads_are_listed_under_their_parent() {
        let thread = |id, parent, status| Summary {
            thread: Thread {
                id,
                title: String::new(),
                folder: String::new(),
                provider: Provider::Claude,
                model: String::new(),
                machine_id: 1,
                parent,
                session: None,
            },
            status,
            last: None,
            failed: false,
            away: false,
        };
        let (wait, work, idle) = (Status::Permission, Status::Working, Status::Idle);
        // 5 came out of 2, which came out of 1. 9 lost its parent.
        let threads = [
            thread(5, Some(2), wait),
            thread(4, None, work),
            thread(3, Some(1), idle),
            thread(9, Some(8), idle),
            thread(2, Some(1), idle),
            thread(1, None, work),
        ];
        let all = families(&threads);
        let ids = |f: &[Family]| f.iter().map(|f| f.top.thread.id).collect::<Vec<_>>();
        assert_eq!(ids(&all), [1, 4, 9], "a family is where its highest thread is");
        assert_eq!((ids(&all[0].linked), ids(&all[0].linked[0].linked)), (vec![2, 3], vec![5]));
        assert!(all.iter().map(|f| f.status).eq([wait, work, idle]), "the most urgent one counts");
        assert_eq!((all[0].count(&[wait]), all[0].count(&[wait, work, idle])), (1, 4));
    }
}
