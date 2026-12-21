//! Physics while playing (rapier). Built from the scene when Play starts, stepped at a fixed rate.
//!
//! Objects with a Rigidbody become dynamic (or kinematic) bodies; colliders attach to the nearest
//! Rigidbody on themselves or a parent, otherwise they are static. Collider sizes include the
//! object's world scale. Character Controllers are kinematic capsules moved by scripts; joints
//! connect bodies to each other or to the world. Submodules: `colliders` (shapes and layers),
//! `joints` (with break forces), `material` (Physics Material assets), `character`, `queries`
//! (raycasts and overlaps), `layers`, `vehicles` (Wheel Colliders), `ragdoll` (the Ragdoll
//! Wizard and switching ragdolls on and off), `cloth` (XPBD cloth on the background pool) and
//! `debug` (the Scene view's Physics Debug lines).

mod character;
pub mod cloth;
mod colliders;
mod contact_info;
mod convert;
pub mod debug;
mod extras;
mod follow;
mod joints;
pub mod layers;
mod live_edit;
pub mod material;
mod queries;
pub mod ragdoll;
pub mod shape_cache;
mod vehicles;

use std::collections::{HashMap, HashSet};

use glam::{Mat4, Quat, Vec3};
use hecs::Entity;
use rapier3d::prelude as rp;

use crate::scene::{CharacterController, Interpolation, Rigidbody, Scene};
use crate::settings::PhysicsSettings;
use convert::{gv, parts, pose, rv};

pub use character::{ControllerHit, slope_scaled, tobler_factor};
pub use contact_info::{CollisionInfo, ContactPoint3D, MAX_CONTACT_POINTS};
pub use joints::{JointBreak, joint_basis};
pub use layers::{ALL_LAYERS, DEFAULT_RAYCAST_LAYERS, LAYERS};
pub use queries::{MAX_CAST_HITS, QueryShape, RaycastHit};
pub use vehicles::world_pose_of as wheel_world_pose;

struct Body {
    handle: rp::RigidBodyHandle,
    kinematic: bool,
    /// Rigidbody ▸ Interpolate: draw between `prev` and the current pose.
    interpolate: bool,
    prev: (Vec3, Quat),
}

/// A collision or trigger contact between two objects' colliders.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Contact {
    pub a: Entity,
    pub b: Entity,
    /// true = began touching, false = stopped.
    pub started: bool,
    /// One of the colliders is a trigger.
    pub trigger: bool,
}

/// Collects rapier collision events during a step.
#[derive(Default)]
struct EventLog(std::sync::Mutex<Vec<rp::CollisionEvent>>);

impl rp::EventHandler for EventLog {
    fn handle_collision_event(
        &self,
        _bodies: &rp::RigidBodySet,
        _colliders: &rp::ColliderSet,
        event: rp::CollisionEvent,
        _contact_pair: Option<&rp::ContactPair>,
    ) {
        if let Ok(mut v) = self.0.lock() {
            v.push(event);
        }
    }

    fn handle_contact_force_event(
        &self,
        _dt: rp::Real,
        _bodies: &rp::RigidBodySet,
        _colliders: &rp::ColliderSet,
        _contact_pair: &rp::ContactPair,
        _total_force_magnitude: rp::Real,
    ) {
    }

    fn handle_soft_body_tear_event(
        &self,
        _bodies: &rp::SoftBodySet,
        _event: &rp::SoftBodyTearEvent,
    ) {
    }
}

