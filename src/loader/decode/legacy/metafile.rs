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

//! Windows metafiles rendered into an owned, straight-alpha BGRA surface.
//! Keep the input stream alive until GDI+ has finished playing all records.
use super::{Result, dimensions, take};
use image::RgbaImage;
use windows::Win32::Graphics::GdiPlus as gdip;
use windows::Win32::UI::Shell::SHCreateMemStream;

fn u16le(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}
fn u32le(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

fn validate_emf(mut src: &[u8]) -> Result<()> {
    if src.len() < 88
        || !src.starts_with(&1u32.to_le_bytes())
        || &src[40..44] != b" EMF"
        || u32le(&src[48..]) as usize != src.len()
    {
        return Err("Invalid EMF header".into());
    }
    // Screen display has no use for printer escapes or named profile files.
    for _ in 0..250_000 {
        let h = take(&mut src, 8)?;
        let size = u32le(&h[4..]) as usize;
        let kind = u32le(h);
        if size < 8 || size % 4 != 0 || matches!(kind, 99 | 105 | 106 | 107 | 110 | 112 | 113 | 122)
        {
            return Err("Unsupported EMF record".into());
        }
        take(&mut src, size - 8)?;
        if kind == 14 {
            return if src.is_empty() {
                Ok(())
            } else {
                Err("Data after EMF terminator".into())
            };
        }
    }
    Err("Too many metafile records".into())
}

fn prepare(bytes: &[u8]) -> Result<std::borrow::Cow<'_, [u8]>> {
    if bytes.get(40..44) == Some(b" EMF") && bytes.starts_with(&[1, 0, 0, 0]) {
        validate_emf(bytes)?;
        return Ok(bytes.into());
    }
    let mut src = bytes;
    let placeable = src.starts_with(b"\xd7\xcd\xc6\x9a");
    if placeable && u16le(&take(&mut src, 22)?[14..]) == 0 {
        return Err("Invalid WMF units".into());
    }
    let len = src.len();
    let header = take(&mut src, 18)?;
    if !matches!(u16le(header), 1 | 2)
        || u16le(&header[2..]) != 9
        || u32le(&header[6..]) as u64 * 2 != len as u64
    {
        return Err("Invalid WMF header".into());
    }
    let mut emf = Vec::new();
    let mut origin = (0i16, 0i16);
    let mut extent = None;
    for _ in 0..250_000 {
        let h = take(&mut src, 6)?;
        let words = u32le(h) as usize;
        if words < 3 || words > len / 2 {
            return Err("Invalid WMF record length".into());
        }
        let fields = take(&mut src, words * 2 - 6)?;
        match u16le(&h[4..]) {
            0 if src.is_empty() => {
                // GetWinMetaFileBits embeds an EMF in WMFC comments. Only
                // play the checked EMF, never the enclosing escape commands.
                if !emf.is_empty() {
                    validate_emf(&emf)?;
                    return Ok(emf.into());
                }
                if !placeable && let Some((x, y)) = extent {
                    // Without the optional Aldus header GDI+ substitutes
                    // desktop dimensions. Use the WMF's own logical window.
                    let mut prefix = Vec::with_capacity(22 + bytes.len());
                    let (a, b) = origin;
                    let (r, t) = (
                        a.checked_add(x).ok_or("WMF extent overflow")?,
                        b.checked_add(y).ok_or("WMF extent overflow")?,
                    );
                    let mut checksum = 0;
                    for word in [
                        0xcdd7,
                        0x9ac6,
                        0,
                        a.min(r) as u16,
                        b.min(t) as u16,
                        a.max(r) as u16,
                        b.max(t) as u16,
                        96,
                        0,
                        0,
                    ] {
                        checksum ^= word;
                        prefix.extend_from_slice(&word.to_le_bytes());
                    }
                    prefix.extend_from_slice(&checksum.to_le_bytes());
                    prefix.extend_from_slice(bytes);
                    return Ok(prefix.into());
                }
                return Ok(bytes.into());
            }
            0 => return Err("Data after WMF terminator".into()),
            0x020b if fields.len() == 4 && extent.is_none() => {
                origin = (u16le(&fields[2..]) as i16, u16le(fields) as i16)
            }
            0x020c if fields.len() == 4 && extent.is_none() => {
                let x = u16le(&fields[2..]) as i16;
                let y = u16le(fields) as i16;
                if x != 0 && y != 0 {
                    extent = Some((x, y))
                }
            }
            0x0626 => {
                if fields.len() < 38
                    || u16le(fields) != 15
                    || &fields[4..8] != b"WMFC"
                    || u32le(&fields[8..]) != 1
                {
                    return Err("Unsupported WMF escape".into());
                }
                let n = u32le(&fields[26..]) as usize;
                let left = u32le(&fields[30..]) as usize;
                let total = u32le(&fields[34..]) as usize;
                if n > fields.len() - 38
                    || n == 0
                    || total > bytes.len()
                    || total as u64 != (emf.len() + n) as u64 + left as u64
                {
                    return Err("Inconsistent WMFC chunk".into());
                }
                emf.extend_from_slice(&fields[38..38 + n]);
            }
            _ => {}
        }
    }
    Err("Too many metafile records".into())
}

