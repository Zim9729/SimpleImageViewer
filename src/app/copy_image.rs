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

//! Copy a full display frame, independently of zoom, pan and UI overlays.
use super::{ImageViewerApp, editor::Source};
use crate::image_edit::Adjustments;
#[cfg(not(target_os = "windows"))]
use clipboard_rs::{Clipboard, ClipboardContext, RustImageData, common::RustImage};
use crossbeam_channel::{Receiver, TryRecvError};
use eframe::egui::{self, Context};
use image::{RgbaImage, imageops};
use rust_i18n::t;
use std::path::PathBuf;
use std::time::{Duration, Instant};

struct Request {
    path: PathBuf,
    include_file: bool,
    start: Instant,
    brightness: i32,
    rotation: i32,
}

#[derive(Default)]
pub(super) struct ImageCopy {
    waiting: Option<Request>,
    worker: Option<Receiver<Result<(), String>>>,
    notice: Option<(String, Instant)>,
}

fn frame(source: Source, rotation: i32, brightness: i32) -> Result<RgbaImage, String> {
    let mut pixels = source.snapshot()?;
    crate::image_edit::check_memory(u64::from(pixels.width()) * u64::from(pixels.height()) * 16)?;
    Adjustments {
        brightness,
        ..Default::default()
    }
    .apply(&mut pixels);
    Ok(match rotation.rem_euclid(4) {
        1 => imageops::rotate90(&pixels),
        2 => imageops::rotate180(&pixels),
        3 => imageops::rotate270(&pixels),
        _ => pixels,
    })
}

#[cfg(target_os = "windows")]
fn windows_images(image: &RgbaImage) -> Result<(Vec<u8>, Vec<u8>), String> {
    // Encode before opening the clipboard. Modern clients prefer transparent
    // PNG. Older clients read a 24-bit DIB with the file header removed.
    use std::io::Cursor;
    let mut png = Cursor::new(Vec::new());
    image
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    let mut bmp = Cursor::new(Vec::new());
    crate::print::flatten_alpha_to_white(image)
        .write_to(&mut bmp, image::ImageFormat::Bmp)
        .map_err(|e| e.to_string())?;
    Ok((png.into_inner(), bmp.into_inner()))
}

