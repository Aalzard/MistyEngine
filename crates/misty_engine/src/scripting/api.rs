//! The Lua scripting API: Vector3, Transform, GameObject, Rigidbody, AudioSource, Animation
//! (ParticleSystem is in `particles_api`, UI components in `ui_api`, queries, LayerMask and the
//! CharacterController in `physics_api`) and global tables
//! (Time, Input, Cursor, Debug, Mathf, ForceMode, GameObject.Find, Instantiate, Destroy,
//! SceneManager, Application).
//!
//! Userdata only hold an entity id; they reach the scene through the [`World`] stored in the
//! Lua state's app data while a game frame runs.

use glam::Vec3;
use hecs::Entity;
use mlua::{
    FromLua, IntoLua, Lua, MetaMethod, Result, Table, UserData, UserDataFields, UserDataMethods,
    Value, Variadic, ffi,
};

use super::particles_api::LParticleSystem;
use super::{LogKind, Request, World};
use crate::camera::{euler_to_quat, quat_to_euler};
use crate::scene::prefab::Prefab;
use crate::scene::{Animation, AudioSource, ParticleSystem, Rigidbody};

/// Run `f` with the live game world, or fail if no frame is running.
pub fn with_world<R>(lua: &Lua, f: impl FnOnce(&mut World) -> R) -> Result<R> {
    let mut world = lua
        .app_data_mut::<World>()
        .ok_or_else(|| mlua::Error::runtime("the game is not running"))?;
    Ok(f(&mut world))
}

pub(super) fn missing() -> mlua::Error {
    mlua::Error::runtime("object was destroyed")
}

// ---- Vector3 ---------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LVec3(pub Vec3);

/// A script's Vector3 is a plain Lua table `{x, y, z}` with a shared metatable (arithmetic,
/// `magnitude`, `normalized`, `tostring`), not a userdata: reading `v.x` is a table read
/// instead of a call into Rust (~100 ns), and making one is a table instead of a userdata
/// with a finalizer (~400 ns, and twice the garbage collector's work).
const VECTOR3_LUA: &str = r#"
local setmetatable, sqrt, type, fmt, huge = setmetatable, math.sqrt, type, string.format, math.huge
local V = { __name = "Vector3" }
local function new(x, y, z) return setmetatable({ x = x, y = y, z = z }, V) end
local function vec(o)
    if type(o) ~= "table" then error("expected Vector3, got " .. type(o), 3) end
    return o
end
V.__index = function(v, k)
    if k == "magnitude" then
        return sqrt(v.x * v.x + v.y * v.y + v.z * v.z)
    elseif k == "sqrMagnitude" then
        return v.x * v.x + v.y * v.y + v.z * v.z
    elseif k == "normalized" then
        local m = sqrt(v.x * v.x + v.y * v.y + v.z * v.z)
        if m > 0 and m < huge then return new(v.x / m, v.y / m, v.z / m) end
        return new(0.0, 0.0, 0.0)
    end
end
V.__add = function(a, b) a, b = vec(a), vec(b) return new(a.x + b.x, a.y + b.y, a.z + b.z) end
V.__sub = function(a, b) a, b = vec(a), vec(b) return new(a.x - b.x, a.y - b.y, a.z - b.z) end
V.__unm = function(a) return new(-a.x, -a.y, -a.z) end
V.__mul = function(a, b)
    if type(a) == "number" then b = vec(b) return new(b.x * a, b.y * a, b.z * a) end
    if type(b) == "number" then a = vec(a) return new(a.x * b, a.y * b, a.z * b) end
    a, b = vec(a), vec(b)
    return new(a.x * b.x, a.y * b.y, a.z * b.z)
end
V.__div = function(a, k)
    a = vec(a)
    if type(k) ~= "number" then error("expected a number, got " .. type(k), 2) end
    return new(a.x / k, a.y / k, a.z / k)
end
V.__eq = function(a, b) return a.x == b.x and a.y == b.y and a.z == b.z end
V.__tostring = function(v) return fmt("(%.2f, %.2f, %.2f)", v.x, v.y, v.z) end
local function make(x, y, z) return new((x or 0) + 0.0, (y or 0) + 0.0, (z or 0) + 0.0) end
return V, make
"#;

/// The Vector3 metatable of a Lua state (set by [`register`]), and whether Rust makes its
/// vectors with direct stack calls ([`raw_vec3`]).
struct Vec3Meta(Table, std::cell::Cell<bool>);

/// Let Rust make this state's Vector3 values with direct Lua stack calls: every vector the
/// API returns (`transform.position`, `rigidbody.velocity`, ...) is a new table, and through
/// the safe table calls making one cost about as much again as the table itself. Only for
/// states without a memory limit (the game's): the direct calls are not protected against
/// Lua's out-of-memory error.
pub(super) fn make_vectors_raw(lua: &Lua) {
    if let Some(m) = lua.app_data_ref::<Vec3Meta>() {
        m.1.set(true);
    }
}

/// Whether direct Lua stack calls that can allocate are fine on this state (the game's: no
/// memory limit, see [`make_vectors_raw`]).
pub(super) fn raw_stack_ok(lua: &Lua) -> bool {
    lua.app_data_ref::<Vec3Meta>().is_some_and(|m| m.1.get())
}

/// A Vector3 table `{ x, y, z }` with metatable `meta`, built on the Lua stack.
fn raw_vec3(lua: &Lua, meta: &Table, v: Vec3) -> Result<Value> {
    lua.exec_raw_lua(|raw| {
        let s = raw.state();
        // SAFETY: four free stack slots are asked for and at most three are used; the stack
        // is left as it was found. `lua_setfield` on a new table without a metatable runs no
        // Lua code. Only an allocation failure can raise an error here, and the states this
        // runs on have no memory limit (see `make_vectors_raw`).
        unsafe {
            if ffi::lua_checkstack(s, 4) == 0 {
                return Err(mlua::Error::runtime("stack overflow"));
            }
            ffi::lua_createtable(s, 0, 3);
            for (key, n) in [(c"x", v.x), (c"y", v.y), (c"z", v.z)] {
                ffi::lua_pushnumber(s, f64::from(n));
                ffi::lua_setfield(s, -2, key.as_ptr());
            }
            if let Err(e) = meta.push_into_stack(raw) {
                ffi::lua_pop(s, 1);
                return Err(e);
            }
            ffi::lua_setmetatable(s, -2);
            let t = Table::from_stack(-1, raw);
            ffi::lua_pop(s, 1);
            t.map(Value::Table)
        }
    })
}

/// `t` is a Vector3 (has the Vector3 metatable).
fn is_vec3_table(lua: &Lua, t: &Table) -> bool {
    match (t.metatable(), lua.app_data_ref::<Vec3Meta>()) {
        (Some(m), Some(v)) => m == v.0,
        _ => false,
    }
}

/// The vector held by `v` when it is a script Vector3 (a table whose metatable is named
/// "Vector3"; for code without the `Lua` at hand: saving, networking, the Inspector).
pub fn vec3_in(v: &Value) -> Option<Vec3> {
    let Value::Table(t) = v else {
        return None;
    };
    let named = t
        .metatable()
        .and_then(|m| m.raw_get::<Option<mlua::String>>("__name").ok().flatten())
        .is_some_and(|n| n.as_bytes() == b"Vector3".as_slice());
    if !named {
        return None;
    }
    Some(Vec3::new(
        t.raw_get("x").ok()?,
        t.raw_get("y").ok()?,
        t.raw_get("z").ok()?,
    ))
}

