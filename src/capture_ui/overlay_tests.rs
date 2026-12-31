//! Drive the real overlay using a synthetic screen. No native screen or
//! clipboard access is needed to check the interaction and output pixels.
use super::*;
use egui::{Event, Key, Modifiers, PointerButton};

fn scene() -> (egui::Context, Overlay) {
    let ctx = egui::Context::default();
    let base = Bounds {
        x: -1536,
        y: -130,
        w: 1536,
        h: 960,
    };
    let window = Bounds {
        x: -1344,
        y: 30,
        w: 1040,
        h: 620,
    };
    let desktop = capture::Desktop {
        all: base,
        screens: vec![base],
        windows: vec![window],
        cursor: [-800, 400],
    };
    let image = image::RgbaImage::from_fn(base.w, base.h, |x, y| {
        image::Rgba([(x % 255) as u8, (y % 227) as u8, 113, 255])
    });
    let still = Still {
        base,
        desktop,
        image: Arc::new(Pixels::from_image(image).unwrap()),
        mode: Scope::Pick,
    };
    let mut overlay = Overlay::new(&ctx, still, &Options::default(), None, 0).unwrap();
    overlay.placed = true;
    overlay.snap = true;
    tick(&ctx, &mut overlay, vec![]);
    (ctx, overlay)
}

fn tick(ctx: &egui::Context, overlay: &mut Overlay, events: Vec<Event>) -> Option<Done> {
    let mut result = None;
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(768., 480.))),
            events,
            focused: true,
            ..Default::default()
        },
        |ui| {
            if result.is_none() {
                result = overlay.frame(ui).unwrap();
            }
        },
    );
    output.textures_delta.clear();
    result
}

fn press(key: Key, modifiers: Modifiers) -> Vec<Event> {
    let modifiers = Modifiers {
        command: modifiers.ctrl,
        ..modifiers
    };
    let key_event = |pressed| Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat: false,
        modifiers,
    };
    vec![
        Event::ModifiersChanged(modifiers),
        key_event(true),
        key_event(false),
    ]
}
fn drag(ctx: &egui::Context, overlay: &mut Overlay, start: Pos2, end: Pos2) {
    let button = |pos, pressed| Event::PointerButton {
        pos,
        pressed,
        button: PointerButton::Primary,
        modifiers: Modifiers::NONE,
    };
    tick(
        ctx,
        overlay,
        vec![
            Event::ModifiersChanged(Modifiers::NONE),
            Event::PointerMoved(start),
            button(start, true),
        ],
    );
    tick(
        ctx,
        overlay,
        vec![Event::PointerMoved(start.lerp(end, 0.5))],
    );
    tick(ctx, overlay, vec![Event::PointerMoved(end)]);
    tick(ctx, overlay, vec![button(end, false)]);
}

fn poll(ctx: &egui::Context, overlay: &Overlay) -> Done {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(done) = overlay.task.as_ref().unwrap().poll(ctx) {
            return done.unwrap();
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(3));
    }
}

#[test]
fn hover_ocr_freezes_source_without_a_click() {
    let (ctx, mut overlay) = scene();
    let mut events = press(Key::C, Modifiers::SHIFT);
    events.insert(0, Event::PointerMoved(Pos2::new(200., 160.)));
    assert!(tick(&ctx, &mut overlay, events).is_none());
    let chosen = Zone::new(192, 160, 1040, 620);
    assert_eq!(overlay.pick.zone, Some(chosen));
    let Done::Read(crop) = poll(&ctx, &overlay) else {
        panic!("expected an OCR source")
    };
    assert_eq!(crop.dimensions(), (1040, 620));
    assert_eq!(crop.get_pixel(12, 17), overlay.image.get_pixel(204, 177));
}

#[test]
fn quick_pin_uses_modifiers_at_keydown_even_when_released_in_the_same_frame() {
    let (ctx, mut overlay) = scene();
    let z = Zone::new(224, 152, 776, 378);
    overlay.pick.set(Some(z));
    let mut events = press(Key::T, Modifiers::CTRL);
    events.push(Event::ModifiersChanged(Modifiers::NONE));
    tick(&ctx, &mut overlay, events);
    assert!(
        overlay.task.is_some(),
        "Ctrl+T should still pin the selected area"
    );
    let Done::Pin(pixels, Some(at)) = poll(&ctx, &overlay) else {
        panic!("expected a pin at the selection");
    };
    assert_eq!(pixels.dimensions(), (z.w, z.h));
    assert_eq!((at.x, at.y), (-1312, 22));
}

