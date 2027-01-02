//! Editor commands queued by menus, toolbar and shortcuts, applied once per frame.

use misty_engine::hecs::Entity;
use misty_engine::scene::{LightType, PrimitiveMesh};

use crate::layout::Tab;
use crate::layouts::LayoutRef;

/// What a create command makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Create {
    Empty,
    /// An empty object marked as a Hierarchy folder (folder icon, optional row colour).
    Folder,
    Primitive(PrimitiveMesh),
    Light(LightType),
    Camera,
    AudioSource,
    /// GameObject ▸ UI ▸ … (see `ui_create`).
    Ui(crate::ui_create::UiElement),
    /// GameObject ▸ Effects ▸ Particle System.
    ParticleSystem,
    /// GameObject ▸ Effects ▸ Visual Effect.
    VisualEffect,
    /// GameObject ▸ 3D Object ▸ Terrain (see `terrain_tools`).
    Terrain,
    /// GameObject ▸ 2D Object ▸ Sprite (None) or Sprites ▸ a built-in shape.
    Sprite(Option<&'static str>),
    /// GameObject ▸ Rendering ▸ Local Volumetric Fog (a Fog Volume).
    FogVolume,
    /// GameObject ▸ Rendering ▸ Decal Projector.
    DecalProjector,
    /// Object ▸ Rendering ▸ Weather (a global Weather volume showing Rain).
    Weather,
    /// GameObject ▸ Water ▸ Ocean / Lake / River.
    Water(misty_engine::water::WaterKind),
}

impl Create {
    pub fn default_name(self) -> &'static str {
        match self {
            Create::Ui(el) => el.name(),
            Create::Empty => "GameObject",
            Create::Folder => "Folder",
            Create::Primitive(p) => p.name(),
            Create::Light(LightType::Directional) => "Directional Light",
            Create::Light(LightType::Point) => "Point Light",
            Create::Light(LightType::Spot) => "Spot Light",
            Create::Light(LightType::Rectangle) => "Rectangle Light",
            Create::Camera => "Camera",
            Create::AudioSource => "Audio Source",
            Create::ParticleSystem => "Particle System",
            Create::VisualEffect => "Visual Effect",
            Create::Terrain => "Terrain",
            Create::Sprite(None) => "New Sprite",
            Create::Sprite(Some(shape)) => shape,
            Create::FogVolume => "Local Volumetric Fog",
            Create::DecalProjector => "Decal Projector",
            Create::Weather => "Weather",
            Create::Water(kind) => kind.label(),
        }
    }
}

/// What Assets ▸ Create makes in the Project window's current folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssetKind {
    Folder,
    Material,
    Script,
    /// A C# script (`.cs`, a MonoBehaviour class named after the file).
    CSharpScript,
    Scene,
    Animation,
    AnimatorController,
    /// Animator Override Controller (`.overrideController`): another controller's machine
    /// with some clips swapped (based on the selected `.controller`, if any).
    AnimatorOverrideController,
    /// Avatar Mask (`.mask`): which bones an Animator layer animates.
    AvatarMask,
    AudioMixer,
    Timeline,
    /// Shader ▸ Surface Shader (lit, from the template).
    SurfaceShader,
    /// Shader ▸ Unlit Shader.
    UnlitShader,
    /// A material using the shader selected in the Project window.
    MaterialFromShader,
    /// 2D ▸ Tile / Rule Tile / Animated Tile / Tile Palette.
    Tile2D(crate::tile_palette::TileCreate),
    /// Shader Graph ▸ Lit Shader Graph.
    LitShaderGraph,
    /// Shader Graph ▸ Unlit Shader Graph.
    UnlitShaderGraph,
    /// Shader Graph ▸ Decal Shader Graph.
    DecalShaderGraph,
    /// Shader Graph ▸ Sub Graph.
    ShaderSubGraph,
    /// Visual Effects ▸ Effect Graph.
    EffectGraph,
    /// Visual Script Graph (`.vgraph`): node-based game logic.
    ScriptGraph,
    /// Behaviour Tree (`.btree`): AI for enemies and NPCs (the Behaviour Trees package).
    BehaviourTree,
    /// Visual Effects ▸ Effect Sub-graph (`.vfxoperator`).
    EffectSubgraph,
    /// Testing ▸ EditMode Test / PlayMode Test (in `Assets/Tests`).
    Test(misty_engine::testing::TestMode),
    /// A procedural tree (`.tree`, an oak to start from) for terrains' Paint Trees.
    Tree,
    /// Input Actions (`.inputactions`, starting with Player and UI maps).
    InputActions,
    /// Physics Material (`.physicmat`): friction, bounciness and combine modes for colliders.
    PhysicsMaterial,
}

