//! `ProjectSettings`, `EditorQuality` and `EditorPreferences`: the values of the editor's
//! settings windows, by name.
//!
//! Project settings go through their JSON form, so every setting has a path without a list to
//! keep: `physics.gravity`, `player.company_name`, `quality.levels.2.shadow_distance` (lists
//! count from 1, as in Lua). Upper case and underscores don't matter
//! (`player.companyName`).

use misty_engine::scripting::editor_link::{from_json, to_json};
use misty_engine::settings::ProjectSettings;
use mlua::{Lua, Result, Value};
use serde_json::{Value as J, json};

use super::with_state;
use crate::state::EditorState;

type Text<T> = std::result::Result<T, String>;

fn err(text: impl std::fmt::Display) -> mlua::Error {
    mlua::Error::runtime(text)
}

pub fn register(lua: &Lua) -> Result<()> {
    project(lua)?;
    quality(lua)?;
    preferences(lua)
}

// ---- paths -------------------------------------------------------------------------------------

/// Settings as JSON, with the pages the file leaves out while they are at their defaults.
fn settings_json(s: &ProjectSettings) -> J {
    let mut v = serde_json::to_value(s).unwrap_or_default();
    if let Some(o) = v.as_object_mut() {
        let mut page = |name: &str, value: Option<J>| {
            if let Some(value) = value {
                o.entry(name).or_insert(value);
            }
        };
        page("physics2d", serde_json::to_value(&s.physics2d).ok());
        page(
            "sorting_layers",
            serde_json::to_value(&s.sorting_layers).ok(),
        );
        let player = s.player.clone().unwrap_or_default();
        page("player", serde_json::to_value(player).ok());
        page("quality", serde_json::to_value(&s.quality).ok());
        page(
            "default_presets",
            serde_json::to_value(&s.default_presets).ok(),
        );
        page("localization", serde_json::to_value(&s.localization).ok());
    }
    v
}

/// How names are compared: `companyName` is `company_name`.
fn plain(name: &str) -> String {
    name.chars()
        .filter(|c| *c != '_')
        .flat_map(char::to_lowercase)
        .collect()
}

/// The value one step into `v`.
fn step<'a>(v: &'a mut J, name: &str) -> Option<&'a mut J> {
    match v {
        J::Object(o) => {
            let key = match o.contains_key(name) {
                true => name.to_owned(),
                false => {
                    let name = plain(name);
                    o.keys().find(|k| plain(k) == name)?.clone()
                }
            };
            o.get_mut(&key)
        }
        J::Array(list) => {
            let i: usize = name.parse().ok()?;
            list.get_mut(i.checked_sub(1)?)
        }
        _ => None,
    }
}

fn at<'a>(v: &'a mut J, path: &str) -> Option<&'a mut J> {
    path.split('.').try_fold(v, |v, name| step(v, name.trim()))
}

/// Every path under `v` that holds a value (lists of plain values are one value).
fn leaves(v: &J, path: &str, out: &mut Vec<String>) {
    let join = |k: &str| match path.is_empty() {
        true => k.to_owned(),
        false => format!("{path}.{k}"),
    };
    match v {
        J::Object(o) if !o.is_empty() => {
            for (k, v) in o {
                leaves(v, &join(k), out);
            }
        }
        J::Array(list) if list.iter().any(J::is_object) => {
            for (i, v) in list.iter().enumerate() {
                leaves(v, &join(&(i + 1).to_string()), out);
            }
        }
        _ => out.push(path.to_owned()),
    }
}

/// `new` in the form the setting has: a Vector3 or Color for a list of numbers, a whole number
/// where the old one is whole.
fn shaped(new: J, old: &J) -> J {
    match (&new, old) {
        (J::Object(o), J::Array(list)) if o.contains_key("type") => {
            let keys: &[&str] = match o.get("type").and_then(J::as_str) {
                Some("Vector3") => &["x", "y", "z"],
                _ => &["r", "g", "b", "a"],
            };
            let keys = keys.iter().take(list.len());
            J::Array(keys.filter_map(|k| o.get(*k).cloned()).collect())
        }
        (J::Number(n), J::Number(o)) if o.is_i64() || o.is_u64() => match n.as_f64() {
            Some(f) if f.fract() == 0.0 => json!(f as i64),
            _ => new,
        },
        // An empty Lua table is an empty list or an empty object.
        (J::Object(o), J::Array(_)) if o.is_empty() => J::Array(Vec::new()),
        _ => new,
    }
}

