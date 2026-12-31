//! What editor scripts control of the editor itself: the window, the panels, the cursor, Play
//! mode, shortcuts, built-in commands and overlays (the Lua side is in `control_api`).
//!
//! Scripts never touch the window or the dock directly. They change the wishes kept in
//! [`Control`], and `app` follows them at fixed points of the frame. That keeps three promises
//! in one place:
//! - a hook that errors switches its script off, and gives back everything the script held
//!   ([`switch_off`]);
//! - Stop puts back the window, bars, panels, layout and cursor from before Play ([`begin`]),
//!   however Play ended;
//! - Escape and the keys in [`reserved`] work whatever the scripts registered.

use std::collections::BTreeSet;

use egui::{Context, Event, Key, KeyboardShortcut, Modifiers, Ui, ViewportCommand};
use egui_dock::DockState;
use misty_engine::player_settings::ScreenMode;
use misty_engine::scripting::CursorState;
use mlua::{Function, IntoLuaMulti, Lua, MultiValue, RegistryKey, Value};
use serde::{Deserialize, Serialize};

use super::api::{Registry, fetch, set_current_file};
use super::{CALL_BUDGET, FRAME_BUDGET};
use crate::actions::Action;
use crate::console::LogLevel;
use crate::layout::{self, Tab};
use crate::search::menu_items::MenuRun;
use crate::state::{EditorState, PlayState};

/// Events for `Editor.On`.
pub const EVENTS: [&str; 9] = [
    "PlayEntered",
    "PlayExited",
    "Paused",
    "Resumed",
    "WindowFocus",
    "GameViewFocus",
    "GameViewClick",
    "CursorFreed",
    "ScreenRequest",
];

/// Where an overlay draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Game,
    Scene,
    Toolbar,
}

/// When a script's shortcut works.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    Editing,
    Playing,
    Always,
}

impl When {
    pub fn from_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "editing" => Some(When::Editing),
            "playing" => Some(When::Playing),
            "always" => Some(When::Always),
            _ => None,
        }
    }

    fn now(self, playing: bool) -> bool {
        match self {
            When::Editing => !playing,
            When::Playing => playing,
            When::Always => true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandHook {
    Before,
    After,
    Replace,
}

/// What a script function waits for.
#[derive(Clone, Debug, PartialEq)]
pub enum HookKey {
    /// One of [`EVENTS`].
    Event(&'static str),
    /// `Application.SendToEditor(name)` from the game.
    Message(String),
    Shortcut {
        keys: KeyboardShortcut,
        when: When,
    },
    /// A menu command, by its [`command_key`].
    Command {
        path: String,
        kind: CommandHook,
    },
    Overlay(Place),
}

/// A registered script function.
pub(crate) struct Hook {
    pub key: HookKey,
    pub file: String,
    pub run: RegistryKey,
}

/// The bars around the panels, and the Scene Viewer's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Bars {
    pub title: bool,
    pub menu: bool,
    pub toolbar: bool,
    pub status: bool,
    pub game: bool,
}

impl Default for Bars {
    fn default() -> Self {
        Self {
            title: true,
            menu: true,
            toolbar: true,
            status: true,
            game: true,
        }
    }
}

/// A panel that fills the window in place of the dock.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Maximized {
    pub tab: Tab,
    /// Its own toolbar (the Scene Viewer has one).
    pub toolbar: bool,
    /// The strip with its tab.
    pub tabs: bool,
}

/// The editor window as the system reported it, in pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WindowState {
    pub maximized: bool,
    pub minimized: bool,
    pub focused: bool,
    pub position: [f32; 2],
    pub size: [f32; 2],
    pub monitor: [f32; 2],
    /// Pixels per point.
    pub scale: f32,
}

/// `EditorPanels.SaveLayout`: the panels, and what covers or surrounds them.
#[derive(Serialize, Deserialize)]
struct SavedLayout {
    dock: serde_json::Value,
    maximized: Option<Maximized>,
    bars: Bars,
}

/// What Stop puts back.
#[derive(Clone, Copy)]
struct BeforePlay {
    full_screen: bool,
    bars: Bars,
    maximized: Option<Maximized>,
    cursor: Option<CursorState>,
    window: WindowState,
}

