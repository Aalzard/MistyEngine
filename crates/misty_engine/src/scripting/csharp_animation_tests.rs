//! C# animation API (`csharp_animation.rs`): Animator speed, layers, state info, root motion,
//! `OnAnimatorMove`, target matching, the Animation component, and animation events calling C#
//! methods by name. Skipped (with a note) when no .NET SDK is installed.

use std::path::{Path, PathBuf};

use glam::Vec3;

use super::*;
use crate::animation::controller::*;
use crate::animation::{AnimationClip, AnimationEvent, Property, TangentMode};
use crate::physics::Physics;
use crate::scene::{Animation, Animator, ScriptRef};

fn no_dotnet() -> bool {
    if csharp::dotnet_available() {
        return false;
    }
    eprintln!("no .NET runtime installed: C# test skipped");
    true
}

/// A project with `T.cs`, clips Idle (y = 0), Up (y = 2, with event `Peak` at 0.1 s), Wave (x
/// scale 3), Walk (2 m/s forwards) and `A.controller`: Base Layer Idle → Up on trigger Jump, an
/// Upper layer (weight 0) playing Wave tagged Greeting.
fn project(cs: &str) -> PathBuf {
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("misty_cs_anim_{n}"));
    std::fs::create_dir_all(root.join("Assets/Scripts")).unwrap();
    std::fs::write(root.join("Assets/Scripts/T.cs"), cs).unwrap();
    for (name, y) in [("Idle", 0.0), ("Up", 2.0)] {
        let mut c = AnimationClip::default();
        c.set_key("", Property::Position(1), 0.0, y);
        c.set_key("", Property::Position(1), 1.0, y);
        if name == "Up" {
            c.events.push(AnimationEvent {
                time: 0.1,
                function: "Peak".into(),
            });
        }
        c.save(&root.join(format!("Assets/{name}.anim"))).unwrap();
    }
    let mut wave = AnimationClip::default();
    wave.set_key("", Property::Scale(0), 0.0, 3.0);
    wave.set_key("", Property::Scale(0), 1.0, 3.0);
    wave.save(&root.join("Assets/Wave.anim")).unwrap();
    let mut walk = AnimationClip::default();
    walk.set_key("", Property::Position(2), 0.0, 0.0);
    walk.set_key("", Property::Position(2), 1.0, 2.0);
    for i in 0..2 {
        walk.curves[0].keys.set_tangent(i, TangentMode::Linear);
    }
    walk.save(&root.join("Assets/Walk.anim")).unwrap();
    // For the Animation component: Spin (y rotation, event `Spun`), Rise (one-shot, y to 3).
    let mut spin = AnimationClip::default();
    spin.set_key("", Property::Rotation(1), 0.0, 0.0);
    spin.set_key("", Property::Rotation(1), 1.0, 90.0);
    spin.events.push(AnimationEvent {
        time: 0.1,
        function: "Spun".into(),
    });
    spin.save(&root.join("Assets/Spin.anim")).unwrap();
    let mut rise = AnimationClip {
        looping: false,
        ..Default::default()
    };
    rise.set_key("", Property::Position(1), 0.0, 0.0);
    rise.set_key("", Property::Position(1), 0.5, 3.0);
    rise.save(&root.join("Assets/Rise.anim")).unwrap();

    let state = |n: &str| State {
        name: n.into(),
        motion: Some(format!("Assets/{n}.anim")),
        ..Default::default()
    };
    let ctrl = AnimatorController {
        parameters: ["Jump:Trigger", "Speed:Float"]
            .iter()
            .map(|s| {
                let (n, k) = s.split_once(':').unwrap();
                Parameter {
                    name: n.into(),
                    kind: ParamKind::ALL.into_iter().find(|x| x.label() == k).unwrap(),
                    default: 0.0,
                }
            })
            .collect(),
        base: StateMachine {
            states: vec![state("Idle"), state("Up"), state("Walk")],
            default_state: Some("Idle".into()),
            transitions: vec![Transition {
                has_exit_time: false,
                duration: 0.0,
                conditions: vec![Condition {
                    parameter: "Jump".into(),
                    mode: ConditionMode::If,
                    threshold: 0.0,
                }],
                ..Transition::new(Node::state("Idle"), Node::state("Up"))
            }],
            ..Default::default()
        },
        layers: vec![Layer {
            name: "Upper".into(),
            weight: 0.0,
            machine: StateMachine {
                states: vec![State {
                    tag: "Greeting".into(),
                    ..state("Wave")
                }],
                default_state: Some("Wave".into()),
                ..Default::default()
            },
            ..Default::default()
        }],
        ..Default::default()
    };
    ctrl.save(&root.join("Assets/A.controller")).unwrap();
    root
}