pub struct Physics {
    world: rp::PhysicsWorld,
    bodies: HashMap<Entity, Body>,
    /// Which object each collider belongs to.
    colliders: HashMap<rp::ColliderHandle, Entity>,
    /// The colliders of each object (`colliders` the other way round): an object that goes
    /// takes its own with it without a walk over every collider of the world.
    colliders_of: HashMap<Entity, Vec<rp::ColliderHandle>>,
    accumulator: f32,
    pub fixed_dt: f32,
    /// Upper bound of fixed steps per frame, so a slow frame can't spiral.
    pub max_steps: u32,
    /// Problems found while building (shown in the Console).
    pub warnings: Vec<String>,
    settings: PhysicsSettings,
    /// Fixed body for joints without a connected body (created on first use).
    world_anchor: Option<rp::RigidBodyHandle>,
    springs: Vec<joints::Spring>,
    controllers: HashMap<Entity, character::Controller>,
    controller_hits: Vec<ControllerHit>,
    /// Contacts found while building, reported by the next step.
    pending: Vec<rp::CollisionEvent>,
    wheels: Vec<vehicles::Wheel>,
    /// Rapier joints with their break limits, projection and soft limits.
    joints: Vec<joints::JointRecord>,
    /// Joints broken since the script host last asked.
    joint_breaks: Vec<JointBreak>,
    /// Colliders with a Physics Material (static / dynamic friction picked per contact).
    materials: HashMap<rp::ColliderHandle, material::PhysicsMaterial>,
    /// Loaded Physics Material assets by path (`None` = missing).
    material_assets: HashMap<String, Option<material::PhysicsMaterial>>,
    ragdolls: ragdoll::Ragdolls,
    cloth: cloth::ClothSystem,
    /// Profiler ▸ Physics ▸ Triggers: (sensor count, collider count it was taken at, frames
    /// since). Counting walks every collider (a forest's ~100 000 tree trunks: ~2 ms), so it
    /// is taken again when the collider count changes, or once a second.
    trigger_count: std::sync::Mutex<(usize, usize, u32)>,
    /// Objects with a body or colliders in the world: each step checks they are still active.
    owners: HashSet<Entity>,
    /// Objects left out because they were inactive, in the order they came: each step checks
    /// whether one was switched on (`SetActive`, Timeline, an animated Active property).
    dormant: Vec<Entity>,
    dormant_set: HashSet<Entity>,
    /// `Scene::activity` when `sync_active` last looked (`None`: never).
    activity_seen: Option<u64>,
    /// Colliders of objects switched off in this step, with their objects: rapier reports
    /// their contacts as stopped, and the step turns those into exits (OnTriggerExit /
    /// OnCollisionExit) instead of dropping them.
    departed: HashMap<rp::ColliderHandle, Entity>,
    /// Colliders without a body of their own (static ones, and ones on children of a body)
    /// that follow their object's Transform when a script, Animator or Timeline moves it.
    followers: HashMap<Entity, follow::Follower>,
    /// Velocities of the moving bodies before the last step (`collision_info`).
    before: HashMap<rp::RigidBodyHandle, Vec3>,
    /// Keep `before` (some script reads collision details; costs a look at every moving
    /// body per step, so it is off otherwise and relative velocities are the current ones).
    pub track_impacts: bool,
    /// Object pairs whose colliders ignore each other (`Physics.IgnoreCollision`).
    ignored: HashSet<(Entity, Entity)>,
}

/// Frames between full recounts of the Profiler's trigger counter (see `Physics::trigger_count`).
const TRIGGER_RECOUNT_FRAMES: u32 = 60;

/// Smallest world scale a collider is built with (a zero scale made degenerate shapes).
const MIN_SCALE: f32 = 1e-3;

/// Largest world scale a collider is built with, and the farthest world position a body is
/// placed at: a damaged scene (scale 1e30, a rotation of length 1e30) made shapes and bounds
/// overflow to infinity, and rapier / parry panicked on the NaNs that followed.
const MAX_SCALE: f32 = 1e5;
const MAX_POSITION: f32 = 1e9;
/// Largest size of one collider shape along an axis (metres).
pub(super) const MAX_EXTENT: f32 = 1e6;

/// Rigid (unscaled) world pose and world scale of an object (finite with a zero scale, and
/// finite and bounded for any input).
fn world_pose(scene: &Scene, e: Entity) -> (Vec3, Quat, Vec3) {
    let (scale, rot, pos) = scene.world_parts(e);
    let scale = if scale.is_finite() {
        scale.clamp(Vec3::splat(MIN_SCALE), Vec3::splat(MAX_SCALE))
    } else {
        Vec3::ONE
    };
    let rot = glam::Vec4::from(rot)
        .try_normalize()
        .map_or(Quat::IDENTITY, Quat::from_vec4);
    let pos = if pos.is_finite() {
        pos.clamp(Vec3::splat(-MAX_POSITION), Vec3::splat(MAX_POSITION))
    } else {
        Vec3::ZERO
    };
    (pos, rot, scale)
}

/// The mirror a negative world scale adds: `world_pose` keeps the scale's size only, and the
/// rotation it returns is a proper one, so a mirrored object's offsets (collider centres,
/// mesh points) need this sign. Same axis as glam's decomposition (x when mirrored).
fn world_mirror(scene: &Scene, e: Entity) -> Vec3 {
    if scene.world_matrix(e).determinant() < 0.0 {
        Vec3::new(-1.0, 1.0, 1.0)
    } else {
        Vec3::ONE
    }
}

