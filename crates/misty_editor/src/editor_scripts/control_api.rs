//! The Lua side of `control`: `EditorWindow`, `EditorPanels`, `GameView`, `EditorCursor`,
//! `PlayMode`, `Shortcut`, `EditorCommands`, `Overlay`, and `Editor.On` / `Editor.OnMessage`.

use egui::ViewportCommand;
use misty_engine::scripting::editor_link::from_json;
use misty_engine::scripting::{CursorLockMode, CursorState};
use mlua::{Function, Lua, Result, Table, Value};
use serde_json::{Value as J, json};

use super::api::{current_file, registry_mut};
use super::control::{CommandHook, EVENTS, Hook, HookKey, Place, SAFE_KEYS, When, command_key};
use super::with_state;
use crate::actions::{Action, PlayCommand};
use crate::layout::Tab;
use crate::layouts::LayoutRef;
use crate::panels::game;
use crate::state::{EditorState, PlayState};

type Text<T> = std::result::Result<T, String>;

fn err(text: impl std::fmt::Display) -> mlua::Error {
    mlua::Error::runtime(text)
}

/// Read a property: `None` when there is none of that name.
type Get = fn(&EditorState, &str) -> Option<J>;
/// Write a property for the script file (the last argument).
type Set = fn(&mut EditorState, &str, &Value, &str) -> Text<()>;

/// Give `table` properties: `name.x` reads and `name.x = v` writes, and a misspelt one is an
/// error instead of a silent nil.
pub(super) fn properties(
    lua: &Lua,
    table: &Table,
    name: &'static str,
    get: Get,
    set: Set,
) -> Result<()> {
    let meta = lua.create_table()?;
    meta.set(
        "__index",
        lua.create_function(move |lua, (_, key): (Table, String)| {
            match with_state(lua, |st| get(st, &key))? {
                Some(v) => from_json(lua, &v),
                None => Err(err(format!("{name} has no \"{key}\""))),
            }
        })?,
    )?;
    meta.set(
        "__newindex",
        lua.create_function(move |lua, (_, key, v): (Table, String, Value)| {
            let file = current_file(lua);
            with_state(lua, |st| set(st, &key, &v, &file))?
                .map_err(|e| err(format!("{name}.{key}: {e}")))
        })?,
    )?;
    table.set_metatable(Some(meta))
}

/// A function on `table` that reaches the editor state; its text error becomes a Lua error.
macro_rules! method {
    ($lua:expr, $table:expr, $name:literal, |$st:ident, $file:ident, $args:pat_param| : $ty:ty => $body:expr) => {
        $table.set(
            $name,
            $lua.create_function(|lua, $args: $ty| {
                let $file = current_file(lua);
                let _ = &$file;
                with_state(lua, |$st| $body)?.map_err(|e: String| err(format!("{}: {e}", $name)))
            })?,
        )?;
    };
}

pub(super) fn as_bool(v: &Value) -> Text<bool> {
    v.as_boolean().ok_or_else(|| "takes true or false".into())
}

pub(super) fn as_number(v: &Value) -> Text<f64> {
    v.as_number()
        .or_else(|| v.as_integer().map(|i| i as f64))
        .filter(|n| n.is_finite())
        .ok_or_else(|| "takes a number".into())
}

pub(super) fn as_text(v: &Value) -> Text<String> {
    match v {
        Value::String(s) => Ok(s.to_string_lossy()),
        _ => Err("takes a text".into()),
    }
}

const NO_PROPERTY: &str = "there is no such property to set";

pub fn register(lua: &Lua) -> Result<()> {
    window(lua)?;
    panels(lua)?;
    game_view(lua)?;
    cursor(lua)?;
    play_mode(lua)?;
    shortcut(lua)?;
    commands(lua)?;
    overlay(lua)?;
    events(lua)
}

// ---- EditorWindow ------------------------------------------------------------------------------

