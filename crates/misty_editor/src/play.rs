//! Play mode: snapshot on Play, run the game loop, restore everything on Stop.

use misty_engine::audio::Audio;
use misty_engine::build::SceneRef;
use misty_engine::runtime::{Runtime, Time};
use misty_engine::scripting::{LogKind, Request};

use crate::console::LogLevel;
use misty_engine::scene::Scene;

use crate::selection::Selection;
use crate::state::{EditorState, PlayState};
use crate::undo::UndoStack;

/// Edit-mode state saved when Play starts.
pub struct PlaySession {
    pub(crate) scene: Scene,
    selection: Selection,
    undo: UndoStack,
    pub(crate) dirty: bool,
    /// Terrain data from before its first edit in Play mode (Inspector buttons, settings):
    /// put back on Stop, like the scene.
    terrains: Vec<crate::terrain_tools::TerrainSnapshot>,
    /// What the (maybe locked) Inspector showed and which Hierarchy rows were open: objects
    /// spawned or reloaded while playing are gone after Stop, so these come back too.
    inspector_targets: Vec<misty_engine::hecs::Entity>,
    expanded: std::collections::HashSet<misty_engine::hecs::Entity>,
    /// `ControllerStore::generation` the running game has caught up with.
    controllers_seen: u64,
    /// `MaskStore::generation` the running game has caught up with.
    masks_seen: u64,
    /// `ClipStore::generation` the running game has caught up with.
    clips_seen: u64,
}

impl PlaySession {
    /// Keep `path`'s terrain data as it was before its first edit while playing.
    pub fn remember_terrain(&mut self, path: &str) {
        if self.terrains.iter().any(|t| t.path == path) {
            return;
        }
        if let Some((data, _)) = misty_engine::terrain::store::get(path) {
            self.terrains.push(crate::terrain_tools::TerrainSnapshot {
                path: path.to_owned(),
                data: (*data).clone(),
            });
        }
    }

    /// The scene as it was when Play started (Multiplayer Play Mode's players load it).
    pub fn edit_scene(&self) -> &Scene {
        &self.scene
    }

    /// The Edit-mode scene and its undo history, restored on Stop (asset renames rewrite them).
    pub fn scenes_mut(&mut self) -> Vec<&mut Scene> {
        let mut out = vec![&mut self.scene];
        out.extend(self.undo.scenes_mut());
        out
    }
}

/// Enter Play mode (optionally starting paused, like pressing Pause before Play).
pub fn start(s: &mut EditorState) {
    if s.play.in_play_mode() {
        return;
    }
    misty_engine::profile_scope!("Play.Start");
    if s.console.clear_on_play {
        s.console.clear();
    }
    // C# scripts must compile first, like the familiar engine (an unchanged project reuses the
    // build made in the background when it opened).
    {
        misty_engine::profile_scope!("Play.Start.CompileCSharp");
        let result = misty_engine::scripting::csharp::check_project(&s.project.root);
        s.code_editor.csharp_compiled();
        if s.console.report_compile(&result) {
            s.console.log_with_compile_errors(
                "All compiler errors have to be fixed before you can enter Play mode.",
            );
            return;
        }
    }
    let scene = {
        misty_engine::profile_scope!("Play.Start.CopyScene");
        s.scene.clone()
    };
    s.play_session = Some(PlaySession {
        scene,
        selection: s.selection.clone(),
        undo: std::mem::take(&mut s.undo),
        dirty: s.scene_dirty,
        terrains: Vec::new(),
        inspector_targets: s.inspector_targets.clone(),
        expanded: s.hierarchy.expanded.clone(),
        controllers_seen: s.anim_clips.controllers.generation(),
        masks_seen: s.anim_clips.masks.generation(),
        clips_seen: s.anim_clips.generation(),
    });
    s.time = Time::new(&s.project_settings.time);
    // The editor's clip preview stops when the game starts.
    if let Some(p) = s.clip_preview.as_mut() {
        p.stop_all();
    }
    // Each Play session picks its locale like a game launch (Localization ▸ Startup Locale).
    misty_engine::localization::reset_session();
    // The active Build Profile's scripting defines (`--#if`, `Application.HasDefine`).
    misty_engine::build_profile::set_active_defines(crate::build_settings::play_defines(s));
    let mut audio = {
        misty_engine::profile_scope!("Play.Start.Audio");
        Audio::with_device(s.project.root.clone())
    };
    audio.set_muted(s.game_view.mute);
    let mut runtime = Runtime::start_with_audio(
        &mut s.scene,
        s.project.root.clone(),
        &s.project_settings,
        audio,
    );
    // Addressables load per the Asset Groups window's Play Mode Script.
    runtime.set_assets(misty_engine::asset_groups::AssetSystem::for_editor(
        &s.project.root,
        s.build_settings.target.slug(),
    ));
    s.runtime = Some(runtime);
    flush_logs(s);
    // Multiplayer Play Mode: host and open the player windows.
    crate::multiplayer::on_play_started(s);
    flush_logs(s);
    s.game_view.focused = s.game_view.play_mode_target != 2;
    s.play = if s.pause_on_play {
        PlayState::Paused
    } else {
        PlayState::Playing
    };
    s.console.info("Entered Play mode.");
}