/// The scripts' wishes for the editor, and what they know about it.
pub struct Control {
    pub window: WindowState,
    /// Full screen, the editor's interface included (Play Full Screen shows only the game).
    pub full_screen: bool,
    pub bars: Bars,
    pub maximized: Option<Maximized>,
    /// A script's cursor, in place of the game's.
    pub cursor: Option<CursorState>,
    /// Escape freed the cursor: nobody holds it until a click in the game, or a script's
    /// shortcut or menu item the user chose.
    pub cursor_freed: bool,
    /// The dock as scripts see and change it (`None` without an editor window).
    pub dock: Option<DockState<Tab>>,
    dock_changed: bool,
    commands: Vec<ViewportCommand>,
    /// The window was moved, sized or maximised by a script since Play started.
    window_touched: bool,
    /// Built-in shortcuts switched off, and by which script.
    pub disabled_keys: Vec<(KeyboardShortcut, String)>,
    /// Scripts that changed the window, bars, panels or cursor.
    owners: BTreeSet<String>,
    /// The text size `EditorPreferences` asked for (it needs the window's context).
    pub font_scale: Option<f32>,
    /// The function running now answers something the user did (a shortcut, a menu item).
    pub user_gesture: bool,
    /// The command whose Before / After / Replace function runs now.
    pub running_command: Option<String>,
    before_play: Option<BeforePlay>,
    last_play: PlayState,
    last_focus: Option<bool>,
    last_game_focus: bool,
    clicked_game: bool,
    escaped: bool,
}

impl Default for Control {
    fn default() -> Self {
        Self {
            window: WindowState::default(),
            full_screen: false,
            bars: Bars::default(),
            maximized: None,
            cursor: None,
            cursor_freed: false,
            dock: None,
            dock_changed: false,
            commands: Vec::new(),
            window_touched: false,
            disabled_keys: Vec::new(),
            owners: BTreeSet::new(),
            font_scale: None,
            user_gesture: false,
            running_command: None,
            before_play: None,
            last_play: PlayState::Edit,
            last_focus: None,
            last_game_focus: false,
            clicked_game: false,
            escaped: false,
        }
    }
}

impl Control {
    /// `file` now holds part of the editor: an error in it gives that back.
    pub fn own(&mut self, file: &str) {
        if !self.owners.contains(file) {
            self.owners.insert(file.to_owned());
        }
    }

    pub fn send(&mut self, command: ViewportCommand) {
        self.window_touched = true;
        self.commands.push(command);
    }

    /// Change the script's cursor. Escape wins over scripts that ask again every frame, not
    /// over one the user's own key press or menu choice runs.
    pub fn set_cursor(&mut self, cursor: Option<CursorState>) {
        self.cursor = cursor;
        if self.user_gesture {
            self.cursor_freed = false;
        }
    }

    /// The cursor scripts start changing from.
    pub fn cursor_now(&self) -> CursorState {
        self.cursor.unwrap_or_default()
    }

    /// The Scene Viewer's toolbar is hidden along with the rest.
    pub fn hides_game_toolbar(&self) -> bool {
        let maximized = self.maximized.filter(|m| m.tab == Tab::Game);
        !self.bars.game || maximized.is_some_and(|m| !m.toolbar)
    }

    /// Change the panels; `app` takes the result over with [`Control::take_dock`].
    pub fn edit_dock<R>(&mut self, f: impl FnOnce(&mut DockState<Tab>) -> R) -> Result<R, String> {
        let dock = self.dock.as_mut().ok_or("there is no editor window here")?;
        self.dock_changed = true;
        Ok(f(dock))
    }

    pub fn focus_tab(&mut self, tab: Tab) -> Result<(), String> {
        self.note_focus(tab);
        self.edit_dock(|d| layout::focus_or_open(d, tab))
    }

    pub fn close_tab(&mut self, tab: Tab) -> Result<(), String> {
        if self.maximized.is_some_and(|m| m.tab == tab) {
            self.maximized = None;
        }
        self.edit_dock(|d| {
            if let Some(path) = d.find_tab(&tab) {
                d.remove_tab(path);
            }
        })
    }

