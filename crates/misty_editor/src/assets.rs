//! Asset database: materials, scripts, audio clips, prefabs, textures and models found under the
//! project's `Assets` folder.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use std::time::SystemTime;

use misty_engine::assets::Material;
use misty_engine::models;
use misty_engine::render::MaterialParams;
use misty_engine::scene::ScriptValue;
use misty_engine::scene::prefab::Prefab;

/// Name shown for renderers without a material.
pub const DEFAULT_MATERIAL: &str = "Default-Material";

/// A script asset: its public fields (or the error that stopped them being read).
#[derive(Clone, Debug)]
pub struct ScriptMeta {
    pub fields: Result<Vec<(String, ScriptValue)>, String>,
    /// Inspector attributes (`Header`, `Range`, …) by field name.
    pub attributes:
        std::collections::HashMap<String, misty_engine::scripting::attributes::FieldAttributes>,
    modified: Option<SystemTime>,
}

thread_local! {
    /// Prefabs being read right now (nested prefabs read the prefabs they use).
    static PREFABS_LOADING: std::cell::RefCell<BTreeSet<String>> =
        const { std::cell::RefCell::new(BTreeSet::new()) };
}

/// A prefab read from disk (or why it couldn't be), with the file time it was read at.
type CachedPrefab = (Option<SystemTime>, Result<Rc<Prefab>, String>);

pub struct AssetDatabase {
    root: PathBuf,
    /// Project-relative path ("Assets/Materials/Red.mat") → material.
    pub materials: BTreeMap<String, Material>,
    /// Project-relative path ("Assets/Scripts/Rotator.lua") → fields.
    pub scripts: BTreeMap<String, ScriptMeta>,
    /// Project-relative paths of animation clips (.anim).
    pub anims: BTreeSet<String>,
    /// Project-relative paths of Animator Controllers (.controller).
    pub controllers: BTreeSet<String>,
    /// Animator Override Controllers (`.overrideController`).
    pub override_controllers: BTreeSet<String>,
    /// Avatar Masks (`.mask`).
    pub masks: BTreeSet<String>,
    /// Humanoid Avatars (`.avatar`).
    pub avatars: BTreeSet<String>,
    /// Project-relative paths of Timeline assets (.timeline).
    pub timelines: BTreeSet<String>,
    /// Project-relative paths of Effect Graphs (.effect).
    pub effects: BTreeSet<String>,
    /// Effect Sub-graphs (`.vfxoperator`).
    pub subgraphs: BTreeSet<String>,
    /// Project-relative paths of audio clips (.wav/.ogg/.mp3).
    pub clips: BTreeSet<String>,
    /// Video clips (.avi, .gif, and video files that can't be played, which explain why).
    pub videos: BTreeSet<String>,
    /// Font assets (.ttf / .otf).
    pub fonts: Vec<String>,
    /// Project-relative paths of Audio Mixers (.mixer).
    pub mixers: BTreeSet<String>,
    /// Project-relative paths of Input Actions assets (.inputactions).
    pub input_actions: BTreeSet<String>,
    /// Project-relative path → preset (`.preset`).
    pub presets: BTreeMap<String, misty_engine::preset::Preset>,
    /// Prefabs read so far, re-read when the file changes.
    prefabs: BTreeMap<String, CachedPrefab>,
    /// Prefabs that lost something while being read (an unknown component, a bad value…),
    /// with why: they are not written back (Prefab Mode, Apply, updates from nested prefabs),
    /// which would delete those parts from the file.
    incomplete_prefabs: BTreeMap<String, Vec<String>>,
    /// Project-relative texture paths (`.png`, `.jpg`).
    pub textures: Vec<String>,
    /// Project-relative shader assets (`.shader`).
    pub shaders: Vec<String>,
    /// Project-relative HDR images (`.hdr`, `.exr`) usable as HDRI skies.
    pub hdris: Vec<String>,
    /// Project-relative model path → its mesh names (or why it could not be imported).
    pub models: BTreeMap<String, Result<Vec<String>, String>>,
    /// Import messages for the Console (drained by the editor).
    pub messages: Vec<String>,
    /// Assets that appeared since the last frame (editor script asset processors run on them).
    pub imported: Vec<String>,
    last_poll: Option<std::time::Instant>,
    /// Last check of the GUID map against the Assets folder.
    last_guid_poll: Option<std::time::Instant>,
}

