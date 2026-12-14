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
        #[cfg(target_os = "macos")]
        let capture = {
            // Let the native child lay out after the explicit draw.
            timer(250).await;
            let mut capture = window.update(cx, |_, window, _| window.render_to_image());
            if let Ok(Ok(image)) = &mut capture
                && let Ok(Some(receiver)) =
                    window.update(cx, |_, window, _| native::snapshot(window))
                && let Ok((png, x, y)) = receiver.recv().await
                && let Ok(view) = image::load_from_memory(&png)
            {
                image::imageops::overlay(image, &view.to_rgba8(), x.into(), y.into());
            }
            capture
        };
        #[cfg(not(target_os = "macos"))]
        let capture = window.update(cx, |_, window, _| window.render_to_image());
        match capture {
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

#[cfg(target_os = "macos")]
mod native {
    use std::ffi::c_void;

    use gpui_kit::Window;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    type Snapshot = (Vec<u8>, i32, i32);

    unsafe extern "C" {
        fn intesomnia_web_snapshot(
            parent: *mut c_void,
            done: extern "C" fn(*mut c_void, *const u8, usize, i32, i32),
            context: *mut c_void,
        );
    }

    extern "C" fn done(context: *mut c_void, data: *const u8, len: usize, x: i32, y: i32) {
        // SAFETY: The bridge invokes this exactly once and owns the PNG
        // buffer for the duration of this call only.
        let sender = unsafe { Box::from_raw(context.cast::<async_channel::Sender<Snapshot>>()) };
        if !data.is_null() {
            let bytes = unsafe { std::slice::from_raw_parts(data, len) };
            let _ = sender.try_send((bytes.to_vec(), x, y));
        }
    }

    pub fn snapshot(window: &Window) -> Option<async_channel::Receiver<Snapshot>> {
        let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw()
        else {
            return None;
        };
        let (sender, receiver) = async_channel::bounded::<Snapshot>(1);
        // SAFETY: Called on the main thread with the window's live NSView.
        unsafe {
            intesomnia_web_snapshot(
                handle.ns_view.as_ptr(),
                done,
                Box::into_raw(Box::new(sender)).cast(),
            );
        }
        Some(receiver)
    }
}
