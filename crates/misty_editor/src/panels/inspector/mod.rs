//! Inspector panel: GameObject header and one foldout per component.
//! With several objects selected, edits apply to all of them (only shared components are shown).

pub(crate) mod anim;
mod animator;
pub(crate) mod asset_list;
mod audio_editors;
mod call_methods;
pub(crate) mod card;
mod cloth_editors;
mod cloud_editors;
mod decal_editors;
mod editors;
mod fog_editors;
mod font_asset_editor;
mod glow_editors;
mod input_editors;
mod joint_editors;
mod layer_mask;
mod light_area;
mod light_probe_editor;
mod light_shadows;
mod lightmap_editors;
mod lod_editor;
mod mask_editor;
#[cfg(test)]
pub use mask_editor::IMPORT_LABEL as MASK_IMPORT_LABEL;
mod bt_editors;
mod material;
mod material_features;
#[cfg(test)]
mod material_tests;
mod mesh_builder_editor;
mod mixed;
mod mixer_inspector;
mod model_settings;
mod nav_editors;
pub use bt_editors::offered as component_offered;
pub use nav_editors::area_color32 as nav_area_color;
mod net_editors;
mod occlusion_editors;
mod override_editor;
mod overrides;
pub(in crate::panels) mod particles;
mod physics_editors;
pub(crate) mod physics_material_editor;
mod post_volume;
mod post_volume_fx;
mod post_volume_screen;
mod post_volume_trace;
pub(crate) mod prefab_overrides;
mod preset_asset;
mod preset_fields;
mod preset_picker;
mod probe_editor;
mod rig_editors;
mod saveloc_editors;
pub(in crate::panels) mod shader_material;
mod skinned_editors;
pub(crate) mod slots;
mod spline_editors;
mod sprite_border;
mod sprite_editors;
pub(crate) mod terrain;
mod texture_import;
pub(crate) mod texture_square;
mod tilemap_editors;
mod timeline_editors;
mod tree_asset;
mod ui_editors;
mod vcam_editors;
mod vehicle_editors;
mod video_editors;
mod visual_effect;
mod water;
mod weather_editors;
mod wind_editors;
mod world_partition_editors;

use egui::{RichText, Ui};
use misty_engine::hecs::Entity;
use misty_engine::scene::registry;

use crate::actions::Action;
use crate::branding::icons::{self, Icon};
use crate::i18n::tr;
use crate::state::{EditorState, object_icon};
use crate::theme;

pub(crate) use editors::script_fields;
pub use preset_picker::window as preset_window;

pub fn show(ui: &mut Ui, state: &mut EditorState) {
    show_inner(ui, state);
    // The aligned value column belongs to this panel only.
    crate::widgets::clear_value_column(ui);
}

fn show_inner(ui: &mut Ui, state: &mut EditorState) {
    layer_mask::publish_names(ui.ctx(), &state.project_settings.tags_and_layers);
    lock_row(ui, state);

    // A locked Inspector keeps showing the objects it was locked on.
    if !state.inspector_locked {
        state.inspector_targets = state.selection.list().to_vec();
        if let Some(a) = state.selection.active() {
            // Active object first: its values are the ones displayed.
            state.inspector_targets.retain(|e| *e != a);
            state.inspector_targets.insert(0, a);
        }
    }
    let scene = &state.scene;
    state.inspector_targets.retain(|e| scene.contains(*e));
    let targets = state.inspector_targets.clone();
    let Some(&e) = targets.first() else {
        // Nothing in the scene selected: show the selected asset, if any.
        if let Some(rel) = state.inspector_asset.clone() {
            if scrolls_itself(&rel) {
                card::begin_body(ui);
                asset_inspector(ui, state, &rel);
                return;
            }
            // A Standard material with its feature sections, or a sprite's import settings,
            // are taller than the panel: scroll.
            let mut area = egui::ScrollArea::vertical().auto_shrink(false);
            if let Some(px) = crate::capture::inspector_scroll() {
                area = area.vertical_scroll_offset(px);
            }
            area.show(ui, |ui| {
                card::begin_body(ui);
                asset_inspector(ui, state, &rel);
            });
        }
        return;
    };

    let mut area = egui::ScrollArea::vertical().auto_shrink(false);
    if let Some(px) = crate::capture::inspector_scroll() {
        area = area.vertical_scroll_offset(px);
    }
    area.show(ui, |ui| {
        card::begin_body(ui);
        {
            misty_engine::profile_scope!("Inspector.Header");
            header(ui, state, &targets);
        }
        if targets.len() == 1 {
            misty_engine::profile_scope!("Inspector.PrefabRow");
            prefab_overrides::begin(state, e);
            prefab_overrides::prefab_row(ui, state, e);
        } else {
            prefab_overrides::end();
        }
        if targets.len() > 1 {
            ui.label(
                RichText::new(format!("{} objects selected", targets.len()))
                    .color(theme::text_dim()),
            );
        }
        ui.add_space(6.0);
        for name in shared_components(state, &targets) {
            // One profiler scope per component card ("Inspector: Mesh Renderer").
            let _scope = misty_engine::profiler::Scope::begin_lazy(
                || format!("Inspector: {name}"),
                Some(misty_engine::profiler::Category::Ui),
            );
            if name == "Scripts" {
                editors::script_sections(ui, state, e);
            } else {
                component_section(ui, state, &targets, &name);
            }
        }
        prefab_overrides::removed_components(ui, state);
        {
            misty_engine::profile_scope!("Inspector.Material");
            material_previews(ui, state, e);
        }
        ui.add_space(8.0);
        misty_engine::profile_scope!("Inspector.AddComponent");
        editors::add_component_button(ui, state, e);
        prefab_overrides::end();
    });
}

/// Components present on every target, in the active object's order.
fn shared_components(state: &EditorState, targets: &[Entity]) -> Vec<String> {
    let names = state.scene.component_names(targets[0]);
    let shared: Vec<String> = names
        .into_iter()
        .filter(|n| {
            registry::find(n)
                .is_some_and(|info| targets.iter().all(|t| (info.has)(&state.scene.world, *t)))
        })
        .collect();
    // UI objects show their Rect Transform in place of the Transform.
    if shared.iter().any(|n| n == "Rect Transform") {
        return shared.into_iter().filter(|n| n != "Transform").collect();
    }
    shared
}

fn lock_row(ui: &mut Ui, state: &mut EditorState) {
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let lock = if state.inspector_locked {
                "🔒"
            } else {
                "🔓"
            };
            if ui
                .add(egui::Button::new(lock).frame(false))
                .on_hover_text(tr!("Lock Properties"))
                .clicked()
            {
                state.inspector_locked = !state.inspector_locked;
            }
        });
    });
}

