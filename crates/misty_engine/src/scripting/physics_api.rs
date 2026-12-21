//! Lua physics API: `Physics.Raycast/RaycastAll/SphereCast/OverlapSphere`, the box and capsule
//! queries (`CheckSphere/CheckBox/CheckCapsule`, `OverlapBox/OverlapCapsule`,
//! `BoxCast/CapsuleCast`, `SphereCastAll/BoxCastAll/CapsuleCastAll`; box orientations are
//! Euler angles in degrees), `Physics.gravity`
//! (reads and writes the live world), `LayerMask`,
//! `Ragdoll.Enable(go)` / `Ragdoll.Disable(go [, blendTime])` / `Ragdoll.IsEnabled(go)` (`go`
//! is the ragdoll's root or any of its bones), and the CharacterController component (`Move`,
//! `SimpleMove`, `isGrounded`, `velocity`).
//!
//! Hits are tables: `point`, `normal`, `distance`, `gameObject`, `collider` (the collider's
//! GameObject), `transform`, `rigidbody` (or nil).

use hecs::Entity;
use mlua::{Lua, Result, Table, UserData, UserDataFields, UserDataMethods, Value, Variadic};

use super::World;
use super::api::{LGameObject, LRigidbody, LTransform, LVec3, with_world};
use crate::physics::{ALL_LAYERS, DEFAULT_RAYCAST_LAYERS, QueryShape, RaycastHit, layers};
use crate::scene::{CharacterController, Rigidbody};

/// Lua integers are 64-bit; masks keep their low 32 bits (so `~mask` works).
fn mask(v: Option<i64>, default: u32) -> u32 {
    v.map_or(default, |m| m as u32)
}

fn distance(v: Option<f32>) -> f32 {
    v.unwrap_or(f32::INFINITY)
}

/// A RaycastHit table.
fn hit_table(lua: &Lua, w: &World, hit: &RaycastHit) -> Result<Table> {
    let t = lua.create_table()?;
    t.set("point", LVec3(hit.point))?;
    t.set("normal", LVec3(hit.normal))?;
    t.set("distance", hit.distance)?;
    t.set("gameObject", LGameObject(hit.entity))?;
    t.set("collider", LGameObject(hit.entity))?;
    t.set("transform", LTransform(hit.entity))?;
    let body = hit
        .body
        .filter(|b| w.scene.world.get::<&Rigidbody>(*b).is_ok());
    if let Some(b) = body {
        t.set("rigidbody", LRigidbody(b))?;
    }
    Ok(t)
}

fn hits_list(lua: &Lua, hits: &[RaycastHit]) -> Result<Table> {
    let list = lua.create_table()?;
    with_world(lua, |w| {
        for (i, h) in hits.iter().enumerate() {
            list.set(i + 1, hit_table(lua, w, h)?)?;
        }
        Ok::<_, mlua::Error>(())
    })??;
    Ok(list)
}

fn single(lua: &Lua, hit: Option<RaycastHit>) -> Result<Value> {
    match hit {
        Some(h) => with_world(lua, |w| hit_table(lua, w, &h).map(Value::Table))?,
        None => Ok(Value::Nil),
    }
}

fn objects_list(lua: &Lua, found: Vec<Entity>) -> Result<Table> {
    let list = lua.create_table()?;
    for (i, e) in found.into_iter().enumerate() {
        list.set(i + 1, LGameObject(e))?;
    }
    Ok(list)
}

/// Box orientation: Euler angles in degrees (nil: none).
fn orientation(v: Option<LVec3>) -> glam::Quat {
    v.map_or(glam::Quat::IDENTITY, |e| crate::camera::euler_to_quat(e.0))
}

fn box_shape(half: LVec3) -> QueryShape {
    QueryShape::Box {
        half_extents: half.0,
    }
}

