use super::*;
use image::ImageEncoder;
fn click_at(app: &mut ImageApp, ctx: &egui::Context, position: Pos2, size: Vec2) {
    for pressed in [true, false] {
        pointer_ui_size(
            app,
            ctx,
            vec![
                egui::Event::PointerMoved(position),
                egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            size,
        );
    }
    pointer_ui_size(app, ctx, vec![], size);
}
fn click_icon(app: &mut ImageApp, ctx: &egui::Context, icon: Icon, size: Vec2) {
    pointer_ui_size(app, ctx, vec![], size);
    let index = Icon::ALL
        .iter()
        .position(|candidate| *candidate == icon)
        .unwrap();
    click_at(
        app,
        ctx,
        app.toolbar_layout.as_ref().unwrap().buttons[index].center(),
        size,
    );
}
#[test]
fn startup_collapses_saved_list_layout_without_rewriting_other_preferences() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("settings.json");
    let saved = settings::Preferences {
        background: CanvasBackground::Dark,
        list_visible: true,
        ..Default::default()
    };
    settings::save(&path, &saved).unwrap();
    let original = std::fs::read(&path).unwrap();
    let ctx = egui::Context::default();
    let mut app = ImageApp::from_context(ctx, "session-layout".into(), None, None);
    app.settings_path = Some(path.clone());
    app.load_session_preferences();
    assert!(!app.preferences.list_visible);
    assert_eq!(app.preferences.background, CanvasBackground::Dark);
    assert_eq!(std::fs::read(&path).unwrap(), original);
    app.toggle_list();
    assert!(app.preferences.list_visible);
    app.load_session_preferences();
    assert!(!app.preferences.list_visible);
    assert!(settings::load(&path).unwrap().list_visible);
}

#[test]
fn minimal_viewer_defaults_and_toolbar_leave_canvas_dominant() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("minimal.png");
    fixture(&source, false);
    let (mut app, ctx) = app_with(&source);
    configure(&ctx);
    assert!(!app.preferences.list_visible && !app.editing && !app.info_open);
    assert_eq!(app.preferences.background, CanvasBackground::Automatic);
    for size in [
        Vec2::new(800.0, 550.0),
        Vec2::new(1180.0, 780.0),
        Vec2::new(400.0, 275.0),
    ] {
        pointer_ui_size(&mut app, &ctx, vec![], size);
        let layout = app.toolbar_layout.as_ref().unwrap();
        for button in layout
            .buttons
            .iter()
            .zip(layout.visible)
            .filter_map(|(r, visible)| visible.then_some(*r))
        {
            assert!(
                Rect::from_min_size(Pos2::ZERO, size).contains_rect(button),
                "screen={size:?}, button={button:?}"
            );
        }
        assert!(
            layout
                .buttons
                .iter()
                .zip(layout.visible)
                .filter_map(|(button, visible)| visible.then_some(button))
                .all(|button| button.bottom() > size.y - 52.0)
        );
        assert!(app.canvas_image_rect.unwrap().center().y < size.y * 0.5);
    }
}
#[test]
fn toolbar_pointer_zoom_rotate_undo_and_export_use_existing_actions() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("controls.png");
    fixture(&source, false);
    let bytes = std::fs::read(&source).unwrap();
    let (mut app, ctx) = app_with(&source);
    configure(&ctx);
    let size = Vec2::new(800.0, 550.0);
    click_icon(&mut app, &ctx, Icon::Plus, size);
    assert!(!app.fit && app.zoom > 1.0);
    click_icon(&mut app, &ctx, Icon::Minus, size);
    assert_eq!(app.zoom, 1.0);
    click_icon(&mut app, &ctx, Icon::Fit, size);
    assert!(app.fit);
    click_icon(&mut app, &ctx, Icon::Actual, size);
    assert!(!app.fit && app.zoom == 1.0);
    click_icon(&mut app, &ctx, Icon::Rotate, size);
    wait(&mut app, &ctx);
    assert_eq!(app.dimensions(), [3, 4]);
    assert!(app.edited);
    click_icon(&mut app, &ctx, Icon::Undo, size);
    wait(&mut app, &ctx);
    assert_eq!(app.dimensions(), [4, 3]);
    click_icon(&mut app, &ctx, Icon::Export, size);
    assert!(app.export_dialog);
    assert_eq!(std::fs::read(source).unwrap(), bytes);
}
#[test]
fn toolbar_metadata_tracks_the_visible_image_during_navigation() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.png");
    let b = dir.path().join("b.png");
    let other = dir.path().join("other");
    std::fs::create_dir(&other).unwrap();
    let c = other.join("c.png");
    for path in [&a, &b, &c] {
        fixture(path, false);
    }
    let (mut app, ctx) = app_with(&a);
    app.directory_path = Some(browsing::directory(&a));
    app.siblings = vec![a.clone(), b.clone()];
    app.open_now(b.clone());
    assert!(app.loading);
    assert_eq!(app.position, 1);
    assert_eq!(app.loaded.as_ref().unwrap().path, a);
    assert_eq!(app.toolbar_metadata(true), "1 / 2");
    assert!(app.toolbar_metadata(false).starts_with("1 / 2 · 4 × 3 · "));
    wait(&mut app, &ctx);
    assert_eq!(app.loaded.as_ref().unwrap().path, b);
    assert_eq!(app.toolbar_metadata(true), "2 / 2");

    app.open_now(c.clone());
    assert!(app.loading);
    assert_eq!(app.loaded.as_ref().unwrap().path, b);
    assert!(!app.toolbar_metadata(true).contains('/'));
    assert!(!app.toolbar_metadata(false).contains('/'));
    wait(&mut app, &ctx);
    assert_eq!(app.loaded.as_ref().unwrap().path, c);
    assert_eq!(app.toolbar_metadata(true), "1 / 1");
}
#[test]
fn ico_size_menu_switches_in_background_and_exports_the_selected_pixels() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("sizes.ico");
    let original = include_bytes!("../assets/gloamere-image.ico");
    std::fs::write(&source, original).unwrap();
    let (mut app, ctx) = app_with(&source);
    configure(&ctx);
    app.info_open = true;
    app.evidence_attempted = true;
    let selected = app
        .loaded
        .as_ref()
        .unwrap()
        .icon
        .as_ref()
        .unwrap()
        .selected_index;
    assert_ne!(selected, 0);
    let size = Vec2::new(1180.0, 780.0);
    pointer_ui_size(&mut app, &ctx, vec![], size);
    let trigger = ctx
        .data(|data| data.get_temp::<Rect>(egui::Id::new("icon-size-trigger")))
        .unwrap();
    click_at(&mut app, &ctx, trigger.center(), size);
    pointer_ui_size(&mut app, &ctx, vec![], size);
    let choice = ctx
        .data(|data| data.get_temp::<Rect>(egui::Id::new(("icon-choice", 0usize))))
        .unwrap();
    let previous = app.pixels.clone().unwrap();
    let generation = app.generation;
    click_at(&mut app, &ctx, choice.center(), size);
    assert!(app.generation > generation);
    if app.loading {
        assert!(Arc::ptr_eq(app.pixels.as_ref().unwrap(), &previous));
    }
    wait(&mut app, &ctx);
    let icon = app.loaded.as_ref().unwrap().icon.as_ref().unwrap();
    assert_eq!(icon.selected_index, 0);
    assert_eq!(
        app.dimensions(),
        [icon.entries[0].width, icon.entries[0].height]
    );
    app.begin_export();
    let output = dir.path().join("selected-size.png");
    app.export_name = output.to_string_lossy().into_owned();
    app.start_export(&ctx);
    wait(&mut app, &ctx);
    assert!(app.error.is_none(), "{:?}", app.error);
    let exported = light_image_tool::pipeline::load(&output, &Cancellation::default()).unwrap();
    assert_eq!(
        exported.pixels.as_raw(),
        app.pixels.as_ref().unwrap().as_raw()
    );
    app.reload_current();
    wait(&mut app, &ctx);
    assert_eq!(
        app.loaded
            .as_ref()
            .unwrap()
            .icon
            .as_ref()
            .unwrap()
            .selected_index,
        0
    );
    assert_eq!(std::fs::read(source).unwrap(), original);
}
#[test]
fn narrow_inspector_keeps_its_width_when_a_long_status_or_details_are_visible() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("inspection.png");
    fixture(&path, false);
    let (mut app, ctx) = app_with(&path);
    configure(&ctx);
    app.evidence_attempted = true;
    app.info_open = true;
    let size = Vec2::new(360., 640.);
    for stage in [
        EvidenceStage::Failed,
        EvidenceStage::Cancelled,
        EvidenceStage::Running,
        EvidenceStage::Complete,
    ] {
        app.evidence_stage = stage;
        for _ in 0..4 {
            pointer_ui_size(&mut app, &ctx, vec![], size);
        }
        let area = app.canvas_viewport.unwrap();
        assert!(
            (175.0..=181.0).contains(&area.width()),
            "{} should leave half the width for the inspector: {area:?}",
            evidence_stage_label(stage)
        );
    }
    app.ai_view.details_requested = true;
    for _ in 0..5 {
        pointer_ui_size(&mut app, &ctx, vec![], size);
    }
    assert!(app.canvas_viewport.unwrap().right() <= 181.);
    app.toggle_edit_panel();
    for _ in 0..5 {
        pointer_ui_size(&mut app, &ctx, vec![], size);
    }
    assert!(app.canvas_viewport.unwrap().right() <= 181.);
    app.enable_annotation();
    for _ in 0..5 {
        pointer_ui_size(&mut app, &ctx, vec![], size);
    }
    assert!(app.canvas_viewport.unwrap().right() <= 181.);
}

#[test]
fn edited_pdf_remembers_exact_page_or_reload_until_the_user_decides() {
    use light_image_tool::pipeline::{InputFormat, PdfPage};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("page.png");
    fixture(&path, false);
    let (mut app, ctx) = app_with(&path);
    let image = app.loaded.as_mut().unwrap();
    image.format = InputFormat::Pdf;
    image.pdf = Some(PdfPage { page: 2, pages: 3 });
    app.start_edit(EditOp::Rotate90, &ctx);
    wait(&mut app, &ctx);
    let edited = app.pixels.clone().unwrap();
    for page in [0, 2, 4] {
        app.select_pdf_page(page);
        assert!(app.pending_intent.is_none());
    }
    app.select_pdf_page(3);
    app.select_pdf_page(1);
    app.reload_current();
    assert_eq!(
        app.pending_intent,
        Some(PendingIntent::OpenPdfPage(path.clone(), 3, false))
    );
    app.resolve_pending_choice(3, &ctx);
    app.reload_current();
    assert_eq!(
        app.pending_intent,
        Some(PendingIntent::OpenPdfPage(path, 2, true))
    );
    app.resolve_pending_choice(3, &ctx);
    assert!(app.pending_intent.is_none() && !app.loading && app.unsaved());
    assert_eq!(app.pdf_page().unwrap().page, 2);
    assert!(Arc::ptr_eq(&edited, app.pixels.as_ref().unwrap()));
}
#[test]
fn ico_size_switch_preserves_unsaved_guard_and_default_cache_identity() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("guard.ico");
    std::fs::write(&source, include_bytes!("../assets/gloamere-image.ico")).unwrap();
    let (mut app, ctx) = app_with(&source);
    app.open_now(source.clone());
    wait(&mut app, &ctx);
    let default_index = app
        .loaded
        .as_ref()
        .unwrap()
        .icon
        .as_ref()
        .unwrap()
        .selected_index;
    app.start_edit(EditOp::Rotate90, &ctx);
    wait(&mut app, &ctx);
    let edited = app.pixels.clone().unwrap();
    app.select_icon_entry(0);
    assert_eq!(
        app.pending_intent,
        Some(PendingIntent::OpenIconEntry(source.clone(), 0))
    );
    assert!(!app.loading);
    app.resolve_pending_choice(3, &ctx);
    assert!(app.pending_intent.is_none());
    assert!(Arc::ptr_eq(app.pixels.as_ref().unwrap(), &edited));
    app.select_icon_entry(0);
    app.resolve_pending_choice(2, &ctx);
    wait(&mut app, &ctx);
    assert_eq!(
        app.loaded
            .as_ref()
            .unwrap()
            .icon
            .as_ref()
            .unwrap()
            .selected_index,
        0
    );
    app.open_now(source);
    wait(&mut app, &ctx);
    assert_eq!(
        app.loaded
            .as_ref()
            .unwrap()
            .icon
            .as_ref()
            .unwrap()
            .selected_index,
        default_index
    );
    assert!(!app.edited);
}
#[test]
fn tiff_page_menu_switches_in_background_and_exports_only_the_selected_page() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("pages.tiff");
    tiff_fixture(&source, &[(4, 3, [20, 40, 60]), (2, 5, [110, 130, 150])]);
    let original = std::fs::read(&source).unwrap();
    let (mut app, ctx) = app_with(&source);
    configure(&ctx);
    app.info_open = true;
    app.evidence_attempted = true;
    let size = Vec2::new(1180.0, 780.0);
    pointer_ui_size(&mut app, &ctx, vec![], size);
    let trigger = ctx
        .data(|data| data.get_temp::<Rect>(egui::Id::new("tiff-page-trigger")))
        .unwrap();
    click_at(&mut app, &ctx, trigger.center(), size);
    pointer_ui_size(&mut app, &ctx, vec![], size);
    let choice = ctx
        .data(|data| data.get_temp::<Rect>(egui::Id::new(("tiff-page-choice", 1usize))))
        .unwrap();
    let previous = app.pixels.clone().unwrap();
    for pressed in [true, false] {
        pointer_ui_size(
            &mut app,
            &ctx,
            vec![
                egui::Event::PointerMoved(choice.center()),
                egui::Event::PointerButton {
                    pos: choice.center(),
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            size,
        );
    }
    assert!(app.loading);
    assert!(Arc::ptr_eq(app.pixels.as_ref().unwrap(), &previous));
    assert_eq!(
        app.loaded
            .as_ref()
            .unwrap()
            .tiff
            .as_ref()
            .unwrap()
            .selected_index,
        0
    );
    wait(&mut app, &ctx);
    assert!(app.error.is_none(), "{:?}", app.error);
    assert_eq!(app.dimensions(), [2, 5]);
    assert_eq!(
        app.pixels.as_ref().unwrap().get_pixel(0, 0).0,
        [110, 130, 150, 255]
    );
    assert_eq!(
        app.loaded
            .as_ref()
            .unwrap()
            .tiff
            .as_ref()
            .unwrap()
            .selected_index,
        1
    );
    app.begin_export();
    let output = dir.path().join("selected-page.png");
    app.export_name = output.to_string_lossy().into_owned();
    app.start_export(&ctx);
    wait(&mut app, &ctx);
    assert!(app.error.is_none(), "{:?}", app.error);
    let exported = light_image_tool::pipeline::load(&output, &Cancellation::default()).unwrap();
    assert_eq!(exported.pixels.dimensions(), (2, 5));
    assert_eq!(
        exported.pixels.as_raw(),
        app.pixels.as_ref().unwrap().as_raw()
    );
    assert!(exported.tiff.is_none());
    assert_eq!(std::fs::read(source).unwrap(), original);
}

#[test]
fn tiff_page_controls_preserve_unsaved_guard_and_f5_page_identity() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("guard.tif");
    let pages = [(4, 3, [20, 40, 60]), (2, 5, [110, 130, 150])];
    tiff_fixture(&source, &pages);
    let (mut app, ctx) = app_with(&source);
    configure(&ctx);
    app.info_open = true;
    app.evidence_attempted = true;
    app.start_edit(EditOp::Rotate90, &ctx);
    wait(&mut app, &ctx);
    let edited = app.pixels.clone().unwrap();
    let size = Vec2::new(1180.0, 780.0);
    pointer_ui_size(&mut app, &ctx, vec![], size);
    let next = ctx
        .data(|data| data.get_temp::<Rect>(egui::Id::new("tiff-next-page")))
        .unwrap();
    click_at(&mut app, &ctx, next.center(), size);
    assert_eq!(
        app.pending_intent,
        Some(PendingIntent::OpenTiffPage(source.clone(), 1))
    );
    assert!(!app.loading);
    assert!(ctx.egui_wants_keyboard_input());
    assert!(!viewer_ui::command_has_focus(&ctx));
    app.resolve_pending_choice(3, &ctx);
    assert!(app.pending_intent.is_none());
    assert!(!ctx.egui_wants_keyboard_input());
    assert!(Arc::ptr_eq(app.pixels.as_ref().unwrap(), &edited));
    pointer_ui_size(&mut app, &ctx, vec![], size);
    click_at(&mut app, &ctx, next.center(), size);
    assert_eq!(
        app.pending_intent,
        Some(PendingIntent::OpenTiffPage(source.clone(), 1))
    );
    assert!(ctx.egui_wants_keyboard_input());
    assert!(!viewer_ui::command_has_focus(&ctx));
    app.resolve_pending_choice(2, &ctx);
    assert!(!ctx.egui_wants_keyboard_input());
    wait(&mut app, &ctx);
    assert!(!app.edited);
    assert_eq!(
        app.loaded
            .as_ref()
            .unwrap()
            .tiff
            .as_ref()
            .unwrap()
            .selected_index,
        1
    );
    let generation = app.generation;
    raw_ui(&mut app, &ctx, Some(egui::Key::F5), egui::Modifiers::NONE);
    assert!(app.generation > generation);
    wait(&mut app, &ctx);
    assert_eq!(
        app.loaded
            .as_ref()
            .unwrap()
            .tiff
            .as_ref()
            .unwrap()
            .selected_index,
        1
    );
    assert_eq!(app.dimensions(), [2, 5]);

    app.start_edit(EditOp::Rotate90, &ctx);
    wait(&mut app, &ctx);
    app.reload_current();
    assert_eq!(
        app.pending_intent,
        Some(PendingIntent::ReloadTiff(source.clone(), 1))
    );
    app.resolve_pending_choice(3, &ctx);
    assert!(app.unsaved());
    app.reload_current();
    app.resolve_pending_choice(2, &ctx);
    wait(&mut app, &ctx);
    assert_eq!(app.dimensions(), [2, 5]);

    tiff_fixture(&source, &pages[..1]);
    raw_ui(&mut app, &ctx, Some(egui::Key::F5), egui::Modifiers::NONE);
    wait(&mut app, &ctx);
    assert!(app.error.is_none(), "{:?}", app.error);
    assert_eq!(
        app.loaded
            .as_ref()
            .unwrap()
            .tiff
            .as_ref()
            .unwrap()
            .selected_index,
        0
    );
    assert_eq!(app.dimensions(), [4, 3]);
}

