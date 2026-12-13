//! The request pane: name, method, URL, and tabs for params, body, headers,
//! auth — or query, variables, headers and auth for GraphQL.

use std::rc::Rc;

use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Editor, EditorState, Input, InputEvent, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
    resizable_panel,
    scroll::ScrollableElement as _,
    tab::{Tab, TabBar},
    v_flex, v_resizable,
};
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Subscription, Window, actions, div, prelude::FluentBuilder as _, px, relative,
};

use super::completion::{GraphQlCompletions, SchemaSlot};
use super::kv_editor::{KvEditor, KvEditorEvent};
use super::{gold, graphql_color, method_color};
use crate::curl::looks_like_curl;
use crate::graphql::operation_names;
use crate::model::{AuthKind, BodyKind, METHODS, Request, RequestKind};
use crate::params::{merge_params_from_url, url_with_params};

actions!(intesomnia, [SendRequest]);

pub const CONTEXT: &str = "RequestEditor";

#[derive(Clone, Copy, PartialEq, Eq)]
enum RequestTab {
    Params,
    Body,
    Headers,
    Auth,
    Query,
}

pub enum RequestEditorEvent {
    Changed,
    Send,
    Cancel,
    ImportCurl(String),
    ToggleDocs,
}

pub struct RequestEditor {
    request: Request,
    focus_handle: FocusHandle,
    name: Entity<InputState>,
    url: Entity<InputState>,
    params: Entity<KvEditor>,
    headers: Entity<KvEditor>,
    form: Entity<KvEditor>,
    body: Entity<EditorState>,
    token: Entity<InputState>,
    username: Entity<InputState>,
    password: Entity<InputState>,
    query: Entity<EditorState>,
    variables: Entity<EditorState>,
    tab: RequestTab,
    sending: bool,
    docs_open: bool,
    _body_subscription: Subscription,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<RequestEditorEvent> for RequestEditor {}

impl Focusable for RequestEditor {
    fn focus_handle(&self, _: &gpui_kit::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

fn body_language(kind: BodyKind) -> &'static str {
    match kind {
        BodyKind::Json => "json",
        _ => "text",
    }
}

impl RequestEditor {
    pub fn new(
        request: Request,
        schema: SchemaSlot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input =
            |value: &str, placeholder: &str, window: &mut Window, cx: &mut Context<Self>| {
                let value = value.to_string();
                let placeholder = placeholder.to_string();
                cx.new(|cx| {
                    let mut state = InputState::new(window, cx).placeholder(placeholder);
                    state.set_value(value, window, cx);
                    state
                })
            };
        let name = input(&request.name, "Request name", window, cx);
        let url = input(
            &request.url,
            "https://api.example.com/path — or paste a curl command",
            window,
            cx,
        );
        let token = input(&request.auth.token, "Token", window, cx);
        let username = input(&request.auth.username, "Username", window, cx);
        let password = cx.new(|cx| {
            let mut state = InputState::new(window, cx)
                .placeholder("Password")
                .masked(true);
            state.set_value(request.auth.password.clone(), window, cx);
            state
        });

        let params = cx.new(|cx| {
            KvEditor::new("params", &request.params, "name", "value", window, cx).equals_separator()
        });
        let headers =
            cx.new(|cx| KvEditor::new("headers", &request.headers, "Header", "Value", window, cx));
        let form = cx.new(|cx| {
            KvEditor::new(
                "form",
                &request.body.form,
                "name",
                "value (@path uploads a file)",
                window,
                cx,
            )
            .equals_separator()
        });

        let code_editor =
            |text: &str, language: &str, window: &mut Window, cx: &mut Context<Self>| {
                let text = text.to_string();
                let language = language.to_string();
                cx.new(|cx| {
                    let mut state = EditorState::new(window, cx).language(language);
                    state.set_value(text, window, cx);
                    state
                })
            };
        let body = code_editor(
            &request.body.text,
            body_language(request.body.kind),
            window,
            cx,
        );
        let query = code_editor(&request.graphql.query, "graphql", window, cx);
        query.update(cx, |state, _| {
            state.lsp_mut().completion_provider = Some(Rc::new(GraphQlCompletions { schema }));
        });
        let variables = code_editor(&request.graphql.variables, "json", window, cx);

        let body_subscription = Self::subscribe_body(&body, cx);
        let mut subscriptions = vec![
            cx.subscribe_in(&name, window, |this, state, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.request.name = state.read(cx).value().to_string();
                    cx.emit(RequestEditorEvent::Changed);
                }
            }),
            cx.subscribe_in(&url, window, |this, state, event, window, cx| match event {
                InputEvent::Change => {
                    this.request.url = state.read(cx).value().to_string();
                    let params = merge_params_from_url(&this.request.url, &this.request.params);
                    if params != this.request.params {
                        this.request.params = params.clone();
                        this.params
                            .update(cx, |editor, cx| editor.set_items(&params, window, cx));
                    }
                    cx.emit(RequestEditorEvent::Changed);
                }
                InputEvent::PressEnter { .. } => cx.emit(RequestEditorEvent::Send),
                _ => {}
            }),
            cx.subscribe_in(
                &params,
                window,
                |this, editor, _: &KvEditorEvent, window, cx| {
                    this.request.params = editor.read(cx).items(cx);
                    let url = url_with_params(&this.request.url, &this.request.params);
                    if url != this.request.url {
                        this.request.url = url.clone();
                        this.url
                            .update(cx, |state, cx| state.set_value(url, window, cx));
                    }
                    cx.emit(RequestEditorEvent::Changed);
                },
            ),
            cx.subscribe(&headers, |this, editor, _: &KvEditorEvent, cx| {
                this.request.headers = editor.read(cx).items(cx);
                cx.emit(RequestEditorEvent::Changed);
                cx.notify();
            }),
            cx.subscribe(&form, |this, editor, _: &KvEditorEvent, cx| {
                this.request.body.form = editor.read(cx).items(cx);
                cx.emit(RequestEditorEvent::Changed);
            }),
            cx.subscribe(&query, |this, state, event: &InputEvent, cx| {
                Self::on_code_event(
                    event,
                    cx,
                    |this, cx| {
                        this.request.graphql.query = state.read(cx).value().to_string();
                        this.sync_operation_name();
                    },
                    this,
                )
            }),
            cx.subscribe(&variables, |this, state, event: &InputEvent, cx| {
                Self::on_code_event(
                    event,
                    cx,
                    |this, cx| {
                        this.request.graphql.variables = state.read(cx).value().to_string();
                    },
                    this,
                )
            }),
        ];
        for (state, field) in [(&token, 0u8), (&username, 1), (&password, 2)] {
            subscriptions.push(
                cx.subscribe(
                    state,
                    move |this, state, event: &InputEvent, cx| match event {
                        InputEvent::Change => {
                            let value = state.read(cx).value().to_string();
                            match field {
                                0 => this.request.auth.token = value,
                                1 => this.request.auth.username = value,
                                _ => this.request.auth.password = value,
                            }
                            cx.emit(RequestEditorEvent::Changed);
                        }
                        InputEvent::PressEnter { .. } => cx.emit(RequestEditorEvent::Send),
                        _ => {}
                    },
                ),
            );
        }