fn window(lua: &Lua) -> Result<()> {
    let t = lua.create_table()?;
    method!(lua, t, "SetPosition", |st, file, (x, y)|: (f64, f64) => {
        place(st, &file, Some([x, y]), None)
    });
    method!(lua, t, "SetSize", |st, file, (w, h)|: (f64, f64) => {
        place(st, &file, None, Some([w, h]))
    });
    method!(lua, t, "Focus", |st, file, ()|: () => {
        st.editor_scripts.control.send(ViewportCommand::Focus);
        Ok(())
    });
    properties(lua, &t, "EditorWindow", window_get, window_set)?;
    lua.globals().set("EditorWindow", t)
}

fn window_get(st: &EditorState, key: &str) -> Option<J> {
    let c = &st.editor_scripts.control;
    let w = &c.window;
    Some(match key {
        "fullScreen" => json!(st.window_full_screen()),
        "maximized" => json!(w.maximized),
        "minimized" => json!(w.minimized),
        "focused" => json!(w.focused),
        "x" => json!(w.position[0]),
        "y" => json!(w.position[1]),
        "width" => json!(w.size[0]),
        "height" => json!(w.size[1]),
        "monitorWidth" => json!(w.monitor[0]),
        "monitorHeight" => json!(w.monitor[1]),
        "scale" => json!(w.scale),
        "titleBar" => json!(c.bars.title),
        "menuBar" => json!(c.bars.menu),
        "toolBar" => json!(c.bars.toolbar),
        "statusBar" => json!(c.bars.status),
        _ => return None,
    })
}

fn window_set(st: &mut EditorState, key: &str, v: &Value, file: &str) -> Text<()> {
    let c = &mut st.editor_scripts.control;
    let w = c.window;
    let n = || as_number(v);
    let (px, py) = (f64::from(w.position[0]), f64::from(w.position[1]));
    let (sw, sh) = (f64::from(w.size[0]), f64::from(w.size[1]));
    match key {
        "x" => return place(st, file, Some([n()?, py]), None),
        "y" => return place(st, file, Some([px, n()?]), None),
        "width" => return place(st, file, None, Some([n()?, sh])),
        "height" => return place(st, file, None, Some([sw, n()?])),
        _ => {}
    }
    match key {
        "fullScreen" => {
            c.full_screen = as_bool(v)?;
            if !c.full_screen && st.full_screen() {
                st.set_full_screen(false);
            }
        }
        "maximized" => {
            let on = as_bool(v)?;
            c.window.maximized = on;
            c.send(ViewportCommand::Maximized(on));
        }
        "minimized" => {
            let on = as_bool(v)?;
            c.window.minimized = on;
            c.send(ViewportCommand::Minimized(on));
        }
        "titleBar" => c.bars.title = as_bool(v)?,
        "menuBar" => c.bars.menu = as_bool(v)?,
        "toolBar" => c.bars.toolbar = as_bool(v)?,
        "statusBar" => c.bars.status = as_bool(v)?,
        _ => return Err(NO_PROPERTY.into()),
    }
    st.editor_scripts.control.own(file);
    Ok(())
}

/// Move or size the window, in pixels.
fn place(
    st: &mut EditorState,
    file: &str,
    position: Option<[f64; 2]>,
    size: Option<[f64; 2]>,
) -> Text<()> {
    let c = &mut st.editor_scripts.control;
    let scale = f64::from(c.window.scale);
    if scale <= 0.0 {
        return Err("there is no editor window here".into());
    }
    if position
        .iter()
        .chain(&size)
        .flatten()
        .any(|v| !v.is_finite())
    {
        return Err("takes two numbers".into());
    }
    if std::mem::take(&mut c.window.maximized) {
        c.send(ViewportCommand::Maximized(false));
    }
    let points = |v: [f64; 2]| [(v[0] / scale) as f32, (v[1] / scale) as f32];
    if let Some(p) = position {
        c.window.position = p.map(|v| v as f32);
        c.send(ViewportCommand::OuterPosition(points(p).into()));
    }
    if let Some(s) = size {
        // Smaller than this no panel or title bar is usable.
        let s = [s[0].max(320.0), s[1].max(200.0)];
        c.window.size = s.map(|v| v as f32);
        c.send(ViewportCommand::InnerSize(points(s).into()));
    }
    c.own(file);
    Ok(())
}

