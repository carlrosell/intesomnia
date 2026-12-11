//! Schema-aware field completion for the GraphQL query editor.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::{Rope, input::CompletionProvider};
use gpui_kit::{App, Task, Window};
use lsp_types::{
    CompletionContext, CompletionItem, CompletionItemKind, CompletionResponse, Documentation,
};

use crate::graphql::Schema;

/// Shared slot the editor reads the current schema from; the owner swaps the
/// schema in when introspection finishes.
pub type SchemaSlot = Rc<RefCell<Option<Arc<Schema>>>>;

pub struct GraphQlCompletions {
    pub schema: SchemaSlot,
}

impl CompletionProvider for GraphQlCompletions {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        trigger: CompletionContext,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Task<anyhow::Result<CompletionResponse>> {
        let Some(schema) = self.schema.borrow().clone() else {
            return Task::ready(Ok(CompletionResponse::Array(Vec::new())));
        };
        let query = trigger.trigger_character.unwrap_or_default().to_lowercase();
        let document = text.to_string();
        let offset = offset.min(document.len());
        let items = match schema.type_at_offset(&document, offset) {
            Some(ty) => {
                let mut fields: Vec<CompletionItem> = ty
                    .fields()
                    .iter()
                    .filter(|f| query.is_empty() || f.name.to_lowercase().contains(&query))
                    .map(|f| CompletionItem {
                        label: f.name.clone(),
                        kind: Some(CompletionItemKind::FIELD),
                        detail: Some(f.ty.to_string()),
                        documentation: f.description.clone().map(Documentation::String),
                        deprecated: Some(f.is_deprecated),
                        ..Default::default()
                    })
                    .collect();
                // Prefix matches first, then alphabetical.
                fields.sort_by_key(|item| {
                    (
                        !item.label.to_lowercase().starts_with(&query),
                        item.label.clone(),
                    )
                });
                fields
            }
            None => ["query", "mutation", "subscription", "fragment"]
                .into_iter()
                .filter(|k| k.starts_with(&query))
                .map(|k| CompletionItem {
                    label: k.to_string(),
                    kind: Some(CompletionItemKind::KEYWORD),
                    ..Default::default()
                })
                .collect(),
        };
        Task::ready(Ok(CompletionResponse::Array(items)))
    }

    fn is_completion_trigger(&self, _offset: usize, new_text: &str, _cx: &mut App) -> bool {
        !new_text.is_empty() && new_text.chars().all(|c| c.is_alphanumeric() || c == '_')
    }
}
