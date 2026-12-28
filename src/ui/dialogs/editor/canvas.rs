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

use crate::image_edit::{Adjustments, Crop, Edit, Format, proportional};
use crossbeam_channel::Receiver;
use eframe::egui::{
    self, Color32, ColorImage, Context, Pos2, Rect, StrokeKind, TextureHandle, TextureOptions, Ui,
    Vec2, pos2, vec2,
};
use image::{RgbaImage, imageops};
use std::sync::Arc;

struct Preview {
    region: Crop,
    original: Option<(Arc<RgbaImage>, ColorImage)>,
    adjusted: Option<(Adjustments, ColorImage)>,
}

fn preview(source: &RgbaImage, region: Crop) -> RgbaImage {
    let Crop { x, y, w, h } = region;
    let view = imageops::crop_imm(source, x, y, w, h);
    let side = w.max(h);
    if side <= 1600 {
        view.to_image()
    } else {
        imageops::thumbnail(
            &*view,
            proportional(w, side, 1600),
            proportional(h, side, 1600),
        )
    }
}

fn color_image(image: &RgbaImage) -> ColorImage {
    ColorImage::from_rgba_unmultiplied([image.width() as usize, image.height() as usize], image)
}

struct Display {
    region: Crop,
    base: Arc<RgbaImage>,
    original: TextureHandle,
    adjusted: Option<(Adjustments, TextureHandle)>,
}

#[derive(Default)]
pub(super) struct Canvas {
    display: Option<Display>,
    pending: Option<Receiver<Preview>>,
    drag: Option<Drag>,
    zoom: f32,
    pan: Vec2,
}

impl Canvas {
    pub(super) fn fit(&mut self) {
        self.zoom = 1.0;
        self.pan = Vec2::ZERO;
        self.drag = None;
    }

