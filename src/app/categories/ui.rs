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
use crate::ui::utils::{middle_truncate, styled_button};
use egui::{Color32, RichText, Ui};

impl ImageViewerApp {
    pub(in crate::app) fn draw_categories_and_canvas(
        &mut self,
        ui: &mut Ui,
        frame: &mut eframe::Frame,
    ) {
        self.categories.bounds = None;
        if self.categories.visible && !self.show_settings && self.active_modal.is_none() {
            let mut canvas = ui.available_rect_before_wrap();
            let mut bounds = canvas;
            if canvas.width() >= 680. && canvas.width() > canvas.height() * 0.85 {
                let width = (ui.text_style_height(&egui::TextStyle::Body) * 17.)
                    .clamp(308., 398.)
                    .min(canvas.width() * 0.48);
                bounds.min.x = (canvas.max.x - width).round();
                canvas.max.x = bounds.min.x;
            } else {
                bounds.min.y = (canvas.max.y - (canvas.height() * 0.50).min(380.)).round();
                canvas.max.y = bounds.min.y;
            }
            // Keep the image, its input surface and the panel disjoint even if
            // an unusually long folder name expands a child's minimum size.
            self.categories.bounds = Some(bounds);
            let mut panel = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("categories")
                    .max_rect(bounds),
            );
            panel.shrink_clip_rect(bounds);
            panel
                .painter()
                .rect_filled(bounds, 0., self.cached_palette.panel_bg);
            egui::Frame::NONE.inner_margin(12.).show(&mut panel, |ui| {
                self.refresh_category_index();
                let ctx = ui.ctx().clone();
                let busy = self.categories.busy();
                ui.horizontal(|ui| {
                    ui.strong(t!("sort.title"));
                    if busy {
                        ui.spinner();
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled(!busy, egui::Button::new(t!("btn.close")))
                            .clicked()
                        {
                            self.toggle_categories(&ctx);
                        }
                    });
                });
                // Reserve a single status line. A completed copy must not
                // move the category buttons under a stationary pointer.
                let (status, color) = if let Some((message, error)) = &self.categories.message {
                    (
                        message.clone(),
                        if *error {
                            self.cached_palette.error
                        } else {
                            self.cached_palette.text_normal
                        },
                    )
                } else {
                    (
                        self.current_file_name.clone(),
                        self.cached_palette.text_muted,
                    )
                };
                let summary = status
                    .split_once('\n')
                    .map(|(head, detail)| {
                        let leaf = Path::new(detail)
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy();
                        format!("{head}   {leaf}")
                    })
                    .unwrap_or_else(|| status.clone());
                ui.add(egui::Label::new(RichText::new(summary).small().color(color)).truncate())
                    .on_hover_text(status);
                ui.add_space(4.);
                if !self.categories.loaded {
                    return;
                }
                if busy || self.scanning || self.refresh_scan_in_progress {
                    ui.disable();
                }
                egui::ScrollArea::vertical()
                    .id_salt(("classification", self.categories.draft.is_some()))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if self.categories.draft.is_some() {
                            self.category_editor(ui, frame);
                        } else {
                            self.category_list(ui, frame);
                        }
                    });
            });
            let mut view = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("classify_canvas")
                    .max_rect(canvas),
            );
            view.shrink_clip_rect(canvas);
            self.draw_image_canvas_ui(&mut view, frame);
            return;
        }
        self.draw_image_canvas_ui(ui, frame);
    }

    fn category_list(&mut self, ui: &mut Ui, frame: &eframe::Frame) {
        let ctx = ui.ctx().clone();
        let album = self.category_album();
        let state = Arc::clone(&self.categories.catalog);
        let options = &state.options;
        let palette = self.cached_palette;
        let current = self.image_files.get(self.current_index).cloned();
        let entry = current.as_ref().and_then(|p| state.images.get(p));
        let done = self.categories.index.done;
        let total = self.categories.index.total;
        ui.horizontal_wrapped(|ui| {
            ui.label(t!("sort.progress", done = done, total = total));
            if ui.small_button(t!("sort.resume")).clicked() {
                self.categories.reset_filter();
                let next = state
                    .resume
                    .get(&album)
                    .and_then(|p| self.find_index_for_path(p))
                    .filter(|i| self.categories.index.pending.binary_search(i).is_ok())
                    .or_else(|| self.categories.index.pending.first().copied());
                if let Some(i) = next {
                    self.navigate_to(i, &ctx);
                } else {
                    self.categories.info(t!("sort.complete").to_string());
                }
            }
        });
        ui.add(
            egui::ProgressBar::new(done as f32 / total.max(1) as f32)
                .desired_height(5.)
                .fill(palette.button_primary),
        );
        ui.add_space(5.);
        ui.horizontal_wrapped(|ui| {
            for mode in [Mode::Copy, Mode::Move, Mode::Tag] {
                let selected = options.mode == mode;
                let mut button =
                    egui::Button::selectable(selected, mode.name()).frame_when_inactive(true);
                if selected {
                    button = button.stroke((1.5, palette.button_primary));
                }
                if ui.add(button).clicked() && !selected {
                    let mut new = options.clone();
                    new.mode = mode;
                    self.configure_categories(new, &ctx);
                }
            }
        });
        if options.mode != Mode::Tag {
            let root = options.base(&album).display().to_string();
            ui.horizontal(|ui| {
                if ui.small_button(t!("sort.root")).clicked() {
                    self.categories.draft = Some(Draft {
                        label: None,
                        path: options.root.to_string_lossy().into_owned(),
                        key: String::new(),
                    });
                    self.categories.message = None;
                }
                ui.add(
                    egui::Label::new(
                        RichText::new(middle_truncate(&root, 25))
                            .small()
                            .color(palette.text_muted),
                    )
                    .truncate(),
                )
                .on_hover_text(&root);
            });
        }
        if options.mode == Mode::Move {
            ui.colored_label(palette.error, t!("sort.move_help"));
        } else {
            let mut advance = options.advance;
            if ui
                .checkbox(&mut advance, t!("sort.advance"))
                .on_hover_text(t!("sort.multi"))
                .changed()
            {
                let mut new = options.clone();
                new.advance = advance;
                self.configure_categories(new, &ctx);
            }
            if !advance {
                ui.small(t!("sort.multi"));
            }
        }
        ui.separator();
        egui::ScrollArea::horizontal()
            .id_salt("category-tags")
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.strong(t!("sort.current"));
                    if let Some(entry) = entry {
                        for mark in &entry.labels {
                            if let Some(label) = options.label(mark.id)
                                && ui
                                    .small_button(format!("{}  ×", label.name))
                                    .on_hover_text(t!("sort.detach"))
                                    .clicked()
                            {
                                self.apply_category(label.id, true, &ctx);
                            }
                        }
                    } else {
                        ui.weak(t!("sort.pending"));
                    }
                });
            });
        ui.add_space(5.);
        for label in &options.labels {
            ui.push_id(label.id, |ui| {
                let marked = entry.is_some_and(|e| e.labels.iter().any(|m| m.id == label.id));
                let color = Color32::from_rgb(label.color[0], label.color[1], label.color[2]);
                let count = self
                    .categories
                    .index
                    .counts
                    .get(&label.id)
                    .copied()
                    .unwrap_or_default();
                let conflict = !label.key.is_empty() && self.category_key(label).is_none();
                let key = if conflict {
                    "!".into()
                } else if label.key.is_empty() {
                    "·".into()
                } else {
                    label.key.clone()
                };
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.;
                    let height = ui.spacing().interact_size.y.max(31.);
                    let available = ui.available_width();
                    let edit_width = height.max(38.);
                    let w = (available - edit_width - 8.).max(72.);
                    let (rect, resp) =
                        ui.allocate_exact_size(egui::vec2(w, height + 4.), egui::Sense::click());
                    let active = resp.hovered() || resp.has_focus();
                    let shape = if marked {
                        egui::Stroke::new(1.4, color)
                    } else {
                        egui::Stroke::NONE
                    };
                    ui.painter().rect(
                        rect,
                        6.,
                        if active {
                            palette.widget_hover
                        } else {
                            palette.widget_bg
                        },
                        shape,
                        egui::StrokeKind::Inside,
                    );
                    let pos = rect.left_center();
                    ui.painter()
                        .circle_filled(pos + egui::vec2(12., 0.), 4., color);
                    let font = egui::TextStyle::Body.resolve(ui.style());
                    let small = egui::TextStyle::Small.resolve(ui.style());
                    let key_text = ui.painter().layout_no_wrap(
                        key,
                        small.clone(),
                        if conflict {
                            palette.error
                        } else {
                            palette.text_normal
                        },
                    );
                    let key_w = (key_text.size().x + 10.).max(22.).min(w * 0.4);
                    let key_rect = egui::Rect::from_center_size(
                        pos + egui::vec2(23. + key_w * 0.5, 0.),
                        egui::vec2(key_w, key_text.size().y + 6.),
                    );
                    ui.painter().rect_filled(key_rect, 4., palette.extreme_bg);
                    ui.painter()
                        .with_clip_rect(ui.clip_rect().intersect(key_rect))
                        .galley(
                            key_rect.center() - key_text.size() * 0.5,
                            key_text,
                            palette.text_normal,
                        );
                    let label_rect = egui::Rect::from_min_max(
                        egui::pos2(key_rect.right() + 8., rect.top()),
                        egui::pos2(
                            (rect.right() - 42.).max(key_rect.right() + 8.),
                            rect.bottom(),
                        ),
                    );
                    ui.painter()
                        .with_clip_rect(ui.clip_rect().intersect(label_rect))
                        .text(
                            label_rect.left_center(),
                            egui::Align2::LEFT_CENTER,
                            &label.name,
                            font,
                            palette.text_normal,
                        );
                    ui.painter().text(
                        rect.right_center() - egui::vec2(9., 0.),
                        egui::Align2::RIGHT_CENTER,
                        count.to_string(),
                        small,
                        palette.text_muted,
                    );
                    let tip = if conflict {
                        t!("sort.conflict", key = &label.key).to_string()
                    } else if options.mode == Mode::Tag {
                        label.name.clone()
                    } else {
                        options.target(&album, label).display().to_string()
                    };
                    resp.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &label.name)
                    });
                    if resp.on_hover_text(tip).clicked() && current.is_some() {
                        self.apply_category(label.id, false, &ctx);
                    }
                    if ui
                        .add_sized([edit_width, height], egui::Button::new("…"))
                        .on_hover_text(t!("sort.edit"))
                        .clicked()
                    {
                        self.edit_category(label.clone());
                    }
                });
            });
        }
        ui.add_space(5.);
        ui.horizontal_wrapped(|ui| {
            if ui.button(t!("sort.add")).clicked() {
                let key = (1..=9)
                    .map(|k| k.to_string())
                    .find(|s| {
                        !options.labels.iter().any(|l| &l.key == s)
                            && !self
                                .hotkeys_runtime
                                .map
                                .contains_key(&KeyChord::parse(s).unwrap())
                    })
                    .unwrap_or_default();
                self.edit_category(Label {
                    id: rand::random(),
                    name: String::new(),
                    color: [71, 154, 218],
                    key,
                    folder: PathBuf::new(),
                });
            }
            if ui.button(t!("sort.export")).clicked() {
                let dialog = super::super::rfd_parent::async_folder_dialog_for_main_window(frame)
                    .add_filter("CSV", &["csv"])
                    .set_directory(&album)
                    .set_file_name("classification.csv");
                let catalog = Arc::clone(&state);
                let folder = album.clone();
                self.category_job(&ctx, move || {
                    let Some(file) = pollster::block_on(dialog.save_file()) else {
                        return Ok(Done::Exported(None));
                    };
                    let mut path = file.path().to_owned();
                    if path.extension().is_none() {
                        path.set_extension("csv");
                    }
                    if !path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("csv"))
                    {
                        return Err(t!("edit.extension", ext = "csv").to_string());
                    }
                    let n = catalog.export(&path, &folder)?;
                    Ok(Done::Exported(Some((n, path))))
                });
            }
        });
        ui.add_space(3.);
        self.undo_controls(ui, &album);
        ui.separator();
        self.category_browser(ui, &state);
    }

    fn undo_controls(&mut self, ui: &mut Ui, album: &Path) {
        let ctx = ui.ctx().clone();
        let count = self
            .categories
            .history
            .iter()
            .rev()
            .take_while(|c| c.album == album)
            .count();
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(count > 0, egui::Button::new(t!("sort.undo")))
                .clicked()
            {
                self.undo_categories(1, &ctx);
            }
            if ui
                .add_enabled(count > 1, egui::Button::new(t!("sort.batch")))
                .clicked()
            {
                self.categories.confirm_undo = true;
                self.categories.undo_count = 2;
            }
        });
        if self.categories.confirm_undo && count > 1 {
            ui.label(t!("sort.batch_hint"));
            ui.horizontal_wrapped(|ui| {
                ui.add(egui::DragValue::new(&mut self.categories.undo_count).range(2..=count));
                if ui.button(t!("btn.ok")).clicked() {
                    self.undo_categories(self.categories.undo_count, &ctx);
                }
                if ui.button(t!("btn.cancel")).clicked() {
                    self.categories.confirm_undo = false;
                }
            });
        } else {
            self.categories.confirm_undo = false;
        }
    }

    fn category_browser(&mut self, ui: &mut Ui, state: &Catalog) {
        let ctx = ui.ctx().clone();
        let mut filter = self.categories.filter;
        let text = match filter {
            Filter::All => t!("sort.all").to_string(),
            Filter::Pending => t!("sort.pending").to_string(),
            Filter::Label(id) => state
                .options
                .label(id)
                .map(|l| l.name.clone())
                .unwrap_or_default(),
        };
        ui.horizontal_wrapped(|ui| {
            ui.strong(t!("sort.filter"));
            egui::ComboBox::from_id_salt("category-filter")
                .selected_text(middle_truncate(&text, 17))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut filter, Filter::All, t!("sort.all"));
                    ui.selectable_value(&mut filter, Filter::Pending, t!("sort.pending"));
                    for l in &state.options.labels {
                        ui.selectable_value(&mut filter, Filter::Label(l.id), &l.name);
                    }
                });
        });
        if filter != self.categories.filter {
            self.categories.filter = filter;
            self.categories.index.cache_key = None;
            self.refresh_category_index();
            if filter != Filter::All
                && self
                    .categories
                    .index
                    .matches
                    .binary_search(&self.current_index)
                    .is_err()
            {
                self.navigate_filtered(0, &ctx);
            }
            self.categories.message = None;
        }
        if filter == Filter::All {
            return;
        }
        let index = &self.categories.index;
        let n = index.matches.len();
        if n + index.other.len() == 0 {
            ui.weak(t!("sort.empty"));
            return;
        }
        let mut jump = None;
        let mut path = None;
        let row = ui.spacing().interact_size.y;
        egui::ScrollArea::vertical()
            .id_salt("filter-list")
            .max_height(168.)
            .show_rows(ui, row, n + index.other.len(), |ui, range| {
                for i in range {
                    let (file, selected) = if i < n {
                        let idx = index.matches[i];
                        let Some(file) = self.image_files.get(idx) else {
                            continue;
                        };
                        (file, idx == self.current_index)
                    } else {
                        (&index.other[i - n], false)
                    };
                    let name = file.file_name().unwrap_or_default().to_string_lossy();
                    let text = if i < n {
                        name.into_owned()
                    } else {
                        format!("↗  {name}")
                    };
                    if ui
                        .add(egui::Button::selectable(selected, text).truncate())
                        .on_hover_text(file.display().to_string())
                        .clicked()
                    {
                        if i < n {
                            jump = Some(index.matches[i]);
                        } else {
                            path = Some(file.clone());
                        }
                    }
                }
            });
        if let Some(i) = jump {
            self.navigate_to(i, &ctx);
        }
        if let Some(path) = path
            && let Some(parent) = path.parent()
        {
            self.categories.reset_filter();
            self.initial_image = Some(path.clone());
            self.load_directory_for_transient_gallery(parent.to_owned());
        }
    }

    fn edit_category(&mut self, label: Label) {
        self.categories.message = None;
        self.categories.draft = Some(Draft {
            key: label.key.clone(),
            path: label.folder.to_string_lossy().into_owned(),
            label: Some(label),
        });
    }

    fn category_editor(&mut self, ui: &mut Ui, frame: &eframe::Frame) {
        let ctx = ui.ctx().clone();
        let state = Arc::clone(&self.categories.catalog);
        let mut options = state.options.clone();
        let album = self.category_album();
        let Some(draft) = self.categories.draft.as_mut() else {
            return;
        };
        let mut remove = false;
        let mut submit = false;
        let mut cancel = false;
        let folder = if let Some(label) = draft.label.as_mut() {
            let exists = options.label(label.id).is_some();
            ui.strong(if exists {
                t!("sort.edit")
            } else {
                t!("sort.add")
            });
            ui.label(t!("sort.name"));
            ui.add(
                egui::TextEdit::singleline(&mut label.name)
                    .desired_width(f32::INFINITY)
                    .char_limit(60),
            );
            ui.horizontal_wrapped(|ui| {
                ui.label(t!("sort.color"));
                ui.color_edit_button_srgb(&mut label.color);
                ui.label(t!("sort.key"));
                ui.add(
                    egui::TextEdit::singleline(&mut draft.key)
                        .desired_width(92.)
                        .char_limit(30),
                );
            });
            ui.small(t!("sort.key_help"));
            ui.add_space(8.);
            ui.label(t!("sort.target"));
            ui.small(t!("sort.target_help"));
            Folder::Label
        } else {
            ui.strong(t!("sort.root"));
            ui.label(t!("sort.root_help"));
            Folder::Root
        };
        ui.add(egui::TextEdit::singleline(&mut draft.path).desired_width(f32::INFINITY));
        let browse = ui.button(t!("file_copy_cut.browse")).clicked();
        ui.horizontal_wrapped(|ui| {
            submit = styled_button(ui, t!("btn.ok"), &self.cached_palette).clicked();
            cancel = ui.button(t!("btn.cancel")).clicked();
        });
        if let Some(l) = draft.label.as_ref()
            && options.label(l.id).is_some()
        {
            let used = state
                .images
                .values()
                .any(|e| e.labels.iter().any(|m| m.id == l.id))
                || self
                    .categories
                    .history
                    .iter()
                    .any(|change| change.uses(l.id));
            let removable = !used && options.labels.len() > 1;
            remove = ui
                .add_enabled(removable, egui::Button::new(t!("sort.delete")))
                .on_disabled_hover_text(t!("sort.in_use"))
                .clicked();
        }
        let path = PathBuf::from(draft.path.trim());
        if browse {
            let start = if path.is_absolute() { path } else { album };
            let dialog = super::super::rfd_parent::async_folder_dialog_for_main_window(frame)
                .set_directory(start);
            self.category_job(&ctx, move || {
                Ok(Done::Picked(
                    folder,
                    pollster::block_on(dialog.pick_folder()).map(|f| f.path().to_owned()),
                ))
            });
        } else if cancel {
            self.categories.draft = None;
            self.categories.message = None;
        } else if submit || remove {
            if let Some(mut label) = draft.label.clone() {
                if remove {
                    options.labels.retain(|l| l.id != label.id);
                } else {
                    label.name = label.name.trim().to_owned();
                    label.folder = path;
                    let raw = draft.key.trim();
                    label.key = if raw.is_empty() {
                        String::new()
                    } else {
                        let Some(chord) = KeyChord::parse(raw).filter(|chord| {
                            matches!(chord.key, HotkeyLogicalKey::Egui(_))
                                && chord.display_string().eq_ignore_ascii_case(raw)
                        }) else {
                            self.categories.error(t!("sort.invalid_key").to_string());
                            return;
                        };
                        if self.hotkeys_runtime.map.contains_key(&chord) {
                            self.categories.error(
                                t!("sort.conflict", key = chord.display_string()).to_string(),
                            );
                            return;
                        }
                        chord.display_string()
                    };
                    if let Some(existing) = options.labels.iter_mut().find(|l| l.id == label.id) {
                        *existing = label;
                    } else {
                        options.labels.push(label);
                    }
                }
            } else {
                options.root = path;
            }
            self.configure_categories(options, &ctx);
        }
    }
}
