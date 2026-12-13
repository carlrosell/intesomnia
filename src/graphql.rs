//! GraphQL schema introspection: the query, a typed model of its result, and
//! helpers for the docs explorer and query completion.

use std::collections::BTreeMap;

use anyhow::{Result, anyhow};
use serde::Deserialize;

pub const INTROSPECTION_QUERY: &str = r#"query IntrospectionQuery {
  __schema {
    queryType { name }
    mutationType { name }
    subscriptionType { name }
    types { ...FullType }
    directives {
      name
      description
      locations
      args { ...InputValue }
    }
  }
}

fragment FullType on __Type {
  kind
  name
  description
  fields(includeDeprecated: true) {
    name
    description
    args { ...InputValue }
    type { ...TypeRef }
    isDeprecated
    deprecationReason
  }
  inputFields { ...InputValue }
  interfaces { ...TypeRef }
  enumValues(includeDeprecated: true) {
    name
    description
    isDeprecated
    deprecationReason
  }
  possibleTypes { ...TypeRef }
}

fragment InputValue on __InputValue {
  name
  description
  type { ...TypeRef }
  defaultValue
}

fragment TypeRef on __Type {
  kind
  name
  ofType {
    kind
    name
    ofType {
      kind
      name
      ofType {
        kind
        name
        ofType {
          kind
          name
          ofType {
            kind
            name
            ofType {
              kind
              name
              ofType {
                kind
                name
              }
            }
          }
        }
      }
    }
  }
}"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TypeKind {
    Scalar,
    Object,
    Interface,
    Union,
    Enum,
    InputObject,
    List,
    NonNull,
}

impl TypeKind {
    pub fn keyword(self) -> &'static str {
        match self {
            TypeKind::Scalar => "scalar",
            TypeKind::Object => "type",
            TypeKind::Interface => "interface",
            TypeKind::Union => "union",
            TypeKind::Enum => "enum",
            TypeKind::InputObject => "input",
            TypeKind::List | TypeKind::NonNull => "",
        }
    }
}

/// A reference to a type, with list and non-null wrappers.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TypeRef {
    pub kind: TypeKind,
    pub name: Option<String>,
    pub of_type: Option<Box<TypeRef>>,
}

impl TypeRef {
    /// The innermost named type, e.g. `User` for `[User!]!`.
    pub fn named(&self) -> &str {
        match (&self.name, &self.of_type) {
            (Some(name), _) => name,
            (None, Some(inner)) => inner.named(),
            (None, None) => "",
        }
    }
}