fn tiff_fixture(path: &std::path::Path, pages: &[(u32, u32, [u8; 3])]) {
    let mut bytes = b"II\x2a\0\x08\0\0\0".to_vec();
    for (index, &(width, height, color)) in pages.iter().enumerate() {
        let offset = bytes.len() as u32;
        let bits_offset = offset + 2 + 11 * 12 + 4;
        let pixels_offset = bits_offset + 6;
        let pixel_bytes = width * height * 3;
        let entries = [
            (256u16, 4u16, 1u32, width),
            (257, 4, 1, height),
            (258, 3, 3, bits_offset),
            (259, 3, 1, 1),
            (262, 3, 1, 2),
            (273, 4, 1, pixels_offset),
            (274, 3, 1, 1),
            (277, 3, 1, 3),
            (278, 4, 1, height),
            (279, 4, 1, pixel_bytes),
            (284, 3, 1, 1),
        ];
        bytes.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        for (tag, kind, count, value) in entries {
            bytes.extend_from_slice(&tag.to_le_bytes());
            bytes.extend_from_slice(&kind.to_le_bytes());
            bytes.extend_from_slice(&count.to_le_bytes());
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        let next = if index + 1 < pages.len() {
            pixels_offset + pixel_bytes
        } else {
            0
        };
        bytes.extend_from_slice(&next.to_le_bytes());
        bytes.extend_from_slice(&[8, 0, 8, 0, 8, 0]);
        for _ in 0..width * height {
            bytes.extend_from_slice(&color);
        }
    }
    std::fs::write(path, bytes).unwrap();
}

#[test]
fn apng_format_label_uses_content_instead_of_filename_extension() {
    let directory = tempfile::tempdir().unwrap();
    let static_path = directory.path().join("static.apng");
    fixture(&static_path, false);
    let static_png =
        light_image_tool::pipeline::load(&static_path, &Cancellation::default()).unwrap();
    assert_eq!(tiff_ui::image_format_label(&static_png), "Png");
    let animated_path = directory.path().join("animated.png");
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, 1, 1);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_animated(1, 0).unwrap();
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&[20, 40, 60, 255])
            .unwrap();
    }
    std::fs::write(&animated_path, bytes).unwrap();
    let animated_png =
        light_image_tool::pipeline::load(&animated_path, &Cancellation::default()).unwrap();
    assert_eq!(tiff_ui::image_format_label(&animated_png), "APNG");
}

#[test]
fn appearance_switch_preserves_pixels_textures_view_and_layout() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("appearance.png");
    fixture(&source, false);
    let (mut app, ctx) = app_with(&source);
    configure(&ctx);
    app.preferences.background = CanvasBackground::CheckerDark;
    app.preferences.list_visible = true;
    app.fit = false;
    app.zoom = 1.7;
    app.pan = Vec2::new(14.0, -9.0);
    let pixels = app.pixels.as_ref().unwrap().clone();
    let texture_ids: Vec<_> = app.tiles.iter().map(|tile| tile.texture.id()).collect();
    let generation = app.generation;
    pointer_ui(&mut app, &ctx, vec![]);
    let geometry = app.toolbar_layout.as_ref().unwrap().buttons;
    for mode in [Appearance::Light, Appearance::Dark, Appearance::System] {
        app.set_appearance(&ctx, mode);
        assert_eq!(
            ctx.options(|options| options.theme_preference),
            app_theme::preference(mode)
        );
        assert!(Arc::ptr_eq(&pixels, app.pixels.as_ref().unwrap()));
        assert_eq!(
            texture_ids,
            app.tiles
                .iter()
                .map(|tile| tile.texture.id())
                .collect::<Vec<_>>()
        );
        assert_eq!(app.generation, generation);
        assert!(!app.loading);
        assert_eq!(app.zoom, 1.7);
        assert_eq!(app.pan, Vec2::new(14.0, -9.0));
        assert_eq!(app.preferences.background, CanvasBackground::CheckerDark);
        assert!(app.preferences.list_visible);
        pointer_ui(&mut app, &ctx, vec![]);
        assert_eq!(app.toolbar_layout.as_ref().unwrap().buttons, geometry);
    }
}
#[test]
fn appearance_submenu_selection_outside_click_and_escape_work() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("appearance-menu.png");
    fixture(&source, false);
    let (mut app, ctx) = app_with(&source);
    configure(&ctx);
    let size = Vec2::new(1180.0, 780.0);
    click_icon(&mut app, &ctx, Icon::More, size);
    let trigger = ctx
        .data(|data| data.get_temp::<Rect>(egui::Id::new("appearance-menu-trigger")))
        .unwrap();
    click_at(&mut app, &ctx, trigger.center(), size);
    pointer_ui(&mut app, &ctx, vec![]);
    assert!(app.more_open && egui::Popup::is_any_open(&ctx));
    let dark = ctx
        .data(|data| data.get_temp::<Rect>(egui::Id::new(("appearance-choice", "深色"))))
        .unwrap();
    click_at(&mut app, &ctx, dark.center(), size);
    assert_eq!(app.preferences.appearance, Appearance::Dark);
    assert!(!app.more_open);
    click_icon(&mut app, &ctx, Icon::More, size);
    let trigger = ctx
        .data(|data| data.get_temp::<Rect>(egui::Id::new("appearance-menu-trigger")))
        .unwrap();
    click_at(&mut app, &ctx, trigger.center(), size);
    pointer_ui(&mut app, &ctx, vec![]);
    assert!(egui::Popup::is_any_open(&ctx));
    click_at(&mut app, &ctx, Pos2::new(12.0, 12.0), size);
    assert!(!app.more_open && !egui::Popup::is_any_open(&ctx));
    click_icon(&mut app, &ctx, Icon::More, size);
    let trigger = ctx
        .data(|data| data.get_temp::<Rect>(egui::Id::new("appearance-menu-trigger")))
        .unwrap();
    click_at(&mut app, &ctx, trigger.center(), size);
    pointer_ui(&mut app, &ctx, vec![]);
    raw_ui(
        &mut app,
        &ctx,
        Some(egui::Key::Escape),
        egui::Modifiers::NONE,
    );
    assert!(app.more_open && !egui::Popup::is_any_open(&ctx));
    raw_ui(
        &mut app,
        &ctx,
        Some(egui::Key::Escape),
        egui::Modifiers::NONE,
    );
    assert!(!app.more_open);
}
#[test]
fn more_menu_closes_after_selection_and_outside_click() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("menu.png");
    fixture(&source, false);
    let (mut app, ctx) = app_with(&source);
    configure(&ctx);
    let size = Vec2::new(800.0, 550.0);
    click_icon(&mut app, &ctx, Icon::More, size);
    assert!(app.more_open);
    let menu = app.menu_rect.unwrap();
    assert!(Rect::from_min_size(Pos2::ZERO, size).contains_rect(menu));
    let list = app.menu_list_rect.unwrap().center();
    click_at(&mut app, &ctx, list, size);
    assert!(app.preferences.list_visible && !app.more_open);
    click_icon(&mut app, &ctx, Icon::More, size);
    assert!(
        app.menu_rect
            .unwrap()
            .contains_rect(app.menu_edit_rect.unwrap())
    );
    let edit = app.menu_edit_rect.unwrap().center();
    click_at(&mut app, &ctx, edit, size);
    assert!(app.editing && !app.more_open);
    click_icon(&mut app, &ctx, Icon::More, size);
    assert!(app.more_open);
    click_at(&mut app, &ctx, Pos2::new(12.0, 12.0), size);
    assert!(!app.more_open && app.editing);
}
#[test]
fn menu_blocks_viewer_shortcuts_and_escape_only_closes_top_layer() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("menu-keys.png");
    fixture(&source, false);
    let (mut app, ctx) = app_with(&source);
    app.more_open = true;
    app.editing = true;
    app.fullscreen = true;
    raw_ui(&mut app, &ctx, Some(egui::Key::R), egui::Modifiers::NONE);
    assert!(app.work.is_none());
    raw_ui(
        &mut app,
        &ctx,
        Some(egui::Key::Escape),
        egui::Modifiers::NONE,
    );
    assert!(!app.more_open && app.editing && app.fullscreen);
    raw_ui(
        &mut app,
        &ctx,
        Some(egui::Key::Escape),
        egui::Modifiers::NONE,
    );
    assert!(!app.editing && app.fullscreen);
}
#[test]
fn toolbar_keyboard_focus_keeps_viewer_shortcuts_available() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("focus.png");
    fixture(&source, false);
    let (mut app, ctx) = app_with(&source);
    raw_ui(&mut app, &ctx, None, egui::Modifiers::NONE);
    ctx.memory_mut(|memory| memory.request_focus(viewer_ui::icon_id(Icon::Rotate)));
    raw_ui(&mut app, &ctx, Some(egui::Key::R), egui::Modifiers::NONE);
    wait(&mut app, &ctx);
    assert_eq!(app.dimensions(), [3, 4]);
    ctx.memory_mut(|memory| memory.request_focus(viewer_ui::icon_id(Icon::More)));
    raw_ui(&mut app, &ctx, Some(egui::Key::F10), egui::Modifiers::NONE);
    assert!(app.more_open);
}

#[test]
fn redo_shortcuts_restore_the_edit_instead_of_undoing_again() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("redo-keys.png");
    fixture(&source, false);
    let original_bytes = std::fs::read(&source).unwrap();
    let (mut app, ctx) = app_with(&source);
    raw_ui(&mut app, &ctx, Some(egui::Key::R), egui::Modifiers::NONE);
    wait(&mut app, &ctx);
    let command = egui::Modifiers {
        ctrl: true,
        command: true,
        ..Default::default()
    };
    raw_ui(&mut app, &ctx, Some(egui::Key::Z), command);
    assert_eq!(app.dimensions(), [4, 3]);
    raw_ui(
        &mut app,
        &ctx,
        Some(egui::Key::Z),
        egui::Modifiers {
            shift: true,
            ..command
        },
    );
    assert_eq!(app.dimensions(), [3, 4]);
    raw_ui(&mut app, &ctx, Some(egui::Key::Z), command);
    raw_ui(&mut app, &ctx, Some(egui::Key::Y), command);
    assert_eq!(app.dimensions(), [3, 4]);
    assert!(app.undo.len() == 1 && app.redo.is_empty());
    assert_eq!(std::fs::read(&source).unwrap(), original_bytes);
}

#[test]
fn f5_reloads_current_file_after_external_changes() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("refresh-keys.png");
    fixture(&source, false);
    let (mut app, ctx) = app_with(&source);
    app.open(source.clone());
    wait(&mut app, &ctx);
    image::RgbaImage::from_pixel(7, 5, image::Rgba([30, 40, 50, 200]))
        .save(&source)
        .unwrap();
    raw_ui(&mut app, &ctx, Some(egui::Key::F5), egui::Modifiers::NONE);
    wait(&mut app, &ctx);
    assert!(app.error.is_none());
    assert_eq!(app.dimensions(), [7, 5]);
    assert_eq!(
        app.pixels.as_ref().unwrap().get_pixel(0, 0).0,
        [30, 40, 50, 200]
    );
    assert_eq!(app.loaded.as_ref().unwrap().path, source);
}

