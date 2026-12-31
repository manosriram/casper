//! casper's colours. Most go into the kit's theme; `Palette` has the ones it has no name for.
use crate::prefs;
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{App, Global, Hsla, WindowAppearance, px, rgba};

#[derive(Clone, Copy)]
pub struct Palette {
    pub active: Hsla,
    pub faint: Hsla,
    pub claude: Hsla,
    pub wait_line: Hsla,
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
        wait_line: c(0xc98a1a66, 0xf0b23e47),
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
    });
}