impl mlua::IntoLua for LVec3 {
    fn into_lua(self, lua: &Lua) -> Result<Value> {
        let meta = lua.app_data_ref::<Vec3Meta>();
        if let Some(m) = &meta
            && m.1.get()
        {
            return raw_vec3(lua, &m.0, self.0);
        }
        let t = lua.create_table_with_capacity(0, 3)?;
        t.raw_set("x", self.0.x)?;
        t.raw_set("y", self.0.y)?;
        t.raw_set("z", self.0.z)?;
        if let Some(m) = meta {
            t.set_metatable(Some(m.0.clone()))?;
        }
        Ok(Value::Table(t))
    }
}

impl FromLua for LVec3 {
    fn from_lua(value: Value, lua: &Lua) -> Result<Self> {
        match value {
            // A Vector3: plain fields (no metamethods to go through).
            Value::Table(t) if is_vec3_table(lua, &t) => Ok(LVec3(Vec3::new(
                t.raw_get("x")?,
                t.raw_get("y")?,
                t.raw_get("z")?,
            ))),
            Value::Table(t) => Ok(LVec3(Vec3::new(t.get("x")?, t.get("y")?, t.get("z")?))),
            other => Err(mlua::Error::runtime(format!(
                "expected Vector3, got {}",
                other.type_name()
            ))),
        }
    }
}

fn number(v: &Value) -> Option<f32> {
    match v {
        Value::Integer(i) => Some(*i as f32),
        Value::Number(n) => Some(*n as f32),
        _ => None,
    }
}

/// Accept either one Vector3 or three numbers.
pub fn vec_args(lua: &Lua, args: &[Value]) -> Result<Vec3> {
    match args {
        [a, b, c, ..] if number(a).is_some() => Ok(Vec3::new(
            number(a).unwrap_or(0.0),
            number(b).unwrap_or(0.0),
            number(c).unwrap_or(0.0),
        )),
        [v, ..] => Ok(LVec3::from_lua(v.clone(), lua)?.0),
        [] => Err(mlua::Error::runtime("expected a Vector3 or x, y, z")),
    }
}

// ---- Transform -----------------------------------------------------------------------------

#[derive(Clone, Copy)]
pub struct LTransform(pub Entity);

/// After a script moves an object with a Rigidbody (or above one), move the bodies too.
pub(crate) fn sync_body(w: &mut World, e: Entity) {
    if w.physics.has_body(e) {
        let (_, rot, pos) = w.scene.world_parts(e);
        w.physics.teleport(e, pos, rot);
    }
    w.physics.teleport_children(&w.scene, e);
    if w.physics2d.has_body(e) {
        let (_, rot, pos) = w.scene.world_parts(e);
        w.physics2d.teleport(e, pos, rot);
    }
}

/// `Err("object was destroyed")` when `e` is gone (a handle kept after `Destroy`).
pub(super) fn alive(w: &World, e: Entity) -> Result<()> {
    if w.scene.contains(e) {
        Ok(())
    } else {
        Err(missing())
    }
}

impl UserData for LTransform {
    fn add_fields<F: UserDataFields<Self>>(f: &mut F) {
        f.add_field_method_get("position", |lua, t| {
            with_world(lua, |w| {
                alive(w, t.0).map(|_| LVec3(w.scene.world_position(t.0)))
            })?
        });
        f.add_field_method_set("position", |lua, t, v: LVec3| {
            with_world(lua, |w| {
                alive(w, t.0)?;
                w.scene.set_world_position(t.0, v.0);
                sync_body(w, t.0);
                Ok(())
            })?
        });
        f.add_field_method_get("localPosition", |lua, t| {
            with_world(lua, |w| {
                alive(w, t.0).map(|_| LVec3(w.scene.transform(t.0).position))
            })?
        });
        f.add_field_method_set("localPosition", |lua, t, v: LVec3| {
            with_world(lua, |w| {
                alive(w, t.0)?;
                let mut tr = w.scene.transform(t.0);
                tr.position = v.0;
                w.scene.set_transform(t.0, tr);
                sync_body(w, t.0);
                Ok(())
            })?
        });
        f.add_field_method_get("eulerAngles", |lua, t| {
            with_world(lua, |w| {
                alive(w, t.0).map(|_| LVec3(quat_to_euler(w.scene.world_rotation(t.0))))
            })?
        });
        f.add_field_method_set("eulerAngles", |lua, t, v: LVec3| {
            with_world(lua, |w| {
                alive(w, t.0)?;
                w.scene.set_world_rotation(t.0, euler_to_quat(v.0));
                sync_body(w, t.0);
                Ok(())
            })?
        });
        f.add_field_method_get("localEulerAngles", |lua, t| {
            with_world(lua, |w| {
                alive(w, t.0).map(|_| LVec3(w.scene.transform(t.0).euler()))
            })?
        });
        f.add_field_method_set("localEulerAngles", |lua, t, v: LVec3| {
            with_world(lua, |w| {
                alive(w, t.0)?;
                let mut tr = w.scene.transform(t.0);
                tr.set_euler(v.0);
                w.scene.set_transform(t.0, tr);
                sync_body(w, t.0);
                Ok(())
            })?
        });
        f.add_field_method_get("localScale", |lua, t| {
            with_world(lua, |w| {
                alive(w, t.0).map(|_| LVec3(w.scene.transform(t.0).scale))
            })?
        });
        f.add_field_method_set("localScale", |lua, t, v: LVec3| {
            with_world(lua, |w| {
                alive(w, t.0)?;
                let mut tr = w.scene.transform(t.0);
                tr.scale = v.0;
                w.scene.set_transform(t.0, tr);
                Ok(())
            })?
        });
        for (name, axis) in [("forward", Vec3::Z), ("right", Vec3::X), ("up", Vec3::Y)] {
            f.add_field_method_get(name, move |lua, t| {
                with_world(lua, |w| {
                    alive(w, t.0).map(|_| LVec3(w.scene.world_rotation(t.0) * axis))
                })?
            });
        }
        f.add_field_method_get("parent", |lua, t| {
            with_world(lua, |w| {
                w.scene
                    .contains(t.0)
                    .then(|| w.scene.parent(t.0).map(LTransform))
                    .flatten()
            })
        });
        f.add_field_method_get("gameObject", |_, t| Ok(LGameObject(t.0)));
        f.add_field_method_get("name", |lua, t| {
            with_world(lua, |w| alive(w, t.0).map(|_| w.scene.name(t.0)))?
        });
        f.add_field_method_get("childCount", |lua, t| {
            with_world(lua, |w| alive(w, t.0).map(|_| w.scene.children(t.0).len()))?
        });
    }

