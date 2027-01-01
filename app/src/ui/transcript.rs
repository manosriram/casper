//! The open thread's messages. Only the ones in sight are drawn.
use super::{dot, machine_icon, provider_icon, set_up};
use crate::mentions::{Piece, pieces};
use crate::state::{Change, Setup, State};
use crate::theme::Palette;
use casper_core::store::Item;
use casper_core::threads::Status;
use gpui_kit::assets::IconName;
use gpui_kit::base::SelectableText;
use gpui_kit::component::input::InputToken;
use gpui_kit::component::message_scroller::{MessageScroller, MessageScrollerState};
use gpui_kit::component::text::{MarkdownExtensions, TextView, TextViewState};
use gpui_kit::component::{ActiveTheme, Icon, h_flex, v_flex};
use gpui_kit::{prelude::*, *};
use std::rc::Rc;
use std::sync::LazyLock;

/// What a message's view keeps.
#[derive(Default)]
pub struct Row {
    /// The Markdown in it: a reply, or a plan to approve.
    pub text: Option<Entity<TextViewState>>,
    /// Whether a tool shows its details.
    pub open: bool,
    /// Whether long text is there in full.
    pub all: bool,
    /// A diff's lines and their number, and for which colours and `all`.
    pub diff: Option<((bool, bool), Lines)>,
}

type Lines = Rc<(Vec<super::cards::Line>, usize)>;

pub struct Transcript {
    pub state: Entity<State>,
    /// One for each of the state's items.
    rows: Vec<Row>,
    /// Has a row above the items, for the thread they came from, and one below them, for what's going on.
    scroller: Entity<MessageScrollerState>,
    /// Why the last thing that was asked for didn't happen.
    problem: Option<SharedString>,
    /// The size its messages were measured with.
    size: u8,
}

pub(super) struct ActionFailed;
impl EventEmitter<ActionFailed> for Transcript {}

/// Text from an agent. It can't load anything, as that would tell whoever runs the server, and only opens web pages and
/// mail.
pub fn markdown(text: &Entity<TextViewState>) -> TextView {
    static PLAIN: LazyLock<MarkdownExtensions> = LazyLock::new(|| MarkdownExtensions::default().raw_html(false));
    TextView::new(text)
        .selectable(true)
        .markdown_extensions(PLAIN.clone())
        .image_source(|_| ImageSource::from("not loaded"))
        .on_link_click(|url, _, _, cx| {
            if opens(url) {
                cx.open_url(url);
            }
        })
}

fn opens(url: &str) -> bool {
    let scheme = url.split_once(':').map(|(scheme, _)| scheme.to_ascii_lowercase());
    scheme.is_some_and(|s| ["http", "https", "mailto"].contains(&s.as_str()))
}

/// Tool calls and answered requests are lines that belong together.
fn is_line(i: &Item) -> bool {
    i.kind == "tool" || i.kind == "permission" && !i.open
}

impl Transcript {
    pub fn new(state: Entity<State>, cx: &mut Context<Self>) -> Self {
        cx.subscribe(&state, |this, _, change, cx| this.changed(change, cx)).detach();
        cx.observe(&state, |this, _, cx| {
            let size = this.state.read(cx).prefs.size;
            let last = this.rows.len() + 1;
            // A linked thread's card grows when it has said something.
            let changed = if size == this.size { last } else { 0 };
            this.size = size;
            this.scroller.update(cx, |s, cx| s.remeasure_items(changed..last + 1, cx));
            cx.notify();
        })
        .detach();
        let scroller = cx.new(|cx| MessageScrollerState::new(2, cx));
        let size = state.read(cx).prefs.size;
        let mut this = Self { size, state, rows: vec![], scroller, problem: None };
        this.changed(&Change::All, cx);
        this
    }

    fn changed(&mut self, change: &Change, cx: &mut Context<Self>) {
        let items = self.state.read(cx).items.len();
        match change {
            Change::All => {
                self.problem = None;
                self.rows = (0..items).map(|_| Row::default()).collect();
                self.scroller.update(cx, |s, cx| s.reset(items + 2, cx));
            }
            Change::New => {
                for i in self.rows.len()..items {
                    self.rows.push(Row::default());
                    self.scroller.update(cx, |s, cx| s.splice(i + 1..i + 1, 1, cx));
                    self.measure_tool_of(i, cx);
                }
            }
            Change::Item(i) if *i < items => {
                self.rows[*i].diff = None;
                if self.rows[*i].text.is_some() {
                    self.fill(*i, cx);
                }
                self.measure(*i, cx);
                self.measure_tool_of(*i, cx);
            }
            Change::Item(_) => {}
        }
        cx.notify();
    }