#[test]
fn drag_nudge_annotate_and_pin_preserve_screen_position_and_original() {
    let (ctx, mut overlay) = scene();
    drag(
        &ctx,
        &mut overlay,
        Pos2::new(112., 76.),
        Pos2::new(500., 265.),
    );
    assert_eq!(overlay.pick.zone, Some(Zone::new(224, 152, 776, 378)));
    tick(&ctx, &mut overlay, press(Key::ArrowRight, Modifiers::CTRL));
    tick(&ctx, &mut overlay, press(Key::ArrowDown, Modifiers::SHIFT));
    let z = Zone::new(234, 152, 776, 379);
    assert_eq!(overlay.pick.zone, Some(z));
    let old = *overlay.image.get_pixel(425, 275);
    overlay.annotate = true;
    overlay.board.choose(Tool::Cover);
    tick(&ctx, &mut overlay, vec![]);
    drag(
        &ctx,
        &mut overlay,
        Pos2::new(180., 103.),
        Pos2::new(254., 166.),
    );
    assert!(!overlay.board.empty());
    tick(&ctx, &mut overlay, press(Key::Z, Modifiers::CTRL));
    assert!(overlay.board.empty());
    tick(&ctx, &mut overlay, press(Key::Y, Modifiers::CTRL));
    assert!(!overlay.board.empty());
    tick(&ctx, &mut overlay, press(Key::T, Modifiers::CTRL));
    let Done::Pin(crop, Some(at)) = poll(&ctx, &overlay) else {
        panic!("expected a pin")
    };
    assert_eq!(
        at,
        Bounds {
            x: -1302,
            y: 22,
            w: 776,
            h: 379
        }
    );
    assert_eq!(crop.get_pixel(425 - z.x, 275 - z.y).0, [235, 70, 54, 255]);
    assert_eq!(crop.get_pixel(0, 0), overlay.image.get_pixel(z.x, z.y));
    assert_eq!(overlay.image.get_pixel(425, 275), &old);
}

#[test]
fn escape_leaves_annotation_then_selection_before_returning_to_desktop() {
    let (ctx, mut overlay) = scene();
    tick(&ctx, &mut overlay, press(Key::A, Modifiers::CTRL));
    overlay.annotate = true;
    overlay.board.choose(Tool::Box);
    drag(
        &ctx,
        &mut overlay,
        Pos2::new(82., 42.),
        Pos2::new(251., 135.),
    );
    assert!(!overlay.board.empty());
    let esc = || press(Key::Escape, Modifiers::NONE);
    assert!(tick(&ctx, &mut overlay, esc()).is_none());
    assert!(!overlay.annotate && overlay.pick.zone.is_some());
    assert!(tick(&ctx, &mut overlay, esc()).is_none());
    assert!(overlay.board.empty() && overlay.pick.zone.is_none());
    assert!(matches!(
        tick(&ctx, &mut overlay, esc()),
        Some(Done::Cancel)
    ));
}

#[test]
fn floating_bar_stays_where_dragged_and_can_be_hidden_without_losing_the_crop() {
    let (ctx, mut overlay) = scene();
    let zone = Zone::new(66, 140, 1076, 420);
    overlay.pick.set(Some(zone));
    tick(&ctx, &mut overlay, vec![]);
    tick(&ctx, &mut overlay, vec![]);
    let bar = overlay.bar.unwrap();
    let grip = bar.left_center() + Vec2::new(17., 0.);
    drag(&ctx, &mut overlay, grip, grip + Vec2::new(74., -108.));
    tick(&ctx, &mut overlay, vec![]);
    let moved = overlay.bar.unwrap();
    assert!(moved.top() <= bar.top() - 85., "{bar:?} -> {moved:?}");
    assert_eq!(overlay.pick.zone, Some(zone));
    tick(&ctx, &mut overlay, press(Key::H, Modifiers::NONE));
    assert!(overlay.bar.is_none());
    tick(&ctx, &mut overlay, press(Key::H, Modifiers::NONE));
    assert_eq!(overlay.pick.zone, Some(zone));
    assert_eq!(overlay.bar.unwrap(), moved);
}