    /// Another panel was asked for: a maximised one no longer covers it.
    pub fn note_focus(&mut self, tab: Tab) {
        if self.maximized.is_some_and(|m| m.tab != tab) {
            self.maximized = None;
        }
    }

    /// Is `tab` in front in its place (or alone in the window)?
    pub fn visible(&self, tab: Tab) -> bool {
        if let Some(m) = self.maximized {
            return m.tab == tab;
        }
        let Some(dock) = &self.dock else {
            return false;
        };
        dock.iter_all_nodes().any(|(_, node)| match node {
            egui_dock::Node::Leaf(leaf) => leaf.tabs.get(leaf.active.0) == Some(&tab),
            _ => false,
        })
    }

    pub fn save_layout(&self) -> Result<String, String> {
        let dock = self.dock.as_ref().ok_or("there is no editor window here")?;
        let saved = SavedLayout {
            dock: serde_json::to_value(crate::layouts::normalized(dock))
                .map_err(|e| e.to_string())?,
            maximized: self.maximized,
            bars: self.bars,
        };
        serde_json::to_string(&saved).map_err(|e| e.to_string())
    }

    pub fn restore_layout(&mut self, text: &str) -> Result<(), String> {
        const BAD: &str = "that is not a layout from EditorPanels.SaveLayout";
        let saved: SavedLayout = serde_json::from_str(text).map_err(|_| BAD)?;
        let dock = crate::layouts::dock_from(saved.dock).ok_or(BAD)?;
        self.edit_dock(|d| *d = dock)?;
        self.maximized = saved.maximized;
        self.bars = saved.bars;
        Ok(())
    }

    /// The panels a script changed since the last call go into `dock`. While playing, `saved`
    /// first keeps the layout from before, which Stop brings back.
    pub fn take_dock(
        &mut self,
        dock: &mut DockState<Tab>,
        saved: &mut Option<DockState<Tab>>,
        playing: bool,
    ) -> bool {
        if !std::mem::take(&mut self.dock_changed) {
            return false;
        }
        let Some(new) = &self.dock else {
            return false;
        };
        if playing && saved.is_none() {
            *saved = Some(dock.clone());
        }
        *dock = new.clone();
        true
    }

    /// Window commands for this frame, after full screen was switched.
    pub fn flush(&mut self, ctx: &Context) {
        for c in self.commands.drain(..) {
            ctx.send_viewport_cmd(c);
        }
    }

    /// The Scene Viewer was clicked: the cursor may be held again.
    pub fn game_clicked(&mut self) {
        self.cursor_freed = false;
        self.clicked_game = true;
    }

    /// Escape freed the cursor.
    pub fn escaped(&mut self) {
        self.escaped = true;
    }

    /// Back to a plain editor: what an erroring or reloaded script held is given back.
    fn give_back(&mut self) {
        self.full_screen = false;
        self.bars = Bars::default();
        self.maximized = None;
        self.cursor = None;
        self.cursor_freed = false;
        self.owners.clear();
        if let Some(b) = &mut self.before_play {
            if self.window_touched {
                self.commands.extend(geometry(&b.window));
            }
            // Stop has nothing of the script's to bring back either.
            b.full_screen = false;
            b.bars = Bars::default();
            b.maximized = None;
            b.cursor = None;
        }
        self.window_touched = false;
    }

    /// Play is about to start, before any script answers it: this is what Stop puts back.
    pub fn before_play(&mut self) {
        self.before_play = Some(BeforePlay {
            full_screen: self.full_screen,
            bars: self.bars,
            maximized: self.maximized,
            cursor: self.cursor,
            window: self.window,
        });
        self.window_touched = false;
    }

    /// Stop: as it was before Play.
    fn after_play(&mut self) {
        let Some(b) = self.before_play.take() else {
            return;
        };
        self.full_screen = b.full_screen;
        self.bars = b.bars;
        self.maximized = b.maximized;
        self.cursor = b.cursor;
        self.cursor_freed = b.cursor.is_some();
        if std::mem::take(&mut self.window_touched) {
            self.commands.extend(geometry(&b.window));
        }
    }
}

