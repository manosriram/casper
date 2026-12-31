//! What an agent does and asks, as cards in the transcript.
//!
//! Nothing here scrolls or clips its text, since a selection that spans messages would lose it. Long text shows its
//! first lines until asked for all of them.
use super::transcript::{Row, Transcript, markdown};
use super::{button, dot, item, provider_icon};
use crate::highlight::highlight;
use crate::mentions::name_of;
use crate::state::State;
use crate::theme::Palette;
use crate::tools::{look, proposed};
use casper_core::store::Item;
use casper_core::threads::Status;
use gpui_kit::assets::IconName;
use gpui_kit::base::{SelectableText, TextSelection};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::{prelude::*, *};
use serde_json::Value;
use std::ops::Range;
use std::rc::Rc;

/// How much of a long text shows at first.
const LINES: usize = 40;
const CHARS: usize = 4_000;

/// A line of a diff.
pub struct Line {
    sign: char,
    n: Option<u64>,
    text: SharedString,
    colours: Vec<(Range<usize>, HighlightStyle)>,
    /// Starts another part of the file, or of the file named here.
    part: Option<SharedString>,
}

fn count(hunks: &Value, sign: char) -> usize {
    let lines = hunks.as_array().into_iter().flatten().filter_map(|h| h["lines"].as_array()).flatten();
    lines.filter(|l| l.as_str().is_some_and(|l| l.starts_with(sign))).count()
}

/// The first `max` lines of the core's `hunks`, and how many there are in all.
pub fn lines(hunks: &Value, path: &str, max: usize, dark: bool) -> (Vec<Line>, usize) {
    let (mut out, mut all) = (vec![], 0);
    for (i, h) in hunks.as_array().into_iter().flatten().enumerate() {
        let (mut before, mut after) = (h["oldStart"].as_u64(), h["newStart"].as_u64());
        let lines = h["lines"].as_array().into_iter().flatten().filter_map(Value::as_str);
        let lines: Vec<&str> = lines.filter(|l| !l.starts_with('\\')).collect(); // "\ No newline at end of file"
        let shown = &lines[..lines.len().min(max.saturating_sub(all))];
        all += lines.len();
        let text = |l: &str| l.get(1..).unwrap_or_default().to_string();
        let code = shown.iter().map(|l| text(l)).collect::<Vec<_>>().join("\n");
        let name = h["path"].as_str();
        let lang = name.unwrap_or(path).rsplit('/').next().unwrap_or_default();
        let colours = highlight(&code, &lang.rsplit('.').next().unwrap_or_default().to_lowercase(), dark);
        let (mut colours, mut at) = (colours.into_iter().peekable(), 0);
        for (j, line) in shown.iter().enumerate() {
            let sign = line.chars().next().unwrap_or(' ');
            let n = if sign == '-' { before } else { after };
            before = before.map(|n| n + u64::from(sign != '+'));
            after = after.map(|n| n + u64::from(sign != '-'));
            let text = text(line);
            let end = at + text.len();
            let mut own = vec![];
            while let Some((r, style)) = colours.next_if(|c| c.0.start < end + 1) {
                let r = r.start - at..r.end.min(end) - at;
                if !r.is_empty() {
                    own.push((r, style));
                }
            }
            at = end + 1;
            let part = (j == 0 && (i > 0 || name.is_some())).then(|| SharedString::from(name.unwrap_or_default()));
            out.push(Line { sign, n, text: text.into(), colours: own, part });
        }
    }
    (out, all)
}

/// The start of a long text, or `None` if it isn't one.
fn start(text: &str) -> Option<&str> {
    let line = text.match_indices('\n').nth(LINES - 1).map(|(at, _)| at);
    let char = text.char_indices().nth(CHARS).map(|(at, _)| at);
    line.into_iter().chain(char).min().map(|at| &text[..at])
}

/// Text that can be selected, together with the messages around it.
fn text(id: &'static str, text: impl Into<SharedString>) -> SelectableText {
    SelectableText::new(id, text).in_paint_order()
}

/// Whether this was the end of a drag that selected some of the text on a card, and not a click on the card.
fn selecting(e: &ClickEvent, window: &mut Window, cx: &mut App) -> bool {
    matches!(e, ClickEvent::Mouse(_)) && TextSelection::has_selection(window, cx)
}

impl Transcript {
    fn show_all(&self, id: i64, label: String, cx: &Context<Self>) -> Button {
        let label = SharedString::from(label);
        let button = button("all").ghost().xsmall().label(label).text_color(cx.theme().muted_foreground);
        button.on_click(cx.listener(move |this, _, _, cx| this.toggle(id, |r| r.all = true, cx)))
    }

