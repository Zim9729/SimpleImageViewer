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

//! The full page remains the source for editing, copying and printing. Only the
//! visible region is rasterized again when the display exceeds its resolution.
use super::*;
use crate::app::rendering::{geometry::PlaneLayout, plane::draw_sdr_texture_plane};
use crate::preview::Region;
use egui::{Color32, Pos2, Rect};
const REFINE_DELAY: Duration = Duration::from_millis(48);

#[derive(Default)]
pub(in crate::app::preview) struct State {
    wanted: Option<(Region, Instant)>,
    pending: Option<Pending>,
    shown: Option<(Region, TextureHandle)>,
    failed: Option<Region>,
}
struct Pending {
    area: Region,
    rx: Receiver<TextureHandle>,
    cancel: DecodeCancelFlag,
}
impl Drop for Pending {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}
impl State {
    pub(in crate::app::preview) fn refining(&self) -> bool {
        self.wanted.is_some_and(|(area, _)| {
            self.failed != Some(area) && self.shown.as_ref().is_none_or(|(drawn, _)| *drawn != area)
        })
    }
    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
    }
}

fn request(layout: &PlaneLayout, canvas: Rect, ppp: f32) -> Option<Region> {
    let full = layout.unrotated_dest;
    if !(layout.effective_scale * ppp > 0.45 && full.is_finite() && full.is_positive()) {
        return None;
    }
    let visible = layout.dest.intersect(canvas.expand(24.));
    if !visible.is_positive() {
        return None;
    }
    let inverse = egui::emath::Rot2::from_angle(-layout.angle);
    let to_source = |p: Pos2| layout.pivot + inverse * (p - layout.pivot);
    let clipped =
        Rect::from_two_pos(to_source(visible.min), to_source(visible.max)).intersect(full);
    let start = (clipped.min - full.min) / full.size();
    let end = (clipped.max - full.min) / full.size();
    let unit = |n: f32| (n.clamp(0., 1.) * 1_000_000.).round() as u32;
    if !clipped.is_positive() {
        return None;
    }
    let [x, y, right, bottom] = [unit(start.x), unit(start.y), unit(end.x), unit(end.y)];
    // A single millionth spans several screen pixels at maximum zoom. Match
    // the output aspect to the quantized bounds, including the edge overscan.
    if right <= x || bottom <= y {
        return None;
    }
    let span = egui::vec2((right - x) as f32, (bottom - y) as f32);
    let size = span * (full.size() / 1_000_000.) * ppp;
    let scale = 1.45_f32
        .min(3839. / size.max_elem())
        .min((8_980_000. / (size.x * size.y)).sqrt());
    if layout.effective_scale * ppp * scale < 0.85 {
        return None;
    }
    let area = Region([
        x,
        y,
        right,
        bottom,
        (size.x * scale).round() as u32,
        (size.y * scale).round() as u32,
    ]);
    area.valid().then_some(area)
}
fn placement(area: Region, full: Rect) -> Rect {
    let [x, y, r, b, _, _] = area.0;
    let map = |x, y| full.min + full.size() * (egui::vec2(x as f32, y as f32) / 1_000_000.);
    Rect::from_min_max(map(x, y), map(r, b))
}
impl ImageViewerApp {
    pub(crate) fn draw_cad_detail(
        &mut self,
        ui: &Ui,
        canvas: Rect,
        layout: &PlaneLayout,
        texture: TextureId,
    ) {
        if self.preview_pending() || self.current_pdf() {
            return;
        }
        let Some(info) = self.preview_info() else {
            return;
        };
        let r = &mut self.document_preview.reader;
        if r.source != Some(texture) || info.embedded {
            return;
        }
        let state = &mut r.precision;
        let ctx = ui.ctx();
        let now = Instant::now();
        let Some(area) = request(layout, canvas, ctx.pixels_per_point()) else {
            *state = State::default();
            return;
        };
        if state.wanted.map(|(a, _)| a) != Some(area) {
            state.wanted = Some((area, now));
            state.failed = None;
            ctx.request_repaint_after(REFINE_DELAY);
        }
        if let Some(job) = state.pending.take() {
            // Coalesce pointer motion before superseding a running tile.
            // A brief move back to the old area still gets the original result.
            if job.area != area && state.wanted.unwrap().1.elapsed() >= REFINE_DELAY {
                job.cancel.cancel();
            } else {
                match job.rx.try_recv() {
                    Ok(image) => state.shown = Some((job.area, image)),
                    Err(TryRecvError::Empty) => {
                        state.pending = Some(job);
                        ctx.request_repaint_after(Duration::from_millis(80));
                    }
                    Err(_) => state.failed = Some(job.area),
                }
            }
        }
        if let Some((done, image)) = &state.shown {
            let rect = placement(*done, layout.unrotated_dest);
            if done == &area
                || (image.resolution()[0] as f32 > rect.width() / layout.effective_scale)
            {
                draw_sdr_texture_plane(
                    ui,
                    canvas,
                    self.view_brightness.texture(image.id()),
                    rect,
                    Rect::from_min_max(Pos2::ZERO, egui::pos2(1., 1.)),
                    Color32::WHITE,
                    layout,
                );
            }
            if *done == area {
                return;
            }
        }
        if state.pending.is_some() || state.failed == Some(area) {
            return;
        }
        if let Some(wait) = REFINE_DELAY.checked_sub(state.wanted.unwrap().1.elapsed()) {
            ctx.request_repaint_after(wait);
            return;
        }
        let session = r.session.clone();
        let path = r.path.clone();
        let wake = ctx.clone();
        let cancel = DecodeCancelFlag::new();
        let (tx, rx) = crossbeam_channel::bounded(1);
        state.pending = Some(Pending {
            area,
            rx,
            cancel: cancel.clone(),
        });
        r.idle = Some(now);
        self.background_threads.spawn("cad-detail", move || {
            if let Ok(image) = session.load_region(&path, info.view, false, Some(area), &cancel)
                && !cancel.is_cancelled()
                && image.preview.is_none()
            {
                let pixels = egui::ColorImage::from_rgba_unmultiplied(
                    [image.width as usize, image.height as usize],
                    image.rgba(),
                );
                let _ =
                    tx.send(wake.load_texture("cad-region", pixels, egui::TextureOptions::LINEAR));
            }
            drop(tx);
            wake.request_repaint();
        });
        ctx.request_repaint_after(Duration::from_millis(80));
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deep_zoom_keeps_viewport_covered_and_texture_bounded() {
        let canvas = Rect::from_min_size(Pos2::ZERO, egui::vec2(2560., 1392.));
        for rotation in 0..4 {
            let size = egui::vec2(1802., 3840.);
            let viewport =
                crate::app::rendering::geometry::rotated_image_size_for_display(size, rotation)
                    * 2048.;
            let layout = PlaneLayout::from_dest(
                size,
                rotation,
                Rect::from_min_size(Pos2::ZERO - viewport * 0.93, viewport),
            );
            let area = request(&layout, canvas, 1.).unwrap();
            let dest = placement(area, layout.unrotated_dest);
            let rot = |p: Pos2| {
                layout.pivot + egui::emath::Rot2::from_angle(layout.angle) * (p - layout.pivot)
            };
            let screen = Rect::from_two_pos(rot(dest.min), rot(dest.max));
            assert!(screen.contains_rect(canvas));
            assert!(area.valid());
            assert!(area.0[4].max(area.0[5]) > 3000);
        }
    }

    #[test]
    fn detail_bounds_and_rotated_alignment() {
        let canvas = Rect::from_min_size(Pos2::ZERO, egui::vec2(1300., 780.));
        for rot in 0..4 {
            let layout = PlaneLayout::from_dest(
                egui::vec2(2400., 2400.),
                rot,
                Rect::from_min_size(egui::pos2(-2000., -1200.), Vec2::splat(12000.)),
            );
            let area = request(&layout, canvas, 2.).unwrap();
            let dst = placement(area, layout.unrotated_dest);
            let rotate = |p: Pos2| {
                layout.pivot + egui::emath::Rot2::from_angle(layout.angle) * (p - layout.pivot)
            };
            let screen = Rect::from_two_pos(rotate(dst.min), rotate(dst.max));
            assert!((screen.min - canvas.expand(24.).min).length() < 0.04);
            assert!((screen.max - canvas.expand(24.).max).length() < 0.04);
        }
        assert!(!Region([2, 3, 1, 2, 1024, 1024]).valid());
        assert!(!Region([0, 0, 1_000_000, 1_000_000, 3840, 3840]).valid());
    }
}
