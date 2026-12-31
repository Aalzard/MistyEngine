//! Script lifecycle and API tests: each writes Lua files into a temp project and runs frames.

use std::path::PathBuf;

use glam::Vec3;

use super::*;
use crate::physics::Physics;
use crate::scene::{BoxCollider, MeshFilter, PrimitiveMesh, Rigidbody, ScriptRef, Transform};

fn project(files: &[(&str, &str)]) -> PathBuf {
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("misty_script_test_{n}"));
    std::fs::create_dir_all(root.join("Assets/Scripts")).unwrap();
    for (name, src) in files {
        std::fs::write(root.join("Assets/Scripts").join(name), src).unwrap();
    }
    root
}

fn attach(scene: &mut Scene, e: Entity, file: &str, fields: &[(&str, ScriptValue)]) {
    let mut list = scene
        .world
        .get::<&Scripts>(e)
        .map(|s| s.list.clone())
        .unwrap_or_default();
    list.push(ScriptRef {
        path: format!("Assets/Scripts/{file}"),
        enabled: true,
        fields: fields
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect(),
    });
    scene.add(e, Scripts { list });
}

fn run(scene: &mut Scene, root: PathBuf, frames: u32, input: Input) -> Vec<(LogKind, String)> {
    let physics = Physics::build(scene, Vec3::new(0.0, -9.81, 0.0));
    let mut host = ScriptHost::start(scene, physics, root);
    let mut time = Time::default();
    for _ in 0..frames {
        time.advance(1.0 / 60.0);
        host.update(scene, &time, input.clone());
    }
    host.take_logs()
}

const ROTATOR: &str = r#"
local Rotator = { speed = 90, axis = Vector3.new(0, 1, 0), label = "spin", enabled_flag = true }
function Rotator:Start() Debug.Log("started", self.gameObject.name) end
function Rotator:Update()
    self.transform:Rotate(self.axis * (self.speed * Time.deltaTime))
end
return Rotator
"#;

#[test]
fn update_rotates_with_inspector_overrides_and_start_runs_once() {
    let root = project(&[("Rotator.lua", ROTATOR)]);
    let mut scene = Scene::new("t");
    let e = scene.spawn("Spinner", None);
    attach(
        &mut scene,
        e,
        "Rotator.lua",
        &[("speed", ScriptValue::Number(180.0))],
    );
    let logs = run(&mut scene, root, 30, Input::default());
    let yaw = scene.transform(e).euler().y;
    assert!((yaw - 90.0).abs() < 1.0, "180°/s for 0.5 s, got {yaw}");
    let starts = logs
        .iter()
        .filter(|(_, t)| t.starts_with("started"))
        .count();
    assert_eq!(starts, 1);
    assert!(
        logs.iter()
            .any(|(k, t)| *k == LogKind::Info && t == "started Spinner")
    );
}

#[test]
fn inspector_fields_in_declaration_order() {
    let fields = inspect_fields(ROTATOR, "Rotator.lua").unwrap();
    let names: Vec<&str> = fields.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["speed", "axis", "label", "enabled_flag"]);
    assert_eq!(fields[1].1, ScriptValue::Vector3([0.0, 1.0, 0.0]));
}

#[test]
fn input_axes_move_objects() {
    let mover = r#"
local Mover = { speed = 2 }
function Mover:Update()
    local h = Input.GetAxis("Horizontal")
    self.transform.position = self.transform.position + Vector3.new(h, 0, 0) * (self.speed * Time.deltaTime)
    if Input.GetKeyDown("space") then Debug.LogWarning("jump") end
end
return Mover
"#;
    let root = project(&[("Mover.lua", mover)]);
    let mut scene = Scene::new("t");
    let e = scene.spawn("Player", None);
    attach(&mut scene, e, "Mover.lua", &[]);
    let mut input = Input::default();
    input.held.insert("d".into());
    input.pressed.insert("space".into());
    let logs = run(&mut scene, root, 60, input);
    // GetAxis ramps up over 1/3 s (sensitivity 3), then holds 1: 50.5 frames' worth of 2/60 m.
    assert!((scene.world_position(e).x - 1.683).abs() < 0.01);
    assert!(
        logs.iter()
            .any(|(k, t)| *k == LogKind::Warning && t == "jump")
    );
}

#[test]
fn collisions_reach_scripts_and_destroy_removes_objects() {
    let script = r#"
local Breakable = {}
function Breakable:OnCollisionEnter(other)
    Debug.Log("hit by", other.name)
    Destroy(self.gameObject)
end
return Breakable
"#;
    let root = project(&[("Breakable.lua", script)]);
    let mut scene = Scene::new("t");
    let ground = scene.spawn("Ground", None);
    scene.add(
        ground,
        BoxCollider {
            size: Vec3::new(10.0, 1.0, 10.0),
            ..Default::default()
        },
    );
    let ball = scene.spawn("Ball", None);
    scene.set_transform(ball, Transform::from_position(Vec3::new(0.0, 2.0, 0.0)));
    scene.add(
        ball,
        MeshFilter {
            mesh: Some(PrimitiveMesh::Cube.into()),
        },
    );
    scene.add(ball, BoxCollider::default());
    scene.add(ball, Rigidbody::default());
    attach(&mut scene, ground, "Breakable.lua", &[]);
    let logs = run(&mut scene, root, 120, Input::default());
    assert!(logs.iter().any(|(_, t)| t == "hit by Ball"), "{logs:?}");
    assert!(!scene.contains(ground), "ground destroyed itself");
    assert!(scene.contains(ball));
}

