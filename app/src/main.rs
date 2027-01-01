//! casper: startup, the window, menus, shortcuts and quitting.
mod highlight;
mod mentions;
mod prefs;
mod state;
#[cfg(test)]
mod tests;
mod theme;
mod tools;
mod ui;

use gpui_kit::base::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use gpui_kit::component::TitleBar;
use gpui_kit::{
    App, AppContext, Entity, KeyBinding, Menu, MenuItem, OsAction, QuitMode, SystemMenuType, TitlebarOptions, Window,
    WindowBounds, WindowOptions, actions, point, px, size,
};
use state::{Page, State};
use std::path::PathBuf;

actions!(
    casper,
    [NewThread, ToggleSettings, ToggleSidebar, PreviewAddress, ZoomIn, ZoomOut, ActualSize, CloseWindow, Minimize,
        Zoom, Hide, HideOthers, ShowAll, Quit]
);

fn data_dir() -> PathBuf {
    let home = std::env::home_dir().unwrap_or_default();
    let data = if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else {
        let set = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
        set.unwrap_or_else(|| home.join(".local/share"))
    };
    data.join("com.manosriram.casper")
}

/// ⌘ and a key, or Ctrl and a key on Linux.
macro_rules! bind {
    ($key:literal, $action:expr) => {
        KeyBinding::new(if cfg!(target_os = "macos") { concat!("cmd-", $key) } else { concat!("ctrl-", $key) }, $action, None)
    };
}

/// Global handlers, since the window has none while nothing in it has the keyboard.
fn shortcuts(state: &Entity<State>, cx: &mut App) {
    cx.bind_keys([
        bind!("n", NewThread),
        bind!(",", ToggleSettings),
        bind!("\\", ToggleSidebar),
        bind!("b", ToggleSidebar),
        bind!("l", PreviewAddress),
        bind!("=", ZoomIn),
        bind!("+", ZoomIn),
        bind!("-", ZoomOut),
        bind!("0", ActualSize),
    ]);
    let s = state.clone();
    cx.on_action(move |_: &NewThread, cx| s.update(cx, |s, cx| s.show(None, cx)));
    let s = state.clone();
    cx.on_action(move |_: &ToggleSettings, cx| {
        s.update(cx, |s, cx| {
            let page = if s.settings.is_some() { None } else { Some(Page::General) };
            s.show_settings(page, cx);
        })
    });
    let s = state.clone();
    cx.on_action(move |_: &ToggleSidebar, cx| s.update(cx, |s, cx| s.set(|p| p.sidebar = !p.sidebar, cx)));
    let zoom = |by| {
        let s = state.clone();
        move |cx: &mut App| s.update(cx, |s, cx| s.set(|p| p.zoom(by), cx))
    };
    let (bigger, smaller, actual) = (zoom(1), zoom(-1), zoom(0));
    cx.on_action(move |_: &ZoomIn, cx| bigger(cx));
    cx.on_action(move |_: &ZoomOut, cx| smaller(cx));
    cx.on_action(move |_: &ActualSize, cx| actual(cx));
}

/// What macOS expects of any app, which GPUI leaves to us.
fn menus(cx: &mut App) {
    // The window can't be changed while it's still handling the key or menu click.
    fn window(cx: &mut App, f: fn(&mut Window)) {
        cx.defer(move |cx| {
            for w in cx.windows() {
                let _ = w.update(cx, |_, w, _| f(w));
            }
        });
    }
    cx.on_action(|_: &CloseWindow, cx| window(cx, |w| w.remove_window()));
    cx.on_action(|_: &Minimize, cx| window(cx, |w| w.minimize_window()));
    cx.on_action(|_: &Zoom, cx| window(cx, |w| w.zoom_window()));
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.bind_keys([bind!("w", CloseWindow), bind!("q", Quit)]);
    #[cfg(target_os = "macos")]
    cx.bind_keys([
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
    ]);
    cx.set_menus([
        Menu::new("casper").items([
            MenuItem::action("Settings…", ToggleSettings),
            MenuItem::separator(),
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action("Hide casper", Hide),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::action("Show All", ShowAll),
            MenuItem::separator(),
            MenuItem::action("Quit casper", Quit),
        ]),
        Menu::new("File").items([
            MenuItem::action("New Thread", NewThread),
            MenuItem::separator(),
            MenuItem::action("Close Window", CloseWindow),
        ]),
        Menu::new("Edit").items([
            MenuItem::os_action("Undo", Undo, OsAction::Undo),
            MenuItem::os_action("Redo", Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", Cut, OsAction::Cut),
            MenuItem::os_action("Copy", Copy, OsAction::Copy),
            MenuItem::os_action("Paste", Paste, OsAction::Paste),
            MenuItem::os_action("Select All", SelectAll, OsAction::SelectAll),
        ]),
        Menu::new("View").items([
            MenuItem::action("Toggle Sidebar", ToggleSidebar),
            MenuItem::action("Live Preview", PreviewAddress),
            MenuItem::separator(),
            MenuItem::action("Zoom In", ZoomIn),
            MenuItem::action("Zoom Out", ZoomOut),
            MenuItem::action("Actual Size", ActualSize),
        ]),
        Menu::new("Window").items([MenuItem::action("Minimize", Minimize), MenuItem::action("Zoom", Zoom)]),
    ]);
}

/// macOS gives a program outside a bundle, such as `cargo run`'s, the icon of a command-line tool.
#[cfg(target_os = "macos")]
fn dock_icon() {
    use objc2::{AllocAnyThread as _, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::{NSBundle, NSData};
    let Some(main) = MainThreadMarker::new().filter(|_| NSBundle::mainBundle().bundleIdentifier().is_none()) else {
        return;
    };
    let icon = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(include_bytes!("../assets/icon.icns")));
    // SAFETY: the image is valid, and the app keeps it.
    unsafe { NSApplication::sharedApplication(main).setApplicationIconImage(icon.as_deref()) };
}

fn main() {
    let app = gpui_kit::application().with_assets(gpui_kit::assets::Assets).with_quit_mode(QuitMode::LastWindowClosed);
    app.run(|cx| {
        #[cfg(target_os = "macos")]
        dock_icon();
        gpui_kit::init(cx);
        let state = State::open(&data_dir(), None, cx);
        if let Ok(state) = &state {
            shortcuts(state, cx);
            let s = state.clone();
            // Before the `async` block: GPUI gives that part 200 ms, which could leave agents running.
            cx.on_app_quit(move |cx| {
                s.read(cx).shutdown();
                async {}
            })
            .detach();
            state.update(cx, |s, cx| s.start(cx));
        }
        menus(cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(None, size(px(1200.), px(780.)), cx)),
            window_min_size: Some(size(px(720.), px(480.))),
            titlebar: Some(TitlebarOptions {
                title: Some("casper".into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(16.), px(15.))),
            }),
            ..TitleBar::window_options()
        };
        let window = gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| ui::Shell::new(state, window, cx)));
        cx.spawn(async move |cx| {
            if let Err(e) = window.await {
                eprintln!("casper couldn't open its window: {e}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
        cx.activate(true);
    });
}