// ---- EditorPanels ------------------------------------------------------------------------------

/// Every panel and its name: the built-in ones, then the scripts' tool windows.
fn all_panels(st: &EditorState) -> Vec<(Tab, String)> {
    let tools = st.editor_scripts.windows.iter();
    Tab::every()
        .map(|t| (t, t.title().to_owned()))
        .chain(tools.map(|w| (Tab::Tool(w.id), w.title.clone())))
        .collect()
}

/// A panel by its title ("Scene Viewer"), old title ("Game"), key ("game") or tool window
/// title.
fn panel(st: &EditorState, name: &str) -> Text<Tab> {
    let tool = |n: &str| {
        let mut all = st.editor_scripts.windows.iter();
        all.find(|w| w.title.eq_ignore_ascii_case(n.trim()))
            .map(|w| Tab::Tool(w.id))
    };
    Tab::from_title(name)
        .or_else(|| Tab::from_key(&name.trim().to_ascii_lowercase()))
        .or_else(|| tool(name))
        .ok_or_else(|| format!("there is no panel \"{name}\" (see EditorPanels.List())"))
}

fn panels(lua: &Lua) -> Result<()> {
    let t = lua.create_table()?;
    t.set(
        "List",
        lua.create_function(|lua, ()| {
            let list = with_state(lua, |st| {
                let c = &st.editor_scripts.control;
                let open = |t| c.dock.as_ref().is_some_and(|d| d.find_tab(&t).is_some());
                all_panels(st)
                    .into_iter()
                    .map(|(t, name)| json!({ "name": name, "key": t.key(), "open": open(t), "visible": c.visible(t) }))
                    .collect::<Vec<_>>()
            })?;
            from_json(lua, &J::Array(list))
        })?,
    )?;
    method!(lua, t, "IsOpen", |st, file, name|: String => {
        let tab = panel(st, &name)?;
        let dock = st.editor_scripts.control.dock.as_ref();
        Ok(dock.is_some_and(|d| d.find_tab(&tab).is_some()))
    });
    method!(lua, t, "IsVisible", |st, file, name|: String => {
        let tab = panel(st, &name)?;
        Ok(st.editor_scripts.control.visible(tab))
    });
    method!(lua, t, "Open", |st, file, name|: String => {
        let tab = panel(st, &name)?;
        let c = &mut st.editor_scripts.control;
        match c.dock.as_ref().is_some_and(|d| d.find_tab(&tab).is_some()) {
            true => Ok(()),
            false => c.focus_tab(tab),
        }
    });
    method!(lua, t, "Focus", |st, file, name|: String => {
        let tab = panel(st, &name)?;
        st.editor_scripts.control.focus_tab(tab)
    });
    method!(lua, t, "Close", |st, file, name|: String => {
        let tab = panel(st, &name)?;
        st.editor_scripts.control.close_tab(tab)
    });
    method!(lua, t, "Maximize", |st, file, (name, opts)|: (String, Option<Table>) => {
        let tab = panel(st, &name)?;
        let flag = |k: &str| -> Text<bool> {
            let v = opts.as_ref().map(|o| o.get::<Option<bool>>(k)).transpose();
            Ok(v.map_err(|e| e.to_string())?.flatten().unwrap_or(true))
        };
        let m = super::control::Maximized { tab, toolbar: flag("toolbar")?, tabs: flag("tabs")? };
        let c = &mut st.editor_scripts.control;
        c.maximized = Some(m);
        c.own(&file);
        Ok(())
    });
    method!(lua, t, "Unmaximize", |st, file, ()|: () => {
        st.editor_scripts.control.maximized = None;
        Ok(())
    });
    t.set(
        "Maximized",
        lua.create_function(|lua, ()| {
            with_state(lua, |st| {
                let m = st.editor_scripts.control.maximized?;
                let mut all = all_panels(st).into_iter();
                all.find(|(t, _)| *t == m.tab).map(|(_, n)| n)
            })
        })?,
    )?;
    method!(lua, t, "SaveLayout", |st, file, ()|: () => {
        st.editor_scripts.control.save_layout()
    });
    method!(lua, t, "RestoreLayout", |st, file, layout|: String => {
        let c = &mut st.editor_scripts.control;
        c.own(&file);
        c.restore_layout(&layout)
    });
    method!(lua, t, "LoadLayout", |st, file, name|: String => {
        let layout = match crate::layout::BuiltinLayout::from_name(&name) {
            Some(b) => LayoutRef::Builtin(b),
            None => LayoutRef::User(name.clone()),
        };
        let dock = st.layouts.get(&layout).ok_or_else(|| format!("there is no layout \"{name}\""))?;
        let c = &mut st.editor_scripts.control;
        c.maximized = None;
        c.edit_dock(|d| *d = dock)
    });
    lua.globals().set("EditorPanels", t)
}