#[test]
fn rigidbody_api_and_script_errors_are_reported() {
    let script = r#"
local Launcher = { power = 5 }
function Launcher:Start()
    self.body = self.gameObject:GetComponent("Rigidbody")
    self.body:AddForce(0, self.power, 0, ForceMode.VelocityChange)
end
function Launcher:Update()
    if Time.frameCount == 3 then nil_value.boom = 1 end
end
return Launcher
"#;
    let root = project(&[("Launcher.lua", script)]);
    let mut scene = Scene::new("t");
    let e = scene.spawn("Rocket", None);
    scene.add(e, BoxCollider::default());
    scene.add(
        e,
        Rigidbody {
            use_gravity: false,
            ..Default::default()
        },
    );
    attach(&mut scene, e, "Launcher.lua", &[]);
    let logs = run(&mut scene, root, 30, Input::default());
    let y = scene.world_position(e).y;
    assert!((y - 2.5).abs() < 0.15, "5 m/s for 0.5 s: {y}");
    let err = logs
        .iter()
        .find(|(k, _)| *k == LogKind::Error)
        .expect("runtime error logged");
    assert!(err.1.contains("Launcher (Update)"), "{}", err.1);
}

#[test]
fn missing_return_is_a_clear_error() {
    let root = project(&[("Broken.lua", "local X = {}")]);
    let mut scene = Scene::new("t");
    let e = scene.spawn("Thing", None);
    attach(&mut scene, e, "Broken.lua", &[]);
    let logs = run(&mut scene, root, 1, Input::default());
    assert!(
        logs.iter()
            .any(|(k, t)| *k == LogKind::Error && t.contains("must end with `return")),
        "{logs:?}"
    );
}

#[test]
fn lua_time_reflects_project_settings() {
    use crate::runtime::Runtime;
    use crate::settings::ProjectSettings;
    let probe = r#"
local Probe = {}
function Probe:Update() Debug.Log(string.format("time %.3f %.2f", Time.fixedDeltaTime, Time.timeScale)) end
return Probe
"#;
    let root = project(&[("Probe.lua", probe)]);
    let mut scene = Scene::new("t");
    let e = scene.spawn("Probe", None);
    attach(&mut scene, e, "Probe.lua", &[]);
    let mut settings = ProjectSettings::default();
    settings.physics.fixed_timestep = 0.05;
    settings.time.time_scale = 0.5;
    let mut runtime = Runtime::start(&mut scene, root, &settings);
    let mut time = Time::new(&settings.time);
    time.advance(1.0 / 60.0);
    runtime.update(&mut scene, &time, Input::default());
    let logs = runtime.take_logs();
    assert!(logs.iter().any(|(_, t)| t == "time 0.050 0.50"), "{logs:?}");
}

/// `Time.timeScale = 0` from Lua pauses (deltaTime 0 from the next frame, unscaledDeltaTime
/// goes on); Project Settings' scale holds until a script changes it.
#[test]
fn lua_time_scale_set_by_a_script_pauses_the_game() {
    use crate::runtime::Runtime;
    use crate::settings::ProjectSettings;
    let pauser = r#"
local Pauser = { n = 0 }
function Pauser:Update()
    self.n = self.n + 1
    Debug.Log(string.format("%d dt %.3f real %.3f scale %.2f", self.n, Time.deltaTime, Time.unscaledDeltaTime, Time.timeScale))
    if self.n == 2 then Time.timeScale = 0 end
    if self.n == 4 then Time.timeScale = 2 end
end
return Pauser
"#;
    let root = project(&[("Pauser.lua", pauser)]);
    let mut scene = Scene::new("t");
    let e = scene.spawn("Pauser", None);
    attach(&mut scene, e, "Pauser.lua", &[]);
    let mut settings = ProjectSettings::default();
    settings.time.time_scale = 0.5;
    let mut runtime = Runtime::start(&mut scene, root, &settings);
    let mut time = Time::new(&settings.time);
    let mut logs = Vec::new();
    for _ in 0..5 {
        time.advance(0.1);
        runtime.update(&mut scene, &time, Input::default());
        logs.extend(runtime.take_logs().into_iter().map(|(_, t)| t));
    }
    assert_eq!(
        logs,
        [
            "1 dt 0.050 real 0.100 scale 0.50",
            "2 dt 0.050 real 0.100 scale 0.50",
            "3 dt 0.000 real 0.100 scale 0.00",
            "4 dt 0.000 real 0.100 scale 0.00",
            "5 dt 0.200 real 0.100 scale 2.00",
        ]
    );
}

#[test]
fn instantiate_prefabs_and_objects_with_physics_and_scripts() {
    let spawner = r#"
local Spawner = {}
function Spawner:Start()
    local ball = Instantiate("Assets/Prefabs/Ball.prefab", Vector3.new(0, 5, 0))
    Debug.Log("spawned", ball.name)
    local copy = Instantiate(GameObject.Find("Template"))
    copy.transform.position = Vector3.new(3, 0, 0)
    Instantiate("Assets/Prefabs/Missing.prefab")
end
return Spawner
"#;
    let ball_script = r#"
local Ball = {}
function Ball:Awake() Debug.Log("awake", self.gameObject.name) end
return Ball
"#;
    let root = project(&[("Spawner.lua", spawner), ("Ball.lua", ball_script)]);

    // The prefab asset: a falling ball with a script.
    let mut asset = Scene::new("asset");
    let ball = asset.spawn("Ball", None);
    asset.add(ball, BoxCollider::default());
    asset.add(ball, Rigidbody::default());
    attach(&mut asset, ball, "Ball.lua", &[]);
    crate::scene::prefab::Prefab::from_scene(&asset, ball)
        .save(&root.join("Assets/Prefabs/Ball.prefab"))
        .unwrap();

    let mut scene = Scene::new("t");
    let s = scene.spawn("Spawner", None);
    attach(&mut scene, s, "Spawner.lua", &[]);
    let template = scene.spawn("Template", None);
    scene.spawn("Part", Some(template));
    let logs = run(&mut scene, root, 30, Input::default());

    assert!(
        logs.iter().any(|(_, t)| t == "awake Ball(Clone)"),
        "Awake runs on the new object: {logs:?}"
    );
    assert!(logs.iter().any(|(_, t)| t == "spawned Ball(Clone)"));
    assert!(
        logs.iter()
            .any(|(k, t)| *k == LogKind::Error && t.contains("Missing.prefab")),
        "{logs:?}"
    );
    let ball = scene.find_by_name("Ball(Clone)").unwrap();
    let y = scene.world_position(ball).y;
    assert!(
        y < 4.9,
        "the instance has a physics body and falls (y = {y})"
    );
    assert_eq!(
        scene.prefab_link(ball),
        None,
        "runtime copies are not linked"
    );
    let copy = scene.find_by_name("Template(Clone)").unwrap();
    assert_eq!(scene.children(copy).len(), 1);
    assert_eq!(scene.world_position(copy), Vec3::new(3.0, 0.0, 0.0));
}

