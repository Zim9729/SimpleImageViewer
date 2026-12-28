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

use crate::app::ImageViewerApp;
use crate::ui::dialogs::modal_state::ActiveModal;
use eframe::egui;
use rust_i18n::t;

impl ImageViewerApp {
    pub(crate) fn print_image(&mut self, ctx: &egui::Context, mode: crate::print::PrintMode) {
        use crate::print::{PrintJob, PrintMode, spawn_print_job};

        if self.image_files.is_empty() {
            return;
        }
        let path = self.image_files[self.current_index].clone();

        if self.is_printing.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }

        if self.after_preview(crate::app::preview::AfterPreview::Print(mode)) {
            return;
        }
        let preview = if crate::preview::is_preview(&path) {
            let Some(image) = self.texture_cache.preview(self.current_index) else {
                self.error_message = Some(t!("preview.loading").to_string());
                return;
            };
            Some((
                image.clone(),
                self.current_rotation,
                self.view_brightness.value(),
            ))
        } else {
            None
        };
        let is_tiled = self.tiled_canvas_matches_current_index();
        let mut crop_rect_pixels = None;
        let mut tile_pixel_buffer = None;
        let mut tile_full_width = 0u32;
        let mut tile_full_height = 0u32;

        if let Some(res) = self.current_image_res {
            let mut img_size = egui::vec2(res.0 as f32, res.1 as f32);
            if preview.is_some() && self.current_rotation.rem_euclid(2) != 0 {
                img_size = egui::vec2(img_size.y, img_size.x);
            }
            let screen_rect = self.canvas_rect_for_layout(ctx);

            if mode == PrintMode::VisibleArea {
                let display_rect = self.compute_display_rect(img_size, screen_rect);
                let intersect = display_rect.intersect(screen_rect);
                if intersect.is_positive() {
                    let scale = img_size.x / display_rect.width();

                    let dx = (intersect.min.x - display_rect.min.x) * scale;
                    let dy = (intersect.min.y - display_rect.min.y) * scale;
                    let dw = intersect.width() * scale;
                    let dh = intersect.height() * scale;

                    crop_rect_pixels = Some([
                        dx.max(0.0) as u32,
                        dy.max(0.0) as u32,
                        dw.min(img_size.x - dx).max(1.0) as u32,
                        dh.min(img_size.y - dy).max(1.0) as u32,
                    ]);
                } else {
                    crop_rect_pixels = Some([0, 0, 1, 1]);
                }
            }

            // For tiled images: pass the Arc'd pixel buffer (cheap clone)
            // and dimensions. The background thread will do the actual
            // downsampling to avoid blocking the UI.
            if is_tiled {
                let tm = self.tile_manager();
                tile_pixel_buffer = tm.pixel_buffer_arc();
                tile_full_width = tm.full_width;
                tile_full_height = tm.full_height;
            }
        }

        let job = PrintJob {
            preview,
            mode,
            original_path: path,
            crop_rect_pixels,
            is_tiled,
            tile_pixel_buffer,
            tile_full_width,
            tile_full_height,
        };

