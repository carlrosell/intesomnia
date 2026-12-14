//! GPUI's Linux windows are not GTK containers. Keep an offscreen WebKitGTK
//! view in its own GTK process and paint its visible viewport into GPUI.
//! The optional system bindings keep the app and MCP usable without WebKit.
use std::{
    cell::Cell,
    io::{Read, Write},
    process::{Child, Command, Stdio},
    rc::Rc,
    sync::{Arc, mpsc},
};

use anyhow::{Result, ensure};
use gpui_kit::{
    App, InteractiveElement as _, IntoElement, ParentElement as _, RenderImage, Styled as _,
    canvas,
    component::{ActiveTheme as _, Sizable as _, spinner::Spinner},
    div,
    prelude::FluentBuilder as _,
    px,
};

use super::{Kind, document::document};
use crate::http::HttpResponse;

const MAX_EDGE: u32 = 2048;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
struct Viewport {
    width: u32,
    height: u32,
    dark: bool,
}

enum Input {
    Layout(Viewport),
    Scroll(f64, f64),
}

pub(super) struct Frame {
    image: Arc<RenderImage>,
    description: Option<String>,
}

pub(super) struct WebView {
    child: Child,
    input: mpsc::Sender<Input>,
    viewport: Rc<Cell<Viewport>>,
    image: Option<Arc<RenderImage>>,
    pub description: Option<String>,
}

impl WebView {
    pub fn load(
        kind: Kind,
        response: &Arc<HttpResponse>,
    ) -> Option<(Self, async_channel::Receiver<Frame>)> {
        // Only the bundled program is passed on the command line. Send the
        // URL and response over a private pipe, never via argv or a file.
        let mut child = Command::new("/usr/bin/python3")
            .args(["-I", "-c", include_str!("webview.py")])
            // The GPUI canvas supplies logical dimensions and scales the frame.
            .env("GDK_SCALE", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .ok()?;
        let stdin = child.stdin.take()?;
        let stdout = child.stdout.take()?;
        let (input, requests) = mpsc::channel();
        let (frames, output) = async_channel::bounded(1);
        let response = response.clone();
        let view = Self {
            child,
            input,
            viewport: Rc::default(),
            image: None,
            description: None,
        };
        std::thread::Builder::new()
            .name("webkit-preview".into())
            .spawn(move || {
                // Closing the frame channel selects the local renderer.
                let _ = render(kind, &response, stdin, stdout, requests, frames);
            })
            .ok()?;
        Some((view, output))
    }

    pub fn clear(&mut self, cx: &mut App) {
        if let Some(image) = self.image.take() {
            cx.drop_image(image, None);
        }
    }

    pub fn update(&mut self, frame: Frame, cx: &mut App) {
        self.clear(cx);
        self.image = Some(frame.image);
        self.description = frame.description;
    }

    pub fn element(&self) -> impl IntoElement + use<> {
        let viewport = self.viewport.clone();
        let layout = self.input.clone();
        let scroll = self.input.clone();
        let image = self.image.clone();
        div()
            .size_full()
            .relative()
            .on_scroll(move |event, _, _| {
                let delta = event.delta.pixel_delta(px(40.));
                let _ = scroll.send(Input::Scroll(-delta.x.to_f64(), -delta.y.to_f64()));
            })
            .when(image.is_none(), |pane| {
                pane.flex()
                    .items_center()
                    .justify_center()
                    .child(Spinner::new().small())
            })
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, cx| {
                        let size = Viewport {
                            width: (bounds.size.width.to_f64().round() as u32).clamp(1, MAX_EDGE),
                            height: (bounds.size.height.to_f64().round() as u32).clamp(1, MAX_EDGE),
                            dark: cx.theme().mode.is_dark(),
                        };
                        if viewport.replace(size) != size {
                            let _ = layout.send(Input::Layout(size));
                        }
                        if let Some(image) = image {
                            let _ = window.paint_image(
                                bounds,
                                bounds,
                                Default::default(),
                                image,
                                0,
                                false,
                            );
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
    }
}

impl Drop for WebView {
    fn drop(&mut self) {
        // Cancel even an in-flight load when the user switches requests.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn render(
    kind: Kind,
    response: &HttpResponse,
    mut stdin: impl Write,
    mut stdout: impl Read,
    input: mpsc::Receiver<Input>,
    output: async_channel::Sender<Frame>,
) -> Result<()> {
    let (html, format) = document(kind, response.content_type(), &response.body)
        .ok_or_else(|| anyhow::anyhow!("unsupported document"))?;
    let base = (kind == Kind::Html).then_some(&response.url);
    writeln!(stdin, "{}", serde_json::json!([base, html.len()]))?;
    stdin.write_all(html.as_bytes())?;
    drop(html);
    let mut viewport = Viewport::default();
    while let Ok(first) = input.recv() {
        // One frame in flight, combining wheel deltas and keeping only the
        // last size during a resize. Never queue full-page bitmaps.
        let (mut x, mut y) = (0., 0.);
        for event in std::iter::once(first).chain(input.try_iter()) {
            match event {
                Input::Layout(size) => viewport = size,
                Input::Scroll(dx, dy) => {
                    x += dx;
                    y += dy;
                }
            }
        }
        let Viewport {
            width,
            height,
            dark,
        } = viewport;
        if width == 0 || height == 0 {
            continue;
        }
        writeln!(stdin, "{}", serde_json::json!([width, height, dark, x, y]))?;
        stdin.flush()?;
        let mut header = [[0; 4]; 4];
        stdout.read_exact(header.as_flattened_mut())?;
        let [w, h, natural_width, natural_height] = header.map(u32::from_le_bytes);
        ensure!((1..=MAX_EDGE).contains(&w) && (1..=MAX_EDGE).contains(&h));
        let description = if let Some(format) = &format {
            ensure!(natural_width > 0 && natural_height > 0);
            Some(format!("{format} · {natural_width} × {natural_height}"))
        } else {
            None
        };
        let mut pixels = image::RgbaImage::new(w, h);
        stdout.read_exact(&mut pixels)?;
        let image = Arc::new(RenderImage::new([image::Frame::new(pixels)]));
        if output.send_blocking(Frame { image, description }).is_err() {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires WebKitGTK 4.1, PyGObject, and a display (or xvfb-run)"]
    fn webkit_renders_scrolls_and_resizes_without_page_scripts() {
        let response = Arc::new(HttpResponse {
            status: 200,
            reason: "OK".into(),
            version: "HTTP/1.1".into(),
            url: "https://example.invalid/".into(),
            headers: vec![("Content-Type".into(), "text/html".into())],
            body: br#"<style>body{margin:0;background:red;height:1000px}div{background:blue;height:400px}</style>
                <div></div><script>document.body.innerHTML=""</script>"#.to_vec(),
            elapsed: Default::default(),
        });
        let (view, frames) = WebView::load(Kind::Html, &response).unwrap();
        let check = |input, width: usize, color: [u8; 4]| {
            view.input.send(input).unwrap();
            let frame = frames.recv_blocking().unwrap();
            let pixels = frame.image.as_bytes(0).unwrap();
            assert_eq!(pixels.len(), width * 200 * 4);
            assert_eq!(pixels[..4], color);
        };
        let layout = |width| {
            Input::Layout(Viewport {
                width,
                height: 200,
                dark: false,
            })
        };
        check(layout(300), 300, [255, 0, 0, 255]);
        check(Input::Scroll(0., 500.), 300, [0, 0, 255, 255]);
        check(layout(250), 250, [0, 0, 255, 255]);
    }
}