/// A prefab instantiated by path is read once, and again when its file changes; every copy
/// is named after the prefab, also next to earlier copies and an object of the same name.
#[test]
fn a_prefab_instantiated_by_path_is_read_again_when_its_file_changes() {
    let spawner = r#"
local Spawner = {}
function Spawner:Update() Instantiate("Assets/Prefabs/Shot.prefab") end
return Spawner
"#;
    let root = project(&[("Spawner.lua", spawner)]);
    let file = root.join("Assets/Prefabs/Shot.prefab");
    let write = |name: &str, at: std::time::SystemTime| {
        let mut asset = Scene::new("asset");
        let shot = asset.spawn(name, None);
        asset.spawn("Tip", Some(shot));
        crate::scene::prefab::Prefab::from_scene(&asset, shot)
            .save(&file)
            .unwrap();
        // Its own time: two writes can land within one tick of the file system's clock.
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(at)
            .unwrap();
    };
    let t0 = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
    write("Shot", t0);

    let mut scene = Scene::new("t");
    let s = scene.spawn("Spawner", None);
    attach(&mut scene, s, "Spawner.lua", &[]);
    scene.spawn("Shot", None);
    let physics = Physics::build(&scene, Vec3::new(0.0, -9.81, 0.0));
    let mut host = ScriptHost::start(&mut scene, physics, root);
    let mut time = Time::default();
    let mut frames = |host: &mut ScriptHost, scene: &mut Scene, n: usize| {
        for _ in 0..n {
            time.advance(1.0 / 60.0);
            host.update(scene, &time, Input::default());
        }
    };
    let named = |scene: &Scene, name: &str| {
        scene
            .walk()
            .into_iter()
            .filter(|(e, _)| scene.name(*e) == name)
            .count()
    };
    frames(&mut host, &mut scene, 3);
    assert_eq!(named(&scene, "Shot(Clone)"), 3);
    assert_eq!(named(&scene, "Tip"), 3, "children come along");

    write("Rocket", t0 + std::time::Duration::from_secs(30));
    frames(&mut host, &mut scene, 2);
    assert_eq!(named(&scene, "Shot(Clone)"), 3);
    assert_eq!(
        named(&scene, "Rocket(Clone)"),
        2,
        "the changed file is read"
    );

    std::fs::remove_file(&file).unwrap();
    frames(&mut host, &mut scene, 1);
    assert_eq!(
        named(&scene, "Rocket(Clone)"),
        2,
        "a deleted prefab is gone"
    );
    let logs = host.take_logs();
    assert!(
        logs.iter()
            .any(|(k, t)| *k == LogKind::Error && t.contains("Shot.prefab")),
        "{logs:?}"
    );
}

#[test]
fn game_scripts_cannot_reach_files_processes_or_bytecode() {
    let probe = r#"
local Probe = {}
function Probe:Start()
    Debug.Log("io", type(io), "package", type(package), "require", type(require))
    Debug.Log("dofile", type(dofile), "loadfile", type(loadfile), "debug", type(debug))
    Debug.Log("execute", type(os.execute), "remove", type(os.remove), "getenv", type(os.getenv))
    Debug.Log("exit", type(os.exit), "time", type(os.time()), "clock", type(os.clock()))
    local f = load(string.dump(function() return 1 end))
    Debug.Log("bytecode", type(f), "text", load("return 2")())
end
return Probe
"#;
    let root = project(&[("Probe.lua", probe)]);
    let mut scene = Scene::new("t");
    let e = scene.spawn("Probe", None);
    attach(&mut scene, e, "Probe.lua", &[]);
    let logs = run(&mut scene, root, 1, Input::default());
    for want in [
        "io nil package nil require nil",
        "dofile nil loadfile nil debug nil",
        "execute nil remove nil getenv nil",
        "exit nil time number clock number",
        "bytecode nil text 2",
    ] {
        assert!(logs.iter().any(|(_, t)| t == want), "{want}: {logs:?}");
    }
    // The Inspector reads a script's fields by running its top level: same sandbox.
    let info = crate::scripting::inspect_script(
        "local S = { opened = type(io) .. type(os.execute) }\nreturn S",
        "S.lua",
    )
    .unwrap();
    assert_eq!(
        info.fields,
        vec![("opened".to_owned(), ScriptValue::Text("nilnil".into()))]
    );
}

#[test]
fn an_endless_loop_in_update_is_stopped() {
    let looper = r#"
local L = {}
function L:Update()
    if Time.frameCount == 2 then while true do end end
    Debug.Log("frame", Time.frameCount)
end
return L
"#;
    let root = project(&[("Looper.lua", looper)]);
    let mut scene = Scene::new("t");
    let e = scene.spawn("Looper", None);
    attach(&mut scene, e, "Looper.lua", &[]);
    let start = std::time::Instant::now();
    let logs = run(&mut scene, root, 4, Input::default());
    assert!(
        start.elapsed() < crate::scripting::FRAME_LIMIT * 4,
        "{:?}",
        start.elapsed()
    );
    assert!(
        logs.iter()
            .any(|(k, t)| *k == LogKind::Error && t.contains("endless loop")),
        "{logs:?}"
    );
    // Later frames run normally.
    assert!(logs.iter().any(|(_, t)| t == "frame 4"), "{logs:?}");
}

