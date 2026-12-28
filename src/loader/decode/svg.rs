// Simple Image Viewer - A high-performance, cross-platform image viewer
// Copyright (C) 2024-2026 Simple Image Viewer Contributors
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program.  If not, see <https://www.gnu.org/licenses/>.

//! Static SVG previews and full-size SDR pixels. Never resolve external image links.
use crate::loader::DecodedImage;
use flate2::read::GzDecoder;
use resvg::{tiny_skia, usvg};
use std::borrow::Cow;
use std::io::{Cursor, Read};
use std::sync::{Arc, OnceLock};

// Cap decompressed XML as well as the final canvas. Filter layers can require
// several additional surfaces even for an otherwise tiny SVG file.
const MAX_XML_BYTES: usize = 32 * 1024 * 1024;
const MAX_CANVAS_PIXELS: u64 = 64 * 1024 * 1024;
const MAX_CANVAS_SIDE: u32 = 32768;

pub(super) fn is_extension(ext: &str) -> bool {
    matches!(ext, "svg" | "svgz")
}

pub(super) fn looks_like_xml(header: &[u8]) -> bool {
    let prefix = header
        .strip_prefix(b"\xef\xbb\xbf")
        .unwrap_or(header)
        .trim_ascii_start();
    prefix.starts_with(b"<svg") || prefix.starts_with(b"<?xml") || prefix.starts_with(b"<!--")
}

fn xml_bytes(input: &[u8]) -> Result<Cow<'_, [u8]>, String> {
    let data = if input.starts_with(&[0x1f, 0x8b]) {
        let mut data = Vec::new();
        GzDecoder::new(input)
            .take(MAX_XML_BYTES as u64 + 1)
            .read_to_end(&mut data)
            .map_err(|e| format!("SVGZ: {e}"))?;
        Cow::Owned(data)
    } else {
        Cow::Borrowed(input)
    };
    if data.len() > MAX_XML_BYTES {
        return Err("SVG exceeds the 32 MiB XML limit".into());
    }
    Ok(data)
}

fn options(text: bool) -> usvg::Options<'static> {
    let mut options = usvg::Options::default();
    // usvg's default resolver reads arbitrary local paths, including UNC paths.
    options.image_href_resolver.resolve_string = Box::new(|_, _| None);
    // Only allow embedded, bounded bitmap data. Avoid recursive nested documents.
    options.image_href_resolver.resolve_data = Box::new(|_, bytes, _| {
        let reader = image::ImageReader::new(Cursor::new(bytes.as_slice()))
            .with_guessed_format()
            .ok()?;
        let format = reader.format()?;
        let kind = match format {
            image::ImageFormat::Png => usvg::ImageKind::PNG,
            image::ImageFormat::Jpeg => usvg::ImageKind::JPEG,
            image::ImageFormat::Gif => usvg::ImageKind::GIF,
            image::ImageFormat::WebP => usvg::ImageKind::WEBP,
            _ => return None,
        };
        let (w, h) = reader.into_dimensions().ok()?;
        check_size(w, h).ok()?;
        Some(kind(bytes))
    });
    if text {
        static FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
        options.fontdb = Arc::clone(FONTS.get_or_init(|| {
            let mut fonts = usvg::fontdb::Database::new();
            fonts.load_system_fonts();
            Arc::new(fonts)
        }));
    }
    options
}

fn check_size(w: u32, h: u32) -> Result<(), String> {
    let pixels = crate::constants::validate_static_decode_dimensions(w, h)?;
    if pixels > MAX_CANVAS_PIXELS || w.max(h) > MAX_CANVAS_SIDE {
        return Err(format!("SVG canvas too large ({w} × {h})"));
    }
    Ok(())
}

/// Draw thumbnails at their own resolution. Only a full render can become
/// the editor source, even when a strip thumbnail was decoded first.
pub(super) fn decode(
    bytes: &[u8],
    max_side: Option<u32>,
) -> Result<(DecodedImage, (u32, u32)), String> {
    let xml = xml_bytes(bytes)?;
    let text = std::str::from_utf8(&xml).map_err(|e| format!("SVG: {e}"))?;
    let doc = usvg::roxmltree::Document::parse_with_options(
        text,
        usvg::roxmltree::ParsingOptions {
            nodes_limit: 250_000,
            ..Default::default()
        },
    )
    .map_err(|e| format!("SVG: {e}"))?;
    if doc.root_element().tag_name().name() != "svg" {
        return Err("Expected an SVG document".into());
    }
    let has_text = doc.descendants().any(|node| node.has_tag_name("text"));
    let tree =
        usvg::Tree::from_xmltree(&doc, &options(has_text)).map_err(|e| format!("SVG: {e}"))?;
    let size = tree.size();
    let logical = size.to_int_size();
    let (w, h) = (logical.width(), logical.height());
    check_size(w, h)?;
    let scale = max_side.map_or(1.0, |limit| (limit as f32 / w.max(h) as f32).min(1.0));
    let width = ((w as f32 * scale).round() as u32).max(1);
    let height = ((h as f32 * scale).round() as u32).max(1);
    let mut pixmap = tiny_skia::Pixmap::new(width, height).ok_or("Invalid SVG canvas")?;
    let transform = tiny_skia::Transform::from_scale(
        width as f32 / size.width(),
        height as f32 / size.height(),
    );
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    // tiny-skia returns premultiplied RGBA. The viewer and editor expect straight alpha.
    let mut data = pixmap.take();
    crate::loader::unpremultiply_rgba8(&mut data);
    Ok((DecodedImage::new(width, height, data), (w, h)))
}