impl Physics {
    /// Build with default settings and the given gravity.
    pub fn build(scene: &Scene, gravity: Vec3) -> Self {
        let settings = PhysicsSettings {
            gravity,
            ..Default::default()
        };
        Self::build_with(scene, &settings)
    }

    /// Build from the scene using Project Settings ▸ Physics.
    pub fn build_with(scene: &Scene, settings: &PhysicsSettings) -> Self {
        let mut world = rp::PhysicsWorld::new();
        world.gravity = rv(settings.gravity);
        world.integration_parameters.dt = settings.fixed_timestep;
        let mut physics = Self {
            world,
            bodies: HashMap::new(),
            colliders: HashMap::new(),
            colliders_of: HashMap::new(),
            accumulator: 0.0,
            fixed_dt: settings.fixed_timestep,
            max_steps: settings.max_steps_per_frame,
            warnings: Vec::new(),
            settings: settings.clone(),
            world_anchor: None,
            springs: Vec::new(),
            controllers: HashMap::new(),
            controller_hits: Vec::new(),
            pending: Vec::new(),
            wheels: Vec::new(),
            joints: Vec::new(),
            joint_breaks: Vec::new(),
            materials: HashMap::new(),
            material_assets: HashMap::new(),
            ragdolls: ragdoll::Ragdolls::default(),
            cloth: cloth::ClothSystem::default(),
            trigger_count: std::sync::Mutex::new((0, usize::MAX, 0)),
            owners: HashSet::new(),
            dormant: Vec::new(),
            dormant_set: HashSet::new(),
            activity_seen: None,
            departed: HashMap::new(),
            followers: HashMap::new(),
            before: HashMap::new(),
            track_impacts: false,
            ignored: HashSet::new(),
        };
        let objects: Vec<Entity> = scene.walk().into_iter().map(|(e, _)| e).collect();
        physics.add_objects(scene, &objects);
        physics
    }

    /// Add bodies and colliders for `root` and its children (objects created while playing).
    pub fn add_subtree(&mut self, scene: &Scene, root: Entity) {
        self.add_subtrees(scene, &[root]);
    }

    /// [`Physics::add_subtree`] for several roots at once (one broad-phase update for all).
    pub fn add_subtrees(&mut self, scene: &Scene, roots: &[Entity]) {
        let objects: Vec<Entity> = roots.iter().flat_map(|r| scene.subtree(*r)).collect();
        if !objects.is_empty() {
            self.add_objects(scene, &objects);
        }
    }

    /// [`Physics::add_subtrees`] without the zero-length step: the new bodies join the broad
    /// phase in the next real step (World Partition objects, which arrive away from the player;
    /// the streaming budget then doesn't pay a whole-world broad-phase pass per frame).
    pub fn add_subtrees_deferred(&mut self, scene: &Scene, roots: &[Entity]) {
        let objects: Vec<Entity> = roots.iter().flat_map(|r| scene.subtree(*r)).collect();
        if !objects.is_empty() {
            self.add_objects_with(scene, &objects, false);
        }
    }

    /// Bodies, colliders and joints for the active objects in `objects` (Hierarchy order).
    fn add_objects(&mut self, scene: &Scene, objects: &[Entity]) {
        self.add_objects_with(scene, objects, true);
    }

    fn add_objects_with(&mut self, scene: &Scene, objects: &[Entity], register: bool) {
        let mut active = Vec::with_capacity(objects.len());
        for &e in objects {
            if scene.active_in_hierarchy(e) {
                self.dormant_set.remove(&e);
                active.push(e);
            } else if self.dormant_set.insert(e) {
                self.dormant.push(e);
            }
        }
        let objects = active;
        for &e in &objects {
            self.add_body(scene, e);
        }
        {
            crate::profile_scope!("Physics.AddColliders");
            self.add_colliders(scene, &objects);
        }
        self.add_joints(scene, &objects);
        self.add_wheels(scene, &objects);
        self.add_ragdolls(scene, &objects);
        self.cloth.add(scene, &objects);
        if !register {
            return;
        }
        // A zero-length step registers the new bodies and fills the broad phase, so queries
        // work before the first real step; contacts found now are reported by that step.
        crate::profile_scope!("Physics.RegisterStep");
        let dt = self.world.integration_parameters.dt;
        self.world.integration_parameters.dt = 0.0;
        let events = EventLog::default();
        self.world.step_with_events(&(), &events);
        self.world.integration_parameters.dt = dt;
        self.pending
            .extend(events.0.into_inner().unwrap_or_default());
    }