    fn add_methods<M: UserDataMethods<Self>>(m: &mut M) {
        // GetChild(i): the i-th child (0-based, Scene Tree order), or an error past the end.
        m.add_method("GetChild", |lua, t, i: usize| {
            with_world(lua, |w| {
                alive(w, t.0)?;
                w.scene
                    .children(t.0)
                    .get(i)
                    .map(|c| LTransform(*c))
                    .ok_or_else(|| {
                        mlua::Error::runtime(format!("Transform.GetChild: no child {i}"))
                    })
            })?
        });
        // Find("Head/Camera"): a child by name, or a descendant by a slash-separated path;
        // nil when missing.
        m.add_method("Find", |lua, t, path: String| {
            with_world(lua, |w| {
                alive(w, t.0)?;
                let mut cur = t.0;
                for part in path.split('/').filter(|p| !p.is_empty()) {
                    let next = w
                        .scene
                        .children(cur)
                        .into_iter()
                        .find(|c| w.scene.name(*c) == part);
                    match next {
                        Some(c) => cur = c,
                        None => return Ok(None),
                    }
                }
                Ok((cur != t.0).then_some(LTransform(cur)))
            })?
        });
        // Translate in the object's own axes (Space.Self).
        m.add_method("Translate", |lua, t, args: Variadic<Value>| {
            let v = vec_args(lua, &args)?;
            with_world(lua, |w| {
                alive(w, t.0)?;
                let rot = w.scene.world_rotation(t.0);
                let p = w.scene.world_position(t.0) + rot * v;
                w.scene.set_world_position(t.0, p);
                sync_body(w, t.0);
                Ok(())
            })?
        });
        // Rotate by Euler degrees around the object's own axes.
        m.add_method("Rotate", |lua, t, args: Variadic<Value>| {
            let v = vec_args(lua, &args)?;
            with_world(lua, |w| {
                alive(w, t.0)?;
                let mut tr = w.scene.transform(t.0);
                tr.set_rotation(tr.rotation * euler_to_quat(v));
                w.scene.set_transform(t.0, tr);
                sync_body(w, t.0);
                Ok(())
            })?
        });
        m.add_method("LookAt", |lua, t, target: Value| {
            let point = match &target {
                Value::UserData(ud) if ud.is::<LTransform>() => {
                    let other = ud.borrow::<LTransform>()?.0;
                    with_world(lua, |w| w.scene.world_position(other))?
                }
                _ => LVec3::from_lua(target, lua)?.0,
            };
            with_world(lua, |w| {
                alive(w, t.0)?;
                let from = w.scene.world_position(t.0);
                let dir = (point - from).normalize_or_zero();
                if dir != Vec3::ZERO {
                    let up = if dir.y.abs() > 0.999 {
                        Vec3::Z
                    } else {
                        Vec3::Y
                    };
                    let q = glam::camera::lh::view::look_to_quat(dir, up).inverse();
                    w.scene.set_world_rotation(t.0, q);
                    sync_body(w, t.0);
                }
                Ok(())
            })?
        });
    }
}

// ---- GameObject ------------------------------------------------------------------------------

#[derive(Clone, Copy)]
pub struct LGameObject(pub Entity);

impl UserData for LGameObject {
    fn add_fields<F: UserDataFields<Self>>(f: &mut F) {
        f.add_field_method_get("name", |lua, g| {
            with_world(lua, |w| alive(w, g.0).map(|_| w.scene.name(g.0)))?
        });
        f.add_field_method_set("name", |lua, g, name: String| {
            with_world(lua, |w| {
                alive(w, g.0)?;
                w.scene.game_object_mut(g.0).name = name;
                Ok(())
            })?
        });
        f.add_field_method_get("tag", |lua, g| {
            with_world(lua, |w| {
                alive(w, g.0).map(|_| w.scene.game_object(g.0).tag.clone())
            })?
        });
        f.add_field_method_get("activeSelf", |lua, g| {
            with_world(lua, |w| {
                alive(w, g.0).map(|_| w.scene.game_object(g.0).active)
            })?
        });
        f.add_field_method_get("transform", |_, g| Ok(LTransform(g.0)));
        // So `hit.collider.gameObject` works on query hits.
        f.add_field_method_get("gameObject", |_, g| Ok(LGameObject(g.0)));
        f.add_field_method_get("layer", |lua, g| {
            with_world(lua, |w| {
                alive(w, g.0).map(|_| w.scene.game_object(g.0).layer as i64)
            })?
        });
        f.add_field_method_set("layer", |lua, g, layer: u8| {
            with_world(lua, |w| {
                alive(w, g.0)?;
                let layer = layer.min(31);
                w.scene.game_object_mut(g.0).layer = layer;
                w.physics.set_layer(g.0, layer);
                w.physics2d.set_layer(g.0, layer);
                Ok(())
            })?
        });
    }

