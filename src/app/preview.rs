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

mod reader;
use super::ImageViewerApp;
use crate::hotkeys::model::{HotkeyActionId, KeyChord};
use crate::loader::{DecodeCancelFlag, DecodedImage};
use crate::pixel_inspector::PixelDataSource;
use crate::preview::{Info, View};
use crossbeam_channel::{Receiver, TryRecvError};
use eframe::egui::{self, Context, Key, TextureId, Ui};
use rust_i18n::t;
use std::{path::PathBuf, time::Duration};

#[derive(Default)]
pub(super) struct State {
    reader: reader::Reader,
    pending: Option<Job>,
    error: Option<(TextureId, String)>,
    bounds: Option<egui::Rect>,
}

pub(super) enum AfterPreview {
    Edit,
    Copy,
    Print(crate::print::PrintMode),
}

struct Job {
    overview: bool,
    action: Option<AfterPreview>,
    source: TextureId,
    path: PathBuf,
    view: View,
    cancel: DecodeCancelFlag,
    rx: Receiver<Result<(DecodedImage, Option<egui::TextureHandle>), String>>,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl State {
    pub(super) fn pointer_inside(&self, ctx: &Context) -> bool {
        self.bounds.is_some_and(|bounds| {
            ctx.input(|i| i.pointer.latest_pos().is_some_and(|p| bounds.contains(p)))
        })
    }
}

impl ImageViewerApp {
    // Bind the action to this exact pending frame. Superseding or failing a job drops it.
    pub(super) fn after_preview(&mut self, action: AfterPreview) -> bool {
        let id = self.preview_texture();
        if let Some(job) = &mut self.document_preview.pending
            && id == Some(job.source)
            && self.image_files.get(self.current_index) == Some(&job.path)
        {
            job.action = Some(action);
            return true;
        }
        false
    }
    pub(super) fn preview_pending(&self) -> bool {
        self.document_preview
            .pending
            .as_ref()
            .is_some_and(|j| Some(j.source) == self.preview_texture())
    }
    fn preview_texture(&self) -> Option<TextureId> {
        self.texture_cache.preview(self.current_index)?;
        Some(self.texture_cache.get(self.current_index)?.id())
    }

    fn preview_info(&self) -> Option<Info> {
        self.texture_cache.preview(self.current_index)?.preview
    }

    fn requested_view(&self, info: Info) -> View {
        self.document_preview
            .pending
            .as_ref()
            .filter(|j| Some(j.source) == self.preview_texture())
            .map_or(info.view, |j| j.view)
    }

    fn request_preview(&mut self, ctx: &Context, view: View) {
        self.sync_reader();
        if self.continuous_pdf()
            && self
                .preview_info()
                .is_some_and(|i| self.requested_view(i).page != view.page && view.page < i.pages)
        {
            self.document_preview.reader.jump(view.page);
        }
        self.request_frame(ctx, view)
    }
    fn request_frame(&mut self, ctx: &Context, view: View) {
        let Some(info) = self.preview_info() else {
            return;
        };
        let Some(source) = self.preview_texture() else {
            return;
        };
        let Some(path) = self.image_files.get(self.current_index).cloned() else {
            return;
        };
        if view.page >= info.pages
            || !crate::preview::is_preview(&path)
            || self.active_modal.is_some()
            || self.show_settings
        {
            return;
        }
        self.document_preview.pending = None;
        self.document_preview.error = None;
        if info.view == view {
            return;
        }
        self.select_page(ctx, source, path, view);
    }

    pub(super) fn poll_preview(&mut self, ctx: &Context) {
        self.document_preview.bounds = None;
        self.poll_reader(ctx);
        let source = self.preview_texture();
        if self
            .document_preview
            .error
            .as_ref()
            .is_some_and(|(id, _)| Some(*id) != source)
        {
            self.document_preview.error = None
        }
        if let Some(job) = self.document_preview.pending.take()
            && source == Some(job.source)
            && self.image_files.get(self.current_index) == Some(&job.path)
            && !self.image_editor_open()
            && !self.refresh_scan_in_progress
        {
            match job.rx.try_recv() {
                Ok(Ok((image, texture))) => {
                    self.install_page(image, texture, ctx);
                    if self.active_modal.is_none()
                        && !self.show_settings
                        && !self.file_change_pending
                    {
                        match job.action {
                            Some(AfterPreview::Edit) => self.open_image_editor(ctx),
                            Some(AfterPreview::Copy) => self.copy_current_image(ctx),
                            Some(AfterPreview::Print(mode)) => self.print_image(ctx, mode),
                            None => {}
                        }
                    }
                }
                Err(TryRecvError::Empty) => {
                    self.document_preview.pending = Some(job);
                    ctx.request_repaint_after(Duration::from_millis(70));
                }
                result => {
                    let msg = match result {
                        Ok(Err(e)) => e,
                        _ => t!("edit.worker_failed").to_string(),
                    };
                    self.document_preview.error = Some((job.source, msg));
                    if let Some(info) = self.preview_info() {
                        self.document_preview.reader.jump(info.view.page);
                    }
                }
            }
        }
        // Cached neighbor uploads do not install a CPU source until navigation.
        if let Some(image) = self.texture_cache.preview(self.current_index) {
            let pixels = image.arc_pixels();
            if !matches!(&self.pixel_data_source,Some(PixelDataSource::Static{pixels:old,..}) if std::sync::Arc::ptr_eq(old,&pixels))
            {
                self.pixel_data_source = Some(PixelDataSource::Static {
                    width: image.width,
                    height: image.height,
                    pixels,
                });
            }
        }
    }

