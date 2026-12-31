//! The game without a window: project settings, the build scene list, the loaded scene and the
//! runtime that plays it. `main` feeds it input and draws what its camera sees.

use std::path::{Path, PathBuf};

use misty_engine::assets::AssetCache;
use misty_engine::build::{BuildSettings, SceneRef};
use misty_engine::network::{AutoStart, NetStats};
use misty_engine::render_scene::GameView;
use misty_engine::runtime::{Runtime, Time};
use misty_engine::scene::Scene;
use misty_engine::scripting::{Input, LogKind, Request};
use misty_engine::settings::ProjectSettings;

/// How the player was asked to start (command line; the editor's Multiplayer Play Mode).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LaunchOptions {
    /// Play this project scene (path relative to the project) instead of build scene 0.
    pub scene: Option<String>,
    /// Read that scene from this file instead (the editor's unsaved copy).
    pub scene_file: Option<PathBuf>,
    /// Start networking once the first scene runs.
    pub network: Option<AutoStart>,
    /// UDP port of the Network Manager (a dedicated server's `--port`).
    pub port: Option<u16>,
    /// No audio output (a dedicated server; nothing draws either).
    pub headless: bool,
}

pub struct Game {
    root: PathBuf,
    pub settings: ProjectSettings,
    pub build: BuildSettings,
    pub assets: AssetCache,
    pub scene: Scene,
    /// Build index of the loaded scene.
    pub scene_index: usize,
    runtime: Option<Runtime>,
    /// Keeps running across scene loads.
    pub time: Time,
    /// `Application.Quit()` was called.
    pub quit: bool,
    logs: Vec<(LogKind, String)>,
    /// The game camera's draws, kept between frames (static batching on).
    draws: std::cell::RefCell<misty_engine::draw_cache::DrawCache>,
    /// No audio device (dedicated servers).
    headless: bool,
}

impl Game {
    /// Open the project at `root` and start build scene 0.
    #[cfg(test)]
    pub fn open(root: &Path) -> Result<Self, String> {
        Self::open_with(root, &LaunchOptions::default())
    }

    /// Open the project at `root` and start what `options` ask for (build scene 0 by default).
    pub fn open_with(root: &Path, options: &LaunchOptions) -> Result<Self, String> {
        let mut game = Self::open_settings(root, options)?;
        game.read_first_scene(options)?;
        game.start_first_scene(options);
        Ok(game)
    }

    /// Open the project at `root` without its first scene: its settings say how the window
    /// opens, before anything slow. Then [`Game::read_first_scene`] and
    /// [`Game::start_first_scene`].
    pub fn open_settings(root: &Path, options: &LaunchOptions) -> Result<Self, String> {
        let mut logs = Vec::new();
        // Textures and models are resolved against the project folder.
        misty_engine::assets::set_project_root(root);
        // References saved with GUIDs follow renamed or moved assets (packed map or meta files).
        misty_engine::asset_db::open_built(root);
        let settings = ProjectSettings::load(root).unwrap_or_else(|e| {
            logs.push((LogKind::Warning, format!("ProjectSettings.json: {e}")));
            ProjectSettings::default()
        });
        // Sorting Layers are read by the renderer.
        settings.apply_globals();
        let build = BuildSettings::load(root).map_err(|e| format!("BuildSettings.json: {e}"))?;
        if options.scene.is_none() && build.enabled().next().is_none() {
            return Err("Build Settings has no scenes: add one in File ▸ Build Settings…".into());
        }
        let game = Self {
            root: root.to_path_buf(),
            time: Time::new(&settings.time),
            assets: AssetCache::open(root),
            settings,
            build,
            scene: Scene::default(),
            scene_index: 0,
            runtime: None,
            quit: false,
            logs,
            draws: Default::default(),
            headless: options.headless,
        };
        game.draws.borrow_mut().set_static_batching(true);
        Ok(game)
    }

