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

//! Full-window adjustment tools with a separate, immutable source for export.
mod canvas;

use crate::app::background_threads::BackgroundThreadJoiner;
use crate::image_edit::{Crop, Edit, Format, proportional};
use crate::theme::ThemePalette;
use crate::ui::utils::styled_button;
use canvas::Canvas;
use crossbeam_channel::{Receiver, TryRecvError};
use eframe::egui::{self, Context, Key, RichText, Ui};
use image::{RgbaImage, imageops};
use rust_i18n::t;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

type Job<T> = Receiver<Result<T, String>>;

fn worker<T: Send + 'static>(
    ctx: &Context,
    threads: &BackgroundThreadJoiner,
    task: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Job<T> {
    let (tx, rx) = crossbeam_channel::bounded(1);
    let ctx = ctx.clone();
    threads.spawn("siv-image-edit", move || {
        let _ = tx.send(task());
        ctx.request_repaint();
    });
    rx
}

fn poll<T>(job: &Job<T>) -> Option<Result<T, String>> {
    match job.try_recv() {
        Ok(value) => Some(value),
        Err(TryRecvError::Empty) => None,
        Err(TryRecvError::Disconnected) => Some(Err(t!("edit.worker_failed").to_string())),
    }
}

enum Phase {
    Waiting(Instant),
    Preparing(Job<RgbaImage>),
    Ready(Box<Workspace>),
    Failed(String),
}

pub(crate) struct State {
    pub path: PathBuf,
    rotation: i32,
    initial_brightness: i32,
    phase: Phase,
    saving: Option<Job<Option<PathBuf>>>,
    notice: Option<Result<String, String>>,
    pub refresh_on_close: bool,
}

impl State {
    pub fn new(path: PathBuf, rotation: i32, initial_brightness: i32) -> Self {
        Self {
            path,
            rotation,
            initial_brightness,
            phase: Phase::Waiting(Instant::now()),
            saving: None,
            notice: None,
            refresh_on_close: false,
        }
    }

    pub fn waiting(&self) -> bool {
        matches!(self.phase, Phase::Waiting(_))
    }

    pub fn unavailable(&mut self) {
        self.phase = Phase::Failed(t!("edit.unavailable").to_string());
    }

    pub fn prepare(
        &mut self,
        ctx: &Context,
        threads: &BackgroundThreadJoiner,
        read: impl FnOnce() -> Result<RgbaImage, String> + Send + 'static,
    ) {
        let rotation = self.rotation.rem_euclid(4);
        self.phase = Phase::Preparing(worker(ctx, threads, move || {
            let rgba = read()?;
            Ok(match rotation {
                1 => imageops::rotate90(&rgba),
                2 => imageops::rotate180(&rgba),
                3 => imageops::rotate270(&rgba),
                _ => rgba,
            })
        }));
    }

    fn update_jobs(&mut self) {
        match &self.phase {
            Phase::Waiting(since) if since.elapsed() > Duration::from_secs(30) => {
                self.unavailable()
            }
            Phase::Preparing(job) => {
                if let Some(result) = poll(job) {
                    self.phase = match result {
                        Ok(image) => Phase::Ready(Box::new(Workspace {
                            edit: {
                                let mut edit = Edit::new(&self.path, image.dimensions());
                                edit.tone.brightness = self.initial_brightness;
                                edit
                            },
                            source: Arc::new(image),
                            locked: true,
                            cropping: false,
                            tools_hidden: false,
                            compare: false,
                            canvas: Canvas::default(),
                        })),
                        Err(e) => Phase::Failed(e),
                    };
                }
            }
            _ => {}
        }
        if let Some(result) = self.saving.as_ref().and_then(poll) {
            self.saving = None;
            self.notice = match result {
                Ok(Some(path)) => {
                    self.refresh_on_close |= self.path.parent() == path.parent();
                    Some(Ok(
                        t!("edit.saved", path = path.display().to_string()).to_string()
                    ))
                }
                Ok(None) => None,
                Err(e) => Some(Err(t!("edit.failed", error = e).to_string())),
            };
        }
    }