/// The loop guard reaches coroutines too (each Lua coroutine has its own hook, and the
/// watchdog only knows the main thread): made with `wrap`, with `create`, and one made
/// inside another. All in one frame: after the first is stopped the others get 200 ms each.
#[test]
fn an_endless_loop_in_a_coroutine_is_stopped() {
    let looper = r#"
local L = { kind = "wrap" }
local function spin() while true do end end
function L:Update()
    if Time.frameCount ~= 2 then return end
    if self.kind == "wrap" then
        coroutine.wrap(spin)()
    elseif self.kind == "create" then
        local ok, err = coroutine.resume(coroutine.create(spin))
        Debug.Log("create", ok, err)
    else
        local outer = coroutine.create(function()
            local ok, err = coroutine.resume(coroutine.create(spin))
            Debug.Log("nested", ok, err)
        end)
        coroutine.resume(outer)
    end
    Debug.Log("after", self.kind)
end
return L
"#;
    let root = project(&[("Looper.lua", looper)]);
    let mut scene = Scene::new("t");
    for kind in ["wrap", "create", "nested"] {
        let e = scene.spawn(kind, None);
        attach(
            &mut scene,
            e,
            "Looper.lua",
            &[("kind", ScriptValue::Text(kind.into()))],
        );
    }
    let start = std::time::Instant::now();
    let logs = run(&mut scene, root, 3, Input::default());
    assert!(
        start.elapsed() < crate::scripting::FRAME_LIMIT * 3,
        "{:?}",
        start.elapsed()
    );
    // `wrap` raises the error in Update; `resume` hands it to the script.
    assert!(
        logs.iter()
            .any(|(k, t)| *k == LogKind::Error && t.contains("endless loop")),
        "{logs:?}"
    );
    for kind in ["create", "nested"] {
        assert!(
            logs.iter().any(|(_, t)| t.starts_with(&format!("{kind} false"))
                && t.contains("endless loop")),
            "{kind}: {logs:?}"
        );
        assert!(
            logs.iter().any(|(_, t)| *t == format!("after {kind}")),
            "{kind}: {logs:?}"
        );
    }
}

/// The guard's hook slows every Lua instruction down, so the main thread only has it while a
/// script is past its time limit: not in a normal frame, not after making coroutines, and
/// not any more in the frames after a script was stopped.
#[test]
fn the_loop_guard_hook_is_only_installed_while_a_script_is_stopped() {
    let looper = r#"
local L = {}
function L:Update()
    local co = coroutine.wrap(function() coroutine.yield(1) end)
    co()
    if Time.frameCount == 2 then while true do end end
end
return L
"#;
    let root = project(&[("Looper.lua", looper)]);
    let mut scene = Scene::new("t");
    let e = scene.spawn("Looper", None);
    attach(&mut scene, e, "Looper.lua", &[]);
    let physics = Physics::build(&scene, Vec3::new(0.0, -9.81, 0.0));
    let mut host = ScriptHost::start(&mut scene, physics, root);
    let hooked = |host: &ScriptHost| {
        // SAFETY: reads the hook mask of the state this is called on, between frames.
        host.lua
            .exec_raw_lua(|raw| unsafe { mlua::ffi::lua_gethookmask(raw.state()) != 0 })
    };
    assert!(!hooked(&host), "no hook before the first frame");
    let mut time = Time::default();
    for frame in 1..=3 {
        time.advance(1.0 / 60.0);
        host.update(&mut scene, &time, Input::default());
        assert!(!hooked(&host), "no hook after frame {frame}");
    }
    let logs = host.take_logs();
    assert!(
        logs.iter()
            .any(|(k, t)| *k == LogKind::Error && t.contains("endless loop")),
        "{logs:?}"
    );
}

#[test]
fn a_nan_field_of_view_is_refused() {
    let probe = r#"
local P = {}
function P:Start()
    local cam = self.gameObject:GetComponent("Camera")
    cam.fieldOfView = 50
    Debug.Log("nan " .. tostring(pcall(function() cam.fieldOfView = 0 / 0 end)))
    Debug.Log("fov " .. cam.fieldOfView)
end
return P
"#;
    let root = project(&[("P.lua", probe)]);
    let mut scene = Scene::new("t");
    let e = scene.spawn("Cam", None);
    scene.add(e, crate::scene::Camera::default());
    attach(&mut scene, e, "P.lua", &[]);
    let logs = run(&mut scene, root, 1, Input::default());
    assert!(logs.iter().any(|(_, t)| t == "nan false"), "{logs:?}");
    assert!(logs.iter().any(|(_, t)| t == "fov 50.0"), "{logs:?}");
}

/// A virtual camera's `dutch`, `xAxis`, `yAxis` and impulse forces of NaN are refused: they
/// went on into the brain's camera (a NaN view), the axes for good.
#[test]
fn nan_virtual_camera_numbers_and_impulses_are_refused() {
    let probe = r#"
local P = {}
function P:Start()
    local v = self.gameObject:GetComponent("VirtualCamera")
    for _, f in ipairs({ "dutch", "xAxis", "yAxis" }) do
        Debug.Log(f .. " " .. tostring(pcall(function() v[f] = 0 / 0 end)))
    end
    Debug.Log("force " .. tostring(pcall(function() Impulse.GenerateImpulse(self.gameObject, 0 / 0) end)))
    Debug.Log("velocity " .. tostring(pcall(function()
        Impulse.GenerateImpulse(self.gameObject, Vector3.new(0 / 0, 0, 0))
    end)))
    Debug.Log("dutch " .. v.dutch)
end
return P
"#;
    let root = project(&[("P.lua", probe)]);
    let mut scene = Scene::new("t");
    let e = scene.spawn("Free Look", None);
    scene.add(e, crate::vcam::VirtualCamera::free_look());
    scene.add(e, crate::vcam::ImpulseSource::default());
    attach(&mut scene, e, "P.lua", &[]);
    let logs = run(&mut scene, root, 1, Input::default());
    for want in [
        "dutch false",
        "xAxis false",
        "yAxis false",
        "force false",
        "velocity false",
        "dutch 0.0",
    ] {
        assert!(logs.iter().any(|(_, t)| t == want), "{want}: {logs:?}");
    }
    let v = scene
        .world
        .get::<&crate::vcam::VirtualCamera>(e)
        .unwrap()
        .clone();
    assert!(v.orbital.x_axis.value.is_finite() && v.orbital.y_axis.value.is_finite());
}

