//! What editor scripts control of the editor, in the whole editor app without a window: keys
//! and clicks go in as the system would send them, window commands come out.

use egui::{Event, Key, Modifiers, PointerButton, Pos2, ViewportCommand, pos2};
use egui_dock::DockState;

use super::control::Bars;
use super::*;
use crate::app::EditorApp;
use crate::layout::Tab;
use crate::state::PlayState;

const FULL_SCREEN: &str = include_str!("../../../../docs/samples/editor/FullScreenGame.lua");
const HIDDEN_MOUSE: &str = include_str!("../../../../docs/samples/editor/HiddenMouse.lua");

/// The editor on a temporary project, frame by frame.
struct Editor {
    app: EditorApp,
    ctx: egui::Context,
    frame: eframe::Frame,
    root: PathBuf,
    time: f64,
    focused: bool,
    /// Every window command so far.
    sent: Vec<ViewportCommand>,
    icon: egui::CursorIcon,
}

impl Editor {
    fn new(name: &str, script: &str) -> Self {
        Self::with(name, &[("Assets/Editor/Test.lua", script)])
    }

    fn with(name: &str, files: &[(&str, &str)]) -> Self {
        let root =
            std::env::temp_dir().join(format!("misty_control_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Assets")).unwrap();
        for (rel, text) in files {
            let path = root.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let ctx = egui::Context::default();
        let app = EditorApp::start(
            &ctx,
            None,
            root.clone(),
            crate::updater::Updater::disabled(),
        );
        let mut e = Self {
            app,
            ctx,
            frame: eframe::Frame::_new_kittest(),
            root,
            time: 0.0,
            focused: true,
            sent: Vec::new(),
            icon: egui::CursorIcon::Default,
        };
        // Autosave prompts and the like stay out of the way; panels take their places.
        e.frames(3);
        e.sent.clear();
        e
    }

    fn frame(&mut self, events: Vec<Event>) {
        self.time += 1.0 / 60.0;
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                Pos2::ZERO,
                egui::vec2(1600.0, 900.0),
            )),
            time: Some(self.time),
            focused: self.focused,
            events,
            ..Default::default()
        };
        let v = input.viewports.entry(egui::ViewportId::ROOT).or_default();
        let rect = egui::Rect::from_min_size(pos2(40.0, 30.0), egui::vec2(1600.0, 900.0));
        v.focused = Some(self.focused);
        v.inner_rect = Some(rect);
        v.outer_rect = Some(rect);
        v.maximized = Some(false);
        v.monitor_size = Some(egui::vec2(2560.0, 1440.0));
        let (app, frame) = (&mut self.app, &mut self.frame);
        let mut out = self
            .ctx
            .clone()
            .run_ui(input, |ui| eframe::App::ui(app, ui, frame));
        out.textures_delta.clear();
        self.sent.extend(
            out.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .clone(),
        );
        self.icon = out.platform_output.cursor_icon;
    }

    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.frame(Vec::new());
        }
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) {
        let press = |pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        };
        self.frame(vec![press(true)]);
        self.frame(vec![press(false)]);
        self.frames(1);
    }

    fn click(&mut self, at: Pos2) {
        let press = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        // Both in one frame, as a slow frame sees a quick click.
        self.frame(vec![Event::PointerMoved(at), press(true), press(false)]);
        self.frames(2);
    }

    fn state(&mut self) -> &mut EditorState {
        self.app.test_state()
    }

    fn lua(&mut self, code: &str) -> Result<(), String> {
        let r = call(self.state(), CALL_BUDGET, |lua| {
            let chunk = lua.load(code).set_name("test");
            chunk.exec().map_err(|e| describe(&e))
        });
        r.expect("editor scripts are loaded")
    }

    fn eval(&mut self, expr: &str) -> String {
        let r = call(self.state(), CALL_BUDGET, |lua| {
            lua.load(format!("return tostring({expr})"))
                .eval::<String>()
                .unwrap_or_else(|e| format!("error: {}", describe(&e)))
        });
        r.expect("editor scripts are loaded")
    }

    fn errors(&mut self) -> Vec<String> {
        let entries = self.state().console.entries();
        entries
            .iter()
            .filter(|e| e.level == LogLevel::Error)
            .map(|e| e.message.clone())
            .collect()
    }

    /// The dock without screen positions.
    fn dock(&mut self) -> String {
        let dock: &DockState<Tab> = self.app.test_dock();
        serde_json::to_string(&crate::layouts::normalized(dock)).unwrap()
    }

    /// The panels in their places, whichever is in front (Play Focused brings the game forward,
    /// with or without scripts).
    fn places(&mut self) -> Vec<String> {
        let tabs = self.app.test_dock().iter_all_tabs();
        tabs.map(|(p, t)| format!("{p:?} {t:?}")).collect()
    }

    /// The commands sent since the last call.
    fn take(&mut self) -> Vec<ViewportCommand> {
        std::mem::take(&mut self.sent)
    }

    fn play(&mut self) {
        self.key(Key::P, Modifiers::COMMAND);
        assert_eq!(self.state().play, PlayState::Playing);
        self.frames(1);
    }

    fn stop(&mut self) {
        self.key(Key::P, Modifiers::COMMAND);
        assert_eq!(self.state().play, PlayState::Edit);
        self.frames(1);
    }

    fn bars(&mut self) -> Bars {
        self.state().editor_scripts.control.bars
    }
}