    /// Only the scroller knows which rows need a view. Once drawn, update the same
    /// entity so that streamed text keeps its selection and incremental parser.
    fn fill(&mut self, i: usize, cx: &mut Context<Self>) {
        let item = &self.state.read(cx).items[i];
        let text = match item.kind.as_str() {
            "text" => &item.body["text"],
            "permission" if item.body["name"] == "ExitPlanMode" => &item.body["input"]["plan"],
            _ => return,
        };
        let Some(text) = text.as_str().filter(|t| !t.is_empty()) else {
            self.rows[i].text = None;
            return;
        };
        let text = text.to_owned();
        match &self.rows[i].text {
            Some(view) => view.update(cx, |v, cx| v.set_text(&text, cx)),
            None => self.rows[i].text = Some(cx.new(|cx| TextViewState::markdown(&text, cx))),
        }
    }

    fn measure(&self, i: usize, cx: &mut Context<Self>) {
        self.scroller.update(cx, |s, cx| s.remeasure_items(i + 1..i + 2, cx));
    }

    /// A tool is hidden while its request is open.
    fn measure_tool_of(&self, i: usize, cx: &mut Context<Self>) {
        let items = &self.state.read(cx).items;
        let of = &items[i].body["tool_id"];
        if items[i].kind == "permission"
            && let Some(tool) = items.iter().rposition(|t| t.kind == "tool" && t.body["tool_id"] == *of)
        {
            self.measure(tool, cx);
        }
    }

    pub fn toggle(&mut self, id: i64, change: impl FnOnce(&mut Row), cx: &mut Context<Self>) {
        if let Some(i) = self.state.read(cx).items.iter().position(|i| i.id == id) {
            change(&mut self.rows[i]);
            self.measure(i, cx);
            cx.notify();
        }
    }

    /// Does what was asked, and shows why if it can't be done.
    pub fn attempt(&mut self, done: impl Future<Output = Result<(), String>> + 'static, cx: &mut Context<Self>) {
        let thread = self.state.read(cx).current;
        cx.spawn(async move |this, cx| {
            let problem = done.await.err().map(SharedString::from);
            this.update(cx, |this, cx| {
                if this.state.read(cx).current == thread {
                    if problem.is_some() {
                        cx.emit(ActionFailed);
                    }
                    this.problem = problem;
                    this.measure(this.rows.len(), cx);
                    cx.notify();
                }
            })
        })
        .detach();
    }

    pub fn answer(&mut self, item: i64, allow: bool, cx: &mut Context<Self>) {
        let s = self.state.read(cx);
        if let Some(thread) = s.current {
            let answered = s.answer(thread, item, allow);
            self.attempt(answered, cx);
        }
    }

    pub fn follow(&self, cx: &mut Context<Self>) {
        self.scroller.update(cx, |s, cx| s.scroll_to_end(cx));
    }

    /// Whether the item shows at all.
    fn shows(items: &[Item], n: usize) -> bool {
        let i = &items[n];
        match i.kind.as_str() {
            "text" => i.body["text"].as_str().is_some_and(|t| !t.is_empty()),
            // One that waits for permission is already on that card.
            "tool" => {
                let id = &i.body["tool_id"];
                !items.iter().rev().any(|a| a.kind == "permission" && a.open && a.body["tool_id"] == *id)
            }
            _ => true,
        }
    }

    fn draw(&mut self, n: usize, cx: &mut Context<Self>) -> AnyElement {
        if let Some(i) = n.checked_sub(1)
            && self.rows.get(i).is_some_and(|row| row.text.is_none())
        {
            self.fill(i, cx);
        }
        let state = self.state.clone();
        let s = state.read(cx);
        let column = |content: AnyElement| {
            let column = div().w_full().max_w(px(680.)).child(content);
            div().w_full().px_6().flex().justify_center().child(column)
        };
        let Some(n) = n.checked_sub(1) else { return column(self.origin(s, cx)).into_any_element() };
        let Some(i) = s.items.get(n) else { return column(self.footer(s, cx)).into_any_element() };
        let id = ("item", i.id as u64);
        if !Self::shows(&s.items, n) {
            return div().id(id).into_any_element();
        }
        // Taken out while it's drawn, as drawing needs the rest of `self` too.
        let mut row = std::mem::take(&mut self.rows[n]);
        let folder = s.thread().map_or("", |t| t.thread.folder.as_str());
        let content = match i.kind.as_str() {
            "text" => div().children(row.text.as_ref().map(markdown)).into_any_element(),
            "tool" => self.tool(i, &mut row, folder, cx),
            "permission" => {
                let first = s.asks().next().is_some_and(|a| a.id == i.id);
                self.permission(i, &mut row, folder, first, cx)
            }
            kind => {
                let text = i.body["text"].as_str().unwrap_or_default().to_string();
                if kind == "note" {
                    let failed = i.body["error"] == true;
                    let colour = if failed { cx.theme().danger } else { cx.theme().muted_foreground };
                    let note = SelectableText::new("note", text).in_paint_order();
                    div().text_size(px(13.)).text_color(colour).child(note).into_any_element()
                } else {
                    let to = i.body["thread"].as_i64().and_then(|id| self.handoff(id, s, cx));
                    // The user didn't write what the agent here asked for. It's the title on the card.
                    let said = (i.body["asked"] != true).then(|| message(text, s, cx));
                    v_flex().gap_4().children(said).children(to).into_any_element()
                }
            }
        };
        self.rows[n] = row;
        let before = (0..n).rev().find(|n| Self::shows(&s.items, *n)).map(|n| &s.items[n]);
        let gap = if is_line(i) && before.is_some_and(is_line) { 0. } else { 12. };
        column(content).id(id).test_support().pt(px(gap)).into_any_element()
    }