    /// Only Windows vector previews can redraw a small viewport at native resolution.
    pub(crate) fn vector_cad(&self) -> bool {
        cfg!(windows)
            && self.cached_document()
            && !self.current_pdf()
            && self.preview_info().is_some_and(|info| !info.embedded)
    }

    fn cached_document(&self) -> bool {
        self.image_files
            .get(self.current_index)
            .and_then(|p| p.extension()?.to_str())
            .is_some_and(crate::preview::vector_document)
            && !self.preview_info().is_some_and(|info| info.embedded)
    }
    fn current_pdf(&self) -> bool {
        self.image_files
            .get(self.current_index)
            .and_then(|p| p.extension())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
    }

    fn bound_page_key(&self, key: Key, action: HotkeyActionId) -> bool {
        self.hotkeys_runtime
            .map
            .get(&KeyChord::from_input_event(key, egui::Modifiers::NONE))
            == Some(&action)
    }

    pub(super) fn handle_preview_keys(&mut self, ctx: &Context) -> bool {
        let Some(info) = self.preview_info() else {
            return false;
        };
        if info.pages <= 1 || self.directory_tree_embedded_list_captures_main_navigation() {
            return false;
        }
        // Keep horizontal arrows available for switching files, including at page boundaries.
        let page_keys = self.cached_document();
        for (key, action) in [
            (Key::PageUp, HotkeyActionId::PrevImage),
            (Key::PageDown, HotkeyActionId::NextImage),
            (Key::A, HotkeyActionId::PrevImage),
            (Key::D, HotkeyActionId::NextImage),
            (Key::ArrowUp, HotkeyActionId::PrevImage),
            (Key::ArrowDown, HotkeyActionId::NextImage),
        ] {
            if !page_keys && !matches!(key, Key::PageUp | Key::PageDown) {
                continue;
            }
            if !self.bound_page_key(key, action) {
                continue;
            }
            if ctx.input_mut(|i| i.modifiers.is_none() && i.consume_key(egui::Modifiers::NONE, key))
            {
                let mut view = self.requested_view(info);
                view.page = if action == HotkeyActionId::NextImage {
                    (view.page + 1).min(info.pages - 1)
                } else {
                    view.page.saturating_sub(1)
                };
                if view != self.requested_view(info) {
                    self.request_preview(ctx, view)
                }
                return true;
            }
        }
        false
    }

