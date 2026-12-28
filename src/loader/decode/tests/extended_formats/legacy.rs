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

//! Exercise the public scanner, full loader and strip with independently
//! generated metafiles/fax lines and small, exact format-specific rasters.
use super::{Scratch, lock_tiled_threshold_for_test, open};
use crate::loader::decode::{generate_directory_tree_thumb_decode_from_path, legacy::decode};
use crate::loader::{DecodeCancelFlag, ImageData};
use image::{Rgba, RgbaImage};

fn write(dir: &Scratch, name: &str, bytes: &[u8]) -> RgbaImage {
    let path = dir.0.join(name);
    std::fs::write(&path, bytes).unwrap();
    open(&path)
}

#[test]
fn legacy_registry_has_no_duplicates_or_document_associations() {
    let reg = crate::formats::FormatRegistry::new();
    assert_eq!(reg.formats.len(), reg.extensions.len());
    for ext in [
        "pct", "pict", "pgx", "pfm", "mng", "jng", "pcd", "g3", "koa", "iff", "lbm", "ras", "cut",
        "wap", "tbi",
    ] {
        assert!(reg.extensions.contains(ext), "{ext}");
    }
    #[cfg(windows)]
    for ext in ["wmf", "emf"] {
        assert!(reg.extensions.contains(ext))
    }
    for ext in ["bmq", "cine", "cs1", "dc2", "dsc", "ia"] {
        assert!(crate::raw_processor::is_raw_extension(&ext.to_uppercase()));
        assert!(reg.extensions.contains(ext));
    }
    #[cfg(windows)]
    for ext in ["pdf", "ofd", "dwg", "step", "stl"] {
        assert!(!reg.extensions.contains(ext))
    }
    assert!(crate::loader::is_maybe_animated("mng"));
}

#[test]
fn pfm_preserves_hdr_scale_endian_orientation_and_strip() {
    let _guard = lock_tiled_threshold_for_test();
    let dir = Scratch::new();
    let mut src = b"PF\n# scene linear\n1 2\n-2.0\n".to_vec();
    for c in [0.5f32, 0.0, 1.0, 1.5, 0.25, f32::NAN] {
        src.extend(c.to_le_bytes());
    }
    let cancel = DecodeCancelFlag::new();
    let ImageData::Hdr { hdr, .. } = decode("pfm", &src, &cancel, false).unwrap() else {
        panic!("no HDR")
    };
    assert_eq!(&hdr.rgba_f32[..], &[3., 0.5, 0., 1., 1., 0., 2., 1.]);
    let path = dir.0.join("scene.PFM");
    std::fs::write(&path, &src).unwrap();
    let strip =
        generate_directory_tree_thumb_decode_from_path(&path, 16, Default::default(), &cancel)
            .unwrap();
    assert_eq!(strip.logical_size, (1, 2));
    assert!(strip.reusable_full.is_none());
    assert!(strip.preview.rgba()[0] > strip.preview.rgba()[2]);
    let mut other = b"Pf\r\n1 1\r\n1\r\n".to_vec();
    other.extend(1.25f32.to_be_bytes());
    let ImageData::Hdr { hdr, .. } = decode("pfm", &other, &cancel, false).unwrap() else {
        panic!("no HDR")
    };
    assert_eq!(&hdr.rgba_f32[..], &[1.25, 1.25, 1.25, 1.]);
}

#[test]
fn pgx_scales_signed_and_unsigned_components() {
    let _guard = lock_tiled_threshold_for_test();
    let dir = Scratch::new();
    for bytes in [
        b"PG LM -12 3 1\n\x00\x08\x00\x00\xff\x07".as_slice(),
        b"PG ML + 16 3 1\n\x00\x00\x80\x00\xff\xff",
        b"PG ML + 8 3 1\n\x00\x80\xff",
    ] {
        let img = write(&dir, "test.PGX", bytes);
        assert_eq!(img.dimensions(), (3, 1));
        assert_eq!(
            img.pixels().map(|p| p[0]).collect::<Vec<_>>(),
            [0, 128, 255]
        );
    }
}

