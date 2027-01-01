//! The dialog that adds a machine or changes one.
use super::{button, machine_icon, off};
use crate::state::State;
use crate::theme::Palette;
use casper_core::store::Machine;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::{prelude::*, *};
use std::cell::Cell;

const ICONS: [(&str, &str); 5] = [
    ("mac-mini", "Mac mini"),
    ("macbook", "MacBook"),
    ("server", "Linux server"),
    ("android", "Android"),
    ("node", "Other"),
];

pub struct MachineForm {
    state: Entity<State>,
    /// The machine as it was. A new one has the ID 0.
    was: Machine,
    name: Entity<InputState>,
    host: Entity<InputState>,
    user: Entity<InputState>,
    port: Entity<InputState>,
    icon: String,
    saving: bool,
    error: Option<SharedString>,
}

/// The port that's typed, or none for SSH's own.
fn port(typed: &str) -> Result<Option<u16>, &'static str> {
    match typed.trim() {
        "" => Ok(None),
        typed => match typed.parse() {
            Ok(port) if port > 0 => Ok(Some(port)),
            _ => Err("Port must be between 1 and 65535."),
        },
    }
}

impl MachineForm {
    /// Without a machine, it's for a new one.
    pub fn open(state: Entity<State>, machine: Option<&Machine>, window: &mut Window, cx: &mut App) {
        let was = machine.cloned().unwrap_or(Machine {
            id: 0,
            name: String::new(),
            host: String::new(),
            user: String::new(),
            port: None,
            icon: String::new(),
            is_local: false,
            last_seen: None,
        });
        let title = if was.id == 0 { "Add machine" } else { "Edit machine" };
        let form = cx.new(|cx| Self::new(state, was, window, cx));
        let first = Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            if first.replace(false) {
                form.read(cx).name.clone().update(cx, |i, cx| i.focus(window, cx));
            }
            // Enter saves, and the dialog closes when that worked.
            let save = form.clone();
            let ok = move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                save.update(cx, |f, cx| f.save(window, cx));
                false
            };
            dialog.title(title).close_button(false).w(px(384.)).on_ok(ok).child(form.clone())
        });
    }

    fn new(state: Entity<State>, was: Machine, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut field = |hint: &'static str, value: String| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(hint).default_value(value));
            cx.subscribe_in(&input, window, |this, _, e: &InputEvent, window, cx| {
                if matches!(e, InputEvent::PressEnter { .. }) {
                    this.save(window, cx);
                }
            })
            .detach();
            input
        };
        Self {
            name: field("linux-dev", was.name.clone()),
            host: field("linux-dev.tail1234.ts.net or 100.x.y.z", was.host.clone()),
            user: field("dev", was.user.clone()),
            port: field("22", was.port.map_or(String::new(), |p| p.to_string())),
            icon: was.icon.clone(),
            state,
            was,
            saving: false,
            error: None,
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let typed = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
        let port = match port(&typed(&self.port)) {
            Ok(port) => port,
            Err(e) => {
                self.error = Some(e.into());
                return cx.notify();
            }
        };
        let (name, host, user) = (typed(&self.name), typed(&self.host), typed(&self.user));
        // `linux-dev.tail1234.ts.net` as `linux-dev`, but an address has no name in it.
        let short = if host.parse::<std::net::IpAddr>().is_ok() { "" } else { host.split('.').next().unwrap_or("") };
        let name = [name.as_str(), short, "machine"].into_iter().find(|n| !n.is_empty()).unwrap_or_default().into();
        let machine = Machine { name, host, user, port, icon: self.icon.clone(), ..self.was.clone() };
        let Some(dialog) = window.active_dialog(cx) else { return };
        (self.saving, self.error) = (true, None);
        let saved = self.state.update(cx, |s, cx| s.save_machine(machine, cx));
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let saved = saved.await;
            this.update_in(cx, |this, window, cx| {
                this.saving = false;
                match saved {
                    Ok(()) => window.close_dialog_by_id(dialog, cx),
                    Err(e) => this.error = Some(e.into()),
                }
                cx.notify();
            })
        })
        .detach();
    }
}

impl Render for MachineForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let field = |id: &'static str, label: &'static str, input: &Entity<InputState>| {
            let input = Input::new(input).small().aria_label(label);
            let field = v_flex().id(id).test_support().min_w_0().gap_1().child(div().text_color(muted).child(label));
            field.child(input)
        };
        let (new, local) = (self.was.id == 0, self.was.is_local);
        let host = (!local).then(|| field("host", "Tailscale host or IP", &self.host));
        let login = (!local).then(|| {
            let port = field("port", "Port", &self.port).w(px(92.)).flex_shrink_0();
            h_flex().gap_2().child(field("user", "SSH user", &self.user).flex_1()).child(port)
        });
        let icons = ICONS.map(|(id, label)| {
            let on = self.icon == id;
            let ring = BoxShadow::new(px(0.), px(0.), cx.theme().ring).spread_radius(px(2.)).inset();
            v_flex()
                .id(id)
                .role(Role::RadioButton)
                .aria_selected(on)
                .aria_label(label)
                .test_support()
                .tab_index(0)
                .focus_visible(|s| s.shadow(vec![ring]))
                .flex_1()
                .items_center()
                .gap_1()
                .py_2()
                .rounded(cx.theme().radius)
                .border_1()
                .border_color(if on { Palette::of(cx).faint } else { transparent_black() })
                .when(on, |d| d.bg(Palette::of(cx).active).text_color(cx.theme().foreground))
                .cursor_pointer()
                .hover(|s| s.bg(if on { Palette::of(cx).active } else { cx.theme().accent }))
                .text_size(px(11.))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.icon = id.into();
                    cx.notify();
                }))
                .child(machine_icon(id).size(px(20.)))
                .child(label)
        });
        let icons = h_flex().id("icons").role(Role::RadioGroup).aria_label("Icon").gap_1().children(icons);
        let hint = new.then(|| {
            let hint = "Leave unselected and casper picks one when it connects.";
            div().text_size(px(11.)).text_color(Palette::of(cx).faint).child(hint)
        });
        let setup = new.then(|| {
            div().text_size(px(12.)).child(
                "casper checks which agents it has. Its row then offers to install or sign in to the ones that need it.",
            )
        });
        let error = self.error.clone().map(|e| {
            let alert = div().id("form-error").test_support().role(Role::Alert).aria_label(e.clone());
            alert.text_color(cx.theme().danger).child(e)
        });
        let cancel = button("cancel").ghost().small().label("Cancel");
        let save = button("save-machine").primary().small().label(if new { "Connect" } else { "Save" });
        let save = off(save, self.saving).loading(self.saving);
        let save = save.on_click(cx.listener(|this, _, window, cx| this.save(window, cx)));
        let buttons = h_flex().justify_end().gap_2().pt_1();
        v_flex()
            .gap_4()
            .text_size(px(12.))
            .text_color(muted)
            .child(field("name", "Name", &self.name))
            .children(host)
            .children(login)
            .child(v_flex().gap_1().child("Icon").child(icons).children(hint))
            .children(setup)
            .children(error)
            .child(buttons.child(cancel.on_click(|_, window, cx| window.close_dialog(cx))).child(save))
    }
}

#[cfg(test)]
mod tests {
    use super::port;

    #[test]
    fn ports_are_checked() {
        assert_eq!((port(" "), port("22 ")), (Ok(None), Ok(Some(22))));
        assert!(["0", "65536", "-1", "ssh"].into_iter().all(|p| port(p).is_err()));
    }
}
