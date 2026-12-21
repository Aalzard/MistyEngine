//! Character Controller tests: grounding, walls, steps and slopes.

use super::*;
use crate::scene::{BoxCollider, CharacterController, Transform};

const DT: f32 = 1.0 / 60.0;

fn solid(scene: &mut Scene, name: &str, pos: Vec3, size: Vec3, roll: f32) -> Entity {
    let e = scene.spawn(name, None);
    let mut t = Transform::from_position(pos).with_euler(Vec3::new(0.0, 0.0, roll));
    t.scale = size;
    scene.set_transform(e, t);
    scene.add(e, BoxCollider::default());
    e
}

/// Ground slab with its top at y = 0 and a 2 m tall controller standing on it at `x`.
fn world(x: f32) -> (Scene, Entity) {
    let mut scene = Scene::new("t");
    solid(
        &mut scene,
        "Ground",
        Vec3::new(0.0, -0.5, 0.0),
        Vec3::new(40.0, 1.0, 10.0),
        0.0,
    );
    let e = scene.spawn("Player", None);
    scene.set_transform(e, Transform::from_position(Vec3::new(x, 1.3, 0.0)));
    // Slope Speed off: these tests measure collisions, steps and the slope limit at a constant
    // walking speed (Slope Speed has its own tests below).
    scene.add(
        e,
        CharacterController {
            slope_speed: 0.0,
            ..Default::default()
        },
    );
    (scene, e)
}

fn walk(physics: &mut Physics, scene: &mut Scene, e: Entity, speed: Vec3, seconds: f32) -> bool {
    let mut grounded = false;
    for _ in 0..(seconds / DT) as usize {
        grounded = physics.simple_move(scene, e, speed, DT);
        physics.step(scene);
    }
    grounded
}

#[test]
fn simple_move_falls_onto_the_ground_and_reports_grounded() {
    let (mut scene, e) = world(0.0);
    let mut physics = Physics::build(&scene, Vec3::new(0.0, -9.81, 0.0));
    assert!(physics.is_character(e));
    assert!(!physics.character_grounded(e));
    assert!(walk(&mut physics, &mut scene, e, Vec3::ZERO, 1.0));
    assert!(physics.character_grounded(e));
    let y = scene.world_position(e).y;
    assert!(
        (y - 1.0).abs() < 0.12,
        "feet on the ground (skin width gap): {y}"
    );
    // Walking moves it at the requested speed.
    let x0 = scene.world_position(e).x;
    walk(&mut physics, &mut scene, e, Vec3::new(2.0, 5.0, 0.0), 1.0);
    let x1 = scene.world_position(e).x;
    assert!((x1 - x0 - 2.0).abs() < 0.1, "{x0} → {x1}");
    let v = physics.character_velocity(e);
    assert!((v.x - 2.0).abs() < 0.1 && v.y.abs() < 0.5, "{v}");
}

#[test]
fn move_stops_at_walls_and_reports_the_hit() {
    let (mut scene, e) = world(0.0);
    let wall = solid(
        &mut scene,
        "Wall",
        Vec3::new(3.0, 1.5, 0.0),
        Vec3::new(1.0, 3.0, 4.0),
        0.0,
    );
    let mut physics = Physics::build(&scene, Vec3::new(0.0, -9.81, 0.0));
    walk(&mut physics, &mut scene, e, Vec3::ZERO, 0.5);
    physics.take_controller_hits();
    for _ in 0..60 {
        physics.move_character(&mut scene, e, Vec3::new(0.1, 0.0, 0.0), DT);
        physics.step(&scene);
    }
    let x = scene.world_position(e).x;
    assert!(
        x < 2.0 && x > 1.8,
        "stops at the wall face (2.5 − radius): {x}"
    );
    let hits = physics.take_controller_hits();
    let hit = hits.iter().find(|h| h.other == wall).expect("hit the wall");
    assert_eq!(hit.controller, e);
    assert!(hit.normal.x < -0.9, "{:?}", hit.normal);
    assert!((hit.point.x - 2.5).abs() < 0.1, "{:?}", hit.point);
}

