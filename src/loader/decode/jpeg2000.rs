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

//! Decode boxed JP2 and raw J2K directly from the existing file mapping.

use crate::loader::{
    DecodeCancelFlag, DecodedImage, check_decode_cancel_str, downsample_decoded_for_strip,
};
use hayro_jpeg2000::{CancelHandle, DecodeSettings, Image};

pub(super) fn matches(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\0\0\0\x0cjP  \r\n\x87\n") || bytes.starts_with(b"\xff\x4f\xff\x51")
}

/// Decode at the nearest wavelet level above the requested strip size. Report
/// the original dimensions and never install the reduced image in the full cache.
pub(super) fn decode(
    bytes: &[u8],
    max_side: Option<u32>,
    cancel: &DecodeCancelFlag,
) -> Result<(DecodedImage, (u32, u32)), String> {
    check_decode_cancel_str(Some(cancel.as_atomic()))?;
    let flag = cancel.clone();
    let mut settings = DecodeSettings {
        cancel: Some(CancelHandle::new(move || flag.is_cancelled())),
        ..Default::default()
    };
    let mut decoder = Image::new(bytes, &settings).map_err(|e| e.to_string())?;
    let logical = (decoder.width(), decoder.height());
    crate::constants::validate_static_decode_dimensions(logical.0, logical.1)?;
    let long = logical.0.max(logical.1);
    if let Some(side) = max_side {
        if side == 0 {
            return Err("JPEG 2000 thumbnail size must be positive".into());
        }
        if long / side >= 2 {
            let scale = |n: u32| ((n as u64 * side as u64) / long as u64).max(1) as u32;
            settings.target_resolution = Some((scale(logical.0), scale(logical.1)));
            decoder = Image::new(bytes, &settings).map_err(|e| e.to_string())?;
        }
    }
    let (w, h) = (decoder.width(), decoder.height());
    let pixels = crate::constants::validate_static_decode_dimensions(w, h)?;
    // Channel planes, inverse wavelet transform, color conversion and RGBA.
    let available = crate::system_memory::available_memory_mb();
    if available != 0 && pixels * 48 > available * 1024 * 1024 * 3 / 4 {
        return Err(format!(
            "JPEG 2000 image {w}x{h} exceeds the decode memory budget"
        ));
    }
    let result = image::DynamicImage::from_decoder(decoder);
    check_decode_cancel_str(Some(cancel.as_atomic()))?;
    let rgba = result.map_err(|e| e.to_string())?.into_rgba8();
    let decoded = DecodedImage::new(w, h, rgba.into_raw());
    let image = match max_side {
        Some(side) => downsample_decoded_for_strip(&decoded, side)?,
        None => decoded,
    };
    Ok((image, logical))
}

/// ICNS entries have a fixed size determined by their icon type. Verify it
/// before allocating memory for the embedded codestream.
pub(super) fn decode_icon(
    bytes: &[u8],
    side: u32,
    out: &mut [u8],
    budget: u64,
) -> image::ImageResult<()> {
    let decoder = Image::new(bytes, &DecodeSettings::default())?;
    if (decoder.width(), decoder.height()) != (side, side)
        || side > 1024
        || side == 0
        || u64::from(side).pow(2) * 48 > budget
        || out.len() != side as usize * side as usize * 4
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Invalid JPEG 2000 icon dimensions or memory budget",
        )
        .into());
    }
    let rgba = image::DynamicImage::from_decoder(decoder)?.into_rgba8();
    out.copy_from_slice(rgba.as_raw());
    Ok(())
}
