//! An editable table of enabled/name/value rows. A blank row is always kept
//! at the end; typing into it adds the next one. Bulk mode edits the rows as
//! `name: value` lines.

use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{Editor, EditorState, Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Subscription, Window, div, prelude::FluentBuilder as _,
};

use crate::model::KeyValue;

pub enum KvEditorEvent {
    Changed,
}

struct Row {
    id: usize,
    enabled: bool,
    name: Entity<InputState>,
    value: Entity<InputState>,
    _subscriptions: [Subscription; 2],
}

pub struct KvEditor {
    id_prefix: SharedString,
    rows: Vec<Row>,
    next_id: usize,
    name_placeholder: SharedString,
    value_placeholder: SharedString,
    separator: &'static str,
    bulk: Option<Entity<EditorState>>,
    _bulk_subscription: Option<Subscription>,
}

impl EventEmitter<KvEditorEvent> for KvEditor {}

impl KvEditor {
    pub fn new(
        id_prefix: impl Into<SharedString>,
        items: &[KeyValue],
        name_placeholder: impl Into<SharedString>,
        value_placeholder: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            id_prefix: id_prefix.into(),
            rows: Vec::new(),
            next_id: 0,
            name_placeholder: name_placeholder.into(),
            value_placeholder: value_placeholder.into(),
            separator: ": ",
            bulk: None,
            _bulk_subscription: None,
        };
        this.set_items(items, window, cx);
        this
    }

    /// Bulk-edit lines use `name=value` instead of `name: value`.
    pub fn equals_separator(mut self) -> Self {
        self.separator = "=";
        self
    }

    /// Replace all rows without emitting [`KvEditorEvent::Changed`].
    pub fn set_items(&mut self, items: &[KeyValue], window: &mut Window, cx: &mut Context<Self>) {
        self.rows.clear();
        for item in items {
            self.push_row(item, window, cx);
        }
        self.push_row(&KeyValue::new("", ""), window, cx);
        if let Some(bulk) = &self.bulk {
            let text = self.bulk_text(items);
            bulk.update(cx, |state, cx| state.set_value(text, window, cx));
        }
        cx.notify();
    }

    /// The non-blank rows, in order.
    pub fn items(&self, cx: &App) -> Vec<KeyValue> {
        if let Some(bulk) = &self.bulk {
            return self.parse_bulk(&bulk.read(cx).value());
        }
        self.rows
            .iter()
            .map(|row| KeyValue {
                enabled: row.enabled,
                name: row.name.read(cx).value().to_string(),
                value: row.value.read(cx).value().to_string(),
            })
            .filter(|kv| !kv.is_blank())
            .collect()
    }

    pub fn enabled_count(&self, cx: &App) -> usize {
        self.items(cx).iter().filter(|kv| kv.enabled).count()
    }

    fn push_row(&mut self, item: &KeyValue, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.next_id;
        self.next_id += 1;
        let name_placeholder = self.name_placeholder.clone();
        let value_placeholder = self.value_placeholder.clone();
        let name = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder(name_placeholder);
            state.set_value(item.name.clone(), window, cx);
            state
        });
        let value = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder(value_placeholder);
            state.set_value(item.value.clone(), window, cx);
            state
        });
        let subscriptions = [
            cx.subscribe_in(&name, window, Self::on_input_event),
            cx.subscribe_in(&value, window, Self::on_input_event),
        ];
        self.rows.push(Row {
            id,
            enabled: item.enabled,
            name,
            value,
            _subscriptions: subscriptions,
        });
    }

    fn on_input_event(
        &mut self,
        _: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(event, InputEvent::Change) {
            return;
        }
        let last_is_blank = self.rows.last().is_some_and(|row| {
            row.name.read(cx).value().is_empty() && row.value.read(cx).value().is_empty()
        });
        if !last_is_blank {
            self.push_row(&KeyValue::new("", ""), window, cx);
        }
        cx.emit(KvEditorEvent::Changed);
        cx.notify();
    }

    fn toggle_row(&mut self, id: usize, enabled: bool, cx: &mut Context<Self>) {
        if let Some(row) = self.rows.iter_mut().find(|row| row.id == id) {
            row.enabled = enabled;
            cx.emit(KvEditorEvent::Changed);
            cx.notify();
        }
    }

    fn remove_row(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.rows.retain(|row| row.id != id);
        if self.rows.is_empty() {
            self.push_row(&KeyValue::new("", ""), window, cx);
        }
        cx.emit(KvEditorEvent::Changed);
        cx.notify();
    }

    fn bulk_text(&self, items: &[KeyValue]) -> String {
        items
            .iter()
            .map(|kv| {
                let line = format!("{}{}{}", kv.name, self.separator, kv.value);
                if kv.enabled {
                    line
                } else {
                    format!("// {line}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn parse_bulk(&self, text: &str) -> Vec<KeyValue> {
        let separator = self.separator.trim();
        text.lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| {
                let (enabled, line) = match line.trim_start().strip_prefix("//") {
                    Some(rest) => (false, rest.trim_start()),
                    None => (true, line),
                };
                let (name, value) = line.split_once(separator).unwrap_or((line, ""));
                KeyValue {
                    enabled,
                    name: name.trim().to_string(),
                    value: value.trim().to_string(),
                }
            })
            .collect()
    }

    fn toggle_bulk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(bulk) = self.bulk.take() {
            self._bulk_subscription = None;
            let items = self.parse_bulk(&bulk.read(cx).value());
            self.set_items(&items, window, cx);
            cx.emit(KvEditorEvent::Changed);
        } else {
            let text = self.bulk_text(&self.items(cx));
            let state = cx.new(|cx| {
                let mut state = EditorState::new(window, cx).language("text");
                state.set_line_number(false, window, cx);
                state.set_value(text, window, cx);
                state
            });
            self._bulk_subscription = Some(cx.subscribe(&state, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.emit(KvEditorEvent::Changed);
                }
            }));
            self.bulk = Some(state);
        }
        cx.notify();
    }

    fn render_rows(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let last_id = self.rows.last().map(|row| row.id);
        let prefix = self.id_prefix.clone();
        v_flex().gap_1().children(self.rows.iter().map(|row| {
            let id = row.id;
            let is_trailing = Some(id) == last_id;
            h_flex()
                .gap_1()
                .items_center()
                .child(
                    div()
                        .w_6()
                        .flex()
                        .justify_center()
                        .when(!is_trailing, |this| {
                            this.child(
                                Checkbox::new((SharedString::from(format!("{prefix}-on")), id))
                                    .checked(row.enabled)
                                    .small()
                                    .on_change(cx.listener(move |this, checked: &bool, _, cx| {
                                        this.toggle_row(id, *checked, cx)
                                    })),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .when(!row.enabled, |this| this.opacity(0.5))
                        .child(Input::new(&row.name).small()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .when(!row.enabled, |this| this.opacity(0.5))
                        .child(Input::new(&row.value).small()),
                )
                .child(div().w_7().when(!is_trailing, |this| {
                    this.child(
                        Button::new((SharedString::from(format!("{prefix}-rm")), id))
                            .icon(IconName::Close)
                            .ghost()
                            .xsmall()
                            .tooltip("Remove")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.remove_row(id, window, cx)
                            })),
                    )
                }))
        }))
    }
}

impl Render for KvEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_bulk = self.bulk.is_some();
        v_flex()
            .size_full()
            .gap_2()
            .child(
                h_flex().justify_end().child(
                    Button::new(SharedString::from(format!("{}-bulk", self.id_prefix)))
                        .label(if is_bulk { "Table edit" } else { "Bulk edit" })
                        .ghost()
                        .xsmall()
                        .on_click(cx.listener(|this, _, window, cx| this.toggle_bulk(window, cx))),
                ),
            )
            .map(|this| match &self.bulk {
                Some(bulk) => this
                    .child(div().flex_1().min_h_32().child(Editor::new(bulk).h_full()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!(
                                "One per line as name{}value. Prefix a line with // to disable it.",
                                self.separator
                            )),
                    ),
                None => this.child(self.render_rows(cx)),
            })
    }
}
