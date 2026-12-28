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

//! Exercise scanner registration, editor encoders, the regular loader and the
//! thumbnail path together. Some formats (notably TGA) have no leading magic.
mod legacy;

use super::support::lock_tiled_threshold_for_test;
use crate::hdr::types::HdrToneMapSettings;
use crate::image_edit::{Edit, Format};
use crate::loader::decode::{
    ImageLoadRequest, generate_directory_tree_thumb_decode_from_path, load_image_file,
};
use crate::loader::{DecodeCancelFlag, ImageData};
use image::{Rgba, RgbaImage};
use std::io::Write;
use std::path::{Path, PathBuf};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "siv-formats-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn open(path: &Path) -> RgbaImage {
    #[cfg(target_os = "windows")]
    let _com = crate::wic::ComGuard::new().unwrap();
    assert!(crate::scanner::is_supported_extension(
        path.extension().unwrap()
    ));
    let (tx, _rx) = crossbeam_channel::unbounded();
    let (refine_tx, _refine_rx) = crossbeam_channel::unbounded();
    let result = load_image_file(ImageLoadRequest {
        index: 0,
        path,
        tx: crate::loader::orchestrator::LoaderOutputSender::new(tx),
        refine_tx,
        decode_profile: crate::loader::decode_profile_stub(),
        cancel: DecodeCancelFlag::new(),
        high_quality: false,
        raw_demosaic_mode: crate::settings::RawDemosaicMode::Cpu,
        hdr_target_capacity: HdrToneMapSettings::default().target_hdr_capacity(),
        hdr_tone_map: HdrToneMapSettings::default(),
        raw_open_prefetch: None,
        prefer_embedded_sdr_master: false,
        psd_gpu: None,
    });
    let full = match result
        .result
        .unwrap_or_else(|e| panic!("open {path:?}: {e:?}"))
    {
        ImageData::Static(full) => full.into_rgba8_image().unwrap(),
        ImageData::Animated(frames) => {
            let f = &frames[0];
            RgbaImage::from_raw(f.width, f.height, f.rgba().to_owned()).unwrap()
        }
        _ => panic!("expected an SDR image at {path:?}"),
    };
    let strip = generate_directory_tree_thumb_decode_from_path(
        path,
        16,
        Default::default(),
        &DecodeCancelFlag::new(),
    )
    .unwrap_or_else(|e| panic!("thumb {path:?}: {e}"));
    assert_eq!(strip.logical_size, full.dimensions(), "{path:?}");
    assert!(
        strip.preview.width.max(strip.preview.height) <= 16,
        "{path:?}"
    );
    if let Some(cached) = strip.reusable_full {
        assert_eq!((cached.width, cached.height), full.dimensions());
    }
    full
}

