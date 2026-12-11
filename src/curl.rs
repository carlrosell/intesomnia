//! Import requests from `curl` commands (as copied from browser dev tools)
//! and export requests back to `curl`.
//!
//! Supported input styles:
//! - POSIX shells: Chrome/Edge/Firefox/Safari "Copy as cURL (bash)", with
//!   single quotes, double quotes, `$'…'` ANSI-C strings and `\` line
//!   continuations.
//! - Windows `cmd`: Chrome "Copy as cURL (cmd)", with `^` escapes and `^`
//!   line continuations.

use anyhow::{Result, anyhow, bail};

use crate::model::{
    Auth, AuthKind, Body, BodyKind, GraphQlPayload, KeyValue, Request, RequestKind,
};
use crate::params::{self, form_decode, form_encode};

/// True when pasted text should be treated as a curl command.
pub fn looks_like_curl(text: &str) -> bool {
    let text = text.trim_start();
    let Some(rest) = text
        .strip_prefix("curl.exe")
        .or_else(|| text.strip_prefix("curl"))
    else {
        return false;
    };
    rest.starts_with(|c: char| c.is_whitespace() || c == '^')
}

/// Options whose value is the next argument but that we do not interpret.
const LONG_WITH_VALUE: &[&str] = &[
    "output",
    "max-time",
    "connect-timeout",
    "proxy",
    "proxy-user",
    "proxy-header",
    "write-out",
    "upload-file",
    "cert",
    "cert-type",
    "key",
    "key-type",
    "pass",
    "cacert",
    "capath",
    "cookie-jar",
    "dump-header",
    "config",
    "range",
    "retry",
    "retry-delay",
    "retry-max-time",
    "resolve",
    "connect-to",
    "interface",
    "limit-rate",
    "max-redirs",
    "aws-sigv4",
    "ciphers",
    "keepalive-time",
    "local-port",
    "netrc-file",
    "unix-socket",
    "abstract-unix-socket",
    "dns-servers",
    "doh-url",
    "expect100-timeout",
    "happy-eyeballs-timeout-ms",
    "speed-limit",
    "speed-time",
    "time-cond",
    "continue-at",
    "trace",
    "trace-ascii",
    "stderr",
    "variable",
    "output-dir",
    "max-filesize",
    "tls-max",
    "tls13-ciphers",
    "pinnedpubkey",
    "noproxy",
    "preproxy",
    "socks4",
    "socks4a",
    "socks5",
    "socks5-hostname",
    "sasl-authzid",
    "login-options",
    "service-name",
    "hostpubmd5",
    "hostpubsha256",
    "ftp-port",
    "quote",
    "telnet-option",
    "mail-from",
    "mail-rcpt",
    "mail-auth",
    "request-target",
    "etag-compare",
    "etag-save",
    "parallel-max",
    "rate",
    "ip-tos",
    "vlan-priority",
];

fn short_to_long(c: char) -> Option<&'static str> {
    Some(match c {
        'X' => "request",
        'H' => "header",
        'd' => "data",
        'F' => "form",
        'u' => "user",
        'b' => "cookie",
        'A' => "user-agent",
        'e' => "referer",
        'G' => "get",
        'I' => "head",
        'k' => "insecure",
        'L' => "location",
        'o' => "output",
        'm' => "max-time",
        'x' => "proxy",
        'w' => "write-out",
        'T' => "upload-file",
        'E' => "cert",
        'c' => "cookie-jar",
        'D' => "dump-header",
        'K' => "config",
        'r' => "range",
        'U' => "proxy-user",
        'z' => "time-cond",
        'Y' => "speed-limit",
        'y' => "speed-time",
        'C' => "continue-at",
        'P' => "ftp-port",
        'Q' => "quote",
        't' => "telnet-option",
        _ => return None,
    })
}