    /// A body for an object with a Rigidbody or a Character Controller.
    fn add_body(&mut self, scene: &Scene, e: Entity) {
        let w = &scene.world;
        let rb = w.get::<&Rigidbody>(e).ok().map(|r| (*r).clone());
        if let Ok(cc) = w.get::<&CharacterController>(e).map(|c| (*c).clone()) {
            if rb.is_some() {
                self.warnings.push(format!(
                    "'{}': a Character Controller ignores the object's Rigidbody.",
                    scene.name(e)
                ));
            }
            self.add_controller(scene, e, cc);
            return;
        }
        let Some(rb) = rb else { return };
        let (pos, rot, _) = world_pose(scene, e);
        let builder = if rb.is_kinematic {
            rp::RigidBodyBuilder::kinematic_position_based()
        } else {
            rp::RigidBodyBuilder::dynamic()
        };
        let body = builder
            .pose(pose(pos, rot))
            .linear_damping(rb.drag)
            .angular_damping(rb.angular_drag)
            .gravity_scale(if rb.use_gravity { 1.0 } else { 0.0 })
            .locked_axes(locked_axes(&rb))
            .ccd_enabled(rb.continuous)
            .additional_mass(rb.mass.max(1e-4))
            .user_data(body_tag(e))
            .build();
        let handle = self.world.insert_body(body);
        self.owners.insert(e);
        self.bodies.insert(
            e,
            Body {
                handle,
                kinematic: rb.is_kinematic,
                interpolate: rb.interpolation == Interpolation::Interpolate,
                prev: (pos, rot),
            },
        );
    }

    /// Advance by `dt` seconds of game time in fixed steps, then write dynamic poses back.
    pub fn update(&mut self, scene: &mut Scene, dt: f32) {
        for _ in 0..self.steps_due(dt) {
            self.step(scene);
        }
        self.sync_out(scene);
    }

    /// Add `dt` to the accumulator and return how many fixed steps to run now.
    pub fn steps_due(&mut self, dt: f32) -> u32 {
        self.accumulator += dt;
        let steps = (self.accumulator / self.fixed_dt).floor() as u32;
        self.accumulator -= steps as f32 * self.fixed_dt;
        if steps > self.max_steps {
            self.accumulator = 0.0;
        }
        steps.min(self.max_steps)
    }

    pub fn gravity(&self) -> Vec3 {
        gv(self.world.gravity)
    }

    /// Change the world's gravity while playing (`Physics.gravity` in Lua). Sleeping bodies
    /// wake up so they feel it.
    pub fn set_gravity(&mut self, gravity: Vec3) {
        self.world.gravity = rv(gravity);
        for (_, b) in self.world.bodies.iter_mut() {
            if b.is_dynamic() {
                b.wake_up(true);
            }
        }
    }

    /// Change a body's mass while playing (`Rigidbody.mass` in Lua; colliders carry no mass).
    pub fn set_mass(&mut self, e: Entity, mass: f32) {
        if let Some(b) = self.body_mut(e) {
            b.set_additional_mass(mass.max(1e-4), true);
        }
    }

    /// Project Settings ▸ Physics this world was built with.
    pub fn settings(&self) -> &PhysicsSettings {
        &self.settings
    }

    /// Project Settings ▸ Physics ▸ Real-World Scale (`Physics.realWorldScale` in scripts).
    pub fn real_world_scale(&self) -> bool {
        self.settings.real_world_scale
    }

    /// Switch Real-World Scale on the live world (the Scene view toggle in Play mode, scripts).
    pub fn set_real_world_scale(&mut self, on: bool) {
        self.settings.real_world_scale = on;
    }

