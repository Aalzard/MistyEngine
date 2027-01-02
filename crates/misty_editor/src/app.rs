//! Editor application: frame layout, shortcuts and action handling.

use std::path::PathBuf;

use egui::{Key, KeyboardShortcut, Modifiers};
use egui_dock::{DockArea, DockState};

use crate::actions::{Action, Create, PlayCommand};
use crate::capture::Capture;
use crate::console::LogLevel;
use crate::editor_scripts::control;
use crate::layout::{self, BuiltinLayout, Tab};
use crate::layouts::{self, Autosave, LayoutRef};
use crate::panels::game::PLAY_FULL_SCREEN;
use crate::panels::{PanelViewer, animation};
use crate::project::ProjectBrowser;
use crate::scene_files::{self, AfterPrompt};
use crate::search::menu_items::MenuRun;
use crate::state::{EditorState, PlayState, Tool};
use crate::viewport::{Gpu, GpuStart};
use crate::{
    build_settings, commands, game_input, menu_bar, play, status_bar, theme, title_bar, toolbar,
};

pub struct EditorApp {
    state: EditorState,
    dock: DockState<Tab>,
    gpu: Option<Gpu>,
    /// The renderer being made on a worker (the first frames of a project; see [`GpuStart`]).
    gpu_start: Option<GpuStart>,
    capture: Option<Capture>,
    /// Layout to restore after "Play Maximized" and "Play Full Screen".
    saved_dock: Option<DockState<Tab>>,
    /// Error count seen so far (for Error Pause).
    errors_seen: usize,
    /// The mouse cursor the game and the editor scripts want, kept in force.
    cursor: crate::cursor::CursorControl,
    /// Shader pipelines built so far (a rise schedules a pipeline cache save).
    shaders_seen: u64,
    /// When to write the pipeline cache: a few seconds after the last shader compiled.
    pipeline_cache_due: Option<std::time::Instant>,
    /// Last window title sent.
    title: String,
    /// Writes the layout to the project's Library folder.
    layout_autosave: Autosave,
    /// Play mode's frame rate limit (Target Frame Rate, background window).
    play_pacer: crate::play_pacing::PlayPacer,
    /// Play Full Screen: the window's state.
    full_screen: crate::full_screen::FullScreen,
}

impl EditorApp {
    /// Open `project` in the window (the splash is on screen meanwhile when loading is slow, see
    /// `launcher`; also used when the Hub hands over).
    pub fn start(
        ctx: &egui::Context,
        render_state: Option<egui_wgpu::RenderState>,
        project: PathBuf,
        updater: crate::updater::Updater,
    ) -> Self {
        theme::apply(ctx);
        // The file watch thread wakes the window when a watched file or folder changes, so an
        // idle editor still shows files added by other programs (see `ProjectBrowser::poll_disk`).
        let waker = ctx.clone();
        misty_engine::file_watch::set_waker(move || waker.request_repaint());
        // The project lock first: with another editor on the project, nothing below may save.
        let project_lock = crate::project_lock::open(&project);
        // Asset GUIDs: scan the meta files (creating missing ones) before anything loads.
        let guids = {
            misty_engine::profile_scope!(
                "Editor.AssetDb",
                misty_engine::profiler::Category::Others
            );
            misty_engine::asset_db::open(&project)
        };
        let browser = {
            misty_engine::profile_scope!(
                "Editor.ProjectBrowser",
                misty_engine::profiler::Category::Others
            );
            ProjectBrowser::open(project)
        };
        let mut state = {
            misty_engine::profile_scope!("Editor.State", misty_engine::profiler::Category::Others);
            EditorState::new(browser)
        };
        state.assets.note_guids(guids);
        state.project_lock = project_lock;
        {
            misty_engine::profile_scope!(
                "Editor.OpenInitialScene",
                misty_engine::profiler::Category::Others
            );
            scene_files::open_initial(&mut state);
        }
        scene_files::restore_scene_view(&mut state);
        misty_engine::profile_scope!("Editor.Layouts", misty_engine::profiler::Category::Others);
        let (saved_layouts, dock) = layouts::load(&state.project.root);
        state.layouts = saved_layouts;
        let mut dock = dock;
        // A restart into a new build (`misty --restore <file>`): put the session back.
        if let Some(r) = crate::live_reload::restore::take_pending(&state.project.root) {
            crate::live_reload::restore::apply(&mut state, &mut dock, r);
        }
        let layout_autosave = Autosave::new(&state.layouts, &dock);
        // Run from a source checkout: watch target/ for newer builds of the editor.
        state.live.dev = crate::live_reload::dev_build::DevBuild::detect();
        let capture = Capture::from_env();
        if capture.is_some() {
            misty_engine::profile_scope!(
                "Editor.CaptureEnv",
                misty_engine::profiler::Category::Others
            );
            crate::capture::apply_env(&mut state, &mut dock);
        }
        // Autosave, the session marker and backups left by a session that crashed (not in
        // screenshot runs, which never save).
        if capture.is_none() {
            crate::autosave::start(&mut state);
        }
        crate::tutorials::from_env(&mut state);
        state.ui_scale = crate::a11y::UiScale::load();
        state.appearance = crate::theme::editor::Appearance::load();
        state
            .console
            .set_capacity(crate::hub::config::console_lines());
        // Every Console line also goes to <Project>/Library/Logs/Console.log (not in
        // screenshot runs, which leave the project as it was).
        if capture.is_none() && crate::hub::config::console_log_file() {
            let path = crate::console_file::path_for(&state.project.root);
            state.console.set_log_file(Some(path));
        }
        // Version control badges: poll the project's git repository (if any).
        let root = state.project.root.clone();
        state.vcs.start(&root);
        // Updater: the one this process runs (started by the launcher, passed on from the Hub).
        state.updater = updater;
        // The renderer compiles its pipelines on a worker: the window draws meanwhile.
        let gpu_start = {
            misty_engine::profile_scope!(
                "Editor.GpuInit",
                misty_engine::profiler::Category::Rendering
            );
            render_state.map(GpuStart::spawn)
        };
        let adapter = gpu_start.as_ref().map(|g| g.adapter_info());
        match adapter {
            Some(info) => {
                crate::autosave::crash::set_gpu(format!("{} ({:?})", info.name, info.backend));
                if capture.is_some() {
                    eprintln!("renderer: {} ({:?})", info.name, info.backend);
                }
                state
                    .console
                    .info(format!("Renderer: {} ({:?})", info.name, info.backend));
            }
            None => state
                .console
                .warn("wgpu renderer unavailable; 3D views are disabled."),
        }
        Self {
            state,
            dock,
            gpu: None,
            gpu_start,
            capture,
            saved_dock: None,
            errors_seen: 0,
            cursor: Default::default(),
            shaders_seen: misty_engine::render::pipelines_built(),
            pipeline_cache_due: None,
            title: String::new(),
            layout_autosave,
            play_pacer: Default::default(),
            full_screen: Default::default(),
        }
    }

    /// File ▸ Open Misty Hub was confirmed: `Some(new_project)` once (the launcher then shows
    /// the Hub, after calling `on_exit`).
    pub fn take_open_hub(&mut self) -> Option<bool> {
        self.state.files.open_hub.take()
    }

    /// Hand the updater on (back to the Hub); the editor keeps a disabled one.
    pub fn take_updater(&mut self) -> crate::updater::Updater {
        std::mem::take(&mut self.state.updater)
    }

    /// Start tutorial `id` (Learn ▸ Start in the Hub, once the project has loaded).
    pub fn start_tutorial(&mut self, id: &str) {
        if !crate::tutorials::launch(&mut self.state, id) {
            self.state.console.warn(format!("No tutorial '{id}'."));
        }
    }