    /// Read the first scene without starting it: no script has run and no sound plays, but
    /// [`Game::view`] shows what it will need.
    pub fn read_first_scene(&mut self, options: &LaunchOptions) -> Result<(), String> {
        let rel = match &options.scene {
            Some(rel) => rel.clone(),
            None => self.build.resolve(&SceneRef::Index(0))?.0,
        };
        self.scene = self.read_scene(&rel, options.scene_file.as_deref())?;
        self.set_scene_index(&rel);
        Ok(())
    }

    /// The model files the scene's objects draw.
    pub fn scene_models(&self) -> Vec<String> {
        use misty_engine::scene::{MeshFilter, MeshRef, SkinnedMeshRenderer};
        let mut out = std::collections::BTreeSet::new();
        let mut add = |mesh: &Option<MeshRef>| {
            if let Some((path, _)) = mesh.as_ref().and_then(MeshRef::split_asset) {
                out.insert(path.to_owned());
            }
        };
        let world = &self.scene.world;
        world
            .query::<&MeshFilter>()
            .iter()
            .for_each(|m| add(&m.mesh));
        (world.query::<&SkinnedMeshRenderer>().iter()).for_each(|m| add(&m.mesh));
        out.into_iter().collect()
    }

    /// Start the scene [`Game::read_first_scene`] read (`Awake`), and networking.
    pub fn start_first_scene(&mut self, options: &LaunchOptions) {
        let scene = std::mem::take(&mut self.scene);
        self.start_scene(scene, None);
        if let Some(port) = options.port {
            for m in self
                .scene
                .world
                .query_mut::<&mut misty_engine::network::NetworkManager>()
            {
                m.port = port;
            }
        }
        if let Some(start) = &options.network {
            self.start_network(start);
        }
    }

    pub fn product_name(&self) -> String {
        self.player_settings().product_name_or(&self.root)
    }

    /// Project Settings ▸ Player (older projects: the old Build Settings window values).
    pub fn player_settings(&self) -> misty_engine::player_settings::PlayerSettings {
        self.settings.player_or(&self.build)
    }

    /// Install the quality levels on the player's saved choice (else the default level).
    /// `MISTY_UPSCALING=Off|Quality|Balanced|Performance` overrides every level's Upscaling
    /// (automated checks, like `MISTY_SCREENSHOT`).
    pub fn apply_saved_quality(&self) {
        let mut q = self.settings.quality.clone();
        if let Some(u) = std::env::var("MISTY_UPSCALING").ok().and_then(|u| {
            misty_engine::quality::Upscaling::ALL
                .into_iter()
                .find(|m| format!("{m:?}").eq_ignore_ascii_case(u.trim()))
        }) {
            for l in &mut q.levels {
                l.upscaling = u;
            }
        }
        let q = &q;
        let saved = misty_engine::prefs::get_int(
            misty_engine::prefs::keys::QUALITY,
            q.default_level as i64,
        );
        let index = usize::try_from(saved)
            .ok()
            .filter(|i| *i < q.levels.len())
            .unwrap_or(q.default_level);
        misty_engine::quality::install(q, index);
    }

    /// Replace the current scene with a build scene and start its scripts (`Awake`).
    pub fn load_scene(&mut self, which: &SceneRef) -> Result<(), String> {
        let (rel, index) = self.build.resolve(which)?;
        self.load_path(&rel, None)?;
        self.scene_index = index;
        Ok(())
    }

    /// Replace the current scene with the project scene `rel` (read from `file` when given),
    /// in the build list or not (a multiplayer server's scene, `--scene`). A network
    /// connection carries over to the new scene.
    pub fn load_path(&mut self, rel: &str, file: Option<&Path>) -> Result<(), String> {
        let path = file.map_or_else(|| self.root.join(rel), Path::to_path_buf);
        // Objects marked DontDestroyOnLoad: keep the runtime and swap scenes inside it.
        if let Some(rt) = self.runtime.as_mut()
            && rt.has_persistent_objects(&self.scene)
        {
            let text =
                misty_engine::vfs::read_to_string(&path).map_err(|e| format!("{rel}: {e}"))?;
            let result = rt.load_scene_single(&mut self.scene, rel, &text);
            if let Some(i) = self.build.enabled().position(|b| b.path == rel) {
                self.scene_index = i;
            }
            self.collect_logs();
            return result;
        }
        let scene = self.read_scene(rel, file)?;
        // The old scene unloads: its scripts get OnDisable / OnDestroy.
        if let Some(rt) = self.runtime.as_mut() {
            rt.shutdown(&mut self.scene);
            self.logs.extend(rt.take_logs());
        }
        let session = self.runtime.as_mut().map(|r| r.take_network());
        // Old scripts and bodies go before the new scene's Awake runs.
        self.runtime = None;
        self.set_scene_index(rel);
        self.start_scene(scene, session);
        Ok(())
    }