/// Run `frames` frames of a "Hero" with the Animator (or, with `animation`, an Animation
/// component playing Spin with Rise as a second clip) and `T.cs`. The scene and every log
/// line; fails on errors.
fn run(cs: &str, frames: usize, animation: bool) -> (Scene, Vec<String>) {
    let root = project(cs);
    let mut scene = Scene::new("t");
    let e = scene.spawn("Hero", None);
    if animation {
        scene.add(
            e,
            Animation {
                clip: Some("Assets/Spin.anim".into()),
                clips: vec!["Assets/Rise.anim".into()],
                ..Default::default()
            },
        );
    } else {
        scene.add(
            e,
            Animator {
                controller: Some("Assets/A.controller".into()),
                ..Default::default()
            },
        );
    }
    scene.add(
        e,
        Scripts {
            list: vec![ScriptRef {
                path: "Assets/Scripts/T.cs".into(),
                ..Default::default()
            }],
        },
    );
    let logs = run_scene(&mut scene, &root, frames);
    (scene, logs)
}

fn run_scene(scene: &mut Scene, root: &Path, frames: usize) -> Vec<String> {
    let physics = Physics::build(scene, Vec3::ZERO);
    let mut host = ScriptHost::start(scene, physics, root.to_path_buf());
    let mut time = Time::default();
    for _ in 0..frames {
        time.advance(1.0 / 60.0);
        host.update(scene, &time, Input::default());
    }
    host.shutdown(scene);
    let logs = host.take_logs();
    let errors: Vec<_> = logs.iter().filter(|(k, _)| *k == LogKind::Error).collect();
    assert!(errors.is_empty(), "errors: {errors:#?}");
    logs.into_iter().map(|(_, t)| t).collect()
}

#[test]
fn csharp_animator_speed_layers_state_info_and_events() {
    if no_dotnet() {
        return;
    }
    let cs = r#"
using Misty;
public class T : MonoBehaviour
{
    Animator a; int n;
    void Start()
    {
        a = GetComponent<Animator>();
        a.speed = 2f;
        Debug.Log($"speed {a.speed:F1} {a.enabled} {a.applyRootMotion} {GetComponent<Animation>() == null}");
        a.speed = 1f;
        Debug.Log($"layers {a.layerCount} {a.GetLayerName(1)} {a.GetLayerIndex("Upper")} {a.GetLayerIndex("Nope")} {a.GetLayerWeight(1):F1}");
        var w = a.GetCurrentAnimatorStateInfo(1);
        Debug.Log($"wave {w.name} {w.fullPath} {w.IsName("Upper.Wave")} {w.IsTag("Greeting")} {w.IsTag("Other")} {w.loop}");
        a.SetLayerWeight(1, 0.5f);
        a.SetLayerWeight(0, 0.2f);
        Debug.Log($"weights {a.GetLayerWeight(1):F1} {a.GetLayerWeight(0):F1}");
        try { a.GetCurrentAnimatorStateInfo(2); Debug.Log("no throw"); }
        catch (System.ArgumentOutOfRangeException) { Debug.Log("bad layer throws"); }
        Debug.Log($"hash {Animator.StringToHash("Idle")}");
    }
    void Update()
    {
        n++;
        if (n == 2) a.SetTrigger("Jump");
        if (n == 4)
        {
            var info = a.GetCurrentAnimatorStateInfo(0);
            Debug.Log($"up {info.IsName("Up")} {info.IsName("Base Layer.Up")} {info.IsName("Idle")} {a.IsPlaying("Up")} {a.IsInTransition(0)} {info.normalizedTime:F3} {info.length:F1} {info.shortNameHash == Animator.StringToHash("Up")}");
        }
    }
    void Peak() { Debug.Log("event Peak"); }
}
"#;
    let (scene, logs) = run(cs, 12, false);
    assert!(
        logs.contains(&"speed 2.0 True False True".into()),
        "{logs:#?}"
    );
    assert!(
        logs.contains(&"layers 2 Upper 1 -1 0.0".into()),
        "{logs:#?}"
    );
    assert!(
        logs.contains(&"wave Wave Upper.Wave True True False True".into()),
        "{logs:#?}"
    );
    assert!(
        logs.contains(&"weights 0.5 1.0".into()),
        "base layer stays at 1: {logs:#?}"
    );
    assert!(logs.contains(&"bad layer throws".into()), "{logs:#?}");
    // CRC-32, like the reference engine's Animator.StringToHash.
    assert!(logs.contains(&"hash 2081823275".into()), "{logs:#?}");
    // Entered Up on frame 2 at 0, then advanced one frame of a 1 s clip.
    assert!(
        logs.contains(&"up True True False True False 0.017 1.0 True".into()),
        "{logs:#?}"
    );
    // The Up clip's event at 0.1 s called the C# method by name, once.
    assert_eq!(
        logs.iter().filter(|l| *l == "event Peak").count(),
        1,
        "{logs:#?}"
    );
    let e = scene.find_by_name("Hero").unwrap();
    assert_eq!(scene.transform(e).position.y, 2.0);
}

