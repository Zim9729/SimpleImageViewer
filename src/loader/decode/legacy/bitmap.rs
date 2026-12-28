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

//! Sun Raster, Dr. Halo, Kodak Photo CD, and raw CCITT T.4 fax lines.
use super::{DecodeCancelFlag, Result, be32, check, dimensions, take};
use image::{Rgba, RgbaImage};

fn gray(g: u8) -> Rgba<u8> {
    Rgba([g, g, g, 255])
}

pub(super) fn sun(mut src: &[u8], cancel: &DecodeCancelFlag) -> Result<RgbaImage> {
    let header = take(&mut src, 32)?;
    let [magic, w, h, depth, len, kind, map_type, map_len] =
        std::array::from_fn(|i| be32(&header[4 * i..]));
    if magic != 0x59a66a95
        || !matches!(depth, 1 | 8 | 24 | 32)
        || kind > 3
        || map_type > 1
        || (map_type == 0 && map_len != 0)
        || map_len > 768
        || map_len % 3 != 0
    {
        return Err("Unsupported Sun Raster header".into());
    }
    dimensions(w, h, 12)?;
    let map = take(&mut src, map_len as usize)?;
    let colors = map.len() / 3;
    let stride = (w as usize * depth as usize).div_ceil(16) * 2;
    let size = stride
        .checked_mul(h as usize)
        .ok_or("Sun Raster size overflow")?;
    if len != 0 {
        src = take(&mut src, len as usize)?;
    }
    // Sun RLE can cross row boundaries. 80 00 encodes a literal 80.
    let mut unpacked = Vec::new();
    let rows = if kind == 2 {
        unpacked
            .try_reserve_exact(size)
            .map_err(|e| e.to_string())?;
        while unpacked.len() < size {
            if unpacked.len() & 0xffff == 0 {
                check(cancel)?
            }
            let b = take(&mut src, 1)?[0];
            if b != 128 {
                unpacked.push(b);
                continue;
            }
            let count = take(&mut src, 1)?[0] as usize;
            if count == 0 {
                unpacked.push(128);
                continue;
            }
            let end = unpacked.len() + count + 1;
            if end > size {
                return Err("Sun Raster run exceeds image".into());
            }
            unpacked.resize(end, take(&mut src, 1)?[0]);
        }
        unpacked.as_slice()
    } else {
        take(&mut src, size)?
    };
    let mut img = RgbaImage::new(w, h);
    for (out, row) in img.rows_mut().zip(rows.chunks_exact(stride)) {
        check(cancel)?;
        for (x, pixel) in out.enumerate() {
            if depth <= 8 {
                let n = if depth == 1 {
                    (row[x / 8] >> (7 - x % 8)) & 1
                } else {
                    row[x]
                };
                let i = n as usize;
                *pixel = if colors == 0 {
                    gray(if depth == 1 { (1 - n) * 255 } else { n })
                } else if i < colors {
                    Rgba([map[i], map[i + colors], map[i + 2 * colors], 255])
                } else {
                    return Err("Sun Raster palette index out of range".into());
                };
            } else {
                // 32 bpp has an unused leading byte. RT_FORMAT_RGB reverses the default BGR.
                let pos = (x + 1) * (depth as usize / 8) - 3;
                let [r, g, b] = [row[pos], row[pos + 1], row[pos + 2]];
                *pixel = if kind == 3 {
                    Rgba([r, g, b, 255])
                } else {
                    Rgba([b, g, r, 255])
                };
            }
        }
    }
    Ok(img)
}

