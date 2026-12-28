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

//! WinRT rasterizes from memory. No shell verbs, PDF actions, CAD viewers,
//! external image paths, print jobs or intermediate PDF files are needed.
use super::{MAX_INPUT, Output, Request, Result, cad::drawing};
use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
use windows::Storage::Streams::{DataReader, DataWriter, InMemoryRandomAccessStream};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};

pub(super) fn render(req: &Request, bytes: &[u8]) -> Result<Output> {
    match req.ext.as_str() {
        "pdf" | "ai" => {
            if !bytes[..bytes.len().min(1024)]
                .windows(5)
                .any(|s| s == b"%PDF-")
            {
                return Err("No compatible PDF content".into());
            }
            page(req, bytes)
        }
        "dwg" | "dxf" | "dwf" => {
            if req.ext == "dwf"
                && let Some(output) = dwf_preview(req, bytes)?
            {
                return Ok(output);
            }
            // Hairlines in technical drawings may disappear entirely if the PDF
            // engine draws directly into a tiny navigation thumbnail.
            let mut raster = req.clone();
            raster.thumbnail = req.thumbnail.map(|n| n.max(640));
            warmup_runtime();
            let result = cad_pdf(&req.ext, bytes).and_then(|data| page(&raster, &data));
            match result {
                Ok(mut image)
                    if image
                        .pixels
                        .pixels()
                        .any(|p| p[0].min(p[1]).min(p[2]) < 248) =>
                {
                    if let Some(limit) = req.thumbnail.filter(|&n| n < 640) {
                        let (w, h) = image.pixels.dimensions();
                        let factor = limit.max(1) as f32 / w.max(h) as f32;
                        image.pixels = image::imageops::resize(
                            &image.pixels,
                            (w as f32 * factor).round().max(1.) as u32,
                            (h as f32 * factor).round().max(1.) as u32,
                            image::imageops::FilterType::Triangle,
                        );
                    }
                    Ok(image)
                }
                _ if req.ext == "dwg" => embedded_dwg(req, bytes),
                Err(e) => Err(e),
                _ => Err("No visible drawing".into()),
            }
        }
        _ => Err("Unsupported preview format".into()),
    }
}

pub(super) fn cad_pdf(ext: &str, bytes: &[u8]) -> Result<Vec<u8>> {
    cad_pdf_sheets(ext, bytes).map(|(pdf, _)| pdf)
}

/// Sheet rectangles in overview page coordinates travel with the converted
/// document so deep-zoom regions can reuse the smaller per-sheet streams.
pub(super) fn cad_pdf_sheets(ext: &str, bytes: &[u8]) -> Result<(Vec<u8>, Vec<[f32; 4]>)> {
    let options = dwgpdf::ConversionOptions {
        min_line_width_pt: 0.32,
        export_layers: false,
        ..Default::default()
    };
    match ext {
        "dwf"
            if bytes.starts_with(b"(DWF V")
                || (bytes.starts_with(b"PK\x03\x04")
                    && bytes.windows(12).any(|c| c == b"manifest.xml")) =>
        {
            dwgpdf::convert_dwf_to_pdf(bytes, &options)
                .map(|pdf| (pdf, Vec::new()))
                .map_err(|e| e.to_string())
        }
        "dwg" if bytes.starts_with(b"AC10") => drawing(bytes, options),
        "dxf"
            if bytes.starts_with(b"AutoCAD Binary DXF")
                || bytes.windows(7).any(|w| w == b"SECTION") =>
        {
            drawing(bytes, options)
        }
        _ => Err("Unsupported CAD header".into()),
    }
}

