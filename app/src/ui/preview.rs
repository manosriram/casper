//! Live Preview: a dev server's page next to the thread, from this machine or through SSH.
use super::{button, icon_button, off};
use crate::state::{Change, State};
use casper_core::preview::PreviewTarget;
use casper_core::store::Item;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Icon, Placement, Sizable, h_flex, v_flex};
use gpui_kit::{prelude::*, *};
use gpui_webview::WebView;
use std::cell::Cell;
use std::rc::Rc;

/// A port, and the path after it.
type Address = (u16, String);

pub struct Preview {
    state: Entity<State>,
    pub open: bool,
    /// The machine of the open thread.
    machine: Option<i64>,
    /// The dev server that the thread mentioned last.
    found: Option<Address>,
    address: Entity<InputState>,
    target: Option<PreviewTarget>,
    page: Option<Page>,
    /// Has the keyboard when Tab gets to the page, which only has it itself after Enter.
    frame: FocusHandle,
    ports: Vec<u16>,
    error: Option<SharedString>,
    /// Replacing these drops what the last one would have done.
    connecting: Option<Task<()>>,
    scanning: Option<Task<()>>,
}

const LOCAL_HOSTS: [&str; 5] = ["localhost", "127.0.0.1", "0.0.0.0", "[::1]", "[::]"];

/// The first dev server's address in `text`.
fn dev_url(text: &str) -> Option<Address> {
    text.match_indices("://").find_map(|(at, _)| {
        let prefix = &text.as_bytes()[..at];
        if !prefix.last_chunk::<4>().is_some_and(|s| s.eq_ignore_ascii_case(b"http"))
            && !prefix.last_chunk::<5>().is_some_and(|s| s.eq_ignore_ascii_case(b"https"))
        {
            return None;
        }
        let rest = &text[at + 3..];
        let host = LOCAL_HOSTS.iter().find(|h| rest.get(..h.len()).is_some_and(|r| r.eq_ignore_ascii_case(h)))?;
        let rest = rest[host.len()..].strip_prefix(':')?;
        let digits = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
        let port = rest[..digits].parse().ok().filter(|p| *p >= 1000)?;
        let path = Some(&rest[digits..]).filter(|p| p.starts_with('/')).unwrap_or_default();
        let ends = |c: char| c.is_whitespace() || c.is_control() || "\"'`)]<>*".contains(c);
        let path = path[..path.find(ends).unwrap_or(path.len())].trim_end_matches(['.', ',', ';', ':', '!', '?']);
        Some((port, path.into()))
    })
}

fn said(i: &Item) -> Option<Address> {
    let field = match i.kind.as_str() {
        _ if i.open => return None, // half a port could be there
        "text" => "text",
        "tool" => "output",
        _ => return None,
    };
    i.body[field].as_str().and_then(dev_url)
}

/// What's typed: `5173`, `:5173/login`, `localhost:5173`, or a URL. `names` are the machine's own.
fn address(typed: &str, names: &[&str]) -> Result<Address, String> {
    let lower = typed.to_ascii_lowercase();
    let scheme = ["http://", "https://"].into_iter().find(|s| lower.starts_with(s));
    let typed = &typed[scheme.map_or(0, str::len)..];
    let (host, path) = typed.split_at(typed.find(['/', '?', '#']).unwrap_or(typed.len()));
    let path = if path.is_empty() || path.starts_with('/') { path.into() } else { format!("/{path}") };
    let bad = || "Enter a port, like 5173, or a URL.".to_string();
    let (host, port) = match host.rsplit_once(':').filter(|(h, _)| !h.contains(':') || h.ends_with(']')) {
        Some((host, port)) => (host, port),
        None if host.bytes().all(|b| b.is_ascii_digit()) => ("", host),
        None => (host, if scheme == Some("https://") { "443" } else { "80" }),
    };
    let port = port.parse().ok().filter(|p| *p > 0).ok_or_else(bad)?;
    let host = host.trim_start_matches('@');
    if host.is_empty() || LOCAL_HOSTS.iter().chain(names).any(|n| n.eq_ignore_ascii_case(host)) {
        return Ok((port, path));
    }
    Err(format!("The preview only shows servers on this thread's machine, not on {host}."))
}

impl Preview {
    pub fn new(state: Entity<State>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let address = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(&address, window, |this, _, e: &InputEvent, window, cx| {
            if matches!(e, InputEvent::PressEnter { .. }) {
                this.go(window, cx);
            }
        })
        .detach();
        cx.subscribe_in(&state, window, |this, _, change, window, cx| this.changed(change, window, cx)).detach();
        let (frame, ports) = (cx.focus_handle(), vec![]);
        let (machine, found, target, page, error) = (None, None, None, None, None);
        let (connecting, scanning) = (None, None);
        Self {
            state, open: false, machine, found, address, target, page, frame, ports, error, connecting, scanning,
        }
    }