impl AssetKind {
    pub const ALL: [AssetKind; 15] = [
        AssetKind::Folder,
        AssetKind::Material,
        AssetKind::Script,
        AssetKind::CSharpScript,
        AssetKind::ScriptGraph,
        AssetKind::Scene,
        AssetKind::Animation,
        AssetKind::AnimatorController,
        AssetKind::AnimatorOverrideController,
        AssetKind::AvatarMask,
        AssetKind::AudioMixer,
        AssetKind::Timeline,
        AssetKind::Tree,
        AssetKind::InputActions,
        AssetKind::PhysicsMaterial,
    ];

    /// Menu label.
    pub fn label(self) -> &'static str {
        match self {
            AssetKind::Folder => "Folder",
            AssetKind::Material => "Material",
            AssetKind::Script => "Lua Script",
            AssetKind::CSharpScript => "C# Script",
            AssetKind::ScriptGraph => "Visual Script Graph",
            AssetKind::BehaviourTree => "Behaviour Tree",
            AssetKind::Scene => "Scene",
            AssetKind::Animation => "Animation",
            AssetKind::AnimatorController => "Animator Controller",
            AssetKind::AnimatorOverrideController => "Animator Override Controller",
            AssetKind::AvatarMask => "Avatar Mask",
            AssetKind::AudioMixer => "Audio Mixer",
            AssetKind::Timeline => "Timeline",
            AssetKind::Tree => "Tree",
            AssetKind::InputActions => "Input Actions",
            AssetKind::PhysicsMaterial => "Physics Material",
            AssetKind::SurfaceShader => "Surface Shader",
            AssetKind::UnlitShader => "Unlit Shader",
            AssetKind::MaterialFromShader => "Material from Shader",
            AssetKind::Tile2D(k) => k.label(),
            AssetKind::LitShaderGraph => "Lit Shader Graph",
            AssetKind::UnlitShaderGraph => "Unlit Shader Graph",
            AssetKind::DecalShaderGraph => "Decal Shader Graph",
            AssetKind::ShaderSubGraph => "Sub Graph",
            AssetKind::EffectGraph => "Effect Graph",
            AssetKind::EffectSubgraph => "Effect Sub-graph",
            AssetKind::Test(misty_engine::testing::TestMode::EditMode) => "EditMode Test",
            AssetKind::Test(misty_engine::testing::TestMode::PlayMode) => "PlayMode Test",
        }
    }
}

/// Scene header commands (Hierarchy context menu).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SceneOp {
    Save,
    SaveAs,
    SetActive,
    /// Unload (stays listed) / Load (an unloaded scene).
    Unload,
    Load,
    Remove,
    CloseOthers,
    SelectAll,
}

/// Play mode asked for by a script: nothing happens when it is there already.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayCommand {
    Start,
    Stop,
    Pause,
    Resume,
}

