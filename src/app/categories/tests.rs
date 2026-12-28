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
use crate::app::image_management::tests::make_test_app;
use crate::classification::tests::Scratch;
use crate::ui::dialogs::modal_state::ActiveModal;
use egui::{Event, Modifiers};

fn keyboard(ctx: &Context, app: &mut ImageViewerApp, key: Key, modifiers: Modifiers) {
    let events = [true, false]
        .into_iter()
        .map(|pressed| Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers,
        })
        .collect();
    let _ = ctx.run_ui(
        egui::RawInput {
            events,
            ..Default::default()
        },
        |ui| app.handle_keyboard(ui.ctx()),
    );
}

fn settle(ctx: &Context, app: &mut ImageViewerApp) {
    let limit = Instant::now() + Duration::from_secs(8);
    while app.categories.busy() {
        app.poll_classification(ctx);
        assert!(Instant::now() < limit);
        std::thread::yield_now();
    }
    assert!(
        !app.categories.message.as_ref().is_some_and(|v| v.1),
        "{:?}",
        app.categories.message
    );
}

fn samples(dir: &Scratch) -> ImageViewerApp {
    let mut app = make_test_app();
    app.settings.preload = false;
    app.settings.last_image_dir = Some(dir.0.clone());
    app.categories.store = dir.0.join("labels.json");
    let files: Vec<_> = (1..=3)
        .map(|i| {
            let p = dir.0.join(format!("image {i}.png"));
            image::RgbaImage::from_pixel(12, 6, image::Rgba([20 * i, 90, 170, 255]))
                .save(&p)
                .unwrap();
            p
        })
        .collect();
    app.image_files = files;
    app.file_byte_len_by_index = vec![100; 3];
    app.file_modified_unix_by_index = vec![None; 3];
    app.refresh_current_file_name();
    app
}

#[test]
fn classifying_is_opt_in_and_hotkeys_survive_old_configuration() {
    let dir = Scratch::new();
    let mut app = samples(&dir);
    let ctx = Context::default();
    let mut old = crate::hotkeys::model::default_hotkey_config_file();
    old.bindings.retain(|b| {
        !matches!(
            b.action_id.as_str(),
            "categories" | "undo_category" | "copy_image"
        )
    });
    app.hotkeys_runtime = crate::hotkeys::rebuild_runtime_state(&old);
    for (chord, expected) in [
        ("Ctrl+C", HotkeyActionId::CopyImage),
        ("Ctrl+Shift+C", HotkeyActionId::CopyTo),
        ("Ctrl+Shift+X", HotkeyActionId::CutTo),
        ("Ctrl+Z", HotkeyActionId::UndoCategory),
        ("F2", HotkeyActionId::Categories),
    ] {
        assert_eq!(
            app.hotkeys_runtime
                .map
                .get(&KeyChord::parse(chord).unwrap()),
            Some(&expected)
        );
    }
    keyboard(&ctx, &mut app, Key::Num1, Modifiers::NONE);
    assert!(!app.categories.visible && !app.categories.busy());
    for (key, cut) in [(Key::C, false), (Key::X, true)] {
        keyboard(&ctx, &mut app, key, Modifiers::CTRL | Modifiers::SHIFT);
        assert!(matches!(&app.active_modal,Some(ActiveModal::FileCopyCut(s)) if s.is_cut==cut));
        app.active_modal = None;
    }
    keyboard(&ctx, &mut app, Key::F2, Modifiers::NONE);
    settle(&ctx, &mut app);
    assert!(app.categories.visible);
    let mut label = app.categories.catalog.options.labels[0].clone();
    label.key = "Ctrl+C".into();
    assert!(app.category_key(&label).is_none());
    assert!(!app.categories.store.exists());
}

#[test]
fn hotkeys_copy_then_advance_and_batch_undo_returns_to_first_original() {
    let dir = Scratch::new();
    let mut app = samples(&dir);
    let ctx = Context::default();
    app.toggle_categories(&ctx);
    settle(&ctx, &mut app);
    for (idx, key) in [Key::Num1, Key::Num2].into_iter().enumerate() {
        keyboard(&ctx, &mut app, key, Modifiers::NONE);
        settle(&ctx, &mut app);
        assert_eq!(app.current_index, idx + 1);
        let change = &app.categories.history[idx];
        assert!(change.source.is_file() && change.destination().unwrap().is_file());
    }
    let copies: Vec<_> = app
        .categories
        .history
        .iter()
        .map(|c| c.destination().unwrap().to_owned())
        .collect();
    app.refresh_category_index();
    assert_eq!(
        (app.categories.index.done, app.categories.index.total),
        (2, 3)
    );
    app.undo_categories(2, &ctx);
    settle(&ctx, &mut app);
    assert_eq!(app.current_index, 0);
    assert!(app.categories.catalog.images.is_empty());
    assert!(copies.iter().all(|p| !p.exists()));
    assert!(app.image_files.iter().all(|p| p.exists()));
}