/// While playing: the scenes as they were before Play and whether they had unsaved changes
/// (what autosave backs up; Play-mode changes are thrown away on Stop).
pub fn edit_scene(s: &EditorState) -> Option<(&Scene, bool)> {
    s.play_session.as_ref().map(|p| (&p.scene, p.dirty))
}

/// Leave Play mode: every change made while playing is reverted.
pub fn stop(s: &mut EditorState) {
    let Some(session) = s.play_session.take() else {
        return;
    };
    misty_engine::profile_scope!("Play.Stop");
    crate::multiplayer::on_play_stopped(s);
    {
        misty_engine::profile_scope!("Play.Stop.Runtime");
        // Scripts get OnDisable / OnDestroy while the played scene still exists.
        if let Some(rt) = s.runtime.as_mut() {
            rt.shutdown(&mut s.scene);
        }
        flush_logs(s);
        s.runtime = None;
    }
    crate::game_input::stop_rumble();
    let mut scene = session.scene;
    {
        misty_engine::profile_scope!("Play.Stop.Scene");
        // Objects spawned while playing must not lend their handles to new editor objects.
        scene.retire_ids_of(&s.scene);
        s.scene = scene;
    }
    s.selection = session.selection;
    s.selection.retain_existing(&s.scene);
    s.undo = session.undo;
    s.scene_dirty = session.dirty;
    s.inspector_targets = session.inspector_targets;
    s.inspector_targets.retain(|e| s.scene.contains(*e));
    s.hierarchy.expanded = session.expanded;
    for t in session.terrains {
        misty_engine::terrain::store::insert(&t.path, t.data);
    }
    // Scripts may have changed the text scale or colour filter: back to Player Settings.
    crate::project_settings::install_accessibility(s);
    s.play = PlayState::Edit;
    s.game_view.full_screen_request = None;
    s.console.info("Exited Play mode.");
}

/// Hand Animator Controllers edited in the Animator window since the last frame to the running
/// game: its Animators move onto the new versions (the edits are already saved, so Stop keeps
/// them). One counter compare while nothing changes; runs while paused too, so the live view
/// follows an edit at once.
pub fn sync_controllers(s: &mut EditorState) {
    sync_masks(s);
    sync_overrides(s);
    sync_clips(s);
    let generation = s.anim_clips.controllers.generation();
    let Some(session) = s.play_session.as_mut() else {
        return;
    };
    if session.controllers_seen == generation {
        return;
    }
    let changed = s
        .anim_clips
        .controllers
        .changed_since(session.controllers_seen);
    session.controllers_seen = generation;
    if let Some(runtime) = s.runtime.as_mut() {
        for (path, c) in changed {
            runtime.reload_animator_controller(&path, c);
        }
    }
}

