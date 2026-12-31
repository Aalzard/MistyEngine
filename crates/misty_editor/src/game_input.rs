//! Keyboard/mouse for scripts while playing, using the familiar key names
//! ("w", "space", "left shift", "up", "return", "escape", "1", "f1"), and gamepads.

use std::cell::RefCell;

use egui::{Event, Key, PointerButton};
use misty_engine::input::touch::TouchEvent;
use misty_engine::input::{Gamepads, Joystick, TouchTracker};
use misty_engine::scripting::Input;

thread_local! {
    /// Opened on the first Play frame (the UI thread owns it). Leaked on purpose: gilrs joins
    /// its worker thread on drop, which panics in a thread-local destructor at process exit.
    static GAMEPADS: &'static RefCell<Gamepads> = Box::leak(Box::default());
    /// Fingers on the Game view between frames.
    static TOUCHES: RefCell<TouchTracker> = RefCell::default();
}

/// Connected gamepads this frame. They reach the game even without Game view focus, since
/// the editor UI doesn't use them.
pub fn gamepads() -> Vec<Joystick> {
    GAMEPADS.with(|g| g.borrow_mut().poll())
}

/// Send the motor speeds scripts asked for to the pads: (slot, low, high).
pub fn set_rumble(motors: Vec<(usize, f32, f32)>) {
    GAMEPADS.with(|g| {
        let mut g = g.borrow_mut();
        for (pad, low, high) in motors {
            g.set_motor_speeds(pad, low, high);
        }
    });
}

/// Stop every pad's motors (Play stopped).
pub fn stop_rumble() {
    GAMEPADS.with(|g| g.borrow_mut().stop_rumble());
}

/// Script-facing name of an egui key.
pub fn key_name(key: Key) -> String {
    match key {
        Key::Space => "space".into(),
        Key::Enter => "return".into(),
        Key::Escape => "escape".into(),
        Key::Tab => "tab".into(),
        Key::Backspace => "backspace".into(),
        Key::Delete => "delete".into(),
        Key::ArrowUp => "up".into(),
        Key::ArrowDown => "down".into(),
        Key::ArrowLeft => "left".into(),
        Key::ArrowRight => "right".into(),
        Key::Num0 => "0".into(),
        Key::Num1 => "1".into(),
        Key::Num2 => "2".into(),
        Key::Num3 => "3".into(),
        Key::Num4 => "4".into(),
        Key::Num5 => "5".into(),
        Key::Num6 => "6".into(),
        Key::Num7 => "7".into(),
        Key::Num8 => "8".into(),
        Key::Num9 => "9".into(),
        other => other.name().to_lowercase(),
    }
}

/// The game image's size in pixels: `view` at `px` pixels per point. Rounding errors of the UI
/// scale don't cost a pixel (a 1920 wide window at scale 1.1 is 1920 pixels, not 1919).
pub fn view_pixels(view: egui::Rect, px: f32) -> [u32; 2] {
    [view.width(), view.height()].map(|v| (v * px + 0.01) as u32)
}

/// This frame's input as scripts see it; `view` = the game image's screen rect (UI clicks
/// use its pixels). With the cursor `locked` (`Cursor.lockState`), the mouse delta is the raw
/// device motion, since the pointer itself no longer moves.
pub fn capture(ctx: &egui::Context, view: egui::Rect, locked: bool) -> Input {
    ctx.input(|i| {
        let mut input = Input::default();
        let ppp = i.pixels_per_point;
        // Same pixel size the Game view renders at (Quality ▸ Render Scale included).
        let px = ppp * misty_engine::quality::active().render_scale;
        let [w, h] = view_pixels(view, px);
        input.screen_size = glam::Vec2::new(w as f32, h as f32);
        input.mouse_position = i
            .pointer
            .hover_pos()
            .filter(|p| view.contains(*p))
            .map(|p| glam::Vec2::new(p.x - view.min.x, p.y - view.min.y) * px);
        for k in &i.keys_down {
            input.held.insert(key_name(*k));
        }
        // Modifiers are not keys in egui; expose them like the usual shift/ctrl/alt keys.
        let m = i.modifiers;
        for (on, name) in [
            (m.shift, "left shift"),
            (m.ctrl, "left ctrl"),
            (m.alt, "left alt"),
        ] {
            if on {
                input.held.insert(name.into());
            }
        }
        for e in &i.events {
            match e {
                Event::Key {
                    key,
                    pressed,
                    repeat,
                    ..
                } => {
                    // Auto-repeats only reach UI text editing.
                    if *pressed {
                        input.typed.push(key_name(*key));
                    }
                    if !*repeat {
                        let set = if *pressed {
                            &mut input.pressed
                        } else {
                            &mut input.released
                        };
                        set.insert(key_name(*key));
                    }
                }
                Event::Text(t) | Event::Paste(t) => input.text.push_str(t),
                Event::Touch { id, phase, pos, .. } => {
                    let p = glam::Vec2::new(pos.x - view.min.x, pos.y - view.min.y) * px;
                    let e = match phase {
                        egui::TouchPhase::Start => TouchEvent::Start(id.0, p),
                        egui::TouchPhase::Move => TouchEvent::Move(id.0, p),
                        egui::TouchPhase::End => TouchEvent::End(id.0, p),
                        egui::TouchPhase::Cancel => TouchEvent::Cancel(id.0, p),
                    };
                    TOUCHES.with(|t| t.borrow_mut().event(e));
                }
                _ => {}
            }
        }
        let wheel = i.smooth_scroll_delta * ppp;
        input.scroll_delta = glam::Vec2::new(wheel.x, wheel.y);
        for (b, idx) in [
            (PointerButton::Primary, 0),
            (PointerButton::Secondary, 1),
            (PointerButton::Middle, 2),
        ] {
            input.mouse_held[idx] = i.pointer.button_down(b);
            input.mouse_pressed[idx] = i.pointer.button_pressed(b);
            input.mouse_released[idx] = i.pointer.button_released(b);
        }
        input.touches = TOUCHES.with(|t| t.borrow_mut().frame());
        input.mouse_delta = if locked {
            let raw = i.events.iter().fold(egui::Vec2::ZERO, |acc, e| match e {
                Event::MouseMoved(d) => acc + *d,
                _ => acc,
            });
            glam::Vec2::new(raw.x, raw.y)
        } else {
            let d = i.pointer.delta();
            glam::Vec2::new(d.x, d.y)
        };
        input
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_pixels_match_the_window_at_every_ui_scale() {
        for scale in [1.0, 1.1, 1.25, 1.3, 1.5, 1.75, 2.0_f32] {
            for [w, h] in [[1920u32, 1080], [2560, 1440], [3840, 2160]] {
                let size = egui::vec2(w as f32 / scale, h as f32 / scale);
                let view = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
                assert_eq!(view_pixels(view, scale), [w, h], "scale {scale}");
            }
        }
    }

    #[test]
    fn familiar_key_names() {
        assert_eq!(key_name(Key::W), "w");
        assert_eq!(key_name(Key::Space), "space");
        assert_eq!(key_name(Key::ArrowLeft), "left");
        assert_eq!(key_name(Key::Num3), "3");
        assert_eq!(key_name(Key::F1), "f1");
    }
}