/// `AudioSource.volume = 0/0` (an AmbienceZones Blend Distance of 0 did this) is refused:
/// NaN passed the clamp and reached the mixer.
#[test]
fn a_nan_audio_source_number_is_refused() {
    let probe = r#"
local P = {}
function P:Start()
    local src = self.gameObject:GetComponent("AudioSource")
    src.volume = 0.5
    for _, f in ipairs({ "volume", "pitch", "spatialBlend", "panStereo" }) do
        Debug.Log(f .. " " .. tostring(pcall(function() src[f] = 0 / 0 end)))
    end
    Debug.Log("volume " .. src.volume)
end
return P
"#;
    let root = project(&[("P.lua", probe)]);
    let mut scene = Scene::new("t");
    let e = scene.spawn("Speaker", None);
    scene.add(e, crate::scene::AudioSource::default());
    attach(&mut scene, e, "P.lua", &[]);
    let logs = run(&mut scene, root, 1, Input::default());
    for f in ["volume", "pitch", "spatialBlend", "panStereo"] {
        assert!(
            logs.iter().any(|(_, t)| *t == format!("{f} false")),
            "{f}: {logs:?}"
        );
    }
    assert!(logs.iter().any(|(_, t)| t == "volume 0.5"), "{logs:?}");
}

#[test]
fn instantiate_refuses_paths_outside_the_project() {
    let root = project(&[]);
    // A prefab next to the project folder, and one at an absolute path.
    let mut asset = Scene::new("asset");
    let thing = asset.spawn("Outside", None);
    let prefab = crate::scene::prefab::Prefab::from_scene(&asset, thing);
    let outside = root.with_extension("outside.prefab");
    prefab.save(&outside).unwrap();
    let up = format!("../{}", outside.file_name().unwrap().to_string_lossy());
    let abs = outside.to_string_lossy().replace('\\', "/");
    let spawner = format!(
        r#"
local Spawner = {{}}
function Spawner:Start()
    for _, p in ipairs({{ "{up}", "Assets/../{up}", "{abs}" }}) do
        local ok = pcall(Instantiate, p)
        Debug.Log("instantiate", tostring(ok))
    end
end
return Spawner
"#
    );
    std::fs::write(root.join("Assets/Scripts/Spawner.lua"), spawner).unwrap();
    let mut scene = Scene::new("t");
    let s = scene.spawn("Spawner", None);
    attach(&mut scene, s, "Spawner.lua", &[]);
    let logs = run(&mut scene, root, 2, Input::default());
    let _ = std::fs::remove_file(&outside);
    assert_eq!(
        logs.iter()
            .filter(|(_, t)| t == "instantiate false")
            .count(),
        3,
        "{logs:?}"
    );
    assert!(scene.find_by_name("Outside(Clone)").is_none());
}

#[test]
fn scene_manager_and_application_requests() {
    let root = project(&[(
        "Loader.lua",
        r#"
local Loader = {}
function Loader:Update()
    if Time.frameCount == 1 then
        Debug.Log(SceneManager.GetActiveScene().name)
        SceneManager.LoadScene("Level2")
        SceneManager.LoadScene(1)
        SceneManager.LoadScene("Extra", LoadSceneMode.Additive)
        SceneManager.UnloadSceneAsync("Extra")
        Application.Quit()
    elseif Time.frameCount == 2 then
        SceneManager.LoadScene(true)
    end
end
return Loader
"#,
    )]);
    let mut scene = Scene::new("Menu");
    let e = scene.spawn("Loader", None);
    attach(&mut scene, e, "Loader.lua", &[]);
    let physics = Physics::build(&scene, Vec3::ZERO);
    let mut host = ScriptHost::start(&mut scene, physics, root);
    let mut time = Time::default();
    time.advance(1.0 / 60.0);
    host.update(&mut scene, &time, Input::default());
    use crate::build::SceneRef;
    assert_eq!(
        host.take_requests(),
        [
            Request::LoadScene(SceneRef::Name("Level2".into())),
            Request::LoadScene(SceneRef::Index(1)),
            Request::LoadSceneAdditive(SceneRef::Name("Extra".into())),
            Request::UnloadScene(SceneRef::Name("Extra".into())),
            Request::Quit,
        ]
    );
    assert!(host.take_requests().is_empty(), "requests are taken once");
    time.advance(1.0 / 60.0);
    host.update(&mut scene, &time, Input::default());
    let logs = host.take_logs();
    assert!(logs.iter().any(|(_, t)| t == "Menu"), "{logs:?}");
    assert!(
        logs.iter()
            .any(|(k, t)| *k == LogKind::Error && t.contains("scene name or build index")),
        "{logs:?}"
    );
}

const JUKEBOX: &str = r#"
local Jukebox = {}
function Jukebox:Start()
    local src = self.gameObject:GetComponent("AudioSource")
    Debug.Log("awake playing", src.isPlaying, src.clip)
    src:Stop()
    Debug.Log("after stop", src.isPlaying)
    src.volume = 0.25
    src.pitch = 1.5
    src.loop = true
    src.clip = "Assets/Audio/Other.ogg"
    src:Play()
    Debug.Log("after play", src.isPlaying, src.volume, src.pitch, src.loop, src.clip)
    src:Pause()
    Debug.Log("after pause", src.isPlaying)
    src:UnPause()
    src:PlayOneShot("Assets/Audio/Shot.wav", 0.5)
    Debug.Log("none", self.gameObject:GetComponent("Rigidbody") == nil)
end
return Jukebox
"#;