fn project_set(st: &mut EditorState, path: &str, new: J) -> Text<()> {
    let mut all = settings_json(&st.project_settings);
    let slot = at(&mut all, path)
        .ok_or_else(|| format!("there is no setting \"{path}\" (see ProjectSettings.List())"))?;
    *slot = shaped(new, slot);
    let next: ProjectSettings =
        serde_json::from_value(all).map_err(|e| format!("\"{path}\" can't be that: {e}"))?;
    st.project_settings = next;
    crate::project_settings::changed(st);
    Ok(())
}

fn project(lua: &Lua) -> Result<()> {
    let t = lua.create_table()?;
    t.set(
        "Get",
        lua.create_function(|lua, path: String| {
            let mut all = with_state(lua, |st| settings_json(&st.project_settings))?;
            match at(&mut all, &path) {
                Some(v) => from_json(lua, v),
                None => Err(err(format!(
                    "there is no setting \"{path}\" (see ProjectSettings.List())"
                ))),
            }
        })?,
    )?;
    t.set(
        "Set",
        lua.create_function(|lua, (path, v): (String, Value)| {
            let new = to_json(&v).ok_or_else(|| err(format!("\"{path}\" can't be that")))?;
            with_state(lua, |st| project_set(st, &path, new))?.map_err(err)
        })?,
    )?;
    t.set(
        "List",
        lua.create_function(|lua, ()| {
            let all = with_state(lua, |st| settings_json(&st.project_settings))?;
            let mut out = Vec::new();
            leaves(&all, "", &mut out);
            Ok(out)
        })?,
    )?;
    lua.globals().set("ProjectSettings", t)
}

// ---- quality -----------------------------------------------------------------------------------

/// The number of the level called `level`, or of the level in use.
fn level_index(st: &EditorState, level: Option<&str>) -> Text<usize> {
    let levels = &st.project_settings.quality.levels;
    match level {
        None => Ok(misty_engine::quality::level().min(levels.len().saturating_sub(1))),
        Some(name) => levels
            .iter()
            .position(|l| l.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| format!("there is no quality level \"{name}\"")),
    }
}

fn quality(lua: &Lua) -> Result<()> {
    let t = lua.create_table()?;
    t.set(
        "Get",
        lua.create_function(|lua, (name, level): (String, Option<String>)| {
            let v = with_state(lua, |st| {
                let i = level_index(st, level.as_deref())?;
                let mut all = settings_json(&st.project_settings);
                at(&mut all, &format!("quality.levels.{}.{name}", i + 1))
                    .cloned()
                    .ok_or_else(|| format!("there is no quality setting \"{name}\""))
            })?;
            from_json(lua, &v.map_err(err)?)
        })?,
    )?;
    t.set(
        "Set",
        lua.create_function(|lua, (name, v, level): (String, Value, Option<String>)| {
            let new = to_json(&v).ok_or_else(|| err(format!("\"{name}\" can't be that")))?;
            with_state(lua, |st| {
                let i = level_index(st, level.as_deref())?;
                project_set(st, &format!("quality.levels.{}.{name}", i + 1), new)
            })?
            .map_err(err)
        })?,
    )?;
    t.set(
        "Levels",
        lua.create_function(|lua, ()| {
            with_state(lua, |st| {
                let levels = st.project_settings.quality.levels.iter();
                levels.map(|l| l.name.clone()).collect::<Vec<_>>()
            })
        })?,
    )?;
    super::control_api::properties(
        lua,
        &t,
        "EditorQuality",
        |st, key| {
            let levels = &st.project_settings.quality.levels;
            let now = levels.get(misty_engine::quality::level());
            (key == "level").then(|| json!(now.map(|l| &l.name)))
        },
        |st, key, v, _| {
            if key != "level" {
                return Err("there is no such property to set".into());
            }
            let name = super::control_api::as_text(v)?;
            let i = level_index(st, Some(&name))?;
            misty_engine::quality::install(&st.project_settings.quality, i);
            Ok(())
        },
    )?;
    lua.globals().set("EditorQuality", t)
}

// ---- preferences -------------------------------------------------------------------------------

/// Edit ▸ Preferences, by name. The Code Editor's own are `code_editor.<name>`.
const PREFERENCES: [&str; 10] = [
    "language",
    "ui_scale",
    "font_scale",
    "theme",
    "vsync",
    "check_updates",
    "console_lines",
    "console_log_file",
    "autosave",
    "autosave_minutes",
];