/// Icon, active toggle, name, Static; then Tag and Layer. Name edits only the active object.
fn header(ui: &mut Ui, state: &mut EditorState, targets: &[Entity]) {
    let e = targets[0];
    let icon = object_icon(&state.scene, e);
    let before = (*state.scene.game_object(e)).clone();
    let mut go = before.clone();
    let multi = targets.len() > 1;
    let others: Vec<misty_engine::scene::GameObject> = targets[1..]
        .iter()
        .map(|t| (*state.scene.game_object(*t)).clone())
        .collect();
    let differs = |f: fn(&misty_engine::scene::GameObject) -> String| {
        others.iter().any(|o| f(o) != f(&before))
    };
    let mixed_active = differs(|g| g.active.to_string());
    let mixed_static = differs(|g| g.is_static.to_string());
    let mixed_tag = differs(|g| g.tag.clone());
    let mixed_layer = differs(|g| g.layer.to_string());
    let mut changed = false;
    let names = state.project_settings.tags_and_layers.clone();
    let mut open_tags = false;
    ui.horizontal(|ui| {
        if let Some(brand) = crate::state::object_brand_icon(&state.scene, e) {
            let tint = ui.visuals().text_color();
            icons::image(ui, brand, 24.0, tint);
        } else {
            let icon = RichText::new(icon).size(22.0);
            let icon = if state.scene.prefab_link(e).is_some() {
                icon.color(theme::prefab())
            } else {
                icon
            };
            ui.label(icon);
        }
        changed |= ui
            .add(egui::Checkbox::new(&mut go.active, "").indeterminate(mixed_active))
            .changed();
        // Leave room for the Static toggle so the row never widens the Inspector.
        let name_w = (ui.available_width() - 124.0).max(40.0);
        if multi {
            ui.add_enabled(
                false,
                egui::TextEdit::singleline(&mut "—".to_owned()).desired_width(name_w),
            );
        } else {
            changed |= ui
                .add(egui::TextEdit::singleline(&mut go.name).desired_width(name_w))
                .changed();
        }
        changed |= ui
            .add(egui::Checkbox::new(&mut go.is_static, tr!("Static")).indeterminate(mixed_static))
            .changed();
        changed |= occlusion_editors::static_menu(ui, &mut go);
    });
    ui.horizontal(|ui| {
        crate::widgets::input_fills(ui);
        ui.label(tr!("Tag"));
        egui::ComboBox::from_id_salt("insp_tag")
            .selected_text(if mixed_tag {
                mixed::DASH
            } else {
                go.tag.as_str()
            })
            .width(110.0)
            .show_ui(ui, |ui| {
                for t in names.all_tags() {
                    if ui.selectable_label(go.tag == t, &t).clicked() {
                        go.tag = t;
                        changed = true;
                    }
                }
                ui.separator();
                open_tags |= ui.selectable_label(false, tr!("Add Tag…")).clicked();
            });
        ui.label(tr!("Layer"));
        let layer_name = match names.layer_name(go.layer as i32) {
            "" => go.layer.to_string(),
            n => n.to_owned(),
        };
        egui::ComboBox::from_id_salt("insp_layer")
            .selected_text(if mixed_layer {
                mixed::DASH.to_owned()
            } else {
                layer_name
            })
            .width(110.0)
            .show_ui(ui, |ui| {
                for (i, l) in names.named_layers() {
                    let label = format!("{i}: {l}");
                    changed |= ui.selectable_value(&mut go.layer, i, label).changed();
                }
                ui.separator();
                open_tags |= ui.selectable_label(false, tr!("Add Layer…")).clicked();
            });
    });
    if open_tags {
        crate::project_settings::open_at(state, crate::project_settings::Category::TagsAndLayers);
    }
    if !changed {
        return;
    }
    for &t in targets {
        let mut g = state.scene.game_object_mut(t);
        if go.active != before.active {
            g.active = go.active;
        }
        if go.is_static != before.is_static {
            g.is_static = go.is_static;
        }
        if go.static_flags != before.static_flags {
            g.static_flags = go.static_flags;
        }
        if go.tag != before.tag {
            g.tag = go.tag.clone();
        }
        if go.layer != before.layer {
            g.layer = go.layer;
        }
        if t == e && go.name != before.name {
            g.name = go.name.clone();
        }
    }
    let label = if go.name != before.name {
        format!("Rename {}", before.name)
    } else if go.active != before.active {
        "Toggle Active State".to_owned()
    } else if go.is_static != before.is_static || go.static_flags != before.static_flags {
        "Change Static".to_owned()
    } else if go.tag != before.tag {
        "Change Tag".to_owned()
    } else {
        "Change Layer".to_owned()
    };
    state.mark_edited(&label);
}

/// The designer's icon for a component header (the Light's only when it is Directional).
fn component_brand_icon(state: &EditorState, e: Entity, name: &str) -> Option<Icon> {
    match name {
        "Camera" | "Virtual Camera" => Some(Icon::Camera),
        "Character Controller" => Some(Icon::CharacterController),
        "Post-process Volume" => Some(Icon::SkyVolume),
        "Light" => state
            .scene
            .world
            .get::<&misty_engine::scene::Light>(e)
            .is_ok_and(|l| l.kind == misty_engine::scene::LightType::Directional)
            .then_some(Icon::SunLight),
        _ => None,
    }
}

/// Components whose names the translation files cover: the ones a new user meets first (the
/// Inspector, Add Component and the Component menu show names in the editor's language when
/// translated, in English otherwise).
#[cfg(test)]
pub fn translated_components() -> &'static [&'static str] {
    &[
        "Transform",
        "Rect Transform",
        "Camera",
        "Light",
        "Mesh Filter",
        "Mesh Renderer",
        "Skinned Mesh Renderer",
        "Rigidbody",
        "Box Collider",
        "Sphere Collider",
        "Capsule Collider",
        "Mesh Collider",
        "Character Controller",
        "Hinge Joint",
        "Fixed Joint",
        "Spring Joint",
        "Audio Source",
        "Audio Listener",
        "Audio Reverb Zone",
        "Animator",
        "Animation",
        "Particle System",
        "Visual Effect",
        "Post-process Volume",
        "Reflection Probe",
        "Light Probe Group",
        "LOD Group",
        "Terrain",
        "Terrain Collider",
        "Wind Zone",
        "Fog Volume",
        "Decal Projector",
        "Canvas",
        "Canvas Scaler",
        "Image",
        "Text",
        "Button",
        "Localized Text",
        "Sprite Renderer",
        "Rigidbody 2D",
        "Box Collider 2D",
        "Circle Collider 2D",
        "Nav Mesh Agent",
        "NavMesh Surface",
        "Video Player",
        "Saveable",
        "Water Surface",
    ]
}

