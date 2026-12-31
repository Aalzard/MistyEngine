//! Menu commands the palette can run: the menu bar's entries as a flat, searchable list.
//!
//! Titles read like commands ("Create Cube", "Lighting"); `path` is where the item lives in the
//! menu bar. Entries that the menu bar handles without an [`Action`] get their own [`MenuRun`].

use misty_engine::hecs::Entity;
use misty_engine::scene::{LightType, PrimitiveMesh, registry};

use misty_engine::preset;

use crate::actions::{Action, AssetKind, Create, SceneOp};
use crate::layout::{BuiltinLayout, Tab};
use crate::layouts::LayoutRef;
use crate::renames::shown_name;
use crate::state::EditorState;

/// What running a menu command does.
#[derive(Clone, Debug)]
pub enum MenuRun {
    Action(Action),
    /// Edit ▸ Preferences.
    Preferences,
    /// Assets ▸ Refresh.
    RefreshAssets,
    /// Object ▸ Light ▸ Generate Reflection Probes.
    GenerateProbes,
    /// Help ▸ About.
    About,
    /// Help ▸ Tutorials.
    Tutorials,
    /// Help ▸ Layout Tour.
    LayoutTour,
    CheckForUpdates,
    ScriptingReference,
    /// Assets ▸ Rename / Delete: the item selected in the Project window.
    RenameAsset,
    DeleteAsset,
    SaveData,
    LocalizationTables,
    VersionControl,
    SaveLayoutAs,
    /// Tools ▸ Editor Scripts: off and on.
    ToggleEditorScripts,
    /// The Object menu's entries that are more than an [`Create`].
    Make {
        what: Make,
        parent: Option<Entity>,
    },
}

/// Objects made by their own tools.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Make {
    World(misty_engine::world_gen::templates::Template),
    MeshShape,
    Ragdoll,
    FirstPersonPlayer,
    Tilemap(misty_engine::tilemap::GridLayout),
    Light2D(misty_engine::light2d::Light2DType),
    ReflectionProbe,
    LightProbeGroup,
    VirtualCamera(crate::vcam_tools::Kind),
}

impl Make {
    fn run(self, s: &mut EditorState, parent: Option<Entity>) {
        match self {
            Make::World(t) => {
                crate::panels::world_builder::templates::create_world(s, t, parent, true);
            }
            Make::MeshShape => crate::mesh_builder::open_new_shape(s),
            Make::Ragdoll => crate::ragdoll_wizard::open(s, parent),
            Make::FirstPersonPlayer => {
                crate::fps_player::create(s, parent);
            }
            Make::Tilemap(layout) => {
                crate::tile_palette::create_tilemap(s, parent, layout);
            }
            Make::Light2D(kind) => {
                crate::tile_palette::create_light_2d(s, parent, kind);
            }
            Make::ReflectionProbe => crate::probe_tools::create_probe(s, parent),
            Make::LightProbeGroup => crate::light_probe_tools::create_group(s, parent),
            Make::VirtualCamera(kind) => crate::vcam_tools::make(s, parent, kind),
        }
    }
}

impl MenuRun {
    /// The command to queue, so editor scripts hear of it (`EditorCommands`).
    pub fn action(&self) -> Action {
        match self {
            MenuRun::Action(a) => a.clone(),
            other => Action::Menu(Box::new(other.clone())),
        }
    }
}

#[derive(Clone, Debug)]
pub struct MenuCommand {
    /// Searchable name ("Create Cube").
    pub title: String,
    /// Menu bar path ("Object/3D Object/Cube").
    pub path: String,
    pub shortcut: &'static str,
    pub run: MenuRun,
}

/// Collects commands with a fluent helper.
struct List(Vec<MenuCommand>);

impl List {
    fn add(&mut self, title: impl Into<String>, path: impl Into<String>, run: MenuRun) {
        self.0.push(MenuCommand {
            title: title.into(),
            path: path.into(),
            shortcut: "",
            run,
        });
    }

    fn action(&mut self, title: &str, path: &str, shortcut: &'static str, a: Action) {
        self.0.push(MenuCommand {
            title: title.into(),
            path: path.into(),
            shortcut,
            run: MenuRun::Action(a),
        });
    }