fn takes_value(long: &str) -> bool {
    matches!(
        long,
        "request"
            | "header"
            | "data"
            | "data-ascii"
            | "data-binary"
            | "data-raw"
            | "data-urlencode"
            | "json"
            | "form"
            | "form-string"
            | "user"
            | "cookie"
            | "user-agent"
            | "referer"
            | "url"
            | "url-query"
            | "oauth2-bearer"
    ) || LONG_WITH_VALUE.contains(&long)
}

/// What a parsed curl command produced besides the request itself.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CurlOptions {
    pub insecure: bool,
    pub follow_redirects: bool,
}

#[derive(Default)]
struct Parsed {
    method: Option<String>,
    url: Option<String>,
    headers: Vec<KeyValue>,
    data: Vec<String>,
    json: bool,
    form: Vec<KeyValue>,
    url_queries: Vec<String>,
    user: Option<String>,
    bearer: Option<String>,
    get: bool,
    head: bool,
    options: CurlOptions,
}

/// Parse a curl command into a request.
pub fn parse_curl(input: &str) -> Result<(Request, CurlOptions)> {
    let tokens = tokenize(input)?;
    let mut iter = tokens.into_iter().peekable();
    match iter.next().as_deref() {
        Some("curl") | Some("curl.exe") => {}
        _ => bail!("Not a curl command: it must start with `curl`"),
    }

    let mut parsed = Parsed::default();
    while let Some(token) = iter.next() {
        if token == "--" {
            // Everything after `--` is a URL.
            for rest in iter.by_ref() {
                parsed.url.get_or_insert(rest);
            }
            break;
        }
        if let Some(long) = token.strip_prefix("--") {
            let (name, inline) = match long.split_once('=') {
                Some((name, value)) if takes_value(name) => {
                    (name.to_string(), Some(value.to_string()))
                }
                _ => (long.to_string(), None),
            };
            let value = if takes_value(&name) {
                match inline.or_else(|| iter.next()) {
                    Some(value) => Some(value),
                    None => bail!("Option --{name} needs a value"),
                }
            } else {
                None
            };
            apply_option(&mut parsed, &name, value);
        } else if token.len() > 1 && token.starts_with('-') {
            let chars: Vec<char> = token[1..].chars().collect();
            let mut i = 0;
            while i < chars.len() {
                let c = chars[i];
                let long = short_to_long(c);
                match long {
                    Some(long) if takes_value(long) => {
                        let rest: String = chars[i + 1..].iter().collect();
                        let value = if rest.is_empty() {
                            iter.next()
                                .ok_or_else(|| anyhow!("Option -{c} needs a value"))?
                        } else {
                            rest
                        };
                        apply_option(&mut parsed, long, Some(value));
                        break;
                    }
                    Some(long) => apply_option(&mut parsed, long, None),
                    None => {} // -s, -S, -v, -i, -f, -0 … do not affect the request.
                }
                i += 1;
            }
        } else if parsed.url.is_none() {
            parsed.url = Some(token);
        }
    }

    build_request(parsed)
}

fn apply_option(parsed: &mut Parsed, name: &str, value: Option<String>) {
    let value = value.unwrap_or_default();
    match name {
        "request" => parsed.method = Some(value.to_uppercase()),
        "header" => {
            if let Some(header) = parse_header(&value) {
                parsed.headers.push(header);
            }
        }
        "data" | "data-ascii" | "data-binary" | "data-raw" => parsed.data.push(value),
        "data-urlencode" => parsed.data.push(encode_data_urlencode(&value)),
        "json" => {
            parsed.json = true;
            parsed.data.push(value);
        }
        "form" | "form-string" => {
            let (name, value) = value.split_once('=').unwrap_or((&value, ""));
            parsed.form.push(KeyValue::new(name, value));
        }
        "user" => parsed.user = Some(value),
        "oauth2-bearer" => parsed.bearer = Some(value),
        "cookie" => {
            // Without `=` the value names a cookie file, which we cannot read.
            if value.contains('=') {
                parsed.headers.push(KeyValue::new("Cookie", value));
            }
        }
        "user-agent" => parsed.headers.push(KeyValue::new("User-Agent", value)),
        "referer" => parsed.headers.push(KeyValue::new("Referer", value)),
        "url" => {
            parsed.url.get_or_insert(value);
        }
        "url-query" => parsed.url_queries.push(encode_data_urlencode(&value)),
        "get" => parsed.get = true,
        "head" => parsed.head = true,
        "insecure" => parsed.options.insecure = true,
        "location" => parsed.options.follow_redirects = true,
        _ => {}
    }
}

