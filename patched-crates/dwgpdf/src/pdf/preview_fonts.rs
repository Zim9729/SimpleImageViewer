//! Track used glyphs across all layouts before embedding a host-supplied font.
//! Text measurement and drawing must use the same font for each character.
use super::builder::{char_to_winansi, encode_pdf_string};
use crate::error::{ConversionError, ConversionResult};
use hipdf::fonts::{Font, FontManager, FontType};
use hipdf::lopdf::{Document, ObjectId};
use std::collections::HashSet;
use std::fmt::Write;

#[derive(Default)]
pub(super) struct PreviewFonts {
    pub primary: Option<fn() -> Option<Vec<u8>>>,
    pub extra: Option<fn(char) -> Option<Vec<u8>>>,
    pub subset: Option<fn(&[u8], &[u16]) -> Option<Vec<u8>>>,
    faces: Vec<Face>,
    unsupported: HashSet<char>,
}

struct Face {
    font: Font,
    used: HashSet<u16>,
    tag: String,
}

impl PreviewFonts {
    fn add(&mut self, bytes: Vec<u8>) {
        if let Ok(font) = Font::from_bytes(bytes, None) {
            self.faces.push(Face {
                font,
                used: HashSet::new(),
                tag: format!("UF{}", self.faces.len()),
            });
        }
    }

    fn prepare(&mut self, text: &str) -> bool {
        if !text
            .chars()
            .any(|c| matches!(c, '∅' | '⌀') || (char_to_winansi(c).is_none() && !c.is_control()))
        {
            return false;
        }
        if let Some(load) = self.primary.take() {
            if let Some(data) = load() {
                self.add(data);
            }
        }
        if let Some(extra) = self.extra {
            for ch in text.chars() {
                if !ch.is_control() && self.index(ch).is_none() && self.unsupported.insert(ch) {
                    if let Some(data) = extra(ch) {
                        self.add(data);
                    }
                }
            }
        }
        !self.faces.is_empty()
    }

    fn index(&self, ch: char) -> Option<usize> {
        self.faces.iter().position(|face| {
            face.font
                .glyph_mapping
                .get(&(ch as u32))
                .is_some_and(|id| *id != 0)
        })
    }

    pub fn width(&mut self, text: &str) -> Option<f64> {
        if !self.prepare(text) {
            return None;
        }
        Some(
            text.chars()
                .map(|c| {
                    let font = &self.faces[self.index(c).unwrap_or(0)].font;
                    font.char_width(c, 1.0) as f64
                })
                .sum(),
        )
    }

    /// Return the initial resource and complete text-show operators. A font
    /// change inside BT/ET retains the text matrix, spacing and horizontal scale.
    pub fn encode(&mut self, text: &str, standard: String, size: f64) -> (String, String) {
        if !self.prepare(text) {
            return (standard, format!("({}) Tj", encode_pdf_string(text)));
        }
        let first = self.index(text.chars().next().unwrap()).unwrap_or(0);
        let mut current = first;
        let mut ops = String::from("(");
        for ch in text.chars() {
            let i = self.index(ch).unwrap_or(0);
            let face = &mut self.faces[i];
            if i != current {
                let _ = write!(ops, ") Tj\n/{} {:.5} Tf\n(", face.tag, size);
                current = i;
            }
            let id = face
                .font
                .glyph_mapping
                .get(&(ch as u32))
                .copied()
                .unwrap_or(face.font.missing_glyph_id);
            face.used.insert(id);
            let [hi, lo] = id.to_be_bytes();
            let _ = write!(ops, "\\{:03o}\\{:03o}", hi, lo);
        }
        ops.push_str(") Tj");
        (self.faces[first].tag.clone(), ops)
    }

    pub fn embed(&mut self, pdf: &mut Document) -> ConversionResult<Vec<(ObjectId, String)>> {
        let mut resources = Vec::new();
        for mut face in self.faces.drain(..) {
            if face.used.is_empty() {
                continue;
            }
            if let (Some(subset), FontType::TrueType { data }) =
                (self.subset, &mut face.font.font_type)
            {
                face.used.insert(0);
                let mut gids: Vec<_> = face.used.iter().copied().collect();
                gids.sort_unstable();
                if let Some(bytes) = subset(data, &gids) {
                    *data = bytes;
                    face.font
                        .glyph_mapping
                        .retain(|_, id| face.used.contains(id));
                    face.font
                        .glyph_widths
                        .retain(|id, _| face.used.contains(id));
                }
            }
            let (id, _) = FontManager::new()
                .embed_font(pdf, face.font)
                .map_err(|e| ConversionError::PdfGeneration(e.to_string()))?;
            resources.push((id, face.tag));
        }
        Ok(resources)
    }
}