    #[cfg(test)]
    pub fn test_state(&mut self) -> &mut EditorState {
        &mut self.state
    }

    #[cfg(test)]
    pub fn test_dock(&self) -> &DockState<Tab> {
        &self.dock
    }

    /// Open the project without running its editor scripts (before the first frame).
    pub fn without_editor_scripts(&mut self) {
        self.state.editor_scripts.enabled = false;
        self.state.console.info(
            "Started without editor scripts. Tools > Editor Scripts (Ctrl+Shift+F12) turns them on.",
        );
    }

    /// Report how long opening the project took (Console).
    pub fn note_load_time(&mut self, took: std::time::Duration) {
        self.state
            .console
            .info(format!("Project opened in {} ms.", took.as_millis()));
        // Compile C# scripts and start .NET in the background, so the first Play doesn't wait.
        misty_engine::scripting::csharp::prestart(&self.state.project.root);
    }

    /// Take the renderer once its worker made it; keep drawing meanwhile. Also reports what
    /// the background queues could not do (a model or texture that failed to import).
    fn poll_gpu_start(&mut self, ctx: &egui::Context) {
        if let Some(start) = self.gpu_start.as_mut() {
            match start.poll() {
                None => ctx.request_repaint_after(std::time::Duration::from_millis(50)),
                Some(Ok(gpu)) => {
                    self.state.console.info(format!(
                        "Renderer ready in {} ms (shaders compiled in the background).",
                        start.elapsed().as_millis()
                    ));
                    self.gpu = Some(gpu);
                    self.gpu_start = None;
                    ctx.request_repaint();
                }
                Some(Err(e)) => {
                    self.state.console.log(
                        LogLevel::Error,
                        format!("The renderer could not start: {e}. 3D views are disabled."),
                    );
                    self.gpu_start = None;
                }
            }
        }
        for e in misty_engine::load_queue::imports().take_errors() {
            self.state.console.warn(format!("Could not import {e}"));
        }
        for e in misty_engine::load_queue::shaders().take_errors() {
            self.state
                .console
                .warn(format!("Shader compile failed: {e}"));
        }
        if misty_engine::load_queue::busy() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    /// Something is still loading in the background: the renderer, shader variants, models
    /// or textures (screenshot runs wait for it). Results waiting for a view to pick them up
    /// don't count: a view that doesn't redraw never takes them, and screenshot runs waited
    /// for good (the glowless variants queued by a scene's last frames before it went idle).
    fn background_busy(&self) -> bool {
        self.gpu_start.is_some()
            || misty_engine::load_queue::busy()
            || self
                .gpu
                .as_ref()
                .is_some_and(|g| g.renderer.background_working() != (0, 0, 0))
    }

    /// Save the layout if it changed (debounced), or now when `force` is set.
    /// During Play Maximized the layout from before Play is the one kept.
    fn save_layout(&mut self, force: bool) {
        let dock = self.saved_dock.as_ref().unwrap_or(&self.dock);
        let s = &self.state;
        // Read-only: the other editor's layouts stay as it saves them.
        if s.project_lock.read_only() {
            return;
        }
        self.layout_autosave
            .tick(&s.project.root, &s.layouts, dock, force);
    }

    /// The Hub shows the last view the user was looking at as the project's preview.
    fn save_hub_thumbnail(&self) {
        let Some((w, h, rgba)) = self.gpu.as_ref().and_then(|g| g.last_view_pixels()) else {
            return;
        };
        let Some(img) = crate::project_thumbnail::fit(w, h, rgba) else {
            return;
        };
        if let Err(e) = crate::project_thumbnail::save(&self.state.project.root, &img) {
            eprintln!("project thumbnail not saved: {e}");
        }
    }

    /// Window ▸ Layouts commands.
    fn apply_layout(&mut self, action: Action) {
        let s = &mut self.state;
        match action {
            Action::LoadLayout(layout) => {
                let Some(dock) = s.layouts.get(&layout) else {
                    return;
                };
                self.dock = dock;
                self.saved_dock = None;
                s.editor_scripts.control.maximized = None;
                s.layouts.current_name = match layout {
                    LayoutRef::Builtin(b) => b.name().to_owned(),
                    LayoutRef::User(name) => name,
                };
            }
            Action::SaveLayout(name) => {
                let dock = self.saved_dock.as_ref().unwrap_or(&self.dock).clone();
                s.layouts.user.insert(name.clone(), dock);
                s.console.info(format!("Saved layout \"{name}\"."));
                s.layouts.current_name = name;
            }
            Action::DeleteLayout(name) => {
                s.layouts.user.remove(&name);
            }
            Action::ResetAllLayouts => {
                s.layouts.user.clear();
                s.layouts.current_name = BuiltinLayout::Default.name().to_owned();
                self.dock = layout::default_layout();
                self.saved_dock = None;
            }
            _ => return,
        }
        self.save_layout(true);
    }

    /// Global keyboard shortcuts (skipped while typing in a text field).
    fn shortcuts(&mut self, ctx: &egui::Context) {
        // Editor scripts' own first; the built-in ones they switched off don't see their keys.
        let hidden = control::shortcuts(ctx, &mut self.state);
        self.builtin_shortcuts(ctx);
        control::show_events(ctx, hidden);
    }

    fn builtin_shortcuts(&mut self, ctx: &egui::Context) {
        // Full screen the keyboard is the game's, as in a build: Ctrl (crouch) + S must not
        // save the scene. Only Play, Pause and Step stay.
        if self.state.full_screen() {
            for (mods, action) in [
                (Modifiers::COMMAND | Modifiers::SHIFT, Action::TogglePause),
                (Modifiers::COMMAND | Modifiers::ALT, Action::Step),
                (Modifiers::COMMAND, Action::TogglePlay),
            ] {
                if ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(mods, Key::P))) {
                    self.state.push(action);
                }
            }
            // No game to hear Escape in Edit mode: it leaves full screen.
            if !self.state.play.in_play_mode() && ctx.input(|i| i.key_pressed(Key::Escape)) {
                self.state.set_full_screen(false);
            }
            return;
        }
        // Ctrl+K toggles the search palette; while it is open it owns the keyboard.
        if self.state.search.open {
            if ctx.input_mut(|i| {
                i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::K))
            }) {
                crate::search::close(&mut self.state);
            }
            return;
        }
        // The Code Editor owns the keyboard while its text has focus (only Play keys stay global).
        let code_editor = crate::panels::code_editor::global_shortcuts(ctx, &mut self.state);
        // Ctrl+K is a chord prefix inside the Code Editor, so it only opens search elsewhere.
        if !code_editor
            && ctx.input_mut(|i| {
                i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::K))
            })
        {
            crate::search::open(&mut self.state, "");
            return;
        }
        let ctrl = Modifiers::COMMAND;
        let ctrl_shift = Modifiers::COMMAND | Modifiers::SHIFT;
        let ctrl_alt = Modifiers::COMMAND | Modifiers::ALT;
        let alt_shift = Modifiers::ALT | Modifiers::SHIFT;
        let create_empty = Action::Create {
            what: Create::Empty,
            parent: None,
        };
        let bindings = [
            (ctrl, Key::P, Action::TogglePlay),
            (ctrl_shift, Key::P, Action::TogglePause),
            (ctrl_alt, Key::P, Action::Step),
            (ctrl, Key::N, Action::NewScene),
            (ctrl, Key::O, Action::OpenScene),
            (ctrl, Key::S, Action::SaveScene),
            (ctrl_shift, Key::S, Action::SaveSceneAs),
            (ctrl_shift, Key::R, Action::ReloadScene),
            (ctrl_shift, Key::B, Action::OpenBuildSettings),
            (ctrl, Key::B, Action::BuildAndRun),
            (ctrl_shift, Key::N, create_empty),
            (ctrl_shift, Key::G, Action::CreateEmptyParent),
            (ctrl, Key::D, Action::DuplicateSelected),
            (ctrl, Key::A, Action::SelectAll),
            (ctrl, Key::Z, Action::Undo),
            (ctrl, Key::Y, Action::Redo),
            (ctrl_shift, Key::Z, Action::Redo),
            (ctrl, Key::H, Action::FocusTab(Tab::UndoHistory)),
            (ctrl_alt, Key::F, Action::MoveToView),
            (ctrl_shift, Key::F, Action::AlignWithView),
            (alt_shift, Key::A, Action::ToggleActive),
            (ctrl, Key::Num1, Action::FocusTab(Tab::Scene)),
            (ctrl, Key::Num2, Action::FocusTab(Tab::Game)),
            (ctrl, Key::Num3, Action::FocusTab(Tab::Inspector)),
            (ctrl, Key::Num4, Action::FocusTab(Tab::Hierarchy)),
            (ctrl, Key::Num5, Action::FocusTab(Tab::Project)),
            (ctrl, Key::Num6, Action::FocusTab(Tab::Animation)),
            (ctrl, Key::Num7, Action::FocusTab(Tab::Profiler)),
            (ctrl_shift, Key::C, Action::FocusTab(Tab::Console)),
            (Modifiers::SHIFT, Key::D, Action::DeselectAll),
            (Modifiers::SHIFT, Key::F, Action::ToggleLockView),
            (Modifiers::NONE, Key::Delete, Action::DeleteSelected),
            (Modifiers::NONE, Key::F2, Action::RenameSelected),
        ];
        // Most specific modifiers first so Ctrl+Shift+P is not eaten by Ctrl+P.
        let mut sorted: Vec<_> = bindings.into_iter().collect();
        sorted.sort_by_key(|(m, _, _)| std::cmp::Reverse(m.shift as u8 + m.alt as u8));
        // Plain keys belong to text fields while typing, and to the game while it has focus.
        let typing = ctx.egui_wants_keyboard_input()
            || (self.state.play.in_play_mode() && self.state.game_view.focused);
        // Flying with right mouse: WASD/QE (and Shift for speed) move the camera, so Shift+D
        // must not deselect and Shift+F must not lock the view.
        let flying = self.state.scene_view.camera.drag == crate::scene_camera::Drag::Look;
        // Mesh Builder modes (1–4) and operations first, so Delete removes elements.
        crate::mesh_builder::shortcuts(ctx, &mut self.state, typing || code_editor);
        for (mods, key, action) in sorted {
            // While typing, text fields own plain keys, Shift+keys and their own undo.
            let text_key = mods == Modifiers::NONE
                || mods == Modifiers::SHIFT
                || matches!(key, Key::Z | Key::Y | Key::A | Key::D);
            if (typing || flying) && text_key {
                continue;
            }
            if code_editor
                && !matches!(
                    action,
                    Action::TogglePlay | Action::TogglePause | Action::Step
                )
            {
                continue;
            }
            // Delete removes selected keys / states when the Animation / Animator window has focus.
            // The Shader Graph window handles its own Delete, undo/redo, save and duplicate.
            if (self.state.shader_graph.wants_keys()
                || self.state.effect_graph.wants_keys()
                || self.state.script_graph.wants_keys()
                || self.state.behaviour_tree.wants_keys())
                && matches!(
                    key,
                    Key::Delete | Key::Z | Key::Y | Key::S | Key::D | Key::G
                )
            {
                continue;
            }
            // Delete / Ctrl+D act on the light probes being edited.
            if matches!(key, Key::Delete | Key::D) && self.state.light_probes.wants_keys() {
                continue;
            }
            // The Build Profiles scene list removes its selected rows (and selects all) itself.
            if matches!(key, Key::Delete | Key::Backspace | Key::A)
                && self.state.build_window.open
                && self.state.build_window.list_focused
            {
                continue;
            }
            if key == Key::Delete
                && (self.state.animation.wants_delete()
                    || self.state.animator.wants_delete()
                    || self.state.timeline.wants_delete()
                    || self.state.splines.wants_delete())
            {
                continue;
            }
            if ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(mods, key)))
                && let Some(action) = crate::asset_actions::redirect(&mut self.state, action)
            {
                self.state.push(action);
            }
        }
        if !typing && !code_editor {
            // Editor script menu shortcuts, after the built-in ones.
            crate::editor_scripts::menus::shortcuts(ctx, &mut self.state);
        }
        if !typing
            && !self.state.project.focused
            && !self.state.script_graph.wants_keys()
            && !self.state.behaviour_tree.wants_keys()
        {
            self.clipboard_shortcuts(ctx);
        }
        if !code_editor
            && ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(ctrl, Key::R)))
        {
            self.state
                .push(Action::Menu(Box::new(MenuRun::RefreshAssets)));
        }
        // Transform tools: plain Q/W/E/R/T/Y, unless typing or flying with right mouse.
        let flying = flying || ctx.input(|i| i.pointer.secondary_down());
        if !typing
            && !flying
            && !self.state.shader_graph.wants_keys()
            && !self.state.effect_graph.wants_keys()
            && !self.state.script_graph.wants_keys()
            && !self.state.behaviour_tree.wants_keys()
        {
            for tool in Tool::ALL {
                if ctx.input(|i| i.modifiers.is_none() && i.key_pressed(tool.key())) {
                    self.state.tool = tool;
                }
            }
            if ctx.input(|i| i.modifiers.is_none() && i.key_pressed(Key::F)) {
                self.state.push(Action::FrameSelected);
            }
        }
    }

    /// Ctrl+C / Ctrl+X / Ctrl+V on GameObjects. The OS delivers these as Copy/Cut/Paste events.
    fn clipboard_shortcuts(&mut self, ctx: &egui::Context) {
        let ctrl = Modifiers::COMMAND;
        let mut actions = Vec::new();
        ctx.input_mut(|i| {
            for ev in &i.events {
                match ev {
                    egui::Event::Copy => actions.push(Action::CopyObjects),
                    egui::Event::Cut => actions.push(Action::CutObjects),
                    egui::Event::Paste(text) => actions.push(Action::PasteObjects {
                        text: Some(text.clone()),
                        as_child: false,
                    }),
                    _ => {}
                }
            }
            for (key, action) in [
                (Key::C, Action::CopyObjects),
                (Key::X, Action::CutObjects),
                (
                    Key::V,
                    Action::PasteObjects {
                        text: None,
                        as_child: false,
                    },
                ),
            ] {
                if i.consume_shortcut(&KeyboardShortcut::new(ctrl, key)) {
                    actions.push(action);
                }
            }
        });
        for a in actions {
            self.state.push(a);
        }
    }

    /// The panels as editor scripts changed them, and scripts see them as they are now.
    fn sync_panels(&mut self) {
        let playing = self.state.play.in_play_mode();
        let c = &mut self.state.editor_scripts.control;
        if !c.take_dock(&mut self.dock, &mut self.saved_dock, playing) && c.dock.is_some() {
            c.dock = Some(self.dock.clone());
        }
    }

    /// Apply queued commands after the UI pass.
    fn apply_actions(&mut self, ctx: &egui::Context) {
        self.sync_panels();
        let actions = std::mem::take(&mut self.state.actions);
        for action in actions {
            let Some(action) = play_action(action, self.state.play) else {
                continue;
            };
            // Editor scripts: functions before, after or instead of a menu command.
            let hooked = control::hooked_command(&self.state, &action);
            let action = match action {
                Action::Unhooked(a) => *a,
                a => a,
            };
            let stops = matches!(action, Action::TogglePlay) && self.state.play.in_play_mode();
            if !self.state.play.in_play_mode()
                && matches!(action, Action::TogglePlay | Action::Step)
            {
                self.state.editor_scripts.control.before_play();
            }
            if !control::before_command(&mut self.state, &hooked, stops) {
                self.sync_panels();
                continue;
            }
            // The Animation window's preview pose must not be saved or played.
            if matches!(
                action,
                Action::TogglePlay
                    | Action::Step
                    | Action::SaveScene
                    | Action::SaveSceneAs
                    | Action::NewScene
                    | Action::OpenScene
                    | Action::OpenScenePath(_)
                    | Action::OpenSceneAdditive(_)
                    | Action::Scene(..)
                    | Action::Quit
                    | Action::OpenHub { .. }
            ) {
                animation::preview::stop_preview(&mut self.state);
                crate::panels::timeline::preview::stop_preview(&mut self.state);
            }
            if let Some(action) = commands::apply(&mut self.state, action) {
                self.sync_panels();
                self.apply(ctx, action);
            }
            control::after_command(&mut self.state, &hooked);
            self.sync_panels();
            ctx.request_repaint();
        }
    }

    /// Window, layout and Play-mode commands.
    fn apply(&mut self, ctx: &egui::Context, action: Action) {
        let s = &mut self.state;
        match action {
            Action::FocusTab(tab) => {
                s.editor_scripts.control.note_focus(tab);
                layout::focus_or_open(&mut self.dock, tab)
            }
            Action::CloseTab(tab) => {
                if let Some(path) = self.dock.find_tab(&tab) {
                    self.dock.remove_tab(path);
                }
            }
            Action::LoadLayout(_)
            | Action::SaveLayout(_)
            | Action::DeleteLayout(_)
            | Action::ResetAllLayouts => self.apply_layout(action),
            Action::OpenHub { new_project } => {
                if s.code_editor.any_dirty() {
                    s.console
                        .warn("Save or close the changed scripts in the Code Editor first.");
                } else if let Some(a) = scene_files::guard(s, AfterPrompt::OpenHub(new_project)) {
                    scene_files::perform(s, a);
                }
            }
            Action::Quit => {
                if let Some(a) = scene_files::guard(s, AfterPrompt::Quit)
                    && scene_files::perform(s, a)
                {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
            Action::NewScene => {
                if let Some(a) = scene_files::guard(s, AfterPrompt::NewScene) {
                    scene_files::perform(s, a);
                }
            }
            Action::OpenScene => {
                if let Some(rel) = scene_files::pick_scene(s)
                    && let Some(a) = scene_files::guard(s, AfterPrompt::Open(rel))
                {
                    scene_files::perform(s, a);
                }
            }
            Action::OpenScenePath(rel) => {
                let guard = {
                    misty_engine::profile_scope!("Scene.Guard");
                    scene_files::guard(s, AfterPrompt::Open(rel))
                };
                if let Some(a) = guard {
                    scene_files::perform(s, a);
                }
            }
            Action::SaveScene => {
                scene_files::save(s);
            }
            Action::SaveSceneAs => {
                scene_files::save_as(s);
            }
            Action::ReloadScene => {
                if let Some(a) = scene_files::guard(s, AfterPrompt::ReloadScenes) {
                    scene_files::perform(s, a);
                }
            }
            Action::RebuildAndRestart => {
                crate::live_reload::dev_build::start_rebuild(s, Some(ctx.clone()))
            }
            Action::RestartIntoNewBuild => crate::live_reload::dev_build::request_restart(s),

            Action::BuildAndRun => build_settings::build(s, true, false),
            Action::TogglePlay => {
                if s.play.in_play_mode() {
                    play::stop(s);
                    if let Some(dock) = self.saved_dock.take() {
                        self.dock = dock;
                    }
                } else {
                    play::start(s);
                    self.errors_seen = s.console.count(LogLevel::Error);
                    match s.game_view.play_mode_target {
                        // Play Maximized: the Game view fills the window until Stop.
                        1 => {
                            self.saved_dock = Some(self.dock.clone());
                            self.dock = DockState::new(vec![Tab::Game]);
                        }
                        // Full screen the panels are not drawn; Pause shows them with the game
                        // in view, and Stop brings back the exact layout.
                        PLAY_FULL_SCREEN => {
                            self.saved_dock = Some(self.dock.clone());
                            layout::focus_or_open(&mut self.dock, Tab::Game);
                        }
                        0 => layout::focus_or_open(&mut self.dock, Tab::Game),
                        _ => {}
                    }
                }
            }
            Action::TogglePause => {
                s.play = match s.play {
                    PlayState::Playing => PlayState::Paused,
                    PlayState::Paused => PlayState::Playing,
                    PlayState::Edit => {
                        s.pause_on_play = !s.pause_on_play;
                        PlayState::Edit
                    }
                };
            }
            Action::Step => {
                // Step in Edit mode enters Play mode paused.
                if !s.play.in_play_mode() {
                    s.pause_on_play = true;
                    play::start(s);
                    s.pause_on_play = false;
                }
                s.play = PlayState::Paused;
                s.step_requested = true;
            }
            Action::NotImplemented(what) => {
                s.console.warn(format!("'{what}' is not implemented yet."))
            }
            // Scene commands are handled in `commands`.
            _ => {}
        }
    }

    /// Advance the game while in Play mode; Error Pause stops on new errors.
    fn game_frame(&mut self, ctx: &egui::Context) {
        let s = &mut self.state;
        misty_engine::profile_scope!("Editor.GameFrame.Pre");
        for msg in std::mem::take(&mut s.assets.messages) {
            s.console.info(msg);
        }
        // Window ▸ General ▸ Test Runner: a slice of the running tests per frame.
        let tick = {
            misty_engine::profile_scope!("Editor.TestRunner");
            crate::panels::test_runner::tick(s)
        };
        if tick {
            ctx.request_repaint();
        }
        // Editor scripts: (re)load, update callbacks, asset processors.
        let scripts_busy = {
            misty_engine::profile_scope!("Editor.EditorScripts");
            crate::editor_scripts::frame(s)
        };
        if scripts_busy {
            ctx.request_repaint_after(std::time::Duration::from_millis(30));
        }
        let mut renderer_reloaded = Vec::new();
        let reload_scope =
            misty_engine::profiler::Scope::begin_lazy(|| "Editor.ReloadAssets", None);
        if let Some(gpu) = self.gpu.as_mut() {
            // Textures, models, shaders and effect graphs reload when their files change (Edit
            // mode only).
            if !s.play.in_play_mode() {
                renderer_reloaded = gpu.renderer.reload_changed_assets();
            }
            for w in gpu.renderer.take_warnings() {
                s.console.warn(w);
            }
            for e in gpu.renderer.take_shader_errors() {
                s.console.log(LogLevel::Error, e);
            }
            for w in gpu.ui.take_warnings() {
                s.console.warn(w);
            }
            for e in misty_engine::render::gpu_errors::take_new() {
                s.console.log(LogLevel::Error, e);
            }
        }
        drop(reload_scope);
        if !s.play.in_play_mode() {
            // A script's cursor, held outside Play mode too.
            if s.editor_scripts.control.cursor_freed && pressed_in_game(ctx, s) == Some(true) {
                s.editor_scripts.control.game_clicked();
            }
            {
                misty_engine::profile_scope!("Editor.SyncCursor");
                self.cursor.sync(ctx, s);
            }
            let s = &mut self.state;
            // Spline Extrude meshes and Spline Instantiate copies follow their splines.
            {
                misty_engine::profile_scope!("Editor.Splines");
                misty_engine::splines::update(&mut s.scene);
            }
            // Selected Particle Systems play in the Scene view.
            let previews_scope =
                misty_engine::profiler::Scope::begin_lazy(|| "Editor.EditPreviews", None);
            if crate::particle_preview::tick(s, ctx.input(|i| i.stable_dt)) {
                ctx.request_repaint();
            }
            // World Partition cells loaded by hand or around the Scene camera.
            if crate::panels::world_partition::tick(s) {
                ctx.request_repaint();
            }
            // Visual Effects simulate in the Scene view while editing.
            if crate::vfx_preview::tick(s, ctx.input(|i| i.stable_dt)) {
                ctx.request_repaint();
            }
            // Weather volumes with Preview in Edit Mode run in the Scene and Game views.
            if crate::weather_preview::tick(s, ctx.input(|i| i.stable_dt)) {
                ctx.request_repaint();
            }
            drop(previews_scope);
            // Scripts reload when their files change; syntax errors go to the Console.
            let scripts_scope =
                misty_engine::profiler::Scope::begin_lazy(|| "Editor.PollScripts", None);
            for err in s.assets.poll_scripts() {
                s.console.log(LogLevel::Error, err);
            }
            // A saved C# script was compiled in the background.
            // Its errors replace the last compile's (fixed ones disappear).
            if let Some(result) = misty_engine::scripting::csharp::take_background_check() {
                s.code_editor.csharp_compiled();
                if !s.console.report_compile(&result) {
                    s.console.info("C# scripts compiled.");
                }
            }
            // Look again soon while it compiles, even if nothing else wakes the editor.
            if misty_engine::scripting::csharp::background_check_running() {
                ctx.request_repaint_after(std::time::Duration::from_millis(200));
            }
            drop(scripts_scope);
            // Assets added, copied or moved outside the editor get meta files and show up.
            let guids_scope =
                misty_engine::profiler::Scope::begin_lazy(|| "Editor.PollGuids", None);
            if s.assets.poll_guids() {
                s.refresh_assets();
            }
            drop(guids_scope);
            // Files and folders added, removed or renamed in the folders the Project window
            // lists (Explorer, other apps): re-list and import them now, not on the next visit.
            let disk = {
                misty_engine::profile_scope!("Editor.PollDisk");
                s.project.poll_disk()
            };
            if disk {
                misty_engine::profile_scope!("Editor.RefreshAssets");
                s.refresh_assets();
            }
            // Open scenes and editor-held assets follow their files (see `live_reload`).
            let live_scope =
                misty_engine::profiler::Scope::begin_lazy(|| "Editor.LiveReload", None);
            if crate::live_reload::frame(s, renderer_reloaded) {
                ctx.request_repaint();
            }
            drop(live_scope);
            // Prefab Mode's Auto Save.
            crate::prefab_mode::update(s, ctx);
            return;
        }
        // Clicking outside the Game view gives keyboard/mouse back to the editor (not while
        // the game holds the cursor: it sits at the window centre then).
        let locked = self.cursor.locked();
        if !locked && let Some(inside) = pressed_in_game(ctx, s) {
            s.game_view.focused = inside;
            if inside {
                s.editor_scripts.control.game_clicked();
            }
        }
        s.game_input = if s.game_view.focused && !ctx.egui_wants_keyboard_input() {
            let view = s.game_view.view_rect;
            let px = s.game_view.pixels_per_point(ctx.pixels_per_point(), view);
            game_input::capture(ctx, view, px, locked)
        } else {
            Default::default()
        };
        s.game_input.joysticks = game_input::gamepads();
        // Animator Controllers and clips changed outside the editor (git, another tool).
        if crate::live_reload::frame(s, Vec::new()) {
            ctx.request_repaint();
        }
        {
            misty_engine::profile_scope!("Play.Tick");
            play::tick(s, ctx.input(|i| i.stable_dt));
        }
        // Gamepad rumble scripts asked for.
        if let Some(motors) = s.runtime.as_ref().and_then(|r| r.take_rumble()) {
            game_input::set_rumble(motors);
        }
        // What the game asked of the editor's scripts, then the cursor both agree on.
        control::after_game(s);
        self.cursor.sync(ctx, s);
        let errors = s.console.count(LogLevel::Error);
        if s.console.error_pause && errors > self.errors_seen && s.play == PlayState::Playing {
            s.play = PlayState::Paused;
        }
        self.errors_seen = errors;
        if s.play == PlayState::Playing {
            let (focused, minimized) = crate::play_pacing::window(ctx);
            let vsync = crate::full_screen::vsync(s);
            let pace = crate::play_pacing::Pace {
                focused,
                minimized,
                vsync,
                target_frame_rate: s
                    .project_settings
                    .player
                    .as_ref()
                    .map_or(-1, |p| p.target_frame_rate),
            };
            self.play_pacer.request_next(ctx, pace);
        } else {
            self.play_pacer.reset();
        }
    }

    /// Save prompt, window-close interception and the window title.
    fn scene_file_frame(&mut self, ctx: &egui::Context) {
        let s = &mut self.state;
        // Closing the window with unsaved changes asks first (scripts, then the scene).
        let closing = ctx.input(|i| i.viewport().close_requested());
        // (A script's full screen counts while the game runs.)
        let game = s.full_screen() || (s.play.in_play_mode() && s.window_full_screen());
        if closing && game && !s.files.quit_confirmed {
            // Alt+F4 closes the game, not the editor behind it.
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            match s.play.in_play_mode() {
                true => s.push_stop(),
                false => s.set_full_screen(false),
            }
            ctx.request_repaint();
        } else if closing && s.code_editor.cancel_close() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        } else if closing && s.shader_graph.cancel_close() {
            // The Shader Graph window asks about its unsaved graph first.
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        } else if closing && crate::graph_prompt::cancel_close(s) {
            // So do the Script Graph, Effect Graph and Behaviour Tree windows.
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        } else if closing && !s.files.quit_confirmed && crate::prefab_mode::active(s) {
            // Leave Prefab Mode first (Auto Save saves, otherwise its bar asks), then close.
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if crate::prefab_mode::leave_for_scene_change(s) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        } else if closing && !s.files.quit_confirmed {
            if s.play.in_play_mode() {
                play::stop(s);
            }
            if !scene_files::dirty_now(s).is_empty() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                s.files.prompt = Some(AfterPrompt::Quit);
            }
        }
        if let Some(action) = layouts::save_prompt_ui(ctx, s) {
            s.push(action);
            ctx.request_repaint();
        }
        match crate::project_lock::prompt_ui(ctx, &mut s.project_lock) {
            Some(crate::project_lock::Choice::Cancel) => s.files.open_hub = Some(false),
            Some(crate::project_lock::Choice::ReadOnly) => s.console.warn(
                "This project is open in another editor: opened read-only (nothing is saved).",
            ),
            None => {}
        }
        if let Some(action) = scene_files::prompt_ui(ctx, s)
            && scene_files::perform(s, action)
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        scene_files::refresh_dirty(s);
        let title = scene_files::window_title(s);
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }

    /// Play Full Screen: the game over the whole window instead of the editor.
    fn game_only(&mut self, ui: &mut egui::Ui) {
        misty_engine::profile_scope!("Editor.Panels", misty_engine::profiler::Category::Ui);
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                crate::panels::game::show_full_screen(ui, &mut self.state, self.gpu.as_mut());
                let playing = self.state.play.in_play_mode();
                self.full_screen.hint(ui, playing);
            });
    }

    /// The title bar, toolbar, status bar and docked windows.
    fn editor_panels(&mut self, ui: &mut egui::Ui) {
        let ctx = &ui.ctx().clone();
        let bars_scope = misty_engine::profiler::Scope::begin_lazy(
            || "Editor.Bars",
            Some(misty_engine::profiler::Category::Others),
        );
        let bar_frame = egui::Frame::new()
            .fill(theme::tab_bar_bg())
            .inner_margin(egui::Margin::symmetric(4, 2));
        // Editor scripts can hide each bar.
        let bars = self.state.editor_scripts.control.bars;
        if bars.title {
            egui::Panel::top("menu_bar")
                .exact_size(title_bar::HEIGHT)
                .frame(egui::Frame::NONE)
                .show_separator_line(false)
                .show(ui, |ui| self.title_bar(ui, bars.menu));
        } else if bars.menu {
            egui::Panel::top("menus_only")
                .frame(bar_frame)
                .show(ui, |ui| menu_bar::show_menus(ui, &mut self.state));
        }
        if bars.toolbar {
            egui::Panel::top("main_toolbar")
                .frame(bar_frame.inner_margin(egui::Margin::symmetric(6, 4)))
                .show(ui, |ui| toolbar::show(ui, &mut self.state));
        }
        if bars.status {
            egui::Panel::bottom("status_bar")
                .frame(bar_frame)
                .show(ui, |ui| status_bar::show(ui, &mut self.state));
        }
        // "X.scene changed on disk — Reload / Keep mine" (non-modal, under the toolbar).
        if !self.state.live.scenes.conflicts.is_empty() {
            egui::Panel::top("scene_changed_bar")
                .frame(
                    egui::Frame::new()
                        .fill(crate::live_reload::scenes::BAR_FILL)
                        .inner_margin(egui::Margin::symmetric(10, 4)),
                )
                .show(ui, |ui| {
                    crate::live_reload::scenes::bar(ui, &mut self.state)
                });
        }
        // Before the panels, so arrow keys and Enter reach the palette first.
        crate::search::palette::show(ctx, &mut self.state);
        drop(bars_scope);

        let mut style = theme::dock_style(ctx);
        if self.state.play.in_play_mode() {
            // Play-mode tint, as a reminder that changes will be reverted.
            style.tab_bar.bg_fill = theme::play_tint().gamma_multiply(0.45);
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::border()))
            .show(ui, |ui| {
                misty_engine::profile_scope!("Editor.Panels", misty_engine::profiler::Category::Ui);
                if let Some(m) = self.state.editor_scripts.control.maximized {
                    return self.maximized_panel(ui, style, m);
                }
                DockArea::new(&mut self.dock)
                    .style(style)
                    .show_leaf_collapse_buttons(false)
                    .show_inside(
                        ui,
                        &mut PanelViewer {
                            state: &mut self.state,
                            gpu: self.gpu.as_mut(),
                        },
                    );
            });
    }

    /// One panel in place of the dock (`EditorPanels.Maximize`); the dock itself stays as it is.
    fn maximized_panel(
        &mut self,
        ui: &mut egui::Ui,
        style: egui_dock::Style,
        m: control::Maximized,
    ) {
        let mut viewer = PanelViewer {
            state: &mut self.state,
            gpu: self.gpu.as_mut(),
        };
        if m.tabs {
            let mut dock = DockState::new(vec![m.tab]);
            DockArea::new(&mut dock)
                .id(egui::Id::new("misty_maximized_panel"))
                .style(style)
                .show_leaf_collapse_buttons(false)
                .show_leaf_close_all_buttons(false)
                .show_close_buttons(false)
                .draggable_tabs(false)
                .show_inside(ui, &mut viewer);
        } else {
            let fill = ui.visuals().panel_fill;
            ui.painter().rect_filled(ui.max_rect(), 0.0, fill);
            egui_dock::TabViewer::ui(&mut viewer, ui, &mut { m.tab });
        }
    }

    /// The frameless window's title bar: menus, "Misty Engine — project — scene", window buttons.
    fn title_bar(&mut self, ui: &mut egui::Ui, menus: bool) {
        let style = title_bar::BarStyle {
            bg: theme::tab_bar_bg(),
            text: theme::text(),
            dim: theme::text_dim(),
            hover: theme::shade(egui::Color32::from_white_alpha(18)),
        };
        let (project, scene) = scene_files::title_parts(&self.state);
        // Empty parts are left out, so there is never a "— —" gap.
        let rest: String = [project, scene]
            .iter()
            .filter(|p| !p.is_empty())
            .map(|p| format!("  —  {p}"))
            .collect();
        let title = title_bar::title_job(crate::branding::PRODUCT, &rest, &style);
        title_bar::show(ui, &style, title, |ui| match menus {
            true => menu_bar::show_menus(ui, &mut self.state),
            false => ui.max_rect().left(),
        });
    }

    /// The editor's windows and prompts over the panels.
    fn floating_windows(&mut self, ctx: &egui::Context) {
        crate::project_settings::show(ctx, &mut self.state);
        crate::snap_window::show(ctx, &mut self.state);
        crate::vcs::window::show(ctx, &mut self.state);
        crate::vgeo_convert::show(ctx, &mut self.state);
        crate::saveloc::show(ctx, &mut self.state);
        crate::multiplayer::show(ctx, &mut self.state);
        crate::mesh_builder::shape_window(ctx, &mut self.state);
        crate::ragdoll_wizard::window(ctx, &mut self.state);
        crate::panels::preset_window(ctx, &mut self.state);
        crate::branding::about::show(ctx, &mut self.state.about_open);
        crate::panels::code_editor::show_windows(ctx, &mut self.state);
        let s = &mut self.state;
        crate::theme::editor::show_window(ctx, &mut s.appearance, &mut s.console);
        crate::panels::shader_graph::show_windows(ctx, &mut self.state);
        crate::graph_prompt::show(ctx, &mut self.state);
        crate::editor_scripts::progress_ui(ctx, &self.state);
    }

    /// Restart into the new build: write the restore file, start the new exe with
    /// `--restore`, then close (scenes were saved or discarded at the prompt before).
    fn restart(&mut self, ctx: &egui::Context) {
        let dock = self.saved_dock.as_ref().unwrap_or(&self.dock);
        let file = match crate::live_reload::restore::write(&self.state, dock) {
            Ok(f) => f,
            Err(e) => {
                self.state.console.log(
                    LogLevel::Error,
                    format!("Restart: could not write the restore file: {e}"),
                );
                return;
            }
        };
        // What on_exit would save, before the new process reads it.
        self.save_layout(true);
        scene_files::remember_scene_view(&self.state);
        match self.state.live.dev.launch(&file) {
            Ok((exe, note)) => {
                if let Some(n) = note {
                    self.state.console.info(n);
                }
                self.state
                    .console
                    .info(format!("Restarting into {}…", exe.display()));
                self.state.files.quit_confirmed = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Err(e) => {
                let _ = std::fs::remove_file(&file);
                self.state
                    .console
                    .log(LogLevel::Error, format!("Restart failed: {e}"));
            }
        }
    }

    /// The editor frame panicked (`launcher` caught it): back up unsaved work and finish the
    /// crash log before the process exits.
    pub fn crashed(&mut self, payload: &(dyn std::any::Any + Send)) {
        let out = crate::autosave::crash::after_panic(&mut self.state, payload);
        eprintln!(
            "editor crashed: {} emergency backups, log {:?}",
            out.backups.len(),
            out.log
        );
    }

    /// The user is mid-interaction: a mouse button is down or a text field has focus.
    fn interacting(ctx: &egui::Context) -> bool {
        ctx.input(|i| i.pointer.any_down()) || ctx.egui_wants_keyboard_input()
    }
}