fn fixture(path: &std::path::Path, invalid_icc: bool) {
    let pixels = image::RgbaImage::from_pixel(4, 3, image::Rgba([80, 90, 100, 128]));
    let mut bytes = Vec::new();
    let mut encoder = image::codecs::png::PngEncoder::new(&mut bytes);
    if invalid_icc {
        encoder
            .set_icc_profile(b"invalid ICC fixture".to_vec())
            .unwrap();
    }
    encoder
        .write_image(pixels.as_raw(), 4, 3, image::ExtendedColorType::Rgba8)
        .unwrap();
    std::fs::write(path, bytes).unwrap();
}
fn app_with(path: &std::path::Path) -> (ImageApp, egui::Context) {
    let ctx = egui::Context::default();
    let mut app = ImageApp::from_context(ctx.clone(), "headless-test".into(), None, None);
    // The decode budget is process-wide while every test keeps its own app alive,
    // so a peer test's live buffers can make this load fail with ResourceBusy.
    // Wait for them instead of blaming this fixture.
    let deadline = Instant::now() + std::time::Duration::from_secs(20);
    let loaded = loop {
        match light_image_tool::pipeline::load(path, &Cancellation::default()) {
            Ok(loaded) => break loaded,
            Err(ToolError::ResourceBusy(_)) if Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(error) => panic!("加载测试图片失败：{error}"),
        }
    };
    app.pixels = Some(loaded.pixels.clone());
    app.loaded = Some(loaded);
    (app, ctx)
}
fn wait(app: &mut ImageApp, ctx: &egui::Context) {
    let start = Instant::now();
    while app.loading || app.work.is_some() || app.preview_task.is_some() {
        assert!(start.elapsed() < std::time::Duration::from_secs(5));
        app.poll(ctx);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}
fn app_with_raw_preview(
    path: &std::path::Path,
    format: light_image_tool::raw_preview::RawFormat,
) -> (ImageApp, egui::Context) {
    let preview_path = path.with_extension("png");
    assert!(!preview_path.exists());
    std::fs::copy(path, &preview_path).unwrap();
    let (mut app, ctx) = app_with(&preview_path);
    std::fs::remove_file(preview_path).unwrap();
    let image = app.loaded.as_mut().unwrap();
    image.path = path.to_path_buf();
    // The UI contract starts with a decoded preview; RAW byte parsing has
    // independent integration coverage and does not need another encoder here.
    image.format = light_image_tool::pipeline::InputFormat::Raw(format);
    image.raw = Some(Arc::new(light_image_tool::raw_preview::RawInspection {
        format,
        raw_dimensions: Some((6000, 4000)),
        orientation: 1,
        preview: Some(light_image_tool::raw_preview::RawEmbeddedPreview {
            range: 0..image.file_bytes as usize,
            dimensions: image.pixels.dimensions(),
            orientation: 1,
            icc_range: None,
            color_space: Some(2),
        }),
    }));
    (app, ctx)
}
#[test]
fn raw_preview_export_suggestion_keeps_preview_copy_name_across_formats() {
    use light_image_tool::raw_preview::RawFormat;
    let dir = tempfile::tempdir().unwrap();
    for (format, extension) in [
        (RawFormat::Dng, "DNG"),
        (RawFormat::Nef, "NEF"),
        (RawFormat::Arw, "ARW"),
        (RawFormat::Cr2, "CR2"),
    ] {
        let source = dir.path().join(format!("照片.final.{extension}"));
        fixture(&source, false);
        let original = std::fs::read(&source).unwrap();
        let (mut app, _) = app_with_raw_preview(&source, format);
        app.begin_export();
        assert!(app.export_dialog);
        assert_eq!(app.export_generation, Some(app.generation));
        let png = dir.path().join("照片.final-预览-副本.png");
        assert_eq!(PathBuf::from(&app.export_name), png);
        app.set_export_format(ExportFormat::Jpeg);
        assert_eq!(PathBuf::from(&app.export_name), png.with_extension("jpg"));
        assert!(app.export_dialog);
        app.set_export_format(ExportFormat::Png);
        assert_eq!(PathBuf::from(&app.export_name), png);
        assert_eq!(std::fs::read(&source).unwrap(), original);
    }
}
#[test]
fn raw_preview_export_rejects_original_and_existing_copy_then_saves_preview_pixels() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("原片.DNG");
    fixture(&source, false);
    let original = std::fs::read(&source).unwrap();
    let (mut app, ctx) =
        app_with_raw_preview(&source, light_image_tool::raw_preview::RawFormat::Dng);
    app.begin_export();
    app.export_name = source.to_string_lossy().into_owned();
    app.start_export(&ctx);
    wait(&mut app, &ctx);
    assert!(app.error.is_some());
    assert_eq!(std::fs::read(&source).unwrap(), original);
    app.error = None;
    let output = dir.path().join("原片-预览-副本.png");
    std::fs::write(&output, b"existing preview copy").unwrap();
    app.begin_export();
    app.start_export(&ctx);
    wait(&mut app, &ctx);
    assert!(app.error.is_some());
    assert_eq!(std::fs::read(&output).unwrap(), b"existing preview copy");
    app.error = None;
    app.begin_export();
    app.export_name = dir
        .path()
        .join("原片-预览-副本-2.png")
        .to_string_lossy()
        .into_owned();
    let saved = PathBuf::from(&app.export_name);
    app.start_export(&ctx);
    wait(&mut app, &ctx);
    assert!(app.error.is_none());
    let exported = light_image_tool::pipeline::load(&saved, &Cancellation::default()).unwrap();
    assert_eq!(exported.pixels.dimensions(), (4, 3));
    assert_eq!(
        exported.pixels.as_raw(),
        app.pixels.as_ref().unwrap().as_raw()
    );
    assert!(exported.raw.is_none());
    assert_eq!(std::fs::read(&source).unwrap(), original);
}
#[test]
fn raw_runtime_metadata_distinguishes_sensor_preview_and_edited_dimensions() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("metadata.ARW");
    fixture(&source, false);
    let (mut app, ctx) =
        app_with_raw_preview(&source, light_image_tool::raw_preview::RawFormat::Arw);
    app.start_edit(EditOp::Rotate90, &ctx);
    wait(&mut app, &ctx);
    let metadata = app.raw_preview_metadata().unwrap();
    assert_eq!(metadata["format"], "ARW");
    assert_eq!(metadata["embedded_preview_only"], true);
    assert_eq!(metadata["raw_dimensions"], serde_json::json!([6000, 4000]));
    assert_eq!(
        metadata["encoded_preview_dimensions"],
        serde_json::json!([4, 3])
    );
    assert_eq!(metadata["preview_dimensions"], serde_json::json!([4, 3]));
    assert_eq!(metadata["display_dimensions"], serde_json::json!([3, 4]));
    app.loaded.as_mut().unwrap().raw = None;
    assert!(app.raw_preview_metadata().is_none());
}
#[test]
fn final_directory_row_is_fully_visible_when_panels_can_coexist() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("last.png");
    fixture(&path, false);
    let (mut app, ctx) = app_with(&path);
    configure(&ctx);
    app.siblings = (0..70)
        .map(|index| dir.path().join(format!("{index:03}.png")))
        .chain(std::iter::once(path))
        .collect();
    app.position = 70;
    app.preferences.list_visible = true;
    app.requested_path = app.loaded.as_ref().map(|loaded| loaded.path.clone());
    app.locate_current = true;
    app.info_open = true;
    for _ in 0..8 {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1180.0, 780.0))),
            ..Default::default()
        };
        let mut frame = eframe::Frame::_new_kittest();
        let mut output = ctx.run_ui(input, |ui| eframe::App::ui(&mut app, ui, &mut frame));
        output.textures_delta.clear();
    }
    let viewport = app.list_viewport_rect.unwrap();
    let selected = app.selected_list_row_rect.unwrap();
    assert!(selected.min.y >= viewport.min.y - 1.0);
    assert!(selected.max.y <= viewport.max.y + 1.0);
}
#[test]
fn directory_clicks_keep_visible_rows_still_and_navigation_reveals_offscreen_rows() {
    let dir = tempfile::tempdir().unwrap();
    let paths: Vec<_> = (0..70)
        .map(|index| dir.path().join(format!("{index:03}.png")))
        .collect();
    for index in [20, 22, 40] {
        fixture(&paths[index], false);
    }
    let (mut app, ctx) = app_with(&paths[20]);
    configure(&ctx);
    app.directory_worker.cancel();
    app.directory_generation += 1;
    app.directory_scanning = false;
    app.siblings = paths.clone();
    app.directory_path = Some(dir.path().to_path_buf());
    app.requested_path = Some(paths[20].clone());
    app.position = 20;
    app.preferences.list_visible = true;
    app.locate_current = true;
    for _ in 0..3 {
        pointer_ui(&mut app, &ctx, vec![]);
    }
    let viewport = app.list_viewport_rect.unwrap();
    let target = app
        .selected_list_row_rect
        .unwrap()
        .translate(Vec2::new(0.0, 128.0));
    assert!(viewport.contains_rect(target));
    let size = Vec2::new(1180.0, 780.0);
    click_at(&mut app, &ctx, target.center(), size);
    assert_eq!(app.requested_path.as_ref(), Some(&paths[22]));
    for _ in 0..3 {
        pointer_ui(&mut app, &ctx, vec![]);
        let selected = app.selected_list_row_rect.unwrap();
        assert!((selected.min.y - target.min.y).abs() < 1.0);
        assert_eq!(app.list_viewport_rect.unwrap(), viewport);
    }
    let generation = app.generation;
    click_at(&mut app, &ctx, target.center(), size);
    assert_eq!(app.generation, generation);
    app.select_image(40);
    for _ in 0..3 {
        pointer_ui(&mut app, &ctx, vec![]);
    }
    assert_eq!(app.requested_path.as_ref(), Some(&paths[40]));
    let selected = app.selected_list_row_rect.unwrap();
    assert!(app.list_viewport_rect.unwrap().contains_rect(selected));
    let short = Vec2::new(1180.0, 230.0);
    pointer_ui_size(&mut app, &ctx, vec![], short);
    app.select_image(20);
    pointer_ui_size(&mut app, &ctx, vec![], short);
}
#[test]
fn repeated_navigation_does_not_restart_current_decode_but_errors_can_retry() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("first.png");
    let second = dir.path().join("second.png");
    let missing = dir.path().join("missing.png");
    fixture(&first, false);
    fixture(&second, false);
    let (mut app, ctx) = app_with(&first);
    app.directory_path = Some(dir.path().to_path_buf());
    app.requested_path = Some(first.clone());
    app.siblings = vec![first, second.clone(), missing.clone()];
    let generation = app.generation;
    app.select_image(0);
    assert_eq!(app.generation, generation);
    app.select_image(1);
    let generation = app.generation;
    let cancel = app.load_cancel.clone();
    for _ in 0..10 {
        app.select_image(1);
    }
    assert_eq!(app.generation, generation);
    assert!(cancel.check().is_ok());
    wait(&mut app, &ctx);
    assert_eq!(app.loaded.as_ref().unwrap().path, second);
    app.siblings = vec![second, missing.clone()];
    app.select_image(1);
    wait(&mut app, &ctx);
    assert!(app.error.is_some());
    let generation = app.generation;
    app.select_image(1);
    assert_eq!(app.generation, generation + 1);
    assert_eq!(app.requested_path.as_ref(), Some(&missing));
}
#[test]
fn rotation_shortcuts_cycle_and_undo_without_touching_source() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rotate.png");
    let image = image::RgbaImage::from_fn(7, 3, |x, y| {
        image::Rgba([
            (x * 23) as u8,
            (y * 51) as u8,
            (x + y) as u8,
            if x == 0 { 0 } else { 255 },
        ])
    });
    image.save(&path).unwrap();
    let original_bytes = std::fs::read(&path).unwrap();
    let (mut app, ctx) = app_with(&path);
    let original = app.pixels.as_ref().unwrap().as_raw().clone();
    for _ in 0..4 {
        pointer_ui(
            &mut app,
            &ctx,
            vec![egui::Event::Key {
                key: egui::Key::R,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        wait(&mut app, &ctx);
        pointer_ui(
            &mut app,
            &ctx,
            vec![egui::Event::Key {
                key: egui::Key::R,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
    }
    assert_eq!(app.dimensions(), [7, 3]);
    assert_eq!(app.pixels.as_ref().unwrap().as_raw(), &original);
    assert!(app.edited);
    app.undo_edit(&ctx);
    assert_eq!(app.dimensions(), [3, 7]);
    assert_eq!(std::fs::read(path).unwrap(), original_bytes);
}
#[test]
fn canvas_settings_never_change_pixels_or_export_matte() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("alpha.png");
    fixture(&source, false);
    let (mut app, ctx) = app_with(&source);
    let original = app.pixels.as_ref().unwrap().as_raw().clone();
    let matte = app.matte;
    let mut exports = Vec::new();
    let mut jpeg_exports = Vec::new();
    for (index, background) in CanvasBackground::ALL.into_iter().enumerate() {
        app.preferences.background = background;
        pointer_ui(&mut app, &ctx, vec![]);
        assert_eq!(app.pixels.as_ref().unwrap().as_raw(), &original);
        assert_eq!(app.matte, matte);
        let destination = dir.path().join(format!("background-{index}.png"));
        export::save_new(
            app.pixels.as_ref().unwrap(),
            &source,
            &ExportOptions {
                destination: destination.clone(),
                format: ExportFormat::Png,
                quality: 92,
                matte,
            },
            &Cancellation::default(),
        )
        .unwrap();
        exports.push(image::open(destination).unwrap().to_rgba8());
        let jpeg_destination = dir.path().join(format!("background-{index}.jpg"));
        export::save_new(
            app.pixels.as_ref().unwrap(),
            &source,
            &ExportOptions {
                destination: jpeg_destination.clone(),
                format: ExportFormat::Jpeg,
                quality: 92,
                matte,
            },
            &Cancellation::default(),
        )
        .unwrap();
        jpeg_exports.push(image::open(jpeg_destination).unwrap().to_rgb8());
    }
    assert!(exports.iter().all(|image| image.as_raw() == &original));
    assert!(exports.windows(2).all(|p| p[0] == p[1]));
    assert!(jpeg_exports.windows(2).all(|p| p[0] == p[1]));
}
#[test]
fn modal_blocks_rotation_and_directory_navigation() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("a.png");
    fixture(&source, false);
    let second = dir.path().join("b.png");
    fixture(&second, false);
    let (mut app, ctx) = app_with(&source);
    let generation = app.generation;
    app.siblings = vec![source, second];
    app.export_dialog = true;
    pointer_ui(
        &mut app,
        &ctx,
        vec![
            egui::Event::Key {
                key: egui::Key::R,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::Key {
                key: egui::Key::End,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    assert!(app.work.is_none());
    assert_eq!(app.generation, generation);
}
#[test]
fn thumbnails_old_directory_work_cannot_enter_new_cache() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("first");
    let second = dir.path().join("second");
    std::fs::create_dir_all(&first).unwrap();
    std::fs::create_dir_all(&second).unwrap();
    let old = first.join("a.png");
    let new = second.join("b.png");
    fixture(&old, false);
    fixture(&new, false);
    let (mut app, ctx) = app_with(&old);
    app.prepare_browser(&old);
    app.thumbnail_busy = Some((0, old.clone()));
    app.accept_thumbnail(
        browsing::Response {
            generation: 0,
            path: old.clone(),
            result: Ok(image::RgbaImage::new(8, 8)),
        },
        &ctx,
    );
    assert_eq!(app.thumbnail_cache.len(), 1);
    app.thumbnail_sequence += 1;
    app.thumbnail_busy = Some((app.thumbnail_sequence, old.clone()));
    app.thumbnail_worker.request(BrowserRequest {
        generation: app.thumbnail_sequence,
        path: old,
        cancel: Cancellation::default(),
    });
    app.open(new.clone());
    wait(&mut app, &ctx);
    for _ in 0..40 {
        app.poll_browser(&ctx);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(app.thumbnail_cache.is_empty());
    assert_eq!(app.loaded.as_ref().unwrap().path, new);
    assert!(
        app.siblings
            .iter()
            .all(|p| p.parent() == Some(second.as_path()))
    );
}
#[test]
fn same_directory_navigation_keeps_thumbnails_until_explicit_refresh() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("first.png");
    let second = dir.path().join("second.png");
    fixture(&first, false);
    fixture(&second, false);
    let (mut app, ctx) = app_with(&first);
    app.prepare_browser(&first);
    app.thumbnail_busy = Some((1, first.clone()));
    app.accept_thumbnail(
        browsing::Response {
            generation: 1,
            path: first.clone(),
            result: Ok(image::RgbaImage::new(8, 8)),
        },
        &ctx,
    );
    let texture = app.thumbnail_cache[0].texture.as_ref().unwrap().id();
    app.thumbnail_busy = Some((2, second.clone()));
    app.accept_thumbnail(
        browsing::Response {
            generation: 2,
            path: second.clone(),
            result: Ok(image::RgbaImage::new(8, 8)),
        },
        &ctx,
    );
    assert_eq!(app.thumbnail_cache.len(), 2);
    let second_texture = app.thumbnail_cache[1].texture.as_ref().unwrap().id();
    for path in [&second, &first, &second] {
        app.open(path.clone());
        assert_eq!(app.thumbnail_cache.len(), 2);
        assert!(
            app.thumbnail_cache
                .iter()
                .find(|entry| &entry.path == path)
                .unwrap()
                .retry_after
                .is_some()
        );
        assert!(
            app.thumbnail_cache
                .iter()
                .all(|entry| entry.texture.is_some())
        );
        wait(&mut app, &ctx);
        assert_eq!(&app.loaded.as_ref().unwrap().path, path);
    }
    assert_eq!(
        app.thumbnail_cache[0].texture.as_ref().unwrap().id(),
        texture
    );
    assert_eq!(
        app.thumbnail_cache[1].texture.as_ref().unwrap().id(),
        second_texture
    );
    image::RgbaImage::from_pixel(7, 5, image::Rgba([1, 2, 3, 255]))
        .save(&second)
        .unwrap();
    app.open(second.clone());
    assert_eq!(app.thumbnail_cache.len(), 2);
    assert_eq!(app.thumbnail_cache[0].path, first);
    assert_eq!(
        app.thumbnail_cache[0].texture.as_ref().unwrap().id(),
        texture
    );
    wait(&mut app, &ctx);
    assert_eq!(app.loaded.as_ref().unwrap().path, second);
    assert_eq!(app.dimensions(), [7, 5]);
    assert_eq!(
        app.thumbnail_cache[1].texture.as_ref().unwrap().id(),
        second_texture
    );
    app.thumbnail_busy = Some((3, second.clone()));
    app.accept_thumbnail(
        browsing::Response {
            generation: 3,
            path: second.clone(),
            result: Err(ToolError::ResourceBusy("temporary fixture".into())),
        },
        &ctx,
    );
    let entry = app
        .thumbnail_cache
        .iter()
        .find(|entry| entry.path == second)
        .unwrap();
    assert_eq!(entry.texture.as_ref().unwrap().id(), second_texture);
    assert!(entry.retry_after.is_some());
    app.thumbnail_busy = Some((4, second.clone()));
    app.accept_thumbnail(
        browsing::Response {
            generation: 4,
            path: second.clone(),
            result: browsing::thumbnail(&second, &Cancellation::default()),
        },
        &ctx,
    );
    let entry = app
        .thumbnail_cache
        .iter()
        .find(|entry| entry.path == second)
        .unwrap();
    assert_ne!(entry.texture.as_ref().unwrap().id(), second_texture);
    assert_eq!(entry.texture.as_ref().unwrap().size(), [7, 5]);
    assert!(entry.retry_after.is_none());

    let generation = app.directory_generation;
    app.refresh_browser();
    assert!(app.thumbnail_cache.is_empty() && app.thumbnail_busy.is_none());
    assert_eq!(app.directory_generation, generation + 1);
    assert!(app.directory_scanning);
}
#[test]
fn thumbnail_cache_is_bounded_and_cancelled_or_stale_replies_do_not_poison_it() {
    let ctx = egui::Context::default();
    let mut app = ImageApp::from_context(ctx.clone(), "headless".into(), None, None);
    for index in 0..100u64 {
        let path = PathBuf::from(format!("{index}.png"));
        app.frames = index;
        app.thumbnail_busy = Some((index, path.clone()));
        app.accept_thumbnail(
            browsing::Response {
                generation: index,
                path,
                result: Ok(image::RgbaImage::new(96, 96)),
            },
            &ctx,
        );
        assert!(app.thumbnail_cache.len() <= browsing::THUMBNAIL_CACHE_ENTRIES);
    }
    assert_eq!(app.thumbnail_cache.len(), 48);
    assert!(app.thumbnail_cache.iter().all(|entry| {
        entry
            .path
            .file_stem()
            .unwrap()
            .to_string_lossy()
            .parse::<u64>()
            .unwrap()
            >= 52
    }));
    let current = PathBuf::from("current.png");
    app.thumbnail_busy = Some((102, current.clone()));
    app.accept_thumbnail(
        browsing::Response {
            generation: 101,
            path: current.clone(),
            result: Ok(image::RgbaImage::new(96, 96)),
        },
        &ctx,
    );
    assert_eq!(app.thumbnail_busy.as_ref().unwrap().0, 102);
    app.accept_thumbnail(
        browsing::Response {
            generation: 102,
            path: current.clone(),
            result: Err(ToolError::Cancelled),
        },
        &ctx,
    );
    assert!(
        !app.thumbnail_cache
            .iter()
            .any(|entry| entry.path == current)
    );
    assert!(app.thumbnail_busy.is_none());
}
#[test]
fn failed_cross_directory_open_retains_attempted_selection_and_marks_old_canvas() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.png");
    fixture(&source, false);
    let (mut app, ctx) = app_with(&source);
    let missing = dir.path().join("other/missing.png");
    app.open(missing.clone());
    wait(&mut app, &ctx);
    assert!(app.error.is_some());
    assert_eq!(app.requested_path.as_ref(), Some(&missing));
    assert_eq!(app.directory_path.as_ref(), Some(&dir.path().join("other")));
    assert_eq!(app.loaded.as_ref().unwrap().path, source);
}
#[test]
fn same_directory_open_outside_cap_and_late_listing_keep_current_item() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("current.png");
    fixture(&source, false);
    let (mut app, ctx) = app_with(&source);
    app.directory_worker.cancel();
    app.siblings = (0..browsing::MAX_DIRECTORY_IMAGES)
        .map(|i| dir.path().join(format!("{i:05}.png")))
        .collect();
    app.prepare_browser(&source);
    assert_eq!(app.siblings[app.position], source);
    assert!(app.siblings.len() <= browsing::MAX_DIRECTORY_IMAGES);
    // The same merge used by a late capped listing must keep the latest selection.
    let incoming = (0..browsing::MAX_DIRECTORY_IMAGES)
        .map(|i| dir.path().join(format!("{i:05}.png")))
        .collect();
    app.siblings =
        browsing::ensure_current(incoming, app.requested_path.as_ref().unwrap()).unwrap();
    app.position = app
        .siblings
        .iter()
        .position(|p| p == app.requested_path.as_ref().unwrap())
        .unwrap();
    assert_eq!(app.siblings[app.position], source);
    pointer_ui(&mut app, &ctx, vec![]);
}
#[test]
fn thumbnail_busy_failure_has_a_bounded_retry_and_success_clears_it() {
    let ctx = egui::Context::default();
    let mut app = ImageApp::from_context(ctx.clone(), "headless".into(), None, None);
    let path = PathBuf::from("busy.png");
    for id in 1..=3 {
        app.thumbnail_busy = Some((id, path.clone()));
        app.accept_thumbnail(
            browsing::Response {
                generation: id,
                path: path.clone(),
                result: Err(ToolError::ResourceBusy("temporary fixture".into())),
            },
            &ctx,
        );
        let entry = app.thumbnail_cache.iter().find(|e| e.path == path).unwrap();
        assert_eq!(entry.retry_attempts, id as u8);
        assert_eq!(entry.retry_after.is_some(), id < 3);
    }
    app.thumbnail_busy = Some((4, path.clone()));
    app.accept_thumbnail(
        browsing::Response {
            generation: 4,
            path: path.clone(),
            result: Ok(image::RgbaImage::new(8, 8)),
        },
        &ctx,
    );
    let entry = app.thumbnail_cache.iter().find(|e| e.path == path).unwrap();
    assert!(entry.texture.is_some());
    assert!(entry.retry_after.is_none());
    assert_eq!(entry.retry_attempts, 0);
}
#[test]
fn switching_to_invalid_icc_closes_and_rejects_old_export_intent() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("A.png");
    let b = dir.path().join("B.png");
    fixture(&a, false);
    fixture(&b, true);
    let (mut app, ctx) = app_with(&a);
    app.begin_export();
    assert!(app.export_dialog);
    app.open(b);
    assert!(!app.export_dialog);
    assert!(app.export_generation.is_none());
    wait(&mut app, &ctx);
    assert!(!app.loaded.as_ref().unwrap().color_managed);
    app.export_dialog = true;
    app.export_generation = Some(app.generation);
    app.export_name = dir.path().join("forbidden.png").to_string_lossy().into();
    app.start_export(&ctx);
    assert!(app.work.is_none());
    assert!(app.error.is_some());
    assert!(!dir.path().join("forbidden.png").exists());
}
#[test]
fn edit_replacement_invalidates_export_and_late_generation_cannot_replace_pixels() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("A.png");
    fixture(&a, false);
    let (mut app, ctx) = app_with(&a);
    app.begin_export();
    app.start_edit(EditOp::Rotate90, &ctx);
    assert!(!app.export_dialog);
    wait(&mut app, &ctx);
    assert_eq!(app.dimensions(), [3, 4]);
    let (tx, rx) = mpsc::sync_channel(1);
    app.work = Some(Work {
        generation: app.generation.wrapping_sub(1),
        cancel: Cancellation::default(),
        receiver: rx,
        export_thread: None,
    });
    tx.send(WorkResult::Edited(Ok(
        light_image_tool::memory::Pixels::from_image(image::RgbaImage::new(1, 1)).unwrap(),
    )))
    .unwrap();
    app.poll(&ctx);
    assert_eq!(app.dimensions(), [3, 4]);
}
#[test]
fn panic_and_disconnected_worker_recover_for_the_next_operation() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("A.png");
    fixture(&a, false);
    let (mut app, ctx) = app_with(&a);
    let caught: light_image_tool::Result<PathBuf> =
        protected(|| panic!("injected encoder panic"), "test panic");
    assert!(caught.is_err());
    let (tx, rx) = mpsc::sync_channel(1);
    app.work = Some(Work {
        generation: app.generation,
        cancel: Cancellation::default(),
        receiver: rx,
        export_thread: None,
    });
    drop(tx);
    app.poll(&ctx);
    assert!(app.work.is_none());
    assert!(app.error.is_some());
    app.start_edit(EditOp::Rotate90, &ctx);
    wait(&mut app, &ctx);
    assert_eq!(app.dimensions(), [3, 4]);
}
#[test]
fn jpeg_preview_follows_quality_for_opaque_images() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("opaque.png");
    image::RgbaImage::from_fn(128, 96, |x, y| {
        image::Rgba([(x * 19) as u8, (y * 97) as u8, (x * y) as u8, 255])
    })
    .save(&path)
    .unwrap();
    let (mut app, ctx) = app_with(&path);
    app.format = ExportFormat::Jpeg;
    app.current_has_alpha = false;
    app.quality = 12;
    app.begin_export();
    app.update_preview(&ctx);
    wait(&mut app, &ctx);
    let first = app
        .preview_texture
        .as_ref()
        .expect("opaque JPEG preview")
        .id();
    app.quality = 95;
    app.update_preview(&ctx);
    wait(&mut app, &ctx);
    assert_ne!(app.preview_texture.as_ref().unwrap().id(), first);
    assert!(app.error.is_none(), "{:?}", app.error);
}
#[test]
fn jpeg_preview_does_not_rebuild_canvas_and_uses_current_matte() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("A.png");
    fixture(&a, false);
    let (mut app, ctx) = app_with(&a);
    app.refresh_texture(&ctx);
    let ids: Vec<_> = app.tiles.iter().map(|t| t.texture.id()).collect();
    app.format = ExportFormat::Jpeg;
    app.begin_export();
    app.update_preview(&ctx);
    app.matte = [10, 20, 30];
    app.update_preview(&ctx);
    wait(&mut app, &ctx);
    app.update_preview(&ctx);
    wait(&mut app, &ctx);
    assert_eq!(app.preview_key.unwrap().matte, [10, 20, 30]);
    assert!(app.preview_texture.is_some());
    assert_eq!(
        ids,
        app.tiles.iter().map(|t| t.texture.id()).collect::<Vec<_>>()
    );
}
fn raw_ui(
    app: &mut ImageApp,
    ctx: &egui::Context,
    key: Option<egui::Key>,
    modifiers: egui::Modifiers,
) {
    let mut input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1180.0, 780.0))),
        focused: true,
        ..Default::default()
    };
    input.events.push(egui::Event::ModifiersChanged(modifiers));
    if let Some(key) = key {
        input.events.push(egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers,
        });
        input.events.push(egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: false,
            repeat: false,
            modifiers,
        });
    }
    let mut frame = eframe::Frame::_new_kittest();
    let mut output = ctx.run_ui(input, |ui| {
        app.poll(ctx);
        eframe::App::ui(app, ui, &mut frame);
    });
    output.textures_delta.clear(); // Headless test intentionally does not upload textures.
}
fn pointer_ui(app: &mut ImageApp, ctx: &egui::Context, events: Vec<egui::Event>) {
    pointer_ui_size(app, ctx, events, Vec2::new(1180.0, 780.0));
}
fn pointer_ui_size(app: &mut ImageApp, ctx: &egui::Context, events: Vec<egui::Event>, size: Vec2) {
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
        focused: true,
        events,
        ..Default::default()
    };
    let mut frame = eframe::Frame::_new_kittest();
    let mut output = ctx.run_ui(input, |ui| {
        app.poll(ctx);
        eframe::App::ui(app, ui, &mut frame);
    });
    output.textures_delta.clear();
}
fn drag(
    app: &mut ImageApp,
    ctx: &egui::Context,
    start: Pos2,
    end: Pos2,
    button: egui::PointerButton,
) {
    pointer_ui(
        app,
        ctx,
        vec![
            egui::Event::PointerMoved(start),
            egui::Event::PointerButton {
                pos: start,
                button,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    pointer_ui(app, ctx, vec![egui::Event::PointerMoved(end)]);
    pointer_ui(
        app,
        ctx,
        vec![egui::Event::PointerButton {
            pos: end,
            button,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
}
#[test]
fn canvas_secondary_drag_pans_without_opening_context_menu_or_changing_crop() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("secondary-drag.png");
    fixture(&path, false);
    let (mut app, ctx) = app_with(&path);
    app.refresh_texture(&ctx);
    app.editing = true;
    app.crop_selecting = true;
    app.crop = [1, 1, 2, 2];
    let crop = app.crop;
    pointer_ui(&mut app, &ctx, vec![]);
    let start = app.canvas_viewport.unwrap().center();
    drag(
        &mut app,
        &ctx,
        start,
        start + Vec2::new(40.0, 30.0),
        egui::PointerButton::Secondary,
    );
    assert_eq!(app.pan, Vec2::new(40.0, 30.0));
    assert_eq!(app.crop, crop);
    assert!(!egui::Popup::is_any_open(&ctx));
    assert!(!app.edited && app.work.is_none());
}
#[test]
fn canvas_secondary_click_opens_context_menu_and_escape_keeps_crop_tool() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("secondary-click.png");
    fixture(&path, false);
    let (mut app, ctx) = app_with(&path);
    app.refresh_texture(&ctx);
    app.editing = true;
    app.crop_selecting = true;
    app.crop = [1, 1, 2, 2];
    pointer_ui(&mut app, &ctx, vec![]);
    let pos = app.canvas_viewport.unwrap().center();
    for pressed in [true, false] {
        pointer_ui(
            &mut app,
            &ctx,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Secondary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
    assert!(egui::Popup::is_any_open(&ctx));
    assert_eq!(app.pan, Vec2::ZERO);
    assert_eq!(app.crop, [1, 1, 2, 2]);
    raw_ui(
        &mut app,
        &ctx,
        Some(egui::Key::Escape),
        egui::Modifiers::NONE,
    );
    assert!(!egui::Popup::is_any_open(&ctx));
    assert!(app.editing && app.crop_selecting);
}
#[test]
fn unfocused_main_window_does_not_dispatch_edit_shortcuts() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("unfocused.png");
    fixture(&path, false);
    let (mut app, ctx) = app_with(&path);
    let mut frame = eframe::Frame::_new_kittest();
    let mut output = ctx.run_ui(
        egui::RawInput {
            focused: false,
            events: vec![egui::Event::Key {
                key: egui::Key::R,
                physical_key: Some(egui::Key::R),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        },
        |ui| eframe::App::ui(&mut app, ui, &mut frame),
    );
    output.textures_delta.clear();
    assert!(app.work.is_none());
    assert!(!app.edited);
    assert_eq!(app.dimensions(), [4, 3]);
}
#[test]
fn title_name_double_click_opens_rename_and_escape_preserves_document() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("名称.png");
    fixture(&path, false);
    let (mut app, ctx) = app_with(&path);
    app.refresh_texture(&ctx);
    let pixels = app.pixels.clone().unwrap();
    let generation = app.generation;
    let size = Vec2::new(800.0, 550.0);
    pointer_ui_size(&mut app, &ctx, vec![], size);
    let name = app.title_name_rect.unwrap();
    assert!(name.right() < app.sticker_button_rect.unwrap().left());
    click_at(&mut app, &ctx, name.center(), size);
    click_at(&mut app, &ctx, name.center(), size);
    assert!(app.rename.is_open());
    assert!(!app.rename.is_busy());
    app.open(dir.path().join("other.png"));
    app.start_edit(EditOp::Rotate90, &ctx);
    app.begin_export();
    assert!(!app.loading && app.work.is_none() && !app.export_dialog);
    raw_ui(
        &mut app,
        &ctx,
        Some(egui::Key::Escape),
        egui::Modifiers::NONE,
    );
    assert!(!app.rename.blocks_document());
    assert_eq!(app.generation, generation);
    assert!(Arc::ptr_eq(app.pixels.as_ref().unwrap(), &pixels));
    assert_eq!(app.loaded.as_ref().unwrap().path, path);
    assert!(path.exists());
}

#[test]
fn rename_dialog_cancels_native_close_and_blocks_navigation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("original.png");
    fixture(&path, false);
    let (mut app, ctx) = app_with(&path);
    app.begin_rename();
    assert!(app.rename.is_open());
    let mut input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 550.0))),
        focused: true,
        ..Default::default()
    };
    input
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .events
        .push(egui::ViewportEvent::Close);
    let mut frame = eframe::Frame::_new_kittest();
    let mut output = ctx.run_ui(input, |ui| eframe::App::ui(&mut app, ui, &mut frame));
    assert!(
        output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .any(|c| matches!(c, egui::ViewportCommand::CancelClose))
    );
    output.textures_delta.clear();
    assert!(!app.update_normal_exit && !app.close_approved);
    assert!(app.pending_intent.is_none());
    app.open_now(dir.path().join("other.png"));
    assert!(!app.loading);
    assert_eq!(app.loaded.as_ref().unwrap().path, path);
}

#[test]
fn small_titlebar_fits_narrow_window_and_edges_send_native_resize() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir
        .path()
        .join("很长的文件名称用于验证窄窗口不会盖住右上角按钮.png");
    fixture(&path, false);
    let (mut app, ctx) = app_with(&path);
    app.refresh_texture(&ctx);
    let size = Vec2::new(360.0, 400.0);
    pointer_ui_size(&mut app, &ctx, vec![], size);
    let name = app.title_name_rect.unwrap();
    let pin = app.sticker_button_rect.unwrap();
    assert!(name.right() < pin.left());
    assert!(pin.right() < size.x - 3.0 * chrome_ui::BUTTON);
    let at = Pos2::new(1.0, 1.0);
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
        focused: true,
        events: vec![
            egui::Event::PointerMoved(at),
            egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ],
        ..Default::default()
    };
    let mut frame = eframe::Frame::_new_kittest();
    let mut output = ctx.run_ui(input, |ui| eframe::App::ui(&mut app, ui, &mut frame));
    assert!(
        output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .any(|c| matches!(
                c,
                egui::ViewportCommand::BeginResize(egui::viewport::ResizeDirection::NorthWest)
            ))
    );
    output.textures_delta.clear();
}