    /// Returns true when the user leaves this editing session.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        palette: &ThemePalette,
        threads: &BackgroundThreadJoiner,
        dialog: impl FnOnce() -> rfd::AsyncFileDialog,
    ) -> bool {
        self.update_jobs();
        let busy = self.saving.is_some();
        let escape =
            !busy && !ui.ctx().text_edit_focused() && ui.input(|i| i.key_pressed(Key::Escape));
        let mut close = false;
        let mut save = false;
        ui.painter()
            .rect_filled(ui.max_rect(), 0, palette.canvas_bg);
        ui.visuals_mut().override_text_color = Some(palette.text_normal);
        egui::Frame::NONE
            .fill(palette.panel_bg)
            .inner_margin(8)
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    if busy {
                        ui.disable();
                    }
                    ui.strong(t!("edit.title"));
                    if let Phase::Ready(w) = &mut self.phase {
                        save = styled_button(ui, t!("edit.save"), palette).clicked();
                        if choice(ui, t!("edit.compare"), w.compare, palette) {
                            w.compare = !w.compare;
                        }
                        if ui.button(t!("edit.reset")).clicked() {
                            w.reset(&self.path);
                            self.notice = None;
                        }
                        let label = if w.tools_hidden {
                            t!("edit.show_tools")
                        } else {
                            t!("edit.hide_tools")
                        };
                        if ui.button(label).clicked() {
                            w.tools_hidden = !w.tools_hidden;
                        }
                    }
                    close = ui.button(t!("btn.close")).clicked();
                    if ui.available_size_before_wrap().x > 120.0 {
                        let name = self.path.file_name().unwrap_or_default().to_string_lossy();
                        ui.add(
                            egui::Label::new(RichText::new(name).color(palette.text_muted))
                                .truncate(),
                        )
                        .on_hover_text(self.path.display().to_string());
                    }
                });
                if busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(t!("edit.saving"));
                    });
                } else if let Some(notice) = &self.notice {
                    let (color, text) = match notice {
                        Ok(s) => (palette.text_normal, s),
                        Err(s) => (palette.error, s),
                    };
                    ui.add(egui::Label::new(RichText::new(text).color(color)).truncate())
                        .on_hover_text(text);
                }
            });

        match &mut self.phase {
            Phase::Waiting(_) | Phase::Preparing(_) => {
                ui.centered_and_justified(|ui| {
                    ui.spinner();
                });
                ui.ctx().request_repaint_after(Duration::from_millis(100));
            }
            Phase::Failed(message) => {
                ui.vertical_centered(|ui| {
                    ui.add_space(24.0);
                    ui.colored_label(palette.error, message.as_str());
                });
            }
            Phase::Ready(w) => {
                if busy {
                    ui.disable();
                }
                w.show(ui, palette);
                if save {
                    let edit = w.edit;
                    let image = Arc::clone(&w.source);
                    let mut picker = dialog()
                        .set_title(t!("edit.save").to_string())
                        .add_filter(edit.format.label(), edit.format.extensions())
                        .set_file_name(edit.format.suggested_name(&self.path));
                    if let Some(parent) = self.path.parent() {
                        picker = picker.set_directory(parent);
                    }
                    self.notice = None;
                    self.saving = Some(worker(ui.ctx(), threads, move || {
                        let Some(file) = pollster::block_on(picker.save_file()) else {
                            return Ok(None);
                        };
                        edit.save_copy(&image, file.path().to_owned()).map(Some)
                    }));
                    ui.ctx().request_repaint();
                }
            }
        }
        (close || escape) && self.saving.is_none()
    }
}

struct Workspace {
    source: Arc<RgbaImage>,
    edit: Edit,
    locked: bool,
    cropping: bool,
    tools_hidden: bool,
    compare: bool,
    canvas: Canvas,
}

