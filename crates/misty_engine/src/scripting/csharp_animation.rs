//! The Animator and Animation calls C# scripts make beyond parameters and Play / CrossFade
//! (`animatorExt` and `animation` in `dotnet/MistyEngine.cs`), so C# matches the Lua API in
//! `animator_api.rs` and `api.rs` (`LAnimation`).
//!
//! Both take an op, a name (UTF-16 pointer + length), a float array `v` for numbers in and out,
//! and a text buffer for strings out. They return -1 when the object is gone or has no such
//! component, -2 for a layer index out of range, otherwise the op's answer (0 when it has none).

use glam::{Quat, Vec3};

use super::{World, text, with_object, write_text};
use crate::animation::animator::StateInfo;
use crate::animation::controller::ParamKind;

/// No object, or no such component on it.
const MISSING: i32 = -1;
/// A layer index out of range.
const BAD_LAYER: i32 = -2;
/// How many floats `v` holds (the C# side passes at least this many).
const V_LEN: usize = 16;

fn floats<'a>(v: *mut f32) -> Option<&'a mut [f32; V_LEN]> {
    if v.is_null() {
        return None;
    }
    // SAFETY: C# passes a buffer of V_LEN floats that outlives the call.
    Some(unsafe { &mut *(v as *mut [f32; V_LEN]) })
}

fn has_animator(w: &World, e: hecs::Entity) -> bool {
    w.scene.world.get::<&crate::scene::Animator>(e).is_ok()
}

/// A state as text: name, full path, tag and layer name, one per line (names have no line
/// breaks), with the numbers in `v`: normalized time, length, speed, loop, valid, transition
/// progress.
fn put_state(
    info: Option<StateInfo>,
    layer: &str,
    progress: f32,
    v: &mut [f32; V_LEN],
    buf: *mut u16,
    cap: i32,
) -> i32 {
    match info {
        Some(i) => {
            v[..6].copy_from_slice(&[
                i.normalized_time,
                i.length,
                i.speed,
                f32::from(u8::from(i.looping)),
                1.0,
                progress,
            ]);
            let s = format!("{}\n{}\n{}\n{layer}", i.name, i.full_path, i.tag);
            write_text(&s, buf, cap)
        }
        None => {
            v[..6].copy_from_slice(&[0.0, 0.0, 1.0, 0.0, 0.0, 0.0]);
            write_text(&format!("\n\n\n{layer}"), buf, cap)
        }
    }
}