/// Commands that put the window back where it was.
fn geometry(w: &WindowState) -> Vec<ViewportCommand> {
    let mut out = vec![ViewportCommand::Maximized(w.maximized)];
    if !w.maximized && w.scale > 0.0 && w.size[0] > 0.0 {
        let points = |v: [f32; 2]| [v[0] / w.scale, v[1] / w.scale];
        out.push(ViewportCommand::OuterPosition(points(w.position).into()));
        out.push(ViewportCommand::InnerSize(points(w.size).into()));
    }
    out
}

fn read_window(ctx: &Context) -> WindowState {
    let scale = ctx.pixels_per_point();
    ctx.input(|i| {
        let v = i.viewport();
        let inner = v.inner_rect.unwrap_or(i.content_rect());
        let outer = v.outer_rect.unwrap_or(inner);
        WindowState {
            maximized: v.maximized.unwrap_or(false),
            minimized: v.minimized.unwrap_or(false),
            focused: v.focused.unwrap_or(true),
            position: [outer.min.x * scale, outer.min.y * scale],
            size: [inner.width() * scale, inner.height() * scale],
            monitor: v
                .monitor_size
                .map_or([0.0; 2], |m| [m.x * scale, m.y * scale]),
            scale,
        }
    })
}

/// Start of an editor frame: scripts get to see the window and `dock` as they are, Play mode's
/// start and end are noticed (from the Play button, a script, an update that installs, …), and
/// their events run.
pub fn begin(ctx: &Context, s: &mut EditorState, dock: &DockState<Tab>) {
    let es = &s.editor_scripts;
    let watching = !es.hooks.is_empty() || !es.files.is_empty();
    let c = &mut s.editor_scripts.control;
    c.window = read_window(ctx);
    if !watching {
        c.dock = None;
    } else if !c.dock_changed {
        c.dock = Some(dock.clone());
    }
    if let Some(v) = s.editor_scripts.control.font_scale.take()
        && let Err(e) = s.appearance.set_font_scale(ctx, v)
    {
        s.console.warn(format!("Text size not saved: {e}"));
    }
    changes(s);
}

/// Compare Play mode and the focus with the last frame, and run the events.
pub(crate) fn changes(s: &mut EditorState) {
    let (play, game_focus) = (s.play, s.game_view.focused);
    let c = &mut s.editor_scripts.control;
    let last = std::mem::replace(&mut c.last_play, play);
    let focused = c.window.focused;
    let focus = c.last_focus.replace(focused).is_some_and(|f| f != focused);
    let game = std::mem::replace(&mut c.last_game_focus, game_focus) != game_focus;
    let clicked = std::mem::take(&mut c.clicked_game);
    let escaped = std::mem::take(&mut c.escaped);
    match (last.in_play_mode(), play.in_play_mode()) {
        (false, true) => {
            // Started without the Play command (a test, an AI tool).
            if c.before_play.is_none() {
                c.before_play();
            }
            c.cursor_freed = false;
            event(s, "PlayEntered", ());
            if play == PlayState::Paused {
                event(s, "Paused", ());
            }
        }
        (true, false) => {
            c.after_play();
            event(s, "PlayExited", ());
        }
        (true, true) if last != play => {
            let name = match play {
                PlayState::Paused => "Paused",
                _ => "Resumed",
            };
            event(s, name, ());
        }
        // Play was asked for and did not start.
        (false, false) => c.before_play = None,
        _ => {}
    }
    if focus {
        event(s, "WindowFocus", focused);
    }
    if game {
        event(s, "GameViewFocus", game_focus);
    }
    if clicked {
        event(s, "GameViewClick", ());
    }
    if escaped {
        event(s, "CursorFreed", ());
    }
}

/// After the game's frame: what it asked of the editor.
pub fn after_game(s: &mut EditorState) {
    let messages = s
        .runtime
        .as_ref()
        .map(|r| r.take_editor_messages())
        .unwrap_or_default();
    for m in messages {
        let pick = |k: &HookKey| matches!(k, HookKey::Message(n) if *n == m.name);
        dispatch(s, CALL_BUDGET, false, pick, |lua, f| {
            let mut args = MultiValue::new();
            for v in &m.values {
                args.push_back(misty_engine::scripting::editor_link::from_json(lua, v)?);
            }
            f.call::<Value>(args)
        });
    }
    // `Screen.SetResolution` / `Screen.fullScreen`: the Scene Viewer has no window of its own,
    // so they are an editor script's to answer (the last one counts, as in a build).
    if let Some((w, h, mode)) = misty_engine::screen::take_requests().pop()
        && s.play.in_play_mode()
    {
        let name = match mode {
            ScreenMode::ExclusiveFullscreen => "ExclusiveFullScreen",
            ScreenMode::FullscreenWindow => "FullScreenWindow",
            ScreenMode::Maximized => "MaximizedWindow",
            ScreenMode::Windowed => "Windowed",
        };
        event(s, "ScreenRequest", (w, h, mode.is_fullscreen(), name));
    }
}