fn sweep(start: Pos2, end: Pos2, modifiers: Modifiers) -> Vec<Event> {
    let button = |pos, pressed| Event::PointerButton {
        pos,
        pressed,
        button: PointerButton::Primary,
        modifiers,
    };
    vec![
        Event::ModifiersChanged(modifiers),
        Event::PointerMoved(start),
        button(start, true),
        Event::PointerMoved(end),
        button(end, false),
    ]
}

#[test]
fn direct_drag_entirely_in_the_first_input_batch_beats_window_snap() {
    let (ctx, mut overlay) = scene();
    tick(
        &ctx,
        &mut overlay,
        sweep(Pos2::new(150., 90.), Pos2::new(418., 275.), Modifiers::NONE),
    );
    assert_eq!(overlay.pick.zone, Some(Zone::new(300, 180, 536, 370)));
    assert!(!overlay.pick.active());
    assert!(overlay.bar.is_some());
}

#[test]
fn a_window_click_works_when_mouse_down_and_up_arrive_in_separate_frames() {
    let (ctx, mut overlay) = scene();
    click(&ctx, &mut overlay, Pos2::new(280., 203.));
    assert_eq!(overlay.pick.zone, Some(Zone::new(192, 160, 1040, 620)));
    assert!(overlay.info.is_some());
    tick(&ctx, &mut overlay, press(Key::Escape, Modifiers::NONE));
    assert!(overlay.info.is_none() && overlay.bar.is_none());
}

#[test]
fn undo_and_redo_still_work_with_the_pointer_over_the_toolbar_after_drawing() {
    let (ctx, mut overlay) = scene();
    overlay.pick.set(Some(Zone::new(136, 150, 966, 412)));
    tick(&ctx, &mut overlay, press(Key::A, Modifiers::NONE));
    drag(
        &ctx,
        &mut overlay,
        Pos2::new(150., 130.),
        Pos2::new(234., 162.),
    );
    assert!(!overlay.board.empty());
    tick(&ctx, &mut overlay, press(Key::Escape, Modifiers::NONE));
    assert!(!overlay.annotate);
    tick(&ctx, &mut overlay, vec![]);
    let pos = overlay.bar.unwrap().center();
    let mut undo = vec![Event::PointerMoved(pos)];
    undo.extend(press(Key::Z, Modifiers::CTRL));
    undo.push(Event::ModifiersChanged(Modifiers::NONE));
    tick(&ctx, &mut overlay, undo);
    assert!(overlay.board.empty());
    tick(
        &ctx,
        &mut overlay,
        press(Key::Z, Modifiers::CTRL | Modifiers::SHIFT),
    );
    assert!(!overlay.board.empty());
}

#[test]
fn no_implicit_full_screen_capture_on_blank_or_maximized_desktop() {
    for maximized in [false, true] {
        let (ctx, mut overlay) = scene();
        overlay.desktop.windows = if maximized {
            vec![overlay.base]
        } else {
            vec![]
        };
        let mut events = vec![Event::PointerMoved(Pos2::new(180., 93.))];
        events.extend(press(Key::T, Modifiers::CTRL));
        tick(&ctx, &mut overlay, events);
        assert!(overlay.pick.zone.is_none() && overlay.task.is_none());
        tick(&ctx, &mut overlay, press(Key::M, Modifiers::NONE));
        assert_eq!(overlay.pick.zone, Some(Zone::new(0, 0, 1536, 960)));
    }
}

#[test]
fn direct_annotation_keys_work_without_opening_a_second_toolbar() {
    let (ctx, mut overlay) = scene();
    let z = Zone::new(130, 55, 790, 500);
    overlay.pick.set(Some(z));
    for (key, expected) in [
        (Key::A, Tool::Arrow),
        (Key::D, Tool::Box),
        (Key::O, Tool::Oval),
        (Key::B, Tool::Pen),
        (Key::X, Tool::Block),
        (Key::N, Tool::Number),
        (Key::T, Tool::Text),
    ] {
        tick(&ctx, &mut overlay, press(key, Modifiers::NONE));
        assert!(overlay.annotate);
        assert_eq!(overlay.board.tool, expected);
        assert_eq!(overlay.pick.zone, Some(z));
    }
}

