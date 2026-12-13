//! A Model Context Protocol server on stdio, started with `intesomnia mcp`,
//! so any agent can use the workspace: list, edit and send saved requests,
//! send one-off requests or curl commands, manage environment variables and
//! read GraphQL schemas.
//!
//! Changes go through [`crate::ops`]: when the app is open they appear in its
//! window right away, otherwise they are written to the workspace file.

use std::io::{BufRead as _, Write as _};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::curl;
use crate::graphql::{Schema, introspection_request};
use crate::http::{self, HttpResponse, format_duration, format_size};
use crate::model::{Auth, AuthKind, Body, BodyKind, KeyValue, Request, RequestKind, Workspace};
use crate::ops::{self, Backend, Op};
use crate::params::{merge_params_from_url, url_with_params};

/// Newest first; an unknown client version gets the newest.
const PROTOCOL_VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const INSTRUCTIONS: &str = "Intesomnia is the user's HTTP and GraphQL client. \
Its workspace holds saved requests and environment variables used as {{ name }} \
in URLs, headers, bodies and auth. Call list_requests first to see what exists \
and refer to requests by id or exact name. send_request sends a saved request, \
a curl command, or a one-off request. Changes appear live in the app window \
when it is open.";

const DEFAULT_BODY_CHARS: usize = 20_000;
const DEFAULT_SCHEMA_CHARS: usize = 60_000;
const DEFAULT_TIMEOUT_SECONDS: f64 = 60.0;

type Out = Arc<Mutex<std::io::Stdout>>;

pub fn run() -> Result<()> {
    let out: Out = Arc::new(Mutex::new(std::io::stdout()));
    let mut calls: Vec<JoinHandle<()>> = Vec::new();
    for line in std::io::stdin().lock().lines() {
        let line = line.context("read stdin")?;
        if line.trim().is_empty() {
            continue;
        }
        calls.retain(|call| !call.is_finished());
        match serde_json::from_str::<Value>(&line) {
            Ok(message) => calls.extend(handle(message, &out)),
            Err(err) => write(
                &out,
                &error_response(Value::Null, -32700, format!("Parse error: {err}")),
            ),
        }
    }
    // The client closed stdin: finish the calls it is still waiting for.
    for call in calls {
        let _ = call.join();
    }
    Ok(())
}

/// Answer one message. Tool calls run on their own thread, returned so the
/// server can wait for them before it exits.
fn handle(message: Value, out: &Out) -> Option<JoinHandle<()>> {
    // Answers to requests we never send, and notifications, need no reply.
    let method = message.get("method").and_then(Value::as_str)?;
    let id = message.get("id").cloned()?;
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let response = match method {
        "initialize" => result_response(id, initialize(&params)),
        "ping" => result_response(id, json!({})),
        "tools/list" => result_response(id, json!({ "tools": tools() })),
        "tools/call" => {
            // Requests can take a while; keep answering pings meanwhile.
            let out = out.clone();
            return Some(std::thread::spawn(move || {
                let response = match call_tool(&params) {
                    Ok(result) => result_response(id, result),
                    Err(message) => error_response(id, -32602, message),
                };
                write(&out, &response);
            }));
        }
        _ => error_response(id, -32601, format!("Method not found: {method}")),
    };
    write(out, &response);
    None
}

fn write(out: &Out, message: &Value) {
    let Ok(mut line) = serde_json::to_vec(message) else {
        return;
    };
    line.push(b'\n');
    let mut out = out.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let _ = out.write_all(&line).and_then(|()| out.flush());
}

fn result_response(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn error_response(id: Value, code: i64, message: String) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn initialize(params: &Value) -> Value {
    let requested = params.get("protocolVersion").and_then(Value::as_str);
    let version = requested
        .filter(|v| PROTOCOL_VERSIONS.contains(v))
        .unwrap_or(PROTOCOL_VERSIONS[0]);
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": {} },
        "serverInfo": {
            "name": "intesomnia",
            "title": "Intesomnia",
            "version": env!("CARGO_PKG_VERSION"),
        },
        "instructions": INSTRUCTIONS,
    })
}