    /// An Object menu entry with a tool of its own: "Create Ragdoll" at "Object/…/Ragdoll…".
    fn make(&mut self, what: Make, menu: &str, name: &str) {
        let title = format!("Create {}", name.trim_end_matches('…'));
        let run = MenuRun::Make { what, parent: None };
        self.add(title, format!("Object/{menu}{name}"), run);
    }

    fn create(&mut self, what: Create, menu: &str) {
        let name = what.default_name();
        let action = Action::Create { what, parent: None };
        let path = format!("Object/{menu}{name}");
        self.0.push(MenuCommand {
            title: format!("Create {name}"),
            path,
            shortcut: "",
            run: MenuRun::Action(action),
        });
    }
}

/// Every menu command for the current editor state (components, layouts, recent scenes).
pub fn all(s: &EditorState) -> Vec<MenuCommand> {
    let mut l = List(Vec::new());
    file(&mut l, s);
    edit(&mut l);
    assets(&mut l, s);
    gameobject(&mut l, s);
    l.action(
        "Add Archetype",
        "Archetype/Add...",
        "Ctrl+Shift+A",
        Action::OpenAddComponent,
    );
    for info in registry::components().iter().filter(|c| c.user_visible()) {
        let (category, name) = (shown_name(info.category), shown_name(info.name));
        let path = format!("Archetype/{category}/{name}");
        l.action(
            &format!("Add {name}"),
            &path,
            "",
            Action::AddComponent(info.name),
        );
    }
    presets(&mut l, s);
    tools(&mut l);
    window(&mut l, s);
    // Editor script menu items (by their last path segment).
    for m in &s.editor_scripts.menus {
        let title = m.path.rsplit('/').next().unwrap_or(&m.path);
        let shortcut = crate::editor_scripts::menus::intern(&m.shortcut);
        // Listed where the menu bar shows it ("GameObject/…" is under Object).
        let path = crate::renames::menu_path(&m.path);
        l.action(title, &path, shortcut, Action::EditorMenu(m.path.clone()));
    }
    help(&mut l, s);
    l.0
}

fn help(l: &mut List, s: &EditorState) {
    l.action(
        "User Guide",
        "Help/User Guide",
        "",
        Action::FocusTab(Tab::Guide),
    );
    l.add("Layout Tour", "Help/Layout Tour", MenuRun::LayoutTour);
    l.add("Tutorials", "Help/Tutorials...", MenuRun::Tutorials);
    l.add(
        "About Misty Engine",
        "Help/About Misty Engine",
        MenuRun::About,
    );
    l.add(
        "Check for Updates",
        "Help/Check for Updates…",
        MenuRun::CheckForUpdates,
    );
    l.add(
        "Scripting Reference",
        "Help/Scripting Reference",
        MenuRun::ScriptingReference,
    );
    if s.live.dev.enabled() {
        let menu = "Help/Developer";
        let rebuild = Action::RebuildAndRestart;
        l.action(
            "Rebuild & Restart",
            &format!("{menu}/Rebuild & Restart"),
            "",
            rebuild,
        );
        let restart = Action::RestartIntoNewBuild;
        l.action(
            "Restart Into New Build",
            &format!("{menu}/Restart Into New Build"),
            "",
            restart,
        );
    }
}

fn file(l: &mut List, s: &EditorState) {
    l.action("New Scene", "File/New Scene", "Ctrl+N", Action::NewScene);
    l.action("Open Scene", "File/Open Scene", "Ctrl+O", Action::OpenScene);
    for rel in &s.files.settings.recent_scenes {
        let name = rel.rsplit('/').next().unwrap_or(rel);
        let path = format!("File/Open Recent Scene/{rel}");
        l.action(
            &format!("Open {name}"),
            &path,
            "",
            Action::OpenScenePath(rel.clone()),
        );
    }
    for rel in &s.files.settings.recent_scenes {
        let name = rel.rsplit('/').next().unwrap_or(rel);
        let path = format!("File/Open Recent Scene/{rel} (Additive)");
        l.action(
            &format!("Open {name} Additive"),
            &path,
            "",
            Action::OpenSceneAdditive(rel.clone()),
        );
    }
    l.action("Save", "File/Save", "Ctrl+S", Action::SaveScene);
    l.action(
        "Save As",
        "File/Save As...",
        "Ctrl+Shift+S",
        Action::SaveSceneAs,
    );
    l.action(
        "Reload Scene",
        "File/Reload Scene",
        "Ctrl+Shift+R",
        Action::ReloadScene,
    );
    open_scenes(l, s);
    let build = Action::OpenBuildSettings;
    l.action(
        "Build Profiles",
        "File/Build Profiles...",
        "Ctrl+Shift+B",
        build,
    );
    l.action(
        "Build And Run",
        "File/Build And Run",
        "Ctrl+B",
        Action::BuildAndRun,
    );
    l.action(
        "New Project",
        "File/New Project...",
        "",
        Action::OpenHub { new_project: true },
    );
    l.action(
        "Open Project",
        "File/Open Project...",
        "",
        Action::OpenHub { new_project: false },
    );
    l.action(
        "Open Misty Hub",
        "File/Open Misty Hub",
        "",
        Action::OpenHub { new_project: false },
    );
    l.action("Exit", "File/Exit", "", Action::Quit);
}