    // At most one preview in flight. The next pass takes the latest slider values.
    fn update(&mut self, ctx: &Context, source: &Arc<RgbaImage>, region: Crop, tone: Adjustments) {
        if let Some(job) = &self.pending
            && let Ok(next) = job.try_recv()
        {
            self.pending = None;
            if next.region == region {
                if let Some((base, color)) = next.original {
                    self.display = Some(Display {
                        region,
                        base,
                        original: ctx.load_texture("edit-before", color, TextureOptions::LINEAR),
                        adjusted: None,
                    });
                }
                if let Some((applied, color)) = next.adjusted
                    && let Some(d) = &mut self.display
                {
                    match &mut d.adjusted {
                        Some((last, texture)) => {
                            texture.set(color, TextureOptions::LINEAR);
                            *last = applied;
                        }
                        slot => {
                            *slot = Some((
                                applied,
                                ctx.load_texture("edit-after", color, TextureOptions::LINEAR),
                            ))
                        }
                    }
                }
            }
        }
        let display = self.display.as_ref().filter(|d| d.region == region);
        let neutral = tone == Adjustments::default();
        if self.pending.is_some()
            || display.is_some_and(|d| {
                neutral || d.adjusted.as_ref().is_some_and(|(last, _)| *last == tone)
            })
        {
            return;
        }
        let cached = display.map(|d| Arc::clone(&d.base));
        let source = Arc::clone(source);
        let ctx = ctx.clone();
        let (tx, rx) = crossbeam_channel::bounded(1);
        self.pending = Some(rx);
        rayon::spawn(move || {
            // Only a new crop needs a fresh base. Keep pixel conversion off the UI thread.
            let (pixels, original) = match cached {
                Some(pixels) => (pixels, None),
                None => {
                    let base = Arc::new(preview(&source, region));
                    let original = color_image(&base);
                    (Arc::clone(&base), Some((base, original)))
                }
            };
            let adjusted = (!neutral).then(|| {
                let mut adjusted = (*pixels).clone();
                tone.apply(&mut adjusted);
                (tone, color_image(&adjusted))
            });
            let _ = tx.send(Preview {
                region,
                original,
                adjusted,
            });
            ctx.request_repaint();
        });
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        source: &Arc<RgbaImage>,
        edit: &mut Edit,
        locked: bool,
        cropping: bool,
        compare: bool,
    ) {
        let full = Crop::full(source.dimensions());
        let region = if cropping { full } else { edit.crop };
        self.update(ui.ctx(), source, region, edit.tone);
        let Some(display) = self.display.as_ref().filter(|d| d.region == region) else {
            ui.put(
                Rect::from_center_size(area.center(), Vec2::splat(30.0)),
                egui::Spinner::new(),
            );
            return;
        };
        let texture = match &display.adjusted {
            Some((_, texture)) if !compare && edit.tone != Adjustments::default() => texture,
            _ => &display.original,
        };
        let viewport = area.shrink(12.0);
        if !viewport.is_positive() {
            return;
        }
        let [w, h] = if cropping {
            [full.w, full.h]
        } else {
            edit.size
        };
        let size = vec2(w as f32, h as f32);
        let fit = (viewport.width() / size.x).min(viewport.height() / size.y);
        let response = ui.interact(
            area,
            ui.scope_id().with("editor-photo"),
            egui::Sense::click_and_drag(),
        );
        self.zoom = self.zoom.max(1.0);
        if !cropping {
            if response.double_clicked() {
                self.zoom = 1.0;
                self.pan = Vec2::ZERO;
            }
            if let Some(pos) = response.hover_pos() {
                let factor =
                    ui.input(|i| (i.smooth_scroll_delta().y * 0.005).exp() * i.zoom_delta());
                let next = (self.zoom * factor).clamp(1.0, 20.0);
                self.pan = crate::app::rendering::geometry::zoom_pan_offset_for_screen_point(
                    pos,
                    viewport,
                    next / self.zoom,
                    self.pan,
                );
                self.zoom = next;
            }
            self.pan += response.drag_delta();
        }
        let scaled = size * (fit * self.zoom);
        let limit = ((scaled - viewport.size()) * 0.5).max(Vec2::ZERO);
        self.pan = self.pan.clamp(-limit, limit);
        let dest = Rect::from_center_size(viewport.center() + self.pan, scaled);
        let painter = ui.painter().with_clip_rect(area);
        if edit.format == Format::Jpeg {
            painter.rect_filled(dest, 0, Color32::WHITE);
        }
        painter.image(
            texture.id(),
            dest,
            Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
            Color32::WHITE,
        );
        if cropping {
            let response = response.on_hover_and_drag_cursor(egui::CursorIcon::Crosshair);
            if response.drag_started()
                && let Some(p) = ui.input(|i| i.pointer.press_origin())
            {
                self.drag = Some(Drag::begin(p, dest, full, edit.crop));
            }
            if let Some(drag) = &self.drag
                && let Some(p) = response.interact_pointer_pos()
            {
                edit.set_crop(drag.at(p, dest, full), locked);
            }
            if response.drag_stopped() {
                self.drag = None;
            }
            draw_crop(&painter, dest, screen_rect(edit.crop, dest, full));
        }
    }
}

fn screen_rect(crop: Crop, dest: Rect, full: Crop) -> Rect {
    let point = |x: u32, y: u32| {
        dest.min + dest.size() * vec2(x as f32 / full.w as f32, y as f32 / full.h as f32)
    };
    Rect::from_min_max(
        point(crop.x, crop.y),
        point(crop.x + crop.w, crop.y + crop.h),
    )
}

fn pixel(p: Pos2, dest: Rect, full: Crop) -> [u32; 2] {
    let uv = ((p - dest.min) / dest.size()).clamp(Vec2::ZERO, Vec2::splat(1.0));
    [
        (uv.x * full.w as f32).round() as u32,
        (uv.y * full.h as f32).round() as u32,
    ]
}

enum Drag {
    Select([u32; 2]),
    Move([u32; 2], Crop),
}

impl Drag {
    fn begin(p: Pos2, dest: Rect, full: Crop, crop: Crop) -> Self {
        let rect = screen_rect(crop, dest, full);
        for (corner, opposite) in [
            (rect.left_top(), rect.right_bottom()),
            (rect.right_top(), rect.left_bottom()),
            (rect.right_bottom(), rect.left_top()),
            (rect.left_bottom(), rect.right_top()),
        ] {
            if corner.distance(p) < 12.0 {
                return Self::Select(pixel(opposite, dest, full));
            }
        }
        let start = pixel(p, dest, full);
        if crop != full && rect.contains(p) {
            Self::Move(start, crop)
        } else {
            Self::Select(start)
        }
    }