    /// The project scene `rel` (read from `file` when given), not started.
    fn read_scene(&mut self, rel: &str, file: Option<&Path>) -> Result<Scene, String> {
        let path = file.map_or_else(|| self.root.join(rel), Path::to_path_buf);
        let (mut scene, report) = Scene::load(&path)?;
        scene.set_scene_path(0, rel);
        for w in report.warnings {
            self.logs.push((LogKind::Warning, format!("{rel}: {w}")));
        }
        Ok(scene)
    }

    fn set_scene_index(&mut self, rel: &str) {
        if let Some(i) = self.build.enabled().position(|b| b.path == rel) {
            self.scene_index = i;
        }
    }

    /// Make `scene` the running one: physics, scripts (`Awake`), sound.
    fn start_scene(
        &mut self,
        mut scene: Scene,
        session: Option<misty_engine::network::NetSession>,
    ) {
        let mut runtime = if self.headless {
            let audio = misty_engine::audio::Audio::new(self.root.clone(), None);
            Runtime::start_with_audio(&mut scene, self.root.clone(), &self.settings, audio)
        } else {
            Runtime::start(&mut scene, self.root.clone(), &self.settings)
        };
        if let Some(s) = session {
            runtime.adopt_network(&mut scene, s);
        }
        self.scene = scene;
        self.runtime = Some(runtime);
        self.collect_logs();
    }

    /// Start networking (host, server or client) in the running scene.
    pub fn start_network(&mut self, start: &AutoStart) {
        if let Some(rt) = self.runtime.as_mut()
            && let Err(e) = rt.network_start(&mut self.scene, start)
        {
            self.logs.push((LogKind::Error, format!("Network: {e}")));
        }
        self.collect_logs();
    }

    /// The UDP port the network session listens on (or connects from).
    pub fn network_port(&self) -> Option<u16> {
        self.runtime
            .as_ref()
            .and_then(|r| r.with_network(|s| s.local_port()))
    }

    /// Network traffic while a session runs (the window title shows it).
    pub fn network_stats(&self) -> Option<NetStats> {
        self.runtime.as_ref().and_then(|r| r.network_stats())
    }

    /// One game frame of `real_dt` seconds; then scene loads / quit asked for by scripts.
    pub fn frame(&mut self, real_dt: f32, input: Input) {
        self.time.advance(real_dt);
        let Some(runtime) = self.runtime.as_mut() else {
            return;
        };
        runtime.update(&mut self.scene, &self.time, input);
        let requests = runtime.take_requests();
        self.collect_logs();
        // Like the familiar API, the last single LoadScene of a frame wins; additive loads
        // and unloads happen in order.
        let mut load = None;
        let mut net_load = None;
        for r in requests {
            match r {
                Request::LoadScene(s) => load = Some(s),
                Request::NetworkLoadScene(path) => net_load = Some(path),
                Request::Quit => self.quit = true,
                other => {
                    let Some(runtime) = self.runtime.as_mut() else {
                        continue;
                    };
                    let result = runtime.apply_scene_request(
                        &mut self.scene,
                        &self.build,
                        &self.root,
                        &other,
                    );
                    if let Err(e) = result {
                        self.logs.push((LogKind::Error, e));
                    }
                }
            }
        }
        self.collect_logs();
        if let Some(scene) = load
            && let Err(e) = self.load_scene(&scene)
        {
            self.logs.push((LogKind::Error, e));
        }
        // The server's scene (multiplayer scene sync).
        if let Some(path) = net_load
            && let Err(e) = self.load_path(&path, None)
        {
            self.logs.push((LogKind::Error, format!("Network: {e}")));
        }
    }