/// The Scene Tree scene header menu of every open scene ("Set Active Scene Lighting").
fn open_scenes(l: &mut List, s: &EditorState) {
    let scene = &s.scene;
    let several = scene.scenes().len() > 1;
    for entry in scene.scenes() {
        let id = entry.id;
        let name = scene.scene_name(id);
        let header = format!("Scene Tree/{name}");
        let mut op = |title: &str, item: &str, op: SceneOp| {
            let path = format!("{header}/{item}");
            l.action(&format!("{title} {name}"), &path, "", Action::Scene(id, op));
        };
        if !entry.loaded {
            op("Load Scene", "Load Scene", SceneOp::Load);
            continue;
        }
        if scene.active_scene() != id {
            op("Set Active Scene", "Set Active Scene", SceneOp::SetActive);
        }
        if several {
            op("Save Scene", "Save Scene", SceneOp::Save);
            if scene.loaded_scenes().len() > 1 {
                op("Unload Scene", "Unload Scene", SceneOp::Unload);
            }
            op("Remove Scene", "Remove Scene", SceneOp::Remove);
            op(
                "Close All Scenes Except",
                "Close Others",
                SceneOp::CloseOthers,
            );
        }
    }
}

/// Every component preset, applied to the selection ("Apply Preset Warm Street Lamp").
fn presets(l: &mut List, s: &EditorState) {
    let entities = s.selection.list().to_vec();
    if entities.is_empty() {
        return;
    }
    for (rel, p) in &s.assets.presets {
        let asset = [preset::MATERIAL, preset::TEXTURE_IMPORTER].contains(&p.target.as_str());
        if asset {
            continue;
        }
        let name = crate::presets::preset_name(rel);
        let path = format!("Archetype/Presets/{}/{name}", p.target);
        let action = Action::ApplyPreset {
            entities: entities.clone(),
            preset: rel.clone(),
        };
        l.action(&format!("Apply Preset {name}"), &path, "", action);
    }
}

fn edit(l: &mut List) {
    let rows: [(&str, &str, Action); 22] = [
        ("Undo", "Ctrl+Z", Action::Undo),
        ("Redo", "Ctrl+Y", Action::Redo),
        ("Select All", "Ctrl+A", Action::SelectAll),
        ("Deselect All", "Shift+D", Action::DeselectAll),
        ("Cut", "Ctrl+X", Action::CutObjects),
        ("Copy", "Ctrl+C", Action::CopyObjects),
        (
            "Paste",
            "Ctrl+V",
            Action::PasteObjects {
                text: None,
                as_child: false,
            },
        ),
        ("Duplicate", "Ctrl+D", Action::DuplicateSelected),
        ("Rename", "F2", Action::RenameSelected),
        ("Delete", "Del", Action::DeleteSelected),
        ("Frame Selected", "F", Action::FrameSelected),
        ("Lock View to Selected", "Shift+F", Action::ToggleLockView),
        ("Align With View", "Ctrl+Shift+F", Action::AlignWithView),
        ("Grid and Snap", "", Action::OpenGridAndSnap),
        ("Align To Grid", "", Action::AlignToGrid),
        ("Play", "Ctrl+P", Action::TogglePlay),
        ("Pause", "Ctrl+Shift+P", Action::TogglePause),
        ("Step", "Ctrl+Alt+P", Action::Step),
        ("Project Settings", "", Action::OpenProjectSettings),
        ("Move To View", "Ctrl+Alt+F", Action::MoveToView),
        ("Align View to Selected", "", Action::AlignViewToSelected),
        ("Toggle Active State", "Alt+Shift+A", Action::ToggleActive),
    ];
    for (title, shortcut, action) in rows {
        // The last three live in the Object menu.
        let menu = if matches!(
            action,
            Action::MoveToView | Action::AlignViewToSelected | Action::ToggleActive
        ) {
            "Object"
        } else {
            "Edit"
        };
        l.action(title, &format!("{menu}/{title}"), shortcut, action);
    }
    l.action(
        "Align With View",
        "Object/Align With View",
        "Ctrl+Shift+F",
        Action::AlignWithView,
    );
    let history = Tab::UndoHistory;
    l.action(
        history.title(),
        "Edit/Undo History",
        history.shortcut(),
        Action::FocusTab(history),
    );
    l.add("Preferences", "Edit/Preferences...", MenuRun::Preferences);
}