/// A prompt to paste into any agent so it registers this server, pointing at
/// `exe` (the running Intesomnia binary).
pub fn setup_prompt(exe: &std::path::Path) -> String {
    let path = exe.to_string_lossy();
    let shell = format!("'{}'", path.replace('\'', r"'\''"));
    let config = json!({ "mcpServers": { "intesomnia": { "command": path, "args": ["mcp"] } } });
    format!(
        "Set up the Intesomnia MCP server so you can use my HTTP and GraphQL client: \
my saved requests, environment variables and GraphQL schemas.

It is a local stdio MCP server:
- command: {path}
- args: [\"mcp\"]

Register it at user scope, so it works in every project, the way your tool supports:
- Claude Code: claude mcp add --scope user intesomnia -- {shell} mcp
- Codex: codex mcp add intesomnia -- {shell} mcp
- Any other client: add this to your MCP config:
  {config}

If a server named intesomnia already exists, replace it. Then reload your tools if \
needed, call list_requests, and tell me how many requests you see."
    )
}

// --- tool definitions -------------------------------------------------------

fn tools() -> Value {
    let reference = json!({
        "type": "string",
        "description": "The request's id, or its exact name (case-insensitive)."
    });
    let pairs = |what: &str| {
        json!({
            "description": format!("{what} Either an object {{\"Name\": \"value\"}} or a list of {{name, value, enabled}}."),
            "oneOf": [
                { "type": "object", "additionalProperties": { "type": "string" } },
                { "type": "array", "items": {
                    "type": "object",
                    "properties": {
                        "name": { "type": "string" },
                        "value": { "type": "string" },
                        "enabled": { "type": "boolean" }
                    },
                    "required": ["name", "value"]
                } }
            ]
        })
    };
    let fields = json!({
        "name": { "type": "string", "description": "Name shown in the sidebar." },
        "kind": { "type": "string", "enum": ["http", "graphql"] },
        "method": { "type": "string", "description": "GET, POST, PUT, PATCH, DELETE, HEAD or OPTIONS." },
        "url": { "type": "string", "description": "Full URL; may use {{ variables }}. Its query string becomes the params table." },
        "params": pairs("Query parameters; replaces all of them and rewrites the URL's query string."),
        "headers": pairs("Headers; replaces all of them."),
        "body": {
            "description": "Replaces the body. A string is sent as is (as JSON when it parses as JSON, else plain text). Any other JSON value is sent as a JSON body. For full control pass {kind: none|json|text|xml|form|multipart, text, form}; in multipart forms a value starting with @ uploads that file."
        },
        "auth": {
            "type": "object",
            "description": "Replaces the auth. An explicit Authorization header wins over it.",
            "properties": {
                "type": { "type": "string", "enum": ["none", "bearer", "basic"] },
                "token": { "type": "string" },
                "username": { "type": "string" },
                "password": { "type": "string" }
            },
            "required": ["type"]
        },
        "graphql": {
            "type": "object",
            "description": "GraphQL payload; makes the request a GraphQL request. Omitted parts are kept.",
            "properties": {
                "query": { "type": "string" },
                "variables": { "description": "An object, or a JSON string." },
                "operation_name": { "type": "string" }
            }
        }
    });
    let with = |extra: Value| {
        let mut properties = fields.as_object().cloned().unwrap_or_default();
        properties.extend(extra.as_object().cloned().unwrap_or_default());
        Value::Object(properties)
    };
    let read_only = json!({ "readOnlyHint": true, "openWorldHint": false });

    json!([
        {
            "name": "list_requests",
            "title": "List requests",
            "description": "List the saved requests: id, name, kind, method and URL.",
            "inputSchema": { "type": "object", "properties": {
                "filter": { "type": "string", "description": "Only requests whose name or URL contains this text." }
            } },
            "annotations": read_only,
        },
        {
            "name": "get_request",
            "title": "Get request",
            "description": "Show a saved request in full: params, headers, body, auth and GraphQL payload. The output uses the same fields that update_request accepts.",
            "inputSchema": { "type": "object", "properties": { "request": reference }, "required": ["request"] },
            "annotations": read_only,
        },
        {
            "name": "create_request",
            "title": "Create request",
            "description": "Save a new request, from a curl command and/or fields (fields override what the curl command sets). Returns the saved request.",
            "inputSchema": { "type": "object", "properties": with(json!({
                "curl": { "type": "string", "description": "A curl command, e.g. from browser dev tools (Copy as cURL)." }
            })) },
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": false },
        },
        {
            "name": "update_request",
            "title": "Update request",
            "description": "Change a saved request. Only the fields you pass change; headers, params, body and auth are replaced as a whole.",
            "inputSchema": { "type": "object", "properties": with(json!({ "request": reference })), "required": ["request"] },
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false },
        },
        {
            "name": "delete_request",
            "title": "Delete request",
            "description": "Delete a saved request.",
            "inputSchema": { "type": "object", "properties": { "request": reference }, "required": ["request"] },
            "annotations": { "readOnlyHint": false, "destructiveHint": true, "idempotentHint": true, "openWorldHint": false },
        },
        {
            "name": "send_request",
            "title": "Send request",
            "description": "Send an HTTP or GraphQL request and return the status, timing, headers and body. Send a saved request by passing `request` (other fields override it for this send only), or a one-off request with `curl` and/or `url` and the other fields. Environment variables are filled in.",
            "inputSchema": { "type": "object", "properties": with(json!({
                "request": reference,
                "curl": { "type": "string", "description": "A curl command to send." },
                "save": { "type": "boolean", "description": "Also save the request as sent: a new request for one-off sends, or the overrides for a saved one. Default false." },
                "include_headers": { "type": "boolean", "description": "Include response headers. Default true." },
                "max_body_chars": { "type": "integer", "minimum": 0, "description": format!("Truncate the response body after this many characters. Default {DEFAULT_BODY_CHARS}.") },
                "timeout_seconds": { "type": "number", "exclusiveMinimum": 0, "description": format!("Give up after this long. Default {DEFAULT_TIMEOUT_SECONDS}.") }
            })) },
            "annotations": { "readOnlyHint": false, "destructiveHint": true, "openWorldHint": true },
        },
        {
            "name": "export_curl",
            "title": "Export as curl",
            "description": "A saved request as a bash curl command, with environment variables filled in.",
            "inputSchema": { "type": "object", "properties": { "request": reference }, "required": ["request"] },
            "annotations": read_only,
        },
        {
            "name": "get_environment",
            "title": "Get environment",
            "description": "List the environment variables, used as {{ name }} in requests.",
            "inputSchema": { "type": "object", "properties": {} },
            "annotations": read_only,
        },
        {
            "name": "set_environment",
            "title": "Set environment variables",
            "description": "Set or remove environment variables. Others are kept.",
            "inputSchema": { "type": "object", "properties": {
                "variables": {
                    "type": "object",
                    "description": "Variable names mapped to their new value, or to null to remove the variable.",
                    "additionalProperties": { "type": ["string", "null"] }
                }
            }, "required": ["variables"] },
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false },
        },
        {
            "name": "graphql_schema",
            "title": "GraphQL schema",
            "description": "Fetch a GraphQL API's schema by introspection and return it as SDL, or search it for type and field names. Uses a saved request's URL, headers and auth, or a URL.",
            "inputSchema": { "type": "object", "properties": {
                "request": reference,
                "url": { "type": "string", "description": "The GraphQL endpoint, when not using a saved request." },
                "headers": pairs("Extra headers for the introspection request."),
                "search": { "type": "string", "description": "Return only type and field names containing this text." },
                "max_chars": { "type": "integer", "minimum": 0, "description": format!("Truncate the SDL after this many characters. Default {DEFAULT_SCHEMA_CHARS}.") }
            } },
            "annotations": { "readOnlyHint": true, "openWorldHint": true },
        }
    ])
}

