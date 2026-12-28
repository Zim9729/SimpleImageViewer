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

//! Classification is opt-in. Keep the viewer list intact while filtering and
//! pin the source path before starting any background file operation.
mod ui;
use super::ImageViewerApp;
use crate::classification::{Catalog, Label, Mode, Options, Undo};
use crate::hotkeys::model::{HotkeyActionId, HotkeyLogicalKey, KeyChord};
use crossbeam_channel::{Receiver, TryRecvError};
use eframe::egui::{self, Context, Key};
use rust_i18n::t;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Filter {
    #[default]
    All,
    Pending,
    Label(u64),
}

#[derive(Default)]
struct Index {
    cache_key: Option<IndexKey>,
    total: usize,
    done: usize,
    counts: HashMap<u64, usize>,
    matches: Vec<usize>,
    other: Vec<PathBuf>,
    pending: Vec<usize>,
}

type IndexKey = (u64, u64, usize, PathBuf);
impl Index {
    // Updating an existing row leaves list positions unchanged. Only membership
    // in pending/the current filter and the affected label counts can change.
    fn update(
        &mut self,
        i: usize,
        old: Option<&crate::classification::Entry>,
        new: Option<&crate::classification::Entry>,
        filter: Filter,
    ) {
        fn set(v: &mut Vec<usize>, i: usize, want: bool) {
            match (v.binary_search(&i), want) {
                (Ok(p), false) => {
                    v.remove(p);
                }
                (Err(p), true) => v.insert(p, i),
                _ => {}
            }
        }
        if let Some(item) = old {
            self.done -= 1;
            for m in &item.labels {
                if let Some(n) = self.counts.get_mut(&m.id) {
                    *n = n.saturating_sub(1);
                }
            }
        }
        if let Some(item) = new {
            self.done += 1;
            for m in &item.labels {
                *self.counts.entry(m.id).or_default() += 1;
            }
        }
        set(&mut self.pending, i, new.is_none());
        set(
            &mut self.matches,
            i,
            match filter {
                Filter::All => true,
                Filter::Pending => new.is_none(),
                Filter::Label(id) => new.is_some_and(|e| e.labels.iter().any(|m| m.id == id)),
            },
        );
    }
    fn build(catalog: &Catalog, album: &Path, files: &[PathBuf], filter: Filter) -> Self {
        let mut index = Self::default();
        let mut outputs = HashSet::new();
        for entry in catalog.images.values().filter(|e| e.album == album) {
            for mark in &entry.labels {
                if mark.mode == Mode::Copy
                    && let Some(path) = &mark.output
                {
                    outputs.insert(path);
                }
            }
        }
        let mut unseen: HashSet<&PathBuf> = catalog
            .images
            .iter()
            .filter_map(|(p, e)| (e.album == album).then_some(p))
            .collect();
        for (i, path) in files.iter().enumerate() {
            let item = catalog.images.get(path);
            unseen.remove(path);
            // A recursive scan may include the copies just made in Classified/.
            // Never treat those files as new work in the source gallery.
            if outputs.contains(path) && item.is_none() {
                continue;
            }
            index.total += 1;
            if let Some(entry) = item {
                index.done += 1;
                for mark in &entry.labels {
                    *index.counts.entry(mark.id).or_default() += 1;
                }
            } else {
                index.pending.push(i);
            }
            let matches = match filter {
                Filter::All => true,
                Filter::Pending => item.is_none(),
                Filter::Label(id) => {
                    item.is_some_and(|entry| entry.labels.iter().any(|m| m.id == id))
                }
            };
            if matches {
                index.matches.push(i);
            }
        }
        // Moved originals are still part of this album's progress and CSV.
        for path in unseen {
            let entry = &catalog.images[path];
            if !entry.labels.iter().any(|m| m.mode == Mode::Move) {
                continue;
            }
            index.total += 1;
            index.done += 1;
            for mark in &entry.labels {
                *index.counts.entry(mark.id).or_default() += 1;
            }
            if let Filter::Label(id) = filter
                && entry.labels.iter().any(|m| m.id == id)
            {
                index.other.push(path.clone());
            }
        }
        index.other.sort();
        index
    }
}

