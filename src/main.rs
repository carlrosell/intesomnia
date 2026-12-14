// GPUI Kit's derive macros name GPUI through this alias.
extern crate gpui_kit as gpui;

mod curl;
mod graphql;
mod http;
mod mcp;
mod model;
mod ops;
mod params;
#[cfg(feature = "screenshot")]
mod screenshot;
mod store;
mod ui;
mod update;

use gpui_kit::component::TitleBar;
use gpui_kit::component::input::ShowCompletions;
use gpui_kit::{
    App, AppContext as _, Bounds, Focusable as _, KeyBinding, Menu, MenuItem, WindowBounds,
    WindowOptions, actions, px, size,
};

use ui::app::{
    self, AppView, CheckForUpdates, CopyAsCurl, DeleteRequest, DuplicateRequest, FocusUrl,
    ImportCurl, NewGraphQlRequest, NewRequest, OpenEnvironment, PasteCurl, ToggleTheme,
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
        KeyBinding::new(key!("a"), app::SelectAllRequests, Some("RequestList")),
        KeyBinding::new("escape", app::ClearRequestSelection, Some("RequestList")),
        KeyBinding::new("delete", DeleteRequest, Some("RequestList")),
        KeyBinding::new("backspace", DeleteRequest, Some("RequestList")),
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
            items: vec![
                MenuItem::action("Check for Updates…", CheckForUpdates),
                MenuItem::separator(),
                MenuItem::action("Quit Intesomnia", Quit),
            ],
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
/// fallbacks GPUI panics on the first text it lays out. Lilex is always
/// registered with the theme fonts; IBM Plex Sans is only needed here.
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn register_fallback_fonts(cx: &mut App) {
    let fonts = vec![std::borrow::Cow::Borrowed(
        include_bytes!("../assets/fonts/IBMPlexSans-Regular.ttf").as_slice(),
    )];
    if let Err(err) = cx.text_system().add_fonts(fonts) {
        eprintln!("intesomnia: could not register fallback fonts: {err:#}");
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn register_fallback_fonts(_: &mut App) {}

/// Serve changes from the MCP server (`intesomnia mcp`) through the window,
/// so agents and the app never overwrite each other's edits.
fn serve_ops(window: gpui_kit::AnyWindowHandle, view: gpui_kit::Entity<AppView>, cx: &mut App) {
    let incoming = match ops::listen() {
        Ok(incoming) => incoming,
        Err(err) => {
            eprintln!("intesomnia: MCP changes will not show live: {err:#}");
            return;
        }
    };
    cx.spawn(async move |cx| {
        while let Ok((op, reply)) = incoming.recv().await {
            let result = window
                .update(cx, |_, window, cx| {
                    view.update(cx, |view, cx| view.apply_external(op, window, cx))
                })
                .map_err(|err| err.to_string())
                .and_then(|result| result.map_err(|err| format!("{err:#}")));
            reply.send(result).ok();
        }
    })
    .detach();
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("mcp") => {
            if let Err(err) = mcp::run() {
                eprintln!("intesomnia mcp: {err:#}");
                std::process::exit(1);
            }
            return;
        }
        Some("--help" | "-h" | "help") => {
            println!(
                "Intesomnia {}\n\nUsage:\n  intesomnia        Open the app\n  intesomnia mcp    Run the MCP server on stdio, for AI agents",
                env!("CARGO_PKG_VERSION")
            );
            return;
        }
        _ => {}
    }
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            register_fallback_fonts(cx);
            ui::register_fonts(cx);
            gpui_kit::init(cx);
            ui::install_theme(cx);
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
            let opened = gpui_kit::open_window(options, cx, |window, cx| {
                let view = cx.new(|cx| AppView::new(window, cx));
                let focus = view.focus_handle(cx);
                window.defer(cx, move |window, cx| {
                    if window.focused(cx).is_none() {
                        focus.focus(window, cx);
                    }
                });
                view
            });
            cx.spawn(async move |cx| match opened.await {
                Ok((window, view)) => cx.update(|cx| {
                    serve_ops(window, view.clone(), cx);
                    #[cfg(feature = "screenshot")]
                    screenshot::schedule(window, view, cx);
                }),
                Err(err) => eprintln!("intesomnia: could not open the window: {err:#}"),
            })
            .detach();
        });
}