        let tab = match request.kind {
            RequestKind::GraphQl => RequestTab::Query,
            RequestKind::Http if request.body.kind != BodyKind::None => RequestTab::Body,
            RequestKind::Http => RequestTab::Params,
        };

        Self {
            request,
            focus_handle: cx.focus_handle(),
            name,
            url,
            params,
            headers,
            form,
            body,
            token,
            username,
            password,
            query,
            variables,
            tab,
            sending: false,
            docs_open: false,
            _body_subscription: body_subscription,
            _subscriptions: subscriptions,
        }
    }

    fn subscribe_body(body: &Entity<EditorState>, cx: &mut Context<Self>) -> Subscription {
        cx.subscribe(body, |this, state, event: &InputEvent, cx| {
            Self::on_code_event(
                event,
                cx,
                |this, cx| {
                    this.request.body.text = state.read(cx).value().to_string();
                },
                this,
            )
        })
    }

    fn on_code_event(
        event: &InputEvent,
        cx: &mut Context<Self>,
        apply: impl FnOnce(&mut Self, &mut Context<Self>),
        this: &mut Self,
    ) {
        match event {
            InputEvent::Change => {
                apply(this, cx);
                cx.emit(RequestEditorEvent::Changed);
            }
            InputEvent::PressEnter {
                secondary: true, ..
            } => cx.emit(RequestEditorEvent::Send),
            _ => {}
        }
    }