/// The shape queries beside Raycast / SphereCast / OverlapSphere.
fn register_shapes(lua: &Lua, physics: &Table) -> Result<()> {
    physics.set(
        "CheckSphere",
        lua.create_function(|lua, (c, r, m): (LVec3, f32, Option<i64>)| {
            with_world(lua, |w| {
                let shape = QueryShape::Sphere { radius: r };
                w.physics.check(
                    shape,
                    c.0,
                    glam::Quat::IDENTITY,
                    mask(m, DEFAULT_RAYCAST_LAYERS),
                )
            })
        })?,
    )?;
    physics.set(
        "CheckBox",
        lua.create_function(
            |lua, (c, half, rot, m): (LVec3, LVec3, Option<LVec3>, Option<i64>)| {
                with_world(lua, |w| {
                    let m = mask(m, DEFAULT_RAYCAST_LAYERS);
                    w.physics.check(box_shape(half), c.0, orientation(rot), m)
                })
            },
        )?,
    )?;
    physics.set(
        "CheckCapsule",
        lua.create_function(|lua, (a, b, r, m): (LVec3, LVec3, f32, Option<i64>)| {
            with_world(lua, |w| {
                let (shape, c) = QueryShape::capsule(a.0, b.0, r);
                w.physics.check(
                    shape,
                    c,
                    glam::Quat::IDENTITY,
                    mask(m, DEFAULT_RAYCAST_LAYERS),
                )
            })
        })?,
    )?;
    physics.set(
        "OverlapBox",
        lua.create_function(
            |lua, (c, half, rot, m): (LVec3, LVec3, Option<LVec3>, Option<i64>)| {
                let found = with_world(lua, |w| {
                    let m = mask(m, ALL_LAYERS);
                    w.physics.overlap(box_shape(half), c.0, orientation(rot), m)
                })?;
                objects_list(lua, found)
            },
        )?,
    )?;
    physics.set(
        "OverlapCapsule",
        lua.create_function(|lua, (a, b, r, m): (LVec3, LVec3, f32, Option<i64>)| {
            let found = with_world(lua, |w| {
                let (shape, c) = QueryShape::capsule(a.0, b.0, r);
                w.physics
                    .overlap(shape, c, glam::Quat::IDENTITY, mask(m, ALL_LAYERS))
            })?;
            objects_list(lua, found)
        })?,
    )?;
    // BoxCast(center, halfExtents, direction[, orientation, maxDistance, layerMask])
    physics.set(
        "BoxCast",
        lua.create_function(
            |lua,
             (c, half, dir, rot, max, m): (
                LVec3,
                LVec3,
                LVec3,
                Option<LVec3>,
                Option<f32>,
                Option<i64>,
            )| {
                let hit = with_world(lua, |w| {
                    let m = mask(m, DEFAULT_RAYCAST_LAYERS);
                    let (rot, max) = (orientation(rot), distance(max));
                    w.physics.cast(box_shape(half), c.0, rot, dir.0, max, m)
                })?;
                single(lua, hit)
            },
        )?,
    )?;
    physics.set(
        "BoxCastAll",
        lua.create_function(
            |lua,
             (c, half, dir, rot, max, m): (
                LVec3,
                LVec3,
                LVec3,
                Option<LVec3>,
                Option<f32>,
                Option<i64>,
            )| {
                let hits = with_world(lua, |w| {
                    let m = mask(m, DEFAULT_RAYCAST_LAYERS);
                    let (rot, max) = (orientation(rot), distance(max));
                    w.physics.cast_all(box_shape(half), c.0, rot, dir.0, max, m)
                })?;
                hits_list(lua, &hits)
            },
        )?,
    )?;
    // CapsuleCast(point1, point2, radius, direction[, maxDistance, layerMask])
    physics.set(
        "CapsuleCast",
        lua.create_function(
            |lua, (a, b, r, dir, max, m): (LVec3, LVec3, f32, LVec3, Option<f32>, Option<i64>)| {
                let hit = with_world(lua, |w| {
                    let (shape, c) = QueryShape::capsule(a.0, b.0, r);
                    let m = mask(m, DEFAULT_RAYCAST_LAYERS);
                    w.physics
                        .cast(shape, c, glam::Quat::IDENTITY, dir.0, distance(max), m)
                })?;
                single(lua, hit)
            },
        )?,
    )?;
    physics.set(
        "CapsuleCastAll",
        lua.create_function(
            |lua, (a, b, r, dir, max, m): (LVec3, LVec3, f32, LVec3, Option<f32>, Option<i64>)| {
                let hits = with_world(lua, |w| {
                    let (shape, c) = QueryShape::capsule(a.0, b.0, r);
                    let m = mask(m, DEFAULT_RAYCAST_LAYERS);
                    w.physics
                        .cast_all(shape, c, glam::Quat::IDENTITY, dir.0, distance(max), m)
                })?;
                hits_list(lua, &hits)
            },
        )?,
    )?;
    physics.set(
        "SphereCastAll",
        lua.create_function(
            |lua, (o, r, dir, max, m): (LVec3, f32, LVec3, Option<f32>, Option<i64>)| {
                let hits = with_world(lua, |w| {
                    let shape = QueryShape::Sphere { radius: r };
                    let m = mask(m, DEFAULT_RAYCAST_LAYERS);
                    w.physics
                        .cast_all(shape, o.0, glam::Quat::IDENTITY, dir.0, distance(max), m)
                })?;
                hits_list(lua, &hits)
            },
        )?,
    )?;
    Ok(())
}

