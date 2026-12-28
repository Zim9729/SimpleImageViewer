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

//! Amiga IFF bitmap forms and C64 Koala multicolor bitmaps.
use super::{DecodeCancelFlag, Result, be16, be32, check, dimensions, take};
use image::{Rgba, RgbaImage};

/// ByteRun1 packets end at each plane-row boundary, including the pad byte.
fn row(src: &mut &[u8], mut out: &mut [u8], compressed: bool) -> Result<()> {
    if !compressed {
        out.copy_from_slice(take(src, out.len())?);
        return Ok(());
    }
    while !out.is_empty() {
        let tag = take(src, 1)?[0];
        if tag == 128 {
            continue;
        }
        let len = if tag < 128 {
            1 + tag as usize
        } else {
            257 - tag as usize
        };
        let dest = out.split_off_mut(..len).ok_or("ByteRun1 overlong packet")?;
        if tag < 128 {
            dest.copy_from_slice(take(src, len)?)
        } else {
            dest.fill(take(src, 1)?[0])
        }
    }
    Ok(())
}

pub(super) fn iff(mut src: &[u8], cancel: &DecodeCancelFlag) -> Result<RgbaImage> {
    let form = take(&mut src, 8)?;
    if &form[..4] != b"FORM" {
        return Err("Not an IFF FORM".into());
    }
    let mut form = take(&mut src, be32(&form[4..]) as usize)?;
    let chunky = match take(&mut form, 4)? {
        b"ILBM" => false,
        b"PBM " => true,
        _ => return Err("Expected ILBM or PBM bitmap".into()),
    };
    let (mut bmhd, mut body, mut cmap, mut mode) = (None, None, &[][..], 0);
    while !form.is_empty() {
        check(cancel)?;
        let ch = take(&mut form, 8)?;
        let size = be32(&ch[4..]) as usize;
        let data = take(&mut form, size)?;
        match &ch[..4] {
            b"BMHD" if size >= 20 => bmhd = Some(data),
            b"BODY" => body = Some(data),
            b"CMAP" => cmap = data,
            b"CAMG" if size == 4 => mode = be32(data),
            _ => {}
        }
        take(&mut form, size % 2)?;
    }
    let head = bmhd.ok_or("Missing IFF bitmap header")?;
    let mut src = body.ok_or("Missing IFF bitmap body")?;
    let (w, h) = (be16(head) as u32, be16(&head[2..]) as u32);
    let (planes, mask, compression) = (head[8] as usize, head[9], head[10]);
    let transparent = be16(&head[12..]) as usize;
    let ham = mode & 0x800 != 0;
    let ehb = mode & 0x80 != 0;
    if !matches!(planes, 1..=8 | 24 | 32)
        || mask > 2
        || compression > 1
        || (chunky && (planes != 8 || mask == 1))
        || (ham && !matches!(planes, 6 | 8))
        || (ehb && planes != 6)
    {
        return Err("Unsupported IFF planes, masking, or compression".into());
    }
    dimensions(w, h, 10)?;
    let mut palette = [[0u8; 3]; 256];
    let max = (1usize << planes.min(8)) - 1;
    for (i, p) in palette.iter_mut().enumerate().take(max + 1) {
        p.fill((i * 255 / max) as u8)
    }
    for (p, rgb) in palette.iter_mut().zip(cmap.chunks_exact(3)) {
        p.copy_from_slice(rgb)
    }
    if ehb {
        for i in 0..32 {
            palette[i + 32] = palette[i].map(|c| c / 2)
        }
    }
    let stride = if chunky {
        (w as usize).next_multiple_of(2)
    } else {
        (w as usize).div_ceil(16) * 2
    };
    let rows = if chunky {
        1
    } else {
        planes + usize::from(mask == 1)
    };
    let mut line = vec![0u8; stride * rows];
    let mut img = RgbaImage::new(w, h);
    for out in img.rows_mut() {
        check(cancel)?;
        for plane in line.chunks_exact_mut(stride) {
            row(&mut src, plane, compression == 1)?;
        }
        let mut rgb = palette[0];
        for (x, pixel) in out.enumerate() {
            let bit = |plane: usize| (line[plane * stride + x / 8] >> (7 - x % 8)) & 1;
            let mut a = 255;
            if planes >= 24 {
                let channel = |c: usize| (0..8).fold(0, |v, k| v | (bit(c * 8 + k) << k));
                rgb = [channel(0), channel(1), channel(2)];
                if planes == 32 {
                    a = channel(3)
                }
            } else {
                let index = if chunky {
                    line[x] as usize
                } else {
                    (0..planes).fold(0, |v, k| v | ((bit(k) as usize) << k))
                };
                if ham {
                    // HAM6 / HAM8 hold two channels from the preceding pixel.
                    let bits = planes - 2;
                    let control = index >> bits;
                    let value = index & ((1 << bits) - 1);
                    if control == 0 {
                        rgb = palette[value]
                    } else {
                        let c = [0, 2, 0, 1][control];
                        rgb[c] = if bits == 4 {
                            value as u8 * 17
                        } else {
                            (value as u8) << 2 | (rgb[c] & 3)
                        };
                    }
                } else {
                    rgb = palette[index]
                }
                if mask == 2 && transparent == index {
                    a = 0
                }
            }
            if mask == 1 && bit(planes) == 0 {
                a = 0
            }
            *pixel = Rgba([rgb[0], rgb[1], rgb[2], a]);
        }
    }
    Ok(img)
}

/// 40×25 cells, four double-width pixels per byte. Support a raw bitmap
/// or a PRG file with the two-byte load address used by KoalaPainter.
pub(super) fn koala(src: &[u8]) -> Result<RgbaImage> {
    let data = match src.len() {
        10003 => &src[2..],
        10001 => src,
        _ => return Err("Invalid Koala bitmap length".into()),
    };
    const C64: [[u8; 3]; 16] = [
        [0, 0, 0],
        [255, 255, 255],
        [136, 0, 0],
        [170, 255, 238],
        [204, 68, 204],
        [0, 204, 85],
        [0, 0, 170],
        [238, 238, 119],
        [221, 136, 85],
        [102, 68, 0],
        [255, 119, 119],
        [51, 51, 51],
        [119, 119, 119],
        [170, 255, 102],
        [0, 136, 255],
        [187, 187, 187],
    ];
    Ok(RgbaImage::from_fn(320, 200, |x, y| {
        let (x, y) = (x as usize, y as usize);
        let cell = y / 8 * 40 + x / 8;
        let color = data[8000 + cell];
        let code = (data[cell * 8 + y % 8] >> (6 - (x & 6))) & 3;
        let index = match code {
            0 => data[10000],
            1 => color >> 4,
            2 => color,
            _ => data[9000 + cell],
        };
        let [r, g, b] = C64[(index & 15) as usize];
        Rgba([r, g, b, 255])
    }))
}
