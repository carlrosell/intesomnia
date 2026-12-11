//! The response pane: status line, pretty-printed body and headers.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Editor, EditorState},
    scroll::ScrollableElement as _,
    spinner::Spinner,
    tab::{Tab, TabBar},
    v_flex,
};
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, FontWeight, Hsla, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, Styled as _, Task, Window, div,
    prelude::FluentBuilder as _, px, relative,
};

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
    Body,
    Headers,
}

pub struct ResponsePanel {
    status: ResponseStatus,
    body: Entity<EditorState>,
    tab: ResponseTab,
    _ticker: Option<Task<()>>,
}

pub fn status_color(status: u16, cx: &gpui_kit::App) -> Hsla {
    let theme = cx.theme();
    match status {
        200..=299 => theme.green,
        300..=399 => theme.blue,
        400..=499 => super::amber(cx),
        _ => theme.red,
    }
}

impl ResponsePanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let body = cx.new(|cx| EditorState::new(window, cx).language("json"));
        Self {
            status: ResponseStatus::Idle,
            body,
            tab: ResponseTab::Body,
            _ticker: None,
        }
    }

    pub fn show(&mut self, status: ResponseStatus, window: &mut Window, cx: &mut Context<Self>) {
        self._ticker = None;
        match &status {
            ResponseStatus::Done(response) => {
                let (mut text, language) = response.display_body();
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
                self._ticker = Some(cx.spawn_in(window, async move |this, cx| {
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

    fn render_summary(&self, response: &HttpResponse, cx: &mut Context<Self>) -> impl IntoElement {
        let color = status_color(response.status, cx);
        let pill = |text: String, cx: &Context<Self>| {
            div()
                .px_2()
                .py_0p5()
                .rounded(cx.theme().radius)
                .bg(cx.theme().muted)
                .text_xs()
                .child(text)
        };
        h_flex()
            .gap_2()
            .items_center()
            .child(
                div()
                    .px_2()
                    .py_0p5()
                    .rounded(cx.theme().radius)
                    .bg(color.opacity(0.18))
                    .text_color(color)
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .child(format!("{} {}", response.status, response.reason)),
            )
            .child(pill(format_duration(response.elapsed), cx))
            .child(pill(format_size(response.body.len()), cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("{} {}", response.version, response.url)),
            )
    }

    fn render_headers(&self, response: &HttpResponse, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .id("response-headers")
            .size_full()
            .overflow_y_scrollbar()
            .children(
                response
                    .headers
                    .iter()
                    .enumerate()
                    .map(|(i, (name, value))| {
                        h_flex()
                            .id(("header-row", i))
                            .gap_3()
                            .py_1()
                            .px_2()
                            .items_start()
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .child(
                                div()
                                    .w(px(200.))
                                    .flex_shrink_0()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(cx.theme().muted_foreground)
                                    .child(name.clone()),
                            )
                            .child(div().flex_1().min_w_0().text_xs().child(value.clone()))
                    }),
            )
    }
}

impl Render for ResponsePanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let container = v_flex().size_full().bg(cx.theme().background);

        match self.status.clone() {
            ResponseStatus::Idle => container.items_center().justify_center().gap_2().child(
                v_flex()
                    .items_center()
                    .gap_2()
                    .text_color(muted)
                    .child(gpui_kit::component::Icon::new(IconName::Inbox).size_8())
                    .child(div().text_sm().child("Send a request to see the response"))
                    .child(
                        div()
                            .text_xs()
                            .child("Tip: paste a curl command into the URL bar"),
                    ),
            ),
            ResponseStatus::Loading(started) => container.items_center().justify_center().child(
                v_flex()
                    .items_center()
                    .gap_2()
                    .text_color(muted)
                    .child(Spinner::new().large())
                    .child(div().text_sm().child(format!(
                        "Waiting for response… {}",
                        format_duration(started.elapsed())
                    ))),
            ),
            ResponseStatus::Failed(message) => container.p_4().gap_2().child(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(cx.theme().radius)
                    .border_1()
                    .border_color(cx.theme().danger.opacity(0.5))
                    .bg(cx.theme().danger.opacity(0.08))
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .text_color(cx.theme().danger)
                            .child("Request failed"),
                    )
                    .child(div().text_sm().child(message)),
            ),
            ResponseStatus::Done(response) => {
                let selected = match self.tab {
                    ResponseTab::Body => 0,
                    ResponseTab::Headers => 1,
                };
                let copy_response = response.clone();
                container
                    .child(
                        div()
                            .px_3()
                            .pt_3()
                            .pb_2()
                            .child(self.render_summary(&response, cx)),
                    )
                    .child(
                        h_flex()
                            .px_3()
                            .justify_between()
                            .items_center()
                            .child(
                                TabBar::new("response-tabs")
                                    .underline()
                                    .small()
                                    .selected_index(selected)
                                    .child(Tab::new().label("Body"))
                                    .child(
                                        Tab::new()
                                            .label(format!("Headers ({})", response.headers.len())),
                                    )
                                    .on_click(cx.listener(|this, index: &usize, _, cx| {
                                        this.tab = if *index == 0 {
                                            ResponseTab::Body
                                        } else {
                                            ResponseTab::Headers
                                        };
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("copy-body")
                                    .icon(IconName::Copy)
                                    .label("Copy")
                                    .xsmall()
                                    .ghost()
                                    .on_click(move |_, _, cx| {
                                        let text = String::from_utf8_lossy(&copy_response.body)
                                            .into_owned();
                                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                                    }),
                            ),
                    )
                    .child(div().flex_1().min_h_0().p_3().map(|this| match self.tab {
                        ResponseTab::Body => {
                            this.child(Editor::new(&self.body).readonly(true).h(relative(1.)))
                        }
                        ResponseTab::Headers => this.child(self.render_headers(&response, cx)),
                    }))
            }
        }
    }
}
