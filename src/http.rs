//! Turning a saved request into bytes on the wire, and running it.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail};
use base64::Engine as _;

use crate::model::{AuthKind, BodyKind, KeyValue, Request, RequestKind};
use crate::params::{form_encode, interpolate};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreparedBody {
    None,
    Bytes(Vec<u8>),
    /// Multipart fields; a value starting with `@` names a file.
    Multipart(Vec<KeyValue>),
}

/// A request with variables resolved and defaults applied: exactly what is
/// sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: PreparedBody,
    pub insecure: bool,
    pub follow_redirects: bool,
}

fn has_header(headers: &[(String, String)], name: &str) -> bool {
    headers.iter().any(|(n, _)| n.eq_ignore_ascii_case(name))
}

/// Resolve `{{ variables }}`, auth and body encoding for `request`.
pub fn prepare(request: &Request, env: &[KeyValue]) -> Result<PreparedRequest> {
    let vars = |text: &str| interpolate(text, env);

    let mut url = vars(request.url.trim());
    if url.is_empty() {
        bail!("Enter a URL to send the request to");
    }
    if !url.contains("://") {
        url = format!("http://{url}");
    }
    let parsed = url::Url::parse(&url).with_context(|| format!("Invalid URL: {url}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        bail!(
            "Only http and https URLs are supported (got {})",
            parsed.scheme()
        );
    }

    let mut headers: Vec<(String, String)> = request
        .headers
        .iter()
        .filter(|h| h.enabled && !h.name.trim().is_empty())
        .map(|h| (vars(h.name.trim()), vars(&h.value)))
        .collect();

    match request.auth.kind {
        AuthKind::None => {}
        AuthKind::Bearer => {
            if !has_header(&headers, "authorization") {
                headers.push((
                    "Authorization".into(),
                    format!("Bearer {}", vars(request.auth.token.trim())),
                ));
            }
        }
        AuthKind::Basic => {
            if !has_header(&headers, "authorization") {
                let credentials = format!(
                    "{}:{}",
                    vars(&request.auth.username),
                    vars(&request.auth.password)
                );
                let encoded = base64::engine::general_purpose::STANDARD.encode(credentials);
                headers.push(("Authorization".into(), format!("Basic {encoded}")));
            }
        }
    }

    let method = request.method.trim().to_uppercase();
    let (body, default_content_type) = match request.kind {
        RequestKind::GraphQl => {
            let payload = graphql_payload(request, env)?;
            if method == "GET" {
                let mut url_with_query = parsed.clone();
                {
                    let mut pairs = url_with_query.query_pairs_mut();
                    for (key, value) in payload.as_object().into_iter().flatten() {
                        let value = match value {
                            serde_json::Value::String(s) => s.clone(),
                            other => other.to_string(),
                        };
                        pairs.append_pair(key, &value);
                    }
                }
                url = url_with_query.to_string();
                (PreparedBody::None, None)
            } else {
                (
                    PreparedBody::Bytes(serde_json::to_vec(&payload)?),
                    Some("application/json"),
                )
            }
        }
        RequestKind::Http => match request.body.kind {
            BodyKind::None => (PreparedBody::None, None),
            kind @ (BodyKind::Json | BodyKind::Text | BodyKind::Xml) => (
                PreparedBody::Bytes(vars(&request.body.text).into_bytes()),
                kind.default_content_type(),
            ),
            BodyKind::FormUrlEncoded => {
                let encoded = request
                    .body
                    .form
                    .iter()
                    .filter(|f| f.enabled && !f.name.is_empty())
                    .map(|f| {
                        format!(
                            "{}={}",
                            form_encode(&vars(&f.name)),
                            form_encode(&vars(&f.value))
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("&");
                (
                    PreparedBody::Bytes(encoded.into_bytes()),
                    BodyKind::FormUrlEncoded.default_content_type(),
                )
            }
            BodyKind::Multipart => (
                PreparedBody::Multipart(
                    request
                        .body
                        .form
                        .iter()
                        .filter(|f| f.enabled && !f.name.is_empty())
                        .map(|f| KeyValue::new(vars(&f.name), vars(&f.value)))
                        .collect(),
                ),
                None,
            ),
        },
    };
    if let Some(content_type) = default_content_type
        && !has_header(&headers, "content-type")
    {
        headers.push(("Content-Type".into(), content_type.into()));
    }

    Ok(PreparedRequest {
        method,
        url,
        headers,
        body,
        insecure: false,
        follow_redirects: true,
    })
}

fn graphql_payload(request: &Request, env: &[KeyValue]) -> Result<serde_json::Value> {
    let query = interpolate(&request.graphql.query, env);
    let variables_text = interpolate(request.graphql.variables.trim(), env);
    let variables: serde_json::Value = if variables_text.is_empty() {
        serde_json::Value::Object(Default::default())
    } else {
        serde_json::from_str(&variables_text)
            .map_err(|err| anyhow!("Variables are not valid JSON: {err}"))?
    };
    let mut payload = serde_json::Map::new();
    payload.insert("query".into(), query.into());
    payload.insert("variables".into(), variables);
    let operation = request.graphql.operation_name.trim();
    if !operation.is_empty() {
        payload.insert("operationName".into(), operation.into());
    }
    Ok(serde_json::Value::Object(payload))
}

#[derive(Clone, Debug)]
pub struct HttpResponse {
    pub status: u16,
    pub reason: String,
    pub version: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub elapsed: Duration,
}

impl HttpResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn content_type(&self) -> &str {
        self.header("content-type").unwrap_or("")
    }

    pub fn is_json(&self) -> bool {
        let content_type = self.content_type().to_ascii_lowercase();
        content_type.contains("json")
            || (content_type.is_empty()
                && serde_json::from_slice::<serde_json::Value>(&self.body).is_ok())
    }

    /// The body as text for display, pretty-printed when it is JSON.
    pub fn display_body(&self) -> (String, &'static str) {
        if self.is_json()
            && let Ok(value) = serde_json::from_slice::<serde_json::Value>(&self.body)
            && let Ok(pretty) = serde_json::to_string_pretty(&value)
        {
            return (pretty, "json");
        }
        match std::str::from_utf8(&self.body) {
            Ok(text) => (text.to_string(), "text"),
            Err(_) => (
                format!(
                    "Binary content ({} bytes, {}) is not shown.",
                    self.body.len(),
                    if self.content_type().is_empty() {
                        "unknown type"
                    } else {
                        self.content_type()
                    }
                ),
                "text",
            ),
        }
    }
}

pub fn format_size(bytes: usize) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{:.1} KB", bytes as f64 / 1024.0),
        _ => format!("{:.2} MB", bytes as f64 / 1_048_576.0),
    }
}