#[test]
fn small_pin_button_creates_snapshot_and_keeps_main_navigation_available() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("pin-first.png");
    let second = dir.path().join("pin-second.png");
    fixture(&first, false);
    image::RgbaImage::from_pixel(4, 3, image::Rgba([10, 20, 200, 255]))
        .save(&second)
        .unwrap();
    let (mut app, ctx) = app_with(&first);
    ctx.set_embed_viewports(false);
    app.refresh_texture(&ctx);
    app.siblings = vec![first, second.clone()];
    app.ai_sync_scope();
    let size = Vec2::new(800.0, 550.0);
    pointer_ui_size(&mut app, &ctx, vec![], size);
    let pin = app.sticker_button_rect.unwrap();
    assert_eq!(pin.size(), Vec2::splat(chrome_ui::BUTTON));
    assert!(pin.bottom() <= chrome_ui::HEIGHT);
    assert!(!app.canvas_viewport.unwrap().intersects(pin));
    click_at(&mut app, &ctx, pin.center(), size);
    assert_eq!(app.stickers.count(), 1);
    raw_ui(
        &mut app,
        &ctx,
        Some(egui::Key::ArrowRight),
        egui::Modifiers::NONE,
    );
    wait(&mut app, &ctx);
    assert_eq!(app.loaded.as_ref().unwrap().path, second);
    assert_eq!(app.stickers.count(), 1);
}
#[test]
fn open_context_menu_blocks_canvas_drag_and_f10_switches_to_more() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("context-overlay.png");
    image::RgbaImage::from_pixel(600, 400, image::Rgba([30, 50, 70, 200]))
        .save(&path)
        .unwrap();
    let (mut app, ctx) = app_with(&path);
    app.refresh_texture(&ctx);
    app.editing = true;
    app.crop_selecting = true;
    app.crop = [20, 20, 200, 150];
    pointer_ui(&mut app, &ctx, vec![]);
    let at = app.canvas_viewport.unwrap().right_top() + Vec2::new(-100.0, 100.0);
    let open = |app: &mut ImageApp| {
        for pressed in [true, false] {
            pointer_ui(
                app,
                &ctx,
                vec![
                    egui::Event::PointerMoved(at),
                    egui::Event::PointerButton {
                        pos: at,
                        button: egui::PointerButton::Secondary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        assert!(egui::Popup::is_any_open(&ctx));
    };
    open(&mut app);
    let start = app.canvas_image_rect.unwrap().left_top() + Vec2::splat(40.0);
    drag(
        &mut app,
        &ctx,
        start,
        start + Vec2::new(60.0, 40.0),
        egui::PointerButton::Primary,
    );
    assert_eq!(app.crop, [20, 20, 200, 150]);
    assert_eq!(app.pan, Vec2::ZERO);
    assert!(app.crop_anchor.is_none() && app.work.is_none());
    if !egui::Popup::is_any_open(&ctx) {
        open(&mut app);
    }
    raw_ui(&mut app, &ctx, Some(egui::Key::F10), egui::Modifiers::NONE);
    assert!(app.more_open);
    assert!(!egui::Popup::is_any_open(&ctx));
}
#[test]
fn minimum_window_crop_confirmation_is_visible_and_clicks_shared_pipeline() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("original.png");
    image::RgbaImage::from_pixel(100, 80, image::Rgba([80, 90, 100, 128]))
        .save(&path)
        .unwrap();
    let original = std::fs::read(&path).unwrap();
    let (mut app, ctx) = app_with(&path);
    app.refresh_texture(&ctx);
    app.editing = true;
    app.crop_selecting = true;
    app.crop = [25, 20, 50, 40];
    let size = Vec2::new(800.0, 550.0);
    pointer_ui_size(&mut app, &ctx, vec![], size);
    pointer_ui_size(&mut app, &ctx, vec![], size);
    let rect = app.crop_apply_rect.unwrap();
    assert!(
        Rect::from_min_size(Pos2::ZERO, size).contains_rect(rect),
        "{rect:?}"
    );
    assert!(rect.min.y > 350.0 && rect.max.y < size.y - 8.0, "{rect:?}");
    for pressed in [true, false] {
        pointer_ui_size(
            &mut app,
            &ctx,
            vec![
                egui::Event::PointerMoved(rect.center()),
                egui::Event::PointerButton {
                    pos: rect.center(),
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            size,
        );
    }
    wait(&mut app, &ctx);
    assert_eq!(app.dimensions(), [50, 40]);
    assert!(app.edited && !app.crop_selecting);
    assert_eq!(std::fs::read(&path).unwrap(), original);
}
#[test]
fn raw_pointer_crop_selects_without_panning_and_secondary_drag_pans() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("A.png");
    image::RgbaImage::from_pixel(100, 80, image::Rgba([80, 90, 100, 128]))
        .save(&a)
        .unwrap();
    let (mut app, ctx) = app_with(&a);
    app.refresh_texture(&ctx);
    app.editing = true;
    app.crop_selecting = true;
    pointer_ui(&mut app, &ctx, vec![]);
    let rect = app.canvas_image_rect.unwrap();
    let start = rect.min + rect.size() * Vec2::splat(0.25);
    let end = rect.min + rect.size() * Vec2::splat(0.75);
    let pan = app.pan;
    drag(&mut app, &ctx, start, end, egui::PointerButton::Primary);
    assert_eq!(app.crop, [25, 20, 50, 40]);
    assert_eq!(app.pan, pan);
    assert!(app.crop_anchor.is_none());
    let crop = app.crop;
    drag(
        &mut app,
        &ctx,
        end,
        end + Vec2::new(20.0, 10.0),
        egui::PointerButton::Secondary,
    );
    assert_ne!(app.pan, pan);
    assert_eq!(app.crop, crop);
    assert!(app.crop_anchor.is_none());
    raw_ui(
        &mut app,
        &ctx,
        Some(egui::Key::Escape),
        egui::Modifiers::NONE,
    );
    assert!(!app.crop_selecting && app.editing);
}
#[test]
fn crop_apply_uses_shared_pipeline_and_switch_clears_pending_drag() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("A.png");
    let b = dir.path().join("B.png");
    image::RgbaImage::from_pixel(100, 80, image::Rgba([80, 90, 100, 128]))
        .save(&a)
        .unwrap();
    fixture(&b, false);
    let bytes = std::fs::read(&a).unwrap();
    let (mut app, ctx) = app_with(&a);
    app.crop = [25, 20, 50, 40];
    app.crop_selecting = true;
    app.crop_anchor = Some([25.0, 20.0]);
    app.start_edit(
        EditOp::Crop {
            x: 25,
            y: 20,
            width: 50,
            height: 40,
        },
        &ctx,
    );
    wait(&mut app, &ctx);
    assert_eq!(app.dimensions(), [50, 40]);
    assert!(!app.crop_selecting && app.crop_anchor.is_none());
    assert!(app.edited);
    assert_eq!(std::fs::read(&a).unwrap(), bytes);
    assert_eq!(app.loaded.as_ref().unwrap().pixels.dimensions(), (100, 80));
    app.crop_selecting = true;
    app.crop_anchor = Some([1.0, 1.0]);
    app.open(b.clone());
    assert_eq!(app.pending_intent, Some(PendingIntent::Open(b.clone())));
    assert!(app.edited && app.crop_selecting);
    app.resolve_pending_choice(2, &ctx);
    assert!(!app.crop_selecting && app.crop_anchor.is_none());
    wait(&mut app, &ctx);
    assert_eq!(app.loaded.as_ref().unwrap().path, b);
    assert_eq!(app.dimensions(), [4, 3]);
}
#[test]
fn raw_keyboard_text_focus_does_not_navigate_and_escape_closes_export() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("A.png");
    let b = dir.path().join("B.png");
    fixture(&a, false);
    fixture(&b, false);
    let (mut app, ctx) = app_with(&a);
    app.siblings = vec![a.clone(), b.clone()];
    raw_ui(&mut app, &ctx, None, egui::Modifiers::NONE);
    raw_ui(
        &mut app,
        &ctx,
        Some(egui::Key::S),
        egui::Modifiers {
            ctrl: true,
            command: true,
            shift: true,
            ..Default::default()
        },
    );
    assert!(app.export_dialog);
    raw_ui(&mut app, &ctx, None, egui::Modifiers::NONE);
    ctx.memory_mut(|m| m.request_focus(egui::Id::new("export-path-input")));
    assert!(ctx.egui_wants_keyboard_input());
    let generation = app.generation;
    raw_ui(
        &mut app,
        &ctx,
        Some(egui::Key::ArrowRight),
        egui::Modifiers::NONE,
    );
    assert_eq!(app.generation, generation);
    assert_eq!(app.loaded.as_ref().unwrap().path, a);
    raw_ui(
        &mut app,
        &ctx,
        Some(egui::Key::Escape),
        egui::Modifiers::NONE,
    );
    assert!(!app.export_dialog);
    assert!(app.export_generation.is_none());
    assert!(app.preview_texture.is_none());
    raw_ui(&mut app, &ctx, None, egui::Modifiers::NONE);
    raw_ui(
        &mut app,
        &ctx,
        Some(egui::Key::ArrowRight),
        egui::Modifiers::NONE,
    );
    wait(&mut app, &ctx);
    assert_eq!(app.loaded.as_ref().unwrap().path, b);
}
#[test]
fn dialog_geometry_keeps_actions_on_screen_across_ui_scales() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("示例图.png");
    fixture(&path, false);
    let (mut app, ctx) = app_with(&path);
    configure(&ctx);
    let mut problems = Vec::new();
    let mut check = |app: &mut ImageApp, id: &str| {
        for (width, height) in [
            (1180., 780.),
            (944., 624.),
            (590., 390.),
            (400., 275.),
            (360., 320.),
            (288., 256.),
        ] {
            let size = Vec2::new(width, height);
            let key = egui::Id::new(id).with("bounds");
            ctx.data_mut(|d| d.remove::<Rect>(key));
            for _ in 0..3 {
                pointer_ui_size(app, &ctx, vec![], size);
            }
            let rect = ctx
                .data(|d| d.get_temp::<Rect>(key))
                .unwrap_or_else(|| panic!("missing dialog {id}"));
            if !Rect::from_min_size(Pos2::ZERO, size)
                .expand(1.)
                .contains_rect(rect)
            {
                problems.push(format!("{id} at {size:?} overflowed: {rect:?}"));
            }
        }
    };
    app.path_dialog = true;
    check(&mut app, "open-local");
    app.path_dialog = false;
    app.begin_rename();
    check(&mut app, "rename-current-image");
    app.rename.cancel_dialog();
    app.error = Some("无法打开这个文件。".repeat(70));
    check(&mut app, "image-error");
    app.error = None;
    app.extract_dialog = true;
    check(&mut app, "extract-frame");
    app.extract_dialog = false;
    app.ai_view.confirm = Some(ai_ui::ClearRecords::Manual);
    check(&mut app, "ai-clear-confirmation");
    app.ai_view.confirm = None;
    app.pending_intent = Some(PendingIntent::Close);
    check(&mut app, "unsaved-image");
    app.pending_intent = None;
    app.settings_page = Some(settings_ui::Page::Appearance);
    check(&mut app, "viewer-settings");
    app.settings_page = None;
    app.begin_batch(&ctx);
    check(&mut app, "batch-images");
    app.batch = None;
    app.format = ExportFormat::Jpeg;
    app.current_has_alpha = true;
    app.begin_export();
    check(&mut app, "export-image");
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}
#[test]
fn close_request_and_error_do_not_stack_on_the_export_form() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("原图.png");
    fixture(&path, false);
    let (mut app, ctx) = app_with(&path);
    app.edited = true;
    app.begin_export();
    let draft = dir.path().join("保留这份草稿.png");
    app.export_draft.reset(&draft.to_string_lossy());
    app.request_intent(PendingIntent::Close, &ctx);
    app.error = Some("暂时无法读取文件".into());
    let mut check = |key, expected| {
        let dialogs = ["image-error", "unsaved-image", "export-image"];
        let bounds = |id: &str| egui::Id::new(id).with("bounds");
        for id in dialogs {
            ctx.data_mut(|data| data.remove::<Rect>(bounds(id)));
        }
        raw_ui(&mut app, &ctx, key, egui::Modifiers::NONE);
        let shown = dialogs
            .into_iter()
            .filter(|id| ctx.data(|data| data.get_temp::<Rect>(bounds(id)).is_some()))
            .collect::<Vec<_>>();
        assert_eq!(shown, [expected]);
    };
    check(None, "image-error");
    check(Some(egui::Key::Escape), "unsaved-image");
    check(Some(egui::Key::Escape), "export-image");
    assert!(app.pending_intent.is_none() && app.unsaved());
    assert_eq!(PathBuf::from(&app.export_name), draft);
    app.request_intent(PendingIntent::Close, &ctx);
    app.resolve_pending_choice(1, &ctx);
    raw_ui(&mut app, &ctx, None, egui::Modifiers::NONE);
    assert!(app.pending_export && app.export_dialog);
    assert_eq!(PathBuf::from(&app.export_name), draft);
}