    /// The thread this one was handed over from.
    fn origin(&self, s: &State, cx: &Context<Self>) -> AnyElement {
        let parent = s.thread().and_then(|t| t.thread.parent);
        let Some(parent) = s.threads.iter().find(|t| Some(t.thread.id) == parent) else {
            return div().into_any_element();
        };
        let id = parent.thread.id;
        let title = SharedString::from(&parent.thread.title);
        let ring = BoxShadow::new(px(0.), px(0.), cx.theme().ring).spread_radius(px(2.));
        let open = cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
            this.state.update(cx, |s, cx| s.show(Some(id), cx));
        });
        // Its text starts where the messages' does.
        let back = h_flex()
            .id("origin")
            .role(Role::Button)
            .aria_label(format!("Back to {title}, which handed this thread over"))
            .tab_index(0)
            .focus_visible(|s| s.shadow(vec![ring]))
            .max_w_full()
            .gap_1p5()
            .rounded(cx.theme().radius)
            .cursor_pointer()
            .text_size(px(12.))
            .text_color(Palette::of(cx).faint)
            .hover(|s| s.text_color(cx.theme().foreground))
            .child(Icon::new(IconName::ArrowLeft).size(px(12.)).flex_shrink_0())
            .child(div().flex_shrink_0().child("From"))
            .child(div().min_w_0().truncate().text_color(cx.theme().muted_foreground).child(title))
            .on_click(open);
        h_flex().pt_3().pb_1().child(back).into_any_element()
    }

    /// What's going on, or went wrong.
    fn footer(&self, s: &State, cx: &Context<Self>) -> AnyElement {
        // A tool or a request that's open says so itself.
        let quiet = s.thread().is_some_and(|t| t.status == Status::Working)
            && !s.items.iter().any(|i| i.open && i.kind != "text");
        let muted = cx.theme().muted_foreground;
        let working = quiet.then(|| {
            let line = h_flex().id("working").test_support().h(px(32.)).gap_2().px_2().text_color(muted);
            line.children(dot(Status::Working, cx)).child("Working")
        });
        let away = s.thread().filter(|t| t.away && t.status != Status::Idle).map(|t| {
            let name = s.machine(t.thread.machine_id).map_or("its machine", |m| &m.machine.name);
            let text = format!("Can't reach {name} right now. The agent carries on there, and casper keeps trying.");
            let line = div().id("away").test_support().role(Role::Status).aria_label(text.clone()).px_2();
            line.text_color(muted).child(text)
        });
        let problem = self.problem.clone().map(|p| {
            let alert = div().id("problem").test_support().role(Role::Alert).aria_label(p.clone());
            alert.text_color(cx.theme().danger).child(SelectableText::new("text", p).in_paint_order())
        });
        // The CLI was signed out when the last turn ended.
        let sign_in = s.thread().filter(|t| {
            let said = s.items.last().filter(|i| i.kind == "note" && i.body["error"] == true);
            said.and_then(|i| i.body["text"].as_str()).is_some_and(|said| t.thread.provider.signed_out(said))
        });
        let sign_in = sign_in.map(|t| {
            let (machine, cli) = (t.thread.machine_id, t.thread.provider);
            let about = match s.setups.get(&(machine, cli)) {
                Some(Setup::Failed(e)) => Some(e.clone()),
                setup => setup.and_then(|s| s.waiting(cli)),
            };
            let button = set_up(&self.state, machine, cli, "Sign in", Some(t.thread.id), cx);
            h_flex().gap_2().text_color(muted).child(button).children(about)
        });
        let footer = v_flex().pt_3().pb_2().gap_3().text_size(px(13.));
        footer.children(working).children(away).children(sign_in).children(problem).into_any_element()
    }
}