// Older DWGs may contain only a usable thumbnail. Read the bounded preview
// directory, never scan arbitrary drawing data for image signatures.
fn embedded_dwg(req: &Request, bytes: &[u8]) -> Result<Output> {
    let bad = "No readable DWG preview";
    if !bytes.starts_with(b"AC10") || req.view.page != 0 {
        return Err(bad.into());
    }
    let number = |pos: usize| -> Result<usize> {
        Ok(u32::from_le_bytes(bytes.get(pos..pos + 4).ok_or(bad)?.try_into().unwrap()) as usize)
    };
    let start = number(13)?;
    const MARKER: &[u8] = &[
        0x1f, 0x25, 0x6d, 0x07, 0xd4, 0x36, 0x28, 0x28, 0x9d, 0x57, 0xca, 0x3f, 0x9d, 0x44, 0x10,
        0x2b,
    ];
    if bytes.get(start..start + 16) != Some(MARKER) {
        return Err(bad.into());
    }
    let count = *bytes.get(start + 20).ok_or(bad)? as usize;
    for i in 0..count.min(32) {
        let p = start + 21 + i * 9;
        let kind = *bytes.get(p).ok_or(bad)?;
        if !matches!(kind, 2 | 6) {
            continue;
        }
        let pos = number(p + 1)?;
        let size = number(p + 5)?;
        if size > 16 * 1024 * 1024 {
            continue;
        }
        let data = bytes
            .get(pos..pos.checked_add(size).ok_or(bad)?)
            .ok_or(bad)?;
        let mut bmp = Vec::new();
        let data = if kind == 2 && data.len() >= 40 && data.starts_with(&40u32.to_le_bytes()) {
            let bits = u16::from_le_bytes([data[14], data[15]]);
            let colors = number(pos + 32)?;
            let palette = if colors == 0 && bits <= 8 {
                1usize << bits
            } else {
                colors
            };
            if palette > 256 {
                continue;
            }
            bmp.extend_from_slice(b"BM");
            bmp.extend_from_slice(&((size + 14) as u32).to_le_bytes());
            bmp.extend_from_slice(&[0; 4]);
            bmp.extend_from_slice(&((54 + 4 * palette) as u32).to_le_bytes());
            bmp.extend_from_slice(data);
            &bmp
        } else if data.starts_with(b"\x89PNG\r\n\x1a\n") {
            data
        } else {
            continue;
        };
        return embedded(req, data, 1);
    }
    Err(bad.into())
}

// Some DWF packages have no 2D sheets. Use only images explicitly listed
// as previews in the manifest; a model's largest JPEG is often a texture.
pub(super) fn dwf_preview(req: &Request, bytes: &[u8]) -> Result<Option<Output>> {
    use resvg::usvg::roxmltree;
    use std::io::{Cursor, Read};
    if !bytes.starts_with(b"PK\x03\x04") && !bytes.starts_with(b"(DWF V") {
        return Err("Invalid DWF".into());
    }
    if !bytes.windows(4).any(|b| b == b"PK\x05\x06") {
        return Ok(None);
    }
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| e.to_string())?;
    if archive.len() > 16_384
        || archive
            .decompressed_size()
            .is_none_or(|n| n > 512 * 1024 * 1024)
    {
        return Err("DWF exceeds expansion limit".into());
    }
    let mut manifest = None;
    let mut sheets = false;
    for (i, file) in archive.file_names().enumerate() {
        let name = file.map_err(|e| e.to_string())?.to_ascii_lowercase();
        if name == "manifest.xml" {
            manifest = Some(i)
        }
        if name.ends_with(".w2d") {
            sheets = true
        }
    }
    let index = manifest.ok_or("Missing DWF manifest")?;
    if sheets {
        return Ok(None);
    }
    let mut xml = String::new();
    archive
        .by_index(index)
        .map_err(|e| e.to_string())?
        .take(4_194_305)
        .read_to_string(&mut xml)
        .map_err(|e| e.to_string())?;
    if xml.len() > 4_194_304 {
        return Err("Oversized DWF manifest".into());
    }
    let doc = roxmltree::Document::parse_with_options(
        &xml,
        roxmltree::ParsingOptions {
            nodes_limit: 100_000,
            allow_dtd: false,
            ..Default::default()
        },
    )
    .map_err(|e| e.to_string())?;
    let previews: Vec<_> = doc
        .descendants()
        .filter_map(|node| {
            let attr = |name: &str| {
                node.attributes()
                    .find(|a| a.name().eq_ignore_ascii_case(name))
                    .map(|a| a.value())
            };
            let role = attr("role")?;
            (role.eq_ignore_ascii_case("thumbnail") || role.eq_ignore_ascii_case("preview"))
                .then(|| attr("href"))?
        })
        .collect();
    let pages = previews.len() as u32;
    let href = previews[req.page(pages)? as usize].replace('\\', "/");
    let i = archive
        .file_names()
        .position(|n| n.is_ok_and(|s| s.replace('\\', "/").eq_ignore_ascii_case(&href)))
        .ok_or("Missing DWF preview")?;
    let mut data = Vec::new();
    archive
        .by_index(i)
        .map_err(|e| e.to_string())?
        .take(16_777_217)
        .read_to_end(&mut data)
        .map_err(|e| e.to_string())?;
    if data.len() > 16_777_216
        || !(data.starts_with(&[0xff, 0xd8]) || data.starts_with(b"\x89PNG\r\n\x1a\n"))
    {
        return Err("Invalid embedded DWF preview".into());
    }
    embedded(req, &data, pages).map(Some)
}

