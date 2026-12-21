//! Inspector of a `.tree` asset (a procedural tree recipe): a species preset to start from,
//! then the shape, branches, leaves, bark, textures and wind, with the built tree's triangle
//! counts. Edits save when the mouse is released, and every terrain using the tree rebuilds it
//! (the renderer keeps drawing the old one meanwhile).

use egui::{RichText, Ui};
use misty_engine::trees::species::Species;
use misty_engine::trees::{CrownShape, TreeAsset, TreeForm, store};

use super::card::grid;
use super::slots::texture_slot;
use crate::state::EditorState;
use crate::theme;

use crate::terrain_trees_ui::TREE_ICON;

fn draft_id(rel: &str) -> egui::Id {
    egui::Id::new(("tree_draft", rel.to_owned()))
}

fn name(rel: &str) -> String {
    std::path::Path::new(rel)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn srgb(ui: &mut Ui, c: &mut [f32; 3]) -> bool {
    let mut v = c.map(|x| (x.clamp(0.0, 1.0) * 255.0).round() as u8);
    let ch = ui.color_edit_button_srgb(&mut v).changed();
    if ch {
        *c = v.map(|x| x as f32 / 255.0);
    }
    ch
}

fn slider(
    ui: &mut Ui,
    label: &str,
    tip: &str,
    v: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    suffix: &str,
) {
    ui.label(label).on_hover_text(tip);
    ui.add(egui::Slider::new(v, range).suffix(suffix))
        .on_hover_text(tip);
    ui.end_row();
}

fn count(ui: &mut Ui, label: &str, tip: &str, v: &mut u32, range: std::ops::RangeInclusive<u32>) {
    ui.label(label).on_hover_text(tip);
    ui.add(egui::Slider::new(v, range)).on_hover_text(tip);
    ui.end_row();
}

/// Model file picker: the project's models, or one dragged from the Asset Files window
/// (empty = the generated tree).
fn model_slot(ui: &mut Ui, models: &[String], value: &mut String) -> egui::Response {
    let none = "None (generated)";
    let slot = egui::ComboBox::from_id_salt("tree_model_file")
        .selected_text(if value.is_empty() {
            none.to_owned()
        } else {
            name(value)
        })
        .show_ui(ui, |ui| {
            ui.selectable_value(value, String::new(), none);
            for m in models {
                ui.selectable_value(value, m.clone(), name(m));
            }
        })
        .response;
    if let Some(p) = slot.dnd_release_payload::<crate::panels::AssetPayload>()
        && misty_engine::models::is_model(&p.0)
    {
        *value = p.0.clone();
    }
    slot
}

fn section(ui: &mut Ui, title: &str, open: bool, body: impl FnOnce(&mut Ui)) {
    egui::CollapsingHeader::new(RichText::new(title).strong())
        .id_salt(("tree_section", title))
        .default_open(open)
        .show(ui, body);
}

pub fn tree_asset(ui: &mut Ui, state: &mut EditorState, rel: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(TREE_ICON).size(22.0));
        ui.label(theme::bold(ui.ctx(), format!("{} (Tree)", name(rel))));
    });
    crate::asset_guids::path_label(ui, rel);
    ui.separator();
    let abs = state.assets.absolute(rel);
    let saved = match TreeAsset::load(&abs) {
        Ok(t) => t,
        Err(e) => {
            ui.colored_label(
                crate::theme::shade(theme::AXIS_X),
                format!("Could not read the tree: {e}"),
            );
            return;
        }
    };
    let id = draft_id(rel);
    let mut t = ui
        .ctx()
        .data(|d| d.get_temp::<TreeAsset>(id))
        .unwrap_or_else(|| saved.clone());
    let textures = state.assets.textures.clone();

    ui.horizontal(|ui| {
        ui.label("Start from");
        for (label, preset) in [("Oak", TreeAsset::oak()), ("Linden", TreeAsset::linden()), ("Birch", TreeAsset::birch())] {
            if ui
                .button(label)
                .on_hover_text(format!("Replace every setting with the {label} preset (undo with Ctrl+Z in the file's history is not kept: copy the asset first to keep it)"))
                .clicked()
            {
                t = preset;
            }
        }
        // Real plant species (tropical biomes): their generated textures are written into the
        // project when picked.
        let mut picked = None;
        egui::ComboBox::from_id_salt("tree_species")
            .selected_text("Species ⏷")
            .show_ui(ui, |ui| {
                for sp in Species::ALL {
                    if ui
                        .selectable_label(false, format!("{} ({})", sp.name(), sp.scientific()))
                        .clicked()
                    {
                        picked = Some(sp);
                    }
                }
            })
            .response
            .on_hover_text("Start from a real plant species (palms, ferns, rainforest trees, epiphytes)");
        if let Some(sp) = picked {
            let root = state.project.root.clone();
            if let Err(e) = misty_engine::trees::plant_textures::write_missing(
                &root,
                sp.textures().iter().map(String::as_str),
            ) {
                state
                    .console
                    .log(crate::console::LogLevel::Error, format!("Plant textures: {e}"));
            }
            t = sp.asset();
        }
    });
    ui.add_space(4.0);

    let models: Vec<String> = state.assets.models.keys().cloned().collect();
    section(ui, "Model", !t.model.is_empty(), |ui| {
        grid(ui, "tree_model", |ui| {
            let tip = "A model file (FBX, glTF, OBJ) drawn instead of the generated tree";
            ui.label("Model").on_hover_text(tip);
            model_slot(ui, &models, &mut t.model).on_hover_text(tip);
            ui.end_row();
            let tip = "The roughness maps hold gloss (white = shiny), as in many asset packs";
            ui.label("Gloss Maps").on_hover_text(tip);
            ui.checkbox(&mut t.gloss_maps, "").on_hover_text(tip);
            ui.end_row();
        });
        ui.weak("With a model, the Shape, Branches and Leaves settings are unused (tints, variation, translucency, textures and wind still apply; Height, Trunk Radius and Crown Base size the trunk collider). Parts whose material or name holds \"leaf\", \"leave\" or \"foliage\" are leaves; LOD0, LOD1 in the names pick the two mesh levels; a part named \"billboard\" is left out (the far billboard is baked from the mesh).");
    });

    section(ui, "Shape", true, |ui| {
        grid(ui, "tree_shape", |ui| {
            ui.label("Seed")
                .on_hover_text("Another branching and leaf layout of the same kind of tree");
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut t.seed).range(0..=999_999));
                if ui.button("🎲").on_hover_text("New random seed").clicked() {
                    t.seed = (t.seed.wrapping_mul(1_103_515_245).wrapping_add(12_345)) % 1_000_000;
                }
            });
            ui.end_row();
            ui.label("Form").on_hover_text(
                "Broadleaf: limbs and twigs with leaf clusters. Fronds: a plain stem topped by long arching leaves (palms, tree ferns, bananas; Crown Base 0 = a ground rosette)",
            );
            egui::ComboBox::from_id_salt("tree_form")
                .selected_text(t.form.label())
                .show_ui(ui, |ui| {
                    for f in TreeForm::ALL {
                        ui.selectable_value(&mut t.form, f, f.label());
                    }
                });
            ui.end_row();
            slider(
                ui,
                "Height",
                "From the foot to the top of the crown",
                &mut t.height,
                0.2..=60.0,
                " m",
            );
            ui.label("Crown Shape");
            egui::ComboBox::from_id_salt("tree_crown_shape")
                .selected_text(t.crown_shape.label())
                .show_ui(ui, |ui| {
                    for s in CrownShape::ALL {
                        ui.selectable_value(&mut t.crown_shape, s, s.label());
                    }
                });
            ui.end_row();
            slider(
                ui,
                "Crown Width",
                "Crown diameter as a share of the height",
                &mut t.crown_width,
                0.2..=1.6,
                "",
            );
            slider(
                ui,
                "Crown Base",
                "Where the crown starts (the bare trunk below)",
                &mut t.crown_base,
                0.05..=0.8,
                "",
            );
            slider(
                ui,
                "Trunk Radius",
                "Trunk radius at the foot",
                &mut t.trunk_radius,
                0.05..=1.2,
                " m",
            );
            slider(
                ui,
                "Leader",
                "0 = the trunk divides into limbs inside the crown (oak), 1 = it runs to the top (birch)",
                &mut t.leader,
                0.0..=1.0,
                "",
            );
            slider(
                ui,
                "Trunk Bend",
                "Lean and wobble of the trunk",
                &mut t.trunk_bend,
                0.0..=1.0,
                "",
            );
        });
    });
    section(ui, "Branches", true, |ui| {
        grid(ui, "tree_branches", |ui| {
            count(ui, "Limbs", "Main limbs", &mut t.branches, 1..=30);
            slider(
                ui,
                "Angle",
                "Angle between the limbs and the trunk",
                &mut t.branch_angle,
                10.0..=100.0,
                "°",
            );
            slider(
                ui,
                "Curve",
                "Limbs curve up towards the light (+) or droop (−)",
                &mut t.branch_curve,
                -1.0..=1.0,
                "",
            );
            count(
                ui,
                "Side Branches",
                "Side branches on the longest limb",
                &mut t.twigs,
                0..=24,
            );
        });
    });
    section(ui, "Leaves", true, |ui| {
        grid(ui, "tree_leaves", |ui| {
            slider(
                ui,
                "Density",
                "How thickly the leaf clusters cover the crown",
                &mut t.leaf_density,
                0.1..=2.5,
                "",
            );
            slider(
                ui,
                "Cluster Size",
                "Side of one leaf cluster card",
                &mut t.leaf_size,
                0.2..=3.0,
                " m",
            );
            ui.label("Tint");
            srgb(ui, &mut t.leaf_color);
            ui.end_row();
            slider(
                ui,
                "Variation",
                "Colour differences between clusters and trees",
                &mut t.leaf_variation,
                0.0..=1.0,
                "",
            );
            slider(
                ui,
                "Translucency",
                "Sunlight shining through the leaves",
                &mut t.translucency,
                0.0..=2.0,
                "",
            );
            slider(
                ui,
                "Crown Shading",
                "Deep shade inside and under the crown (a high sun)",
                &mut t.crown_shading,
                0.0..=1.0,
                "",
            );
            slider(
                ui,
                "Clumping",
                "Leaves gather into rounded lumps with gaps between (cauliflower crowns)",
                &mut t.clumping,
                0.0..=1.0,
                "",
            );
            slider(
                ui,
                "Epiphytes",
                "Bromeliads and nest ferns perched on the trunk and limbs, from the leaf atlas's last cell",
                &mut t.epiphytes,
                0.0..=1.0,
                "",
            );
        });
    });
    section(ui, "Bark & Textures", false, |ui| {
        grid(ui, "tree_textures", |ui| {
            ui.label("Bark Tint");
            srgb(ui, &mut t.bark_color);
            ui.end_row();
            let slot = |ui: &mut Ui, label: &str, id: &str, v: &mut String| {
                ui.label(label);
                let mut o = (!v.is_empty()).then(|| v.clone());
                if texture_slot(ui, id, &mut o, &textures) {
                    *v = o.unwrap_or_default();
                }
                ui.end_row();
            };
            slot(ui, "Bark", "tree_bark", &mut t.bark_texture);
            slot(ui, "Bark Normal", "tree_bark_n", &mut t.bark_normal);
            slot(ui, "Bark Roughness", "tree_bark_r", &mut t.bark_roughness);
            slot(ui, "Bark Occlusion", "tree_bark_ao", &mut t.bark_occlusion);
            slot(ui, "Bark Height", "tree_bark_h", &mut t.bark_height);
            slot(ui, "Leaves", "tree_leaf", &mut t.leaf_texture);
            slot(ui, "Leaf Normal", "tree_leaf_n", &mut t.leaf_normal);
            slot(ui, "Leaf Roughness", "tree_leaf_r", &mut t.leaf_roughness);
            slot(
                ui,
                "Leaf Translucency",
                "tree_leaf_t",
                &mut t.leaf_translucency,
            );
        });
        ui.weak("Bark: square, tileable maps (u around the trunk). Leaves: a 2 × 2 atlas of leafy twigs, the twig entering at the bottom centre of each cell, alpha = cut-out. Roughness, occlusion, height and translucency are grayscale; empty slots use plain values.");
    });
    section(ui, "Wind", false, |ui| {
        grid(ui, "tree_wind", |ui| {
            slider(
                ui,
                "Trunk Bend",
                "The whole tree bending from its foot",
                &mut t.wind.trunk_bend,
                0.0..=3.0,
                "",
            );
            slider(
                ui,
                "Branch Sway",
                "Limbs and their twigs swaying",
                &mut t.wind.branch_sway,
                0.0..=3.0,
                "",
            );
            slider(
                ui,
                "Leaf Flutter",
                "Leaf clusters fluttering",
                &mut t.wind.leaf_flutter,
                0.0..=3.0,
                "",
            );
        });
        ui.weak("Multiplies the terrain's wind (Grass & Details) and the scene's Wind Zone.");
    });

    // The built tree.
    ui.add_space(4.0);
    match store::get(rel) {
        Some(b) => {
            let m = &b.model;
            ui.label(
                RichText::new(format!(
                    "{} × {:.1} m · LOD 0 {} triangles · LOD 1 {} · far: billboard",
                    TREE_ICON,
                    m.max.y,
                    m.lods[0].triangles(),
                    m.lods[1].triangles()
                ))
                .color(theme::text_dim()),
            );
        }
        None => match store::error(rel) {
            Some(e) => {
                ui.colored_label(crate::theme::shade(theme::AXIS_X), e);
            }
            None => {
                ui.weak("Building…");
                ui.ctx().request_repaint();
            }
        },
    }
    ui.weak("Place trees with a Terrain's Paint Trees tab.");

    t.sanitize();
    if t == saved {
        ui.ctx().data_mut(|d| d.remove::<TreeAsset>(id));
        return;
    }
    // Save once the mouse is released (no rebuild per slider step).
    if ui.input(|i| i.pointer.any_down()) {
        ui.ctx().data_mut(|d| d.insert_temp(id, t));
        return;
    }
    match t.save(&abs) {
        Ok(()) => store::invalidate(rel),
        Err(e) => state.console.warn(format!("Could not save {rel}: {e}")),
    }
    ui.ctx().data_mut(|d| d.remove::<TreeAsset>(id));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_come_from_the_file() {
        assert_eq!(name("Assets/Trees/Young Oak.tree"), "Young Oak");
    }
}
