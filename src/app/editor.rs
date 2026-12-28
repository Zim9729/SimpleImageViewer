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

//! Pin one decoded frame when entering the editor. Keep view caches read-only.
use super::ImageViewerApp;
use crate::image_edit::check_memory;
use crate::pixel_inspector::PixelDataSource;
use crate::ui::dialogs::{editor::State, modal_state::ActiveModal};
use eframe::egui;
use image::RgbaImage;
use rust_i18n::t;
use std::sync::Arc;

pub(super) enum Source {
    Pixels(PixelDataSource),
    Hdr(
        Arc<crate::hdr::types::HdrImageBuffer>,
        crate::hdr::types::HdrToneMapSettings,
    ),
}

impl Source {
    pub(super) fn snapshot(self) -> Result<RgbaImage, String> {
        let (width, height, pixels) = match self {
            Self::Pixels(PixelDataSource::Static {
                width,
                height,
                pixels,
            }) => {
                check_size(width, height)?;
                (width, height, Arc::unwrap_or_clone(pixels))
            }
            Self::Pixels(PixelDataSource::Tiled(source)) => {
                source.wait_for_async_pixels(std::time::Duration::from_secs(30))?;
                let (w, h) = (source.width(), source.height());
                check_size(w, h)?;
                let pixels = source
                    .read_edit_pixels()?
                    .ok_or_else(|| t!("edit.unavailable").to_string())?;
                (w, h, Arc::unwrap_or_clone(pixels))
            }
            Self::Hdr(hdr, tone) => {
                check_size(hdr.width, hdr.height)?;
                let pixels = crate::loader::hdr_to_sdr_with_user_tone(&hdr, &tone)?;
                (hdr.width, hdr.height, pixels)
            }
        };
        if crate::constants::checked_rgba8_len_u32(width, height) != Some(pixels.len()) {
            return Err(t!("edit.unavailable").to_string());
        }
        RgbaImage::from_raw(width, height, pixels).ok_or_else(|| t!("edit.unavailable").to_string())
    }
}

fn check_size(w: u32, h: u32) -> Result<(), String> {
    let count = crate::constants::validate_static_decode_dimensions(w, h)?;
    check_memory(count * 8)
}

impl ImageViewerApp {
    pub(super) fn image_editor_open(&self) -> bool {
        matches!(self.active_modal, Some(ActiveModal::Editor(_)))
    }

    pub(super) fn editor_source(&self) -> Option<Source> {
        if self.preview_pending() {
            return None;
        }
        let idx = self.current_index;
        if let Some(hdr) = self
            .current_hdr_image
            .as_ref()
            .and_then(|current| current.image_for_index(idx))
            .or_else(|| self.hdr_image_cache.get(&idx))
        {
            return Some(Source::Hdr(
                Arc::clone(hdr),
                self.effective_hdr_tone_map_settings(),
            ));
        }
        if self.tiled_canvas_matches_current_index() {
            return Some(Source::Pixels(PixelDataSource::Tiled(
                self.tile_manager().get_source(),
            )));
        }
        if let Some(PixelDataSource::Static {
            width,
            height,
            pixels,
        }) = &self.pixel_data_source
            && self.current_image_res == Some((*width, *height))
            && self.texture_cache.get_original_res(idx) == Some((*width, *height))
            && !self.texture_cache.needs_tile_manager(idx)
            && !self.hdr_placeholder_fallback_indices.contains(&idx)
        {
            return Some(Source::Pixels(PixelDataSource::Static {
                width: *width,
                height: *height,
                pixels: Arc::clone(pixels),
            }));
        }
        None
    }

    pub(crate) fn open_image_editor(&mut self, ctx: &egui::Context) {
        if self.active_modal.is_some()
            || self.refresh_scan_in_progress
            || self.is_printing.load(std::sync::atomic::Ordering::Relaxed)
        {
            return;
        }
        let Some(path) = self.image_files.get(self.current_index).cloned() else {
            return;
        };
        if self.after_preview(super::preview::AfterPreview::Edit) {
            return;
        }
        let brightness = if self.uses_hdr_exposure() {
            0
        } else {
            self.view_brightness.value()
        };
        let mut state = State::new(path.clone(), self.current_rotation, brightness);
        if let Some(source) = self.editor_source() {
            state.prepare(ctx, &self.background_threads, move || source.snapshot());
        } else {
            // A prefetched neighbor can have a GPU texture without retained CPU pixels.
            self.loader.request_load(
                self.current_index,
                path,
                self.settings.raw_high_quality,
                self.raw_demosaic_mode_for_index(self.current_index),
                self.settings.psd_hidden_layer_strategy,
            );
        }
        self.active_modal = Some(ActiveModal::Editor(Box::new(state)));
        ctx.request_repaint();
    }