impl Workspace {
    fn reset(&mut self, path: &std::path::Path) {
        self.edit = Edit::new(path, self.source.dimensions());
        self.locked = true;
        self.cropping = false;
        self.compare = false;
        self.canvas.fit();
    }

    fn show(&mut self, ui: &mut Ui, palette: &ThemePalette) {
        let mut photo = ui.available_rect_before_wrap();
        if !self.tools_hidden {
            let mut tools = photo;
            let wide = photo.width() > 670.0 && photo.width() > photo.height() * 0.9;
            if wide {
                let width = (ui.text_style_height(&egui::TextStyle::Body) * 16.0)
                    .clamp(300.0, 420.0)
                    .min(photo.width() * 0.48);
                tools.min.x = photo.right() - width;
                photo.max.x = tools.left();
            } else {
                tools.min.y = photo.bottom() - (photo.height() * 0.46).min(320.0);
                photo.max.y = tools.top();
            }
            ui.painter().rect_filled(tools, 0, palette.panel_bg);
            let mut sidebar = ui.new_child(egui::UiBuilder::new().max_rect(tools.shrink(12.0)));
            sidebar.set_clip_rect(tools.intersect(ui.clip_rect()));
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(&mut sidebar, |ui| {
                    self.controls(ui, palette);
                });
        }
        if photo.is_positive() {
            self.canvas.show(
                ui,
                photo,
                &self.source,
                &mut self.edit,
                self.locked,
                self.cropping,
                self.compare,
            );
        }
    }

    fn controls(&mut self, ui: &mut Ui, palette: &ThemePalette) {
        let (w, h) = self.source.dimensions();
        ui.strong(t!("edit.tone"));
        let number_width = (ui.text_style_height(&egui::TextStyle::Body) * 3.2).max(72.0);
        ui.spacing_mut().slider_width = (ui.available_width() - number_width).max(72.0);
        let previous = self.edit.tone;
        for (label, value) in [
            (t!("edit.brightness"), &mut self.edit.tone.brightness),
            (t!("edit.contrast"), &mut self.edit.tone.contrast),
            (t!("edit.saturation"), &mut self.edit.tone.saturation),
            (t!("edit.warmth"), &mut self.edit.tone.warmth),
        ] {
            let id = ui
                .horizontal(|ui| {
                    let id = ui.label(label).id;
                    if *value != 0
                        && ui
                            .link(RichText::new(t!("edit.reset_one")).small())
                            .clicked()
                    {
                        *value = 0;
                    }
                    id
                })
                .inner;
            ui.add(egui::Slider::new(value, -100..=100)).labelled_by(id);
        }
        if self.edit.tone != previous {
            self.compare = false;
        }
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.strong(t!("edit.crop"));
            let label = if self.cropping {
                t!("edit.apply_crop")
            } else {
                t!("edit.select_crop")
            };
            if ui.button(label).clicked() {
                self.cropping = !self.cropping;
                self.compare = false;
                self.canvas.fit();
            }
            if ui.button(t!("edit.full")).clicked() {
                self.edit.set_crop(Crop::full((w, h)), self.locked);
                self.cropping = false;
                self.canvas.fit();
            }
        });
        let mut c = self.edit.crop;
        if self.cropping {
            ui.small(t!("edit.crop_hint"));
            ui.horizontal_wrapped(|ui| {
                number(ui, "X", &mut c.x, 0, w - 1);
                number(ui, "Y", &mut c.y, 0, h - 1);
            });
            c.w = c.w.min(w - c.x);
            c.h = c.h.min(h - c.y);
            ui.horizontal_wrapped(|ui| {
                number(ui, &t!("edit.width"), &mut c.w, 1, w - c.x);
                number(ui, &t!("edit.height"), &mut c.h, 1, h - c.y);
            });
            if c != self.edit.crop {
                self.edit.set_crop(c, self.locked);
            }
        } else {
            ui.colored_label(
                palette.text_muted,
                format!("{w} × {h}  →  {} × {} px", c.w, c.h),
            );
        }
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.strong(t!("edit.size"));
            if ui.button("100%").clicked() {
                self.edit.size = [c.w, c.h];
            }
            if ui.button("50%").clicked() {
                self.edit.size = [c.w.div_ceil(2), c.h.div_ceil(2)];
            }
        });
        let [width, height] = &mut self.edit.size;
        let relock = ui.checkbox(&mut self.locked, t!("edit.lock")).changed() && self.locked;
        ui.horizontal_wrapped(|ui| {
            if (number(ui, &t!("edit.width"), width, 1, u32::MAX) || relock) && self.locked {
                *height = proportional(*width, c.w, c.h);
            }
            if number(ui, &t!("edit.height"), height, 1, u32::MAX) && self.locked {
                *width = proportional(*height, c.h, c.w);
            }
        });
        ui.separator();
        ui.strong(t!("edit.format"));
        ui.horizontal_wrapped(|ui| {
            for format in Format::ALL {
                if choice(ui, format.label(), self.edit.format == format, palette) {
                    self.edit.format = format;
                }
            }
        });
        match self.edit.format {
            Format::Jpeg => {
                ui.label(t!("edit.quality"));
                ui.add(egui::Slider::new(&mut self.edit.quality, 1..=100));
                ui.small(t!("edit.jpeg_hint"));
            }
            Format::Ico => {
                let [width, height] = self.edit.output_size();
                ui.small(t!("edit.ico_hint", width = width, height = height));
            }
            Format::Gif => {
                ui.small(t!("edit.gif_hint"));
            }
            Format::Ppm => {
                ui.small(t!("edit.ppm_hint"));
            }
            Format::Pgm => {
                ui.small(t!("edit.pgm_hint"));
            }
            Format::Farbfeld => {
                ui.small(t!("edit.ff_hint"));
            }
            _ => {}
        }
        ui.add_space(6.0);
        ui.small(t!("edit.hint"));
    }
}