impl AssetDatabase {
    pub fn open(root: &Path) -> Self {
        // Engine-side loaders (renderer textures, models, physics) resolve "Assets/…" against it.
        misty_engine::assets::set_project_root(root);
        let mut db = Self {
            root: root.to_path_buf(),
            materials: BTreeMap::new(),
            scripts: BTreeMap::new(),
            clips: BTreeSet::new(),
            videos: BTreeSet::new(),
            fonts: Vec::new(),
            mixers: BTreeSet::new(),
            input_actions: BTreeSet::new(),
            anims: BTreeSet::new(),
            controllers: BTreeSet::new(),
            override_controllers: BTreeSet::new(),
            masks: BTreeSet::new(),
            avatars: BTreeSet::new(),
            timelines: BTreeSet::new(),
            effects: BTreeSet::new(),
            subgraphs: BTreeSet::new(),
            presets: BTreeMap::new(),
            prefabs: BTreeMap::new(),
            incomplete_prefabs: BTreeMap::new(),
            textures: Vec::new(),
            shaders: Vec::new(),
            hdris: Vec::new(),
            models: BTreeMap::new(),
            messages: Vec::new(),
            imported: Vec::new(),
            last_poll: None,
            last_guid_poll: None,
        };
        db.refresh();
        db
    }