pub fn register(lua: &Lua) -> Result<()> {
    let g = lua.globals();
    let physics = lua.create_table()?;
    physics.set("DefaultRaycastLayers", DEFAULT_RAYCAST_LAYERS as i64)?;
    physics.set("AllLayers", ALL_LAYERS as i64)?;
    physics.set("IgnoreRaycastLayer", 1i64 << layers::IGNORE_RAYCAST_LAYER)?;
    physics.set(
        "Raycast",
        lua.create_function(
            |lua, (origin, dir, max, m): (LVec3, LVec3, Option<f32>, Option<i64>)| {
                let hit = with_world(lua, |w| {
                    w.physics.raycast(
                        origin.0,
                        dir.0,
                        distance(max),
                        mask(m, DEFAULT_RAYCAST_LAYERS),
                    )
                })?;
                single(lua, hit)
            },
        )?,
    )?;
    physics.set(
        "RaycastAll",
        lua.create_function(
            |lua, (origin, dir, max, m): (LVec3, LVec3, Option<f32>, Option<i64>)| {
                let hits = with_world(lua, |w| {
                    w.physics.raycast_all(
                        origin.0,
                        dir.0,
                        distance(max),
                        mask(m, DEFAULT_RAYCAST_LAYERS),
                    )
                })?;
                hits_list(lua, &hits)
            },
        )?,
    )?;
    physics.set(
        "SphereCast",
        lua.create_function(
            |lua, (origin, radius, dir, max, m): (LVec3, f32, LVec3, Option<f32>, Option<i64>)| {
                let hit = with_world(lua, |w| {
                    w.physics.sphere_cast(
                        origin.0,
                        radius,
                        dir.0,
                        distance(max),
                        mask(m, DEFAULT_RAYCAST_LAYERS),
                    )
                })?;
                single(lua, hit)
            },
        )?,
    )?;
    physics.set(
        "OverlapSphere",
        lua.create_function(|lua, (center, radius, m): (LVec3, f32, Option<i64>)| {
            let found = with_world(lua, |w| {
                w.physics
                    .overlap_sphere(center.0, radius, mask(m, ALL_LAYERS))
            })?;
            let list = lua.create_table()?;
            for (i, e) in found.into_iter().enumerate() {
                list.set(i + 1, LGameObject(e))?;
            }
            Ok(list)
        })?,
    )?;
    register_shapes(lua, &physics)?;
    physics.set(
        "IgnoreCollision",
        lua.create_function(|lua, (a, b, ignore): (Value, Value, Option<bool>)| {
            let (a, b) = (
                object(&a, "IgnoreCollision")?,
                object(&b, "IgnoreCollision")?,
            );
            with_world(lua, |w| {
                w.physics.ignore_collision(a, b, ignore.unwrap_or(true))
            })
        })?,
    )?;
    physics.set(
        "GetIgnoreCollision",
        lua.create_function(|lua, (a, b): (Value, Value)| {
            let (a, b) = (
                object(&a, "GetIgnoreCollision")?,
                object(&b, "GetIgnoreCollision")?,
            );
            with_world(lua, |w| w.physics.collision_ignored(a, b))
        })?,
    )?;
    physics.set(
        "IgnoreLayerCollision",
        lua.create_function(|lua, (a, b, ignore): (u8, u8, Option<bool>)| {
            with_world(lua, |w| {
                w.physics
                    .ignore_layer_collision(a, b, ignore.unwrap_or(true))
            })
        })?,
    )?;
    physics.set(
        "GetIgnoreLayerCollision",
        lua.create_function(|lua, (a, b): (u8, u8)| {
            with_world(lua, |w| w.physics.layer_collision_ignored(a, b))
        })?,
    )?;
    // ClosestPoint(point, gameObject): on the object's colliders (the point itself inside).
    physics.set(
        "ClosestPoint",
        lua.create_function(|lua, (p, go): (LVec3, Value)| {
            let e = object(&go, "ClosestPoint")?;
            with_world(lua, |w| w.physics.closest_point(e, p.0).map(LVec3))
        })?,
    )?;
    // `Physics.gravity` and `Physics.realWorldScale` read and write the live world.
    let meta = lua.create_table()?;
    meta.set(
        "__index",
        lua.create_function(|lua, (_, key): (Table, String)| match key.as_str() {
            "gravity" => {
                let g = with_world(lua, |w| w.physics.gravity())?;
                mlua::IntoLua::into_lua(LVec3(g), lua)
            }
            // Off (game pacing) outside a running game, so scripts can always ask.
            "realWorldScale" => Ok(Value::Boolean(
                lua.app_data_ref::<World>()
                    .is_some_and(|w| w.physics.real_world_scale()),
            )),
            _ => Ok(Value::Nil),
        })?,
    )?;
    meta.set(
        "__newindex",
        lua.create_function(
            |lua, (t, key, v): (Table, String, Value)| match key.as_str() {
                "gravity" => {
                    let g = super::api::vec_args(lua, &[v])?;
                    with_world(lua, |w| w.physics.set_gravity(g))
                }
                "realWorldScale" => {
                    let on = v.as_boolean().unwrap_or(false);
                    with_world(lua, |w| w.physics.set_real_world_scale(on))
                }
                _ => t.raw_set(key, v),
            },
        )?,
    )?;
    physics.set_metatable(Some(meta))?;
    g.set("Physics", physics)?;

    let layer_mask = lua.create_table()?;
    layer_mask.set(
        "GetMask",
        lua.create_function(|lua, names: Variadic<String>| {
            Ok(with_layers(lua, |l| l.get_mask(&names)) as i64)
        })?,
    )?;
    layer_mask.set(
        "NameToLayer",
        lua.create_function(|lua, name: String| Ok(with_layers(lua, |l| l.name_to_layer(&name))))?,
    )?;
    layer_mask.set(
        "LayerToName",
        lua.create_function(|lua, layer: i32| {
            Ok(with_layers(lua, |l| l.layer_name(layer).to_owned()))
        })?,
    )?;
    g.set("LayerMask", layer_mask)?;

    let ragdoll = lua.create_table()?;
    ragdoll.set(
        "Enable",
        lua.create_function(|lua, go: Value| {
            let e = object(&go, "Ragdoll.Enable")?;
            with_world(lua, |w| {
                let World { physics, scene, .. } = w;
                physics.set_ragdoll(scene, e, true, None)
            })
        })?,
    )?;
    ragdoll.set(
        "Disable",
        lua.create_function(|lua, (go, blend): (Value, Option<f32>)| {
            let e = object(&go, "Ragdoll.Disable")?;
            with_world(lua, |w| {
                let World { physics, scene, .. } = w;
                physics.set_ragdoll(scene, e, false, blend)
            })
        })?,
    )?;
    ragdoll.set(
        "IsEnabled",
        lua.create_function(|lua, go: Value| {
            let e = object(&go, "Ragdoll.IsEnabled")?;
            with_world(lua, |w| w.physics.ragdoll_enabled(e).unwrap_or(false))
        })?,
    )?;
    g.set("Ragdoll", ragdoll)?;
    Ok(())
}