fn choice(
    ui: &mut Ui,
    label: impl Into<egui::WidgetText>,
    selected: bool,
    palette: &ThemePalette,
) -> bool {
    let mut button = egui::Button::selectable(selected, label).frame_when_inactive(true);
    if selected {
        button = button.stroke((1.5, palette.button_primary));
    }
    ui.add(button).clicked()
}

fn number(ui: &mut Ui, label: &str, value: &mut u32, min: u32, max: u32) -> bool {
    let id = ui.label(label).id;
    ui.add(egui::DragValue::new(value).range(min..=max))
        .labelled_by(id)
        .changed()
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn viewing_brightness_initializes_editor_without_baking_it_into_pixels() {
        let mut state = State::new("test.png".into(), 0, 20);
        let (tx, rx) = crossbeam_channel::bounded(1);
        let color = Rgba([12, 45, 78, 255]);
        tx.send(Ok(RgbaImage::from_pixel(1, 1, color))).unwrap();
        state.phase = Phase::Preparing(rx);
        state.update_jobs();
        let Phase::Ready(work) = &mut state.phase else {
            panic!("no workspace")
        };
        assert_eq!(work.source[(0, 0)], color);
        assert_eq!(work.edit.tone.brightness, 20);
        work.reset(&state.path);
        assert_eq!(work.edit.tone.brightness, 0);
    }

    #[test]
    fn rotation_is_applied_before_preview_and_export() {
        let ctx = Context::default();
        let threads = BackgroundThreadJoiner::new();
        let mut state = State::new("test.png".into(), 1, 0);
        state.prepare(&ctx, &threads, || {
            Ok(RgbaImage::from_fn(3, 2, |x, y| {
                Rgba([x as u8, y as u8, 42, 255])
            }))
        });
        let Phase::Preparing(job) = &state.phase else {
            panic!("missing image job")
        };
        let image = job.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        assert_eq!(image.dimensions(), (2, 3));
        assert_eq!(image[(0, 0)], Rgba([0, 1, 42, 255]));
        assert_eq!(image[(1, 2)], Rgba([2, 0, 42, 255]));
    }
}