#[test]
fn audio_source_api_against_the_silent_backend() {
    let root = project(&[("Jukebox.lua", JUKEBOX)]);
    let mut scene = Scene::new("t");
    let e = scene.spawn("Speaker", None);
    scene.add(
        e,
        crate::scene::AudioSource {
            clip: Some("Assets/Audio/Beep.wav".into()),
            ..Default::default()
        },
    );
    attach(&mut scene, e, "Jukebox.lua", &[]);
    let physics = Physics::build(&scene, Vec3::ZERO);
    let (audio, log) = Audio::null(root.clone());
    let mut host = ScriptHost::start_with_audio(&mut scene, physics, root.clone(), audio);
    let mut time = Time::default();
    time.advance(1.0 / 60.0);
    host.update(&mut scene, &time, Input::default());
    let logs: Vec<String> = host.take_logs().into_iter().map(|(_, t)| t).collect();
    assert_eq!(
        logs,
        [
            "awake playing true Assets/Audio/Beep.wav",
            "after stop false",
            "after play true 0.25 1.5 true Assets/Audio/Other.ogg",
            "after pause false",
            "none true",
        ]
    );
    let played: Vec<PathBuf> = log.lock().unwrap().played.clone();
    let clips: Vec<PathBuf> = ["Beep.wav", "Other.ogg", "Shot.wav"]
        .iter()
        .map(|f| root.join("Assets/Audio").join(f))
        .collect();
    assert_eq!(played, clips, "play on awake, Play(), PlayOneShot()");
    let src = scene.world.get::<&crate::scene::AudioSource>(e).unwrap();
    assert!(
        src.looping && src.volume == 0.25,
        "settings are written to the component"
    );
    drop(src);
    assert_eq!(host.with_audio(|a| a.voice_count()), 2);
}

const ANIMATOR: &str = r#"
local A = { frames = 0 }
function A:Start()
    self.anim = self.gameObject:GetComponent("Animation")
    Debug.Log("auto", self.anim.isPlaying, self.anim.clip)
    self.anim.speed = 2
end
function A:Update()
    self.frames = self.frames + 1
    if self.frames == 10 then
        self.anim:Stop()
        Debug.Log("stopped", self.anim.isPlaying, self.anim.time == 0)
        Debug.Log("missing", self.anim:Play("Nope"))
        Debug.Log("play", self.anim:Play("Rise"), self.anim:IsPlaying("Rise"))
    end
end
function A:Peak() Debug.Log("event Peak") end
return A
"#;

#[test]
fn animation_component_lua_api_and_events() {
    use crate::animation::{AnimationClip, AnimationEvent, Property};
    let root = project(&[("A.lua", ANIMATOR)]);
    let mut spin = AnimationClip::default();
    spin.set_key("", Property::Rotation(1), 0.0, 0.0);
    spin.set_key("", Property::Rotation(1), 1.0, 90.0);
    spin.events.push(AnimationEvent {
        time: 0.1,
        function: "Peak".into(),
    });
    spin.save(&root.join("Assets/Anim/Spin.anim")).unwrap();
    let mut rise = AnimationClip {
        looping: false,
        ..Default::default()
    };
    rise.set_key("", Property::Position(1), 0.0, 0.0);
    rise.set_key("", Property::Position(1), 0.5, 3.0);
    rise.save(&root.join("Assets/Anim/Rise.anim")).unwrap();

    let mut scene = Scene::new("t");
    let e = scene.spawn("Dancer", None);
    scene.add(
        e,
        crate::scene::Animation {
            clip: Some("Assets/Anim/Spin.anim".into()),
            clips: vec!["Assets/Anim/Rise.anim".into()],
            ..Default::default()
        },
    );
    attach(&mut scene, e, "A.lua", &[]);
    let logs = run(&mut scene, root, 60, Input::default());
    let texts: Vec<&str> = logs.iter().map(|(_, t)| t.as_str()).collect();
    assert!(texts.contains(&"auto true Spin"), "{texts:?}");
    assert!(texts.contains(&"event Peak"), "{texts:?}");
    assert!(texts.contains(&"stopped false true"), "{texts:?}");
    assert!(texts.contains(&"missing false"), "{texts:?}");
    assert!(texts.contains(&"play true true"), "{texts:?}");
    assert!(
        logs.iter()
            .any(|(k, t)| *k == LogKind::Warning && t.contains("Nope")),
        "missing clip warns"
    );
    // Rise (0.5 s at speed 2) finished long ago and holds its last pose; Spin stopped mid-way.
    let t = scene.transform(e);
    assert!((t.position.y - 3.0).abs() < 1e-4, "{}", t.position.y);
    assert!(t.euler().y > 0.0 && t.euler().y < 90.0);
}

const SPARKS: &str = r#"
local Sparks = {}
function Sparks:Start()
    local ps = self.gameObject:GetComponent("ParticleSystem")
    Debug.Log("start", ps.isPlaying, ps.particleCount)
    ps:Stop()
    ps:Emit(5)
    Debug.Log("emit", ps.isPlaying, ps.isStopped, ps.particleCount)
    self.ps = ps
end
function Sparks:Update()
    if Time.frameCount == 3 then
        self.ps:Clear()
        self.ps:Play()
        Debug.Log("play", self.ps.isPlaying, self.ps.particleCount)
        self.ps:Pause()
        Debug.Log("pause", self.ps.isPlaying, self.ps.isPaused)
        Debug.Log("none", self.gameObject:GetComponent("AudioSource") == nil)
    end
end
return Sparks
"#;