impl Drop for Editor {
    fn drop(&mut self) {
        eframe::App::on_exit(&mut self.app);
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn full(on: bool) -> ViewportCommand {
    ViewportCommand::Fullscreen(on)
}

// ---- the two samples ---------------------------------------------------------------------------

#[test]
fn sample_f11_fills_the_monitor_and_brings_the_layout_back() {
    let mut e = Editor::new("f11", FULL_SCREEN);
    // Another arrangement than the default, so "exactly as before" means something.
    e.lua("EditorPanels.Close('Console') EditorPanels.Open('Lighting')")
        .unwrap();
    e.frames(2);
    // While editing F11 is not the script's.
    e.key(Key::F11, Modifiers::NONE);
    assert!(!e.take().contains(&full(true)));
    e.play();
    let playing = e.dock();
    for round in 0..2 {
        e.key(Key::F11, Modifiers::NONE);
        assert!(e.take().contains(&full(true)), "round {round}");
        let view = e.state().game_view.view_rect;
        assert_eq!(view.size(), egui::vec2(1600.0, 900.0), "only the game");
        assert_eq!(e.eval("EditorWindow.fullScreen"), "true");
        e.key(Key::F11, Modifiers::NONE);
        assert!(e.take().contains(&full(false)), "round {round}");
        assert_eq!(e.dock(), playing);
        assert_eq!(e.bars(), Bars::default());
        assert!(e.state().game_view.view_rect.width() < 1600.0);
    }
    // Stop from full screen.
    e.key(Key::F11, Modifiers::NONE);
    e.take();
    e.stop();
    assert!(e.take().contains(&full(false)));
    assert_eq!(e.bars(), Bars::default());
    assert_eq!(e.dock(), playing);
    assert_eq!(e.eval("EditorPanels.Maximized()"), "nil");
    // And it works again in the next Play.
    e.play();
    e.key(Key::F11, Modifiers::NONE);
    assert!(e.take().contains(&full(true)));
    assert_eq!(e.errors(), Vec::<String>::new());
}

#[test]
fn sample_mouse_stays_hidden_for_ten_seconds_of_fast_movement() {
    let mut e = Editor::new("mouse", HIDDEN_MOUSE);
    e.play();
    let sent = e.take();
    assert!(sent.contains(&ViewportCommand::CursorVisible(false)));
    assert!(sent.contains(&ViewportCommand::CursorGrab(egui::CursorGrab::Locked)));
    let centre = e.state().game_view.view_rect.center();
    assert!(sent.contains(&ViewportCommand::CursorPosition(centre)));
    // Over menus, splitters, text fields and tabs, as if the lock did not hold at all.
    for n in 0..600 {
        let (x, y) = ((n * 397) % 1600, (n * 211) % 900);
        let to = pos2(x as f32, y as f32);
        e.frame(vec![
            Event::MouseMoved(egui::vec2(300.0, -200.0)),
            Event::PointerMoved(to),
        ]);
        assert_eq!(e.icon, egui::CursorIcon::None, "frame {n} at {to:?}");
    }
    let shown = ViewportCommand::CursorVisible(true);
    assert!(!e.take().contains(&shown));
    // Escape shows it, though the script never asked.
    e.key(Key::Escape, Modifiers::NONE);
    assert!(e.take().contains(&shown));
    assert_ne!(e.icon, egui::CursorIcon::None);
    e.frames(30);
    assert_eq!(e.eval("EditorCursor.hidden"), "false");
    // A click beside the game leaves it shown, one inside hides it.
    e.click(pos2(800.0, 890.0));
    assert_eq!(e.eval("EditorCursor.hidden"), "false");
    e.take();
    e.click(centre);
    assert!(e.take().contains(&ViewportCommand::CursorVisible(false)));
    // Another program in front: the mouse is the user's; back here it hides again.
    e.focused = false;
    e.frames(2);
    assert!(e.take().contains(&shown));
    e.focused = true;
    e.frames(2);
    assert!(e.take().contains(&ViewportCommand::CursorVisible(false)));
    // Stop gives it back.
    e.stop();
    assert!(e.take().contains(&shown));
    e.frames(2);
    assert_ne!(e.icon, egui::CursorIcon::None);
    assert_eq!(e.errors(), Vec::<String>::new());
}

/// 0.5.4: the game asked to hide the cursor, and it stayed visible.
#[test]
fn a_games_own_hidden_cursor_stays_hidden() {
    let game = "local M = {}\nfunction M:Update()\n  Cursor.visible = false\n  \
                Cursor.lockState = CursorLockMode.Locked\nend\nreturn M\n";
    let mut e = Editor::with("game_cursor", &[("Assets/Scripts/Hide.lua", game)]);
    let s = e.state();
    let o = s.scene.spawn("Player", None);
    s.scene.add(
        o,
        misty_engine::scene::Scripts {
            list: vec![misty_engine::scene::ScriptRef {
                path: "Assets/Scripts/Hide.lua".into(),
                ..Default::default()
            }],
        },
    );
    e.play();
    e.frames(2);
    for n in 0..60 {
        e.frame(vec![Event::PointerMoved(pos2(n as f32 * 26.0, 15.0))]);
        assert_eq!(e.icon, egui::CursorIcon::None, "frame {n}");
    }
    // It locks again every frame, and Escape still wins until a click.
    e.key(Key::Escape, Modifiers::NONE);
    e.frames(20);
    assert_ne!(e.icon, egui::CursorIcon::None);
    let centre = e.state().game_view.view_rect.center();
    e.click(centre);
    assert_eq!(e.icon, egui::CursorIcon::None);
}

// ---- window and panels -------------------------------------------------------------------------

#[test]
fn window_size_position_and_bars() {
    let mut e = Editor::new("window", "");
    assert_eq!(e.eval("EditorWindow.width"), "1600.0");
    assert_eq!(e.eval("EditorWindow.monitorHeight"), "1440.0");
    e.lua(
        "EditorWindow.SetSize(1280, 720) EditorWindow.SetPosition(10, 20) \
         EditorWindow.maximized = true EditorWindow.statusBar = false \
         EditorWindow.titleBar = false",
    )
    .unwrap();
    e.frames(2);
    let sent = e.take();
    assert!(sent.contains(&ViewportCommand::InnerSize(egui::vec2(1280.0, 720.0))));
    assert!(sent.contains(&ViewportCommand::OuterPosition(pos2(10.0, 20.0))));
    assert!(sent.contains(&ViewportCommand::Maximized(true)));
    assert_eq!(e.eval("EditorWindow.statusBar"), "false");
    assert_eq!(e.eval("EditorWindow.menuBar"), "true");
    let wrong = e.lua("EditorWindow.fulscreen = true").unwrap_err();
    assert!(wrong.contains("no such property"), "{wrong}");
    assert!(e.eval("EditorWindow.widht").starts_with("error"));
}

#[test]
fn panels_open_close_and_restore_exactly() {
    let mut e = Editor::new(
        "panels",
        "local w = ToolWindow('My Tool')\nfunction w:OnGUI() end",
    );
    let before = e.dock();
    e.lua("layout = EditorPanels.SaveLayout()").unwrap();
    e.lua(
        "EditorPanels.Close('Hierarchy') EditorPanels.Open('My Tool') EditorPanels.Focus('Game')",
    )
    .unwrap();
    // The change shows at once to the script, and in the editor a frame later.
    assert_eq!(e.eval("EditorPanels.IsOpen('Scene Tree')"), "false");
    e.frames(2);
    assert_ne!(e.dock(), before);
    assert_eq!(e.eval("EditorPanels.IsOpen('My Tool')"), "true");
    assert_eq!(e.eval("EditorPanels.IsVisible('Scene Viewer')"), "true");
    e.lua("EditorPanels.Maximize('My Tool')").unwrap();
    e.frames(2);
    assert_eq!(e.eval("EditorPanels.Maximized()"), "My Tool");
    assert_eq!(e.eval("EditorPanels.IsVisible('Scene Viewer')"), "false");
    e.lua("EditorPanels.RestoreLayout(layout)").unwrap();
    e.frames(2);
    assert_eq!(e.dock(), before);
    assert_eq!(e.eval("EditorPanels.Maximized()"), "nil");
    assert!(e.lua("EditorPanels.RestoreLayout('nonsense')").is_err());
    assert!(e.lua("EditorPanels.Open('Nothing')").is_err());
    e.lua("EditorPanels.LoadLayout('Wide')").unwrap();
    e.frames(2);
    assert_ne!(e.dock(), before);
    assert_eq!(e.errors(), Vec::<String>::new());
}

#[test]
fn stop_puts_back_panels_a_script_moved_while_playing() {
    let script = "Editor.On('PlayEntered', function()\n  EditorPanels.Close('Console')\n  \
                  EditorPanels.Close('Properties')\n  EditorWindow.SetSize(800, 600)\nend)";
    let mut e = Editor::new("moved", script);
    let before = e.places();
    e.play();
    assert_eq!(e.eval("EditorPanels.IsOpen('Console')"), "false");
    e.take();
    e.stop();
    assert_eq!(e.places(), before);
    let size = ViewportCommand::InnerSize(egui::vec2(1600.0, 900.0));
    assert!(e.take().contains(&size));
}

// ---- play mode, shortcuts, commands ------------------------------------------------------------

#[test]
fn play_mode_events_run_in_order() {
    let script = "log = {}\nfor _, n in ipairs({'PlayEntered', 'PlayExited', 'Paused', 'Resumed', \
                  'WindowFocus', 'GameViewFocus'}) do\n  \
                  Editor.On(n, function(v) log[#log + 1] = n .. tostring(v) end)\nend";
    let mut e = Editor::new("events", script);
    assert_eq!(e.eval("PlayMode.state"), "Edit");
    for (code, state) in [
        ("PlayMode.Start() PlayMode.Start()", "Playing"),
        ("PlayMode.Pause()", "Paused"),
        ("PlayMode.Step()", "Paused"),
        ("PlayMode.Resume()", "Playing"),
        ("PlayMode.Stop() PlayMode.Stop()", "Edit"),
        // Nothing to pause: the Pause button's "start paused" is not touched.
        ("PlayMode.Pause()", "Edit"),
    ] {
        e.lua(code).unwrap();
        e.frames(3);
        assert_eq!(e.eval("PlayMode.state"), state, "{code}");
    }
    assert!(!e.state().pause_on_play);
    e.focused = false;
    e.frames(2);
    let log = e.eval("table.concat(log, ' ')");
    let order = ["PlayEnterednil", "Pausednil", "Resumednil", "PlayExitednil"];
    let at: Vec<_> = order.iter().map(|o| log.find(o)).collect();
    assert!(at.iter().all(Option::is_some) && at.is_sorted(), "{log}");
    assert!(log.ends_with("WindowFocusfalse"), "{log}");
}

#[test]
fn shortcuts_by_play_state_and_over_the_built_in_ones() {
    let script = "n = { e = 0, p = 0, a = 0, s = 0 }\n\
        Shortcut.Register('F9', function() n.e = n.e + 1 end, 'Editing')\n\
        Shortcut.Register('F9', function() n.p = n.p + 1 end, 'Playing')\n\
        Shortcut.Register('Alt+F8', function() n.a = n.a + 1 end)\n\
        Shortcut.Register('Ctrl+1', function() n.s = n.s + 1 end)\n\
        Shortcut.Disable('Ctrl+2')\nShortcut.Disable('Ctrl+P')\n\
        Shortcut.Register('Ctrl+P', function() end, 'Playing')";
    let mut e = Editor::new("shortcuts", script);
    let counts = "n.e .. n.p .. n.a .. n.s";
    e.key(Key::F9, Modifiers::NONE);
    e.key(Key::F8, Modifiers::ALT);
    e.key(Key::F8, Modifiers::NONE);
    assert_eq!(e.eval(counts), "1010");
    // Ctrl+1 is the script's now, and Ctrl+2 nobody's.
    let before = e.dock();
    e.key(Key::Num1, Modifiers::COMMAND);
    e.key(Key::Num2, Modifiers::COMMAND);
    assert_eq!(e.dock(), before);
    assert_eq!(e.eval(counts), "1011");
    e.lua("Shortcut.Enable('Ctrl+2')").unwrap();
    e.key(Key::Num2, Modifiers::COMMAND);
    assert_ne!(e.dock(), before);
    // Ctrl+P is off for starting, but always stops.
    e.key(Key::P, Modifiers::COMMAND);
    assert_eq!(e.state().play, PlayState::Edit);
    e.lua("PlayMode.Start()").unwrap();
    e.frames(3);
    e.key(Key::F9, Modifiers::NONE);
    assert_eq!(e.eval(counts), "1111");
    e.stop();
    assert!(e.lua("Shortcut.Register('Ctrl+Shift+F12', print)").is_err());
    assert!(
        e.lua("Shortcut.Register('F1', print, 'Sometimes')")
            .is_err()
    );
}

#[test]
fn a_held_key_runs_its_shortcut_once() {
    let script = "n = 0\nShortcut.Register('F11', function() n = n + 1 end)";
    let mut e = Editor::new("held", script);
    for repeat in [false, true, true, true] {
        e.frame(vec![Event::Key {
            key: Key::F11,
            physical_key: None,
            pressed: true,
            repeat,
            modifiers: Modifiers::NONE,
        }]);
    }
    assert_eq!(e.eval("n"), "1");
}

#[test]
fn commands_before_after_replace_and_run() {
    let script = "log = ''\n\
        EditorCommands.Before('Object/Create Empty', function() log = log .. 'b' end)\n\
        EditorCommands.After('Object/Create Empty', function() log = log .. 'a' end)\n\
        EditorCommands.Replace('Edit/Select All', function() log = log .. 'r' end)\n\
        EditorCommands.Before('Edit/Deselect All', function() return false end)\n\
        EditorCommands.Replace('Edit/Preferences...', function()\n  \
        log = log .. 'p'\n  EditorCommands.Run('Edit/Preferences...')\nend)\n\
        EditorCommands.Replace('Edit/Play', function() log = log .. 'P' end)";
    let mut e = Editor::new("commands", script);
    let count = |e: &mut Editor| e.state().scene.walk().len();
    let n = count(&mut e);
    e.key(Key::N, Modifiers::COMMAND | Modifiers::SHIFT);
    assert_eq!(count(&mut e), n + 1);
    assert_eq!(e.eval("log"), "ba");
    let selected = e.state().selection.list().to_vec();
    e.key(Key::A, Modifiers::COMMAND);
    e.key(Key::D, Modifiers::SHIFT);
    assert_eq!(e.state().selection.list(), selected);
    e.lua("EditorCommands.Run('Edit/Preferences')").unwrap();
    e.frames(4);
    assert!(e.state().code_editor.ui.prefs_open);
    assert_eq!(e.eval("log"), "barp");
    // Play is replaced; stopping can't be.
    e.key(Key::P, Modifiers::COMMAND);
    assert_eq!(e.eval("log"), "barpP");
    assert_eq!(e.state().play, PlayState::Edit);
    e.lua("EditorCommands.Reset('Edit/Play')").unwrap();
    e.play();
    e.lua("EditorCommands.Replace('Edit/Play', function() end)")
        .unwrap();
    e.stop();
    assert!(e.lua("EditorCommands.Run('Edit/Nothing')").is_err());
    assert_eq!(e.errors(), Vec::<String>::new());
}

/// Every item the menu bar shows can be run by the path it is shown at.
#[test]
fn every_menu_bar_item_is_listed() {
    let source = include_str!("../menu_bar.rs");
    let mut e = Editor::new("listed", "");
    let paths: Vec<String> = crate::search::menu_items::all(e.state())
        .into_iter()
        .map(|m| super::control::command_key(&m.path))
        .collect();
    let mut seen = std::collections::HashSet::new();
    for p in &paths {
        assert!(seen.insert(p), "{p} is listed twice");
    }
    // Labels written in the menu bar's source (`item(ui, s, "Label", …)`, `button(tr!(…))`).
    let known = |label: &str| {
        let l = super::control::command_key(label);
        paths.iter().any(|p| p.rsplit('/').next() == Some(&l))
    };
    let not_commands = [
        // Not built yet, and items that need a selection.
        "Shortcuts...",
        "Import New Asset...",
        "Manual",
        "Create Empty Child",
        "Show in Explorer",
        "Rename",
        "Duplicate",
        "Delete",
    ];
    let mut checked = 0;
    for start in ["item(ui, s, \"", "ui.button(tr!(\"", "entry_button(\""] {
        for part in source.split(start).skip(1) {
            let label = part.split('"').next().unwrap();
            if !not_commands.contains(&label) {
                assert!(known(label), "{label} is not in EditorCommands.List()");
                checked += 1;
            }
        }
    }
    assert!(checked > 40, "only {checked}");
}

// ---- game view, settings, overlays, messages ---------------------------------------------------

#[test]
fn game_view_settings() {
    let mut e = Editor::new("gameview", "");
    e.lua(
        "GameView.SetResolution(1280, 720) GameView.renderScale = 0.5 GameView.mute = true \
         GameView.playTarget = 'Unfocused' GameView.aspect = '4:3' GameView.vsync = false",
    )
    .unwrap();
    let g = &e.state().game_view;
    assert_eq!(g.play_mode_target, 2);
    assert!(g.mute && g.vsync == Some(false));
    // The panel's size doesn't matter to a fixed resolution.
    let view = egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(711.0, 711.0 * 9.0 / 16.0));
    let px = g.pixels_per_point(1.5, view);
    assert_eq!(crate::game_input::view_pixels(view, px), [640, 360]);
    e.lua("GameView.SetResolution()").unwrap();
    assert_eq!(e.state().game_view.fixed, None);
    assert_eq!(e.eval("GameView.playTarget"), "Unfocused");
    assert!(e.lua("GameView.playTarget = 'Sideways'").is_err());
    e.lua("EditorPanels.Focus('Game')").unwrap();
    e.frames(2);
    let tall = e.state().game_view.view_rect;
    e.lua("GameView.aspect = 'Free Aspect' GameView.toolbar = false")
        .unwrap();
    e.frames(2);
    assert!(e.state().game_view.view_rect.height() > tall.height());
}

#[test]
fn settings_quality_and_preferences() {
    let mut e = Editor::new("settings", "");
    e.lua("ProjectSettings.Set('physics.gravity', Vector3.new(0, -3, 0))")
        .unwrap();
    e.lua("ProjectSettings.Set('player.companyName', 'Acme')")
        .unwrap();
    assert_eq!(e.eval("ProjectSettings.Get('physics.gravity')[2]"), "-3.0");
    assert_eq!(e.eval("ProjectSettings.Get('player.company_name')"), "Acme");
    let saved = misty_engine::settings::ProjectSettings::load(&e.root).unwrap();
    assert_eq!(saved.player.unwrap().company_name, "Acme");
    let wrong = e.lua("ProjectSettings.Set('physics.gravty', 1)");
    assert!(wrong.unwrap_err().contains("physics.gravty"));
    assert!(e.lua("ProjectSettings.Set('player', 5)").is_err());
    assert_eq!(e.eval("#ProjectSettings.List() > 50"), "true");
    // Every listed setting can be read.
    e.lua("for _, p in ipairs(ProjectSettings.List()) do ProjectSettings.Get(p) end")
        .unwrap();
    e.lua("EditorQuality.Set('shadowDistance', 77, EditorQuality.Levels()[1])")
        .unwrap();
    assert_eq!(
        e.eval("EditorQuality.Get('shadow_distance', EditorQuality.Levels()[1])"),
        "77.0"
    );
    e.lua("EditorPreferences.Set('code_editor.font_size', 18)")
        .unwrap();
    assert_eq!(e.state().code_editor.settings.font_size, 18.0);
    e.lua("for _, p in ipairs(EditorPreferences.List()) do EditorPreferences.Get(p) end")
        .unwrap();
    assert!(e.lua("EditorPreferences.Set('nothing', 1)").is_err());
}

#[test]
fn overlays_draw_over_the_views_and_the_toolbar() {
    let script = "drawn = {}\n\
        Overlay.GameView(function(w, h) drawn.g = w\n  GUI.Rect(0, 0, 50, 10, Color.new(1, 0, 0))\n  \
        GUI.Text(5, 5, 'HP', 14)\n  GUI.Line(0, 0, w, h)\n  \
        GUI.Area(10, 30, 100, 40, function() GUI.Label('hi') end)\nend)\n\
        Overlay.SceneView(function(w) drawn.s = w end)\n\
        bar = function(w) drawn.t = w\n  GUI.Button('Go')\nend\nOverlay.Toolbar(bar)";
    let mut e = Editor::new("overlay", script);
    e.frames(2);
    assert_eq!(e.eval("drawn.t > 100"), "true");
    assert_eq!(e.eval("drawn.s > 100"), "true");
    e.lua("EditorPanels.Focus('Game')").unwrap();
    e.frames(2);
    assert_eq!(e.eval("drawn.g > 100"), "true");
    e.lua("Overlay.Remove(bar) drawn.t = nil").unwrap();
    e.frames(2);
    assert_eq!(e.eval("drawn.t"), "nil");
    assert_eq!(e.errors(), Vec::<String>::new());
}

#[test]
fn the_game_talks_to_editor_scripts() {
    let game = "local M = {}\nfunction M:Start()\n  \
        Application.SendToEditor('score', 7, 'gold', Vector3.new(1, 2, 3), { a = { 4 } })\n  \
        Screen.SetResolution(1920, 1080, true)\nend\nreturn M\n";
    let editor = "Editor.OnMessage('score', function(n, s, v, t)\n  \
        got = n .. s .. v.y .. t.a[1]\nend)\n\
        Editor.On('ScreenRequest', function(w, h, full, mode)\n  \
        asked = w .. 'x' .. h .. tostring(full) .. mode\n  EditorWindow.fullScreen = full\nend)";
    let mut e = Editor::with(
        "messages",
        &[
            ("Assets/Editor/Test.lua", editor),
            ("Assets/Scripts/Send.lua", game),
        ],
    );
    let s = e.state();
    let o = s.scene.spawn("Sender", None);
    s.scene.add(
        o,
        misty_engine::scene::Scripts {
            list: vec![misty_engine::scene::ScriptRef {
                path: "Assets/Scripts/Send.lua".into(),
                ..Default::default()
            }],
        },
    );
    e.play();
    e.frames(2);
    assert!(e.eval("got").starts_with("7gold2"), "{}", e.eval("got"));
    assert_eq!(e.eval("asked"), "1920x1080trueFullScreenWindow");
    assert!(e.take().contains(&full(true)));
    e.stop();
    assert!(e.take().contains(&full(false)));
    assert_eq!(e.errors(), Vec::<String>::new());
}

// ---- safety ------------------------------------------------------------------------------------

#[test]
fn a_script_that_fails_is_switched_off_and_gives_everything_back() {
    let bad = "Editor.On('PlayEntered', function()\n  EditorWindow.fullScreen = true\n  \
        EditorWindow.titleBar = false\n  EditorPanels.Maximize('Game', { tabs = false })\n  \
        EditorCursor.Hide()\n  EditorCursor.Lock()\nend)\n\
        Shortcut.Register('F9', function()\n  error('broken on purpose')\nend)\n\
        calls = 0\nShortcut.Register('F10', function() calls = calls + 1 end)";
    let mut e = Editor::with(
        "fails",
        &[
            ("Assets/Editor/Bad.lua", bad),
            (
                "Assets/Editor/Good.lua",
                "good = 0\nShortcut.Register('F9', function() good = good + 1 end)",
            ),
        ],
    );
    let before = e.places();
    e.play();
    assert!(e.take().contains(&full(true)));
    e.key(Key::F9, Modifiers::NONE);
    e.frames(2);
    let errors = e.errors();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors[0].starts_with("Assets/Editor/Bad.lua:9:"),
        "{errors:?}"
    );
    let sent = e.take();
    assert!(sent.contains(&full(false)));
    assert!(sent.contains(&ViewportCommand::CursorVisible(true)));
    assert_eq!(e.bars(), Bars::default());
    // Off: none of its functions run, the other script's do.
    e.key(Key::F9, Modifiers::NONE);
    e.key(Key::F10, Modifiers::NONE);
    assert_eq!(e.eval("calls .. ' ' .. good"), "0 2");
    assert_eq!(e.errors().len(), 1);
    e.stop();
    assert_eq!(e.places(), before);
    // Saved again, it is back.
    reload(e.state());
    e.key(Key::F10, Modifiers::NONE);
    assert_eq!(e.eval("calls"), "1");
}