/// The object a GameObject or Transform argument stands for.
fn object(v: &Value, what: &str) -> Result<Entity> {
    match v {
        Value::UserData(ud) if ud.is::<LGameObject>() => Ok(ud.borrow::<LGameObject>()?.0),
        Value::UserData(ud) if ud.is::<LTransform>() => Ok(ud.borrow::<LTransform>()?.0),
        _ => Err(mlua::Error::runtime(format!("{what} expects a GameObject"))),
    }
}

/// The project's layer names (the built-in ones outside a running game).
fn with_layers<R>(lua: &Lua, f: impl FnOnce(&crate::tags_layers::TagsAndLayers) -> R) -> R {
    match lua.app_data_ref::<World>() {
        Some(w) => f(&w.tags_layers),
        None => f(&Default::default()),
    }
}

// ---- CharacterController ----------------------------------------------------------------------

#[derive(Clone, Copy)]
pub struct LCharacterController(pub Entity);

fn settings<R>(lua: &Lua, e: Entity, f: impl FnOnce(&CharacterController) -> R) -> Result<R> {
    with_world(lua, |w| {
        w.scene
            .world
            .get::<&CharacterController>(e)
            .map(|c| f(&c))
            .map_err(|_| mlua::Error::runtime("object was destroyed"))
    })?
}