    fn diff(&self, id: i64, row: &mut Row, hunks: &Value, path: &str, cx: &Context<Self>) -> Div {
        let (dark, all) = (cx.theme().is_dark(), row.all);
        let max = if all { usize::MAX } else { LINES };
        let kept = row.diff.take().filter(|d| d.0 == (dark, all));
        let ((_, all), lines) = {
            let made = kept.unwrap_or_else(|| ((dark, all), Rc::new(lines(hunks, path, max, dark))));
            row.diff.insert(made).clone()
        };
        let (lines, total) = &*lines;
        let (t, p) = (cx.theme(), Palette::of(cx));
        let rows = lines.iter().enumerate().map(|(i, l)| {
            let (bg, fg) = match l.sign {
                '+' => (Some(p.add), t.success),
                '-' => (Some(p.del), t.danger),
                _ => (None, t.foreground),
            };
            let sign = if l.sign == '-' { "−".into() } else { l.sign.to_string() };
            let number = |n: u64| {
                let cell = div().w(px(40.)).flex_shrink_0().pr_2().text_right().text_color(p.faint);
                cell.child(n.to_string())
            };
            let text = SelectableText::new(("line", i), l.text.clone()).in_paint_order().highlights(l.colours.clone());
            let line = div().flex().items_start().pr_3().when_some(bg, |d, bg| d.bg(bg)).children(l.n.map(number));
            let line = line.when(l.n.is_none(), |d| d.pl_2());
            let line = line.child(div().w(px(20.)).flex_shrink_0().text_color(fg).child(sign));
            let line = line.child(div().flex_1().min_w_0().min_h(px(20.)).child(text));
            let part = l.part.as_ref().map(|name| {
                let gap = div().when(i > 0, |d| d.mt_1().pt_1().border_t_1().border_color(t.border));
                gap.when(!name.is_empty(), |d| d.px_3().text_color(t.muted_foreground).child(name.clone()))
            });
            div().children(part).child(line)
        });
        let code = v_flex().py_1().font_family(t.mono_font_family.clone()).text_size(px(12.)).line_height(px(20.));
        let more = (!all && lines.len() < *total).then(|| self.show_all(id, format!("Show all {total} lines"), cx));
        code.children(rows).children(more.map(|b| div().px_2().child(b)))
    }

    /// Text from a tool, as it is.
    fn output(&self, id: i64, all: bool, text: String, cx: &Context<Self>) -> Div {
        let part = if all { None } else { start(&text).map(String::from) };
        let more = part.is_some().then(|| self.show_all(id, "Show all".into(), cx));
        let text = SelectableText::new("output", part.unwrap_or(text)).in_paint_order();
        let mono = div().font_family(cx.theme().mono_font_family.clone()).text_size(px(12.)).line_height(px(20.));
        mono.child(text).children(more)
    }

    pub fn tool(&self, i: &Item, row: &mut Row, folder: &str, cx: &Context<Self>) -> AnyElement {
        let (id, b, t) = (i.id, &i.body, cx.theme());
        let l = look(b, folder);
        let (ended, failed) = (b["output"].is_string(), b["failed"] == true);
        let verb = match (i.open, ended, failed) {
            (true, ..) => l.doing,
            (_, false, _) => "Stopped".into(),
            (_, _, true) => "Failed".into(),
            _ => l.done,
        };
        let icon = if i.open {
            Spinner::new().icon(IconName::LoaderCircle).with_size(px(14.)).into_any_element()
        } else {
            let icon = if failed || !ended { Icon::new(IconName::Close) } else { l.icon };
            icon.size(px(14.)).flex_shrink_0().into_any_element()
        };
        let patch = Some(&b["patch"]).filter(|p| p.is_array());
        let changes = patch.map(|p| {
            let n = |sign, n, colour| div().text_color(colour).child(format!("{sign}{n}"));
            let n = [n("+", count(p, '+'), t.success), n("−", count(p, '-'), t.danger)];
            h_flex().flex_shrink_0().gap_1().children(n)
        });
        let chevron = if row.open { IconName::ChevronUp } else { IconName::ChevronDown };
        let summary = item("summary", format!("{verb} {}", l.what), false, cx)
            .aria_expanded(row.open)
            .on_click(cx.listener(move |this, e, window, cx| {
                if !selecting(e, window, cx) {
                    this.toggle(id, |r| r.open = !r.open, cx);
                }
            }))
            .child(icon)
            .child(div().flex_shrink_0().child(text("verb", verb)))
            .child(code(&l.what, cx).flex_1())
            .children(changes)
            .child(Icon::new(chevron).size(px(14.)).flex_shrink_0());
        // Long output is only drawn when asked for.
        let detail = row.open.then(|| match patch {
            Some(p) => self.diff(id, row, p, &l.what, cx).border_t_1().border_color(t.border),
            None => {
                let ran = b["input"]["command"].as_str().filter(|_| b["name"] == "Bash");
                let ran = ran.map_or(String::new(), |c| format!("$ {c}\n"));
                let nothing = if i.open { "Running…" } else { "No output" };
                let output = b["output"].as_str().filter(|o| !o.is_empty()).unwrap_or(nothing);
                let text = self.output(id, row.all, ran + output, cx);
                text.pl(px(30.)).pr_3().pt_1().pb_3().text_color(t.muted_foreground)
            }
        });
        let card = v_flex().rounded(t.radius).border_1().border_color(transparent_black()).text_size(px(13.));
        card.when(row.open, |d| d.border_color(t.border)).child(summary).children(detail).into_any_element()
    }