#[test]
fn sun_raster_padding_runs_and_cut_index_depths() {
    let _guard = lock_tiled_threshold_for_test();
    let dir = Scratch::new();
    let head = |d, k, n| {
        [0x59a66a95u32, 3, 1, d, n, k, 0, 0]
            .into_iter()
            .flat_map(u32::to_be_bytes)
            .collect::<Vec<_>>()
    };
    let mut ras = head(8, 2, 5);
    ras.extend([128, 2, 17, 128, 0]);
    let im = write(&dir, "line.ras", &ras);
    assert_eq!(im.as_raw(), &[17, 17, 17, 255].repeat(3));
    let mut ras = head(24, 1, 10);
    ras.extend([23, 44, 91, 0, 0, 0, 0, 0, 0, 255]);
    assert_eq!(write(&dir, "row.ras", &ras)[(0, 0)].0, [91, 44, 23, 255]);
    for (bytes, w) in [
        (&[1, 0x80, 0][..], 8u8),
        (&[1, 0x8f, 0][..], 2),
        (&[0x83, 21, 0][..], 3),
    ] {
        let mut cut = vec![w, 0, 1, 0, 0, 0, 3, 0];
        cut.extend_from_slice(bytes);
        // Second row keeps even tiny CUT samples above the scanner's size floor.
        cut[2] = 2;
        cut.extend_from_within(6..);
        let img = write(&dir, "index.cut", &cut);
        assert_eq!(img.dimensions(), (w as u32, 2));
        assert_eq!(
            img[(0, 0)][0],
            match w {
                8 => 255,
                2 => 136,
                _ => 21,
            }
        );
    }
}

fn iff_part(out: &mut Vec<u8>, name: &[u8], data: &[u8]) {
    out.extend(name);
    out.extend((data.len() as u32).to_be_bytes());
    out.extend(data);
    if data.len() % 2 == 1 {
        out.push(0)
    }
}

#[test]
fn iff_byterun_mask_and_chunky_palette() {
    let _guard = lock_tiled_threshold_for_test();
    let dir = Scratch::new();
    for chunky in [false, true] {
        let mut form = if chunky {
            b"PBM ".to_vec()
        } else {
            b"ILBM".to_vec()
        };
        let mut header = [0u8; 20];
        header[1] = 2;
        header[3] = 1;
        header[8] = if chunky { 8 } else { 1 };
        header[9] = if chunky { 2 } else { 1 };
        header[10] = 1;
        iff_part(&mut form, b"BMHD", &header);
        iff_part(&mut form, b"CMAP", &[0, 0, 0, 1, 2, 3]);
        iff_part(&mut form, b"ANNO", b"odd");
        let data = if chunky {
            &[1, 1, 0][..]
        } else {
            &[1, 0x80, 0, 1, 0x80, 0][..]
        };
        iff_part(&mut form, b"BODY", data);
        let mut bytes = Vec::new();
        iff_part(&mut bytes, b"FORM", &form);
        let im = write(&dir, if chunky { "c.lbm" } else { "a.IFF" }, &bytes);
        assert_eq!(im[(0, 0)].0, [1, 2, 3, 255]);
        assert_eq!(im[(1, 0)][3], 0);
    }
}

#[test]
fn koala_and_kodak_base_use_the_declared_raster() {
    let _guard = lock_tiled_threshold_for_test();
    let dir = Scratch::new();
    let mut koala = vec![0u8; 10003];
    koala[1] = 0x60;
    koala[2] = 0b00011011;
    koala[8002] = 0x12;
    koala[9002] = 3;
    let img = write(&dir, "colors.koa", &koala);
    assert_eq!(img.dimensions(), (320, 200));
    assert_eq!(img[(0, 0)].0, [0, 0, 0, 255]);
    assert_eq!(img[(2, 0)].0, [255; 4]);
    for x in [0, 2, 4, 6] {
        assert_eq!(img[(x, 0)], img[(x + 1, 0)])
    }
    let mut pcd = vec![0u8; 0x30000 + 768 * 512 * 3 / 2];
    pcd[2048..2055].copy_from_slice(b"PCD_IPI");
    pcd[0xe02] = 1;
    for row in pcd[0x30000..].chunks_exact_mut(768 * 3) {
        row[..1536].fill(100);
        row[1536..1920].fill(156);
        row[1920..].fill(137);
    }
    let im = write(&dir, "gray.pcd", &pcd);
    assert_eq!(im.dimensions(), (512, 768));
    assert_eq!(im[(12, 12)].0, [136, 136, 136, 255]);
}

#[test]
fn fax_has_white_background_and_black_mark() {
    let _guard = lock_tiled_threshold_for_test();
    let dir = Scratch::new();
    let img = write(&dir, "fax.g3", include_bytes!("../fixtures/fax.g3"));
    assert_eq!(img.dimensions(), (1728, 76));
    assert_eq!(img[(0, 0)].0, [255; 4]);
    assert_eq!(img[(500, 30)].0, [0, 0, 0, 255]);
    assert_eq!(img[(950, 30)].0, [255; 4]);
}