#[test]
fn steps_lower_than_the_step_offset_are_climbed() {
    let climb = |height: f32| {
        let (mut scene, e) = world(0.0);
        solid(
            &mut scene,
            "Step",
            Vec3::new(3.0, height / 2.0, 0.0),
            Vec3::new(2.0, height, 4.0),
            0.0,
        );
        let mut physics = Physics::build(&scene, Vec3::new(0.0, -9.81, 0.0));
        walk(&mut physics, &mut scene, e, Vec3::ZERO, 0.5);
        walk(&mut physics, &mut scene, e, Vec3::new(2.0, 0.0, 0.0), 2.0);
        scene.world_position(e)
    };
    let low = climb(0.2);
    assert!(
        low.x > 2.5 && (low.y - 1.2).abs() < 0.12,
        "on top of the step: {low}"
    );
    let high = climb(0.6);
    assert!(
        high.x < 2.0 && high.y < 1.15,
        "blocked by a step above 0.3: {high}"
    );
}

#[test]
fn slopes_steeper_than_the_slope_limit_are_not_climbed() {
    let climb = |degrees: f32| {
        let (mut scene, e) = world(-2.0);
        // A long ramp rising towards +X, starting near x = 0.
        let len = 12.0;
        let a = degrees.to_radians();
        let centre = Vec3::new(a.cos() * len / 2.0, a.sin() * len / 2.0 - 0.25, 0.0);
        solid(
            &mut scene,
            "Ramp",
            centre,
            Vec3::new(len, 0.5, 4.0),
            degrees,
        );
        let mut physics = Physics::build(&scene, Vec3::new(0.0, -9.81, 0.0));
        walk(&mut physics, &mut scene, e, Vec3::ZERO, 0.5);
        walk(&mut physics, &mut scene, e, Vec3::new(2.0, 0.0, 0.0), 3.0);
        scene.world_position(e).y
    };
    let gentle = climb(25.0);
    assert!(gentle > 2.3, "walks up a 25° ramp: {gentle}");
    let steep = climb(60.0);
    assert!(steep < 1.8, "can't walk up a 60° ramp: {steep}");
}

#[test]
fn tobler_factor_peaks_on_gentle_descents() {
    assert!((tobler_factor(0.0) - 1.0).abs() < 1e-5);
    let best = tobler_factor(-0.05);
    assert!(best > 1.18 && best < 1.20, "gentle descent boost: {best}");
    assert!(tobler_factor(0.1) < 0.75, "10% uphill slows down");
    assert!(
        tobler_factor(0.3) < tobler_factor(0.1),
        "steeper uphill is slower"
    );
    assert!(
        tobler_factor(-0.4) < tobler_factor(-0.2),
        "steep descents are careful"
    );
    assert!(
        tobler_factor(-0.4) < 0.5,
        "steep descent: {}",
        tobler_factor(-0.4)
    );
    assert!(tobler_factor(10.0) >= 0.05, "never stops completely");
}

#[test]
fn slope_scaling_follows_the_walking_direction() {
    // Ground rising towards +X at 20°.
    let a = 20f32.to_radians();
    let n = Vec3::new(-a.sin(), a.cos(), 0.0);
    let up = slope_scaled(Vec3::new(1.0, -0.2, 0.0), n, 1.0);
    let down = slope_scaled(Vec3::new(-1.0, -0.2, 0.0), n, 1.0);
    let across = slope_scaled(Vec3::new(0.0, -0.2, 1.0), n, 1.0);
    assert!(up.x < 0.5, "uphill is slower: {up}");
    assert!(
        -down.x > up.x && -down.x < 1.0,
        "a 36% descent is faster than the climb: {down}"
    );
    assert!(
        (across.z - tobler_factor(0.0)).abs() < 1e-4,
        "walking across the slope: {across}"
    );
    assert_eq!(up.y, -0.2, "vertical motion (gravity) is untouched");
    assert_eq!(slope_scaled(Vec3::X, n, 0.0), Vec3::X, "off by default");
    let half = slope_scaled(Vec3::X, n, 0.5).x;
    assert!(
        (half - (1.0 + up.x) / 2.0).abs() < 1e-4,
        "strength blends: {half}"
    );
}