#[test]
fn csharp_damped_float_cross_fade_and_next_state() {
    if no_dotnet() {
        return;
    }
    let cs = r#"
using Misty;
public class T : MonoBehaviour
{
    void Start()
    {
        var a = GetComponent<Animator>();
        a.SetFloat("Speed", 1f, 0.1f, 0.1f);
        float x = a.GetFloat("Speed");
        a.SetFloat("Speed", 1f, 0.1f, 0.1f);
        Debug.Log($"damped {x:F2} {a.GetFloat("Speed"):F2}");
        a.Play("Up", 0);
        a.CrossFadeInFixedTime("Wave", 0.5f, 1, 0.25f);
        var next = a.GetNextAnimatorStateInfo(1);
        Debug.Log($"fade {a.IsInTransition(1)} {a.IsInTransition(0)} {next.IsName("Wave")} {next.IsTag("Greeting")} '{a.GetNextAnimatorStateInfo(0).name}'");
    }
}
"#;
    let (_, logs) = run(cs, 1, false);
    assert!(logs.contains(&"damped 0.50 0.75".into()), "{logs:#?}");
    assert!(
        logs.contains(&"fade True False True True ''".into()),
        "{logs:#?}"
    );
}

#[test]
fn csharp_on_animator_move_and_builtin_root_motion() {
    if no_dotnet() {
        return;
    }
    let cs = r#"
using Misty;
public class T : MonoBehaviour
{
    Animator a; float sum; bool done; int n;
    void Start() { a = GetComponent<Animator>(); a.Play("Walk"); }
    void OnAnimatorMove()
    {
        sum += a.deltaPosition.z;
        if (sum > 0.49f && !done)
        {
            done = true;
            Debug.Log($"move {sum:F2} {a.applyRootMotion} {a.velocity.z:F1} {a.deltaRotation.w:F1}");
        }
        a.ApplyBuiltinRootMotion();
    }
    void Update()
    {
        n++;
        if (n == 3)
        {
            Debug.Log($"matching {a.isMatchingTarget}");
            a.MatchTarget(new Vector3(0, 0, 5), Quaternion.identity, AvatarTarget.Root,
                new MatchTargetWeightMask(new Vector3(0, 0, 1), 0f), 0.9f, 1f);
            Debug.Log($"matching {a.isMatchingTarget}");
            a.InterruptMatchTarget(false);
            Debug.Log($"matching {a.isMatchingTarget}");
            try { a.MatchTarget(Vector3.zero, Quaternion.identity, AvatarTarget.LeftHand, new MatchTargetWeightMask(Vector3.one, 1f), 0f); }
            catch (System.NotSupportedException) { Debug.Log("left hand not supported"); }
        }
    }
}
"#;
    let (scene, logs) = run(cs, 40, false);
    assert!(
        logs.contains(&"move 0.50 False 2.0 1.0".into()),
        "{logs:#?}"
    );
    assert_eq!(
        logs.iter()
            .filter(|l| l.starts_with("matching"))
            .collect::<Vec<_>>(),
        ["matching False", "matching True", "matching False"],
        "{logs:#?}"
    );
    assert!(
        logs.contains(&"left hand not supported".into()),
        "{logs:#?}"
    );
    // ApplyBuiltinRootMotion moved it: 39 moving frames at 2 m/s.
    let e = scene.find_by_name("Hero").unwrap();
    let z = scene.transform(e).position.z;
    assert!((z - 1.3).abs() < 0.05, "{z}");
}

#[test]
fn csharp_animation_component_and_its_events() {
    if no_dotnet() {
        return;
    }
    let cs = r#"
using Misty;
public class T : MonoBehaviour
{
    Animation anim; int frames;
    void Start()
    {
        anim = GetComponent<Animation>();
        Debug.Log($"auto {anim.isPlaying} {anim.clip} {anim.enabled} {GetComponent<Animator>() == null}");
        anim.speed = 2f;
        Debug.Log($"speed {anim.speed:F1}");
    }
    void Update()
    {
        frames++;
        if (frames == 10)
        {
            anim.Stop();
            Debug.Log($"stopped {anim.isPlaying} {anim.time == 0} {anim.clip == null}");
            Debug.Log($"missing {anim.Play("Nope")}");
            Debug.Log($"play {anim.Play("Rise")} {anim.IsPlaying("Rise")} {anim.IsPlaying("Spin")} {anim.clip}");
        }
    }
    void Spun() { Debug.Log("event Spun"); }
}
"#;
    let (scene, logs) = run(cs, 60, true);
    assert!(
        logs.contains(&"auto True Spin True True".into()),
        "{logs:#?}"
    );
    assert!(logs.contains(&"speed 2.0".into()), "{logs:#?}");
    assert!(logs.contains(&"event Spun".into()), "{logs:#?}");
    assert!(logs.contains(&"missing False".into()), "{logs:#?}");
    assert!(
        logs.contains(&"play True True False Rise".into()),
        "{logs:#?}"
    );
    assert!(
        logs.iter().any(|l| l.starts_with("stopped False True")),
        "{logs:#?}"
    );
    let e = scene.find_by_name("Hero").unwrap();
    assert!((scene.transform(e).position.y - 3.0).abs() < 1e-4);
}