    fn add_methods<M: UserDataMethods<Self>>(m: &mut M) {
        m.add_method("SetActive", |lua, g, on: bool| {
            with_world(lua, |w| {
                alive(w, g.0)?;
                w.scene.set_active(g.0, on);
                Ok(())
            })?
        });
        // SendCustomEvent(name, ...): runs the Custom Event node `name` of the object's Script
        // Graphs (and the `name` function of its Lua scripts) with the arguments, after this
        // callback.
        m.add_method(
            "SendCustomEvent",
            |lua, g, (name, args): (String, Variadic<Value>)| {
                let args = args
                    .into_iter()
                    .map(|a| crate::visual_script::lua_bridge::from_lua(lua, a))
                    .collect();
                with_world(lua, |w| {
                    w.graph_events
                        .push(crate::visual_script::runtime::CustomEvent {
                            target: Some(g.0),
                            name: std::rc::Rc::from(name.as_str()),
                            args,
                        })
                })
            },
        );
        // GetVariable(name): an Object variable of the object (set by its Script Graphs or
        // SetVariable), or nil.
        m.add_method("GetVariable", |lua, g, name: String| {
            match with_world(lua, |w| w.graph_vars.get(g.0, &name))? {
                Some(v) => crate::visual_script::lua_bridge::to_lua(lua, &v),
                None => Ok(Value::Nil),
            }
        });
        // SetVariable(name, value): set an Object variable, shared with the object's Script
        // Graphs.
        m.add_method("SetVariable", |lua, g, (name, value): (String, Value)| {
            let v = crate::visual_script::lua_bridge::from_lua(lua, value);
            with_world(lua, |w| w.graph_vars.set(g.0, &name, v))
        });
        m.add_method("CompareTag", |lua, g, tag: String| {
            with_world(lua, |w| {
                alive(w, g.0).map(|_| w.scene.game_object(g.0).tag == tag)
            })?
        });
        m.add_method("GetComponent", |lua, g, name: String| {
            let e = g.0;
            let kind = with_world(lua, |w| {
                alive(w, e)?;
                Ok::<_, mlua::Error>(match name.as_str() {
                    "Transform" => Some(0),
                    "Rigidbody" if w.scene.world.get::<&Rigidbody>(e).is_ok() => Some(1),
                    "AudioSource" if w.scene.world.get::<&AudioSource>(e).is_ok() => Some(2),
                    "Animation" if w.scene.world.get::<&Animation>(e).is_ok() => Some(3),
                    "ParticleSystem" if w.scene.world.get::<&ParticleSystem>(e).is_ok() => Some(4),
                    "Animator" if w.scene.world.get::<&crate::scene::Animator>(e).is_ok() => {
                        Some(5)
                    }
                    _ => None,
                })
            })??;
            match kind {
                Some(0) => lua.create_userdata(LTransform(e)).map(Value::UserData),
                Some(1) => lua.create_userdata(LRigidbody(e)).map(Value::UserData),
                Some(2) => lua.create_userdata(LAudioSource(e)).map(Value::UserData),
                Some(3) => lua.create_userdata(LAnimation(e)).map(Value::UserData),
                Some(5) => super::animator_api::component(lua, e),
                Some(_) => lua.create_userdata(LParticleSystem(e)).map(Value::UserData),
                None => other_component(lua, e, &name),
            }
        });
        // `AddComponent("Rigidbody")`: adds a default engine component (and what it requires)
        // and returns it like GetComponent; the existing one when the object has it.
        m.add_method("AddComponent", |lua, g, name: String| {
            let e = g.0;
            // A script ("Spin" or "Spin.lua"): added now, its instance (Awake, OnEnable) right
            // after this callback, so nil comes back; GetComponent finds it from then on.
            if super::component_ops::registry_name(&name).is_none() {
                return with_world(lua, |w| {
                    alive(w, e)?;
                    let files = if name.ends_with(".lua") || name.ends_with(".cs") {
                        vec![name.clone()]
                    } else {
                        vec![format!("{name}.lua"), format!("{name}.cs")]
                    };
                    let root = w.root.clone();
                    let path = files
                        .iter()
                        .find_map(|f| super::component_ops::find_script(&root, f))
                        .ok_or_else(|| {
                            mlua::Error::runtime(format!(
                                "AddComponent: '{name}' is neither a component nor a script under Assets"
                            ))
                        })?;
                    super::component_ops::add_script(w, e, path);
                    Ok(Value::Nil)
                })?;
            }
            with_world(lua, |w| {
                alive(w, e)?;
                super::component_ops::add(w, e, &name).map_err(mlua::Error::runtime)
            })??;
            let ud = lua.create_userdata(LGameObject(e))?;
            mlua::ObjectLike::call_method::<Value>(&ud, "GetComponent", name)
        });
        // `SendMessage(name [, value [, options]])`, `BroadcastMessage` (children too) and
        // `SendMessageUpwards` (parents too); see messages.rs.
        for (method, dir) in [
            ("SendMessage", 0),
            ("BroadcastMessage", 1),
            ("SendMessageUpwards", 2),
        ] {
            m.add_method(
                method,
                move |lua, g, (name, value, options): (String, Value, Option<i64>)| {
                    let found = super::messages::lua_send(lua, g.0, &name, value, dir)?;
                    if !found && options.unwrap_or(0) == 0 {
                        with_world(lua, |w| {
                            w.logs.push((
                                super::LogKind::Error,
                                format!("SendMessage {name} has no receiver!"),
                            ));
                        })?;
                    }
                    Ok(())
                },
            );
        }
        m.add_meta_method(MetaMethod::Eq, |_, a, b: LGameObjectArg| Ok(a.0 == b.0));
        m.add_meta_method(MetaMethod::ToString, |lua, g, ()| {
            with_world(lua, |w| {
                if w.scene.contains(g.0) {
                    w.scene.name(g.0)
                } else {
                    "null".into()
                }
            })
        });
    }
}

/// `GetComponent` for the components of the other API modules, then for a script by its name
/// (`GetComponent("Rotator")` is that object's `Rotator.lua` instance table); nil otherwise.
fn other_component(lua: &Lua, e: Entity, name: &str) -> Result<Value> {
    type Lookup = fn(&Lua, Entity, &str) -> Result<Option<Value>>;
    const LOOKUPS: [Lookup; 13] = [
        super::physics_api::component,
        super::ui_api::component,
        super::material_api::component,
        super::terrain_api::component,
        super::navigation_api::component,
        super::physics2d_api::component,
        super::rigging_api::component,
        super::vcam_api::component,
        super::timeline_api::component,
        super::camera_api::component,
        super::network_api::component,
        super::input_actions_api::component,
        super::player_manager_api::component,
    ];
    for lookup in LOOKUPS {
        if let Some(v) = lookup(lua, e, name)? {
            return Ok(v);
        }
    }
    Ok(super::script_instance(lua, e, name).map_or(Value::Nil, Value::Table))
}

/// Helper to compare GameObjects with `==`.
pub struct LGameObjectArg(Entity);

impl FromLua for LGameObjectArg {
    fn from_lua(value: Value, _: &Lua) -> Result<Self> {
        match value {
            Value::UserData(ud) => Ok(LGameObjectArg(ud.borrow::<LGameObject>()?.0)),
            _ => Err(mlua::Error::runtime("expected GameObject")),
        }
    }
}

// ---- Rigidbody --------------------------------------------------------------------------------

#[derive(Clone, Copy)]
pub struct LRigidbody(pub Entity);

/// Force modes as a velocity change for one fixed step (mass from the Rigidbody component,
/// so forces work before the physics engine has computed mass properties).
pub(crate) fn delta_velocity(w: &World, e: Entity, v: Vec3, mode: &str) -> Vec3 {
    let dt = w.physics.fixed_dt;
    let mass = w
        .scene
        .world
        .get::<&Rigidbody>(e)
        .map(|r| r.mass.max(1e-4))
        .unwrap_or(1.0);
    match mode {
        "Impulse" => v / mass,
        "VelocityChange" => v,
        "Acceleration" => v * dt,
        _ => v * dt / mass, // Force
    }
}

/// The impulse a force applies over one physics step in `mode` (Force, Impulse,
/// VelocityChange, Acceleration).
pub(crate) fn impulse_of(w: &World, e: Entity, v: Vec3, mode: &str) -> Vec3 {
    let mass = w
        .scene
        .world
        .get::<&Rigidbody>(e)
        .map(|r| r.mass.max(1e-4))
        .unwrap_or(1.0);
    delta_velocity(w, e, v, mode) * mass
}

fn force_args(lua: &Lua, args: &Variadic<Value>) -> Result<(Vec3, String)> {
    let mode = match args.last() {
        Some(Value::String(s)) => s.to_str()?.to_owned(),
        _ => "Force".to_owned(),
    };
    Ok((vec_args(lua, args)?, mode))
}

fn rigidbody_get<R>(lua: &Lua, e: Entity, f: impl FnOnce(&Rigidbody) -> R) -> Result<R> {
    with_world(lua, |w| {
        w.scene
            .world
            .get::<&Rigidbody>(e)
            .map(|b| f(&b))
            .map_err(|_| missing())
    })?
}

/// Change a Rigidbody setting and copy it onto the live body (drag, constraints, …).
fn rigidbody_edit(lua: &Lua, e: Entity, f: impl FnOnce(&mut Rigidbody)) -> Result<()> {
    with_world(lua, |w| {
        let rb = {
            let mut b = w
                .scene
                .world
                .get::<&mut Rigidbody>(e)
                .map_err(|_| missing())?;
            f(&mut b);
            b.clone()
        };
        w.physics.apply_body_settings(e, &rb);
        Ok(())
    })?
}