#[test]
fn qr_shortcuts_lock_the_crop_instead_of_falling_through_to_image_copy() {
    for (key, modifiers) in [(Key::Q, Modifiers::NONE), (Key::D, Modifiers::SHIFT)] {
        let (ctx, mut overlay) = scene();
        let z = Zone::new(236, 154, 750, 370);
        overlay.pick.set(Some(z));
        tick(&ctx, &mut overlay, press(key, modifiers));
        assert!(overlay.task.is_some());
        assert_eq!(overlay.pick.zone, Some(z));
        let Done::Codes(crop) = poll(&ctx, &overlay) else {
            panic!("expected an isolated code recognition source");
        };
        assert_eq!(crop.dimensions(), (750, 370));
        assert_eq!(crop.get_pixel(0, 0), overlay.image.get_pixel(236, 154));
    }
}

#[test]
fn recall_only_uses_valid_physical_rectangles_and_never_keeps_pixels() {
    let (ctx, mut overlay) = scene();
    let a = Zone::new(9, 0, 628, 128);
    let b = Zone::new(18, 220, 144, 95);
    let stale = Bounds {
        x: -2050,
        y: 0,
        w: 650,
        h: 260,
    };
    let mut regions = RecentRegions::default();
    regions.record(overlay.base.crop(a));
    regions.record(overlay.base.crop(b));
    regions.record(stale);
    regions.record(overlay.base.crop(b));
    overlay.recent = regions.for_desktop(overlay.base);
    for (modifiers, expected) in [
        (Modifiers::NONE, b),
        (Modifiers::NONE, a),
        (Modifiers::SHIFT, b),
        (Modifiers::NONE, a),
        (Modifiers::NONE, b),
    ] {
        tick(&ctx, &mut overlay, press(Key::R, modifiers));
        assert_eq!(overlay.pick.zone, Some(expected));
    }
    overlay.board.demo_annotations([b.w, b.h]);
    tick(&ctx, &mut overlay, press(Key::R, Modifiers::NONE));
    assert_eq!(overlay.pick.zone, Some(b));
    assert!(!overlay.board.empty());
}

#[test]
fn refresh_replaces_only_the_backdrop_and_keeps_marks_and_coordinates() {
    let (ctx, mut overlay) = scene();
    let z = Zone::new(90, 100, 1000, 700);
    overlay.pick.set(Some(z));
    overlay.board.demo_annotations([z.w, z.h]);
    let former = overlay.image.clone();
    let (_, mut fresh) = scene();
    fresh.image = Arc::new(
        Pixels::from_image(image::RgbaImage::from_pixel(
            1536,
            960,
            image::Rgba([93, 129, 154, 255]),
        ))
        .unwrap(),
    );
    overlay
        .apply_refresh(&ctx, fresh.desktop, fresh.image)
        .unwrap();
    assert_eq!(overlay.pick.zone, Some(z));
    assert!(!overlay.board.empty());
    assert_eq!(overlay.image.get_pixel(102, 111).0, [93, 129, 154, 255]);
    assert!(!Arc::ptr_eq(&former, &overlay.image));
    let (_, wrong) = scene();
    let small = Arc::new(Pixels::from_image(image::RgbaImage::new(10, 10)).unwrap());
    assert!(overlay.apply_refresh(&ctx, wrong.desktop, small).is_err());
    assert_eq!(overlay.image.get_pixel(102, 111).0, [93, 129, 154, 255]);
    assert!(!overlay.board.empty());
    tick(&ctx, &mut overlay, press(Key::T, Modifiers::CTRL));
    let Done::Pin(crop, Some(at)) = poll(&ctx, &overlay) else {
        panic!()
    };
    assert_eq!(at, overlay.base.crop(z));
    assert_eq!(crop.get_pixel(0, 0).0, [93, 129, 154, 255]);
    assert_eq!(crop.get_pixel(760, 315).0, [235, 70, 54, 255]);
}