    /// `first` is whether the shortcuts answer this one.
    pub fn permission(&self, i: &Item, row: &mut Row, folder: &str, first: bool, cx: &Context<Self>) -> AnyElement {
        let (id, b, t) = (i.id, &i.body, cx.theme());
        let l = look(b, folder);
        let (name, input) = (b["name"].as_str().unwrap_or_default(), &b["input"]);
        if !i.open {
            let (icon, said) = match b["allowed"].as_bool() {
                Some(true) => (IconName::Check, "Approved"),
                Some(false) => (IconName::Close, "Denied"),
                None => (IconName::Close, "Not answered"),
            };
            let what = if name == "ExitPlanMode" { "plan" } else { &l.what };
            let line = h_flex().h(px(34.)).gap_2().px(px(9.)).text_size(px(13.)).text_color(t.muted_foreground);
            let line = line.child(Icon::new(icon).size(px(14.)).flex_shrink_0());
            let said = div().flex_shrink_0().child(text("answer", said));
            return line.child(said).child(code(what, cx)).into_any_element();
        }
        let hunks = if b["patch"].is_array() { Some(b["patch"].clone()) } else { proposed(b) };
        let title = match name {
            "ExitPlanMode" => "Go ahead with this plan?".into(),
            "Bash" => "Run this command?".into(),
            "Edit" | "Write" | "Read" => format!("{name} {}?", l.what),
            _ => format!("Allow {}?", l.done),
        };
        let title = SharedString::from(title);
        let bg = div().rounded(px(6.)).bg(t.background);
        let what = match (&row.text, &hunks) {
            (Some(plan), _) => bg.px_3().py_2().child(markdown(plan)),
            (_, Some(h)) => bg.child(self.diff(id, row, h, &l.what, cx)),
            _ => {
                let exact = match input["command"].as_str().filter(|_| name == "Bash") {
                    Some(c) => c.to_string(),
                    None => serde_json::to_string_pretty(input).unwrap_or_default(),
                };
                bg.px_2().py_1().child(self.output(id, row.all, exact, cx))
            }
        };
        // Options that change what gets approved.
        let known = ["command", "description", "timeout"];
        let matters = |k: &str| match name {
            "Bash" => !known.contains(&k),
            _ => hunks.is_some() && k == "replace_all",
        };
        let set = |v: &Value| !(v.is_null() || v == false || v == 0 || v == "");
        let extra = input.as_object().into_iter().flatten().filter(|(k, v)| matters(k) && set(v));
        let extra = extra.map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join(", ");
        let why = b["why"].as_str().filter(|w| !w.is_empty() && hunks.is_none() && row.text.is_none());
        let key = |key: &'static str| div().text_size(px(11.)).opacity(0.72).child(key);
        let answer = |allow| cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| this.answer(id, allow, cx));
        let approve = button("approve").primary().h(px(28.)).label("Approve").on_click(answer(true));
        let deny = button("deny").outline().h(px(28.)).label("Deny").on_click(answer(false));
        let shield = Icon::default().data(include_bytes!("../../assets/shield-alert.svg") as &[u8]);
        let shield = shield.size_4().flex_shrink_0().text_color(t.warning);
        v_flex()
            .id("permission")
            .test_support()
            .role(Role::Group)
            .aria_label(format!("Permission request: {title}"))
            .gap_2()
            .p_3()
            .rounded(t.radius_lg)
            .border_1()
            .border_color(Palette::of(cx).wait_line)
            .bg(Palette::of(cx).wait_bg)
            .text_size(px(13.))
            .child(h_flex().gap_2().child(shield).child(
                div().min_w_0().truncate().font_weight(FontWeight(550.)).child(text("title", title)),
            ))
            .child(what)
            .when(!extra.is_empty(), |d| d.child(code(&extra, cx).whitespace_normal()))
            .children(why.map(|w| div().text_color(t.muted_foreground).child(text("why", w.to_string()))))
            .child(
                h_flex()
                    .gap_2()
                    .child(approve.when(first, |b| b.child(key("⌥A"))))
                    .child(deny.when(first, |b| b.child(key("⌥D")))),
            )
            .into_any_element()
    }

    /// The thread this one was handed to.
    pub fn handoff(&self, id: i64, s: &State, cx: &Context<Self>) -> Option<AnyElement> {
        let to = s.threads.iter().find(|t| t.thread.id == id)?;
        let t = cx.theme();
        let model = SharedString::from(name_of(&s.prefs, to.thread.provider, &to.thread.model));
        let title = SharedString::from(&to.thread.title);
        let label = match to.status {
            Status::Permission => "Needs permission",
            Status::Working => "Working",
            Status::Idle if to.failed => "Failed",
            Status::Idle => "Done",
        };
        let (icon, colour) = if to.failed { (IconName::Close, t.danger) } else { (IconName::Check, t.success) };
        let done = (to.status == Status::Idle).then(|| Icon::new(icon).size(px(14.)).text_color(colour));
        let ring = BoxShadow::new(px(0.), px(0.), t.ring).spread_radius(px(2.)).inset();
        let muted = t.muted_foreground;
        let card = v_flex()
            .id("handoff")
            .role(Role::Button)
            .aria_label(format!("Open {title}, handed to {model}: {label}"))
            .test_support()
            .tab_index(0)
            .focus_visible(|s| s.shadow(vec![ring]))
            .gap_1()
            .p_3()
            .rounded(t.radius_lg)
            .border_1()
            .border_color(t.border)
            .cursor_pointer()
            .hover(|s| s.bg(t.accent))
            .text_size(px(13.))
            .on_click(cx.listener(move |this, e, window, cx| {
                if !selecting(e, window, cx) {
                    this.state.update(cx, |s, cx| s.show(Some(id), cx));
                }
            }));
        let status = h_flex().flex_shrink_0().gap_2().text_size(px(12.)).text_color(muted);
        let line = h_flex()
            .gap_2()
            .child(provider_icon(to.thread.provider, cx))
            .child(div().flex_shrink_0().font_weight(FontWeight(550.)).child(text("model", model)))
            .child(div().flex_1().min_w_0().truncate().text_color(muted).child(text("title", title)))
            .child(status.children(done).children(dot(to.status, cx)).child(label));
        let last = to.last.as_ref().map(|l| {
            let line = SharedString::from(l.replace('\n', " ").replace("**", ""));
            div().pl(px(22.)).truncate().text_color(muted).child(text("last", line))
        });
        Some(card.child(line).children(last).into_any_element())
    }
}