// ---- GameView ----------------------------------------------------------------------------------

/// `GameView.playTarget` values, in the order of the Scene Viewer's Play menu.
const TARGETS: [&str; 4] = ["Focused", "Maximized", "Unfocused", "FullScreen"];

fn game_view(lua: &Lua) -> Result<()> {
    let t = lua.create_table()?;
    method!(lua, t, "SetResolution", |st, file, (w, h)|: (Option<f64>, Option<f64>) => {
        st.game_view.fixed = match (w, h) {
            (None, None) => None,
            (Some(w), Some(h)) if w >= 1.0 && h >= 1.0 => {
                Some([w.min(16384.0) as u32, h.min(16384.0) as u32])
            }
            _ => return Err("takes a width and a height in pixels, or nothing".into()),
        };
        Ok(())
    });
    properties(lua, &t, "GameView", game_get, game_set)?;
    lua.globals().set("GameView", t)
}

fn game_get(st: &EditorState, key: &str) -> Option<J> {
    let g = &st.game_view;
    Some(match key {
        "focused" => json!(g.focused),
        "width" => json!(g.screen_px.x as i64),
        "height" => json!(g.screen_px.y as i64),
        "renderScale" => json!(g.render_scale()),
        "vsync" => json!(g.vsync.unwrap_or_else(crate::hub::config::editor_vsync)),
        "mute" => json!(g.mute),
        "playTarget" => json!(TARGETS[g.play_mode_target.min(TARGETS.len() - 1)]),
        "aspect" => json!(game::ASPECTS[g.aspect].0),
        "stats" => json!(g.stats),
        "gizmos" => json!(g.gizmos),
        "toolbar" => json!(st.editor_scripts.control.bars.game),
        _ => return None,
    })
}

fn game_set(st: &mut EditorState, key: &str, v: &Value, file: &str) -> Text<()> {
    let g = &mut st.game_view;
    match key {
        "focused" => g.focused = as_bool(v)?,
        // nil: back to the Quality level's own.
        "renderScale" => {
            g.render_scale = match v {
                Value::Nil => None,
                v => Some(as_number(v)?.clamp(0.1, 4.0) as f32),
            }
        }
        "vsync" => g.vsync = Some(as_bool(v)?),
        "mute" => g.mute = as_bool(v)?,
        "playTarget" => {
            let name = as_text(v)?;
            g.play_mode_target = TARGETS
                .iter()
                .position(|t| t.eq_ignore_ascii_case(&name))
                .ok_or_else(|| format!("takes one of {}", TARGETS.join(", ")))?;
            g.full_screen_request = None;
        }
        "aspect" => {
            let name = as_text(v)?;
            g.aspect = game::ASPECTS
                .iter()
                .position(|(t, _)| t.eq_ignore_ascii_case(&name))
                .ok_or_else(|| {
                    let names = game::ASPECTS.map(|a| a.0);
                    format!("takes one of {}", names.join(", "))
                })?;
        }
        "stats" => g.stats = as_bool(v)?,
        "gizmos" => g.gizmos = as_bool(v)?,
        "toolbar" => {
            let c = &mut st.editor_scripts.control;
            c.bars.game = as_bool(v)?;
            c.own(file);
        }
        _ => return Err(NO_PROPERTY.into()),
    }
    Ok(())
}