    /// Re-scan the Assets folder for materials, scripts, audio clips, textures and models.
    /// New models get their materials extracted (once) as `.mat` files next to them.
    /// Messages about imported or broken models go to [`Self::messages`].
    pub fn refresh(&mut self) {
        misty_engine::profile_scope!("Assets.Refresh");
        // Models, textures and scripts are read from this project, whatever the global root
        // says meanwhile (other work moves it: tests opening their own projects).
        let _root = misty_engine::assets::scoped_root(&self.root);
        // The files are read back below: saves still on their way go first.
        misty_engine::asset_db::saver::flush();
        // Keep the GUID map in step: new assets get meta files, copies get new GUIDs. Only this
        // project's map: another project's open database is left alone.
        let rescan = misty_engine::profiler::Scope::begin_lazy(|| "Assets.Refresh.Rescan", None);
        if let Some(report) = misty_engine::asset_db::rescan(&self.root) {
            self.imported.extend(report.created.iter().cloned());
            self.note_guids(report);
        }
        drop(rescan);
        let walk = misty_engine::profiler::Scope::begin_lazy(|| "Assets.Refresh.Walk", None);
        self.materials.clear();
        self.presets.clear();
        self.clips.clear();
        self.videos.clear();
        self.fonts.clear();
        self.mixers.clear();
        self.input_actions.clear();
        self.anims.clear();
        self.controllers.clear();
        self.override_controllers.clear();
        self.masks.clear();
        self.avatars.clear();
        self.timelines.clear();
        self.effects.clear();
        self.subgraphs.clear();
        self.textures.clear();
        self.shaders.clear();
        self.hdris.clear();
        self.models.clear();
        let old_scripts = std::mem::take(&mut self.scripts);
        let mut model_files = Vec::new();
        // Scripts new or changed since the last refresh (all of them when the project opens).
        let mut to_inspect: Vec<(PathBuf, String)> = Vec::new();
        let mut stack = vec![self.root.join("Assets")];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if crate::project::entry_is_dir(&entry, &path) {
                    stack.push(path);
                } else if path.extension().is_some_and(|e| e == "mat")
                    && let Ok(m) = Material::load(&path)
                {
                    self.materials.insert(self.relative(&path), m);
                } else if path.extension().is_some_and(|e| e == "preset") {
                    match misty_engine::preset::Preset::load(&path) {
                        Ok(p) => {
                            self.presets.insert(self.relative(&path), p);
                        }
                        Err(e) => self
                            .messages
                            .push(format!("Could not read {}: {e}", self.relative(&path))),
                    }
                } else if path
                    .extension()
                    .is_some_and(|e| e == misty_engine::visual_script::EXTENSION)
                {
                    // Script Graphs attach like scripts; their fields are the Object variables.
                    let rel = self.relative(&path);
                    match old_scripts.get(&rel) {
                        Some(m) if m.modified == mtime(&path) => {
                            self.scripts.insert(rel, m.clone());
                        }
                        _ => to_inspect.push((path, rel)),
                    }
                } else if path
                    .extension()
                    .is_some_and(|e| e == "lua" || e.eq_ignore_ascii_case("cs"))
                {
                    let rel = self.relative(&path);
                    // Editor scripts are not components (see `editor_scripts`).
                    if misty_engine::asset_deps::is_editor_only(&rel) {
                        continue;
                    }
                    match old_scripts.get(&rel) {
                        Some(m) if m.modified == mtime(&path) => {
                            self.scripts.insert(rel, m.clone());
                        }
                        _ => to_inspect.push((path, rel)),
                    }
                } else if misty_engine::animation::is_clip(&path.to_string_lossy()) {
                    self.anims.insert(self.relative(&path));
                } else if misty_engine::animation::is_controller(&path.to_string_lossy()) {
                    self.controllers.insert(self.relative(&path));
                } else if misty_engine::animation::is_override_controller(&path.to_string_lossy()) {
                    self.override_controllers.insert(self.relative(&path));
                } else if misty_engine::animation::is_mask(&path.to_string_lossy()) {
                    self.masks.insert(self.relative(&path));
                } else if misty_engine::animation::is_avatar(&path.to_string_lossy()) {
                    self.avatars.insert(self.relative(&path));
                } else if misty_engine::timeline::is_timeline(&path.to_string_lossy()) {
                    self.timelines.insert(self.relative(&path));
                } else if misty_engine::vfx::is_effect_path(&path.to_string_lossy()) {
                    self.effects.insert(self.relative(&path));
                } else if misty_engine::vfx::subgraph::is_subgraph_path(&path.to_string_lossy()) {
                    self.subgraphs.insert(self.relative(&path));
                } else if misty_engine::audio::is_clip(&path.to_string_lossy()) {
                    self.clips.insert(self.relative(&path));
                } else if misty_engine::audio::is_mixer(&path.to_string_lossy()) {
                    self.mixers.insert(self.relative(&path));
                } else if misty_engine::input::actions::asset::is_actions_path(
                    &path.to_string_lossy(),
                ) {
                    self.input_actions.insert(self.relative(&path));
                } else if misty_engine::video::is_video_like(&path.to_string_lossy()) {
                    self.videos.insert(self.relative(&path));
                } else if misty_engine::ui::rich::fonts::is_font(&path.to_string_lossy()) {
                    self.fonts.push(self.relative(&path));
                } else {
                    let rel = self.relative(&path);
                    if misty_engine::assets::is_texture(&rel) {
                        self.textures.push(rel);
                    } else if misty_engine::shader_asset::is_shader_path(&rel) {
                        self.shaders.push(rel);
                    } else if misty_engine::hdri::is_hdri(&rel) {
                        self.hdris.push(rel);
                    } else if models::is_model(&rel) {
                        model_files.push(rel);
                    }
                }
            }
        }
        self.textures.sort();
        self.shaders.sort();
        self.hdris.sort();
        drop(walk);
        {
            misty_engine::profile_scope!("Assets.Refresh.Scripts");
            let is_cs = |rel: &str| misty_engine::scripting::csharp::is_csharp_path(rel);
            // A C# script saved, added or removed from inside the editor (the Code Editor
            // saves, then refreshes): compile now so its errors show without pressing Play.
            // Not when the project opens (`prestart` compiles then).
            let csharp_changed = !old_scripts.is_empty()
                && (to_inspect.iter().any(|(_, rel)| is_cs(rel))
                    || old_scripts.keys().any(|rel| {
                        is_cs(rel)
                            && !self.scripts.contains_key(rel)
                            && !to_inspect.iter().any(|(_, r)| r == rel)
                    }));
            // Fields typed with another script's class are object fields: the reader needs the
            // project's script classes (each named like its file).
            let classes: Vec<String> = self
                .scripts
                .keys()
                .map(String::as_str)
                .chain(to_inspect.iter().map(|(_, rel)| rel.as_str()))
                .filter(|rel| is_cs(rel))
                .filter_map(|rel| {
                    std::path::Path::new(rel)
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                })
                .collect();
            let fields = misty_engine::scripting::csharp_fields::set_script_classes(classes);
            // A script class came or went: fields typed with it change in every C# script.
            if fields.changed {
                let all: Vec<String> = self.scripts.keys().filter(|r| is_cs(r)).cloned().collect();
                for rel in all {
                    self.scripts.remove(&rel);
                    to_inspect.push((self.absolute(&rel), rel));
                }
            }
            for (rel, meta) in inspect_all(to_inspect) {
                self.scripts.insert(rel, meta);
            }
            if csharp_changed {
                misty_engine::scripting::csharp::check_in_background(&self.root);
            }
        }
        misty_engine::profile_scope!("Assets.Refresh.Models");
        let messages = &mut self.messages;
        for rel in model_files {
            let entry = models::model(&rel).map(|m| {
                match models::extract_materials_in(&self.root, &rel, &m) {
                    Ok(created) => {
                        for c in created {
                            if misty_engine::assets::is_texture(&c) {
                                self.textures.push(c.clone());
                            } else if let Ok(mat) = Material::load(&self.root.join(&c)) {
                                self.materials.insert(c.clone(), mat);
                            }
                            messages.push(format!("Imported {c} from {rel}"));
                        }
                    }
                    Err(e) => messages.push(format!("Could not extract materials of {rel}: {e}")),
                }
                match models::extract_animations_in(&self.root, &rel, &m) {
                    Ok(created) => {
                        for c in created {
                            messages.push(format!("Imported {c} from {rel}"));
                        }
                    }
                    Err(e) => messages.push(format!("Could not extract animations of {rel}: {e}")),
                }
                m.meshes.iter().map(|mesh| mesh.name.clone()).collect()
            });
            if let Err(e) = &entry {
                messages.push(format!("Could not import model: {e}"));
            }
            self.models.insert(rel, entry);
        }
        self.textures.sort();
    }

    /// Material asset for each material of a model (extracted next to it), by model material index.
    pub fn model_materials(&self, model_rel: &str, model: &models::Model) -> Vec<Option<String>> {
        (0..model.materials.len())
            .map(|i| {
                models::material_asset_path(model_rel, model, i)
                    .filter(|p| self.materials.contains_key(p))
            })
            .collect()
    }

    /// "Assets/…" path with forward slashes.
    pub fn relative(&self, path: &Path) -> String {
        path.strip_prefix(&self.root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/")
    }

    pub fn absolute(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    /// Re-read scripts whose files changed (at most twice a second). Returns new compile errors.
    pub fn poll_scripts(&mut self) -> Vec<String> {
        let now = std::time::Instant::now();
        if self
            .last_poll
            .is_some_and(|t| now.duration_since(t).as_secs_f32() < 0.5)
        {
            return Vec::new();
        }
        self.last_poll = Some(now);
        let mut errors = Vec::new();
        let mut csharp_changed = false;
        let paths: Vec<String> = self.scripts.keys().cloned().collect();
        for rel in paths {
            let abs = self.absolute(&rel);
            // The background file watch's stamp first; a difference is checked on disk.
            let changed = self.scripts.get(&rel).is_some_and(|m| {
                m.modified != misty_engine::file_watch::cached_modified(&abs)
                    && m.modified != mtime(&abs)
            });
            if changed {
                let meta = inspect(&abs, &rel);
                if let Err(e) = &meta.fields {
                    errors.push(e.clone());
                }
                self.scripts.insert(rel.clone(), meta);
                csharp_changed |= misty_engine::scripting::csharp::is_csharp_path(&rel);
            }
        }
        // A saved C# script compiles in the background; its errors show without pressing Play.
        if csharp_changed {
            misty_engine::scripting::csharp::check_in_background(&self.root);
        }
        errors
    }

    /// GUID file watcher (at most every 2 s): rescan when assets appeared or vanished outside
    /// the editor. Returns true when it did (the caller refreshes the Project window).
    pub fn poll_guids(&mut self) -> bool {
        let now = std::time::Instant::now();
        if self
            .last_guid_poll
            .is_some_and(|t| now.duration_since(t).as_secs_f32() < 2.0)
        {
            return false;
        }
        self.last_guid_poll = Some(now);
        match misty_engine::asset_db::poll(&self.root) {
            Some(report) => {
                self.imported.extend(report.created.iter().cloned());
                self.note_guids(report);
                true
            }
            None => false,
        }
    }

    /// Console messages for copies that got a new GUID and unreadable meta files.
    pub fn note_guids(&mut self, report: misty_engine::asset_db::ScanReport) {
        for rel in report.reassigned {
            self.messages.push(format!(
                "{rel} shared another asset's GUID; it was given a new one"
            ));
        }
        self.messages.extend(report.errors);
    }

    /// Drop cached prefabs (read again on next use).
    pub fn forget_prefabs(&mut self) {
        self.prefabs.clear();
    }

    /// Create a new script from the template in `folder`; returns its relative path.
    pub fn create_script(&mut self, folder: &Path) -> Result<String, String> {
        self.create_script_file(folder, "lua", misty_engine::scripting::template)
    }

    /// Create a new C# script (a MonoBehaviour named after the file) in `folder`.
    pub fn create_csharp_script(&mut self, folder: &Path) -> Result<String, String> {
        self.create_script_file(folder, "cs", misty_engine::scripting::csharp::template)
    }

    fn create_script_file(
        &mut self,
        folder: &Path,
        ext: &str,
        template: fn(&str) -> String,
    ) -> Result<String, String> {
        let (name, path) = (0..)
            .map(|n| {
                let name = if n == 0 {
                    "NewBehaviourScript".to_owned()
                } else {
                    format!("NewBehaviourScript{n}")
                };
                let path = folder.join(format!("{name}.{ext}"));
                (name, path)
            })
            .find(|(_, p)| !p.exists())
            .expect("some name is free");
        misty_engine::asset_db::write_asset(&path, template(&name)).map_err(|e| e.to_string())?;
        let rel = self.relative(&path);
        self.scripts.insert(rel.clone(), inspect(&path, &rel));
        Ok(rel)
    }

    /// A prefab asset (cached; re-read when its file changes). Model files read as read-only
    /// prefabs. Nested instances and a variant's base catch up with prefabs that changed since
    /// the file was saved (through their override records).
    pub fn prefab(&mut self, rel: &str) -> Result<Rc<Prefab>, String> {
        let abs = self.absolute(rel);
        // The background file watch's stamp first: the Scene Tree asks for every prefab row
        // every frame, and a `stat` each time on the main thread froze the editor for seconds
        // while the project's disk was busy. A stamp that differs is checked on disk.
        let cached = misty_engine::file_watch::cached_modified(&abs);
        let known = |stamp: Option<SystemTime>| {
            self.prefabs
                .get(rel)
                .filter(|(m, _)| *m == stamp && stamp.is_some())
                .map(|(_, p)| p.clone())
        };
        if let Some(p) = known(cached) {
            return p;
        }
        let modified = mtime(&abs);
        if let Some(p) = known(modified) {
            return p;
        }
        // A prefab that (through others) contains itself would load forever.
        let loading = PREFABS_LOADING.with(|l| l.borrow().contains(rel));
        if loading {
            return Err(format!("{rel} contains itself"));
        }
        PREFABS_LOADING.with(|l| l.borrow_mut().insert(rel.to_owned()));
        let p = self.read_prefab(rel, &abs).map(Rc::new);
        PREFABS_LOADING.with(|l| l.borrow_mut().remove(rel));
        self.prefabs.insert(rel.to_owned(), (modified, p.clone()));
        p
    }

    /// Read the prefab at `rel` again next time (a model whose import settings changed: they
    /// are in its `.meta`, so its own file's stamp stays the same).
    pub fn forget_prefab(&mut self, rel: &str) {
        self.prefabs.remove(rel);
    }

    fn read_prefab(&mut self, rel: &str, abs: &Path) -> Result<Prefab, String> {
        if models::is_model(rel) {
            return crate::model_import::model_prefab(self, rel);
        }
        let (p, report) = Prefab::load_with_report(abs)?;
        // Defaults filled in for a missing header lose nothing; anything else does.
        let lost: Vec<String> = report
            .warnings
            .into_iter()
            .filter(|w| !w.ends_with("added default"))
            .collect();
        for w in &lost {
            self.messages.push(format!("{rel}: {w}"));
        }
        if lost.is_empty() {
            self.incomplete_prefabs.remove(rel);
        } else {
            self.incomplete_prefabs.insert(rel.to_owned(), lost);
        }
        let synced = p.sync_to_records(&mut |path| self.prefab(path).ok().map(|p| (*p).clone()));
        Ok(synced.unwrap_or(p))
    }

    /// Write a prefab asset (Apply, Prefab Mode) and update the cache.
    pub fn save_prefab(&mut self, rel: &str, prefab: &Prefab) -> Result<(), String> {
        if models::is_model(rel) {
            return Err(format!("{rel} is a model file (read-only)"));
        }
        if let Some(lost) = self.incomplete_prefabs.get(rel) {
            return Err(format!(
                "{rel} was not saved: writing it would remove what could not be read ({})",
                lost.join("; ")
            ));
        }
        let abs = self.absolute(rel);
        prefab.save(&abs)?;
        self.prefabs
            .insert(rel.to_owned(), (mtime(&abs), Ok(Rc::new(prefab.clone()))));
        Ok(())
    }

    /// Display name of a material path ("Red"), or Default-Material.
    pub fn material_name(rel: Option<&str>) -> String {
        match rel {
            Some(r) => Path::new(r)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default(),
            None => DEFAULT_MATERIAL.to_owned(),
        }
    }

    pub fn params(&self, rel: Option<&str>) -> MaterialParams {
        rel.and_then(|r| self.materials.get(r))
            .map(Material::params)
            .unwrap_or_default()
    }

    /// Create "New Material.mat" (numbered if taken) in `folder`; returns its relative path.
    pub fn create_material(&mut self, folder: &Path) -> Result<String, String> {
        let path = (0..)
            .map(|n| {
                let name = if n == 0 {
                    "New Material.mat".to_owned()
                } else {
                    format!("New Material {n}.mat")
                };
                folder.join(name)
            })
            .find(|p| !p.exists())
            .expect("some name is free");
        let m = Material::default();
        m.save(&path)?;
        let rel = self.relative(&path);
        self.materials.insert(rel.clone(), m);
        Ok(rel)
    }

    /// Presets whose target is `target` (component name or asset kind), by path.
    pub fn presets_for(&self, target: &str) -> Vec<String> {
        self.presets
            .iter()
            .filter(|(_, p)| p.target == target)
            .map(|(rel, _)| rel.clone())
            .collect()
    }

    /// Write a preset and update the cache.
    pub fn save_preset(
        &mut self,
        rel: &str,
        p: misty_engine::preset::Preset,
    ) -> Result<(), String> {
        p.save(&self.absolute(rel))?;
        self.presets.insert(rel.to_owned(), p);
        Ok(())
    }

    /// Read a material's file again (it changed on disk). Returns whether its values changed.
    pub fn reload_material(&mut self, rel: &str) -> Result<bool, String> {
        // The editor's own save of it is still on its way: what it holds is newer than the file.
        if misty_engine::asset_db::saver::pending(&self.absolute(rel)) {
            return Ok(false);
        }
        let m = Material::load(&self.absolute(rel))?;
        if self.materials.get(rel) == Some(&m) {
            return Ok(false);
        }
        self.materials.insert(rel.to_owned(), m);
        Ok(true)
    }

    /// Store an edited material and write it to disk: on the background writer in the editor
    /// (the Inspector calls this on every frame of a slider drag, and a save flushes to the
    /// device), at once elsewhere.
    pub fn update_material(&mut self, rel: &str, m: Material) -> Result<(), String> {
        m.save_later(&self.absolute(rel))?;
        self.materials.insert(rel.to_owned(), m);
        Ok(())
    }
}

/// Open a file with the operating system's default application.
pub fn open_external(path: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", "start", ""]).arg(path);
        c
    };
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("open");
        c.arg(path);
        c
    };
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let mut cmd = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(path);
        c
    };
    cmd.spawn().map(|_| ())
}