/// Run the `Editor.On(name)` functions.
pub fn event(s: &mut EditorState, name: &str, args: impl IntoLuaMulti + Clone) {
    // A click is the user's; the rest is not.
    let user = name == "GameViewClick";
    let pick = |k: &HookKey| matches!(k, HookKey::Event(n) if *n == name);
    dispatch(s, CALL_BUDGET, user, pick, |_, f| {
        f.call::<Value>(args.clone())
    });
}

/// What running the functions of a hook did.
#[derive(Default)]
struct Ran {
    count: usize,
    /// One of them returned false.
    refused: bool,
}

/// Run every function whose key `pick` accepts, each on its own time budget. One that errors
/// switches its script off.
fn dispatch(
    s: &mut EditorState,
    budget: std::time::Duration,
    user: bool,
    pick: impl Fn(&HookKey) -> bool,
    mut run: impl FnMut(&Lua, &Function) -> mlua::Result<Value>,
) -> Ran {
    let mut ran = Ran::default();
    if !s.editor_scripts.hooks.iter().any(|(k, _)| pick(k)) {
        return ran;
    }
    let functions: Vec<(String, Function)> = s
        .editor_scripts
        .lua
        .as_ref()
        .and_then(|lua| {
            let r = lua.app_data_ref::<Registry>()?;
            Some(
                r.hooks
                    .iter()
                    .filter(|h| pick(&h.key))
                    .filter_map(|h| Some((h.file.clone(), fetch(lua, &h.run)?)))
                    .collect(),
            )
        })
        .unwrap_or_default();
    for (file, f) in functions {
        if s.editor_scripts.is_off(&file) {
            continue;
        }
        s.editor_scripts.control.user_gesture = user;
        let result = super::call(s, budget, |lua| {
            set_current_file(lua, &file);
            let r = run(lua, &f);
            set_current_file(lua, "");
            r
        });
        s.editor_scripts.control.user_gesture = false;
        match result {
            Some(Ok(v)) => {
                ran.count += 1;
                ran.refused |= matches!(v, Value::Boolean(false));
            }
            Some(Err(e)) => switch_off(s, &file, &e),
            None => {}
        }
    }
    ran
}

/// A script's hook failed: log it, stop calling the script's hooks until it is saved again,
/// and give back what it held of the editor.
pub(crate) fn switch_off(s: &mut EditorState, file: &str, err: &mlua::Error) {
    s.console.log(LogLevel::Error, super::describe(err));
    if s.editor_scripts.off.insert(file.to_owned()) {
        s.console.warn(format!(
            "{file} is switched off after the error above. Save it to start it again."
        ));
    }
    release(s, file);
}

/// Give back the window, panels and cursor if `file` changed them (after an error in it).
pub(crate) fn release(s: &mut EditorState, file: &str) {
    let c = &mut s.editor_scripts.control;
    c.disabled_keys.retain(|(_, f)| f != file);
    if c.owners.contains(file) {
        c.give_back();
    }
}

/// The scripts are loading again: they start from a plain editor.
pub(crate) fn reset(s: &mut EditorState) {
    let c = &mut s.editor_scripts.control;
    c.disabled_keys.clear();
    if !c.owners.is_empty() {
        c.give_back();
    }
}

// ---- shortcuts ---------------------------------------------------------------------------------

/// Turns editor scripts off and on, for a script that made the editor unusable.
pub const SAFE_KEYS: KeyboardShortcut = KeyboardShortcut::new(
    Modifiers {
        shift: true,
        ..Modifiers::COMMAND
    },
    Key::F12,
);