    fn at(&self, p: Pos2, dest: Rect, full: Crop) -> Crop {
        let [x, y] = pixel(p, dest, full);
        match *self {
            Self::Select([a, b]) => Crop {
                x: a.min(x).min(full.w - 1),
                y: b.min(y).min(full.h - 1),
                w: a.abs_diff(x).max(1),
                h: b.abs_diff(y).max(1),
            },
            Self::Move([a, b], mut crop) => {
                crop.x = (crop.x + x).saturating_sub(a).min(full.w - crop.w);
                crop.y = (crop.y + y).saturating_sub(b).min(full.h - crop.h);
                crop
            }
        }
    }
}

fn draw_crop(painter: &egui::Painter, dest: Rect, selection: Rect) {
    for rect in [
        Rect::from_min_max(dest.min, pos2(dest.right(), selection.top())),
        Rect::from_min_max(pos2(dest.left(), selection.bottom()), dest.max),
        Rect::from_min_max(pos2(dest.left(), selection.top()), selection.left_bottom()),
        Rect::from_min_max(
            selection.right_top(),
            pos2(dest.right(), selection.bottom()),
        ),
    ] {
        painter.rect_filled(rect, 0, Color32::from_black_alpha(155));
    }
    let line = (1.0, Color32::from_white_alpha(120));
    for t in [1.0 / 3.0, 2.0 / 3.0] {
        painter.hline(
            selection.x_range(),
            selection.top() + selection.height() * t,
            line,
        );
        painter.vline(
            selection.left() + selection.width() * t,
            selection.y_range(),
            line,
        );
    }
    painter.rect_stroke(selection, 0, (1.5, Color32::WHITE), StrokeKind::Inside);
    for p in [
        selection.left_top(),
        selection.right_top(),
        selection.right_bottom(),
        selection.left_bottom(),
    ] {
        painter.circle(p, 4.5, Color32::WHITE, (1.0, Color32::BLACK));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crop_uses_unscaled_pixels_clamps_to_bounds_and_supports_reverse_drag() {
        let dest = Rect::from_min_size(pos2(10.0, 20.0), vec2(400.0, 200.0));
        let full = Crop::full((800, 400));
        let start = pos2(310.0, 170.0);
        let end = pos2(110.0, 70.0);
        let selection = Drag::begin(start, dest, full, full).at(end, dest, full);
        assert_eq!(
            selection,
            Crop {
                x: 200,
                y: 100,
                w: 400,
                h: 200
            }
        );
        assert_eq!(
            screen_rect(selection, dest, full),
            Rect::from_two_pos(start, end)
        );
        let moved =
            Drag::begin(dest.center(), dest, full, selection).at(pos2(-12.0, 950.0), dest, full);
        assert_eq!(
            moved,
            Crop {
                x: 0,
                y: 200,
                w: 400,
                h: 200
            }
        );
        let resized = Drag::begin(start, dest, full, selection).at(dest.max, dest, full);
        assert_eq!(
            resized,
            Crop {
                x: 200,
                y: 100,
                w: 600,
                h: 300
            }
        );
        let single = Drag::begin(dest.max, dest, full, selection).at(dest.max, dest, full);
        assert!(single.fits((800, 400)));
        assert_eq!((single.w, single.h), (1, 1));
    }

    #[test]
    fn preview_does_not_change_the_export_source() {
        let original = RgbaImage::from_fn(2000, 20, |x, y| image::Rgba([x as u8, y as u8, 1, 255]));
        assert_eq!(
            preview(&original, Crop::full(original.dimensions())).dimensions(),
            (1600, 16)
        );
        let detail = preview(
            &original,
            Crop {
                x: 1800,
                y: 6,
                w: 200,
                h: 10,
            },
        );
        assert_eq!(detail[(0, 0)], original[(1800, 6)]);
        assert_eq!(detail.dimensions(), (200, 10));
    }
}