fn mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// [`inspect`] every script in `list`, on a few threads when there are many: each script runs
/// its top level in a Lua state of its own (with the whole scripting API registered), a
/// millisecond or more each, which the main thread spent one after another when a project
/// opened.
fn inspect_all(list: Vec<(PathBuf, String)>) -> Vec<(String, ScriptMeta)> {
    const PER_THREAD: usize = 8;
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get() / 2)
        .clamp(1, 8)
        .min(list.len().div_ceil(PER_THREAD));
    if threads <= 1 {
        return list
            .into_iter()
            .map(|(path, rel)| {
                let meta = inspect(&path, &rel);
                (rel, meta)
            })
            .collect();
    }
    let chunk = list.len().div_ceil(threads);
    // A game session's own project root on this thread goes with the work.
    let scoped = misty_engine::assets::scoped();
    let scoped = &scoped;
    std::thread::scope(|scope| {
        let workers: Vec<_> = list
            .chunks(chunk)
            .map(|part| {
                std::thread::Builder::new()
                    .name("misty script inspect".into())
                    .spawn_scoped(scope, move || {
                        let _root = scoped.as_deref().map(misty_engine::assets::scoped_root);
                        part.iter()
                            .map(|(path, rel)| (rel.clone(), inspect(path, rel)))
                            .collect::<Vec<_>>()
                    })
            })
            .collect();
        let mut out = Vec::with_capacity(list.len());
        for (worker, part) in workers.into_iter().zip(list.chunks(chunk)) {
            match worker
                .map_err(|_| ())
                .and_then(|w| w.join().map_err(|_| ()))
            {
                Ok(done) => out.extend(done),
                // No thread, or it panicked: this part here, as before.
                Err(()) => out.extend(
                    part.iter()
                        .map(|(path, rel)| (rel.clone(), inspect(path, rel))),
                ),
            }
        }
        out
    })
}