impl UserData for LRigidbody {
    fn add_fields<F: UserDataFields<Self>>(f: &mut F) {
        f.add_field_method_get("velocity", |lua, r| {
            with_world(lua, |w| LVec3(w.physics.velocity(r.0).unwrap_or_default()))
        });
        f.add_field_method_set("velocity", |lua, r, v: LVec3| {
            with_world(lua, |w| w.physics.set_velocity(r.0, v.0))
        });
        f.add_field_method_get("angularVelocity", |lua, r| {
            with_world(lua, |w| {
                LVec3(w.physics.angular_velocity(r.0).unwrap_or_default())
            })
        });
        f.add_field_method_set("angularVelocity", |lua, r, v: LVec3| {
            with_world(lua, |w| w.physics.set_angular_velocity(r.0, v.0))
        });
        f.add_field_method_get("mass", |lua, r| {
            with_world(lua, |w| {
                w.scene
                    .world
                    .get::<&Rigidbody>(r.0)
                    .map(|b| b.mass)
                    .unwrap_or(0.0)
            })
        });
        f.add_field_method_set("mass", |lua, r, mass: f32| {
            with_world(lua, |w| {
                let mass = mass.max(1e-4);
                if let Ok(mut b) = w.scene.world.get::<&mut Rigidbody>(r.0) {
                    b.mass = mass;
                }
                w.physics.set_mass(r.0, mass);
            })
        });
        f.add_field_method_get("gameObject", |_, r| Ok(LGameObject(r.0)));
        // Pose in the physics world (the Transform may be interpolated).
        f.add_field_method_get("position", |lua, r| {
            with_world(lua, |w| {
                alive(w, r.0)?;
                Ok(match w.physics.body_pose(r.0) {
                    Some((p, _)) => LVec3(p),
                    None => LVec3(w.scene.world_position(r.0)),
                })
            })?
        });
        f.add_field_method_get("isKinematic", |lua, r| {
            rigidbody_get(lua, r.0, |b| b.is_kinematic)
        });
        f.add_field_method_set("isKinematic", |lua, r, on: bool| {
            with_world(lua, |w| {
                if let Ok(mut b) = w.scene.world.get::<&mut Rigidbody>(r.0) {
                    b.is_kinematic = on;
                }
                w.physics.set_kinematic(r.0, on);
            })
        });
        f.add_field_method_get("useGravity", |lua, r| {
            rigidbody_get(lua, r.0, |b| b.use_gravity)
        });
        f.add_field_method_get("drag", |lua, r| rigidbody_get(lua, r.0, |b| b.drag));
        f.add_field_method_set("drag", |lua, r, v: f32| {
            rigidbody_edit(lua, r.0, |b| b.drag = v.max(0.0))
        });
        f.add_field_method_get("angularDrag", |lua, r| {
            rigidbody_get(lua, r.0, |b| b.angular_drag)
        });
        f.add_field_method_set("angularDrag", |lua, r, v: f32| {
            rigidbody_edit(lua, r.0, |b| b.angular_drag = v.max(0.0))
        });
        // RigidbodyConstraints bits (FreezePositionX = 2 … FreezeRotationZ = 64).
        f.add_field_method_get("constraints", |lua, r| {
            rigidbody_get(lua, r.0, |b| b.constraints())
        });
        f.add_field_method_set("constraints", |lua, r, bits: u32| {
            rigidbody_edit(lua, r.0, |b| b.set_constraints(bits))
        });
        f.add_field_method_get("freezeRotation", |lua, r| {
            rigidbody_get(lua, r.0, |b| b.freeze_rotation == [true; 3])
        });
        f.add_field_method_set("freezeRotation", |lua, r, on: bool| {
            rigidbody_edit(lua, r.0, |b| b.freeze_rotation = [on; 3])
        });
        f.add_field_method_get("worldCenterOfMass", |lua, r| {
            with_world(lua, |w| {
                alive(w, r.0)?;
                Ok(LVec3(
                    w.physics
                        .world_center_of_mass(r.0)
                        .unwrap_or_else(|| w.scene.world_position(r.0)),
                ))
            })?
        });
        f.add_field_method_set("useGravity", |lua, r, on: bool| {
            with_world(lua, |w| {
                if let Ok(mut b) = w.scene.world.get::<&mut Rigidbody>(r.0) {
                    b.use_gravity = on;
                }
                w.physics.set_use_gravity(r.0, on);
            })
        });
    }

    fn add_methods<M: UserDataMethods<Self>>(m: &mut M) {
        // MovePosition(v): kinematic bodies sweep there in the next step, pushing others.
        m.add_method("MovePosition", |lua, r, args: Variadic<Value>| {
            let p = vec_args(lua, &args)?;
            with_world(lua, |w| {
                alive(w, r.0)?;
                let rot = w.scene.world_rotation(r.0);
                let World { physics, scene, .. } = w;
                physics.move_body(scene, r.0, p, rot);
                Ok(())
            })?
        });
        // MoveRotation(euler): Euler angles in degrees (there is no Quaternion type).
        m.add_method("MoveRotation", |lua, r, args: Variadic<Value>| {
            let euler = vec_args(lua, &args)?;
            with_world(lua, |w| {
                alive(w, r.0)?;
                let pos = w.scene.world_position(r.0);
                let World { physics, scene, .. } = w;
                physics.move_body(scene, r.0, pos, euler_to_quat(euler));
                Ok(())
            })?
        });
        m.add_method("AddForce", |lua, r, args: Variadic<Value>| {
            let (v, mode) = force_args(lua, &args)?;
            with_world(lua, |w| {
                let dv = delta_velocity(w, r.0, v, &mode);
                let vel = w.physics.velocity(r.0).unwrap_or_default();
                w.physics.set_velocity(r.0, vel + dv);
            })
        });
        // AddForceAtPosition(force, position[, mode]): also turns the body.
        m.add_method(
            "AddForceAtPosition",
            |lua, r, (f, p, mode): (LVec3, LVec3, Option<String>)| {
                with_world(lua, |w| {
                    let impulse = impulse_of(w, r.0, f.0, mode.as_deref().unwrap_or("Force"));
                    w.physics.add_impulse_at_position(r.0, impulse, p.0);
                })
            },
        );
        // AddExplosionForce(force, position, radius[, upwardsModifier, mode])
        m.add_method(
            "AddExplosionForce",
            |lua, r, (force, p, radius, up, mode): (f32, LVec3, f32, Option<f32>, Option<String>)| {
                with_world(lua, |w| {
                    let push = w.physics.explosion_push(r.0, force, p.0, radius, up.unwrap_or(0.0));
                    if let Some(push) = push {
                        let dv = delta_velocity(w, r.0, push, mode.as_deref().unwrap_or("Force"));
                        let vel = w.physics.velocity(r.0).unwrap_or_default();
                        w.physics.set_velocity(r.0, vel + dv);
                    }
                })
            },
        );
        // GetPointVelocity(worldPoint): the body's velocity at that point (spin included).
        m.add_method("GetPointVelocity", |lua, r, args: Variadic<Value>| {
            let p = vec_args(lua, &args)?;
            with_world(lua, |w| LVec3(w.physics.point_velocity(r.0, p)))
        });
        m.add_method("AddRelativeForce", |lua, r, args: Variadic<Value>| {
            let (v, mode) = force_args(lua, &args)?;
            with_world(lua, |w| {
                let v = w.scene.world_rotation(r.0) * v;
                let dv = delta_velocity(w, r.0, v, &mode);
                let vel = w.physics.velocity(r.0).unwrap_or_default();
                w.physics.set_velocity(r.0, vel + dv);
            })
        });
        m.add_method("AddRelativeTorque", |lua, r, args: Variadic<Value>| {
            let (v, mode) = force_args(lua, &args)?;
            with_world(lua, |w| {
                let v = w.scene.world_rotation(r.0) * v;
                let dw = delta_velocity(w, r.0, v, &mode);
                let ang = w.physics.angular_velocity(r.0).unwrap_or_default();
                w.physics.set_angular_velocity(r.0, ang + dw);
            })
        });
        m.add_method("Sleep", |lua, r, ()| {
            with_world(lua, |w| w.physics.set_sleeping(r.0, true))
        });
        m.add_method("WakeUp", |lua, r, ()| {
            with_world(lua, |w| w.physics.set_sleeping(r.0, false))
        });
        m.add_method("IsSleeping", |lua, r, ()| {
            with_world(lua, |w| w.physics.is_sleeping(r.0))
        });
        m.add_method("AddTorque", |lua, r, args: Variadic<Value>| {
            let (v, mode) = force_args(lua, &args)?;
            with_world(lua, |w| {
                let dw = delta_velocity(w, r.0, v, &mode);
                let ang = w.physics.angular_velocity(r.0).unwrap_or_default();
                w.physics.set_angular_velocity(r.0, ang + dw);
            })
        });
    }
}

