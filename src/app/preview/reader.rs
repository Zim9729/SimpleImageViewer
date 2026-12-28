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

//! The cache belongs to one open PDF and follows the active texture identity.
use super::*;
use egui::{TextureHandle, Vec2};
use std::time::Instant;
mod layout;
#[cfg(windows)]
mod precision;
use layout::Layout;

#[derive(Clone)]
struct Page {
    image: DecodedImage,
    texture: TextureHandle,
    view: View,
}
#[derive(Default)]
pub(super) struct Reader {
    source: Option<TextureId>,
    path: PathBuf,
    cache: Vec<Page>,
    overview: Vec<(u32, TextureHandle)>,
    extra: Vec<u32>,
    prefetch: Option<Job>,
    failed: Vec<u32>,
    #[cfg(windows)]
    session: crate::preview::PdfSession,
    idle: Option<Instant>,
    pub(super) single: bool,
    layout: Layout,
    #[cfg(windows)]
    pub(super) precision: precision::State,
}
impl Reader {
    fn visible_texture(&self, page: u32) -> Option<&TextureHandle> {
        self.cache
            .iter()
            .find(|p| p.view.page == page)
            .map(|p| &p.texture)
            .or_else(|| {
                self.overview
                    .iter()
                    .find(|(n, _)| *n == page)
                    .map(|(_, t)| t)
            })
    }
    fn get(&self, view: View) -> Option<&Page> {
        self.cache.iter().find(|p| p.view == view)
    }
    fn keep(&mut self, page: Page, focus: u32) {
        self.overview.retain(|(n, _)| *n != page.view.page);
        self.cache
            .retain(|p| p.view.page != page.view.page && (!p.view.detail || p.view.page == focus));
        self.cache.push(page);
        self.cache.sort_by_key(|p| p.view.page.abs_diff(focus));
        // Keep full resolution for page operations. Allow one HD page and four normal pages.
        self.cache.truncate(5);
    }
    pub(super) fn jump(&mut self, page: u32) {
        self.layout.jump(page)
    }
}
impl ImageViewerApp {
    pub(crate) fn continuous_pdf(&self) -> bool {
        !self.document_preview.reader.single
            && self.current_pdf()
            && self.preview_info().is_some_and(|p| p.pages > 1)
    }
    pub(super) fn sync_reader(&mut self) {
        let id = self.preview_texture();
        let idx = self.current_index;
        let active = self.cached_document()
            && self
                .preview_info()
                .is_some_and(|p| !p.embedded && (p.pages > 1 || !self.current_pdf()))
            && !self.refresh_scan_in_progress;
        let r = &mut self.document_preview.reader;
        if active
            && r.source.is_some()
            && r.source == id
            && Some(&r.path) == self.image_files.get(idx)
        {
            return;
        }
        if r.source.is_some() {
            #[cfg(windows)]
            {
                let session = std::mem::take(&mut r.session);
                self.background_threads
                    .spawn("pdf-close", move || drop(session));
            }
            *r = Reader {
                single: r.single,
                ..Default::default()
            };
        }
        if !active {
            return;
        }
        if let (Some(image), Some(texture)) =
            (self.texture_cache.preview(idx), self.texture_cache.get(idx))
        {
            let view = image.preview.unwrap().view;
            r.source = id;
            r.path = self.image_files[idx].clone();
            r.jump(view.page);
            r.keep(
                Page {
                    image: image.clone(),
                    texture: texture.clone(),
                    view,
                },
                view.page,
            );
        }
    }
    pub(super) fn install_page(
        &mut self,
        image: DecodedImage,
        handle: Option<TextureHandle>,
        ctx: &Context,
    ) {
        let idx = self.current_index;
        self.pixel_hover_cache = None;
        self.pixel_region_first_point = None;
        crate::tile_cache::PIXEL_CACHE.write().remove_image(idx);
        let changed =
            self.preview_info().map(|p| p.view.page) != image.preview.map(|p| p.view.page);
        if let Some(texture) = handle {
            let view = image.preview.unwrap().view;
            let r = &mut self.document_preview.reader;
            #[cfg(windows)]
            {
                r.precision = Default::default();
            }
            r.source = Some(texture.id());
            r.failed.clear();
            r.keep(
                Page {
                    texture: texture.clone(),
                    image: image.clone(),
                    view,
                },
                view.page,
            );
            self.texture_cache.replace_page(idx, texture, &image);
            self.set_current_image_resolution(Some((image.width, image.height)));
            self.pixel_data_source = Some(PixelDataSource::Static {
                width: image.width,
                height: image.height,
                pixels: image.arc_pixels(),
            });
        } else {
            self.install_static_sdr_image(idx, &image, ctx);
        }
        if changed {
            self.pan_offset = Vec2::ZERO;
            self.set_zoom_factor(1.);
        }
        ctx.request_repaint();
    }
    fn page_job(
        &mut self,
        ctx: &Context,
        source: TextureId,
        path: PathBuf,
        view: View,
        overview: bool,
    ) -> Job {
        let cancel = DecodeCancelFlag::new();
        let (tx, rx) = crossbeam_channel::bounded(1);
        let job = Job {
            action: None,
            overview,
            source,
            path: path.clone(),
            view,
            cancel: cancel.clone(),
            rx,
        };
        let wake = ctx.clone();
        let cached = self.cached_document() && self.preview_info().is_some_and(|i| i.pages > 1);
        #[cfg(windows)]
        let session = self.document_preview.reader.session.clone();
        let count = self.preview_info().map(|p| p.pages);
        self.background_threads.spawn("siv-page", move || {
            let standard =
                || crate::preview::load(&path, view, overview.then_some(768), &cancel).map(|r| r.0);
            #[cfg(windows)]
            let result = if cached {
                session.load(&path, view, overview, &cancel)
            } else {
                standard()
            };
            #[cfg(not(windows))]
            let result = standard();
            let result = result.and_then(|image| {
                if cancel.is_cancelled() || (!overview && image.preview.map(|p| p.pages) != count) {
                    return Err(t!("edit.worker_failed").to_string());
                }
                let texture = cached.then(|| {
                    let color = egui::ColorImage::from_rgba_unmultiplied(
                        [image.width as usize, image.height as usize],
                        image.rgba(),
                    );
                    wake.load_texture(
                        format!("document-{}", view.page),
                        color,
                        egui::TextureOptions::LINEAR,
                    )
                });
                Ok((image, texture))
            });
            let _ = tx.send(result);
            wake.request_repaint();
        });
        job
    }
    pub(super) fn poll_reader(&mut self, ctx: &Context) {
        self.sync_reader();
        let r = &mut self.document_preview.reader;
        if r.source.is_none() {
            return;
        }
        if let Some(job) = r.prefetch.take() {
            match job.rx.try_recv() {
                Ok(Ok((_, Some(texture)))) if job.overview => {
                    r.overview.retain(|(n, _)| r.extra.contains(n));
                    r.overview.push((job.view.page, texture));
                }
                Ok(Ok((image, Some(texture)))) => {
                    let focus = self
                        .texture_cache
                        .preview(self.current_index)
                        .unwrap()
                        .preview
                        .unwrap()
                        .view
                        .page;
                    r.keep(
                        Page {
                            image,
                            texture,
                            view: job.view,
                        },
                        focus,
                    );
                }
                Err(TryRecvError::Empty) => {
                    r.prefetch = Some(job);
                    ctx.request_repaint_after(Duration::from_millis(80));
                }
                _ => r.failed.push(job.view.page),
            }
        }
        #[cfg(windows)]
        let refining = r.precision.busy();
        #[cfg(not(windows))]
        let refining = false;
        if self.document_preview.pending.is_some() || r.prefetch.is_some() || refining {
            r.idle = Some(Instant::now());
        } else if let Some(time) = r.idle {
            // Keep the parsed vector drawing warm while inspecting adjacent details.
            let seconds = if r
                .path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
            {
                3
            } else {
                // Converted vector drawings pay a full conversion on every
                // session restart, so keep them warm much longer than a plain
                // PDF; the helper's memory caps still bound what it can hold.
                60
            };
            if let Some(remaining) = Duration::from_secs(seconds).checked_sub(time.elapsed()) {
                ctx.request_repaint_after(remaining);
            } else {
                r.idle = None;
                #[cfg(windows)]
                {
                    let session = std::mem::take(&mut r.session);
                    self.background_threads
                        .spawn("pdf-close", move || drop(session));
                }
            }
        }
    }
    pub(super) fn warm_pages(&mut self, ctx: &Context, info: Info) {
        if !self.cached_document()
            || info.pages <= 1
            || self.refresh_scan_in_progress
            || self.preview_pending()
            || self.image_editor_open()
            || self.show_settings
            || self.active_modal.is_some()
        {
            return;
        }
        self.sync_reader();
        let r = &mut self.document_preview.reader;
        let Some(source) = r.source else { return };
        #[cfg(windows)]
        if r.precision.busy() {
            return;
        }
        if r.prefetch.is_some() {
            return;
        }
        let path = r.path.clone();
        let focus = info.view.page;
        let extra = &r.extra;
        for delta in [1, -1, 2, -2] {
            let Some(page) = focus.checked_add_signed(delta).filter(|p| *p < info.pages) else {
                continue;
            };
            let view = View {
                page,
                detail: false,
                ..info.view
            };
            if r.failed.contains(&page) || r.cache.iter().any(|p| p.view.page == page) {
                continue;
            }
            let job = self.page_job(ctx, source, path, view, false);
            self.document_preview.reader.idle = Some(Instant::now());
            self.document_preview.reader.prefetch = Some(job);
            ctx.request_repaint_after(Duration::from_millis(60));
            return;
        }
        if let Some(page) = extra.iter().copied().find(|&page| {
            page < info.pages && !r.failed.contains(&page) && r.visible_texture(page).is_none()
        }) {
            let view = View {
                page,
                detail: false,
                ..info.view
            };
            let job = self.page_job(ctx, source, path, view, true);
            self.document_preview.reader.idle = Some(Instant::now());
            self.document_preview.reader.prefetch = Some(job);
            ctx.request_repaint_after(Duration::from_millis(60));
        }
    }
    pub(super) fn select_page(
        &mut self,
        ctx: &Context,
        source: TextureId,
        path: PathBuf,
        view: View,
    ) {
        self.sync_reader();
        let r = &mut self.document_preview.reader;
        #[cfg(windows)]
        {
            r.precision = Default::default();
        }
        if let Some(hit) = r.get(view).cloned() {
            self.install_page(hit.image, Some(hit.texture), ctx);
            return;
        }
        if let Some(mut job) = r.prefetch.take()
            && !job.overview
            && job.view == view
        {
            job.source = source;
            self.document_preview.pending = Some(job);
        } else {
            self.document_preview.pending = Some(self.page_job(ctx, source, path, view, false));
        }
        self.document_preview.reader.idle = Some(Instant::now());
        ctx.request_repaint();
    }
}

