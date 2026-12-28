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

//! Image formats outside the image-rs codec set. Main view and strip share
//! dimension checks, cancellation, and color/alpha conventions.
mod amiga;
mod bitmap;
mod maps;
pub(super) use maps::pfm_preview;
#[cfg(windows)]
mod metafile;
mod network;

use super::assemble::make_image_data;
use crate::loader::{DecodeCancelFlag, DecodedImage, ImageData};
use image::{ImageDecoder, RgbaImage};
use std::io::Cursor;

type Result<T> = std::result::Result<T, String>;
const MIB: u64 = 1 << 20;

fn budget() -> u64 {
    match crate::system_memory::available_memory_mb() {
        0 => 256 * MIB,
        n => (n * MIB / 3).min(512 * MIB),
    }
}

fn dimensions(w: u32, h: u32, working_bytes: u64) -> Result<usize> {
    let n = crate::constants::validate_static_decode_dimensions(w, h)?;
    if n > budget() / working_bytes || w > 65535 || h > 65535 {
        return Err(format!("Image {w}×{h} exceeds the decode budget"));
    }
    Ok(n as usize)
}

fn check(cancel: &DecodeCancelFlag) -> Result<()> {
    crate::loader::check_decode_cancel_str(Some(cancel.as_atomic()))
}

fn take<'a>(src: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    src.split_off(..n)
        .ok_or_else(|| "Unexpected end of image".to_string())
}
fn be16(b: &[u8]) -> u16 {
    u16::from_be_bytes([b[0], b[1]])
}
fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

/// Check a nested stream's own dimensions, even if its enclosing frame is tiny.
fn embedded(
    data: &[u8],
    format: image::ImageFormat,
    expected: Option<(u32, u32)>,
) -> Result<RgbaImage> {
    let mut decoder = image::ImageReader::with_format(Cursor::new(data), format)
        .into_decoder()
        .map_err(|e| e.to_string())?;
    let (w, h) = decoder.dimensions();
    dimensions(w, h, 20)?;
    if expected.is_some_and(|size| size != (w, h)) {
        return Err("Embedded image size disagrees with frame".into());
    }
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(budget() / 2);
    decoder.set_limits(limits).map_err(|e| e.to_string())?;
    image::DynamicImage::from_decoder(decoder)
        .map(|i| i.into_rgba8())
        .map_err(|e| e.to_string())
}

fn picture(data: &[u8]) -> Result<RgbaImage> {
    use oxideav_pict::{self as pict, qtimage::*, quicktime::ImageDescription};
    struct QuickTime;
    impl QuickTimeImageDecoder for QuickTime {
        fn decode_image(
            &mut self,
            desc: &ImageDescription,
            data: &[u8],
        ) -> pict::Result<DecodedQuickTimeImage> {
            let format = match &desc.codec {
                b"jpeg" => image::ImageFormat::Jpeg,
                b"png " => image::ImageFormat::Png,
                _ => return DefaultQuickTimeDecoder::default().decode_image(desc, data),
            };
            let img = embedded(data, format, None).map_err(pict::PictError::InvalidData)?;
            DecodedQuickTimeImage::new(img.width(), img.height(), img.into_raw())
        }
    }
    let info = pict::info(data).map_err(|e| e.to_string())?;
    dimensions(info.width, info.height, 12)?;
    let frame = pict::decode_with_quicktime(data, &pict::DecodeOptions::default(), &mut QuickTime)
        .map_err(|e| e.to_string())?;
    RgbaImage::from_raw(frame.width, frame.height, frame.into_raw())
        .ok_or_else(|| "Invalid PICT raster".into())
}

pub(super) fn signature(b: &[u8]) -> Option<&'static str> {
    match b {
        [138, b'M', b'N', b'G', 13, 10, 26, 10, ..] => Some("mng"),
        [139, b'J', b'N', b'G', 13, 10, 26, 10, ..] => Some("jng"),
        [0x59, 0xa6, 0x6a, 0x95, ..] => Some("ras"),
        _ if b.starts_with(b"FORM") && matches!(b.get(8..12), Some(b"ILBM" | b"PBM ")) => {
            Some("iff")
        }
        _ if b.starts_with(b"PF\n")
            || b.starts_with(b"Pf\n")
            || b.starts_with(b"PF\r\n")
            || b.starts_with(b"Pf\r\n") =>
        {
            Some("pfm")
        }
        _ if b.starts_with(b"PG ML ") || b.starts_with(b"PG LM ") => Some("pgx"),
        _ if b.get(2048..2055) == Some(b"PCD_IPI") => Some("pcd"),
        #[cfg(windows)]
        _ if b.starts_with(b"\xd7\xcd\xc6\x9a") => Some("wmf"),
        #[cfg(windows)]
        _ if b.starts_with(b"\x01\0\0\0") && b.get(40..44) == Some(b" EMF") => Some("emf"),
        _ => None,
    }
}

pub(super) fn use_standard_loader(ext: &str, data: &[u8]) -> bool {
    // A non-placeable WMF can start with the same bytes as a cursor.
    !matches!(ext, "wmf" | "emf")
        && signature(data).is_none()
        && (image::guess_format(data).is_ok()
            || super::jpeg2000::matches(data)
            || super::svg::looks_like_xml(data))
}

pub(super) fn decode(
    hint: &str,
    data: &[u8],
    cancel: &DecodeCancelFlag,
    first_only: bool,
) -> Result<ImageData> {
    check(cancel)?;
    let ext = signature(data).unwrap_or(hint);
    if data.len() as u64 > 512 * MIB || (ext != "pfm" && data.len() as u64 > 128 * MIB) {
        return Err(format!("{ext} input exceeds decode budget"));
    }
    let rgba = match ext {
        "pfm" => return maps::pfm(data, cancel),
        "pgx" => maps::pgx(data, cancel)?,
        "pct" | "pict" => picture(data)?,
        "ras" => bitmap::sun(data, cancel)?,
        "cut" => bitmap::cut(data, cancel)?,
        "pcd" => bitmap::photo_cd(data)?,
        "g3" => bitmap::fax(data, cancel)?,
        "iff" | "lbm" => amiga::iff(data, cancel)?,
        "koa" => amiga::koala(data)?,
        "mng" | "jng" => return network::decode(data, cancel, first_only),
        #[cfg(windows)]
        "wmf" | "emf" => metafile::render(data)?,
        _ => return Err(format!("Unsupported image format: {ext}")),
    };
    check(cancel)?;
    Ok(still(rgba))
}

fn still(img: RgbaImage) -> ImageData {
    make_image_data(DecodedImage::new(img.width(), img.height(), img.into_raw()))
}