#[test]
fn isolated_smoke_filters_desktop_events_before_automated_input() {
    #[derive(Debug)]
    struct SampleDrop(PathBuf);
    impl egui::DroppedFile for SampleDrop {
        fn path(&self) -> &std::path::Path {
            &self.0
        }
        fn bytes(&self) -> std::result::Result<Vec<u8>, String> {
            panic!("desktop drop must not be read")
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("image.png");
    fixture(&file, false);
    let (mut app, ctx) = app_with(&file);
    let mut input = egui::RawInput {
        focused: false,
        events: vec![egui::Event::Copy, egui::Event::Paste("sample".into())],
        dropped_files: vec![Arc::new(SampleDrop(file))],
        ..Default::default()
    };
    eframe::App::raw_input_hook(&mut app, &ctx, &mut input);
    assert_eq!(input.events.len(), 2);
    assert!(!input.focused);
    let mut smoke = Smoke::new(dir.path().to_path_buf(), 1., false);
    smoke.isolated_input = true;
    app.smoke = Some(smoke);
    eframe::App::raw_input_hook(&mut app, &ctx, &mut input);
    assert!(input.events.is_empty() && input.dropped_files.is_empty());
    assert!(input.focused);
}
#[test]
fn raw_escape_closes_top_modal_before_editing_and_fullscreen() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("A.png");
    fixture(&a, false);
    let (mut app, ctx) = app_with(&a);
    app.editing = true;
    app.path_dialog = true;
    app.error = Some("test error".into());
    raw_ui(
        &mut app,
        &ctx,
        Some(egui::Key::Escape),
        egui::Modifiers::NONE,
    );
    assert!(app.error.is_none() && app.path_dialog && app.editing);
    raw_ui(
        &mut app,
        &ctx,
        Some(egui::Key::Escape),
        egui::Modifiers::NONE,
    );
    assert!(!app.path_dialog && app.editing);
    raw_ui(
        &mut app,
        &ctx,
        Some(egui::Key::Escape),
        egui::Modifiers::NONE,
    );
    assert!(!app.editing);
    app.fullscreen = true;
    raw_ui(
        &mut app,
        &ctx,
        Some(egui::Key::Escape),
        egui::Modifiers::NONE,
    );
    assert!(!app.fullscreen);
}
#[test]
fn idle_export_fields_elide_without_editing_the_file_or_directory() {
    let ctx = egui::Context::default();
    configure(&ctx);
    for (name, source) in [
        (
            "export-name-input",
            "非常长的文件名会在窄窗口被省略但不会被写入省略号",
        ),
        (
            "export-path-input",
            r"F:\工作\旅行照片\二〇二六年\未整理文件\山谷",
        ),
    ] {
        let mut value = source.to_owned();
        for editing in [false, true] {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                if editing {
                    ui.memory_mut(|m| m.request_focus(egui::Id::new(name)));
                }
                accessible_path_input(ui, &mut value, name, 148.);
            });
            output.textures_delta.clear();
            let galley = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(t) => Some(&t.galley),
                    _ => None,
                })
                .expect("visible field");
            if editing {
                assert_eq!(galley.text(), source);
                assert!(!galley.elided);
            } else if name == "export-path-input" {
                assert!(galley.text().starts_with(r"F:\…\") && galley.text().ends_with("山谷"));
            } else {
                assert!(galley.elided);
            }
            assert_eq!(value, source);
        }
    }
}
#[test]
fn accessible_path_set_value_is_scoped_bounded_and_ignores_closed_modal() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("A.png");
    fixture(&a, false);
    let (mut app, ctx) = app_with(&a);
    app.path_dialog = true;
    fn event(name: &str, value: String) -> egui::Event {
        egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::SetValue,
            target_tree: egui::accesskit::TreeId::ROOT,
            target_node: egui::Id::new(name).accesskit_id(),
            data: Some(egui::accesskit::ActionData::Value(value.into())),
        })
    }
    fn run(app: &mut ImageApp, ctx: &egui::Context, event: egui::Event) {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1180.0, 780.0))),
            events: vec![event],
            ..Default::default()
        };
        let mut frame = eframe::Frame::_new_kittest();
        let mut output = ctx.run_ui(input, |ui| eframe::App::ui(app, ui, &mut frame));
        output.textures_delta.clear();
    }
    let value = "D:\\素材\\中文图片.png";
    run(&mut app, &ctx, event("open-path-input", value.into()));
    assert_eq!(app.open_path, value);
    assert_eq!(app.loaded.as_ref().unwrap().path, a);
    run(&mut app, &ctx, event("other-widget", "wrong".into()));
    assert_eq!(app.open_path, value);
    run(&mut app, &ctx, event("open-path-input", "x".repeat(32768)));
    assert_eq!(app.open_path, value);
    app.path_dialog = false;
    run(&mut app, &ctx, event("open-path-input", "closed".into()));
    assert_eq!(app.open_path, value);
    assert!(!app.loading);
}
#[test]
#[cfg(windows)]
fn missing_primary_cjk_font_uses_real_system_fallback_and_has_chinese_glyphs() {
    let ctx = egui::Context::default();
    let missing = "C:\\Windows\\Fonts\\__light_image_qa_missing__.ttf";
    assert!(!std::path::Path::new(missing).exists());
    let selected =
        configure_with_font_candidates(&ctx, &[missing, "C:\\Windows\\Fonts\\simhei.ttf"]);
    assert_eq!(selected.as_deref(), Some("C:\\Windows\\Fonts\\simhei.ttf"));
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            assert!(ui.ctx().fonts_mut(|fonts| {
                fonts.has_glyphs(&egui::FontId::new(16.0, family), "裁剪编辑透明来源导出")
            }));
        }
        ui.label("裁剪编辑透明来源导出");
    });
    output.textures_delta.clear();
}
#[test]
fn queued_load_and_edit_successes_are_not_applied_after_same_generation_cancel() {
    let dir = tempfile::tempdir().unwrap();
    let original = dir.path().join("original.png");
    let replacement = dir.path().join("replacement.png");
    fixture(&original, false);
    image::RgbaImage::from_pixel(17, 13, image::Rgba([10, 20, 30, 255]))
        .save(&replacement)
        .unwrap();
    let (mut app, ctx) = app_with(&original);
    let before = std::fs::read(&original).unwrap();
    app.open(replacement);
    let started = Instant::now();
    let response = loop {
        if let Some(response) = app.loader.take_result() {
            break response;
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        std::thread::sleep(std::time::Duration::from_millis(1));
    };
    assert!(response.result.is_ok());
    assert_eq!(response.generation, app.generation);
    app.load_cancel.cancel();
    app.apply_load_response(response, &ctx);
    assert_eq!(app.dimensions(), [4, 3]);
    assert_eq!(app.loaded.as_ref().unwrap().path, original);
    assert!(!app.loading && app.error.is_none());
    let cancel = Cancellation::default();
    let (tx, receiver) = mpsc::sync_channel(1);
    app.work = Some(Work {
        generation: app.generation,
        cancel: cancel.clone(),
        receiver,
        export_thread: None,
    });
    tx.send(WorkResult::Edited(Ok(
        light_image_tool::memory::Pixels::from_image(image::RgbaImage::new(2, 2)).unwrap(),
    )))
    .unwrap();
    cancel.cancel();
    app.poll(&ctx);
    assert_eq!(app.dimensions(), [4, 3]);
    assert!(!app.edited && app.undo.is_empty() && app.work.is_none());
    assert_eq!(std::fs::read(&original).unwrap(), before);
}
#[test]
fn queued_published_export_is_successful_even_if_cancel_is_requested_before_ui_receives_it() {
    let dir = tempfile::tempdir().unwrap();
    let original = dir.path().join("original.png");
    fixture(&original, false);
    let (mut app, ctx) = app_with(&original);
    let destination = dir.path().join("copy.png");
    let cancel = Cancellation::default();
    let path = export::save_new(
        app.pixels.as_ref().unwrap(),
        &original,
        &ExportOptions {
            destination: destination.clone(),
            format: ExportFormat::Png,
            quality: 90,
            matte: [255; 3],
        },
        &cancel,
    )
    .unwrap();
    let (tx, receiver) = mpsc::sync_channel(1);
    app.work = Some(Work {
        generation: app.generation,
        cancel: cancel.clone(),
        receiver,
        export_thread: None,
    });
    tx.send(WorkResult::Exported(Ok(path))).unwrap();
    cancel.cancel();
    app.poll(&ctx);
    assert!(app.status.starts_with("已导出新副本"));
    assert!(app.error.is_none() && app.work.is_none());
    assert_eq!(
        image::open(&destination).unwrap().into_rgba8().as_raw(),
        app.pixels.as_ref().unwrap().as_raw()
    );
}
#[test]
fn queued_evidence_and_preview_successes_do_not_apply_or_cache_after_cancel() {
    let dir = tempfile::tempdir().unwrap();
    let original = dir.path().join("original.png");
    fixture(&original, false);
    let (mut app, ctx) = app_with(&original);
    let hash = app.loaded.as_ref().unwrap().source_sha256.clone();
    let cancel = Cancellation::default();
    let (tx, receiver) = mpsc::sync_channel(1);
    app.evidence_task = Some(ProvenanceTask {
        generation: app.generation,
        cancel: cancel.clone(),
        receiver,
        thread: None,
    });
    let mut report = EvidenceReport::incomplete(hash.clone(), "queued success");
    report.state = EvidenceState::NoCredential;
    tx.send(Ok(report)).unwrap();
    cancel.cancel();
    app.poll(&ctx);
    assert_eq!(app.evidence_stage, EvidenceStage::Cancelled);
    assert!(app.evidence_cache.get(&hash).is_none());
    app.export_dialog = true;
    let cancel = Cancellation::default();
    let (tx, receiver) = mpsc::sync_channel(1);
    app.preview_task = Some(PreviewTask {
        generation: app.generation,
        key: app.preview_key(),
        cancel: cancel.clone(),
        receiver,
        thread: None,
    });
    tx.send(Ok(light_image_tool::memory::Pixels::from_image(
        image::RgbaImage::new(2, 2),
    )
    .unwrap()))
        .unwrap();
    cancel.cancel();
    app.poll_preview(&ctx);
    assert!(app.preview_texture.is_none() && app.preview_key.is_none());
}
#[test]
fn loading_feedback_waits_for_threshold_and_resets_for_latest_request() {
    use std::time::Duration;
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("first.png");
    let second = dir.path().join("second.png");
    fixture(&first, false);
    fixture(&second, false);
    let (mut app, ctx) = app_with(&first);
    app.open(second);
    let started = app.load_started.unwrap();
    assert!(
        app.load_feedback(started + Duration::from_millis(199))
            .is_none()
    );
    assert!(
        app.load_feedback(started + Duration::from_millis(200))
            .unwrap()
            .starts_with("画面仍是上一张")
    );
    app.load_started = Some(started - Duration::from_secs(1));
    let previous = app.load_cancel.clone();
    app.open(first.clone());
    let restarted = app.load_started.unwrap();
    assert!(previous.check().is_err());
    assert!(
        app.load_feedback(restarted + Duration::from_millis(199))
            .is_none()
    );
    wait(&mut app, &ctx);
    assert!(
        app.load_started.is_none()
            && app
                .load_feedback(restarted + Duration::from_secs(1))
                .is_none()
    );

    let mut empty = ImageApp::from_context(ctx.clone(), "headless".into(), None, None);
    empty.open(first);
    let started = empty.load_started.unwrap();
    assert!(
        !empty
            .load_feedback(started + Duration::from_millis(200))
            .unwrap()
            .contains("上一张")
    );
    empty.load_cancel.cancel();
    empty.loader.cancel();
    wait(&mut empty, &ctx);
    assert!(empty.load_started.is_none());
}
#[test]
fn loading_feedback_uses_one_bottom_notice_and_failure_stays_immediate() {
    fn render(app: &mut ImageApp, ctx: &egui::Context) -> Vec<(String, Pos2)> {
        fn collect(shape: &egui::Shape, found: &mut Vec<(String, Pos2)>) {
            match shape {
                egui::Shape::Text(text) => {
                    found.push((text.galley.job.text.clone(), text.pos));
                }
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, found)),
                _ => {}
            }
        }
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1180.0, 780.0))),
            ..Default::default()
        };
        let mut frame = eframe::Frame::_new_kittest();
        let mut output = ctx.run_ui(input, |ui| eframe::App::ui(app, ui, &mut frame));
        output.textures_delta.clear();
        let mut found = Vec::new();
        for shape in output.shapes {
            collect(&shape.shape, &mut found);
        }
        found
    }
    use std::time::Duration;
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("first.png");
    let second = dir.path().join("second.png");
    fixture(&first, false);
    fixture(&second, false);
    let (mut app, ctx) = app_with(&first);
    configure(&ctx);
    app.refresh_texture(&ctx);
    app.open(second);
    app.load_started = Some(Instant::now() + Duration::from_secs(60));
    app.notice_until = Some(Instant::now() + Duration::from_secs(60));
    let early = render(&mut app, &ctx);
    assert!(
        !early
            .iter()
            .any(|(text, _)| text.contains("画面仍是上一张") || text.contains("正在打开"))
    );

    app.load_started = Some(Instant::now() - Duration::from_secs(1));
    let delayed = render(&mut app, &ctx);
    let notices: Vec<_> = delayed
        .iter()
        .filter(|(text, _)| text.contains("画面仍是上一张"))
        .collect();
    assert_eq!(notices.len(), 1);
    assert!(notices[0].1.y > app.canvas_viewport.unwrap().center().y);

    app.apply_load_response(
        light_image_tool::worker::LoadResponse {
            generation: app.generation,
            result: Err(ToolError::Invalid("fixture failure".into())),
            siblings: vec![],
        },
        &ctx,
    );
    assert!(app.error.is_some() && app.load_started.is_none());
    render(&mut app, &ctx);
    let failed = render(&mut app, &ctx);
    let marker = failed
        .iter()
        .find(|(text, _)| text == "打开失败；画面仍是上一张")
        .unwrap();
    assert!(marker.1.y < app.canvas_viewport.unwrap().center().y);
    assert!(failed.iter().any(|(text, _)| text == "fixture failure"));
}
#[test]
fn rapid_overlapping_requests_cancel_old_tokens_and_finish_with_latest_image() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("first.png");
    let final_path = dir.path().join("last.png");
    let invalid = dir.path().join("invalid.png");
    image::RgbaImage::from_pixel(512, 512, image::Rgba([80, 90, 100, 128]))
        .save(&first)
        .unwrap();
    image::RgbaImage::from_pixel(37, 23, image::Rgba([15, 25, 35, 255]))
        .save(&final_path)
        .unwrap();
    std::fs::write(&invalid, b"invalid image").unwrap();
    let first_bytes = std::fs::read(&first).unwrap();
    let final_bytes = std::fs::read(&final_path).unwrap();
    let baseline = light_image_tool::memory::in_use();
    {
        let (mut app, ctx) = app_with(&first);
        let mut prior = Vec::new();
        for index in 0..1000 {
            prior.push(app.load_cancel.clone());
            app.open(if index % 2 == 0 {
                first.clone()
            } else {
                final_path.clone()
            });
            assert!(
                light_image_tool::memory::in_use() <= light_image_tool::memory::OPERATION_BUDGET
            );
        }
        for cancel in prior {
            assert!(matches!(cancel.check(), Err(ToolError::Cancelled)));
        }
        let generation = app.generation;
        wait(&mut app, &ctx);
        assert_eq!(app.generation, generation);
        assert_eq!(app.loaded.as_ref().unwrap().path, final_path);
        assert_eq!(app.dimensions(), [37, 23]);
        assert_eq!(
            app.pixels.as_ref().unwrap().get_pixel(0, 0).0,
            [15, 25, 35, 255]
        );
        assert!(app.error.is_none());
        app.open(invalid);
        wait(&mut app, &ctx);
        assert!(app.error.is_some());
        app.open(final_path.clone());
        wait(&mut app, &ctx);
        assert!(app.error.is_none());
        assert_eq!(app.dimensions(), [37, 23]);
        assert_eq!(std::fs::read(&first).unwrap(), first_bytes);
        assert_eq!(std::fs::read(&final_path).unwrap(), final_bytes);
    }
    let started = Instant::now();
    while light_image_tool::memory::in_use() > baseline {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "owned allocation not released"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}