/// Animation clips changed while playing (Loop Time in the Inspector, a file changed outside
/// the editor) reach the running Animators, Animation components and Timelines.
fn sync_clips(s: &mut EditorState) {
    let generation = s.anim_clips.generation();
    let Some(session) = s.play_session.as_mut() else {
        return;
    };
    if session.clips_seen == generation {
        return;
    }
    let changed = s.anim_clips.changed_since(session.clips_seen);
    session.clips_seen = generation;
    if let Some(runtime) = s.runtime.as_mut() {
        for (path, c) in changed {
            runtime.reload_animation_clip(&path, c);
        }
    }
}

/// Animator Override Controllers edited in the Inspector while playing: the running Animators
/// that play one get its base controller with the new overrides (keeping their states).
fn sync_overrides(s: &mut EditorState) {
    let changed = s.anim_clips.overrides.take_changed();
    if changed.is_empty() || s.play_session.is_none() {
        return;
    }
    for (path, o) in changed {
        let Some(base) = o.controller.clone() else {
            continue;
        };
        let mut seen = vec![path.clone()];
        let Ok(base) = crate::override_controllers::load_base(s, &base, &mut seen) else {
            continue;
        };
        if let Some(runtime) = s.runtime.as_mut() {
            runtime.reload_animator_controller(&path, o.apply(&base));
        }
    }
}

/// Avatar Masks edited in the Inspector while playing reach the running Animators' layers.
fn sync_masks(s: &mut EditorState) {
    let generation = s.anim_clips.masks.generation();
    let Some(session) = s.play_session.as_mut() else {
        return;
    };
    if session.masks_seen == generation {
        return;
    }
    let changed = s.anim_clips.masks.changed_since(session.masks_seen);
    session.masks_seen = generation;
    if let Some(runtime) = s.runtime.as_mut() {
        for (path, m) in changed {
            runtime.reload_avatar_mask(&path, m);
        }
    }
}

/// Run one frame of the game if playing (or a single step while paused).
pub fn tick(s: &mut EditorState, real_dt: f32) {
    sync_controllers(s);
    let run = match s.play {
        PlayState::Playing => true,
        PlayState::Paused => std::mem::take(&mut s.step_requested),
        PlayState::Edit => false,
    };
    let (muted, paused) = (s.game_view.mute, s.play == PlayState::Paused);
    if let Some(runtime) = s.runtime.as_mut() {
        runtime.set_audio_state(muted, paused);
    }
    if !run || crate::recorder::holds_game(s) {
        return;
    }
    // A single step advances one nominal frame.
    // A recording runs the game in capture time: one frame of its rate a frame.
    let dt = if s.play == PlayState::Paused {
        1.0 / 60.0
    } else {
        crate::recorder::capture_dt(s).unwrap_or(real_dt)
    };
    s.time.advance(dt);
    crate::recorder::on_tick(s);
    let input = std::mem::take(&mut s.game_input);
    // The Script Graph window's debugger: the graph, breakpoints and object to watch.
    crate::panels::script_graph::sync_debugger(s);
    if let Some(runtime) = s.runtime.as_mut() {
        runtime.update(&mut s.scene, &s.time, input);
        // SaveSystem.Load reloaded the scene: its objects are new (and Play mode's undo
        // history holds copies of the old ones).
        if runtime.take_scene_reloaded() {
            s.selection.clear();
            s.inspector_targets.clear();
            s.undo.clear();
        }
    }
    flush_logs(s);
    // A flow that reached a breakpoint pauses Play.
    crate::panels::script_graph::read_debugger(s);
    // The Behaviour Tree window's live node states and blackboard.
    crate::panels::behaviour_tree::read_debugger(s);
    handle_requests(s);
}

