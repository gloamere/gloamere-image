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
