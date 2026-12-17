//! Every target the bug finder hunts in. Each test is one family of inputs a shipped game reads.

use super::*;
use crate::network::protocol::Msg;
use crate::network::value::{NetValue, Reader};

pub(super) fn project() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../SampleProject/Assets")
}

fn read(rel: &str) -> Vec<u8> {
    std::fs::read(project().join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

fn read_text(rel: &str) -> String {
    String::from_utf8(read(rel)).expect("utf-8")
}

fn json(rel: &str) -> Value {
    serde_json::from_slice(&read(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

/// Messages a peer sends: a panic in here lets any player crash the host.
#[test]
fn network_messages_never_panic() {
    let mut hunt = Hunt::new();
    let seeds: Vec<Vec<u8>> = [
        Msg::Hello {
            version: 3,
            payload: "player".into(),
        },
        Msg::Welcome {
            client_id: 7,
            scene: Some("Scenes/Net.scene".into()),
            tick_rate: 30,
        },
        Msg::Denied {
            reason: "full".into(),
        },
        Msg::SceneReady,
        Msg::LoadScene {
            path: "a.scene".into(),
        },
        Msg::SyncDone,
        Msg::Despawn {
            id: 4,
            destroy: true,
        },
        Msg::Ownership { id: 4, owner: 2 },
        Msg::Rpc {
            id: 9,
            behaviour: 1,
            method: "Hit".into(),
            args: vec![
                NetValue::Int(-5),
                NetValue::Text("é🙂".into()),
                NetValue::Table(vec![(NetValue::Int(1), NetValue::Bool(true))]),
            ],
            frame: 12,
        },
    ]
    .iter()
    .map(Msg::encode)
    .collect();
    // Every message id the decoder knows, with random bodies, reaches each branch.
    let mut all = seeds.clone();
    for id in 0..=32u8 {
        all.push(vec![id; 12]);
    }
    hunt.bytes("net_msg", &all, iterations(20_000), &|b| {
        if let Some(m) = Msg::decode(b) {
            // What decodes must encode again without trouble.
            let _ = Msg::decode(&m.encode());
        }
    });
    hunt.bytes("net_value", &seeds, iterations(20_000), &|b| {
        let mut r = Reader::new(b);
        while NetValue::read(&mut r).is_some() {}
    });
    hunt.finish();
}

/// Scenes and prefabs: hand-edited, merged by version control, or half-written by a crash.
#[test]
fn scene_and_prefab_files_never_panic() {
    let mut hunt = Hunt::new();
    let scenes: Vec<Value> = [
        "Scenes/MultiSceneLighting.scene",
        "Scenes/TerrainDemo2.scene",
        "Scenes/TexturesDemo.scene",
        "Scenes/VfxDemo.scene",
        "Scenes/AnimationDemo.scene",
        "Scenes/ShaderDemo.scene",
    ]
    .iter()
    .map(|p| json(p))
    .collect();
    hunt.json("scene", &scenes, iterations(1_500), &|t| {
        if let Ok((scene, _)) = crate::scene::Scene::from_json("fuzz", t) {
            let _ = scene.to_json();
        }
        let _ = crate::scene::streaming::parse(t);
    });
    let prefabs: Vec<Value> = [
        "HillRun/Runner.prefab",
        "Prefabs/Net Player.prefab",
        "Sphere (2).prefab",
    ]
    .iter()
    .map(|p| json(p))
    .collect();
    hunt.json("prefab", &prefabs, iterations(3_000), &|t| {
        if let Ok((prefab, _)) = crate::scene::prefab::Prefab::from_json(t) {
            let mut scene = crate::scene::Scene::new("fuzz");
            let _ = scene.instantiate_prefab(&prefab, Some("fuzz.prefab"), None);
            let _ = scene.to_json();
        }
    });
    hunt.finish();
}

/// Save files live on the player's disk: old versions, edited by hand, cut short.
#[test]
fn save_files_never_panic() {
    let mut hunt = Hunt::new();
    let seed = serde_json::json!({
        "format": 1, "version": 2,
        "info": { "slot": "auto", "title": "Cave", "saved": 1_700_000_000u64, "play_time": 12.5 },
        "objects": { "id-1": { "components": { "Transform": { "position": [1, 2, 3] } } } },
        "destroyed": ["id-2"],
        "spawned": [ { "prefab": "Prefabs/Coin.prefab", "id": "s-1" } ],
    });
    hunt.json("save", &[seed], iterations(5_000), &|t| {
        if let Ok(mut v) = serde_json::from_str::<Value>(t) {
            crate::save::migrate(&mut v, 3);
            let _ = crate::save::from_value(v);
        }
    });
    hunt.finish();
}

/// Baked data and media read from disk or a pak at run time.
#[test]
fn baked_and_media_files_never_panic() {
    let mut hunt = Hunt::new();
    hunt.bytes(
        "lightmap",
        &[read("Scenes/LightmapDemo/Lightmap-0.lightmap")],
        iterations(1_500),
        &|b| {
            let _ = crate::lightmap::data::LightmapData::parse(b);
        },
    );
    hunt.bytes(
        "probe",
        &[read("Scenes/LightProbesDemo/ReflectionProbe-0.probe")],
        iterations(600),
        &|b| {
            let _ = crate::render::probes::data::ProbeData::parse(b);
        },
    );
    let occ = crate::occlusion::data::OcclusionData::default().to_bytes();
    hunt.bytes("occlusion", &[occ], iterations(5_000), &|b| {
        let _ = crate::occlusion::data::OcclusionData::from_bytes(b);
    });
    hunt.bytes(
        "avi",
        &[read("Video/TestPattern.avi")],
        iterations(400),
        &|b| {
            let _ = crate::video::avi::Avi::parse(b);
        },
    );
    let pak = {
        let mut b = b"MISTYPK1".to_vec();
        b.extend(16u64.to_le_bytes());
        b.extend(1u32.to_le_bytes());
        b.extend(3u16.to_le_bytes());
        b.extend(b"a.x");
        for v in [16u64, 0, 0] {
            b.extend(v.to_le_bytes());
        }
        b.push(0);
        b
    };
    hunt.bytes("pak", &[pak], iterations(5_000), &|b| {
        let cursor = std::io::Cursor::new(b.to_vec());
        if let Ok(p) = crate::pak::Pak::from_reader(Box::new(cursor)) {
            let paths: Vec<String> = p.paths().map(str::to_owned).collect();
            for path in paths {
                let _ = p.read(&path);
            }
        }
    });
    hunt.finish();
}

/// Text a game author or translator writes: shaders, rich text, CSV, input bindings.
#[test]
fn authored_text_never_panics() {
    let mut hunt = Hunt::new();
    let shaders = [
        read_text("Shaders/Force Field.shader"),
        read_text("Shaders/Hologram.shader"),
        read_text("Shaders/Wobble.shader"),
    ];
    let shader_seeds: Vec<&str> = shaders.iter().map(String::as_str).collect();
    hunt.text("shader", &shader_seeds, iterations(3_000), &|t| {
        let _ = crate::shader_asset::parse(t);
    });
    hunt.text(
        "rich_text",
        &[
            "<b>Hi</b> <color=#ff0000>red</color> <size=150%>big</size>",
            "<i>é<u>日本</u></i><sprite=3><alpha=#80>x",
            "<link=\"a\">go</link><mark=#ffff0080>m</mark><voffset=1em>v",
        ],
        iterations(10_000),
        &|t| {
            let rich = crate::ui::rich::parse::parse(t);
            let _ = rich.plain();
            let _ = crate::ui::rich::parse::parse_color(t);
            let _ = crate::ui::rich::parse::has_markup(t);
        },
    );
    hunt.text(
        "csv",
        &[
            "key,en,fr\r\nhello,\"Hi, you\",\"Salut \"\"toi\"\"\"\n",
            "\u{feff}a,b\n\"x\ny\",z",
        ],
        iterations(8_000),
        &|t| {
            let _ = crate::localization::table::parse_csv(t);
            let _ = crate::localization::table::StringTable::from_csv("fuzz", t);
        },
    );
    hunt.text(
        "input_paths",
        &[
            "<Keyboard>/space",
            "<Gamepad>/leftStick/x",
            "<Mouse>/position",
            "hold(duration=0.4),tap",
            "normalize(min=-1,max=1),invert",
        ],
        iterations(8_000),
        &|t| {
            use crate::input::actions::*;
            let _ = path::ControlPath::parse(t);
            let _ = interactions::Interaction::parse_list(t);
            let _ = value::parse_list(t);
            let _ = value::parse_params(t);
            let _ = path::display_path(t);
            let _ = path::short_name(t);
            let _ = crate::input::keys::ButtonName::parse(t);
        },
    );
    hunt.text(
        "misc_keys",
        &[
            "0/volume",
            "2/Lowpass/cutoff",
            "rain",
            "number",
            "a:number,b:list",
            "LIT_FOG",
        ],
        iterations(5_000),
        &|t| {
            let _ = crate::audio::mixer::parse_key(t);
            let _ = crate::weather::WeatherPreset::parse(t);
            let _ = crate::visual_script::value::PinType::parse(t);
            let _ = crate::visual_script::nodes::parse_pins(t);
            let _ = crate::shader_graph::parse_variant_key(t);
            let _ = crate::shader_graph::Clipboard::from_text(t);
        },
    );
    hunt.finish();
}

/// The fuzzer's own pieces behave (deterministic, records panics without printing them).
#[test]
fn bug_finder_catches_a_planted_bug() {
    let mut a = Rng::new(1);
    let mut b = Rng::new(1);
    assert_eq!(a.next(), b.next());
    let mut hunt = Hunt::new();
    hunt.bytes("planted", &[vec![1, 2, 3]], 2_000, &|b| {
        if b.len() > 2 && b[0] == 0xFF {
            panic!("planted");
        }
    });
    assert_eq!(hunt.report.len(), 1, "{:?}", hunt.report);
    assert!(hunt.report[0].contains("planted"));
}
