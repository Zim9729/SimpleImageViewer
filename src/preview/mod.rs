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

//! File-backed page and model previews. Only the requested view is rasterised.
//! Neither document pages nor camera positions enter the animation pipeline.
#[cfg(windows)]
mod cad;
mod model;
#[cfg(windows)]
mod windows_pdf;
mod worker;

use crate::loader::{DecodeCancelFlag, DecodedImage};
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use std::path::Path;
#[cfg(windows)]
pub(crate) use worker::PdfSession;
pub(crate) use worker::run_if_requested;

pub(crate) const FORMATS: &[(&str, &str)] = &[
    #[cfg(windows)]
    ("pdf", "PDF"),
    #[cfg(windows)]
    ("ai", "Illustrator (PDF-compatible)"),
    ("ofd", "Open Fixed-layout Document"),
    #[cfg(windows)]
    ("dwg", "AutoCAD drawing"),
    #[cfg(windows)]
    ("dxf", "Drawing Exchange Format"),
    #[cfg(windows)]
    ("dwf", "Design Web Format"),
    ("step", "STEP"),
    ("stp", "STEP"),
    ("stl", "STL"),
    ("obj", "Wavefront OBJ"),
];

pub(crate) fn supported(ext: &str) -> bool {
    FORMATS.iter().any(|(k, _)| ext.eq_ignore_ascii_case(k))
}

/// All non-PDF formats in the vector reader support cropped redraws.
/// Embedded bitmap previews use the regular one-shot loader.
pub(crate) fn vector_document(ext: &str) -> bool {
    ["pdf", "dwg", "dxf", "dwf", "ai"]
        .iter()
        .any(|s| ext.eq_ignore_ascii_case(s))
}

pub(crate) fn is_model(ext: &str) -> bool {
    matches!(ext, "step" | "stp" | "stl" | "obj")
}

pub(crate) fn is_preview(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(supported)
}

type Result<T> = std::result::Result<T, String>;
const MAX_INPUT: u64 = 128 * 1024 * 1024;
const NORMAL: u32 = 2400;
const DETAIL: u32 = 3840;