    fn changed(&mut self, change: &Change, window: &mut Window, cx: &mut Context<Self>) {
        let s = self.state.read(cx);
        let machine = s.thread().map(|t| t.thread.machine_id);
        let (item, auto) = match change {
            Change::All => {
                self.found = s.items.iter().rev().find_map(said);
                if machine.is_some() && machine != self.machine {
                    self.machine = machine;
                    self.clear(window, cx);
                }
                // What an old thread says isn't news, so this doesn't open anything.
                if self.open && machine.is_some() {
                    self.look(window, cx);
                }
                return;
            }
            Change::New => (s.items.last(), s.prefs.auto_preview),
            Change::Item(i) => (s.items.get(*i), s.prefs.auto_preview),
        };
        let Some(found) = item.and_then(said).filter(|f| self.found.as_ref() != Some(f)) else { return };
        let first = self.found.replace(found).is_none();
        if self.open {
            self.look(window, cx);
        } else if first && auto {
            self.toggle(window, cx);
        }
    }

    /// What the thread's machine is called.
    fn name(&self, cx: &App) -> String {
        let machine = self.machine.and_then(|id| self.state.read(cx).machine(id));
        machine.map_or("localhost".into(), |m| m.machine.name.clone())
    }

    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        (self.target, self.page, self.error) = (None, None, None);
        (self.connecting, self.scanning, self.ports) = (None, None, vec![]);
        let hint = format!("{}:5173", self.name(cx));
        self.address.update(cx, |a, cx| {
            a.set_placeholder(hint, window, cx);
            a.set_value("", window, cx);
        });
        cx.notify();
    }

    pub fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = !self.open;
        self.clear(window, cx);
        if self.open {
            self.look(window, cx);
        }
    }

    /// Whether the thread mentioned a dev server.
    pub fn found(&self) -> bool {
        self.found.is_some()
    }

    /// Opens it if it's closed, and puts the keyboard in the address. It's also the way out of the page.
    pub fn edit_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            self.toggle(window, cx);
        }
        self.address.update(cx, |a, cx| {
            a.focus(window, cx);
            a.select_all(window, cx);
        });
    }

    /// The page is drawn above everything else in the window, so it has to go when something else is there.
    pub fn show_page(&self, on: bool, cx: &mut App) {
        if let Some(page) = self.page.as_ref().filter(|p| p.view.read(cx).visible() != on) {
            page.view.update(cx, |v, _| if on { v.show() } else { v.hide() });
        }
    }

    /// Goes to the server the thread mentioned, or looks for others.
    fn look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.found.clone() {
            Some(found) if self.target.as_ref().is_none_or(|t| t.port != found.0) => self.connect(found, window, cx),
            None if self.target.is_none() => self.scan(window, cx),
            _ => {}
        }
    }

    fn go(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.address.read(cx).value().trim().to_string();
        if typed.is_empty() {
            return;
        }
        let machine = self.machine.and_then(|id| self.state.read(cx).machine(id)).map(|m| &m.machine);
        let names = machine.map(|m| [m.name.as_str(), m.host.as_str()]);
        match address(&typed, names.as_ref().map_or(&[][..], |n| n.as_slice())) {
            Ok(address) => self.connect(address, window, cx),
            Err(e) => {
                self.connecting = None;
                self.error = Some(e.into());
                cx.notify();
            }
        }
    }

    fn connect(&mut self, address: Address, window: &mut Window, cx: &mut Context<Self>) {
        let Some(machine) = self.machine else { return };
        // It stays there if this fails, so Reload can try it again.
        let shown = format!("{}:{}{}", self.name(cx), address.0, address.1);
        self.address.update(cx, |a, cx| a.set_value(shown, window, cx));
        self.scanning = None;
        let opened = self.state.read(cx).preview(machine, address);
        self.error = None;
        self.connecting = Some(cx.spawn_in(window, async move |this, cx| {
            let opened = opened.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.connecting = None;
                if let Err(e) = opened.and_then(|t| this.load(t, window, cx)) {
                    this.error = Some(e.into());
                    if this.page.is_none() {
                        this.scan(window, cx);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn load(&mut self, target: PreviewTarget, window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        self.address.update(cx, |a, cx| a.set_value(target.display.clone(), window, cx));
        match &self.page {
            Some(page) => page.view.update(cx, |v, _| v.load_url(&target.url)),
            // There's no real window in tests.
            None if cfg!(test) => {}
            None => self.page = Some(Page::new(&target.url, window, cx)?),
        }
        self.target = Some(target);
        Ok(())
    }

    fn scan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(machine) = self.machine else { return };
        if self.scanning.is_some() || self.connecting.is_some() {
            return;
        }
        let ports = self.state.read(cx).ports(machine);
        self.scanning = Some(cx.spawn_in(window, async move |this, cx| {
            let ports = ports.await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                (this.scanning, this.ports) = (None, ports);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match (&self.page, &self.target) {
            (Some(page), Some(_)) if self.error.is_none() => drop(page.view.read(cx).raw().reload()),
            _ if !self.address.read(cx).value().trim().is_empty() => self.go(window, cx),
            _ => self.scan(window, cx),
        }
    }

    /// What's there until a page is.
    fn empty(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let about = match (self.connecting.is_some(), self.scanning.is_some(), self.ports.is_empty()) {
            (true, ..) => "Connecting…",
            (_, true, _) => "Looking for dev servers…",
            (.., true) => "No dev servers found. Type a port above, like 5173.",
            _ => "Type a port above, like 5173, or pick one that's in use.",
        };
        let ports = self.ports.iter().map(|&port| {
            let open = button(("port", port as usize)).outline().small().label(format!(":{port}"));
            open.accessibility_label(format!("Open port {port}"))
                .on_click(cx.listener(move |this, _, window, cx| this.connect((port, String::new()), window, cx)))
        });
        let again = button("scan").ghost().small().label("Look for dev servers");
        let again = off(again, self.scanning.is_some() || self.connecting.is_some());
        let status = div().id("preview-status").test_support().role(Role::Status).aria_label(about);
        let content = v_flex()
            .min_h_full()
            .w_full()
            .items_center()
            .justify_center()
            .gap_3()
            .p_6()
            .text_center()
            .child(Icon::new(IconName::Globe).size_6().text_color(muted))
            .child(div().text_size(px(14.)).child("No preview open"))
            .child(status.text_size(px(12.)).text_color(muted).child(about))
            .child(h_flex().flex_wrap().justify_center().gap_1p5().children(ports))
            .child(again.on_click(cx.listener(|this, _, window, cx| this.scan(window, cx))));
        div().id("preview-scroll").size_full().overflow_y_scroll().child(content)
    }
}

impl Render for Preview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let on = self.target.is_some();
        let dot = div().id("connected").test_support().role(Role::Image);
        let dot = dot.aria_label(if on { "Connected" } else { "Not connected" });
        let url = self.target.as_ref().map(|t| t.url.clone());
        let busy = self.connecting.is_some() || (self.scanning.is_some() && self.address.read(cx).value().trim().is_empty());
        // Below these, a tooltip would be behind the page.
        let tool = |id, icon, label| icon_button(id, icon, label, cx).tooltip(label).tooltip_placement(Placement::Left);
        let reload = tool("reload", IconName::RefreshCw, "Reload").loading(busy);
        let browser = tool("browser", IconName::ExternalLink, "Open in browser");
        let (reload, browser) = (off(reload, busy), off(browser, url.is_none()));
        let bar = h_flex()
            .h(px(44.))
            .flex_shrink_0()
            .gap_1()
            .pl_3()
            .pr_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(dot.child(super::online_dot(on, cx)))
            .child(div().flex_1().min_w_0().px_1().child(
                Input::new(&self.address).small().aria_label("Live Preview address").text_size(px(12.)),
            ))
            .child(reload.on_click(cx.listener(|this, _, window, cx| this.reload(window, cx))))
            .child(browser.on_click(move |_, _, cx| url.iter().for_each(|url| cx.open_url(url))))
            .child(
                tool("close-preview", IconName::Close, "Close preview")
                    .on_click(cx.listener(|this, _, window, cx| this.toggle(window, cx))),
            );
        let error = self.error.clone().map(|e| {
            let alert = div().id("preview-error").test_support().role(Role::Alert).aria_label(e.clone());
            alert.px_3().py_2().text_size(px(12.)).text_color(cx.theme().danger).child(e)
        });
        let body = match self.page.as_ref().filter(|_| on) {
            Some(page) => {
                page.wanted.set(page.view.focus_handle(cx).is_focused(window));
                div()
                    .id("preview-page")
                    .role(Role::Group)
                    .aria_label("Page. Press Enter to use it.")
                    .track_focus(&self.frame.clone().tab_index(0).tab_stop(true))
                    .size_full()
                    .border_2()
                    .border_color(transparent_black())
                    .focus_visible(|s| s.border_color(cx.theme().ring))
                    .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                        if e.keystroke.key == "enter" && this.frame.is_focused(window) {
                            this.page.iter().for_each(|p| p.enter(window, cx));
                            cx.stop_propagation();
                        }
                    }))
                    .child(page.view.clone())
                    .into_any_element()
            }
            None => self.empty(cx).into_any_element(),
        };
        let pane = v_flex().id("preview").test_support().role(Role::Complementary).aria_label("Live Preview");
        pane.size_full().child(bar).children(error).child(div().flex_1().min_h_0().child(body))
    }
}

/// The page itself. It gets no way to call into casper.
struct Page {
    view: Entity<WebView>,
    /// Whether the user went there, by a click or with Enter.
    wanted: Rc<Cell<bool>>,
    #[cfg(target_os = "macos")]
    _guard: Option<KeyboardGuard>,
}

impl Page {
    fn new(url: &str, window: &mut Window, cx: &mut App) -> Result<Self, String> {
        let page = wry::WebViewBuilder::new().with_url(url).with_focused(false);
        let view = WebView::build(page, window, cx).map_err(|e| format!("The preview couldn't start: {e}"))?;
        let wanted = Rc::new(Cell::new(false));
        Ok(Self {
            #[cfg(target_os = "macos")]
            _guard: KeyboardGuard::new(view.handle(), wanted.clone()),
            view: cx.new(|_| view),
            wanted,
        })
    }

    fn enter(&self, window: &mut Window, cx: &mut App) {
        self.view.focus_handle(cx).focus(window, cx);
        self.wanted.set(true);
        let _ = self.view.read(cx).focus();
    }
}

/// A page can take the keyboard by script at any time. Before each key press, this takes it back unless the user went
/// there. Dropping it stops that.
#[cfg(target_os = "macos")]
struct KeyboardGuard(objc2::rc::Retained<objc2::runtime::AnyObject>);

#[cfg(target_os = "macos")]
impl KeyboardGuard {
    fn new(page: gpui_webview::WebViewHandle, wanted: Rc<Cell<bool>>) -> Option<Self> {
        use objc2_app_kit::{NSEvent, NSEventMask, NSView};
        use wry::WebViewExtMacOS as _;
        let before = block2::RcBlock::new(move |e: std::ptr::NonNull<NSEvent>| -> *mut NSEvent {
            let view = page.raw().webview();
            let holder = view.window().and_then(|w| w.firstResponder());
            let has = holder.is_some_and(|r| r.downcast_ref::<NSView>().is_some_and(|v| v.isDescendantOf(&view)));
            if has && !wanted.get() {
                let _ = page.raw().focus_parent();
            }
            e.as_ptr()
        });
        // SAFETY: the handler returns the event it was given.
        unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &before) }.map(Self)
    }
}