#[test]
fn every_output_reopens_in_the_viewer_and_thumbnail_strip() {
    let _guard = lock_tiled_threshold_for_test();
    let dir = Scratch::new();
    let src = RgbaImage::from_fn(64, 32, |x, y| {
        if x + y < 32 {
            Rgba([240, 52, 14, 255])
        } else {
            Rgba([44, 128, 208, 255])
        }
    });
    for format in Format::ALL {
        let mut edit = Edit::new(Path::new("source.png"), src.dimensions());
        edit.format = format;
        edit.tone.brightness = 20;
        let path = edit
            .save_copy(&src, dir.0.join("copy"))
            .unwrap_or_else(|e| panic!("{format:?}: {e}"));
        let out = open(&path);
        assert_eq!(out.dimensions(), src.dimensions(), "{format:?}");
        let bytes = std::fs::read(&path).unwrap();
        match format {
            Format::Pgm => {
                assert!(bytes.starts_with(b"P5"));
                let [r, g, b, a] = out[(0, 0)].0;
                assert!(r == g && g == b && a == 255);
            }
            Format::Jpeg => assert!(out[(0, 0)][0] > 240),
            _ => {
                assert_eq!(out[(0, 0)], Rgba([255, 103, 65, 255]), "{format:?}");
                assert_eq!(out[(63, 31)], Rgba([95, 179, 255, 255]), "{format:?}");
            }
        }
        if format == Format::Ppm {
            assert!(bytes.starts_with(b"P6"));
        }
        if format == Format::Pam {
            assert!(bytes.starts_with(b"P7"));
        }
        assert!(edit.save_copy(&src, path.clone()).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        for ext in format.extensions() {
            let name = dir.0.join(format!("other.{}", ext.to_ascii_uppercase()));
            assert_eq!(Edit::new(&name, src.dimensions()).format, format);
            assert!(crate::scanner::is_supported_extension(
                name.extension().unwrap()
            ));
            assert!(format.output_path(name).is_ok());
        }
    }
}

#[test]
fn icon_fit_preserves_aspect_without_changing_other_formats() {
    let _guard = lock_tiled_threshold_for_test();
    let dir = Scratch::new();
    let src = RgbaImage::from_pixel(640, 320, Rgba([39, 70, 210, 255]));
    let mut edit = Edit::new(Path::new("source.ico"), src.dimensions());
    assert_eq!(edit.output_size(), [256, 128]);
    let out = open(&edit.save_copy(&src, dir.0.join("fit")).unwrap());
    assert_eq!(out.dimensions(), (256, 128));
    edit.format = Format::Png;
    assert_eq!(edit.output_size(), [640, 320]);
    edit.format = Format::Ico;
    edit.size = [1, 8192];
    assert_eq!(edit.output_size(), [1, 256]);
    edit.size = [16, 16];
    assert_eq!(edit.output_size(), [16, 16]);
    for format in [Format::Tga, Format::Gif] {
        edit.format = format;
        edit.size = [65536, 1];
        assert!(edit.save_copy(&src, dir.0.join("oversize")).is_err());
    }
}

#[test]
fn alpha_round_trips_and_opaque_exports_flatten_to_white() {
    let _guard = lock_tiled_threshold_for_test();
    let dir = Scratch::new();
    let mut source = RgbaImage::from_pixel(16, 16, Rgba([200, 40, 74, 127]));
    source[(0, 0)] = Rgba([0, 0, 0, 0]);
    for format in [
        Format::Tiff,
        Format::Ico,
        Format::Tga,
        Format::Qoi,
        Format::Pam,
        Format::Farbfeld,
        Format::Ppm,
        Format::Pgm,
        Format::Gif,
    ] {
        let mut edit = Edit::new(Path::new("source.png"), source.dimensions());
        edit.format = format;
        let file = edit.save_copy(&source, dir.0.join("alpha")).unwrap();
        if format == Format::Tiff {
            let viewer = open(&file);
            assert_eq!(viewer[(0, 0)][3], 0);
            for (shown, original) in viewer[(1, 1)].0.into_iter().zip(source[(1, 1)].0) {
                assert!(
                    shown.abs_diff(original) <= 1,
                    "TIFF channel {shown} vs {original}"
                );
            }
        }
        let decoded = image::open(file).unwrap().into_rgba8();
        match format {
            Format::Ppm | Format::Pgm => assert_eq!(decoded[(0, 0)], Rgba([255; 4])),
            Format::Gif => assert_eq!(decoded[(0, 0)][3], 0),
            _ => assert_eq!(decoded, source, "{format:?}"),
        }
    }
}

#[test]
fn svg_and_svgz_preserve_alpha_and_use_distinct_thumbnail_sizes() {
    let _guard = lock_tiled_threshold_for_test();
    let dir = Scratch::new();
    let xml=br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 120 60"><rect fill="red" opacity=".5" width="60" height="60"/></svg>"#;
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(xml).unwrap();
    let compressed = encoder.finish().unwrap();
    for (name, bytes) in [
        ("vector.SVG", xml.as_slice()),
        ("compressed.svgz", &compressed),
        ("wrong.png", xml.as_slice()),
    ] {
        let path = dir.0.join(name);
        std::fs::write(&path, bytes).unwrap();
        let decoded = open(&path);
        assert_eq!(decoded.dimensions(), (120, 60));
        assert_eq!(decoded[(3, 3)][0], 255);
        assert!((127..=128).contains(&decoded[(3, 3)][3]));
        assert_eq!(decoded[(99, 3)][3], 0);
    }
}

#[test]
fn svg_disallows_external_resources_and_rejects_invalid_canvases() {
    use crate::loader::decode::svg::decode;
    let dir = Scratch::new();
    let secret = dir.0.join("linked.png");
    RgbaImage::from_pixel(4, 4, Rgba([255, 0, 0, 255]))
        .save(&secret)
        .unwrap();
    let external = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="4" height="4"><image xlink:href="{}" width="4" height="4"/></svg>"#,
        secret.display()
    );
    let (decoded, _) = decode(external.as_bytes(), None).unwrap();
    assert!(decoded.rgba().iter().all(|&v| v == 0));
    for bytes in [
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="100000" height="100000"/>"#.as_slice(),
        b"<svg>",
        b"<html/>",
        b"\x1f\x8btruncated",
    ] {
        assert!(decode(bytes, None).is_err());
    }
}