        let (tx, rx) = crossbeam_channel::unbounded();
        self.print_status_rx = Some(rx);
        spawn_print_job(job, self.is_printing.clone(), tx);
    }

    /// Delete the current image, showing a confirmation dialog first when moving a
    /// remote/network file to the Recycle Bin may fail.
    pub(crate) fn request_delete_current_image(&mut self, permanent: bool) {
        if self.image_files.is_empty() {
            return;
        }

        if !permanent {
            let path = self.image_files[self.current_index].clone();
            if crate::path_location::is_remote_path(&path) {
                self.active_modal = Some(ActiveModal::Confirm(
                    crate::ui::dialogs::confirm::State::remote_recycle_delete(
                        t!("delete.remote_title"),
                        t!("delete.remote_msg"),
                    ),
                ));
                return;
            }
        }

        self.delete_current_image(permanent);
    }

    pub(crate) fn delete_current_image(&mut self, permanent: bool) {
        if self.file_change_pending
            || self.categories.busy()
            || self.scanning
            || self.refresh_scan_in_progress
        {
            return;
        }
        let Some(path) = self.image_files.get(self.current_index).cloned() else {
            return;
        };
        let generation = self.scan_generation;
        self.release_file_handles();
        let tx = self.file_op_tx.clone();
        self.file_change_pending = self.background_threads.spawn("siv-delete-file", move || {
            let result = if permanent {
                std::fs::remove_file(&path).map_err(|e| e.to_string())
            } else {
                trash::delete(&path).map_err(|e| e.to_string())
            };
            let _ = tx.send(crate::app::FileOpResult::Delete {
                path,
                generation,
                result,
            });
        });
        if !self.file_change_pending {
            self.reload_after_file_error();
        }
    }

    // Keep the current texture and list stable until the filesystem commits.
    fn release_file_handles(&mut self) {
        self.loader.cancel_all();
        self.tile_manager = None;
        self.pixel_data_source = None;
        self.prefetched_tiles.clear();
        self.clear_hdr_image_state();
        self.clear_prefetch_resource_indices();
    }
    pub(crate) fn reload_after_file_error(&mut self) {
        if !self.scanning
            && !self.refresh_scan_in_progress
            && let Some(path) = self.image_files.get(self.current_index).cloned()
        {
            self.texture_cache.remove(self.current_index);
            self.loader.request_load(
                self.current_index,
                path,
                self.settings.raw_high_quality,
                self.raw_demosaic_mode_for_index(self.current_index),
                self.settings.psd_hidden_layer_strategy,
            );
            self.schedule_preloads(true);
        }
    }

    pub(crate) fn transfer_current_image_to(
        &mut self,
        target_dir: std::path::PathBuf,
        moving: bool,
        overwrite: bool,
    ) {
        if self.file_change_pending
            || self.categories.busy()
            || self.scanning
            || self.refresh_scan_in_progress
        {
            return;
        }
        let Some(src_path) = self.image_files.get(self.current_index).cloned() else {
            return;
        };
        if moving {
            self.release_file_handles();
        }
        let generation = self.scan_generation;
        let tx = self.file_op_tx.clone();
        self.file_change_pending = self.background_threads.spawn("siv-transfer", move || {
            let result =
                crate::classification::transfer_to(&src_path, &target_dir, moving, overwrite);
            let _ = tx.send(crate::app::FileOpResult::Transfer {
                src_path,
                generation,
                moving,
                result,
            });
        });
        if !self.file_change_pending {
            self.error_message = Some(t!("edit.worker_failed").to_string());
            if moving {
                self.reload_after_file_error();
            }
        }
    }

    pub(crate) fn remove_moved_image(&mut self, original_index: usize) {
        self.invalidate_random_slideshow_order();
        self.loader.cancel_all();
        self.pixel_data_source = None;
        self.tile_manager = None;
        self.pending_transition_target = None;
        self.pixel_hover_cache = None;
        self.pixel_region_first_point = None;
        crate::tile_cache::PIXEL_CACHE.write().clear();
        self.image_files.remove(original_index);
        if original_index < self.file_byte_len_by_index.len() {
            self.file_byte_len_by_index.remove(original_index);
        }
        if original_index < self.file_modified_unix_by_index.len() {
            self.file_modified_unix_by_index.remove(original_index);
        }

        // Deletion/cut shifts indices, so every index-keyed cache must be rebuilt.
        self.texture_cache.clear_all();
        self.clear_hdr_image_state();
        self.animation_cache.clear();
        self.prefetched_tiles.clear();
        self.clear_prefetch_resource_indices();
        self.reconcile_directory_tree_strip_after_single_removal();

        if self.image_files.is_empty() {
            self.set_current_index(0);
            self.status_message = t!("status.no_images_left").to_string();
            self.set_current_image_resolution(None);
            self.animation = None;
            self.current_hdr_image = None;
            self.prev_texture = None;
            self.prev_hdr_image = None;
            self.prev_transition_rect = None;
            self.transition_start = None;
            self.active_modal = None;
        } else {
            // Adjust current_index if we were at the last element
            if self.current_index >= self.image_files.len() {
                self.set_current_index(self.image_files.len() - 1);
            }

            // Reset state for new image
            self.animation = None;
            self.prev_texture = None;
            self.prev_hdr_image = None;
            self.prev_transition_rect = None;
            self.transition_start = None;
            self.reset_image_view();
            if matches!(
                self.active_modal,
                Some(crate::ui::dialogs::modal_state::ActiveModal::Exif(_))
                    | Some(crate::ui::dialogs::modal_state::ActiveModal::Xmp(_))
            ) {
                self.active_modal = None;
            }
            self.error_message = None;
            self.is_font_error = false;
            self.loader.request_load(
                self.current_index,
                self.image_files[self.current_index].clone(),
                self.settings.raw_high_quality,
                self.raw_demosaic_mode_for_index(self.current_index),
                self.settings.psd_hidden_layer_strategy,
            );
            self.schedule_preloads(true);
        }

        self.invalidate_view_text_layout();
    }
}