fn require(status: gdip::Status) -> Result<()> {
    if status == gdip::Ok {
        Ok(())
    } else {
        Err(format!("GDI+ metafile error {}", status.0))
    }
}
struct Image(*mut gdip::GpImage);
impl Drop for Image {
    fn drop(&mut self) {
        // SAFETY: this wrapper exclusively owns one successfully created image.
        unsafe {
            let _ = gdip::GdipDisposeImage(self.0);
        }
    }
}
struct Graphics(*mut gdip::GpGraphics);
impl Drop for Graphics {
    fn drop(&mut self) {
        // SAFETY: graphics is dropped before its destination bitmap.
        unsafe {
            let _ = gdip::GdipDeleteGraphics(self.0);
        }
    }
}

pub(super) fn render(data: &[u8]) -> Result<RgbaImage> {
    let data = prepare(data)?;
    // A single process-lifetime token permits concurrent decode workers.
    static GDIP: std::sync::OnceLock<Result<usize>> = std::sync::OnceLock::new();
    GDIP.get_or_init(|| {
        let mut token = 0;
        let init = gdip::GdiplusStartupInput {
            GdiplusVersion: 1,
            SuppressExternalCodecs: true.into(),
            ..Default::default()
        };
        // SAFETY: valid startup input with GDI+ managing its own background thread.
        unsafe {
            require(gdip::GdiplusStartup(
                &mut token,
                &init,
                std::ptr::null_mut(),
            ))?;
        }
        Ok(token)
    })
    .as_ref()
    .map_err(Clone::clone)?;
    let (mut w, mut h) = (0, 0);
    // SAFETY: SHCreateMemStream copies the bounded slice. The source image
    // borrows the stream. No native pointer escapes this function.
    let stream = unsafe { SHCreateMemStream(Some(&data)) }.ok_or("Cannot read metafile stream")?;
    let src = unsafe {
        let mut meta = std::ptr::null_mut();
        require(gdip::GdipCreateMetafileFromStream(&stream, &mut meta))?;
        let src = Image(meta.cast());
        require(gdip::GdipGetImageWidth(src.0, &mut w))?;
        require(gdip::GdipGetImageHeight(src.0, &mut h))?;
        src
    };
    let count = dimensions(w, h, 16)?;
    let mut pixels = vec![255u8; count * 4];
    // SAFETY: stride and allocation exactly cover the validated canvas.
    // PixelFormat32bppARGB is little-endian BGRA. Both native objects
    // are dropped before the vector is read or moved.
    unsafe {
        let mut bitmap = std::ptr::null_mut();
        require(gdip::GdipCreateBitmapFromScan0(
            w as i32,
            h as i32,
            (w * 4) as i32,
            0x26200a,
            Some(pixels.as_mut_ptr()),
            &mut bitmap,
        ))?;
        let dest = Image(bitmap.cast());
        let mut graphics = std::ptr::null_mut();
        require(gdip::GdipGetImageGraphicsContext(dest.0, &mut graphics))?;
        let g = Graphics(graphics);
        require(gdip::GdipSetSmoothingMode(
            g.0,
            gdip::SmoothingModeAntiAlias,
        ))?;
        require(gdip::GdipDrawImageRectI(
            g.0, src.0, 0, 0, w as i32, h as i32,
        ))?;
    }
    for pixel in pixels.chunks_exact_mut(4) {
        pixel.swap(0, 2)
    }
    RgbaImage::from_raw(w, h, pixels).ok_or_else(|| "Invalid metafile dimensions".into())
}