#[test]
fn alternative_suffixes_are_scanned_and_handled_by_their_decoders() {
    let _guard = lock_tiled_threshold_for_test();
    let dir = Scratch::new();
    let source = RgbaImage::from_pixel(36, 18, Rgba([0, 255, 255, 255]));
    for ext in ["JFIF", "jpe", "jif", "JFI", "farbfeld", "Tiff"] {
        let path = dir.0.join(format!("alias.{ext}"));
        let edit = Edit::new(&path, source.dimensions());
        edit.save_copy(&source, path.clone()).unwrap();
        assert_eq!(open(&path).dimensions(), source.dimensions());
    }
    for ext in ["HIF", "PIC"] {
        assert!(crate::scanner::is_supported_extension(
            std::ffi::OsStr::new(ext)
        ));
    }
}

// The swatches are synthetic, lossless files from Pillow/OpenJPEG. No system
// codec installation or network access is needed to reproduce the pixel checks.
const JP2: &[u8] = include_bytes!("fixtures/gradient.jp2");

#[test]
fn jpeg2000_container_and_stream_preserve_full_resolution_and_pixels() {
    let _guard = lock_tiled_threshold_for_test();
    let dir = Scratch::new();
    let offset = JP2.windows(4).position(|s| s == b"jp2c").unwrap() + 4;
    let stream = &JP2[offset..];
    for (ext, bytes) in [
        ("JP2", JP2),
        ("J2k", stream),
        ("j2c", stream),
        ("jpc", stream),
        ("png", JP2),
    ] {
        let path = dir.0.join(format!("色阶 01.{ext}"));
        std::fs::write(&path, bytes).unwrap();
        let decoded = open(&path);
        assert_eq!(decoded.dimensions(), (64, 32));
        for (x, y, p) in decoded.enumerate_pixels() {
            assert_eq!(
                p.0,
                [(x * 3) as u8, (y * 7) as u8, (x + 2 * y) as u8, 255],
                "{ext} at {x},{y}"
            );
        }
        let strip = generate_directory_tree_thumb_decode_from_path(
            &path,
            8,
            Default::default(),
            &DecodeCancelFlag::new(),
        )
        .unwrap();
        assert_eq!(strip.logical_size, (64, 32));
        assert_eq!((strip.preview.width, strip.preview.height), (8, 4));
        assert!(strip.reusable_full.is_none());
    }
}

#[test]
fn jpeg2000_refuses_short_streams_invalid_previews_and_cancelled_work() {
    use crate::loader::decode::jpeg2000::decode;
    let cancel = DecodeCancelFlag::new();
    assert!(decode(&JP2[..50], None, &cancel).is_err());
    assert!(decode(JP2, Some(0), &cancel).is_err());
    cancel.cancel();
    assert!(decode(JP2, None, &cancel).is_err());
    let dir = Scratch::new();
    let path = dir.0.join("mislabeled.jp2");
    let image = RgbaImage::from_pixel(6, 3, Rgba([7, 19, 127, 255]));
    image
        .save_with_format(&path, image::ImageFormat::Png)
        .unwrap();
    assert_eq!(open(&path), image);
}

#[test]
fn legacy_paint_formats_decode_color_and_transparency() {
    let _guard = lock_tiled_threshold_for_test();
    let dir = Scratch::new();
    for (ext, bytes) in [
        ("PCX", include_bytes!("fixtures/swatch.pcx").as_slice()),
        ("sgi", include_bytes!("fixtures/swatch.sgi").as_slice()),
    ] {
        let path = dir.0.join(format!("swatch.{ext}"));
        std::fs::write(&path, bytes).unwrap();
        assert_eq!(
            open(&path),
            RgbaImage::from_pixel(18, 9, Rgba([55, 123, 201, 255]))
        );
    }
    let xpm = dir.0.join("alpha.xpm");
    std::fs::write(&xpm, b"/* XPM */\nstatic char *test[] = {\n\"2 1 2 1\",\n\". c None\",\n\"a c #3366CC\",\n\"a.\"};\n").unwrap();
    let image = open(&xpm);
    assert_eq!(image.get_pixel(0, 0).0, [51, 102, 204, 255]);
    assert_eq!(image.get_pixel(1, 0).0[3], 0);
    let xbm = dir.0.join("test.XBM");
    std::fs::write(&xbm,b"#define test_width 8\n#define test_height 1\nstatic unsigned char test_bits[] = { 0x01 };\n").unwrap();
    let image = open(&xbm);
    assert_eq!(image.dimensions(), (8, 1));
    assert_ne!(image.get_pixel(0, 0), image.get_pixel(1, 0));
    for ext in ["wbm", "WBMP"] {
        let path = dir.0.join(format!("bitmap.{ext}"));
        std::fs::write(&path, [0, 0, 8, 8, 255, 0, 255, 0, 255, 0, 255, 0]).unwrap();
        let image = open(&path);
        assert_eq!(image.dimensions(), (8, 8));
        assert_eq!(image.get_pixel(0, 0).0, [255; 4]);
        assert_eq!(image.get_pixel(0, 1).0, [0, 0, 0, 255]);
    }
}