fn parse_header(raw: &str) -> Option<KeyValue> {
    if let Some((name, value)) = raw.split_once(':') {
        let name = name.trim();
        let value = value.trim();
        // `Name:` removes a header in curl; HTTP/2 pseudo headers and
        // Content-Length are recomputed by the client.
        if name.is_empty() || value.is_empty() || name.eq_ignore_ascii_case("content-length") {
            return None;
        }
        Some(KeyValue::new(name, value))
    } else {
        raw.trim()
            .strip_suffix(';')
            .map(|name| KeyValue::new(name.trim(), ""))
    }
}

fn encode_data_urlencode(value: &str) -> String {
    if value.starts_with('@') || value.contains('@') && !value.contains('=') {
        return value.to_string();
    }
    match value.split_once('=') {
        Some(("", content)) => form_encode(content),
        Some((name, content)) => format!("{name}={}", form_encode(content)),
        None => form_encode(value),
    }
}

fn header_value<'a>(headers: &'a [KeyValue], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .rev()
        .find(|h| h.name.eq_ignore_ascii_case(name))
        .map(|h| h.value.as_str())
}

fn pretty_json(text: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    serde_json::to_string_pretty(&value).ok()
}

fn build_request(parsed: Parsed) -> Result<(Request, CurlOptions)> {
    let mut url = parsed
        .url
        .clone()
        .ok_or_else(|| anyhow!("The curl command has no URL"))?;
    if !url.contains("://") && !url.starts_with("{{") {
        url = format!("http://{url}");
    }

    let mut request = Request::new_http();
    let mut headers = parsed.headers;
    let joiner = if parsed.json { "" } else { "&" };
    let data = (!parsed.data.is_empty()).then(|| parsed.data.join(joiner));

    if parsed.json {
        if header_value(&headers, "content-type").is_none() {
            headers.push(KeyValue::new("Content-Type", "application/json"));
        }
        if header_value(&headers, "accept").is_none() {
            headers.push(KeyValue::new("Accept", "application/json"));
        }
    }

    let mut extra_query: Vec<String> = parsed.url_queries;
    request.method = if let Some(method) = parsed.method {
        method
    } else if parsed.head {
        "HEAD".into()
    } else if parsed.get {
        "GET".into()
    } else if data.is_some() || !parsed.form.is_empty() {
        "POST".into()
    } else {
        "GET".into()
    };

    if !parsed.form.is_empty() {
        // The boundary in a copied Content-Type would not match ours.
        headers.retain(|h| {
            !(h.name.eq_ignore_ascii_case("content-type")
                && h.value
                    .to_ascii_lowercase()
                    .starts_with("multipart/form-data"))
        });
        request.body = Body {
            kind: BodyKind::Multipart,
            text: String::new(),
            form: parsed.form,
        };
    } else if let Some(data) = data {
        if parsed.get {
            extra_query.push(data);
        } else {
            request.body = body_from_data(&data, &mut headers);
        }
    }

    if !extra_query.is_empty() {
        let separator = if url.contains('?') { '&' } else { '?' };
        let (base, fragment) = match url.split_once('#') {
            Some((base, fragment)) => (base.to_string(), Some(fragment.to_string())),
            None => (url.clone(), None),
        };
        url = format!("{base}{separator}{}", extra_query.join("&"));
        if let Some(fragment) = fragment {
            url.push('#');
            url.push_str(&fragment);
        }
    }

    if let Some(user) = parsed.user {
        let (username, password) = user.split_once(':').unwrap_or((&user, ""));
        request.auth = Auth {
            kind: AuthKind::Basic,
            token: String::new(),
            username: username.into(),
            password: password.into(),
        };
    } else if let Some(token) = parsed.bearer {
        request.auth = Auth {
            kind: AuthKind::Bearer,
            token,
            ..Auth::default()
        };
    }

    request.params = params::params_from_url(&url);
    request.url = url;
    request.headers = headers;
    detect_graphql(&mut request);
    request.name = match request.kind {
        RequestKind::GraphQl if !request.graphql.operation_name.is_empty() => {
            request.graphql.operation_name.clone()
        }
        _ => format!("{} {}", request.method, request.suggested_name()),
    };
    Ok((request, parsed.options))
}

