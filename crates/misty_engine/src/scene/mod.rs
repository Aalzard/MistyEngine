//! Scene: an ECS world of GameObjects with an ordered parent/child hierarchy.

pub mod animator_component;
pub mod audio_components;
#[cfg(test)]
mod bench_tests;
pub mod cloth_component;
pub mod clouds;
pub mod components;
pub mod decal;
pub mod file;
pub mod fog_volume;
pub mod hierarchy_folder;
pub mod light_area;
pub mod light_glow;
pub mod light_shadow;
pub mod lightmapping;
pub mod lod_group;
pub mod multi_scene;
pub mod occlusion_area;
mod order;
pub mod physics2d_components;
pub mod physics_components;
pub mod playable_director;
pub mod post_process;
pub mod postfx_overrides;
pub mod prefab;
pub mod reflection_probe;
pub mod registry;
pub mod render_settings;
pub mod screen_space_overrides;
pub mod screen_trace_overrides;
pub mod skinned_mesh;
pub mod sprite_components;
pub mod static_flags;
pub mod streaming;
pub mod sun_height;
pub mod ui_components;
pub mod ui_image;
pub mod ui_layout_components;
pub mod ui_widgets;
pub mod water;
pub mod wheel_collider;
pub mod wind_zone;

use std::collections::HashSet;

use glam::{Mat4, Vec3};
use hecs::{Entity, EntityBuilder, World};

pub use crate::mesh_builder::EditableMesh;
pub use animator_component::Animator;
pub use audio_components::*;
pub use cloth_component::{Cloth, ColorChannel};
pub use clouds::{CloudPreset, CloudsOverride};
pub use components::*;
pub use decal::DecalProjector;
pub use fog_volume::{FogOverride, FogQuality, FogVolume, SunShaftsOverride, SunShaftsQuality};
pub use hierarchy_folder::HierarchyFolder;
pub use light_glow::{LensFlare, LightGlow, LightHalo};
pub use lightmapping::{LightMode, LightmapSettings, ReceiveGi};
pub use lod_group::{LodFadeMode, LodGroup, LodLevel};
pub use multi_scene::{SceneEntry, SceneId};
pub use occlusion_area::OcclusionArea;
pub use physics_components::*;
pub use physics2d_components::*;
pub use playable_director::{
    DirectorUpdateMode, DirectorWrapMode, ExposedReference, PlayableDirector, TrackBinding,
};
pub use post_process::*;
pub use postfx_overrides::{
    AdaptationMode, AutoExposureOverride, DepthOfFieldOverride, DofMode, MeteringMode,
    MotionBlurOverride, PostFxQuality,
};
pub use reflection_probe::{ReflectionProbe, ReflectionProbeGroup};
pub use registry::SceneComponent;
pub use screen_space_overrides::{AmbientOcclusionOverride, ContactShadowsOverride};
pub use screen_trace_overrides::{
    MistyGlobalIlluminationOverride, ScreenSpaceGlobalIlluminationOverride, ScreenSpaceQuality,
    ScreenSpaceReflectionsOverride,
};
pub use skinned_mesh::SkinnedMeshRenderer;
pub use sprite_components::*;
pub use static_flags::StaticFlags;
pub use ui_components::*;
pub use ui_image::*;
pub use ui_layout_components::*;
pub use ui_widgets::*;
pub use water::{Floater, WaterKind, WaterSurface};
pub use wheel_collider::{WheelCollider, WheelFrictionCurve, WheelHit, WheelState};
pub use wind_zone::WindZone;

pub struct Scene {
    pub name: String,
    pub world: World,
    /// Lighting window ▸ Environment (skybox, ambient, reflections, fog).
    pub render_settings: render_settings::RenderSettings,
    /// Navigation window ▸ agent/bake settings and the baked nav mesh.
    pub navigation: crate::navigation::NavigationSettings,
    /// Top-level objects in Hierarchy order.
    roots: Vec<Entity>,
    /// Play mode: material assets changed by scripts through `sharedMaterial`, by path (not saved).
    pub shared_materials: std::collections::BTreeMap<String, crate::assets::Material>,
    /// Open scenes (loaded or not), in Hierarchy order; `name`, `render_settings` and
    /// `navigation` above belong to the active one (see `multi_scene`).
    scenes: Vec<SceneEntry>,
    active: SceneId,
    next_scene_id: SceneId,
    /// Scene new root objects go into (`None` = the active scene).
    spawn_into: Option<SceneId>,
    /// Weather runtime: clocks, timelines, wetness and lightning (not saved, see
    /// [`crate::weather`]).
    pub weather: crate::weather::WeatherWorld,
    /// Generation every id that was free when this world was copied was moved past (see
    /// [`Scene::generation_bound`]).
    generation_floor: u32,
    /// Objects removed since then (each bumps one id's generation by one).
    frees: u32,
    /// One past the highest id freed in this world (trailing free ids have no live object
    /// above them to show they were used).
    free_top: u32,
    /// Bumped by every change that can switch an object on or off (GameObject edits,
    /// re-parenting, removal): physics looks for switched objects only when it moved.
    activity: u64,
    /// The object of each change since `activity_start` (in order) with its own Active flag
    /// just before the change, so physics and scripts look only under them, and a switch off
    /// and on between two looks still shows; dropped when it grows past [`ACTIVITY_LOG`]
    /// (everything is looked at then).
    activity_log: Vec<(Entity, bool)>,
    activity_start: u64,
}