#[test]
fn headerless_bitmaps_and_targa_alias_use_the_same_decoder_as_the_strip() {
    let _guard = lock_tiled_threshold_for_test();
    let dir = Scratch::new();
    let source = image::RgbImage::from_fn(13, 7, |x, y| image::Rgb([x as u8, y as u8, 230]));
    let mut bmp = std::io::Cursor::new(Vec::new());
    source.write_to(&mut bmp, image::ImageFormat::Bmp).unwrap();
    let expected = image::DynamicImage::ImageRgb8(source).into_rgba8();
    for ext in ["dib", "RLE"] {
        let path = dir.0.join(format!("raw.{ext}"));
        std::fs::write(&path, &bmp.get_ref()[14..]).unwrap();
        assert_eq!(open(&path), expected);
    }
    let path = dir.0.join("test.TARGA");
    expected
        .save_with_format(&path, image::ImageFormat::Tga)
        .unwrap();
    assert_eq!(open(&path), expected);
}

#[test]
fn icons_accept_rgb_png_without_alpha_and_ignore_cursor_hotspots() {
    let _guard = lock_tiled_threshold_for_test();
    let dir = Scratch::new();
    for (ty, ext) in [(1, "icon"), (1, "ico"), (2, "cur")] {
        let mut icon = vec![0, 0, ty, 0, 2, 0];
        icon.resize(38, 0);
        for (i, side) in [16, 32].into_iter().enumerate() {
            let mut buf = std::io::Cursor::new(Vec::new());
            let image = image::RgbImage::from_pixel(side, side, image::Rgb([side as u8, 33, 61]));
            image.write_to(&mut buf, image::ImageFormat::Png).unwrap();
            let data = buf.into_inner();
            let offset = icon.len() as u32;
            let entry = &mut icon[6 + 16 * i..][..16];
            entry[0] = side as u8;
            entry[1] = side as u8;
            entry[6] = if ty == 1 {
                24
            } else if i == 0 {
                9
            } else {
                1
            };
            entry[8..12].copy_from_slice(&(data.len() as u32).to_le_bytes());
            entry[12..16].copy_from_slice(&offset.to_le_bytes());
            icon.extend_from_slice(&data);
        }
        let path = dir.0.join(format!("rgb.{ext}"));
        std::fs::write(&path, &icon).unwrap();
        let img = open(&path);
        assert_eq!(img.dimensions(), (32, 32));
        assert_eq!(img.get_pixel(5, 5).0, [32, 33, 61, 255]);
    }
}

#[test]
fn windows_cursors_and_mac_icons_preserve_alpha() {
    let _guard = lock_tiled_threshold_for_test();
    let dir = Scratch::new();
    let source = RgbaImage::from_pixel(32, 32, Rgba([255, 0, 0, 120]));
    let mut buffer = std::io::Cursor::new(Vec::new());
    source
        .write_to(&mut buffer, image::ImageFormat::Ico)
        .unwrap();
    let mut ico = buffer.into_inner();
    let path = dir.0.join("red.icon");
    std::fs::write(&path, &ico).unwrap();
    assert_eq!(open(&path), source);
    ico[2] = 2; // CUR resource, with a hotspot instead of planes and depth
    ico[10..14].copy_from_slice(&[1, 0, 2, 0]);
    let cur = dir.0.join("red.cur");
    std::fs::write(&cur, ico).unwrap();
    assert_eq!(open(&cur), source);

    let mut buffer = std::io::Cursor::new(Vec::new());
    source
        .write_to(&mut buffer, image::ImageFormat::Png)
        .unwrap();
    let png = buffer.into_inner();
    let len = png.len() as u32;
    let icns = [
        b"icns".as_slice(),
        &(len + 16).to_be_bytes(),
        b"icp5",
        &(len + 8).to_be_bytes(),
        &png,
    ]
    .concat();
    let path = dir.0.join("red.icns");
    std::fs::write(&path, icns).unwrap();
    assert_eq!(open(&path), source);
}