#[derive(Clone, Copy)]
enum Folder {
    Root,
    Label,
}
struct Draft {
    label: Option<Label>,
    path: String,
    key: String,
}

enum Done {
    Loaded(Catalog),
    Indexed(Index, Filter, Arc<Catalog>),
    Configured(Catalog),
    Applied {
        catalog: Catalog,
        change: Undo,
        next: Option<PathBuf>,
        message: String,
    },
    Undone {
        catalog: Catalog,
        count: usize,
        error: Option<String>,
    },
    Picked(Folder, Option<PathBuf>),
    Exported(Option<(usize, PathBuf)>),
}

#[derive(Default)]
pub(super) struct Panel {
    pub(super) visible: bool,
    loaded: bool,
    catalog: Arc<Catalog>,
    store: PathBuf,
    history: Vec<Undo>,
    filter: Filter,
    index: Index,
    verified_scan: Option<u64>,
    deferred_step: Option<i8>,
    job: Option<Receiver<Result<Done, String>>>,
    draft: Option<Draft>,
    undo_count: usize,
    confirm_undo: bool,
    message: Option<(String, bool)>,
    bounds: Option<egui::Rect>,
}

impl Panel {
    pub(crate) fn busy(&self) -> bool {
        self.job.is_some()
    }
    pub(crate) fn pointer_inside(&self, ctx: &Context) -> bool {
        self.visible
            && self.bounds.is_some_and(|rect| {
                ctx.input(|i| i.pointer.latest_pos().is_some_and(|p| rect.contains(p)))
            })
    }
    fn error(&mut self, msg: impl Into<String>) {
        self.message = Some((msg.into(), true));
    }
    fn info(&mut self, msg: String) {
        self.message = Some((msg, false));
    }
    fn reset_filter(&mut self) {
        self.deferred_step = None;
        self.filter = Filter::All;
        self.index.cache_key = None;
    }
}

fn adjacent(indices: &[usize], current: usize, step: i8) -> Option<usize> {
    if indices.is_empty() {
        return None;
    }
    let pos = match step {
        0 => 0,
        2 => indices.len() - 1,
        -1 => (indices.partition_point(|i| *i < current) + indices.len() - 1) % indices.len(),
        _ => indices.partition_point(|i| *i <= current) % indices.len(),
    };
    Some(indices[pos])
}

impl ImageViewerApp {
    fn category_album(&self) -> PathBuf {
        self.current_browse_directory()
            .or_else(|| {
                self.image_files
                    .get(self.current_index)?
                    .parent()
                    .map(Path::to_path_buf)
            })
            .unwrap_or_default()
    }

    fn category_job(
        &mut self,
        ctx: &Context,
        task: impl FnOnce() -> Result<Done, String> + Send + 'static,
    ) {
        if self.categories.busy() {
            return;
        }
        let (tx, rx) = crossbeam_channel::bounded(1);
        self.categories.job = Some(rx);
        self.categories.message = None;
        let repaint = ctx.clone();
        self.background_threads.spawn("siv-classify", move || {
            let _ = tx.send(task());
            repaint.request_repaint();
        });
        ctx.request_repaint();
    }

    pub(crate) fn toggle_categories(&mut self, ctx: &Context) {
        if self.categories.busy() {
            return;
        }
        self.categories.visible = !self.categories.visible;
        self.categories.reset_filter();
        self.categories.draft = None;
        self.categories.confirm_undo = false;
        self.last_switch_time = Instant::now();
        if self.categories.visible {
            self.deactivate_directory_tree_list_keyboard(ctx);
            self.categories.verified_scan = None;
            if !self.categories.loaded {
                if self.categories.store.as_os_str().is_empty() {
                    self.categories.store =
                        crate::hotkeys::io::hotkeys_path().with_file_name("siv_categories.json");
                }
                let store = self.categories.store.clone();
                self.category_job(ctx, move || Catalog::read(&store).map(Done::Loaded));
            }
        }
        ctx.request_repaint();
    }