/// Animator calls. `layer` is a layer index where the op takes one.
///
/// ops: 0 get speed (→ v0), 1 set speed (v0), 2 enabled (→ 0/1), 3 set enabled (v0 != 0),
/// 4 applyRootMotion (→ 0/1), 5 set applyRootMotion (v0 != 0), 6 root motion of the last update
/// (→ v0..3 deltaPosition, v3..7 deltaRotation x y z w, v7..10 velocity), 7 layerCount (→ count),
/// 8 GetLayerName(layer) (→ text length), 9 GetLayerIndex(name) (→ v0, -1 for none),
/// 10 GetLayerWeight(layer) (→ v0), 11 SetLayerWeight(layer, v0), 12 current state of `layer`
/// and 13 next state (→ text length, see [`put_state`]), 14 IsInTransition(layer) (→ 0/1),
/// 15 SetFloat(name, v0) damped by v1 seconds over v2 (NaN: this frame's delta time),
/// 16 MatchTarget (v0..3 position, v3..7 rotation, v7..10 position weights, v10 rotation weight,
/// v11 start, v12 end; → 1 when it started), 17 InterruptMatchTarget(complete = v0 != 0),
/// 18 isMatchingTarget (→ 0/1), 19 ApplyBuiltinRootMotion(), 20 parameters (→ text: one line
/// per parameter, "name\ttype\tdefault", type 1 float, 3 int, 4 bool, 9 trigger), 21 states
/// (→ text: one line per state, "layer\tLayer.Machine.State"), 22 transition progress of
/// `layer` (→ v0; returns 1 while cross-fading).
#[allow(clippy::too_many_arguments)]
pub(super) extern "C" fn animator_ext(
    id: u64,
    op: i32,
    layer: i32,
    name: *const u16,
    name_len: i32,
    v: *mut f32,
    buf: *mut u16,
    cap: i32,
) -> i32 {
    let name = text(name, name_len);
    let mut scratch = [0f32; V_LEN];
    let v = floats(v).unwrap_or(&mut scratch);
    with_object(id, |w, e| {
        if !has_animator(w, e) {
            return MISSING;
        }
        // Layer ops: an index out of range is an error (like Lua); no controller has layer 0.
        if matches!(op, 8 | 10 | 11 | 12 | 13 | 14 | 22) {
            let count = {
                let World {
                    animator, scene, ..
                } = w;
                animator.layer_count(scene, e).max(1)
            };
            if layer < 0 || layer as usize >= count {
                return BAD_LAYER;
            }
        }
        let l = layer.max(0) as usize;
        let component = |w: &mut World, f: &mut dyn FnMut(&mut crate::scene::Animator) -> i32| {
            w.scene
                .world
                .get::<&mut crate::scene::Animator>(e)
                .map_or(MISSING, |mut c| f(&mut c))
        };
        match op {
            0 => component(w, &mut |c| {
                v[0] = c.speed;
                0
            }),
            1 => component(w, &mut |c| {
                c.speed = v[0];
                0
            }),
            2 => component(w, &mut |c| i32::from(c.enabled)),
            3 => component(w, &mut |c| {
                c.enabled = v[0] != 0.0;
                0
            }),
            4 => component(w, &mut |c| i32::from(c.apply_root_motion)),
            5 => component(w, &mut |c| {
                c.apply_root_motion = v[0] != 0.0;
                0
            }),
            6 => {
                let (d, turn) = w.animator.root_delta(e);
                let dt = w.time.delta;
                let vel = if dt > 0.0 { d / dt } else { Vec3::ZERO };
                v[0..3].copy_from_slice(&d.to_array());
                v[3..7].copy_from_slice(&turn.to_array());
                v[7..10].copy_from_slice(&vel.to_array());
                0
            }
            7 => {
                let World {
                    animator, scene, ..
                } = w;
                animator.layer_count(scene, e) as i32
            }
            8 => {
                let World {
                    animator, scene, ..
                } = w;
                write_text(&animator.layer_name(scene, e, l), buf, cap)
            }
            9 => {
                let World {
                    animator, scene, ..
                } = w;
                v[0] = animator.layer_index(scene, e, &name) as f32;
                0
            }
            10 => {
                let World {
                    animator, scene, ..
                } = w;
                v[0] = animator.layer_weight(scene, e, l);
                0
            }
            11 => {
                let World {
                    animator, scene, ..
                } = w;
                animator.set_layer_weight(scene, e, l, v[0]);
                0
            }
            12 | 13 => {
                let status = {
                    let World {
                        animator, scene, ..
                    } = w;
                    animator.status(scene, e)
                };
                let ls = status.and_then(|s| s.layers.into_iter().nth(l));
                let layer_name = ls.as_ref().map(|x| x.name.clone()).unwrap_or_default();
                let (info, progress) = match ls {
                    Some(ls) if op == 12 => (ls.current, 0.0),
                    Some(ls) => ls.next.map_or((None, 0.0), |(i, p)| (Some(i), p)),
                    None => (None, 0.0),
                };
                put_state(info, &layer_name, progress, v, buf, cap)
            }
            14 => {
                let World {
                    animator, scene, ..
                } = w;
                let busy = animator
                    .status(scene, e)
                    .and_then(|s| s.layers.into_iter().nth(l))
                    .is_some_and(|ls| ls.next.is_some());
                i32::from(busy)
            }
            15 => {
                let dt = if v[2].is_nan() { w.time.delta } else { v[2] };
                let World {
                    animator, scene, ..
                } = w;
                animator.set_float_damped(scene, e, &name, v[0], v[1], dt);
                0
            }
            16 => {
                let pos = Vec3::new(v[0], v[1], v[2]);
                let rot = Quat::from_xyzw(v[3], v[4], v[5], v[6]);
                let rot = if rot.length_squared() > 1e-12 {
                    rot.normalize()
                } else {
                    Quat::IDENTITY
                };
                let weights = Vec3::new(v[7], v[8], v[9]);
                let World {
                    animator, scene, ..
                } = w;
                let started =
                    animator.match_target(scene, e, pos, rot, weights, v[10], v[11], v[12]);
                i32::from(started)
            }
            17 => {
                let World {
                    animator, scene, ..
                } = w;
                animator.interrupt_match_target(scene, e, v[0] != 0.0);
                0
            }
            18 => i32::from(w.animator.is_matching_target(e)),
            19 => {
                let (d, turn) = w.animator.root_delta(e);
                let dt = w.time.delta;
                crate::scripting::animator_api::apply_root_motion(w, e, d, turn, dt);
                0
            }
            20 => {
                let World {
                    animator, scene, ..
                } = w;
                let list: Vec<String> = animator
                    .parameters(scene, e)
                    .iter()
                    .map(|p| {
                        let kind = match p.kind {
                            ParamKind::Float => 1,
                            ParamKind::Int => 3,
                            ParamKind::Bool => 4,
                            ParamKind::Trigger => 9,
                        };
                        format!("{}\t{kind}\t{}", p.name, p.default)
                    })
                    .collect();
                write_text(&list.join("\n"), buf, cap)
            }
            21 => {
                let World {
                    animator, scene, ..
                } = w;
                let layers = animator.state_paths(scene, e);
                let list: Vec<String> = layers
                    .iter()
                    .enumerate()
                    .flat_map(|(l, states)| states.iter().map(move |s| format!("{l}\t{s}")))
                    .collect();
                write_text(&list.join("\n"), buf, cap)
            }
            22 => {
                let World {
                    animator, scene, ..
                } = w;
                let progress = animator
                    .status(scene, e)
                    .and_then(|s| s.layers.into_iter().nth(l))
                    .and_then(|ls| ls.next.map(|(_, p)| p));
                v[0] = progress.unwrap_or(0.0);
                i32::from(progress.is_some())
            }
            _ => 0,
        }
    })
    .unwrap_or(MISSING)
}