/// `SceneManager.LoadScene` / `UnloadSceneAsync` / `Application.Quit` from scripts.
fn handle_requests(s: &mut EditorState) {
    let Some(runtime) = s.runtime.as_mut() else {
        return;
    };
    // The last single LoadScene of a frame wins; additive loads and unloads run in order.
    let mut load = None;
    let mut net_load = None;
    for r in runtime.take_requests() {
        match r {
            Request::LoadScene(scene) => load = Some(scene),
            Request::NetworkLoadScene(path) => net_load = Some(path),
            // Full screen, the game's own Quit button is the way out, as in a build.
            Request::Quit if s.full_screen() => {
                s.console.info("Application.Quit(): stopping Play mode");
                s.push_stop();
            }
            Request::Quit => s.console.info("Application.Quit() ignored in the editor"),
            other => {
                let root = s.project.root.clone();
                let Some(runtime) = s.runtime.as_mut() else {
                    return;
                };
                if let Err(e) =
                    runtime.apply_scene_request(&mut s.scene, &s.build_settings, &root, &other)
                {
                    s.console.log(LogLevel::Error, e);
                }
                s.selection.retain_existing(&s.scene);
                // Undo would bring back (or drop) the scene's objects behind the game's back.
                s.undo.clear();
            }
        }
    }
    flush_logs(s);
    if let Some(scene) = load {
        load_scene(s, &scene);
    }
    // A multiplayer server's scene (any project scene).
    if let Some(path) = net_load {
        load_scene_path(s, &path);
    }
}

/// Swap in a build scene while playing (the edit-mode scene comes back on Stop).
fn load_scene(s: &mut EditorState, which: &SceneRef) {
    match s.build_settings.resolve(which) {
        Ok((rel, _)) => load_scene_path(s, &rel),
        Err(e) => s.console.log(LogLevel::Error, e),
    }
}

/// Swap in the project scene `rel` while playing; a network session carries over.
fn load_scene_path(s: &mut EditorState, rel: &str) {
    // Objects marked DontDestroyOnLoad: keep the runtime and swap scenes inside it.
    if let Some(rt) = s.runtime.as_mut()
        && rt.has_persistent_objects(&s.scene)
    {
        let result = std::fs::read_to_string(s.project.root.join(rel))
            .map_err(|e| format!("{rel}: {e}"))
            .and_then(|text| rt.load_scene_single(&mut s.scene, rel, &text));
        if let Err(e) = result {
            s.console.log(LogLevel::Error, e);
        }
        s.selection.clear();
        s.inspector_targets.clear();
        s.undo.clear();
        flush_logs(s);
        return;
    }
    let loaded = misty_engine::scene::Scene::load(&s.project.root.join(rel));
    match loaded {
        Ok((mut scene, report)) => {
            for w in report.warnings {
                s.console.warn(format!("{rel}: {w}"));
            }
            scene.set_scene_path(0, rel);
            // The old scene unloads: OnDisable / OnDestroy.
            if let Some(rt) = s.runtime.as_mut() {
                rt.shutdown(&mut s.scene);
            }
            flush_logs(s);
            let session = s.runtime.as_mut().map(|r| r.take_network());
            s.runtime = None;
            let mut audio = Audio::with_device(s.project.root.clone());
            audio.set_muted(s.game_view.mute);
            let mut runtime = Runtime::start_with_audio(
                &mut scene,
                s.project.root.clone(),
                &s.project_settings,
                audio,
            );
            if let Some(n) = session {
                runtime.adopt_network(&mut scene, n);
            }
            s.runtime = Some(runtime);
            s.scene = scene;
            s.selection.clear();
            s.inspector_targets.clear();
            // Play mode's undo history holds copies of the scene that was left (the Edit-mode
            // history is kept in the session and comes back on Stop).
            s.undo.clear();
            flush_logs(s);
        }
        Err(e) => s.console.log(LogLevel::Error, e),
    }
}

