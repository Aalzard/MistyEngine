//! Physics Materials on colliders and Audio Clips by path for C# scripts (`physicMaterial` and
//! `audioExt` in `dotnet/MistyEngine.cs`): `Collider.sharedPhysicMaterial`, `PhysicMaterial`,
//! `AudioSource.PlayClipAtPoint`, `AudioSource.clip`, `AudioSource.PlayOneShot`, `AudioClip` and
//! `Resources.LoadAudioClip` / `Resources.LoadPhysicMaterial`. The Lua side is in
//! `audio_api.rs` (clips are plain paths there).
//!
//! Both take an op, an object id (when the op works on one), a path (UTF-16 pointer + length),
//! a float array `v` for numbers in and out, and a text buffer for strings out.

use glam::Vec3;

use super::{World, text, with_object, with_world, write_text};
use crate::physics::material::{Combine, PhysicsMaterial};
use crate::scene::{AudioSource, BoxCollider, CapsuleCollider, MeshCollider, SphereCollider};

/// No object, or no such component on it.
const MISSING: i32 = -1;
/// A path that is no Physics Material.
const BAD_PATH: i32 = -2;
/// How many floats `v` holds (the C# side passes at least this many).
const V_LEN: usize = 8;

fn floats<'a>(v: *mut f32) -> Option<&'a mut [f32; V_LEN]> {
    if v.is_null() {
        return None;
    }
    // SAFETY: C# passes a buffer of V_LEN floats that outlives the call.
    Some(unsafe { &mut *(v as *mut [f32; V_LEN]) })
}

fn combine_index(c: Combine) -> f32 {
    Combine::ALL.iter().position(|x| *x == c).unwrap_or(0) as f32
}

/// The Material slots of `e`'s colliders, in the order the physics world builds them (Box,
/// Sphere, Capsule, Mesh); `None` when it has no collider.
fn collider_materials(w: &World, e: hecs::Entity) -> Option<Vec<Option<String>>> {
    let world = &w.scene.world;
    let slots: Vec<Option<String>> = [
        world
            .get::<&BoxCollider>(e)
            .ok()
            .map(|c| c.material.clone()),
        world
            .get::<&SphereCollider>(e)
            .ok()
            .map(|c| c.material.clone()),
        world
            .get::<&CapsuleCollider>(e)
            .ok()
            .map(|c| c.material.clone()),
        world
            .get::<&MeshCollider>(e)
            .ok()
            .map(|c| c.material.clone()),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!slots.is_empty()).then_some(slots)
}

/// The Physics Material at the project path `path` (`None`: not one, or unreadable).
fn load_material(w: &World, path: &str) -> Option<PhysicsMaterial> {
    if !crate::physics::material::is_physics_material(path) {
        return None;
    }
    let file = crate::vfs::project_file(&w.root, path).ok()?;
    PhysicsMaterial::load(&file).ok()
}

fn set_collider_materials(w: &mut World, e: hecs::Entity, path: Option<String>) {
    let world = &w.scene.world;
    if let Ok(mut c) = world.get::<&mut BoxCollider>(e) {
        c.material = path.clone();
    }
    if let Ok(mut c) = world.get::<&mut SphereCollider>(e) {
        c.material = path.clone();
    }
    if let Ok(mut c) = world.get::<&mut CapsuleCollider>(e) {
        c.material = path.clone();
    }
    if let Ok(mut c) = world.get::<&mut MeshCollider>(e) {
        c.material = path;
    }
    let World { physics, scene, .. } = w;
    physics.refresh_object(scene, e);
}