/// Animation component calls (simple clip playback, Lua's `Animation`).
///
/// ops: 0 Play(name; empty = the default clip) (→ 1 when the clip exists), 1 Stop(),
/// 2 isPlaying (→ 0/1), 3 IsPlaying(name) (→ 0/1), 4 time (→ v0), 5 set time (v0),
/// 6 speed (→ v0), 7 set speed (v0), 8 clip name (→ text length, -3 when none plays),
/// 9 enabled (→ 0/1), 10 set enabled (v0 != 0).
pub(super) extern "C" fn animation(
    id: u64,
    op: i32,
    name: *const u16,
    name_len: i32,
    v: *mut f32,
    buf: *mut u16,
    cap: i32,
) -> i32 {
    use crate::scene::Animation;
    let name = text(name, name_len);
    let mut scratch = [0f32; V_LEN];
    let v = floats(v).unwrap_or(&mut scratch);
    with_object(id, |w, e| {
        if w.scene.world.get::<&Animation>(e).is_err() {
            return MISSING;
        }
        match op {
            0 => {
                let World {
                    animation, scene, ..
                } = w;
                let clip = (!name.is_empty()).then_some(name.as_str());
                i32::from(animation.play(scene, e, clip))
            }
            1 => {
                w.animation.stop(e);
                0
            }
            2 => i32::from(w.animation.is_playing(e)),
            3 => i32::from(
                w.animation.is_playing(e) && w.animation.current_clip(e).as_deref() == Some(&name),
            ),
            4 => {
                v[0] = w.animation.time(e);
                0
            }
            5 => {
                w.animation.set_time(e, v[0]);
                0
            }
            6 => {
                v[0] = w.animation.speed(e);
                0
            }
            7 => {
                w.animation.set_speed(e, v[0]);
                0
            }
            8 => match w.animation.current_clip(e) {
                Some(c) => write_text(&c, buf, cap),
                None => -3,
            },
            9 => w
                .scene
                .world
                .get::<&Animation>(e)
                .map_or(MISSING, |c| i32::from(c.enabled)),
            10 => w
                .scene
                .world
                .get::<&mut Animation>(e)
                .map_or(MISSING, |mut c| {
                    c.enabled = v[0] != 0.0;
                    0
                }),
            _ => 0,
        }
    })
    .unwrap_or(MISSING)
}
