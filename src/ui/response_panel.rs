//! The response pane: status line, pretty-printed body and headers.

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
    v_flex,
};
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, Styled as _, Task, Window, div,
    prelude::FluentBuilder as _, px, relative,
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
    Body,
    Headers,
}

pub struct ResponsePanel {
    status: ResponseStatus,
    body: Entity<EditorState>,
    tab: ResponseTab,
    _ticker: Option<Task<()>>,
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
                let selected = match self.tab {
                    ResponseTab::Body => 0,
                    ResponseTab::Headers => 1,
                };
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
                                    .child(Tab::new().label("Body"))
                                    .child(
                                        Tab::new()
                                            .label(format!("Headers {}", response.headers.len())),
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
                                    .label("Copy body")
                                    .xsmall()
                                    .ghost()
                                    .on_click(move |_, window, cx| {
                                        let text = String::from_utf8_lossy(&copy_response.body)
                                            .into_owned();
                                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                                        window.push_notification(
                                            Notification::success("Copied the response body"),
                                            cx,
                                        );
                                    }),
                            ),
                    )
                    .child(div().flex_1().min_h_0().px_2().pt_2().map(|this| {
                        match self.tab {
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