fn embedded(req: &Request, data: &[u8], pages: u32) -> Result<Output> {
    let reader = image::ImageReader::new(std::io::Cursor::new(data))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let (w, h) = reader.into_dimensions().map_err(|e| e.to_string())?;
    if w == 0 || h == 0 || w.max(h) > 32768 || w as u64 * h as u64 > 40_000_000 {
        return Err("Invalid embedded size".into());
    }
    let pic = image::load_from_memory(data)
        .map_err(|e| e.to_string())?
        .into_rgba8();
    let side = w.max(h).min(req.max_side());
    let size = |s: u32| ((w * s / w.max(h)).max(1), (h * s / w.max(h)).max(1));
    let logical = size(side);
    let (w, h) = size(req.thumbnail.unwrap_or(side).clamp(1, side));
    let mut image = Output::page(
        image::imageops::resize(&pic, w, h, image::imageops::FilterType::Triangle),
        logical,
        pages,
    );
    image.embedded = true;
    Ok(image)
}

struct Runtime;
impl Drop for Runtime {
    fn drop(&mut self) {
        // SAFETY: balanced on this thread after all WinRT objects have dropped.
        unsafe { RoUninitialize() }
    }
}

/// Smallest valid one-page document, assembled with correct offsets at
/// runtime so no binary fixture is needed. Rendering it once pays the
/// one-time Windows PDF pipeline initialization (font factory, rasterizer,
/// encoder lookup) that otherwise lands on the first real page.
fn blank_pdf() -> Vec<u8> {
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 8 8] >>",
    ];
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (index, body) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n{}\nendobj\n", index + 1, body).as_bytes());
    }
    let xref = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
    pdf.extend_from_slice(b"0000000000 65535 f \n");
    for offset in offsets {
        pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n",
            objects.len() + 1,
            xref
        )
        .as_bytes(),
    );
    pdf
}

/// Pay the one-time PDF pipeline cost on a background thread so it overlaps
/// with CAD conversion or input transfer. The thread creates and drops its
/// own document, so no WinRT object ever crosses a thread boundary. Anything
/// failing here is harmless: the first real render simply pays the cost
/// itself, exactly as before.
pub(super) fn warmup_runtime() {
    // At most one warmup thread per process. A burst of thumbnails must not
    // pile up copies of the same initialization work.
    static ONCE: std::sync::Once = std::sync::Once::new();
    if ONCE.is_completed() {
        return;
    }
    let mut spawned = false;
    ONCE.call_once(|| spawned = true);
    if !spawned {
        return;
    }
    std::thread::spawn(|| {
        let bytes = blank_pdf();
        let done = Document::open(&bytes).ok().and_then(|doc| {
            let page = doc.doc.GetPage(0).ok()?;
            let options = PdfPageRenderOptions::new().ok()?;
            options.SetDestinationWidth(8).ok()?;
            options.SetDestinationHeight(8).ok()?;
            let output = InMemoryRandomAccessStream::new().ok()?;
            page.RenderWithOptionsToStreamAsync(&output, &options)
                .ok()?
                .join()
                .ok()?;
            page.Close().ok()
        });
        if std::env::var_os("SIV_PERF").is_some() {
            eprintln!(
                "[perf] warmup {}",
                if done.is_some() { "done" } else { "skipped" }
            );
        }
    });
}