// ---- EditorCursor ------------------------------------------------------------------------------

fn cursor(lua: &Lua) -> Result<()> {
    fn change(st: &mut EditorState, file: &str, f: impl FnOnce(&mut CursorState)) -> Text<()> {
        let c = &mut st.editor_scripts.control;
        let mut now = c.cursor_now();
        f(&mut now);
        c.set_cursor(Some(now));
        c.own(file);
        Ok(())
    }
    let t = lua.create_table()?;
    method!(lua, t, "Hide", |st, file, ()|: () => change(st, &file, |c| c.visible = false));
    method!(lua, t, "Show", |st, file, ()|: () => change(st, &file, |c| c.visible = true));
    method!(lua, t, "Lock", |st, file, ()|: () => {
        change(st, &file, |c| c.lock = CursorLockMode::Locked)
    });
    method!(lua, t, "Confine", |st, file, ()|: () => {
        change(st, &file, |c| c.lock = CursorLockMode::Confined)
    });
    method!(lua, t, "Unlock", |st, file, ()|: () => {
        change(st, &file, |c| c.lock = CursorLockMode::None)
    });
    method!(lua, t, "Release", |st, file, ()|: () => {
        st.editor_scripts.control.set_cursor(None);
        Ok(())
    });
    properties(
        lua,
        &t,
        "EditorCursor",
        |st, key| {
            let c = crate::cursor::wanted(st, st.editor_scripts.control.window.focused);
            Some(match key {
                "hidden" => json!(!c.visible),
                "locked" => json!(c.lock == CursorLockMode::Locked),
                "confined" => json!(c.lock == CursorLockMode::Confined),
                "freed" => json!(st.editor_scripts.control.cursor_freed),
                _ => return None,
            })
        },
        |st, key, v, file| {
            let on = as_bool(v)?;
            let lock = |mode| match on {
                true => mode,
                false => CursorLockMode::None,
            };
            match key {
                "hidden" => change(st, file, |c| c.visible = !on),
                "locked" => change(st, file, |c| c.lock = lock(CursorLockMode::Locked)),
                "confined" => change(st, file, |c| c.lock = lock(CursorLockMode::Confined)),
                _ => Err(NO_PROPERTY.into()),
            }
        },
    )?;
    lua.globals().set("EditorCursor", t)
}

// ---- PlayMode ----------------------------------------------------------------------------------

fn play_mode(lua: &Lua) -> Result<()> {
    let t = lua.create_table()?;
    for (name, command) in [
        ("Start", PlayCommand::Start),
        ("Stop", PlayCommand::Stop),
        ("Pause", PlayCommand::Pause),
        ("Resume", PlayCommand::Resume),
    ] {
        t.set(
            name,
            lua.create_function(move |lua, ()| {
                with_state(lua, |st| st.push(Action::Play(command)))
            })?,
        )?;
    }
    t.set(
        "Step",
        lua.create_function(|lua, ()| with_state(lua, |st| st.push(Action::Step)))?,
    )?;
    properties(
        lua,
        &t,
        "PlayMode",
        |st, key| {
            Some(match key {
                "state" => json!(match st.play {
                    PlayState::Edit => "Edit",
                    PlayState::Playing => "Playing",
                    PlayState::Paused => "Paused",
                }),
                "isPlaying" => json!(st.play.in_play_mode()),
                "isPaused" => json!(st.play == PlayState::Paused),
                _ => return None,
            })
        },
        |_, _, _, _| Err("is read-only (use PlayMode.Start, Stop, Pause and Resume)".into()),
    )?;
    lua.globals().set("PlayMode", t)
}

// ---- hooks -------------------------------------------------------------------------------------