#[cfg(windows)]
#[test]
fn windows_metafiles_render_gdi_shapes_and_embedded_emf() {
    let _guard = lock_tiled_threshold_for_test();
    let dir = Scratch::new();
    // Rectangle and filled ellipse recorded with CreateEnhMetaFileW. GDI's
    // GetWinMetaFileBits also emits round-trip EMF data in WMFC comments.
    for (name, data) in [
        ("gdi.emf", include_bytes!("../fixtures/gdi.emf").as_slice()),
        ("gdi.wmf", include_bytes!("../fixtures/gdi.wmf").as_slice()),
        (
            "embedded.WMF",
            include_bytes!("../fixtures/embedded.wmf").as_slice(),
        ),
    ] {
        let im = write(&dir, name, data);
        assert_eq!(im.dimensions(), (320, 200));
        assert_eq!(im[(160, 100)].0, [188, 64, 0, 255]);
        assert_eq!(im[(6, 6)].0, [255; 4]);
    }
    let plain = write(
        &dir,
        "standard.wmf",
        &include_bytes!("../fixtures/gdi.wmf")[22..],
    );
    assert_eq!(plain.dimensions(), (319, 199));
    assert_eq!(plain[(160, 100)].0, [188, 64, 0, 255]);
}

#[test]
fn quickdraw_wireless_bitmap_and_taobao_jpeg() {
    let _guard = lock_tiled_threshold_for_test();
    let dir = Scratch::new();
    let rgb = [22, 128, 83].repeat(160);
    let pict = oxideav_pict::encode_rgb8(20, 8, &rgb, &Default::default()).unwrap();
    for name in ["mac.PCT", "mac.pict"] {
        let img = write(&dir, name, &pict);
        assert_eq!(img.dimensions(), (20, 8));
        assert!(img.pixels().all(|p| p.0 == [22, 128, 83, 255]));
    }
    let mut bytes = vec![0, 0, 8, 8];
    bytes.extend([0x80; 8]);
    let img = write(&dir, "old.wap", &bytes);
    assert_eq!(img[(0, 0)].0, [255; 4]);
    assert_eq!(img[(1, 0)].0, [0, 0, 0, 255]);
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut bytes)
        .encode(&rgb, 20, 8, image::ExtendedColorType::Rgb8)
        .unwrap();
    assert_eq!(
        write(&dir, "item.tbi", &bytes),
        write(&dir, "item.jpg", &bytes)
    );
}

fn chunk(out: &mut Vec<u8>, id: &[u8], v: &[u8]) {
    out.extend((v.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend(id);
    out.extend(v);
    out.extend(crc32fast::hash(&out[start..]).to_be_bytes());
}

#[test]
fn jng_color_and_lossless_alpha_are_combined_without_premultiplication() {
    let _guard = lock_tiled_threshold_for_test();
    let dir = Scratch::new();
    let mut bytes = b"\x8bJNG\r\n\x1a\n".to_vec();
    chunk(
        &mut bytes,
        b"JHDR",
        &[0, 0, 0, 2, 0, 0, 0, 1, 14, 8, 8, 0, 8, 0, 0, 0],
    );
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
        .encode(&[120; 6], 2, 1, image::ExtendedColorType::Rgb8)
        .unwrap();
    chunk(&mut bytes, b"JDAT", &jpeg);
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), Default::default());
    std::io::Write::write_all(&mut z, &[0, 0, 127]).unwrap();
    chunk(&mut bytes, b"IDAT", &z.finish().unwrap());
    chunk(&mut bytes, b"IEND", &[]);
    let img = write(&dir, "mask.jng", &bytes);
    assert_eq!(img[(0, 0)][3], 0);
    assert_eq!(img[(1, 0)][3], 127);
    assert!(img[(1, 0)][0].abs_diff(120) <= 1);
    bytes[18] ^= 1;
    assert!(decode("jng", &bytes, &DecodeCancelFlag::new(), false).is_err());
}

#[test]
fn mng_animation_keeps_timing_and_never_reuses_the_first_frame_for_the_movie() {
    let _guard = lock_tiled_threshold_for_test();
    let dir = Scratch::new();
    let mut bytes = b"\x8aMNG\r\n\x1a\n".to_vec();
    let header = [20u32, 10, 100, 2, 2, 50, 1]
        .into_iter()
        .flat_map(u32::to_be_bytes)
        .collect::<Vec<_>>();
    chunk(&mut bytes, b"MHDR", &header);
    chunk(&mut bytes, b"FRAM", &[3, 0, 2, 0, 0, 0, 0, 0, 0, 25]);
    for color in [[201, 2, 0, 255], [0, 25, 100, 127]] {
        let im = RgbaImage::from_pixel(20, 10, Rgba(color));
        let mut encoded = std::io::Cursor::new(Vec::new());
        im.write_to(&mut encoded, image::ImageFormat::Png).unwrap();
        bytes.extend(&encoded.get_ref()[8..]);
    }
    chunk(&mut bytes, b"MEND", &[]);
    let cancel = DecodeCancelFlag::new();
    let ImageData::Animated(frames) = decode("mng", &bytes, &cancel, false).unwrap() else {
        panic!("no animation")
    };
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0].delay.as_millis(), 250);
    assert_eq!(&frames[1].rgba()[..4], &[0, 25, 100, 127]);
    let img = write(&dir, "flip.mng", &bytes);
    assert_eq!(img[(0, 0)].0, [201, 2, 0, 255]);
    let strip = generate_directory_tree_thumb_decode_from_path(
        &dir.0.join("flip.mng"),
        16,
        Default::default(),
        &cancel,
    )
    .unwrap();
    assert!(strip.reusable_full.is_none());
    let disguised = dir.0.join("flip.jng");
    std::fs::write(&disguised, &bytes).unwrap();
    let strip =
        generate_directory_tree_thumb_decode_from_path(&disguised, 16, Default::default(), &cancel)
            .unwrap();
    assert!(strip.reusable_full.is_none());
}