#[test]
fn renderer_unwind_waits_for_owned_export_temp_cleanup() {
    use std::{io::Write, time::Duration};
    for contents in [b"".as_slice(), b"partial JPEG".as_slice()] {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("original.png");
        fixture(&original, false);
        let original_bytes = std::fs::read(&original).unwrap();
        let existing = dir.path().join("completed.png");
        std::fs::write(&existing, &original_bytes).unwrap();
        let unrelated = dir.path().join(".light-image-export-unrelated.tmp");
        std::fs::write(&unrelated, b"not owned by this export").unwrap();
        let destination = dir.path().join("unfinished.jpg");
        let (mut app, _) = app_with(&original);
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let (cancel_tx, cancel_rx) = mpsc::sync_channel(1);
        let (release_tx, release_rx) = mpsc::sync_channel(1);
        let directory = dir.path().to_owned();
        app.work = Some(Work::spawn_export(app.generation, move |cancel| {
            let mut temp = tempfile::Builder::new()
                .prefix(".light-image-export-")
                .suffix(".tmp")
                .tempfile_in(directory)?;
            temp.write_all(contents)?;
            ready_tx.send(temp.path().to_owned()).unwrap();
            let started = Instant::now();
            while cancel.check().is_ok() {
                assert!(started.elapsed() < Duration::from_secs(5));
                std::thread::sleep(Duration::from_millis(1));
            }
            cancel_tx.send(()).unwrap();
            release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            // The temporary is still alive until this operation returns.
            Err(ToolError::Cancelled)
        }));
        let temporary = ready_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let (done_tx, done_rx) = mpsc::sync_channel(1);
        let shutdown = std::thread::spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                let _app = app;
                panic!("controlled renderer unwind while export owns a file");
            }));
            assert!(result.is_err());
            done_tx.send(()).unwrap();
        });
        cancel_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let early = done_rx.recv_timeout(Duration::from_millis(50));
        let temp_still_owned = temporary.exists();
        release_tx.send(()).unwrap();
        if early.is_err() {
            done_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        shutdown.join().unwrap();
        assert!(
            early.is_err(),
            "renderer boundary returned before export cleanup"
        );
        assert!(temp_still_owned);
        assert!(!temporary.exists());
        assert!(!destination.exists());
        assert_eq!(std::fs::read(&original).unwrap(), original_bytes);
        assert_eq!(std::fs::read(&existing).unwrap(), original_bytes);
        assert_eq!(
            std::fs::read(&unrelated).unwrap(),
            b"not owned by this export"
        );
    }
}
#[test]
fn normal_exit_joins_export_and_preserves_completed_publication() {
    use eframe::App;
    let dir = tempfile::tempdir().unwrap();
    let original = dir.path().join("original.png");
    fixture(&original, false);
    let (mut app, ctx) = app_with(&original);
    let output = dir.path().join("published.png");
    let pixels = app.pixels.clone().unwrap();
    let destination = output.clone();
    let (ready_tx, ready_rx) = mpsc::sync_channel(1);
    app.work = Some(Work::spawn_export(app.generation, move |cancel| {
        let result = export::save_new(
            &pixels,
            &original,
            &ExportOptions {
                destination,
                format: ExportFormat::Png,
                quality: 90,
                matte: [255; 3],
            },
            &cancel,
        );
        ready_tx.send(()).unwrap();
        result
    }));
    ready_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    // Even an unconsumed result must not block joining. No export worker may
    // acquire this UI lock when the application is closing.
    ctx.memory_mut(|_| app.on_exit());
    assert!(app.work.is_none());
    app.on_exit();
    drop(app);
    assert!(image::open(output).is_ok());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
}
#[test]
fn polling_completed_and_stale_exports_joins_the_file_owner() {
    for stale in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("original.png");
        fixture(&original, false);
        let (mut app, ctx) = app_with(&original);
        let cancel = Cancellation::default();
        let token = cancel.clone();
        let directory = dir.path().to_owned();
        let (tx, receiver) = mpsc::sync_channel(1);
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let worker = std::thread::spawn(move || {
            let temporary = tempfile::NamedTempFile::new_in(directory).unwrap();
            tx.try_send(WorkResult::Exported(Err(ToolError::Cancelled)))
                .unwrap();
            ready_tx.send(temporary.path().to_owned()).unwrap();
            let started = Instant::now();
            while token.check().is_ok() {
                assert!(started.elapsed() < std::time::Duration::from_secs(5));
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        });
        app.work = Some(Work {
            generation: if stale {
                app.generation.wrapping_sub(1)
            } else {
                app.generation
            },
            cancel,
            receiver,
            export_thread: Some(worker),
        });
        let temporary = ready_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        app.poll(&ctx);
        assert!(app.work.is_none());
        assert!(!temporary.exists());
    }
}
#[test]
fn export_thread_panic_is_joined_without_panicking_in_app_drop() {
    let dir = tempfile::tempdir().unwrap();
    let original = dir.path().join("original.png");
    fixture(&original, false);
    let (mut app, ctx) = app_with(&original);
    let directory = dir.path().to_owned();
    let (tx, receiver) = mpsc::sync_channel(1);
    let (ready_tx, ready_rx) = mpsc::sync_channel(1);
    let worker = std::thread::spawn(move || {
        let _tx = tx;
        let temporary = tempfile::NamedTempFile::new_in(directory).unwrap();
        ready_tx.send(temporary.path().to_owned()).unwrap();
        panic!("controlled unprotected export thread failure");
    });
    app.work = Some(Work {
        generation: app.generation,
        cancel: Cancellation::default(),
        receiver,
        export_thread: Some(worker),
    });
    let temporary = ready_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    let started = Instant::now();
    while !app
        .work
        .as_ref()
        .unwrap()
        .export_thread
        .as_ref()
        .unwrap()
        .is_finished()
    {
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        std::thread::yield_now();
    }
    app.poll(&ctx);
    assert!(app.work.is_none() && app.error.is_some());
    assert!(!temporary.exists());
    drop(app);
}
#[test]
fn renderer_unwind_cancels_all_background_tokens_without_on_exit() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("original.png");
    fixture(&path, false);
    let (mut app, _ctx) = app_with(&path);
    let load = app.load_cancel.clone();
    let work = Cancellation::default();
    let evidence = Cancellation::default();
    let preview = Cancellation::default();
    let (_tx, receiver) = mpsc::sync_channel(1);
    app.work = Some(Work {
        generation: app.generation,
        cancel: work.clone(),
        receiver,
        export_thread: None,
    });
    let (_tx, receiver) = mpsc::sync_channel(1);
    app.evidence_task = Some(ProvenanceTask {
        generation: app.generation,
        cancel: evidence.clone(),
        receiver,
        thread: None,
    });
    let (_tx, receiver) = mpsc::sync_channel(1);
    app.preview_task = Some(PreviewTask {
        generation: app.generation,
        key: app.preview_key(),
        cancel: preview.clone(),
        receiver,
        thread: None,
    });
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _app = app;
        panic!("controlled renderer unwind");
    }));
    assert!(result.is_err());
    for token in [load, work, evidence, preview] {
        assert!(matches!(token.check(), Err(ToolError::Cancelled)));
    }
    assert!(path.exists());
}
#[test]
fn source_task_failure_cancel_and_no_credential_are_distinct() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("A.png");
    fixture(&a, false);
    let (mut app, ctx) = app_with(&a);
    for (result, expected) in [
        (Err(ToolError::Cancelled), EvidenceStage::Cancelled),
        (
            Err(ToolError::Invalid("test worker error".into())),
            EvidenceStage::Failed,
        ),
    ] {
        let (tx, rx) = mpsc::sync_channel(1);
        app.evidence_stage = EvidenceStage::Running;
        app.evidence_task = Some(ProvenanceTask {
            generation: app.generation,
            cancel: Cancellation::default(),
            receiver: rx,
            thread: None,
        });
        tx.send(result).unwrap();
        app.poll(&ctx);
        assert_eq!(app.evidence_stage, expected);
        assert!(
            app.evidence_cache
                .get(&app.loaded.as_ref().unwrap().source_sha256)
                .is_none()
        );
    }
    let (tx, rx) = mpsc::sync_channel(1);
    app.evidence_task = Some(ProvenanceTask {
        generation: app.generation,
        cancel: Cancellation::default(),
        receiver: rx,
        thread: None,
    });
    drop(tx);
    app.poll(&ctx);
    assert_eq!(app.evidence_stage, EvidenceStage::Failed);
    assert_eq!(
        evidence_check_label(&EvidenceState::NoCredential, &CheckState::NotChecked),
        "不适用（未发现凭证）"
    );
    assert_eq!(
        evidence_check_label(&EvidenceState::Signed, &CheckState::NotChecked),
        "未核验"
    );
    assert_eq!(
        evidence_check_label(&EvidenceState::Signed, &CheckState::Failed),
        "失败"
    );
    assert_ne!(
        evidence_stage_label(EvidenceStage::Cancelled),
        evidence_stage_label(EvidenceStage::Complete)
    );
}
#[test]
fn dirty_navigation_preserves_first_intent_and_cancel_keeps_current_pixels() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.png");
    let b = dir.path().join("b.png");
    let c = dir.path().join("c.png");
    for path in [&a, &b, &c] {
        fixture(path, false);
    }
    let (mut app, ctx) = app_with(&a);
    app.siblings = vec![a.clone(), b.clone(), c.clone()];
    app.start_edit(EditOp::Rotate90, &ctx);
    wait(&mut app, &ctx);
    let edited = app.pixels.clone().unwrap();
    app.navigate(1);
    app.select_image(2);
    assert_eq!(app.pending_intent, Some(PendingIntent::Open(b)));
    assert_eq!(app.position, 0);
    assert!(!app.loading);
    raw_ui(
        &mut app,
        &ctx,
        Some(egui::Key::Escape),
        egui::Modifiers::NONE,
    );
    assert!(app.pending_intent.is_none());
    assert!(app.unsaved());
    assert!(Arc::ptr_eq(app.pixels.as_ref().unwrap(), &edited));
    assert_eq!(app.loaded.as_ref().unwrap().path, a);
}
#[test]
fn export_then_continue_waits_for_publication_and_failure_abandons_intent() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.png");
    let b = dir.path().join("b.png");
    fixture(&a, false);
    fixture(&b, false);
    let (mut app, ctx) = app_with(&a);
    app.start_edit(EditOp::Rotate90, &ctx);
    wait(&mut app, &ctx);
    app.open(b.clone());
    app.resolve_pending_choice(1, &ctx);
    assert!(app.pending_export && app.export_dialog);
    assert!(!app.loading);
    app.export_name = a.to_string_lossy().into_owned(); // no overwrite, continuation must stop
    app.start_export(&ctx);
    wait(&mut app, &ctx);
    assert!(app.error.is_some() && app.pending_intent.is_none() && !app.pending_export);
    assert_eq!(app.loaded.as_ref().unwrap().path, a);
    assert!(app.unsaved());
    app.error = None;
    app.open(b.clone());
    app.resolve_pending_choice(1, &ctx);
    let out = dir.path().join("safe-copy.png");
    app.export_name = out.to_string_lossy().into_owned();
    app.start_export(&ctx);
    assert_eq!(app.loaded.as_ref().unwrap().path, a);
    wait(&mut app, &ctx);
    assert!(out.is_file());
    assert_eq!(app.loaded.as_ref().unwrap().path, b);
    assert!(app.pending_intent.is_none() && !app.unsaved());
}
#[test]
fn closing_export_confirmation_never_continues_a_dirty_close() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.png");
    fixture(&a, false);
    let (mut app, ctx) = app_with(&a);
    app.start_edit(EditOp::Rotate90, &ctx);
    wait(&mut app, &ctx);
    app.request_intent(PendingIntent::Close, &ctx);
    app.resolve_pending_choice(1, &ctx);
    raw_ui(
        &mut app,
        &ctx,
        Some(egui::Key::Escape),
        egui::Modifiers::NONE,
    );
    assert!(!app.close_approved && !app.export_dialog && !app.pending_export);
    assert!(app.pending_intent.is_none() && app.unsaved());
}
#[test]
fn undo_to_exported_pixels_does_not_warn_again_but_later_edit_does() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.png");
    fixture(&a, false);
    let (mut app, ctx) = app_with(&a);
    app.start_edit(EditOp::Rotate90, &ctx);
    wait(&mut app, &ctx);
    app.begin_export();
    app.export_name = dir.path().join("copy.png").to_string_lossy().into_owned();
    app.start_export(&ctx);
    wait(&mut app, &ctx);
    assert!(!app.unsaved());
    assert!(app.edited);
    app.start_edit(EditOp::Rotate90, &ctx);
    wait(&mut app, &ctx);
    assert!(app.unsaved());
    app.undo_edit(&ctx);
    assert!(!app.unsaved());
}
#[test]
fn temporary_session_exports_without_claiming_a_file_source() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let mut app = ImageApp::from_context(ctx.clone(), "test".into(), None, None);
    let pixels = Arc::new(
        light_image_tool::memory::Pixels::from_image(image::RgbaImage::from_pixel(
            4,
            2,
            image::Rgba([40, 70, 90, 128]),
        ))
        .unwrap(),
    );
    app.source = DocumentSource::Clipboard;
    app.temporary_original = Some(pixels.clone());
    app.pixels = Some(pixels.clone());
    app.edited = true;
    assert!(app.loaded.is_none() && app.unsaved());
    app.begin_export();
    assert!(app.export_dialog);
    let output = dir.path().join("clipboard.png");
    app.export_name = output.to_string_lossy().into_owned();
    app.start_export(&ctx);
    wait(&mut app, &ctx);
    assert!(app.loaded.is_none() && !app.unsaved());
    let copy = light_image_tool::pipeline::load(&output, &Cancellation::default()).unwrap();
    assert_eq!(copy.pixels.as_raw(), pixels.as_raw());
}
#[test]
fn all_owned_background_jobs_join_without_egui_lock_inversion() {
    let ctx = egui::Context::default();
    let mut app = ImageApp::from_context(ctx.clone(), "test".into(), None, None);
    let done = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (tx, receiver) = mpsc::sync_channel(1);
    let signal = done.clone();
    let thread = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(10));
        signal.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        drop(tx);
    });
    app.preview_task = Some(PreviewTask {
        generation: 0,
        key: app.preview_key(),
        cancel: Cancellation::default(),
        receiver,
        thread: Some(thread),
    });
    ctx.memory_mut(|_| app.shutdown_background());
    assert_eq!(done.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(app.shutting_down);
    app.shutdown_background();
}
#[test]
fn tabs_keep_position_and_cancel_stale_or_failed_switches() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let mut app = ImageApp::from_context(ctx.clone(), "tab-test".into(), None, None);
    let files = (0..3)
        .map(|i| {
            let file = dir.path().join(format!("测试 {i}.png"));
            image::RgbaImage::new(3 + i, 4).save(&file).unwrap();
            file
        })
        .collect::<Vec<_>>();
    let tab = |app: &mut ImageApp, cmd| {
        app.tab_command(cmd, &ctx);
        wait(app, &ctx);
    };
    app.open(files[0].clone());
    wait(&mut app, &ctx);
    app.zoom_preset(3.0);
    app.pan = Vec2::new(72., 17.);
    tab(&mut app, tab_ui::Command::Add(files[1..].to_vec()));
    assert_eq!(app.current_file_path(), Some(files[1].clone()));
    tab(&mut app, tab_ui::Command::Select(0));
    assert_eq!(app.zoom, 3.0);
    assert_eq!(app.pan, Vec2::new(72., 17.));
    app.edited = true;
    tab(&mut app, tab_ui::Command::Remove(0));
    assert!(matches!(
        app.pending_intent,
        Some(PendingIntent::Tabs(tab_ui::Command::Remove(0)))
    ));
    app.resolve_pending_choice(3, &ctx);
    assert_eq!(app.current_file_path(), Some(files[0].clone()));
    assert!(app.unsaved());
    app.edited = false;
    tab(&mut app, tab_ui::Command::Remove(0));
    assert_eq!(app.current_file_path(), Some(files[1].clone()));
    tab(&mut app, tab_ui::Command::Reopen);
    assert_eq!(app.current_file_path(), Some(files[0].clone()));
    assert_eq!(app.zoom, 3.0);
    let missing = dir.path().join("missing.png");
    tab(&mut app, tab_ui::Command::Add(vec![missing]));
    assert!(app.error.is_some());
    app.error = None;
    assert_eq!(app.current_file_path(), Some(files[0].clone()));
    assert_eq!(app.zoom, 3.0);
    tab(&mut app, tab_ui::Command::Select(1));
    assert_eq!(app.current_file_path(), Some(files[2].clone()));
}
fn animation_app() -> (tempfile::TempDir, ImageApp, egui::Context) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("motion.gif");
    {
        let file = std::fs::File::create(&path).unwrap();
        let mut encoder =
            gif::Encoder::new(file, 4, 3, &[255, 0, 0, 0, 255, 0, 0, 0, 255]).unwrap();
        encoder.set_repeat(gif::Repeat::Infinite).unwrap();
        for index in 0..3 {
            encoder
                .write_frame(&gif::Frame {
                    width: 4,
                    height: 3,
                    delay: 10,
                    buffer: std::borrow::Cow::Owned(vec![index; 12]),
                    ..Default::default()
                })
                .unwrap();
        }
    }
    let ctx = egui::Context::default();
    configure(&ctx);
    let mut app = ImageApp::from_context(ctx.clone(), "animation-test".into(), None, None);
    let loaded = light_image_tool::pipeline::load(&path, &Cancellation::default()).unwrap();
    app.apply_load_response(
        light_image_tool::worker::LoadResponse {
            generation: 0,
            result: Ok(loaded),
            siblings: vec![],
        },
        &ctx,
    );
    (dir, app, ctx)
}
fn pump_animation(app: &mut ImageApp, ctx: &egui::Context, expected: u32) {
    let start = Instant::now();
    loop {
        pointer_ui(app, ctx, vec![]);
        app.poll(ctx);
        let playback = app.playback.as_ref().unwrap();
        assert!(
            playback
                .warning
                .as_ref()
                .is_none_or(|s| !s.contains("最后正确帧")),
            "{:?}",
            playback.warning
        );
        if playback.frame_index == expected {
            break;
        }
        assert!(start.elapsed() < std::time::Duration::from_secs(3));
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}
#[test]
fn seeking_and_frame_export_leave_original_animation_available() {
    let (_dir, mut app, ctx) = animation_app();
    assert_eq!(app.playback.as_ref().unwrap().source.frame_count, Some(3));
    app.seek_animation(2);
    app.seek_animation(3);
    pump_animation(&mut app, &ctx, 3);
    assert_eq!(app.pixels.as_ref().unwrap().get_pixel(0, 0)[2], 255);
    assert_eq!(app.playback.as_ref().unwrap().elapsed.as_millis(), 200);
    app.seek_animation(1);
    pump_animation(&mut app, &ctx, 1);
    app.step_animation();
    pump_animation(&mut app, &ctx, 2);
    assert_eq!(app.pixels.as_ref().unwrap().get_pixel(0, 0)[1], 255);
    app.export_frame();
    assert!(app.export_dialog && app.export_name.ends_with("第2帧.png"));
    assert!(app.playback.as_ref().unwrap().manual_paused);
    assert!(!app.unsaved());
}
#[test]
fn animation_pause_single_step_restart_and_third_frame_are_bounded() {
    let (_dir, mut app, ctx) = animation_app();
    app.toggle_playback(); // user pause
    for expected in [2, 3, 1, 2, 3] {
        app.step_animation();
        pump_animation(&mut app, &ctx, expected);
        assert!(app.playback.as_ref().unwrap().manual_paused);
        assert!(Arc::ptr_eq(
            &app.loaded.as_ref().unwrap().pixels,
            app.pixels.as_ref().unwrap()
        ));
    }
    let before = app.playback.as_ref().unwrap().frame_index;
    for _ in 0..5 {
        pointer_ui(&mut app, &ctx, vec![]);
        app.poll(&ctx);
    }
    assert_eq!(app.playback.as_ref().unwrap().frame_index, before);
    app.restart_animation();
    pump_animation(&mut app, &ctx, 1);
    assert!(!app.playback.as_ref().unwrap().manual_paused);
}
#[test]
fn animation_modal_suspension_does_not_override_manual_pause() {
    let (_dir, mut app, ctx) = animation_app();
    app.toggle_playback();
    app.more_open = true;
    pointer_ui(&mut app, &ctx, vec![]);
    assert!(app.playback.as_ref().unwrap().suspended);
    app.more_open = false;
    pointer_ui(&mut app, &ctx, vec![]);
    assert!(app.playback.as_ref().unwrap().manual_paused);
    assert!(!app.playback.as_ref().unwrap().clock.is_playing());
}
#[test]
fn animation_requires_explicit_static_extraction_before_edit_or_export() {
    let (_dir, mut app, ctx) = animation_app();
    app.start_edit(EditOp::Rotate90, &ctx);
    assert!(app.extract_dialog && app.work.is_none() && !app.edited);
    app.extract_dialog = false;
    app.begin_export();
    assert!(app.extract_dialog && !app.export_dialog);
    app.extract_current_frame(&ctx);
    assert!(app.playback.is_none() && app.loaded.is_none() && app.unsaved() && app.editing);
    assert!(matches!(
        app.source,
        DocumentSource::ExtractedFrame { frame: 1, .. }
    ));
    app.start_edit(EditOp::Rotate90, &ctx);
    wait(&mut app, &ctx);
    assert_eq!(app.dimensions(), [3, 4]);
}
#[test]
fn animation_texture_ids_are_reused_for_same_canvas_frames() {
    let (_dir, mut app, ctx) = animation_app();
    app.toggle_playback();
    let ids: Vec<_> = app.tiles.iter().map(|tile| tile.texture.id()).collect();
    app.step_animation();
    pump_animation(&mut app, &ctx, 2);
    assert_eq!(
        app.tiles
            .iter()
            .map(|tile| tile.texture.id())
            .collect::<Vec<_>>(),
        ids
    );
}
#[test]
fn same_grid_upload_updates_existing_gpu_texture_without_full_reallocation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.png");
    fixture(&path, false);
    let (mut app, ctx) = app_with(&path);
    let ids: Vec<_> = app.tiles.iter().map(|t| t.texture.id()).collect();
    let mut initial = ctx.run_ui(egui::RawInput::default(), |_| {});
    initial.textures_delta.clear();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        app.refresh_texture(ui.ctx());
    });
    let texture_updates = std::mem::take(&mut output.textures_delta.set);
    output.textures_delta.clear();
    for id in ids {
        let deltas = texture_updates.get(&id).unwrap();
        assert!(!deltas.is_empty());
        assert!(deltas.iter().all(|delta| delta.pos == Some([0, 0])));
    }
}
#[test]
fn long_image_reaches_both_ends_and_keeps_page_keys_separate_from_navigation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("long.png");
    image::RgbaImage::from_pixel(480, 30000, image::Rgba([70, 80, 90, 255]))
        .save(&path)
        .unwrap();
    let (mut app, ctx) = app_with(&path);
    configure(&ctx);
    app.enter_long_image();
    pointer_ui_size(&mut app, &ctx, vec![], Vec2::new(400.0, 600.0));
    assert!(app.long_image && app.fit_width && app.long_scroll == 0.0);
    let origin = app.canvas_image_rect.unwrap();
    raw_ui(
        &mut app,
        &ctx,
        Some(egui::Key::PageDown),
        egui::Modifiers::NONE,
    );
    assert!(app.long_scroll > 0.0 && !app.loading);
    raw_ui(&mut app, &ctx, Some(egui::Key::End), egui::Modifiers::CTRL);
    assert!(app.canvas_image_rect.unwrap().bottom() <= app.canvas_viewport.unwrap().bottom() + 1.0);
    raw_ui(&mut app, &ctx, Some(egui::Key::Home), egui::Modifiers::CTRL);
    assert_eq!(app.long_scroll, 0.0);
    assert!(origin.top() >= 0.0);
    app.actual_pixels();
    assert!(app.long_image && !app.fit_width && app.zoom == 1.0);
    app.fit_window();
    assert!(!app.long_image && app.fit);
}
#[test]
fn compact_list_preserves_the_selected_row_after_a_dpi_layout_change() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("last.png");
    fixture(&source, false);
    let (mut app, ctx) = app_with(&source);
    configure(&ctx);
    app.siblings = (0..10)
        .map(|i| directory.path().join(format!("{i}.png")))
        .chain(std::iter::once(source.clone()))
        .collect();
    app.position = 10;
    app.requested_path = Some(source);
    app.preferences.list_visible = true;
    app.locate_current = true;
    for size in [
        Vec2::new(800., 550.),
        Vec2::new(533., 367.),
        Vec2::new(400., 275.),
    ] {
        for _ in 0..3 {
            pointer_ui_size(&mut app, &ctx, vec![], size);
        }
        let viewport = app.list_viewport_rect.unwrap();
        let row = app
            .selected_list_row_rect
            .expect("selected row must remain visible");
        assert!(
            viewport.expand(1.).contains_rect(row),
            "{size:?} {viewport:?} {row:?}"
        );
    }
}

