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

//! JNG and the PNG/JNG frame subset of MNG. Reuse the project's JPEG
//! and PNG codecs. Never execute MNG loops or follow external resources.
use super::{
    DecodeCancelFlag, ImageData, Result, be16, be32, budget, check, dimensions, embedded, still,
    take,
};
use crate::loader::AnimationFrame;
use image::{ImageFormat, Rgba, RgbaImage};
use std::time::Duration;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
const MNG: &[u8] = b"\x8aMNG\r\n\x1a\n";
const JNG: &[u8] = b"\x8bJNG\r\n\x1a\n";

struct Chunks<'a> {
    bytes: &'a [u8],
    count: u32,
    cancel: &'a DecodeCancelFlag,
}

impl<'a> Chunks<'a> {
    fn next(&mut self) -> Result<(&'a [u8], &'a [u8])> {
        check(self.cancel)?;
        self.count += 1;
        if self.count > 100_000 {
            return Err("Too many network graphics chunks".into());
        }
        let n = be32(take(&mut self.bytes, 4)?) as usize;
        let packet = take(&mut self.bytes, n + 4)?;
        let crc = be32(take(&mut self.bytes, 4)?);
        if crc32fast::hash(packet) != crc {
            return Err("Invalid MNG/JNG chunk checksum".into());
        }
        Ok(packet.split_at(4))
    }
}

fn push(png: &mut Vec<u8>, kind: &[u8], data: &[u8]) {
    png.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = png.len();
    png.extend_from_slice(kind);
    png.extend_from_slice(data);
    let crc = crc32fast::hash(&png[start..]);
    png.extend_from_slice(&crc.to_be_bytes());
}

fn size(h: &[u8]) -> Result<(u32, u32)> {
    if h.len() < 8 {
        return Err("Short network graphics header".into());
    }
    let pair = (be32(h), be32(&h[4..]));
    dimensions(pair.0, pair.1, 24)?;
    Ok(pair)
}

fn jng(chunks: &mut Chunks<'_>, head: &[u8]) -> Result<RgbaImage> {
    let (w, h) = size(head)?;
    if head.len() != 16
        || !matches!(head[8], 8 | 10 | 12 | 14)
        || head[9] != 8
        || head[10] != 8
        || !matches!(head[11], 0 | 8)
    {
        return Err("Unsupported JNG encoding".into());
    }
    let alpha = head[8] >= 12;
    let alpha_png = head[13] == 0;
    if alpha
        && (!matches!(head[12], 1 | 2 | 4 | 8 | 16)
            || !matches!(head[13], 0 | 8)
            || head[14..] != [0, 0])
    {
        return Err("Unsupported JNG alpha channel".into());
    }
    let mut color = Vec::new();
    let mut mask = Vec::new();
    if alpha && alpha_png {
        let mut ihdr = head[..8].to_vec();
        ihdr.extend_from_slice(&[head[12], 0, 0, 0, 0]);
        mask.extend_from_slice(PNG);
        push(&mut mask, b"IHDR", &ihdr);
    }
    loop {
        match chunks.next()? {
            (b"JDAT", v) => color.extend_from_slice(v),
            (b"IDAT", v) if alpha && alpha_png => push(&mut mask, b"IDAT", v),
            (b"JDAA", v) if alpha && !alpha_png => mask.extend_from_slice(v),
            (b"IEND", []) => break,
            (kind, _) if kind[0].is_ascii_lowercase() => {}
            _ => return Err("Unsupported JNG chunk".into()),
        }
    }
    let mut img = embedded(&color, ImageFormat::Jpeg, Some((w, h)))?;
    if alpha {
        let format = if alpha_png {
            push(&mut mask, b"IEND", &[]);
            ImageFormat::Png
        } else {
            ImageFormat::Jpeg
        };
        let a = embedded(&mask, format, Some((w, h)))?;
        for (dst, src) in img.pixels_mut().zip(a.pixels()) {
            dst[3] = src[0];
        }
    }
    Ok(img)
}

fn png_layer(
    chunks: &mut Chunks<'_>,
    head: &[u8],
    palette: &[u8],
    transparency: &[u8],
) -> Result<RgbaImage> {
    let wh = size(head)?;
    if head.len() != 13 {
        return Err("Invalid MNG PNG header".into());
    }
    let mut png = PNG.to_vec();
    push(&mut png, b"IHDR", head);
    loop {
        match chunks.next()? {
            (b"PLTE", []) if !palette.is_empty() => {
                push(&mut png, b"PLTE", palette);
                if !transparency.is_empty() {
                    push(&mut png, b"tRNS", transparency)
                }
            }
            (kind @ (b"IDAT" | b"PLTE" | b"tRNS"), data) => push(&mut png, kind, data),
            (b"IEND", []) => {
                push(&mut png, b"IEND", &[]);
                break;
            }
            (kind, _) if kind[0].is_ascii_lowercase() => {}
            _ => return Err("Unsupported MNG image chunk".into()),
        }
    }
    embedded(&png, ImageFormat::Png, Some(wh))
}

