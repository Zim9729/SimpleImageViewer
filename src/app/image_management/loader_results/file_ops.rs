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

impl ImageViewerApp {
    fn finish_file_change(&mut self, path: &std::path::Path, generation: u64, success: bool) {
        self.file_change_pending = false;
        if self.scan_generation != generation || self.scanning || self.refresh_scan_in_progress {
            return;
        }
        if !success {
            if self
                .image_files
                .get(self.current_index)
                .is_some_and(|p| p == path)
            {
                self.reload_after_file_error();
            }
            return;
        }
        if let Some(i) = self.image_files.iter().position(|p| p == path) {
            // A concurrent navigation may have changed both the active item and the sort order.
            if i < self.current_index {
                self.set_current_index(self.current_index - 1);
            }
            self.remove_moved_image(i);
            self.refresh_current_file_name();
        }
    }

    pub(crate) fn process_file_op_results(&mut self) {
        while let Ok(res) = self.file_op_rx.try_recv() {
            match res {
                FileOpResult::Delete {
                    path,
                    generation,
                    result,
                } => {
                    self.finish_file_change(&path, generation, result.is_ok());
                    if let Err(e) = result {
                        self.error_message = Some(t!("status.delete_failed", err = e).to_string());
                    }
                }
                FileOpResult::Exif(path, data) => {
                    if let Some(crate::ui::dialogs::modal_state::ActiveModal::Exif(ref mut state)) =
                        self.active_modal
                        && state.path == path
                    {
                        state.data = data;
                        state.loading = false;
                    }
                }
                FileOpResult::Xmp(path, data) => {
                    if let Some(crate::ui::dialogs::modal_state::ActiveModal::Xmp(ref mut state)) =
                        self.active_modal
                        && state.path == path
                    {
                        if let Some((d, x)) = data {
                            state.data = Some(d);
                            state.xml = Some(x);
                        } else {
                            state.data = None;
                            state.xml = None;
                        }
                        state.loading = false;
                    }
                }
                FileOpResult::Wallpaper {
                    current,
                    monitors,
                    supports_per_monitor,
                } => {
                    if let Some(crate::ui::dialogs::modal_state::ActiveModal::Wallpaper(
                        ref mut state,
                    )) = self.active_modal
                    {
                        state.apply_wallpaper_probe(current, monitors, supports_per_monitor);
                    }
                }
                FileOpResult::Transfer {
                    src_path,
                    generation,
                    moving,
                    result,
                } => {
                    self.file_change_pending = false;
                    if moving {
                        self.finish_file_change(&src_path, generation, result.is_ok());
                    }
                    if let Err(e) = result {
                        let msg = e.localized_message();
                        let text = if moving {
                            t!("file_copy_cut.cut_failed_msg", error = msg)
                        } else {
                            t!("file_copy_cut.copy_failed_msg", error = msg)
                        };
                        self.active_modal =
                            Some(crate::ui::dialogs::modal_state::ActiveModal::Confirm(
                                crate::ui::dialogs::confirm::State::info(
                                    t!("file_copy_cut.error_title"),
                                    text,
                                ),
                            ));
                    } else {
                        self.status_message = if moving {
                            t!("status.cut_success")
                        } else {
                            t!("status.copy_success")
                        }
                        .to_string();
                    }
                }
            }
        }
    }
}
