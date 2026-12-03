//! Shared body for asset dropdowns in the Inspector (clip, controller, texture... pickers).
//!
//! Long lists get a search box at the top, so picking one clip out of hundreds is quick.
//! Use it like this:
//!
//! ```ignore
//! asset_list::combo("my_slot")
//!     .selected_text(current)
//!     .show_ui(ui, |ui| ch |= asset_list::show(ui, value, "None (Clip)", &items, clip_name));
//! ```

use egui::{ComboBox, PopupCloseBehavior, TextEdit, Ui};

use crate::i18n::tr;

/// Lists with fewer items than this show no search box (it would only take space).
pub const SEARCH_MIN_ITEMS: usize = 8;

/// A dropdown that stays open while you click in its search box. A click outside, Escape or a
/// picked item closes it.
pub fn combo(id_salt: impl egui::AsIdSalt) -> ComboBox {
    ComboBox::from_id_salt(id_salt).close_behavior(PopupCloseBehavior::CloseOnClickOutside)
}

/// The dropdown's body: "None", a search box (long lists only), then every item whose name
/// matches. Hovering an item shows its full path. Returns true when the value changed; a click
/// on any item also closes the dropdown.
pub fn show<T: Clone + PartialEq + AsRef<str>>(
    ui: &mut Ui,
    value: &mut Option<T>,
    none: &str,
    items: &[T],
    name: impl Fn(&str) -> String,
) -> bool {
    let needle = search_box(ui, items.len());
    let mut changed = false;
    let mut picked = false;
    if needle.is_empty() {
        let r = ui.selectable_value(value, None, none);
        changed |= r.changed();
        picked |= r.clicked();
    }
    let mut shown = 0;
    for item in items {
        let label = name(item.as_ref());
        if !matches(&needle, &label, item.as_ref()) {
            continue;
        }
        shown += 1;
        let r = ui
            .selectable_value(value, Some(item.clone()), label)
            .on_hover_text(item.as_ref());
        changed |= r.changed();
        picked |= r.clicked();
    }
    if shown == 0 && !needle.is_empty() {
        ui.weak(tr!("No matches"));
    }
    if picked {
        ui.close();
    }
    changed
}

/// The search box at the top of an open dropdown with `count` items. Returns the trimmed,
/// lowercase filter ("" shows everything). The text starts empty and focused each time the
/// dropdown opens, so you can type right away.
pub fn search_box(ui: &mut Ui, count: usize) -> String {
    if count < SEARCH_MIN_ITEMS {
        return String::new();
    }
    let id = ui.id().with("asset_list_search");
    let pass = ui.ctx().cumulative_pass_nr();
    let (mut text, last_pass): (String, u64) = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    // Not drawn on the previous pass: the dropdown was closed, so this is a fresh open.
    let just_opened = last_pass + 1 < pass || last_pass == 0;
    if just_opened {
        text.clear();
    }
    let r = ui.add(
        TextEdit::singleline(&mut text)
            .hint_text(tr!("🔍 Search"))
            .desired_width(f32::INFINITY),
    );
    if just_opened {
        r.request_focus();
    }
    ui.separator();
    let needle = text.trim().to_lowercase();
    ui.data_mut(|d| d.insert_temp(id, (text, pass.max(1))));
    needle
}

/// True when `needle` ("" or lowercase) is in the shown name or the asset path.
pub fn matches(needle: &str, name: &str, path: &str) -> bool {
    needle.is_empty()
        || name.to_lowercase().contains(needle)
        || path.to_lowercase().contains(needle)
}

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    use super::*;

    #[derive(Default)]
    struct Pick {
        value: Option<String>,
        items: Vec<String>,
        changed: bool,
    }

    fn many(n: usize) -> Vec<String> {
        (0..n)
            .map(|i| format!("Assets/Anim/Clip{i:02}.anim"))
            .collect()
    }

    fn name(p: &str) -> String {
        p.rsplit('/')
            .next()
            .unwrap_or(p)
            .trim_end_matches(".anim")
            .to_owned()
    }

    fn harness(items: Vec<String>) -> Harness<'static, Pick> {
        let mut h = Harness::builder().with_size([300.0, 600.0]).build_ui_state(
            |ui, p: &mut Pick| {
                combo("pick").selected_text("Slot").show_ui(ui, |ui| {
                    p.changed |= show(ui, &mut p.value, "None", &p.items, name);
                });
            },
            Pick {
                items,
                ..Default::default()
            },
        );
        h.run();
        h
    }

    #[test]
    fn matches_name_or_path_ignoring_case() {
        assert!(matches("", "Walk", "a/Walk.anim"));
        assert!(matches("wal", "Walk", "a/Walk.anim"));
        assert!(matches("anim/", "Walk", "Anim/Walk.anim"));
        assert!(!matches("run", "Walk", "a/Walk.anim"));
    }

    #[test]
    fn long_list_filters_by_typed_text_and_picks() {
        let mut h = harness(many(20));
        h.get_by_value("Slot").click();
        h.run();
        assert!(h.query_by_label("Clip07").is_some());
        // Clicking the search box keeps the dropdown open.
        h.get_by_role(egui::accesskit::Role::TextInput).click();
        h.run();
        assert!(
            h.query_by_label("Clip07").is_some(),
            "still open after clicking search"
        );
        h.event(egui::Event::Text("clip1".into()));
        h.run();
        assert!(h.query_by_label("Clip07").is_none(), "filtered out");
        assert!(h.query_by_label("Clip15").is_some());
        h.get_by_label("Clip15").click();
        h.run();
        assert!(h.state().changed);
        assert_eq!(h.state().value.as_deref(), Some("Assets/Anim/Clip15.anim"));
        assert!(h.query_by_label("Clip16").is_none(), "closes after picking");
    }

    #[test]
    fn search_text_is_cleared_when_reopened() {
        let mut h = harness(many(20));
        h.get_by_value("Slot").click();
        h.run();
        h.event(egui::Event::Text("clip1".into()));
        h.run();
        assert!(h.query_by_label("Clip07").is_none());
        h.key_press(egui::Key::Escape);
        h.run();
        h.get_by_value("Slot").click();
        h.run();
        assert!(
            h.query_by_label("Clip07").is_some(),
            "fresh search on reopen"
        );
    }

    #[test]
    fn short_list_has_no_search_box() {
        let mut h = harness(many(3));
        h.get_by_value("Slot").click();
        h.run();
        assert!(h.query_by_role(egui::accesskit::Role::TextInput).is_none());
        h.get_by_label("None").click();
        h.run();
        assert_eq!(h.state().value, None);
        assert!(
            h.query_by_label("Clip01").is_none(),
            "closes after picking None"
        );
    }
}