fn body_from_data(data: &str, headers: &mut Vec<KeyValue>) -> Body {
    let content_type = header_value(headers, "content-type")
        .unwrap_or("")
        .to_ascii_lowercase();
    let text_body = |kind: BodyKind, text: String| Body {
        kind,
        text,
        form: Vec::new(),
    };

    if content_type.contains("json") {
        return text_body(
            BodyKind::Json,
            pretty_json(data).unwrap_or_else(|| data.to_string()),
        );
    }
    if content_type.contains("x-www-form-urlencoded") {
        return form_body(data);
    }
    if content_type.contains("xml") {
        return text_body(BodyKind::Xml, data.to_string());
    }
    if !content_type.is_empty() {
        return text_body(BodyKind::Text, data.to_string());
    }

    // No Content-Type: curl would send it as a form. Prefer JSON when the
    // data is JSON, since the header was most likely just omitted.
    let trimmed = data.trim_start();
    if (trimmed.starts_with('{') || trimmed.starts_with('['))
        && let Some(pretty) = pretty_json(data)
    {
        return text_body(BodyKind::Json, pretty);
    }
    if is_form_like(data) {
        return form_body(data);
    }
    headers.push(KeyValue::new(
        "Content-Type",
        "application/x-www-form-urlencoded",
    ));
    text_body(BodyKind::Text, data.to_string())
}

fn is_form_like(data: &str) -> bool {
    !data.is_empty()
        && data.split('&').all(|pair| {
            let name = pair.split('=').next().unwrap_or("");
            !name.is_empty() && !name.contains(char::is_whitespace)
        })
}

fn form_body(data: &str) -> Body {
    let form = data
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| match pair.split_once('=') {
            Some((name, value)) => KeyValue::new(form_decode(name), form_decode(value)),
            None => KeyValue::new(form_decode(pair), ""),
        })
        .collect();
    Body {
        kind: BodyKind::FormUrlEncoded,
        text: String::new(),
        form,
    }
}

/// Turn a JSON body shaped like `{ "query": …, "variables": … }` into a
/// GraphQL request.
fn detect_graphql(request: &mut Request) {
    if request.body.kind != BodyKind::Json {
        return;
    }
    let Ok(serde_json::Value::Object(object)) =
        serde_json::from_str::<serde_json::Value>(&request.body.text)
    else {
        return;
    };
    let Some(query) = object.get("query").and_then(|q| q.as_str()) else {
        return;
    };
    let allowed = ["query", "variables", "operationName", "extensions"];
    if object.keys().any(|key| !allowed.contains(&key.as_str())) {
        return;
    }
    let variables = match object.get("variables") {
        Some(serde_json::Value::Null) | None => "{}".to_string(),
        Some(value) => serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".into()),
    };
    request.kind = RequestKind::GraphQl;
    request.graphql = GraphQlPayload {
        query: query.to_string(),
        variables,
        operation_name: object
            .get("operationName")
            .and_then(|o| o.as_str())
            .unwrap_or_default()
            .to_string(),
    };
    request.body = Body::default();
}

// ---------------------------------------------------------------------------
// Tokenizers
// ---------------------------------------------------------------------------

fn is_cmd_style(input: &str) -> bool {
    let rest = input
        .trim_start()
        .trim_start_matches("curl.exe")
        .trim_start_matches("curl")
        .trim_start();
    rest.starts_with("^\"") || input.contains(" ^\n") || input.contains(" ^\r\n")
}