#[cfg(all(test, windows))]
#[test]
fn pdf_prefetch_swaps_complete_textures_and_drops_cache_on_reload() {
    let dir = crate::classification::tests::Scratch::new();
    let path = dir.0.join("test.pdf");
    std::fs::write(&path, include_bytes!("../../preview/fixtures/pages.pdf")).unwrap();
    let mut app = crate::app::image_management::tests::make_test_app();
    let ctx = Context::default();
    app.image_files = vec![path.clone()];
    let first = crate::preview::load(&path, View::default(), None, &DecodeCancelFlag::new())
        .unwrap()
        .0;
    app.install_static_sdr_image(0, &first, &ctx);
    let first_id = app.preview_texture().unwrap();
    let info = app.preview_info().unwrap();
    app.warm_pages(&ctx, info);
    let start = Instant::now();
    while app.document_preview.reader.prefetch.is_some() {
        app.poll_preview(&ctx);
        assert!(start.elapsed() < Duration::from_secs(36));
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(Some(first_id), app.preview_texture());
    let next = View {
        page: 1,
        ..info.view
    };
    let ready = app.document_preview.reader.get(next).unwrap().texture.id();
    app.request_preview(&ctx, next);
    assert!(!app.preview_pending());
    assert_eq!(app.preview_texture(), Some(ready));
    assert_ne!(
        app.editor_source()
            .unwrap()
            .snapshot()
            .unwrap()
            .as_raw()
            .as_slice(),
        first.rgba()
    );
    app.request_preview(&ctx, info.view);
    assert_eq!(app.preview_texture(), Some(first_id));
    assert!(!app.preview_pending());
    app.install_static_sdr_image(0, &first, &ctx);
    app.poll_preview(&ctx);
    assert!(app.document_preview.reader.get(next).is_none());
    let reduced = crate::preview::PdfSession::default()
        .load(&path, next, true, &DecodeCancelFlag::new())
        .unwrap();
    assert!(reduced.preview.is_none());
    assert_eq!(reduced.width.max(reduced.height), 768);
}
