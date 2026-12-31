//! C# Physics Materials on colliders (GitHub issue #31: per-surface step sounds) and Audio
//! Clips by path (issue #32: `AudioSource.PlayClipAtPoint`, `clip`, `AudioClip`,
//! `Resources.LoadAudioClip`). Skipped (with a note) when no .NET SDK is installed.

use std::path::PathBuf;

use glam::Vec3;

use crate::audio::Audio;
use crate::physics::material::{Combine, PhysicsMaterial};
use crate::runtime::{Runtime, Time};
use crate::scene::{
    AudioSource, BoxCollider, Scene, ScriptRef, Scripts, SphereCollider, Transform,
};
use crate::scripting::{Input, LogKind, csharp};
use crate::settings::ProjectSettings;

fn no_dotnet() -> bool {
    if csharp::dotnet_available() {
        return false;
    }
    eprintln!("no .NET runtime installed: C# test skipped");
    true
}

/// A project with `Assets/Scripts/T.cs`, Grass and Metal Physics Materials and three quarter-
/// second WAV clips (Step1, Step2, Music).
fn project(name: &str, cs: &str) -> PathBuf {
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("misty_cs_assets_{name}_{n}"));
    std::fs::create_dir_all(root.join("Assets/Scripts")).unwrap();
    std::fs::create_dir_all(root.join("Assets/Audio")).unwrap();
    std::fs::write(root.join("Assets/Scripts/T.cs"), cs).unwrap();
    PhysicsMaterial {
        dynamic_friction: 0.8,
        static_friction: 0.9,
        bounciness: 0.1,
        friction_combine: Combine::Maximum,
        bounce_combine: Combine::Minimum,
    }
    .save(&root.join("Assets/Physics/Grass.physicmat"))
    .unwrap();
    PhysicsMaterial {
        dynamic_friction: 0.2,
        static_friction: 0.25,
        bounciness: 0.4,
        ..Default::default()
    }
    .save(&root.join("Assets/Physics/Metal.physicmat"))
    .unwrap();
    for clip in ["Step1", "Step2", "Music"] {
        let wav = crate::audio::wav::sine_beep(440.0, 0.25, 22_050);
        std::fs::write(root.join(format!("Assets/Audio/{clip}.wav")), wav).unwrap();
    }
    root
}

fn script() -> Scripts {
    Scripts {
        list: vec![ScriptRef {
            path: "Assets/Scripts/T.cs".into(),
            ..Default::default()
        }],
    }
}

/// Run `frames` frames with a null sound device; the Info lines, and the device's log. Fails
/// on errors.
fn run(
    scene: &mut Scene,
    root: &std::path::Path,
    frames: usize,
) -> (
    Vec<String>,
    std::sync::Arc<std::sync::Mutex<crate::audio::NullLog>>,
) {
    let _root = crate::assets::scoped_root(root);
    let (audio, log) = Audio::null(root.to_path_buf());
    let mut rt = Runtime::start_with_audio(
        scene,
        root.to_path_buf(),
        &ProjectSettings::default(),
        audio,
    );
    let mut time = Time::default();
    let mut logs = Vec::new();
    for _ in 0..frames {
        time.advance(1.0 / 60.0);
        rt.update(scene, &time, Input::default());
        logs.extend(rt.take_logs());
    }
    rt.shutdown(scene);
    logs.extend(rt.take_logs());
    let errors: Vec<_> = logs.iter().filter(|(k, _)| *k == LogKind::Error).collect();
    assert!(errors.is_empty(), "errors: {errors:#?}");
    let info = logs
        .into_iter()
        .filter(|(k, _)| *k == LogKind::Info)
        .map(|(_, t)| t)
        .collect();
    (info, log)
}