#[cfg(target_os = "windows")]
fn publish(image: RgbaImage, file: Option<&std::path::Path>) -> Result<(), String> {
    use clipboard_win::{
        Clipboard, empty,
        formats::CF_DIB,
        options::NoClear,
        raw::{set_file_list_with, set_without_clear},
        register_format,
    };
    let (png, bmp) = windows_images(&image)?;
    let png_id = register_format("PNG");
    let _clipboard = Clipboard::new_attempts(16).map_err(|e| e.to_string())?;
    empty().map_err(|e| e.to_string())?;
    let has_png = png_id.is_some_and(|id| set_without_clear(id.get(), &png).is_ok());
    if let Err(e) = set_without_clear(CF_DIB, &bmp[14..])
        && !has_png
    {
        return Err(e.to_string());
    }
    // Only advertise a file drop when the original matches the unadjusted view.
    if let Some(path) = file.filter(|p| p.is_absolute()).and_then(|p| p.to_str())
        && let Err(err) = set_file_list_with(&[path], NoClear)
    {
        log::warn!("Image copied, file drop unavailable: {err}");
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn publish(image: RgbaImage, _file: Option<&std::path::Path>) -> Result<(), String> {
    let data = RustImageData::from_dynamic_image(image::DynamicImage::ImageRgba8(image));
    let clipboard = ClipboardContext::new().map_err(|e| e.to_string())?;
    clipboard.set_image(data).map_err(|e| e.to_string())
}

impl ImageViewerApp {
    pub(crate) fn copy_current_image(&mut self, ctx: &Context) {
        if self.active_modal.is_some()
            || self.refresh_scan_in_progress
            || self.image_copy.worker.is_some()
            || self.image_copy.waiting.is_some()
        {
            return;
        }
        let Some(path) = self.image_files.get(self.current_index).cloned() else {
            return;
        };
        if self.after_preview(super::preview::AfterPreview::Copy) {
            return;
        }
        self.image_copy.waiting = Some(Request {
            path: path.clone(),
            include_file: !crate::preview::is_preview(&path)
                && self.view_brightness.value() == 0
                && self.current_rotation.rem_euclid(4) == 0
                && !self.uses_hdr_exposure(),
            start: Instant::now(),
            rotation: self.current_rotation,
            brightness: if self.uses_hdr_exposure() {
                0
            } else {
                self.view_brightness.value()
            },
        });
        self.image_copy.notice = None;
        if self.editor_source().is_none() {
            self.loader.request_load(
                self.current_index,
                path,
                self.settings.raw_high_quality,
                self.raw_demosaic_mode_for_index(self.current_index),
                self.settings.psd_hidden_layer_strategy,
            );
        }
        self.poll_image_copy(ctx);
        ctx.request_repaint();
    }

    pub(super) fn poll_image_copy(&mut self, ctx: &Context) {
        if let Some(request) = self.image_copy.waiting.take() {
            if self.image_files.get(self.current_index) != Some(&request.path)
                || self
                    .main_loader_failed_indices
                    .contains(&self.current_index)
                || request.start.elapsed() > Duration::from_secs(15)
            {
                self.image_copy.notice = Some((t!("edit.unavailable").to_string(), Instant::now()));
            } else if let Some(source) = self.editor_source() {
                let (tx, rx) = crossbeam_channel::bounded(1);
                self.image_copy.worker = Some(rx);
                let repaint = ctx.clone();
                self.background_threads.spawn("siv-clipboard", move || {
                    let file = request.include_file.then_some(request.path.as_path());
                    let result = frame(source, request.rotation, request.brightness)
                        .and_then(|image| publish(image, file));
                    let _ = tx.send(result);
                    repaint.request_repaint();
                });
            } else {
                self.image_copy.waiting = Some(request);
                ctx.request_repaint_after(Duration::from_millis(80));
            }
        }
        if let Some(rx) = self.image_copy.worker.as_ref() {
            let msg = match rx.try_recv() {
                Ok(Ok(())) => t!("sort.copied").to_string(),
                Ok(Err(error)) => t!("file_copy_cut.copy_failed_msg", error = error).to_string(),
                Err(TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(100));
                    return;
                }
                Err(TryRecvError::Disconnected) => t!("edit.worker_failed").to_string(),
            };
            self.image_copy.worker = None;
            self.image_copy.notice = Some((msg, Instant::now()));
        }
    }

    pub(super) fn draw_copy_notice(&self, ctx: &Context) {
        let message = if self.image_copy.waiting.is_some() || self.image_copy.worker.is_some() {
            t!("sort.copying").to_string()
        } else if let Some((text, start)) = &self.image_copy.notice
            && let Some(time) = Duration::from_secs(3).checked_sub(start.elapsed())
        {
            ctx.request_repaint_after(time);
            text.clone()
        } else {
            return;
        };
        egui::Area::new(egui::Id::unique("siv-image-clipboard"))
            .order(egui::Order::Foreground)
            .interactable(false)
            .anchor(egui::Align2::CENTER_TOP, [0., 18.])
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .inner_margin(10.)
                    .show(ui, |ui| {
                        ui.set_max_width((ctx.content_rect().width() - 48.).clamp(120., 460.));
                        ui.label(message);
                    });
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pixel_inspector::PixelDataSource;
    #[cfg(target_os = "windows")]
    #[test]
    fn clipboard_formats_keep_transparency_and_provide_a_white_dib() {
        let image = RgbaImage::from_pixel(1, 1, image::Rgba([10, 45, 99, 0]));
        let (png, bmp) = windows_images(&image).unwrap();
        assert_eq!(image::load_from_memory(&png).unwrap().into_rgba8(), image);
        assert_eq!(&bmp[..2], b"BM");
        assert_eq!(
            image::load_from_memory(&bmp).unwrap().into_rgb8().as_raw(),
            &[255, 255, 255]
        );
        assert_eq!(u32::from_le_bytes(bmp[14..18].try_into().unwrap()), 40);
    }

    #[test]
    fn native_copy_event_uses_the_configurable_ctrl_c_chord() {
        let ctx = Context::default();
        let chord = crate::hotkeys::model::KeyChord::parse("Ctrl+C").unwrap();
        let input = egui::RawInput {
            events: vec![egui::Event::Copy],
            ..Default::default()
        };
        let _ = ctx.run_ui(input, |ui| {
            ui.input(|i| {
                assert_eq!(
                    crate::app::input::detect_cross_viewport_hotkey(i, &[chord]),
                    Some(chord)
                );
            })
        });
    }

    #[test]
    fn copy_renders_full_rotated_frame_with_alpha_and_keeps_source() {
        let pixels = std::sync::Arc::new(vec![10, 60, 120, 255, 20, 70, 200, 128]);
        let source = Source::Pixels(PixelDataSource::Static {
            width: 2,
            height: 1,
            pixels: pixels.clone(),
        });
        let result = frame(source, 1, 20).unwrap();
        assert_eq!(result.dimensions(), (1, 2));
        assert_eq!(result.as_raw(), &[61, 111, 171, 255, 71, 121, 251, 128]);
        assert_eq!(pixels[0], 10);
    }
}