#[test]
fn shift_drag_creates_a_square_in_physical_pixels() {
    let (ctx, mut overlay) = scene();
    tick(
        &ctx,
        &mut overlay,
        sweep(
            Pos2::new(250., 200.),
            Pos2::new(127., 155.),
            Modifiers::SHIFT,
        ),
    );
    assert_eq!(overlay.pick.zone, Some(Zone::new(254, 154, 246, 246)));
}

#[test]
fn duplicate_and_unreachable_regions_do_not_displace_recent_positions() {
    let mut regions = RecentRegions::default();
    let base = Bounds {
        x: -575,
        y: -198,
        w: 1600,
        h: 1200,
    };
    for i in 0..15 {
        regions.record(base.crop(Zone::new(i, 76, 452, 200)));
    }
    regions.record(base.crop(Zone::new(12, 76, 452, 200)));
    let recalled = regions.for_desktop(base);
    let xs: Vec<_> = recalled.iter().map(|z| z.x).collect();
    assert_eq!(xs, [12, 14, 13, 11, 10, 9, 8, 7]);
    assert!(regions.for_desktop(Bounds { x: 20, ..base }).is_empty());
}

fn ready_text(ctx: &egui::Context, overlay: &mut Overlay) -> Zone {
    let area = Zone::new(160, 100, 920, 530);
    overlay.pick.set(Some(area));
    tick(ctx, overlay, vec![]);
    overlay.reader = recognition_ui::Reader::capture_fixture(
        Source::Image(overlay.image.clone()),
        area,
        "图片素材清单",
    );
    area
}

#[test]
fn text_drag_claims_only_characters_and_alt_drag_moves_the_crop() {
    let (ctx, mut overlay) = scene();
    let z = ready_text(&ctx, &mut overlay);
    drag(
        &ctx,
        &mut overlay,
        Pos2::new(250., 119.),
        Pos2::new(270., 119.),
    );
    assert_eq!(overlay.pick.zone, Some(z));
    assert!(overlay.reader.popup.is_some());
    assert!(overlay.bar.is_none() && overlay.info.is_none());
    tick(&ctx, &mut overlay, vec![Event::Copy]);
    assert_eq!(overlay.reader.copied_for_test.as_deref(), Some("素材"));
    assert!(overlay.task.is_none());
    tick(
        &ctx,
        &mut overlay,
        sweep(Pos2::new(250., 119.), Pos2::new(260., 140.), Modifiers::ALT),
    );
    assert_eq!(overlay.pick.zone, Some(Zone::new(180, 142, 920, 530)));
    assert!(!overlay.reader.owns_copy());
}

#[test]
fn native_copy_event_remembers_shift_even_if_released_in_the_same_batch() {
    for split in [false, true] {
        let (ctx, mut overlay) = scene();
        ready_text(&ctx, &mut overlay);
        let chord = Modifiers::COMMAND | Modifiers::CTRL | Modifiers::SHIFT;
        let mut events = vec![Event::ModifiersChanged(chord)];
        if split {
            tick(&ctx, &mut overlay, std::mem::take(&mut events));
        }
        events.extend([Event::Copy, Event::ModifiersChanged(Modifiers::NONE)]);
        tick(&ctx, &mut overlay, events);
        assert_eq!(
            overlay.reader.copied_for_test.as_deref(),
            Some("图片素材清单")
        );
        assert!(matches!(
            tick(&ctx, &mut overlay, vec![]),
            Some(Done::Message(_))
        ));
    }
}

#[test]
fn one_key_copies_the_current_text_without_an_intermediate_panel() {
    let (ctx, mut overlay) = scene();
    ready_text(&ctx, &mut overlay);
    tick(
        &ctx,
        &mut overlay,
        press(Key::C, Modifiers::CTRL | Modifiers::SHIFT),
    );
    assert_eq!(
        overlay.reader.copied_for_test.as_deref(),
        Some("图片素材清单")
    );
    assert!(!overlay.reader.panel_open());
    assert!(overlay.task.is_none());
}

