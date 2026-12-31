//! The mouse cursor while a game plays in the editor, or an editor script holds it: hidden,
//! locked or confined, in force every frame until it changes.
//!
//! Two things used to break it (0.5.4):
//! - "Hide" was sent to the window once. egui-winit makes the cursor visible again each time
//!   the cursor icon changes (`set_cursor_icon_inner`), so the next hovered button or resize
//!   edge showed it. While it is hidden, the frame's icon is now [`CursorIcon::None`], set
//!   after every widget had its say, which egui-winit turns into "hidden".
//! - Windows lets any program drop the cursor's clip rectangle, and drops it itself when the
//!   window loses the focus; winit does not notice. The lock is now checked against the system
//!   each frame, and taken again when it is gone.

use std::sync::Arc;

use egui::viewport::CursorGrab;
use egui::{Context, CursorIcon, Id, Pos2, ViewportCommand};
use misty_engine::scripting::{CursorLockMode, CursorState};

use crate::state::{EditorState, PlayState};

/// The cursor as last sent to the window.
#[derive(Default)]
pub struct CursorControl {
    applied: CursorState,
    /// Where the locked cursor sits.
    centre: Option<Pos2>,
    /// The end-of-frame callback that keeps the icon hidden is registered.
    hook: bool,
}

/// What the window and the system say about the cursor (tests give their own).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seen {
    /// The editor window has the focus.
    pub focused: bool,
    /// The system still holds the cursor in place (`None`: this platform can't tell).
    pub held: Option<bool>,
    /// The system still draws it (`None`: this platform can't tell).
    pub drawn: Option<bool>,
}

impl Seen {
    fn now(ctx: &Context) -> Self {
        let (focused, over) = ctx.input(|i| {
            (
                i.viewport().focused.unwrap_or(true),
                i.pointer.latest_pos().is_some(),
            )
        });
        Self {
            focused,
            held: system::held(),
            // Outside the window the cursor is another program's.
            drawn: over.then(system::drawn).flatten(),
        }
    }
}

fn hidden_id() -> Id {
    Id::new("misty_cursor_hidden")
}

/// What the cursor should be now: an editor script's wish first, then the game's while it has
/// the input. Escape frees it, and so does another program taking the focus.
pub fn wanted(s: &EditorState, window_focused: bool) -> CursorState {
    let c = &s.editor_scripts.control;
    if !window_focused || c.cursor_freed {
        return CursorState::default();
    }
    if let Some(script) = c.cursor {
        return script;
    }
    match s.runtime.as_ref() {
        Some(r) if s.play == PlayState::Playing && s.game_view.focused => r.cursor(),
        _ => CursorState::default(),
    }
}

impl CursorControl {
    /// The cursor is held in place, so its movement comes as raw motion only.
    pub fn locked(&self) -> bool {
        self.applied.lock == CursorLockMode::Locked
    }