    fn category_index_key(&self) -> IndexKey {
        let generation = self.directory_tree.list.lock().image_list_generation;
        (
            self.scan_generation,
            generation,
            self.image_files.len(),
            self.category_album(),
        )
    }
    fn refresh_category_index(&mut self) {
        let key = self.category_index_key();
        if self.categories.index.cache_key.as_ref() == Some(&key) {
            return;
        }
        self.categories.index = Index::default();
        if !self.categories.loaded
            || self.categories.busy()
            || self.scanning
            || self.refresh_scan_in_progress
        {
            return;
        }
        let verify = self.categories.verified_scan != Some(key.0)
            && !self.categories.catalog.images.is_empty();
        if verify
            || self
                .image_files
                .len()
                .max(self.categories.catalog.images.len())
                >= 2048
        {
            let files = self.image_files.clone();
            let filter = self.categories.filter;
            let mut catalog = self.categories.catalog.clone();
            let (tx, rx) = crossbeam_channel::bounded(1);
            self.categories.job = Some(rx);
            self.background_threads.spawn("siv-index", move || {
                if verify {
                    Arc::make_mut(&mut catalog).verify_records();
                }
                let mut index = Index::build(&catalog, &key.3, &files, filter);
                index.cache_key = Some(key);
                let _ = tx.send(Ok(Done::Indexed(index, filter, catalog)));
            });
            return;
        }
        let mut index = Index::build(
            &self.categories.catalog,
            &key.3,
            &self.image_files,
            self.categories.filter,
        );
        index.cache_key = Some(key);
        self.categories.index = index;
    }

    pub(crate) fn navigate_filtered(&mut self, step: i8, ctx: &Context) -> bool {
        if !self.categories.visible || self.categories.filter == Filter::All {
            return false;
        }
        self.refresh_category_index();
        if self.categories.index.cache_key.is_none() {
            self.categories.deferred_step = Some(step);
            return true;
        }
        if let Some(index) = adjacent(&self.categories.index.matches, self.current_index, step) {
            self.navigate_to(index, ctx);
        }
        true
    }

    fn category_key(&self, label: &Label) -> Option<KeyChord> {
        let key = KeyChord::parse(&label.key)?;
        (!self.hotkeys_runtime.map.contains_key(&key)).then_some(key)
    }