pub use super::audio_api::LAudioSource;

// ---- Animation --------------------------------------------------------------------------------

#[derive(Clone, Copy)]
pub struct LAnimation(pub Entity);

impl UserData for LAnimation {
    fn add_fields<F: UserDataFields<Self>>(f: &mut F) {
        f.add_field_method_get("isPlaying", |lua, a| {
            with_world(lua, |w| w.animation.is_playing(a.0))
        });
        f.add_field_method_get("time", |lua, a| with_world(lua, |w| w.animation.time(a.0)));
        f.add_field_method_set("time", |lua, a, t: f32| {
            with_world(lua, |w| w.animation.set_time(a.0, t))
        });
        f.add_field_method_get("speed", |lua, a| {
            with_world(lua, |w| w.animation.speed(a.0))
        });
        f.add_field_method_set("speed", |lua, a, v: f32| {
            with_world(lua, |w| w.animation.set_speed(a.0, v))
        });
        f.add_field_method_get("clip", |lua, a| {
            with_world(lua, |w| w.animation.current_clip(a.0))
        });
        f.add_field_method_get("enabled", |lua, a| {
            with_world(lua, |w| {
                w.scene
                    .world
                    .get::<&Animation>(a.0)
                    .map(|c| c.enabled)
                    .map_err(|_| missing())
            })?
        });
        f.add_field_method_set("enabled", |lua, a, v: bool| {
            with_world(lua, |w| {
                w.scene
                    .world
                    .get::<&mut Animation>(a.0)
                    .map(|mut c| c.enabled = v)
                    .map_err(|_| missing())
            })?
        });
        f.add_field_method_get("gameObject", |_, a| Ok(LGameObject(a.0)));
    }

    fn add_methods<M: UserDataMethods<Self>>(m: &mut M) {
        // Play([name]): the default clip, or the clip with that file name. Returns false if missing.
        m.add_method("Play", |lua, a, name: Option<String>| {
            with_world(lua, |w| {
                let World {
                    animation, scene, ..
                } = w;
                animation.play(scene, a.0, name.as_deref())
            })
        });
        m.add_method("Stop", |lua, a, ()| {
            with_world(lua, |w| w.animation.stop(a.0))
        });
        m.add_method("IsPlaying", |lua, a, name: String| {
            with_world(lua, |w| {
                w.animation.is_playing(a.0) && w.animation.current_clip(a.0) == Some(name)
            })
        });
    }
}

// ---- globals ----------------------------------------------------------------------------------

fn log(lua: &Lua, kind: LogKind, args: Variadic<Value>) -> Result<()> {
    let text = args
        .iter()
        .map(|v| match v {
            Value::String(s) => s.to_string_lossy(),
            other => other.to_string().unwrap_or_else(|_| format!("{other:?}")),
        })
        .collect::<Vec<_>>()
        .join(" ");
    // Logging must never fail, even outside a running frame.
    let _ = with_world(lua, |w| w.logs.push((kind, text)));
    Ok(())
}

/// Key of the marker table `ObjectField(kind)` makes (its value is the kind).
pub const OBJECT_FIELD_KEY: &str = "__misty_object_field";

/// The marker tables `ObjectField(...)` made in this state, as the keys of a weak table: a
/// script instance asks it on every read of a class default (a table lookup; it was a call
/// of `type` and one of `rawget`).
pub(super) fn object_fields(lua: &Lua) -> Result<Table> {
    const KEY: &str = "misty.object_fields";
    if let Some(t) = lua.named_registry_value::<Option<Table>>(KEY)? {
        return Ok(t);
    }
    let t = lua.create_table()?;
    let meta = lua.create_table()?;
    meta.set("__mode", "k")?;
    t.set_metatable(Some(meta))?;
    lua.set_named_registry_value(KEY, &t)?;
    Ok(t)
}