impl eframe::App for EditorApp {
    fn on_exit(&mut self) {
        // Shader compiles and imports still queued belong to this project: drop them, so
        // nothing of it lands in the next project's caches.
        misty_engine::load_queue::cancel_all();
        crate::mcp::live::shutdown(&mut self.state);
        self.save_layout(true);
        crate::editor_scripts::on_exit(&mut self.state);
        self.save_hub_thumbnail();
        // Screenshot runs leave the saved view alone so they stay repeatable, and print the
        // Console's warnings and errors (automated smoke tests read them from stderr).
        if self.capture.is_none() {
            scene_files::remember_scene_view(&self.state);
        } else {
            for (_, e) in self.state.console.since(0) {
                if e.level != crate::console::LogLevel::Info {
                    eprintln!("console {:?}: {}", e.level, e.message);
                }
            }
        }
        if let Err(e) = misty_engine::profiler::capture::finish() {
            eprintln!("profiler capture: {e}");
        }
        if let Err(e) = misty_engine::render::save_pipeline_cache() {
            eprintln!("pipeline cache not saved: {e}");
        }
        // Last: the steps above (editor scripts' exit hooks, the MCP session) may still save.
        misty_engine::asset_db::saver::flush();
        // A normal exit: this session's backups go, the session marker says "clean".
        crate::autosave::clean_exit(&mut self.state);
        crate::project_lock::close(&mut self.state.project_lock);
        self.state.console.flush_log();
    }