/// Change the component (`height`, `radius`, `center`) and rebuild the capsule.
fn resize(lua: &Lua, e: Entity, f: impl FnOnce(&mut CharacterController)) -> Result<()> {
    with_world(lua, |w| {
        match w.scene.world.get::<&mut CharacterController>(e) {
            Ok(mut c) => f(&mut c),
            Err(_) => return Err(mlua::Error::runtime("object was destroyed")),
        }
        let World { physics, scene, .. } = w;
        physics.set_controller_size(scene, e);
        Ok(())
    })?
}

/// Seconds the current callback's move covers.
fn frame_dt(w: &World) -> f32 {
    if w.time.delta > 0.0 {
        w.time.delta
    } else {
        w.physics.fixed_dt
    }
}

impl UserData for LCharacterController {
    fn add_fields<F: UserDataFields<Self>>(f: &mut F) {
        f.add_field_method_get("isGrounded", |lua, c| {
            with_world(lua, |w| w.physics.character_grounded(c.0))
        });
        f.add_field_method_get("velocity", |lua, c| {
            with_world(lua, |w| LVec3(w.physics.character_velocity(c.0)))
        });
        f.add_field_method_get("groundNormal", |lua, c| {
            with_world(lua, |w| LVec3(w.physics.character_ground_normal(c.0)))
        });
        f.add_field_method_get("slopeSpeed", |lua, c| settings(lua, c.0, |s| s.slope_speed));
        f.add_field_method_set("slopeSpeed", |lua, c, v: f32| {
            resize(lua, c.0, |s| s.slope_speed = v.clamp(0.0, 1.0))
        });
        f.add_field_method_get("height", |lua, c| settings(lua, c.0, |s| s.height));
        f.add_field_method_set("height", |lua, c, v: f32| {
            resize(lua, c.0, |s| s.height = v.max(0.01))
        });
        f.add_field_method_get("radius", |lua, c| settings(lua, c.0, |s| s.radius));
        f.add_field_method_set("radius", |lua, c, v: f32| {
            resize(lua, c.0, |s| s.radius = v.max(0.01))
        });
        f.add_field_method_get("center", |lua, c| settings(lua, c.0, |s| LVec3(s.center)));
        f.add_field_method_set("center", |lua, c, v: LVec3| {
            resize(lua, c.0, |s| s.center = v.0)
        });
        f.add_field_method_get("slopeLimit", |lua, c| settings(lua, c.0, |s| s.slope_limit));
        f.add_field_method_get("stepOffset", |lua, c| settings(lua, c.0, |s| s.step_offset));
        f.add_field_method_get("skinWidth", |lua, c| settings(lua, c.0, |s| s.skin_width));
        f.add_field_method_get("gameObject", |_, c| Ok(LGameObject(c.0)));
        f.add_field_method_get("transform", |_, c| Ok(LTransform(c.0)));
    }

    fn add_methods<M: UserDataMethods<Self>>(m: &mut M) {
        // Move(motion): world-space displacement for this frame (no gravity added).
        m.add_method("Move", |lua, c, motion: LVec3| {
            with_world(lua, |w| {
                let dt = frame_dt(w);
                let World { physics, scene, .. } = w;
                physics.move_character(scene, c.0, motion.0, dt);
            })
        });
        // SimpleMove(speed): units per second, Y ignored, gravity applied. Returns isGrounded.
        m.add_method("SimpleMove", |lua, c, speed: LVec3| {
            with_world(lua, |w| {
                let dt = frame_dt(w);
                let World { physics, scene, .. } = w;
                physics.simple_move(scene, c.0, speed.0, dt)
            })
        });
    }
}

