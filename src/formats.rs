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

use parking_lot::RwLock;
use std::collections::HashSet;
use std::sync::{Arc, OnceLock};

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub enum FormatGroup {
    Standard,
    Pro,
    WicSystem,
    WicRaw,
    Others,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ImageFormat {
    pub extension: String,
    pub group: FormatGroup,
    pub description: String,
    // CLSID is Windows specific, but we keep it as raw bytes for cross-platform data safety
    pub wic_clsid: Option<[u8; 16]>,
}

pub struct FormatRegistry {
    #[allow(dead_code)]
    pub formats: Vec<ImageFormat>,
    pub extensions: HashSet<String>,
    #[allow(dead_code)]
    pub discovery_finished: bool,
}

impl FormatRegistry {
    pub fn new() -> Self {
        let mut formats = Vec::new();
        let mut extensions = HashSet::new();

        let builtin_standard = [
            ("png", "PNG Image"),
            ("apng", "Animated PNG Image"),
            ("jpg", "JPEG Image"),
            ("jpeg", "JPEG Image"),
            ("jfif", "JPEG File Interchange Format"),
            ("jpe", "JPEG Image"),
            ("jif", "JPEG Image"),
            ("jfi", "JPEG Image"),
            ("tbi", "Taobao image (JPEG)"),
            ("exif", "Exif Image (JPEG or TIFF)"),
            ("svg", "Scalable Vector Graphics"),
            ("svgz", "Compressed Scalable Vector Graphics"),
            ("gif", "GIF Image"),
            ("bmp", "Bitmap Image"),
            ("dib", "Device Independent Bitmap"),
            ("rle", "Run-length encoded Windows Bitmap"),
            ("webp", "WebP Image"),
            ("ico", "Icon Image"),
            ("icon", "Windows Icon Image"),
            ("cur", "Windows Cursor"),
            ("icns", "macOS Icon"),
            ("avif", "AVIF Image"),
            ("avifs", "AVIF Image Sequence"),
        ];

        let builtin_pro = [
            ("tiff", "TIFF Image"),
            ("tif", "TIFF Image"),
            ("tga", "TGA Image"),
            ("targa", "TGA Image"),
            ("pcx", "PC Paintbrush Image"),
            ("sgi", "Silicon Graphics Image"),
            ("wbmp", "Wireless Bitmap"),
            ("wbm", "Wireless Bitmap"),
            ("wap", "Wireless Bitmap"),
            ("xbm", "X Window Bitmap"),
            ("xpm", "X Window Pixmap"),
            ("psd", "Photoshop Image"),
            ("psb", "Photoshop Large Image"),
            ("exr", "OpenEXR Image"),
            ("hdr", "High Dynamic Range Image"),
            ("pic", "Radiance HDR Image"),
            ("dds", "DirectDraw Surface (single texture or cube map)"),
            ("ff", "Farbfeld Image"),
            ("farbfeld", "Farbfeld Image"),
            ("qoi", "QOI Image"),
            ("pam", "Portable Arbitrary Map"),
            ("ppm", "PPM Image"),
            ("pbm", "PBM Image"),
            ("pgm", "PGM Image"),
            ("pnm", "PNM Image"),
            ("heifs", "HEIF Sequence (primary image)"),
            ("heics", "HEIC Sequence (primary image)"),
            ("avci", "AVC Image in HEIF"),
            ("avcs", "AVC Sequence (primary image)"),
            ("heif", "HEIF Image"),
            ("heic", "HEIC Image"),
            ("hif", "HEIF Image"),
            ("jxl", "JPEG XL Image"),
        ];

        for (ext, desc) in builtin_standard {
            formats.push(ImageFormat {
                extension: ext.to_string(),
                group: FormatGroup::Standard,
                description: desc.to_string(),
                wic_clsid: None,
            });
            extensions.insert(ext.to_string());
        }

        for (ext, desc) in builtin_pro
            .into_iter()
            .chain(LEGACY_IMAGES.iter().copied())
            .chain(
                JPEG2000_EXTENSIONS
                    .iter()
                    .map(|&ext| (ext, "JPEG 2000 Image")),
            )
        {
            formats.push(ImageFormat {
                extension: ext.to_string(),
                group: FormatGroup::Pro,
                description: desc.to_string(),
                wic_clsid: None,
            });
            extensions.insert(ext.to_string());
        }

        // JPEG XR ships with Windows. Make the extensions visible to the very
        // first folder scan, even when background WIC enumeration is still running.
        #[cfg(target_os = "windows")]
        for ext in ["jxr", "wdp", "hdp"] {
            extensions.insert(ext.to_owned());
            formats.push(ImageFormat {
                extension: ext.to_owned(),
                group: FormatGroup::WicSystem,
                description: "JPEG XR (Windows Imaging Component)".to_owned(),
                wic_clsid: None,
            });
        }

        // Camera extensions are hints. LibRaw checks the actual camera and data.
        let libraw_exts = crate::raw_processor::get_supported_extensions();
        let libraw_count = libraw_exts.len();
        for ext in libraw_exts {
            if !extensions.contains(&ext) {
                formats.push(ImageFormat {
                    extension: ext.clone(),
                    group: FormatGroup::WicRaw,
                    description: if ext == "cine" {
                        "Phantom CINE (still frame)".into()
                    } else {
                        format!("{} RAW Image", ext.to_uppercase())
                    },
                    wic_clsid: None,
                });
                extensions.insert(ext);
            }
        }
        log::info!(
            "Registered {} camera file extensions for LibRaw.",
            libraw_count
        );

        #[allow(unused_mut)]
        let mut registry = Self {
            formats,
            extensions,
            discovery_finished: cfg!(not(target_os = "windows")), // Non-windows is always "finished" discovering
        };

        #[cfg(target_os = "macos")]
        {
            let macos_exts = crate::macos_image_io::discover_imageio_codecs();
            let discovered_count = macos_exts.len();
            for ext in macos_exts {
                registry.add_format(ImageFormat {
                    extension: ext.clone(),
                    group: FormatGroup::Others,
                    description: format!("macOS {} Image", ext.to_uppercase()),
                    wic_clsid: None,
                });
            }
            log::info!(
                "macOS ImageIO discovery: found {} system formats. Total registry size: {} extensions.",
                discovered_count,
                registry.extensions.len()
            );
        }

        registry
    }

    #[allow(dead_code)]
    pub fn add_format(&mut self, format: ImageFormat) {
        if !self.extensions.contains(&format.extension) {
            self.extensions.insert(format.extension.clone());
            self.formats.push(format);
        }
    }
}

pub fn get_registry() -> &'static Arc<RwLock<FormatRegistry>> {
    static REGISTRY: OnceLock<Arc<RwLock<FormatRegistry>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Arc::new(RwLock::new(FormatRegistry::new())))
}

