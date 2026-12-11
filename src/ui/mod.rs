pub mod app;
pub mod completion;
pub mod highlight;
pub mod kv_editor;
pub mod request_editor;
pub mod response_panel;
pub mod schema_docs;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{App, Hsla, SharedString};

use crate::model::{Request, RequestKind};

/// Yellow on dark backgrounds, the theme's amber on light ones where plain
/// yellow is hard to read.
pub fn amber(cx: &App) -> Hsla {
    let theme = cx.theme();
    if theme.mode.is_dark() {
        theme.yellow
    } else {
        theme.warning
    }
}

pub fn method_color(method: &str, cx: &App) -> Hsla {
    let theme = cx.theme();
    match method {
        "GET" => theme.green,
        "POST" => amber(cx),
        "PUT" => theme.blue,
        "PATCH" => theme.magenta,
        "DELETE" => theme.red,
        _ => theme.cyan,
    }
}

/// The short label and color shown before a request's name.
pub fn method_label(request: &Request, cx: &App) -> (SharedString, Hsla) {
    match request.kind {
        RequestKind::GraphQl => ("GQL".into(), cx.theme().magenta),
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