fn inspect(path: &Path, rel: &str) -> ScriptMeta {
    // The modification time of what is read, taken before reading: a save in between leaves an
    // older time, so the next look at changed scripts reads the file again (taken after, the
    // save looked already inspected and its fields never showed).
    let modified = mtime(path);
    if misty_engine::visual_script::is_graph_path(rel) {
        let fields = misty_engine::visual_script::ScriptGraph::load(path)
            .map(|g| misty_engine::visual_script::inspect_fields(&g))
            .map_err(|e| format!("{rel}: {e}"));
        return ScriptMeta {
            fields,
            attributes: Default::default(),
            modified,
        };
    }
    let src = std::fs::read_to_string(path);
    #[cfg(test)]
    tests::AFTER_READ.with(|hook| {
        if let Some(f) = hook.borrow_mut().take() {
            f(path);
        }
    });
    let info = src
        .map_err(|e| e.to_string())
        .and_then(|src| misty_engine::scripting::inspect_script(&src, rel));
    let (fields, attributes) = match info {
        Ok(i) => (Ok(i.fields), i.attributes),
        Err(e) => (Err(e), Default::default()),
    };
    ScriptMeta {
        fields,
        attributes,
        modified,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Hook = Box<dyn FnOnce(&Path)>;

    thread_local! {
        /// Run once right after `inspect` has read a script's text (this thread's next one).
        pub(super) static AFTER_READ: std::cell::RefCell<Option<Hook>> =
            const { std::cell::RefCell::new(None) };
    }

    fn field_names(db: &AssetDatabase, rel: &str) -> Vec<String> {
        db.scripts[rel]
            .fields
            .as_ref()
            .unwrap()
            .iter()
            .map(|(n, _)| n.clone())
            .collect()
    }

    /// Round 73: a script saved while it was being inspected (opening the project, a refresh)
    /// kept the fields of the text read before the save: its modification time was taken after
    /// the inspection, so the newer save looked already inspected and the Properties view
    /// showed the old fields until the script changed again.
    #[test]
    fn a_script_saved_while_it_is_inspected_is_read_again() {
        let root = std::env::temp_dir().join(format!("misty_inspect_race_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Assets/Scripts")).unwrap();
        let rel = "Assets/Scripts/Mover.lua";
        let file = root.join(rel);
        std::fs::write(
            &file,
            "local M = { speed = 1 }
return M
",
        )
        .unwrap();
        // Saved (with a new field) right after the editor read the old text.
        AFTER_READ.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(|path: &Path| {
                std::fs::write(
                    path,
                    "local M = { speed = 1, jump = 2 }
return M
",
                )
                .unwrap();
                let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
                let f = std::fs::File::options().write(true).open(path).unwrap();
                f.set_modified(later).unwrap();
            }));
        });
        let mut db = AssetDatabase::open(&root);
        assert!(
            AFTER_READ.with(|h| h.borrow().is_none()),
            "the save happened"
        );
        // The next look at changed scripts reads the saved text.
        db.last_poll = None;
        db.poll_scripts();
        assert_eq!(field_names(&db, rel), ["speed", "jump"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// C# scripts are listed like Lua ones (Properties panel fields from the source), a new one
    /// starts from the MonoBehaviour template, and renaming the file renames its class.
    #[test]
    fn csharp_scripts_are_listed_created_and_renamed_with_their_class() {
        let root = std::env::temp_dir().join(format!("misty_assets_cs_{}", std::process::id()));
        let folder = root.join("Assets").join("Scripts");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("Mover.cs"),
            "using Misty;\npublic class Mover : MonoBehaviour { public float speed = 2; [SerializeField] bool fly; }\n",
        )
        .unwrap();
        let mut db = AssetDatabase::open(&root);
        assert_eq!(
            field_names(&db, "Assets/Scripts/Mover.cs"),
            ["speed", "fly"]
        );

        let rel = db.create_csharp_script(&folder).unwrap();
        assert_eq!(rel, "Assets/Scripts/NewBehaviourScript.cs");
        assert_eq!(field_names(&db, &rel), ["speed"]);
        let renamed = crate::asset_ops::rename(&db.absolute(&rel), "Player").unwrap();
        let text = std::fs::read_to_string(&renamed).unwrap();
        assert!(
            text.contains("public class Player : MonoBehaviour"),
            "{text}"
        );
        assert!(!text.contains("NewBehaviourScript :"), "{text}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn create_find_and_update_materials() {
        let root = std::env::temp_dir().join(format!("misty_assets_test_{}", std::process::id()));
        let folder = root.join("Assets").join("Materials");
        std::fs::create_dir_all(&folder).unwrap();
        let mut db = AssetDatabase::open(&root);
        let a = db.create_material(&folder).unwrap();
        let b = db.create_material(&folder).unwrap();
        assert_eq!(a, "Assets/Materials/New Material.mat");
        assert_eq!(b, "Assets/Materials/New Material 1.mat");

        let mut m = db.materials[&a].clone();
        m.color = [1.0, 0.0, 0.0, 1.0];
        db.update_material(&a, m).unwrap();
        let reopened = AssetDatabase::open(&root);
        assert_eq!(reopened.params(Some(&a)).color, [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(AssetDatabase::material_name(Some(&a)), "New Material");
        assert_eq!(reopened.params(None), MaterialParams::default());
        std::fs::remove_dir_all(root).ok();
    }

    /// A model imported while another thread has moved the global project root (the editor's
    /// tests do that all the time: one opens a temp copy of the sample, another sets the root to
    /// the repo's own) gets its materials extracted into its own project. They were written
    /// next to `Assets/Models/Crate.fbx` of whatever project the global root named: the repo's
    /// SampleProject got `Crate_Metal.mat`, `Crate_Metal_Normal.png` and `Crate_Wood.mat`
    /// after full test runs.
    #[test]
    fn models_extract_into_their_own_project_whatever_the_global_root() {
        let base = std::env::temp_dir().join(format!("misty_extract_root_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (own, other) = (base.join("Own"), base.join("Other"));
        for p in [&own, &other] {
            std::fs::create_dir_all(p.join("Assets/Models")).unwrap();
        }
        let mut db = AssetDatabase::open(&own);
        // Another project becomes the root project paths resolve against here (as a test
        // running alongside moves the global one; scoped to this thread, so this test moves
        // nothing under the others), then a model appears in this one.
        let _other = misty_engine::assets::scoped_root(&other);
        let crate_fbx = crate::test_sample::repo_sample().join("Assets/Models/Crate.fbx");
        for p in [&own, &other] {
            std::fs::copy(&crate_fbx, p.join("Assets/Models/Crate.fbx")).unwrap();
        }
        // Read from this project whatever the root says (round 73: through the global root, a
        // model missing from the project another test had just opened could come back as
        // "not found" from the model cache). Nothing must ever land in `other`.
        db.refresh();
        assert!(
            own.join("Assets/Models/Crate_Wood.mat").is_file(),
            "{:?}",
            db.messages
        );
        let stray: Vec<_> = std::fs::read_dir(other.join("Assets/Models"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .filter(|n| n != "Crate.fbx")
            .collect();
        assert!(
            stray.is_empty(),
            "written into the other project: {stray:?}"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Round 73: the model cache kept models by their "Assets/…" path alone, whatever the
    /// project. A model looked up in a project that doesn't have it (a game session, another
    /// test's project) left "not found" in the cache, which every project with a model at that
    /// path then got back: its materials were never extracted and its objects had no mesh.
    /// (The flaky `models_extract_into_their_own_project_whatever_the_global_root`.)
    #[test]
    fn a_model_missing_from_another_project_is_still_imported_in_this_one() {
        const REL: &str = "Assets/Models/Crate.fbx";
        let base = std::env::temp_dir().join(format!("misty_model_cache_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (own, other) = (base.join("Own"), base.join("Other"));
        for p in [&own, &other] {
            std::fs::create_dir_all(p.join("Assets/Models")).unwrap();
        }
        let crate_fbx = crate::test_sample::repo_sample().join(REL);
        std::fs::copy(&crate_fbx, own.join(REL)).unwrap();
        {
            // The other project has no such model.
            let _other = misty_engine::assets::scoped_root(&other);
            assert!(models::model(REL).is_err());
        }
        // Opened with the other project still current on this thread (a game session's).
        let _other = misty_engine::assets::scoped_root(&other);
        let db = AssetDatabase::open(&own);
        assert!(
            matches!(db.models.get(REL), Some(Ok(_))),
            "{:?} {:?}",
            db.models.get(REL),
            db.messages
        );
        assert!(own.join("Assets/Models/Crate_Wood.mat").is_file());
        {
            let _own = misty_engine::assets::scoped_root(&own);
            assert!(models::model(REL).is_ok());
        }
        assert!(
            models::model(REL).is_err(),
            "still not in the other project"
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}

#[cfg(test)]
mod sample_tests {
    use super::*;

    /// The sample project's scripts must load and expose their fields.
    #[test]
    fn sample_scripts_inspect_cleanly() {
        let root = crate::test_sample::shared_copy();
        let db = AssetDatabase::open(&root);
        let rotator = &db.scripts["Assets/Scripts/Rotator.lua"];
        let names: Vec<_> = rotator
            .fields
            .as_ref()
            .unwrap()
            .iter()
            .map(|(n, _)| n.clone())
            .collect();
        assert_eq!(names, ["speed", "axis"]);
        let player = &db.scripts["Assets/Scripts/PlayerController.lua"];
        assert!(player.fields.is_ok(), "{:?}", player.fields);
    }
}
