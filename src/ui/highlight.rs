//! Syntax highlighting rules GPUI Kit does not ship.

use gpui_kit::component::highlighter::{LanguageConfig, LanguageRegistry};

pub const GRAPHQL_HIGHLIGHTS: &str = include_str!("graphql_highlights.scm");

/// GPUI Kit registers the GraphQL grammar without a highlight query, so
/// queries would render uncolored. Register one.
pub fn register_languages() {
    let config = LanguageConfig::new(
        "graphql",
        tree_sitter_graphql::LANGUAGE.into(),
        Vec::new(),
        GRAPHQL_HIGHLIGHTS,
        "",
        "",
    );
    LanguageRegistry::singleton().register("graphql", &config);
}

#[cfg(test)]
mod tests {
    #[test]
    fn graphql_highlight_query_compiles() {
        let language: tree_sitter::Language = tree_sitter_graphql::LANGUAGE.into();
        tree_sitter::Query::new(&language, super::GRAPHQL_HIGHLIGHTS).expect("valid query");
    }
}