#[derive(Default)]
struct Timing {
    mode: u8,
    ticks: u32,
    delay: u32,
    default_delay: u32,
}
impl Timing {
    fn frame(&mut self, data: &[u8]) -> Result<()> {
        self.delay = self.default_delay;
        let Some((&mode, rest)) = data.split_first() else {
            return Ok(());
        };
        if mode > 4 {
            return Err("Unknown MNG framing mode".into());
        }
        if mode != 0 {
            self.mode = mode
        }
        if rest.is_empty() {
            return Ok(());
        }
        let end = rest
            .iter()
            .position(|&b| b == 0)
            .ok_or("Invalid MNG frame name")?;
        let mut rest = &rest[end + 1..];
        if rest.is_empty() {
            return Ok(());
        }
        let flags = take(&mut rest, 4)?;
        if flags[1..] != [0, 0, 0] || flags[0] > 2 {
            return Err("Unsupported MNG frame control".into());
        }
        if flags[0] != 0 {
            self.delay = be32(take(&mut rest, 4)?);
            if flags[0] == 2 {
                self.default_delay = self.delay
            }
        }
        Ok(())
    }
    fn duration(&self) -> Duration {
        if self.ticks == 0 || self.delay == 0 {
            return Duration::from_millis(100);
        }
        Duration::from_millis(
            ((self.delay as u64 * 1000 + self.ticks as u64 / 2) / self.ticks as u64).max(1),
        )
    }
}

fn mng(chunks: &mut Chunks<'_>, first_only: bool) -> Result<ImageData> {
    let (b"MHDR", head) = chunks.next()? else {
        return Err("Missing MHDR".into());
    };
    if head.len() != 28 {
        return Err("Invalid MHDR".into());
    }
    let (w, h) = size(head)?;
    let mut timing = Timing {
        mode: 1,
        ticks: be32(&head[8..]),
        delay: 1,
        default_delay: 1,
    };
    let mut canvas = RgbaImage::new(w, h);
    let mut frames = Vec::new();
    let mut bg = Rgba([0, 0, 0, 0]);
    let (mut palette, mut trns) = (&[][..], &[][..]);
    let mut pos = (0, 0);
    let mut dirty = false;
    let max_frames = (budget() / (w as u64 * h as u64 * 8)).min(2048) as usize;
    let mut layers = 0;
    let mut layer_pixels = 0u64;
    loop {
        let (kind, v) = chunks.next()?;
        if dirty && matches!(kind, b"FRAM" | b"MEND") {
            if first_only {
                return Ok(still(canvas));
            }
            if frames.len() >= max_frames {
                return Err("MNG animation exceeds memory budget".into());
            }
            frames.push(AnimationFrame::new(
                w,
                h,
                canvas.as_raw().clone(),
                timing.duration(),
            ));
            dirty = false;
        }
        match kind {
            b"FRAM" => timing.frame(v)?,
            b"BACK" if matches!(v.len(), 6 | 7) => {
                if v.get(6) == Some(&1) {
                    bg = Rgba([v[0], v[2], v[4], 255])
                }
            }
            b"DEFI"
                if matches!(v.len(), 2..=4 | 12)
                    && be16(v) == 0
                    && v.get(2).copied().unwrap_or(0) == 0 =>
            {
                pos = if v.len() == 12 {
                    (be32(&v[4..]) as i32 as i64, be32(&v[8..]) as i32 as i64)
                } else {
                    (0, 0)
                };
            }
            b"PLTE" if v.len() <= 768 => palette = v,
            b"tRNS" if v.len() <= 256 => trns = v,
            b"TERM" | b"SAVE" | b"SEEK" => {}
            b"IHDR" | b"JHDR" => {
                layers += 1;
                let (lw, lh) = size(v)?;
                layer_pixels += u64::from(lw) * u64::from(lh);
                if layers > 4096
                    || layer_pixels > 512_000_000
                    || u64::from(w) * u64::from(h) * layers > 512_000_000
                {
                    return Err("Too many MNG layers".into());
                }
                let layer = if kind == b"IHDR" {
                    png_layer(chunks, v, palette, trns)?
                } else {
                    jng(chunks, v)?
                };
                if layers == 1 || timing.mode == 3 || (timing.mode == 4 && !dirty) {
                    for px in canvas.pixels_mut() {
                        *px = bg
                    }
                }
                image::imageops::overlay(&mut canvas, &layer, pos.0, pos.1);
                if matches!(timing.mode, 1 | 3) {
                    if first_only {
                        return Ok(still(canvas));
                    }
                    if frames.len() >= max_frames {
                        return Err("MNG animation exceeds memory budget".into());
                    }
                    frames.push(AnimationFrame::new(
                        w,
                        h,
                        canvas.as_raw().clone(),
                        timing.duration(),
                    ));
                    timing.delay = timing.default_delay;
                } else {
                    dirty = true;
                }
            }
            b"MEND" if v.is_empty() => break,
            _ if kind[0].is_ascii_lowercase() => {}
            _ => {
                return Err(format!(
                    "Unsupported MNG control {}",
                    String::from_utf8_lossy(kind)
                ));
            }
        }
    }
    match frames.len() {
        0 => Err("Empty MNG".into()),
        1 => Ok(still(canvas)),
        _ => Ok(ImageData::Animated(frames)),
    }
}

pub(super) fn decode(
    data: &[u8],
    cancel: &DecodeCancelFlag,
    first_only: bool,
) -> Result<ImageData> {
    let sig = data.get(..8).ok_or("Missing MNG/JNG signature")?;
    let mut chunks = Chunks {
        bytes: &data[8..],
        count: 0,
        cancel,
    };
    if sig == MNG {
        return mng(&mut chunks, first_only);
    }
    if sig != JNG {
        return Err("Invalid MNG/JNG signature".into());
    }
    match chunks.next()? {
        (b"JHDR", head) => Ok(still(jng(&mut chunks, head)?)),
        _ => Err("Missing JHDR".into()),
    }
}