impl std::fmt::Display for TypeRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.kind {
            TypeKind::NonNull => match &self.of_type {
                Some(inner) => write!(f, "{inner}!"),
                None => write!(f, "!"),
            },
            TypeKind::List => match &self.of_type {
                Some(inner) => write!(f, "[{inner}]"),
                None => write!(f, "[]"),
            },
            _ => write!(f, "{}", self.name.as_deref().unwrap_or("?")),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InputValue {
    pub name: String,
    pub description: Option<String>,
    #[serde(rename = "type")]
    pub ty: TypeRef,
    pub default_value: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Field {
    pub name: String,
    pub description: Option<String>,
    #[serde(default)]
    pub args: Vec<InputValue>,
    #[serde(rename = "type")]
    pub ty: TypeRef,
    #[serde(default)]
    pub is_deprecated: bool,
    pub deprecation_reason: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnumValue {
    pub name: String,
    pub description: Option<String>,
    #[serde(default)]
    pub is_deprecated: bool,
    pub deprecation_reason: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TypeDef {
    pub kind: TypeKind,
    pub name: String,
    pub description: Option<String>,
    pub fields: Option<Vec<Field>>,
    pub input_fields: Option<Vec<InputValue>>,
    pub interfaces: Option<Vec<TypeRef>>,
    pub enum_values: Option<Vec<EnumValue>>,
    pub possible_types: Option<Vec<TypeRef>>,
}

impl TypeDef {
    pub fn fields(&self) -> &[Field] {
        self.fields.as_deref().unwrap_or_default()
    }

    pub fn input_fields(&self) -> &[InputValue] {
        self.input_fields.as_deref().unwrap_or_default()
    }

    pub fn enum_values(&self) -> &[EnumValue] {
        self.enum_values.as_deref().unwrap_or_default()
    }

    pub fn interfaces(&self) -> &[TypeRef] {
        self.interfaces.as_deref().unwrap_or_default()
    }

    pub fn possible_types(&self) -> &[TypeRef] {
        self.possible_types.as_deref().unwrap_or_default()
    }

    pub fn is_builtin(&self) -> bool {
        self.name.starts_with("__")
    }
}

#[derive(Clone, Debug, Deserialize)]
struct NamedRef {
    name: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawSchema {
    query_type: Option<NamedRef>,
    mutation_type: Option<NamedRef>,
    subscription_type: Option<NamedRef>,
    types: Vec<TypeDef>,
}

/// `request` turned into the introspection query for its endpoint, keeping
/// its URL, headers and auth.
pub fn introspection_request(request: &crate::model::Request) -> crate::model::Request {
    let mut introspection = request.clone();
    introspection.kind = crate::model::RequestKind::GraphQl;
    introspection.method = "POST".into();
    introspection.graphql = crate::model::GraphQlPayload {
        query: INTROSPECTION_QUERY.into(),
        variables: "{}".into(),
        operation_name: "IntrospectionQuery".into(),
    };
    introspection
}

#[derive(Clone, Debug)]
pub struct Schema {
    pub query_type: Option<String>,
    pub mutation_type: Option<String>,
    pub subscription_type: Option<String>,
    pub types: BTreeMap<String, TypeDef>,
}

impl Schema {
    /// Parse an introspection response: `{ "data": { "__schema": … } }`,
    /// `{ "__schema": … }`, or the schema object itself.
    pub fn from_introspection(json: &serde_json::Value) -> Result<Self> {
        if let Some(errors) = json.get("errors").and_then(|e| e.as_array())
            && json.get("data").is_none_or(|d| d.is_null())
        {
            let messages: Vec<String> = errors
                .iter()
                .filter_map(|e| e.get("message").and_then(|m| m.as_str()))
                .map(str::to_string)
                .collect();
            return Err(anyhow!("Introspection failed: {}", messages.join("; ")));
        }
        let schema = json
            .pointer("/data/__schema")
            .or_else(|| json.get("__schema"))
            .unwrap_or(json);
        let raw: RawSchema = serde_json::from_value(schema.clone())
            .map_err(|err| anyhow!("The response is not an introspection result: {err}"))?;
        Ok(Self {
            query_type: raw.query_type.map(|t| t.name),
            mutation_type: raw.mutation_type.map(|t| t.name),
            subscription_type: raw.subscription_type.map(|t| t.name),
            types: raw.types.into_iter().map(|t| (t.name.clone(), t)).collect(),
        })
    }

    pub fn get(&self, name: &str) -> Option<&TypeDef> {
        self.types.get(name)
    }

    /// The root operation types, labeled, in display order.
    pub fn roots(&self) -> Vec<(&'static str, &str)> {
        [
            ("Query", self.query_type.as_deref()),
            ("Mutation", self.mutation_type.as_deref()),
            ("Subscription", self.subscription_type.as_deref()),
        ]
        .into_iter()
        .filter_map(|(label, name)| name.map(|n| (label, n)))
        .collect()
    }

    /// Types defined by the API, excluding introspection types.
    pub fn user_types(&self) -> impl Iterator<Item = &TypeDef> {
        self.types.values().filter(|t| !t.is_builtin())
    }

    /// Types and fields whose names contain `query` (case-insensitive).
    pub fn search(&self, query: &str) -> Vec<SearchHit> {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return Vec::new();
        }
        let mut hits = Vec::new();
        for ty in self.user_types() {
            if ty.name.to_lowercase().contains(&query) {
                hits.push(SearchHit {
                    type_name: ty.name.clone(),
                    field: None,
                });
            }
        }
        for ty in self.user_types() {
            for field in ty.fields() {
                if field.name.to_lowercase().contains(&query) {
                    hits.push(SearchHit {
                        type_name: ty.name.clone(),
                        field: Some(field.name.clone()),
                    });
                }
            }
        }
        hits.truncate(200);
        hits
    }

    /// The type whose fields are selectable at `offset` in `query`, found by
    /// walking selection sets from the operation root. Used for completion.
    pub fn type_at_offset(&self, query: &str, offset: usize) -> Option<&TypeDef> {
        let text = &query[..offset.min(query.len())];
        let mut stack: Vec<Option<String>> = Vec::new();
        let mut pending: Option<String> = None; // type for the next `{`
        let mut last_word: Option<String> = None;
        let mut current_type: Option<String> = None;
        let mut paren_depth = 0usize;
        let mut words = Vec::<String>::new();

        let chars: Vec<char> = text.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            if c == '#' {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
                continue;
            }
            if c == '"' {
                // Skip strings, including block strings.
                let block = chars[i..].starts_with(&['"', '"', '"']);
                i += if block { 3 } else { 1 };
                while i < chars.len() {
                    if block && chars[i..].starts_with(&['"', '"', '"']) {
                        i += 3;
                        break;
                    }
                    if !block && chars[i] == '\\' {
                        i += 2;
                        continue;
                    }
                    if !block && chars[i] == '"' {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                continue;
            }
            if paren_depth > 0 {
                match c {
                    '(' => paren_depth += 1,
                    ')' => paren_depth -= 1,
                    _ => {}
                }
                i += 1;
                continue;
            }
            if c.is_alphanumeric() || c == '_' {
                let start = i;
                while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                    i += 1;
                }
                let word: String = chars[start..i].iter().collect();
                words.push(word.clone());
                let n = words.len();
                if n >= 2 && words[n - 2] == "on" {
                    // `fragment X on Type` or `... on Type`
                    pending = Some(word);
                    last_word = None;
                } else if stack.is_empty()
                    && matches!(word.as_str(), "query" | "mutation" | "subscription")
                {
                    pending = match word.as_str() {
                        "query" => self.query_type.clone(),
                        "mutation" => self.mutation_type.clone(),
                        _ => self.subscription_type.clone(),
                    };
                    last_word = None;
                } else if word != "on" && word != "fragment" {
                    last_word = Some(word);
                }
                continue;
            }
            match c {
                '(' => paren_depth += 1,
                ':' => {
                    // `alias: field` — the next word is the field.
                    last_word = None;
                }
                '{' => {
                    let next_type = if let Some(pending) = pending.take() {
                        Some(pending)
                    } else if stack.is_empty() {
                        self.query_type.clone()
                    } else {
                        let parent = current_type.as_deref().and_then(|t| self.get(t));
                        last_word
                            .as_deref()
                            .and_then(|field| parent?.fields().iter().find(|f| f.name == field))
                            .map(|f| f.ty.named().to_string())
                    };
                    stack.push(current_type.take());
                    current_type = next_type;
                    last_word = None;
                }
                '}' => {
                    current_type = stack.pop().flatten();
                    last_word = None;
                }
                _ => {}
            }
            i += 1;
        }
        if stack.is_empty() {
            return None;
        }
        current_type.as_deref().and_then(|name| self.get(name))
    }

    /// The schema as SDL text.
    pub fn to_sdl(&self) -> String {
        let mut out = String::new();
        let description = |out: &mut String, text: &Option<String>, indent: &str| {
            if let Some(text) = text.as_deref().filter(|t| !t.trim().is_empty()) {
                if text.contains('\n') || text.contains('"') {
                    out.push_str(&format!("{indent}\"\"\"\n"));
                    for line in text.lines() {
                        out.push_str(&format!("{indent}{line}\n"));
                    }
                    out.push_str(&format!("{indent}\"\"\"\n"));
                } else {
                    out.push_str(&format!("{indent}\"{text}\"\n"));
                }
            }
        };
        let args = |args: &[InputValue]| {
            if args.is_empty() {
                String::new()
            } else {
                let parts: Vec<String> = args
                    .iter()
                    .map(|a| match &a.default_value {
                        Some(default) => format!("{}: {} = {}", a.name, a.ty, default),
                        None => format!("{}: {}", a.name, a.ty),
                    })
                    .collect();
                format!("({})", parts.join(", "))
            }
        };
        let builtin_scalars = ["String", "Int", "Float", "Boolean", "ID"];
        for ty in self.user_types() {
            if ty.kind == TypeKind::Scalar && builtin_scalars.contains(&ty.name.as_str()) {
                continue;
            }
            description(&mut out, &ty.description, "");
            match ty.kind {
                TypeKind::Scalar => out.push_str(&format!("scalar {}\n\n", ty.name)),
                TypeKind::Union => {
                    let members: Vec<&str> =
                        ty.possible_types().iter().map(|t| t.named()).collect();
                    out.push_str(&format!("union {} = {}\n\n", ty.name, members.join(" | ")));
                }
                TypeKind::Enum => {
                    out.push_str(&format!("enum {} {{\n", ty.name));
                    for value in ty.enum_values() {
                        description(&mut out, &value.description, "  ");
                        out.push_str(&format!("  {}", value.name));
                        if value.is_deprecated {
                            out.push_str(" @deprecated");
                        }
                        out.push('\n');
                    }
                    out.push_str("}\n\n");
                }
                TypeKind::InputObject => {
                    out.push_str(&format!("input {} {{\n", ty.name));
                    for field in ty.input_fields() {
                        description(&mut out, &field.description, "  ");
                        out.push_str(&format!("  {}: {}\n", field.name, field.ty));
                    }
                    out.push_str("}\n\n");
                }
                TypeKind::Object | TypeKind::Interface => {
                    out.push_str(&format!("{} {}", ty.kind.keyword(), ty.name));
                    let interfaces: Vec<&str> = ty.interfaces().iter().map(|t| t.named()).collect();
                    if !interfaces.is_empty() {
                        out.push_str(&format!(" implements {}", interfaces.join(" & ")));
                    }
                    out.push_str(" {\n");
                    for field in ty.fields() {
                        description(&mut out, &field.description, "  ");
                        out.push_str(&format!(
                            "  {}{}: {}",
                            field.name,
                            args(&field.args),
                            field.ty
                        ));
                        if field.is_deprecated {
                            out.push_str(" @deprecated");
                        }
                        out.push('\n');
                    }
                    out.push_str("}\n\n");
                }
                TypeKind::List | TypeKind::NonNull => {}
            }
        }
        out.trim_end().to_string() + "\n"
    }
}

/// Names of the operations defined at the top level of a GraphQL document.
pub fn operation_names(document: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut depth = 0usize;
    let mut chars = document.char_indices().peekable();
    let mut expect_name = false;
    while let Some((i, c)) = chars.next() {
        match c {
            '#' => {
                for (_, c) in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
            }
            '"' => {
                while let Some((_, c)) = chars.next() {
                    if c == '\\' {
                        chars.next();
                    } else if c == '"' {
                        break;
                    }
                }
            }
            '{' => {
                depth += 1;
                expect_name = false;
            }
            '}' => depth = depth.saturating_sub(1),
            '(' => expect_name = false,
            c if depth == 0 && (c.is_alphabetic() || c == '_') => {
                let mut end = i + c.len_utf8();
                while let Some(&(j, next)) = chars.peek() {
                    if next.is_alphanumeric() || next == '_' {
                        end = j + next.len_utf8();
                        chars.next();
                    } else {
                        break;
                    }
                }
                let word = &document[i..end];
                if expect_name {
                    names.push(word.to_string());
                    expect_name = false;
                } else {
                    expect_name = matches!(word, "query" | "mutation" | "subscription");
                }
            }
            _ => {}
        }
    }
    names
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchHit {
    pub type_name: String,
    pub field: Option<String>,
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn sample_schema() -> Schema {
        let json = serde_json::json!({
          "data": { "__schema": {
            "queryType": { "name": "Query" },
            "mutationType": { "name": "Mutation" },
            "subscriptionType": null,
            "types": [
              { "kind": "OBJECT", "name": "Query", "description": "Root", "fields": [
                  { "name": "user", "description": "Find a user", "args": [
                      { "name": "id", "description": null, "type": { "kind": "NON_NULL", "name": null, "ofType": { "kind": "SCALAR", "name": "ID", "ofType": null } }, "defaultValue": null }
                    ],
                    "type": { "kind": "OBJECT", "name": "User", "ofType": null }, "isDeprecated": false, "deprecationReason": null },
                  { "name": "users", "description": null, "args": [],
                    "type": { "kind": "NON_NULL", "name": null, "ofType": { "kind": "LIST", "name": null, "ofType": { "kind": "NON_NULL", "name": null, "ofType": { "kind": "OBJECT", "name": "User", "ofType": null } } } },
                    "isDeprecated": false, "deprecationReason": null }
                ], "inputFields": null, "interfaces": [], "enumValues": null, "possibleTypes": null },
              { "kind": "OBJECT", "name": "Mutation", "description": null, "fields": [
                  { "name": "rename", "description": null, "args": [], "type": { "kind": "OBJECT", "name": "User", "ofType": null }, "isDeprecated": false, "deprecationReason": null }
                ], "inputFields": null, "interfaces": [], "enumValues": null, "possibleTypes": null },
              { "kind": "OBJECT", "name": "User", "description": "A person", "fields": [
                  { "name": "id", "description": null, "args": [], "type": { "kind": "SCALAR", "name": "ID", "ofType": null }, "isDeprecated": false, "deprecationReason": null },
                  { "name": "name", "description": null, "args": [], "type": { "kind": "SCALAR", "name": "String", "ofType": null }, "isDeprecated": false, "deprecationReason": null },
                  { "name": "role", "description": null, "args": [], "type": { "kind": "ENUM", "name": "Role", "ofType": null }, "isDeprecated": true, "deprecationReason": "Use roles" },
                  { "name": "friends", "description": null, "args": [], "type": { "kind": "LIST", "name": null, "ofType": { "kind": "OBJECT", "name": "User", "ofType": null } }, "isDeprecated": false, "deprecationReason": null }
                ], "inputFields": null, "interfaces": [], "enumValues": null, "possibleTypes": null },
              { "kind": "ENUM", "name": "Role", "description": null, "fields": null, "inputFields": null, "interfaces": null,
                "enumValues": [ { "name": "ADMIN", "description": null, "isDeprecated": false, "deprecationReason": null } ], "possibleTypes": null },
              { "kind": "SCALAR", "name": "ID", "description": null, "fields": null, "inputFields": null, "interfaces": null, "enumValues": null, "possibleTypes": null },
              { "kind": "SCALAR", "name": "String", "description": null, "fields": null, "inputFields": null, "interfaces": null, "enumValues": null, "possibleTypes": null },
              { "kind": "OBJECT", "name": "__Type", "description": null, "fields": [], "inputFields": null, "interfaces": [], "enumValues": null, "possibleTypes": null }
            ],
            "directives": []
          }}
        });
        Schema::from_introspection(&json).unwrap()
    }

    #[test]
    fn parses_introspection_and_formats_types() {
        let schema = sample_schema();
        assert_eq!(schema.query_type.as_deref(), Some("Query"));
        assert_eq!(
            schema.roots(),
            vec![("Query", "Query"), ("Mutation", "Mutation")]
        );
        let users = &schema.get("Query").unwrap().fields()[1];
        assert_eq!(users.ty.to_string(), "[User!]!");
        assert_eq!(users.ty.named(), "User");
        assert_eq!(schema.user_types().count(), 6);
    }

    #[test]
    fn sdl_output() {
        let sdl = sample_schema().to_sdl();
        assert!(sdl.contains("type Query {"));
        assert!(sdl.contains("  user(id: ID!): User"));
        assert!(sdl.contains("  role: Role @deprecated"));
        assert!(sdl.contains("enum Role {\n  ADMIN\n}"));
        assert!(!sdl.contains("scalar String"));
    }

    #[test]
    fn search_finds_types_and_fields() {
        let hits = sample_schema().search("user");
        assert!(hits.contains(&SearchHit {
            type_name: "User".into(),
            field: None
        }));
        assert!(hits.contains(&SearchHit {
            type_name: "Query".into(),
            field: Some("users".into())
        }));
    }

    #[test]
    fn type_at_offset_follows_selections() {
        let schema = sample_schema();
        let at = |query: &str| {
            let offset = query.find('|').unwrap();
            let query = query.replace('|', "");
            schema
                .type_at_offset(&query, offset)
                .map(|t| t.name.clone())
        };
        assert_eq!(at("{ |"), Some("Query".into()));
        assert_eq!(
            at("query Q($id: ID!) { user(id: $id) { |"),
            Some("User".into())
        );
        assert_eq!(at("{ users { friends { na| } } }"), Some("User".into()));
        assert_eq!(at("{ u: user(id: \"{\") { id } |"), Some("Query".into()));
        assert_eq!(at("mutation { rename { |"), Some("User".into()));
        assert_eq!(at("fragment F on User { |"), Some("User".into()));
        assert_eq!(at("|"), None);
        assert_eq!(at("{ user { id } } |"), None);
    }

    #[test]
    fn finds_operation_names() {
        let doc =
            "# query Fake\nquery A { a }\nmutation B($x: Int) { b(x: $x) { query } }\n{ anon }";
        assert_eq!(operation_names(doc), vec!["A".to_string(), "B".to_string()]);
        assert!(operation_names("{ me { id } }").is_empty());
    }

    #[test]
    fn reports_introspection_errors() {
        let json = serde_json::json!({ "errors": [{ "message": "introspection disabled" }], "data": null });
        let err = Schema::from_introspection(&json).unwrap_err();
        assert!(err.to_string().contains("introspection disabled"));
    }
}