/// Register the global API tables in `lua`.
pub fn register(lua: &Lua) -> Result<()> {
    let g = lua.globals();

    // `target = ObjectField("Transform")` in a script class: an object slot in Properties,
    // nil until an object is set (kind: GameObject by default, Transform, a component or a
    // script name).
    g.set(
        "ObjectField",
        lua.create_function(|lua, kind: Option<String>| {
            let t = lua.create_table()?;
            t.set(
                OBJECT_FIELD_KEY,
                kind.unwrap_or_else(|| "GameObject".into()),
            )?;
            object_fields(lua)?.raw_set(&t, true)?;
            Ok(t)
        })?,
    )?;

    // Vector3 (tables with a shared metatable, see VECTOR3_LUA)
    let (meta, make): (Table, mlua::Function) =
        lua.load(VECTOR3_LUA).set_name("=Vector3").call(())?;
    lua.set_app_data(Vec3Meta(meta, std::cell::Cell::new(false)));
    let v3 = lua.create_table()?;
    v3.set("new", make)?;
    for (name, v) in [
        ("zero", Vec3::ZERO),
        ("one", Vec3::ONE),
        ("up", Vec3::Y),
        ("down", Vec3::NEG_Y),
        ("right", Vec3::X),
        ("left", Vec3::NEG_X),
        ("forward", Vec3::Z),
        ("back", Vec3::NEG_Z),
    ] {
        v3.set(name, LVec3(v))?;
    }
    v3.set(
        "Distance",
        lua.create_function(|_, (a, b): (LVec3, LVec3)| Ok(a.0.distance(b.0)))?,
    )?;
    v3.set(
        "Dot",
        lua.create_function(|_, (a, b): (LVec3, LVec3)| Ok(a.0.dot(b.0)))?,
    )?;
    v3.set(
        "Cross",
        lua.create_function(|_, (a, b): (LVec3, LVec3)| Ok(LVec3(a.0.cross(b.0))))?,
    )?;
    v3.set(
        "Lerp",
        lua.create_function(|_, (a, b, t): (LVec3, LVec3, f32)| {
            Ok(LVec3(a.0.lerp(b.0, t.clamp(0.0, 1.0))))
        })?,
    )?;
    g.set("Vector3", v3)?;
    super::ui_api::register(lua)?;
    super::attributes::register(lua)?;
    super::network_api::register(lua)?;
    super::render_settings_api::register(lua)?;
    super::light_probes_api::register(lua)?;
    super::vcam_api::register(lua)?;
    super::app_api::register(lua)?;
    super::accessibility_api::register(lua)?;
    super::terrain_api::register(lua)?;
    super::world_partition_api::register(lua)?;
    super::physics_api::register(lua)?;
    super::physics2d_api::register(lua)?;
    super::animator_ik_api::register(lua)?;
    super::audio_api::register(lua)?;
    super::water_api::register(lua)?;
    super::transform_group_api::register(lua)?;
    super::weather_api::register(lua)?;
    super::behaviour_tree_api::register(lua)?;

    // Debug / print
    let debug = lua.create_table()?;
    debug.set(
        "Log",
        lua.create_function(|lua, a: Variadic<Value>| log(lua, LogKind::Info, a))?,
    )?;
    debug.set(
        "LogWarning",
        lua.create_function(|lua, a: Variadic<Value>| log(lua, LogKind::Warning, a))?,
    )?;
    debug.set(
        "LogError",
        lua.create_function(|lua, a: Variadic<Value>| log(lua, LogKind::Error, a))?,
    )?;
    g.set("Debug", debug)?;
    g.set(
        "print",
        lua.create_function(|lua, a: Variadic<Value>| log(lua, LogKind::Info, a))?,
    )?;

    // Mathf
    let mathf = lua.create_table()?;
    mathf.set("PI", std::f64::consts::PI)?;
    mathf.set("Infinity", f64::INFINITY)?;
    mathf.set("Deg2Rad", std::f64::consts::PI / 180.0)?;
    mathf.set("Rad2Deg", 180.0 / std::f64::consts::PI)?;
    mathf.set(
        "Clamp",
        lua.create_function(|_, (v, lo, hi): (f64, f64, f64)| Ok(v.clamp(lo.min(hi), hi.max(lo))))?,
    )?;
    mathf.set(
        "Clamp01",
        lua.create_function(|_, v: f64| Ok(v.clamp(0.0, 1.0)))?,
    )?;
    mathf.set(
        "Lerp",
        lua.create_function(|_, (a, b, t): (f64, f64, f64)| Ok(a + (b - a) * t.clamp(0.0, 1.0)))?,
    )?;
    mathf.set("Abs", lua.create_function(|_, v: f64| Ok(v.abs()))?)?;
    mathf.set("Sin", lua.create_function(|_, v: f64| Ok(v.sin()))?)?;
    mathf.set("Cos", lua.create_function(|_, v: f64| Ok(v.cos()))?)?;
    mathf.set("Sqrt", lua.create_function(|_, v: f64| Ok(v.sqrt()))?)?;
    mathf.set(
        "Min",
        lua.create_function(|_, (a, b): (f64, f64)| Ok(a.min(b)))?,
    )?;
    mathf.set(
        "Max",
        lua.create_function(|_, (a, b): (f64, f64)| Ok(a.max(b)))?,
    )?;
    g.set("Mathf", mathf)?;

    // ForceMode
    let fm = lua.create_table()?;
    for m in ["Force", "Impulse", "VelocityChange", "Acceleration"] {
        fm.set(m, m)?;
    }
    g.set("ForceMode", fm)?;
    let rc = lua.create_table()?;
    for (name, bits) in [
        ("None", 0),
        ("FreezePositionX", 2),
        ("FreezePositionY", 4),
        ("FreezePositionZ", 8),
        ("FreezeRotationX", 16),
        ("FreezeRotationY", 32),
        ("FreezeRotationZ", 64),
        ("FreezePosition", 14),
        ("FreezeRotation", 112),
        ("FreezeAll", 126),
    ] {
        rc.set(name, bits)?;
    }
    g.set("RigidbodyConstraints", rc)?;

    // Time (values refreshed every frame by `refresh_time`)
    g.set("Time", lua.create_table()?)?;

    // Input
    let input = lua.create_table()?;
    input.set(
        "GetKey",
        lua.create_function(|lua, k: String| with_world(lua, |w| w.input.key(&k)))?,
    )?;
    input.set(
        "GetKeyDown",
        lua.create_function(|lua, k: String| with_world(lua, |w| w.input.key_down(&k)))?,
    )?;
    input.set(
        "GetKeyUp",
        lua.create_function(|lua, k: String| with_world(lua, |w| w.input.key_up(&k)))?,
    )?;
    input.set(
        "GetMouseButton",
        lua.create_function(|lua, b: usize| with_world(lua, |w| w.input.mouse(b)))?,
    )?;
    input.set(
        "GetMouseButtonDown",
        lua.create_function(|lua, b: usize| with_world(lua, |w| w.input.mouse_down(b)))?,
    )?;
    input.set(
        "GetMouseButtonUp",
        lua.create_function(|lua, b: usize| with_world(lua, |w| w.input.mouse_up(b)))?,
    )?;
    g.set("Input", input)?;
    super::camera_api::register(lua)?;
    super::cursor_api::register(lua)?;
    super::event_system_api::register(lua)?;
    super::player_manager_api::register(lua)?;
    super::recorder_api::register(lua)?;
    super::navigation_api::register(lua)?;
    super::save_api::register(lua)?;
    super::localization_api::register(lua)?;

    // GameObject.Find / Destroy
    let go = lua.create_table()?;
    go.set(
        "Find",
        lua.create_function(|lua, name: String| {
            with_world(lua, |w| w.scene.find_by_name(&name).map(LGameObject))
        })?,
    )?;
    g.set("GameObject", go)?;
    // Axes, buttons and tags (needs Input, its mousePosition lookup and GameObject).
    super::input_api::register(lua)?;
    super::input_actions_api::register(lua)?;
    g.set(
        "Instantiate",
        lua.create_function(|lua, args: Variadic<Value>| {
            let position = match args.get(1) {
                Some(v) if !v.is_nil() => Some(LVec3::from_lua(v.clone(), lua)?.0),
                _ => None,
            };
            let source = match args.first() {
                Some(Value::String(s)) => Source::Prefab(s.to_string_lossy()),
                Some(Value::UserData(ud)) if ud.is::<LGameObject>() => {
                    Source::Object(ud.borrow::<LGameObject>()?.0)
                }
                Some(Value::UserData(ud)) if ud.is::<LTransform>() => {
                    Source::Object(ud.borrow::<LTransform>()?.0)
                }
                _ => {
                    return Err(mlua::Error::runtime(
                        "Instantiate expects a prefab path or a GameObject",
                    ));
                }
            };
            with_world(lua, |w| instantiate(w, source, position))?.map(LGameObject)
        })?,
    )?;
    let options = lua.create_table()?;
    options.set("RequireReceiver", 0)?;
    options.set("DontRequireReceiver", 1)?;
    g.set("SendMessageOptions", options)?;
    g.set(
        "Destroy",
        lua.create_function(|lua, target: Value| {
            let e = match &target {
                Value::UserData(ud) if ud.is::<LGameObject>() => ud.borrow::<LGameObject>()?.0,
                Value::UserData(ud) if ud.is::<LTransform>() => ud.borrow::<LTransform>()?.0,
                // A script instance: that script is removed at the end of the frame.
                Value::Table(t) => {
                    let Some(Value::UserData(go)) = t.get::<Option<Value>>("gameObject")? else {
                        return Err(mlua::Error::runtime("Destroy expects a GameObject"));
                    };
                    let e = go.borrow::<LGameObject>()?.0;
                    let name = super::script_name_of(lua, e, t)
                        .ok_or_else(|| mlua::Error::runtime("Destroy: not a script instance"))?;
                    return with_world(lua, |w| {
                        w.destroy_scripts
                            .push((e, super::component_ops::ScriptSel::Name(name)))
                    });
                }
                _ => return Err(mlua::Error::runtime("Destroy expects a GameObject")),
            };
            with_world(lua, |w| w.destroy.push(e))
        })?,
    )?;
    // Keep an object (its root) and its scripts' state through single scene loads.
    g.set(
        "DontDestroyOnLoad",
        lua.create_function(|lua, target: Value| {
            let e = match &target {
                Value::UserData(ud) if ud.is::<LGameObject>() => ud.borrow::<LGameObject>()?.0,
                Value::UserData(ud) if ud.is::<LTransform>() => ud.borrow::<LTransform>()?.0,
                _ => {
                    return Err(mlua::Error::runtime(
                        "DontDestroyOnLoad expects a GameObject",
                    ));
                }
            };
            with_world(lua, |w| w.dont_destroy.push(e))
        })?,
    )?;

    // SceneManager / Application: loads are requests handled after the frame.
    super::scene_api::register(lua, &g)?;
    let app = lua.create_table()?;
    app.set(
        "Quit",
        lua.create_function(|lua, ()| with_world(lua, |w| w.requests.push(Request::Quit)))?,
    )?;
    // Named messages to the editor's own scripts (nothing in a built game).
    super::editor_link::register(lua, &app)?;
    // Scripting defines of the Build Profile (`Application.HasDefine("DEMO")`).
    app.set(
        "HasDefine",
        lua.create_function(|_, name: String| Ok(crate::build_profile::has_define(&name)))?,
    )?;
    app.set(
        "isDedicatedServer",
        crate::build_profile::has_define("MISTY_SERVER"),
    )?;
    app.set("isEditor", crate::build_profile::has_define("MISTY_EDITOR"))?;
    // `Application.persistentDataPath`: worked out when read (built games set their folder
    // at startup).
    let app_meta = lua.create_table()?;
    app_meta.set(
        "__index",
        lua.create_function(|lua, (_, key): (Value, String)| {
            if key == "persistentDataPath" {
                let root = with_world(lua, |w| w.root.clone())?;
                let path = crate::screen_capture::data_folder(&root);
                return Ok(Value::String(
                    lua.create_string(path.to_string_lossy().as_ref())?,
                ));
            }
            Ok(Value::Nil)
        })?,
    )?;
    app.set_metatable(Some(app_meta))?;
    g.set("Application", app)?;
    // ScreenCapture.CaptureScreenshot(filename[, superSize]): the frame being drawn is saved
    // as a PNG once it is finished.
    let capture = lua.create_table()?;
    capture.set(
        "CaptureScreenshot",
        lua.create_function(|lua, (name, size): (String, Option<i64>)| {
            let root = with_world(lua, |w| w.root.clone())?;
            crate::screen_capture::request(&root, &name, size.unwrap_or(1));
            Ok(())
        })?,
    )?;
    g.set("ScreenCapture", capture)?;
    crate::achievements::register_lua(lua)?;
    super::assets_api::register(lua)?;
    Ok(())
}