#[test]
fn particle_system_api_controls_the_emitter() {
    use crate::particles::{MinMax, ParticleEmitter, ParticleSystem};
    let root = project(&[("Sparks.lua", SPARKS)]);
    let mut scene = Scene::new("t");
    let e = scene.spawn("Sparks", None);
    let mut ps = ParticleSystem::default();
    ps.main.start_lifetime = MinMax::constant(10.0);
    ps.emission.rate_over_time = MinMax::constant(0.0);
    scene.add(e, ps);
    attach(&mut scene, e, "Sparks.lua", &[]);
    let (audio, _) = Audio::null(root.clone());
    let settings = crate::settings::ProjectSettings::default();
    let mut rt = crate::runtime::Runtime::start_with_audio(&mut scene, root, &settings, audio);
    let mut time = Time::default();
    for _ in 0..4 {
        time.advance(1.0 / 60.0);
        rt.update(&mut scene, &time, Input::default());
    }
    let logs: Vec<String> = rt.take_logs().into_iter().map(|(_, t)| t).collect();
    assert_eq!(
        logs,
        [
            "start true 0",
            "emit false false 5",
            "play true 0",
            "pause false true",
            "none true",
        ]
    );
    let em = scene.world.get::<&ParticleEmitter>(e).unwrap();
    assert!(em.is_paused(), "paused emitter stays paused");
}

#[test]
fn inspector_attributes_are_read_from_the_class() {
    let src = r#"
local Orbiter = { radius = 3, speed = 45, label = "x", gap = true }
Orbiter._attributes = {
    radius = { Header("Orbit"), Range(10, 0.5), Tooltip("Metres from the centre") },
    speed = Range(-180, 180),
    label = { HideInInspector() },
    gap = { Space(), Space(4) },
    missing = { Header("Ignored") },
}
return Orbiter
"#;
    let info = super::inspect_script(src, "Assets/Scripts/Orbiter.lua").unwrap();
    let names: Vec<&str> = info.fields.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["radius", "speed", "label", "gap"]);
    let r = &info.attributes["radius"];
    assert_eq!(r.header.as_deref(), Some("Orbit"));
    assert_eq!(r.tooltip.as_deref(), Some("Metres from the centre"));
    assert_eq!(r.range, Some((0.5, 10.0)));
    assert_eq!(info.attributes["speed"].range, Some((-180.0, 180.0)));
    assert!(info.attributes["label"].hidden);
    assert_eq!(info.attributes["gap"].space, 12.0);
    // A script without attributes still inspects, and the functions run in games too.
    let plain = super::inspect_script("return { a = 1 }", "A.lua").unwrap();
    assert!(plain.attributes.is_empty());
    super::test_scripts(&[], "assert(Range(0, 1).attribute == 'Range')").unwrap();
}

/// `Achievements` store through the installed backend; `--#if` blocks and
/// `Application.HasDefine` follow the active defines.
#[test]
fn achievements_and_scripting_defines() {
    let root = project(&[(
        "Goals.lua",
        r#"
local Goals = {}
function Goals:Start()
    Debug.Log("new " .. tostring(Achievements.Unlock("FIRST_WIN")))
    Debug.Log("again " .. tostring(Achievements.Unlock("FIRST_WIN")))
    Debug.Log("has " .. tostring(Achievements.IsUnlocked("FIRST_WIN")))
    Achievements.Unlock("SECRET")
    Achievements.Clear("SECRET")
    Debug.Log("secret " .. tostring(Achievements.IsUnlocked("SECRET")))
--#if DEMO && !STEAM
    Debug.Log("demo build")
--#else
    Debug.Log("full build")
--#endif
    Debug.Log("define " .. tostring(Application.HasDefine("DEMO")))
end
return Goals
"#,
    )]);
    let file = root.join("achievements.json");
    crate::achievements::set_backend(Box::new(crate::achievements::LocalAchievements::open(
        &file,
    )));
    let _defines = crate::build_profile::DEFINES_TEST
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    crate::build_profile::set_active_defines(vec!["DEMO".into()]);
    let mut scene = Scene::default();
    let e = scene.spawn("Goals", None);
    attach(&mut scene, e, "Goals.lua", &[]);
    let logs: Vec<String> = run(&mut scene, root.clone(), 2, Input::default())
        .into_iter()
        .map(|(_, l)| l)
        .collect();
    crate::build_profile::set_active_defines(Vec::new());
    crate::achievements::reset_backend();
    for want in [
        "new true",
        "again false",
        "has true",
        "secret false",
        "demo build",
        "define true",
        "Achievement unlocked: FIRST_WIN",
    ] {
        assert!(logs.iter().any(|l| l == want), "{want}: {logs:?}");
    }
    assert!(!logs.iter().any(|l| l == "full build"), "{logs:?}");
    let saved = std::fs::read_to_string(&file).unwrap();
    assert!(
        saved.contains("FIRST_WIN") && !saved.contains("SECRET"),
        "{saved}"
    );
    std::fs::remove_dir_all(root).ok();
}

/// The editor reads a script's fields by running its top level (on every save, on the UI
/// thread): an endless loop there froze the editor for good, a runaway table filled memory.
#[test]
fn inspecting_a_script_stops_endless_top_level_loops_and_runaway_memory() {
    let start = std::time::Instant::now();
    let err = inspect_script("while true do end\nreturn {}", "Loop.lua").unwrap_err();
    assert!(err.contains("endless loop"), "{err}");
    assert!(start.elapsed() < std::time::Duration::from_secs(10));
    let err = inspect_script(
        "local t = {} while true do t[#t + 1] = string.rep('x', 1024) .. #t end return {}",
        "Grow.lua",
    )
    .unwrap_err();
    assert!(!err.is_empty());
    // Ordinary scripts still inspect.
    assert!(inspect_script("return { speed = 2 }", "Ok.lua").is_ok());
}

