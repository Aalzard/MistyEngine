//! Misty Engine runtime library.
//!
//! Coordinate system matches the editor conventions users expect: left-handed, +Y up, +Z forward,
//! +X right. Euler angles are degrees applied in Z, X, Y order.
// Tests use the editor's and player's allocator, so timings match theirs.
#[cfg(test)]
#[global_allocator]
static TEST_ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;

pub mod accessibility;
pub mod achievements;
pub mod animation;
pub mod asset_db;
pub mod asset_deps;
pub mod asset_groups;
pub mod assets;
pub mod audio;
pub mod background;
pub mod behaviour_tree;
#[cfg(test)]
mod bug_finder;
pub mod build;
pub mod build_profile;
pub mod build_report;
pub mod camera;
pub mod clock;
pub mod draw_cache;
pub mod file_watch;
pub mod hdri;
pub mod input;
pub mod light2d;
pub mod light_probes;
pub mod lightmap;
pub mod load_queue;
pub mod localization;
pub mod material_features;
pub mod memory_snapshot;
pub mod mesh_builder;
pub mod models;
pub mod moon;
pub mod navigation;
pub mod network;
pub mod occlusion;
pub mod pak;
pub mod particles;
pub mod physics;
pub mod physics2d;
pub mod player_settings;
pub mod prefs;
pub mod preset;
pub mod profiler;
pub mod quality;
pub mod recorder;
pub mod render;
pub mod render_scene;
pub mod rigging;
pub mod runtime;
pub mod save;
pub mod scene;
pub mod screen;
pub mod screen_capture;
pub mod scripting;
pub mod settings;
pub mod shader_asset;
pub mod shader_graph;
pub mod skinning;
pub mod splines;
pub mod split_screen;
pub mod sprites;
pub mod tags_layers;
pub mod terrain;
#[cfg(test)]
pub(crate) mod test_cpu;
pub mod testing;
pub mod tilemap;
pub mod timeline;
pub mod trees;
pub mod ui;
pub mod vcam;
pub mod vfs;
pub mod vfx;
pub mod vgeo;
pub mod video;
pub mod visual_script;
pub mod water;
pub mod weather;
pub mod world_gen;
pub mod world_partition;

pub use hecs;

pub use glam;
pub use image;
pub use wgpu;