/// Display-only CAD region, in millionths of the unrotated page from top left.
#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Region(pub [u32; 6]);
#[cfg(windows)]
impl Region {
    pub fn valid(self) -> bool {
        let [x, y, r, b, w, h] = self.0;
        x < r
            && y < b
            && r <= 1_000_000
            && b <= 1_000_000
            && w > 0
            && h > 0
            && w.max(h) <= DETAIL
            && w * h <= 9_000_000
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct View {
    pub page: u32,
    pub azimuth: i16,
    pub elevation: i16,
    pub edges: bool,
    pub detail: bool,
}
impl Default for View {
    fn default() -> Self {
        Self {
            page: 0,
            azimuth: 35,
            elevation: 26,
            edges: false,
            detail: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Info {
    pub view: View,
    pub pages: u32,
    pub triangles: u32,
    pub embedded: bool,
}

#[derive(Clone, Serialize, Deserialize)]
struct Request {
    ext: String,
    view: View,
    thumbnail: Option<u32>,
}

struct Output {
    pixels: RgbaImage,
    logical: (u32, u32),
    pages: u32,
    triangles: u32,
    embedded: bool,
}

impl Request {
    fn max_side(&self) -> u32 {
        if is_model(&self.ext) {
            if self.view.detail { 3000 } else { 1680 }
        } else if self.view.detail {
            DETAIL
        } else {
            NORMAL
        }
    }
    fn size(&self, w: f64, h: f64) -> Result<((u32, u32), (u32, u32))> {
        if !w.is_finite() || !h.is_finite() || w <= 0. || h <= 0. || w.max(h) > w.min(h) * 200. {
            return Err("Invalid preview dimensions".into());
        }
        let dims = |side: u32| {
            let scale = f64::from(side) / w.max(h);
            (
                (w * scale).round().max(1.) as u32,
                (h * scale).round().max(1.) as u32,
            )
        };
        let limit = self.max_side();
        Ok((
            dims(limit),
            dims(self.thumbnail.unwrap_or(limit).clamp(1, limit)),
        ))
    }
    fn page(&self, pages: u32) -> Result<u32> {
        if self.view.page >= pages || pages > 1_000_000 {
            return Err("Page out of range".into());
        }
        Ok(self.view.page)
    }
}

impl Output {
    fn page(pixels: RgbaImage, logical: (u32, u32), pages: u32) -> Self {
        Self {
            pixels,
            logical,
            pages,
            triangles: 0,
            embedded: false,
        }
    }
}

fn render(req: &Request, bytes: &[u8]) -> Result<Output> {
    if bytes.len() < 12 || bytes.len() as u64 > MAX_INPUT || !supported(&req.ext) {
        return Err("Unsupported or oversized input".into());
    }
    match req.ext.as_str() {
        #[cfg(windows)]
        "pdf" | "ai" | "dwg" | "dxf" | "dwf" => windows_pdf::render(req, bytes),
        "ofd" => ofd(req, bytes),
        _ if is_model(&req.ext) => model::render(req, bytes),
        _ => Err("Unsupported preview".into()),
    }
}

pub(crate) fn load(
    path: &Path,
    view: View,
    thumbnail: Option<u32>,
    cancel: &DecodeCancelFlag,
) -> Result<(DecodedImage, (u32, u32))> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let req = Request {
        ext,
        view,
        thumbnail,
    };
    if !supported(&req.ext) {
        return Err("Unsupported preview type".into());
    }
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() || !(12..=MAX_INPUT).contains(&meta.len()) {
        return Err(rust_i18n::t!("preview.input_limit").to_string());
    }
    let output = worker::load(&req, file, cancel).map_err(|e| {
        if cancel.is_cancelled() {
            return e;
        }
        if e.contains("timed out") {
            return rust_i18n::t!("preview.timed_out").to_string();
        }
        log::debug!("Preview {}: {}", req.ext, e);
        match req.ext.as_str() {
            "pdf" => rust_i18n::t!("preview.pdf_error"),
            "ai" => rust_i18n::t!("preview.ai_error"),
            "ofd" => rust_i18n::t!("preview.ofd_error"),
            "dwg" | "dwf" | "dxf" => rust_i18n::t!("preview.cad_error"),
            _ => rust_i18n::t!("preview.model_error"),
        }
        .to_string()
    })?;
    let (w, h) = output.pixels.dimensions();
    let mut image = DecodedImage::new(w, h, output.pixels.into_raw());
    if thumbnail.is_none() {
        image.preview = Some(Info {
            view,
            pages: output.pages,
            triangles: output.triangles,
            embedded: output.embedded,
        });
    }
    Ok((image, output.logical))
}

fn ofd(req: &Request, bytes: &[u8]) -> Result<Output> {
    if !bytes.starts_with(b"PK\x03\x04") {
        return Err("Invalid OFD archive".into());
    }
    let doc = sofd::Document::open_bytes(bytes).map_err(|e| e.to_string())?;
    let pages = u32::try_from(doc.page_count()).map_err(|_| "Invalid page count")?;
    let page = req.page(pages)? as usize;
    let rect = doc.page(page).ok_or("Missing page")?.page_box;
    let (logical, (w, h)) = req.size(rect.w, rect.h)?;
    let options = sofd::RenderOptions {
        dpi: (w.max(h) as f64 - 0.0001) * 25.4 / rect.w.max(rect.h),
        max_pixels: DETAIL as usize * DETAIL as usize,
        ..Default::default()
    };
    let out = doc.render_page(page, &options).map_err(|e| e.to_string())?;
    let pixels =
        RgbaImage::from_raw(out.width, out.height, out.rgba_bytes()).ok_or("Invalid OFD page")?;
    let pixels = if pixels.dimensions() == (w, h) {
        pixels
    } else {
        image::imageops::resize(&pixels, w, h, image::imageops::FilterType::Triangle)
    };
    Ok(Output::page(pixels, logical, pages))
}

#[cfg(test)]
mod tests;