/// Keep `f` for `key`. `replace`: a script has one function for this key.
fn add_hook(lua: &Lua, key: HookKey, f: Function, replace: bool) -> Result<()> {
    let run = lua.create_registry_value(f)?;
    let file = current_file(lua);
    let mut r = registry_mut(lua)?;
    if replace {
        r.hooks.retain(|h| h.key != key || h.file != file);
    }
    r.hooks.push(Hook { key, file, run });
    r.changed = true;
    Ok(())
}

/// Forget functions: those of `pick`, and only `f` when one is given.
fn remove_hooks(lua: &Lua, f: Option<Function>, pick: impl Fn(&HookKey) -> bool) -> Result<()> {
    let wanted = f.map(|f| f.to_pointer());
    let mut r = registry_mut(lua)?;
    let hooks = std::mem::take(&mut r.hooks);
    r.hooks = hooks
        .into_iter()
        .filter(|h| {
            let same = wanted.is_none_or(|p| {
                let g = lua.registry_value::<Function>(&h.run);
                g.is_ok_and(|g| g.to_pointer() == p)
            });
            !(pick(&h.key) && same)
        })
        .collect();
    r.changed = true;
    Ok(())
}

fn keys(text: &str) -> Result<egui::KeyboardShortcut> {
    super::menus::parse_shortcut(text).ok_or_else(|| {
        err(format!(
            "unknown shortcut \"{text}\" (write it like \"F11\" or \"Ctrl+Shift+T\")"
        ))
    })
}

fn shortcut(lua: &Lua) -> Result<()> {
    let t = lua.create_table()?;
    t.set(
        "Register",
        lua.create_function(|lua, (text, f, when): (String, Function, Option<String>)| {
            let keys = keys(&text)?;
            if keys == SAFE_KEYS {
                return Err(err(
                    "Ctrl+Shift+F12 is kept for turning editor scripts off and on",
                ));
            }
            let when = when.as_deref().unwrap_or("Always");
            let when = When::from_name(when).ok_or_else(|| {
                err(format!(
                    "Shortcut.Register: \"{when}\" is not \"Editing\", \"Playing\" or \"Always\""
                ))
            })?;
            add_hook(lua, HookKey::Shortcut { keys, when }, f, true)
        })?,
    )?;
    t.set(
        "Unregister",
        lua.create_function(|lua, text: String| {
            let k = keys(&text)?;
            remove_hooks(
                lua,
                None,
                |h| matches!(h, HookKey::Shortcut { keys, .. } if *keys == k),
            )
        })?,
    )?;
    t.set(
        "Disable",
        lua.create_function(|lua, text: String| {
            let (k, file) = (keys(&text)?, current_file(lua));
            with_state(lua, |st| {
                let off = &mut st.editor_scripts.control.disabled_keys;
                if !off.iter().any(|(o, f)| *o == k && *f == file) {
                    off.push((k, file));
                }
            })
        })?,
    )?;
    t.set(
        "Enable",
        lua.create_function(|lua, text: String| {
            let k = keys(&text)?;
            with_state(lua, |st| {
                let off = &mut st.editor_scripts.control.disabled_keys;
                off.retain(|(o, _)| *o != k)
            })
        })?,
    )?;
    lua.globals().set("Shortcut", t)
}

// ---- EditorCommands ----------------------------------------------------------------------------

/// The menu command at `path`: written in full, or with only its menu and its name
/// ("Window/Profiler") when that names one command.
fn find_command(st: &EditorState, path: &str) -> Text<crate::search::menu_items::MenuCommand> {
    let key = command_key(path);
    let mut all = crate::search::menu_items::all(st);
    if let Some(i) = all.iter().position(|m| command_key(&m.path) == key) {
        return Ok(all.swap_remove(i));
    }
    let ends = |k: &str| {
        Some((
            k.split('/').next()?.to_owned(),
            k.rsplit('/').next()?.to_owned(),
        ))
    };
    let short = ends(&key);
    let mut near = all
        .into_iter()
        .filter(|m| key.contains('/') && ends(&command_key(&m.path)) == short);
    match (near.next(), near.next()) {
        (Some(m), None) => Ok(m),
        _ => Err(format!(
            "there is no menu item \"{path}\" (see EditorCommands.List())"
        )),
    }
}