/// Foldout header with enable toggle and ⋮ menu, then the component's fields.
fn component_section(ui: &mut Ui, state: &mut EditorState, targets: &[Entity], name: &str) {
    let e = targets[0];
    let id = ui.make_persistent_id(("component", name));
    let removable = registry::find(name).is_some_and(|i| i.removable);
    let header = |ui: &mut Ui, state: &mut EditorState| {
        prefab_overrides::header_marker(ui, name);
        if let Some(enabled) = editors::enabled_flag(state, e, name) {
            let mut on = enabled;
            let mixed = targets[1..]
                .iter()
                .any(|t| editors::enabled_flag(state, *t, name) != Some(enabled));
            if ui
                .add(egui::Checkbox::new(&mut on, "").indeterminate(mixed))
                .changed()
            {
                for &t in targets {
                    editors::set_enabled(state, t, name, on);
                }
                refresh_live_physics(state, targets, name);
                let verb = if on { "Enable" } else { "Disable" };
                state.mark_edited(&format!("{verb} {name}"));
            }
        }
        let bold = theme::bold(ui.ctx(), tr(name));
        let title = match component_brand_icon(state, e, name) {
            Some(icon) => {
                let tint = ui.visuals().strong_text_color();
                icons::image(ui, icon, 16.0, tint);
                ui.add(egui::Label::new(bold).sense(egui::Sense::click()))
            }
            None => {
                ui.label(editors::icon(name));
                ui.add(egui::Label::new(bold).sense(egui::Sense::click()))
            }
        };
        // Tutorial target `inspector.<Component>`: the header row.
        if crate::tutorials::targets::enabled() {
            let row = title.rect.with_max_x(ui.clip_rect().right() - 4.0);
            crate::tutorials::targets::mark(ui, &format!("inspector.{name}"), row);
        }
        // Right-clicking the title opens the same menu as ⋮.
        title.context_menu(|ui| component_menu(ui, state, targets, name, removable));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.menu_button("⋮", |ui| {
                component_menu(ui, state, targets, name, removable)
            });
            let target = crate::presets::PickTarget::Component {
                name: name.to_owned(),
                targets: targets.to_vec(),
            };
            preset_picker::button(ui, state, target, serde_json::Value::Null);
        });
        title
    };
    let body = |ui: &mut Ui, state: &mut EditorState| {
        // Fields inside are tutorial targets `inspector.<Component>/<Field>`.
        let _scope = crate::tutorials::targets::scope(&format!("inspector.{name}"));
        let before = to_json(state, e, name);
        mixed::begin(state, targets, name);
        let start = prefab_overrides::body_start(ui);
        let edited = editors::edit(ui, state, targets, name);
        prefab_overrides::style_body(ui, state, name, start);
        mixed::end();
        let after = to_json(state, e, name);
        // Some editors change the component without reporting it: compare the values too.
        if edited || before != after {
            let label = step_name(state, targets, name, before.as_ref(), after.as_ref());
            if name != "Transform" {
                propagate(state, targets, name, before);
            }
            refresh_live_physics(state, targets, name);
            state.mark_edited(&label);
        }
    };
    card::card(ui, id, state, header, body);
}

/// While playing, a Rigidbody or collider edit (3D or 2D) reaches the running physics world (it
/// was read only when Play started).
fn refresh_live_physics(state: &mut EditorState, targets: &[Entity], name: &str) {
    const LIVE: [&str; 11] = [
        "Rigidbody",
        "Box Collider",
        "Sphere Collider",
        "Capsule Collider",
        "Mesh Collider",
        "Rigidbody 2D",
        "Box Collider 2D",
        "Circle Collider 2D",
        "Capsule Collider 2D",
        "Polygon Collider 2D",
        "Edge Collider 2D",
    ];
    if !LIVE.contains(&name) || !state.play.in_play_mode() {
        return;
    }
    if let Some(rt) = state.runtime.as_mut() {
        rt.refresh_live_physics(&mut state.scene, targets);
    }
}

/// Component context menu. Reset, Remove and Paste act on every target; Move and Copy on the
/// active object only (Move is unavailable while several objects are edited).
fn component_menu(
    ui: &mut Ui,
    state: &mut EditorState,
    targets: &[Entity],
    name: &str,
    removable: bool,
) {
    use crate::component_ops::{can_move, can_paste_as_new};
    let (e, n, all) = (targets[0], name.to_owned(), targets.to_vec());
    let single = targets.len() == 1;
    let act = |ui: &mut Ui, state: &mut EditorState, label: &str, enabled: bool, action: Action| {
        if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
            state.push(action);
            ui.close();
        }
    };
    let reset = Action::ResetComponent {
        entities: all.clone(),
        name: n.clone(),
    };
    act(ui, state, &tr!("Reset"), true, reset);
    ui.separator();
    let remove = Action::RemoveComponent {
        entities: all.clone(),
        name: n.clone(),
    };
    act(ui, state, &tr!("Remove Archetype"), removable, remove);
    for (label, dir) in [(tr!("Move Up"), -1), (tr!("Move Down"), 1)] {
        let enabled = single && can_move(state, e, name, dir);
        let entity = e;
        let name = n.clone();
        act(
            ui,
            state,
            &label,
            enabled,
            Action::MoveComponent { entity, name, dir },
        );
    }
    ui.separator();
    let copy = Action::CopyComponent {
        entity: e,
        name: n.clone(),
    };
    act(ui, state, &tr!("Copy Archetype"), true, copy);
    let as_new = targets.iter().any(|t| can_paste_as_new(state, *t));
    let paste_new = Action::PasteComponentAsNew {
        entities: all.clone(),
    };
    act(ui, state, &tr!("Paste Archetype As New"), as_new, paste_new);
    let can_paste = state
        .component_clipboard
        .as_ref()
        .is_some_and(|(c, _)| c == name);
    let paste = Action::PasteComponentValues {
        entities: all,
        name: n,
    };
    act(ui, state, &tr!("Paste Archetype Values"), can_paste, paste);
    if single {
        prefab_overrides::component_menu(ui, state, name);
    }
}

/// Undo History name of a component edit: "Move Cube" for Transform, otherwise
/// "Change Light Intensity" (the component and the first field that changed).
fn step_name(
    state: &EditorState,
    targets: &[Entity],
    name: &str,
    before: Option<&serde_json::Value>,
    after: Option<&serde_json::Value>,
) -> String {
    let (Some(b), Some(a)) = (before, after) else {
        return format!("Change {name}");
    };
    if name == "Transform" {
        let who = match targets {
            [one] => state.scene.name(*one),
            many => format!("{} Objects", many.len()),
        };
        let verb = match crate::undo_names::changed_field(b, a).as_deref() {
            Some("Rotation" | "Euler Hint") => "Rotate",
            Some("Scale") => "Scale",
            _ => "Move",
        };
        return format!("{verb} {who}");
    }
    crate::undo_names::component_change(name, b, a)
}

fn to_json(state: &EditorState, e: Entity, name: &str) -> Option<serde_json::Value> {
    registry::find(name).and_then(|info| (info.to_json)(&state.scene.world, e))
}

/// Copy the fields that changed on the active object to the other targets.
fn propagate(
    state: &mut EditorState,
    targets: &[Entity],
    name: &str,
    before: Option<serde_json::Value>,
) {
    let Some(info) = registry::find(name) else {
        return;
    };
    let (Some(serde_json::Value::Object(before)), Some(serde_json::Value::Object(after))) =
        (before, to_json(state, targets[0], name))
    else {
        return;
    };
    for &t in &targets[1..] {
        let Some(serde_json::Value::Object(mut obj)) = (info.to_json)(&state.scene.world, t) else {
            continue;
        };
        if name == "Rect Transform" {
            merge_axes(&before, &after, &mut obj);
        } else {
            merge_changes(&before, &after, &mut obj);
        }
        let _ = (info.from_json)(&mut state.scene.world, t, serde_json::Value::Object(obj));
    }
}