/// A `TransformGroup` reads and writes world positions and rotations of many objects as flat
/// lists: roots, objects under a parent and objects with a body alike.
#[test]
fn a_transform_group_moves_many_objects_at_once() {
    let mover = r#"
local M = {}
function M:Start()
    self.group = TransformGroup.new({ GameObject.Find("A"), GameObject.Find("Child") })
    Debug.Log("place", self.group:Add(GameObject.Find("Body").transform), self.group.count, #self.group)
    local p = self.group:GetPositions()
    Debug.Log("at", #p, p[1], p[2], p[3], p[4], p[5], p[6])
    for i = 1, #p, 3 do p[i + 1] = p[i + 1] + 10 end
    self.group:SetPositions(p)
    Debug.Log("same list", self.group:GetPositions(p) == p, p[5])
    self.group:LookAlong({ 1, 0, 0, 0, 0, 0, 0, 0, -1 })
    local r = self.group:GetRotations()
    Debug.Log("rotations", #r, string.format("%.3f %.3f", math.abs(r[2]), math.abs(r[4])))
    r[5], r[6], r[7], r[8] = 0, 2, 0, 0
    self.group:SetRotations(r)
    -- Not numbers, not finite, too short: those objects stay.
    self.group:SetPositions({ 0 / 0, 0, 0, "x", 0, 0 })
    Debug.Log("get", self.group:Get(1).name, self.group:Get(4), self.group:Get(0))
end
return M
"#;
    let root = project(&[("M.lua", mover)]);
    let mut scene = Scene::new("t");
    let a = scene.spawn("A", None);
    scene.set_transform(a, Transform::from_position(Vec3::new(1.0, 2.0, 3.0)));
    let parent = scene.spawn("Parent", None);
    scene.set_transform(parent, Transform::from_position(Vec3::new(100.0, 0.0, 0.0)));
    let child = scene.spawn("Child", Some(parent));
    scene.set_transform(child, Transform::from_position(Vec3::new(5.0, 0.0, 0.0)));
    let body = scene.spawn("Body", None);
    scene.add(body, BoxCollider::default());
    scene.add(
        body,
        Rigidbody {
            use_gravity: false,
            ..Default::default()
        },
    );
    let m = scene.spawn("M", None);
    attach(&mut scene, m, "M.lua", &[]);
    let logs = run(&mut scene, root, 3, Input::default());
    let has = |t: &str| logs.iter().any(|(_, l)| l == t);
    assert!(
        logs.iter().all(|(k, _)| *k != LogKind::Error),
        "no errors: {logs:?}"
    );
    assert!(has("place 3 3 3"), "{logs:?}");
    assert!(has("at 9 1 2 3 105 0 0"), "{logs:?}");
    assert!(has("same list true 10"), "{logs:?}");
    assert!(has("rotations 12 0.707 0.707"), "{logs:?}");
    assert!(has("get A nil nil"), "{logs:?}");

    assert_eq!(scene.world_position(a), Vec3::new(1.0, 12.0, 3.0));
    assert_eq!(scene.world_position(child), Vec3::new(105.0, 10.0, 0.0));
    assert_eq!(scene.transform(child).position, Vec3::new(5.0, 10.0, 0.0));
    let facing = |e| scene.world_rotation(e) * Vec3::Z;
    assert!(facing(a).abs_diff_eq(Vec3::X, 1e-5), "{}", facing(a));
    assert!(
        facing(child).abs_diff_eq(Vec3::NEG_Z, 1e-5),
        "set as a quaternion, normalized"
    );
    assert!(facing(body).abs_diff_eq(Vec3::NEG_Z, 1e-5));
    let y = scene.world_position(body).y;
    assert!(
        (y - 10.0).abs() < 1e-3,
        "the body went along and did not snap back (y = {y})"
    );
}

/// Destroyed objects keep their place in a group until `Prune`, which says which places the
/// last objects moved into.
#[test]
fn a_transform_group_keeps_places_until_pruned() {
    let keeper = r#"
local K = { frame = 0 }
function K:Start()
    self.group = TransformGroup.new()
    for _, n in ipairs({ "A", "B", "C", "D", "E" }) do self.group:Add(GameObject.Find(n)) end
    self.names = { "A", "B", "C", "D", "E" }
    Destroy(GameObject.Find("B"))
    Destroy(GameObject.Find("E"))
end
function K:Update()
    self.frame = self.frame + 1
    if self.frame ~= 2 then return end
    local p = self.group:GetPositions({ 7, 7, 7, 7, 7, 7 })
    Debug.Log("dead left alone", p[4], p[5], p[6], p[7], #p)
    for i = 1, 15 do p[i] = 50 end
    self.group:SetPositions(p)
    Debug.Log("dead is nil", self.group:Get(2))
    local freed = self.group:Prune()
    for _, i in ipairs(freed) do
        self.names[i] = self.names[#self.names]
        self.names[#self.names] = nil
    end
    local now = {}
    for i = 1, self.group.count do now[i] = self.group:Get(i).name end
    Debug.Log("freed", table.concat(freed, ","), table.concat(now, ","), table.concat(self.names, ","))
    self.group:RemoveAt(1)
    Debug.Log("after RemoveAt", self.group.count, self.group:Get(1).name, pcall(self.group.RemoveAt, self.group, 3))
    Debug.Log("not an object", pcall(self.group.Add, self.group, 5))
    self.group:Clear()
    Debug.Log("cleared", self.group.count, #self.group:GetPositions())
end
return K
"#;
    let root = project(&[("K.lua", keeper)]);
    let mut scene = Scene::new("t");
    for (i, name) in ["A", "B", "C", "D", "E"].into_iter().enumerate() {
        let e = scene.spawn(name, None);
        scene.set_transform(e, Transform::from_position(Vec3::splat(i as f32)));
    }
    let k = scene.spawn("K", None);
    attach(&mut scene, k, "K.lua", &[]);
    let logs = run(&mut scene, root, 4, Input::default());
    let has = |t: &str| logs.iter().any(|(_, l)| l.starts_with(t));
    assert!(
        logs.iter().all(|(k, _)| *k != LogKind::Error),
        "no errors: {logs:?}"
    );
    assert!(has("dead left alone 7 7 7 2 12"), "{logs:?}");
    assert!(has("dead is nil nil"), "{logs:?}");
    assert!(has("freed 5,2 A,D,C A,D,C"), "{logs:?}");
    assert!(has("after RemoveAt 2 C false"), "{logs:?}");
    assert!(has("not an object false"), "{logs:?}");
    assert!(has("cleared 0 0"), "{logs:?}");
    let a = scene.find_by_name("A").unwrap();
    assert_eq!(scene.world_position(a), Vec3::splat(50.0));
}