/// `Instantiate(path [, position])` for other APIs (`Assets.InstantiateAsync`).
pub(super) fn instantiate_prefab_path(
    w: &mut World,
    path: &str,
    position: Option<Vec3>,
) -> Result<Entity> {
    instantiate(w, Source::Prefab(path.to_owned()), position)
}

/// The prefabs a game instantiates by path: each file is read and parsed once, and again when
/// it changes (a prefab edited while the game plays). A gun that fires a bullet prefab does not
/// read its file for every shot.
#[derive(Default)]
pub struct PrefabCache {
    loaded: std::collections::HashMap<String, (Option<std::time::SystemTime>, std::rc::Rc<Prefab>)>,
}

impl PrefabCache {
    fn get(
        &mut self,
        root: &std::path::Path,
        path: &str,
    ) -> std::result::Result<std::rc::Rc<Prefab>, String> {
        if let Some((stamp, prefab)) = self.loaded.get(path) {
            let file = root.join(path);
            if crate::vfs::modified(&file) == *stamp {
                return Ok(prefab.clone());
            }
        }
        let file = crate::vfs::project_file(root, path)?;
        // The time first: a file written while it is read is read again next time.
        let stamp = crate::vfs::modified(&file);
        let prefab = std::rc::Rc::new(Prefab::load(&file)?);
        self.loaded.insert(path.to_owned(), (stamp, prefab.clone()));
        Ok(prefab)
    }
}

pub(super) enum Source {
    /// Project-relative `.prefab` path.
    Prefab(String),
    Object(Entity),
}

/// Copy a prefab or object to a new root object named "Name(Clone)", with physics bodies.
/// Script instances are created by the host after the current callback.
pub(super) fn instantiate(w: &mut World, source: Source, position: Option<Vec3>) -> Result<Entity> {
    let e = match source {
        Source::Prefab(path) => {
            let prefab = w
                .prefabs
                .get(&w.root, &path)
                .map_err(mlua::Error::runtime)?;
            // Runtime copies are plain objects, not linked instances.
            let e = w.scene.instantiate_prefab_as(&prefab, prefab.name(), None);
            // Save games recreate it from its prefab.
            w.save.spawned.push((e, path));
            e
        }
        Source::Object(src) => {
            alive(w, src)?;
            let world = w.scene.world_matrix(src);
            let e = w.scene.copy_subtree(src, None);
            // Same world placement as the original, now at the root.
            let (scale, rot, pos) = world.to_scale_rotation_translation();
            let mut t = w.scene.transform(e);
            t.position = pos;
            t.scale = scale;
            t.set_rotation(rot);
            w.scene.set_transform(e, t);
            w.scene.unlink_prefab(e);
            crate::save::fresh_ids_in(&mut w.scene, e);
            e
        }
    };
    let name = format!("{}(Clone)", w.scene.name(e));
    w.scene.game_object_mut(e).name = name;
    if let Some(p) = position {
        w.scene.set_world_position(e, p);
    }
    w.physics.add_subtree(&w.scene, e);
    w.physics2d.add_subtree(&w.scene, e);
    w.spawned.push(e);
    Ok(e)
}

/// Copy the current frame's time into the `Time` table.
pub fn refresh_time(lua: &Lua, w: &World) -> Result<()> {
    let t: Table = lua.globals().get("Time")?;
    t.set("deltaTime", w.time.delta)?;
    t.set("unscaledDeltaTime", w.time.unscaled_delta)?;
    t.set("time", w.time.time)?;
    t.set("frameCount", w.time.frame)?;
    t.set("timeScale", w.time.time_scale)?;
    t.set("fixedDeltaTime", w.physics.fixed_dt)?;
    Ok(())
}