pub fn tokenize(input: &str) -> Result<Vec<String>> {
    if is_cmd_style(input) {
        Ok(tokenize_cmd(input))
    } else {
        tokenize_posix(input)
    }
}

fn tokenize_posix(input: &str) -> Result<Vec<String>> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut chars = input.chars().peekable();

    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => {
                if in_token {
                    tokens.push(std::mem::take(&mut current));
                    in_token = false;
                }
            }
            '\\' => match chars.next() {
                Some('\n') => {}
                Some('\r') => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                }
                Some(next) => {
                    current.push(next);
                    in_token = true;
                }
                None => {}
            },
            '\'' => {
                in_token = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(ch) => current.push(ch),
                        None => bail!("Unterminated single quote"),
                    }
                }
            }
            '"' => {
                in_token = true;
                read_double_quoted(&mut chars, &mut current)?;
            }
            '$' if chars.peek() == Some(&'\'') => {
                chars.next();
                in_token = true;
                read_ansi_c(&mut chars, &mut current)?;
            }
            '$' if chars.peek() == Some(&'"') => {
                chars.next();
                in_token = true;
                read_double_quoted(&mut chars, &mut current)?;
            }
            // PowerShell line continuation.
            '`' if matches!(chars.peek(), Some('\n') | Some('\r')) => {
                while matches!(chars.peek(), Some('\n') | Some('\r')) {
                    chars.next();
                }
            }
            '#' if !in_token => {
                for ch in chars.by_ref() {
                    if ch == '\n' {
                        break;
                    }
                }
            }
            _ => {
                current.push(c);
                in_token = true;
            }
        }
    }
    if in_token {
        tokens.push(current);
    }
    Ok(tokens)
}

fn read_double_quoted(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    out: &mut String,
) -> Result<()> {
    loop {
        match chars.next() {
            Some('"') => return Ok(()),
            Some('\\') => match chars.next() {
                Some(ch @ ('"' | '\\' | '$' | '`')) => out.push(ch),
                Some('\n') => {}
                Some(ch) => {
                    out.push('\\');
                    out.push(ch);
                }
                None => bail!("Unterminated double quote"),
            },
            Some(ch) => out.push(ch),
            None => bail!("Unterminated double quote"),
        }
    }
}

fn read_ansi_c(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    out: &mut String,
) -> Result<()> {
    let read_hex = |chars: &mut std::iter::Peekable<std::str::Chars<'_>>, max: usize| {
        let mut value = 0u32;
        let mut count = 0;
        while count < max {
            match chars.peek().and_then(|c| c.to_digit(16)) {
                Some(digit) => {
                    value = value * 16 + digit;
                    chars.next();
                    count += 1;
                }
                None => break,
            }
        }
        (value, count)
    };
    // Raw bytes from \x and octal escapes, decoded together as UTF-8.
    let mut bytes: Vec<u8> = Vec::new();
    let flush = |bytes: &mut Vec<u8>, out: &mut String| {
        if !bytes.is_empty() {
            out.push_str(&String::from_utf8_lossy(bytes));
            bytes.clear();
        }
    };
    loop {
        match chars.next() {
            Some('\'') => {
                flush(&mut bytes, out);
                return Ok(());
            }
            Some('\\') => {
                let Some(escape) = chars.next() else {
                    bail!("Unterminated $'…' string");
                };
                match escape {
                    'x' => {
                        let (value, count) = read_hex(chars, 2);
                        if count == 0 {
                            flush(&mut bytes, out);
                            out.push_str("\\x");
                        } else {
                            bytes.push(value as u8);
                        }
                        continue;
                    }
                    '0'..='7' => {
                        let mut value = escape.to_digit(8).unwrap_or(0);
                        for _ in 0..2 {
                            match chars.peek().and_then(|c| c.to_digit(8)) {
                                Some(digit) => {
                                    value = value * 8 + digit;
                                    chars.next();
                                }
                                None => break,
                            }
                        }
                        bytes.push(value as u8);
                        continue;
                    }
                    _ => {}
                }
                flush(&mut bytes, out);
                match escape {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    'a' => out.push('\u{07}'),
                    'b' => out.push('\u{08}'),
                    'e' | 'E' => out.push('\u{1b}'),
                    'f' => out.push('\u{0c}'),
                    'v' => out.push('\u{0b}'),
                    '\\' => out.push('\\'),
                    '\'' => out.push('\''),
                    '"' => out.push('"'),
                    '?' => out.push('?'),
                    'u' | 'U' => {
                        let max = if escape == 'u' { 4 } else { 8 };
                        let (value, count) = read_hex(chars, max);
                        match char::from_u32(value).filter(|_| count > 0) {
                            Some(ch) => out.push(ch),
                            None => {
                                out.push('\\');
                                out.push(escape);
                            }
                        }
                    }
                    other => {
                        out.push('\\');
                        out.push(other);
                    }
                }
            }
            Some(ch) => {
                flush(&mut bytes, out);
                out.push(ch);
            }
            None => bail!("Unterminated $'…' string"),
        }
    }
}

