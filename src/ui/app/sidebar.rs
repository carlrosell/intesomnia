use super::*;
use tree::Row;

impl AppView {
    pub(super) fn render_sidebar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = tree::rows(&self.workspace, &self.filter_text, &self.filtered_collapsed);
        let visible = tree::request_ids(&rows);
        self.selection.sync(&visible, self.selected_id());
        let selected = self.selection.ids.len();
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

        let rows = rows
            .into_iter()
            .map(|row| match row {
                Row::Folder(folder, depth, count) => self.folder_row(folder, depth, count, cx),
                Row::Request(request, depth) => self.request_row(request, depth, cx),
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
                    .h(px(40.))
                    .flex_shrink_0()
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(
                        if selected > 1 {
                            format!("{selected} selected")
                        } else {
                            "Requests".into()
                        },
                    ))
                    .child(
                        h_flex()
                            .gap_1()
                            .child(
                                Button::new("new-folder")
                                    .icon(IconName::Folder)
                                    .ghost()
                                    .xsmall()
                                    .tooltip("New folder")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.folder_dialog(None, None, window, cx)
                                    })),
                            )
                            .when(selected <= 1, |this| this.child(new_menu))
                            .when(selected > 1, |this| {
                                this.child(
                                    Button::new("delete-selected")
                                        .label("Delete")
                                        .danger()
                                        .xsmall()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.on_delete(&DeleteRequest, window, cx)
                                        })),
                                )
                                .child(
                                    Button::new("clear-selection")
                                        .icon(IconName::Close)
                                        .ghost()
                                        .xsmall()
                                        .tooltip("Clear selection")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.clear_selection(&ClearRequestSelection, window, cx)
                                        })),
                                )
                            }),
                    ),
            )
            .child(div().px_3().pb_2().h(px(36.)).flex_shrink_0().map(|this| {
                if cx.has_active_drag() && !self.workspace.folders.is_empty() {
                    this.child(
                        h_flex()
                            .id("unfile")
                            .h_full()
                            .px_2()
                            .gap_2()
                            .rounded(cx.theme().radius)
                            .bg(raised(cx))
                            .text_sm()
                            .text_color(gold(cx))
                            .child(Icon::new(IconName::ArrowUp).small())
                            .child("Move to top level")
                            .drag_over::<Item>(|s, _, _, cx| s.bg(gold(cx).opacity(0.25)))
                            .on_drop(cx.listener(|this, item: &Item, _, cx| {
                                this.drop_item(*item, None, cx)
                            })),
                    )
                } else {
                    this.child(
                        Input::new(&self.filter)
                            .small()
                            .prefix(Icon::new(IconName::Search).small().text_color(faint(cx)))
                            .cleanable(true),
                    )
                }
            }))
            .child(
                div()
                    .id("request-list")
                    .key_context("RequestList")
                    .track_focus(&self.list_focus)
                    .on_action(cx.listener(Self::select_all_requests))
                    .on_action(cx.listener(Self::clear_selection))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.list_scroll)
                    .child(v_flex().gap_0p5().pb_2().children(rows))
                    .vertical_scrollbar(&self.list_scroll),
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

fn indent(depth: usize) -> gpui_kit::Pixels {
    px(8. + 16. * depth.min(6) as f32)
}

#[derive(Clone, Copy)]
enum Item {
    Request(Uuid),
    Folder(Uuid),
}

struct DragLabel {
    name: String,
    offset: gpui_kit::Point<gpui_kit::Pixels>,
    scroll: gpui_kit::ScrollHandle,
}

impl Render for DragLabel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Keep distant folders reachable while holding a drag at either list edge.
        let bounds = self.scroll.bounds();
        let pointer = window.mouse_position();
        if bounds.contains(&pointer) {
            let mut offset = self.scroll.offset();
            let speed = (bounds.top() + px(26.) - pointer.y).max(px(0.))
                - (pointer.y - bounds.bottom() + px(26.)).max(px(0.));
            let next = (offset.y + speed * 0.5).clamp(-self.scroll.max_offset().y, px(0.));
            if next != offset.y {
                offset.y = next;
                self.scroll.set_offset(offset);
                window.request_animation_frame();
            }
        }
        div()
            .relative()
            .left(self.offset.x + px(12.))
            .top(self.offset.y + px(14.))
            .px_3()
            .py_1()
            .max_w(px(220.))
            .rounded_md()
            .shadow_md()
            .bg(raised(cx))
            .border_1()
            .border_color(gold(cx).opacity(0.65))
            .text_sm()
            .text_color(cx.theme().foreground)
            .overflow_hidden()
            .text_ellipsis()
            .whitespace_nowrap()
            .child(self.name.clone())
    }
}

impl AppView {
    pub(super) fn visible_requests(&self) -> Vec<Uuid> {
        tree::request_ids(&tree::rows(
            &self.workspace,
            &self.filter_text,
            &self.filtered_collapsed,
        ))
    }

