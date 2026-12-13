//! The main window: title bar, request sidebar, request editor, response and
//! GraphQL docs, plus the curl import and environment dialogs.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, Theme, ThemeMode, TitleBar, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex, h_resizable,
    input::{Editor, EditorState, Input, InputEvent, InputState},
    menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem},
    notification::Notification,
    resizable_panel,
    scroll::ScrollableElement as _,
    v_flex,
};
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, FocusHandle, Focusable, FontFeatures,
    FontWeight, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window,
    actions, div, prelude::FluentBuilder as _, px, relative,
};
use uuid::Uuid;

use super::completion::SchemaSlot;
use super::kv_editor::{KvEditor, KvEditorEvent};
use super::request_editor::{RequestEditor, RequestEditorEvent};
use super::response_panel::{ResponsePanel, ResponseStatus};
use super::schema_docs::{SchemaDocs, SchemaDocsEvent, SchemaState};
use super::updates::{self, Updates};
use super::{faint, gold, key_cap, method_label, mod_key, raised};
use crate::curl;
use crate::graphql::{Schema, introspection_request};
use crate::http;
use crate::model::{Request, RequestKind, Workspace};
use crate::ops::{self, Op};
use crate::params::interpolate;
use crate::store;

actions!(
    intesomnia,
    [
        NewRequest,
        NewGraphQlRequest,
        PasteCurl,
        ImportCurl,
        OpenEnvironment,
        ToggleTheme,
        DuplicateRequest,
        DeleteRequest,
        CopyAsCurl,
        FocusUrl,
        CheckForUpdates,
    ]
);

pub const CONTEXT: &str = "Workspace";

pub struct AppView {
    workspace: Workspace,
    focus_handle: FocusHandle,
    editor: Option<Entity<RequestEditor>>,
    response: Entity<ResponsePanel>,
    docs: Entity<SchemaDocs>,
    docs_open: bool,
    schema_slot: SchemaSlot,
    schemas: HashMap<String, Arc<Schema>>,
    schema_fetching: Option<String>,
    responses: HashMap<Uuid, ResponseStatus>,
    in_flight: HashMap<Uuid, tokio::task::AbortHandle>,
    filter: Entity<InputState>,
    filter_text: String,
    environment: Entity<KvEditor>,
    updates: Entity<Updates>,
    save_task: Option<Task<()>>,
    editor_subscription: Option<Subscription>,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for AppView {
    fn focus_handle(&self, _: &gpui_kit::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl AppView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let workspace = store::load();
        let dark = workspace.dark_mode.unwrap_or(true);
        Theme::change(
            if dark {
                ThemeMode::Dark
            } else {
                ThemeMode::Light
            },
            Some(window),
            cx,
        );

        let response = cx.new(|cx| ResponsePanel::new(window, cx));
        let docs = cx.new(|cx| SchemaDocs::new(window, cx));
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter requests"));
        let environment = cx.new(|cx| {
            KvEditor::new(
                "env",
                &workspace.environment,
                "variable",
                "value",
                window,
                cx,
            )
            .equals_separator()
        });

        let updates = cx.new(Updates::new);

        let subscriptions = vec![
            cx.observe(&updates, |_, _, cx| cx.notify()),
            cx.subscribe(&filter, |this, state, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.filter_text = state.read(cx).value().to_string();
                    cx.notify();
                }
            }),
            cx.subscribe(&environment, |this, editor, _: &KvEditorEvent, cx| {
                this.workspace.environment = editor.read(cx).items(cx);
                this.schedule_save(cx);
            }),
            cx.subscribe_in(
                &docs,
                window,
                |this, _, event: &SchemaDocsEvent, window, cx| match event {
                    SchemaDocsEvent::Fetch => this.fetch_schema(window, cx),
                    SchemaDocsEvent::Close => this.set_docs_open(false, cx),
                },
            ),
            cx.on_app_quit(|this, _| {
                ops::remove_socket();
                if let Err(err) = store::save(&this.workspace) {
                    eprintln!("intesomnia: failed to save workspace: {err:#}");
                }
                async {}
            }),
        ];

