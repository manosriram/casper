//! casper's colours. Most go into the kit's theme; `Palette` has the ones it has no name for.
use crate::{highlight::highlight, prefs};
use gpui_kit::base::text::{TextViewDefaults, TextViewStyle};
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{App, FontWeight, Global, Hsla, StyleRefinement, Styled, WindowAppearance, px, rems, rgba};

#[derive(Clone, Copy)]
pub struct Palette {
    pub active: Hsla,
    pub faint: Hsla,
    pub claude: Hsla,
    pub wait_bg: Hsla,
    pub wait_line: Hsla,
    pub add: Hsla,
    pub del: Hsla,
}

impl Global for Palette {}

impl Palette {
    pub fn of(cx: &App) -> Self {
        *cx.global()
    }
}

pub fn apply(theme: prefs::Theme, system: WindowAppearance, cx: &mut App) {
    let dark = match theme {
        prefs::Theme::Light => false,
        prefs::Theme::Dark => true,
        prefs::Theme::System => matches!(system, WindowAppearance::Dark | WindowAppearance::VibrantDark),
    };
    let c = |light: u32, night: u32| Hsla::from(rgba(if dark { night } else { light }));
    cx.set_global(Palette {
        active: c(0x00000012, 0xffffff17),
        faint: c(0x6d6c66ff, 0x93928cff),
        claude: c(0xc15f3cff, 0xe08a6bff),
        wait_bg: c(0xf0b23e1a, 0xf0b23e12),
        wait_line: c(0xc98a1a66, 0xf0b23e47),
        add: c(0x23793f17, 0x6cc58a1c),
        del: c(0xbb3a2e14, 0xf08a801c),
    });
    Theme::change(if dark { ThemeMode::Dark } else { ThemeMode::Light }, None, cx);
    Theme::update(cx, |t| {
        t.radius = px(8.);
        t.radius_lg = px(12.);
        t.background = c(0xfdfdfcff, 0x181817ff);
        t.foreground = c(0x21211fff, 0xecebe8ff);
        t.sidebar = c(0xf5f5f3ff, 0x1e1e1dff);
        t.popover = c(0xffffffff, 0x242423ff);
        t.popover_foreground = t.foreground;
        t.primary = t.foreground;
        t.primary_hover = t.foreground.opacity(0.9);
        t.primary_active = t.primary_hover;
        t.primary_foreground = t.background;
        t.accent = c(0x0000000a, 0xffffff0d);
        t.accent_foreground = t.foreground;
        t.muted_foreground = c(0x5c5b56ff, 0xadaca6ff);
        t.border = c(0x00000017, 0xffffff17);
        t.input = c(0x00000030, 0xffffff2b);
        t.ring = c(0x1f66d1ff, 0x7cb0ffff);
        t.info = t.ring; // working
        t.warning = c(0xa86400ff, 0xf0b23eff); // needs permission
        t.danger = c(0xbb3a2eff, 0xf08a80ff);
        t.success = c(0x23793fff, 0x6cc58aff);
        t.link = t.ring;
        t.link_hover = t.ring;
    });
    // The kit puts its own back whenever the theme changes, so this comes last.
    let (t, code) = (Theme::global(cx), Palette::of(cx).active);
    let boxed = || StyleRefinement::default().rounded(t.radius).border_1().border_color(t.border);
    let style = TextViewStyle::default()
        .with_foreground(t.foreground)
        .with_muted_foreground(t.muted_foreground)
        .with_link(t.link)
        .with_link_hover(t.link_hover)
        .with_selection(t.selection)
        .with_border(t.border)
        .with_code_background(t.sidebar)
        .with_dark(dark)
        .with_paragraph_gap(rems(0.5))
        .with_heading(|_| StyleRefinement::default().text_size(px(14.)).font_weight(FontWeight(550.)))
        .with_inline_code_style(StyleRefinement::default().rounded(px(4.)).bg(code))
        // Keep the kit’s extra top padding when a language label occupies the corner.
        .with_code_block(boxed().bg(t.sidebar).px_3().pb_2().text_size(px(12.)).line_height(px(20.)))
        .with_table(boxed());
    let colours = move |code: &gpui_kit::base::text::CodeBlock| {
        highlight(&code.code(), &code.lang().unwrap_or_default().to_lowercase(), dark)
    };
    let defaults = TextViewDefaults::global(cx).with_style(style).with_code_block_highlighter(colours);
    defaults.install(cx);
}
