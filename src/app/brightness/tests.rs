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
use crate::app::input::AppAction;
use egui::{Event, Key, Modifiers};

fn key(ctx: &Context, app: &mut ImageViewerApp, key: Key, modifiers: Modifiers) {
    let input = egui::RawInput {
        events: vec![Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            modifiers,
            repeat: false,
        }],
        ..Default::default()
    };
    let _ = ctx.run_ui(input, |ui| app.handle_keyboard(ui.ctx()));
}

#[test]
fn sdr_keys_only_adjust_the_view_and_preserve_zoom_bindings() {
    let mut app = make_test_app();
    let ctx = Context::default();
    key(&ctx, &mut app, Key::ArrowUp, Modifiers::CTRL);
    assert_eq!(app.view_brightness.value(), 0);
    app.image_files = vec!["picture.png".into()];
    app.settings.show_osd = false;
    app.settings.hdr_exposure_ev_native = 1.5;
    app.settings.hdr_exposure_ev_sdr = -1.0;
    key(&ctx, &mut app, Key::ArrowUp, Modifiers::CTRL);
    assert_eq!(app.view_brightness.value(), 5);
    assert!(app.view_brightness.changed_at.is_some());
    assert!(app.active_modal.is_none());
    app.set_zoom_factor(2.5);
    key(&ctx, &mut app, Key::Num0, Modifiers::CTRL);
    assert_eq!(app.zoom_factor, 1.0);
    assert_eq!(app.view_brightness.value(), 5);
    app.set_zoom_factor(1.5);
    key(
        &ctx,
        &mut app,
        Key::Num0,
        Modifiers::CTRL | Modifiers::SHIFT,
    );
    assert_eq!(app.view_brightness.value(), 0);
    assert_eq!(app.zoom_factor, 1.5);
    key(&ctx, &mut app, Key::ArrowDown, Modifiers::CTRL);
    assert_eq!(app.view_brightness.value(), -5);
    assert_eq!(app.settings.hdr_exposure_ev_native, 1.5);
    assert_eq!(app.settings.hdr_exposure_ev_sdr, -1.0);
}

#[test]
fn repeated_steps_clamp_and_the_next_image_starts_neutral() {
    let mut app = make_test_app();
    let ctx = Context::default();
    app.settings.preload = false;
    crate::app::image_management::tests::set_test_image_files(
        &mut app,
        &["original.jpg", "next.jpg"],
    );
    let id = TextureId::Managed(7);
    for _ in 0..25 {
        app.dispatch_action(AppAction::BrightnessUp, &ctx);
    }
    assert_eq!(app.view_brightness.value(), 100);
    for _ in 0..45 {
        app.dispatch_action(AppAction::BrightnessDown, &ctx);
    }
    assert_eq!(app.view_brightness.value(), -100);
    let old = app.view_brightness.texture(id);
    assert_ne!(old, id);
    app.navigate_to(1, &ctx);
    assert_eq!(app.current_index, 1);
    assert_eq!(app.view_brightness.texture(id), id);
    assert_eq!(app.view_brightness.outgoing_texture(id), old);
    assert!(app.view_brightness.changed_at.is_none());
    app.dispatch_action(AppAction::BrightnessUp, &ctx);
    assert_ne!(app.view_brightness.texture(id), old);
    assert_eq!(app.view_brightness.outgoing_texture(id), old);
}

#[test]
fn hdr_keeps_half_stop_steps_and_separate_exposure() {
    let mut app = make_test_app();
    let ctx = Context::default();
    app.image_files = vec!["hdr.exr".into()];
    app.hdr_sdr_fallback_indices.insert(0);
    app.settings.hdr_exposure_ev_native = 0.0;
    app.settings.hdr_exposure_ev_sdr = 0.0;
    key(&ctx, &mut app, Key::ArrowUp, Modifiers::CTRL);
    assert_eq!(app.view_brightness.value(), 0);
    assert_eq!(
        app.settings.hdr_exposure_ev_sdr + app.settings.hdr_exposure_ev_native,
        0.5
    );
    key(&ctx, &mut app, Key::ArrowDown, Modifiers::CTRL);
    assert_eq!(app.settings.hdr_exposure_ev_sdr, 0.0);
    assert_eq!(app.settings.hdr_exposure_ev_native, 0.0);
}

#[test]
fn egui_shader_validates_for_every_output_format() {
    let code = include_str!("../../../patched-crates/egui-wgpu/src/egui.wgsl");
    let module = naga::front::wgsl::parse_str(code).expect("parse egui shader");
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::empty(),
    )
    .validate(&module)
    .expect("validate egui shader");
}