pub fn format_duration(duration: Duration) -> String {
    let ms = duration.as_secs_f64() * 1000.0;
    if ms < 1000.0 {
        format!("{ms:.0} ms")
    } else {
        format!("{:.2} s", ms / 1000.0)
    }
}

fn runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("intesomnia-http")
            .build()
            .expect("tokio runtime")
    })
}

fn client(insecure: bool, follow_redirects: bool) -> Result<reqwest::Client> {
    static CLIENTS: OnceLock<Mutex<HashMap<(bool, bool), reqwest::Client>>> = OnceLock::new();
    let clients = CLIENTS.get_or_init(Default::default);
    let mut clients = clients
        .lock()
        .map_err(|_| anyhow!("client cache poisoned"))?;
    if let Some(client) = clients.get(&(insecure, follow_redirects)) {
        return Ok(client.clone());
    }
    let client = reqwest::Client::builder()
        .user_agent(concat!("intesomnia/", env!("CARGO_PKG_VERSION")))
        .danger_accept_invalid_certs(insecure)
        .redirect(if follow_redirects {
            reqwest::redirect::Policy::limited(10)
        } else {
            reqwest::redirect::Policy::none()
        })
        .connect_timeout(Duration::from_secs(15))
        .build()?;
    clients.insert((insecure, follow_redirects), client.clone());
    Ok(client)
}

async fn execute(prepared: PreparedRequest) -> Result<HttpResponse> {
    let client = client(prepared.insecure, prepared.follow_redirects)?;
    let method = reqwest::Method::from_bytes(prepared.method.as_bytes())
        .map_err(|_| anyhow!("Invalid method: {}", prepared.method))?;
    let mut builder = client.request(method, &prepared.url);
    for (name, value) in &prepared.headers {
        builder = builder.header(name.as_str(), value.as_str());
    }
    builder = match prepared.body {
        PreparedBody::None => builder,
        PreparedBody::Bytes(bytes) => builder.body(bytes),
        PreparedBody::Multipart(fields) => {
            let mut form = reqwest::multipart::Form::new();
            for field in fields {
                form = match field.value.strip_prefix('@') {
                    Some(path) => {
                        let path = path.split(';').next().unwrap_or(path);
                        let bytes = std::fs::read(path).with_context(|| {
                            format!("Cannot read file for field {}: {path}", field.name)
                        })?;
                        let file_name = std::path::Path::new(path)
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        form.part(
                            field.name,
                            reqwest::multipart::Part::bytes(bytes).file_name(file_name),
                        )
                    }
                    None => form.text(field.name, field.value),
                };
            }
            builder.multipart(form)
        }
    };

    let started = Instant::now();
    let response = builder.send().await.map_err(describe_error)?;
    let status = response.status();
    let version = format!("{:?}", response.version());
    let url = response.url().to_string();
    let headers = response
        .headers()
        .iter()
        .map(|(name, value)| {
            (
                name.to_string(),
                String::from_utf8_lossy(value.as_bytes()).into_owned(),
            )
        })
        .collect();
    let body = response.bytes().await.map_err(describe_error)?.to_vec();
    Ok(HttpResponse {
        status: status.as_u16(),
        reason: status.canonical_reason().unwrap_or("").to_string(),
        version,
        url,
        headers,
        body,
        elapsed: started.elapsed(),
    })
}

