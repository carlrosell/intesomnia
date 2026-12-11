// GPUI Kit's derive macros name GPUI through this alias.
extern crate gpui_kit as gpui;

mod curl;
mod graphql;
mod http;
mod model;
mod params;
mod store;
mod ui;

use gpui_kit::component::TitleBar;
use gpui_kit::component::input::ShowCompletions;
use gpui_kit::{
    App, AppContext as _, Bounds, Focusable as _, KeyBinding, Menu, MenuItem, TaskExt as _,
    WindowBounds, WindowOptions, actions, px, size,
};

use ui::app::{
    self, AppView, CopyAsCurl, DeleteRequest, DuplicateRequest, FocusUrl, ImportCurl,
    NewGraphQlRequest, NewRequest, OpenEnvironment, PasteCurl, ToggleTheme,
};
use ui::request_editor::{self, SendRequest};

actions!(intesomnia, [Quit]);

/// `cmd-…` on macOS, `ctrl-…` elsewhere.
macro_rules! key {
    ($rest:literal) => {
        if cfg!(target_os = "macos") {
            concat!("cmd-", $rest)
        } else {
            concat!("ctrl-", $rest)
        }
    };
}

fn bind_keys(cx: &mut App) {
    let workspace = Some(app::CONTEXT);
    cx.bind_keys([
        KeyBinding::new(key!("enter"), SendRequest, Some(request_editor::CONTEXT)),
        KeyBinding::new(key!("n"), NewRequest, workspace),
        KeyBinding::new(key!("shift-n"), NewGraphQlRequest, workspace),
        // Inputs bind paste themselves, so this only fires when no text field
        // has focus: pasting a curl command anywhere creates a request.
        KeyBinding::new(key!("v"), PasteCurl, workspace),
        KeyBinding::new(key!("i"), ImportCurl, workspace),
        KeyBinding::new(key!("e"), OpenEnvironment, workspace),
        KeyBinding::new(key!("d"), DuplicateRequest, workspace),
        KeyBinding::new(key!("shift-c"), CopyAsCurl, workspace),
        KeyBinding::new(key!("l"), FocusUrl, workspace),
        KeyBinding::new(key!("shift-t"), ToggleTheme, workspace),
        KeyBinding::new("ctrl-space", ShowCompletions, Some("Input")),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-q", Quit, None),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-backspace", DeleteRequest, workspace),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-q", Quit, None),
    ]);
    cx.on_action(|_: &Quit, cx: &mut App| cx.quit());
}

fn set_menus(cx: &mut App) {
    cx.set_menus(vec![
        Menu {
            name: "Intesomnia".into(),
            items: vec![MenuItem::action("Quit Intesomnia", Quit)],
            disabled: false,
        },
        Menu {
            name: "Request".into(),
            items: vec![
                MenuItem::action("New HTTP Request", NewRequest),
                MenuItem::action("New GraphQL Request", NewGraphQlRequest),
                MenuItem::action("Import from cURL…", ImportCurl),
                MenuItem::action("Paste cURL as New Request", PasteCurl),
                MenuItem::separator(),
                MenuItem::action("Send", SendRequest),
                MenuItem::action("Copy as cURL", CopyAsCurl),
                MenuItem::action("Duplicate", DuplicateRequest),
                MenuItem::action("Delete", DeleteRequest),
            ],
            disabled: false,
        },
        Menu {
            name: "View".into(),
            items: vec![
                MenuItem::action("Environment…", OpenEnvironment),
                MenuItem::action("Toggle Theme", ToggleTheme),
            ],
            disabled: false,
        },
    ]);
}

/// GPUI's last-resort fonts (`.ZedSans`, `.ZedMono`) resolve to IBM Plex Sans
/// and Lilex, which most Linux systems do not ship. Without any of its
/// fallbacks GPUI panics on the first text it lays out, so bundle both: the
/// system's own fonts are still preferred whenever they are installed.
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn register_fallback_fonts(cx: &mut App) {
    let fonts = vec![
        std::borrow::Cow::Borrowed(
            include_bytes!("../assets/fonts/IBMPlexSans-Regular.ttf").as_slice(),
        ),
        std::borrow::Cow::Borrowed(include_bytes!("../assets/fonts/Lilex-Regular.ttf").as_slice()),
    ];
    if let Err(err) = cx.text_system().add_fonts(fonts) {
        eprintln!("intesomnia: could not register fallback fonts: {err:#}");
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn register_fallback_fonts(_: &mut App) {}

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            register_fallback_fonts(cx);
            gpui_kit::init(cx);
            ui::highlight::register_languages();
            bind_keys(cx);
            set_menus(cx);
            cx.activate(true);
            // One main window: closing it quits, which also saves the workspace.
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            let mut window_size = size(px(1440.), px(900.));
            if let Some(display) = cx.primary_display() {
                let display_size = display.bounds().size;
                window_size.width = window_size.width.min(display_size.width * 0.9);
                window_size.height = window_size.height.min(display_size.height * 0.9);
            }
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    window_size,
                    cx,
                ))),
                window_min_size: Some(size(px(800.), px(500.))),
                app_id: Some("intesomnia".into()),
                ..TitleBar::window_options()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                let view = cx.new(|cx| AppView::new(window, cx));
                let focus = view.focus_handle(cx);
                window.defer(cx, move |window, cx| {
                    if window.focused(cx).is_none() {
                        focus.focus(window, cx);
                    }
                });
                view
            })
            .detach_and_log_err(cx);
        });
}