#[test]
fn pfm_sampled_strip_matches_full_float_conversion() {
    let _guard = lock_tiled_threshold_for_test();
    let dir = Scratch::new();
    let mut bytes = b"Pf\n63 21\n1.0\n".to_vec();
    for i in 0..63 * 21 {
        bytes.extend((i as f32 / 1000.).to_be_bytes())
    }
    let cancel = DecodeCancelFlag::new();
    let ImageData::Hdr { hdr, .. } = decode("pfm", &bytes, &cancel, false).unwrap() else {
        panic!("expected HDR")
    };
    let (w, h, pixels) = crate::loader::hdr_directory_tree_strip_sdr_at_max_side(&hdr, 16).unwrap();
    let path = dir.0.join("map.pfm");
    std::fs::write(&path, &bytes).unwrap();
    let strip =
        generate_directory_tree_thumb_decode_from_path(&path, 16, Default::default(), &cancel)
            .unwrap();
    assert_eq!(strip.logical_size, (63, 21));
    assert_eq!((strip.preview.width, strip.preview.height), (w, h));
    assert_eq!(strip.preview.rgba(), pixels);
    assert!(strip.reusable_full.is_none());
}

#[test]
fn cine_thumbnail_retains_camera_grid_and_cannot_be_promoted_to_full_image() {
    let _guard = lock_tiled_threshold_for_test();
    #[cfg(windows)]
    let _com = crate::wic::ComGuard::new().unwrap();
    let dir = Scratch::new();
    // One 14-bit frame in a Phantom CINE with a setup block and offset table.
    let mut bytes = vec![0; 4096];
    bytes[..8].copy_from_slice(b"CI\x2c\0\x02\0\x01\0");
    for (at, value) in [
        (12, 1u32),
        (20, 1),
        (24, 44),
        (28, 128),
        (32, 2048),
        (44, 40),
        (48, 320),
        (52, 200),
        (56, 0x100001),
        (64, 128000),
        (128 + 792, 1234),
        (128 + 808, 3),
        (128 + 888, 1f32.to_bits()),
        (128 + 892, 1f32.to_bits()),
        (128 + 896, 14),
        (128 + 1568, 10_000_000),
        (2048, 4088),
        (4088, 8),
        (4092, 128000),
    ] {
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes())
    }
    for i in 0..64000u16 {
        bytes.extend(((i % 320) * 40).to_le_bytes())
    }
    let path = dir.0.join("video.cine");
    std::fs::write(&path, bytes).unwrap();
    let strip = generate_directory_tree_thumb_decode_from_path(
        &path,
        48,
        Default::default(),
        &DecodeCancelFlag::new(),
    )
    .unwrap();
    assert_eq!(strip.logical_size, (320, 200));
    assert_eq!((strip.preview.width, strip.preview.height), (48, 30));
    assert!(strip.reusable_full.is_none());
}

#[test]
fn invalid_sizes_short_data_and_cancelled_decodes_return_errors() {
    let cancel = DecodeCancelFlag::new();
    for (ext, _) in crate::formats::LEGACY_IMAGES {
        for data in [&[][..], &[0; 16], &[0xff; 80], &[1, 2, 3, 4]] {
            assert!(decode(ext, data, &cancel, false).is_err(), "{ext}");
        }
    }
    for invalid in [
        b"PF\n1 1\n0\nxxxx".as_slice(),
        b"Pf\n50000 50000\n1\n",
        b"Pf\n1 2\nNaN\n12345678",
    ] {
        assert!(decode("pfm", invalid, &cancel, false).is_err());
    }
    assert!(decode("pgx", b"PG ML +33 2 3\n123456789012345", &cancel, false).is_err());
    assert!(decode("cut", &[1, 0, 1, 0, 0, 0, 3, 0, 0x82, 0, 0], &cancel, false).is_err());
    cancel.cancel();
    assert!(decode("koa", &[0u8; 10001], &cancel, false).is_err());
}