#[test]
fn copy_text_can_leave_an_unused_mark_tool_and_does_not_steal_the_next_copy() {
    let (ctx, mut overlay) = scene();
    let z = ready_text(&ctx, &mut overlay);
    overlay.annotate = true;
    overlay.board.choose(Tool::Arrow);
    overlay.reader =
        recognition_ui::Reader::capture_fixture(Source::Image(overlay.image.clone()), z, " ");
    overlay.output(&ctx, Command::CopyText, z).unwrap();
    assert!(!overlay.annotate);
    assert!(tick(&ctx, &mut overlay, vec![]).is_none());
    assert!(!overlay.finish_text);
    assert_eq!(overlay.pick.zone, Some(z));
}

#[test]
fn rapid_reverse_text_sweep_finishes_at_mouse_up_even_if_the_mouse_moves_away() {
    let (ctx, mut overlay) = scene();
    let z = ready_text(&ctx, &mut overlay);
    tick(&ctx, &mut overlay, vec![]);
    let mut events = sweep(
        Pos2::new(270., 119.),
        Pos2::new(250., 119.),
        Modifiers::NONE,
    );
    events.push(Event::PointerMoved(Pos2::new(348., 151.)));
    tick(&ctx, &mut overlay, events);
    assert_eq!(overlay.pick.zone, Some(z));
    assert!(overlay.reader.owns_copy());
    tick(&ctx, &mut overlay, vec![Event::Copy]);
    assert_eq!(overlay.reader.copied_for_test.as_deref(), Some("素材"));
}

#[test]
fn recalled_regions_cannot_replay_undone_marks_from_a_different_crop() {
    let (ctx, mut overlay) = scene();
    overlay.pick.set(Some(Zone::new(136, 150, 966, 412)));
    tick(&ctx, &mut overlay, press(Key::D, Modifiers::NONE));
    drag(
        &ctx,
        &mut overlay,
        Pos2::new(160., 130.),
        Pos2::new(334., 192.),
    );
    tick(&ctx, &mut overlay, press(Key::Z, Modifiers::CTRL));
    assert!(overlay.board.empty() && overlay.board.can_undo(true));
    let other = Zone::new(45, 28, 125, 40);
    overlay.recent = vec![other];
    tick(&ctx, &mut overlay, press(Key::R, Modifiers::NONE));
    assert_eq!(overlay.pick.zone, Some(other));
    tick(&ctx, &mut overlay, press(Key::Y, Modifiers::CTRL));
    assert!(overlay.board.empty());
}

#[test]
fn square_constraint_is_exact_at_fractional_pixel_positions() {
    let (ctx, mut overlay) = scene();
    tick(
        &ctx,
        &mut overlay,
        sweep(
            Pos2::new(171.4, 151.1),
            Pos2::new(315.6, 194.85),
            Modifiers::SHIFT,
        ),
    );
    let z = overlay.pick.zone.unwrap();
    assert_eq!(z.w, z.h);
}

#[test]
fn drawing_does_not_reuse_text_from_before_a_redaction() {
    let (ctx, mut overlay) = scene();
    let z = ready_text(&ctx, &mut overlay);
    tick(&ctx, &mut overlay, press(Key::X, Modifiers::NONE));
    assert!(overlay.annotate);
    assert!(!overlay.reader.active());
    overlay.board.choose(Tool::Cover);
    drag(
        &ctx,
        &mut overlay,
        Pos2::new(180., 94.),
        Pos2::new(330., 144.),
    );
    tick(
        &ctx,
        &mut overlay,
        press(Key::C, Modifiers::CTRL | Modifiers::SHIFT),
    );
    let Done::CopyText(redacted) = poll(&ctx, &overlay) else {
        panic!("missing marked OCR crop")
    };
    assert_eq!(redacted.dimensions(), (z.w, z.h));
    for (x, y) in [(400, 220), (520, 241), (639, 261)] {
        assert_eq!(redacted.get_pixel(x - z.x, y - z.y).0, [235, 70, 54, 255]);
        assert_ne!(overlay.image.get_pixel(x, y).0, [235, 70, 54, 255]);
    }
}