/// Walking up and down a real ramp: the controller's speed follows the incline only with
/// Slope Speed on, and it reports the ramp's normal while standing on it.
#[test]
fn slope_speed_slows_controllers_on_ramps() {
    let run = |slope_speed: f32, dir: f32| ramp_walk(slope_speed, dir, false);
    let (flat_up, ..) = run(0.0, 1.0);
    let (slow_up, normal, a) = run(1.0, 1.0);
    let (slow_down, ..) = run(1.0, -1.0);
    assert!(
        (normal.y - a.cos()).abs() < 0.02 && normal.x < -0.2,
        "ramp normal: {normal}"
    );
    assert!(
        slow_up < flat_up * 0.6,
        "uphill {slow_up} vs ignoring the slope {flat_up}"
    );
    assert!(
        slow_down > slow_up * 1.3,
        "a 27% descent beats the climb: {slow_down} vs {slow_up}"
    );
}

/// New controllers have Slope Speed on; old files without it load with it off; Real-World Scale
/// makes any Slope Speed above 0 follow the incline fully (and leaves 0 alone).
#[test]
fn slope_speed_defaults_and_real_world_scale() {
    assert_eq!(CharacterController::default().slope_speed, 0.5);
    let old: CharacterController = serde_json::from_str(r#"{ "slope_limit": 45.0 }"#).unwrap();
    assert_eq!(
        old.slope_speed, 0.0,
        "files saved before Slope Speed keep walking as they did"
    );
    let saved = serde_json::to_string(&CharacterController::default()).unwrap();
    let back: CharacterController = serde_json::from_str(&saved).unwrap();
    assert_eq!(back.slope_speed, 0.5, "{saved}");
    assert_eq!(super::character::slope_strength(0.5, true), 1.0);
    assert_eq!(super::character::slope_strength(0.0, true), 0.0);
    assert_eq!(super::character::slope_strength(0.5, false), 0.5);

    let (half, ..) = ramp_walk(0.5, 1.0, false);
    let (full, ..) = ramp_walk(1.0, 1.0, false);
    let (real, ..) = ramp_walk(0.5, 1.0, true);
    let (off_real, ..) = ramp_walk(0.0, 1.0, true);
    assert!(full < half * 0.9, "full {full} vs half {half}");
    assert!(
        (real - full).abs() < 0.05,
        "real-world {real} = full {full}"
    );
    assert!(off_real > half, "Slope Speed 0 stays off: {off_real}");
}

/// Walk 2 s at 1.4 m/s up (`dir` 1) or down (-1) a 15° ramp: distance along X, the ground
/// normal and the ramp angle.
fn ramp_walk(slope_speed: f32, dir: f32, real_world: bool) -> (f32, Vec3, f32) {
    {
        let mut scene = Scene::new("t");
        // A 15° ramp rising towards +X, wide and long, centred on the origin.
        let a = 15f32.to_radians();
        solid(
            &mut scene,
            "Ramp",
            Vec3::ZERO,
            Vec3::new(40.0, 0.5, 10.0),
            15.0,
        );
        let e = scene.spawn("Player", None);
        let surface = 0.25 / a.cos();
        scene.set_transform(
            e,
            Transform::from_position(Vec3::new(0.0, surface + 1.1, 0.0)),
        );
        scene.add(
            e,
            CharacterController {
                slope_speed,
                ..Default::default()
            },
        );
        let mut physics = Physics::build(&scene, Vec3::new(0.0, -9.81, 0.0));
        physics.set_real_world_scale(real_world);
        walk(&mut physics, &mut scene, e, Vec3::ZERO, 0.5);
        let start = scene.world_position(e).x;
        walk(
            &mut physics,
            &mut scene,
            e,
            Vec3::new(1.4 * dir, 0.0, 0.0),
            2.0,
        );
        let normal = physics.character_ground_normal(e);
        ((scene.world_position(e).x - start).abs(), normal, a)
    }
}

#[test]
fn dynamic_bodies_land_on_a_controller() {
    let (mut scene, e) = world(0.0);
    let crate_e = solid(
        &mut scene,
        "Crate",
        Vec3::new(0.0, 4.0, 0.0),
        Vec3::splat(0.5),
        0.0,
    );
    scene.add(crate_e, Rigidbody::default());
    let mut physics = Physics::build(&scene, Vec3::new(0.0, -9.81, 0.0));
    walk(&mut physics, &mut scene, e, Vec3::ZERO, 2.0);
    physics.sync_out(&mut scene);
    let y = scene.world_position(crate_e).y;
    assert!(y > 2.0, "rests on the controller's head: {y}");
}

/// A mirrored Character Controller (negative scale) mirrors its capsule's centre, as collider
/// centres do.
#[test]
fn mirrored_controllers_mirror_their_centre() {
    let mut scene = Scene::new("t");
    let e = scene.spawn("Player", None);
    let mut t = Transform::from_position(Vec3::ZERO);
    t.scale = Vec3::new(-1.0, 1.0, 1.0);
    scene.set_transform(e, t);
    scene.add(
        e,
        CharacterController {
            center: Vec3::new(2.0, 1.0, 0.0),
            ..Default::default()
        },
    );
    let physics = Physics::build(&scene, Vec3::ZERO);
    let down = |x: f32| {
        physics.raycast(
            Vec3::new(x, 10.0, 0.0),
            Vec3::NEG_Y,
            20.0,
            crate::physics::ALL_LAYERS,
        )
    };
    assert!(down(-2.0).is_some(), "the capsule is at x = -2");
    assert!(down(2.0).is_none());
}

/// The usual script: `Move((direction * speed + up * vy) * dt)` every frame with `vy` held at
/// -2 while grounded (so it keeps pressing into the ground), physics stepping at its own fixed
/// rate. No frame drops its walk (rapier's single cast could stall at distance 0 on the floor
/// it already touches), the total distance is right, and it stays grounded at the same height.
/// Small per-frame differences (rapier's skin offset) are allowed.
#[test]
fn move_pressing_into_the_ground_walks_every_frame() {
    let (mut scene, e) = world(-15.0);
    let mut physics = Physics::build(&scene, Vec3::new(0.0, -9.81, 0.0));
    walk(&mut physics, &mut scene, e, Vec3::ZERO, 0.5);
    let y0 = scene.world_position(e).y;
    let mut vy = 0.0f32;
    let mut acc = 0.0;
    let mut stalls = Vec::new();
    let mut total = 0.0f32;
    for i in 0..240 {
        if physics.character_grounded(e) && vy < 0.0 {
            vy = -2.0;
        }
        vy -= 20.0 * DT;
        let before = scene.world_position(e);
        physics.move_character(&mut scene, e, Vec3::new(4.0, vy, 0.0) * DT, DT);
        let moved = scene.world_position(e).x - before.x;
        total += moved;
        if moved < 4.0 * DT * 0.5 {
            stalls.push((i, moved));
        }
        acc += DT;
        while acc >= 0.02 {
            physics.step(&scene);
            acc -= 0.02;
        }
    }
    assert!(stalls.is_empty(), "frames that didn't walk: {stalls:?}");
    let expected = 240.0 * 4.0 * DT;
    assert!(
        (total - expected).abs() < expected * 0.02,
        "walked {total} of {expected}"
    );
    let y = scene.world_position(e).y;
    assert!((y - y0).abs() < 0.01, "stays at {y0}: {y}");
    assert!(physics.character_grounded(e));
}

/// The same pressing-into-the-ground script walks from flat ground up a 30° ramp (the stall
/// fallback above must not stop it at the ramp's foot).
#[test]
fn move_pressing_into_the_ground_climbs_a_ramp() {
    let (mut scene, e) = world(-2.0);
    let len = 12.0;
    let a = 30f32.to_radians();
    let centre = Vec3::new(a.cos() * len / 2.0, a.sin() * len / 2.0 - 0.25, 0.0);
    solid(&mut scene, "Ramp", centre, Vec3::new(len, 0.5, 4.0), 30.0);
    let mut physics = Physics::build(&scene, Vec3::new(0.0, -9.81, 0.0));
    walk(&mut physics, &mut scene, e, Vec3::ZERO, 0.5);
    let mut vy = 0.0f32;
    let mut acc = 0.0;
    for _ in 0..240 {
        if physics.character_grounded(e) && vy < 0.0 {
            vy = -2.0;
        }
        vy -= 20.0 * DT;
        physics.move_character(&mut scene, e, Vec3::new(3.0, vy, 0.0) * DT, DT);
        acc += DT;
        while acc >= 0.02 {
            physics.step(&scene);
            acc -= 0.02;
        }
    }
    let y = scene.world_position(e).y;
    assert!(y > 2.5, "walks up the 30° ramp: {y}");
}
