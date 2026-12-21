//! Plant species: tree recipes modelled on real tropical and subtropical plants (canopy trees,
//! palms, tree and ground ferns, bananas and epiphytes), with the procedural textures they use
//! ([`super::plant_textures`]). The World Builder's tropical biomes scatter them; the tree
//! inspector offers them as starting points.
//!
//! Sizes and habits follow the living plants (heights are typical adults, not record ones); the
//! shapes are stylised to what the tree generator builds.

use std::path::Path;

use super::plant_textures;
use super::{CrownShape, TreeAsset, TreeForm, TreeWind};

/// Folder the species' `.tree` assets go to.
pub const FOLDER: &str = "Assets/WorldBuilder/Trees";

/// A plant species with a recipe.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Species {
    /// Ceiba pentandra: an emergent giant above the canopy, umbrella crown, buttresses.
    Kapok,
    /// Swietenia macrophylla: a canopy tree with a dense rounded crown.
    Mahogany,
    /// Ficus (strangler figs): a wide crown loaded with epiphytes.
    StranglerFig,
    /// Cocos nucifera: a leaning, curving stem and arching feather fronds.
    CoconutPalm,
    /// Euterpe oleracea: slim clustered stems, drooping leaflets.
    AcaiPalm,
    /// Cyathea arborea: a tree fern of cloud forests and gaps.
    TreeFern,
    /// Nephrolepis biserrata: a ground fern of the forest floor.
    SwordFern,
    /// Musa acuminata: a giant herb with huge, wind-torn leaves.
    Banana,
    /// Asplenium nidus: an epiphytic fern, a nest of bright strap fronds.
    BirdsNestFern,
    /// Guzmania lingulata: a rosette bromeliad with a scarlet bract.
    Bromeliad,
}

fn plant(stem: &str) -> String {
    plant_textures::path(stem)
}

/// A recipe with the given leaf atlas and bark (no roughness / occlusion / height maps).
fn textured(leaves: &str, bark: &str) -> TreeAsset {
    TreeAsset {
        bark_texture: plant(bark),
        bark_normal: plant(&format!("{bark}Normal")),
        leaf_texture: plant(leaves),
        leaf_normal: String::new(),
        bark_roughness: String::new(),
        bark_occlusion: String::new(),
        bark_height: String::new(),
        leaf_roughness: String::new(),
        leaf_translucency: String::new(),
        leaf_color: [1.0, 1.0, 1.0],
        bark_color: [1.0, 1.0, 1.0],
        ..TreeAsset::oak()
    }
}

/// A Fronds-form plant.
#[allow(clippy::too_many_arguments)]
fn fronds(
    leaves: &str,
    bark: &str,
    seed: u32,
    height: f32,
    crown_width: f32,
    stem: f32,
    trunk_radius: f32,
    lean: f32,
    count: u32,
    angle: f32,
    droop: f32,
    leaf_size: f32,
) -> TreeAsset {
    TreeAsset {
        form: TreeForm::Fronds,
        seed,
        height,
        crown_shape: CrownShape::Round,
        crown_width,
        crown_base: stem,
        trunk_radius,
        leader: 1.0,
        trunk_bend: lean,
        branches: count,
        branch_angle: angle,
        branch_curve: droop,
        twigs: 0,
        leaf_density: 1.0,
        leaf_size,
        leaf_variation: 0.35,
        translucency: 0.7,
        wind: TreeWind {
            trunk_bend: 0.6,
            branch_sway: 1.4,
            leaf_flutter: 1.3,
        },
        ..textured(leaves, bark)
    }
}

impl Species {
    pub const ALL: [Self; 10] = [
        Self::Kapok,
        Self::Mahogany,
        Self::StranglerFig,
        Self::CoconutPalm,
        Self::AcaiPalm,
        Self::TreeFern,
        Self::SwordFern,
        Self::Banana,
        Self::BirdsNestFern,
        Self::Bromeliad,
    ];