/// [`merge_changes`] for a Rect Transform: X and Y are separate, as on the Transform, so typing
/// a Pos X for several buttons keeps each one's own Pos Y.
fn merge_axes(
    before: &serde_json::Map<String, serde_json::Value>,
    after: &serde_json::Map<String, serde_json::Value>,
    target: &mut serde_json::Map<String, serde_json::Value>,
) {
    use serde_json::Value;
    for (k, v) in after {
        if let (Some(Value::Array(old)), Value::Array(new), Some(Value::Array(t))) =
            (before.get(k), v, target.get_mut(k))
        {
            for ((o, n), t) in old.iter().zip(new).zip(t) {
                if o != n {
                    *t = n.clone();
                }
            }
        }
    }
}

/// Apply the fields that differ between `before` and `after` to `target`. Nested objects
/// (such as per-element material overrides) merge field by field, so each target keeps the
/// values that weren't edited; emptied nested objects are dropped.
fn merge_changes(
    before: &serde_json::Map<String, serde_json::Value>,
    after: &serde_json::Map<String, serde_json::Value>,
    target: &mut serde_json::Map<String, serde_json::Value>,
) {
    use serde_json::{Map, Value};
    let empty = Map::new();
    for (k, v) in after {
        if before.get(k) == Some(v) {
            continue;
        }
        let old = match before.get(k) {
            Some(Value::Object(o)) => Some(o),
            None => Some(&empty),
            _ => None,
        };
        match (old, v, target.get_mut(k)) {
            (Some(old), Value::Object(new), Some(Value::Object(t))) => {
                merge_changes(old, new, t);
                // Component structs always have fields: an empty object is an emptied map entry.
                if t.is_empty() {
                    target.remove(k);
                }
            }
            _ => {
                target.insert(k.clone(), v.clone());
            }
        }
    }
    for (k, old) in before {
        if after.contains_key(k) {
            continue;
        }
        match (old, target.get_mut(k)) {
            (Value::Object(old), Some(Value::Object(t))) => {
                merge_changes(old, &empty, t);
                if t.is_empty() {
                    target.remove(k);
                }
            }
            _ => {
                target.remove(k);
            }
        }
    }
}

/// Inline editors for the materials the object renders with (like the material section under the components).
fn material_previews(ui: &mut Ui, state: &mut EditorState, e: Entity) {
    let Some(rel) = state
        .scene
        .world
        .get::<&misty_engine::scene::MeshRenderer>(e)
        .ok()
        .and_then(|r| r.material.clone())
    else {
        return;
    };
    let name = crate::assets::AssetDatabase::material_name(Some(&rel));
    let id = ui.make_persistent_id(("inline_material", &rel));
    let header = |ui: &mut Ui, _: &mut EditorState| {
        ui.label("◍");
        let title = theme::bold(ui.ctx(), format!("{name} (Material)"));
        ui.add(egui::Label::new(title).sense(egui::Sense::click()))
    };
    card::card(ui, id, state, header, |ui, state| {
        material::material_asset(ui, state, &rel)
    });
}

/// Assets ▸ Create ▸ Physics Material.
pub fn create_physics_material(dir: &std::path::Path) -> Result<std::path::PathBuf, String> {
    physics_material_editor::create(dir)
}

/// Assets whose Inspector has its own scrolling part (with a preview, a list or buttons that
/// stay in view around it).
fn scrolls_itself(rel: &str) -> bool {
    misty_engine::models::is_model(rel)
        || misty_engine::preset::is_preset(rel)
        || misty_engine::animation::is_controller(rel)
        || misty_engine::audio::is_mixer(rel)
        || misty_engine::timeline::is_timeline(rel)
}

/// Inspector for a Project asset: material editor, or a read-only prefab summary.
fn asset_inspector(ui: &mut Ui, state: &mut EditorState, rel: &str) {
    crate::panels::asset_groups::addressable_header(ui, state, rel);
    if rel.ends_with(".prefab") {
        prefab_asset(ui, state, rel);
        return;
    }
    if misty_engine::preset::is_preset(rel) {
        preset_asset::preset_asset(ui, state, rel);
        return;
    }
    if rel.ends_with(&format!(".{}", misty_engine::trees::EXTENSION)) {
        tree_asset::tree_asset(ui, state, rel);
        return;
    }
    if misty_engine::audio::is_clip(rel) {
        audio_editors::clip_asset(ui, state, rel);
        return;
    }
    if misty_engine::animation::is_clip(rel) {
        anim::clip_asset(ui, state, rel);
        return;
    }
    if misty_engine::animation::is_controller(rel) {
        animator::controller_asset(ui, state, rel);
        return;
    }
    if misty_engine::animation::is_override_controller(rel) {
        override_editor::override_asset(ui, state, rel);
        return;
    }
    if misty_engine::animation::is_mask(rel) {
        mask_editor::mask_asset(ui, state, rel);
        return;
    }
    if misty_engine::animation::is_avatar(rel) {
        mask_editor::avatar_asset(ui, state, rel);
        return;
    }
    if misty_engine::physics::material::is_physics_material(rel) {
        physics_material_editor::physics_material_asset(ui, state, rel);
        return;
    }
    if misty_engine::audio::is_mixer(rel) {
        mixer_inspector::mixer_asset(ui, state, rel);
        return;
    }
    if misty_engine::input::actions::asset::is_actions_path(rel) {
        input_editors::actions_asset(ui, state, rel);
        return;
    }
    if misty_engine::timeline::is_timeline(rel) {
        timeline_editors::timeline_asset(ui, state, rel);
        return;
    }
    if misty_engine::video::is_video_like(rel) {
        video_editors::video_asset(ui, state, rel);
        return;
    }
    if misty_engine::tilemap::tile::is_tile(rel) {
        tilemap_editors::tile_asset(ui, state, rel);
        return;
    }
    if misty_engine::tilemap::palette::is_palette(rel) {
        tilemap_editors::palette_asset(ui, state, rel);
        return;
    }
    if misty_engine::ui::rich::fonts::is_font(rel) {
        font_asset_editor::font_asset(ui, state, rel);
        return;
    }
    if misty_engine::assets::is_texture(rel) {
        texture_import::texture_asset(ui, state, rel);
        return;
    }
    if misty_engine::models::is_model(rel) {
        model_settings::model_asset(ui, state, rel);
        return;
    }
    if misty_engine::lightmap::is_lightmap(rel) {
        lightmap_editors::lightmap_asset(ui, state, rel);
        return;
    }
    let name = crate::assets::AssetDatabase::material_name(Some(rel));
    ui.horizontal(|ui| {
        ui.label(RichText::new("◍").size(22.0));
        ui.label(crate::theme::bold(ui.ctx(), format!("{name} (Material)")));
        if rel.ends_with(".mat") {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let current = state
                    .assets
                    .materials
                    .get(rel)
                    .and_then(|m| serde_json::to_value(m).ok())
                    .unwrap_or_default();
                let target = crate::presets::PickTarget::Material(rel.to_owned());
                preset_picker::button(ui, state, target, current);
            });
        }
    });
    crate::asset_guids::path_label(ui, rel);
    ui.separator();
    if rel.ends_with(".mat") {
        material::material_asset(ui, state, rel);
        material::preview(ui, state, rel);
    } else {
        ui.weak(tr!("No import settings for this asset."));
    }
}