/// `GetComponent` for the physics components handled here.
pub fn component(lua: &Lua, e: Entity, name: &str) -> Result<Option<Value>> {
    if name == "WheelCollider" {
        return super::vehicle_api::component(lua, e, name);
    }
    if name == "SplineContainer" || name == "SplineAnimate" {
        return super::spline_api::component(lua, e, name);
    }
    if name != "CharacterController" {
        return Ok(None);
    }
    let has = with_world(lua, |w| {
        w.scene.world.get::<&CharacterController>(e).is_ok()
    })?;
    if !has {
        return Ok(None);
    }
    Ok(Some(Value::UserData(
        lua.create_userdata(LCharacterController(e))?,
    )))
}

/// A ControllerColliderHit table for OnControllerColliderHit.
pub fn controller_hit_table(lua: &Lua, hit: &crate::physics::ControllerHit) -> Result<Table> {
    let t = lua.create_table()?;
    t.set("controller", LCharacterController(hit.controller))?;
    t.set("gameObject", LGameObject(hit.other))?;
    t.set("collider", LGameObject(hit.other))?;
    t.set("transform", LTransform(hit.other))?;
    t.set("point", LVec3(hit.point))?;
    t.set("normal", LVec3(hit.normal))?;
    t.set("moveDirection", LVec3(hit.move_direction))?;
    t.set("moveLength", hit.move_length)?;
    let body = with_world(lua, |w| {
        w.scene.world.get::<&Rigidbody>(hit.other).is_ok() && w.physics.has_body(hit.other)
    })?;
    if body {
        t.set("rigidbody", LRigidbody(hit.other))?;
    }
    Ok(t)
}

/// The Collision table 3D `OnCollisionEnter/Stay/Exit(other, collision)` get as their second
/// argument (`me` hit `other`): `gameObject`, `collider`, `transform`, `rigidbody`,
/// `relativeVelocity`, `impulse`, `contactCount`, `contacts` (`point`, `normal` pointing
/// towards `me`, `separation`, `impulse`, `thisCollider`, `otherCollider`) and
/// `GetContact(i)` (from 0). Exit has no points.
pub fn collision_table(
    lua: &Lua,
    me: Entity,
    other: Entity,
    info: &crate::physics::CollisionInfo,
) -> Result<Table> {
    let t = lua.create_table()?;
    t.set("gameObject", LGameObject(other))?;
    t.set("collider", LGameObject(other))?;
    t.set("transform", LTransform(other))?;
    t.set("relativeVelocity", LVec3(info.relative_velocity))?;
    t.set("impulse", LVec3(info.impulse))?;
    let body = with_world(lua, |w| {
        let mut cur = Some(other);
        while let Some(c) = cur {
            if w.scene.world.get::<&Rigidbody>(c).is_ok() {
                return Some(c);
            }
            cur = w.scene.parent(c);
        }
        None
    })?;
    if let Some(b) = body {
        t.set("rigidbody", LRigidbody(b))?;
    }
    let list = lua.create_table()?;
    for (i, p) in info.points.iter().enumerate() {
        let c = lua.create_table()?;
        c.set("point", LVec3(p.point))?;
        c.set("normal", LVec3(p.normal))?;
        c.set("separation", p.separation)?;
        c.set("impulse", LVec3(p.normal * p.impulse))?;
        c.set("thisCollider", LGameObject(me))?;
        c.set("otherCollider", LGameObject(other))?;
        list.set(i + 1, c)?;
    }
    t.set("contactCount", info.points.len())?;
    t.set("contacts", list)?;
    let get_contact = lua.create_function(|_, (t, i): (Table, i64)| match i.checked_add(1) {
        Some(i) => t.get::<Table>("contacts")?.get::<Value>(i),
        None => Ok(Value::Nil),
    })?;
    t.set("GetContact", get_contact)?;
    Ok(t)
}

#[cfg(test)]
#[path = "physics_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "joint_ragdoll_tests.rs"]
mod joint_ragdoll_tests;
