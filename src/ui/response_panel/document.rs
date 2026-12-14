//! A common, passive WebKit document for both native backends.
use base64::{Engine as _, engine::general_purpose::STANDARD};

use super::{Kind, MAX_DISPLAY_BYTES, preview::decode_html};

// Load only passive assets from the response origin. Don't send the request
// URL (which can include query parameters) as a referrer.
const POLICY: &str = r#"<meta name="referrer" content="no-referrer">
<meta http-equiv="Content-Security-Policy" content="default-src 'none';
    img-src 'self' data:; style-src 'self' 'unsafe-inline'; font-src 'self' data:;
    base-uri 'self'; form-action 'none'">"#;

pub(super) fn document(
    kind: Kind,
    content_type: &str,
    bytes: &[u8],
) -> Option<(String, Option<String>)> {
    if kind == Kind::Html {
        if bytes.len() > MAX_DISPLAY_BYTES {
            return None;
        }
        let source = decode_html(content_type, bytes);
        return Some((format!("<!doctype html>{POLICY}{source}"), None));
    }
    // Bound the temporary base64 and WebKit copies. Larger images use
    // the background decoder, which can read the original buffer directly.
    if bytes.len() > 32 * 1024 * 1024 {
        return None;
    }
    let mime = match kind {
        Kind::Svg => "image/svg+xml",
        _ => image::guess_format(bytes).ok()?.to_mime_type(),
    };
    let label = mime
        .trim_start_matches("image/")
        .split('+')
        .next()?
        .to_ascii_uppercase();
    let sizing = if kind == Kind::Svg {
        "width:100%;height:100%"
    } else {
        "max-width:100%;max-height:100%"
    };
    let html = format!(
        r#"<!doctype html>{POLICY}
        <style>body{{margin:0;height:100vh;display:flex;align-items:center;justify-content:center;overflow:hidden;background:white}}
        @media(prefers-color-scheme:dark){{body{{background:#181c27}}}}
        img{{object-fit:contain;{sizing}}}</style><img src="data:{mime};base64,{}">"#,
        STANDARD.encode(bytes)
    );
    Some((html, Some(label)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn svg_is_an_image_resource_even_when_it_contains_markup() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>"#;
        let (html, _) = document(Kind::Svg, "image/svg+xml", svg).unwrap();
        assert!(!html.contains("<script>"));
        let (_, encoded) = html.split_once("data:image/svg+xml;base64,").unwrap();
        let data = encoded.split('"').next().unwrap();
        assert_eq!(STANDARD.decode(data).unwrap(), svg);
    }

    #[test]
    fn html_preserves_relative_assets_and_applies_policy_before_markup() {
        let (html, _) = document(
            Kind::Html,
            "text/html; charset=windows-1252",
            b"<link href='style.css' rel=stylesheet><p>Caf\xe9</p><img src='../photo.png'>",
        )
        .unwrap();
        let (policy, body) = html.split_once("<link").unwrap();
        assert!(policy.contains("default-src 'none'"));
        assert!(policy.contains("img-src 'self' data:"));
        assert!(
            body.contains("style.css") && body.contains("Café") && body.contains("../photo.png")
        );
    }
}