pub(super) fn cut(mut data: &[u8], cancel: &DecodeCancelFlag) -> Result<RgbaImage> {
    let hdr = take(&mut data, 6)?;
    let w = u16::from_le_bytes([hdr[0], hdr[1]]) as u32;
    let h = u16::from_le_bytes([hdr[2], hdr[3]]) as u32;
    dimensions(w, h, 8)?;
    if hdr[4..] != [0, 0] || data.len() < h as usize * 4 {
        return Err("Invalid CUT header".into());
    }
    let mut img = RgbaImage::new(w, h);
    let mut row = Vec::with_capacity(w as usize);
    let mut depth = None;
    for out in img.rows_mut() {
        check(cancel)?;
        row.clear();
        let length = u16::from_le_bytes(take(&mut data, 2)?.try_into().unwrap());
        let mut packets = take(&mut data, length as usize)?;
        loop {
            let control = take(&mut packets, 1)?[0];
            let n = (control & 127) as usize;
            if n == 0 {
                break;
            }
            if row.len() + n > w as usize {
                return Err("CUT run exceeds row".into());
            }
            if control < 128 {
                row.extend_from_slice(take(&mut packets, n)?);
            } else {
                row.resize(row.len() + n, take(&mut packets, 1)?[0])
            }
        }
        // CUT doesn't record the bit depth. Infer it once from the first
        // decoded row. With no sidecar palette the indices are grayscale.
        let bits = match (w as usize).checked_div(row.len()) {
            Some(1) => 8,
            Some(2) => 4,
            Some(8) => 1,
            _ => return Err("Invalid CUT depth".into()),
        };
        let per_byte = 8 / bits;
        if row.len() * per_byte != w as usize
            || depth.is_some_and(|d| bits != d)
            || packets.iter().any(|&v| v != 0)
        {
            return Err("Invalid CUT row length".into());
        }
        depth = Some(bits);
        let mask = (1usize << bits) - 1;
        for (x, pixel) in out.enumerate() {
            let shift = (per_byte - 1 - x % per_byte) * bits;
            *pixel = gray((((row[x / per_byte] as usize >> shift) & mask) * 255 / mask) as u8);
        }
    }
    Ok(img)
}

/// Photo CD Base is the largest uncompressed image, stored as two Y rows
/// followed by half-width Cb and Cr rows. Do not expose a smaller thumbnail
/// in place of a truncated Base layer.
pub(super) fn photo_cd(data: &[u8]) -> Result<RgbaImage> {
    if data.get(2048..2055) != Some(b"PCD_IPI") {
        return Err("Not a Kodak Photo CD image".into());
    }
    const WIDTH: usize = 768;
    const HEIGHT: usize = 512;
    let planes = data
        .get(0x30000..0x30000 + WIDTH * HEIGHT * 3 / 2)
        .ok_or("Missing Photo CD Base layer")?;
    let img = RgbaImage::from_fn(WIDTH as u32, HEIGHT as u32, |x, y| {
        let (x, y) = (x as usize, y as usize);
        let row = &planes[(y / 2) * 3 * WIDTH..];
        let luma = row[y % 2 * WIDTH + x] as f32 * 1.3584;
        let cb = row[2 * WIDTH + x / 2] as f32 - 156.0;
        let cr = row[2 * WIDTH + WIDTH / 2 + x / 2] as f32 - 137.0;
        Rgba([
            (luma + 1.8215 * cr).round() as u8,
            (luma - 0.4303 * cb - 0.9271 * cr).round() as u8,
            (luma + 2.2179 * cb).round() as u8,
            255,
        ])
    });
    Ok(match data[0xe02] & 3 {
        1 => image::imageops::rotate270(&img),
        2 => image::imageops::rotate180(&img),
        3 => image::imageops::rotate90(&img),
        _ => img,
    })
}

pub(super) fn fax(data: &[u8], cancel: &DecodeCancelFlag) -> Result<RgbaImage> {
    use fax::decoder::{DecodeStatus, Group3Decoder, pels};
    use std::convert::Infallible;
    if data.len() > 8 * 1024 * 1024 || !data.starts_with(&[0]) {
        return Err("Invalid Group 3 fax".into());
    }
    let mut decoder = Group3Decoder::new(data.iter().copied().map(Ok::<_, Infallible>))
        .map_err(|_| "Missing fax EOL")?;
    let mut pixels = Vec::new();
    let mut width = 0;
    let mut height = 0u32;
    let max_pixels = super::budget() / 8;
    loop {
        check(cancel)?;
        let status = decoder.advance().map_err(|_| "Invalid fax scanline")?;
        let line = decoder.transitions();
        let n = *line.last().ok_or("Empty fax scanline")?;
        if height == 0 {
            width = n
        }
        height += 1;
        if n == 0 || n != width || height > 65535 || u64::from(n) * u64::from(height) > max_pixels {
            return Err("Invalid or oversized Group 3 fax image".into());
        }
        pixels
            .try_reserve(n as usize * 4)
            .map_err(|e| e.to_string())?;
        for color in pels(line, n) {
            pixels.extend_from_slice(&gray(if color == fax::Color::Black { 0 } else { 255 }).0);
        }
        if status == DecodeStatus::End {
            break;
        }
    }
    RgbaImage::from_raw(width as u32, height, pixels).ok_or_else(|| "Invalid fax image".into())
}