    pub(crate) fn handle_category_keys(&mut self, ctx: &Context) -> bool {
        if !self.categories.visible || self.context_menu_pos.is_some() {
            return false;
        }
        if self.categories.draft.is_some() || self.categories.confirm_undo {
            if ctx.input(|i| i.key_pressed(Key::Escape)) && !self.categories.busy() {
                self.categories.draft = None;
                self.categories.confirm_undo = false;
                self.categories.message = None;
            }
            return true;
        }
        let chord = ctx.input(|i| {
            i.events.iter().find_map(|e| {
                if let egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    repeat,
                    ..
                } = e
                {
                    Some((KeyChord::from_input_event(*key, *modifiers), *repeat))
                } else {
                    None
                }
            })
        });
        let Some((key, repeat)) = chord else {
            return false;
        };
        if let Some(action) = self.hotkeys_runtime.map.get(&key) {
            return repeat
                && matches!(
                    action,
                    HotkeyActionId::UndoCategory
                        | HotkeyActionId::Categories
                        | HotkeyActionId::CopyImage
                );
        }
        if self.categories.loaded
            && let Some(label) = self
                .categories
                .catalog
                .options
                .labels
                .iter()
                .find(|l| self.category_key(l) == Some(key))
        {
            if !repeat {
                self.apply_category(label.id, false, ctx);
            }
            return true;
        }
        false
    }

    fn configure_categories(&mut self, options: Options, ctx: &Context) {
        if self.categories.busy() || !self.categories.loaded {
            return;
        }
        if let Err(err) = options.validate() {
            self.categories.error(err);
            return;
        }
        let store = self.categories.store.clone();
        let state = Arc::clone(&self.categories.catalog);
        self.category_job(ctx, move || {
            let mut catalog = (*state).clone();
            catalog.options = options;
            catalog.save(&store)?;
            Ok(Done::Configured(catalog))
        });
    }

    pub(super) fn apply_category(&mut self, id: u64, detach: bool, ctx: &Context) {
        if self.file_change_pending || self.categories.busy()
            || !self.categories.visible
            || !self.categories.loaded
            // During a transition the viewer can still be showing the old
            // frame even though current_index already points to the next one.
            || self.transition_start.is_some()
            || self.pending_transition_target.is_some()
            || self.scanning
            || self.refresh_scan_in_progress
            || self.active_modal.is_some()
            || self.show_settings
        {
            return;
        }
        let Some(source) = self.image_files.get(self.current_index).cloned() else {
            return;
        };
        self.refresh_category_index();
        if self.categories.index.cache_key.is_none() {
            return;
        }
        let album = self.category_album();
        let state = Arc::clone(&self.categories.catalog);
        let Some(label) = state.options.label(id) else {
            return;
        };
        let name = label.name.clone();
        let moving = !detach && state.options.mode == Mode::Move;
        let next = if detach {
            Some(source.clone())
        } else if state.options.advance || moving {
            adjacent(&self.categories.index.pending, self.current_index, 1)
                .filter(|i| *i != self.current_index)
                .map(|i| self.image_files[i].clone())
        } else {
            Some(source.clone())
        };
        let store = self.categories.store.clone();
        self.category_job(ctx, move || {
            let mut catalog = (*state).clone();
            let change = catalog.classify(&store, &album, &source, id, detach, next.clone())?;
            let message = if detach {
                t!("sort.detached", label = name).to_string()
            } else if let Some(dest) = change.destination() {
                format!(
                    "{} · {}\n{}",
                    state.options.mode.name(),
                    name,
                    dest.display()
                )
            } else {
                t!("sort.tagged", label = name).to_string()
            };
            Ok(Done::Applied {
                catalog,
                change,
                next,
                message,
            })
        });
    }

    pub(crate) fn undo_categories(&mut self, count: usize, ctx: &Context) {
        if self.file_change_pending
            || !self.categories.visible
            || self.categories.busy()
            || self.scanning
            || self.refresh_scan_in_progress
        {
            return;
        }
        let album = self.category_album();
        let changes: Vec<_> = self
            .categories
            .history
            .iter()
            .rev()
            .take_while(|c| c.album == album)
            .take(count)
            .cloned()
            .collect();
        if changes.is_empty() {
            self.categories.error(t!("sort.no_undo").to_string());
            return;
        }
        let state = Arc::clone(&self.categories.catalog);
        let store = self.categories.store.clone();
        self.categories.confirm_undo = false;
        self.category_job(ctx, move || {
            let mut catalog = (*state).clone();
            for (count, change) in changes.iter().enumerate() {
                if let Err(e) = catalog.undo(&store, change) {
                    return Ok(Done::Undone {
                        catalog,
                        count,
                        error: Some(e),
                    });
                }
            }
            Ok(Done::Undone {
                catalog,
                count: changes.len(),
                error: None,
            })
        });
    }

    fn jump_category_path(&mut self, path: &Path, ctx: &Context) {
        if self.scanning || self.refresh_scan_in_progress {
            return;
        }
        if let Some(index) = self.find_index_for_path(path) {
            self.navigate_to(index, ctx);
        }
    }

    pub(super) fn poll_classification(&mut self, ctx: &Context) {
        let Some(rx) = &self.categories.job else {
            return;
        };
        let done = match rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(100));
                return;
            }
            Err(TryRecvError::Disconnected) => Err(t!("edit.worker_failed").to_string()),
        };
        self.categories.job = None;
        if matches!(
            done,
            Ok(Done::Loaded(_) | Done::Configured(_) | Done::Undone { .. })
        ) {
            self.categories.index.cache_key = None;
        }
        self.last_switch_time = Instant::now();
        match done {
            Err(msg) => self.categories.error(msg),
            Ok(Done::Indexed(index, filter, catalog)) => {
                if index.cache_key.as_ref() == Some(&self.category_index_key())
                    && filter == self.categories.filter
                {
                    self.categories.index = index;
                    self.categories.catalog = catalog;
                    self.categories.verified_scan = Some(self.scan_generation);
                    if let Some(step) = self.categories.deferred_step.take() {
                        self.navigate_filtered(step, ctx);
                    }
                } else {
                    self.categories.deferred_step = None;
                }
            }
            Ok(Done::Loaded(catalog)) => {
                self.categories.verified_scan = Some(self.scan_generation);
                self.categories.catalog = Arc::new(catalog);
                self.categories.loaded = true;
            }
            Ok(Done::Configured(catalog)) => {
                self.categories.catalog = Arc::new(catalog);
                self.categories.draft = None;
                self.categories.reset_filter();
                self.categories.info(t!("sort.saved").to_string());
            }
            Ok(Done::Applied {
                catalog,
                change,
                next,
                message,
            }) => {
                let current = self.image_files.get(self.current_index) == Some(&change.source);
                if current
                    && !change.moved
                    && self.categories.index.cache_key.as_ref() == Some(&self.category_index_key())
                    && (self.categories.catalog.images.contains_key(&change.source)
                        || self
                            .categories
                            .index
                            .pending
                            .binary_search(&self.current_index)
                            .is_ok())
                {
                    self.categories.index.update(
                        self.current_index,
                        self.categories.catalog.images.get(&change.source),
                        catalog.images.get(&change.source),
                        self.categories.filter,
                    );
                } else {
                    self.categories.index.cache_key = None;
                }
                self.categories.catalog = Arc::new(catalog);
                let same = self.category_album() == change.album
                    && !self.scanning
                    && !self.refresh_scan_in_progress;
                if change.moved && same {
                    if current {
                        self.remove_moved_image(self.current_index);
                        self.refresh_current_file_name();
                    } else if self.find_index_for_path(&change.source).is_some() {
                        self.start_refresh_file_list();
                    }
                }
                if same
                    && current
                    && self.active_modal.is_none()
                    && let Some(path) = next
                {
                    if path != change.source && matches!(self.categories.filter, Filter::Label(_)) {
                        self.navigate_filtered(1, ctx);
                    } else {
                        self.jump_category_path(&path, ctx);
                    }
                }
                self.categories.history.push(change);
                self.categories.info(message);
            }
            Ok(Done::Undone {
                catalog,
                count,
                error,
            }) => {
                self.categories.catalog = Arc::new(catalog);
                let len = self.categories.history.len();
                let reverted = self.categories.history.split_off(len - count);
                self.categories.reset_filter();
                self.categories.undo_count = 1;
                if let Some(first) = reverted.first()
                    && self.category_album() == first.album
                    && !self.scanning
                {
                    if reverted.iter().any(|c| c.moved) {
                        self.initial_image = Some(first.source.clone());
                        self.reload_current_browse_directory(first.album.clone());
                    } else {
                        self.jump_category_path(&first.source, ctx);
                    }
                }
                let msg = t!("sort.undone", count = count).to_string();
                if let Some(err) = error {
                    self.categories.error(format!("{msg} · {err}"));
                } else {
                    self.categories.info(msg);
                }
            }
            Ok(Done::Picked(folder, Some(path))) => {
                if let Some(draft) = &mut self.categories.draft
                    && matches!(
                        (folder, draft.label.is_some()),
                        (Folder::Root, false) | (Folder::Label, true)
                    )
                {
                    draft.path = path.to_string_lossy().into_owned();
                }
            }
            Ok(Done::Exported(Some((count, path)))) => {
                self.categories.info(format!(
                    "{}\n{}",
                    t!("sort.exported", count = count),
                    path.display()
                ));
            }
            Ok(Done::Picked(_, None) | Done::Exported(None)) => {}
        }
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests;