#[test]
fn pointer_annotation_preserves_view_history_and_exports_only_the_marked_copy() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("sample.png");
    image::RgbaImage::from_pixel(480, 320, image::Rgba([8, 12, 16, 255]))
        .save(&source)
        .unwrap();
    let original = std::fs::read(&source).unwrap();
    let (mut app, ctx) = app_with(&source);
    configure(&ctx);
    let pixels = app.pixels.clone().unwrap();
    app.upload_pixels(&pixels, &ctx, &Cancellation::default())
        .unwrap();
    app.toggle_edit_panel();
    app.zoom_preset(1.25);
    app.enable_annotation();
    for _ in 0..2 {
        pointer_ui(&mut app, &ctx, vec![]);
    }
    assert!(
        (app.zoom - 1.25).abs() < 0.01,
        "activating marks changed zoom"
    );
    let rect = app.canvas_image_rect.unwrap();
    let start = rect.center() - Vec2::new(100., 60.);
    let end = rect.center() + Vec2::new(100., 60.);
    drag(&mut app, &ctx, start, end, egui::PointerButton::Primary);
    wait(&mut app, &ctx);
    assert!(
        app.edited && app.unsaved() && app.undo.len() == 1,
        "{:?}",
        app.error
    );
    assert!((app.zoom - 1.25).abs() < 0.01);
    let marked = app.pixels.clone().unwrap();
    assert_ne!(marked.as_raw(), pixels.as_raw());
    app.undo_edit(&ctx);
    wait(&mut app, &ctx);
    assert_eq!(app.pixels.as_ref().unwrap().as_raw(), pixels.as_raw());
    app.redo_edit(&ctx);
    wait(&mut app, &ctx);
    assert_eq!(app.pixels.as_ref().unwrap().as_raw(), marked.as_raw());
    app.begin_export();
    let copy = directory.path().join("marked.png");
    app.export_name = copy.to_string_lossy().into_owned();
    app.start_export(&ctx);
    wait(&mut app, &ctx);
    assert_eq!(
        image::open(copy).unwrap().to_rgba8().as_raw(),
        marked.as_raw()
    );
    assert_eq!(std::fs::read(&source).unwrap(), original);
}