pub(super) struct Document {
    doc: PdfDocument,
    sheets: Vec<[f32; 4]>,
    _input: InMemoryRandomAccessStream,
    _runtime: Runtime,
}

fn page(req: &Request, bytes: &[u8]) -> Result<Output> {
    let doc = Document::open(bytes)?;
    // BMP skips PNG compression in the Windows renderer and the matching slow
    // decoder here. Both encodings are lossless; PNG remains as a fallback.
    doc.draw(req, true).or_else(|_| doc.draw(req, false))
}
impl Document {
    pub(super) fn open(bytes: &[u8]) -> Result<Self> {
        if !(12..=MAX_INPUT).contains(&(bytes.len() as u64)) {
            return Err("Invalid PDF length".into());
        }
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(|e| e.to_string())?;
        Self::load(bytes, Runtime).map_err(|e| e.to_string())
    }
    pub(super) fn set_sheet_frames(&mut self, sheets: Vec<[f32; 4]>) {
        self.sheets = sheets;
    }
    fn load(bytes: &[u8], runtime: Runtime) -> windows::core::Result<Self> {
        let bad = || windows::core::Error::from(windows::Win32::Foundation::E_INVALIDARG);
        let input = InMemoryRandomAccessStream::new()?;
        let writer = DataWriter::CreateDataWriter(&input)?;
        writer.WriteBytes(bytes)?;
        if writer.StoreAsync()?.join()? != bytes.len() as u32 {
            return Err(bad());
        }
        writer.DetachStream()?;
        input.Seek(0)?;
        let t = std::time::Instant::now();
        let doc = PdfDocument::LoadFromStreamAsync(&input)?.join()?;
        if std::env::var_os("SIV_PERF").is_some() {
            eprintln!(
                "[perf] winrt-parse {:.1}ms",
                t.elapsed().as_secs_f64() * 1000.
            );
        }
        Ok(Self {
            doc,
            sheets: Vec::new(),
            _input: input,
            _runtime: runtime,
        })
    }
    pub(super) fn draw(&self, req: &Request, fast: bool) -> Result<Output> {
        self.draw_region(req, fast, None)
    }
    pub(super) fn draw_region(
        &self,
        req: &Request,
        fast: bool,
        region: Option<super::Region>,
    ) -> Result<Output> {
        self.draw_interruptible(req, fast, region, None)
    }
    pub(super) fn draw_interruptible(
        &self,
        req: &Request,
        fast: bool,
        region: Option<super::Region>,
        cancel: Option<&crossbeam_channel::Receiver<()>>,
    ) -> Result<Output> {
        if cancel.is_some_and(|rx| !rx.is_empty()) {
            return Err("Cancelled".into());
        }
        let (buf, logical, pages, dims) = self
            .raster(req, fast, region, cancel)
            .map_err(|e| e.to_string())?;
        if cancel.is_some_and(|rx| !rx.is_empty()) {
            return Err("Cancelled".into());
        }
        let format = if fast {
            image::ImageFormat::Bmp
        } else {
            image::ImageFormat::Png
        };
        let t = std::time::Instant::now();
        // WIC emits uncompressed bitmaps for interactive reads. Parsing the
        // bitfields directly is a single strided swizzle; the generic image
        // decoder probes and branches per row and per pixel instead.
        let pixels = if fast && let Some(pixels) = bmp_rgba(&buf, dims) {
            pixels
        } else {
            image::load_from_memory_with_format(&buf, format)
                .map_err(|e| e.to_string())?
                .into_rgba8()
        };
        if std::env::var_os("SIV_PERF").is_some() {
            eprintln!(
                "[perf] decode-{format:?} {:.1}ms",
                t.elapsed().as_secs_f64() * 1000.
            );
        }
        if pixels.dimensions() != dims {
            return Err("Unexpected PDF page dimensions".into());
        }
        Ok(Output::page(pixels, logical, pages))
    }
    fn raster(
        &self,
        req: &Request,
        fast: bool,
        region: Option<super::Region>,
        cancel: Option<&crossbeam_channel::Receiver<()>>,
    ) -> windows::core::Result<Raster> {
        let bad = || windows::core::Error::from(windows::Win32::Foundation::E_INVALIDARG);
        let doc = &self.doc;
        let pages = doc.PageCount()?;
        let index = req.page(pages).map_err(|_| bad())?;
        let mut page = doc.GetPage(index)?;
        let size = page.Size()?;
        // Sheet pages carry nonzero-origin crop boxes, and WinRT anchors
        // their user space at the crop corner: a source rectangle in
        // overview coordinates then selects a window offset by that corner,
        // so rerouted renders subtract it again.
        let mut crop_shift = (0.0f32, 0.0f32);
        // A deep-zoom region on the overview that lies fully inside one sheet
        // frame rasterizes identically from either page: both streams place
        // the same entities in the same coordinates, and the sheet stream
        // holds every entity intersecting its frame. The sheet stream is far
        // smaller, though, so re-parsing it costs a fraction of the full
        // model stream. Regions straddling frame borders still render from
        // the overview. The source rectangle always follows the overview's
        // size because the millionths are defined against that page,
        // regardless of which page draws them.
        if index == 0
            && !self.sheets.is_empty()
            && let Some(area) = region.filter(|area| area.valid())
        {
            let [x, y, r, b, ..] = area.0;
            let scale = |n: u32, extent: f32| extent * n as f32 / 1_000_000.;
            let (x0, y0) = (scale(x, size.Width), scale(y, size.Height));
            let (x1, y1) = (scale(r, size.Width), scale(b, size.Height));
            // MediaBox coordinates are PDF points while the render rectangle
            // uses the 96 DPI pixel space WinRT reports in Page.Size. One
            // point is exactly 4/3 pixels at that resolution. The millionths
            // measure down from the page top while the frame rectangles use
            // the bottom-up user space, so the frames are flipped into the
            // same top-down space before comparing.
            let pt = 96.0 / 72.0;
            // Every entry is one generated sheet view. The overview itself is
            // page zero, so sheet rectangles start at page one.
            for (offset, frame) in self.sheets.iter().enumerate() {
                let (fx0, fx1) = (frame[0] * pt, frame[2] * pt);
                let (fy0, fy1) = (size.Height - frame[3] * pt, size.Height - frame[1] * pt);
                // The sheet stream only holds entities touching its frame, so the
                // test errs on the strict side: a region hugging the border
                // falls back to the overview rather than risk losing ink.
                if x0 >= fx0 + 0.01 && y0 >= fy0 + 0.01 && x1 <= fx1 - 0.01 && y1 <= fy1 - 0.01 {
                    let alternate = doc.GetPage(offset as u32 + 1)?;
                    page.Close()?;
                    page = alternate;
                    // WinRT anchors a nonzero-origin crop at its own corner,
                    // so the source rectangle shifts by the crop origin in x
                    // and by the crop's top margin in the top-down y axis.
                    crop_shift = (frame[0] * pt, size.Height - frame[3] * pt);
                    if std::env::var_os("SIV_PERF").is_some() {
                        eprintln!("[perf] rerouted region to sheet {}", offset + 2);
                    }
                    break;
                }
            }
        }
        let (logical, (w, h)) = req
            .size(size.Width.into(), size.Height.into())
            .map_err(|_| bad())?;
        let opts = PdfPageRenderOptions::new()?;
        let (logical, (w, h)) = if let Some(area) = region {
            if !area.valid() {
                return Err(bad());
            }
            let [x, y, r, b, w, h] = area.0;
            let fx = |n: u32| size.Width * n as f32 / 1_000_000.;
            let fy = |n: u32| size.Height * n as f32 / 1_000_000.;
            opts.SetSourceRect(windows::Foundation::Rect {
                X: (fx(x) - crop_shift.0).max(0.0),
                Y: (fy(y) - crop_shift.1).max(0.0),
                // Avoid subtracting nearly equal page coordinates at deep zoom.
                Width: fx(r - x),
                Height: fy(b - y),
            })?;
            ((w, h), (w, h))
        } else {
            (logical, (w, h))
        };
        opts.SetDestinationWidth(w)?;
        opts.SetDestinationHeight(h)?;
        opts.SetIsIgnoringHighContrast(true)?;
        // CLSID_WICBmpEncoder avoids PNG compression during interactive reading.
        if fast {
            opts.SetBitmapEncoderId(windows::core::GUID::from_u128(
                0x69be8bb4_d66d_47c8_865a_ed1589433782,
            ))?;
        }
        let output = InMemoryRandomAccessStream::new()?;
        let t = std::time::Instant::now();
        let render = page.RenderWithOptionsToStreamAsync(&output, &opts)?;
        if let Some(cancel) = cancel {
            let (tx, finished) = crossbeam_channel::bounded(1);
            render.when(move |result| {
                let _ = tx.send(result);
            })?;
            // Inspect readiness without consuming the signal. A closed sender
            // means the input was pipelined or closed, not a cancellation.
            let mut select = crossbeam_channel::Select::new();
            select.recv(&finished);
            let interrupted = select.recv(cancel);
            if select.ready() == interrupted && !cancel.is_empty() {
                let _ = render.Cancel();
            }
            let result = finished.recv().map_err(|_| bad())?;
            if !cancel.is_empty() {
                page.Close()?;
                return Err(bad());
            }
            result?;
        } else {
            render.join()?;
        }
        if std::env::var_os("SIV_PERF").is_some() {
            eprintln!(
                "[perf] winrt-render {:.1}ms",
                t.elapsed().as_secs_f64() * 1000.
            );
        }
        page.Close()?;
        let n = output.Size()?;
        if n == 0 || n > 80 * 1024 * 1024 {
            return Err(bad());
        }
        output.Seek(0)?;
        let reader = DataReader::CreateDataReader(&output)?;
        if reader.LoadAsync(n as u32)?.join()? != n as u32 {
            return Err(bad());
        }
        let mut buf = vec![0; n as usize];
        reader.ReadBytes(&mut buf)?;
        // Drop the encoded copy before decoding so a high-resolution bitmap
        // never exists three times at once inside the memory-capped helper.
        drop(reader);
        drop(output);
        Ok((buf, logical, pages, (w, h)))
    }
}
#[test]
fn bmp_rejects_invalid_planes_and_overlapping_masks() {
    let mut bmp = [0u8; 70];
    bmp[..2].copy_from_slice(b"BM");
    for (at, value) in [
        (10, 66u32),
        (14, 40),
        (18, 1),
        (22, 1),
        (26, 0x0020_0001),
        (30, 3),
        (54, 0x00ff_0000),
        (58, 0x0000_ff00),
        (62, 0x0000_00ff),
    ] {
        bmp[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    bmp[66..].copy_from_slice(&[10, 20, 30, 0]);
    let decode = |b: &[u8]| bmp_rgba(b, (1, 1));
    assert_eq!(decode(&bmp).unwrap().as_raw(), &[30, 20, 10, 255]);
    assert!(decode(&bmp[..69]).is_none());
    for (at, value) in [(26, 2), (10, 54), (14, 56)] {
        let mut bad = bmp;
        bad[at] = value;
        assert!(decode(&bad).is_none());
    }
}

/// Decode the uncompressed bitmaps WIC produces for interactive PDF reads.
/// Returns `None` for anything else so the caller can fall back to the
/// general image decoder. Memory layout is derived from the bitfield masks
/// exactly like the image crate does: a missing alpha mask means opaque.
fn bmp_rgba(buf: &[u8], dims: (u32, u32)) -> Option<image::RgbaImage> {
    if buf.len() < 54 || &buf[..2] != b"BM" {
        return None;
    }
    let u32le = |o: usize| -> Option<u32> {
        u32::from_le_bytes(buf.get(o..o + 4)?.try_into().ok()?).into()
    };
    let data_off = u32le(10)? as usize;
    let dib_size = u32le(14)?;
    if dib_size < 40 || 14usize.checked_add(dib_size as usize)? > data_off {
        return None;
    }
    let width = i32::from_le_bytes(buf.get(18..22)?.try_into().ok()?);
    let height = i32::from_le_bytes(buf.get(22..26)?.try_into().ok()?);
    let planes = u16::from_le_bytes(buf.get(26..28)?.try_into().ok()?);
    let bpp = u16::from_le_bytes(buf.get(28..30)?.try_into().ok()?);
    let compression = u32le(30)?;
    if planes != 1 {
        return None;
    }
    if width <= 0 || height == 0 || height == i32::MIN {
        return None;
    }
    let (w, h) = (width as u32, height.unsigned_abs());
    if (w, h) != dims || compression > 3 {
        return None;
    }
    // Only the canonical byte layout B,G,R[,A] in memory has a fast path.
    // BI_RGB implies exactly that layout with opaque padding; BI_BITFIELDS
    // must declare those very masks to use this copy loop.
    let with_alpha = match (compression, bpp) {
        (0, 32) => false,
        (0, 24) => false,
        (3, 32) => {
            let masks_at = 14 + 40;
            // The masks live inside the header for BITMAPV4+ or in the gap
            // before pixel data otherwise. Never let pixel bytes masquerade
            // as masks when the header declares no room for them.
            if dib_size < 52 && data_off < masks_at + 12 {
                return None;
            }
            let r = u32le(masks_at)?;
            let g = u32le(masks_at + 4)?;
            let b = u32le(masks_at + 8)?;
            if (r, g, b) != (0x00FF_0000, 0x0000_FF00, 0x0000_00FF) {
                return None;
            }
            if dib_size >= 56 || data_off >= masks_at + 16 {
                match u32le(masks_at + 12)? {
                    0xFF00_0000 => true,
                    0 => false,
                    _ => return None,
                }
            } else {
                false
            }
        }
        _ => return None,
    };
    let bytes_per = (bpp / 8) as usize;
    let stride = (w as usize * bytes_per).div_ceil(4) * 4;
    let need =
        data_off.checked_add(stride.checked_mul(h as usize - 1)? + w as usize * bytes_per)?;
    if buf.len() < need {
        return None;
    }
    let mut out = vec![0u8; w as usize * h as usize * 4];
    let bottom_up = height > 0;
    for row in 0..h as usize {
        let src_row = if bottom_up { h as usize - 1 - row } else { row };
        let mut src = data_off + src_row * stride;
        let mut dst = row * w as usize * 4;
        for _ in 0..w {
            out[dst] = buf[src + 2];
            out[dst + 1] = buf[src + 1];
            out[dst + 2] = buf[src];
            out[dst + 3] = if bpp == 32 && with_alpha {
                buf[src + 3]
            } else {
                255
            };
            src += bytes_per;
            dst += 4;
        }
    }
    image::RgbaImage::from_raw(w, h, out)
}

type Raster = (Vec<u8>, (u32, u32), u32, (u32, u32));
