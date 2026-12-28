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

use super::*;

fn request(ext: &str) -> Request {
    Request {
        ext: ext.into(),
        view: View::default(),
        thumbnail: Some(128),
    }
}
const OBJ: &[u8] =
    b"mtllib nonexistent.mtl\nv 0 0 0\nv 3 0 0\nv 2 2 1\nv 0 2 1\nf -4/1 -3/2 -2/3 -1/4\n";
const MESH:&[u8]=b"solid test\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 3 0 0\nvertex 0 2 1\nendloop\nendfacet\nendsolid test\n";

#[test]
fn preview_formats_are_separate_from_default_image_associations() {
    let registry = crate::formats::FormatRegistry::new();
    for (ext, _) in FORMATS {
        assert!(crate::scanner::is_supported_extension(
            std::ffi::OsStr::new(&ext.to_uppercase())
        ));
        assert!(!registry.extensions.contains(*ext));
    }
    assert!(!supported("ska"));
}

#[test]
fn model_view_and_mesh_overlay_change_the_render() {
    let mut req = request("obj");
    let first = render(&req, OBJ).unwrap();
    assert_eq!(first.triangles, 2);
    assert_eq!(first.logical, (1680, 1260));
    assert_eq!(first.pixels.dimensions(), (128, 96));
    req.view.azimuth = 90;
    let turned = render(&req, OBJ).unwrap();
    assert_ne!(turned.pixels, first.pixels);
    req.view.edges = true;
    assert_ne!(render(&req, OBJ).unwrap().pixels, turned.pixels);
    req.view.detail = true;
    assert_eq!(render(&req, OBJ).unwrap().logical, (3000, 2250));
}

#[test]
fn cached_geometry_matches_fresh_projection_and_rejects_truncation() {
    let mut req = request("obj");
    let (_, faces) = model::render_mesh(&req, OBJ, false, true).unwrap();
    assert_eq!(faces.len(), 144);
    req.view.azimuth = 75;
    req.view.edges = true;
    let (cached, _) = model::render_mesh(&req, &faces, true, false).unwrap();
    assert_eq!(cached.pixels, render(&req, OBJ).unwrap().pixels);
    assert!(model::render_mesh(&req, &faces[1..], true, false).is_err());
    assert!(model::render_mesh(&req, &[255; 72], true, false).is_err());
}
#[test]
fn stl_with_solid_binary_header_matches_ascii() {
    let mut bytes = vec![0; 80];
    bytes[..5].copy_from_slice(b"solid");
    bytes.extend(1_u32.to_le_bytes());
    for value in [0_f32, 0., 1., 0., 0., 0., 3., 0., 0., 0., 2., 1.] {
        bytes.extend(value.to_le_bytes())
    }
    bytes.extend([0; 2]);
    let req = request("stl");
    assert_eq!(
        render(&req, MESH).unwrap().pixels,
        render(&req, &bytes).unwrap().pixels
    );
    bytes.pop();
    assert!(render(&req, &bytes).is_err());
}

#[test]
fn corrupt_mesh_and_unsupported_assemblies_are_rejected() {
    for (ext, data) in [
        ("obj", "v 0 0 0\nv 1 0 1\nv 1 2 1\nf 1 2 4"),
        ("obj", "v inf 0 0\nv 1 0 1\nv 1 2 1\nf 1 2 3"),
        ("obj", "v 0 0 0\nv 1 0 1\nv 1 2 1\nf 0 2 3"),
        ("obj", "v 0 0 0\nv 0 0 0\nv 0 0 0\nf 1 2 3"),
        ("stl", "solid test\nfacet normal 0 0 1\n"),
        ("step", "ISO-10303-21;\nHEADER;\nENDSEC;\n"),
        ("stp", "not a valid file"),
        ("ofd", "PK\u{3}\u{4}corrupt archive"),
    ] {
        assert!(render(&request(ext), data.as_bytes()).is_err(), "{ext}")
    }
}