fn preference(st: &EditorState, name: &str) -> Option<J> {
    if let Some(rest) = name.strip_prefix("code_editor.") {
        let mut v = serde_json::to_value(&st.code_editor.settings).ok()?;
        return at(&mut v, rest).cloned();
    }
    let name = plain(name);
    let known = PREFERENCES.into_iter().find(|p| plain(p) == name)?;
    Some(match known {
        "language" => json!(crate::i18n::language().code()),
        "ui_scale" => json!(st.ui_scale.value),
        "font_scale" => json!(
            st.editor_scripts
                .control
                .font_scale
                .unwrap_or(st.appearance.fonts.scale)
        ),
        "theme" => json!(st.appearance.choice.to_setting()),
        "vsync" => json!(
            st.game_view
                .vsync
                .unwrap_or_else(crate::hub::config::editor_vsync)
        ),
        "check_updates" => json!(st.updater.check_at_startup),
        "console_lines" => json!(st.console.capacity()),
        "console_log_file" => json!(st.console.log_file().is_some()),
        "autosave" => json!(st.autosave.prefs.enabled),
        _ => json!(st.autosave.prefs.interval_minutes),
    })
}

fn set_preference(st: &mut EditorState, name: &str, v: &Value) -> Text<()> {
    use super::control_api::{as_bool, as_number, as_text};
    use crate::theme::custom::Choice;
    let unknown = || format!("there is no preference \"{name}\" (see EditorPreferences.List())");
    if let Some(rest) = name.strip_prefix("code_editor.") {
        let mut all = serde_json::to_value(&st.code_editor.settings).map_err(|e| e.to_string())?;
        let slot = at(&mut all, rest).ok_or_else(unknown)?;
        *slot = shaped(to_json(v).ok_or("can't be that")?, slot);
        st.code_editor.settings =
            serde_json::from_value(all).map_err(|e| format!("{name} can't be that: {e}"))?;
        st.code_editor.settings_changed();
        return Ok(());
    }
    let key = plain(name);
    let known = PREFERENCES.into_iter().find(|p| plain(p) == key);
    match known.ok_or_else(unknown)? {
        "language" => {
            let code = as_text(v)?;
            let lang = crate::i18n::Language::from_code(&code)
                .ok_or_else(|| format!("there is no language \"{code}\""))?;
            crate::i18n::choose(lang)
        }
        "ui_scale" => st.ui_scale.set(as_number(v)? as f32),
        "font_scale" => {
            st.editor_scripts.control.font_scale = Some(as_number(v)? as f32);
            Ok(())
        }
        "theme" => {
            let text = as_text(v)?;
            let choice = Choice::from_setting(&text);
            if choice.to_setting() != text || st.appearance.store.palette(&choice).is_none() {
                return Err(format!("there is no theme \"{text}\""));
            }
            st.appearance.choose(choice)
        }
        "vsync" => {
            let on = as_bool(v)?;
            st.game_view.vsync = Some(on);
            crate::hub::config::set_editor_vsync(on)
        }
        "check_updates" => st.updater.set_check_at_startup(as_bool(v)?),
        "console_lines" => {
            st.console.set_capacity(as_number(v)?.max(0.0) as usize);
            crate::hub::config::set_console_lines(st.console.capacity())
        }
        "console_log_file" => {
            let on = as_bool(v)?;
            crate::panels::console::set_log_file(&mut st.console, &st.project.root, on);
            Ok(())
        }
        "autosave" => {
            st.autosave.prefs.enabled = as_bool(v)?;
            st.autosave.prefs.save()
        }
        _ => {
            st.autosave.prefs.interval_minutes = as_number(v)?.clamp(1.0, 1440.0) as u32;
            st.autosave.prefs.save()
        }
    }
}

fn preferences(lua: &Lua) -> Result<()> {
    let t = lua.create_table()?;
    t.set(
        "Get",
        lua.create_function(|lua, name: String| {
            match with_state(lua, |st| preference(st, &name))? {
                Some(v) => from_json(lua, &v),
                None => Err(err(format!(
                    "there is no preference \"{name}\" (see EditorPreferences.List())"
                ))),
            }
        })?,
    )?;
    t.set(
        "Set",
        lua.create_function(|lua, (name, v): (String, Value)| {
            with_state(lua, |st| set_preference(st, &name, &v))?.map_err(err)
        })?,
    )?;
    t.set(
        "List",
        lua.create_function(|lua, ()| {
            let code = with_state(lua, |st| {
                serde_json::to_value(&st.code_editor.settings).ok()
            })?;
            let mut out: Vec<String> = PREFERENCES.map(str::to_owned).to_vec();
            if let Some(v) = code {
                leaves(&v, "code_editor", &mut out);
            }
            Ok(out)
        })?,
    )?;
    lua.globals().set("EditorPreferences", t)
}
