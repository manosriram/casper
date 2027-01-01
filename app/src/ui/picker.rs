//! The lists that models and machines are picked from.
use super::{button, machine_icon, online_dot, provider_icon};
use crate::mentions::{Choice, tidy};
use crate::state::State;
use crate::theme::Palette;
use casper_core::agent::Provider;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::searchable_list::{SearchableGroup, SearchableListItem, SearchableVec};
use gpui_kit::component::select::{Select, SelectState};
use gpui_kit::component::{ActiveTheme, Sizable, h_flex};
use gpui_kit::{prelude::*, *};
use std::rc::Rc;

/// A row of the model list.
#[derive(Clone, PartialEq)]
pub struct Model {
    id: (Provider, String),
    name: SharedString,
    /// All it can be found by.
    names: String,
}

impl SearchableListItem for Model {
    type Value = (Provider, String);

    fn title(&self) -> SharedString {
        format!("{} · {}", self.id.0.name(), self.name).into()
    }

    fn display_title(&self) -> Option<AnyElement> {
        Some(Title(self.id.0, self.title()).into_any_element())
    }

    fn render(&self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let name = div().min_w_0().truncate().child(self.name.clone());
        h_flex().w_full().cursor_pointer().gap_2().text_size(px(13.)).child(provider_icon(self.id.0, cx)).child(name)
    }

    fn value(&self) -> &Self::Value {
        &self.id
    }

    fn matches(&self, query: &str) -> bool {
        self.names.contains(&tidy(query.trim()))
    }
}

/// The chosen model, on the button that opens the list.
#[derive(IntoElement)]
struct Title(Provider, SharedString);

impl RenderOnce for Title {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        h_flex().gap_1p5().child(provider_icon(self.0, cx)).child(div().min_w_0().truncate().child(self.1))
    }
}

pub type Models = SearchableVec<SearchableGroup<Model>>;
type Groups = Vec<(SharedString, Vec<Model>)>;

pub struct ModelPicker {
    pub list: Entity<SelectState<Models>>,
    /// What's in the list.
    groups: Groups,
}

impl ModelPicker {
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        let list = cx.new(|cx| SelectState::new(Models::new(vec![]), None, window, cx).searchable(true));
        Self { list, groups: vec![] }
    }

    /// The models used last, then all of them by CLI.
    pub fn groups(s: &State, all: &[Choice]) -> Groups {
        let row = |c: &Choice| Model {
            id: (c.provider, c.model.clone()),
            name: c.name.clone().into(),
            names: [&c.name, &c.handle, &c.model, c.alias.as_ref().unwrap_or(&c.name)].map(|n| tidy(n)).join(" "),
        };
        let mut recent: Vec<Model> = vec![];
        for t in &s.threads {
            let used = all.iter().find(|c| c.is(t.thread.provider, &t.thread.model)).map(row);
            if let Some(used) = used.filter(|m| recent.len() < 4 && !recent.contains(m)) {
                recent.push(used);
            }
        }
        let mut groups = vec![(SharedString::from("Recent"), recent)];
        for c in all {
            let cli = SharedString::from(c.provider.name());
            match groups.last_mut().filter(|g| g.0 == cli) {
                Some(g) => g.1.push(row(c)),
                None => groups.push((cli, vec![row(c)])),
            }
        }
        groups.retain(|g| !g.1.is_empty());
        groups
    }

    pub fn set(&mut self, groups: Groups, chosen: &(Provider, String), window: &mut Window, cx: &mut App) {
        let new = groups != self.groups;
        if new {
            self.groups = groups.clone();
        }
        self.list.update(cx, |p, cx| {
            if new {
                let groups = groups.into_iter().map(|(name, rows)| SearchableGroup::new(name).items(rows));
                p.set_items(Models::new(groups.collect::<Vec<_>>()), window, cx);
            }
            if new || p.selected_value() != Some(chosen) {
                p.set_selected_value(chosen, window, cx);
            }
        });
    }

    /// `name` shows while the chosen model isn't in the list.
    pub fn draw(&self, name: String, disabled: bool) -> Select<Models> {
        Select::new(&self.list)
            .small()
            .appearance(false)
            .placeholder(name)
            .accessibility_label("Model")
            .search_placeholder("Search models…")
            .menu_width(px(288.))
            .disabled(disabled || self.groups.is_empty())
            .when(!disabled && !self.groups.is_empty(), |s| s.cursor_pointer())
    }
}

/// A button with a menu of the machines. The ones that are offline can't be picked.
pub fn machine_picker(
    s: &State,
    chosen: Option<i64>,
    pick: impl Fn(i64, &mut App) + 'static,
) -> impl IntoElement {
    let pick = Rc::new(pick);
    let now = chosen.and_then(|id| s.machine(id)).map(|m| &m.machine);
    let name = SharedString::from(now.map_or("This machine".into(), |m| m.name.clone()));
    let machines: Vec<_> = s.prefs.machines.iter().map(|m| (m.machine.clone(), m.online, m.active_agents)).collect();
    button("machine-picker")
        .ghost()
        .small()
        .icon(machine_icon(now.map_or("", |m| &m.icon)))
        .max_w(px(156.))
        .child(div().min_w_0().truncate().child(name.clone()))
        .dropdown_caret(true)
        .accessibility_label(format!("Machine: {name}"))
        .dropdown_menu(move |menu, _, _| {
            let rows = machines.iter().cloned().map(|(m, online, active)| {
                let note = SharedString::from(if online { format!("{active} active") } else { "Offline".into() });
                let name = SharedString::from(m.name.clone());
                let (pick, id) = (pick.clone(), m.id);
                let label = format!("{name}, {note}");
                let row = PopupMenuItem::element(move |_, cx| {
                    let note = div().text_size(px(11.)).text_color(Palette::of(cx).faint).child(note.clone());
                    h_flex()
                        .flex_1()
                        .gap_2()
                        // The hand is for the whole row, with the space around this and the check mark.
                        .ml(px(-32.))
                        .pl(px(32.))
                        .mr(px(-8.))
                        .pr(px(8.))
                        .min_h(px(26.))
                        .when(online, |d| d.cursor_pointer())
                        .when(!online, |d| d.text_color(cx.theme().muted_foreground))
                        .child(online_dot(online, cx))
                        .child(machine_icon(&m.icon))
                        .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                        .child(note)
                });
                let row = row.accessibility_label(label).disabled(!online).checked(Some(id) == chosen);
                row.on_click(move |_, _, cx| pick(id, cx))
            });
            rows.fold(menu.min_w(px(220.)), |menu, row| menu.item(row))
        })
}