/// Shortcuts no script may take: the way out of Play, and [`SAFE_KEYS`].
fn reserved(keys: &KeyboardShortcut, playing: bool) -> bool {
    *keys == SAFE_KEYS || (playing && is_play(keys))
}

fn is_play(keys: &KeyboardShortcut) -> bool {
    keys.logical_key == Key::P && keys.modifiers == Modifiers::COMMAND
}

/// Does `e` press `keys`? The system sends Ctrl+C, X and V as events of their own.
fn presses(e: &Event, keys: &KeyboardShortcut) -> bool {
    match e {
        Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } => *key == keys.logical_key && modifiers.matches_exact(keys.modifiers),
        Event::Copy => is_ctrl(keys, Key::C),
        Event::Cut => is_ctrl(keys, Key::X),
        Event::Paste(_) => is_ctrl(keys, Key::V),
        _ => false,
    }
}

fn is_ctrl(keys: &KeyboardShortcut, key: Key) -> bool {
    keys.logical_key == key && keys.modifiers == Modifiers::COMMAND
}

/// A text field needs these keys itself.
fn is_typing_key(keys: &KeyboardShortcut) -> bool {
    let function_key = keys.logical_key.name().len() > 1
        && keys.logical_key.name().starts_with('F')
        && keys.logical_key.name()[1..].parse::<u8>().is_ok();
    if function_key {
        return false;
    }
    let m = keys.modifiers;
    let editing = [
        Key::A,
        Key::C,
        Key::V,
        Key::X,
        Key::Y,
        Key::Z,
        Key::ArrowLeft,
        Key::ArrowRight,
        Key::Backspace,
        Key::Delete,
    ];
    !(m.ctrl || m.command || m.alt) || (!m.alt && editing.contains(&keys.logical_key))
}

/// The scripts' shortcuts, before the built-in ones: a key a script registered no longer
/// reaches the built-in shortcut, the game or a panel. Returns the events of switched-off
/// built-in shortcuts, to give to [`show_events`] once the built-in ones ran.
pub fn shortcuts(ctx: &Context, s: &mut EditorState) -> Vec<Event> {
    if take(ctx, &SAFE_KEYS) {
        let on = !s.editor_scripts.enabled;
        super::set_enabled(s, on);
        return Vec::new();
    }
    let playing = s.play.in_play_mode();
    let typing = ctx.egui_wants_keyboard_input();
    let mut keys: Vec<KeyboardShortcut> = Vec::new();
    for (k, file) in &s.editor_scripts.hooks {
        if let HookKey::Shortcut { keys: k, when } = k
            && when.now(playing)
            && !s.editor_scripts.is_off(file)
            && !reserved(k, playing)
            && !(typing && is_typing_key(k))
            && !keys.contains(k)
        {
            keys.push(*k);
        }
    }
    for k in keys {
        if !take(ctx, &k) {
            continue;
        }
        let pick = |h: &HookKey| matches!(h, HookKey::Shortcut { keys, when } if *keys == k && when.now(playing));
        dispatch(s, CALL_BUDGET, true, pick, |_, f| f.call::<Value>(()));
        ctx.request_repaint();
    }
    let off: Vec<KeyboardShortcut> = s
        .editor_scripts
        .control
        .disabled_keys
        .iter()
        .map(|(k, _)| *k)
        .filter(|k| !reserved(k, playing))
        .collect();
    if off.is_empty() {
        return Vec::new();
    }
    ctx.input_mut(|i| {
        let (hidden, kept) = std::mem::take(&mut i.events)
            .into_iter()
            .partition(|e| off.iter().any(|k| presses(e, k)));
        i.events = kept;
        hidden
    })
}

/// Remove the presses of `keys` from this frame; true when there was one that is not the
/// repeat of a held key.
fn take(ctx: &Context, keys: &KeyboardShortcut) -> bool {
    ctx.input_mut(|i| {
        let mut pressed = false;
        i.events.retain(|e| {
            let hit = presses(e, keys);
            pressed |= hit && !matches!(e, Event::Key { repeat: true, .. });
            !hit
        });
        pressed
    })
}

/// Events the built-in shortcuts did not get to see: text fields, panels and the game do.
pub fn show_events(ctx: &Context, events: Vec<Event>) {
    if !events.is_empty() {
        ctx.input_mut(|i| i.events.extend(events));
    }
}

