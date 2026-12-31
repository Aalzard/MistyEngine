//! Play Full Screen (the Scene Viewer's Play menu): while the game runs, the editor's own
//! window covers the whole monitor and draws nothing but the game, as a build does. Pause and
//! Stop bring the editor back; resuming goes full screen again.
//!
//! It is the same window and GPU device as the editor (borderless, like the player's
//! Fullscreen Window mode), so no second swapchain or renderer is made. The monitor is the one
//! the editor is on.

use std::time::Instant;

use egui::{Align2, Color32, FontId, Ui, ViewportCommand, vec2};

use crate::i18n::tr;
use crate::state::EditorState;

/// How long the shortcut reminder shows, and the part of it that fades out (seconds).
const HINT: f32 = 3.0;
const HINT_FADE: f32 = 0.6;

/// The window's side of full screen: what it was last told, and since when.
#[derive(Default)]
pub struct FullScreen {
    applied: Option<bool>,
    since: Option<Instant>,
}

impl FullScreen {
    /// Make the window follow `wanted`; true when that changed it.
    pub fn sync(&mut self, ctx: &egui::Context, wanted: bool) -> bool {
        if self.applied == Some(wanted) {
            return false;
        }
        let first = self.applied.replace(wanted).is_none();
        self.since = wanted.then(Instant::now);
        if first && !wanted {
            // The window geometry is saved now and then: a session that died in full screen
            // would open like that again.
            if ctx.input(|i| i.viewport().fullscreen) == Some(true) {
                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
                ctx.send_viewport_cmd(ViewportCommand::Maximized(true));
            }
            return false;
        }
        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(wanted));
        ctx.request_repaint();
        true
    }

    /// "Ctrl+P: stop…" at the top for the first seconds: nothing else on screen says how to leave.
    pub fn hint(&self, ui: &Ui, playing: bool) {
        let Some(alpha) = self
            .since
            .and_then(|t| hint_alpha(t.elapsed().as_secs_f32()))
        else {
            return;
        };
        let color = Color32::WHITE.gamma_multiply(alpha);
        let text = match playing {
            true => tr!("Ctrl+P: stop    Ctrl+Shift+P: pause and show the editor"),
            false => tr!("Esc: leave full screen    Ctrl+P: play"),
        };
        let painter = ui.painter();
        let galley = painter.layout_no_wrap(text.to_string(), FontId::proportional(14.0), color);
        let screen = ui.max_rect();
        let rect = Align2::CENTER_TOP.anchor_size(
            screen.center_top() + vec2(0.0, 24.0),
            galley.size() + vec2(28.0, 16.0),
        );
        painter.rect_filled(rect, 6.0, Color32::from_black_alpha((190.0 * alpha) as u8));
        painter.galley(rect.min + vec2(14.0, 8.0), galley, color);
        ui.ctx().request_repaint();
    }
}

/// The reminder's opacity `t` seconds in (`None` once it is gone).
fn hint_alpha(t: f32) -> Option<f32> {
    (t < HINT).then(|| ((HINT - t) / HINT_FADE).clamp(0.0, 1.0))
}

/// The keyboard and mouse belong to the game from the first full screen frame: no text field or
/// palette of the hidden editor keeps them.
pub fn take_input(ctx: &egui::Context, s: &mut EditorState) {
    s.game_view.focused = true;
    crate::search::close(s);
    ctx.memory_mut(|m| {
        if let Some(id) = m.focused() {
            m.surrender_focus(id);
        }
    });
}

/// Whether the window waits for the display. Full screen follows Project Settings ▸ Player, as
/// the build will; otherwise the Scene Viewer's VSync toggle decides.
pub fn vsync(s: &mut EditorState) -> bool {
    if s.full_screen() {
        return s.project_settings.player.as_ref().is_none_or(|p| p.vsync);
    }
    *s.game_view
        .vsync
        .get_or_insert_with(crate::hub::config::editor_vsync)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panels::game::PLAY_FULL_SCREEN;
    use crate::project::ProjectBrowser;
    use crate::state::PlayState;

    /// Full screen commands sent in one frame that asks for `wanted`.
    fn frame(ctx: &egui::Context, fs: &mut FullScreen, wanted: bool, window: bool) -> Vec<bool> {
        let mut input = egui::RawInput::default();
        input
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .fullscreen = Some(window);
        let mut out = ctx.run_ui(input, |ui| {
            fs.sync(ui.ctx(), wanted);
        });
        out.textures_delta.clear();
        out.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .filter_map(|c| match c {
                ViewportCommand::Fullscreen(on) => Some(*on),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_window_is_told_once_per_change() {
        let ctx = egui::Context::default();
        let mut fs = FullScreen::default();
        assert!(frame(&ctx, &mut fs, false, false).is_empty());
        assert_eq!(frame(&ctx, &mut fs, true, false), [true]);
        assert!(frame(&ctx, &mut fs, true, true).is_empty());
        assert_eq!(frame(&ctx, &mut fs, false, true), [false]);
        assert!(frame(&ctx, &mut fs, false, false).is_empty());
    }

    #[test]
    fn a_window_restored_in_full_screen_goes_back() {
        let ctx = egui::Context::default();
        let mut fs = FullScreen::default();
        assert_eq!(frame(&ctx, &mut fs, false, true), [false]);
        // Later the window is the user's own business.
        assert!(frame(&ctx, &mut fs, false, true).is_empty());
    }

    #[test]
    fn full_screen_only_while_the_game_runs_and_with_the_players_vsync() {
        let root = std::env::temp_dir().join(format!("misty_full_screen_{}", std::process::id()));
        std::fs::create_dir_all(root.join("Assets")).unwrap();
        let mut s = EditorState::new(ProjectBrowser::open(root.clone()));
        s.game_view.play_mode_target = PLAY_FULL_SCREEN;
        s.game_view.vsync = Some(true);
        let player = s.project_settings.player.get_or_insert_default();
        player.vsync = false;
        for (play, full) in [
            (PlayState::Edit, false),
            (PlayState::Playing, true),
            (PlayState::Paused, false),
        ] {
            s.play = play;
            assert_eq!(s.full_screen(), full, "{play:?}");
            assert_eq!(vsync(&mut s), !full, "{play:?}");
        }
        s.play = PlayState::Playing;
        s.game_view.play_mode_target = 0;
        assert!(!s.full_screen());
        // By hand, whatever the Play menu says; paused still shows the editor.
        s.set_full_screen(true);
        assert!(s.full_screen());
        s.play = PlayState::Paused;
        assert!(!s.full_screen());
        s.play = PlayState::Edit;
        assert!(s.full_screen());
        // Stop always goes back to the editor.
        crate::play::start(&mut s);
        assert!(s.full_screen());
        crate::play::stop(&mut s);
        assert!(!s.full_screen());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_hint_fades_out() {
        assert_eq!(hint_alpha(0.0), Some(1.0));
        assert!(hint_alpha(HINT - HINT_FADE / 2.0).unwrap() < 0.6);
        assert_eq!(hint_alpha(HINT), None);
    }
}
