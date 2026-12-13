//! A browsable view of a GraphQL schema, like GraphiQL's documentation
//! explorer: root operations, types, fields, arguments and search.

use std::sync::Arc;

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    scroll::ScrollableElement as _,
    spinner::Spinner,
    v_flex,
};
use gpui_kit::{
    AnyElement, AppContext as _, ClipboardItem, Context, Entity, EventEmitter, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _,
};

use crate::graphql::{Field, InputValue, Schema, TypeDef, TypeKind, TypeRef};

#[derive(Clone, PartialEq, Eq)]
enum Page {
    Root,
    Type(String),
    Field { type_name: String, field: String },
}

pub enum SchemaDocsEvent {
    Fetch,
    Close,
}

pub enum SchemaState {
    Empty,
    Loading,
    Loaded(Arc<Schema>),
    Failed(SharedString),
}

pub struct SchemaDocs {
    state: SchemaState,
    history: Vec<Page>,
    search: Entity<InputState>,
    query: String,
    _subscription: Subscription,
}

impl EventEmitter<SchemaDocsEvent> for SchemaDocs {}

impl SchemaDocs {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search types and fields"));
        let subscription = cx.subscribe(&search, |this, state, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.query = state.read(cx).value().to_string();
                cx.notify();
            }
        });
        Self {
            state: SchemaState::Empty,
            history: vec![Page::Root],
            search,
            query: String::new(),
            _subscription: subscription,
        }
    }

    pub fn set_state(&mut self, state: SchemaState, cx: &mut Context<Self>) {
        // Keep the current page when a refetch still has the type.
        if let SchemaState::Loaded(schema) = &state {
            self.history.retain(|page| match page {
                Page::Root => true,
                Page::Type(name)
                | Page::Field {
                    type_name: name, ..
                } => schema.get(name).is_some(),
            });
            if self.history.is_empty() {
                self.history.push(Page::Root);
            }
        }
        self.state = state;
        cx.notify();
    }

    pub fn is_empty(&self) -> bool {
        matches!(self.state, SchemaState::Empty | SchemaState::Failed(_))
    }

    fn open(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        if self.history.last() != Some(&page) {
            self.history.push(page);
        }
        if !self.query.is_empty() {
            self.query.clear();
            self.search
                .update(cx, |state, cx| state.set_value("", window, cx));
        }
        cx.notify();
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        if self.history.len() > 1 {
            self.history.pop();
            cx.notify();
        }
    }

    fn type_link(&self, ty: &TypeRef, id: SharedString, cx: &mut Context<Self>) -> AnyElement {
        let name = ty.named().to_string();
        let text = ty.to_string();
        div()
            .id(id)
            .cursor_pointer()
            .text_color(cx.theme().yellow)
            .hover(|style| style.underline())
            .child(text)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open(Page::Type(name.clone()), window, cx)
            }))
            .into_any_element()
    }

    fn description(&self, text: &Option<String>, cx: &Context<Self>) -> Option<AnyElement> {
        text.as_deref().filter(|t| !t.trim().is_empty()).map(|t| {
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(t.trim().to_string())
                .into_any_element()
        })
    }

    fn section(title: &'static str, cx: &Context<Self>) -> impl IntoElement {
        div()
            .pt_3()
            .pb_1()
            .text_xs()
            .font_weight(FontWeight::BOLD)
            .text_color(cx.theme().muted_foreground)
            .child(title)
    }

    fn render_field_row(&self, owner: &str, field: &Field, cx: &mut Context<Self>) -> AnyElement {
        let type_name = owner.to_string();
        let field_name = field.name.clone();
        let args = (!field.args.is_empty()).then(|| {
            h_flex()
                .flex_wrap()
                .text_color(cx.theme().muted_foreground)
                .child("(")
                .children(field.args.iter().enumerate().map(|(i, arg)| {
                    h_flex()
                        .child(if i > 0 { ", " } else { "" })
                        .child(div().text_color(cx.theme().magenta).child(arg.name.clone()))
                        .child(": ")
                        .child(self.type_link(
                            &arg.ty,
                            format!("arg-{owner}-{}-{}", field.name, arg.name).into(),
                            cx,
                        ))
                }))
                .child(")")
        });
        v_flex()
            .py_1()
            .gap_0p5()
            .child(
                h_flex()
                    .flex_wrap()
                    .text_sm()
                    .font_family(cx.theme().mono_font_family.clone())
                    .child(
                        div()
                            .id(SharedString::from(format!("field-{owner}-{}", field.name)))
                            .cursor_pointer()
                            .text_color(cx.theme().blue)
                            .hover(|style| style.underline())
                            .when(field.is_deprecated, |this| this.line_through())
                            .child(field.name.clone())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open(
                                    Page::Field {
                                        type_name: type_name.clone(),
                                        field: field_name.clone(),
                                    },
                                    window,
                                    cx,
                                )
                            })),
                    )
                    .children(args)
                    .child(": ")
                    .child(self.type_link(
                        &field.ty,
                        format!("ty-{owner}-{}", field.name).into(),
                        cx,
                    )),
            )
            .children(self.description(&field.description, cx))
            .into_any_element()
    }

    fn render_input_row(
        &self,
        owner: &str,
        value: &InputValue,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        v_flex()
            .py_1()
            .gap_0p5()
            .child(
                h_flex()
                    .flex_wrap()
                    .text_sm()
                    .font_family(cx.theme().mono_font_family.clone())
                    .child(
                        div()
                            .text_color(cx.theme().magenta)
                            .child(value.name.clone()),
                    )
                    .child(": ")
                    .child(self.type_link(
                        &value.ty,
                        format!("in-{owner}-{}", value.name).into(),
                        cx,
                    ))
                    .children(value.default_value.as_ref().map(|d| {
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!(" = {d}"))
                    })),
            )
            .children(self.description(&value.description, cx))
            .into_any_element()
    }

    fn render_root(&self, schema: &Schema, cx: &mut Context<Self>) -> AnyElement {
        let mut root = v_flex().gap_1().child(Self::section("ROOT TYPES", cx));
        for (label, name) in schema.roots() {
            let name = name.to_string();
            root = root.child(
                h_flex()
                    .gap_2()
                    .text_sm()
                    .font_family(cx.theme().mono_font_family.clone())
                    .child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("{}:", label.to_lowercase())),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("root-{label}")))
                            .cursor_pointer()
                            .text_color(cx.theme().yellow)
                            .hover(|style| style.underline())
                            .child(name.clone())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open(Page::Type(name.clone()), window, cx)
                            })),
                    ),
            );
        }
        root = root.child(Self::section("ALL TYPES", cx));
        let roots: Vec<&str> = schema.roots().into_iter().map(|(_, n)| n).collect();
        for ty in schema
            .user_types()
            .filter(|t| !roots.contains(&t.name.as_str()))
        {
            let name = ty.name.clone();
            root = root.child(
                h_flex()
                    .gap_2()
                    .text_sm()
                    .font_family(cx.theme().mono_font_family.clone())
                    .child(
                        div()
                            .w_16()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(ty.kind.keyword()),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("type-{}", ty.name)))
                            .cursor_pointer()
                            .text_color(cx.theme().yellow)
                            .hover(|style| style.underline())
                            .child(ty.name.clone())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open(Page::Type(name.clone()), window, cx)
                            })),
                    ),
            );
        }
        root.into_any_element()
    }

    fn render_type(&self, ty: &TypeDef, cx: &mut Context<Self>) -> AnyElement {
        let mut page = v_flex()
            .gap_1()
            .child(
                h_flex()
                    .gap_2()
                    .items_baseline()
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(ty.kind.keyword()),
                    )
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::BOLD)
                            .child(ty.name.clone()),
                    ),
            )
            .children(self.description(&ty.description, cx));

        if !ty.interfaces().is_empty() {
            page = page.child(Self::section("IMPLEMENTS", cx));
            for (i, interface) in ty.interfaces().iter().enumerate() {
                page = page.child(self.type_link(
                    interface,
                    format!("impl-{}-{i}", ty.name).into(),
                    cx,
                ));
            }
        }
        if !ty.fields().is_empty() {
            page = page.child(Self::section("FIELDS", cx));
            for field in ty.fields() {
                page = page.child(self.render_field_row(&ty.name, field, cx));
            }
        }
        if !ty.input_fields().is_empty() {
            page = page.child(Self::section("INPUT FIELDS", cx));
            for value in ty.input_fields() {
                page = page.child(self.render_input_row(&ty.name, value, cx));
            }
        }
        if !ty.enum_values().is_empty() {
            page = page.child(Self::section("VALUES", cx));
            for value in ty.enum_values() {
                page = page.child(
                    v_flex()
                        .py_1()
                        .child(
                            div()
                                .text_sm()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_color(cx.theme().cyan)
                                .when(value.is_deprecated, |this| this.line_through())
                                .child(value.name.clone()),
                        )
                        .children(self.description(&value.description, cx))
                        .when(value.is_deprecated, |this| {
                            this.child(div().text_xs().text_color(cx.theme().warning).child(
                                format!(
                                        "Deprecated{}",
                                        value
                                            .deprecation_reason
                                            .as_deref()
                                            .map(|r| format!(": {r}"))
                                            .unwrap_or_default()
                                    ),
                            ))
                        }),
                );
            }
        }
        if !ty.possible_types().is_empty() {
            page = page.child(Self::section(
                if ty.kind == TypeKind::Union {
                    "MEMBERS"
                } else {
                    "IMPLEMENTATIONS"
                },
                cx,
            ));
            for (i, possible) in ty.possible_types().iter().enumerate() {
                page = page.child(self.type_link(
                    possible,
                    format!("poss-{}-{i}", ty.name).into(),
                    cx,
                ));
            }
        }
        page.into_any_element()
    }

    fn render_field_page(
        &self,
        owner: &TypeDef,
        field: &Field,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut page = v_flex()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("{}.{}", owner.name, field.name)),
            )
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::BOLD)
                    .child(field.name.clone()),
            )
            .child(
                h_flex()
                    .gap_1()
                    .text_sm()
                    .font_family(cx.theme().mono_font_family.clone())
                    .child("Type:")
                    .child(self.type_link(&field.ty, "field-page-type".into(), cx)),
            )
            .children(self.description(&field.description, cx));
        if field.is_deprecated {
            page = page.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().warning)
                    .child(format!(
                        "Deprecated{}",
                        field
                            .deprecation_reason
                            .as_deref()
                            .map(|r| format!(": {r}"))
                            .unwrap_or_default()
                    )),
            );
        }
        if !field.args.is_empty() {
            page = page.child(Self::section("ARGUMENTS", cx));
            for arg in &field.args {
                page = page.child(self.render_input_row(
                    &format!("{}.{}", owner.name, field.name),
                    arg,
                    cx,
                ));
            }
        }
        page.into_any_element()
    }

    fn render_search(&self, schema: &Schema, cx: &mut Context<Self>) -> AnyElement {
        let hits = schema.search(&self.query);
        if hits.is_empty() {
            return div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("No matching types or fields")
                .into_any_element();
        }
        v_flex()
            .gap_0p5()
            .children(hits.into_iter().enumerate().map(|(i, hit)| {
                let label = match &hit.field {
                    Some(field) => format!("{}.{}", hit.type_name, field),
                    None => hit.type_name.clone(),
                };
                let page = match hit.field {
                    Some(field) => Page::Field {
                        type_name: hit.type_name,
                        field,
                    },
                    None => Page::Type(hit.type_name),
                };
                div()
                    .id(("search-hit", i))
                    .px_1()
                    .py_0p5()
                    .rounded(cx.theme().radius)
                    .cursor_pointer()
                    .text_sm()
                    .font_family(cx.theme().mono_font_family.clone())
                    .hover(|style| style.bg(cx.theme().accent))
                    .child(label)
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.open(page.clone(), window, cx)),
                    )
            }))
            .into_any_element()
    }
}

