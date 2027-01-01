//! Where a new thread works: a path to type, with the folders it could go on to, here or over SSH.
use super::button;
use crate::state::{State, short};
use crate::theme::Palette;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants;
use gpui_kit::component::input::{Escape, IndentInline, Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::{prelude::*, *};
use std::time::Duration;

/// Tells that it's done, whether or not a folder was picked.
pub struct FolderPicker {
    state: Entity<State>,
    input: Entity<InputState>,
    /// What the typed path could go on to.
    inside: Vec<String>,
    /// The question that's still open. A newer one replaces it.
    asked: Option<Task<()>>,
    active: usize,
    problem: Option<SharedString>,
    /// Looks whether the picked folder is there. Typing drops it.
    checking: Option<Task<()>>,
    /// Whether the message goes out once the folder turned out to be there.
    pub send: bool,
    scroll: ScrollHandle,
}

impl EventEmitter<DismissEvent> for FolderPicker {}

/// A row, and what to say about it.
type Folder = (String, &'static str);
const OWN: &str = "Use this path";

/// Without the slash at its end, unless that's all there is.
fn plain(path: &str) -> &str {
    let path = path.trim();
    match path.trim_end_matches('/') {
        "" if !path.is_empty() => "/",
        plain => plain,
    }
}

/// What's typed, then folders used before, then the ones it could go on to.
fn rows(typed: &str, used: &[&String], inside: &[String]) -> Vec<Folder> {
    let own = plain(typed);
    let q = own.to_lowercase();
    let same = |f: &str| f == own || (own.starts_with('~') && short(f) == own);
    let fits = |f: &&&String| f.to_lowercase().contains(&q) || short(f).to_lowercase().contains(&q);
    let used: Vec<_> = used.iter().filter(fits).take(6).collect();
    let whole = own.starts_with(['/', '~']) && !used.iter().any(|f| same(f));
    let more = inside.iter().filter(|f| !same(f) && !used.iter().any(|u| **u == *f));
    let rows = whole.then(|| (own.to_string(), OWN)).into_iter();
    rows.chain(used.iter().map(|f| (f.to_string(), "Recent"))).chain(more.map(|f| (f.clone(), ""))).collect()
}

impl FolderPicker {
    pub fn new(state: Entity<State>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Type or paste a path"));
        input.update(cx, |i, cx| i.focus(window, cx));
        cx.subscribe(&input, |this, _, e: &InputEvent, cx| match e {
            InputEvent::Change => this.look(cx),
            InputEvent::PressEnter { .. } => match this.rows(cx).get(this.active) {
                Some(row) => this.pick(row.0.clone(), cx),
                None => {
                    this.problem = Some("Start the path with / or ~".into());
                    cx.notify();
                }
            },
            _ => {}
        })
        .detach();
        let scroll = ScrollHandle::new();
        let (inside, asked, checking, problem) = (vec![], None, None, None);
        let mut this = Self { state, input, inside, asked, active: 0, problem, checking, send: false, scroll };
        this.look(cx);
        this
    }

    fn rows(&self, cx: &App) -> Vec<Folder> {
        rows(&self.input.read(cx).value(), &self.state.read(cx).folders(), &self.inside)
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        (self.active, self.problem, self.checking, self.send) = (0, None, None, false);
        self.inside.clear();
        self.scroll.scroll_to_item(0);
        let path = self.input.read(cx).value().to_string();
        self.asked = Some(cx.spawn(async move |this, cx| {
            // Each question can be an SSH command, so one for every key would be too many.
            cx.background_executor().timer(Duration::from_millis(120)).await;
            let Ok(found) = this.read_with(cx, |this, cx| this.state.read(cx).complete(path)) else { return };
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                this.asked = None;
                match found {
                    Ok(found) => this.inside = found,
                    Err(e) => this.problem = Some(e.into()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Takes a folder, unless it isn't there.
    fn pick(&mut self, path: String, cx: &mut Context<Self>) {
        self.asked = None;
        self.problem = None;
        let found = self.state.read(cx).find_folder(path);
        self.checking = Some(cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                this.checking = None;
                match found {
                    Ok(path) => {
                        this.state.update(cx, |s, cx| {
                            s.folder = Some(path);
                            cx.notify();
                        });
                        cx.emit(DismissEvent);
                    }
                    Err(e) => {
                        (this.problem, this.send) = (Some(e.into()), false);
                        cx.notify();
                    }
                }
            });
        }));
        cx.notify();
    }

    /// Takes the path if one is being typed, so that Send doesn't ignore it. Returns whether there was one.
    pub fn take(&mut self, cx: &mut Context<Self>) -> bool {
        let typed = self.input.read(cx).value().trim().starts_with(['/', '~']);
        let Some(row) = self.rows(cx).into_iter().nth(self.active).filter(|_| typed) else { return false };
        self.send = true;
        self.pick(row.0, cx);
        true
    }

    /// Goes on inside a folder.
    fn step(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let inside = format!("{}/", self.shown(path, cx).trim_end_matches('/'));
        self.input.update(cx, |i, cx| {
            i.set_value(inside, window, cx);
            i.focus(window, cx);
        });
        self.look(cx);
    }

    /// The way the user writes it.
    fn shown(&self, path: &str, cx: &App) -> String {
        if self.input.read(cx).value().trim().starts_with('~') { short(path) } else { path.into() }
    }

    fn walk(&mut self, back: bool, cx: &mut Context<Self>) {
        let n = self.rows(cx).len();
        if n > 0 {
            self.active = (self.active + if back { n - 1 } else { 1 }) % n;
            self.scroll.scroll_to_item(self.active);
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.rows(cx);
        let Some(at) = rows.get(self.active) else { return };
        let next = rows.iter().find(|r| at.1 == OWN && r.1.is_empty()).unwrap_or(at);
        self.step(&next.0, window, cx);
        cx.stop_propagation();
    }

    /// The system's dialog, which only knows this machine.
    fn browse(&mut self, cx: &mut Context<Self>) {
        let options = PathPromptOptions { files: false, directories: true, multiple: false, prompt: None };
        let chosen = cx.prompt_for_paths(options);
        cx.spawn(async move |this, cx| {
            let Ok(chosen) = chosen.await else { return };
            let _ = this.update(cx, |this, cx| match chosen.map(|p| p.and_then(|p| p.into_iter().next())) {
                Ok(Some(path)) => this.pick(path.to_string_lossy().into_owned(), cx),
                Ok(None) => {}
                Err(e) => {
                    this.problem = Some(e.to_string().into());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn row(&self, n: usize, (path, note): &Folder, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (shown, path) = (SharedString::from(self.shown(path, cx)), path.clone());
        let folder = Icon::new(IconName::Folder).size(px(14.)).flex_shrink_0();
        let mono = div().flex_1().min_w_0().truncate().font_family(cx.theme().mono_font_family.clone());
        let end = if note.is_empty() {
            let inside = path.clone();
            let open = button("inside").ghost().xsmall().icon(IconName::ChevronRight).tab_stop(false);
            let open = open.accessibility_label("Open folder").tooltip("Browse inside (Tab)");
            open.on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.step(&inside, window, cx);
            }))
            .into_any_element()
        } else {
            let muted = cx.theme().muted_foreground;
            div().flex_shrink_0().text_size(px(12.)).text_color(muted).child(*note).into_any_element()
        };
        h_flex()
            .id(("folder", n))
            .role(Role::ListBoxOption)
            .aria_selected(n == self.active)
            .aria_label(shown.clone())
            .test_support()
            .cursor_pointer()
            .h(px(28.))
            .flex_shrink_0()
            .gap_2()
            .px_3()
            .rounded(cx.theme().radius)
            .when(n == self.active, |d| d.bg(Palette::of(cx).active))
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if this.active != n {
                    this.active = n;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, _, cx| this.pick(path.clone(), cx)))
            .child(folder)
            .child(mono.text_size(px(12.)).child(shown))
            .child(end)
    }
}

impl Render for FolderPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.state.read(cx);
        let local = s.here().and_then(|id| s.machine(id)).is_none_or(|m| m.machine.is_local);
        let rows = self.rows(cx);
        let path = Input::new(&self.input).small().aria_label("Folder path");
        let browse = local.then(|| {
            let browse = button("browse").outline().small().label("Browse…");
            browse.on_click(cx.listener(|this, _, _, cx| this.browse(cx)))
        });
        let problem = self.problem.clone().map(|e| {
            let alert = div().id("folder-problem").test_support().role(Role::Alert).aria_label(e.clone()).px_3();
            alert.text_size(px(12.)).text_color(cx.theme().danger).child(e)
        });
        let loading = match (&self.checking, &self.asked) {
            (Some(_), _) => Some("Checking the folder…"),
            (_, Some(_)) if rows.is_empty() => Some("Loading folders…"),
            _ => None,
        };
        let loading = loading.map(|text| {
            div().px_3().text_size(px(12.)).text_color(cx.theme().muted_foreground).child(text)
        });
        // Leave room for the logo, composer and path field on short windows.
        let visible = ((window.viewport_size().height.as_f32() - 340.) / 28.).floor().clamp(3., 8.);
        let list = v_flex().id("folders").role(Role::ListBox).aria_label("Folders").max_h(px(visible * 28.));
        let list = list.overflow_y_scroll().track_scroll(&self.scroll);
        v_flex()
            .id("folder-picker")
            .test_support()
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.walk(false, cx)))
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.walk(true, cx)))
            .capture_action(cx.listener(|this, _: &IndentInline, window, cx| this.tab(window, cx)))
            .capture_action(cx.listener(|this, _: &Escape, _, cx| {
                (this.checking, this.send) = (None, false);
                cx.stop_propagation();
                cx.emit(DismissEvent);
            }))
            .gap_1()
            .p_1()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(h_flex().gap_1().child(div().flex_1().child(path)).children(browse))
            .children(problem)
            .children(loading)
            .child(list.children(rows.iter().enumerate().map(|(n, r)| self.row(n, r, cx)).collect::<Vec<_>>()))
    }
}

#[cfg(test)]
mod tests {
    use super::{OWN, rows};

    #[test]
    fn typed_used_and_found_folders_are_listed_once() {
        let used = ["/Users/me/code/site".to_string(), "/srv/api".to_string()];
        let used: Vec<_> = used.iter().collect();
        let inside = ["/Users/me/code/site".to_string(), "/Users/me/code/cli".to_string()];
        let list = |typed: &str| rows(typed, &used, &inside);
        let row = |path: &str, note| (path.to_string(), note);
        let (site, cli) = ("/Users/me/code/site", "/Users/me/code/cli");
        assert_eq!(list(""), [row(site, "Recent"), row("/srv/api", "Recent"), row(cli, "")]);
        assert_eq!(list("~/code/"), [row("~/code", OWN), row(site, "Recent"), row(cli, "")]);
        assert_eq!(list("~/code/site"), [row(site, "Recent"), row(cli, "")], "it's the one used before");
        assert_eq!(list("/")[0], row("/", OWN));
        // Another user's home isn't `~`.
        assert_eq!(rows("/Users/other/x/", &[], &[]), [row("/Users/other/x", OWN)]);
        assert_eq!(list("/Users/other/code/site")[0], row("/Users/other/code/site", OWN));
        assert_eq!(rows("nowhere", &used, &[]), []);
    }
}