/// Prefab asset: its objects as a tree and the root's components.
fn prefab_asset(ui: &mut Ui, state: &mut EditorState, rel: &str) {
    let name = crate::assets::AssetDatabase::material_name(Some(rel));
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(crate::state::PREFAB_ICON)
                .size(22.0)
                .color(theme::prefab()),
        );
        ui.label(crate::theme::bold(
            ui.ctx(),
            format!("{name} (Prefab Asset)"),
        ));
    });
    crate::asset_guids::path_label(ui, rel);
    prefab_asset_actions(ui, state, rel);
    ui.separator();
    match state.assets.prefab(rel) {
        Ok(prefab) => {
            let outline = prefab.outline();
            ui.label(format!(
                "{} object{}",
                outline.len(),
                if outline.len() == 1 { "" } else { "s" }
            ));
            egui::Frame::new()
                .fill(theme::field_bg())
                .inner_margin(4.0)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for (n, depth) in &outline {
                        ui.label(
                            RichText::new(format!("{}{n}", "    ".repeat(*depth)))
                                .color(theme::prefab()),
                        );
                    }
                });
            ui.add_space(6.0);
            ui.label(crate::theme::bold(ui.ctx(), tr!("Root archetypes")));
            for c in prefab.root_components() {
                ui.label(format!("{} {c}", editors::icon(&c)));
            }
            ui.add_space(6.0);
            ui.weak(tr!(
                "Drag into the Editor Scene or Scene Tree to create an instance."
            ));
        }
        Err(err) => {
            ui.colored_label(crate::theme::shade(theme::AXIS_X), err);
        }
    }
}