    /// The Profiler's Physics module counters for this frame (`steps` fixed steps ran).
    pub fn report_profiler(&self, steps: u32) {
        use crate::profiler::{Counter, set_counter};
        let w = &self.world;
        let (mut active, mut sleeping, mut kinematic, mut fixed) = (0, 0, 0, 0);
        for (_, b) in w.bodies.iter() {
            if b.is_kinematic() {
                kinematic += 1;
            } else if !b.is_dynamic() {
                fixed += 1;
            } else if b.is_sleeping() {
                sleeping += 1;
            } else {
                active += 1;
            }
        }
        let triggers = {
            let mut t = self.trigger_count.lock().unwrap_or_else(|e| e.into_inner());
            t.2 += 1;
            if t.1 != w.colliders.len() || t.2 >= TRIGGER_RECOUNT_FRAMES {
                t.0 = w.colliders.iter().filter(|(_, c)| c.is_sensor()).count();
                t.1 = w.colliders.len();
                t.2 = 0;
            }
            t.0
        };
        let contacts = w
            .narrow_phase
            .contact_pairs()
            .filter(|p| p.has_any_active_contact())
            .count();
        let joints = w.impulse_joints.len() + w.multibody_joints.iter().count();
        for (c, v) in [
            (Counter::PhysicsSteps, steps as usize),
            (Counter::PhysicsBodies, w.bodies.len()),
            (Counter::PhysicsActiveBodies, active),
            (Counter::PhysicsSleepingBodies, sleeping),
            (Counter::PhysicsKinematicBodies, kinematic),
            (Counter::PhysicsStaticBodies, fixed),
            (Counter::PhysicsColliders, w.colliders.len()),
            (Counter::PhysicsTriggers, triggers),
            (Counter::PhysicsContacts, contacts),
            (Counter::PhysicsJoints, joints),
            (Counter::PhysicsCharacterControllers, self.controllers.len()),
        ] {
            set_counter(c, v as f32);
        }
    }

    /// One fixed step; returns the contacts that began or ended.
    pub fn step(&mut self, scene: &Scene) -> Vec<Contact> {
        self.sync_active(scene);
        self.push_kinematic(scene);
        self.follow_transforms(scene);
        self.apply_springs();
        let dt = self.world.integration_parameters.dt;
        self.apply_wheels(scene, dt);
        // Floaters on water surfaces.
        crate::water::buoyancy::apply(self, scene, dt);
        for b in self.bodies.values_mut().filter(|b| b.interpolate) {
            if let Some(body) = self.world.bodies.get(b.handle) {
                b.prev = parts(body.position());
            }
        }
        self.remember_velocities();
        let events = EventLog::default();
        let hooks = material::MaterialHooks {
            materials: &self.materials,
            ignored: &self.ignored,
            owners: &self.colliders,
        };
        self.world.step_with_events(&hooks, &events);
        self.check_breaks();
        self.project_joints();
        let mut raw = std::mem::take(&mut self.pending);
        raw.extend(events.0.into_inner().unwrap_or_default());
        let contacts = raw
            .into_iter()
            .filter_map(|ev| {
                let (h1, h2, started) = match ev {
                    rp::CollisionEvent::Started(a, b, _) => (a, b, true),
                    rp::CollisionEvent::Stopped(a, b, _) => (a, b, false),
                };
                let owner = |h| self.colliders.get(&h).or_else(|| self.departed.get(&h));
                Some(Contact {
                    a: *owner(h1)?,
                    b: *owner(h2)?,
                    started,
                    trigger: ev.sensor(),
                })
            })
            .collect::<Vec<_>>();
        self.departed.clear();
        contacts
    }

    /// Dynamic bodies drive their Transform (interpolated ones are blended between steps).
    pub fn sync_out(&self, scene: &mut Scene) {
        let alpha = (self.accumulator / self.fixed_dt).clamp(0.0, 1.0);
        for (e, b) in &self.bodies {
            if b.kinematic || !scene.contains(*e) || self.ragdolls.is_bone(*e) {
                continue;
            }
            let Some(body) = self.world.bodies.get(b.handle) else {
                continue;
            };
            let (mut p, mut r) = parts(body.position());
            if b.interpolate {
                p = b.prev.0.lerp(p, alpha);
                r = b.prev.1.slerp(r, alpha);
            }
            // A root that is already there (a body at rest): nothing to write, and no
            // Euler angles to work out for the Inspector.
            if let Ok((t, node)) = scene
                .world
                .query_one_mut::<(&crate::scene::Transform, &crate::scene::Node)>(*e)
                && node.parent.is_none()
                && t.position == p
                && t.rotation == r.normalize()
            {
                continue;
            }
            scene.set_world_position(*e, p);
            scene.set_world_rotation(*e, r);
        }
        self.sync_wheels(scene);
        // Ragdoll bones parent each other: written parents first.
        self.pose_ragdolls(scene);
    }