fn assets(l: &mut List, s: &EditorState) {
    let kinds = AssetKind::ALL.into_iter().chain([
        AssetKind::SurfaceShader,
        AssetKind::UnlitShader,
        AssetKind::LitShaderGraph,
        AssetKind::UnlitShaderGraph,
        AssetKind::DecalShaderGraph,
        AssetKind::ShaderSubGraph,
        AssetKind::EffectGraph,
        AssetKind::EffectSubgraph,
        AssetKind::MaterialFromShader,
        AssetKind::Test(misty_engine::testing::TestMode::EditMode),
        AssetKind::Test(misty_engine::testing::TestMode::PlayMode),
    ]);
    for kind in kinds {
        let name = kind.label();
        let path = match kind {
            AssetKind::Test(_) => format!("Assets/Create/Testing/{name}"),
            _ => format!("Assets/Create/{name}"),
        };
        l.action(
            &format!("Create {name}"),
            &path,
            "",
            Action::CreateAsset(kind),
        );
    }
    for k in crate::tile_palette::TileCreate::ALL {
        let name = k.label();
        l.action(
            &format!("Create {name}"),
            &format!("Assets/Create/2D/{name}"),
            "",
            Action::CreateAsset(AssetKind::Tile2D(k)),
        );
    }
    if crate::panels::behaviour_tree::package_installed() {
        l.action(
            "Create Behaviour Tree",
            "Assets/Create/Behaviour Tree",
            "",
            Action::CreateAsset(AssetKind::BehaviourTree),
        );
    }
    // On the item selected in the Project window.
    if let Some(path) = &s.project.selected {
        let show = Action::ShowInExplorer(path.clone());
        l.action("Show in Explorer", "Assets/Show in Explorer", "", show);
        l.add("Rename Asset", "Assets/Rename", MenuRun::RenameAsset);
        let copy = Action::DuplicateAsset(path.clone());
        l.action("Duplicate Asset", "Assets/Duplicate", "", copy);
        l.add("Delete Asset", "Assets/Delete", MenuRun::DeleteAsset);
    }
    l.add("Refresh", "Assets/Refresh", MenuRun::RefreshAssets);
}

