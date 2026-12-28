//! Protocol-to-egui translation, independent of the window and named pipe.
use crate::Command;
use egui::{Event, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2, Vec2};

pub fn events(command: &Command, position: Option<Pos2>) -> Result<Vec<Event>, String> {
    let click = |position: Pos2| {
        vec![
            Event::PointerMoved(position),
            Event::PointerButton {
                pos: position,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            Event::PointerButton {
                pos: position,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ]
    };
    match command {
        Command::ClickAt(x, y) => Ok(click(Pos2::new(*x, *y))),
        Command::Click(_) | Command::MenuPath(_) => {
            Ok(click(position.ok_or("控件不可见或已禁用")?))
        }
        Command::Pointer { x, y, pressed } => {
            let pos = Pos2::new(*x, *y);
            Ok(vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: *pressed,
                    modifiers: Modifiers::NONE,
                },
            ])
        }
        Command::MoveTo(x, y) => Ok(vec![Event::PointerMoved(Pos2::new(*x, *y))]),
        Command::Type(text) => Ok(vec![Event::Text(text.clone())]),
        Command::Wheel { delta, .. } => Ok(vec![
            Event::PointerMoved(position.ok_or("控件不可见或已禁用")?),
            Event::MouseWheel {
                unit: MouseWheelUnit::Point,
                phase: egui::TouchPhase::Move,
                delta: Vec2::new(0.0, *delta),
                modifiers: Modifiers::NONE,
            },
        ]),
        Command::Key(shortcut) => {
            let mut modifiers = Modifiers::NONE;
            let mut parts: Vec<_> = shortcut.split('+').collect();
            let name = parts.pop().ok_or("按键无效")?;
            for modifier in parts {
                match modifier.to_ascii_lowercase().as_str() {
                    "ctrl" | "control" => {
                        modifiers.ctrl = true;
                        modifiers.command = true;
                    }
                    "shift" => modifiers.shift = true,
                    "alt" => modifiers.alt = true,
                    _ => return Err("修饰键无效".into()),
                }
            }
            let lower = name.to_ascii_lowercase();
            let key = match lower.as_str() {
                "enter" | "return" => Some(Key::Enter),
                "escape" | "esc" => Some(Key::Escape),
                "space" => Some(Key::Space),
                "tab" => Some(Key::Tab),
                "left" => Some(Key::ArrowLeft),
                "right" => Some(Key::ArrowRight),
                "up" => Some(Key::ArrowUp),
                "down" => Some(Key::ArrowDown),
                _ => Key::from_name(name).or_else(|| Key::from_name(&name.to_ascii_uppercase())),
            }
            .ok_or("按键无效")?;
            let mut events = vec![Event::ModifiersChanged(modifiers)];
            events.extend([true, false].into_iter().map(|pressed| Event::Key {
                key,
                physical_key: Some(key),
                pressed,
                repeat: false,
                modifiers,
            }));
            Ok(events)
        }
        _ => Err("此命令不能转换为输入事件".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_drag_spans_frames_without_a_second_click() {
        for (verb, down) in [("press", true), ("release", false)] {
            let cmd = crate::parse(&format!("{verb} 72 18")).unwrap();
            assert!(matches!(events(&cmd,None).unwrap().as_slice(),
                [Event::PointerMoved(_),Event::PointerButton{pressed,..}] if *pressed==down));
        }
        assert!(crate::parse("press NaN 1").is_err());
    }

    #[test]
    fn translated_click_activates_a_real_egui_button() {
        let ctx = egui::Context::default();
        let mut rect = egui::Rect::NOTHING;
        let draw = |ui: &mut egui::Ui, rect: &mut egui::Rect, clicked: &mut bool| {
            let response = ui.allocate_response(egui::vec2(80.0, 40.0), egui::Sense::click());
            *rect = response.rect;
            *clicked |= response.clicked();
        };
        let mut clicked = false;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ctx| {
            draw(ctx, &mut rect, &mut clicked)
        });
        output.textures_delta.clear();
        let input = egui::RawInput {
            events: events(&Command::Click("button".into()), Some(rect.center())).unwrap(),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ctx| draw(ctx, &mut rect, &mut clicked));
        output.textures_delta.clear();
        assert!(clicked);
    }

    #[test]
    fn keyboard_shortcut_preserves_modifiers_and_key_release() {
        let events = events(&Command::Key("ctrl+shift+s".into()), None).unwrap();
        assert!(
            matches!(&events[1], Event::Key { key: egui::Key::S, pressed: true, modifiers, .. } if modifiers.ctrl && modifiers.shift && modifiers.command)
        );
        assert!(matches!(
            &events[2],
            Event::Key {
                key: egui::Key::S,
                pressed: false,
                ..
            }
        ));
        assert!(super::events(&Command::Key("not-a-key".into()), None).is_err());
        assert_eq!(
            super::events(&Command::Type("hello world".into()), None).unwrap(),
            vec![Event::Text("hello world".into())]
        );
        let ctx = egui::Context::default();
        let mut observed = false;
        let mut output = ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                observed = ui.input(|input| {
                    input.modifiers.ctrl && input.modifiers.shift && input.key_pressed(egui::Key::S)
                });
            },
        );
        output.textures_delta.clear();
        assert!(observed, "viewer shortcuts inspect InputState modifiers");
    }
}