/// Windows `cmd` quoting as produced by Chrome: `^` escapes the next
/// character (a `^` before a line break continues the line; `^` + two line
/// breaks is a literal newline), then MS C runtime rules split arguments,
/// with `\"` for a literal quote and `\\` for a backslash.
fn tokenize_cmd(input: &str) -> Vec<String> {
    let input = input.replace("\r\n", "\n");
    // Phase 1: cmd.exe caret escapes. `true` marks characters that came from
    // an escape and so cannot start or end a quoted section on their own in
    // cmd — but MS CRT still sees them, so we keep them as plain characters.
    let mut unescaped = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '^' {
            match chars.next() {
                Some('\n') => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                        unescaped.push('\n');
                    }
                }
                Some(next) => unescaped.push(next),
                None => {}
            }
        } else {
            unescaped.push(c);
        }
    }

    // Phase 2: MS CRT argument splitting.
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut in_quotes = false;
    let chars: Vec<char> = unescaped.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\\' => {
                let start = i;
                while i < chars.len() && chars[i] == '\\' {
                    i += 1;
                }
                let count = i - start;
                if i < chars.len() && chars[i] == '"' {
                    current.extend(std::iter::repeat_n('\\', count / 2));
                    if count % 2 == 1 {
                        current.push('"');
                        i += 1;
                    }
                } else {
                    // Chrome doubles every backslash.
                    current.extend(std::iter::repeat_n('\\', count.div_ceil(2)));
                }
                in_token = true;
                continue;
            }
            '"' => {
                in_quotes = !in_quotes;
                in_token = true;
            }
            c if c.is_whitespace() && !in_quotes => {
                if in_token {
                    tokens.push(std::mem::take(&mut current));
                    in_token = false;
                }
            }
            c => {
                current.push(c);
                in_token = true;
            }
        }
        i += 1;
    }
    if in_token {
        tokens.push(current);
    }
    tokens
}

// ---------------------------------------------------------------------------
// Export
// ---------------------------------------------------------------------------

fn shell_quote(value: &str) -> String {
    if !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./:=@,+%".contains(c))
    {
        return value.to_string();
    }
    format!("'{}'", value.replace('\'', r"'\''"))
}