    /// `Cursor.lockState` / `Cursor.visible` as the scripts set them (default when no scene runs).
    pub fn cursor(&self) -> misty_engine::scripting::CursorState {
        self.runtime
            .as_ref()
            .map(|r| r.cursor())
            .unwrap_or_default()
    }

    /// Give the cursor back (the window lost focus).
    pub fn release_cursor(&self) {
        if let Some(r) = self.runtime.as_ref() {
            r.release_cursor();
        }
    }

    /// Button hover/press state for drawing the UI.
    pub fn ui_interaction(&self) -> Option<&misty_engine::ui::UiInteraction> {
        self.runtime.as_ref().map(|r| r.ui_interaction())
    }

    /// What the game camera sees (`None` = no camera rendering).
    pub fn view(&self) -> Option<GameView> {
        GameView::cached(&self.scene, &self.assets, &mut self.draws.borrow_mut())
    }

    fn collect_logs(&mut self) {
        if let Some(r) = self.runtime.as_mut() {
            self.logs.extend(r.take_logs());
        }
    }

    /// Gamepad motor speeds scripts asked for since the last call.
    pub fn take_rumble(&self) -> Option<Vec<(usize, f32, f32)>> {
        self.runtime.as_ref().and_then(Runtime::take_rumble)
    }

    pub fn take_logs(&mut self) -> Vec<(LogKind, String)> {
        std::mem::take(&mut self.logs)
    }

    /// The game ends (`Application.Quit()`, the window closed, the server stopped): scripts
    /// get OnDisable and OnDestroy while the scene still exists, like a scene unloading, before
    /// PlayerPrefs are saved (a game saving its state in OnDisable keeps it). No more frames.
    pub fn shutdown(&mut self) {
        if let Some(mut rt) = self.runtime.take() {
            rt.shutdown(&mut self.scene);
            self.logs.extend(rt.take_logs());
        }
    }
}

#[cfg(test)]
mod tests {
    use misty_engine::glam::Vec3;
    use misty_engine::scene::{
        Camera, MeshFilter, MeshRenderer, PrimitiveMesh, ScriptRef, Scripts,
    };

    use super::*;
    use misty_engine::build::BuildScene;

    /// A project with two scenes: "Menu" has a falling cube and a script that loads "Level2".
    fn project(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("misty_player_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Assets/Scripts")).unwrap();
        std::fs::write(
            root.join("Assets/Scripts/Loader.lua"),
            r#"
local Loader = { frames = 30 }
function Loader:Update()
    self.transform:Rotate(0, 90 * Time.deltaTime, 0)
    if Time.frameCount == self.frames then SceneManager.LoadScene("Level2") end
end
return Loader
"#,
        )
        .unwrap();
        std::fs::write(
            root.join("Assets/Scripts/Quitter.lua"),
            "local Q = {}\nfunction Q:Update() Application.Quit() end\nreturn Q\n",
        )
        .unwrap();

        let mut menu = Scene::new("Menu");
        let cam = menu.spawn("Main Camera", None);
        menu.add(cam, Camera::default());
        let cube = menu.spawn("Cube", None);
        menu.add(
            cube,
            MeshFilter {
                mesh: Some(PrimitiveMesh::Cube.into()),
            },
        );
        menu.add(cube, MeshRenderer::default());
        menu.add_by_name(cube, "Box Collider");
        menu.add_by_name(cube, "Rigidbody");
        menu.set_world_position(cube, Vec3::new(0.0, 10.0, 0.0));
        let loader = menu.spawn("Loader", None);
        menu.add(loader, scripts("Loader.lua"));
        menu.save(&root.join("Assets/Scenes/Menu.scene")).unwrap();

        let mut level = Scene::new("Level2");
        let q = level.spawn("Quitter", None);
        level.add(q, scripts("Quitter.lua"));
        level
            .save(&root.join("Assets/Scenes/Level2.scene"))
            .unwrap();

