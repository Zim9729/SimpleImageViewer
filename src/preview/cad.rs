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

//! Model-space sheet detection and bounded legacy DWG loading.
use acadrust::{CadDocument, entities::EntityType};
use dwgpdf::cad::bounds::{BoundingBox, Transform2D, is_non_model_space_entity};
use std::collections::HashSet;

// Legacy drawings imported from DGN can contain tens of thousands of orphan
// line-style components. These are not entities or LTYPE records. Retain every
// drawing, block, table and layout handle, including custom entity classes.
fn dgn_heavy(bytes: &[u8]) -> Option<CadDocument> {
    use acadrust::io::{
        dwg::{
            DwgReader,
            dwg_document_builder::DwgDocumentBuilder,
            dwg_stream_readers::{
                classes_reader, handle_reader, header_reader, object_reader::DwgObjectReader,
            },
        },
        dxf::code_page,
    };
    if !bytes.starts_with(b"AC1015") || bytes.len() < 8 * 1024 * 1024 {
        return None;
    }
    let mut reader = DwgReader::from_stream(std::io::Cursor::new(bytes));
    let info = reader.read_file_header().ok()?;
    let version = acadrust::types::DxfVersion::parse(&info.version_string)?;
    let enc = code_page::encoding_from_dwg_code_page(info.code_page);
    let maint = info.acad_maintenance_version;
    let mut section = |name: &str| reader.get_section_buffer(name, &info).ok();
    let classes =
        classes_reader::read_classes_with_encoding(&section("AcDb:Classes")?, version, maint, enc)
            .ok()?;
    let unused: HashSet<_> = classes
        .iter()
        .filter(|c| {
            !c.is_an_entity
                && c.class_number >= 500
                && matches!(
                    c.dxf_name.as_str(),
                    "LSSTROKEPATTERNCOMPONENT"
                        | "LSINTERNALCOMPONENT"
                        | "LSCOMPOUNDCOMPONENT"
                        | "LSPOINTCOMPONENT"
                        | "LSSYMBOLCOMPONENT"
                )
        })
        .map(|c| c.class_number as i16)
        .collect();
    if unused.is_empty() {
        return None;
    }
    let mut handles = handle_reader::read_handles(&section("AcDb:Handles")?).ok()?;
    let count = handles.len();
    let probe =
        DwgObjectReader::new(section("AcDb:AcDbObjects")?, version, Default::default()).ok()?;
    for offset in handles.values_mut() {
        *offset = offset.checked_sub(info.objects_base_offset)?;
    }
    handles.retain(|_, offset| {
        !probe
            .type_code_at(*offset as usize)
            .is_ok_and(|code| unused.contains(&code))
    });
    drop(probe);
    if count - handles.len() < 1024 {
        return None;
    }
    let mut doc = CadDocument::with_version(version);
    doc.maintenance_version = maint;
    doc.dwg_source_version = Some(version);
    doc.classes = classes;
    doc.header =
        header_reader::read_header_with_encoding(&section("AcDb:Header")?, version, maint, enc)
            .ok()?;
    doc.header.code_page = code_page::dwg_code_page_name(info.code_page).into();
    let objects =
        DwgObjectReader::with_encoding(section("AcDb:AcDbObjects")?, version, handles, enc).ok()?;
    DwgDocumentBuilder::new(objects).build(&mut doc);
    if !doc.layers.iter().any(|l| l.is_plottable) {
        for layer in doc.layers.iter_mut() {
            let name = layer.name.to_ascii_lowercase();
            layer.is_plottable = name != "defpoints" && !name.contains("nplt");
        }
    }
    restore_viewport_pair(&mut doc);
    Some(doc)
}