fn call_tool(params: &Value) -> Result<Value, String> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or("Missing tool name")?;
    let args = match params.get("arguments") {
        None | Some(Value::Null) => json!({}),
        Some(args) => args.clone(),
    };
    let result = match name {
        "list_requests" => parse(args).and_then(list_requests),
        "get_request" => parse(args).and_then(get_request),
        "create_request" => parse(args).and_then(create_request),
        "update_request" => parse(args).and_then(update_request),
        "delete_request" => parse(args).and_then(delete_request),
        "send_request" => parse(args).and_then(send_request),
        "export_curl" => parse(args).and_then(export_curl),
        "get_environment" => get_environment(),
        "set_environment" => parse(args).and_then(set_environment),
        "graphql_schema" => parse(args).and_then(graphql_schema),
        _ => return Err(format!("Unknown tool: {name}")),
    };
    Ok(match result {
        Ok(text) => json!({ "content": [{ "type": "text", "text": text }] }),
        Err(err) => json!({
            "content": [{ "type": "text", "text": format!("{err:#}") }],
            "isError": true,
        }),
    })
}

fn parse<T: for<'de> Deserialize<'de>>(args: Value) -> Result<T> {
    serde_json::from_value(args).map_err(|err| anyhow!("Invalid arguments: {err}"))
}