#[test]
fn an_endless_loop_is_stopped() {
    let script = "Overlay.Toolbar(function() while true do end end)";
    let mut e = Editor::new("endless", script);
    e.frames(3);
    let errors = e.errors();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("endless loop"), "{errors:?}");
}

#[test]
fn editor_scripts_can_be_left_off() {
    let script = "EditorWindow.titleBar = false\nEditorWindow.menuBar = false\nran = true";
    let mut e = Editor::new("safe", script);
    assert!(!e.bars().title);
    // The way back when nothing can be clicked.
    let keys = Modifiers::COMMAND | Modifiers::SHIFT;
    e.key(Key::F12, keys);
    assert_eq!(e.bars(), Bars::default());
    assert_eq!(e.eval("ran"), "nil");
    e.key(Key::F12, keys);
    assert_eq!(e.eval("ran"), "true");
    // Opened that way, nothing of the script ever runs.
    e.app.without_editor_scripts();
    e.state().editor_scripts.started = false;
    e.frames(3);
    assert_eq!(e.eval("ran"), "nil");
    assert_eq!(e.bars(), Bars::default());
}

/// A script that hides the cursor and holds it outside Play: Escape works there too.
#[test]
fn escape_frees_a_cursor_held_while_editing() {
    let script = "Editor.AddUpdate(function() EditorCursor.Hide() EditorCursor.Lock() end)\n\
                  Editor.On('CursorFreed', function() freed = true end)";
    let mut e = Editor::new("esc_edit", script);
    e.frames(2);
    assert_eq!(e.icon, egui::CursorIcon::None);
    e.key(Key::Escape, Modifiers::NONE);
    e.frames(10);
    assert_ne!(e.icon, egui::CursorIcon::None);
    assert_eq!(e.eval("freed"), "true");
}

/// `docs/scripting.md` shows every function in an example, and autocomplete knows it.
#[test]
fn every_function_is_in_the_documentation() {
    let docs = include_str!("../../../../docs/scripting.md");
    let api = include_str!("../panels/code_editor/api.rs");
    let mut e = Editor::new("docs", "");
    let tables = "EditorWindow EditorPanels GameView EditorCursor PlayMode Shortcut EditorCommands \
                  ProjectSettings EditorQuality EditorPreferences Overlay";
    let mut n = 0;
    for table in tables.split_whitespace() {
        let list = format!(
            "(function() local t = {{}} for k in pairs({table}) do t[#t + 1] = k end \
             return table.concat(t, ' ') end)()"
        );
        for name in e.eval(&list).split_whitespace() {
            assert!(docs.contains(&format!("{table}.{name}(")), "{table}.{name}");
            assert!(
                api.contains(&format!("\n{table}|{name}|")),
                "{table}.{name}"
            );
            n += 1;
        }
    }
    assert!(n > 45, "only {n}");
    for event in super::control::EVENTS {
        assert!(docs.contains(&format!("`{event}`")), "{event}");
    }
}