        let mut this = Self {
            workspace,
            focus_handle: cx.focus_handle(),
            editor: None,
            response,
            docs,
            docs_open: false,
            schema_slot: Rc::new(RefCell::new(None)),
            schemas: HashMap::new(),
            schema_fetching: None,
            responses: HashMap::new(),
            in_flight: HashMap::new(),
            filter,
            filter_text: String::new(),
            environment,
            updates,
            save_task: None,
            editor_subscription: None,
            _subscriptions: subscriptions,
        };
        let selected = this
            .workspace
            .selected
            .filter(|id| this.workspace.request(*id).is_some())
            .or_else(|| this.workspace.requests.first().map(|r| r.id));
        if let Some(id) = selected {
            this.select(id, window, cx);
        }
        this
    }

    fn selected_id(&self) -> Option<Uuid> {
        self.workspace.selected
    }

    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        self.save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(400))
                .await;
            let Ok(workspace) = this.read_with(cx, |this, _| this.workspace.clone()) else {
                return;
            };
            let result = cx
                .background_executor()
                .spawn(async move { store::save(&workspace) })
                .await;
            if let Err(err) = result {
                eprintln!("intesomnia: failed to save workspace: {err:#}");
            }
        }));
    }

    fn select(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(request) = self.workspace.request(id).cloned() else {
            return;
        };
        self.workspace.selected = Some(id);
        let editor =
            cx.new(|cx| RequestEditor::new(request.clone(), self.schema_slot.clone(), window, cx));
        editor.update(cx, |editor, cx| {
            editor.set_sending(self.in_flight.contains_key(&id), cx);
            editor.set_docs_open(self.docs_open, cx);
        });
        self.editor_subscription = Some(cx.subscribe_in(&editor, window, Self::on_editor_event));
        self.editor = Some(editor);
        let status = self
            .responses
            .get(&id)
            .cloned()
            .unwrap_or(ResponseStatus::Idle);
        self.response
            .update(cx, |panel, cx| panel.show(status, window, cx));
        self.sync_schema(window, cx);
        self.schedule_save(cx);
        cx.notify();
    }

    fn current_request(&self) -> Option<&Request> {
        self.selected_id().and_then(|id| self.workspace.request(id))
    }

    fn schema_key(&self, request: &Request) -> String {
        interpolate(request.url.trim(), &self.workspace.environment)
    }

    /// Point completion and docs at the schema for the selected request,
    /// fetching it on first use.
    fn sync_schema(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(request) = self.current_request().cloned() else {
            return;
        };
        if request.kind != RequestKind::GraphQl {
            self.docs_open = false;
            return;
        }
        let key = self.schema_key(&request);
        let schema = self.schemas.get(&key).cloned();
        *self.schema_slot.borrow_mut() = schema.clone();
        let fetching = self.schema_fetching.as_deref() == Some(key.as_str());
        self.docs.update(cx, |docs, cx| {
            docs.set_state(
                match (schema, fetching) {
                    (Some(schema), _) => SchemaState::Loaded(schema),
                    (None, true) => SchemaState::Loading,
                    (None, false) => SchemaState::Empty,
                },
                cx,
            )
        });
        if !self.schemas.contains_key(&key) && !fetching && url::Url::parse(&key).is_ok() {
            self.fetch_schema(window, cx);
        }
    }

    fn set_docs_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.docs_open = open;
        if let Some(editor) = &self.editor {
            editor.update(cx, |editor, cx| editor.set_docs_open(open, cx));
        }
        cx.notify();
    }

    fn on_editor_event(
        &mut self,
        editor: &Entity<RequestEditor>,
        event: &RequestEditorEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            RequestEditorEvent::Changed => {
                let request = editor.read(cx).request().clone();
                let url_changed = self
                    .workspace
                    .request(request.id)
                    .is_some_and(|old| old.url != request.url);
                if let Some(slot) = self.workspace.request_mut(request.id) {
                    *slot = request.clone();
                }
                if url_changed && request.kind == RequestKind::GraphQl {
                    let key = self.schema_key(&request);
                    *self.schema_slot.borrow_mut() = self.schemas.get(&key).cloned();
                    let state = match self.schemas.get(&key) {
                        Some(schema) => SchemaState::Loaded(schema.clone()),
                        None => SchemaState::Empty,
                    };
                    self.docs.update(cx, |docs, cx| docs.set_state(state, cx));
                }
                self.schedule_save(cx);
                cx.notify();
            }
            RequestEditorEvent::Send => self.send(window, cx),
            RequestEditorEvent::Cancel => {
                if let Some(id) = self.selected_id()
                    && let Some(handle) = self.in_flight.remove(&id)
                {
                    handle.abort();
                }
            }
            RequestEditorEvent::ImportCurl(text) => {
                let text = text.clone();
                self.import_curl_into_current(&text, window, cx);
            }
            RequestEditorEvent::ToggleDocs => {
                let open = !self.docs_open;
                self.set_docs_open(open, cx);
                if open && self.docs.read(cx).is_empty() {
                    self.fetch_schema(window, cx);
                }
            }
        }
    }

    fn set_response(
        &mut self,
        id: Uuid,
        status: ResponseStatus,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let loading = matches!(status, ResponseStatus::Loading(_));
        self.responses.insert(id, status.clone());
        if self.selected_id() == Some(id) {
            self.response
                .update(cx, |panel, cx| panel.show(status, window, cx));
            if let Some(editor) = &self.editor {
                editor.update(cx, |editor, cx| editor.set_sending(loading, cx));
            }
        }
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = &self.editor else { return };
        let request = editor.read(cx).request().clone();
        let id = request.id;
        let prepared = match http::prepare(&request, &self.workspace.environment) {
            Ok(prepared) => prepared,
            Err(err) => {
                self.set_response(
                    id,
                    ResponseStatus::Failed(format!("{err:#}").into()),
                    window,
                    cx,
                );
                return;
            }
        };
        if let Some(previous) = self.in_flight.remove(&id) {
            previous.abort();
        }
        let handle = http::send(prepared);
        self.in_flight.insert(id, handle.abort_handle());
        self.set_response(id, ResponseStatus::Loading(Instant::now()), window, cx);

        cx.spawn_in(window, async move |this, cx| {
            let result = handle.await;
            this.update_in(cx, |this, window, cx| {
                let status = match result {
                    Ok(Ok(response)) => ResponseStatus::Done(Arc::new(response)),
                    Ok(Err(err)) => ResponseStatus::Failed(format!("{err:#}").into()),
                    Err(err) if err.is_cancelled() => {
                        ResponseStatus::Failed("Request cancelled".into())
                    }
                    Err(err) => ResponseStatus::Failed(err.to_string().into()),
                };
                this.in_flight.remove(&id);
                this.set_response(id, status, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Sends the selected request, for the offscreen screenshot mode.
    #[cfg(feature = "screenshot")]
    pub fn send_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.send(window, cx);
    }

    /// Apply a change from the MCP server, so an agent's edits show up here
    /// and are saved with everything else. Returns the resulting workspace.
    pub fn apply_external(
        &mut self,
        op: Op,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<Workspace> {
        match op {
            Op::Snapshot => return Ok(self.workspace.clone()),
            Op::PutRequest { request } => {
                let id = request.id;
                let added = self.workspace.request(id).is_none();
                let name = request.name.clone();
                ops::apply(&mut self.workspace, Op::PutRequest { request })?;
                // Rebuild the editor when it shows this request, so it shows
                // the new version.
                if self.selected_id() == Some(id) || self.editor.is_none() {
                    self.select(id, window, cx);
                }
                if added {
                    window.push_notification(
                        Notification::info(format!("An agent added “{name}”")),
                        cx,
                    );
                }
            }
            Op::DeleteRequest { id } => {
                if self.workspace.request(id).is_none() {
                    anyhow::bail!("No request with id {id}");
                }
                self.delete_request(id, window, cx);
            }
            Op::SetEnvironment { environment } => {
                self.workspace.environment = environment.clone();
                self.environment
                    .update(cx, |editor, cx| editor.set_items(&environment, window, cx));
            }
        }
        self.schedule_save(cx);
        cx.notify();
        Ok(self.workspace.clone())
    }

    /// Opens a dialog by name, for the offscreen screenshot mode.
    #[cfg(feature = "screenshot")]
    pub fn open_dialog(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        match name {
            "agents" => self.open_agents_dialog(window, cx),
            "update" => self.open_updates(false, window, cx),
            other => eprintln!("intesomnia: unknown dialog {other}"),
        }
    }

    fn fetch_schema(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(request) = self.current_request().cloned() else {
            return;
        };
        if request.kind != RequestKind::GraphQl {
            return;
        }
        let key = self.schema_key(&request);
        let introspection = introspection_request(&request);
        let prepared = match http::prepare(&introspection, &self.workspace.environment) {
            Ok(prepared) => prepared,
            Err(err) => {
                self.docs.update(cx, |docs, cx| {
                    docs.set_state(SchemaState::Failed(format!("{err:#}").into()), cx)
                });
                return;
            }
        };
        self.schema_fetching = Some(key.clone());
        self.docs
            .update(cx, |docs, cx| docs.set_state(SchemaState::Loading, cx));
        let handle = http::send(prepared);
        cx.spawn_in(window, async move |this, cx| {
            let result = handle.await;
            let parsed = match result {
                Ok(Ok(response)) => serde_json::from_slice::<serde_json::Value>(&response.body)
                    .map_err(|err| {
                        anyhow::anyhow!(
                            "Introspection returned HTTP {} with a body that is not JSON: {err}",
                            response.status
                        )
                    })
                    .and_then(|json| Schema::from_introspection(&json)),
                Ok(Err(err)) => Err(err),
                Err(err) => Err(anyhow::anyhow!(err.to_string())),
            };
            this.update_in(cx, |this, _, cx| {
                if this.schema_fetching.as_deref() == Some(key.as_str()) {
                    this.schema_fetching = None;
                }
                let current_key = this.current_request().map(|r| this.schema_key(r));
                let is_current = current_key.as_deref() == Some(key.as_str());
                match parsed {
                    Ok(schema) => {
                        let schema = Arc::new(schema);
                        this.schemas.insert(key.clone(), schema.clone());
                        if is_current {
                            *this.schema_slot.borrow_mut() = Some(schema.clone());
                            this.docs.update(cx, |docs, cx| {
                                docs.set_state(SchemaState::Loaded(schema), cx)
                            });
                        }
                    }
                    Err(err) => {
                        if is_current {
                            this.docs.update(cx, |docs, cx| {
                                docs.set_state(SchemaState::Failed(format!("{err:#}").into()), cx)
                            });
                        }
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn add_request(&mut self, request: Request, window: &mut Window, cx: &mut Context<Self>) {
        let id = request.id;
        let index = self
            .selected_id()
            .and_then(|sel| self.workspace.requests.iter().position(|r| r.id == sel))
            .map(|i| i + 1)
            .unwrap_or(self.workspace.requests.len());
        self.workspace.requests.insert(index, request);
        self.select(id, window, cx);
        if let Some(editor) = &self.editor {
            editor.update(cx, |editor, cx| editor.focus_url(window, cx));
        }
    }

    fn import_curl_into_current(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.selected_id() else {
            self.import_curl_as_new(text, window, cx);
            return;
        };
        match curl::parse_curl(text) {
            Ok((mut request, _)) => {
                request.id = id;
                if let Some(slot) = self.workspace.request_mut(id) {
                    *slot = request;
                }
                self.responses.remove(&id);
                self.select(id, window, cx);
                window.push_notification(
                    Notification::success("Imported the curl command into this request"),
                    cx,
                );
            }
            Err(err) => window.push_notification(
                Notification::error(format!("Could not import curl: {err:#}")),
                cx,
            ),
        }
    }

    fn import_curl_as_new(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        match curl::parse_curl(text) {
            Ok((request, _)) => {
                self.add_request(request, window, cx);
                window.push_notification(
                    Notification::success("Created a request from the curl command"),
                    cx,
                );
            }
            Err(err) => window.push_notification(
                Notification::error(format!("Could not import curl: {err:#}")),
                cx,
            ),
        }
    }

    fn delete_request(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.workspace.requests.iter().position(|r| r.id == id) else {
            return;
        };
        self.workspace.requests.remove(index);
        self.responses.remove(&id);
        if let Some(handle) = self.in_flight.remove(&id) {
            handle.abort();
        }
        if self.selected_id() == Some(id) {
            self.editor = None;
            self.editor_subscription = None;
            self.workspace.selected = None;
            let next = self
                .workspace
                .requests
                .get(index.min(self.workspace.requests.len().saturating_sub(1)))
                .map(|r| r.id);
            match next {
                Some(next) => self.select(next, window, cx),
                None => self
                    .response
                    .update(cx, |panel, cx| panel.show(ResponseStatus::Idle, window, cx)),
            }
        }
        self.schedule_save(cx);
        cx.notify();
    }

    fn duplicate_request(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut copy) = self.workspace.request(id).cloned() else {
            return;
        };
        copy.id = Uuid::new_v4();
        copy.name = format!("{} (copy)", copy.name);
        self.select(id, window, cx);
        self.add_request(copy, window, cx);
    }

    fn copy_as_curl(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(request) = self.workspace.request(id) else {
            return;
        };
        match http::prepare(request, &self.workspace.environment) {
            Ok(prepared) => {
                cx.write_to_clipboard(ClipboardItem::new_string(curl::to_curl(&prepared)));
                window.push_notification(Notification::success("Copied as curl"), cx);
            }
            Err(err) => window.push_notification(Notification::error(format!("{err:#}")), cx),
        }
    }

    // --- actions -----------------------------------------------------------

    fn on_new_request(&mut self, _: &NewRequest, window: &mut Window, cx: &mut Context<Self>) {
        self.add_request(Request::new_http(), window, cx);
    }

    fn on_new_graphql(
        &mut self,
        _: &NewGraphQlRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.add_request(Request::new_graphql(), window, cx);
    }

    fn on_paste_curl(&mut self, _: &PasteCurl, window: &mut Window, cx: &mut Context<Self>) {
        let text = cx.read_from_clipboard().and_then(|item| item.text());
        match text {
            Some(text) if curl::looks_like_curl(&text) => {
                self.import_curl_as_new(&text, window, cx)
            }
            _ => window.push_notification(
                Notification::info("The clipboard does not contain a curl command"),
                cx,
            ),
        }
    }

    fn on_import_curl(&mut self, _: &ImportCurl, window: &mut Window, cx: &mut Context<Self>) {
        self.open_import_dialog(window, cx);
    }

    fn on_open_environment(
        &mut self,
        _: &OpenEnvironment,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_environment_dialog(window, cx);
    }

    fn on_toggle_theme(&mut self, _: &ToggleTheme, window: &mut Window, cx: &mut Context<Self>) {
        let dark = !cx.theme().mode.is_dark();
        Theme::change(
            if dark {
                ThemeMode::Dark
            } else {
                ThemeMode::Light
            },
            Some(window),
            cx,
        );
        self.workspace.dark_mode = Some(dark);
        self.schedule_save(cx);
        cx.notify();
    }

    fn on_duplicate(&mut self, _: &DuplicateRequest, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.selected_id() {
            self.duplicate_request(id, window, cx);
        }
    }

    fn on_delete(&mut self, _: &DeleteRequest, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.selected_id() {
            self.delete_request(id, window, cx);
        }
    }

    fn on_copy_as_curl(&mut self, _: &CopyAsCurl, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.selected_id() {
            self.copy_as_curl(id, window, cx);
        }
    }

    fn on_check_for_updates(
        &mut self,
        _: &CheckForUpdates,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_updates(true, window, cx);
    }

    /// Show the Software update dialog, checking first when `check` is set
    /// and no update is already on offer.
    fn open_updates(&mut self, check: bool, window: &mut Window, cx: &mut Context<Self>) {
        if check && self.updates.read(cx).pending().is_none() {
            self.updates
                .update(cx, |updates, cx| updates.check(true, cx));
        }
        updates::open_dialog(self.updates.clone(), window, cx);
    }

    fn on_focus_url(&mut self, _: &FocusUrl, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = &self.editor {
            editor.update(cx, |editor, cx| editor.focus_url(window, cx));
        }
    }

    // --- dialogs -----------------------------------------------------------

    fn open_import_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("text")
                .placeholder("curl 'https://api.example.com' -H 'accept: application/json'")
        });
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text())
            && curl::looks_like_curl(&text)
        {
            input.update(cx, |state, cx| state.set_value(text, window, cx));
        }
        let view = cx.entity().downgrade();
        let first_render = std::cell::Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            if first_render.replace(false) {
                input.update(cx, |state, cx| state.focus(window, cx));
            }
            let import = {
                let input = input.clone();
                let view = view.clone();
                move |window: &mut Window, cx: &mut gpui_kit::App| {
                    let text = input.read(cx).value().to_string();
                    view.update(cx, |this, cx| this.import_curl_as_new(&text, window, cx)).ok();
                    window.close_dialog(cx);
                }
            };
            let import_click = import.clone();
            dialog
                .title("Import from cURL")
                .w(px(720.))
                .child(
                    v_flex()
                        .gap_2()
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child("Paste a command from your browser's dev tools (Network → right-click a request → Copy as cURL). Bash and Windows cmd formats both work."),
                        )
                        .child(div().h(px(260.)).child(Editor::new(&input).h(relative(1.)))),
                )
                .footer(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .child(
                            Button::new("import-cancel")
                                .label("Cancel")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("import-ok")
                                .label("Import")
                                .primary()
                                .on_click(move |_, window, cx| import_click(window, cx)),
                        ),
                )
                .on_ok(move |_, window, cx| {
                    import(window, cx);
                    true
                })
        });
    }

    fn open_environment_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let environment = self.environment.clone();
        window.open_dialog(cx, move |dialog, _, cx| {
            dialog
                .title("Environment")
                .w(px(640.))
                .child(
                    v_flex()
                        .gap_2()
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child("Use {{ name }} in URLs, params, headers, bodies and auth to insert a value."),
                        )
                        .child(
                            div()
                                .id("env-scroll")
                                .max_h(px(420.))
                                .overflow_y_scrollbar()
                                .child(environment.clone()),
                        ),
                )
                .footer(
                    h_flex().justify_end().child(
                        Button::new("env-done")
                            .label("Done")
                            .primary()
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
                )
        });
    }

    fn open_agents_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let exe = std::env::current_exe()
            .and_then(|exe| exe.canonicalize())
            .unwrap_or_else(|_| "intesomnia".into());
        let dev_build = exe.components().any(|c| c.as_os_str() == "target");
        let prompt: SharedString = crate::mcp::setup_prompt(&exe).into();
        let copied = Rc::new(std::cell::Cell::new(false));
        window.open_dialog(cx, move |dialog, _, cx| {
            let copy = {
                let prompt = prompt.clone();
                let copied = copied.clone();
                move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut gpui_kit::App| {
                    cx.write_to_clipboard(ClipboardItem::new_string(prompt.to_string()));
                    copied.set(true);
                    window.refresh();
                }
            };
            let is_copied = copied.get();
            dialog
                .title("Connect an AI agent")
                .w(px(680.))
                .child(
                    v_flex()
                        .gap_3()
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child("Paste this prompt into Claude Code, Codex, Cursor or any agent that supports MCP. It sets up Intesomnia so the agent can list, edit and send your requests. Changes it makes show up here live."),
                        )
                        .child(
                            div()
                                .id("agents-prompt")
                                .max_h(px(400.))
                                .overflow_y_scrollbar()
                                .p_3()
                                .rounded(cx.theme().radius)
                                .border_1()
                                .border_color(cx.theme().border)
                                .bg(raised(cx))
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_size(px(12.))
                                .line_height(px(18.))
                                .text_color(cx.theme().foreground)
                                .child(prompt.clone()),
                        )
                        .when(dev_build, |this| {
                            this.child(
                                div()
                                    .text_xs()
                                    .text_color(faint(cx))
                                    .child("This prompt points at a development build. For a path that survives cargo clean, run `cargo install --path .` and copy the prompt from the installed app."),
                            )
                        }),
                )
                .footer(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .child(
                            Button::new("agents-close")
                                .label("Close")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("agents-copy")
                                .icon(if is_copied { IconName::Check } else { IconName::Copy })
                                .label(if is_copied { "Copied" } else { "Copy setup prompt" })
                                .primary()
                                .on_click(copy),
                        ),
                )
        });
    }

    // --- rendering ---------------------------------------------------------

    fn render_title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = cx.theme().mode.is_dark();
        TitleBar::new()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .size(px(18.))
                            .rounded(px(5.))
                            .bg(gold(cx))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                Icon::new(IconName::Moon)
                                    .size(px(11.))
                                    .text_color(gpui_kit::rgb(0x1A1404)),
                            ),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Intesomnia"),
                    ),
            )
            .child(
                h_flex()
                    .gap_1()
                    .px_2()
                    .items_center()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .children(self.updates.read(cx).pending().map(|release| {
                        Button::new("title-update")
                            .icon(IconName::ArrowDown)
                            .label(format!("Update to {}", release.version))
                            .primary()
                            .xsmall()
                            .mr_1()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_updates(false, window, cx)
                            }))
                    }))
                    .child(
                        Button::new("title-import")
                            .icon(IconName::Inbox)
                            .label("Import cURL")
                            .ghost()
                            .small()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_import_dialog(window, cx)
                            })),
                    )
                    .child(
                        Button::new("title-agents")
                            .icon(IconName::Bot)
                            .label("Connect agent")
                            .ghost()
                            .small()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_agents_dialog(window, cx)
                            })),
                    )
                    .child(
                        Button::new("title-env")
                            .icon(IconName::Settings2)
                            .label(format!(
                                "Environment ({})",
                                self.workspace
                                    .environment
                                    .iter()
                                    .filter(|v| v.enabled)
                                    .count()
                            ))
                            .ghost()
                            .small()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_environment_dialog(window, cx)
                            })),
                    )
                    .child(
                        Button::new("title-theme")
                            .icon(if dark { IconName::Sun } else { IconName::Moon })
                            .ghost()
                            .small()
                            .tooltip("Toggle light and dark theme")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.on_toggle_theme(&ToggleTheme, window, cx)
                            })),
                    ),
            )
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let filter = self.filter_text.trim().to_lowercase();
        let selected = self.selected_id();
        let view = cx.entity();

        let new_menu = Button::new("new-request")
            .icon(IconName::Plus)
            .ghost()
            .xsmall()
            .tooltip("New request")
            .dropdown_menu(move |menu, window, _| {
                menu.item(
                    PopupMenuItem::new("HTTP request")
                        .icon(IconName::Globe)
                        .on_click(window.listener_for(&view, |this, _, window, cx| {
                            this.on_new_request(&NewRequest, window, cx)
                        })),
                )
                .item(
                    PopupMenuItem::new("GraphQL request")
                        .icon(IconName::Network)
                        .on_click(window.listener_for(&view, |this, _, window, cx| {
                            this.on_new_graphql(&NewGraphQlRequest, window, cx)
                        })),
                )
                .separator()
                .item(
                    PopupMenuItem::new("Import from cURL…")
                        .icon(IconName::Inbox)
                        .on_click(window.listener_for(&view, |this, _, window, cx| {
                            this.open_import_dialog(window, cx)
                        })),
                )
            });

        let rows = self
            .workspace
            .requests
            .iter()
            .filter(|r| {
                filter.is_empty()
                    || r.name.to_lowercase().contains(&filter)
                    || r.url.to_lowercase().contains(&filter)
            })
            .map(|request| {
                let id = request.id;
                let is_selected = Some(id) == selected;
                let (label, color) = method_label(request, cx);
                let view = cx.entity();
                div()
                    .id(SharedString::from(format!("req-{id}")))
                    .mx_2()
                    .px_2()
                    .py(px(5.))
                    .rounded(cx.theme().radius)
                    .cursor_pointer()
                    .when(is_selected, |this| {
                        this.bg(cx.theme().sidebar_accent)
                            .text_color(cx.theme().sidebar_accent_foreground)
                    })
                    .when(!is_selected, |this| {
                        this.hover(|s| s.bg(cx.theme().sidebar_accent.opacity(0.55)))
                    })
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .w(px(36.))
                                    .flex_shrink_0()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(color)
                                    .child(label),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .text_sm()
                                    .child(if request.name.trim().is_empty() {
                                        request.suggested_name()
                                    } else {
                                        request.name.clone()
                                    }),
                            )
                            .when(self.in_flight.contains_key(&id), |this| {
                                this.child(gpui_kit::component::spinner::Spinner::new().xsmall())
                            }),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.selected_id() != Some(id) {
                            this.select(id, window, cx);
                        }
                    }))
                    .context_menu(move |menu, window, _| {
                        menu.item(
                            PopupMenuItem::new("Duplicate")
                                .icon(IconName::Copy)
                                .on_click(window.listener_for(
                                    &view,
                                    move |this, _, window, cx| {
                                        this.duplicate_request(id, window, cx)
                                    },
                                )),
                        )
                        .item(
                            PopupMenuItem::new("Copy as cURL")
                                .icon(IconName::SquareTerminal)
                                .on_click(
                                    window.listener_for(&view, move |this, _, window, cx| {
                                        this.copy_as_curl(id, window, cx)
                                    }),
                                ),
                        )
                        .separator()
                        .item(
                            PopupMenuItem::new("Delete")
                                .icon(IconName::Delete)
                                .danger()
                                .on_click(
                                    window.listener_for(&view, move |this, _, window, cx| {
                                        this.delete_request(id, window, cx)
                                    }),
                                ),
                        )
                    })
            })
            .collect::<Vec<_>>();

        v_flex()
            .size_full()
            .bg(cx.theme().sidebar)
            .text_color(cx.theme().sidebar_foreground)
            .child(
                h_flex()
                    .pl_4()
                    .pr_2()
                    .pt_2()
                    .pb_2()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Requests"),
                    )
                    .child(new_menu),
            )
            .child(
                div().px_3().pb_2().child(
                    Input::new(&self.filter)
                        .small()
                        .prefix(Icon::new(IconName::Search).small().text_color(faint(cx)))
                        .cleanable(true),
                ),
            )
            .child(
                div()
                    .id("request-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(v_flex().gap_0p5().pb_2().children(rows)),
            )
            .child(
                h_flex()
                    .px_4()
                    .py_3()
                    .gap_2()
                    .items_center()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(key_cap(format!("{}V", mod_key()), cx))
                    .child("New request from a copied curl"),
            )
    }
}

