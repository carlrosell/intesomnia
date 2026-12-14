//! Response summary, native and static previews, searchable body and headers.

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod document;
#[cfg(target_os = "linux")]
mod linux;
mod preview;
#[cfg(target_os = "macos")]
mod webview;
use preview::{Kind, Prepared};

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Editor, EditorState},
    notification::Notification,
    scroll::ScrollableElement as _,
    spinner::Spinner,
    tab::{Tab, TabBar},
    text::{TextView, TextViewState},
    v_flex,
};
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, FontWeight, Image, InteractiveElement as _,
    IntoElement, ObjectFit, ParentElement as _, Render, SharedString, Styled as _,
    StyledImage as _, Task, Window, div, img, prelude::FluentBuilder as _, px, relative,
};

use super::{faint, gold, key_cap, mod_key, status_color};
use crate::http::{HttpResponse, format_duration, format_size};

/// Bodies larger than this are cut for display; Copy still copies all of it.
const MAX_DISPLAY_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone)]
pub enum ResponseStatus {
    Idle,
    Loading(Instant),
    Done(Arc<HttpResponse>),
    Failed(SharedString),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ResponseTab {
    Preview,
    Body,
    Headers,
}

enum Preview {
    #[cfg(target_os = "macos")]
    Web {
        view: std::rc::Rc<webview::WebView>,
        description: Option<String>,
    },
    #[cfg(target_os = "linux")]
    WebKit(linux::WebView),
    Loading,
    Failed(String),
    Html(Entity<TextViewState>),
    Image {
        image: Arc<gpui_kit::RenderImage>,
        description: String,
    },
}

pub struct ResponsePanel {
    status: ResponseStatus,
    body: Entity<EditorState>,
    tab: ResponseTab,
    preview: Option<Preview>,
    preview_kind: Option<Kind>,
    task: Option<Task<()>>,
}

impl ResponsePanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let body = cx.new(|cx| EditorState::new(window, cx).language("json"));
        Self {
            status: ResponseStatus::Idle,
            body,
            tab: ResponseTab::Body,
            preview: None,
            preview_kind: None,
            task: None,
        }
    }

    pub fn show(&mut self, status: ResponseStatus, window: &mut Window, cx: &mut Context<Self>) {
        // Dropping the task cancels delivery if another request was selected.
        self.task = None;
        self.preview_kind = None;
        match self.preview.take() {
            Some(Preview::Image { image, .. }) => cx.drop_image(image, Some(window)),
            #[cfg(target_os = "linux")]
            Some(Preview::WebKit(mut view)) => view.clear(cx),
            _ => {}
        }
        match &status {
            ResponseStatus::Done(response) => {
                self.preview_kind = Kind::detect(response.content_type(), &response.body);
                self.tab = if let Some(kind) = self.preview_kind {
                    self.start_preview(kind, response, window, cx);
                    ResponseTab::Preview
                } else {
                    ResponseTab::Body
                };
                let (mut text, language) = match self.preview_kind {
                    Some(Kind::Html) => (
                        preview::decode_html(response.content_type(), &response.body).into_owned(),
                        "text",
                    ),
                    Some(Kind::Raster(Some(_))) => (String::new(), "text"),
                    _ => response.display_body(),
                };
                if text.len() > MAX_DISPLAY_BYTES {
                    let mut cut = MAX_DISPLAY_BYTES;
                    while !text.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    text.truncate(cut);
                    text.push_str("\n\n… truncated for display. Use Copy to get the full body.");
                }
                self.body.update(cx, |state, cx| {
                    state.set_highlighter(language, cx);
                    state.set_value(text, window, cx);
                });
            }
            ResponseStatus::Loading(_) => {
                // Repaint the elapsed time while waiting.
                self.task = Some(cx.spawn_in(window, async move |this, cx| {
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(100))
                            .await;
                        if this.update(cx, |_, cx| cx.notify()).is_err() {
                            break;
                        }
                    }
                }));
            }
            ResponseStatus::Idle | ResponseStatus::Failed(_) => {}
        }
        self.status = status;
        cx.notify();
    }

    fn start_preview(
        &mut self,
        kind: Kind,
        response: &Arc<HttpResponse>,
        _window: &Window,
        cx: &mut Context<Self>,
    ) {
        #[cfg(target_os = "macos")]
        if let Some(load) = webview::WebView::load(_window, kind, response) {
            self.preview = Some(Preview::Web {
                view: load.view,
                description: None,
            });
            let response = response.clone();
            self.task = Some(cx.spawn(async move |this, cx| {
                while let Ok((width, height)) = load.events.recv().await {
                    if width <= 0 || height <= 0 {
                        _ = this.update(cx, |this, cx| {
                            this.static_preview(kind, &response, cx);
                            cx.notify();
                        });
                        break;
                    }
                    if let Some(format) = &load.format {
                        _ = this.update(cx, |this, cx| {
                            if let Some(Preview::Web { description, .. }) = &mut this.preview {
                                *description = Some(format!("{format} · {width} × {height}"));
                                cx.notify();
                            }
                        });
                    }
                }
            }));
            return;
        }
        #[cfg(target_os = "linux")]
        if let Some((view, frames)) = linux::WebView::load(kind, response) {
            self.preview = Some(Preview::WebKit(view));
            let response = response.clone();
            self.task = Some(cx.spawn(async move |this, cx| {
                while let Ok(frame) = frames.recv().await {
                    _ = this.update(cx, |this, cx| {
                        if let Some(Preview::WebKit(view)) = &mut this.preview {
                            view.update(frame, cx);
                            cx.notify();
                        }
                    });
                }
                // The helper exited or rejected the document. Fall back locally.
                _ = this.update(cx, |this, cx| {
                    if let Some(Preview::WebKit(view)) = &mut this.preview {
                        view.clear(cx);
                        this.static_preview(kind, &response, cx);
                        cx.notify();
                    }
                });
            }));
            return;
        }
        self.static_preview(kind, response, cx);
    }

    fn static_preview(&mut self, kind: Kind, response: &Arc<HttpResponse>, cx: &mut Context<Self>) {
        let response = response.clone();
        self.preview = Some(Preview::Loading);
        self.task = Some(cx.spawn(async move |this, cx| {
            let preview = cx
                .background_executor()
                .spawn(
                    async move { preview::prepare(kind, response.content_type(), &response.body) },
                )
                .await;
            _ = this.update(cx, |this, cx| {
                // Start GPUI's asynchronous HTML parser now, even when the
                // window is idle or the user is looking at another tab.
                this.preview = Some(match preview {
                    Ok(Prepared::Html(html)) => {
                        Preview::Html(cx.new(|cx| TextViewState::html(&html, cx)))
                    }
                    Ok(Prepared::Image { image, description }) => {
                        Preview::Image { image, description }
                    }
                    Err(_) if matches!(kind, Kind::Svg | Kind::Raster(_)) => Preview::Failed(
                        "The image is damaged, too large, or in an unsupported format.".into(),
                    ),
                    Err(err) => Preview::Failed(err.to_string()),
                });
                cx.notify();
            });
        }));
    }

    fn render_preview(&self, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let pane = v_flex().size_full().min_h_0().overflow_hidden();
        match &self.preview {
            #[cfg(target_os = "macos")]
            Some(Preview::Web { view, description }) => web_pane(view.element(), description, cx),
            #[cfg(target_os = "linux")]
            Some(Preview::WebKit(view)) => web_pane(view.element(), &view.description, cx),
            Some(Preview::Html(html)) => pane
                .pt_2()
                .gap_2()
                .child(
                    div().flex_1().min_h_0().overflow_hidden().child(
                        TextView::new(html)
                            .link(|_, _| None)
                            .image_source(|_| gpui_kit::ImageSource::Custom(Arc::new(|_, _| None)))
                            .scrollable(true)
                            .selectable(true)
                            .size_full(),
                    ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child("Static HTML · Scripts and external resources are off"),
                ),
            Some(Preview::Image { image, description }) => pane
                .gap_2()
                .child(
                    div().flex_1().min_h_0().w_full().overflow_hidden().child(
                        img(image.clone())
                            .size_full()
                            .object_fit(ObjectFit::ScaleDown),
                    ),
                )
                .child(
                    div()
                        .text_center()
                        .text_xs()
                        .text_color(muted)
                        .child(description.clone()),
                ),
            Some(Preview::Failed(reason)) => pane
                .items_center()
                .justify_center()
                .gap_1()
                .child("Preview unavailable")
                .child(div().text_sm().text_color(muted).child(reason.clone())),
            _ => pane
                .items_center()
                .justify_center()
                .child(Spinner::new().small()),
        }
    }

    fn render_summary(&self, response: &HttpResponse, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let mono = theme.mono_font_family.clone();
        v_flex()
            .gap_1p5()
            .child(
                h_flex()
                    .items_end()
                    .gap_3()
                    .child(
                        div()
                            .font_family(mono.clone())
                            .text_size(px(30.))
                            .line_height(px(32.))
                            .text_color(status_color(response.status, cx))
                            .child(response.status.to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .pb(px(3.))
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .text_size(px(15.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(response.reason.clone()),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .pb(px(3.))
                            .gap_4()
                            .child(readout(format_duration(response.elapsed), cx))
                            .child(readout(format_size(response.body.len()), cx)),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .font_family(mono)
                    .text_size(px(11.5))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(theme.muted_foreground)
                            .child(response.version.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .text_color(faint(cx))
                            .child(response.url.clone()),
                    ),
            )
    }

    fn render_headers(&self, response: &HttpResponse, cx: &mut Context<Self>) -> impl IntoElement {
        let mono = cx.theme().mono_font_family.clone();
        v_flex()
            .id("response-headers")
            .size_full()
            .overflow_y_scrollbar()
            .font_family(mono)
            .text_size(px(12.))
            .children(
                response
                    .headers
                    .iter()
                    .enumerate()
                    .map(|(i, (name, value))| {
                        h_flex()
                            .id(("header-row", i))
                            .gap_4()
                            .py_1p5()
                            .px_1()
                            .items_start()
                            .border_b_1()
                            .border_color(cx.theme().border.opacity(0.6))
                            .child(
                                div()
                                    .w(px(200.))
                                    .flex_shrink_0()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(name.clone()),
                            )
                            .child(div().flex_1().min_w_0().child(value.clone()))
                    }),
            )
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn web_pane(
    view: impl IntoElement,
    description: &Option<String>,
    cx: &Context<ResponsePanel>,
) -> gpui_kit::Div {
    v_flex()
        .size_full()
        .min_h_0()
        .overflow_hidden()
        .gap_2()
        .child(div().flex_1().min_h_0().w_full().child(view))
        .when_some(description.clone(), |pane, caption| {
            pane.child(
                div()
                    .text_center()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(caption),
            )
        })
}

fn clipboard_item(kind: Option<Kind>, response: &HttpResponse) -> ClipboardItem {
    match kind {
        Some(Kind::Raster(Some(format))) => Image::from_bytes(format, response.body.clone()).into(),
        Some(Kind::Html) => ClipboardItem::new_string(
            preview::decode_html(response.content_type(), &response.body).into_owned(),
        ),
        _ => ClipboardItem::new_string(String::from_utf8_lossy(&response.body).into_owned()),
    }
}

/// A measured value with its unit set smaller and quieter: `142` `ms`.
fn readout(value: String, cx: &gpui_kit::App) -> impl IntoElement {
    let (number, unit) = match value.rsplit_once(' ') {
        Some((number, unit)) => (number.to_string(), unit.to_string()),
        None => (value, String::new()),
    };
    h_flex()
        .items_end()
        .gap_1()
        .child(
            div()
                .font_family(cx.theme().mono_font_family.clone())
                .text_size(px(15.))
                .line_height(px(18.))
                .child(number),
        )
        .child(
            div()
                .text_size(px(11.5))
                .line_height(px(16.))
                .text_color(cx.theme().muted_foreground)
                .child(unit),
        )
}

impl Render for ResponsePanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let container = v_flex().size_full().bg(cx.theme().background);
        #[cfg(target_os = "macos")]
        if self.tab != ResponseTab::Preview
            && let Some(Preview::Web { view, .. }) = &self.preview
        {
            view.hide();
        }

        match self.status.clone() {
            ResponseStatus::Idle => container.items_center().justify_center().child(
                v_flex()
                    .items_center()
                    .gap_2()
                    .max_w(px(320.))
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::MEDIUM)
                            .child("No response yet"),
                    )
                    .child(
                        h_flex()
                            .gap_1p5()
                            .items_center()
                            .text_sm()
                            .text_color(muted)
                            .child("Press")
                            .child(key_cap(format!("{}↩", mod_key()), cx))
                            .child("to send this request."),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(faint(cx))
                            .child("Paste a curl command into the URL bar to import it."),
                    ),
            ),
            ResponseStatus::Loading(started) => container.child(
                v_flex().px_4().pt_4().pb_3().gap_1p5().child(
                    h_flex()
                        .items_end()
                        .gap_3()
                        .child(
                            div()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_size(px(30.))
                                .line_height(px(32.))
                                .text_color(faint(cx))
                                .child(format_duration(started.elapsed())),
                        )
                        .child(
                            h_flex()
                                .pb(px(5.))
                                .gap_2()
                                .items_center()
                                .text_sm()
                                .text_color(muted)
                                .child(Spinner::new().xsmall().color(gold(cx)))
                                .child("Waiting for response"),
                        ),
                ),
            ),
            ResponseStatus::Failed(message) => container.child(
                v_flex()
                    .px_4()
                    .pt_4()
                    .gap_3()
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(cx.theme().danger)
                            .child("Request failed"),
                    )
                    .child(
                        div()
                            .p_3()
                            .rounded(cx.theme().radius)
                            .border_1()
                            .border_color(cx.theme().danger.opacity(0.35))
                            .bg(cx.theme().danger.opacity(0.06))
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_size(px(12.))
                            .child(message),
                    ),
            ),
            ResponseStatus::Done(response) => {
                let kind = self.preview_kind;
                let copy_image = matches!(kind, Some(Kind::Raster(Some(_))));
                let tabs: &[_] = if kind.is_none() {
                    &[ResponseTab::Body, ResponseTab::Headers]
                } else if copy_image {
                    &[ResponseTab::Preview, ResponseTab::Headers]
                } else {
                    &[
                        ResponseTab::Preview,
                        ResponseTab::Body,
                        ResponseTab::Headers,
                    ]
                };
                let selected = tabs.iter().position(|tab| *tab == self.tab).unwrap_or(0);
                let copy_response = response.clone();
                container
                    .child(
                        div()
                            .px_4()
                            .pt_4()
                            .pb_3()
                            .child(self.render_summary(&response, cx)),
                    )
                    .child(
                        h_flex()
                            .px_4()
                            .justify_between()
                            .items_center()
                            .child(
                                TabBar::new("response-tabs")
                                    .underline()
                                    .small()
                                    .selected_index(selected)
                                    .children(tabs.iter().map(|tab| {
                                        Tab::new().label(match tab {
                                            ResponseTab::Preview => "Preview".to_string(),
                                            ResponseTab::Body => "Body".to_string(),
                                            ResponseTab::Headers => {
                                                format!("Headers {}", response.headers.len())
                                            }
                                        })
                                    }))
                                    .on_click(cx.listener(move |this, index: &usize, _, cx| {
                                        this.tab = tabs[*index];
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("copy-body")
                                    .icon(IconName::Copy)
                                    .label(if copy_image {
                                        "Copy image"
                                    } else {
                                        "Copy body"
                                    })
                                    .xsmall()
                                    .ghost()
                                    .on_click(move |_, window, cx| {
                                        cx.write_to_clipboard(clipboard_item(kind, &copy_response));
                                        window.push_notification(
                                            Notification::success("Copied the response body"),
                                            cx,
                                        );
                                    }),
                            ),
                    )
                    .child(div().flex_1().min_h_0().px_2().pt_2().map(|this| {
                        match self.tab {
                            ResponseTab::Preview => this
                                .px_4()
                                .pb_4()
                                .overflow_hidden()
                                .child(self.render_preview(cx)),
                            ResponseTab::Body => this.child(
                                Editor::new(&self.body)
                                    .readonly(true)
                                    .bordered(false)
                                    .h(relative(1.)),
                            ),
                            ResponseTab::Headers => {
                                this.px_4().child(self.render_headers(&response, cx))
                            }
                        }
                    }))
            }
        }
    }
}