#[test]
fn csharp_reads_and_sets_collider_physics_materials() {
    if no_dotnet() {
        return;
    }
    let cs = r#"
using Misty;
public class T : MonoBehaviour
{
    int frame;
    void Update()
    {
        if (++frame != 2) return;
        var ground = GameObject.Find("Ground").GetComponent<Collider>();
        var m = ground.sharedPhysicMaterial;
        Debug.Log($"grass {m.name} {m.dynamicFriction:F2} {m.staticFriction:F2} {m.bounciness:F2} {m.frictionCombine} {m.bounceCombine} {m.path}");
        Debug.Log($"plain {GameObject.Find("Ball").GetComponent<Collider>().sharedPhysicMaterial == null}");
        bool hit = Physics.Raycast(new Vector3(0, 5, 0), Vector3.down, out RaycastHit h, 20f);
        Debug.Log($"hit {hit} {h.collider.sharedPhysicMaterial.name} {h.collider.sharedPhysicMaterial == m}");
        var metal = Resources.LoadPhysicMaterial("Physics/Metal.physicmat");
        Debug.Log($"load {metal.path} {metal.bounciness:F2} {Resources.Load<PhysicMaterial>("Assets/Nope.physicmat") == null} {Resources.LoadPhysicMaterial("Assets/Audio/Step1.wav") == null}");
        ground.sharedPhysicMaterial = metal;
        Debug.Log($"now {ground.sharedMaterial.name} {ground.sharedPhysicMaterial == metal}");
        var ball = GameObject.Find("Ball").GetComponent<Collider>();
        ball.sharedMaterial = m;
        ball.sharedPhysicMaterial = null;
        Debug.Log($"cleared {ball.sharedPhysicMaterial == null}");
        try { var x = GameObject.Find("Empty").GetComponent<Transform>(); Debug.Log($"no collider {x.GetComponent<Collider>() == null}"); }
        catch (System.Exception e) { Debug.Log("threw " + e.GetType().Name); }
    }
}
"#;
    let root = project("physmat", cs);
    let mut scene = Scene::new("t");
    let ground = scene.spawn("Ground", None);
    scene.add(
        ground,
        BoxCollider {
            size: Vec3::new(10.0, 1.0, 10.0),
            material: Some("Assets/Physics/Grass.physicmat".into()),
            ..Default::default()
        },
    );
    let ball = scene.spawn("Ball", None);
    scene.world.get::<&mut Transform>(ball).unwrap().position = Vec3::new(20.0, 0.0, 0.0);
    scene.add(ball, SphereCollider::default());
    scene.spawn("Empty", None);
    let t = scene.spawn("Tester", None);
    scene.add(t, script());
    let (logs, _) = run(&mut scene, &root, 4);
    assert_eq!(
        logs,
        [
            "grass Grass 0.80 0.90 0.10 Maximum Minimum Assets/Physics/Grass.physicmat",
            "plain True",
            "hit True Grass True",
            "load Assets/Physics/Metal.physicmat 0.40 True True",
            "now Metal True",
            "cleared True",
            "no collider True",
        ]
    );
    assert_eq!(
        scene
            .world
            .get::<&BoxCollider>(ground)
            .unwrap()
            .material
            .as_deref(),
        Some("Assets/Physics/Metal.physicmat")
    );
    assert_eq!(
        scene.world.get::<&SphereCollider>(ball).unwrap().material,
        None
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn csharp_plays_clips_by_path_and_switches_a_sources_clip() {
    if no_dotnet() {
        return;
    }
    let cs = r#"
using Misty;
public class T : MonoBehaviour
{
    void Start()
    {
        var src = GetComponent<AudioSource>();
        Debug.Log($"clip {src.clip.name} {src.clip.path} {src.clip.length:F2}");
        var steps = new[] { Resources.LoadAudioClip("Assets/Audio/Step1.wav"), Resources.Load<AudioClip>("Audio/Step2.wav") };
        Debug.Log($"load {steps[0].name} {steps[1].path} {Resources.LoadAudioClip("Assets/Audio/Nope.wav") == null} {Resources.LoadAudioClip("Assets/Scripts/T.cs") == null} {steps[0] == new AudioClip("Assets/Audio/Step1.wav")} {steps[0] == steps[1]}");
        Debug.Log($"length {new AudioClip("Assets/Audio/Nope.wav").length:F2}");
        Debug.Log($"point {AudioSource.PlayClipAtPoint("Assets/Audio/Step1.wav", new Vector3(1, 2, 3), 0.5f, 1.2f)} {AudioSource.PlayClipAtPoint(steps[1], Vector3.zero)}");
        Debug.Log($"shot {src.PlayOneShot(steps[1], 0.5f)}");
        src.clip = steps[0];
        Debug.Log($"set {src.clip.name}");
        src.clip = null;
        Debug.Log($"none {src.clip == null}");
        src.clip = Resources.LoadAudioClip("Assets/Audio/Music.wav");
        src.loop = true;
        src.Play();
        Debug.Log($"playing {src.isPlaying} {src.clip}");
    }
}
"#;
    let root = project("audio", cs);
    let mut scene = Scene::default_3d("t");
    let e = scene.spawn("Speaker", None);
    scene.add(
        e,
        AudioSource {
            clip: Some("Assets/Audio/Step2.wav".into()),
            play_on_awake: false,
            ..Default::default()
        },
    );
    scene.add(e, script());
    let (logs, log) = run(&mut scene, &root, 3);
    assert_eq!(
        logs,
        [
            "clip Step2 Assets/Audio/Step2.wav 0.25",
            "load Step1 Assets/Audio/Step2.wav True True True False",
            "length 0.00",
            "point True True",
            "shot True",
            "set Step1",
            "none True",
            "playing True Music",
        ]
    );
    assert_eq!(
        scene.world.get::<&AudioSource>(e).unwrap().clip.as_deref(),
        Some("Assets/Audio/Music.wav")
    );
    let log = log.lock().unwrap();
    let played: Vec<String> = log
        .played
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        played,
        ["Step1.wav", "Step2.wav", "Step2.wav", "Music.wav"],
        "two PlayClipAtPoint, a PlayOneShot, then Play"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// `Application.SendToEditor` from C#: every kind of value, and text that needs escapes.
#[test]
fn csharp_sends_messages_to_the_editor() {
    if no_dotnet() {
        return;
    }
    let cs = r#"
using Misty;
public class T : MonoBehaviour
{
    void Start()
    {
        Application.SendToEditor("say \"hi\"", 3, 2.5f, true, null, "a\\b\n\u00e9\U0001F600", new Vector3(1, 2, 3), new Color(1, 0, 0.5f, 1));
        Application.SendToEditor("empty");
        try { Application.SendToEditor("bad", gameObject); }
        catch (System.ArgumentException) { Debug.Log("refused"); }
    }
}
"#;
    // As the editor does at Play.
    let _defines = crate::build_profile::DEFINES_TEST
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    crate::build_profile::set_active_defines(vec!["MISTY_EDITOR".into()]);
    let root = project("to_editor", cs);
    let _root = crate::assets::scoped_root(&root);
    let mut scene = Scene::new("t");
    let e = scene.spawn("S", None);
    scene.add(e, script());
    let (audio, _) = Audio::null(root.clone());
    let mut rt =
        Runtime::start_with_audio(&mut scene, root.clone(), &ProjectSettings::default(), audio);
    let mut time = Time::default();
    time.advance(1.0 / 60.0);
    rt.update(&mut scene, &time, Input::default());
    let logs = rt.take_logs();
    let sent = rt.take_editor_messages();
    rt.shutdown(&mut scene);
    crate::build_profile::set_active_defines(Vec::new());
    assert!(logs.iter().any(|(_, t)| t == "refused"), "{logs:?}");
    assert_eq!(sent.len(), 2, "{logs:?}");
    assert_eq!(sent[0].name, "say \"hi\"");
    assert_eq!(
        serde_json::Value::Array(sent[0].values.clone()),
        serde_json::json!([
            3, 2.5, true, null, "a\\b\né😀",
            {"type": "Vector3", "x": 1, "y": 2, "z": 3},
            {"type": "Color", "r": 1, "g": 0, "b": 0.5, "a": 1}
        ])
    );
    assert!(sent[1].name == "empty" && sent[1].values.is_empty());
    let _ = std::fs::remove_dir_all(root);
}