fn gameobject(l: &mut List, s: &EditorState) {
    l.create(Create::Empty, "");
    if let Some(empty) = l.0.last_mut() {
        empty.title = "Create Empty".into();
        empty.path = "Object/Create Empty".into();
        empty.shortcut = "Ctrl+Shift+N";
    }
    l.create(Create::Folder, "");
    if let Some(folder) = l.0.last_mut() {
        folder.title = "Create Folder".into();
        folder.path = "Object/Create Folder".into();
    }
    for p in PrimitiveMesh::ALL {
        l.create(Create::Primitive(p), "3D Object/");
    }
    l.create(Create::Terrain, "3D Object/");
    for t in misty_engine::world_gen::templates::Template::ALL {
        l.make(Make::World(t), "3D Object/World/", t.label());
    }
    l.make(Make::MeshShape, "3D Object/", "Mesh Builder Shape…");
    l.make(Make::Ragdoll, "3D Object/", "Ragdoll…");
    l.make(Make::FirstPersonPlayer, "", crate::fps_player::NAME);
    for layout in misty_engine::tilemap::GridLayout::ALL {
        let name = match layout {
            misty_engine::tilemap::GridLayout::Rectangle => "Rectangular",
            misty_engine::tilemap::GridLayout::Isometric => "Isometric",
        };
        l.make(Make::Tilemap(layout), "2D Object/Tilemap/", name);
        if let Some(m) = l.0.last_mut() {
            m.title = format!("Create {name} Tilemap");
        }
    }
    l.create(Create::Sprite(None), "2D Object/");
    if let Some(sprite) = l.0.last_mut() {
        sprite.path = "Object/2D Object/Sprite".into();
    }
    for shape in misty_engine::sprites::builtin::SHAPES {
        l.create(Create::Sprite(Some(shape)), "2D Object/Sprites/");
    }
    l.create(Create::ParticleSystem, "Effects/");
    l.create(Create::VisualEffect, "Effects/");
    for kind in LightType::ALL {
        l.create(Create::Light(kind), "Light/");
    }
    for kind in misty_engine::light2d::Light2DType::ALL {
        let name = format!("{} Light 2D", kind.label());
        l.make(Make::Light2D(kind), "Light/", &name);
    }
    l.make(Make::ReflectionProbe, "Light/", "Reflection Probe");
    l.make(Make::LightProbeGroup, "Light/", "Light Probe Group");
    let generate = "Object/Light/Generate Reflection Probes";
    l.add(
        "Generate Reflection Probes",
        generate,
        MenuRun::GenerateProbes,
    );
    l.create(Create::AudioSource, "Audio/");
    l.create(Create::FogVolume, "Rendering/");
    l.create(Create::DecalProjector, "Rendering/");
    l.create(Create::Weather, "Rendering/");
    for kind in misty_engine::water::WaterKind::ALL {
        l.create(Create::Water(kind), "Water/");
    }
    for el in crate::ui_create::UiElement::ALL {
        l.create(Create::Ui(el), "UI/");
    }
    l.create(Create::Camera, "Camera/");
    for kind in crate::vcam_tools::Kind::ALL {
        l.make(Make::VirtualCamera(kind), "Camera/", kind.label());
    }
    if let Some(parent) = s.selection.active() {
        let action = Action::Create {
            what: Create::Empty,
            parent: Some(parent),
        };
        l.action(
            "Create Empty Child",
            "Object/Create Empty Child",
            "Alt+Shift+N",
            action,
        );
    }
    for (name, first) in [("first", true), ("last", false)] {
        let title = format!("Set as {name} sibling");
        let path = format!("Object/{title}");
        l.action(&title, &path, "", Action::SetSibling { first });
    }
    let parent = Action::CreateEmptyParent;
    l.action(
        "Create Empty Parent",
        "Object/Create Empty Parent",
        "Ctrl+Shift+G",
        parent,
    );
    l.action(
        "Clear Parent",
        "Object/Clear Parent",
        "",
        Action::ClearParent,
    );
}

fn tools(l: &mut List) {
    use crate::vgeo_convert::{Command, Scope};
    l.add(
        "Editor Scripts",
        "Tools/Editor Scripts",
        MenuRun::ToggleEditorScripts,
    );
    if let Some(m) = l.0.last_mut() {
        m.shortcut = "Ctrl+Shift+F12";
    }
    for scope in [Scope::Scene, Scope::Project] {
        let path = format!("Tools/Rendering/{}...", scope.title());
        let action = Action::VirtualGeometry(Command::ConvertDialog(scope));
        l.action(scope.title(), &path, "", action);
    }
    let selected = [
        ("Enable Misty Mesh", Command::EnableSelected),
        ("Disable Misty Mesh", Command::DisableSelected),
    ];
    for (title, cmd) in selected {
        let path = format!("Object/{title}");
        l.action(title, &path, "", Action::VirtualGeometry(cmd));
    }
}

