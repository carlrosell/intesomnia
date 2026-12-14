//! Main-thread owner of the WKWebView attached to GPUI's AppKit view.
use std::{
    ffi::{CString, c_char, c_void},
    ptr::NonNull,
    rc::Rc,
};

use async_channel::{Receiver, Sender};
use gpui_kit::{
    Bounds, Pixels, Styled as _, Window, canvas,
    component::{ActiveTheme as _, WindowExt as _},
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use super::{Kind, document::document};
use crate::http::HttpResponse;

unsafe extern "C" {
    fn intesomnia_web_create(
        parent: *mut c_void,
        html: *const u8,
        length: usize,
        base: *const c_char,
        image: i32,
        event: extern "C" fn(*mut c_void, i32, i32),
        context: *mut c_void,
    ) -> *mut c_void;
    fn intesomnia_web_layout(view: *mut c_void, x: f64, y: f64, w: f64, h: f64, dark: i32);
    fn intesomnia_web_destroy(view: *mut c_void);
}

pub(super) struct WebView {
    handle: NonNull<c_void>,
    // Stable callback address until destroy clears the delegate.
    _events: Rc<Sender<(i32, i32)>>,
}

extern "C" fn event(context: *mut c_void, width: i32, height: i32) {
    // SAFETY: WebKit calls only on the main thread while the owner is alive.
    let events = unsafe { &*context.cast::<Sender<(i32, i32)>>() };
    let _ = events.try_send((width, height));
}

pub(super) struct Load {
    pub view: Rc<WebView>,
    pub events: Receiver<(i32, i32)>,
    pub format: Option<String>,
}

fn parent(window: &Window) -> Option<NonNull<c_void>> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::AppKit(handle) => Some(handle.ns_view),
        _ => None,
    }
}

impl WebView {
    pub fn load(window: &Window, kind: Kind, response: &HttpResponse) -> Option<Load> {
        let parent = parent(window)?;
        let (html, format) = document(kind, response.content_type(), &response.body)?;
        let base = CString::new(response.url.as_str()).ok()?;
        let (tx, events) = async_channel::unbounded();
        let tx = Rc::new(tx);
        // SAFETY: The NSView belongs to this window. The bridge copies both
        // strings and retains the returned view until our matching destroy.
        let handle = NonNull::new(unsafe {
            intesomnia_web_create(
                parent.as_ptr(),
                html.as_ptr(),
                html.len(),
                if kind == Kind::Html {
                    base.as_ptr()
                } else {
                    std::ptr::null()
                },
                format.is_some().into(),
                event,
                Rc::as_ptr(&tx).cast_mut().cast(),
            )
        })?;
        let view = Rc::new(Self {
            handle,
            _events: tx,
        });
        Some(Load {
            view,
            events,
            format,
        })
    }

    pub fn hide(&self) {
        self.layout(Bounds::default(), false);
    }

    fn layout(&self, bounds: Bounds<Pixels>, dark: bool) {
        // SAFETY: Rc keeps this main-thread-only view alive during paint.
        unsafe {
            intesomnia_web_layout(
                self.handle.as_ptr(),
                bounds.origin.x.to_f64(),
                bounds.origin.y.to_f64(),
                bounds.size.width.to_f64(),
                bounds.size.height.to_f64(),
                dark.into(),
            );
        }
    }

    pub fn element(self: &Rc<Self>) -> impl gpui_kit::IntoElement + use<> {
        let view = self.clone();
        canvas(
            |_, _, _| (),
            move |bounds, (), window, cx| {
                if window.has_active_dialog(cx) || window.has_active_sheet(cx) {
                    view.hide();
                } else {
                    view.layout(
                        bounds.intersect(&window.content_mask().bounds),
                        cx.theme().mode.is_dark(),
                    );
                }
            },
        )
        .size_full()
    }
}

impl Drop for WebView {
    fn drop(&mut self) {
        // SAFETY: Balance the bridge retain, detaching before _events drops.
        unsafe { intesomnia_web_destroy(self.handle.as_ptr()) }
    }
}