    /// Only the window position/size is persisted by eframe; editor state lives in the project.
    fn persist_egui_memory(&self) -> bool {
        false
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        crate::repaint_log::frame(&ctx);
        crate::scene_camera::bench::frame_start(&ctx);
        self.poll_gpu_start(&ctx);
        // Play can also end without the Play button (an update installs, the window closes).
        if !self.state.play.in_play_mode()
            && let Some(dock) = self.saved_dock.take()
        {
            self.dock = dock;
        }
        // Escape first: it frees the mouse before a script, a panel or the game sees the key.
        if self.cursor.escape(&ctx, &mut self.state) {
            self.state.editor_scripts.control.escaped();
        }
        // Editor scripts: what changed since the last frame, and what they changed.
        control::begin(&ctx, &mut self.state, &self.dock);
        self.sync_panels();
        let full = self.state.full_screen();
        let window_full = self.state.window_full_screen();
        if self.full_screen.sync(&ctx, window_full) && full {
            crate::full_screen::take_input(&ctx, &mut self.state);
        }
        self.state.editor_scripts.control.flush(&ctx);
        apply_vsync(&mut self.state, frame);
        self.state.ui_scale.apply(&ctx);
        // The optional Behaviour Trees package shows its menus while installed.
        crate::panels::behaviour_tree::note_package(&self.state);
        let s = &mut self.state;
        s.appearance.sync(&ctx, &mut s.console);
        s.console.flush_log();
        let s = &mut self.state;
        let (clips, clip) = (&mut s.anim_clips, &s.animation.clip);
        s.undo
            .begin_frame(Self::interacting(&ctx), &s.scene, &s.selection, || {
                clips.snapshot(clip.as_deref()?)
            });
        {
            let _scope = misty_engine::profiler::Scope::begin_lazy(
                || "Editor.Shortcuts",
                Some(misty_engine::profiler::Category::Others),
            );
            self.shortcuts(&ctx);
        }
        {
            misty_engine::profile_scope!(
                "Editor.GameFrame",
                misty_engine::profiler::Category::Others
            );
            self.game_frame(&ctx);
        }
        animation::preview::pre_frame(&mut self.state, ctx.input(|i| i.stable_dt));
        crate::panels::timeline::preview::pre_frame(&mut self.state, ctx.input(|i| i.stable_dt));

        // The frame's own question: Error Pause or a script may just have paused the game.
        let full = self.state.full_screen();
        self.state.game_view.drawn = false;
        if full {
            self.game_only(ui);
        } else {
            self.editor_panels(ui);
        }

        // Everything after the panels, by profiler scope (a stall here used to show in none).
        let after_scope = misty_engine::profiler::Scope::begin_lazy(
            || "Editor.AfterPanels",
            Some(misty_engine::profiler::Category::Others),
        );
        // Files dropped from the OS where no panel took them: into the open Project folder.
        crate::os_drop::fallback(&ctx, &mut self.state);
        // Shader variants compile the first time a view needs them (a new scene, a material
        // or effect first seen): say so, since that frame takes longer.
        // (The status bar shows the compiles in progress, see `status_bar`.)
        let shaders = misty_engine::render::pipelines_built();
        if shaders > self.shaders_seen {
            self.shaders_seen = shaders;
            self.pipeline_cache_due =
                Some(std::time::Instant::now() + std::time::Duration::from_secs(3));
        }
        if self
            .pipeline_cache_due
            .is_some_and(|t| std::time::Instant::now() >= t)
        {
            self.pipeline_cache_due = None;
            let _ = std::thread::Builder::new()
                .name("misty pipeline cache".into())
                .spawn(|| {
                    if let Err(e) = misty_engine::render::save_pipeline_cache() {
                        eprintln!("pipeline cache not saved: {e}");
                    }
                });
        }
        // The Recorder: start / stop, capture the frame the game just advanced to.
        {
            let _scope = misty_engine::profiler::Scope::begin_lazy(
                || "Editor.Recorder",
                Some(misty_engine::profiler::Category::Others),
            );
            self.state.recorder.gpu_starting = self.gpu.is_none() && self.gpu_start.is_some();
            if crate::recorder::gpu_frame(self.gpu.as_mut(), &mut self.state) {
                ctx.request_repaint();
            }
        }
        // Lightmap bakes run on their own thread: pick up the result when it is done.
        if crate::lightmap_tools::poll(&mut self.state) {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        // Material previews asked for while drawing the panels; probe bakes and Realtime probes.
        if let Some(gpu) = self.gpu.as_mut() {
            let _scope = misty_engine::profiler::Scope::begin_lazy(
                || "Editor.Previews",
                Some(misty_engine::profiler::Category::Others),
            );
            if crate::probe_tools::gpu_frame(gpu, &mut self.state) {
                ctx.request_repaint();
            }
            if crate::light_probe_tools::gpu_frame(gpu, &mut self.state) {
                ctx.request_repaint();
            }
            let previews = &mut self.state.project.thumbnails.materials;
            crate::material_preview::render(gpu, previews);
            if previews.pending() {
                ctx.request_repaint();
            }
            let terrain = &mut self.state.project.thumbnails.terrain;
            crate::terrain_previews::render(gpu, terrain);
            if terrain.pending() {
                ctx.request_repaint();
            }
        }
        let windows_scope = misty_engine::profiler::Scope::begin_lazy(
            || "Editor.Windows",
            Some(misty_engine::profiler::Category::Others),
        );
        build_settings::show(&ctx, &mut self.state);
        let root = self.state.project.root.clone();
        let vcs_scope = misty_engine::profiler::Scope::begin_lazy(
            || "Editor.Vcs",
            Some(misty_engine::profiler::Category::Others),
        );
        if self.state.vcs.frame(&root) {
            ctx.request_repaint();
        } else if self.state.vcs.enabled {
            // Wake up for the next status poll while the editor sits idle.
            ctx.request_repaint_after(std::time::Duration::from_secs(3));
        }
        drop(vcs_scope);
        if !full {
            self.floating_windows(&ctx);
        }
        // Last, so the tutorial card and highlight sit on top of everything drawn above.
        crate::tutorials::frame(&ctx, &mut self.state);
        drop(windows_scope);
        if self.capture.as_mut().is_some_and(Capture::play_due) {
            self.state.push(Action::TogglePlay);
        }
        if self.capture.as_mut().is_some_and(Capture::stop_due) && self.state.play.in_play_mode() {
            self.state.push(Action::TogglePlay);
        }
        if let Some(rel) = self.capture.as_mut().and_then(Capture::scene_due) {
            self.state.push(Action::OpenScenePath(rel));
        }
        // AI tools (MCP): requests from the loopback bridge, before queued actions apply.
        {
            let _scope = misty_engine::profiler::Scope::begin_lazy(
                || "Editor.Mcp",
                Some(misty_engine::profiler::Category::Others),
            );
            crate::mcp::live::frame(&ctx, &mut self.state, self.gpu.as_mut());
        }
        {
            let _scope = misty_engine::profiler::Scope::begin_lazy(
                || "Editor.Actions",
                Some(misty_engine::profiler::Category::Others),
            );
            self.apply_actions(&ctx);
        }
        let end_scope = misty_engine::profiler::Scope::begin_lazy(
            || "Editor.EndFrame",
            Some(misty_engine::profiler::Category::Others),
        );
        crate::saveloc::frame(&mut self.state);
        // SaveSystem.Save asked for a thumbnail of the game's last frame.
        if let Some(path) = misty_engine::save::take_thumbnail_request()
            && let Some((w, h, rgba)) = self.gpu.as_ref().and_then(|g| g.game_view_pixels())
            && let Err(e) = misty_engine::save::write_thumbnail(&path, w, h, rgba)
        {
            self.state.console.warn(format!("Save thumbnail: {e}"));
        }
        // ScreenCapture.CaptureScreenshot: the Game view's last frame.
        if misty_engine::screen_capture::pending()
            && let Some((w, h, rgba)) = self.gpu.as_ref().and_then(|g| g.game_view_pixels())
        {
            for e in misty_engine::screen_capture::write_all(w, h, &rgba) {
                self.state.console.warn(format!("Screenshot: {e}"));
            }
        }
        if let Some(text) = self.state.os_clipboard_out.take() {
            ctx.copy_text(text);
        }
        animation::preview::post_frame(&mut self.state, Self::interacting(&ctx));
        crate::terrain_tools::end_frame(&mut self.state, Self::interacting(&ctx));
        // A nav mesh bake finishing while its window is hidden.
        crate::panels::navigation::poll(&mut self.state);
        self.state.undo.end_frame(Self::interacting(&ctx));
        for e in misty_engine::asset_db::saver::take_errors() {
            self.state.console.warn(format!("Could not save {e}"));
        }
        {
            let _scope = misty_engine::profiler::Scope::begin_lazy(
                || "Editor.Updater",
                Some(misty_engine::profiler::Category::Others),
            );
            crate::updater::editor::frame(&ctx, &mut self.state);
        }
        // Dev builds: a newer exe in target/, a rebuild finishing.
        if crate::live_reload::dev_build::frame(&mut self.state) {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        {
            let _scope = misty_engine::profiler::Scope::begin_lazy(
                || "Editor.SceneFiles",
                Some(misty_engine::profiler::Category::Others),
            );
            self.scene_file_frame(&ctx);
        }
        {
            let _scope = misty_engine::profiler::Scope::begin_lazy(
                || "Editor.Autosave",
                Some(misty_engine::profiler::Category::Others),
            );
            crate::autosave::frame(&ctx, &mut self.state);
        }
        if std::mem::take(&mut self.state.live.restart_now) {
            self.restart(&ctx);
        }
        {
            let _scope = misty_engine::profiler::Scope::begin_lazy(
                || "Editor.SaveLayout",
                Some(misty_engine::profiler::Category::Others),
            );
            self.save_layout(false);
        }
        drop(end_scope);
        drop(after_scope);
        // Screenshots show the finished scene: they wait for the background loads too.
        let busy = self.capture.is_some() && self.background_busy();
        if let Some(capture) = &mut self.capture {
            if let Some(gpu) = &self.gpu {
                let stats = gpu.renderer.stats();
                capture.note_loading(busy || stats.loading > 0 || stats.grass_pending > 0);
            } else {
                capture.note_loading(busy);
            }
            let timeline = crate::panels::timeline::capture_waiting(&self.state);
            capture.hold(timeline || busy);
            if capture.held_long() {
                // A capture that never shoots: say what keeps it waiting.
                let q = misty_engine::load_queue::shaders().progress();
                let i = misty_engine::load_queue::imports().progress();
                let parts = self.gpu.as_ref().map(|g| g.renderer.background_working());
                eprintln!(
                    "capture waiting: gpu start {}, shaders {}/{}, imports {}/{}, renderer working (variants, textures, custom) {parts:?}, timeline {timeline}",
                    self.gpu_start.is_some(),
                    q.done,
                    q.total,
                    i.done,
                    i.total,
                );
            }
            capture.update(&ctx);
            // Screenshot runs close without a save prompt (and never save the scene).
            if capture.saved() {
                self.state.files.quit_confirmed = true;
            }
        }
        crate::scene_camera::bench::frame_end();
        // One profiler frame per editor frame; a Profiler out of sight stops recording.
        crate::panels::profiler::sync(&mut self.state, &ctx);
        misty_engine::profiler::end_frame();
        if misty_engine::profiler::enabled() {
            ctx.request_repaint();
        }
    }
}

/// The mouse was pressed this frame: inside the game image?
fn pressed_in_game(ctx: &egui::Context, s: &EditorState) -> Option<bool> {
    // From the events: after a press and a release in one (slow) frame the pointer state no
    // longer knows where the press was.
    let p = ctx.input(|i| {
        i.events.iter().rev().find_map(|e| match e {
            egui::Event::PointerButton {
                pos, pressed: true, ..
            } => Some(*pos),
            _ => None,
        })
    })?;
    Some(s.game_view.drawn && s.game_view.view_rect.contains(p))
}

/// `PlayMode.Start` … as the Play and Pause buttons' commands; `None` when there is nothing to
/// do.
fn play_action(action: Action, play: PlayState) -> Option<Action> {
    let Action::Play(command) = action else {
        return Some(action);
    };
    match (command, play) {
        (PlayCommand::Start, PlayState::Edit)
        | (PlayCommand::Stop, PlayState::Playing | PlayState::Paused) => Some(Action::TogglePlay),
        (PlayCommand::Pause, PlayState::Playing) | (PlayCommand::Resume, PlayState::Paused) => {
            Some(Action::TogglePause)
        }
        _ => None,
    }
}

/// The Game view's VSync toggle (saved in `hub.json`, read once): the window's present mode
/// follows it, switched on the next paint.
fn apply_vsync(s: &mut crate::state::EditorState, frame: &mut eframe::Frame) {
    let vsync = crate::full_screen::vsync(s);
    let mode = match vsync {
        true => egui_wgpu::wgpu::PresentMode::AutoVsync,
        false => egui_wgpu::wgpu::PresentMode::AutoNoVsync,
    };
    if let Some(mut c) = frame.wgpu_surface_config()
        && c.present_mode != mode
    {
        c.present_mode = mode;
        frame.set_wgpu_surface_config(c);
    }
}