/// What the user wrote. The models and machines it names stand out.
fn message(text: String, s: &State, cx: &App) -> Div {
    let here = s.thread().map(|t| t.thread.machine_id);
    let bubble = div().max_w(relative(0.85)).px_3().py_2().rounded(cx.theme().radius_lg).bg(Palette::of(cx).active);
    let bubble = bubble.child(pilled(&text, pieces(&s.prefs, &text, here), cx));
    div().w_full().flex().justify_end().child(bubble)
}

/// `text` with the same pills as the composer. Text can't hold them, so with any, its words flow around them.
pub(super) fn pilled(text: &str, pieces: Vec<(std::ops::Range<usize>, Piece)>, cx: &App) -> AnyElement {
    if pieces.iter().all(|p| matches!(p.1, Piece::Text(_))) {
        return SelectableText::new("message", text.to_string()).in_paint_order().into_any_element();
    }
    let mut flow = h_flex().flex_wrap();
    let mut n = 0usize;
    let mut next = || {
        n += 1;
        ("piece", n)
    };
    for (at, piece) in pieces {
        let (name, icon) = match piece {
            Piece::Text(t) => {
                for (k, line) in t.split('\n').enumerate() {
                    if k > 0 {
                        flow = flow.child(div().w_full()); // a line break
                    }
                    if line.is_empty() && k > 0 {
                        flow = flow.child(div().w_full().child(" ")); // an empty line
                    }
                    for word in line.split_inclusive(' ') {
                        flow = flow.child(SelectableText::new(next(), word.to_string()).in_paint_order());
                    }
                }
                continue;
            }
            Piece::Model(c) => (c.handle, provider_icon(c.provider, cx)),
            Piece::Machine(m) => (text[at.start + 1..at.end].to_string(), machine_icon(&m.machine.icon)),
        };
        flow = flow.child(div().id(next()).child(InputToken::label(name).icon(icon)));
    }
    flow.into_any_element()
}

impl Render for Transcript {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        // shortcut: each frame draws all of a reply that's in sight, about 4 ms for 6,500 characters. Give its blocks
        // rows of their own if longer ones lag.
        // The gaps are the rows' own.
        let flush = StyleRefinement::default().p_0();
        let list = MessageScroller::new("messages", self.scroller.clone(), move |n, _, cx| {
            this.update(cx, |t, cx| t.draw(n, cx))
        });
        let list = list.with_row_style(flush).with_bottom_fade(cx.theme().background);
        let list = list.with_jump_button_renderer(|jump| jump.cursor_pointer());
        let text = div().text_size(px(self.size.into())).line_height(relative(1.55));
        text.id("transcript").test_support().size_full().child(list)
    }
}

#[cfg(test)]
mod tests {
    use super::{Change, Item, State, Transcript};
    use gpui_kit::{AppContext, TestAppContext};

    #[gpui_kit::test]
    fn history_only_parses_markdown_when_drawn(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        cx.update(gpui_kit::init);
        let dir = std::env::temp_dir().join(format!("casper-history-{}", std::process::id()));
        let state = cx.update(|cx| State::open(&dir, Some(String::new()), cx).unwrap());
        let transcript = cx.new(|cx| Transcript::new(state.clone(), cx));
        state.update(cx, |s, cx| {
            s.items = (0..2000)
                .map(|id| Item {
                    id,
                    kind: "text".into(),
                    open: true,
                    body: serde_json::json!({"text": "a **reply**"}),
                })
                .collect();
            cx.emit(Change::All);
        });
        transcript.update(cx, |t, cx| {
            assert_eq!(t.rows.len(), 2000);
            assert!(t.rows.iter().all(|r| r.text.is_none()));
            drop(t.draw(2000, cx)); // The thread origin occupies slot zero.
            assert_eq!(t.rows.iter().filter(|r| r.text.is_some()).count(), 1);
        });
        let last = transcript.read_with(cx, |t, _| t.rows[1999].text.clone().unwrap());
        state.update(cx, |s, cx| {
            for i in [0, 1999] {
                s.items[i].body["text"] = "a **reply** continues".into();
                cx.emit(Change::Item(i));
            }
        });
        transcript.update(cx, |t, cx| {
            assert_eq!(t.rows[1999].text.as_ref(), Some(&last));
            assert!(t.rows[0].text.is_none());
            drop(t.draw(1, cx));
            assert!(t.rows[0].text.is_some());
        });
        state.update(cx, |s, cx| {
            s.items.clear();
            cx.emit(Change::All);
        });
        assert!(transcript.read_with(cx, |t, _| t.rows.is_empty()));
    }

    #[test]
    fn only_web_pages_and_mail_open() {
        for url in ["https://a.b", "HTTP://a.b", "mailto:me@a.b"] {
            assert!(super::opens(url), "{url}");
        }
        for url in ["file:///etc/passwd", "javascript:alert(1)", "vscode://x", "/etc/passwd", "a.b", ""] {
            assert!(!super::opens(url), "{url}");
        }
    }
}