/// Physics Materials.
///
/// ops: 0 the Material of object `id`'s colliders (→ text length; 0 for none: the first
/// collider with one, Box, Sphere, Capsule then Mesh), 1 set the Material of all of `id`'s
/// colliders to `path` (empty: none; → 1, `BAD_PATH` when `path` is no Physics Material), 2 load
/// the material at `path` (→ 1 with v0 dynamic friction, v1 static friction, v2 bounciness, v3
/// friction combine, v4 bounce combine (0 Average, 1 Minimum, 2 Multiply, 3 Maximum); 0 when
/// it can't be loaded). `MISSING` when the object is gone or has no Box, Sphere, Capsule or
/// Mesh Collider.
pub(super) extern "C" fn physic_material(
    id: u64,
    op: i32,
    path: *const u16,
    path_len: i32,
    v: *mut f32,
    buf: *mut u16,
    cap: i32,
) -> i32 {
    let path = text(path, path_len).replace('\\', "/");
    let mut scratch = [0f32; V_LEN];
    let v = floats(v).unwrap_or(&mut scratch);
    match op {
        0 => with_object(id, |w, e| {
            let Some(slots) = collider_materials(w, e) else {
                return MISSING;
            };
            let first = slots.into_iter().flatten().next().unwrap_or_default();
            write_text(&first, buf, cap)
        })
        .unwrap_or(MISSING),
        1 => with_object(id, |w, e| {
            if collider_materials(w, e).is_none() {
                return MISSING;
            }
            if path.is_empty() {
                set_collider_materials(w, e, None);
                return 1;
            }
            if load_material(w, &path).is_none() {
                return BAD_PATH;
            }
            set_collider_materials(w, e, Some(path.clone()));
            1
        })
        .unwrap_or(MISSING),
        2 => with_world(|w| match load_material(w, &path) {
            Some(m) => {
                v[..5].copy_from_slice(&[
                    m.dynamic_friction,
                    m.static_friction,
                    m.bounciness,
                    combine_index(m.friction_combine),
                    combine_index(m.bounce_combine),
                ]);
                1
            }
            None => 0,
        })
        .unwrap_or(0),
        _ => 0,
    }
}

/// Audio Clips by path and the Audio Source calls that take one.
///
/// ops: 0 `AudioSource.PlayClipAtPoint(path, v0..3 position, v3 volume, v4 pitch)` (→ 1 when
/// it started; `id` unused), 1 the clip of source `id` (→ text length, 0 for none), 2 set the
/// clip of source `id` to `path` (empty: none), 3 the length of clip `path` (→ 1 with v0
/// seconds; 0 when there is no such clip), 4 `PlayOneShot(path, volumeScale v0)` on source `id`
/// (→ 1 when it started), 5 whether clip `path` exists (→ 0/1, nothing decoded). `MISSING` when the object is gone or has no Audio Source.
pub(super) extern "C" fn audio_ext(
    id: u64,
    op: i32,
    path: *const u16,
    path_len: i32,
    v: *mut f32,
    buf: *mut u16,
    cap: i32,
) -> i32 {
    let path = text(path, path_len).replace('\\', "/");
    let mut scratch = [0f32; V_LEN];
    let v = floats(v).unwrap_or(&mut scratch);
    match op {
        0 => with_world(|w| {
            let World { audio, scene, .. } = w;
            let at = Vec3::new(v[0], v[1], v[2]);
            let at = if at.is_finite() { at } else { Vec3::ZERO };
            i32::from(audio.play_clip_at_point_pitched(scene, &path, at, v[3], v[4]))
        })
        .unwrap_or(0),
        1 => with_object(id, |w, e| {
            w.scene.world.get::<&AudioSource>(e).map_or(MISSING, |s| {
                write_text(s.clip.as_deref().unwrap_or(""), buf, cap)
            })
        })
        .unwrap_or(MISSING),
        2 => with_object(id, |w, e| {
            w.scene
                .world
                .get::<&mut AudioSource>(e)
                .map_or(MISSING, |mut s| {
                    s.clip = (!path.is_empty()).then(|| path.clone());
                    1
                })
        })
        .unwrap_or(MISSING),
        3 => with_world(|w| match w.audio.clip_length(&path) {
            Some(len) => {
                v[0] = len;
                1
            }
            None => 0,
        })
        .unwrap_or(0),
        5 => with_world(|w| i32::from(w.audio.clip_exists(&path))).unwrap_or(0),
        4 => with_object(id, |w, e| {
            if w.scene.world.get::<&AudioSource>(e).is_err() {
                return MISSING;
            }
            let scale = if v[0].is_finite() { v[0] } else { 1.0 };
            let World { audio, scene, .. } = w;
            i32::from(audio.play_one_shot(scene, e, &path, scale))
        })
        .unwrap_or(MISSING),
        _ => 0,
    }
}