fn verify_pages(ext: &str, bytes: &[u8]) {
    let mut req = request(ext);
    let first = render(&req, bytes).unwrap();
    assert_eq!(first.pages, 2);
    assert_eq!(first.logical.0, NORMAL);
    assert_eq!(first.pixels.width(), 128);
    req.view.page = 1;
    req.view.detail = true;
    let second = render(&req, bytes).unwrap();
    assert_eq!(second.logical.0, DETAIL);
    let a = first.pixels[(64, 40)];
    let b = second.pixels[(64, 40)];
    assert!(a[0] > a[2] + 100 && b[2] > b[0] + 100);
    req.view.page = 2;
    assert!(render(&req, bytes).is_err());
}

#[test]
fn ofd_physical_size_pages_and_bounds() {
    verify_pages("ofd", include_bytes!("fixtures/layout.ofd"));
}

#[test]
#[cfg(windows)]
fn pdf_and_compatible_ai_use_the_requested_page() {
    for ext in ["pdf", "ai"] {
        verify_pages(ext, include_bytes!("fixtures/pages.pdf"));
    }
    assert!(render(&request("ai"), b"%!PS-Adobe-3.0\n%%EOF").is_err());
}

#[cfg(windows)]
#[test]
fn cad_linework_survives_small_thumbnails() {
    let line=b"0\nSECTION\n2\nENTITIES\n0\nLINE\n8\n0\n10\n0\n20\n0\n11\n200\n21\n120\n0\nENDSEC\n0\nEOF\n";
    let dwf = b"(DWF V00.55)\nL 0,0 800,500\nL 800,500 0,500\nL 0,500 0,0\n(EndOfDWF)\n";
    for (ext, data) in [("dxf", &line[..]), ("dwf", &dwf[..])] {
        let mut req = request(ext);
        let frame = render(&req, data).unwrap();
        assert!(frame.pixels.pixels().any(|p| p[0] < 252));
        req.thumbnail = Some(16);
        let small = render(&req, data).unwrap();
        assert_eq!(frame.logical, small.logical);
        assert_eq!(small.pixels.width().max(small.pixels.height()), 16);
        assert!(small.pixels.pixels().any(|p| p[0] < 255));
    }
    assert!(
        render(
            &request("dwg"),
            b"AC1027\x00\x00\x00\x00\x00\x00\x00\xff\xff\xff\xff"
        )
        .is_err()
    );
}

#[test]
fn preview_limits_and_cancellation_are_checked_before_rendering() {
    let req = request("ofd");
    for w in [0., -1., f64::NAN, f64::INFINITY, 201.] {
        assert!(req.size(w, 1.).is_err());
    }
    let flag = DecodeCancelFlag::new();
    flag.cancel();
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/preview/fixtures/layout.ofd");
    assert_eq!(
        load(&path, View::default(), None, &flag).unwrap_err(),
        crate::loader::DECODE_CANCELLED
    );
}

#[test]
fn loader_never_promotes_a_small_preview_into_an_editable_image() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/preview/fixtures/layout.ofd");
    let cancel = DecodeCancelFlag::new();
    let (thumb, logical) = load(&path, View::default(), Some(24), &cancel).unwrap();
    let (full, size) = load(&path, View::default(), None, &cancel).unwrap();
    assert!(thumb.preview.is_none());
    assert_eq!(thumb.width, 24);
    assert_eq!(full.preview.unwrap().pages, 2);
    assert_eq!(size, logical);
    assert_eq!(size, (full.width, full.height));
}

#[cfg(windows)]
#[test]
fn dwf_uses_manifest_thumbnail_and_ignores_textures() {
    use std::io::{Cursor, Write};
    let mut out = Cursor::new(Vec::new());
    let mut zip = zip::ZipWriter::new(&mut out);
    let opts = zip::write::SimpleFileOptions::default();
    zip.start_file("manifest.xml", opts).unwrap();
    zip.write_all(br#"<Manifest><Resource role="texture" href="large.png"/><Resource role="thumbnail" href="file\thumb.png"/></Manifest>"#).unwrap();
    for (name, side) in [("large.png", 32), ("file/thumb.png", 16)] {
        zip.start_file(name, opts).unwrap();
        let mut png = Cursor::new(Vec::new());
        RgbaImage::new(side, side)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        zip.write_all(&png.into_inner()).unwrap();
    }
    zip.finish().unwrap();
    let image = render(&request("dwf"), out.get_ref()).unwrap();
    assert_eq!(image.logical, (16, 16));
    assert!(image.embedded);
}
