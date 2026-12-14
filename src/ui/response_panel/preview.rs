//! Static previews of the bytes we received. Never re-send the request or
//! resolve resources referenced by a response against the network or disk.

use std::{io::Cursor, sync::Arc};

use anyhow::{Result, ensure};
use gpui_kit::{ImageFormat, RenderImage, swap_rgba_pa_to_bgra};
use html5ever::{parse_document, serialize, tendril::TendrilSink};
use image::{DynamicImage, Frame, ImageDecoder, ImageReader, RgbaImage};
use markup5ever_rcdom::{Handle, Node, NodeData, RcDom, SerializableHandle};
use resvg::{tiny_skia, usvg};

const MAX_DECODED_BYTES: u64 = 128 * 1024 * 1024;
const MAX_TEXTURE_EDGE: u32 = 2048;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Html,
    Svg,
    Raster(Option<ImageFormat>),
}

impl Kind {
    pub fn detect(content_type: &str, body: &[u8]) -> Option<Self> {
        if body.is_empty() {
            return None;
        }
        let mime = content_type.split(';').next()?.trim().to_ascii_lowercase();
        match mime.as_str() {
            "text/html" | "application/xhtml+xml" => Some(Self::Html),
            "image/svg+xml" => Some(Self::Svg),
            "" | "application/octet-stream" => {
                if let Ok(format) = image::guess_format(body) {
                    return Some(Self::Raster(clipboard_format(format)));
                }
                let prefix = String::from_utf8_lossy(&body[..body.len().min(512)]);
                let prefix = prefix
                    .trim_start_matches('\u{feff}')
                    .trim_start()
                    .to_ascii_lowercase();
                if prefix.starts_with("<!doctype html") || prefix.starts_with("<html") {
                    Some(Self::Html)
                } else if prefix.starts_with("<svg")
                    || (prefix.starts_with("<?xml") && prefix.contains("<svg"))
                {
                    Some(Self::Svg)
                } else {
                    None
                }
            }
            mime if mime.starts_with("image/") => Some(Self::Raster(
                image::guess_format(body).ok().and_then(clipboard_format),
            )),
            _ => None,
        }
    }
}

/// GPUI can put the original, encoded bytes of these images on the clipboard.
fn clipboard_format(format: image::ImageFormat) -> Option<ImageFormat> {
    match format {
        image::ImageFormat::Ico => Some(ImageFormat::Ico),
        format => ImageFormat::from_mime_type(format.to_mime_type()),
    }
}

pub(super) enum Prepared {
    Html(String),
    Image {
        image: Arc<RenderImage>,
        description: String,
    },
}

pub(super) fn prepare(kind: Kind, content_type: &str, bytes: &[u8]) -> Result<Prepared> {
    let (pixels, description) = match kind {
        Kind::Html => {
            ensure!(
                bytes.len() <= super::MAX_DISPLAY_BYTES,
                "HTML is too large to preview."
            );
            let text = decode_html(content_type, bytes);
            return Ok(Prepared::Html(static_html(&text)?));
        }
        Kind::Svg => render_svg(bytes)?,
        Kind::Raster(_) => render_raster(bytes)?,
    };
    Ok(Prepared::Image {
        image: Arc::new(RenderImage::new([Frame::new(pixels)])),
        description,
    })
}

fn render_raster(bytes: &[u8]) -> Result<(RgbaImage, String)> {
    let format = image::guess_format(bytes)?;
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_DECODED_BYTES);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    ensure!(
        decoder.total_bytes() <= MAX_DECODED_BYTES,
        "Image is too large to preview."
    );
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    let label = format.extensions_str()[0].to_ascii_uppercase();
    let description = format!("{label} · {} × {}", image.width(), image.height());
    if image.width().max(image.height()) > MAX_TEXTURE_EDGE {
        image = image.thumbnail(MAX_TEXTURE_EDGE, MAX_TEXTURE_EDGE);
    }
    // GPUI expects straight-alpha BGRA.
    let mut pixels = image.into_rgba8();
    for pixel in pixels.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    Ok((pixels, description))
}

fn render_svg(bytes: &[u8]) -> Result<(RgbaImage, String)> {
    let mut options = usvg::Options::default();
    options.fontdb_mut().load_font_data(
        include_bytes!("../../../assets/fonts/InstrumentSans-Regular.ttf").to_vec(),
    );
    options.font_family = "Instrument Sans".into();
    // Nested mode prevents usvg from resolving hrefs as local file paths.
    let tree = usvg::Tree::from_data_nested(bytes, &options)?;
    let size = tree.size();
    let scale = MAX_TEXTURE_EDGE as f32 / size.width().max(size.height());
    let width = (size.width() * scale).round().max(1.) as u32;
    let height = (size.height() * scale).round().max(1.) as u32;
    let mut pixmap = tiny_skia::Pixmap::new(width, height)
        .ok_or_else(|| anyhow::anyhow!("Invalid SVG dimensions."))?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    for pixel in pixmap.data_mut().chunks_exact_mut(4) {
        swap_rgba_pa_to_bgra(pixel);
    }
    let pixels = RgbaImage::from_raw(width, height, pixmap.take()).expect("RGBA pixmap");
    Ok((
        pixels,
        format!("SVG · {} × {}", size.width(), size.height()),
    ))
}