    /// Keep `operationName` valid: keep it while the document still defines
    /// it, pick the first operation when there are several, otherwise clear.
    fn sync_operation_name(&mut self) {
        let names = operation_names(&self.request.graphql.query);
        let current = &self.request.graphql.operation_name;
        if !current.is_empty() && names.iter().any(|n| n == current) {
            return;
        }
        self.request.graphql.operation_name = if names.len() > 1 {
            names[0].clone()
        } else {
            String::new()
        };
    }

    pub fn request(&self) -> &Request {
        &self.request
    }

    pub fn set_sending(&mut self, sending: bool, cx: &mut Context<Self>) {
        self.sending = sending;
        cx.notify();
    }

    pub fn set_docs_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.docs_open = open;
        cx.notify();
    }

    pub fn focus_url(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.url.update(cx, |state, cx| state.focus(window, cx));
    }

    fn set_method(&mut self, method: &str, cx: &mut Context<Self>) {
        self.request.method = method.to_string();
        cx.emit(RequestEditorEvent::Changed);
        cx.notify();
    }

    fn set_body_kind(&mut self, kind: BodyKind, window: &mut Window, cx: &mut Context<Self>) {
        let previous = self.request.body.kind;
        self.request.body.kind = kind;
        if body_language(previous) != body_language(kind) {
            let text = self.request.body.text.clone();
            self.body = cx.new(|cx| {
                let mut state = EditorState::new(window, cx).language(body_language(kind));
                state.set_value(text, window, cx);
                state
            });
            self._body_subscription = Self::subscribe_body(&self.body, cx);
        }
        // Body methods: switching from no body to a body on a GET is almost
        // always followed by switching to POST.
        if previous == BodyKind::None && kind != BodyKind::None && self.request.method == "GET" {
            self.request.method = "POST".into();
        }
        cx.emit(RequestEditorEvent::Changed);
        cx.notify();
    }

    fn set_auth_kind(&mut self, kind: AuthKind, cx: &mut Context<Self>) {
        self.request.auth.kind = kind;
        cx.emit(RequestEditorEvent::Changed);
        cx.notify();
    }

    fn prettify(
        &mut self,
        target: &Entity<EditorState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = target.read(cx).value().to_string();
        match serde_json::from_str::<serde_json::Value>(&text) {
            Ok(value) => {
                let pretty = serde_json::to_string_pretty(&value).unwrap_or(text);
                target.update(cx, |state, cx| state.replace_all(pretty, window, cx));
            }
            Err(err) => {
                use gpui_kit::component::WindowExt as _;
                window.push_notification(
                    gpui_kit::component::notification::Notification::error(format!(
                        "Not valid JSON: {err}"
                    )),
                    cx,
                );
            }
        }
    }

    fn on_send(&mut self, _: &SendRequest, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(RequestEditorEvent::Send);
    }

    fn render_url_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let method = self.request.method.clone();
        let is_graphql = self.request.kind == RequestKind::GraphQl;
        let weak = cx.entity().downgrade();
        let focused = self.url.read(cx).focus_handle(cx).is_focused(window);
        let theme = cx.theme();
        let mono = theme.mono_font_family.clone();

        let method_button = Button::new("method")
            .label(method.clone())
            .text_color(method_color(&method, cx))
            .font_family(mono.clone())
            .font_weight(FontWeight::MEDIUM)
            .ghost()
            .small()
            .dropdown_caret(true)
            .dropdown_menu(move |menu, window, _| {
                let mut menu = menu;
                for m in METHODS {
                    menu = menu.item(PopupMenuItem::new(m).checked(m == method).on_click(
                        window.listener_for(&view, move |this, _, _, cx| this.set_method(m, cx)),
                    ));
                }
                menu
            });

        div().px_3().pt_1().pb_3().child(
            h_flex()
                .h(px(40.))
                .pl_1()
                .pr_1()
                .gap_1()
                .items_center()
                .rounded(px(8.))
                .border_1()
                .border_color(if focused {
                    gold(cx).opacity(0.6)
                } else {
                    theme.input
                })
                .bg(theme.input_background())
                .child(method_button)
                .child(div().w(px(1.)).h(px(18.)).bg(theme.border))
                .child(div().flex_1().min_w_0().font_family(mono).child(
                    Input::new(&self.url).small().appearance(false).on_paste(
                        move |item: &ClipboardItem, _, cx| {
                            let Some(text) = item.text() else {
                                return false;
                            };
                            if !looks_like_curl(&text) {
                                return false;
                            }
                            weak.update(cx, |_, cx| cx.emit(RequestEditorEvent::ImportCurl(text)))
                                .is_ok()
                        },
                    ),
                ))
                .when(is_graphql, |this| {
                    this.child(
                        Button::new("docs")
                            .icon(IconName::BookOpen)
                            .label("Docs")
                            .small()
                            .ghost()
                            .toggled(self.docs_open)
                            .tooltip("Schema documentation")
                            .on_click(
                                cx.listener(|_, _, _, cx| cx.emit(RequestEditorEvent::ToggleDocs)),
                            ),
                    )
                })
                .child(if self.sending {
                    Button::new("cancel")
                        .label("Cancel")
                        .small()
                        .danger()
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(RequestEditorEvent::Cancel)))
                } else {
                    Button::new("send")
                        .label("Send")
                        .small()
                        .primary()
                        .font_weight(FontWeight::SEMIBOLD)
                        .tooltip_with_action("Send request", &SendRequest, Some(CONTEXT))
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(RequestEditorEvent::Send)))
                }),
        )
    }

    fn tabs(&self) -> Vec<RequestTab> {
        match self.request.kind {
            RequestKind::GraphQl => vec![RequestTab::Query, RequestTab::Headers, RequestTab::Auth],
            RequestKind::Http => vec![
                RequestTab::Params,
                RequestTab::Body,
                RequestTab::Headers,
                RequestTab::Auth,
            ],
        }
    }

    fn tab_label(&self, tab: RequestTab, cx: &gpui_kit::App) -> SharedString {
        let count = |n: usize| {
            if n > 0 {
                format!(" ({n})")
            } else {
                String::new()
            }
        };
        match tab {
            RequestTab::Params => format!(
                "Params{}",
                count(self.request.params.iter().filter(|p| p.enabled).count())
            )
            .into(),
            RequestTab::Body => match self.request.body.kind {
                BodyKind::None => "Body".into(),
                kind => format!("Body ({})", kind.label()).into(),
            },
            RequestTab::Headers => {
                format!("Headers{}", count(self.headers.read(cx).enabled_count(cx))).into()
            }
            RequestTab::Auth => match self.request.auth.kind {
                AuthKind::None => "Auth".into(),
                kind => format!("Auth ({})", kind.label()).into(),
            },
            RequestTab::Query => "Query".into(),
        }
    }

    fn render_body(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let kind = self.request.body.kind;
        let toolbar = h_flex()
            .gap_2()
            .items_center()
            .child(
                Button::new("body-kind")
                    .label(kind.label())
                    .small()
                    .outline()
                    .dropdown_caret(true)
                    .dropdown_menu(move |menu, window, _| {
                        let mut menu = menu;
                        for option in BodyKind::ALL {
                            menu = menu.item(
                                PopupMenuItem::new(option.label())
                                    .checked(option == kind)
                                    .on_click(window.listener_for(
                                        &view,
                                        move |this, _, window, cx| {
                                            this.set_body_kind(option, window, cx)
                                        },
                                    )),
                            );
                        }
                        menu
                    }),
            )
            .when(kind == BodyKind::Json, |this| {
                this.child(
                    Button::new("format-body")
                        .label("Format")
                        .small()
                        .ghost()
                        .on_click(cx.listener(|this, _, window, cx| {
                            let body = this.body.clone();
                            this.prettify(&body, window, cx)
                        })),
                )
            });

        v_flex()
            .size_full()
            .gap_2()
            .child(toolbar)
            .child(div().flex_1().min_h_0().map(|this| {
                if kind.uses_text() {
                    this.child(Editor::new(&self.body).h(relative(1.)))
                } else if kind.uses_form() {
                    this.child(
                        div()
                            .id("form-scroll")
                            .size_full()
                            .overflow_y_scrollbar()
                            .child(self.form.clone()),
                    )
                } else {
                    this.child(
                        div()
                            .p_4()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("This request has no body. Choose a body type above."),
                    )
                }
            }))
    }

    fn render_auth(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let kind = self.request.auth.kind;
        let field = |label: &'static str, input: &Entity<InputState>| {
            v_flex()
                .gap_1()
                .child(div().text_xs().child(label))
                .child(Input::new(input).small())
        };
        v_flex()
            .gap_3()
            .max_w(px(520.))
            .child(
                h_flex().child(
                    Button::new("auth-kind")
                        .label(kind.label())
                        .small()
                        .outline()
                        .dropdown_caret(true)
                        .dropdown_menu(move |menu, window, _| {
                            let mut menu = menu;
                            for option in AuthKind::ALL {
                                menu = menu.item(
                                    PopupMenuItem::new(option.label())
                                        .checked(option == kind)
                                        .on_click(
                                            window.listener_for(&view, move |this, _, _, cx| {
                                                this.set_auth_kind(option, cx)
                                            }),
                                        ),
                                );
                            }
                            menu
                        }),
                ),
            )
            .map(|this| match kind {
                AuthKind::None => this.child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child("No Authorization header is added. Headers you set still apply."),
                ),
                AuthKind::Bearer => this.child(field("Token", &self.token)),
                AuthKind::Basic => this
                    .child(field("Username", &self.username))
                    .child(field("Password", &self.password)),
            })
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("Use {{ name }} to insert environment variables."),
            )
    }

    fn render_graphql(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let label = |text: &'static str, cx: &Context<Self>| {
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(cx.theme().muted_foreground)
                .child(text)
        };
        v_resizable("graphql-split")
            .child(
                resizable_panel().size(px(320.)).child(
                    v_flex()
                        .size_full()
                        .gap_1()
                        .pb_2()
                        .child(
                            h_flex().justify_end().child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(if self.request.graphql.operation_name.is_empty() {
                                        "Ctrl+Space completes fields".to_string()
                                    } else {
                                        format!(
                                            "operation: {}",
                                            self.request.graphql.operation_name
                                        )
                                    }),
                            ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .child(Editor::new(&self.query).h(relative(1.))),
                        ),
                ),
            )
            .child(
                resizable_panel().child(
                    v_flex()
                        .size_full()
                        .gap_1()
                        .pt_2()
                        .child(
                            h_flex()
                                .justify_between()
                                .child(label("Variables", cx))
                                .child(
                                    Button::new("format-vars")
                                        .label("Format")
                                        .xsmall()
                                        .ghost()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            let variables = this.variables.clone();
                                            this.prettify(&variables, window, cx)
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .child(Editor::new(&self.variables).h(relative(1.))),
                        ),
                ),
            )
    }
}