    /// First thing in a frame, before anything can take the key: Escape frees the cursor,
    /// whatever the game and the scripts want. True when it did.
    pub fn escape(&mut self, ctx: &Context, s: &mut EditorState) -> bool {
        let pressed = ctx.input(|i| {
            i.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::Key {
                        key: egui::Key::Escape,
                        pressed: true,
                        ..
                    }
                )
            })
        });
        if !pressed || self.applied == CursorState::default() {
            return false;
        }
        s.editor_scripts.control.cursor_freed = true;
        // Scripts read `Cursor.lockState == None` and may take it again on a click.
        if let Some(r) = s.runtime.as_ref() {
            r.release_cursor();
        }
        true
    }

    /// Once a frame, after the game ran: make the window's cursor what it should be.
    pub fn sync(&mut self, ctx: &Context, s: &mut EditorState) {
        // The game let go after Escape: when it locks again (its menu closed), that counts.
        // One that locks every frame never lets go, and waits for a click.
        let control = &mut s.editor_scripts.control;
        if control.cursor_freed
            && control.cursor.is_none()
            && s.runtime
                .as_ref()
                .is_none_or(|r| r.cursor() == CursorState::default())
        {
            control.cursor_freed = false;
        }
        let seen = Seen::now(ctx);
        let wanted = wanted(s, seen.focused);
        self.apply(ctx, wanted, s.game_view.view_rect, seen);
    }

    /// Send what changed, or what the system dropped. Commands wake the editor for another
    /// frame, so nothing is sent while the cursor is as it should be (Play mode's frame rate
    /// limit would not hold otherwise).
    pub fn apply(&mut self, ctx: &Context, wanted: CursorState, view: egui::Rect, seen: Seen) {
        self.keep_hidden(ctx, !wanted.visible);
        let screen = ctx.content_rect();
        let centre = match view.is_finite() && view.is_positive() && screen.intersects(view) {
            true => view.intersect(screen).center(),
            false => screen.center(),
        };
        let locked = wanted.lock == CursorLockMode::Locked;
        let moved = self.centre.is_some_and(|c| c.distance(centre) > 1.0);
        let lost = seen.focused && seen.held == Some(false);
        let grab = match wanted.lock {
            CursorLockMode::None => CursorGrab::None,
            CursorLockMode::Locked => CursorGrab::Locked,
            CursorLockMode::Confined => CursorGrab::Confined,
        };
        if wanted.lock != self.applied.lock || (locked && (moved || lost)) {
            if locked {
                // The lock holds the cursor where it is: move it to the centre first (which
                // the old lock would stop).
                ctx.send_viewport_cmd(ViewportCommand::CursorGrab(CursorGrab::None));
                ctx.send_viewport_cmd(ViewportCommand::CursorPosition(centre));
                // X11 can't lock: the window's edges hold it there.
                if cfg!(target_os = "linux") {
                    ctx.send_viewport_cmd(ViewportCommand::CursorGrab(CursorGrab::Confined));
                }
            }
            ctx.send_viewport_cmd(ViewportCommand::CursorGrab(grab));
            self.centre = locked.then_some(centre);
        } else if locked && cfg!(target_os = "linux") && drifted(ctx, centre, view) {
            ctx.send_viewport_cmd(ViewportCommand::CursorPosition(centre));
        }
        if wanted.visible != self.applied.visible {
            ctx.send_viewport_cmd(ViewportCommand::CursorVisible(wanted.visible));
        } else if !wanted.visible && seen.focused && seen.drawn == Some(true) {
            // winit skips a "hide" that repeats its last one.
            ctx.send_viewport_cmd(ViewportCommand::CursorVisible(true));
            ctx.send_viewport_cmd(ViewportCommand::CursorVisible(false));
        }
        self.applied = wanted;
    }

    /// Hold the frame's cursor icon at "none" while `hidden`.
    fn keep_hidden(&mut self, ctx: &Context, hidden: bool) {
        if !std::mem::replace(&mut self.hook, true) {
            // At the end of the frame: panels, windows, drags and the resize edges all set an
            // icon, some of them after the editor's own code.
            ctx.on_end_pass(
                "misty_cursor",
                Arc::new(|ui: &mut egui::Ui| {
                    let ctx = ui.ctx();
                    if ctx.data(|d| d.get_temp::<bool>(hidden_id())) == Some(true) {
                        ctx.output_mut(|o| {
                            o.cursor_icon = CursorIcon::None;
                            o.cursor_image = None;
                        });
                    }
                }),
            );
        }
        ctx.data_mut(|d| d.insert_temp(hidden_id(), hidden));
    }
}

/// The confined (not locked) cursor wandered a quarter of the view away from its centre.
fn drifted(ctx: &Context, centre: Pos2, view: egui::Rect) -> bool {
    let limit = (view.width().min(view.height()) / 4.0).max(20.0);
    ctx.input(|i| i.pointer.latest_pos())
        .is_some_and(|p| p.distance(centre) > limit)
}

/// What Windows says about the cursor: programs share one, so winit's own notes can be wrong.
#[cfg(windows)]
mod system {
    #[repr(C)]
    #[derive(Default)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[repr(C)]
    struct CursorInfo {
        size: u32,
        flags: u32,
        cursor: isize,
        x: i32,
        y: i32,
    }

    const CURSOR_SHOWING: u32 = 1;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetClipCursor(rect: *mut Rect) -> i32;
        fn GetCursorInfo(info: *mut CursorInfo) -> i32;
    }

    /// The clip rectangle is the single point a lock sets.
    pub fn held() -> Option<bool> {
        let mut r = Rect::default();
        // SAFETY: the pointer is to a live RECT of the layout the call fills in.
        let ok = unsafe { GetClipCursor(&mut r) } != 0;
        ok.then_some(r.right - r.left <= 2 && r.bottom - r.top <= 2)
    }

    pub fn drawn() -> Option<bool> {
        let mut i = CursorInfo {
            size: std::mem::size_of::<CursorInfo>() as u32,
            flags: 0,
            cursor: 0,
            x: 0,
            y: 0,
        };
        // SAFETY: the pointer is to a live CURSORINFO with its size filled in.
        let ok = unsafe { GetCursorInfo(&mut i) } != 0;
        ok.then_some(i.flags & CURSOR_SHOWING != 0)
    }
}