// The R2000 reader can leave viewport IDs at zero. Only restore the pair
// when there is exactly one sheet viewport and one model window in its layout.
fn restore_viewport_pair(doc: &mut CadDocument) {
    let mut layouts = std::collections::HashMap::new();
    for e in doc.entities() {
        if let EntityType::Viewport(v) = e {
            let overall = (v.center.x - v.view_center.x).abs() < 1e-6
                && (v.center.y - v.view_center.y).abs() < 1e-6
                && (v.height - v.view_height).abs() < 1e-6;
            layouts
                .entry(v.common.owner_handle)
                .or_insert_with(Vec::new)
                .push((v.common.handle, v.id, overall));
        }
    }
    for group in layouts.values() {
        if let &[(a, 0, one), (b, 0, two)] = group.as_slice()
            && one != two
        {
            for (handle, overall) in [(a, one), (b, two)] {
                if let Some(EntityType::Viewport(v)) = doc.get_entity_mut(handle) {
                    v.id = if overall { 1 } else { 2 };
                }
            }
        }
    }
}

// Use frame geometry only. Attribute alignment points and labels can extend far
// outside the printed sheet. A valid border must include all four outer edges.
fn border(lines: &[(f64, f64, f64, f64)]) -> Option<BoundingBox> {
    let mut b = BoundingBox::new();
    for &(x, y, u, v) in lines {
        b.update_point(x, y);
        b.update_point(u, v);
    }
    if !b.is_valid() || b.width().min(b.height()) < 1e-5 {
        return None;
    }
    let eps = b.width().max(b.height()) * 0.002;
    let mut sides = [false; 4];
    for &(x, y, u, v) in lines {
        if (x - u).abs() < eps && (y - v).abs() >= b.height() - eps {
            sides[0] |= (x - b.min_x).abs() < eps;
            sides[1] |= (x - b.max_x).abs() < eps;
        }
        if (y - v).abs() < eps && (x - u).abs() >= b.width() - eps {
            sides[2] |= (y - b.min_y).abs() < eps;
            sides[3] |= (y - b.max_y).abs() < eps;
        }
    }
    sides.iter().all(|x| *x).then_some(b)
}
fn frame_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let n = name.as_bytes();
    name.contains("图框")
        || name.contains("圖框")
        || name.contains("titleblock")
        || name.contains("title block")
        || name.contains("sheet")
        || name.contains("border")
        || name.contains("frame")
        || n.windows(2).enumerate().any(|(i, s)| {
            s[0] == b'a'
                && (b'0'..=b'5').contains(&s[1])
                && (i == 0 || !n[i - 1].is_ascii_alphanumeric())
                && n.get(i + 2).is_none_or(|b| !b.is_ascii_digit())
        })
}
fn sheets(doc: &CadDocument) -> Vec<BoundingBox> {
    let mut frames = Vec::new();
    let mut blocks = std::collections::HashMap::new();
    for e in doc.model_space_entities() {
        let EntityType::Insert(i) = e else { continue };
        if is_non_model_space_entity(e)
            || e.as_entity().is_invisible()
            || !frame_name(&i.block_name)
            || i.normal.z <= 0.
            || i.rotation.sin().abs().min(i.rotation.cos().abs()) > 1e-5
        {
            continue;
        }
        if doc
            .layers
            .get(e.as_entity().layer())
            .is_some_and(|l| !l.is_plottable || l.is_off() || l.is_frozen())
        {
            continue;
        }
        let rect = blocks.entry(i.block_name.as_str()).or_insert_with(|| {
            let mut lines = Vec::new();
            for child in doc.entities_in_block(&i.block_name) {
                match child {
                    EntityType::Line(l) => {
                        lines.push((l.start.x, l.start.y, l.end.x, l.end.y));
                    }
                    // Title borders are also drawn as one closed rectangle
                    // polyline. Treat its segments like loose lines, skipping
                    // curved bulges whose chord would fake an edge.
                    EntityType::LwPolyline(p) => {
                        let vertices = &p.vertices;
                        let count = vertices.len();
                        for (index, v) in vertices.iter().enumerate() {
                            if v.bulge.abs() > 1e-9 {
                                continue;
                            }
                            let Some(next) =
                                vertices.get(index + 1).or(if p.is_closed && count > 2 {
                                    vertices.first()
                                } else {
                                    None
                                })
                            else {
                                continue;
                            };
                            lines.push((
                                v.location.x,
                                v.location.y,
                                next.location.x,
                                next.location.y,
                            ));
                        }
                    }
                    _ => {}
                }
                if lines.len() > 4096 {
                    return None;
                }
            }
            border(&lines)
        });
        let Some(rect) = *rect else { continue };
        let Some(block) = doc.block_records.get(&i.block_name) else {
            continue;
        };
        let base = block.base_point;
        let transform = Transform2D::from_trs(
            i.insert_point.x,
            i.insert_point.y,
            i.rotation,
            i.x_scale(),
            i.y_scale(),
        );
        let mut b = BoundingBox::new();
        for (x, y) in [(rect.min_x, rect.min_y), (rect.max_x, rect.max_y)] {
            let (u, v) = transform.apply(x - base.x, y - base.y);
            b.update_point(u, v);
        }
        let aspect = b.width() / b.height();
        if !b.is_valid() || !(0.4..=2.5).contains(&aspect) {
            continue;
        }
        let pad = b.height().min(b.width()) * 0.008;
        b.min_x -= pad;
        b.max_x += pad;
        b.min_y -= pad;
        b.max_y += pad;
        if !frames.iter().any(|old: &BoundingBox| {
            (old.min_x - b.min_x).abs() < pad
                && (old.min_y - b.min_y).abs() < pad
                && (old.max_x - b.max_x).abs() < pad
                && (old.max_y - b.max_y).abs() < pad
        }) {
            frames.push(b);
        }
        if frames.len() >= 512 {
            break;
        }
    }
    if frames.len() < 2 {
        return Vec::new();
    }
    // Gridded electrical drawings sometimes use the next column for an
    // unframed connector diagram. Offer an additional view only for a dense
    // cluster of small annotations beside an established row of frames.
    let mut details = Vec::new();
    if frames.len() <= 128 {
        let labels: Vec<_> = doc
            .model_space_entities()
            .filter_map(|e| {
                if is_non_model_space_entity(e) || e.as_entity().is_invisible() {
                    return None;
                }
                match e {
                    EntityType::MText(t) if !t.value.trim().is_empty() => {
                        Some((t.insertion_point, t.height))
                    }
                    EntityType::Text(t) if !t.value.trim().is_empty() => {
                        Some((t.insertion_point, t.height))
                    }
                    _ => None,
                }
            })
            .take(100_000)
            .collect();
        for frame in &frames {
            let w = frame.width();
            let h = frame.height();
            let same_row = |b: &BoundingBox| {
                (b.min_y - frame.min_y).abs() < h * 0.15 && (b.width() - w).abs() < w * 0.15
            };
            if !frames
                .iter()
                .any(|b| same_row(b) && (frame.min_x - b.max_x).abs() < w * 0.25)
            {
                continue;
            }
            let next = BoundingBox {
                min_x: frame.max_x,
                min_y: frame.min_y,
                max_x: frame.max_x + w * 1.12,
                max_y: frame.max_y,
            };
            if frames.iter().any(|b| {
                b.min_x > frame.min_x
                    && b.min_x < next.max_x
                    && b.min_y < next.max_y
                    && b.max_y > next.min_y
            }) {
                continue;
            }
            let count = labels
                .iter()
                .filter(|(p, size)| {
                    *size > 0.
                        && *size < h / 12.
                        && p.x > next.min_x
                        && p.x < next.max_x
                        && p.y > next.min_y
                        && p.y < next.max_y
                })
                .take(12)
                .count();
            if count == 12 {
                details.push(next)
            }
        }
    }
    frames.sort_by(|a, b| b.max_y.total_cmp(&a.max_y));
    let mut rest = frames.as_mut_slice();
    while let Some(top) = rest.first() {
        let limit = top.max_y - top.height() * 0.2;
        let n = rest.partition_point(|b| b.max_y >= limit);
        if n == 0 {
            break;
        }
        let (row, more) = rest.split_at_mut(n);
        row.sort_by(|a, b| a.min_x.total_cmp(&b.min_x));
        rest = more;
    }
    frames.extend(details);
    frames
}
mod fonts;
fn perf(stage: &str, start: std::time::Instant) {
    if std::env::var_os("SIV_PERF").is_some() {
        eprintln!(
            "[perf] {stage} {:.1}ms",
            start.elapsed().as_secs_f64() * 1000.
        );
    }
}
pub(super) fn drawing(
    bytes: &[u8],
    mut options: dwgpdf::ConversionOptions,
) -> super::Result<(Vec<u8>, Vec<[f32; 4]>)> {
    let t = std::time::Instant::now();
    let mut doc = match dgn_heavy(bytes) {
        Some(doc) => doc,
        None => dwgpdf::cad::load_cad_from_bytes(bytes).map_err(|e| e.to_string())?,
    };
    perf("cad-parse", t);
    for e in doc.entities_mut() {
        if let EntityType::RasterImage(image) = e {
            image.file_path.clear();
        }
    }
    let t = std::time::Instant::now();
    let frames = sheets(&doc);
    perf("cad-sheets", t);
    // A zero PDF stroke is a device hairline at every magnification. Explicit
    // widths, tapers and filled outlines remain in the drawing's own units.
    options.min_line_width_pt = 0.0;
    let t = std::time::Instant::now();
    let out = dwgpdf::pdf::builder::CadToPdfBuilder::new(&doc, options)
        .map_err(|e| e.to_string())?
        .with_fallback(fonts::primary)
        .with_glyph_support(fonts::extra, fonts::subset)
        .build_with_sheets(&frames)
        .map_err(|e| e.to_string());
    perf("cad-pdf-build", t);
    if std::env::var_os("SIV_PERF").is_some()
        && let Ok((pdf, _)) = &out
    {
        eprintln!("[perf] cad-pdf-bytes {}", pdf.len());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn magnification_preserves_small_circle_and_tapered_polyline() {
        use super::super::{Region, Request, windows_pdf::Document};
        // A large extent makes the contact radius smaller than 0.15 page points.
        let dxf=b"0\nSECTION\n2\nENTITIES\n0\nLINE\n8\n0\n10\n0\n20\n0\n11\n10000\n21\n0\n0\nLINE\n8\n0\n10\n0\n20\n10000\n11\n10000\n21\n10000\n0\nCIRCLE\n8\n0\n10\n5000\n20\n5000\n40\n0.22\n0\nLWPOLYLINE\n8\n0\n90\n2\n70\n0\n10\n4999\n20\n5000\n40\n0.8\n41\n0\n10\n4999.6\n20\n5000\n0\nENDSEC\n0\nEOF\n";
        let (pdf, _) = drawing(
            dxf,
            dwgpdf::ConversionOptions {
                min_line_width_pt: 0.022,
                export_layers: false,
                ..Default::default()
            },
        )
        .unwrap();
        let doc = Document::open(&pdf).unwrap();
        let req = Request {
            ext: "dxf".into(),
            view: Default::default(),
            thumbnail: None,
        };
        let region = Region([499800, 499800, 500200, 500200, 800, 800]);
        let out = doc.draw_region(&req, true, Some(region)).unwrap();
        let ink = |x, y| out.pixels.get_pixel(x, y)[0] < 160;
        assert!(!ink(400, 400));
        let edge_pixels = (425..460).filter(|&x| ink(x, 400)).count();
        assert!(
            (1..=3).contains(&edge_pixels),
            "expected a hairline, got {edge_pixels} pixels"
        );
        assert!((195..240).any(|x| ink(x, 435) && ink(x, 365)));
        assert!(!ink(310, 435));
    }
    #[test]
    fn frame_requires_all_four_edges() {
        let lines = [
            (0., 0., 420., 0.),
            (420., 297., 0., 297.),
            (0., 297., 0., 0.),
            (420., 0., 420., 297.),
            (91., 54., 341., 54.),
        ];
        assert!(border(&lines[..3]).is_none());
        let rect = border(&lines).unwrap();
        assert_eq!((rect.width(), rect.height()), (420., 297.));
        assert!(frame_name("A3H"));
        assert!(frame_name("设计图框"));
        assert!(!frame_name("Plug and Socket"));
    }
    #[test]
    fn two_drawing_frames_have_distinct_vector_pages() {
        let mut s =
            String::from("0\nSECTION\n2\nBLOCKS\n0\nBLOCK\n2\nA3H\n70\n0\n10\n0\n20\n0\n30\n0\n");
        for (x, y, u, v) in [
            (0, 0, 420, 0),
            (420, 0, 420, 297),
            (420, 297, 0, 297),
            (0, 297, 0, 0),
        ] {
            s.push_str(&format!(
                "0\nLINE\n8\n0\n10\n{x}\n20\n{y}\n11\n{u}\n21\n{v}\n"
            ));
        }
        s.push_str("0\nENDBLK\n0\nENDSEC\n0\nSECTION\n2\nENTITIES\n");
        for x in [500, 0] {
            s.push_str(&format!("0\nINSERT\n8\n0\n2\nA3H\n10\n{x}\n20\n0\n30\n0\n"));
        }
        s.push_str("0\nCIRCLE\n8\n0\n10\n210\n20\n148\n40\n90\n0\nLINE\n8\n0\n10\n510\n20\n10\n11\n900\n21\n280\n0\nENDSEC\n0\nEOF\n");
        let doc = dwgpdf::cad::load_cad_from_bytes(s.as_bytes()).unwrap();
        let frames = sheets(&doc);
        assert_eq!(frames.len(), 2);
        assert!(frames[0].max_x < frames[1].min_x);
        let mut req = super::super::Request {
            ext: "dxf".into(),
            thumbnail: Some(640),
            view: Default::default(),
        };
        let mut images = vec![];
        for i in 0..3 {
            req.view.page = i;
            let out = super::super::render(&req, s.as_bytes()).unwrap();
            assert_eq!(out.pages, 3);
            assert!(!out.embedded);
            images.push(out.pixels);
        }
        assert_eq!(images[1].dimensions(), images[2].dimensions());
        assert_ne!(images[1].as_raw(), images[2].as_raw());
    }

    fn framed_dxf() -> String {
        let mut s =
            String::from("0\nSECTION\n2\nBLOCKS\n0\nBLOCK\n2\nA3H\n70\n0\n10\n0\n20\n0\n30\n0\n");
        for (x, y, u, v) in [
            (0, 0, 420, 0),
            (420, 0, 420, 297),
            (420, 297, 0, 297),
            (0, 297, 0, 0),
        ] {
            s.push_str(&format!(
                "0\nLINE\n8\n0\n10\n{x}\n20\n{y}\n11\n{u}\n21\n{v}\n"
            ));
        }
        s.push_str("0\nENDBLK\n0\nENDSEC\n0\nSECTION\n2\nENTITIES\n");
        for x in [500, 0] {
            s.push_str(&format!("0\nINSERT\n8\n0\n2\nA3H\n10\n{x}\n20\n0\n30\n0\n"));
        }
        s.push_str("0\nCIRCLE\n8\n0\n10\n210\n20\n148\n40\n90\n0\nLINE\n8\n0\n10\n510\n20\n10\n11\n900\n21\n280\n0\nENDSEC\n0\nEOF\n");
        s
    }

    #[test]
    fn mixed_chinese_and_engineering_symbols_match_full_font_rendering() {
        use super::super::{Request, windows_pdf::Document};
        use dwgpdf::pdf::builder::CadToPdfBuilder;
        let Some(primary) = fonts::primary() else {
            return;
        };
        let face = ttf_parser::Face::parse(&primary, 0).unwrap();
        if face.glyph_index('图').is_none()
            || face.glyph_index('⌀').is_some()
            || fonts::extra('⌀').is_none()
        {
            return;
        }
        let source = b"0\nSECTION\n2\nENTITIES\n0\nLINE\n8\n0\n10\n0\n20\n0\n11\n200\n21\n0\n0\nTEXT\n8\n0\n10\n20\n20\n12\n40\n20\n1\n\\U+56FE\\U+2300\\U+7EB8\n0\nENDSEC\n0\nEOF\n";
        let doc = dwgpdf::cad::load_cad_from_bytes(source).unwrap();
        let make = |subset: fn(&[u8], &[u16]) -> Option<Vec<u8>>| {
            CadToPdfBuilder::new(&doc, Default::default())
                .unwrap()
                .with_fallback(fonts::primary)
                .with_glyph_support(fonts::extra, subset)
                .build()
                .unwrap()
        };
        let full = make(|_, _| None);
        let reduced = make(fonts::subset);
        let has = |s: &[u8]| reduced.windows(s.len()).any(|w| w == s);
        assert!(has(b"/UF0 ") && has(b"/UF1 "));
        assert!(has(b") Tj\n/UF1 ") && has(b") Tj\n/UF0 "));
        if face.is_subsetting_allowed() {
            assert!(reduced.len() < full.len());
        }
        let req = Request {
            ext: "dxf".into(),
            view: Default::default(),
            thumbnail: Some(900),
        };
        let render = |bytes: &[u8]| {
            Document::open(bytes)
                .unwrap()
                .draw(&req, true)
                .unwrap()
                .pixels
        };
        let reference = render(&full);
        let image = render(&reduced);
        assert_eq!(reference.dimensions(), image.dimensions());
        assert!(reference.pixels().filter(|p| p[0] < 160).count() > 1200);
        assert!(
            reference
                .as_raw()
                .iter()
                .zip(image.as_raw())
                .all(|(&a, &b)| a.abs_diff(b) <= 2)
        );
    }

    #[test]
    fn lwpolyline_frames_require_real_closing_edges() {
        let template = framed_dxf();
        let start = template.find("0\nLINE\n").unwrap();
        let end = template.find("0\nENDBLK\n").unwrap();
        for (closed, bulge, expected) in [(1, 0, 2), (0, 0, 0), (1, 1, 0)] {
            let mut src = template.clone();
            src.replace_range(start..end, &format!("0\nLWPOLYLINE\n8\n0\n90\n4\n70\n{closed}\n10\n0\n20\n0\n42\n{bulge}\n10\n420\n20\n0\n10\n420\n20\n297\n10\n0\n20\n297\n"));
            let doc = dwgpdf::cad::load_cad_from_bytes(src.as_bytes()).unwrap();
            assert_eq!(
                sheets(&doc).len(),
                expected,
                "closed={closed}, bulge={bulge}"
            );
        }
    }

    #[test]
    fn sheet_partition_keeps_bulges_and_widths_crossing_the_border() {
        use super::super::{Request, windows_pdf::Document};
        // The arc's two endpoints and the wide stroke's centreline are
        // outside the crop. Both contribute visible ink inside the frame.
        let extra = "0\nLWPOLYLINE\n8\n0\n90\n2\n70\n0\n10\n40\n20\n318\n42\n1\n10\n200\n20\n318\n0\nLWPOLYLINE\n8\n0\n90\n2\n70\n0\n43\n42\n10\n250\n20\n310\n10\n370\n20\n310\n";
        let src = framed_dxf().replace("0\nENDSEC\n0\nEOF", &format!("{extra}0\nENDSEC\n0\nEOF"));
        let mut req = Request {
            ext: "dxf".into(),
            thumbnail: Some(900),
            view: Default::default(),
        };
        req.view.page = 1;
        let render = |export_layers| {
            let options = dwgpdf::ConversionOptions {
                export_layers,
                mode: dwgpdf::ConversionMode::Crop {
                    offset_x: -110.0,
                    offset_y: -57.0,
                    width: Some(1190.0),
                    height: Some(480.0),
                },
                background_color: Some("#DEEAF8".into()),
                ..Default::default()
            };
            let (pdf, frames) = drawing(src.as_bytes(), options).unwrap();
            assert_eq!(frames.len(), 2);
            Document::open(&pdf)
                .unwrap()
                .draw(&req, true)
                .unwrap()
                .pixels
        };
        let shared = render(true);
        let split = render(false);
        assert_eq!(shared.dimensions(), split.dimensions());
        let dark = |p: &image::Rgba<u8>| p[0].min(p[1]).min(p[2]) < 150;
        let mismatch = shared
            .pixels()
            .zip(split.pixels())
            .filter(|(a, b)| dark(a) != dark(b))
            .count();
        assert!(mismatch < 12, "changed ink at {mismatch} pixels");
        assert!(
            split
                .pixels()
                .filter(|p| p[0] > 210 && p[0] < 235 && p[2] > 240)
                .count()
                > 200_000
        );
        for (xs, ys) in [(200..320, 100..145), (560..730, 13..21)] {
            assert!(
                xs.into_iter()
                    .any(|x| ys.clone().any(|y| dark(split.get_pixel(x, y))))
            );
        }
    }

    #[test]
    fn sheet_region_render_matches_overview_region_render() {
        use super::super::{Region, Request, windows_pdf::Document};
        let source = framed_dxf();
        let (pdf, rects) = drawing(source.as_bytes(), Default::default()).unwrap();
        assert!(rects.len() >= 2, "sheet frames must be reported");
        // The generated page dictionaries are uncompressed, so the overview
        // media box is readable for converting frame points into the relative
        // millionths region renders use.
        let marker = b"/MediaBox[0 0 ";
        let at = pdf
            .windows(marker.len())
            .position(|w| w == marker)
            .expect("overview media box");
        let tail = &pdf[at + marker.len()..];
        let end = tail.iter().position(|c| *c == b']').unwrap();
        let text = std::str::from_utf8(&tail[..end]).unwrap();
        let mut parts = text.split(' ');
        let page_w: f32 = parts.next().unwrap().parse().unwrap();
        let page_h: f32 = parts.next().unwrap().parse().unwrap();
        // A window well inside the first frame, away from its border.
        let frame = rects[0];
        let (x0, y0) = (
            frame[0] + (frame[2] - frame[0]) * 0.25,
            frame[1] + (frame[3] - frame[1]) * 0.25,
        );
        let (x1, y1) = (
            frame[0] + (frame[2] - frame[0]) * 0.75,
            frame[1] + (frame[3] - frame[1]) * 0.75,
        );
        // Render millionths measure down from the page top while the frame
        // rectangles use the bottom-up user space, so y is flipped here.
        let mil = |v: f32, total: f32| (v / total * 1_000_000.).round() as u32;
        let region = Region([
            mil(x0, page_w),
            mil(page_h - y1, page_h),
            mil(x1, page_w),
            mil(page_h - y0, page_h),
            480,
            270,
        ]);
        let req = Request {
            ext: "dxf".into(),
            view: Default::default(),
            thumbnail: None,
        };
        let direct = Document::open(&pdf).unwrap();
        let mut tunneled = Document::open(&pdf).unwrap();
        tunneled.set_sheet_frames(rects);
        let expected = direct.draw_region(&req, true, Some(region)).unwrap();
        let actual = tunneled.draw_region(&req, true, Some(region)).unwrap();
        assert_eq!(expected.pixels.dimensions(), actual.pixels.dimensions());
        // Rasterizing the same vector window through two different pages can
        // differ in occasional antialiasing intensities even when geometry
        // matches exactly, so compare structurally instead of byte-wise: ink
        // coverage must coincide nearly everywhere and no pixel may shift by
        // more than antialiasing noise.
        let mut ink_mismatch = 0usize;
        let mut strong_delta = 0usize;
        let mut max_delta = 0u8;
        for (a, b) in expected.pixels.pixels().zip(actual.pixels.pixels()) {
            let ink_a = a[0] < 200 || a[1] < 200 || a[2] < 200;
            let ink_b = b[0] < 200 || b[1] < 200 || b[2] < 200;
            if ink_a != ink_b {
                ink_mismatch += 1;
            }
            let delta = (0..3)
                .map(|c| (a[c] as i32 - b[c] as i32).unsigned_abs() as u8)
                .max()
                .unwrap_or(0);
            max_delta = max_delta.max(delta);
            if delta > 64 {
                strong_delta += 1;
            }
        }
        let total = expected.pixels.as_raw().len() / 4;
        assert!(
            ink_mismatch * 100 < total,
            "ink coverage diverged: {ink_mismatch} of {total} pixels"
        );
        assert_eq!(strong_delta, 0, "no pixel may jump by more than AA noise");
        assert!(
            max_delta <= 64,
            "intensity delta {max_delta} exceeds AA noise"
        );
        assert!(
            actual
                .pixels
                .pixels()
                .any(|p| p[0] < 200 || p[1] < 200 || p[2] < 200),
            "the region must contain the circle"
        );
    }
}