/// What changed since a look at [`Scene::activity`] (see [`Scene::activity_changes`]).
#[derive(Clone, Debug, Default)]
pub struct ActivityChanges {
    /// Objects that may have been switched on or off, with everything under them.
    pub touched: HashSet<Entity>,
    /// Objects (with everything under them) that were switched off at some point, with the
    /// [`Scene::activity`] number of the latest change that found them off.
    pub dipped: std::collections::HashMap<Entity, u64>,
}

/// Changes [`Scene::activity_log`] keeps before starting over.
const ACTIVITY_LOG: usize = 4096;

impl Default for Scene {
    fn default() -> Self {
        Self::new("Untitled")
    }
}

/// Generation part of an entity handle.
fn generation_of(e: Entity) -> u32 {
    (e.to_bits().get() >> 32) as u32
}

/// An empty object at id `id`, generation `generation`: despawned, the id is free at a
/// generation above it (the id must not be live).
fn placeholder(world: &mut World, id: u32, generation: u32) -> Option<Entity> {
    let e = Entity::from_bits(u64::from(generation.max(1)) << 32 | u64::from(id))?;
    world.spawn_at(e, ());
    Some(e)
}

/// Free id `id` of `world` at a generation above `generation` (it must not be live).
fn retire(world: &mut World, id: u32, generation: u32) {
    if let Some(e) = placeholder(world, id, generation) {
        let _ = world.despawn(e);
    }
}

impl Clone for Scene {
    /// Deep copy with identical entity ids (used for undo snapshots and Play mode).
    ///
    /// Ids that are free here are moved past every generation this world may have handed
    /// out: a fresh world would give them generation 1 again, so a reference left pointing at
    /// a deleted object (a joint's body, a remembered panel target) came back to life on the
    /// next object created after an undo or Play.
    fn clone(&self) -> Self {
        let mut world = World::new();
        let mut live: Vec<Entity> = self.world.iter().map(|r| r.entity()).collect();
        live.sort_unstable_by_key(|e| e.id());
        let generation = self.generation_bound().saturating_add(1);
        let top = live.last().map_or(0, |e| e.id() + 1).max(self.free_top);
        // Every id in ascending order, so each `spawn_at` is a fresh id for hecs (a free id
        // is looked up in its free list, which made copies of worlds with many removed
        // objects quadratic).
        let mut next = live.iter().peekable();
        let mut placeholders = Vec::new();
        for id in 0..top {
            match next.next_if(|e| e.id() == id) {
                Some(&e) => {
                    let mut b = EntityBuilder::new();
                    for info in registry::present(&self.world, e) {
                        (info.clone_into)(&self.world, e, &mut b);
                    }
                    world.spawn_at(e, b.build());
                }
                None => placeholders.push(placeholder(&mut world, id, generation)),
            }
        }
        for e in placeholders.into_iter().flatten() {
            let _ = world.despawn(e);
        }
        Self {
            name: self.name.clone(),
            world,
            render_settings: self.render_settings.clone(),
            navigation: self.navigation.clone(),
            roots: self.roots.clone(),
            shared_materials: self.shared_materials.clone(),
            scenes: self.scenes.clone(),
            active: self.active,
            next_scene_id: self.next_scene_id,
            spawn_into: self.spawn_into,
            weather: self.weather.clone(),
            generation_floor: generation.saturating_add(1),
            frees: 0,
            free_top: top,
            activity: self.activity,
            activity_log: Vec::new(),
            activity_start: self.activity,
        }
    }
}