// --- arguments --------------------------------------------------------------

#[derive(Deserialize)]
#[serde(untagged)]
enum Pairs {
    Map(Map<String, Value>),
    List(Vec<KeyValue>),
}

impl Pairs {
    fn into_rows(self) -> Vec<KeyValue> {
        match self {
            Pairs::Map(map) => map
                .into_iter()
                .map(|(name, value)| KeyValue::new(name, text_of(value)))
                .collect(),
            Pairs::List(rows) => rows,
        }
    }
}

fn text_of(value: Value) -> String {
    match value {
        Value::String(text) => text,
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum KindArg {
    Http,
    #[serde(alias = "GraphQL", alias = "graphQL")]
    Graphql,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum AuthArg {
    None,
    Bearer {
        token: String,
    },
    Basic {
        username: String,
        #[serde(default)]
        password: String,
    },
}

#[derive(Deserialize)]
struct GraphQlArg {
    query: Option<String>,
    variables: Option<Value>,
    operation_name: Option<String>,
}

#[derive(Default, Deserialize)]
struct Fields {
    name: Option<String>,
    kind: Option<KindArg>,
    method: Option<String>,
    url: Option<String>,
    params: Option<Pairs>,
    headers: Option<Pairs>,
    body: Option<Value>,
    auth: Option<AuthArg>,
    graphql: Option<GraphQlArg>,
}

const BODY_KINDS: [(&str, BodyKind); 7] = [
    ("none", BodyKind::None),
    ("json", BodyKind::Json),
    ("text", BodyKind::Text),
    ("xml", BodyKind::Xml),
    ("form", BodyKind::FormUrlEncoded),
    ("form_url_encoded", BodyKind::FormUrlEncoded),
    ("multipart", BodyKind::Multipart),
];

fn body_kind_name(kind: BodyKind) -> &'static str {
    BODY_KINDS
        .iter()
        .find(|(_, k)| *k == kind)
        .map_or("none", |(name, _)| name)
}

fn body_from_value(value: Value) -> Result<Body> {
    // `{kind, text, form}` only when it cannot be a JSON payload that happens
    // to have a `kind` key.
    if let Value::Object(map) = &value
        && let Some(kind) = map.get("kind").and_then(Value::as_str)
        && let Some((_, kind)) = BODY_KINDS.iter().find(|(name, _)| *name == kind)
        && map
            .keys()
            .all(|k| matches!(k.as_str(), "kind" | "text" | "form"))
    {
        let text = map.get("text").cloned().map(text_of).unwrap_or_default();
        let form = match map.get("form").cloned() {
            Some(form) => serde_json::from_value::<Pairs>(form)
                .map_err(|err| anyhow!("Invalid body form: {err}"))?
                .into_rows(),
            None => Vec::new(),
        };
        return Ok(Body {
            kind: *kind,
            text,
            form,
        });
    }
    Ok(match value {
        Value::Null => Body::default(),
        Value::String(text) => {
            let is_json =
                serde_json::from_str::<Value>(&text).is_ok_and(|v| v.is_object() || v.is_array());
            Body {
                kind: if is_json {
                    BodyKind::Json
                } else {
                    BodyKind::Text
                },
                text,
                form: Vec::new(),
            }
        }
        other => Body {
            kind: BodyKind::Json,
            text: serde_json::to_string_pretty(&other)?,
            form: Vec::new(),
        },
    })
}

/// Apply the given fields on top of `request`.
fn apply_fields(request: &mut Request, fields: Fields) -> Result<()> {
    let explicit_kind = fields.kind;
    if let Some(kind) = fields.kind {
        request.kind = match kind {
            KindArg::Http => RequestKind::Http,
            KindArg::Graphql => RequestKind::GraphQl,
        };
    }
    if let Some(graphql) = fields.graphql {
        if explicit_kind.is_none() {
            request.kind = RequestKind::GraphQl;
        }
        if let Some(query) = graphql.query {
            request.graphql.query = query;
        }
        if let Some(variables) = graphql.variables {
            request.graphql.variables = match variables {
                Value::String(text) => text,
                Value::Null => String::new(),
                other => serde_json::to_string_pretty(&other)?,
            };
        }
        if let Some(operation) = graphql.operation_name {
            request.graphql.operation_name = operation;
        }
    }
    if let Some(name) = fields.name {
        request.name = name;
    }
    if let Some(method) = fields.method {
        let method = method.trim().to_uppercase();
        if method.is_empty() {
            bail!("The method is empty");
        }
        request.method = method;
    }
    if let Some(url) = fields.url {
        request.params = merge_params_from_url(&url, &request.params);
        request.url = url;
    }
    if let Some(params) = fields.params {
        request.params = params.into_rows();
        request.url = url_with_params(&request.url, &request.params);
    }
    if let Some(headers) = fields.headers {
        request.headers = headers.into_rows();
    }
    if let Some(body) = fields.body {
        request.body = body_from_value(body)?;
    }
    if let Some(auth) = fields.auth {
        request.auth = match auth {
            AuthArg::None => Auth::default(),
            AuthArg::Bearer { token } => Auth {
                kind: AuthKind::Bearer,
                token,
                ..Auth::default()
            },
            AuthArg::Basic { username, password } => Auth {
                kind: AuthKind::Basic,
                username,
                password,
                ..Auth::default()
            },
        };
    }
    Ok(())
}

/// A new request from an optional curl command plus fields.
fn build_request(curl_command: Option<&str>, fields: Fields) -> Result<(Request, bool)> {
    let wants_graphql = matches!(fields.kind, Some(KindArg::Graphql)) || fields.graphql.is_some();
    let (mut request, insecure) = match curl_command {
        Some(command) => {
            let (request, options) = curl::parse_curl(command)?;
            (request, options.insecure)
        }
        None if wants_graphql => (Request::new_graphql(), false),
        None => (Request::new_http(), false),
    };
    let named = fields.name.is_some() || curl_command.is_some();
    let sets_method = fields.method.is_some();
    let sets_body = fields.body.is_some();
    apply_fields(&mut request, fields)?;
    if sets_body && !sets_method && curl_command.is_none() && request.method == "GET" {
        request.method = "POST".into();
    }
    if !named && !request.url.trim().is_empty() {
        request.name = request.suggested_name();
    }
    Ok((request, insecure))
}

// --- output -----------------------------------------------------------------

fn kind_name(kind: RequestKind) -> &'static str {
    match kind {
        RequestKind::Http => "http",
        RequestKind::GraphQl => "graphql",
    }
}

fn rows_json(rows: &[KeyValue]) -> Value {
    rows.iter()
        .map(|row| {
            let mut out = json!({ "name": row.name, "value": row.value });
            if !row.enabled {
                out["enabled"] = json!(false);
            }
            out
        })
        .collect()
}

/// A request in the shape the tools accept, without empty parts.
fn request_json(request: &Request) -> Value {
    let mut out = json!({
        "id": request.id,
        "name": request.name,
        "kind": kind_name(request.kind),
        "method": request.method,
        "url": request.url,
    });
    if !request.params.is_empty() {
        out["params"] = rows_json(&request.params);
    }
    if !request.headers.is_empty() {
        out["headers"] = rows_json(&request.headers);
    }
    if request.kind == RequestKind::Http && request.body.kind != BodyKind::None {
        let mut body = json!({ "kind": body_kind_name(request.body.kind) });
        if request.body.kind.uses_text() {
            body["text"] = json!(request.body.text);
        } else {
            body["form"] = rows_json(&request.body.form);
        }
        out["body"] = body;
    }
    match request.auth.kind {
        AuthKind::None => {}
        AuthKind::Bearer => {
            out["auth"] = json!({ "type": "bearer", "token": request.auth.token });
        }
        AuthKind::Basic => {
            out["auth"] = json!({
                "type": "basic",
                "username": request.auth.username,
                "password": request.auth.password,
            });
        }
    }
    if request.kind == RequestKind::GraphQl {
        let variables = serde_json::from_str::<Value>(&request.graphql.variables)
            .unwrap_or_else(|_| json!(request.graphql.variables));
        out["graphql"] = json!({
            "query": request.graphql.query,
            "variables": variables,
            "operation_name": request.graphql.operation_name,
        });
    }
    out
}

fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default()
}

