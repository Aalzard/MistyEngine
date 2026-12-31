//! `Application.SendToEditor("name", values…)`: named messages from a running game to the
//! editor's own scripts (`Editor.OnMessage`). A built game has no editor, so nothing is kept
//! there.
//!
//! Values travel as JSON, since the game and the editor scripts live in separate Lua states
//! (and C# scripts send too): numbers, booleans, strings, nil, Vector3, Color, and tables of
//! those.

use mlua::{IntoLua, Lua, Result, Value};
use serde_json::{Value as J, json};

use super::World;
use super::api::{LVec3, vec3_in, with_world};
use super::ui_api::LColor;

/// Messages kept until the editor takes them; a game that floods it loses the rest.
pub const MAX_QUEUED: usize = 1000;
/// Tables inside tables that still travel.
const MAX_DEPTH: usize = 8;

/// A message from the game: its name and values.
#[derive(Clone, Debug, PartialEq)]
pub struct EditorMessage {
    pub name: String,
    pub values: Vec<J>,
}

/// Keep a message for the editor (dropped in a built game).
pub(super) fn send(w: &mut World, name: String, values: Vec<J>) {
    if crate::build_profile::has_define("MISTY_EDITOR") && w.editor_messages.len() < MAX_QUEUED {
        w.editor_messages.push(EditorMessage { name, values });
    }
}

pub(super) fn register(lua: &Lua, app: &mlua::Table) -> Result<()> {
    app.set(
        "SendToEditor",
        lua.create_function(|lua, (name, values): (String, mlua::Variadic<Value>)| {
            let values = values
                .iter()
                .map(to_json)
                .collect::<Option<Vec<J>>>()
                .ok_or_else(|| {
                    mlua::Error::runtime(
                        "Application.SendToEditor: only numbers, booleans, strings, nil, \
                         Vector3, Color and tables of them can be sent",
                    )
                })?;
            with_world(lua, |w| send(w, name, values))
        })?,
    )
}

/// A Lua value as JSON; `None` for one that can't leave its Lua state (a function, an object).
pub fn to_json(v: &Value) -> Option<J> {
    encode(v, 0)
}

fn encode(v: &Value, depth: usize) -> Option<J> {
    Some(match v {
        Value::Nil => J::Null,
        Value::Boolean(b) => json!(b),
        Value::Integer(i) => json!(i),
        Value::Number(n) if n.is_finite() => json!(n),
        Value::String(s) => json!(s.to_string_lossy()),
        Value::UserData(ud) if ud.is::<LColor>() => {
            let [r, g, b, a] = ud.borrow::<LColor>().ok()?.0;
            json!({ "type": "Color", "r": r, "g": g, "b": b, "a": a })
        }
        Value::Table(t) => {
            if let Some(p) = vec3_in(v) {
                return Some(json!({ "type": "Vector3", "x": p.x, "y": p.y, "z": p.z }));
            }
            if depth >= MAX_DEPTH {
                return None;
            }
            let len = t.raw_len();
            let count = t.pairs::<Value, Value>().count();
            if len > 0 && count == len {
                let mut list = Vec::with_capacity(len);
                for i in 1..=len {
                    list.push(encode(&t.raw_get(i).ok()?, depth + 1)?);
                }
                return Some(J::Array(list));
            }
            let mut map = serde_json::Map::new();
            for pair in t.pairs::<Value, Value>() {
                let (k, v) = pair.ok()?;
                let k = match k {
                    Value::String(s) => s.to_string_lossy(),
                    Value::Integer(i) => i.to_string(),
                    _ => return None,
                };
                map.insert(k, encode(&v, depth + 1)?);
            }
            J::Object(map)
        }
        _ => return None,
    })
}

/// The Lua value of [`to_json`]'s output (in any Lua state with the game API).
pub fn from_json(lua: &Lua, v: &J) -> Result<Value> {
    let f = |o: &serde_json::Map<String, J>, k: &str| {
        o.get(k).and_then(J::as_f64).unwrap_or(0.0) as f32
    };
    Ok(match v {
        J::Null => Value::Nil,
        J::Bool(b) => Value::Boolean(*b),
        J::Number(n) => match n.as_i64() {
            Some(i) => Value::Integer(i),
            None => Value::Number(n.as_f64().unwrap_or(0.0)),
        },
        J::String(s) => Value::String(lua.create_string(s)?),
        J::Array(list) => {
            let t = lua.create_table()?;
            for (i, v) in list.iter().enumerate() {
                t.raw_set(i + 1, from_json(lua, v)?)?;
            }
            Value::Table(t)
        }
        J::Object(o) => match o.get("type").and_then(J::as_str) {
            Some("Vector3") => {
                LVec3(glam::Vec3::new(f(o, "x"), f(o, "y"), f(o, "z"))).into_lua(lua)?
            }
            Some("Color") => {
                let c = LColor([f(o, "r"), f(o, "g"), f(o, "b"), f(o, "a")]);
                Value::UserData(lua.create_userdata(c)?)
            }
            _ => {
                let t = lua.create_table()?;
                for (k, v) in o {
                    t.raw_set(k.as_str(), from_json(lua, v)?)?;
                }
                Value::Table(t)
            }
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_survive_the_trip_between_lua_states() {
        let (from, to) = (Lua::new(), Lua::new());
        super::super::api::register(&from).unwrap();
        super::super::api::register(&to).unwrap();
        let v: Value = from
            .load("return { hp = 3, name = 'A', on = true, list = { 1, 2.5 }, at = Vector3.new(1, 2, 3), c = Color.new(1, 0, 0.5, 1) }")
            .eval()
            .unwrap();
        let back = from_json(&to, &to_json(&v).unwrap()).unwrap();
        to.globals().set("v", back).unwrap();
        let text: String = to
            .load("return v.hp .. v.name .. tostring(v.on) .. v.list[2] .. (v.at + Vector3.new(1, 0, 0)).x .. v.c.b")
            .eval()
            .unwrap();
        assert_eq!(text, "3Atrue2.52.00.5");
        // What can't travel is refused, and so is a table that contains itself.
        let f: Value = from.load("return function() end").eval().unwrap();
        assert!(to_json(&f).is_none());
        let loops: Value = from.load("local t = {} t.t = t return t").eval().unwrap();
        assert!(to_json(&loops).is_none());
    }
}