fn window(l: &mut List, s: &EditorState) {
    // Undo History is in the Edit menu, the User Guide in Help.
    for tab in Tab::every().filter(|t| !matches!(t, Tab::UndoHistory | Tab::Guide)) {
        let menu = match tab {
            Tab::Animation | Tab::Animator => "Animation",
            Tab::AudioMixer => "Audio",
            Tab::Lighting | Tab::ShaderGraph | Tab::EffectGraph | Tab::OcclusionCulling => {
                "Rendering"
            }
            Tab::ScriptGraph => "Visual Scripting",
            Tab::Navigation | Tab::BehaviourTree => "AI",
            Tab::WorldBuilder => "Terrain",
            Tab::WorldPartition => "World",
            Tab::Profiler | Tab::FrameDebugger | Tab::MemoryProfiler => "Analysis",
            Tab::Timeline => "Sequencing",
            Tab::TilePalette => "2D",
            Tab::AssetGroups => "Asset Management",
            Tab::InputActions => "Input",
            _ => "General",
        };
        let path = match tab {
            Tab::PackageManager => format!("Window/{}", tab.title()),
            _ => format!("Window/{menu}/{}", tab.title()),
        };
        l.action(tab.title(), &path, tab.shortcut(), Action::FocusTab(tab));
    }
    l.action(
        "Multiplayer Play Mode",
        "Window/Multiplayer/Multiplayer Play Mode",
        "",
        Action::OpenMultiplayerPlayMode,
    );
    l.add("Save Data", "Window/General/Save Data", MenuRun::SaveData);
    l.add(
        "Localization Tables",
        "Window/General/Localization Tables",
        MenuRun::LocalizationTables,
    );
    l.add(
        "Version Control",
        "Window/Version Control…",
        MenuRun::VersionControl,
    );
    l.add(
        "Save Layout",
        "Window/Layouts/Save Layout...",
        MenuRun::SaveLayoutAs,
    );
    for b in BuiltinLayout::ALL {
        let path = format!("Window/Layouts/{}", b.name());
        let action = Action::LoadLayout(LayoutRef::Builtin(b));
        l.action(&format!("{} Layout", b.name()), &path, "", action);
    }
    for name in s.layouts.user.keys() {
        let path = format!("Window/Layouts/{name}");
        let action = Action::LoadLayout(LayoutRef::User(name.clone()));
        l.action(&format!("{name} Layout"), &path, "", action);
        let path = format!("Window/Layouts/Delete Layout/{name}");
        let action = Action::DeleteLayout(name.clone());
        l.action(&format!("Delete {name} Layout"), &path, "", action);
    }
    l.action(
        "Reset All Layouts",
        "Window/Layouts/Reset All Layouts",
        "",
        Action::ResetAllLayouts,
    );
}

/// Run a command (Enter on a menu result).
pub fn run(s: &mut EditorState, run: &MenuRun) {
    match run {
        MenuRun::Action(a) => s.push(a.clone()),
        MenuRun::Preferences => s.code_editor.ui.prefs_open = true,
        MenuRun::RefreshAssets => {
            s.refresh_assets();
            s.console.info("Asset database refreshed.");
        }
        MenuRun::Make { what, parent } => what.run(s, *parent),
        MenuRun::GenerateProbes => crate::probe_tools::generate(s),
        MenuRun::Tutorials => s.tutorials.window_open = true,
        MenuRun::LayoutTour => {
            crate::tutorials::start(s, crate::tutorials::LAYOUT_TOUR);
        }
        MenuRun::About => {
            s.about_open = true;
            s.console
                .info(concat!("Misty Engine ", env!("CARGO_PKG_VERSION")));
        }
        MenuRun::CheckForUpdates => s.updater.check_now(),
        MenuRun::ScriptingReference => {
            crate::api_docs::open_reference(s);
        }
        MenuRun::RenameAsset => {
            if let Some(path) = s.project.selected.clone() {
                s.project.start_rename(path);
            }
        }
        MenuRun::DeleteAsset => s.project.confirm_delete = s.project.selected.clone(),
        MenuRun::SaveData => crate::saveloc::save_data::open(s),
        MenuRun::LocalizationTables => crate::saveloc::tables::open_window(s),
        MenuRun::VersionControl => {
            s.vcs.window.open = true;
            let root = s.project.root.clone();
            s.vcs.refresh_now(&root);
        }
        MenuRun::SaveLayoutAs => s.layouts.save_prompt = Some(String::new()),
        MenuRun::ToggleEditorScripts => {
            let on = !s.editor_scripts.enabled;
            crate::editor_scripts::set_enabled(s, on);
        }
    }
}