impl Render for SchemaDocs {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let can_go_back = self.history.len() > 1 && self.query.is_empty();
        let schema = match &self.state {
            SchemaState::Loaded(schema) => Some(schema.clone()),
            _ => None,
        };
        let title: SharedString = match self.history.last() {
            Some(Page::Type(name)) => name.clone().into(),
            Some(Page::Field { field, .. }) => field.clone().into(),
            _ => "Schema".into(),
        };

        let header = h_flex()
            .gap_1()
            .px_2()
            .py_2()
            .items_center()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                Button::new("docs-back")
                    .icon(IconName::ChevronLeft)
                    .ghost()
                    .xsmall()
                    .disabled(!can_go_back)
                    .tooltip("Back")
                    .on_click(cx.listener(|this, _, _, cx| this.back(cx))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child(title),
            )
            .when_some(schema.clone(), |this, schema| {
                this.child(
                    Button::new("docs-copy-sdl")
                        .icon(IconName::Copy)
                        .ghost()
                        .xsmall()
                        .tooltip("Copy schema as SDL")
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(schema.to_sdl()))
                        }),
                )
            })
            .child(
                Button::new("docs-refetch")
                    .icon(IconName::RefreshCw)
                    .ghost()
                    .xsmall()
                    .tooltip("Fetch schema again")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SchemaDocsEvent::Fetch))),
            )
            .child(
                Button::new("docs-close")
                    .icon(IconName::Close)
                    .ghost()
                    .xsmall()
                    .tooltip("Close docs")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SchemaDocsEvent::Close))),
            );

        let body: AnyElement = match &self.state {
            SchemaState::Empty => v_flex()
                .gap_2()
                .p_3()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("Fetch the schema with an introspection query to browse its types.")
                .child(
                    Button::new("docs-fetch")
                        .label("Fetch schema")
                        .icon(IconName::ArrowDown)
                        .small()
                        .primary()
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(SchemaDocsEvent::Fetch))),
                )
                .into_any_element(),
            SchemaState::Loading => h_flex()
                .gap_2()
                .p_3()
                .text_sm()
                .child(Spinner::new().small())
                .child("Fetching schema…")
                .into_any_element(),
            SchemaState::Failed(message) => v_flex()
                .gap_2()
                .p_3()
                .text_sm()
                .child(div().text_color(cx.theme().danger).child(message.clone()))
                .child(
                    Button::new("docs-retry")
                        .label("Try again")
                        .small()
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(SchemaDocsEvent::Fetch))),
                )
                .into_any_element(),
            SchemaState::Loaded(schema) => {
                let schema = schema.clone();
                let content = if !self.query.trim().is_empty() {
                    self.render_search(&schema, cx)
                } else {
                    match self.history.last().cloned().unwrap_or(Page::Root) {
                        Page::Root => self.render_root(&schema, cx),
                        Page::Type(name) => match schema.get(&name) {
                            Some(ty) => self.render_type(ty, cx),
                            None => self.render_root(&schema, cx),
                        },
                        Page::Field { type_name, field } => {
                            match schema.get(&type_name).and_then(|ty| {
                                ty.fields()
                                    .iter()
                                    .find(|f| f.name == field)
                                    .map(|f| (ty, f))
                            }) {
                                Some((ty, field)) => self.render_field_page(ty, field, cx),
                                None => self.render_root(&schema, cx),
                            }
                        }
                    }
                };
                v_flex()
                    .size_full()
                    .child(
                        div()
                            .px_2()
                            .pt_2()
                            .child(Input::new(&self.search).small().cleanable(true)),
                    )
                    .child(
                        div()
                            .id("docs-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scrollbar()
                            .child(div().p_3().child(content)),
                    )
                    .into_any_element()
            }
        };

        v_flex()
            .size_full()
            .bg(cx.theme().sidebar)
            .child(header)
            .child(div().flex_1().min_h_0().child(body))
    }
}