#[test]
fn recall_on_another_display_docks_both_bars_on_the_captured_screen() {
    let (ctx, mut overlay) = scene();
    let left = Zone::new(0, 0, 768, 960);
    let right = Zone::new(768, 0, 768, 960);
    overlay.desktop.screens = vec![overlay.base.crop(left), overlay.base.crop(right)];
    overlay.recent = vec![Zone::new(10, 646, 750, 298)];
    tick(
        &ctx,
        &mut overlay,
        vec![Event::PointerMoved(Pos2::new(717., 115.))],
    );
    tick(&ctx, &mut overlay, press(Key::R, Modifiers::NONE));
    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(384., 480.));
    let toolbar = overlay.bar.unwrap();
    assert!(screen.contains_rect(toolbar), "{toolbar:?}");
    let info = overlay
        .info
        .expect("the toolbar above a bottom selection must not hide refresh and recall");
    assert!(screen.contains_rect(info) && !toolbar.intersects(info));
    tick(
        &ctx,
        &mut overlay,
        vec![Event::PointerMoved(Pos2::new(44., 195.))],
    );
    assert_eq!(overlay.bar, Some(toolbar));
    assert_eq!(overlay.info, Some(info));
}

#[test]
fn picker_starts_hidden_until_its_physical_client_area_is_ready() {
    let (_, overlay) = scene();
    let builder = overlay.builder(1.25);
    assert_eq!(builder.visible, Some(false));
    assert_eq!(builder.inner_size, Some(Vec2::new(1536., 960.) / 1.25));
}

#[test]
fn native_pin_probe_does_not_count_hidden_frames_as_presented() {
    let (ctx, mut overlay) = scene();
    overlay.pin_after_placement();
    tick(&ctx, &mut overlay, vec![]);
    assert_eq!(overlay.probe_frames, Some(0));
}

#[test]
fn hidden_picker_times_out_even_if_it_received_an_early_paint() {
    let (ctx, overlay) = scene();
    let builder = overlay.builder(1.);
    let mut window = Window::new(99, Content::Still(Box::new(overlay)), builder);
    window.created -= Duration::from_secs(6);
    window.painted.store(true, Ordering::Relaxed);
    let mut capture = Capture {
        window: Some(window),
        ..Default::default()
    };
    assert!(matches!(
        capture.poll(&ctx),
        Err(ToolError::Invalid(message)) if message.contains("截图窗口未能启动")
    ));
    assert!(capture.window.is_none());
}

#[test]
fn short_crops_at_the_top_keep_their_text_clear_of_both_bars() {
    let (ctx, mut overlay) = scene();
    let view = Rect::from_min_size(Pos2::ZERO, Vec2::new(800. / 1.5, 550. / 1.5));
    for zone in [
        Zone::new(232, 98, 316, 104),
        Zone::new(1210, 22, 316, 74),
        Zone::new(12, 0, 1500, 85),
    ] {
        overlay.pick.set(Some(zone));
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(view),
                focused: true,
                ..Default::default()
            },
            |ui| {
                assert!(overlay.frame(ui).unwrap().is_none());
            },
        );
        output.textures_delta.clear();
        let crop = Map {
            rect: view,
            size: [1536, 960],
        }
        .project(zone);
        let info = overlay.info.unwrap();
        let tools = overlay.bar.unwrap();
        assert!(view.contains_rect(info) && view.contains_rect(tools));
        assert!(!tools.intersects(info));
        assert!(!info.intersects(crop), "info {info:?} over {crop:?}");
        assert!(!tools.intersects(crop));
    }
}

#[test]
fn compact_code_button_responds_to_a_single_input_batch() {
    let (ctx, mut overlay) = scene();
    let view = Rect::from_min_size(Pos2::ZERO, Vec2::new(800. / 1.5, 550. / 1.5));
    let crop = Zone::new(232, 98, 316, 104);
    overlay.pick.set(Some(crop));
    for step in 0..3 {
        let events = if step == 0 {
            vec![]
        } else {
            let p = control(&ctx, "二维码").center();
            let action = if step == 1 {
                gloamere_ui_probe::Command::MoveTo(p.x, p.y)
            } else {
                gloamere_ui_probe::Command::ClickAt(p.x, p.y)
            };
            gloamere_ui_probe::input::events(&action, None).unwrap()
        };
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(view),
                focused: true,
                events,
                ..Default::default()
            },
            |ui| {
                assert!(overlay.frame(ui).unwrap().is_none());
            },
        );
        output.textures_delta.clear();
    }
    assert_eq!(overlay.pick.zone, Some(crop));
    assert!(overlay.task.is_some() || overlay.reader.active());
}