        BuildSettings {
            scenes: vec![
                BuildScene::new("Assets/Scenes/Menu.scene"),
                BuildScene::new("Assets/Scenes/Level2.scene"),
            ],
            product_name: "Test Game".into(),
            ..Default::default()
        }
        .save(&root)
        .unwrap();
        root
    }

    /// `Game::open` installs the project's GUID map (a global), so tests opening games take turns.
    fn one_game_at_a_time() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn scripts(file: &str) -> Scripts {
        Scripts {
            list: vec![ScriptRef {
                path: format!("Assets/Scripts/{file}"),
                enabled: true,
                fields: Default::default(),
            }],
        }
    }

    #[test]
    fn a_scene_outside_the_build_list_hosts_and_the_session_survives_scene_loads() {
        let _turn = one_game_at_a_time();
        let root = project("net");
        let mut net = Scene::new("Net");
        let m = net.spawn("Network Manager", None);
        net.add(
            m,
            misty_engine::network::NetworkManager {
                port: 0,
                lan_discovery: false,
                listen_address: "127.0.0.1".into(),
                ..Default::default()
            },
        );
        net.save(&root.join("Assets/Scenes/Net.scene")).unwrap();
        // The editor's unsaved copy is read from another file but keeps the scene's path.
        let copy = root.join("Library/Copy.scene");
        std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
        net.save(&copy).unwrap();
        let options = LaunchOptions {
            scene: Some("Assets/Scenes/Net.scene".into()),
            scene_file: Some(copy),
            network: Some(AutoStart::Host),
            ..Default::default()
        };
        let mut game = Game::open_with(&root, &options).unwrap();
        assert_eq!(game.scene.name, "Net");
        assert_eq!(
            game.scene.active_path().as_deref(),
            Some("Assets/Scenes/Net.scene")
        );
        game.frame(1.0 / 60.0, Input::default());
        assert_eq!(
            game.network_stats().map(|s| s.mode),
            Some(misty_engine::network::NetMode::Host)
        );
        game.load_path("Assets/Scenes/Level2.scene", None).unwrap();
        assert_eq!(game.scene_index, 1);
        assert!(
            game.network_stats().is_some(),
            "still hosting after the load"
        );
        let errors: Vec<_> = game
            .take_logs()
            .into_iter()
            .filter(|(k, _)| *k == LogKind::Error)
            .collect();
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn frames_run_physics_and_scripts_then_load_the_next_scene() {
        let _turn = one_game_at_a_time();
        let root = project("frames");
        let mut game = Game::open(&root).unwrap();
        assert_eq!(game.product_name(), "Test Game");
        assert_eq!(game.scene.name, "Menu");
        assert_eq!(game.scene_index, 0);
        let view = game.view().expect("the scene has a camera");
        assert_eq!(view.meshes.len(), 1);

        for _ in 0..20 {
            game.frame(1.0 / 60.0, Input::default());
        }
        let cube = game.scene.find_by_name("Cube").unwrap();
        let y = game.scene.world_position(cube).y;
        assert!(y < 9.5, "the rigidbody fell: {y}");
        let loader = game.scene.find_by_name("Loader").unwrap();
        let (_, rot, _) = game
            .scene
            .world_matrix(loader)
            .to_scale_rotation_translation();
        assert!(rot.angle_between(Default::default()) > 0.1, "Update ran");
        assert!(!game.quit);

        for _ in 0..10 {
            game.frame(1.0 / 60.0, Input::default());
        }
        assert_eq!(game.scene.name, "Level2", "LoadScene(\"Level2\") ran");
        assert_eq!(game.scene_index, 1);
        assert_eq!(game.time.frame, 30, "time keeps running across loads");
        assert!(game.view().is_none(), "Level2 has no camera");

        game.frame(1.0 / 60.0, Input::default());
        assert!(game.quit, "Application.Quit() in Level2");
        let errors: Vec<_> = game
            .take_logs()
            .into_iter()
            .filter(|(k, _)| *k == LogKind::Error)
            .collect();
        assert!(errors.is_empty(), "{errors:?}");
    }

    /// Quitting (or closing the window) unloads the scene like a scene load does: the
    /// scripts get OnDisable and OnDestroy before PlayerPrefs are saved. They used to get
    /// nothing, in the player and in the dedicated server.
    #[test]
    fn quitting_calls_ondisable_and_ondestroy() {
        let _turn = one_game_at_a_time();
        let root = project("quit_goodbye");
        std::fs::write(
            root.join("Assets/Scripts/Quitter.lua"),
            r#"
local Q = {}
function Q:Update() Application.Quit() end
function Q:OnDisable() Debug.Log("Quitter:OnDisable") end
function Q:OnDestroy() Debug.Log("Quitter:OnDestroy") end
return Q
"#,
        )
        .unwrap();
        let mut game = Game::open(&root).unwrap();
        game.load_scene(&SceneRef::Name("Level2".into())).unwrap();
        game.frame(1.0 / 60.0, Input::default());
        assert!(game.quit);
        game.shutdown();
        let logs = game.take_logs();
        let bye: Vec<&str> = logs
            .iter()
            .map(|(_, t)| t.as_str())
            .filter(|t| t.starts_with("Quitter:"))
            .collect();
        assert_eq!(bye, ["Quitter:OnDisable", "Quitter:OnDestroy"], "{logs:?}");
        // Nothing runs after it.
        game.frame(1.0 / 60.0, Input::default());
        game.shutdown();
        assert!(
            game.take_logs()
                .iter()
                .all(|(_, t)| !t.starts_with("Quitter:"))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// `LoadScene(name, LoadSceneMode.Additive)` adds a build scene next to the first; its
    /// scripts start and its bodies fall; `UnloadSceneAsync` takes it away again.
    #[test]
    fn additive_scenes_load_play_and_unload() {
        let root = project("additive");
        std::fs::write(
            root.join("Assets/Scripts/Adder.lua"),
            r#"
local A = {}
function A:Update()
    if Time.frameCount == 1 then SceneManager.LoadScene("Extra", LoadSceneMode.Additive) end
    if Time.frameCount == 3 then SceneManager.SetActiveScene("Extra") end
    if Time.frameCount == 4 then Debug.Log("active " .. SceneManager.GetActiveScene().name) end
    if Time.frameCount == 20 then SceneManager.UnloadSceneAsync("Extra") end
end
return A
"#,
        )
        .unwrap();
        std::fs::write(
            root.join("Assets/Scripts/Hello.lua"),
            "local H = {}
function H:Awake() Debug.Log('extra awake') end
return H
",
        )
        .unwrap();
        let mut main = Scene::new("Main");
        let adder = main.spawn("Adder", None);
        main.add(adder, scripts("Adder.lua"));
        main.save(&root.join("Assets/Scenes/Main.scene")).unwrap();
        let mut extra = Scene::new("Extra");
        let crate_e = extra.spawn("Crate", None);
        extra.add_by_name(crate_e, "Box Collider");
        extra.add_by_name(crate_e, "Rigidbody");
        extra.set_world_position(crate_e, Vec3::new(0.0, 10.0, 0.0));
        extra.add(crate_e, scripts("Hello.lua"));
        extra.render_settings.fog.enabled = true;
        extra.save(&root.join("Assets/Scenes/Extra.scene")).unwrap();
        BuildSettings {
            scenes: vec![
                BuildScene::new("Assets/Scenes/Main.scene"),
                BuildScene::new("Assets/Scenes/Extra.scene"),
            ],
            ..Default::default()
        }
        .save(&root)
        .unwrap();

        let mut game = Game::open(&root).unwrap();
        for _ in 0..10 {
            game.frame(1.0 / 60.0, Input::default());
        }
        assert_eq!(game.scene.loaded_scenes().len(), 2);
        assert!(game.scene.find_by_name("Adder").is_some(), "Main stays");
        let crate_e = game.scene.find_by_name("Crate").unwrap();
        assert!(game.scene.world_position(crate_e).y < 9.9, "its body falls");
        assert_eq!(game.scene.name, "Extra");
        assert!(
            game.scene.render_settings.fog.enabled,
            "lighting of the active scene"
        );
        for _ in 0..12 {
            game.frame(1.0 / 60.0, Input::default());
        }
        assert!(game.scene.find_by_name("Crate").is_none(), "unloaded");
        assert_eq!(game.scene.loaded_scenes().len(), 1);
        assert_eq!(game.scene.name, "Main");
        assert!(!game.scene.render_settings.fog.enabled);
        let logs: Vec<String> = game.take_logs().into_iter().map(|(_, l)| l).collect();
        assert!(logs.iter().any(|l| l == "extra awake"), "{logs:?}");
        assert!(logs.iter().any(|l| l == "active Extra"), "{logs:?}");
    }

    /// A build plays from its pak: nothing but `data.pak` exists in the data folder.
    #[test]
    fn plays_from_a_mounted_pak() {
        let _turn = one_game_at_a_time();
        let project = project("pak");
        let data =
            std::env::temp_dir().join(format!("misty_player_pak_data_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        std::fs::create_dir_all(&data).unwrap();
        let pak_path = data.join(misty_engine::build::PAK_FILE);
        let file = std::fs::File::create(&pak_path).unwrap();
        let mut w = misty_engine::pak::PakWriter::new(file, true).unwrap();
        for path in misty_engine::vfs::files_under(&project) {
            let rel = path.strip_prefix(&project).unwrap();
            let rel = rel.to_string_lossy().replace('\\', "/");
            w.add(&rel, &std::fs::read(&path).unwrap()).unwrap();
        }
        w.finish().unwrap();
        let pak = misty_engine::pak::Pak::open(&pak_path).unwrap();
        misty_engine::vfs::mount(&data, pak, std::time::SystemTime::UNIX_EPOCH);
        let opened = Game::open(&data);
        misty_engine::vfs::unmount();
        let mut game = opened.unwrap();
        assert_eq!(game.product_name(), "Test Game");
        assert_eq!(game.scene.name, "Menu");
        for _ in 0..3 {
            game.frame(1.0 / 60.0, Input::default());
        }
        let errors: Vec<_> = game
            .take_logs()
            .into_iter()
            .filter(|(k, _)| *k == LogKind::Error)
            .collect();
        assert!(errors.is_empty(), "{errors:?}");
    }

    /// The first scene can be read without running it: the window shows its loading, and
    /// neither scripts nor physics start before the game is shown.
    #[test]
    fn the_first_scene_is_read_before_it_starts() {
        let _turn = one_game_at_a_time();
        let root = project("staged");
        let options = LaunchOptions::default();
        let mut game = Game::open_settings(&root, &options).unwrap();
        assert_eq!(game.product_name(), "Test Game");
        game.read_first_scene(&options).unwrap();
        assert_eq!(game.scene.name, "Menu");
        assert_eq!(game.view().unwrap().meshes.len(), 1, "it can be drawn");
        let cube = game.scene.find_by_name("Cube").unwrap();
        let at = |g: &Game| g.scene.world_position(cube).y;
        for _ in 0..5 {
            game.frame(1.0 / 60.0, Input::default());
        }
        assert_eq!(at(&game), 10.0, "not running yet");
        game.start_first_scene(&options);
        for _ in 0..10 {
            game.frame(1.0 / 60.0, Input::default());
        }
        assert!(at(&game) < 10.0, "falling");

        let missing = LaunchOptions {
            scene: Some("Assets/Scenes/Gone.scene".into()),
            ..Default::default()
        };
        let mut game = Game::open_settings(&root, &missing).unwrap();
        assert!(game.read_first_scene(&missing).is_err());
    }

    /// The build's texture index leads to the blocks without reading the source image: here
    /// the packed one is only a PNG header.
    #[test]
    fn packed_textures_are_found_without_their_source() {
        use misty_engine::sprites::{compress, import};
        let _turn = one_game_at_a_time();
        let root = project("texture_index");
        let rel = "Assets/IndexedWall.png";
        misty_engine::image::RgbaImage::from_fn(64, 32, |x, y| {
            misty_engine::image::Rgba([(x * 4) as u8, (y * 4) as u8, 90, 255])
        })
        .save(root.join(rel))
        .unwrap();
        let baked = compress::bake(
            &root,
            rel,
            import::current_platform(),
            &Default::default(),
            &[],
        )
        .unwrap();
        assert!(!baked.index.is_empty());
        let png = std::fs::read(root.join(rel)).unwrap();
        let load = |tag: &str, index: bool| {
            let data = root.join(tag);
            let out = std::io::Cursor::new(Vec::new());
            let mut w = misty_engine::pak::PakWriter::new(out, true).unwrap();
            w.add(rel, &png[..33]).unwrap();
            for key in &baked.entries {
                w.add(key, &std::fs::read(root.join(key)).unwrap()).unwrap();
            }
            if index {
                let text = serde_json::to_vec(&baked.index).unwrap();
                w.add(compress::INDEX_FILE, &text).unwrap();
            }
            let bytes = std::io::Cursor::new(w.finish().unwrap().into_inner());
            let pak = misty_engine::pak::Pak::from_reader(Box::new(bytes)).unwrap();
            misty_engine::vfs::mount(&data, pak, std::time::SystemTime::UNIX_EPOCH);
            misty_engine::assets::set_project_root(&data);
            misty_engine::sprites::invalidate(rel);
            let up = compress::texture_upload_cached(rel, compress::Use::Color, true);
            misty_engine::vfs::unmount();
            up
        };
        match load("with", true) {
            Ok(compress::Upload::Compressed(c)) => assert_eq!((c.width, c.height), (64, 32)),
            _ => panic!("the index didn't lead to the blocks"),
        }
        assert!(load("without", false).is_err(), "the source is broken");
    }

    #[test]
    fn unknown_scenes_are_errors_and_an_empty_build_list_fails_to_open() {
        let _turn = one_game_at_a_time();
        let root = project("unknown");
        let mut game = Game::open(&root).unwrap();
        assert!(game.load_scene(&SceneRef::Name("Nope".into())).is_err());
        assert!(game.load_scene(&SceneRef::Index(5)).is_err());
        assert_eq!(game.scene.name, "Menu", "a failed load keeps the scene");

        BuildSettings::default().save(&root).unwrap();
        assert!(Game::open(&root).is_err());
    }

    /// A material renamed and moved (with its meta file) after the scene was saved with GUIDs:
    /// the player follows the GUID.
    #[test]
    fn references_follow_guids_to_moved_assets() {
        use misty_engine::asset_db::{GuidDatabase, refs};
        use misty_engine::assets::Material;
        use misty_engine::render_scene::MaterialSource;

        let _turn = one_game_at_a_time();
        let root = project("guids");
        let red = Material {
            color: [1.0, 0.0, 0.0, 1.0],
            ..Default::default()
        };
        red.save(&root.join("Assets/Red.mat")).unwrap();
        let scene_path = root.join("Assets/Scenes/Menu.scene");
        let (menu, _) = Scene::load(&scene_path).unwrap();
        let cube = menu.find_by_name("Cube").unwrap();
        menu.world.get::<&mut MeshRenderer>(cube).unwrap().material = Some("Assets/Red.mat".into());
        let (db, _) = GuidDatabase::scan(&root);
        std::fs::write(&scene_path, refs::embed(&db, &menu.to_json())).unwrap();

        std::fs::create_dir_all(root.join("Assets/Materials")).unwrap();
        for ext in ["", ".meta"] {
            std::fs::rename(
                root.join(format!("Assets/Red.mat{ext}")),
                root.join(format!("Assets/Materials/Crimson.mat{ext}")),
            )
            .unwrap();
        }
        let game = Game::open(&root).unwrap();
        misty_engine::asset_db::close();
        let cube = game.scene.find_by_name("Cube").unwrap();
        let material = game
            .scene
            .world
            .get::<&MeshRenderer>(cube)
            .unwrap()
            .material
            .clone();
        assert_eq!(material.as_deref(), Some("Assets/Materials/Crimson.mat"));
        assert_eq!(game.assets.params(material.as_deref()).color, red.color);
    }
}