impl Render for RequestEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs = self.tabs();
        if !tabs.contains(&self.tab) {
            self.tab = tabs[0];
        }
        let selected = tabs.iter().position(|t| *t == self.tab).unwrap_or(0);
        let tab_bar = TabBar::new("request-tabs")
            .underline()
            .small()
            .selected_index(selected)
            .children(
                tabs.iter()
                    .map(|tab| Tab::new().label(self.tab_label(*tab, cx))),
            )
            .on_click(cx.listener(move |this, index: &usize, _, cx| {
                let tabs = this.tabs();
                if let Some(tab) = tabs.get(*index) {
                    this.tab = *tab;
                    cx.notify();
                }
            }));

        let content = match self.tab {
            RequestTab::Params => div()
                .id("params-scroll")
                .size_full()
                .overflow_y_scrollbar()
                .child(self.params.clone())
                .into_any_element(),
            RequestTab::Headers => div()
                .id("headers-scroll")
                .size_full()
                .overflow_y_scrollbar()
                .child(self.headers.clone())
                .into_any_element(),
            RequestTab::Body => self.render_body(cx).into_any_element(),
            RequestTab::Auth => self.render_auth(cx).into_any_element(),
            RequestTab::Query => self.render_graphql(cx).into_any_element(),
        };

        let is_graphql = self.request.kind == RequestKind::GraphQl;
        v_flex()
            .id("request-editor")
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::on_send))
            .size_full()
            .bg(cx.theme().background)
            .child(
                h_flex()
                    .px_3()
                    .pt_3()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(Input::new(&self.name).appearance(false)),
                    )
                    .when(is_graphql, |this| {
                        let color = graphql_color(cx);
                        this.child(
                            div()
                                .flex_shrink_0()
                                .px_1p5()
                                .py_0p5()
                                .rounded(px(4.))
                                .bg(color.opacity(0.12))
                                .text_color(color)
                                .text_size(px(11.))
                                .font_weight(FontWeight::MEDIUM)
                                .child("GraphQL"),
                        )
                    }),
            )
            .child(self.render_url_bar(window, cx))
            .child(div().px_3().child(tab_bar))
            .child(div().flex_1().min_h_0().px_3().pt_3().pb_3().child(content))
    }
}