#[test]
fn dds_uncompressed_rgba_and_bc5_decode_in_the_strip_and_viewer() {
    let _guard = lock_tiled_threshold_for_test();
    let dir = Scratch::new();
    for bc5 in [false, true] {
        let mut dds = vec![0u8; 128];
        dds[..4].copy_from_slice(b"DDS ");
        for (offset, value) in [
            (4, 124u32),
            (8, 0x1007),
            (12, 4),
            (16, 4),
            (76, 32),
            (108, 0x1000),
        ] {
            dds[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        if bc5 {
            dds[80] = 4;
            dds[84..88].copy_from_slice(b"ATI2");
            dds.extend_from_slice(&[251, 0, 0, 0, 0, 0, 0, 0, 87, 0, 0, 0, 0, 0, 0, 0]);
        } else {
            dds[80] = 0x41;
            dds[88] = 32;
            for i in 0..4 {
                dds[92 + i * 5] = 255;
            }
            dds.extend_from_slice(&[251, 87, 53, 140].repeat(16));
        }
        let path = dir.0.join(format!("texture-{bc5}.dds"));
        std::fs::write(&path, dds).unwrap();
        let image = open(&path);
        assert_eq!(image.dimensions(), (4, 4));
        for pixel in image.pixels() {
            assert_eq!(&pixel.0[..2], &[251, 87]);
            if !bc5 {
                assert_eq!(pixel.0, [251, 87, 53, 140]);
            }
        }
    }
}

#[cfg(target_os = "windows")]
#[test]
fn wic_tiles_keep_their_own_pixels_across_multiple_reads() {
    use super::support::TiledThresholdOverride;
    let _guard = lock_tiled_threshold_for_test();
    let _com = crate::wic::ComGuard::new().unwrap();
    let _threshold = TiledThresholdOverride::set(1);
    let dir = Scratch::new();
    for v in [37, 129] {
        let path = dir.0.join(format!("gradient{v}.bmp"));
        let source = image::RgbImage::from_fn(80, 40, |x, y| image::Rgb([v, x as u8, y as u8]));
        source.save(&path).unwrap();
        let ImageData::Tiled(tiled) = crate::wic::load_via_wic(&path, false, None, None).unwrap()
        else {
            panic!("expected WIC tiles")
        };
        for x in [0, 16, 32, 48, 64] {
            let tile = tiled.extract_tile(x, 16, 16, 16);
            assert_eq!(&tile[..4], &[v, x as u8, 16, 255]);
            assert_eq!(&tile[1020..], &[v, (x + 15) as u8, 31, 255]);
        }
    }
}

#[test]
fn initial_registry_contains_all_aliases_before_async_codec_discovery() {
    let registry = crate::formats::FormatRegistry::new();
    for ext in [
        "exif", "jfi", "jif", "cur", "icon", "dib", "rle", "targa", "jp2", "jpc", "j2k", "j2c",
        "avci", "avcs", "heics", "heifs", "pcx", "sgi", "wbmp", "wbm", "icns", "xbm", "xpm",
    ] {
        assert!(registry.extensions.contains(ext), "{ext}");
    }
    #[cfg(target_os = "windows")]
    for ext in ["jxr", "wdp", "hdp"] {
        assert!(registry.extensions.contains(ext), "{ext}");
    }
    assert_eq!(registry.extensions.len(), registry.formats.len());
    for ext in ["heic", "HEICS", "HIF", "HeIfS", "avci", "avcs"] {
        assert!(crate::formats::is_heif_path(&PathBuf::from(format!(
            "file.{ext}"
        ))));
    }
    assert!(!crate::formats::is_heif_extension("avif"));
}

#[test]
fn dds_block_compression_in_viewer_and_strip() {
    let _guard = lock_tiled_threshold_for_test();
    let dir = Scratch::new();
    for code in [b"DXT1", b"DXT3", b"DXT5"] {
        let mut dds = vec![0u8; 128];
        dds[..4].copy_from_slice(b"DDS ");
        for (offset, value) in [
            (4, 124u32),
            (8, 0x1007),
            (12, 4),
            (16, 4),
            (76, 32),
            (80, 4),
            (108, 0x1000),
        ] {
            dds[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        dds[84..88].copy_from_slice(code);
        if code != b"DXT1" {
            dds.extend_from_slice(&[255; 8]);
        }
        dds.extend_from_slice(&[0, 248, 0, 0, 0, 0, 0, 0]);
        let path = dir.0.join("red.DDS");
        std::fs::write(&path, dds).unwrap();
        let out = open(&path);
        assert_eq!(out.dimensions(), (4, 4));
        assert!(
            out.pixels()
                .all(|p| p[0] >= 248 && p[1] == 0 && p[2] == 0 && p[3] == 255)
        );
    }
}
