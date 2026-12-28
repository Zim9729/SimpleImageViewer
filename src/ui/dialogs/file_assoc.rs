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

//! Windows file association picker. Registration and the shell's actual
//! default application are separate, so query the latter on a worker.

use super::MovableModal;
use super::modal_state::{ModalAction, ModalResult};
use crate::formats::{FormatGroup, ImageFormat};
use crate::theme::ThemePalette;
use crate::ui::utils::{styled_button, themed_checkbox};
use crate::windows_utils::{DefaultImageApp, default_image_apps};
use eframe::egui::{self, Color32, Context, RichText};
use rust_i18n::t;
use std::thread::JoinHandle;

pub struct State {
    formats: Vec<ImageFormat>,
    selections: Vec<bool>,
    apps: Vec<DefaultImageApp>,
    probe: Option<JoinHandle<Vec<DefaultImageApp>>>,
    only_missing: bool,
    open_failed: bool,
}

impl State {
    pub fn new(formats: Vec<ImageFormat>) -> Self {
        let mut state = Self {
            selections: vec![true; formats.len()],
            formats,
            apps: Vec::new(),
            probe: None,
            only_missing: false,
            open_failed: false,
        };
        state.refresh();
        state
    }

    fn refresh(&mut self) {
        if self.probe.is_some() {
            return;
        }
        let extensions = self.formats.iter().map(|f| f.extension.clone()).collect();
        self.probe = std::thread::Builder::new()
            .name("image-defaults".into())
            .spawn(move || default_image_apps(extensions))
            .ok();
    }

    fn poll(&mut self, ctx: &Context) {
        if let Some(worker) = &self.probe {
            if worker.is_finished() {
                if let Some(Ok(apps)) = self.probe.take().map(JoinHandle::join) {
                    self.apps = apps;
                }
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(80));
            }
        }
    }

    fn visible(&self, index: usize) -> bool {
        !self.only_missing || self.apps.get(index).is_some_and(|app| !app.current)
    }

    fn select_visible(&mut self, checked: bool) {
        for i in 0..self.formats.len() {
            if self.visible(i) {
                self.selections[i] = checked;
            }
        }
    }

    pub fn selected_extensions(&self) -> Vec<String> {
        self.formats
            .iter()
            .enumerate()
            .filter(|(i, _)| self.visible(*i) && self.selections[*i])
            .map(|(_, fmt)| fmt.extension.clone())
            .collect()
    }
}

pub fn show(state: &mut State, ctx: &Context, palette: &ThemePalette) -> ModalResult {
    state.poll(ctx);
    let mut result = ModalResult::Pending;
    let area = ctx.content_rect().size();
    let width = (area.x - 40.0).clamp(260.0, 510.0);
    let height = (area.y - 82.0).clamp(140.0, 530.0);
    let checking = state.probe.is_some();
    let count = state.apps.iter().filter(|a| a.current).count();

    MovableModal::new("file_assoc_dialog", t!("win.assoc_dialog_title"))
        .resizable(false)
        .default_size([width, height])
        .min_size([width, 100.0])
        .show(ctx, palette, |ui| {
            ui.set_width(width);
            egui::ScrollArea::vertical()
                .max_height((height - 52.0).max(84.0))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if checking {
                            ui.spinner();
                            ui.label(t!("win.assoc_checking"));
                        } else if state.apps.len() == state.formats.len() {
                            ui.label(
                                RichText::new(
                                    t!(
                                        "win.assoc_status",
                                        count = count.to_string(),
                                        total = state.formats.len().to_string()
                                    )
                                    .to_string(),
                                )
                                .strong(),
                            );
                        } else {
                            ui.colored_label(palette.error, t!("win.assoc_failed"));
                        }
                        if !checking && ui.link(t!("win.assoc_refresh")).clicked() {
                            state.refresh();
                        }
                        if ui.link(t!("win.assoc_settings")).clicked() {
                            state.open_failed = crate::context_menu::spawn::shell_execute(
                                "ms-settings:defaultapps?registeredAppUser=Simple%20Image%20Viewer",
                                None,
                            )
                            .or_else(|_| {
                                crate::context_menu::spawn::shell_execute(
                                    "ms-settings:defaultapps",
                                    None,
                                )
                            })
                            .is_err();
                        }
                    });
                    if state.open_failed {
                        ui.colored_label(palette.error, t!("win.assoc_open_failed"));
                    }
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(t!("win.assoc_dialog_msg").to_string())
                            .color(palette.text_muted),
                    );
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        if styled_button(ui, t!("btn.select_all"), palette).clicked() {
                            state.select_visible(true);
                        }
                        if styled_button(ui, t!("btn.deselect_all"), palette).clicked() {
                            state.select_visible(false);
                        }
                        ui.add_enabled_ui(!state.apps.is_empty(), |ui| {
                            ui.checkbox(&mut state.only_missing, t!("win.assoc_missing"));
                        });
                    });
                    if state.only_missing && count == state.formats.len() {
                        ui.add_space(12.0);
                        ui.label(t!("win.assoc_all"));
                    }
                    for (group, key) in [
                        (FormatGroup::Standard, "win.group_standard"),
                        (FormatGroup::Pro, "win.group_pro"),
                        (FormatGroup::WicSystem, "win.group_wic_system"),
                        (FormatGroup::WicRaw, "win.group_wic_raw"),
                        (FormatGroup::Others, "win.group_others"),
                    ] {
                        render_format_group(ui, state, group, &t!(key), palette);
                    }
                });
            ui.add_space(4.0);
            ui.separator();
            let selected_count = (0..state.formats.len())
                .filter(|&i| state.visible(i) && state.selections[i])
                .count();
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        selected_count > 0 && !checking,
                        egui::Button::new(
                            RichText::new(
                                t!("win.apply_formats", count = selected_count.to_string())
                                    .to_string(),
                            )
                            .color(Color32::WHITE),
                        )
                        .fill(palette.button_primary)
                        .corner_radius(egui::CornerRadius::same(4)),
                    )
                    .clicked()
                {
                    result = ModalResult::Confirmed(ModalAction::ApplyFileAssoc(
                        state.selected_extensions(),
                    ));
                }
                if styled_button(ui, t!("win.btn_cancel"), palette).clicked() {
                    result = ModalResult::Dismissed;
                }
            });
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                result = ModalResult::Dismissed;
            }
        });
    result
}