/// One line of code, cut where it ends.
fn code(line: &str, cx: &App) -> Div {
    let line = line.lines().next().unwrap_or_default().to_string();
    let mono = div().min_w_0().truncate().font_family(cx.theme().mono_font_family.clone());
    mono.text_size(px(12.)).text_color(cx.theme().muted_foreground).child(text("code", line))
}

#[cfg(test)]
mod tests {
    use super::{CHARS, LINES, count, lines, start};
    use serde_json::json;

    #[test]
    fn diffs_are_numbered_and_coloured_by_line() {
        let hunks = json!([
            { "oldStart": 3, "newStart": 3,
              "lines": [" fn é() {", "-    old();", "+    // new", "+", " }", "\\ No newline at end of file"] },
            { "oldStart": 9, "newStart": 10, "lines": ["-gone"] },
        ]);
        let (all, total) = lines(&hunks, "src/a.rs", usize::MAX, false);
        let got: Vec<_> = all.iter().map(|l| (l.sign, l.n.unwrap(), l.text.as_ref())).collect();
        let want = [
            (' ', 3, "fn é() {"),
            ('-', 4, "    old();"),
            ('+', 4, "    // new"),
            ('+', 5, ""),
            (' ', 6, "}"),
            ('-', 9, "gone"),
        ];
        assert_eq!((got.as_slice(), total), (want.as_slice(), 6));
        for l in &all {
            assert!(l.colours.iter().all(|(at, _)| l.text.get(at.clone()).is_some()), "{}", l.text);
        }
        assert!(all[2].colours.iter().any(|(at, _)| all[2].text[at.clone()].contains("new")));
        assert_eq!(all.iter().filter(|l| l.part.is_some()).count(), 1, "a line between the parts");

        let (some, total) = lines(&hunks, "src/a.rs", 2, false);
        assert_eq!((some.len(), total), (2, 6));
        assert_eq!((count(&hunks, '+'), count(&hunks, '-')), (2, 2));
    }

    #[test]
    fn long_text_starts_short() {
        assert_eq!(start("a\nb"), None);
        assert_eq!(start(&"x\n".repeat(LINES + 5)).unwrap().lines().count(), LINES);
        assert_eq!(start(&"é".repeat(CHARS + 5)).unwrap().chars().count(), CHARS);
    }
}