fn describe_error(err: reqwest::Error) -> anyhow::Error {
    use std::error::Error as _;
    let mut message = err.to_string();
    let mut source = err.source();
    while let Some(inner) = source {
        message.push_str(": ");
        message.push_str(&inner.to_string());
        source = inner.source();
    }
    anyhow!(message)
}

/// Send `prepared` on the shared HTTP runtime. Abort the handle to cancel.
pub fn send(prepared: PreparedRequest) -> tokio::task::JoinHandle<Result<HttpResponse>> {
    runtime().spawn(execute(prepared))
}

/// Run `future` on the shared HTTP runtime and wait for it, for callers
/// outside the UI thread.
pub fn block_on<F: std::future::Future>(future: F) -> F::Output {
    runtime().block_on(future)
}

/// Send `prepared` and wait for the response, for callers outside the UI.
pub fn send_blocking(prepared: PreparedRequest, timeout: Duration) -> Result<HttpResponse> {
    block_on(async move {
        tokio::time::timeout(timeout, execute(prepared))
            .await
            .map_err(|_| anyhow!("No response within {}", format_duration(timeout)))?
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Auth, Body};

    #[test]
    fn prepares_interpolated_json_request() {
        let mut request = Request::new_http();
        request.method = "post".into();
        request.url = "{{host}}/items".into();
        request.headers = vec![KeyValue::new("X-Id", "{{id}}")];
        request.body = Body {
            kind: BodyKind::Json,
            text: "{\"id\": \"{{id}}\"}".into(),
            form: vec![],
        };
        request.auth = Auth {
            kind: AuthKind::Bearer,
            token: "{{token}}".into(),
            ..Auth::default()
        };
        let env = vec![
            KeyValue::new("host", "api.test"),
            KeyValue::new("id", "42"),
            KeyValue::new("token", "t0k"),
        ];
        let prepared = prepare(&request, &env).unwrap();
        assert_eq!(prepared.method, "POST");
        assert_eq!(prepared.url, "http://api.test/items");
        assert!(prepared.headers.contains(&("X-Id".into(), "42".into())));
        assert!(
            prepared
                .headers
                .contains(&("Authorization".into(), "Bearer t0k".into()))
        );
        assert!(
            prepared
                .headers
                .contains(&("Content-Type".into(), "application/json".into()))
        );
        assert_eq!(
            prepared.body,
            PreparedBody::Bytes(b"{\"id\": \"42\"}".to_vec())
        );
    }

    #[test]
    fn prepares_graphql_payload() {
        let mut request = Request::new_graphql();
        request.url = "https://api.test/graphql".into();
        request.graphql.query = "{ me { id } }".into();
        request.graphql.variables = "{\"a\": 1}".into();
        request.graphql.operation_name = "Me".into();
        let prepared = prepare(&request, &[]).unwrap();
        let PreparedBody::Bytes(bytes) = prepared.body else {
            panic!()
        };
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["query"], "{ me { id } }");
        assert_eq!(value["variables"]["a"], 1);
        assert_eq!(value["operationName"], "Me");

        request.graphql.variables = "{ nope".into();
        assert!(prepare(&request, &[]).is_err());
    }

    #[test]
    fn basic_auth_and_form_body() {
        let mut request = Request::new_http();
        request.url = "https://x.test".into();
        request.auth = Auth {
            kind: AuthKind::Basic,
            username: "user".into(),
            password: "pass".into(),
            ..Auth::default()
        };
        request.body = Body {
            kind: BodyKind::FormUrlEncoded,
            text: String::new(),
            form: vec![KeyValue::new("a b", "c&d")],
        };
        let prepared = prepare(&request, &[]).unwrap();
        assert!(
            prepared
                .headers
                .contains(&("Authorization".into(), "Basic dXNlcjpwYXNz".into()))
        );
        assert_eq!(prepared.body, PreparedBody::Bytes(b"a+b=c%26d".to_vec()));
    }

    #[test]
    fn rejects_empty_and_non_http_urls() {
        let mut request = Request::new_http();
        assert!(prepare(&request, &[]).is_err());
        request.url = "ftp://x.test".into();
        assert!(prepare(&request, &[]).is_err());
    }
}