// These need dedicated decoders before the generic WIC / image-rs path.
pub(crate) const LEGACY_IMAGES: &[(&str, &str)] = &[
    #[cfg(windows)]
    ("wmf", "Windows Metafile"),
    #[cfg(windows)]
    ("emf", "Enhanced Metafile"),
    ("pfm", "Portable Float Map (linear HDR)"),
    ("pgx", "PGX grayscale"),
    ("mng", "MNG animation (PNG/JNG frames)"),
    ("jng", "JPEG Network Graphics"),
    ("pct", "Macintosh QuickDraw Picture"),
    ("pict", "Macintosh QuickDraw Picture"),
    ("ras", "Sun Raster"),
    ("iff", "Amiga IFF bitmap"),
    ("lbm", "Deluxe Paint bitmap"),
    ("koa", "Commodore 64 Koala"),
    ("cut", "Dr. Halo CUT (grayscale)"),
    ("pcd", "Kodak Photo CD (768 × 512 Base layer)"),
    ("g3", "CCITT Group 3 1-D fax"),
];

pub(crate) fn is_legacy_image(ext: &str) -> bool {
    LEGACY_IMAGES.iter().any(|&(k, _)| k == ext)
}

pub(crate) const JPEG_EXTENSIONS: &[&str] = &["jpg", "jpeg", "jfif", "jpe", "jif", "jfi", "tbi"];
pub(crate) const JPEG2000_EXTENSIONS: &[&str] = &["jp2", "j2k", "j2c", "jpc"];

pub(crate) fn is_heif_extension(ext: &str) -> bool {
    ["heic", "heif", "hif", "heics", "heifs", "avci", "avcs"]
        .iter()
        .any(|candidate| ext.eq_ignore_ascii_case(candidate))
}

pub(crate) fn is_heif_path(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(is_heif_extension)
}

pub(crate) fn is_jpeg_extension(ext: &str) -> bool {
    JPEG_EXTENSIONS.iter().any(|s| ext.eq_ignore_ascii_case(s))
}

/// Helper to check if a file extension is supported on the current platform.
pub fn is_supported_extension(ext: &std::ffi::OsStr) -> bool {
    if let Some(e) = ext.to_str() {
        let e_lower = e.to_lowercase();
        let reg = get_registry().read();
        // Keep documents out of the Windows "register image formats" action.
        return reg.extensions.contains(&e_lower) || crate::preview::supported(&e_lower);
    }
    false
}