#[test]
fn tag_only_filter_wraps_and_ctrl_z_reverts_only_the_last_tag() {
    let dir = Scratch::new();
    let mut app = samples(&dir);
    let ctx = Context::default();
    app.toggle_categories(&ctx);
    settle(&ctx, &mut app);
    let mut options = app.categories.catalog.options.clone();
    options.mode = Mode::Tag;
    options.advance = false;
    options.labels[0].key = "Alt+Q".into();
    app.configure_categories(options, &ctx);
    settle(&ctx, &mut app);
    for (key, mods) in [(Key::Q, Modifiers::ALT), (Key::Num2, Modifiers::NONE)] {
        keyboard(&ctx, &mut app, key, mods);
        settle(&ctx, &mut app);
    }
    assert_eq!(app.current_index, 0);
    assert_eq!(
        app.categories.catalog.images[&app.image_files[0]]
            .labels
            .len(),
        2
    );
    keyboard(&ctx, &mut app, Key::Z, Modifiers::CTRL);
    settle(&ctx, &mut app);
    assert_eq!(
        app.categories.catalog.images[&app.image_files[0]]
            .labels
            .len(),
        1
    );
    app.categories.filter = Filter::Pending;
    app.categories.index.cache_key = None;
    app.navigate_next(&ctx);
    assert_eq!(app.current_index, 1);
    app.navigate_prev(&ctx);
    assert_eq!(app.current_index, 2);
    app.categories.filter = Filter::Label(1);
    app.categories.index.cache_key = None;
    app.navigate_next(&ctx);
    assert_eq!(app.current_index, 0);
    assert!(!dir.0.join("Classified").exists());
}