    pub(super) fn draw_preview_bar(&mut self, ui: &mut Ui) {
        let Some(info) = self.preview_info() else {
            return;
        };
        let ext = self
            .image_files
            .get(self.current_index)
            .and_then(|p| p.extension()?.to_str())
            .unwrap_or("")
            .to_ascii_uppercase();
        self.warm_pages(ui.ctx(), info);
        let pending = self.document_preview.pending.is_some();
        let old = self.requested_view(info);
        let mut view = old;
        let narrow = ui.available_width() < 620.;
        let enabled =
            self.active_modal.is_none() && !self.show_settings && !self.refresh_scan_in_progress;
        let area = egui::Frame::NONE
            .fill(self.cached_palette.panel_bg)
            .inner_margin(egui::Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add_enabled_ui(enabled, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = if narrow { 4. } else { 8. };
                        ui.spacing_mut().interact_size.y = 26.;
                        if !narrow || info.triangles == 0 {
                            ui.strong(&ext).on_hover_text(t!("preview.raster"));
                            ui.separator();
                        }
                        if info.triangles > 0 {
                            camera_controls(ui, &mut view, narrow);
                            if !narrow && ui.available_width() > 240. {
                                ui.weak(t!("preview.faces", count = info.triangles));
                            }
                        } else {
                            if info.embedded {
                                ui.label(t!("preview.embedded"));
                            }
                            if !info.embedded || info.pages > 1 {
                                page_controls(ui, &mut view, info.pages, narrow);
                                if info.pages > 1
                                    && matches!(ext.as_str(), "DWG" | "DXF")
                                    && !narrow
                                    && ui.available_width() > 470.
                                {
                                    ui.weak(t!("preview.cad_pages"));
                                }
                                if info.pages > 1 && self.current_pdf() {
                                    self.reader_buttons(ui, &mut view, narrow);
                                }
                                if info.pages > 1
                                    && ui.available_width() > 320.
                                    && !narrow
                                    && self.cached_document()
                                    && self.bound_page_key(Key::A, HotkeyActionId::PrevImage)
                                    && self.bound_page_key(Key::D, HotkeyActionId::NextImage)
                                {
                                    ui.weak(t!("preview.pdf_keys"));
                                }
                            }
                        }
                        if !info.embedded {
                            if !narrow {
                                ui.separator();
                            }
                            ui.toggle_value(&mut view.detail, t!("preview.hd"))
                                .on_hover_text(t!("preview.detail"));
                        }
                        if pending {
                            ui.spinner().on_hover_text(t!("preview.loading"));
                            if !narrow && ui.available_width() > 180. {
                                ui.label(t!("preview.loading"));
                            }
                        } else if !narrow && ui.available_width() > 260. {
                            if let Some((w, h)) = self.current_image_res {
                                ui.weak(format!("{w} × {h}"))
                                    .on_hover_text(t!("preview.raster"));
                                #[cfg(windows)]
                                if self.vector_cad() && ui.available_width() > 150. {
                                    let layout = self.compute_plane_layout(
                                        egui::vec2(w as f32, h as f32),
                                        self.canvas_rect_for_layout(ui.ctx()),
                                    );
                                    let pct =
                                        layout.effective_scale * ui.ctx().pixels_per_point() * 100.;
                                    ui.label(format!("{pct:.0}%"))
                                        .on_hover_text(t!("preview.cad_zoom"));
                                    if self.document_preview.reader.precision.refining() {
                                        ui.spinner().on_hover_text(t!("preview.cad_zoom"));
                                    }
                                }
                            }
                        }
                    });
                    if let Some((_, error)) = self.document_preview.error.clone() {
                        ui.horizontal_wrapped(|ui| {
                            ui.colored_label(ui.visuals().error_fg_color, error);
                            if ui.small_button(t!("btn.close")).clicked() {
                                self.document_preview.error = None;
                            }
                        });
                    }
                });
            });
        self.document_preview.bounds = Some(area.response.rect);
        if view != old {
            self.request_preview(ui.ctx(), view)
        }
    }
}

fn page_controls(ui: &mut Ui, view: &mut View, pages: u32, narrow: bool) {
    if pages == 1 {
        ui.label(t!("preview.single"));
        return;
    }
    if ui
        .add_enabled(
            view.page > 0,
            egui::Button::new(if narrow {
                "<".to_owned()
            } else {
                t!("preview.previous").to_string()
            }),
        )
        .on_hover_text(t!("preview.previous"))
        .clicked()
    {
        view.page -= 1
    }
    let mut number = view.page + 1;
    let page = ui
        .add(
            egui::DragValue::new(&mut number)
                .speed(0.10)
                .range(1..=pages)
                .update_while_editing(false),
        )
        .on_hover_text(t!("preview.goto"));
    if page.changed() {
        view.page = number - 1
    }
    ui.label(format!("/ {pages}"));
    if ui
        .add_enabled(
            view.page + 1 < pages,
            egui::Button::new(if narrow {
                ">".to_owned()
            } else {
                t!("preview.next").to_string()
            }),
        )
        .on_hover_text(t!("preview.next"))
        .clicked()
    {
        view.page += 1
    }
}