#[cfg(not(windows))]
mod system {
    pub fn held() -> Option<bool> {
        None
    }

    pub fn drawn() -> Option<bool> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HIDDEN: CursorState = CursorState {
        lock: CursorLockMode::Locked,
        visible: false,
    };
    const OK: Seen = Seen {
        focused: true,
        held: Some(true),
        drawn: Some(false),
    };

    /// One frame: a widget asks for `icon`, like a hovered splitter. The commands sent and the
    /// icon the window gets.
    fn frame(
        ctx: &Context,
        c: &mut CursorControl,
        wanted: CursorState,
        seen: Seen,
        icon: CursorIcon,
    ) -> (Vec<ViewportCommand>, CursorIcon) {
        let view = egui::Rect::from_min_size(egui::pos2(100.0, 50.0), egui::vec2(400.0, 300.0));
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            c.apply(ui.ctx(), wanted, view, seen);
            ui.ctx().set_cursor_icon(icon);
        });
        out.textures_delta.clear();
        (
            out.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .clone(),
            out.platform_output.cursor_icon,
        )
    }

    /// The bug of 0.5.4: the icon of a hovered widget showed the cursor again. Ten seconds of
    /// a fast mouse at 60 frames a second, over a different widget every frame.
    #[test]
    fn stays_hidden_whatever_the_interface_wants() {
        let ctx = Context::default();
        let mut c = CursorControl::default();
        let (sent, icon) = frame(&ctx, &mut c, HIDDEN, OK, CursorIcon::Default);
        assert_eq!(icon, CursorIcon::None);
        assert!(sent.contains(&ViewportCommand::CursorVisible(false)));
        let at = sent
            .iter()
            .position(|c| *c == ViewportCommand::CursorPosition(egui::pos2(300.0, 200.0)));
        let lock = sent
            .iter()
            .position(|c| *c == ViewportCommand::CursorGrab(CursorGrab::Locked));
        assert!(at.is_some() && at < lock, "centred, then locked: {sent:?}");
        let icons = [
            CursorIcon::Text,
            CursorIcon::ResizeHorizontal,
            CursorIcon::PointingHand,
            CursorIcon::Default,
        ];
        for n in 0..600 {
            let (sent, icon) = frame(&ctx, &mut c, HIDDEN, OK, icons[n % icons.len()]);
            assert_eq!(icon, CursorIcon::None, "frame {n}");
            assert!(sent.is_empty(), "nothing to repair, so no extra frame");
        }
        let (sent, icon) = frame(&ctx, &mut c, Default::default(), OK, CursorIcon::Text);
        assert_eq!(icon, CursorIcon::Text, "the interface has it back");
        assert!(sent.contains(&ViewportCommand::CursorVisible(true)));
        assert!(sent.contains(&ViewportCommand::CursorGrab(CursorGrab::None)));
    }

    #[test]
    fn a_lock_or_hide_the_system_dropped_is_taken_again() {
        let ctx = Context::default();
        let mut c = CursorControl::default();
        frame(&ctx, &mut c, HIDDEN, OK, CursorIcon::Default);
        let dropped = Seen {
            held: Some(false),
            ..OK
        };
        let (sent, _) = frame(&ctx, &mut c, HIDDEN, dropped, CursorIcon::Default);
        assert!(sent.contains(&ViewportCommand::CursorGrab(CursorGrab::Locked)));
        assert!(!sent.contains(&ViewportCommand::CursorVisible(false)));
        let shown = Seen {
            drawn: Some(true),
            ..OK
        };
        let (sent, _) = frame(&ctx, &mut c, HIDDEN, shown, CursorIcon::Default);
        assert_eq!(
            sent,
            [
                ViewportCommand::CursorVisible(true),
                ViewportCommand::CursorVisible(false)
            ]
        );
        assert!(
            frame(&ctx, &mut c, HIDDEN, OK, CursorIcon::Default)
                .0
                .is_empty()
        );
    }
}