/// Prefab asset buttons: Open Prefab (Prefab Mode), Create Variant; and the base of a variant.
fn prefab_asset_actions(ui: &mut Ui, state: &mut EditorState, rel: &str) {
    let base = state
        .assets
        .prefab(rel)
        .ok()
        .and_then(|p| p.base().map(str::to_owned));
    if let Some(base) = base {
        ui.horizontal(|ui| {
            ui.label(tr!("Variant of"));
            let text = format!(
                "{} {}",
                crate::state::PREFAB_ICON,
                crate::prefabs::display_name(&base)
            );
            if ui
                .link(RichText::new(text).color(theme::prefab()))
                .on_hover_text(&base)
                .clicked()
            {
                crate::prefabs::select_asset(state, &base);
            }
        });
    }
    ui.horizontal(|ui| {
        let model = crate::prefabs::read_only(rel);
        if ui
            .add_enabled(!model, egui::Button::new(tr!("Open Prefab")))
            .on_hover_text(tr!("Edit it in Prefab Mode"))
            .clicked()
        {
            state.push(Action::OpenPrefab {
                path: rel.to_owned(),
                from: None,
            });
        }
        if ui
            .button(tr!("Create Variant"))
            .on_hover_text(tr!("A new prefab that inherits from this one"))
            .clicked()
        {
            state.push(Action::CreatePrefabVariant(rel.to_owned()));
        }
    });
}

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};
    use misty_engine::scene::Camera;

    use super::*;
    use crate::commands;
    use crate::project::ProjectBrowser;

    fn state() -> EditorState {
        EditorState::new(ProjectBrowser::open(
            std::env::temp_dir().join("misty_insp_test"),
        ))
    }

    fn apply_actions(s: &mut EditorState) {
        for a in std::mem::take(&mut s.actions) {
            commands::apply(s, a);
        }
    }

    #[test]
    fn add_component_popup_adds_light() {
        let mut s = state();
        let cam = s.scene.roots()[0];
        s.selection.set(cam);
        let mut h = Harness::builder()
            .with_size([400.0, 1000.0])
            .build_ui_state(|ui, s: &mut EditorState| show(ui, s), s);
        h.run();
        h.get_by_label("Add Archetype").click();
        h.run();
        // The search field has focus; the list itself scrolls.
        h.event(egui::Event::Text("Light".into()));
        h.run();
        h.get_by_label("Light").click();
        h.run();
        apply_actions(h.state_mut());
        assert_eq!(
            h.state().scene.component_names(cam),
            ["Transform", "Camera", "Audio Listener", "Light"]
        );
        assert!(!h.state().inspector_add_open, "popup closes after choosing");
    }

    /// A tester saw the Add Archetype popup vanish when they clicked its search field.
    #[test]
    fn add_component_popup_stays_open_when_search_is_clicked() {
        let mut s = state();
        let cam = s.scene.roots()[0];
        s.selection.set(cam);
        let mut h = Harness::builder()
            .with_size([400.0, 1000.0])
            .build_ui_state(|ui, s: &mut EditorState| show(ui, s), s);
        h.run();
        h.get_by_label("Add Archetype").click();
        h.run();
        // The popup's search field is the focused text box.
        h.get_all_by_role(egui::accesskit::Role::TextInput)
            .find(|n| n.is_focused())
            .expect("focused search field")
            .click();
        h.run();
        assert!(
            h.state().inspector_add_open,
            "clicking the search field keeps it open"
        );
        assert!(h.query_by_label("Light").is_some());
        h.event(egui::Event::Text("Light".into()));
        h.run();
        assert!(h.query_by_label("Light").is_some());
    }

    /// A project with "Assets/Crate.prefab" and one linked instance (selected).
    fn prefab_state(tag: &str) -> (EditorState, Entity, std::path::PathBuf) {
        let root =
            std::env::temp_dir().join(format!("misty_insp_prefab_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut s = EditorState::new(ProjectBrowser::open(root.clone()));
        let e = s.scene.spawn("Crate", None);
        s.scene.spawn("Lid", Some(e));
        let folder = s.project.assets_dir();
        s.push(Action::CreatePrefab { entity: e, folder });
        apply_actions(&mut s);
        s.selection.set(e);
        (s, e, root)
    }

    fn inspector(s: EditorState) -> Harness<'static, EditorState> {
        let mut h = Harness::builder()
            .with_size([400.0, 700.0])
            .build_ui_state(|ui, s: &mut EditorState| show(ui, s), s);
        h.run();
        h
    }

    #[test]
    fn prefab_row_applies_overrides_to_the_asset() {
        let (s, e, root) = prefab_state("apply");
        let mut h = inspector(s);
        h.get_by_label("Overrides ▾").click();
        h.run();
        h.get_by_label("No overrides");
        assert!(
            h.get_by_label("Apply All").accesskit_node().is_disabled(),
            "nothing to apply without overrides"
        );
        h.key_press(egui::Key::Escape);
        h.run();
        h.state_mut().scene.add(e, Camera::default());
        h.run();
        h.get_by_label("Overrides (1) ▾").click();
        h.run();
        h.get_by_label("Camera (added archetype)");
        h.get_by_label("Apply All").click();
        h.run();
        apply_actions(h.state_mut());
        let s = h.state_mut();
        let asset = s.assets.prefab("Assets/Crate.prefab").unwrap();
        assert_eq!(asset.root_components(), ["Transform", "Camera"]);
        assert!(!s.scene.has_prefab_overrides(e, &asset));
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn prefab_row_reverts_and_selects_the_asset() {
        let (mut s, e, root) = prefab_state("revert");
        s.scene.spawn("Extra", Some(e));
        let mut h = inspector(s);
        h.get_by_label("Overrides (1) ▾").click();
        h.run();
        h.get_by_label("Added object");
        h.get_by_label("Revert All").click();
        h.run();
        apply_actions(h.state_mut());
        let reverted = h.state().selection.active().unwrap();
        assert_eq!(reverted, e, "reverted in place");
        assert_eq!(h.state().scene.children(reverted).len(), 1, "Extra removed");

        h.run();
        h.get_by_label("Select").click();
        h.run();
        apply_actions(h.state_mut());
        assert_eq!(
            h.state().inspector_asset.as_deref(),
            Some("Assets/Crate.prefab")
        );
        h.run();
        // The Inspector now shows the asset summary.
        h.get_by_label("Crate (Prefab Asset)");
        h.get_by_label("2 objects");
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn overrides_dropdown_reverts_and_applies_one_change() {
        let (mut s, e, root) = prefab_state("dropdown");
        let lid = s.scene.children(e)[0];
        let mut t = s.scene.transform(lid);
        t.scale = glam::Vec3::splat(2.0);
        s.scene.set_transform(lid, t);
        s.scene.add(e, misty_engine::scene::Light::default());
        let mut h = inspector(s);
        h.get_by_label("Overrides (2) ▾").click();
        h.run();
        h.get_by_label("Transform ▸ Scale");
        h.get_by_label("Light (added archetype)");
        // Rows are grouped by object: the root's light first, then the lid's scale.
        let reverts: Vec<_> = h.get_all_by_label("Revert").collect();
        assert_eq!(reverts.len(), 2);
        reverts[1].click();
        h.run();
        apply_actions(h.state_mut());
        assert_eq!(h.state().scene.transform(lid).scale, glam::Vec3::ONE);
        h.run();
        h.get_by_label("Overrides (1) ▾").click();
        h.run();
        h.get_by_label("Apply").click();
        h.run();
        apply_actions(h.state_mut());
        let s = h.state_mut();
        let asset = s.assets.prefab("Assets/Crate.prefab").unwrap();
        assert!(asset.root_components().contains(&"Light".to_owned()));
        assert!(!s.scene.has_prefab_overrides(e, &asset));
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn overridden_properties_are_bold_with_a_blue_bar() {
        let (mut s, e, root) = prefab_state("bold");
        let lid = s.scene.children(e)[0];
        let mut t = s.scene.transform(lid);
        t.scale = glam::Vec3::splat(2.0);
        s.scene.set_transform(lid, t);
        s.selection.set(lid);
        let mut h = inspector(s);
        h.run();
        assert_eq!(
            prefab_overrides::styled_labels(),
            ["Transform/Scale"],
            "only the overridden label is styled"
        );
        // Back to the prefab's value: nothing is styled.
        let mut t = h.state().scene.transform(lid);
        t.scale = glam::Vec3::ONE;
        h.state_mut().scene.set_transform(lid, t);
        h.run();
        assert!(prefab_overrides::styled_labels().is_empty());
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn removed_components_are_listed_and_can_come_back() {
        let (mut s, e, root) = prefab_state("removed");
        s.scene.add(e, misty_engine::scene::Light::default());
        s.push(Action::ApplyPrefab(e));
        apply_actions(&mut s);
        s.scene.remove_by_name(e, "Light");
        let mut h = inspector(s);
        h.get_by_label("Light (Removed)");
        h.get_by_label("Revert").click();
        h.run();
        apply_actions(h.state_mut());
        assert!(
            h.state()
                .scene
                .world
                .get::<&misty_engine::scene::Light>(e)
                .is_ok()
        );
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn missing_prefab_shows_red_state_with_unpack() {
        let (mut s, e, root) = prefab_state("missing");
        std::fs::remove_file(root.join("Assets/Crate.prefab")).unwrap();
        s.assets.forget_prefabs();
        let mut h = inspector(s);
        h.get_by_label("⬛ Missing Prefab");
        h.get_by_label("Unpack").click();
        h.run();
        apply_actions(h.state_mut());
        assert_eq!(h.state().scene.prefab_link(e), None);
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn prefab_mode_bar_saves_and_goes_back() {
        let (mut s, e, root) = prefab_state("stage_bar");
        s.push(Action::OpenPrefab {
            path: "Assets/Crate.prefab".into(),
            from: Some(e),
        });
        apply_actions(&mut s);
        let stage_root = s.selection.active().unwrap();
        let mut h = Harness::builder().with_size([900.0, 700.0]).build_ui_state(
            |ui, s: &mut EditorState| {
                crate::prefab_mode::bar(ui, s);
                show(ui, s);
            },
            s,
        );
        h.run();
        h.get_by_label("Scenes");
        h.get_by_label("⬛ Crate");
        assert!(h.get_by_label("Save").accesskit_node().is_disabled());
        h.get_by_label("In Context");
        // Edit the prefab: Save lights up and the crumb shows the change.
        h.state_mut().record("Add Light");
        h.state_mut()
            .scene
            .add(stage_root, misty_engine::scene::Light::default());
        h.run();
        h.get_by_label("⬛ Crate*");
        h.get_by_label("Save").click();
        h.run();
        apply_actions(h.state_mut());
        h.run();
        h.get_by_label("⬛ Crate");
        h.get_by_label("◀").click();
        h.run();
        apply_actions(h.state_mut());
        let s = h.state_mut();
        assert!(!crate::prefab_mode::active(s));
        assert!(
            s.scene.world.get::<&misty_engine::scene::Light>(e).is_ok(),
            "the instance in the scene followed the saved prefab"
        );
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn nested_overrides_merge_per_field() {
        use serde_json::json;
        let obj = |v: serde_json::Value| v.as_object().unwrap().clone();
        // The active object turns on tiling; the other keeps its own colour override.
        let before = obj(json!({"enabled": true}));
        let after = obj(json!({"enabled": true, "overrides": {"0": {"tiling": [2, 1]}}}));
        let mut other = obj(json!({"enabled": true, "overrides": {"0": {"color": [1, 0, 0, 1]}}}));
        merge_changes(&before, &after, &mut other);
        assert_eq!(
            serde_json::Value::Object(other.clone()),
            json!({"enabled": true, "overrides": {"0": {"color": [1, 0, 0, 1], "tiling": [2, 1]}}})
        );
        // Turning it off again removes only tiling; emptied entries disappear.
        merge_changes(&after, &before, &mut other);
        assert_eq!(
            serde_json::Value::Object(other.clone()),
            json!({"enabled": true, "overrides": {"0": {"color": [1, 0, 0, 1]}}})
        );
        let mut only_tiling = after.clone();
        merge_changes(&after, &before, &mut only_tiling);
        assert_eq!(
            serde_json::Value::Object(only_tiling),
            json!({"enabled": true})
        );
    }

    #[test]
    fn multi_edit_propagates_only_changed_fields() {
        let mut s = state();
        let a = s.scene.spawn("A", None);
        let b = s.scene.spawn("B", None);
        s.scene.add(a, Camera::default());
        s.scene.add(
            b,
            Camera {
                near: 2.0,
                ..Default::default()
            },
        );
        let before = to_json(&s, a, "Camera");
        s.scene.world.get::<&mut Camera>(a).unwrap().fov = 90.0;
        propagate(&mut s, &[a, b], "Camera", before);
        let cb = s.scene.world.get::<&Camera>(b).unwrap();
        assert_eq!(cb.fov, 90.0);
        assert_eq!(cb.near, 2.0, "unchanged fields keep their own values");
    }

    #[test]
    fn a_pos_x_edit_of_several_ui_objects_keeps_each_pos_y() {
        use misty_engine::scene::RectTransform;
        let mut s = state();
        let at = |x: f32, y: f32| RectTransform {
            anchored_position: glam::Vec2::new(x, y),
            ..Default::default()
        };
        let list: Vec<Entity> = [40.0, 0.0, -40.0]
            .into_iter()
            .map(|y| {
                let e = s.scene.spawn("Button", None);
                s.scene.add(e, at(5.0, y));
                e
            })
            .collect();
        let before = to_json(&s, list[0], "Rect Transform");
        s.scene
            .world
            .get::<&mut RectTransform>(list[0])
            .unwrap()
            .anchored_position
            .x = 30.0;
        propagate(&mut s, &list, "Rect Transform", before);
        for (e, y) in list.iter().zip([40.0, 0.0, -40.0]) {
            assert_eq!(
                *s.scene.world.get::<&RectTransform>(*e).unwrap(),
                at(30.0, y)
            );
        }
    }

    #[test]
    fn copy_paste_component_values() {
        let mut s = state();
        let (a, b) = (s.scene.spawn("A", None), s.scene.spawn("B", None));
        s.scene.add(
            a,
            Camera {
                fov: 30.0,
                ..Default::default()
            },
        );
        s.scene.add(b, Camera::default());
        s.selection.set(a);
        let mut h = inspector(s);
        // Copy from A through the Camera header's ⋮ menu.
        h.get_all_by_label("⋮").last().unwrap().click();
        h.run();
        h.get_by_label("Copy Archetype").click();
        h.run();
        apply_actions(h.state_mut());
        // Paste onto B.
        h.state_mut().selection.set(b);
        h.run();
        h.get_all_by_label("⋮").last().unwrap().click();
        h.run();
        h.get_by_label("Paste Archetype Values").click();
        h.run();
        let s = h.state_mut();
        apply_actions(s);
        assert_eq!(s.scene.world.get::<&Camera>(b).unwrap().fov, 30.0);
        s.push(Action::Undo);
        apply_actions(s);
        assert_eq!(s.scene.world.get::<&Camera>(b).unwrap().fov, 60.0);
    }

    #[test]
    fn preset_button_opens_the_picker_and_applies_to_every_target() {
        let root = std::env::temp_dir().join("misty_insp_presets");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Assets")).unwrap();
        let mut s = EditorState::new(ProjectBrowser::open(root));
        let (a, b) = (s.scene.spawn("A", None), s.scene.spawn("B", None));
        s.scene.add(a, Camera::default());
        s.scene.add(b, Camera::default());
        let wide = misty_engine::preset::Preset::of_value(
            "Camera",
            &Camera {
                fov: 90.0,
                ..Default::default()
            },
        );
        crate::presets::save_new(&mut s, wide, "Wide").unwrap();
        s.selection.set(a);
        s.selection.toggle(b);
        let mut h = Harness::builder().with_size([700.0, 700.0]).build_ui_state(
            |ui, s: &mut EditorState| {
                show(ui, s);
                preset_window(ui.ctx(), s);
            },
            s,
        );
        h.run();
        h.get_all_by_label(crate::presets::PRESET_ICON)
            .last()
            .unwrap()
            .click();
        h.run();
        assert!(h.state().preset_picker.is_some());
        h.get_by_label(&format!("{} Wide", crate::presets::PRESET_ICON))
            .click();
        h.run();
        let s = h.state_mut();
        apply_actions(s);
        for e in [a, b] {
            assert_eq!(s.scene.world.get::<&Camera>(e).unwrap().fov, 90.0);
        }
        s.push(Action::Undo);
        apply_actions(s);
        assert_eq!(s.scene.world.get::<&Camera>(b).unwrap().fov, 60.0);
    }

    #[test]
    fn mixed_values_show_a_dash_and_edits_apply_to_all() {
        let mut s = state();
        let (a, b) = (s.scene.spawn("A", None), s.scene.spawn("B", None));
        s.scene.add(a, Camera::default());
        s.scene.add(
            b,
            Camera {
                depth: 3.0,
                ..Default::default()
            },
        );
        let mut t = s.scene.transform(b);
        t.position.y = 2.0;
        s.scene.set_transform(b, t);
        s.selection.set_many(vec![a, b]);
        let mut h = inspector(s);
        // Name, Position Y and the Camera's Depth differ: three dashes (plus the name field).
        let spin = |h: &Harness<'_, EditorState>| {
            h.get_all_by_value("—")
                .filter(|n| n.accesskit_node().role() == egui::accesskit::Role::SpinButton)
                .count()
        };
        assert_eq!(spin(&h), 2, "Position Y and Depth are mixed");
        h.get_by_role(egui::accesskit::Role::TextInput); // the multi-object name field
        // Typing into the mixed Depth field sets it on both cameras.
        let depth = h
            .get_all_by_value("—")
            .rfind(|n| n.accesskit_node().role() == egui::accesskit::Role::SpinButton)
            .unwrap();
        depth.click();
        h.run();
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.event(egui::Event::Text("5".into()));
        h.run();
        h.key_press(egui::Key::Enter);
        h.run();
        let s = h.state();
        for e in [a, b] {
            assert_eq!(s.scene.world.get::<&Camera>(e).unwrap().depth, 5.0);
        }
    }

    fn audio_project(tag: &str) -> (EditorState, std::path::PathBuf) {
        let root =
            std::env::temp_dir().join(format!("misty_insp_audio_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Assets/Audio")).unwrap();
        let wav = misty_engine::audio::wav::sine_beep(440.0, 0.5, 22050);
        std::fs::write(root.join("Assets/Audio/Beep.wav"), wav).unwrap();
        (EditorState::new(ProjectBrowser::open(root.clone())), root)
    }

    #[test]
    fn audio_source_editor_picks_a_project_clip() {
        let (mut s, root) = audio_project("source");
        let e = s.scene.spawn("Speaker", None);
        s.scene.add(e, misty_engine::scene::AudioSource::default());
        s.selection.set(e);
        let mut h = inspector(s);
        h.get_by_label("3D Sound Settings");
        h.get_by_label("Spatial Blend");
        h.get_by_label("Spatialize");
        h.get_by_value("🔊 None (Audio Clip)").click();
        h.run();
        h.get_by_label("Beep").click();
        h.run();
        let clip = h
            .state()
            .scene
            .world
            .get::<&misty_engine::scene::AudioSource>(e)
            .unwrap()
            .clip
            .clone();
        assert_eq!(clip.as_deref(), Some("Assets/Audio/Beep.wav"));
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn custom_rolloff_keys_drag_in_the_graph() {
        use misty_engine::scene::{AudioRolloff, AudioSource};
        let (mut s, root) = audio_project("curve");
        let e = s.scene.spawn("Speaker", None);
        s.scene.add(
            e,
            AudioSource {
                rolloff: AudioRolloff::Custom,
                spatial_blend: 1.0,
                max_distance: 10.0,
                ..Default::default()
            },
        );
        s.selection.set(e);
        // Tall enough for the graph at the bottom of 3D Sound Settings.
        let mut h = Harness::builder()
            .with_size([400.0, 1400.0])
            .build_ui_state(|ui, s: &mut EditorState| show(ui, s), s);
        h.run();
        h.get_by_label("Drag keys · double-click adds · right-click deletes");
        let rect = h.get_by_label("Rolloff curve").rect();
        // The default curve's second key (20 % of Max Distance, volume 0.5).
        let (left, right) = (rect.left() + 24.0, rect.right() - 6.0);
        let (top, bottom) = (rect.top() + 6.0, rect.bottom() - 16.0);
        let key = egui::pos2(
            left + 0.2 / 1.1 * (right - left),
            bottom - 0.5 * (bottom - top),
        );
        let to = egui::pos2(key.x, bottom - 0.25 * (bottom - top));
        h.event(egui::Event::PointerMoved(key));
        h.step();
        h.event(egui::Event::PointerButton {
            pos: key,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        });
        h.step();
        for i in 1..=6 {
            h.event(egui::Event::PointerMoved(
                key + (to - key) * (i as f32 / 6.0),
            ));
            h.step();
        }
        h.event(egui::Event::PointerButton {
            pos: to,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        });
        h.run();
        let curve = h
            .state()
            .scene
            .world
            .get::<&AudioSource>(e)
            .unwrap()
            .custom_rolloff
            .clone();
        assert_eq!(curve.keys.len(), 4);
        assert!(
            (curve.keys[1][1] - 0.25).abs() < 0.03,
            "dragged down: {:?}",
            curve.keys
        );
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn audio_clip_asset_shows_info_and_preview_buttons() {
        let (mut s, root) = audio_project("clip");
        s.inspector_asset = Some("Assets/Audio/Beep.wav".into());
        let h = inspector(s);
        h.get_by_label("Beep (Audio Clip)");
        h.get_by_label("22050 Hz, Mono, 0.500 s");
        h.get_by_label("Format: WAV (PCM)");
        h.get_by_label("Load Type");
        h.get_by_label("Force To Mono");
        h.get_by_label("▶ Play");
        h.get_by_label("■ Stop");
        std::fs::remove_dir_all(root).ok();
    }

    /// Undo step names come from the field that changed.
    #[test]
    fn step_names_describe_the_edit() {
        let mut s = state();
        let cube = s.scene.spawn("Cube", None);
        let before = to_json(&s, cube, "Transform");
        let mut t = s.scene.transform(cube);
        t.position.x = 3.0;
        s.scene.set_transform(cube, t);
        let after = to_json(&s, cube, "Transform");
        let name = step_name(&s, &[cube], "Transform", before.as_ref(), after.as_ref());
        assert_eq!(name, "Move Cube");
        let mut t = s.scene.transform(cube);
        t.scale.y = 2.0;
        s.scene.set_transform(cube, t);
        let scaled = to_json(&s, cube, "Transform");
        let name = step_name(&s, &[cube], "Transform", after.as_ref(), scaled.as_ref());
        assert_eq!(name, "Scale Cube");
        let cam = s.scene.roots()[0];
        let b = to_json(&s, cam, "Camera");
        s.scene.world.get::<&mut Camera>(cam).unwrap().fov = 30.0;
        let a = to_json(&s, cam, "Camera");
        let name = step_name(&s, &[cam], "Camera", b.as_ref(), a.as_ref());
        assert!(name.starts_with("Change Camera "), "{name}");
    }

    /// Height of the open Add Archetype popup for the selection in a 400×1000 Inspector, and
    /// the button's top.
    fn add_popup_height(s: EditorState) -> (f32, f32) {
        let mut h = Harness::builder()
            .with_size([400.0, 1000.0])
            .build_ui_state(|ui, s: &mut EditorState| show(ui, s), s);
        h.run();
        let b = h.get_by_label("Add Archetype");
        let top = b.rect().top();
        b.click();
        h.run();
        assert!(h.state().inspector_add_open, "popup open (button at {top})");
        let height = h
            .ctx
            .memory(|m| m.area_rect(egui::Id::new("add_component_popup")))
            .expect("popup drawn")
            .height();
        (height, top)
    }

    /// A tester saw the Add Archetype list get smaller when many archetypes pushed the button
    /// down the Inspector: it is the same size either way (it opens upwards when needed).
    #[test]
    fn add_archetype_popup_keeps_its_size_with_many_archetypes() {
        let mut s = state();
        let e = s.scene.spawn("Lonely", None);
        s.selection.set(e);
        let (few, few_top) = add_popup_height(s);

        let mut s = state();
        let e = s.scene.spawn("Busy", None);
        for name in ["Box Collider", "Rigidbody"] {
            assert!(s.scene.add_by_name(e, name), "{name}");
        }
        s.selection.set(e);
        let (many, many_top) = add_popup_height(s);
        assert!(
            few_top < 300.0 && many_top > 600.0 && many_top < 980.0,
            "button at {few_top} / {many_top}"
        );
        assert!(
            (few - many).abs() < 1.0,
            "popup {few} tall with few archetypes, {many} with many"
        );
        assert!(few > crate::panels::inspector::editors::ADD_POPUP_LIST_H);
    }

    #[test]
    fn add_popup_opens_upwards_near_the_bottom() {
        use editors::{ADD_POPUP_LIST_H, add_popup_layout};
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 900.0));
        let at = |y: f32| egui::Rect::from_min_size(egui::pos2(10.0, y), egui::vec2(230.0, 24.0));
        assert_eq!(
            add_popup_layout(screen, at(100.0)),
            (ADD_POPUP_LIST_H, true)
        );
        assert_eq!(
            add_popup_layout(screen, at(800.0)),
            (ADD_POPUP_LIST_H, false)
        );
        // A short window: the roomier side, filled.
        let short = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0));
        let (h, below) = add_popup_layout(short, at(40.0));
        assert!(below && (80.0..ADD_POPUP_LIST_H).contains(&h));
    }

    /// The popup remembered its size from the last time it was open: after a search had
    /// filtered the list (while adding archetypes one by one) it reopened small and stayed
    /// small. It now always opens at full size.
    #[test]
    fn add_archetype_popup_reopens_full_size_after_a_search() {
        let mut s = state();
        let e = s.scene.spawn("Grower", None);
        s.selection.set(e);
        let mut h = Harness::builder()
            .with_size([400.0, 1000.0])
            .build_ui_state(|ui, s: &mut EditorState| show(ui, s), s);
        h.run();
        let popup = |h: &Harness<'_, EditorState>| {
            h.ctx
                .memory(|m| m.area_rect(egui::Id::new("add_component_popup")))
                .expect("popup drawn")
                .height()
        };
        h.get_by_label("Add Archetype").click();
        h.run();
        let first = popup(&h);
        for word in ["Rigidbody", "Box Collider"] {
            h.event(egui::Event::Text(word.into()));
            h.run();
            h.get_by_label(word).click();
            h.run();
            apply_actions(h.state_mut());
            h.run();
            assert!(!h.state().inspector_add_open);
            h.get_by_label("Add Archetype").click();
            h.run();
            assert!(h.state().inspector_add_open);
        }
        let later = popup(&h);
        assert!(
            (first - later).abs() < 1.0,
            "popup {first} tall at first, {later} after adding archetypes"
        );
    }
}
