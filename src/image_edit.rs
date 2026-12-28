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

//! Non-destructive, single-frame editing in display-referred RGBA8.
use image::{ImageFormat, RgbaImage, imageops};
use rayon::prelude::*;
use rust_i18n::t;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Adjustments {
    pub brightness: i32,
    pub contrast: i32,
    pub saturation: i32,
    pub warmth: i32,
}

impl Adjustments {
    /// Always start from the unmodified pixels, including in the interactive preview.
    pub fn apply(self, image: &mut RgbaImage) {
        if self == Self::default() {
            return;
        }
        let contrast = 1.0 + self.contrast as f32 / 100.0;
        let saturation = 1.0 + self.saturation as f32 / 100.0;
        let offset = 127.5 * (1.0 - contrast) + self.brightness as f32 * 2.55;
        let warmth = self.warmth as f32 * 0.5;
        image.as_mut().par_chunks_mut(16 * 1024).for_each(|chunk| {
            for px in chunk.chunks_exact_mut(4) {
                let (r, g, b) = (px[0] as f32, px[1] as f32, px[2] as f32);
                let gray = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                let adjust = |value: f32, tint: f32| {
                    ((gray + (value - gray) * saturation) * contrast + offset + tint).round() as u8
                };
                px[0] = adjust(r, warmth);
                px[1] = adjust(g, 0.0);
                px[2] = adjust(b, -warmth);
            }
        });
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Crop {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl Crop {
    pub fn full((w, h): (u32, u32)) -> Self {
        Self { x: 0, y: 0, w, h }
    }

    pub fn fits(self, (w, h): (u32, u32)) -> bool {
        self.x < w
            && self.y < h
            && self.w > 0
            && self.h > 0
            && self.w <= w - self.x
            && self.h <= h - self.y
    }
}

pub(crate) fn proportional(value: u32, from: u32, to: u32) -> u32 {
    let n = (u64::from(value) * u64::from(to) + u64::from(from) / 2) / u64::from(from);
    n.clamp(1, u64::from(u32::MAX)) as u32
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Format {
    Jpeg,
    Png,
    WebP,
    Bmp,
    Tiff,
    Gif,
    Ico,
    Tga,
    Qoi,
    Pam,
    Ppm,
    Pgm,
    Farbfeld,
}

impl Format {
    pub const ALL: [Self; 13] = [
        Self::Jpeg,
        Self::Png,
        Self::WebP,
        Self::Bmp,
        Self::Tiff,
        Self::Gif,
        Self::Ico,
        Self::Tga,
        Self::Qoi,
        Self::Pam,
        Self::Ppm,
        Self::Pgm,
        Self::Farbfeld,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Jpeg => "JPEG",
            Self::Png => "PNG",
            Self::WebP => "WebP",
            Self::Bmp => "BMP",
            Self::Tiff => "TIFF",
            Self::Gif => "GIF",
            Self::Ico => "ICO",
            Self::Tga => "TGA",
            Self::Qoi => "QOI",
            Self::Pam => "PAM",
            Self::Ppm => "PPM",
            Self::Pgm => "PGM",
            Self::Farbfeld => "Farbfeld",
        }
    }

    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::Jpeg => crate::formats::JPEG_EXTENSIONS,
            Self::Png => &["png"],
            Self::WebP => &["webp"],
            Self::Bmp => &["bmp"],
            Self::Tiff => &["tif", "tiff"],
            Self::Gif => &["gif"],
            Self::Ico => &["ico"],
            Self::Tga => &["tga"],
            Self::Qoi => &["qoi"],
            Self::Pam => &["pam"],
            Self::Ppm => &["ppm"],
            Self::Pgm => &["pgm"],
            Self::Farbfeld => &["ff", "farbfeld"],
        }
    }

    fn encode(
        self,
        image: RgbaImage,
        writer: &mut BufWriter<File>,
        quality: u8,
    ) -> Result<(), String> {
        use crate::print::flatten_alpha_to_white;
        use image::codecs::pnm::{PnmEncoder, PnmSubtype, SampleEncoding::Binary};
        match self {
            Self::Jpeg => {
                return crate::print::encode_jpeg_to_memory(
                    &flatten_alpha_to_white(&image),
                    writer,
                    quality.clamp(1, 100),
                );
            }
            Self::Png => image.write_to(writer, ImageFormat::Png),
            Self::WebP => image.write_to(writer, ImageFormat::WebP),
            Self::Bmp => image.write_to(writer, ImageFormat::Bmp),
            Self::Tiff => {
                // image's RGBA writer omits ExtraSamples, so readers may treat
                // straight RGB as premultiplied or ignore the alpha channel.
                use tiff::encoder::{TiffEncoder, colortype::RGB8};
                use tiff::tags::ExtraSamples;
                return TiffEncoder::new(writer)
                    .and_then(|mut encoder| {
                        let mut output =
                            encoder.new_image::<RGB8>(image.width(), image.height())?;
                        output.extra_samples(&[ExtraSamples::UnassociatedAlpha])?;
                        output.write_data(image.as_raw())
                    })
                    .map_err(|e| e.to_string());
            }
            Self::Gif => {
                image.write_with_encoder(image::codecs::gif::GifEncoder::new_with_speed(writer, 10))
            }
            Self::Ico => image.write_to(writer, ImageFormat::Ico),
            Self::Tga => image.write_to(writer, ImageFormat::Tga),
            Self::Qoi => image.write_to(writer, ImageFormat::Qoi),
            // The generic PNM writer emits a PAM header even for RGB input.
            Self::Pam => image.write_to(writer, ImageFormat::Pnm),
            Self::Ppm => flatten_alpha_to_white(&image).write_with_encoder(
                PnmEncoder::new(writer).with_subtype(PnmSubtype::Pixmap(Binary)),
            ),
            Self::Pgm => imageops::grayscale(&flatten_alpha_to_white(&image)).write_with_encoder(
                PnmEncoder::new(writer).with_subtype(PnmSubtype::Graymap(Binary)),
            ),
            Self::Farbfeld => image::DynamicImage::ImageRgba8(image)
                .into_rgba16()
                .write_to(writer, ImageFormat::Farbfeld),
        }
        .map_err(|e| e.to_string())
    }

    pub fn suggested_name(self, path: &Path) -> String {
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        format!("{stem}-edited.{}", self.extensions()[0])
    }

    pub fn output_path(self, mut path: PathBuf) -> Result<PathBuf, String> {
        let extensions = self.extensions();
        if let Some(ext) = path.extension() {
            if !extensions.iter().any(|s| ext.eq_ignore_ascii_case(s)) {
                return Err(t!("edit.extension", ext = extensions[0]).to_string());
            }
        } else {
            path.set_extension(extensions[0]);
        }
        Ok(path)
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Edit {
    pub tone: Adjustments,
    pub crop: Crop,
    pub size: [u32; 2],
    pub format: Format,
    pub quality: u8,
}

impl Edit {
    pub fn new(path: &Path, (w, h): (u32, u32)) -> Self {
        let format = Format::ALL
            .into_iter()
            .find(|f| {
                path.extension()
                    .is_some_and(|e| f.extensions().iter().any(|s| e.eq_ignore_ascii_case(s)))
            })
            .unwrap_or(Format::Png);
        Self {
            tone: Adjustments::default(),
            crop: Crop::full((w, h)),
            size: [w, h],
            format,
            quality: 90,
        }
    }

    pub fn set_crop(&mut self, crop: Crop, locked: bool) {
        if self.size == [self.crop.w, self.crop.h] {
            self.size = [crop.w, crop.h];
        } else if locked {
            self.size[1] = proportional(self.size[0], crop.w, crop.h);
        }
        self.crop = crop;
    }

    // ICO has an 8-bit dimension field (zero denotes 256). Fit only at export
    // so switching format never changes the user's requested dimensions.
    pub fn output_size(self) -> [u32; 2] {
        let [w, h] = self.size;
        if self.format != Format::Ico || w.max(h) <= 256 || w.min(h) == 0 {
            return self.size;
        }
        if w >= h {
            [256, proportional(256, w, h)]
        } else {
            [proportional(256, h, w), 256]
        }
    }

    fn render(self, source: &RgbaImage) -> Result<RgbaImage, String> {
        let Crop { x, y, w, h } = self.crop;
        let [out_w, out_h] = self.output_size();
        if !self.crop.fits(source.dimensions()) {
            return Err(t!("edit.invalid_crop").to_string());
        }
        let output_pixels = crate::constants::validate_static_decode_dimensions(out_w, out_h)?;
        let resize = [w, h] != [out_w, out_h];
        // imageops resizes vertically first, keeping a float RGBA intermediate.
        let intermediate = if resize {
            crate::constants::validate_static_decode_dimensions(w, out_h)? * 16
        } else {
            0
        };
        let bytes_per_pixel = match self.format {
            Format::Farbfeld | Format::Gif => 12,
            _ => 8,
        };
        check_memory(
            u64::from(w) * u64::from(h) * 4 + intermediate + output_pixels * bytes_per_pixel,
        )?;
        let mut result = imageops::crop_imm(source, x, y, w, h).to_image();
        self.tone.apply(&mut result);
        if resize {
            // Filter premultiplied colors to keep invisible RGB from bleeding into edges.
            let alpha = result.pixels().any(|p| p[3] != 255);
            if alpha {
                for p in result.pixels_mut() {
                    let a = u16::from(p[3]);
                    for v in &mut p.0[..3] {
                        *v = ((u16::from(*v) * a + 127) / 255) as u8;
                    }
                }
            }
            result = imageops::resize(&result, out_w, out_h, imageops::FilterType::Lanczos3);
            if alpha {
                crate::loader::unpremultiply_rgba8(result.as_mut());
            }
        }
        Ok(result)
    }

    pub fn save_copy(self, source: &RgbaImage, destination: PathBuf) -> Result<PathBuf, String> {
        let path = self.format.output_path(destination)?;
        let max_side = match self.format {
            Format::Jpeg | Format::Gif | Format::Tga => 65535,
            Format::WebP => 16383,
            _ => u32::MAX,
        };
        if self.output_size().iter().any(|&v| v > max_side) {
            return Err(t!("edit.format_limit", format = self.format.label()).to_string());
        }
        let result = self.render(source)?;
        // Exclusive creation also protects the source through symlinks, hardlinks and races.
        let file = File::create_new(&path).map_err(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => t!("edit.exists").to_string(),
            _ => e.to_string(),
        })?;
        let mut writer = BufWriter::new(file);
        let encoded = self
            .format
            .encode(result, &mut writer, self.quality)
            .and_then(|()| {
                writer
                    .flush()
                    .and_then(|_| writer.get_ref().sync_all())
                    .map_err(|e| e.to_string())
            });
        drop(writer);
        if let Err(err) = encoded {
            let _ = std::fs::remove_file(&path);
            return Err(err);
        }
        Ok(path)
    }
}

pub(crate) fn check_memory(bytes: u64) -> Result<(), String> {
    let available = crate::system_memory::available_memory_mb();
    if available != 0 && bytes > available * 1024 * 1024 * 3 / 4 {
        return Err(t!("edit.memory").to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn tone_controls_preserve_alpha_and_use_source_pixels() {
        let source = RgbaImage::from_pixel(1, 1, Rgba([10, 70, 200, 51]));
        let apply = |tone: Adjustments| {
            let mut image = source.clone();
            tone.apply(&mut image);
            image[(0, 0)].0
        };
        let neutral = Adjustments::default();
        assert_eq!(apply(neutral), [10, 70, 200, 51]);
        assert_eq!(
            apply(Adjustments {
                brightness: 20,
                ..neutral
            }),
            [61, 121, 251, 51]
        );
        assert_eq!(
            apply(Adjustments {
                brightness: -100,
                ..neutral
            }),
            [0, 0, 0, 51]
        );
        assert_eq!(
            apply(Adjustments {
                warmth: 100,
                ..neutral
            }),
            [60, 70, 150, 51]
        );
        assert_eq!(
            apply(Adjustments {
                contrast: -100,
                ..neutral
            }),
            [128, 128, 128, 51]
        );
        assert_eq!(
            apply(Adjustments {
                contrast: 100,
                ..neutral
            }),
            [0, 13, 255, 51]
        );
        assert_eq!(
            apply(Adjustments {
                saturation: -100,
                ..neutral
            }),
            [67, 67, 67, 51]
        );
        assert_eq!(source[(0, 0)].0, [10, 70, 200, 51]);
    }

    #[test]
    fn crop_and_resize_use_pixel_coordinates_and_preserve_aspect() {
        let source = RgbaImage::from_fn(8, 6, |x, y| Rgba([x as u8, y as u8, 40, 255]));
        let mut edit = Edit::new(Path::new("abc.PNG"), source.dimensions());
        edit.set_crop(
            Crop {
                x: 2,
                y: 3,
                w: 6,
                h: 3,
            },
            true,
        );
        assert_eq!(edit.size, [6, 3]);
        let cropped = edit.render(&source).unwrap();
        assert_eq!(cropped[(0, 0)], source[(2, 3)]);
        assert_eq!(cropped[(5, 2)], source[(7, 5)]);
        edit.size = [3, 2];
        edit.set_crop(Crop::full((2, 4)), true);
        assert_eq!(edit.size, [3, 6]);
        edit.set_crop(Crop::full((5, 5)), false);
        assert_eq!(edit.render(&source).unwrap().dimensions(), (3, 6));
        edit.crop.x = u32::MAX;
        assert!(edit.render(&source).is_err());
        edit.crop = Crop::full(source.dimensions());
        edit.size = [1, u32::MAX];
        assert!(edit.render(&source).is_err());
        edit.size = [2, 0];
        assert!(edit.render(&source).is_err());
    }

    #[test]
    fn transparent_pixels_do_not_bleed_into_resized_edges() {
        let mut source = RgbaImage::from_pixel(2, 1, Rgba([255, 0, 0, 255]));
        source[(1, 0)] = Rgba([0, 0, 255, 0]);
        let mut edit = Edit::new(Path::new("abc.png"), source.dimensions());
        edit.size = [1, 1];
        let pixel = edit.render(&source).unwrap()[(0, 0)];
        assert_eq!(pixel[0], 255);
        assert_eq!(pixel[2], 0);
        assert!((127..=128).contains(&pixel[3]));
    }

    #[test]
    fn copy_uses_selected_encoder_and_never_overwrites() {
        let dir = std::env::temp_dir().join(format!(
            "siv-edit-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        let source = RgbaImage::from_fn(96, 64, |x, y| {
            Rgba([(x * 7 + y) as u8, (x * 3 + y * 5) as u8, y as u8, 255])
        });
        let original = dir.join("photo.png");
        source.save(&original).unwrap();
        let mut edit = Edit::new(&original, source.dimensions());
        let before = std::fs::read(&original).unwrap();
        edit.tone.brightness = 10;
        edit.set_crop(
            Crop {
                x: 2,
                y: 2,
                w: 84,
                h: 60,
            },
            true,
        );
        edit.size = [42, 30];
        assert!(edit.save_copy(&source, original.clone()).is_err());
        assert_eq!(before, std::fs::read(&original).unwrap());
        let expected = edit.render(&source).unwrap();
        for (format, codec) in [
            (Format::Png, ImageFormat::Png),
            (Format::WebP, ImageFormat::WebP),
            (Format::Bmp, ImageFormat::Bmp),
            (Format::Jpeg, ImageFormat::Jpeg),
        ] {
            edit.format = format;
            let dest = edit.save_copy(&source, dir.join("photo-edited")).unwrap();
            assert_eq!(dest, dir.join(format.suggested_name(&original)));
            let bytes = std::fs::read(&dest).unwrap();
            assert_eq!(image::guess_format(&bytes).unwrap(), codec);
            let decoded = image::load_from_memory(&bytes).unwrap().into_rgba8();
            assert_eq!(decoded.dimensions(), (42, 30));
            if format != Format::Jpeg {
                assert_eq!(decoded, expected);
            } else {
                edit.quality = 10;
                let smaller = edit.save_copy(&source, dir.join("low.JPEG")).unwrap();
                assert!(std::fs::metadata(smaller).unwrap().len() < bytes.len() as u64);
            }
        }
        assert!(edit.save_copy(&source, dir.join("wrong.png")).is_err());
        assert!(!dir.join("wrong.png").exists());
        let transparent = RgbaImage::new(96, 64);
        let white = edit.save_copy(&transparent, dir.join("white.jpg")).unwrap();
        assert!(
            image::open(white)
                .unwrap()
                .to_rgb8()
                .pixels()
                .all(|p| p[0] >= 250 && p[1] >= 250 && p[2] >= 250)
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