// ---- commands ----------------------------------------------------------------------------------

/// A menu path as it is compared: current menu names, any case, without the trailing dots.
pub fn command_key(path: &str) -> String {
    crate::renames::menu_path(path.trim())
        .trim_end_matches(['.', '…'])
        .to_lowercase()
}

/// An action as it is compared with the menus' own: what it acts on doesn't matter for some
/// (Create under a Scene Tree row is still Create).
fn action_key(a: &Action) -> String {
    match a {
        Action::Create { what, .. } => format!("{what:?}"),
        Action::PasteObjects { .. } => "PasteObjects".into(),
        Action::Menu(run) => match &**run {
            MenuRun::Make { what, .. } => format!("{what:?}"),
            run => format!("{run:?}"),
        },
        a => format!("{a:?}"),
    }
}

/// The menu paths (as [`command_key`]s) that run `action`, when a script hooks one of them.
pub fn hooked_command(s: &EditorState, action: &Action) -> Vec<String> {
    let hooked: Vec<&String> = s
        .editor_scripts
        .hooks
        .iter()
        .filter(|(_, file)| !s.editor_scripts.is_off(file))
        .filter_map(|(k, _)| match k {
            HookKey::Command { path, .. } => Some(path),
            _ => None,
        })
        .collect();
    if hooked.is_empty() || matches!(action, Action::Unhooked(_)) {
        return Vec::new();
    }
    let key = action_key(action);
    let mut paths: Vec<String> = crate::search::menu_items::all(s)
        .into_iter()
        .filter(|m| action_key(&m.run.action()) == key)
        .map(|m| command_key(&m.path))
        .filter(|p| hooked.contains(&p))
        .collect();
    paths.dedup();
    paths
}

fn run_command_hooks(s: &mut EditorState, paths: &[String], kind: CommandHook) -> Ran {
    let mut all = Ran::default();
    for p in paths {
        s.editor_scripts.control.running_command = Some(p.clone());
        let pick = |h: &HookKey| matches!(h, HookKey::Command { path, kind: k } if path == p && *k == kind);
        let r = dispatch(s, CALL_BUDGET, true, pick, |_, f| f.call::<Value>(()));
        all.count += r.count;
        all.refused |= r.refused;
    }
    s.editor_scripts.control.running_command = None;
    all
}

/// The Before and Replace functions of a command; true when the built-in one still runs.
/// Nothing stops Stop.
pub fn before_command(s: &mut EditorState, paths: &[String], stops_play: bool) -> bool {
    if paths.is_empty() {
        return true;
    }
    if run_command_hooks(s, paths, CommandHook::Before).refused && !stops_play {
        return false;
    }
    run_command_hooks(s, paths, CommandHook::Replace).count == 0 || stops_play
}

pub fn after_command(s: &mut EditorState, paths: &[String]) {
    if !paths.is_empty() {
        run_command_hooks(s, paths, CommandHook::After);
    }
}

// ---- overlays ----------------------------------------------------------------------------------

/// Draw the scripts' interface over `rect` of `ui`.
pub fn overlay(ui: &mut Ui, s: &mut EditorState, place: Place, rect: egui::Rect) {
    let pick = |k: &HookKey| *k == HookKey::Overlay(place);
    if !rect.is_positive() || !s.editor_scripts.hooks.iter().any(|(k, _)| pick(k)) {
        return;
    }
    let layout = match place {
        Place::Toolbar => egui::Layout::left_to_right(egui::Align::Center),
        _ => egui::Layout::top_down(egui::Align::Min),
    };
    let builder = egui::UiBuilder::new()
        .max_rect(rect)
        .layout(layout)
        .id_salt(("misty_script_overlay", place as u8));
    ui.scope_builder(builder, |ui| {
        ui.shrink_clip_rect(rect);
        let size = (rect.width(), rect.height());
        dispatch(s, FRAME_BUDGET, false, pick, |lua, f| {
            super::gui::run(lua, ui, || f.call::<Value>(size))
        });
    });
    if std::mem::take(&mut s.editor_scripts.repaint) {
        ui.ctx().request_repaint();
    }
}