#[test]
fn transitions_repeat_and_an_outstanding_copy_cannot_label_another_file() {
    let dir = Scratch::new();
    let mut app = samples(&dir);
    let ctx = Context::default();
    app.toggle_categories(&ctx);
    settle(&ctx, &mut app);
    app.pending_transition_target = Some(0);
    keyboard(&ctx, &mut app, Key::Num1, Modifiers::NONE);
    app.pending_transition_target = None;
    app.transition_start = Some(Instant::now());
    keyboard(&ctx, &mut app, Key::Num2, Modifiers::NONE);
    assert!(!app.categories.busy());
    // egui derives repeat from a held key across input frames.
    let input = egui::RawInput {
        events: vec![Event::Key {
            key: Key::Num3,
            physical_key: Some(Key::Num3),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
        ..Default::default()
    };
    let _ = ctx.run_ui(input.clone(), |ui| app.handle_keyboard(ui.ctx()));
    app.transition_start = None;
    let _ = ctx.run_ui(input, |ui| app.handle_keyboard(ui.ctx()));
    assert!(!app.categories.busy());
    app.apply_category(1, false, &ctx);
    app.apply_category(2, false, &ctx);
    app.navigate_to(2, &ctx);
    settle(&ctx, &mut app);
    assert_eq!(app.current_index, 2);
    assert_eq!(app.categories.history.len(), 1);
    let tags = &app.categories.catalog.images[&app.image_files[0]].labels;
    assert_eq!(tags.len(), 1);
    assert_eq!(tags[0].id, 1);
}

#[test]
fn failed_destination_does_not_advance_or_claim_progress() {
    let dir = Scratch::new();
    let mut app = samples(&dir);
    let ctx = Context::default();
    app.toggle_categories(&ctx);
    settle(&ctx, &mut app);
    std::fs::write(dir.0.join("Classified"), b"occupied").unwrap();
    app.apply_category(2, false, &ctx);
    let deadline = Instant::now() + Duration::from_secs(8);
    while app.categories.busy() {
        app.poll_classification(&ctx);
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert!(app.categories.message.is_some_and(|v| v.1));
    assert_eq!(app.current_index, 0);
    assert!(app.categories.catalog.images.is_empty());
    assert!(app.categories.history.is_empty());
    assert!(app.image_files.iter().all(|p| p.is_file()));
    assert_eq!(
        std::fs::read(dir.0.join("Classified")).unwrap(),
        b"occupied"
    );
}

#[test]
fn moved_original_counts_once_and_generated_copies_do_not_become_pending() {
    let dir = Scratch::new();
    let mut app = samples(&dir);
    let ctx = Context::default();
    app.toggle_categories(&ctx);
    settle(&ctx, &mut app);
    app.apply_category(1, false, &ctx);
    settle(&ctx, &mut app);
    let copy = app.categories.history[0].destination().unwrap().to_owned();
    let mut options = app.categories.catalog.options.clone();
    options.mode = Mode::Move;
    app.configure_categories(options, &ctx);
    settle(&ctx, &mut app);
    let moved = app.image_files[1].clone();
    app.apply_category(2, false, &ctx);
    settle(&ctx, &mut app);
    assert!(!moved.exists());
    assert_eq!(app.image_files.len(), 2);
    let mut files = app.image_files.clone();
    files.push(copy);
    let index = Index::build(&app.categories.catalog, &dir.0, &files, Filter::Label(2));
    assert_eq!(
        (
            index.total,
            index.done,
            index.pending.len(),
            index.other.len()
        ),
        (3, 2, 1, 1)
    );
    app.undo_categories(1, &ctx);
    settle(&ctx, &mut app);
    assert!(moved.exists());
}
#[test]
fn revalidate_original_replaced() {
    let scratch = Scratch::new();
    let mut app = samples(&scratch);
    let ctx = Context::default();
    app.toggle_categories(&ctx);
    settle(&ctx, &mut app);
    let original = app.image_files[0].clone();
    let original_raw = std::fs::read(&original).unwrap();
    app.apply_category(1, false, &ctx);
    settle(&ctx, &mut app);
    let store = app.categories.store.clone();
    let image = app.image_files[1].clone();
    let new_raw = std::fs::read(&image).unwrap();
    assert_ne!(original_raw, new_raw);
    std::fs::rename(&original, scratch.0.join("moved_aside.png")).unwrap();
    std::fs::copy(&image, &original).unwrap();
    let mut cat = Catalog::read(&store).unwrap();
    assert!(app.categories.history[0].destination().unwrap().exists());
    let idx = Index::build(&cat, &scratch.0, &app.image_files, Filter::Pending);
    let attempted = cat.classify(&store, &scratch.0, &original, 1, false, None);
    assert!(idx.pending.contains(&0));
    assert_eq!(idx.done, 0);
    assert!(attempted.is_ok());
    assert_eq!(cat.archived.len(), 1);
}
#[test]
fn revalidate_output_removed() {
    let scratch = Scratch::new();
    let mut app = samples(&scratch);
    let ctx = Context::default();
    app.toggle_categories(&ctx);
    settle(&ctx, &mut app);
    let original = app.image_files[0].clone();
    app.apply_category(1, false, &ctx);
    settle(&ctx, &mut app);
    let store = app.categories.store.clone();
    let output = app.categories.history[0].destination().unwrap();
    std::fs::rename(output, scratch.0.join("elsewhere.png")).unwrap();
    let mut cat = Catalog::read(&store).unwrap();
    let idx = Index::build(&cat, &scratch.0, &app.image_files, Filter::Pending);
    let attempted = cat.classify(&store, &scratch.0, &original, 1, false, None);
    assert!(idx.pending.contains(&0));
    assert_eq!(idx.done, 0);
    assert!(attempted.is_ok());
    assert_eq!(cat.archived.len(), 1);
}
#[test]
fn background_index_discards_old_directory_and_updates_one_row() {
    let dir = Scratch::new();
    let mut app = samples(&dir);
    let ctx = Context::default();
    app.toggle_categories(&ctx);
    settle(&ctx, &mut app);
    app.image_files
        .extend((0..5000).map(|i| dir.0.join(format!("{i}.jpg"))));
    app.refresh_category_index();
    assert!(app.categories.busy());
    app.scan_generation += 1;
    settle(&ctx, &mut app);
    assert!(app.categories.index.cache_key.is_none());
    app.refresh_category_index();
    settle(&ctx, &mut app);
    assert_eq!(app.categories.index.total, 5003);
    app.apply_category(1, false, &ctx);
    settle(&ctx, &mut app);
    app.refresh_category_index();
    assert!(!app.categories.busy());
    assert_eq!(app.categories.index.done, 1);
    assert_eq!(app.categories.index.pending.len(), 5002);
}
