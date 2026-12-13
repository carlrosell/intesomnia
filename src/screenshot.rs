//! Offscreen window capture for design review, where the screen itself may
//! be locked or unavailable.
//!
//! ```sh
//! INTESOMNIA_SCREENSHOT=out.png cargo run --release --features screenshot
//! ```
//!
//! Set `INTESOMNIA_SCREENSHOT_SEND=1` to send the selected request first, so
//! the capture shows its response, and `INTESOMNIA_SCREENSHOT_DELAY_MS` to
//! wait longer before capturing (default 1200), and
//! `INTESOMNIA_SCREENSHOT_DIALOG=agents|update` to capture the Connect agent
//! or Software update dialog. The app quits after writing
//! the PNG.

use std::time::Duration;

use gpui_kit::{AnyWindowHandle, App, Entity};

use crate::ui::app::AppView;

pub fn schedule(window: AnyWindowHandle, view: Entity<AppView>, cx: &mut App) {
    let Some(path) = std::env::var_os("INTESOMNIA_SCREENSHOT") else {
        return;
    };
    let send = std::env::var_os("INTESOMNIA_SCREENSHOT_SEND").is_some();
    let delay = std::env::var("INTESOMNIA_SCREENSHOT_DELAY_MS")
        .ok()
        .and_then(|ms| ms.parse().ok())
        .unwrap_or(1200);
    let dialog = std::env::var("INTESOMNIA_SCREENSHOT_DIALOG").ok();
    cx.spawn(async move |cx| {
        let executor = cx.background_executor().clone();
        let timer = |ms| executor.timer(Duration::from_millis(ms));
        timer(delay).await;
        if send {
            window
                .update(cx, |_, window, cx| {
                    view.update(cx, |view, cx| view.send_selected(window, cx))
                })
                .ok();
            timer(4000).await;
        }
        if let Some(dialog) = dialog {
            window
                .update(cx, |_, window, cx| {
                    view.update(cx, |view, cx| view.open_dialog(&dialog, window, cx));
                    // Start the dialog's open animation, then let it finish.
                    window.draw(cx).clear(cx);
                })
                .ok();
            timer(800).await;
        }
        // A locked or sleeping display stops the frame clock, so draw the
        // current state explicitly instead of waiting for the next frame.
        window
            .update(cx, |_, window, cx| window.draw(cx).clear(cx))
            .ok();
        match window.update(cx, |_, window, _| window.render_to_image()) {
            Ok(Ok(image)) => match image.save(&path) {
                Ok(()) => eprintln!("intesomnia: wrote {}", path.to_string_lossy()),
                Err(err) => eprintln!("intesomnia: could not save screenshot: {err}"),
            },
            Ok(Err(err)) => eprintln!("intesomnia: could not render screenshot: {err:#}"),
            Err(err) => eprintln!("intesomnia: window is gone: {err:#}"),
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
}