fn format_tooltip(format: &ImageFormat) -> String {
    match format.extension.as_str() {
        "wmf" | "emf" => t!("win.format_wmf"),
        "pct" | "pict" => t!("win.format_pct"),
        "pfm" => t!("win.format_pfm"),
        "pgx" => t!("win.format_pgx"),
        "mng" => t!("win.format_mng"),
        "jng" => t!("win.format_jng"),
        "ras" => t!("win.format_ras"),
        "iff" | "lbm" => t!("win.format_iff"),
        "koa" => t!("win.format_koa"),
        "cut" => t!("win.format_cut"),
        "pcd" => t!("win.format_pcd"),
        "g3" => t!("win.format_g3"),
        "tbi" => t!("win.format_tbi"),
        "wap" => t!("win.format_wap"),
        "cine" => t!("win.format_cine"),
        _ if format.group == FormatGroup::WicRaw => t!("win.format_raw"),
        _ => return format.description.clone(),
    }
    .to_string()
}

fn render_format_group(
    ui: &mut egui::Ui,
    state: &mut State,
    group: FormatGroup,
    title: &str,
    palette: &ThemePalette,
) {
    let mut first = true;
    for (i, format) in state.formats.iter().enumerate() {
        if format.group != group || !state.visible(i) {
            continue;
        }
        if first {
            ui.add_space(10.0);
            ui.label(RichText::new(title).strong().color(palette.accent2));
            ui.separator();
            first = false;
        }
        ui.push_id(&format.extension, |ui| {
            ui.horizontal(|ui| {
                themed_checkbox(ui, &mut state.selections[i], palette);
                let label = egui::Label::new(format!(".{}", format.extension))
                    .truncate()
                    .sense(egui::Sense::click());
                if ui
                    .allocate_ui_with_layout(
                        egui::vec2(106.0, 22.0),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| ui.add(label),
                    )
                    .inner
                    .on_hover_ui(|ui| {
                        ui.label(format_tooltip(format));
                    })
                    .clicked()
                {
                    state.selections[i] = !state.selections[i];
                }
                if let Some(app) = state.apps.get(i) {
                    let name = if app.name.is_empty() {
                        t!("win.assoc_unknown").to_string()
                    } else {
                        app.name.clone()
                    };
                    let color = if app.current {
                        palette.text_muted
                    } else {
                        palette.text_normal
                    };
                    ui.add(egui::Label::new(RichText::new(&name).color(color)).truncate())
                        .on_hover_text(name);
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filter_and_bulk_selection_do_not_register_hidden_extensions() {
        let formats = crate::formats::FormatRegistry::new()
            .formats
            .into_iter()
            .take(3)
            .collect();
        let mut state = State {
            formats,
            selections: vec![true; 3],
            apps: [true, false, true]
                .into_iter()
                .map(|current| DefaultImageApp {
                    current,
                    name: String::new(),
                })
                .collect(),
            probe: None,
            only_missing: true,
            open_failed: false,
        };
        assert_eq!(state.selected_extensions(), ["apng"]);
        state.select_visible(false);
        assert!(state.selected_extensions().is_empty());
        state.only_missing = false;
        assert_eq!(state.selected_extensions(), ["png", "jpg"]);
        state.select_visible(true);
        assert_eq!(state.selected_extensions().len(), 3);
    }
}