    fn body_mut(&mut self, e: Entity) -> Option<&mut rp::RigidBody> {
        let h = self.bodies.get(&e)?.handle;
        self.world.bodies.get_mut(h)
    }

    fn body(&self, e: Entity) -> Option<&rp::RigidBody> {
        self.world.bodies.get(self.bodies.get(&e)?.handle)
    }

    pub fn has_body(&self, e: Entity) -> bool {
        self.bodies.contains_key(&e)
    }

    pub fn velocity(&self, e: Entity) -> Option<Vec3> {
        self.body(e).map(|b| gv(b.linvel()))
    }

    pub fn set_velocity(&mut self, e: Entity, v: Vec3) {
        if let Some(b) = self.body_mut(e) {
            b.set_linvel(rv(v), true);
        }
    }

    pub fn angular_velocity(&self, e: Entity) -> Option<Vec3> {
        self.body(e).map(|b| gv(b.angvel()))
    }

    pub fn set_angular_velocity(&mut self, e: Entity, v: Vec3) {
        if let Some(b) = self.body_mut(e) {
            b.set_angvel(rv(v), true);
        }
    }

    pub fn mass(&self, e: Entity) -> Option<f32> {
        self.body(e).map(|b| b.mass())
    }

    /// The body's pose in the physics world (Rigidbody.position / rotation).
    pub fn body_pose(&self, e: Entity) -> Option<(Vec3, Quat)> {
        self.body(e).map(|b| parts(b.position()))
    }

    pub fn apply_impulse(&mut self, e: Entity, impulse: Vec3) {
        if let Some(b) = self.body_mut(e) {
            b.apply_impulse(rv(impulse), true);
        }
    }

    /// Impulse at a world point (also turns the body).
    pub fn apply_impulse_at_point(&mut self, e: Entity, impulse: Vec3, point: Vec3) {
        if let Some(b) = self.body_mut(e) {
            b.apply_impulse_at_point(rv(impulse), rv(point), true);
        }
    }

    pub fn apply_torque_impulse(&mut self, e: Entity, impulse: Vec3) {
        if let Some(b) = self.body_mut(e) {
            b.apply_torque_impulse(rv(impulse), true);
        }
    }

    /// Move a body to a pose immediately (script set its Transform).
    pub fn teleport(&mut self, e: Entity, position: Vec3, rotation: Quat) {
        let Some(b) = self.bodies.get_mut(&e) else {
            return;
        };
        b.prev = (position, rotation);
        let kinematic = b.kinematic;
        if let Some(body) = self.world.bodies.get_mut(b.handle) {
            if kinematic {
                body.set_next_kinematic_position(pose(position, rotation));
            } else {
                body.set_position(pose(position, rotation), true);
            }
        }
    }

    /// A script moved `e`: the dynamic bodies of objects under it go along (a moved parent
    /// left its Rigidbody children behind, and they snapped back). Kinematic ones follow their
    /// Transform at the next step anyway.
    pub fn teleport_children(&mut self, scene: &Scene, e: Entity) {
        if !self.bodies.values().any(|b| !b.kinematic) {
            return;
        }
        let mut stack: Vec<Entity> = match scene.world.get::<&crate::scene::Node>(e) {
            Ok(n) if !n.children.is_empty() => n.children.clone(),
            _ => return,
        };
        while let Some(x) = stack.pop() {
            if self.bodies.get(&x).is_some_and(|b| !b.kinematic) {
                let (p, r, _) = world_pose(scene, x);
                self.teleport(x, p, r);
            }
            if let Ok(n) = scene.world.get::<&crate::scene::Node>(x) {
                stack.extend(n.children.iter().copied());
            }
        }
    }

    /// Rigidbody.MovePosition / MoveRotation: kinematic bodies sweep there during the next
    /// step (pushing what they meet), dynamic ones are placed there. The Transform follows.
    pub fn move_body(&mut self, scene: &mut Scene, e: Entity, position: Vec3, rotation: Quat) {
        if !self.has_body(e) || !scene.contains(e) {
            return;
        }
        scene.set_world_position(e, position);
        scene.set_world_rotation(e, rotation);
        self.teleport(e, position, rotation);
    }

