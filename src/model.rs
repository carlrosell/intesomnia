//! The persisted data model: requests, their parts, and the workspace.

mod folders;
pub use folders::Folder;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const METHODS: [&str; 7] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RequestKind {
    #[default]
    Http,
    GraphQl,
}

/// One row of a key/value table: headers, query params, form fields, env vars.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyValue {
    #[serde(default = "enabled_default")]
    pub enabled: bool,
    pub name: String,
    pub value: String,
}

fn enabled_default() -> bool {
    true
}

impl KeyValue {
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            enabled: true,
            name: name.into(),
            value: value.into(),
        }
    }

    pub fn is_blank(&self) -> bool {
        self.name.trim().is_empty() && self.value.trim().is_empty()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BodyKind {
    #[default]
    None,
    Json,
    Text,
    Xml,
    FormUrlEncoded,
    Multipart,
}

impl BodyKind {
    pub const ALL: [BodyKind; 6] = [
        BodyKind::None,
        BodyKind::Json,
        BodyKind::Text,
        BodyKind::Xml,
        BodyKind::FormUrlEncoded,
        BodyKind::Multipart,
    ];

    pub fn label(self) -> &'static str {
        match self {
            BodyKind::None => "No body",
            BodyKind::Json => "JSON",
            BodyKind::Text => "Plain text",
            BodyKind::Xml => "XML",
            BodyKind::FormUrlEncoded => "Form URL encoded",
            BodyKind::Multipart => "Multipart form",
        }
    }

    /// The Content-Type sent when the request has no explicit one.
    pub fn default_content_type(self) -> Option<&'static str> {
        match self {
            BodyKind::None | BodyKind::Multipart => None,
            BodyKind::Json => Some("application/json"),
            BodyKind::Text => Some("text/plain"),
            BodyKind::Xml => Some("application/xml"),
            BodyKind::FormUrlEncoded => Some("application/x-www-form-urlencoded"),
        }
    }

    pub fn uses_text(self) -> bool {
        matches!(self, BodyKind::Json | BodyKind::Text | BodyKind::Xml)
    }

    pub fn uses_form(self) -> bool {
        matches!(self, BodyKind::FormUrlEncoded | BodyKind::Multipart)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Body {
    #[serde(default)]
    pub kind: BodyKind,
    #[serde(default)]
    pub text: String,
    /// Fields for URL-encoded and multipart bodies. In multipart, a value
    /// starting with `@` names a file to upload.
    #[serde(default)]
    pub form: Vec<KeyValue>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuthKind {
    #[default]
    None,
    Bearer,
    Basic,
}

impl AuthKind {
    pub const ALL: [AuthKind; 3] = [AuthKind::None, AuthKind::Bearer, AuthKind::Basic];

    pub fn label(self) -> &'static str {
        match self {
            AuthKind::None => "No auth",
            AuthKind::Bearer => "Bearer token",
            AuthKind::Basic => "Basic auth",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Auth {
    #[serde(default)]
    pub kind: AuthKind,
    #[serde(default)]
    pub token: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphQlPayload {
    #[serde(default)]
    pub query: String,
    #[serde(default)]
    pub variables: String,
    #[serde(default)]
    pub operation_name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub id: Uuid,
    pub name: String,
    #[serde(default)]
    pub kind: RequestKind,
    pub method: String,
    pub url: String,
    /// Query parameters. Enabled ones are mirrored in `url`; disabled ones are
    /// kept here only.
    #[serde(default)]
    pub params: Vec<KeyValue>,
    #[serde(default)]
    pub headers: Vec<KeyValue>,
    #[serde(default)]
    pub body: Body,
    #[serde(default)]
    pub auth: Auth,
    #[serde(default)]
    pub graphql: GraphQlPayload,
}

impl Request {
    pub fn new_http() -> Self {
        Self {
            id: Uuid::new_v4(),
            name: "New request".into(),
            kind: RequestKind::Http,
            method: "GET".into(),
            url: String::new(),
            params: Vec::new(),
            headers: Vec::new(),
            body: Body::default(),
            auth: Auth::default(),
            graphql: GraphQlPayload::default(),
        }
    }

    pub fn new_graphql() -> Self {
        Self {
            name: "New GraphQL query".into(),
            kind: RequestKind::GraphQl,
            method: "POST".into(),
            graphql: GraphQlPayload {
                query: "query {\n  \n}\n".into(),
                variables: "{}".into(),
                operation_name: String::new(),
            },
            ..Self::new_http()
        }
    }

    /// A short label for lists, derived from the URL when the request has
    /// not been named.
    pub fn suggested_name(&self) -> String {
        let Ok(url) = url::Url::parse(&self.url) else {
            return self.url.chars().take(40).collect();
        };
        let path = url.path().trim_end_matches('/');
        let last = path.rsplit('/').find(|s| !s.is_empty());
        match last {
            Some(segment) => format!("{} /{}", url.host_str().unwrap_or(""), segment),
            None => url.host_str().unwrap_or("").to_string(),
        }
    }

    #[cfg(test)]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .rev()
            .find(|h| h.enabled && h.name.eq_ignore_ascii_case(name))
            .map(|h| h.value.as_str())
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Workspace {
    #[serde(default)]
    pub requests: Vec<Request>,
    #[serde(default)]
    pub folders: Vec<Folder>,
    /// Keep organization independent of request edits and imports.
    #[serde(default)]
    pub request_folders: BTreeMap<Uuid, Uuid>,
    /// Variables available as `{{ name }}` in URLs, headers, bodies and auth.
    #[serde(default)]
    pub environment: Vec<KeyValue>,
    #[serde(default)]
    pub selected: Option<Uuid>,
    #[serde(default)]
    pub dark_mode: Option<bool>,
}

impl Workspace {
    pub fn sample() -> Self {
        let mut get = Request::new_http();
        get.name = "Example GET".into();
        get.url = "https://httpbin.org/get?hello=world".into();
        get.params = vec![KeyValue::new("hello", "world")];
        get.headers = vec![KeyValue::new("Accept", "application/json")];

        let mut post = Request::new_http();
        post.name = "Example POST JSON".into();
        post.method = "POST".into();
        post.url = "{{ base_url }}/post".into();
        post.headers = vec![KeyValue::new("Content-Type", "application/json")];
        post.body = Body {
            kind: BodyKind::Json,
            text: "{\n  \"name\": \"Intesomnia\",\n  \"fast\": true\n}".into(),
            form: Vec::new(),
        };

        let mut gql = Request::new_graphql();
        gql.name = "Countries (GraphQL)".into();
        gql.url = "https://countries.trevorblades.com/graphql".into();
        gql.graphql.query = "query Countries($code: ID!) {\n  continent(code: $code) {\n    name\n    countries {\n      code\n      name\n      emoji\n    }\n  }\n}\n".into();
        gql.graphql.variables = "{\n  \"code\": \"EU\"\n}".into();

        let selected = Some(get.id);
        Self {
            requests: vec![get, post, gql],
            environment: vec![KeyValue::new("base_url", "https://httpbin.org")],
            selected,
            ..Self::default()
        }
    }

    pub fn request(&self, id: uuid::Uuid) -> Option<&Request> {
        self.requests.iter().find(|r| r.id == id)
    }

    pub fn request_mut(&mut self, id: uuid::Uuid) -> Option<&mut Request> {
        self.requests.iter_mut().find(|r| r.id == id)
    }
}