impl Scene {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            world: World::new(),
            render_settings: Default::default(),
            navigation: Default::default(),
            roots: Vec::new(),
            shared_materials: Default::default(),
            scenes: vec![SceneEntry::new(0, name, None)],
            active: 0,
            next_scene_id: 1,
            spawn_into: None,
            weather: Default::default(),
            generation_floor: 1,
            frees: 0,
            free_top: 0,
            activity: 0,
            activity_log: Vec::new(),
            activity_start: 0,
        }
    }

    /// The default new scene: Main Camera and Directional Light.
    pub fn default_3d(name: &str) -> Self {
        let mut s = Self::new(name);
        let cam = s.spawn("Main Camera", None);
        s.set_transform(cam, Transform::from_position(Vec3::new(0.0, 1.0, -10.0)));
        s.game_object_mut(cam).tag = "MainCamera".into();
        s.add(cam, Camera::default());
        s.add(cam, AudioListener::default());
        let light = s.spawn("Directional Light", None);
        s.set_transform(
            light,
            Transform::from_position(Vec3::new(0.0, 3.0, 0.0))
                .with_euler(Vec3::new(50.0, -30.0, 0.0)),
        );
        s.add(light, Light::directional());
        s
    }

    // ---- objects -------------------------------------------------------------------------

    /// New object with a Transform, appended under `parent` (or the scene root).
    pub fn spawn(&mut self, name: &str, parent: Option<Entity>) -> Entity {
        let name = self.unique_name(name, parent);
        let e = self.world.spawn((
            GameObject {
                name,
                component_order: vec![Transform::NAME.to_owned()],
                ..Default::default()
            },
            Transform::default(),
            Node {
                scene: self.spawn_target(),
                ..Default::default()
            },
        ));
        self.attach(e, parent, None);
        e
    }

    pub fn contains(&self, e: Entity) -> bool {
        self.world.contains(e)
    }

    pub fn len(&self) -> usize {
        self.world.len() as usize
    }

    pub fn is_empty(&self) -> bool {
        self.world.is_empty()
    }

    pub fn game_object(&self, e: Entity) -> hecs::Ref<'_, GameObject> {
        self.world
            .get::<&GameObject>(e)
            .expect("scene object has GameObject")
    }

    pub fn game_object_mut(&mut self, e: Entity) -> hecs::RefMut<'_, GameObject> {
        self.note_activity(e);
        self.world
            .get::<&mut GameObject>(e)
            .expect("scene object has GameObject")
    }

    /// Switch `e` on or off (`SetActive`). Writing the flag it already has is no activity:
    /// animated Active properties, Timeline activation tracks and scripts write it every
    /// frame, and each change makes physics look for switched objects.
    pub fn set_active(&mut self, e: Entity, on: bool) {
        if self.game_object(e).active != on {
            self.game_object_mut(e).active = on;
        }
    }

    pub fn name(&self, e: Entity) -> String {
        self.game_object(e).name.clone()
    }

    pub fn transform(&self, e: Entity) -> Transform {
        *self
            .world
            .get::<&Transform>(e)
            .expect("scene object has Transform")
    }

    pub fn set_transform(&mut self, e: Entity, t: Transform) {
        *self
            .world
            .get::<&mut Transform>(e)
            .expect("scene object has Transform") = t;
    }

    /// Add (or replace) a component and record it in the Inspector order.
    pub fn add<T: SceneComponent>(&mut self, e: Entity, component: T) {
        let _ = self.world.insert_one(e, component);
        let mut go = self.game_object_mut(e);
        if !go.component_order.iter().any(|n| n == T::NAME) {
            go.component_order.push(T::NAME.to_owned());
        }
    }

    /// Add a default component by registry name. Returns false if unknown or already present.
    pub fn add_by_name(&mut self, e: Entity, name: &str) -> bool {
        let Some(info) = registry::find(name) else {
            return false;
        };
        if (info.has)(&self.world, e) {
            return false;
        }
        for required in registry::requires(name) {
            self.add_by_name(e, required);
        }
        (info.add_default)(&mut self.world, e);
        // The order can still name a component that was removed behind its back: don't list
        // the new one twice (the Inspector drew it twice).
        let order = &mut self.game_object_mut(e).component_order;
        if !order.iter().any(|n| n == name) {
            order.push(name.to_owned());
        }
        true
    }

    pub fn remove_by_name(&mut self, e: Entity, name: &str) -> bool {
        let Some(info) = registry::find(name) else {
            return false;
        };
        if !info.removable || !(info.has)(&self.world, e) {
            return false;
        }
        (info.remove)(&mut self.world, e);
        self.game_object_mut(e)
            .component_order
            .retain(|n| n != name);
        true
    }

    /// Present components in Inspector order.
    pub fn component_names(&self, e: Entity) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for n in &self.game_object(e).component_order {
            // A name twice in the order (hand-edited or older files) lists the component once.
            if !names.contains(n) && registry::find(n).is_some_and(|i| (i.has)(&self.world, e)) {
                names.push(n.clone());
            }
        }
        names
    }

    /// Move a component one slot up (-1) or down (+1); Transform stays first.
    pub fn move_component(&mut self, e: Entity, name: &str, dir: i32) {
        let mut go = self.game_object_mut(e);
        let Some(i) = go.component_order.iter().position(|n| n == name) else {
            return;
        };
        let j = i as i32 + dir;
        if j >= 1 && (j as usize) < go.component_order.len() && i >= 1 {
            go.component_order.swap(i, j as usize);
        }
    }

    // ---- hierarchy ----------------------------------------------------------------------

    pub fn roots(&self) -> &[Entity] {
        &self.roots
    }

    pub fn parent(&self, e: Entity) -> Option<Entity> {
        self.world.get::<&Node>(e).ok().and_then(|n| n.parent)
    }

    pub fn children(&self, e: Entity) -> Vec<Entity> {
        self.world
            .get::<&Node>(e)
            .map(|n| n.children.clone())
            .unwrap_or_default()
    }

    /// Siblings list that `e` lives in (children of its parent, or the roots).
    pub fn siblings(&self, parent: Option<Entity>) -> Vec<Entity> {
        match parent {
            Some(p) => self.children(p),
            None => self.roots.clone(),
        }
    }

    pub fn sibling_index(&self, e: Entity) -> usize {
        self.siblings(self.parent(e))
            .iter()
            .position(|x| *x == e)
            .unwrap_or(0)
    }

    /// True if `ancestor` is `e` or one of its parents.
    pub fn is_ancestor(&self, ancestor: Entity, e: Entity) -> bool {
        let mut cur = Some(e);
        while let Some(c) = cur {
            if c == ancestor {
                return true;
            }
            cur = self.parent(c);
        }
        false
    }

    /// Changes so far that could have switched objects on or off (see `activity`).
    pub fn activity(&self) -> u64 {
        self.activity
    }

    /// Count a change to `e` that could switch objects on or off.
    fn note_activity(&mut self, e: Entity) {
        if self.activity_log.len() >= ACTIVITY_LOG {
            self.activity_log.clear();
            self.activity_start = self.activity;
        }
        self.activity = self.activity.wrapping_add(1);
        // The flag before the change: `false` here means `e` was off at some point.
        let was_on = self.world.get::<&GameObject>(e).is_ok_and(|g| g.active);
        self.activity_log.push((e, was_on));
    }

    /// Note a change to `e` made outside its GameObject (a script component switched on or
    /// off) so the script host looks at it.
    pub fn note_change(&mut self, e: Entity) {
        self.note_activity(e);
    }

    /// Enable or disable the script in `slot` of `e` (the Inspector's checkbox); scripts get
    /// OnEnable / OnDisable for it.
    pub fn set_script_enabled(&mut self, e: Entity, slot: usize, on: bool) {
        let changed = self
            .world
            .get::<&mut Scripts>(e)
            .ok()
            .and_then(|mut s| {
                let r = s.list.get_mut(slot)?;
                let changed = r.enabled != on;
                r.enabled = on;
                Some(changed)
            })
            .unwrap_or(false);
        if changed {
            self.note_activity(e);
        }
    }

    /// The objects that may have been switched on or off since `activity()` was `seen`: the
    /// changed objects with everything under them (removed ones too). `None` when that is not
    /// known any more (too many changes since): look at every object.
    pub fn activity_scope(&self, seen: u64) -> Option<HashSet<Entity>> {
        self.activity_changes(seen).map(|c| c.touched)
    }

    /// [`Scene::activity_scope`] and, of those objects, the ones that were switched off at
    /// some point since `seen` (`dipped`, with the latest change that ended such a moment): an
    /// object active then and now, but in `dipped`, was switched off and on in between
    /// (`SetActive(false)` then `SetActive(true)` in one frame).
    pub fn activity_changes(&self, seen: u64) -> Option<ActivityChanges> {
        let back = self.activity.wrapping_sub(seen);
        let kept = self.activity.wrapping_sub(self.activity_start);
        if back > kept || kept != self.activity_log.len() as u64 {
            return None;
        }
        let first = self.activity_log.len() - back as usize;
        let changed = &self.activity_log[first..];
        let mut out = ActivityChanges::default();
        // Latest first: the first dip seen of an object is its latest.
        let mut dipped_roots = HashSet::new();
        for (k, &(x, was_on)) in changed.iter().enumerate().rev() {
            if was_on || !dipped_roots.insert(x) {
                continue;
            }
            // The change number of this entry (`activity` right after it).
            let at = self.activity_start.wrapping_add((first + k) as u64 + 1);
            let under = if self.contains(x) {
                self.subtree(x)
            } else {
                vec![x]
            };
            for y in under {
                out.dipped.entry(y).or_insert(at);
            }
        }
        for &(x, _) in changed {
            if out.touched.contains(&x) {
                continue;
            }
            if self.contains(x) {
                out.touched.extend(self.subtree(x));
            } else {
                out.touched.insert(x);
            }
        }
        Some(out)
    }

    fn detach(&mut self, e: Entity) {
        self.note_activity(e);
        match self.parent(e) {
            Some(p) => {
                if let Ok(mut n) = self.world.get::<&mut Node>(p) {
                    n.children.retain(|c| *c != e);
                }
            }
            None => self.roots.retain(|c| *c != e),
        }
        if let Ok(mut n) = self.world.get::<&mut Node>(e) {
            n.parent = None;
        }
    }

    fn attach(&mut self, e: Entity, parent: Option<Entity>, index: Option<usize>) {
        let insert = |list: &mut Vec<Entity>| {
            let i = index.unwrap_or(list.len()).min(list.len());
            list.insert(i, e);
        };
        // Children always live in their parent's scene.
        if let Some(p) = parent {
            let scene = self.scene_of(p);
            self.set_scene_of_subtree(e, scene);
        }
        match parent {
            // Borrow of the parent's Node ends before the child's is taken (hecs checks at runtime).
            Some(p) => insert(
                &mut self
                    .world
                    .get::<&mut Node>(p)
                    .expect("parent has Node")
                    .children,
            ),
            None => insert(&mut self.roots),
        }
        if let Ok(mut n) = self.world.get::<&mut Node>(e) {
            n.parent = parent;
        }
    }

    /// Re-parent `e` (None = root) at `index` among the new siblings.
    /// With `keep_world` the object stays where it is in the world, like dragging in the Hierarchy.
    /// Returns false if the move would create a cycle.
    pub fn set_parent(
        &mut self,
        e: Entity,
        parent: Option<Entity>,
        index: Option<usize>,
        keep_world: bool,
    ) -> bool {
        if parent.is_some_and(|p| self.is_ancestor(e, p)) {
            return false;
        }
        let world = self.world_matrix(e);
        let world_rotation = if keep_world {
            self.world_rotation(e)
        } else {
            glam::Quat::IDENTITY
        };
        // Moving within the same list: adjust the index for the removed slot.
        let mut index = index;
        if self.parent(e) == parent
            && let Some(i) = index.as_mut()
            && self.sibling_index(e) < *i
        {
            *i -= 1;
        }
        self.detach(e);
        self.attach(e, parent, index);
        if keep_world {
            let parent_world = parent
                .map(|p| self.world_matrix(p))
                .unwrap_or(Mat4::IDENTITY);
            let local = parent_world.inverse() * world;
            let (scale, rotation, position) = local.to_scale_rotation_translation();
            // A parent scaled to zero (or near it) on some axis has no usable inverse: the
            // local values would come out NaN or infinite and spread to every child, the
            // renderer and physics. Then the object keeps its local Transform (as without
            // `keep_world`).
            if position.is_finite() && scale.is_finite() {
                let mut t = self.transform(e);
                t.position = position;
                t.scale = scale;
                // An object scaled to zero itself has no rotation in its matrix: take it from
                // the world rotations instead.
                let rotation = if rotation.is_finite() {
                    rotation
                } else {
                    let parent_rotation =
                        parent.map(|p| self.world_rotation(p)).unwrap_or_default();
                    (parent_rotation.inverse() * world_rotation).normalize()
                };
                if rotation.is_finite() {
                    t.set_rotation(rotation);
                }
                self.set_transform(e, t);
            }
        }
        true
    }

    /// Delete `e` and all of its children.
    pub fn despawn(&mut self, e: Entity) {
        if !self.contains(e) {
            return;
        }
        for c in self.children(e) {
            self.despawn(c);
        }
        self.detach(e);
        if self.world.despawn(e).is_ok() {
            self.note_free(e);
        }
    }

    /// Count a removed object for [`Scene::generation_bound`].
    pub(crate) fn note_free(&mut self, e: Entity) {
        self.frees = self.frees.saturating_add(1);
        self.free_top = self.free_top.max(e.id().saturating_add(1));
    }

    /// Upper bound of the generations this world has handed out for any id: every id that
    /// was free when it was copied starts at `generation_floor`, live ones keep theirs, and
    /// each removal moves one id on by one.
    fn generation_bound(&self) -> u32 {
        let live = self
            .world
            .iter()
            .map(|r| generation_of(r.entity()))
            .max()
            .unwrap_or(1);
        self.generation_floor.max(live).saturating_add(self.frees)
    }

    /// Make sure no object created here from now on gets the id of an object of `other` (an
    /// undo step or Play mode put this copy in its place): ids live in `other` but free here
    /// are moved past both worlds' generations, so handles to `other`'s objects stay dead.
    pub fn retire_ids_of(&mut self, other: &Scene) {
        let mine: std::collections::HashSet<u32> =
            self.world.iter().map(|r| r.entity().id()).collect();
        let generation = self
            .generation_bound()
            .max(other.generation_bound())
            .saturating_add(1);
        let mut any = false;
        for e in other.world.iter().map(|r| r.entity()) {
            if !mine.contains(&e.id()) {
                retire(&mut self.world, e.id(), generation);
                self.free_top = self.free_top.max(e.id().saturating_add(1));
                any = true;
            }
        }
        if any {
            self.generation_floor = self.generation_floor.max(generation.saturating_add(1));
        }
    }

    /// Deep copy of `e` placed right after it, named "Name (1)", "Name (2)"…
    pub fn duplicate(&mut self, e: Entity) -> Entity {
        let parent = self.parent(e);
        let copy = self.copy_subtree(e, parent);
        let name = self.unique_name(&self.name(e), parent);
        self.game_object_mut(copy).name = name;
        let index = self.sibling_index(e) + 1;
        self.detach(copy);
        self.attach(copy, parent, Some(index));
        // A copy is a different object for save games, and for the prefab around it.
        crate::save::fresh_ids_in(self, copy);
        self.forget_copied_prefab_ids(copy);
        copy
    }

    /// Deep copy of `e` appended under `parent` (keeps the name). References between objects
    /// of the copied subtree (a Slider's Fill, …) point at the copies.
    pub fn copy_subtree(&mut self, e: Entity, parent: Option<Entity>) -> Entity {
        let mut map = std::collections::HashMap::new();
        let copy = self.copy_nodes(e, parent, &mut map);
        for new in map.values() {
            file::remap_copied_refs(&mut self.world, *new, &map);
        }
        copy
    }

    fn copy_nodes(
        &mut self,
        e: Entity,
        parent: Option<Entity>,
        map: &mut std::collections::HashMap<Entity, Entity>,
    ) -> Entity {
        let mut b = EntityBuilder::new();
        for info in registry::present(&self.world, e) {
            (info.clone_into)(&self.world, e, &mut b);
        }
        let copy = self.world.spawn(b.build());
        // Fresh links (same scene as the original); children are re-attached below.
        let scene = self.scene_of(e);
        *self.world.get::<&mut Node>(copy).expect("copied Node") = Node {
            scene,
            ..Default::default()
        };
        self.attach(copy, parent, None);
        map.insert(e, copy);
        for c in self.children(e) {
            self.copy_nodes(c, Some(copy), map);
        }
        copy
    }

    /// Depth-first Hierarchy order with depth.
    pub fn walk(&self) -> Vec<(Entity, usize)> {
        let mut out = Vec::with_capacity(self.len());
        fn visit(s: &Scene, e: Entity, depth: usize, out: &mut Vec<(Entity, usize)>) {
            out.push((e, depth));
            // The children list is borrowed, not copied (shared borrows nest).
            if let Ok(node) = s.world.get::<&Node>(e) {
                for &c in &node.children {
                    visit(s, c, depth + 1, out);
                }
            }
        }
        for r in &self.roots {
            visit(self, *r, 0, &mut out);
        }
        out
    }

    /// `root` and the objects under it in Hierarchy order, or every object (`None`): what
    /// [`Scene::walk`] lists, without walking the whole scene and asking each object for its
    /// ancestors (that made everything done per spawned object cost the size of the scene).
    /// Empty when `root` is gone.
    pub fn walk_under(&self, root: Option<Entity>) -> Vec<Entity> {
        match root {
            Some(r) if self.contains(r) => self.subtree(r),
            Some(_) => Vec::new(),
            None => self.walk().into_iter().map(|(e, _)| e).collect(),
        }
    }

    /// Does any object have component `T`? (A query over that component's archetypes: lets
    /// per-frame lists skip walking the whole Hierarchy when nothing has it.)
    pub fn has_any<T: hecs::Component>(&self) -> bool {
        self.world.query::<&T>().iter().next().is_some()
    }

    /// Active itself and all parents active.
    pub fn active_in_hierarchy(&self, e: Entity) -> bool {
        // One entity lookup per level (scripts ask this for every instance, every frame).
        let mut cur = Some(e);
        while let Some(c) = cur {
            let r = self.world.entity(c).expect("scene object has GameObject");
            if !r
                .get::<&GameObject>()
                .expect("scene object has GameObject")
                .active
            {
                return false;
            }
            cur = r.get::<&Node>().and_then(|n| n.parent);
        }
        true
    }

    /// Local Transform and parent of `e`, from one entity lookup.
    fn local_and_parent(&self, e: Entity) -> (Transform, Option<Entity>) {
        let r = self.world.entity(e).expect("scene object has Transform");
        let t = *r.get::<&Transform>().expect("scene object has Transform");
        (t, r.get::<&Node>().and_then(|n| n.parent))
    }

    pub fn world_matrix(&self, e: Entity) -> Mat4 {
        let (t, parent) = self.local_and_parent(e);
        let local = t.local_matrix();
        match parent {
            Some(p) => self.world_matrix(p) * local,
            None => local,
        }
    }

    pub fn world_position(&self, e: Entity) -> Vec3 {
        // The translation column of the world matrix, without building this object's own
        // matrix (a root's world position is its position).
        let (t, parent) = self.local_and_parent(e);
        match parent {
            Some(p) => self.world_matrix(p).transform_point3(t.position),
            None => t.position,
        }
    }

    /// Place `e` at a world-space position (keeps its local rotation/scale).
    pub fn set_world_position(&mut self, e: Entity, p: Vec3) {
        // A root's position is its world position: one look at the object.
        if let Ok((t, node)) = self.world.query_one_mut::<(&mut Transform, &Node)>(e)
            && node.parent.is_none()
        {
            t.position = p;
            return;
        }
        let parent_world = self
            .parent(e)
            .map(|p| self.world_matrix(p))
            .unwrap_or(Mat4::IDENTITY);
        let local = parent_world.inverse().transform_point3(p);
        // Under a parent scaled to zero no local position reaches `p`: stay put rather than
        // become NaN.
        if !local.is_finite() {
            return;
        }
        let mut t = self.transform(e);
        t.position = local;
        self.set_transform(e, t);
    }

    pub fn world_rotation(&self, e: Entity) -> glam::Quat {
        self.world_parts(e).1
    }

    /// World (absolute) scale, rotation and position, like
    /// `world_matrix(e).to_scale_rotation_translation()` but finite when a scale is zero on
    /// some axis (the plain decomposition divides by it: the rotation comes out NaN, and
    /// physics then wrote NaN poses into the Transforms). The rotation is then the product of
    /// the local rotations up the hierarchy.
    pub fn world_parts(&self, e: Entity) -> (Vec3, glam::Quat, Vec3) {
        let m = self.world_matrix(e);
        let (scale, rot, pos) = m.to_scale_rotation_translation();
        if rot.is_finite() && scale.is_finite() && scale.abs().min_element() > 1e-12 {
            return (scale.abs(), rot, pos);
        }
        let columns = Vec3::new(
            m.x_axis.truncate().length(),
            m.y_axis.truncate().length(),
            m.z_axis.truncate().length(),
        );
        (columns, self.chained_rotation(e), m.w_axis.truncate())
    }

    /// Product of the local rotations from the root down to `e`.
    fn chained_rotation(&self, e: Entity) -> glam::Quat {
        let local = self.transform(e).rotation;
        match self.parent(e) {
            Some(p) => (self.chained_rotation(p) * local).normalize(),
            None => local,
        }
    }

    /// Set the world-space rotation (keeps position and scale).
    pub fn set_world_rotation(&mut self, e: Entity, q: glam::Quat) {
        if let Ok((t, node)) = self.world.query_one_mut::<(&mut Transform, &Node)>(e)
            && node.parent.is_none()
        {
            t.set_rotation(q);
            return;
        }
        let parent = self
            .parent(e)
            .map(|p| self.world_rotation(p))
            .unwrap_or_default();
        let mut t = self.transform(e);
        t.set_rotation(parent.inverse() * q);
        self.set_transform(e, t);
    }

    /// "Cube", then "Cube (1)", "Cube (2)"… unique among the siblings under `parent` (the
    /// smallest free number). One pass over the siblings' names, borrowed: it was a list of
    /// copied names searched once per candidate number, so spawning n objects under one parent
    /// cost O(n³) (10,000 scripted objects took minutes to set up).
    pub fn unique_name(&self, base: &str, parent: Option<Entity>) -> String {
        let base = strip_number_suffix(base);
        let mut base_taken = false;
        let mut used: Vec<bool> = Vec::new();
        let mut check = |name: &str| {
            if name == base {
                base_taken = true;
            } else if let Some(n) = name
                .strip_prefix(base)
                .and_then(|rest| rest.strip_prefix(" ("))
                .and_then(|rest| rest.strip_suffix(')'))
                .filter(|d| {
                    // Only the exact form `format!("{base} ({n})")` writes.
                    !d.is_empty() && !d.starts_with('0') && d.bytes().all(|b| b.is_ascii_digit())
                })
                .and_then(|d| d.parse::<usize>().ok())
            {
                if used.len() <= n {
                    used.resize(n + 1, false);
                }
                used[n] = true;
            }
        };
        let siblings: &[Entity] = match parent {
            Some(p) => match self.world.get::<&Node>(p) {
                Ok(node) => {
                    for &c in &node.children {
                        if let Ok(go) = self.world.get::<&GameObject>(c) {
                            check(&go.name);
                        }
                    }
                    &[]
                }
                Err(_) => &[],
            },
            None => &self.roots,
        };
        for &c in siblings {
            if let Ok(go) = self.world.get::<&GameObject>(c) {
                check(&go.name);
            }
        }
        if !base_taken {
            return base.to_owned();
        }
        let n = (1..).find(|n| used.get(*n) != Some(&true)).unwrap_or(1);
        format!("{base} ({n})")
    }

    pub fn find_by_name(&self, name: &str) -> Option<Entity> {
        self.walk()
            .into_iter()
            .map(|(e, _)| e)
            .find(|e| self.game_object(*e).name == name)
    }
}