/// A bash `curl` command for an already prepared (interpolated) request.
pub fn to_curl(prepared: &crate::http::PreparedRequest) -> String {
    use crate::http::PreparedBody;
    let mut parts = vec![format!("curl {}", shell_quote(&prepared.url))];
    let implied = match &prepared.body {
        PreparedBody::None => "GET",
        _ => "POST",
    };
    if prepared.method != implied {
        parts.push(format!("--request {}", prepared.method));
    }
    for (name, value) in &prepared.headers {
        parts.push(format!(
            "--header {}",
            shell_quote(&format!("{name}: {value}"))
        ));
    }
    match &prepared.body {
        PreparedBody::None => {}
        PreparedBody::Bytes(bytes) => {
            let text = String::from_utf8_lossy(bytes);
            parts.push(format!("--data-raw {}", shell_quote(&text)));
        }
        PreparedBody::Multipart(fields) => {
            for field in fields {
                parts.push(format!(
                    "--form {}",
                    shell_quote(&format!("{}={}", field.name, field.value))
                ));
            }
        }
    }
    if prepared.insecure {
        parts.push("--insecure".into());
    }
    parts.join(" \\\n  ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(input: &str) -> Request {
        parse_curl(input).expect("parses").0
    }

    #[test]
    fn detects_curl_text() {
        assert!(looks_like_curl("  curl 'https://x'"));
        assert!(looks_like_curl("curl ^\"https://x^\""));
        assert!(looks_like_curl("curl.exe https://x"));
        assert!(!looks_like_curl("curly braces"));
        assert!(!looks_like_curl("https://example.com"));
    }

    #[test]
    fn chrome_bash_get() {
        let request = parse(
            "curl 'https://api.example.com/v1/users?page=2&sort=name' \\\n  -H 'accept: application/json' \\\n  -H 'accept-language: en-US,en;q=0.9' \\\n  -b 'session=abc; theme=dark' \\\n  -H 'user-agent: Mozilla/5.0' \\\n  --compressed",
        );
        assert_eq!(request.method, "GET");
        assert_eq!(
            request.url,
            "https://api.example.com/v1/users?page=2&sort=name"
        );
        assert_eq!(
            request.params,
            vec![KeyValue::new("page", "2"), KeyValue::new("sort", "name")]
        );
        assert_eq!(request.header("accept"), Some("application/json"));
        assert_eq!(request.header("cookie"), Some("session=abc; theme=dark"));
        assert_eq!(request.header("user-agent"), Some("Mozilla/5.0"));
        assert_eq!(request.body.kind, BodyKind::None);
    }

    #[test]
    fn chrome_bash_post_json_with_ansi_c_string() {
        let request = parse(
            "curl 'https://api.example.com/items' \\\n  -H 'content-type: application/json' \\\n  --data-raw $'{\"name\":\"it\\'s caf\\u00e9\",\"n\":1}'",
        );
        assert_eq!(request.method, "POST");
        assert_eq!(request.body.kind, BodyKind::Json);
        let value: serde_json::Value = serde_json::from_str(&request.body.text).unwrap();
        assert_eq!(value["name"], "it's café");
        assert_eq!(value["n"], 1);
    }

    #[test]
    fn ansi_c_hex_bytes_decode_as_utf8() {
        let tokens = tokenize("curl $'caf\\xc3\\xa9\\t!'").unwrap();
        assert_eq!(tokens[1], "café\t!");
    }

    #[test]
    fn chrome_cmd_post_json() {
        let input = "curl ^\"https://api.example.com/x?a=1&b=2^\" ^\n  -H ^\"accept: */*^\" ^\n  -H ^\"content-type: application/json^\" ^\n  --data-raw ^\"^{^\\^\"a^\\^\":^\\^\"b c^\\^\",^\\^\"n^\\^\":1^}^\"";
        let request = parse(input);
        assert_eq!(request.url, "https://api.example.com/x?a=1&b=2");
        assert_eq!(request.method, "POST");
        assert_eq!(request.header("accept"), Some("*/*"));
        let value: serde_json::Value = serde_json::from_str(&request.body.text).unwrap();
        assert_eq!(value["a"], "b c");
    }

    #[test]
    fn chrome_cmd_literal_newline_and_backslash() {
        // Chrome encodes "x\y<newline>z" as ^"x^\^\y^\n\nz^"
        let input = "curl ^\"https://x.test^\" --data-raw ^\"x^\\^\\y^\n\nz^\"";
        let request = parse(input);
        assert_eq!(request.body.text, "x\\y\nz");
    }

    #[test]
    fn firefox_style_post_form() {
        let request = parse(
            "curl 'https://x.test/login' -X POST -H 'Content-Type: application/x-www-form-urlencoded' --data-raw 'user=jo+doe&pass=a%26b'",
        );
        assert_eq!(request.method, "POST");
        assert_eq!(request.body.kind, BodyKind::FormUrlEncoded);
        assert_eq!(
            request.body.form,
            vec![
                KeyValue::new("user", "jo doe"),
                KeyValue::new("pass", "a&b")
            ]
        );
    }

    #[test]
    fn graphql_body_becomes_graphql_request() {
        let request = parse(
            r#"curl 'https://api.test/graphql' -H 'content-type: application/json' --data-raw '{"operationName":"Me","variables":{"id":1},"query":"query Me($id: Int) { me(id: $id) { name } }"}'"#,
        );
        assert_eq!(request.kind, RequestKind::GraphQl);
        assert_eq!(request.name, "Me");
        assert_eq!(request.graphql.operation_name, "Me");
        assert!(request.graphql.query.starts_with("query Me"));
        let vars: serde_json::Value = serde_json::from_str(&request.graphql.variables).unwrap();
        assert_eq!(vars["id"], 1);
    }

    #[test]
    fn short_flag_clusters_and_attached_values() {
        let request = parse("curl -sSLk -XPUT -H'X-Token: 1' -uuser:secret https://x.test/a");
        assert_eq!(request.method, "PUT");
        assert_eq!(request.header("x-token"), Some("1"));
        assert_eq!(request.auth.kind, AuthKind::Basic);
        assert_eq!(request.auth.username, "user");
        assert_eq!(request.auth.password, "secret");
        let (_, options) = parse_curl("curl -sSLk https://x.test").unwrap();
        assert!(options.insecure && options.follow_redirects);
    }

    #[test]
    fn get_flag_moves_data_to_query() {
        let request = parse("curl -G https://x.test/search -d q=rust --data-urlencode 'tag=a b'");
        assert_eq!(request.method, "GET");
        assert_eq!(request.url, "https://x.test/search?q=rust&tag=a+b");
        assert_eq!(request.body.kind, BodyKind::None);
    }

    #[test]
    fn multipart_form() {
        let request = parse("curl https://x.test/up -F 'file=@photo.png' -F name=cat");
        assert_eq!(request.method, "POST");
        assert_eq!(request.body.kind, BodyKind::Multipart);
        assert_eq!(request.body.form[0], KeyValue::new("file", "@photo.png"));
        assert_eq!(request.body.form[1], KeyValue::new("name", "cat"));
    }

    #[test]
    fn json_flag_sets_headers() {
        let request = parse(r#"curl --json '{"a":1}' https://x.test"#);
        assert_eq!(request.method, "POST");
        assert_eq!(request.header("content-type"), Some("application/json"));
        assert_eq!(request.header("accept"), Some("application/json"));
        assert_eq!(request.body.kind, BodyKind::Json);
    }

    #[test]
    fn data_without_content_type_detects_json() {
        let request = parse(r#"curl https://x.test -d '{"a":1}'"#);
        assert_eq!(request.body.kind, BodyKind::Json);
    }

    #[test]
    fn double_quotes_and_crlf_continuations() {
        let request = parse("curl \"https://x.test/a\" \\\r\n  -H \"X-Quote: say \\\"hi\\\"\"");
        assert_eq!(request.header("x-quote"), Some("say \"hi\""));
    }

    #[test]
    fn errors_are_reported() {
        assert!(parse_curl("wget https://x").is_err());
        assert!(parse_curl("curl -H 'a: b'").is_err());
        assert!(parse_curl("curl 'https://x").is_err());
    }

    #[test]
    fn exports_round_trip() {
        let original = parse(
            "curl 'https://x.test/a?b=1' -X PATCH -H 'content-type: application/json' --data-raw '{\"it'\\''s\":true}'",
        );
        let prepared = crate::http::prepare(&original, &[]).unwrap();
        let command = to_curl(&prepared);
        let again = parse(&command);
        assert_eq!(again.method, "PATCH");
        assert_eq!(again.url, original.url);
        assert_eq!(again.body.text, original.body.text);
        assert_eq!(again.header("content-type"), Some("application/json"));
    }
}