    /// Common name (also the asset's file name).
    pub fn name(self) -> &'static str {
        match self {
            Self::Kapok => "Kapok",
            Self::Mahogany => "Mahogany",
            Self::StranglerFig => "Strangler Fig",
            Self::CoconutPalm => "Coconut Palm",
            Self::AcaiPalm => "Acai Palm",
            Self::TreeFern => "Tree Fern",
            Self::SwordFern => "Sword Fern",
            Self::Banana => "Banana",
            Self::BirdsNestFern => "Birds Nest Fern",
            Self::Bromeliad => "Bromeliad",
        }
    }

    /// Scientific name of the species (or genus) the recipe follows.
    pub fn scientific(self) -> &'static str {
        match self {
            Self::Kapok => "Ceiba pentandra",
            Self::Mahogany => "Swietenia macrophylla",
            Self::StranglerFig => "Ficus spp.",
            Self::CoconutPalm => "Cocos nucifera",
            Self::AcaiPalm => "Euterpe oleracea",
            Self::TreeFern => "Cyathea arborea",
            Self::SwordFern => "Nephrolepis biserrata",
            Self::Banana => "Musa acuminata",
            Self::BirdsNestFern => "Asplenium nidus",
            Self::Bromeliad => "Guzmania lingulata",
        }
    }

    /// Project path of the species' `.tree` asset.
    pub fn path(self) -> String {
        format!("{FOLDER}/{}.{}", self.name(), super::EXTENSION)
    }

    /// The recipe.
    pub fn asset(self) -> TreeAsset {
        match self {
            // Emergent: a tall clean bole, an umbrella crown high up, big buttresses.
            Self::Kapok => TreeAsset {
                seed: 101,
                height: 42.0,
                crown_shape: CrownShape::Spreading,
                crown_width: 0.75,
                crown_base: 0.62,
                trunk_radius: 1.1,
                leader: 0.2,
                trunk_bend: 0.1,
                branches: 9,
                branch_angle: 75.0,
                branch_curve: 0.15,
                twigs: 12,
                leaf_density: 1.3,
                leaf_size: 2.2,
                leaf_variation: 0.4,
                translucency: 0.5,
                crown_shading: 0.5,
                clumping: 0.5,
                epiphytes: 0.35,
                ..textured("RainforestLeaves", "SmoothBark")
            },
            Self::Mahogany => TreeAsset {
                seed: 103,
                height: 30.0,
                crown_shape: CrownShape::Round,
                crown_width: 0.65,
                crown_base: 0.45,
                trunk_radius: 0.6,
                leader: 0.35,
                trunk_bend: 0.2,
                branches: 11,
                branch_angle: 58.0,
                branch_curve: 0.3,
                twigs: 12,
                leaf_density: 1.6,
                leaf_size: 1.8,
                leaf_variation: 0.35,
                translucency: 0.45,
                crown_shading: 0.6,
                clumping: 0.35,
                epiphytes: 0.2,
                bark_color: [0.75, 0.62, 0.52],
                ..textured("RainforestLeaves", "SmoothBark")
            },
            Self::StranglerFig => TreeAsset {
                seed: 107,
                height: 26.0,
                crown_shape: CrownShape::Spreading,
                crown_width: 1.05,
                crown_base: 0.3,
                trunk_radius: 0.9,
                leader: 0.1,
                trunk_bend: 0.45,
                branches: 10,
                branch_angle: 70.0,
                branch_curve: 0.1,
                twigs: 10,
                leaf_density: 1.3,
                leaf_size: 1.9,
                leaf_variation: 0.4,
                translucency: 0.45,
                crown_shading: 0.65,
                clumping: 0.6,
                epiphytes: 0.85,
                ..textured("RainforestLeaves", "SmoothBark")
            },
            Self::CoconutPalm => fronds(
                "PalmFrond",
                "PalmBark",
                111,
                18.0,
                0.6,
                0.86,
                0.17,
                0.7,
                24,
                75.0,
                -0.6,
                1.4,
            ),
            Self::AcaiPalm => fronds(
                "PalmFrond",
                "PalmBark",
                113,
                15.0,
                0.42,
                0.85,
                0.08,
                0.25,
                12,
                60.0,
                -0.75,
                1.1,
            ),
            Self::TreeFern => fronds(
                "FernFrond",
                "TreeFernTrunk",
                117,
                6.0,
                1.0,
                0.72,
                0.12,
                0.1,
                16,
                68.0,
                -0.5,
                0.7,
            ),
            Self::SwordFern => TreeAsset {
                translucency: 0.8,
                ..fronds(
                    "FernFrond",
                    "BananaStem",
                    119,
                    1.1,
                    1.6,
                    0.0,
                    0.02,
                    0.0,
                    22,
                    78.0,
                    -0.6,
                    0.24,
                )
            },
            Self::Banana => TreeAsset {
                wind: TreeWind {
                    trunk_bend: 0.5,
                    branch_sway: 1.6,
                    leaf_flutter: 1.8,
                },
                ..fronds(
                    "BroadLeaf",
                    "BananaStem",
                    121,
                    5.0,
                    0.95,
                    0.55,
                    0.14,
                    0.1,
                    9,
                    55.0,
                    -0.35,
                    0.75,
                )
            },
            Self::BirdsNestFern => fronds(
                "BroadLeaf",
                "BananaStem",
                123,
                0.9,
                1.5,
                0.0,
                0.02,
                0.0,
                16,
                45.0,
                -0.25,
                0.22,
            ),
            Self::Bromeliad => fronds(
                "Bromeliad",
                "BananaStem",
                127,
                0.55,
                1.4,
                0.0,
                0.02,
                0.0,
                14,
                50.0,
                -0.3,
                0.1,
            ),
        }
    }

    /// The generated textures the recipe uses (stems for [`plant_textures::generate`]).
    pub fn textures(self) -> Vec<String> {
        let a = self.asset();
        a.textures()
            .into_iter()
            .filter_map(|p| {
                p.strip_prefix(&format!("{}/", plant_textures::FOLDER))?
                    .strip_suffix(".png")
                    .map(str::to_owned)
            })
            .collect()
    }

    /// The species whose asset is at `path`, if any.
    pub fn from_path(path: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.path() == path)
    }

    /// Write the species' textures and `.tree` asset where the project lacks them
    /// (`root` = project folder). Returns how many files were written.
    pub fn ensure(self, root: &Path) -> Result<usize, String> {
        let stems = self.textures();
        let mut written = plant_textures::write_missing(root, stems.iter().map(String::as_str))?;
        let file = root.join(self.path());
        if !file.exists() {
            self.asset().save(&file)?;
            written += 1;
        }
        Ok(written)
    }
}
