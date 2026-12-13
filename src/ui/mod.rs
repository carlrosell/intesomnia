pub mod app;
pub mod completion;
pub mod highlight;
pub mod kv_editor;
pub mod request_editor;
pub mod response_panel;
pub mod schema_docs;
pub mod updates;

use gpui_kit::component::{ActiveTheme as _, Theme, ThemeRegistry};
use gpui_kit::{
    App, Div, FontWeight, Hsla, ParentElement as _, SharedString, Styled as _, div, px, rgb,
};

use crate::model::{Request, RequestKind};

const THEME_SET: &str = include_str!("../../assets/themes/intesomnia.json");
const DARK_THEME: &str = "Intesomnia Small Hours";
const LIGHT_THEME: &str = "Intesomnia First Light";

/// Fonts the theme names. They are bundled so the app looks the same on
/// every machine, whatever is installed.
pub fn register_fonts(cx: &mut App) {
    let fonts = vec![
        include_bytes!("../../assets/fonts/InstrumentSans-Regular.ttf").as_slice(),
        include_bytes!("../../assets/fonts/InstrumentSans-Medium.ttf").as_slice(),
        include_bytes!("../../assets/fonts/InstrumentSans-SemiBold.ttf").as_slice(),
        include_bytes!("../../assets/fonts/InstrumentSans-Bold.ttf").as_slice(),
        include_bytes!("../../assets/fonts/Lilex-Regular.ttf").as_slice(),
        include_bytes!("../../assets/fonts/Lilex-Medium.ttf").as_slice(),
    ]
    .into_iter()
    .map(std::borrow::Cow::Borrowed)
    .collect();
    if let Err(err) = cx.text_system().add_fonts(fonts) {
        eprintln!("intesomnia: could not register bundled fonts: {err:#}");
    }
}

/// Registers the Intesomnia light and dark themes so `Theme::change` loads
/// them instead of the stock ones.
pub fn install_theme(cx: &mut App) {
    let registry = ThemeRegistry::global_mut(cx);
    if let Err(err) = registry.load_themes_from_str(THEME_SET) {
        eprintln!("intesomnia: could not load the bundled theme: {err:#}");
        return;
    }
    let themes = registry.themes();
    let (Some(dark), Some(light)) = (
        themes.get(DARK_THEME).cloned(),
        themes.get(LIGHT_THEME).cloned(),
    ) else {
        return;
    };
    Theme::update(cx, |theme| {
        theme.dark_theme = dark;
        theme.light_theme = light;
    });
}

fn is_dark(cx: &App) -> bool {
    cx.theme().mode.is_dark()
}

fn pick(cx: &App, dark: u32, light: u32) -> Hsla {
    rgb(if is_dark(cx) { dark } else { light }).into()
}

/// Color is reserved for meaning: request methods and response status.
/// Everything else in the interface stays ink and paper.
pub fn method_color(method: &str, cx: &App) -> Hsla {
    match method {
        "GET" => pick(cx, 0x5DDDA0, 0x0F9A63),
        "POST" => pick(cx, 0xFFA474, 0xD2602A),
        "PUT" => pick(cx, 0x74B9FF, 0x2370D6),
        "PATCH" => pick(cx, 0xB9A2FF, 0x6E4FD8),
        "DELETE" => pick(cx, 0xFF7088, 0xD1334F),
        _ => pick(cx, 0x6FD3DF, 0x0B8796),
    }
}

pub fn graphql_color(cx: &App) -> Hsla {
    pick(cx, 0xF59AD9, 0xB8338F)
}

pub fn status_color(status: u16, cx: &App) -> Hsla {
    match status {
        200..=299 => method_color("GET", cx),
        300..=399 => method_color("PUT", cx),
        400..=499 => method_color("POST", cx),
        _ => method_color("DELETE", cx),
    }
}

/// Sodium gold, the signature color: the brand mark and the Send button.
pub fn gold(cx: &App) -> Hsla {
    pick(cx, 0xF2C14E, 0xC8961E)
}

/// A raised surface one step above the canvas: selected rows, key caps.
pub fn raised(cx: &App) -> Hsla {
    pick(cx, 0x232938, 0xEDEFF4)
}

/// Text that should recede further than `muted_foreground`.
pub fn faint(cx: &App) -> Hsla {
    pick(cx, 0x5F6779, 0x8C93A3)
}

/// The short label and color shown before a request's name.
pub fn method_label(request: &Request, cx: &App) -> (SharedString, Hsla) {
    match request.kind {
        RequestKind::GraphQl => ("GQL".into(), graphql_color(cx)),
        RequestKind::Http => {
            let label = match request.method.as_str() {
                "DELETE" => "DEL".to_string(),
                "OPTIONS" => "OPT".to_string(),
                other => other.to_string(),
            };
            (label.into(), method_color(&request.method, cx))
        }
    }
}

/// `⌘` on macOS, `Ctrl+` elsewhere, for shortcut hints.
pub fn mod_key() -> &'static str {
    if cfg!(target_os = "macos") {
        "⌘"
    } else {
        "Ctrl+"
    }
}

/// A small key cap for shortcut hints in empty states and footers.
pub fn key_cap(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .px(px(5.))
        .py(px(1.))
        .rounded(px(4.))
        .border_1()
        .border_color(cx.theme().border)
        .bg(raised(cx))
        .text_size(px(11.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}
