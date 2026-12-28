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

//! Temporary display adjustments for the current picture. Only the main image
//! draw uses these offsets. The cache and the pixel inspector retain source data.
use super::ImageViewerApp;
use eframe::egui::{self, Color32, Context, Rect, TextureId, Ui};
use rust_i18n::t;
use std::time::{Duration, Instant};

#[cfg(test)]
mod tests;

const STEP: i32 = 5;
const HINT_DURATION: Duration = Duration::from_millis(1500);

#[derive(Default)]
pub(crate) struct ViewBrightness {
    value: i32,
    outgoing: i32,
    changed_at: Option<Instant>,
}

impl ViewBrightness {
    pub(super) fn value(&self) -> i32 {
        self.value
    }

    pub(super) fn texture(&self, id: TextureId) -> TextureId {
        eframe::egui_wgpu::image_brightness_id(id, self.value)
    }

    pub(super) fn outgoing_texture(&self, id: TextureId) -> TextureId {
        eframe::egui_wgpu::image_brightness_id(id, self.outgoing)
    }

    fn set(&mut self, ctx: &Context, value: i32) {
        self.value = value.clamp(-100, 100);
        self.changed_at = Some(Instant::now());
        ctx.request_repaint();
    }

    pub(super) fn clear(&mut self) {
        self.value = 0;
        self.changed_at = None;
    }

    fn display_value(&self) -> String {
        if self.value == 0 {
            "0".to_owned()
        } else {
            format!("{:+}", self.value)
        }
    }

    pub(super) fn menu(&mut self, ui: &mut Ui) {
        ui.vertical(|ui| {
            let width = ui.available_width();
            ui.horizontal(|ui| {
                ui.label(t!("edit.brightness"));
                ui.label(self.display_value());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(self.value != 0, egui::Button::new(t!("edit.reset_one")))
                        .clicked()
                    {
                        self.set(ui.ctx(), 0);
                    }
                });
            });
            let mut value = self.value;
            ui.spacing_mut().slider_width = width;
            let response = ui.add(egui::Slider::new(&mut value, -100..=100).show_value(false));
            if response.changed() {
                self.set(ui.ctx(), value);
            }
        });
    }

    // A brief hint also works with Tab (the regular OSD) switched off.
    pub(super) fn draw_hint(&self, ui: &Ui, canvas: Rect) {
        let Some(remaining) = self
            .changed_at
            .and_then(|at| HINT_DURATION.checked_sub(at.elapsed()))
        else {
            return;
        };
        let label = format!("{}  {}", t!("edit.brightness"), self.display_value());
        let font = egui::TextStyle::Body.resolve(ui.style());
        let painter = ui.painter().with_clip_rect(canvas);
        let text = painter.layout_no_wrap(label, font, Color32::WHITE);
        let size = text.size() + egui::vec2(32.0, 16.0);
        let center = canvas.center_top() + egui::vec2(0.0, 16.0 + size.y * 0.5);
        let rect = Rect::from_center_size(center, size);
        painter.rect_filled(rect, 8, Color32::from_black_alpha(198));
        painter.galley(rect.min + egui::vec2(16.0, 8.0), text, Color32::WHITE);
        ui.ctx().request_repaint_after(remaining);
    }
}

impl ImageViewerApp {
    pub(super) fn reset_image_view(&mut self) {
        // Keep the departing image at its displayed brightness during transitions.
        self.view_brightness.outgoing = self.view_brightness.value;
        self.view_brightness.clear();
        self.current_rotation = 0;
        self.set_zoom_factor(1.0);
        self.pan_offset = egui::Vec2::ZERO;
    }

    pub(super) fn uses_hdr_exposure(&self) -> bool {
        self.current_hdr_render_path().is_some()
            || self
                .hdr_raw_gpu_demosaic_pending_indices
                .contains(&self.current_index)
    }

    pub(super) fn adjust_view_brightness(&mut self, ctx: &Context, direction: i32) {
        if self.image_files.get(self.current_index).is_none() || self.active_modal.is_some() {
            return;
        }
        if self.uses_hdr_exposure() {
            if direction != 0 {
                self.adjust_hdr_exposure_by_ev(direction as f32 * 0.5, ctx);
            }
            return;
        }
        let value = if direction == 0 {
            0
        } else {
            self.view_brightness.value + direction * STEP
        };
        self.view_brightness.set(ctx, value);
    }
}
