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

//! Portable Float Map (PF/Pf) and the PGX single-component format.
use super::{DecodeCancelFlag, DecodedImage, ImageData, Result, check, dimensions, take};
use crate::hdr::types::{HdrColorSpace, HdrImageBuffer, HdrImageMetadata, HdrPixelFormat};
use image::{Rgba, RgbaImage};

fn header<'a>(src: &mut &'a [u8]) -> Result<&'a str> {
    for _ in 0..32 {
        let len = src
            .iter()
            .take(1024)
            .position(|&b| b == b'\n')
            .ok_or("Missing map header")?;
        let line = std::str::from_utf8(take(src, len + 1)?).map_err(|e| e.to_string())?;
        let line = line.split('#').next().unwrap_or_default().trim();
        if !line.is_empty() {
            return Ok(line);
        }
    }
    Err("Too many map header lines".into())
}
fn number(s: &str) -> Result<u32> {
    s.parse().map_err(|_| "Invalid map header value".into())
}

/// For the strip, sample straight from the mapped rows. This keeps a 4K
/// float image from allocating a second full HDR buffer for a small thumbnail.
fn read_pfm(
    mut src: &[u8],
    cancel: &DecodeCancelFlag,
    max_side: Option<u32>,
) -> Result<(HdrImageBuffer, (u32, u32))> {
    use crate::hdr::tiled::{preview_dimensions, preview_sample_coord};
    if src.len() as u64 > 512 * super::MIB {
        return Err("PFM input exceeds decode budget".into());
    }
    check(cancel)?;
    let channels = match header(&mut src)? {
        "PF" => 3,
        "Pf" => 1,
        _ => return Err("Invalid PFM signature".into()),
    };
    let size = header(&mut src)?
        .split_ascii_whitespace()
        .collect::<Vec<_>>();
    let [w, h] = size.as_slice() else {
        return Err("Invalid PFM dimensions".into());
    };
    let (sw, sh) = (number(w)?, number(h)?);
    let scale = header(&mut src)?
        .parse::<f32>()
        .map_err(|e| e.to_string())?;
    if !scale.is_finite() || scale == 0.0 {
        return Err("Invalid PFM scale".into());
    }
    let pixels = crate::constants::validate_static_decode_dimensions(sw, sh)?;
    let stride = channels * 4;
    let bytes = usize::try_from(pixels * stride as u64).map_err(|_| "PFM byte size overflow")?;
    let data = take(&mut src, bytes)?;
    let (width, height) = max_side.map_or((sw, sh), |n| preview_dimensions(sw, sh, n, n));
    let count = dimensions(width, height, 24)?;
    let mut rgba = Vec::with_capacity(count * 4);
    // The sign of the scale selects byte order. PFM stores the bottom row first.
    for y in 0..height {
        check(cancel)?;
        let sy = sh
            - 1
            - if height == sh {
                y
            } else {
                preview_sample_coord(y, height, sh)
            };
        let row = &data[sy as usize * sw as usize * stride..];
        for x in 0..width {
            let sx = if width == sw {
                x
            } else {
                preview_sample_coord(x, width, sw)
            };
            let start = sx as usize * stride;
            let pixel = &row[start..start + stride];
            let mut v = [0.0; 3];
            for (c, s) in v.iter_mut().zip(pixel.chunks_exact(4)) {
                let b = s.try_into().unwrap();
                let f = if scale < 0.0 {
                    f32::from_le_bytes(b)
                } else {
                    f32::from_be_bytes(b)
                } * scale.abs();
                *c = if f.is_finite() { f } else { 0.0 };
            }
            if channels == 1 {
                v = [v[0]; 3];
            }
            rgba.extend_from_slice(&[v[0], v[1], v[2], 1.0]);
        }
    }
    let hdr = HdrImageBuffer {
        width,
        height,
        format: HdrPixelFormat::Rgba32Float,
        color_space: HdrColorSpace::LinearSrgb,
        metadata: HdrImageMetadata::from_color_space(HdrColorSpace::LinearSrgb),
        rgba_f32: std::sync::Arc::new(rgba),
    };
    Ok((hdr, (sw, sh)))
}

pub(in crate::loader::decode) fn pfm_preview(
    src: &[u8],
    cancel: &DecodeCancelFlag,
    max_side: u32,
) -> Result<(DecodedImage, (u32, u32))> {
    let (hdr, size) = read_pfm(src, cancel, Some(max_side))?;
    let rgba = crate::loader::hdr_fallback::hdr_to_directory_tree_strip_sdr_rgba8(&hdr)?;
    Ok((DecodedImage::new(hdr.width, hdr.height, rgba), size))
}

pub(super) fn pfm(src: &[u8], cancel: &DecodeCancelFlag) -> Result<ImageData> {
    let (hdr, (width, height)) = read_pfm(src, cancel, None)?;
    let fallback = DecodedImage::from_hdr_sdr_fallback(
        width,
        height,
        crate::loader::hdr_sdr_fallback_rgba8_or_placeholder(&hdr)?,
    );
    Ok(super::super::assemble::make_hdr_image_data(hdr, fallback))
}

pub(super) fn pgx(mut src: &[u8], cancel: &DecodeCancelFlag) -> Result<RgbaImage> {
    let header = header(&mut src)?;
    let mut words = header.split_ascii_whitespace();
    if words.next() != Some("PG") {
        return Err("Invalid PGX signature".into());
    }
    let little = match words.next() {
        Some("LM") => true,
        Some("ML") => false,
        _ => return Err("Unknown PGX byte order".into()),
    };
    let sign = words.next().ok_or("Missing PGX precision")?;
    let signed = sign.starts_with('-');
    let precision = if matches!(sign, "+" | "-") {
        words.next().unwrap_or_default()
    } else {
        sign.trim_start_matches(['+', '-'])
    };
    let bits = number(precision)?;
    let w = number(words.next().unwrap_or_default())?;
    let h = number(words.next().unwrap_or_default())?;
    if !(1..=32).contains(&bits) || words.next().is_some() {
        return Err("Invalid PGX header".into());
    }
    let stride = match bits {
        1..=8 => 1,
        9..=16 => 2,
        _ => 4,
    };
    let count = dimensions(w, h, 8)?;
    let data = take(&mut src, count * stride)?;
    let mask = (1u64 << bits) - 1;
    let bias = if signed { 1u64 << (bits - 1) } else { 0 };
    let mut img = RgbaImage::new(w, h);
    for (row, samples) in img.rows_mut().zip(data.chunks_exact(stride * w as usize)) {
        check(cancel)?;
        for (pixel, s) in row.zip(samples.chunks_exact(stride)) {
            let mut raw = 0u64;
            for (i, &byte) in s.iter().enumerate() {
                let shift = if little { i } else { stride - 1 - i };
                raw |= (byte as u64) << (8 * shift);
            }
            let level = (((raw & mask) ^ bias) * 255 + mask / 2) / mask;
            let g = level as u8;
            *pixel = Rgba([g, g, g, 255]);
        }
    }
    Ok(img)
}
