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

//! Keep coordinates local to the visible page. No per-document height sum or
//! full-document texture is required, even when jumping to page 1,000,000.
use super::*;
use crate::app::rendering::{
    geometry::{PlaneLayout, rotated_image_size_for_display},
    plane::draw_sdr_texture_plane,
};
use egui::{Color32, Rect, pos2, vec2};
const GAP: f32 = 14.;
pub(super) struct Layout {
    page: u32,
    offset: Vec2,
    zoom: f32,
    width: f32,
    bar_drag: Option<f32>,
    thumb: Option<(Rect, Color32)>,
    rect: Option<(Rect, Rect)>,
}
impl Default for Layout {
    fn default() -> Self {
        Self {
            page: 0,
            offset: vec2(0., GAP),
            zoom: 1.,
            width: 0.,
            bar_drag: None,
            thumb: None,
            rect: None,
        }
    }
}
impl Layout {
    pub(super) fn jump(&mut self, page: u32) {
        self.page = page;
        self.offset.y = GAP;
        self.rect = None;
    }
    fn scale(&mut self, factor: f32, anchor: Vec2) {
        if !factor.is_finite() || factor < 0. {
            return;
        }
        let next = if factor == 0. {
            1.
        } else {
            (self.zoom * factor).clamp(0.45, 6.)
        };
        self.offset = anchor + (self.offset - anchor) * (next / self.zoom);
        self.width *= next / self.zoom;
        self.zoom = next;
        if factor == 0. {
            self.offset.x = 0.;
        }
    }
    fn scroll_bar(
        &mut self,
        ui: &Ui,
        canvas: Rect,
        pages: u32,
        height: f32,
        enabled: bool,
    ) -> bool {
        let track = Rect::from_min_max(
            pos2(canvas.right() - 17., canvas.top() + 4.),
            canvas.max - vec2(3., 4.),
        );
        let thumb = (track.height() / pages as f32).max(34.).min(track.height());
        let run = track.height() - thumb;
        self.thumb = None;
        if run <= 0. {
            return false;
        }
        let end = (height + 2. * GAP - canvas.height()).max(0.);
        let span = (pages - 1) as f32 + end / (height + GAP);
        let progress =
            ((self.page as f32 + (GAP - self.offset.y) / (height + GAP)) / span).clamp(0., 1.);
        let top = track.top() + progress * run;
        let (pointer, pressed, down) = ui.input(|i| {
            (
                i.pointer.interact_pos(),
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
            )
        });
        if !enabled || !down {
            self.bar_drag = None;
        }
        if enabled
            && pressed
            && let Some(p) = pointer.filter(|p| track.contains(*p))
        {
            self.bar_drag = Some(if (top..=top + thumb).contains(&p.y) {
                p.y - top
            } else {
                thumb * 0.5
            });
        }
        let hover = pointer.is_some_and(|p| track.contains(p)) || self.bar_drag.is_some();
        let rect = Rect::from_min_size(pos2(track.left(), top), vec2(track.width(), thumb))
            .shrink2(vec2(if hover { 1. } else { 3. }, 0.));
        self.thumb = Some((
            rect,
            ui.visuals()
                .text_color()
                .gamma_multiply(if hover { 0.85 } else { 0.62 }),
        ));
        if let Some(grab) = self.bar_drag
            && let Some(p) = pointer
        {
            let position = ((p.y - grab - track.top()) / run).clamp(0., 1.) * span;
            self.page = (position.floor() as u32).min(pages - 1);
            self.offset.y = GAP - position.fract() * (height + GAP);
            ui.ctx().request_repaint();
            return true;
        }
        false
    }
}
impl Reader {
    fn height(&self, page: u32, width: f32, rotation: i32) -> f32 {
        let ratio = self
            .visible_texture(page)
            .or_else(|| self.cache.first().map(|p| &p.texture))
            .map_or(1.414, |texture| {
                let size = rotated_image_size_for_display(texture.resolution_vec2(), rotation);
                size.y / size.x
            });
        width * ratio
    }
    fn position(&mut self, canvas: Rect, pages: u32, rotation: i32) {
        let w = self.layout.width;
        let mut n = self.layout.page;
        let mut y = self.layout.offset.y;
        // Make the page near the upper third active. A keyboard jump always starts at the top.
        let marker = (canvas.height() * 0.30).min(w * 0.36).max(GAP);
        for _ in 0..64 {
            let h = self.height(n, w, rotation);
            if n + 1 < pages && y + h + GAP < marker {
                y += h + GAP;
                n += 1;
            } else if n > 0 && y > marker.max(GAP) {
                n -= 1;
                y -= self.height(n, w, rotation) + GAP;
            } else {
                break;
            }
        }
        if n == 0 {
            y = y.min(GAP)
        }
        if n == pages - 1 {
            y = y.max((canvas.height() - self.height(n, w, rotation) - GAP).min(GAP));
        }
        self.layout.page = n;
        self.layout.offset.y = y;
        let pan = ((w - canvas.width()) * 0.5 + 20.).max(0.);
        self.layout.offset.x = self.layout.offset.x.clamp(-pan, pan);
    }
}
impl ImageViewerApp {
    pub(crate) fn pdf_page_rect(&self, canvas: Rect) -> Option<Rect> {
        if !self.continuous_pdf() {
            return None;
        }
        self.document_preview
            .reader
            .layout
            .rect
            .filter(|(c, _)| *c == canvas)
            .map(|(_, r)| r)
    }
    pub(crate) fn pdf_zoom(&mut self, factor: f32, ctx: &Context) {
        let l = &mut self.document_preview.reader.layout;
        let y = l.rect.map_or(0., |(c, _)| c.height() * 0.5);
        l.scale(factor, vec2(0., y));
        ctx.request_repaint();
    }
    pub(in crate::app::preview) fn reader_buttons(
        &mut self,
        ui: &mut Ui,
        view: &mut View,
        narrow: bool,
    ) {
        let r = &mut self.document_preview.reader;
        let mut continuous = !r.single;
        if ui
            .toggle_value(&mut continuous, t!("preview.continuous"))
            .on_hover_text(t!("preview.scroll_hint"))
            .changed()
        {
            r.single = !continuous;
            r.extra.clear();
            r.overview.clear();
            r.jump(view.page);
            self.pan_offset = Vec2::ZERO;
            self.zoom_factor = 1.;
        }
        if !continuous {
            return;
        }
        if !narrow {
            if ui.button("−").clicked() {
                self.pdf_zoom(1. / 1.15, ui.ctx())
            }
            let label = format!("{:.0}%", self.document_preview.reader.layout.zoom * 100.);
            if ui
                .button(label)
                .on_hover_text(t!("preview.reset_zoom"))
                .clicked()
            {
                self.pdf_zoom(0., ui.ctx())
            }
            if ui.button("+").clicked() {
                self.pdf_zoom(1.15, ui.ctx())
            }
            if ui.available_width() > 420. {
                ui.weak(t!("preview.scroll_hint"));
            }
        }
    }
    pub(crate) fn draw_pdf_reader(
        &mut self,
        ui: &Ui,
        canvas: Rect,
        response: &egui::Response,
        enabled: bool,
    ) {
        let Some(info) = self.preview_info() else {
            return;
        };
        if canvas.width() < 32. || canvas.height() < 32. {
            return;
        }
        self.sync_reader();
        if self.transition_start.is_some() {
            self.compute_transition_params();
            ui.ctx().request_repaint();
        }
        let view = self.requested_view(info);
        let rot = self.current_rotation;
        let enabled = enabled
            && !self.refresh_scan_in_progress
            && !self.is_pixel_region_selection_active(ui.ctx());
        let r = &mut self.document_preview.reader;
        if r.source.is_none() {
            return;
        }
        let base = (canvas.width() - 44.).min(canvas.height() * 1.14).max(24.);
        let l = &mut r.layout;
        if l.width > 0. {
            l.offset.y = GAP + (l.offset.y - GAP) * (base * l.zoom / l.width);
        }
        if enabled && response.hovered() && l.bar_drag.is_none() {
            let (delta, zoom, mouse, mods) = ui.input(|i| {
                (
                    i.smooth_scroll_delta(),
                    i.zoom_delta(),
                    i.pointer.hover_pos(),
                    i.modifiers,
                )
            });
            if !mods.alt {
                if let Some(p) = mouse
                    && (zoom - 1.).abs() > 0.00001
                {
                    l.scale(zoom, p - canvas.center_top())
                }
                if !mods.ctrl && !mods.command {
                    l.offset += delta * 1.65;
                }
            }
        }
        l.width = base * l.zoom;
        let h = r.height(r.layout.page, r.layout.width, rot);
        if !r.layout.scroll_bar(
            ui,
            canvas,
            info.pages,
            h,
            enabled && (response.hovered() || response.dragged() || r.layout.bar_drag.is_some()),
        ) && enabled
            && response.dragged_by(egui::PointerButton::Primary)
        {
            r.layout.offset += response.drag_delta();
        }
        r.position(canvas, info.pages, rot);
        let page = r.layout.page;
        if page != view.page {
            self.request_frame(ui.ctx(), View { page, ..view });
        }
        let r = &mut self.document_preview.reader;
        let w = r.layout.width;
        let x = canvas.center().x + r.layout.offset.x - w * 0.5;
        let mut y = canvas.top() + r.layout.offset.y;
        let mut first = page;
        while first > 0 && y > canvas.top() + GAP && page - first < 16 {
            first -= 1;
            y -= r.height(first, w, rot) + GAP;
        }
        r.layout.rect = None;
        r.extra.clear();
        for n in first..info.pages.min(page + 17) {
            if y >= canvas.bottom() {
                break;
            }
            let h = r.height(n, w, rot);
            let dest = Rect::from_min_size(pos2(x, y), vec2(w, h));
            y += h + GAP;
            if !canvas.intersects(dest) {
                continue;
            }
            let painter = ui.painter().with_clip_rect(canvas);
            painter.rect_filled(dest.expand(1.), 1, Color32::from_black_alpha(72));
            if n.abs_diff(page) > 2 {
                r.extra.push(n);
            }
            if let Some(texture) = r.visible_texture(n) {
                let layout = PlaneLayout::from_dest(texture.resolution_vec2(), rot, dest);
                draw_sdr_texture_plane(
                    ui,
                    canvas,
                    self.view_brightness.texture(texture.id()),
                    layout.unrotated_dest,
                    Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
                    Color32::WHITE,
                    &layout,
                );
                if n == page
                    && !self
                        .document_preview
                        .pending
                        .as_ref()
                        .is_some_and(|j| j.view.page != info.view.page)
                {
                    r.layout.rect = Some((canvas, dest));
                }
            } else {
                if n.abs_diff(page) > 2 && !r.failed.contains(&n) && r.prefetch.is_none() {
                    ui.ctx().request_repaint_after(Duration::from_millis(50));
                }
                painter.rect_filled(dest, 0, ui.visuals().faint_bg_color);
                painter.text(
                    dest.intersect(canvas).center(),
                    egui::Align2::CENTER_CENTER,
                    format!(
                        "{}  ·  {}",
                        n + 1,
                        if r.failed.contains(&n) {
                            t!("preview.pdf_error")
                        } else {
                            t!("preview.loading")
                        }
                    ),
                    egui::TextStyle::Body.resolve(ui.style()),
                    ui.visuals().weak_text_color(),
                );
            }
        }
        if let Some((rect, color)) = r.layout.thumb {
            ui.painter()
                .rect_filled(rect.expand(1.), 6, Color32::from_black_alpha(110));
            ui.painter().rect_filled(rect, 6, color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn mock_page(ctx: &Context, n: u32, w: usize, h: usize) -> Page {
        let view = View {
            page: n,
            ..Default::default()
        };
        let mut image = DecodedImage::new(w as u32, h as u32, vec![255; w * h * 4]);
        image.preview = Some(Info {
            pages: 1_000_000,
            view,
            embedded: false,
            triangles: 0,
        });
        let texture = ctx.load_texture(
            "test-page",
            egui::ColorImage::from_rgba_unmultiplied([w, h], image.rgba()),
            egui::TextureOptions::LINEAR,
        );
        Page {
            view,
            image,
            texture,
        }
    }
    #[test]
    fn mixed_pages_scroll_across_seam_in_both_directions() {
        let ctx = Context::default();
        let mut r = Reader::default();
        r.keep(mock_page(&ctx, 0, 2, 3), 0);
        r.keep(mock_page(&ctx, 1, 3, 2), 0);
        let canvas = Rect::from_min_size(egui::Pos2::ZERO, vec2(650., 640.));
        r.layout.width = 600.;
        r.layout.offset.y = -800.;
        r.position(canvas, 3, 0);
        assert_eq!(r.layout.page, 1);
        assert_eq!(r.layout.offset.y, 114.);
        r.layout.offset.y += 160.;
        r.position(canvas, 3, 0);
        assert_eq!(r.layout.page, 0);
        assert_eq!(r.layout.offset.y, -640.);
        r.layout.offset.y = 300.;
        r.position(canvas, 3, 0);
        assert_eq!(r.layout.offset.y, GAP);
        assert_eq!(r.height(1, 600., 1), 900.);
    }
    #[test]
    fn zoom_preserves_pointer_and_is_bounded() {
        let mut layout = Layout::default();
        layout.offset = vec2(40., -300.);
        layout.width = 700.;
        let p = vec2(-100., 365.);
        let here = (p - layout.offset) / layout.width;
        layout.scale(1.5, p);
        assert!(((p - layout.offset) / layout.width - here).length() < 0.001);
        layout.scale(100., p);
        assert_eq!(layout.zoom, 6.);
        layout.scale(0., p);
        assert_eq!(layout.zoom, 1.);
        assert_eq!(layout.offset.x, 0.);
    }
    #[test]
    fn million_page_jump_keeps_local_precision_and_bounded_textures() {
        let ctx = Context::default();
        let mut r = Reader::default();
        for n in 999_980..1_000_000 {
            r.keep(mock_page(&ctx, n, 2, 3), n);
        }
        assert_eq!(r.cache.len(), 5);
        assert!(r.cache.iter().all(|p| p.view.page >= 999_995));
        r.jump(999_999);
        r.layout.width = 600.;
        let canvas = Rect::from_min_size(egui::Pos2::ZERO, vec2(650., 640.));
        r.layout.offset.y = -5000.;
        r.position(canvas, 1_000_000, 0);
        assert_eq!(r.layout.page, 999_999);
        assert_eq!(r.layout.offset.y, -274.);
        r.layout.offset.y += 0.25;
        r.position(canvas, 1_000_000, 0);
        assert_eq!(r.layout.offset.y, -273.75);
    }
}