#[test]
fn selection_actions_fit_narrow_and_wide_displays_without_intersecting() {
    let (ctx, mut overlay) = scene();
    overlay.pick.set(Some(Zone::new(235, 196, 774, 315)));
    for w in [
        320., 360., 384., 470., 533., 759., 760., 768., 911., 912., 1420.,
    ] {
        let view = Rect::from_min_size(Pos2::ZERO, Vec2::new(w, 540.));
        for _ in 0..2 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(view),
                    focused: true,
                    ..Default::default()
                },
                |ui| {
                    assert!(overlay.frame(ui).unwrap().is_none());
                },
            );
            output.textures_delta.clear();
        }
        let labels = [
            "方框",
            "椭圆",
            "箭头",
            "画笔",
            "文字",
            "序号",
            "马赛克",
            "更多标注",
            "撤销",
            "重做",
            "复制文字",
            "二维码",
            "长截图",
            "贴图",
            "编辑",
            "另存",
            "取消",
            "复制",
            "刷新画面",
        ];
        let mut used = Vec::<Rect>::new();
        for name in labels {
            let r = control(&ctx, name);
            assert!(view.contains_rect(r), "{name} {r:?} at {w}");
            assert!(
                used.iter().all(|other| !other.intersects(r.shrink(0.25))),
                "overlap for {name} at {w}"
            );
            used.push(r);
        }
    }
}

fn control(ctx: &egui::Context, label: &str) -> Rect {
    ctx.read_response(egui::Id::new(("snip", ctx.viewport_id(), label)))
        .unwrap_or_else(|| panic!("Missing screenshot control '{label}'"))
        .rect
}

fn click(ctx: &egui::Context, overlay: &mut Overlay, pos: Pos2) -> Option<Done> {
    tick(ctx, overlay, vec![Event::PointerMoved(pos)]);
    for pressed in [true, false] {
        tick(
            ctx,
            overlay,
            vec![Event::PointerButton {
                button: PointerButton::Primary,
                pos,
                pressed,
                modifiers: Modifiers::NONE,
            }],
        );
    }
    tick(ctx, overlay, vec![])
}

#[test]
fn action_strip_exposes_tools_and_keeps_output_in_reach_while_marking() {
    let (ctx, mut overlay) = scene();
    let z = Zone::new(136, 150, 966, 412);
    overlay.pick.set(Some(z));
    tick(&ctx, &mut overlay, vec![]);
    tick(&ctx, &mut overlay, vec![]);
    let mut positions = Vec::<Rect>::new();
    for label in [
        "方框",
        "箭头",
        "文字",
        "画笔",
        "马赛克",
        "序号",
        "撤销",
        "重做",
        "复制文字",
        "二维码",
        "长截图",
        "贴图",
        "另存",
        "复制",
        "刷新画面",
    ] {
        let rect = control(&ctx, label);
        assert!(ctx.viewport_rect().contains_rect(rect), "{label} {rect:?}");
        assert!(
            positions
                .iter()
                .all(|prev| !prev.intersects(rect.shrink(0.5))),
            "{label}"
        );
        positions.push(rect);
    }
    click(&ctx, &mut overlay, control(&ctx, "箭头").center());
    assert!(overlay.annotate && overlay.board.tool == Tool::Arrow);
    drag(
        &ctx,
        &mut overlay,
        Pos2::new(144., 124.),
        Pos2::new(334., 214.),
    );
    assert!(!overlay.board.empty());
    click(&ctx, &mut overlay, control(&ctx, "撤销").center());
    assert!(overlay.board.empty());
    click(&ctx, &mut overlay, control(&ctx, "重做").center());
    assert!(!overlay.board.empty());
    assert_eq!(overlay.pick.zone, Some(z));
    let result = click(&ctx, &mut overlay, control(&ctx, "贴图").center())
        .unwrap_or_else(|| poll(&ctx, &overlay));
    let Done::Pin(pixels, Some(at)) = result else {
        panic!()
    };
    assert_eq!(at, overlay.base.crop(z));
    assert_eq!(pixels.dimensions(), (966, 412));
}