/// One editor command.
#[derive(Clone, Debug)]
pub enum Action {
    FocusTab(Tab),
    /// Edit ▸ Project Settings.
    OpenProjectSettings,
    /// File ▸ Build Profiles.
    OpenBuildSettings,
    /// Window ▸ Multiplayer ▸ Multiplayer Play Mode.
    OpenMultiplayerPlayMode,
    /// Build the active Build Profile into its output folder (asks the first time), then run
    /// it.
    BuildAndRun,
    /// Window ▸ Layouts: apply a built-in or saved layout.
    LoadLayout(LayoutRef),
    /// Save the current arrangement under a name.
    SaveLayout(String),
    DeleteLayout(String),
    /// Delete user layouts and go back to Default.
    ResetAllLayouts,
    Quit,
    /// File ▸ Open Misty Hub (asks to save first): close the project and show the Hub, on its
    /// New Project page when `new_project` (File ▸ New Project...).
    OpenHub {
        new_project: bool,
    },
    NewScene,
    /// File ▸ Open Scene (file dialog).
    OpenScene,
    /// Open a scene by project-relative path (Project window, Open Recent).
    OpenScenePath(String),
    SaveScene,
    SaveSceneAs,
    /// File ▸ Reload Scene (Ctrl+Shift+R): load the open scenes from disk again.
    ReloadScene,
    /// Help ▸ Developer ▸ Rebuild & Restart (editors run from a source checkout).
    RebuildAndRestart,
    /// The "New build — Restart" pill: restart into the newer build.
    RestartIntoNewBuild,
    /// Open a scene by path next to the open ones (Project window ▸ Open Scene Additive).
    OpenSceneAdditive(String),
    /// A Hierarchy scene header command.
    Scene(misty_engine::scene::SceneId, SceneOp),
    /// Objects dragged onto a scene header move into that scene.
    MoveToScene {
        objects: Vec<Entity>,
        scene: misty_engine::scene::SceneId,
    },
    /// Create an object; `parent` = Hierarchy row it was created from (None = scene root).
    Create {
        what: Create,
        parent: Option<Entity>,
    },
    CreateEmptyParent,
    DeleteSelected,
    DuplicateSelected,
    /// Edit ▸ Copy / Cut of the selected objects (deep).
    CopyObjects,
    CutObjects,
    /// Edit ▸ Paste: from clipboard `text` (the OS paste event) or the editor's own copy.
    PasteObjects {
        text: Option<String>,
        as_child: bool,
    },
    RenameSelected,
    SelectAll,
    DeselectAll,
    FrameSelected,
    ToggleActive,
    ClearParent,
    SetSibling {
        first: bool,
    },
    MoveToView,
    /// Edit ▸ Grid and Snap window.
    OpenGridAndSnap,
    /// Round the selection's world positions to the grid.
    AlignToGrid,
    /// Edit ▸ Lock View to Selected (Shift+F): the Scene camera follows the selection.
    ToggleLockView,
    AlignWithView,
    AlignViewToSelected,
    Undo,
    Redo,
    /// Undo History: undo/redo until this many steps are applied.
    UndoJump(usize),
    /// Undo History ▸ Clear History.
    ClearUndoHistory,
    /// Add a component (registry name) to every selected object.
    AddComponent(&'static str),
    /// Component context menu (see `component_ops`); list commands act on every Inspector target.
    RemoveComponent {
        entities: Vec<Entity>,
        name: String,
    },
    ResetComponent {
        entities: Vec<Entity>,
        name: String,
    },
    MoveComponent {
        entity: Entity,
        name: String,
        dir: i32,
    },
    CopyComponent {
        entity: Entity,
        name: String,
    },
    PasteComponentValues {
        entities: Vec<Entity>,
        name: String,
    },
    PasteComponentAsNew {
        entities: Vec<Entity>,
    },
    /// Apply a `.preset` (project-relative) to its component on every object (see `presets`).
    ApplyPreset {
        entities: Vec<Entity>,
        preset: String,
    },
    /// Put component values back (the preset picker's None); one undo step.
    RestoreComponentValues {
        name: String,
        values: Vec<(Entity, serde_json::Value)>,
    },
    /// Save component `name` of `entity` as `Assets/Presets/<file>.preset`.
    SavePreset {
        entity: Entity,
        name: String,
        file: String,
    },
    /// Attach a script asset ("Assets/…/Name.lua") to an object.
    AddScript {
        entity: Entity,
        path: String,
    },
    RemoveScript {
        entity: Entity,
        slot: usize,
    },
    /// Clear a script's Inspector overrides (back to the script defaults).
    ResetScript {
        entity: Entity,
        slot: usize,
    },
    /// Save an object as a prefab asset in `folder` and link it (Hierarchy → Project drag).
    CreatePrefab {
        entity: Entity,
        folder: std::path::PathBuf,
    },
    /// Instantiate a prefab asset under `parent`, or at the Scene view pivot.
    InstantiatePrefab {
        path: String,
        parent: Option<Entity>,
    },
    /// Instantiate a model file (one object per node) under `parent`, or at the Scene view pivot.
    InstantiateModel {
        path: String,
        parent: Option<Entity>,
    },
    /// Instance root actions (Inspector Prefab row, Hierarchy menu).
    SelectPrefabAsset(Entity),
    RevertPrefab(Entity),
    ApplyPrefab(Entity),
    UnpackPrefab(Entity),
    UnpackPrefabCompletely(Entity),
    /// Apply some overrides of the instance at `root` to its asset (Overrides dropdown,
    /// right-click on a property or component).
    ApplyPrefabOverrides {
        root: Entity,
        keys: Vec<misty_engine::scene::prefab::Override>,
    },
    /// Revert some overrides of the instance at `root` to the asset's values.
    RevertPrefabOverrides {
        root: Entity,
        keys: Vec<misty_engine::scene::prefab::Override>,
    },
    /// Project ▸ Create ▸ Prefab Variant of the prefab or model at this project path.
    CreatePrefabVariant(String),
    /// Open a prefab asset in Prefab Mode; `from` is the instance it was opened from (shown
    /// in context).
    OpenPrefab {
        path: String,
        from: Option<Entity>,
    },
    /// Leave this many levels of Prefab Mode (`usize::MAX`: back to the scenes).
    ClosePrefab {
        levels: usize,
    },
    /// Save the prefab open in Prefab Mode.
    SavePrefabStage,
    /// The Prefab Mode bar's "Save changes?" answer: Save (true) or Discard (false), then leave.
    PrefabModeAnswer(bool),
    /// Project window (see `asset_actions`); paths are absolute.
    CreateAsset(AssetKind),
    RenameAsset {
        path: std::path::PathBuf,
        name: String,
    },
    MoveAsset {
        path: std::path::PathBuf,
        folder: std::path::PathBuf,
    },
    DuplicateAsset(std::path::PathBuf),
    /// Move to the OS trash (after the confirm dialog).
    DeleteAsset(std::path::PathBuf),
    ShowInExplorer(std::path::PathBuf),
    /// Files and folders dropped from the OS file browser: copied into `folder` (folders with
    /// everything in them) and imported; `instantiate` also adds the models and prefabs among
    /// them to the scene (dropped on the Hierarchy or the Scene view).
    ImportFiles {
        paths: Vec<std::path::PathBuf>,
        folder: std::path::PathBuf,
        instantiate: bool,
    },
    /// Load the asset again (its importers see it as changed).
    ReimportAsset(std::path::PathBuf),
    /// Select the open scene's objects that reference the asset.
    FindReferencesInScene(std::path::PathBuf),
    /// Assets ▸ Refresh (Ctrl+R): re-scan the project.
    Refresh,
    /// Component > Add... (opens the Inspector's search popup).
    OpenAddComponent,
    TogglePlay,
    TogglePause,
    Step,
    /// Menu item that exists for layout parity but is not built yet.
    NotImplemented(&'static str),
    /// Enable / Disable Virtual Geometry on the selection, or a Convert … dialog.
    VirtualGeometry(crate::vgeo_convert::Command),
    /// Run an editor script's menu item (its path, "Tools/Scatter Tool").
    EditorMenu(String),
    /// A menu item with no other action of its own (Preferences, Refresh, …).
    Menu(Box<crate::search::menu_items::MenuRun>),
    /// This command without the editor scripts' `EditorCommands` functions.
    Unhooked(Box<Action>),
    /// `PlayMode.Start` … `PlayMode.Resume`.
    Play(PlayCommand),
    /// Close a dock tab if it is open (`ToolWindow:Close()`).
    CloseTab(Tab),
}