    fn click_request(
        &mut self,
        id: Uuid,
        event: &gpui_kit::ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.list_focus, cx);
        let mods = event.modifiers();
        let visible = self.visible_requests();
        self.selection
            .click(id, &visible, mods.platform || mods.control, mods.shift);
        let active = if self.selection.ids.contains(&id) {
            Some(id)
        } else {
            self.selected_id()
                .filter(|id| self.selection.ids.contains(id))
                .or_else(|| {
                    visible
                        .into_iter()
                        .find(|id| self.selection.ids.contains(id))
                })
        };
        if let Some(active) = active
            && self.selected_id() != Some(active)
        {
            self.open_request(active, window, cx);
        }
        cx.notify();
    }

    fn select_all_requests(
        &mut self,
        _: &SelectAllRequests,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let visible = self.visible_requests();
        if let Some(&first) = visible.first() {
            if !self.selected_id().is_some_and(|id| visible.contains(&id)) {
                self.select(first, window, cx);
            }
            self.selection.ids = visible.into_iter().collect();
            cx.notify();
        }
    }

    fn clear_selection(
        &mut self,
        _: &ClearRequestSelection,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selection.reset(self.selected_id());
        cx.notify();
    }

    fn request_group(&self, id: Uuid) -> HashSet<Uuid> {
        if self.selection.ids.contains(&id) {
            self.selection.ids.clone()
        } else {
            [id].into()
        }
    }

    pub(super) fn confirm_delete(
        &self,
        ids: HashSet<Uuid>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if ids.is_empty() {
            return;
        }
        let title = if ids.len() == 1 {
            let name = ids
                .iter()
                .next()
                .and_then(|id| self.workspace.request(*id))
                .map(|r| r.name.trim())
                .unwrap_or_default();
            if name.is_empty() || name.chars().count() > 60 {
                "Delete request?".to_string()
            } else {
                format!("Delete “{name}”?")
            }
        } else {
            format!("Delete {} requests?", ids.len())
        };
        let view = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let view = view.clone();
            let ids = ids.clone();
            dialog
                .confirm()
                .title(title.clone())
                .description("This action can’t be undone.")
                .ok_text("Delete")
                .ok_variant(gpui_kit::component::button::ButtonVariant::Danger)
                .on_ok(move |_, window, cx| {
                    view.update(cx, |this, cx| this.delete_requests(&ids, window, cx))
                        .ok();
                    true
                })
        });
    }

    fn folder_dialog(
        &self,
        rename: Option<Uuid>,
        parent: Option<Uuid>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = rename
            .and_then(|id| self.workspace.folder(id))
            .map(|f| f.name.clone())
            .unwrap_or_default();
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Folder name")
                .default_value(name)
        });
        let view = cx.entity().downgrade();
        let first = std::cell::Cell::new(true);
        window.open_alert_dialog(cx, move |dialog, window, cx| {
            if first.replace(false) {
                input.update(cx, |state, cx| {
                    state.focus(window, cx);
                    state.select_all(window, cx);
                });
            }
            let input = input.clone();
            let view = view.clone();
            dialog
                .confirm()
                .title(if rename.is_some() {
                    "Rename folder"
                } else {
                    "New folder"
                })
                .child(Input::new(&input))
                .ok_text(if rename.is_some() { "Rename" } else { "Create" })
                .on_ok(move |_, window, cx| {
                    let name = input.read(cx).value().trim().to_owned();
                    if name.is_empty() {
                        input.update(cx, |state, cx| state.focus(window, cx));
                        return false;
                    }
                    view.update(cx, |this, cx| {
                        if let Some(id) = rename {
                            if let Some(folder) =
                                this.workspace.folders.iter_mut().find(|f| f.id == id)
                            {
                                folder.name = name;
                            }
                        } else {
                            this.workspace.add_folder(name, parent);
                        }
                        this.filter
                            .update(cx, |state, cx| state.set_value("", window, cx));
                        this.schedule_save(cx);
                        cx.notify();
                    })
                    .ok();
                    true
                })
        });
    }

    fn drop_item(&mut self, item: Item, parent: Option<Uuid>, cx: &mut Context<Self>) {
        if let Some(id) = parent {
            self.filtered_collapsed.remove(&id);
        }
        match item {
            Item::Request(id) => self
                .workspace
                .move_requests(&self.request_group(id), parent),
            Item::Folder(id) => self.workspace.move_folder(id, parent),
        }
        self.schedule_save(cx);
        cx.notify();
    }

    fn request_row(
        &self,
        request: &Request,
        depth: usize,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let selected = self.selection.ids.len();
        let id = request.id;
        let is_selected = self.selection.ids.contains(&id);
        let group = is_selected && selected > 1;
        let name = if request.name.trim().is_empty() {
            request.suggested_name()
        } else {
            request.name.clone()
        };
        let drag_label = if group {
            format!("{selected} requests")
        } else {
            name.clone()
        };
        let scroll = self.list_scroll.clone();
        let (label, color) = method_label(request, cx);
        let view = cx.entity();
        div()
            .id(SharedString::from(format!("req-{id}")))
            .mx_2()
            .pl(indent(depth))
            .pr_2()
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
                            .child(name),
                    )
                    .when(self.in_flight.contains_key(&id), |this| {
                        this.child(gpui_kit::component::spinner::Spinner::new().xsmall())
                    }),
            )
            .on_drag(Item::Request(id), move |_, offset, _, cx| {
                cx.new(|_| DragLabel {
                    name: drag_label.clone(),
                    offset,
                    scroll: scroll.clone(),
                })
            })
            .on_click(
                cx.listener(move |this, event, window, cx| {
                    this.click_request(id, event, window, cx)
                }),
            )
            .context_menu(move |menu, window, _| {
                menu.item(
                    PopupMenuItem::new("Duplicate")
                        .icon(IconName::Copy)
                        .on_click(window.listener_for(&view, move |this, _, window, cx| {
                            this.duplicate_request(id, window, cx)
                        })),
                )
                .item(
                    PopupMenuItem::new("Copy as cURL")
                        .icon(IconName::SquareTerminal)
                        .on_click(window.listener_for(&view, move |this, _, window, cx| {
                            this.copy_as_curl(id, window, cx)
                        })),
                )
                .separator()
                .item(
                    PopupMenuItem::new(if group {
                        format!("Delete {selected} requests…")
                    } else {
                        "Delete…".into()
                    })
                    .icon(IconName::Delete)
                    .danger()
                    .on_click(window.listener_for(
                        &view,
                        move |this, _, window, cx| {
                            this.confirm_delete(this.request_group(id), window, cx)
                        },
                    )),
                )
            })
            .into_any_element()
    }

    fn folder_row(
        &self,
        folder: &crate::model::Folder,
        depth: usize,
        count: usize,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let id = folder.id;
        let expanded = if self.filter_text.trim().is_empty() {
            !folder.collapsed
        } else {
            !self.filtered_collapsed.contains(&id)
        };
        let view = cx.entity();
        let drag_view = view.clone();
        let scroll = self.list_scroll.clone();
        let name = folder.name.clone();
        h_flex()
            .id(SharedString::from(format!("folder-{id}")))
            .mx_2()
            .pl(indent(depth))
            .pr_2()
            .py(px(5.))
            .gap_1p5()
            .rounded(cx.theme().radius)
            .cursor_pointer()
            .hover(|s| s.bg(cx.theme().sidebar_accent.opacity(0.55)))
            .child(
                Icon::new(if expanded {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .xsmall()
                .text_color(cx.theme().muted_foreground),
            )
            .child(
                Icon::new(if expanded {
                    IconName::FolderOpen
                } else {
                    IconName::Folder
                })
                .small()
                .text_color(gold(cx)),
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
                    .child(name.clone()),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(count.to_string()),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                window.focus(&this.list_focus, cx);
                if !this.filter_text.trim().is_empty() {
                    if expanded {
                        this.filtered_collapsed.insert(id);
                    } else {
                        this.filtered_collapsed.remove(&id);
                    }
                } else if let Some(folder) = this.workspace.folders.iter_mut().find(|f| f.id == id)
                {
                    folder.collapsed = expanded;
                    this.schedule_save(cx);
                }
                cx.notify();
            }))
            .on_drag(Item::Folder(id), move |_, offset, _, cx| {
                cx.new(|_| DragLabel {
                    name: name.clone(),
                    offset,
                    scroll: scroll.clone(),
                })
            })
            .can_drop(move |item, _, cx| match item.downcast_ref::<Item>() {
                Some(Item::Folder(source)) => drag_view
                    .read(cx)
                    .workspace
                    .can_move_folder(*source, Some(id)),
                Some(Item::Request(_)) => true,
                None => false,
            })
            .drag_over::<Item>(|s, _, _, cx| s.bg(gold(cx).opacity(0.20)))
            .on_drop(
                cx.listener(move |this, item: &Item, _, cx| this.drop_item(*item, Some(id), cx)),
            )
            .context_menu(move |menu, window, _| {
                menu.item(
                    PopupMenuItem::new("New subfolder…")
                        .icon(IconName::Folder)
                        .on_click(window.listener_for(&view, move |this, _, window, cx| {
                            this.folder_dialog(None, Some(id), window, cx)
                        })),
                )
                .item(PopupMenuItem::new("Rename…").on_click(
                    window.listener_for(&view, move |this, _, window, cx| {
                        this.folder_dialog(Some(id), None, window, cx)
                    }),
                ))
                .separator()
                .item(PopupMenuItem::new("Remove folder, keep contents").on_click(
                    window.listener_for(&view, move |this, _, _, cx| {
                        this.workspace.remove_folder(id);
                        this.schedule_save(cx);
                        cx.notify();
                    }),
                ))
            })
            .into_any_element()
    }
}