    /// Rigidbody.isKinematic changed by a script.
    pub fn set_kinematic(&mut self, e: Entity, kinematic: bool) {
        let Some(b) = self.bodies.get_mut(&e) else {
            return;
        };
        b.kinematic = kinematic;
        if let Some(body) = self.world.bodies.get_mut(b.handle) {
            body.set_body_type(
                if kinematic {
                    rp::RigidBodyType::KinematicPositionBased
                } else {
                    rp::RigidBodyType::Dynamic
                },
                true,
            );
        }
    }

    /// Rigidbody.useGravity changed by a script.
    pub fn set_use_gravity(&mut self, e: Entity, on: bool) {
        if let Some(b) = self.body_mut(e) {
            b.set_gravity_scale(if on { 1.0 } else { 0.0 }, true);
        }
    }

    /// Remove an object's body and colliders (Destroy).
    pub fn remove(&mut self, e: Entity) {
        let owned = self.owners.remove(&e);
        if let Some(b) = self.bodies.remove(&e) {
            // The body takes its colliders with it: its own and those of objects under it.
            let attached: Vec<rp::ColliderHandle> = self
                .world
                .bodies
                .get(b.handle)
                .map(|body| body.colliders().to_vec())
                .unwrap_or_default();
            self.world.remove_body_with_colliders(b.handle, true);
            for h in attached {
                self.forget_collider(h);
            }
        }
        self.controllers.remove(&e);
        self.cloth.remove(e);
        self.remove_springs(e);
        self.remove_wheels(e);
        self.ragdolls.forget(e);
        self.followers.remove(&e);
        if !self.ignored.is_empty() {
            self.ignored.retain(|(a, b)| *a != e && *b != e);
        }
        if !owned {
            return;
        }
        // Its colliders on a body further up, or on none.
        for h in self.colliders_of.remove(&e).unwrap_or_default() {
            self.world.remove_collider(h);
            self.colliders.remove(&h);
            self.materials.remove(&h);
        }
    }

    /// Collider `h` left the world with its body.
    fn forget_collider(&mut self, h: rp::ColliderHandle) {
        self.materials.remove(&h);
        let owner = self.colliders.remove(&h);
        if let Some(owner) = owner {
            self.forget_follower(owner, h);
        }
        if let Some(owner) = owner
            && let Some(list) = self.colliders_of.get_mut(&owner)
        {
            list.retain(|x| *x != h);
            if list.is_empty() {
                self.colliders_of.remove(&owner);
            }
        }
    }

    /// Objects switched off since the last step leave the world (with everything under the
    /// object that was switched off); objects switched on join it, like objects created while
    /// playing. Inactive objects were left out when the world was built, but scripts
    /// (`SetActive`), Timeline activation tracks and animated Active properties switch objects
    /// while playing: a switched-off floor held boxes up and its triggers kept firing, and a
    /// switched-on Rigidbody hung in the air.
    pub fn sync_active(&mut self, scene: &Scene) {
        let now = scene.activity();
        let seen = self.activity_seen.replace(now);
        if seen == Some(now) {
            return;
        }
        // Only under the objects changed since the last look (one object switched on and off
        // every frame walked every body of a big scene); everything when that isn't known.
        let scope = seen.and_then(|s| scene.activity_scope(s));
        let off: Vec<Entity> = match &scope {
            Some(near) => near
                .iter()
                .copied()
                .filter(|e| self.owners.contains(e))
                .filter(|e| !scene.contains(*e) || !scene.active_in_hierarchy(*e))
                .collect(),
            None => self
                .owners
                .iter()
                .copied()
                .filter(|e| !scene.contains(*e) || !scene.active_in_hierarchy(*e))
                .collect(),
        };
        for e in off {
            // Already gone with a switched-off object above it.
            if !self.owners.contains(&e) {
                continue;
            }
            if !scene.contains(e) {
                self.remove(e);
                continue;
            }
            // The highest switched-off object: everything under it is inactive now.
            let mut top = e;
            let mut cur = Some(e);
            while let Some(c) = cur {
                if !scene.game_object(c).active {
                    top = c;
                }
                cur = scene.parent(c);
            }
            let subtree = scene.subtree(top);
            // Its contacts end with exits: keep the colliders' objects for this step (a body
            // takes its children's colliders with it, so they are listed first).
            let gone: HashSet<Entity> = subtree
                .iter()
                .copied()
                .filter(|x| self.owners.contains(x))
                .collect();
            if !gone.is_empty() {
                self.departed.extend(
                    self.colliders
                        .iter()
                        .filter(|(_, o)| gone.contains(*o))
                        .map(|(h, o)| (*h, *o)),
                );
            }
            for x in subtree {
                self.remove(x);
                if self.dormant_set.insert(x) {
                    self.dormant.push(x);
                }
            }
        }
        if self.dormant_set.is_empty() {
            self.dormant.clear();
            return;
        }
        let mut on = Vec::new();
        match &scope {
            Some(near) => {
                for &e in near {
                    if !self.dormant_set.contains(&e) {
                        continue;
                    }
                    if !scene.contains(e) {
                        self.dormant_set.remove(&e);
                    } else if scene.active_in_hierarchy(e) {
                        on.push(e);
                    }
                }
                // A fixed order (bodies are added in it).
                on.sort_unstable_by_key(|e| e.to_bits());
            }
            None => {
                for &e in &self.dormant {
                    if !self.dormant_set.contains(&e) {
                        continue;
                    }
                    if !scene.contains(e) {
                        self.dormant_set.remove(&e);
                    } else if scene.active_in_hierarchy(e) && self.dormant_set.remove(&e) {
                        // (Listed once even if the list holds it twice.)
                        on.push(e);
                    }
                }
            }
        }
        for e in &on {
            self.dormant_set.remove(e);
        }
        // The list keeps objects that left the set until it is mostly stale.
        if self.dormant.len() > 2 * self.dormant_set.len() + 64 {
            let set = &self.dormant_set;
            self.dormant.retain(|e| set.contains(e));
        }
        if !on.is_empty() {
            self.add_objects(scene, &on);
            self.rejoin(scene, &on);
        }
    }