impl Render for AppView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let editor: gpui_kit::AnyElement = match &self.editor {
            Some(editor) => editor.clone().into_any_element(),
            None => v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_3()
                .child(
                    v_flex()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .text_size(px(15.))
                                .font_weight(FontWeight::MEDIUM)
                                .child("No request open"),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child("Create one, or paste a curl command."),
                        ),
                )
                .child(
                    Button::new("empty-new")
                        .label("New request")
                        .primary()
                        .small()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.on_new_request(&NewRequest, window, cx)
                        })),
                )
                .into_any_element(),
        };
        let show_docs = self.docs_open
            && self
                .current_request()
                .is_some_and(|r| r.kind == RequestKind::GraphQl);

        v_flex()
            .id("workspace")
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::on_new_request))
            .on_action(cx.listener(Self::on_new_graphql))
            .on_action(cx.listener(Self::on_paste_curl))
            .on_action(cx.listener(Self::on_import_curl))
            .on_action(cx.listener(Self::on_open_environment))
            .on_action(cx.listener(Self::on_toggle_theme))
            .on_action(cx.listener(Self::on_duplicate))
            .on_action(cx.listener(Self::on_delete))
            .on_action(cx.listener(Self::on_copy_as_curl))
            .on_action(cx.listener(Self::on_focus_url))
            .on_action(cx.listener(Self::on_check_for_updates))
            .size_full()
            .bg(cx.theme().sidebar)
            .text_color(cx.theme().foreground)
            // Lilex sets `://` apart as a ligature, which reads as a typo in
            // URLs; plain glyphs everywhere keep addresses exact.
            .font_features(FontFeatures::disable_ligatures())
            .child(self.render_title_bar(cx))
            .child(
                div().flex_1().min_h_0().child(
                    h_resizable("main-split")
                        // The canvas edge already separates the two, so the
                        // sidebar handle paints no hairline of its own.
                        .with_handle_appearance(Rc::new(|_, _, _| {
                            Some(div().w(px(1.)).h_full().into_any_element())
                        }))
                        .child(
                            resizable_panel()
                                .size(px(248.))
                                .child(self.render_sidebar(cx)),
                        )
                        .child(
                            resizable_panel().child(
                                // The work area floats on the window as one
                                // inset canvas; the sidebar and title bar are
                                // the frame around it.
                                div().size_full().pr_2().pb_2().child(
                                    h_flex()
                                        .size_full()
                                        .rounded(cx.theme().radius_lg)
                                        .border_1()
                                        .border_color(cx.theme().border)
                                        .bg(cx.theme().background)
                                        .overflow_hidden()
                                        .child(
                                            div().flex_1().min_w_0().h_full().child(
                                                h_resizable("work-split")
                                                    .child(
                                                        resizable_panel()
                                                            .size(px(560.))
                                                            .child(editor),
                                                    )
                                                    .child(
                                                        resizable_panel()
                                                            .child(self.response.clone()),
                                                    ),
                                            ),
                                        )
                                        .when(show_docs, |this| {
                                            this.child(
                                                div()
                                                    .w(px(360.))
                                                    .h_full()
                                                    .flex_shrink_0()
                                                    .border_l_1()
                                                    .border_color(cx.theme().border)
                                                    .child(self.docs.clone()),
                                            )
                                        }),
                                ),
                            ),
                        ),
                ),
            )
    }
}