#[test]
fn compact_layout_keeps_list_reachable_and_a_useful_editor_canvas() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("compact.png");
    fixture(&source, false);
    let (mut app, ctx) = app_with(&source);
    configure(&ctx);
    app.siblings = vec![source];
    app.preferences.list_visible = true;
    for size in [Vec2::new(533.0, 367.0), Vec2::new(400.0, 320.0)] {
        app.editing = false;
        pointer_ui_size(&mut app, &ctx, vec![], size);
        assert!(
            app.list_viewport_rect.is_some(),
            "list unavailable at {size:?}"
        );
        let list = app.list_viewport_rect.unwrap();
        assert!(
            list.height() > 64.0 && list.right() <= size.x - 144.0,
            "{list:?}"
        );
        app.editing = true;
        app.crop_selecting = true;
        pointer_ui_size(&mut app, &ctx, vec![], size);
        assert!(app.list_viewport_rect.is_none() && app.preferences.list_visible);
        let area = app.canvas_viewport.unwrap();
        assert!(
            area.height() >= 185. && area.width() >= size.x * 0.43,
            "{area:?}"
        );
        let toolbar = app.toolbar_layout.as_ref().unwrap();
        assert!(app.crop_apply_rect.unwrap().bottom() < toolbar.island.top());
        assert!((toolbar.island.center().x - size.x / 2.).abs() < 1.0);
    }
}
#[test]
fn viewer_panel_shortcuts_respect_modifiers_dialogs_and_editor_state() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("quick.png");
    fixture(&source, false);
    let (mut app, ctx) = app_with(&source);
    configure(&ctx);
    raw_ui(&mut app, &ctx, Some(egui::Key::E), egui::Modifiers::CTRL);
    assert!(!app.editing);
    raw_ui(&mut app, &ctx, Some(egui::Key::E), egui::Modifiers::NONE);
    assert!(app.editing && !app.info_open);
    app.crop_selecting = true;
    raw_ui(&mut app, &ctx, Some(egui::Key::I), egui::Modifiers::NONE);
    assert!(app.info_open && !app.editing && !app.crop_selecting);
    raw_ui(&mut app, &ctx, Some(egui::Key::I), egui::Modifiers::NONE);
    assert!(!app.info_open && !app.editing);
    app.begin_export();
    raw_ui(&mut app, &ctx, Some(egui::Key::E), egui::Modifiers::NONE);
    assert!(app.export_dialog && !app.editing);
}
#[test]
fn narrow_drawer_keeps_toolbar_and_restores_user_list_preference() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("a.png");
    fixture(&source, false);
    let (mut app, ctx) = app_with(&source);
    configure(&ctx);
    app.preferences.list_visible = true;
    app.siblings = vec![source];
    app.editing = true;
    pointer_ui_size(&mut app, &ctx, vec![], Vec2::new(400.0, 320.0));
    assert!(app.preferences.list_visible && app.list_viewport_rect.is_none());
    assert!(app.canvas_viewport.unwrap().height() > 70.0);
    assert_eq!(
        app.toolbar_layout
            .as_ref()
            .unwrap()
            .visible
            .iter()
            .filter(|v| **v)
            .count(),
        7
    );
    app.editing = false;
    pointer_ui_size(&mut app, &ctx, vec![], Vec2::new(1180.0, 780.0));
    assert!(app.list_viewport_rect.is_some());
    app.toggle_list();
    app.editing = true;
    pointer_ui_size(&mut app, &ctx, vec![], Vec2::new(400.0, 320.0));
    app.editing = false;
    pointer_ui_size(&mut app, &ctx, vec![], Vec2::new(1180.0, 780.0));
    assert!(!app.preferences.list_visible && app.list_viewport_rect.is_none());
}
#[test]
fn clipboard_paste_during_dirty_session_waits_without_reading() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.png");
    fixture(&path, false);
    let (mut app, ctx) = app_with(&path);
    app.start_edit(EditOp::Rotate90, &ctx);
    wait(&mut app, &ctx);
    raw_ui(&mut app, &ctx, Some(egui::Key::V), egui::Modifiers::COMMAND);
    assert_eq!(app.pending_intent, Some(PendingIntent::Clipboard));
    assert!(app.work.is_none() && app.loaded.as_ref().unwrap().path == path);
    app.resolve_pending_choice(3, &ctx);
    assert!(app.unsaved());
}
#[test]
fn cancelled_load_has_terminal_ui_state_without_a_worker_response() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.png");
    fixture(&path, false);
    let ctx = egui::Context::default();
    let mut app = ImageApp::from_context(ctx.clone(), "test".into(), None, None);
    app.open(path);
    app.load_cancel.cancel();
    app.loader.cancel();
    wait(&mut app, &ctx);
    assert!(!app.loading && app.load_started.is_none());
    assert!(app.status.contains("取消"));
}
#[test]
fn finite_animation_eof_waits_for_final_frame_deadline() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("finite.gif");
    {
        let mut encoder = gif::Encoder::new(
            std::fs::File::create(&path).unwrap(),
            2,
            1,
            &[255, 0, 0, 0, 255, 0],
        )
        .unwrap();
        for index in 0..2 {
            encoder
                .write_frame(&gif::Frame {
                    width: 2,
                    height: 1,
                    delay: 500,
                    buffer: std::borrow::Cow::Owned(vec![index; 2]),
                    ..Default::default()
                })
                .unwrap();
        }
    }
    let ctx = egui::Context::default();
    let mut app = ImageApp::from_context(ctx.clone(), "finite".into(), None, None);
    app.apply_load_response(
        light_image_tool::worker::LoadResponse {
            generation: 0,
            result: light_image_tool::pipeline::load(&path, &Cancellation::default()),
            siblings: vec![],
        },
        &ctx,
    );
    app.toggle_playback();
    app.step_animation();
    pump_animation(&mut app, &ctx, 2);
    {
        let p = app.playback.as_mut().unwrap();
        p.manual_paused = false;
        p.clock.resume(Instant::now());
    }
    let start = Instant::now();
    while !app.playback.as_ref().unwrap().eof_pending {
        pointer_ui(&mut app, &ctx, vec![]);
        app.poll(&ctx);
        assert!(start.elapsed() < std::time::Duration::from_secs(2));
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(!app.playback.as_ref().unwrap().ended);
    assert!(app.playback.as_ref().unwrap().clock.is_playing());
    app.playback
        .as_mut()
        .unwrap()
        .clock
        .resume(Instant::now() - std::time::Duration::from_secs(6));
    app.poll(&ctx);
    assert!(app.playback.as_ref().unwrap().ended);
    assert_eq!(
        app.playback.as_ref().unwrap().elapsed,
        std::time::Duration::from_secs(10)
    );
}
#[test]
fn upload_budget_failure_preserves_previous_document_and_canvas() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.png");
    let b = dir.path().join("b.png");
    fixture(&a, false);
    fixture(&b, false);
    let (mut app, ctx) = app_with(&a);
    app.refresh_texture(&ctx);
    let ids: Vec<_> = app.tiles.iter().map(|t| t.texture.id()).collect();
    assert!(!app.tiles.is_empty());
    let image = light_image_tool::pipeline::load(&b, &Cancellation::default()).unwrap();
    let available = light_image_tool::memory::OPERATION_BUDGET - light_image_tool::memory::in_use();
    let pressure = light_image_tool::memory::reserve(available).unwrap();
    app.apply_load_response(
        light_image_tool::worker::LoadResponse {
            generation: app.generation,
            result: Ok(image),
            siblings: vec![],
        },
        &ctx,
    );
    assert!(!app.canvas_unavailable && app.error.is_some());
    assert_eq!(
        app.tiles.iter().map(|t| t.texture.id()).collect::<Vec<_>>(),
        ids
    );
    assert_eq!(app.loaded.as_ref().unwrap().path, a);
    drop(pressure);
    app.error = None;
    app.open(b.clone());
    wait(&mut app, &ctx);
    assert!(!app.canvas_unavailable && !app.tiles.is_empty());
    assert_eq!(app.loaded.as_ref().unwrap().path, b);
}
#[test]
fn editing_evicts_history_for_prepared_display_and_gpu_handoff() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.png");
    fixture(&path, false);
    let (mut app, ctx) = app_with(&path);
    for _ in 0..2 {
        let history = Arc::new(
            light_image_tool::memory::Pixels::from_image(image::RgbaImage::new(4, 3)).unwrap(),
        );
        history.prepare_display(&Cancellation::default()).unwrap();
        app.undo.push(history);
    }
    let available = light_image_tool::memory::OPERATION_BUDGET - light_image_tool::memory::in_use();
    let display_peak = 4 * 3 * 4 * 3 + light_image_tool::memory::OVERHEAD;
    let pressure = light_image_tool::memory::reserve(available - display_peak + 1).unwrap();
    app.start_edit(EditOp::Rotate90, &ctx);
    assert_eq!(app.undo.len(), 1);
    drop(pressure);
    wait(&mut app, &ctx);
    assert!(app.error.is_none() && app.edited && !app.canvas_unavailable);
    assert_eq!(app.dimensions(), [3, 4]);
}
#[test]
fn large_image_navigation_retains_canvas_until_success_and_after_failure() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("large.png");
    let b = dir.path().join("next.png");
    image::RgbaImage::from_pixel(2048, 2048, image::Rgba([20, 80, 40, 255]))
        .save(&a)
        .unwrap();
    fixture(&b, false);
    let (mut app, ctx) = app_with(&a);
    app.fit = false;
    app.zoom = 1.25;
    app.pan = Vec2::new(17.0, 25.0);
    let pixels = app.pixels.as_ref().unwrap().clone();
    let ids: Vec<_> = app.tiles.iter().map(|t| t.texture.id()).collect();
    app.open(b.clone());
    assert!(app.loading && !app.canvas_unavailable);
    assert!(Arc::ptr_eq(app.pixels.as_ref().unwrap(), &pixels));
    assert_eq!(
        app.tiles.iter().map(|t| t.texture.id()).collect::<Vec<_>>(),
        ids
    );
    assert_eq!(app.loaded.as_ref().unwrap().path, a);
    assert_eq!(app.zoom, 1.25);
    assert_eq!(app.pan, Vec2::new(17.0, 25.0));
    wait(&mut app, &ctx);
    assert_eq!(app.loaded.as_ref().unwrap().path, b);
    assert_eq!(app.dimensions(), [4, 3]);
    app.open(dir.path().join("missing.png"));
    let ids: Vec<_> = app.tiles.iter().map(|t| t.texture.id()).collect();
    wait(&mut app, &ctx);
    assert!(app.error.is_some());
    assert_eq!(app.loaded.as_ref().unwrap().path, b);
    assert_eq!(
        app.tiles.iter().map(|t| t.texture.id()).collect::<Vec<_>>(),
        ids
    );
    assert!(!app.canvas_unavailable);
}
#[test]
fn native_close_event_is_cancelled_until_dirty_choice_is_resolved() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.png");
    fixture(&path, false);
    let (mut app, ctx) = app_with(&path);
    app.start_edit(EditOp::Rotate90, &ctx);
    wait(&mut app, &ctx);
    let mut input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 550.0))),
        focused: true,
        ..Default::default()
    };
    input
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .events
        .push(egui::ViewportEvent::Close);
    let mut frame = eframe::Frame::_new_kittest();
    let mut output = ctx.run_ui(input, |ui| eframe::App::ui(&mut app, ui, &mut frame));
    assert!(
        output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .any(|c| matches!(c, egui::ViewportCommand::CancelClose))
    );
    output.textures_delta.clear();
    assert_eq!(app.pending_intent, Some(PendingIntent::Close));
    assert!(!app.close_approved);
    app.resolve_pending_choice(3, &ctx);
    assert!(app.unsaved() && !app.close_approved);
    app.request_intent(PendingIntent::Close, &ctx);
    app.resolve_pending_choice(2, &ctx);
    assert!(app.close_approved);
}
#[test]
fn text_edit_copy_and_paste_keep_text_semantics_without_clipboard_image_task() {
    let ctx = egui::Context::default();
    let mut app = ImageApp::from_context(ctx.clone(), "focus".into(), None, None);
    let mut value = String::new();
    let id = egui::Id::new("external-test-text");
    for events in [
        vec![],
        vec![egui::Event::Paste("plain text".into())],
        vec![egui::Event::Copy],
    ] {
        let mut frame = eframe::Frame::_new_kittest();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 550.0))),
            focused: true,
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            ui.add(egui::TextEdit::singleline(&mut value).id(id))
                .request_focus();
            eframe::App::ui(&mut app, ui, &mut frame);
        });
        output.textures_delta.clear();
        assert!(app.work.is_none() && app.pending_intent.is_none());
    }
    assert_eq!(value, "plain text");
}
#[test]
fn fullscreen_idle_hides_chrome_and_edge_or_modal_restores_it() {
    let ctx = egui::Context::default();
    let mut app = ImageApp::from_context(ctx.clone(), "fullscreen".into(), None, None);
    app.fullscreen = true;
    let render = |app: &mut ImageApp, time: f64, events: Vec<egui::Event>| {
        let mut frame = eframe::Frame::_new_kittest();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 320.0))),
                time: Some(time),
                focused: true,
                events,
                ..Default::default()
            },
            |ui| eframe::App::ui(app, ui, &mut frame),
        );
        output.textures_delta.clear();
    };
    render(&mut app, 0.0, vec![]);
    render(&mut app, 2.0, vec![]);
    assert!(app.toolbar_hidden);
    render(
        &mut app,
        2.1,
        vec![egui::Event::PointerMoved(Pos2::new(10.0, 315.0))],
    );
    assert!(!app.toolbar_hidden);
    app.path_dialog = true;
    render(&mut app, 4.2, vec![egui::Event::PointerGone]);
    assert!(!app.toolbar_hidden);
}

#[test]
fn command_search_keeps_text_input_local_and_opens_just_one_target() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("input.png");
    fixture(&file, false);
    let (mut app, ctx) = app_with(&file);
    let ctrl = egui::Modifiers::CTRL | egui::Modifiers::COMMAND;
    raw_ui(&mut app, &ctx, None, egui::Modifiers::NONE);
    raw_ui(&mut app, &ctx, Some(egui::Key::K), ctrl);
    assert!(app.commands.search.is_some());
    let generation = app.generation;
    pointer_ui(
        &mut app,
        &ctx,
        vec![
            egui::Event::ModifiersChanged(egui::Modifiers::NONE),
            egui::Event::Text("自定义快捷键".into()),
        ],
    );
    raw_ui(
        &mut app,
        &ctx,
        Some(egui::Key::ArrowRight),
        egui::Modifiers::NONE,
    );
    assert_eq!(generation, app.generation);
    raw_ui(
        &mut app,
        &ctx,
        Some(egui::Key::Enter),
        egui::Modifiers::NONE,
    );
    assert_eq!(app.settings_page, Some(settings_ui::Page::Keyboard));
    assert!(!app.document_blocked());
    raw_ui(
        &mut app,
        &ctx,
        Some(egui::Key::Escape),
        egui::Modifiers::NONE,
    );
    assert!(!app.dialog_open());
    raw_ui(&mut app, &ctx, None, egui::Modifiers::NONE);
    raw_ui(&mut app, &ctx, Some(egui::Key::F1), egui::Modifiers::NONE);
    assert_eq!(app.settings_page, Some(settings_ui::Page::Help));
}

#[test]
fn reassigned_viewer_key_runs_once_and_the_old_default_stays_free() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("input.png");
    fixture(&file, false);
    let (mut app, ctx) = app_with(&file);
    app.commands
        .bindings
        .set(settings::bindings::Action::Toolbox, "Alt+G".into())
        .unwrap();
    raw_ui(&mut app, &ctx, None, egui::Modifiers::NONE);
    raw_ui(&mut app, &ctx, Some(egui::Key::F7), egui::Modifiers::NONE);
    assert!(app.desk.is_none());
    raw_ui(&mut app, &ctx, Some(egui::Key::G), egui::Modifiers::ALT);
    assert!(app.desk.is_some());
    raw_ui(
        &mut app,
        &ctx,
        Some(egui::Key::K),
        egui::Modifiers::CTRL | egui::Modifiers::COMMAND,
    );
    assert!(app.desk.is_some() && app.commands.search.is_none());
}