fn strip_number_suffix(name: &str) -> &str {
    if let Some(i) = name.rfind(" (")
        && name.ends_with(')')
        && name[i + 2..name.len() - 1]
            .chars()
            .all(|c| c.is_ascii_digit())
    {
        return &name[..i];
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(s: &Scene, list: &[Entity]) -> Vec<String> {
        list.iter().map(|e| s.name(*e)).collect()
    }

    #[test]
    fn default_scene_has_camera_and_light() {
        let s = Scene::default_3d("SampleScene");
        assert_eq!(names(&s, s.roots()), ["Main Camera", "Directional Light"]);
        let cam = s.roots()[0];
        assert_eq!(
            s.component_names(cam),
            ["Transform", "Camera", "Audio Listener"]
        );
    }

    #[test]
    fn unique_names_follow_numbering() {
        let mut s = Scene::new("t");
        let a = s.spawn("Cube", None);
        s.spawn("Cube", None);
        let d = s.duplicate(a);
        assert_eq!(names(&s, s.roots()), ["Cube", "Cube (2)", "Cube (1)"]);
        assert_eq!(
            s.sibling_index(d),
            1,
            "duplicate goes right after the original"
        );
    }

    /// The smallest free number, counting only names in the exact "Base (n)" form, under a
    /// parent as among the roots.
    #[test]
    fn unique_names_take_the_smallest_free_number() {
        let mut s = Scene::new("t");
        let parent = s.spawn("Parent", None);
        for under in [None, Some(parent)] {
            for n in [
                "Cube",
                "Cube (1)",
                "Cube (01)",
                "Cube (3)",
                "Cube (x)",
                "Cubes (2)",
            ] {
                let e = s.spawn("tmp", under);
                s.world.get::<&mut GameObject>(e).unwrap().name = n.to_owned();
            }
            assert_eq!(s.unique_name("Cube", under), "Cube (2)");
            assert_eq!(s.unique_name("Cube (7)", under), "Cube (2)");
            assert_eq!(s.unique_name("Sphere", under), "Sphere");
            s.spawn("Cube", under);
            assert_eq!(s.unique_name("Cube", under), "Cube (4)");
        }
    }

    #[test]
    fn reparent_keeps_world_position_and_rejects_cycles() {
        let mut s = Scene::new("t");
        let parent = s.spawn("Parent", None);
        s.set_transform(
            parent,
            Transform {
                position: Vec3::new(5.0, 0.0, 0.0),
                scale: Vec3::splat(2.0),
                ..Default::default()
            }
            .with_euler(Vec3::new(0.0, 90.0, 0.0)),
        );
        let child = s.spawn("Child", None);
        s.set_transform(child, Transform::from_position(Vec3::new(1.0, 2.0, 3.0)));

        assert!(s.set_parent(child, Some(parent), None, true));
        assert_eq!(s.parent(child), Some(parent));
        assert!((s.world_position(child) - Vec3::new(1.0, 2.0, 3.0)).length() < 1e-4);
        assert!(
            !s.set_parent(parent, Some(child), None, true),
            "cycle must be rejected"
        );
        assert_eq!(names(&s, s.roots()), ["Parent"]);
    }

    #[test]
    fn reorder_within_same_parent() {
        let mut s = Scene::new("t");
        let a = s.spawn("A", None);
        s.spawn("B", None);
        s.spawn("C", None);
        s.set_parent(a, None, Some(3), false);
        assert_eq!(names(&s, s.roots()), ["B", "C", "A"]);
        s.set_parent(a, None, Some(0), false);
        assert_eq!(names(&s, s.roots()), ["A", "B", "C"]);
    }

    #[test]
    fn duplicate_and_despawn_are_deep() {
        let mut s = Scene::new("t");
        let a = s.spawn("A", None);
        let b = s.spawn("B", Some(a));
        s.spawn("C", Some(b));
        let copy = s.duplicate(a);
        assert_eq!(s.len(), 6);
        assert_eq!(names(&s, &s.children(copy)), ["B"]);
        assert_ne!(s.children(copy)[0], b, "children are new objects");
        s.despawn(a);
        assert_eq!(s.len(), 3);
        assert_eq!(names(&s, s.roots()), ["A (1)"]);
    }

    #[test]
    fn clone_is_independent_snapshot() {
        let mut s = Scene::default_3d("t");
        let snap = s.clone();
        let cam = s.roots()[0];
        s.game_object_mut(cam).name = "Changed".into();
        s.spawn("New", None);
        assert_eq!(snap.name(cam), "Main Camera");
        assert_eq!(snap.len(), 2);
        assert_eq!(
            snap.component_names(cam),
            ["Transform", "Camera", "Audio Listener"]
        );
    }

    #[test]
    fn inactive_parent_hides_children() {
        let mut s = Scene::new("t");
        let a = s.spawn("A", None);
        let b = s.spawn("B", Some(a));
        assert!(s.active_in_hierarchy(b));
        s.game_object_mut(a).active = false;
        assert!(!s.active_in_hierarchy(b));
    }

    #[test]
    fn components_add_remove_and_order() {
        let mut s = Scene::new("t");
        let e = s.spawn("E", None);
        assert!(s.add_by_name(e, "Light"));
        assert!(s.add_by_name(e, "Camera"));
        assert!(!s.add_by_name(e, "Camera"), "no duplicates");
        s.move_component(e, "Camera", -1);
        assert_eq!(s.component_names(e), ["Transform", "Camera", "Light"]);
        s.move_component(e, "Camera", -1);
        assert_eq!(
            s.component_names(e)[0],
            "Transform",
            "Transform stays first"
        );
        assert!(!s.remove_by_name(e, "Transform"));
        assert!(s.remove_by_name(e, "Light"));
        assert_eq!(s.component_names(e), ["Transform", "Camera"]);
    }

    /// A component listed twice in the order (a stale entry, then added again) shows once.
    #[test]
    fn component_order_never_lists_a_component_twice() {
        let mut s = Scene::new("t");
        let e = s.spawn("E", None);
        assert!(s.add_by_name(e, "Light"));
        // Removed behind the order's back: the name stays listed.
        s.world.remove_one::<Light>(e).unwrap();
        assert!(s.add_by_name(e, "Light"));
        assert_eq!(s.game_object(e).component_order, ["Transform", "Light"]);
        // A file that already holds the duplicate lists it once.
        s.game_object_mut(e).component_order.push("Light".into());
        assert_eq!(s.component_names(e), ["Transform", "Light"]);
    }
}