pub(super) fn decode_html<'a>(content_type: &str, bytes: &'a [u8]) -> std::borrow::Cow<'a, str> {
    let charset = content_type.split(';').skip(1).find_map(|param| {
        let (key, value) = param.split_once('=')?;
        if !key.trim().eq_ignore_ascii_case("charset") {
            return None;
        }
        encoding_rs::Encoding::for_label(value.trim().trim_matches(['"', '\'']).as_bytes())
    });
    charset.unwrap_or(encoding_rs::UTF_8).decode(bytes).0
}

/// Keep document structure and typography for GPUI's HTML reader. Replace
/// images with their alt text and discard active or invisible content.
fn static_html(source: &str) -> Result<String> {
    fn filter(node: &Handle, depth: usize, visible: &mut bool) {
        node.children.borrow_mut().retain_mut(|child| {
            match &child.data {
                NodeData::Text { contents } => {
                    *visible |= !contents.borrow().trim().is_empty();
                    return true;
                }
                NodeData::Element { name, attrs, .. } => {
                    if depth >= 96
                        || matches!(
                            &*name.local,
                            "head"
                                | "style"
                                | "script"
                                | "template"
                                | "iframe"
                                | "object"
                                | "svg"
                                | "noscript"
                        )
                        || attrs.borrow().iter().any(|a| &*a.name.local == "hidden")
                    {
                        return false;
                    }
                    if &*name.local == "img" {
                        let alt = attrs
                            .borrow()
                            .iter()
                            .find(|a| &*a.name.local == "alt")
                            .map(|a| a.value.clone());
                        let Some(alt) = alt.filter(|s| !s.trim().is_empty()) else {
                            return false;
                        };
                        *child = Node::new(NodeData::Text {
                            contents: alt.into(),
                        });
                        *visible = true;
                        return true;
                    }
                    attrs.borrow_mut().retain(|a| &*a.name.local == "align");
                }
                _ => return false,
            }
            filter(child, depth + 1, visible);
            true
        });
    }

    let dom = parse_document(RcDom::default(), Default::default()).one(source);
    let mut visible = false;
    filter(&dom.document, 0, &mut visible);
    ensure!(visible, "No visible text in this HTML response.");
    let mut html = Vec::new();
    serialize(
        &mut html,
        &SerializableHandle::from(dom.document),
        Default::default(),
    )?;
    Ok(String::from_utf8(html)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn honors_explicit_media_types_and_sniffs_untyped_responses() {
        let html = b"  <!DOCTYPE html><h1>Menu</h1>";
        assert_eq!(
            Kind::detect("Text/HTML; charset=UTF-8", html),
            Some(Kind::Html)
        );
        assert_eq!(Kind::detect("text/plain", html), None);
        assert_eq!(Kind::detect("", html), Some(Kind::Html));
        assert_eq!(Kind::detect("image/png", &[]), None);
        assert_eq!(
            Kind::detect("application/json", br#"{"page":"<html>"}"#),
            None
        );
        assert_eq!(
            Kind::detect("image/svg+xml; charset=utf-8", b"<svg/>"),
            Some(Kind::Svg)
        );
    }

    #[test]
    fn static_html_keeps_formatting_and_alt_text_without_active_content() {
        let source = b"<title>skip</title><h1>Caf\xe9</h1><a href='https://example.org'>menu</a>\
            <script>skip()</script><p hidden>skip</p><img src='/photo' alt='Lunch &amp; dinner'>";
        let Prepared::Html(html) =
            prepare(Kind::Html, "text/html; charset=\"windows-1252\"", source).unwrap()
        else {
            panic!()
        };
        assert!(html.contains("<h1>Café</h1>"));
        assert!(html.contains("menu"));
        assert!(html.contains("Lunch &amp; dinner"));
        assert!(!html.contains("skip") && !html.contains("href") && !html.contains("src"));
        assert!(static_html("<script>empty()</script>").is_err());
    }

    #[test]
    fn previews_encoded_pixels_and_rejects_bad_image_data() {
        let pixels = RgbaImage::from_pixel(2, 1, image::Rgba([255, 0, 0, 128]));
        for format in [image::ImageFormat::Png, image::ImageFormat::WebP] {
            let mut data = Cursor::new(Vec::new());
            pixels.write_to(&mut data, format).unwrap();
            let bytes = data.into_inner();
            assert_eq!(
                Kind::detect("application/octet-stream", &bytes),
                Some(Kind::Raster(ImageFormat::from_mime_type(
                    format.to_mime_type()
                )))
            );
            let (preview, _) = render_raster(&bytes).unwrap();
            assert_eq!(preview.dimensions(), (2, 1));
            assert_eq!(preview.get_pixel(0, 0).0, [0, 0, 255, 128]);
        }
        assert!(render_raster(b"invalid").is_err());
        assert!(render_svg(b"invalid").is_err());
    }

    #[test]
    fn svg_scales_to_fit_and_preserves_transparency() {
        let (image, _) = render_svg(br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 1"><rect width="4" height="1" fill="red"/></svg>"#).unwrap();
        assert_eq!(image.width(), image.height() * 8);
        assert_eq!(image.get_pixel(0, 0).0, [0, 0, 255, 255]);
        assert_eq!(image.get_pixel(image.width() - 1, 0).0, [0; 4]);
    }
}