fn commands(lua: &Lua) -> Result<()> {
    let t = lua.create_table()?;
    t.set(
        "List",
        lua.create_function(|lua, ()| {
            let list = with_state(lua, |st| {
                crate::search::menu_items::all(st)
                    .into_iter()
                    .map(|m| json!({ "path": m.path, "title": m.title, "shortcut": m.shortcut }))
                    .collect::<Vec<_>>()
            })?;
            from_json(lua, &J::Array(list))
        })?,
    )?;
    method!(lua, t, "Run", |st, file, path|: String => {
        let m = find_command(st, &path)?;
        let own = st.editor_scripts.control.running_command.as_deref();
        // Inside its own Before / After / Replace function: the editor's command itself.
        let action = match own == Some(command_key(&m.path).as_str()) {
            true => Action::Unhooked(Box::new(m.run.action())),
            false => m.run.action(),
        };
        st.push(action);
        Ok(())
    });
    for (name, kind) in [
        ("Before", CommandHook::Before),
        ("After", CommandHook::After),
        ("Replace", CommandHook::Replace),
    ] {
        t.set(
            name,
            lua.create_function(move |lua, (path, f): (String, Function)| {
                let found = with_state(lua, |st| find_command(st, &path))?;
                let m = found.map_err(|e| err(format!("EditorCommands.{name}: {e}")))?;
                let path = command_key(&m.path);
                let replace = kind == CommandHook::Replace;
                add_hook(lua, HookKey::Command { path, kind }, f, replace)
            })?,
        )?;
    }
    t.set(
        "Reset",
        lua.create_function(|lua, path: String| {
            let m = with_state(lua, |st| find_command(st, &path))?;
            let key = command_key(
                &m.map_err(|e| err(format!("EditorCommands.Reset: {e}")))?
                    .path,
            );
            remove_hooks(
                lua,
                None,
                |h| matches!(h, HookKey::Command { path, .. } if *path == key),
            )
        })?,
    )?;
    lua.globals().set("EditorCommands", t)
}

// ---- Overlay -----------------------------------------------------------------------------------

fn overlay(lua: &Lua) -> Result<()> {
    let t = lua.create_table()?;
    for (name, place) in [
        ("GameView", Place::Game),
        ("SceneView", Place::Scene),
        ("Toolbar", Place::Toolbar),
    ] {
        t.set(
            name,
            lua.create_function(move |lua, f: Function| {
                add_hook(lua, HookKey::Overlay(place), f, false)
            })?,
        )?;
    }
    t.set(
        "Remove",
        lua.create_function(|lua, f: Function| {
            remove_hooks(lua, Some(f), |h| matches!(h, HookKey::Overlay(_)))
        })?,
    )?;
    lua.globals().set("Overlay", t)
}

// ---- Editor.On ---------------------------------------------------------------------------------

fn event_name(name: &str) -> Result<&'static str> {
    EVENTS
        .into_iter()
        .find(|e| e.eq_ignore_ascii_case(name))
        .ok_or_else(|| {
            err(format!(
                "there is no editor event \"{name}\" (there are {})",
                EVENTS.join(", ")
            ))
        })
}

fn events(lua: &Lua) -> Result<()> {
    let ed: Table = lua.globals().get("Editor")?;
    ed.set(
        "On",
        lua.create_function(|lua, (name, f): (String, Function)| {
            add_hook(lua, HookKey::Event(event_name(&name)?), f, false)
        })?,
    )?;
    ed.set(
        "Off",
        lua.create_function(|lua, (name, f): (String, Option<Function>)| {
            let name = event_name(&name)?;
            remove_hooks(lua, f, |h| *h == HookKey::Event(name))
        })?,
    )?;
    ed.set(
        "OnMessage",
        lua.create_function(|lua, (name, f): (String, Function)| {
            add_hook(lua, HookKey::Message(name), f, false)
        })?,
    )?;
    Ok(())
}
