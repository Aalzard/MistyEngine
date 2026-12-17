//! Random editing sessions on real scenes: re-parenting (into cycles, past the end, under
//! zero-scale parents), duplicating, deleting, adding and removing components, prefab
//! instances. After every step the hierarchy must still be one consistent tree with finite
//! transforms, and at the end the scene must save, load and save again to the same text.

use std::collections::HashSet;

use glam::{Quat, Vec3};
use hecs::Entity;

use super::{Rng, iterations, watch_panics};
use crate::scene::{Node, Scene};

const SCENES: &[&str] = &[
    "Scenes/MultiSceneLighting.scene",
    "Scenes/TexturesDemo.scene",
    "Scenes/AnimationDemo.scene",
    "Scenes/VfxDemo.scene",
];

fn objects(scene: &Scene) -> Vec<Entity> {
    let mut v: Vec<Entity> = scene
        .world
        .query::<(Entity, &Node)>()
        .iter()
        .map(|(e, _)| e)
        .collect();
    v.sort_by_key(|e| e.to_bits());
    v
}

/// The hierarchy is a tree: every object reached once from the roots, parent links match
/// child lists, and every local transform is finite.
fn check(scene: &Scene, step: &str) -> Result<(), String> {
    let all = objects(scene);
    let mut seen = HashSet::new();
    let mut stack: Vec<(Entity, Option<Entity>)> =
        scene.roots().iter().map(|r| (*r, None)).collect();
    while let Some((e, parent)) = stack.pop() {
        if !seen.insert(e) {
            return Err(format!("{step}: {e:?} is in the tree twice"));
        }
        if !scene.contains(e) {
            return Err(format!("{step}: dead object {e:?} still in the tree"));
        }
        if scene.parent(e) != parent {
            return Err(format!(
                "{step}: {} lists {e:?} as a child but its parent is {:?}",
                parent.map_or("the roots".into(), |p| format!("{p:?}")),
                scene.parent(e)
            ));
        }
        let t = scene.transform(e);
        if !(t.position.is_finite() && t.scale.is_finite() && t.rotation.is_finite()) {
            return Err(format!(
                "{step}: '{}' has a non-finite transform {t:?}",
                scene.name(e)
            ));
        }
        for c in scene.children(e) {
            stack.push((c, Some(e)));
        }
    }
    if seen.len() != all.len() {
        let lost: Vec<String> = all
            .iter()
            .filter(|e| !seen.contains(e))
            .map(|e| scene.name(*e))
            .collect();
        return Err(format!(
            "{step}: objects not reachable from the roots: {lost:?}"
        ));
    }
    Ok(())
}

const COMPONENTS: &[&str] = &[
    "Rigidbody",
    "Box Collider",
    "Mesh Renderer",
    "Light",
    "Audio Source",
    "Camera",
    "Animator",
    "Particle System",
    "Canvas",
    "Text",
    "Button",
    "Nav Mesh Agent",
    "Character Controller",
    "Rigidbody 2D",
];

fn pick(rng: &mut Rng, v: &[Entity]) -> Option<Entity> {
    (!v.is_empty()).then(|| v[rng.below(v.len())])
}

fn odd_vec(rng: &mut Rng) -> Vec3 {
    match rng.below(6) {
        0 => Vec3::ZERO,
        1 => Vec3::new(0.0, 1.0, 1.0),
        2 => Vec3::splat(1e-30),
        3 => Vec3::splat(-2.0),
        4 => Vec3::splat(1e20),
        _ => Vec3::new(rng.below(100) as f32 - 50.0, 1.0, 0.5),
    }
}

/// One random edit; returns what it did, for the error message.
fn edit(rng: &mut Rng, scene: &mut Scene) -> String {
    let all = objects(scene);
    let Some(e) = pick(rng, &all) else {
        scene.spawn("Fresh", None);
        return "spawn root".into();
    };
    let name = scene.name(e);
    match rng.below(11) {
        0 => {
            let parent = if rng.chance(4) { None } else { pick(rng, &all) };
            let index = (!rng.chance(3)).then(|| rng.below(12));
            let keep = rng.chance(2);
            let ok = scene.set_parent(e, parent, index, keep);
            format!("set_parent('{name}', {parent:?}, {index:?}, keep_world {keep}) -> {ok}")
        }
        1 => {
            scene.despawn(e);
            format!("despawn('{name}')")
        }
        2 => {
            scene.duplicate(e);
            format!("duplicate('{name}')")
        }
        3 => {
            let on = rng.chance(2);
            scene.set_active(e, on);
            format!("set_active('{name}', {on})")
        }
        4 => {
            let c = COMPONENTS[rng.below(COMPONENTS.len())];
            scene.add_by_name(e, c);
            format!("add '{c}' to '{name}'")
        }
        5 => {
            let c = COMPONENTS[rng.below(COMPONENTS.len())];
            scene.remove_by_name(e, c);
            format!("remove '{c}' from '{name}'")
        }
        6 => {
            let mut t = scene.transform(e);
            t.scale = odd_vec(rng);
            scene.set_transform(e, t);
            format!("scale '{name}' to {:?}", t.scale)
        }
        7 => {
            let p = odd_vec(rng);
            scene.set_world_position(e, p);
            format!("set_world_position('{name}', {p:?})")
        }
        8 => {
            let q = [
                Quat::IDENTITY,
                Quat::from_rotation_x(1.3),
                Quat::from_xyzw(0.0, 0.0, 0.0, 2.0),
            ][rng.below(3)];
            scene.set_world_rotation(e, q);
            format!("set_world_rotation('{name}', {q:?})")
        }
        9 => {
            let parent = pick(rng, &all);
            scene.spawn("New", parent);
            format!("spawn under {parent:?}")
        }
        _ => {
            let dir = [-1, 1, -5, 5][rng.below(4)];
            let c = COMPONENTS[rng.below(COMPONENTS.len())];
            scene.move_component(e, c, dir);
            format!("move_component('{name}', '{c}', {dir})")
        }
    }
}