    pub(super) fn draw_image_editor(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame) -> bool {
        let Some(ActiveModal::Editor(state)) = &self.active_modal else {
            return false;
        };
        let ctx = ui.ctx().clone();
        #[cfg(not(target_os = "windows"))]
        if ctx.input(|i| self.quit_hotkey_pressed(i)) {
            self.quit_process_now();
        }
        if state.waiting() {
            let idx = self.current_index;
            let failed = self.image_files.get(idx) != Some(&state.path)
                || self.main_loader_failed_indices.contains(&idx);
            let source = self.editor_source();
            if let Some(ActiveModal::Editor(state)) = &mut self.active_modal {
                if failed {
                    state.unavailable();
                } else if let Some(source) = source {
                    state.prepare(&ctx, &self.background_threads, move || source.snapshot());
                }
            }
        }
        let Some(ActiveModal::Editor(state)) = &mut self.active_modal else {
            return false;
        };
        if state.show(ui, &self.cached_palette, &self.background_threads, || {
            super::rfd_parent::async_folder_dialog_for_main_window(frame)
        }) {
            let refresh = state.refresh_on_close;
            self.active_modal = None;
            self.last_switch_time = std::time::Instant::now();
            if refresh && !self.image_files.is_empty() {
                self.start_refresh_file_list();
            }
            ctx.request_repaint();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::image_management::tests::make_test_app;
    use crate::hotkeys::model::{HotkeyActionId, KeyChord};
    use crate::loader::{PreviewStage, TextureCacheInsert, TexturePreviewBufferTag};

    #[test]
    fn editor_uses_full_frame_and_pauses_slideshow_without_changing_settings() {
        let mut app = make_test_app();
        let ctx = egui::Context::default();
        app.image_files = vec!["one.png".into(), "two.png".into()];
        let pixels = Arc::new(vec![7, 8, 9, 255]);
        app.set_current_image_resolution(Some((1, 1)));
        app.pixel_data_source = Some(PixelDataSource::Static {
            width: 1,
            height: 1,
            pixels: Arc::clone(&pixels),
        });
        let texture = ctx.load_texture(
            "test-editor",
            egui::ColorImage::from_rgba_unmultiplied([1, 1], &pixels),
            egui::TextureOptions::LINEAR,
        );
        app.texture_cache.insert(
            0,
            texture,
            TextureCacheInsert {
                orig_w: 16,
                orig_h: 16,
                needs_tile_manager: false,
                buffer_tag: TexturePreviewBufferTag::MainWindowSdr,
                stage: PreviewStage::Refined,
                current_index: 0,
                total_count: 2,
            },
        );
        assert!(
            app.editor_source().is_none(),
            "reject a low-resolution preview"
        );
        app.texture_cache.set_original_res(0, 1, 1);
        let snapshot = app.editor_source().unwrap().snapshot().unwrap();
        assert_eq!(snapshot.as_raw(), pixels.as_ref());
        let chord = KeyChord::from_input_event(egui::Key::E, egui::Modifiers::CTRL);
        assert_eq!(
            app.hotkeys_runtime.map.get(&chord),
            Some(&HotkeyActionId::EditImage)
        );
        app.settings.auto_switch = true;
        app.settings.auto_switch_interval = 1.0;
        app.last_switch_time = std::time::Instant::now() - std::time::Duration::from_secs(2);
        app.open_image_editor(&ctx);
        assert!(matches!(app.active_modal, Some(ActiveModal::Editor(_))));
        app.check_auto_switch(&ctx);
        assert_eq!(app.current_index, 0);
        assert!(app.settings.auto_switch);
        assert_eq!(pixels.as_slice(), [7, 8, 9, 255]);
    }
}