#[test]
fn csharp_parameters_hashes_and_state_hashes() {
    if no_dotnet() {
        return;
    }
    let cs = r#"
using Misty;
public class T : MonoBehaviour
{
    static readonly int Speed = Animator.StringToHash("Speed");
    static readonly int Jump = Animator.StringToHash("Jump");
    void Start()
    {
        var a = GetComponent<Animator>();
        var ps = a.parameters;
        Debug.Log($"params {a.parameterCount} {ps[0].name} {ps[0].type} {ps[1].name} {ps[1].type} {a.GetParameter(1).nameHash == Speed}");
        a.SetFloat(Speed, 0.25f);
        Debug.Log($"speed {a.GetFloat(Speed):F2} {a.GetFloat("Speed"):F2}");
        Debug.Log($"has {a.HasState(0, Animator.StringToHash("Up"))} {a.HasState(0, Animator.StringToHash("Base Layer.Walk"))} {a.HasState(0, Animator.StringToHash("Wave"))} {a.HasState(1, Animator.StringToHash("Upper.Wave"))}");
        a.Play(Animator.StringToHash("Up"), 0);
        Debug.Log($"play {a.IsPlaying("Up")}");
        a.CrossFadeInFixedTime(Animator.StringToHash("Idle"), 1f, 0);
        var t = a.GetAnimatorTransitionInfo(0);
        Debug.Log($"fade {a.IsInTransition(0)} {t.normalizedTime:F2} {t.fullPathHash == Animator.StringToHash("Base Layer.Idle")} {a.GetAnimatorTransitionInfo(1).normalizedTime:F2}");
        a.SetTrigger(Jump);
        a.ResetTrigger(Jump);
        a.SetFloat(Animator.StringToHash("Nope"), 1f);
    }
}
"#;
    let (_, logs) = run(cs, 1, false);
    assert!(
        logs.contains(&"params 2 Jump Trigger Speed Float True".into()),
        "{logs:#?}"
    );
    assert!(logs.contains(&"speed 0.25 0.25".into()), "{logs:#?}");
    assert!(
        logs.contains(&"has True True False True".into()),
        "{logs:#?}"
    );
    assert!(logs.contains(&"play True".into()), "{logs:#?}");
    assert!(
        logs.contains(&"fade True 0.00 True 0.00".into()),
        "{logs:#?}"
    );
    // An unknown hash warns like an unknown name.
    assert!(
        logs.iter().any(|l| l.contains("does not exist")),
        "{logs:#?}"
    );
}

#[test]
fn lua_parameters_and_has_state() {
    let src = r#"
local T = {}
function T:Start()
    local a = self.gameObject:GetComponent("Animator")
    local p = a.parameters
    print(a.parameterCount, p[1].name, p[1].type, p[2].name, p[2].type, p[2].default)
    print(tostring(a:HasState(0, "Up")), tostring(a:HasState(0, "Base Layer.Walk")),
        tostring(a:HasState(0, "Wave")), tostring(a:HasState(1, "Upper.Wave")))
end
return T
"#;
    let root = project("public class T : Misty.MonoBehaviour {}");
    std::fs::remove_file(root.join("Assets/Scripts/T.cs")).unwrap();
    std::fs::write(root.join("Assets/Scripts/T.lua"), src).unwrap();
    let mut scene = Scene::new("t");
    let e = scene.spawn("Hero", None);
    scene.add(
        e,
        Animator {
            controller: Some("Assets/A.controller".into()),
            ..Default::default()
        },
    );
    scene.add(
        e,
        Scripts {
            list: vec![ScriptRef {
                path: "Assets/Scripts/T.lua".into(),
                ..Default::default()
            }],
        },
    );
    let logs = run_scene(&mut scene, &root, 1);
    assert_eq!(
        logs,
        ["2 Jump Trigger Speed Float 0", "true true false true"]
    );
}