fn camera_controls(ui: &mut Ui, view: &mut View, narrow: bool) {
    let angle = match (view.azimuth, view.elevation) {
        (35, 26) => t!("preview.iso").to_string(),
        (0, 0) => t!("preview.front").to_string(),
        (90, 0) => t!("preview.right").to_string(),
        (0, 90) => t!("preview.top").to_string(),
        (180, 0) => t!("preview.back").to_string(),
        (270, 0) => t!("preview.left").to_string(),
        (0, -90) => t!("preview.bottom").to_string(),
        (a, e) => format!("{a}° / {e}°"),
    };
    egui::ComboBox::from_id_salt("siv-camera")
        .width(if narrow { 72. } else { 116. })
        .selected_text(angle)
        .show_ui(ui, |ui| {
            for (label, a, e) in [
                (t!("preview.iso"), 35, 26),
                (t!("preview.front"), 0, 0),
                (t!("preview.top"), 0, 90),
                (t!("preview.right"), 90, 0),
                (t!("preview.left"), 270, 0),
                (t!("preview.back"), 180, 0),
                (t!("preview.bottom"), 0, -90),
            ] {
                if ui
                    .selectable_label((a, e) == (view.azimuth, view.elevation), label)
                    .clicked()
                {
                    view.azimuth = a;
                    view.elevation = e;
                }
            }
        });
    for (key, da, de, hint) in [
        ("←", -15, 0, t!("preview.turn_left")),
        ("→", 15, 0, t!("preview.turn_right")),
        ("↑", 0, 15, t!("preview.tilt_up")),
        ("↓", 0, -15, t!("preview.tilt_down")),
    ] {
        if ui
            .add(egui::Button::new(key).min_size(egui::vec2(26., 26.)))
            .on_hover_text(hint)
            .clicked()
        {
            view.azimuth = (view.azimuth + da).rem_euclid(360);
            view.elevation = (view.elevation + de).clamp(-90, 90);
        }
    }
    ui.toggle_value(&mut view.edges, t!("preview.mesh"));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::image_management::tests::make_test_app;

    fn mock_frame(page: u32) -> DecodedImage {
        let mut image = DecodedImage::new(3, 2, vec![(page + 1) as u8; 24]);
        image.preview = Some(Info {
            view: View {
                page,
                ..Default::default()
            },
            pages: 2,
            triangles: 0,
            embedded: false,
        });
        image
    }

    fn queued_page(app: &mut ImageViewerApp) -> DecodeCancelFlag {
        let (sender, rx) = crossbeam_channel::bounded(1);
        sender.send(Ok((mock_frame(1), None))).unwrap();
        let cancel = DecodeCancelFlag::new();
        app.document_preview.pending = Some(Job {
            overview: false,
            action: None,
            source: app.preview_texture().unwrap(),
            path: app.image_files[0].clone(),
            view: View {
                page: 1,
                ..Default::default()
            },
            cancel: cancel.clone(),
            rx,
        });
        cancel
    }

    fn press(app: &mut ImageViewerApp, ctx: &Context, key: Key, mods: egui::Modifiers) -> bool {
        let mut handled = false;
        let events = std::iter::once(egui::Event::ModifiersChanged(mods))
            .chain([true, false].into_iter().map(|pressed| egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed,
                repeat: false,
                modifiers: mods,
            }))
            .collect();
        let _ = ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |_| {
                handled |= app.handle_preview_keys(ctx);
            },
        );
        handled
    }

    #[test]
    #[cfg(windows)]
    fn ai_and_vector_dwf_allow_regions_while_embedded_previews_do_not() {
        for ext in ["Ai", "DWf", "dwg", "dxf"] {
            let mut app = make_test_app();
            let ctx = Context::default();
            app.image_files = vec![format!("drawing.{ext}").into()];
            let mut frame = mock_frame(0);
            app.install_static_sdr_image(0, &frame, &ctx);
            assert!(app.vector_cad());
            assert!(app.cached_document());
            frame.preview.as_mut().unwrap().embedded = true;
            app.install_static_sdr_image(0, &frame, &ctx);
            assert!(!app.cached_document());
            assert!(!app.vector_cad());
        }
    }

    #[test]
    fn pdf_page_keys_respect_boundaries_modifiers_and_custom_shortcuts() {
        let mut app = make_test_app();
        let ctx = Context::default();
        app.image_files = vec!["test.PDF".into(), "other.jpg".into()];
        let mut single = mock_frame(0);
        single.preview.as_mut().unwrap().pages = 1;
        app.install_static_sdr_image(0, &single, &ctx);
        assert!(!press(&mut app, &ctx, Key::D, egui::Modifiers::NONE));
        app.install_static_sdr_image(0, &mock_frame(0), &ctx);
        for key in [Key::ArrowLeft, Key::ArrowRight] {
            assert!(!press(&mut app, &ctx, key, egui::Modifiers::NONE));
        }
        assert!(!press(&mut app, &ctx, Key::ArrowUp, egui::Modifiers::CTRL));
        assert!(press(&mut app, &ctx, Key::A, egui::Modifiers::NONE));
        assert!(!app.preview_pending());
        queued_page(&mut app);
        assert!(press(&mut app, &ctx, Key::ArrowUp, egui::Modifiers::NONE));
        assert!(!app.preview_pending());
        app.install_static_sdr_image(0, &mock_frame(1), &ctx);
        assert!(press(&mut app, &ctx, Key::D, egui::Modifiers::NONE));
        assert!(!app.preview_pending());
        app.hotkeys_runtime.map.insert(
            KeyChord::from_input_event(Key::D, egui::Modifiers::NONE),
            HotkeyActionId::ZoomIn,
        );
        assert!(!press(&mut app, &ctx, Key::D, egui::Modifiers::NONE));
        app.image_files[0] = "other.ofd".into();
        assert!(!press(&mut app, &ctx, Key::A, egui::Modifiers::NONE));
    }

    #[cfg(windows)]
    #[test]
    fn pdf_keys_install_the_other_page_without_switching_files() {
        let dir = crate::classification::tests::Scratch::new();
        let path = dir.0.join("Book.PDF");
        std::fs::write(&path, include_bytes!("../preview/fixtures/pages.pdf")).unwrap();
        let ctx = Context::default();
        let mut app = make_test_app();
        app.settings.preload = false;
        app.image_files = vec![path.clone(), dir.0.join("other.jpg")];
        let first = crate::preview::load(&path, View::default(), None, &DecodeCancelFlag::new())
            .unwrap()
            .0;
        app.install_static_sdr_image(0, &first, &ctx);
        for (key, page) in [
            (Key::D, 1),
            (Key::A, 0),
            (Key::ArrowDown, 1),
            (Key::ArrowUp, 0),
            (Key::PageDown, 1),
            (Key::PageUp, 0),
        ] {
            assert!(press(&mut app, &ctx, key, egui::Modifiers::NONE));
            let limit = std::time::Instant::now() + Duration::from_secs(36);
            while app.preview_pending() {
                app.poll_preview(&ctx);
                assert!(std::time::Instant::now() < limit);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(app.current_index, 0);
            assert_eq!(app.preview_info().unwrap().view.page, page);
            assert_eq!(
                app.texture_cache.preview(0).unwrap().rgba() == first.rgba(),
                page == 0
            );
        }
    }

    #[test]
    fn edit_waits_for_the_requested_page_and_drops_on_navigation() {
        let ctx = Context::default();
        let mut app = make_test_app();
        app.image_files = vec!["p.pdf".into()];
        app.install_static_sdr_image(0, &mock_frame(0), &ctx);
        queued_page(&mut app);
        app.open_image_editor(&ctx);
        assert!(!app.image_editor_open());
        assert!(app.editor_source().is_none());
        app.image_files[0] = "other.pdf".into();
        app.poll_preview(&ctx);
        assert!(!app.image_editor_open());
        queued_page(&mut app);
        app.open_image_editor(&ctx);
        app.poll_preview(&ctx);
        assert!(app.image_editor_open());
        assert_eq!(app.preview_info().unwrap().view.page, 1);
        assert_eq!(
            app.editor_source().unwrap().snapshot().unwrap().as_raw(),
            &vec![2u8; 24]
        );
    }

    #[test]
    fn stale_page_must_not_replace_a_reloaded_file_at_the_same_index() {
        let ctx = Context::default();
        let mut app = make_test_app();
        app.image_files = vec!["drawing.ofd".into()];
        app.install_static_sdr_image(0, &mock_frame(0), &ctx);
        let cancel = queued_page(&mut app);
        app.install_static_sdr_image(0, &mock_frame(0), &ctx);
        app.poll_preview(&ctx);
        assert!(cancel.is_cancelled());
        assert_eq!(app.preview_info().unwrap().view.page, 0);
        let cancel = queued_page(&mut app);
        app.image_files[0] = "different.ofd".into();
        app.poll_preview(&ctx);
        assert!(cancel.is_cancelled());
        assert_eq!(app.preview_info().unwrap().view.page, 0);
    }

    #[test]
    fn cached_page_restores_edit_pixels_without_changing_the_source_index() {
        let ctx = Context::default();
        let mut app = make_test_app();
        app.image_files = vec!["pages.ofd".into()];
        app.install_static_sdr_image(0, &mock_frame(0), &ctx);
        queued_page(&mut app);
        app.poll_preview(&ctx);
        assert_eq!(app.current_index, 0);
        assert_eq!(app.preview_info().unwrap().view.page, 1);
        app.pixel_data_source = None;
        app.poll_preview(&ctx);
        assert_eq!(
            app.editor_source().unwrap().snapshot().unwrap().as_raw(),
            mock_frame(1).rgba()
        );
        app.texture_cache.remove(0);
        assert!(app.preview_info().is_none());
    }
}