/// Script output and runtime problems go to the Console.
fn flush_logs(s: &mut EditorState) {
    let Some(runtime) = s.runtime.as_mut() else {
        return;
    };
    for (kind, text) in runtime.take_logs() {
        let level = match kind {
            LogKind::Info => LogLevel::Info,
            LogKind::Warning => LogLevel::Warning,
            LogKind::Error => LogLevel::Error,
        };
        s.console.log(level, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::ProjectBrowser;

    fn state() -> EditorState {
        EditorState::new(ProjectBrowser::open(
            std::env::temp_dir().join("misty_play_test"),
        ))
    }

    #[test]
    fn changes_during_play_are_reverted_on_stop() {
        let mut s = state();
        let cam = s.scene.roots()[0];
        s.record("Before Play");
        start(&mut s);
        assert!(s.play.in_play_mode());
        s.scene.game_object_mut(cam).name = "Changed".into();
        let extra = s.scene.spawn("Spawned in play", None);
        s.selection.set(extra);
        s.record("During Play");
        stop(&mut s);
        assert_eq!(s.scene.name(cam), "Main Camera");
        assert_eq!(s.scene.len(), 2);
        assert!(
            s.selection.is_empty(),
            "selection of play-only objects is dropped"
        );
        assert_eq!(
            s.undo.undo_label(),
            Some("Before Play"),
            "undo history is the edit-mode one"
        );
    }

    /// Stop puts back what the Inspector showed (it may be locked) and the open Hierarchy
    /// rows, not the play-only objects they moved to.
    #[test]
    fn stop_restores_the_inspector_targets_and_open_rows() {
        let mut s = state();
        let cam = s.scene.roots()[0];
        s.inspector_locked = true;
        s.inspector_targets = vec![cam];
        s.hierarchy.expanded.insert(cam);
        start(&mut s);
        let extra = s.scene.spawn("Spawned in play", None);
        s.inspector_targets = vec![extra];
        s.hierarchy.expanded.clear();
        s.hierarchy.expanded.insert(extra);
        stop(&mut s);
        assert_eq!(s.inspector_targets, vec![cam]);
        assert!(s.hierarchy.expanded.contains(&cam));
        assert!(!s.hierarchy.expanded.contains(&extra));
    }

    #[test]
    fn pause_freezes_time_and_step_advances_one_frame() {
        let mut s = state();
        start(&mut s);
        tick(&mut s, 0.1);
        assert_eq!(s.time.frame, 1);
        s.play = PlayState::Paused;
        tick(&mut s, 0.1);
        assert_eq!(s.time.frame, 1, "paused");
        s.step_requested = true;
        tick(&mut s, 0.1);
        assert_eq!(s.time.frame, 2);
        assert!((s.time.delta - 1.0 / 60.0).abs() < 1e-6);
    }

    #[test]
    fn scripts_load_build_scenes_until_stop_and_quit_is_ignored() {
        use misty_engine::build::BuildScene;
        use misty_engine::scene::{ScriptRef, Scripts};
        let root = std::env::temp_dir().join(format!("misty_play_load_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Assets/Scripts")).unwrap();
        std::fs::write(
            root.join("Assets/Scripts/Next.lua"),
            "local N = {}
function N:Update() SceneManager.LoadScene(1) Application.Quit() Application.Quit() end
return N
",
        )
        .unwrap();
        let mut level = Scene::new("Level2");
        level.spawn("Only In Level2", None);
        level
            .save(&root.join("Assets/Scenes/Level2.scene"))
            .unwrap();

        let mut s = EditorState::new(ProjectBrowser::open(root));
        s.scene.set_scene_path(0, "Assets/Scenes/Menu.scene");
        let e = s.scene.spawn("Loader", None);
        s.scene.add(
            e,
            Scripts {
                list: vec![ScriptRef {
                    path: "Assets/Scripts/Next.lua".into(),
                    enabled: true,
                    fields: Default::default(),
                }],
            },
        );
        s.build_settings.scenes = vec![
            BuildScene::new("Assets/Scenes/Menu.scene"),
            BuildScene::new("Assets/Scenes/Level2.scene"),
        ];
        start(&mut s);
        tick(&mut s, 1.0 / 60.0);
        assert_eq!(s.scene.name, "Level2");
        assert!(s.scene.find_by_name("Only In Level2").is_some());
        assert_eq!(
            s.scene.active_path().as_deref(),
            Some("Assets/Scenes/Level2.scene")
        );
        assert!(
            s.console
                .entries()
                .iter()
                .any(|l| l.message == "Application.Quit() ignored in the editor")
        );
        stop(&mut s);
        assert!(
            s.scene.find_by_name("Loader").is_some(),
            "edit scene restored"
        );
        assert!(s.actions.is_empty());
        // Play Full Screen: Quit stops the game (once, although the script asks twice).
        s.game_view.play_mode_target = crate::panels::game::PLAY_FULL_SCREEN;
        start(&mut s);
        tick(&mut s, 1.0 / 60.0);
        assert!(matches!(
            s.actions[..],
            [crate::actions::Action::TogglePlay]
        ));
        s.actions.clear();
        stop(&mut s);
        assert_eq!(
            s.scene.active_path().as_deref(),
            Some("Assets/Scenes/Menu.scene")
        );

        // Scenes outside the build list fail with a Console error.
        s.build_settings.scenes.truncate(1);
        start(&mut s);
        tick(&mut s, 1.0 / 60.0);
        assert!(s.scene.find_by_name("Loader").is_some());
        assert!(s.console.count(LogLevel::Error) > 0);
    }

    /// Undo after a script loaded another scene during Play put back the previous scene's
    /// objects (the history's copies were taken before the load) under the new scene's game.
    #[test]
    fn undo_after_a_scene_load_in_play_does_not_bring_back_the_old_scene() {
        let root =
            std::env::temp_dir().join(format!("misty_play_undo_load_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Assets/Scenes")).unwrap();
        let mut level = Scene::new("Level2");
        level.spawn("Only In Level2", None);
        level
            .save(&root.join("Assets/Scenes/Level2.scene"))
            .unwrap();
        let mut s = EditorState::new(ProjectBrowser::open(root.clone()));
        let menu = s.scene.spawn("Menu Object", None);
        start(&mut s);
        // An Inspector edit while playing (one undo step), then the game loads Level2.
        s.record("Rename Menu Object");
        s.scene.game_object_mut(menu).name = "Renamed".into();
        load_scene_path(&mut s, "Assets/Scenes/Level2.scene");
        assert!(s.scene.find_by_name("Only In Level2").is_some());
        crate::commands::apply(&mut s, crate::actions::Action::Undo);
        tick(&mut s, 1.0 / 60.0);
        assert!(
            s.scene.find_by_name("Only In Level2").is_some(),
            "the loaded scene stays"
        );
        assert!(s.scene.find_by_name("Menu Object").is_none());
        assert!(s.scene.find_by_name("Renamed").is_none());
        stop(&mut s);
        assert!(
            s.scene.find_by_name("Menu Object").is_some(),
            "edit scene back"
        );
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn pause_before_play_starts_paused() {
        let mut s = state();
        s.pause_on_play = true;
        start(&mut s);
        assert_eq!(s.play, PlayState::Paused);
    }

    #[test]
    fn rigidbody_falls_in_play_and_returns_on_stop() {
        use crate::actions::{Action, Create};
        use misty_engine::scene::PrimitiveMesh;
        let mut s = state();
        for what in [
            Create::Primitive(PrimitiveMesh::Plane),
            Create::Primitive(PrimitiveMesh::Cube),
        ] {
            crate::commands::apply(&mut s, Action::Create { what, parent: None });
        }
        let cube = s.scene.find_by_name("Cube").unwrap();
        assert_eq!(
            s.scene.component_names(cube),
            ["Transform", "Mesh Filter", "Mesh Renderer", "Box Collider"]
        );
        let mut t = s.scene.transform(cube);
        t.position.y = 4.0;
        s.scene.set_transform(cube, t);
        s.scene.add_by_name(cube, "Rigidbody");

        start(&mut s);
        for _ in 0..240 {
            tick(&mut s, 1.0 / 60.0);
        }
        let y = s.scene.world_position(cube).y;
        assert!((y - 0.5).abs() < 0.05, "landed on the plane: {y}");
        stop(&mut s);
        assert_eq!(s.scene.world_position(cube).y, 4.0);
    }

    #[test]
    fn audio_source_menu_item_and_play_without_clip() {
        use crate::actions::{Action, Create};
        let mut s = state();
        let what = Create::AudioSource;
        crate::commands::apply(&mut s, Action::Create { what, parent: None });
        let e = s.scene.find_by_name("Audio Source").unwrap();
        assert_eq!(s.scene.component_names(e), ["Transform", "Audio Source"]);
        s.game_view.mute = true;
        start(&mut s);
        tick(&mut s, 1.0 / 60.0);
        let stats = s.runtime.as_ref().unwrap().stats();
        assert_eq!(
            stats.voices, 0,
            "no clip, nothing plays (and no device is opened)"
        );
        stop(&mut s);
    }
}