    /// Kinematic bodies (and Character Controllers) follow their Transform.
    fn push_kinematic(&mut self, scene: &Scene) {
        for (e, b) in &self.bodies {
            if b.kinematic && scene.contains(*e) {
                let (p, r, _) = world_pose(scene, *e);
                if let Some(body) = self.world.bodies.get_mut(b.handle) {
                    body.set_next_kinematic_position(pose(p, r));
                }
            }
        }
    }

    pub fn body_count(&self) -> usize {
        self.world.bodies.len()
    }

    pub fn collider_count(&self) -> usize {
        self.world.colliders.len()
    }
}

/// Rigidbody ▸ Constraints as rapier locked axes.
/// A body's `user_data`: its object's id (queries find a hit collider's object without a walk
/// over every body).
fn body_tag(e: Entity) -> u128 {
    u128::from(e.to_bits().get())
}

/// The object a body was made for (see `body_tag`).
fn body_object(body: &rp::RigidBody) -> Option<Entity> {
    u64::try_from(body.user_data)
        .ok()
        .and_then(Entity::from_bits)
}

fn locked_axes(rb: &Rigidbody) -> rp::LockedAxes {
    let flags = [
        rp::LockedAxes::TRANSLATION_LOCKED_X,
        rp::LockedAxes::TRANSLATION_LOCKED_Y,
        rp::LockedAxes::TRANSLATION_LOCKED_Z,
        rp::LockedAxes::ROTATION_LOCKED_X,
        rp::LockedAxes::ROTATION_LOCKED_Y,
        rp::LockedAxes::ROTATION_LOCKED_Z,
    ];
    let frozen = rb.freeze_position.iter().chain(&rb.freeze_rotation);
    flags
        .into_iter()
        .zip(frozen)
        .filter(|(_, on)| **on)
        .fold(rp::LockedAxes::empty(), |m, (f, _)| m | f)
}

/// World matrix helper used by gizmos: rigid pose of a collider centre.
pub fn collider_matrix(scene: &Scene, e: Entity, center: Vec3) -> Mat4 {
    let (p, r, s) = world_pose(scene, e);
    Mat4::from_rotation_translation(r, p + r * (center * s))
}

#[cfg(test)]
mod active_tests;
#[cfg(test)]
mod busy_bench;
#[cfg(test)]
mod character_tests;
#[cfg(test)]
mod extras_tests;
#[cfg(test)]
mod follow_tests;
#[cfg(test)]
mod joint_config_tests;
#[cfg(test)]
mod joint_tests;
#[cfg(test)]
mod live_edit_tests;
#[cfg(test)]
mod query_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod vehicle_tests;
