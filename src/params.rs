//! Query-string helpers that keep the URL and the Params table in sync, and
//! `{{ variable }}` interpolation.

use crate::model::KeyValue;

/// Decode `%XX` sequences. Invalid sequences are kept verbatim; `+` stays `+`
/// so that re-encoding does not change what the server receives.
pub fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && bytes[i + 1].is_ascii_hexdigit()
            && bytes[i + 2].is_ascii_hexdigit()
        {
            let hex = [bytes[i + 1], bytes[i + 2]];
            let hex = std::str::from_utf8(&hex).unwrap_or("00");
            out.push(u8::from_str_radix(hex, 16).unwrap_or(0));
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Encode a query-string component. Characters that do not change the
/// structure of a query string stay readable, including `{{ }}` templates.
pub fn percent_encode_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            'A'..='Z' | 'a'..='z' | '0'..='9' => out.push(ch),
            '-' | '_' | '.' | '~' | '{' | '}' | '$' | ':' | '/' | '@' | ',' | ';' | '!' | '*'
            | '\'' | '(' | ')' | '[' | ']' | '+' | '?' | '|' => out.push(ch),
            _ => {
                let mut buf = [0u8; 4];
                for byte in ch.encode_utf8(&mut buf).bytes() {
                    out.push_str(&format!("%{byte:02X}"));
                }
            }
        }
    }
    out
}

/// Strict `application/x-www-form-urlencoded` encoding for request bodies.
pub fn form_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'*' => {
                out.push(byte as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

pub fn form_decode(input: &str) -> String {
    percent_decode(&input.replace('+', " "))
}

/// Split a URL into the part before `?`, the query string, and the fragment.
fn split_url(url: &str) -> (&str, Option<&str>, Option<&str>) {
    let (rest, fragment) = match url.find('#') {
        Some(i) => (&url[..i], Some(&url[i + 1..])),
        None => (url, None),
    };
    match rest.find('?') {
        Some(i) => (&rest[..i], Some(&rest[i + 1..]), fragment),
        None => (rest, None, fragment),
    }
}

/// Parse a query string (without `?`) into decoded rows.
pub fn parse_query(query: &str) -> Vec<KeyValue> {
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| match pair.split_once('=') {
            Some((name, value)) => KeyValue::new(percent_decode(name), percent_decode(value)),
            None => KeyValue::new(percent_decode(pair), ""),
        })
        .collect()
}

/// The query params present in `url`, decoded.
pub fn params_from_url(url: &str) -> Vec<KeyValue> {
    match split_url(url).1 {
        Some(query) => parse_query(query),
        None => Vec::new(),
    }
}

/// Rows for the Params table after the URL changed: the URL's params,
/// followed by the disabled rows the URL cannot carry.
pub fn merge_params_from_url(url: &str, previous: &[KeyValue]) -> Vec<KeyValue> {
    let mut rows = params_from_url(url);
    rows.extend(previous.iter().filter(|p| !p.enabled).cloned());
    rows
}

/// Rebuild `url` so its query string holds exactly the enabled rows.
pub fn url_with_params(url: &str, params: &[KeyValue]) -> String {
    let (base, _, fragment) = split_url(url);
    let query: Vec<String> = params
        .iter()
        .filter(|p| p.enabled && !p.name.is_empty())
        .map(|p| {
            if p.value.is_empty() {
                percent_encode_component(&p.name)
            } else {
                format!(
                    "{}={}",
                    percent_encode_component(&p.name),
                    percent_encode_component(&p.value)
                )
            }
        })
        .collect();
    let mut out = base.to_string();
    if !query.is_empty() {
        out.push('?');
        out.push_str(&query.join("&"));
    }
    if let Some(fragment) = fragment {
        out.push('#');
        out.push_str(fragment);
    }
    out
}

/// Replace `{{ name }}` with the value of an enabled variable. Unknown names
/// are left untouched so the problem is visible in the sent request.
pub fn interpolate(input: &str, vars: &[KeyValue]) -> String {
    if !input.contains("{{") {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find("}}") {
            Some(end) => {
                let name = after[..end].trim();
                match vars
                    .iter()
                    .rev()
                    .find(|v| v.enabled && v.name.trim() == name)
                {
                    Some(var) => out.push_str(&var.value),
                    None => out.push_str(&rest[start..start + 2 + end + 2]),
                }
                rest = &after[end + 2..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn params_round_trip_through_url() {
        let url = "https://x.test/a?q=hello%20world&flag&n=1#top";
        let params = params_from_url(url);
        assert_eq!(
            params,
            vec![
                KeyValue::new("q", "hello world"),
                KeyValue::new("flag", ""),
                KeyValue::new("n", "1"),
            ]
        );
        assert_eq!(url_with_params(url, &params), url);
    }

    #[test]
    fn disabled_params_are_kept_out_of_the_url() {
        let mut params = vec![KeyValue::new("a", "1"), KeyValue::new("b", "2")];
        params[1].enabled = false;
        let url = url_with_params("https://x.test/p?old=1", &params);
        assert_eq!(url, "https://x.test/p?a=1");
        let merged = merge_params_from_url(&url, &params);
        assert_eq!(merged.len(), 2);
        assert!(!merged[1].enabled);
    }

    #[test]
    fn templates_survive_encoding() {
        let params = vec![KeyValue::new("token", "{{ token }}")];
        assert_eq!(
            url_with_params("{{base}}/x", &params),
            "{{base}}/x?token={{%20token%20}}"
        );
    }

    #[test]
    fn interpolates_known_variables_only() {
        let vars = vec![KeyValue::new("host", "api.test"), KeyValue::new("id", "7")];
        assert_eq!(
            interpolate("https://{{host}}/u/{{ id }}?x={{missing}}", &vars),
            "https://api.test/u/7?x={{missing}}"
        );
        assert_eq!(interpolate("unterminated {{ x", &vars), "unterminated {{ x");
    }

    #[test]
    fn form_encoding() {
        assert_eq!(form_encode("a b&c=d/é"), "a+b%26c%3Dd%2F%C3%A9");
        assert_eq!(form_decode("a+b%26c"), "a b&c");
    }
}