#[cfg(target_os = "macos")]
impl Drop for KeyboardGuard {
    fn drop(&mut self) {
        // SAFETY: it's the monitor that was added above.
        unsafe { objc2_app_kit::NSEvent::removeMonitor(&self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::{address, dev_url};

    #[test]
    fn dev_servers_are_found() {
        let is = |text: &str, port, path: &str| assert_eq!(dev_url(text), Some((port, path.into())), "{text}");
        is(&format!("{}éHtTp://localhost:5000", "abc://".repeat(10000)), 5000, "");
        is("  ➜  Local:   http://localhost:5173/", 5173, "/");
        is("See **HTTP://127.0.0.1:3000**.", 3000, "");
        is("(http://0.0.0.0:8000/a?b=1#c)", 8000, "/a?b=1#c");
        is("Open http://localhost:4321/docs.", 4321, "/docs");
        is("Docs: https://a.b:4000 and https://[::1]:8443/x", 8443, "/x");
        for text in ["http://localhost", "http://localhost:80", "http://a.b:5173", "ftp://localhost:5173", "é://", ""] {
            assert_eq!(dev_url(text), None, "{text}");
        }
    }

    #[test]
    fn addresses_are_read() {
        let is = |typed: &str, port, path: &str| assert_eq!(address(typed, &["pi"]), Ok((port, path.into())), "{typed}");
        is("5173", 5173, "");
        is(":5173/login", 5173, "/login");
        is("localhost:5173?a=1", 5173, "/?a=1");
        is("http://127.0.0.1:3000/foo#x", 3000, "/foo#x");
        is("PI:5173/a:b", 5173, "/a:b");
        is("@pi:5173", 5173, "");
        is("[::1]:5173", 5173, "");
        is("https://localhost/x", 443, "/x");
        for typed in ["0", "99999", "localhost:x", "example.com", "http://a.b:5173", ":", "é"] {
            assert!(address(typed, &["pi"]).is_err(), "{typed}");
        }
    }
}