#[test]
fn random_editing_keeps_scenes_consistent_and_saveable() {
    let sessions = iterations(24).div_ceil(4).max(SCENES.len());
    let mut failures = Vec::new();
    for s in 0..sessions {
        let path = SCENES[s % SCENES.len()];
        let text = std::fs::read_to_string(super::tests::project().join(path)).unwrap();
        let (mut scene, _) = Scene::from_json("stress", &text).unwrap();
        let mut rng = Rng::new(super::base_seed() ^ ((s as u64 + 1) * 7919));
        let mut history = Vec::new();
        let outcome = watch_panics(|| -> Result<(), String> {
            check(&scene, "loaded")?;
            for _ in 0..60 {
                let step = edit(&mut rng, &mut scene);
                history.push(step.clone());
                check(&scene, &step)?;
            }
            // Play it: physics, scripts and animation on the edited scene.
            let root = super::tests::project().parent().unwrap().to_path_buf();
            let mut play = scene.clone();
            let physics = crate::physics::Physics::build(&play, Vec3::new(0.0, -9.81, 0.0));
            let mut host = crate::scripting::ScriptHost::start(&mut play, physics, root);
            let mut time = crate::runtime::Time::default();
            for f in 0..20 {
                time.advance(1.0 / 60.0);
                host.update(&mut play, &time, crate::scripting::Input::default());
                check(&play, &format!("play frame {f}"))?;
            }
            drop(host);
            // Save, load, save: the same text both times (nothing lost or reordered).
            let first = scene.to_json();
            let (again, _) = Scene::from_json("stress", &first)?;
            check(&again, "reloaded")?;
            let second = again.to_json();
            if first != second {
                let line = first
                    .lines()
                    .zip(second.lines())
                    .position(|(a, b)| a != b)
                    .unwrap_or(0);
                return Err(format!(
                    "save/load/save differs at line {line}:\n  {}\n  {}",
                    first.lines().nth(line).unwrap_or(""),
                    second.lines().nth(line).unwrap_or("")
                ));
            }
            Ok(())
        });
        let problem = match outcome {
            (_, Some(panic)) => Some(format!("panic: {panic}")),
            (Ok(Err(e)), None) => Some(e),
            (Err(_), None) => Some("panic".into()),
            (Ok(Ok(())), None) => None,
        };
        if let Some(p) = problem {
            let recent: Vec<&String> = history.iter().rev().take(4).collect();
            failures.push(format!(
                "{path} session {s}: {p}\n    last edits: {recent:#?}"
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Found by the test above: parenting under (or moving below) a zero-scale or nearly
/// zero-scale object wrote NaN or infinite values into the Transform.
#[test]
fn zero_scale_parents_never_produce_nan_transforms() {
    let mut scene = Scene::new("t");
    let flat = scene.spawn("Flat", None);
    let mut t = scene.transform(flat);
    t.scale = Vec3::new(0.0, 1.0, 1.0);
    scene.set_transform(flat, t);
    let tiny = scene.spawn("Tiny", None);
    let mut t = scene.transform(tiny);
    t.scale = Vec3::splat(1e-30);
    scene.set_transform(tiny, t);

    let child = scene.spawn("Child", None);
    let mut t = scene.transform(child);
    t.position = Vec3::new(1.0, 2.0, 3.0);
    t.scale = Vec3::splat(1e20);
    scene.set_transform(child, t);

    // Dragging in the Hierarchy (keep world): under a flat parent the local Transform stays.
    assert!(scene.set_parent(child, Some(flat), None, true));
    check(&scene, "under flat").unwrap();
    assert_eq!(scene.transform(child).position, Vec3::new(1.0, 2.0, 3.0));
    // Moving it there: no local position reaches the target; it stays put.
    scene.set_world_position(child, Vec3::new(5.0, 0.0, 0.0));
    check(&scene, "moved under flat").unwrap();
    // A tiny parent: 1e20 / 1e-30 overflows f32.
    assert!(scene.set_parent(child, Some(tiny), None, true));
    check(&scene, "under tiny").unwrap();

    // An object scaled to zero itself still gets a finite rotation relative to a parent.
    let zero = scene.spawn("Zero", None);
    let mut t = scene.transform(zero);
    t.scale = Vec3::ZERO;
    t.set_rotation(Quat::from_rotation_y(1.0));
    scene.set_transform(zero, t);
    let turned = scene.spawn("Turned", None);
    let mut t = scene.transform(turned);
    t.set_rotation(Quat::from_rotation_y(0.25));
    scene.set_transform(turned, t);
    assert!(scene.set_parent(zero, Some(turned), None, true));
    check(&scene, "zero under turned").unwrap();
    let local = scene.transform(zero).rotation;
    assert!(
        local.angle_between(Quat::from_rotation_y(0.75)) < 1e-4,
        "{local:?}"
    );
}