fn where_saved(backend: Backend) -> &'static str {
    match backend {
        Backend::App => "Saved; it shows in the open Intesomnia window.",
        Backend::File => "Saved to the workspace (Intesomnia is not open).",
    }
}

fn truncate(text: &str, max_chars: usize, hint: &str) -> String {
    match text.char_indices().nth(max_chars) {
        None => text.to_string(),
        Some((cut, _)) => format!(
            "{}\n\n[Truncated after {max_chars} of {} characters; {hint}.]",
            &text[..cut],
            text.chars().count()
        ),
    }
}

// --- tools ------------------------------------------------------------------

fn snapshot() -> Result<Workspace> {
    ops::call(Op::Snapshot).map(|(workspace, _)| workspace)
}

/// The request with this id, or this exact name (case-insensitive).
fn find<'a>(workspace: &'a Workspace, reference: &str) -> Result<&'a Request> {
    let reference = reference.trim();
    if let Ok(id) = Uuid::parse_str(reference)
        && let Some(request) = workspace.request(id)
    {
        return Ok(request);
    }
    let matches: Vec<&Request> = workspace
        .requests
        .iter()
        .filter(|r| r.name.trim().eq_ignore_ascii_case(reference))
        .collect();
    match matches.as_slice() {
        [request] => Ok(request),
        [] => {
            bail!("No request with the id or name “{reference}”. Call list_requests to see them.")
        }
        several => bail!(
            "{} requests are named “{reference}”; pass one of their ids: {}",
            several.len(),
            several
                .iter()
                .map(|r| r.id.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

#[derive(Deserialize)]
struct ListArgs {
    filter: Option<String>,
}

fn list_requests(args: ListArgs) -> Result<String> {
    let workspace = snapshot()?;
    let filter = args.filter.unwrap_or_default().to_lowercase();
    let requests: Vec<Value> = workspace
        .requests
        .iter()
        .filter(|r| {
            filter.is_empty()
                || r.name.to_lowercase().contains(&filter)
                || r.url.to_lowercase().contains(&filter)
        })
        .map(|r| {
            json!({
                "id": r.id,
                "name": r.name,
                "kind": kind_name(r.kind),
                "method": r.method,
                "url": r.url,
            })
        })
        .collect();
    if requests.is_empty() {
        return Ok(if filter.is_empty() {
            "The workspace has no requests yet.".into()
        } else {
            format!("No requests match “{filter}”.")
        });
    }
    Ok(pretty(&Value::Array(requests)))
}

#[derive(Deserialize)]
struct RequestArg {
    request: String,
}

fn get_request(args: RequestArg) -> Result<String> {
    let workspace = snapshot()?;
    Ok(pretty(&request_json(find(&workspace, &args.request)?)))
}

#[derive(Deserialize)]
struct CreateArgs {
    curl: Option<String>,
    #[serde(flatten)]
    fields: Fields,
}

fn create_request(args: CreateArgs) -> Result<String> {
    let (request, _) = build_request(args.curl.as_deref(), args.fields)?;
    let json = request_json(&request);
    let (_, backend) = ops::call(Op::PutRequest {
        request: Box::new(request),
    })?;
    Ok(format!("{}\n\n{}", pretty(&json), where_saved(backend)))
}

#[derive(Deserialize)]
struct UpdateArgs {
    request: String,
    #[serde(flatten)]
    fields: Fields,
}

fn update_request(args: UpdateArgs) -> Result<String> {
    let mut request = find(&snapshot()?, &args.request)?.clone();
    apply_fields(&mut request, args.fields)?;
    let json = request_json(&request);
    let (_, backend) = ops::call(Op::PutRequest {
        request: Box::new(request),
    })?;
    Ok(format!("{}\n\n{}", pretty(&json), where_saved(backend)))
}

fn delete_request(args: RequestArg) -> Result<String> {
    let workspace = snapshot()?;
    let request = find(&workspace, &args.request)?;
    let name = request.name.clone();
    ops::call(Op::DeleteRequest { id: request.id })?;
    Ok(format!("Deleted “{name}”."))
}

#[derive(Deserialize)]
struct SendArgs {
    request: Option<String>,
    curl: Option<String>,
    #[serde(default)]
    save: bool,
    include_headers: Option<bool>,
    max_body_chars: Option<usize>,
    timeout_seconds: Option<f64>,
    #[serde(flatten)]
    fields: Fields,
}

fn send_request(args: SendArgs) -> Result<String> {
    let workspace = snapshot()?;
    let (request, insecure) = match (&args.request, &args.curl) {
        (Some(_), Some(_)) => bail!("Pass either `request` or `curl`, not both"),
        (Some(reference), None) => {
            let mut request = find(&workspace, reference)?.clone();
            apply_fields(&mut request, args.fields)?;
            (request, false)
        }
        (None, curl_command) => {
            if curl_command.is_none() && args.fields.url.is_none() {
                bail!("Pass `request` (a saved request), `curl`, or `url`");
            }
            build_request(curl_command.as_deref(), args.fields)?
        }
    };
    let mut prepared = http::prepare(&request, &workspace.environment)?;
    prepared.insecure = insecure;

    let mut notes = Vec::new();
    if args.save {
        let name = request.name.clone();
        let id = request.id;
        let (_, backend) = ops::call(Op::PutRequest {
            request: Box::new(request),
        })?;
        notes.push(format!(
            "Saved as “{name}” ({id}). {}",
            where_saved(backend)
        ));
    }

    let timeout = args
        .timeout_seconds
        .filter(|s| s.is_finite() && *s > 0.0)
        .unwrap_or(DEFAULT_TIMEOUT_SECONDS);
    let response = http::send_blocking(prepared, Duration::from_secs_f64(timeout))?;
    let mut text = format_response(
        &response,
        args.include_headers.unwrap_or(true),
        args.max_body_chars.unwrap_or(DEFAULT_BODY_CHARS),
    );
    for note in notes {
        text.push_str("\n\n");
        text.push_str(&note);
    }
    Ok(text)
}

fn format_response(
    response: &HttpResponse,
    include_headers: bool,
    max_body_chars: usize,
) -> String {
    let mut out = format!(
        "{} {} · {} · {}\n{} {}\n",
        response.status,
        response.reason,
        format_duration(response.elapsed),
        format_size(response.body.len()),
        response.version,
        response.url,
    );
    if include_headers {
        out.push('\n');
        for (name, value) in &response.headers {
            out.push_str(&format!("{name}: {value}\n"));
        }
    }
    let (body, _) = response.display_body();
    out.push('\n');
    if body.is_empty() {
        out.push_str("(empty body)");
    } else {
        out.push_str(&truncate(
            &body,
            max_body_chars,
            "pass a larger max_body_chars to see more",
        ));
    }
    out
}

fn export_curl(args: RequestArg) -> Result<String> {
    let workspace = snapshot()?;
    let request = find(&workspace, &args.request)?;
    let prepared = http::prepare(request, &workspace.environment)?;
    Ok(curl::to_curl(&prepared))
}

fn get_environment() -> Result<String> {
    let workspace = snapshot()?;
    if workspace.environment.is_empty() {
        return Ok("No environment variables are set.".into());
    }
    Ok(pretty(&rows_json(&workspace.environment)))
}

#[derive(Deserialize)]
struct SetEnvironmentArgs {
    variables: Map<String, Value>,
}

fn set_environment(args: SetEnvironmentArgs) -> Result<String> {
    let mut environment = snapshot()?.environment;
    for (name, value) in args.variables {
        let name = name.trim().to_string();
        if name.is_empty() {
            bail!("A variable name is empty");
        }
        match value {
            Value::Null => environment.retain(|v| v.name.trim() != name),
            value => {
                let value = text_of(value);
                // Interpolation uses the last enabled row with the name.
                match environment.iter_mut().rev().find(|v| v.name.trim() == name) {
                    Some(row) => {
                        row.value = value;
                        row.enabled = true;
                    }
                    None => environment.push(KeyValue::new(name, value)),
                }
            }
        }
    }
    let (workspace, backend) = ops::call(Op::SetEnvironment { environment })?;
    Ok(format!(
        "{}\n\n{}",
        pretty(&rows_json(&workspace.environment)),
        where_saved(backend)
    ))
}

#[derive(Deserialize)]
struct SchemaArgs {
    request: Option<String>,
    url: Option<String>,
    headers: Option<Pairs>,
    search: Option<String>,
    max_chars: Option<usize>,
}

fn graphql_schema(args: SchemaArgs) -> Result<String> {
    let workspace = snapshot()?;
    let mut request = match (&args.request, &args.url) {
        (Some(reference), _) => find(&workspace, reference)?.clone(),
        (None, Some(url)) => {
            let mut request = Request::new_graphql();
            request.url = url.clone();
            request
        }
        (None, None) => bail!("Pass `request` (a saved GraphQL request) or `url`"),
    };
    if let Some(headers) = args.headers {
        request.headers.extend(headers.into_rows());
    }
    let prepared = http::prepare(&introspection_request(&request), &workspace.environment)?;
    let response = http::send_blocking(prepared, Duration::from_secs(30))?;
    let json: Value = serde_json::from_slice(&response.body).map_err(|err| {
        anyhow!(
            "Introspection returned HTTP {} with a body that is not JSON: {err}",
            response.status
        )
    })?;
    let schema = Schema::from_introspection(&json)?;

    if let Some(search) = args.search.filter(|s| !s.trim().is_empty()) {
        let hits = schema.search(&search);
        if hits.is_empty() {
            return Ok(format!("Nothing in the schema matches “{search}”."));
        }
        return Ok(hits
            .iter()
            .map(|hit| match &hit.field {
                Some(field) => format!("{}.{field}", hit.type_name),
                None => hit.type_name.clone(),
            })
            .collect::<Vec<_>>()
            .join("\n"));
    }
    Ok(truncate(
        &schema.to_sdl(),
        args.max_chars.unwrap_or(DEFAULT_SCHEMA_CHARS),
        "pass `search` to find specific types, or a larger max_chars",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(value: Value) -> Fields {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn builds_requests_from_fields() {
        let (request, _) = build_request(
            None,
            fields(json!({
                "url": "https://api.test/items?page=2",
                "headers": { "Accept": "application/json" },
                "body": { "name": "x" },
                "auth": { "type": "bearer", "token": "{{token}}" }
            })),
        )
        .unwrap();
        assert_eq!(request.method, "POST");
        assert_eq!(request.name, "api.test /items");
        assert_eq!(request.params, vec![KeyValue::new("page", "2")]);
        assert_eq!(request.header("Accept"), Some("application/json"));
        assert_eq!(request.body.kind, BodyKind::Json);
        assert_eq!(request.auth.kind, AuthKind::Bearer);

        // A JSON payload with a `kind` key is still a payload.
        let body = body_from_value(json!({ "kind": "Pod", "spec": {} })).unwrap();
        assert_eq!(body.kind, BodyKind::Json);
        let body = body_from_value(json!({ "kind": "form", "form": { "a": "b" } })).unwrap();
        assert_eq!(body.kind, BodyKind::FormUrlEncoded);
        assert_eq!(body.form, vec![KeyValue::new("a", "b")]);
    }

    #[test]
    fn graphql_fields_make_a_graphql_request() {
        let (request, _) = build_request(
            None,
            fields(json!({
                "url": "https://api.test/graphql",
                "graphql": { "query": "{ me { id } }", "variables": { "a": 1 } }
            })),
        )
        .unwrap();
        assert_eq!(request.kind, RequestKind::GraphQl);
        assert_eq!(request.method, "POST");
        let out = request_json(&request);
        assert_eq!(out["graphql"]["variables"]["a"], 1);
        assert_eq!(out["kind"], "graphql");
    }

    #[test]
    fn params_rewrite_the_url() {
        let mut request = Request::new_http();
        request.url = "https://api.test/items?old=1".into();
        apply_fields(&mut request, fields(json!({ "params": { "q": "a b" } }))).unwrap();
        assert_eq!(request.url, "https://api.test/items?q=a%20b");
    }

    #[test]
    fn finds_requests_by_id_or_name() {
        let workspace = Workspace::sample();
        let first = &workspace.requests[0];
        assert_eq!(
            find(&workspace, &first.id.to_string()).unwrap().id,
            first.id
        );
        assert_eq!(find(&workspace, "example get").unwrap().id, first.id);
        assert!(find(&workspace, "missing").is_err());
    }

    #[test]
    fn answers_initialize_and_lists_tools() {
        let result = initialize(&json!({ "protocolVersion": "2025-06-18" }));
        assert_eq!(result["protocolVersion"], "2025-06-18");
        let result = initialize(&json!({ "protocolVersion": "1999-01-01" }));
        assert_eq!(result["protocolVersion"], PROTOCOL_VERSIONS[0]);
        let tools = tools();
        assert_eq!(tools.as_array().unwrap().len(), 10);
        assert!(call_tool(&json!({ "name": "nope" })).is_err());
    }

    #[test]
    fn setup_prompt_quotes_the_path() {
        let prompt = setup_prompt(std::path::Path::new("/Apps/It's here/intesomnia"));
        assert!(prompt.contains(
            r"claude mcp add --scope user intesomnia -- '/Apps/It'\''s here/intesomnia' mcp"
        ));
        assert!(prompt.contains(r#""command":"/Apps/It's here/intesomnia""#));
    }

    #[test]
    fn truncates_on_a_character_boundary() {
        assert_eq!(truncate("héllo", 10, "x"), "héllo");
        assert!(truncate("héllo", 2, "x").starts_with("hé\n\n[Truncated after 2 of 5"));
    }
}
