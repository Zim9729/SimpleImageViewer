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

//! Only local, named system fonts may be embedded in the in-memory PDF.
use std::{ffi::c_void, io::Read, ptr::null_mut, sync::OnceLock};
use ttf_parser::{Face, GlyphId, Permissions};
use windows::Win32::{Graphics::Gdi::*, System::Memory::*};

const MAX_FONT: u64 = 32 * 1024 * 1024;

fn read_face(name: &str) -> Option<Vec<u8>> {
    let dir = std::path::PathBuf::from(std::env::var_os("SystemRoot")?).join("Fonts");
    let file = std::fs::File::open(dir.join(name)).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_FONT {
        return None;
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_FONT + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() > MAX_FONT as usize || !bytes.starts_with(b"\0\x01\0\0") {
        return None;
    }
    let face = Face::parse(&bytes, 0).ok()?;
    if !face.is_outline_embedding_allowed()
        || !matches!(
            face.permissions()?,
            Permissions::Installable | Permissions::Editable | Permissions::PreviewAndPrint
        )
    {
        return None;
    }
    Some(bytes)
}

pub(super) fn primary() -> Option<Vec<u8>> {
    static PRIMARY: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    PRIMARY
        .get_or_init(|| {
            [
                "simhei.ttf",
                "Deng.ttf",
                "msyh.ttf",
                "simfang.ttf",
                "simkai.ttf",
                "arial.ttf",
            ]
            .into_iter()
            .find_map(read_face)
        })
        .clone()
}

pub(super) fn extra(ch: char) -> Option<Vec<u8>> {
    // A face is embedded only when a glyph missing from the primary exists in it.
    static CJK: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    static SYMBOL: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    static EXT_B: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    static EXT_G: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    let (cache, name) = match ch as u32 {
        0x3400..=0x9fff | 0xf900..=0xfaff => (&CJK, "Deng.ttf"),
        0x20000..=0x2ffff => (&EXT_B, "simsunb.ttf"),
        0x30000..=0x323af => (&EXT_G, "SimsunExtG.ttf"),
        _ => (&SYMBOL, "seguisym.ttf"),
    };
    let bytes = cache.get_or_init(|| read_face(name)).as_ref()?;
    Face::parse(bytes, 0)
        .ok()?
        .glyph_index(ch)
        .filter(|id| id.0 != 0)?;
    Some(bytes.clone())
}

// The three callbacks share the process heap. FontSub may resize or release
// its scratch buffers at any point during CreateFontPackage.
unsafe extern "system" fn alloc(n: usize) -> *mut c_void {
    // SAFETY: GetProcessHeap returns a live handle for this process.
    unsafe { GetProcessHeap().map_or(null_mut(), |h| HeapAlloc(h, HEAP_FLAGS(0), n)) }
}

unsafe extern "system" fn realloc(p: *mut c_void, n: usize) -> *mut c_void {
    // SAFETY: FontSub passes null or a block allocated by these callbacks.
    unsafe {
        if p.is_null() {
            return alloc(n);
        }
        GetProcessHeap().map_or(null_mut(), |h| HeapReAlloc(h, HEAP_FLAGS(0), Some(p), n))
    }
}

unsafe extern "system" fn free(p: *mut c_void) {
    // SAFETY: FontSub and the caller transfer each owned block exactly once.
    unsafe {
        if !p.is_null()
            && let Ok(h) = GetProcessHeap()
        {
            let _ = HeapFree(h, HEAP_FLAGS(0), Some(p));
        }
    }
}

/// Keep original GIDs for the Identity-H text already emitted into the PDF.
/// x86 Windows uses cdecl callbacks while the bindings declare system ABI.
#[cfg(target_pointer_width = "64")]
pub(super) fn subset(data: &[u8], gids: &[u16]) -> Option<Vec<u8>> {
    let face = Face::parse(data, 0).ok()?;
    if !face.is_subsetting_allowed()
        || gids.is_empty()
        || data.len() > MAX_FONT as usize
        || gids.iter().any(|&id| id >= face.number_of_glyphs())
    {
        return None;
    }
    let count = u16::try_from(gids.len()).ok()?;
    let (mut out, mut capacity, mut written) = (null_mut(), 0, 0);
    // SAFETY: both slices and all output slots live through this synchronous
    // call. The only source is a checked system TTF. Copy exactly the returned
    // initialized byte range and release it with the matching callback.
    let bytes = unsafe {
        let rc = CreateFontPackage(
            data.as_ptr(),
            data.len() as u32,
            &mut out,
            &mut capacity,
            &mut written,
            (TTFCFP_FLAGS_SUBSET | TTFCFP_FLAGS_GLYPHLIST) as u16,
            0,
            TTFCFP_SUBSET as u16,
            TTFCFP_LANG_KEEP_ALL as u16,
            CREATE_FONT_PACKAGE_SUBSET_PLATFORM(TTFCFP_MS_PLATFORMID as i16),
            TTFCFP_UNICODE_CHAR_SET,
            gids.as_ptr(),
            count,
            Some(alloc),
            Some(realloc),
            Some(free),
            null_mut(),
        );
        if rc != 0 || out.is_null() {
            return None;
        }
        let result = (written > 0 && written <= capacity && (written as usize) < data.len())
            .then(|| std::slice::from_raw_parts(out, written as usize).to_vec());
        free(out.cast());
        result?
    };
    let reduced = Face::parse(&bytes, 0).ok()?;
    if face.units_per_em() != reduced.units_per_em()
        || gids.iter().any(|&id| {
            let g = GlyphId(id);
            id >= reduced.number_of_glyphs()
                || face.glyph_hor_advance(g) != reduced.glyph_hor_advance(g)
                || face.glyph_bounding_box(g) != reduced.glyph_bounding_box(g)
        })
    {
        return None;
    }
    // Also check the Unicode map. Metrics alone cannot distinguish two
    // glyphs with identical advances and bounding boxes. The caller passes
    // sorted, unique IDs, so only mappings for retained glyphs are checked.
    let mut valid = true;
    for subtable in face.tables().cmap?.subtables {
        if !subtable.is_unicode() {
            continue;
        }
        subtable.codepoints(|code| {
            if valid
                && let Some(ch) = char::from_u32(code)
                && let Some(gid) = subtable.glyph_index(code)
                && gid.0 != 0
                && gids.binary_search(&gid.0).is_ok()
                && reduced.glyph_index(ch) != Some(gid)
            {
                valid = false;
            }
        });
    }
    valid.then_some(bytes)
}

#[cfg(not(target_pointer_width = "64"))]
pub(super) fn subset(_: &[u8], _: &[u16]) -> Option<Vec<u8>> {
    None
}

#[cfg(all(test, target_pointer_width = "64"))]
mod tests {
    use super::*;

    #[test]
    fn subset_preserves_mapped_glyphs_and_rejects_bad_ids() {
        let Some(font) = primary() else { return };
        let f = Face::parse(&font, 0).unwrap();
        if !f.is_subsetting_allowed() {
            return;
        }
        let mut ids = vec![0];
        let sample = "A图纸±°Φé";
        ids.extend(sample.chars().filter_map(|c| f.glyph_index(c).map(|g| g.0)));
        ids.sort_unstable();
        ids.dedup();
        assert!(subset(&font, &[u16::MAX]).is_none());
        let bytes = subset(&font, &ids).expect("system TTF subset");
        let reduced = Face::parse(&bytes, 0).unwrap();
        for c in sample.chars() {
            assert_eq!(reduced.glyph_index(c), f.glyph_index(c));
        }
        eprintln!("font bytes {} -> {}", font.len(), bytes.len());
    }
}
