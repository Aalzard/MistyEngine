//! Calls every function of every global table the Lua API offers with wrong, missing and
//! extreme arguments. A script error is fine (scripts see it); a Rust panic is a crash of the
//! whole game caused by one bad line of game code.

use std::path::{Path, PathBuf};

use glam::Vec3;

use crate::physics::Physics;
use crate::runtime::Time;
use crate::scene::{Scene, ScriptRef, Scripts};
use crate::scripting::{Input, ScriptHost};

/// Tables whose functions end the session or touch the machine in ways a test should not
/// (they are covered by their own tests).
const SKIP: &[&str] = &[
    "Application.Quit",
    "Debug.Break",
    "Network.StartHost",
    "Network.StartServer",
    "Network.StartClient",
    "Network.Connect",
    "NetworkManager.StartHost",
    "NetworkManager.StartServer",
    "NetworkManager.StartClient",
    "NetworkDiscovery.StartBroadcast",
    "NetworkDiscovery.StartListening",
    "Application.OpenURL",
];

/// Walks `_G` a few functions per frame, each call inside `pcall`. Logs the name before the
/// call so a crash can be traced to it.
const FUZZ: &str = r#"
local Fuzz = {}
local SKIP = {}
for name in string.gmatch(SKIP_LIST, "[^,]+") do SKIP[name] = true end

local function arg_sets(victim)
    local nan = 0/0
    return {
        {}, {nil}, {nil, nil, nil}, {0}, {-1}, {1e308}, {-1e308}, {nan}, {1/0}, {-1/0},
        {2^53}, {-2^31}, {""}, {"\0"}, {"é🙂<b>"}, {string.rep("x", 5000)}, {{}},
        {{1, 2, 3}}, {{x = nan, y = 1/0}}, {true}, {false}, {victim},
        {Vector3.new(nan, nan, nan)}, {Vector3.new(1e30, -1e30, 0)}, {Vector3.zero},
        {victim, -1}, {"", -1, {}, nan}, {0, 0, 0, 0, 0, 0, 0, 0}, {-1, -1, -1, -1},
        {victim, nan, nan, nan}, {"Victim", nan}, {function() error("cb") end},
    }
end

function Fuzz:Start()
    self.queue = {}
    local names = {}
    for k in pairs(_G) do
        if type(k) == "string" and k:match("^[A-Z]") and type(_G[k]) == "table" then
            names[#names + 1] = k
        end
    end
    table.sort(names)
    for _, t in ipairs(names) do
        local fns = {}
        for k, v in pairs(_G[t]) do
            if type(k) == "string" and type(v) == "function" then fns[#fns + 1] = k end
        end
        table.sort(fns)
        for _, f in ipairs(fns) do
            local full = t .. "." .. f
            if not SKIP[full] then self.queue[#self.queue + 1] = { t, f, full } end
        end
    end
    self.next = 1
    Debug.Log("fuzz-functions", #self.queue)
end

function Fuzz:Update()
    local victim = GameObject.Find("Victim")
    local sets = arg_sets(victim)
    local stop = math.min(self.next + BATCH - 1, #self.queue)
    for i = self.next, stop do
        local item = self.queue[i]
        local fn = _G[item[1]] and _G[item[1]][item[2]]
        if type(fn) == "function" then
            Debug.Log("fuzz-call", item[3])
            for _, a in ipairs(sets) do
                pcall(fn, table.unpack(a, 1, 8))
                -- Method-style call too (Table:Func(...)).
                pcall(fn, _G[item[1]], table.unpack(a, 1, 8))
            end
        end
    end
    self.next = stop + 1
    if self.next > #self.queue then Debug.Log("fuzz-done") end
end
return Fuzz
"#;

fn project(src: &str) -> PathBuf {
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("misty_bug_finder_{n}"));
    std::fs::create_dir_all(root.join("Assets/Scripts")).unwrap();
    std::fs::write(root.join("Assets/Scripts/Fuzz.lua"), src).unwrap();
    root
}

#[test]
fn every_lua_api_function_survives_bad_arguments() {
    const BATCH: usize = 8;
    let src = FUZZ
        .replace("SKIP_LIST", &format!("{:?}", SKIP.join(",")))
        .replace("BATCH", &BATCH.to_string());
    let root = project(&src);
    let mut scene = Scene::new("fuzz");
    let e = scene.spawn("Fuzzer", None);
    // What object arguments point at (functions may destroy it: then they get nil).
    scene.spawn("Victim", None);
    scene.add(
        e,
        Scripts {
            list: vec![ScriptRef {
                path: "Assets/Scripts/Fuzz.lua".into(),
                enabled: true,
                fields: Default::default(),
            }],
        },
    );
    let total = drive(&mut scene, root, 4_000).unwrap();
    eprintln!("bug finder: called {total} Lua API functions");
    assert!(total > 100, "only {total} API functions found");
}

/// Runs the fuzz script until it logs `fuzz-done`. Err names the last call before a crash, a
/// panic message that reached a script, or a stall. Ok holds the `fuzz-functions` count.
fn drive(scene: &mut Scene, root: PathBuf, frames: usize) -> Result<usize, String> {
    let physics = Physics::build(scene, Vec3::new(0.0, -9.81, 0.0));
    let mut host = ScriptHost::start(scene, physics, root);
    let mut time = Time::default();
    let mut last_call = String::new();
    let mut total = 0usize;
    let mut calls = 0usize;
    let mut tail: Vec<String> = Vec::new();
    for _ in 0..frames {
        time.advance(1.0 / 60.0);
        let (frame, caught) = super::watch_panics(|| {
            host.update(scene, &time, Input::default());
        });
        let mut done = false;
        for (_, line) in host.take_logs() {
            if let Some(name) = line.strip_prefix("fuzz-call ") {
                last_call = name.to_owned();
                calls += 1;
            } else if let Some(n) = line.strip_prefix("fuzz-functions ") {
                total = n.trim().parse().unwrap_or(0);
            } else if line == "fuzz-done" {
                done = true;
            } else if !line.starts_with("fuzz-") {
                tail.push(line.chars().take(200).collect());
                if tail.len() > 20 {
                    tail.remove(0);
                }
            }
            if line.contains("panicked") || line.contains("WrappedPanic") {
                return Err(format!(
                    "a Rust panic reached a script in {last_call}: {line}"
                ));
            }
        }
        if let Some(msg) = caught {
            // Also when a script's pcall swallowed it: the call left Rust half done.
            return Err(format!(
                "Rust panic in the frame that ended with {last_call}: {msg}"
            ));
        }
        if frame.is_err() {
            return Err(format!("the game crashed in {last_call}"));
        }
        if done {
            eprintln!("bug finder: {calls} call sites");
            return Ok(total);
        }
    }
    Err(format!(
        "fuzz script did not finish; last call {last_call}; last logs: {tail:#?}"
    ))
}

/// Names given to `add_method` / `add_function` / field setters in the scripting sources:
/// every method and settable property a script can reach on an object.
fn api_names() -> (Vec<String>, Vec<String>) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/scripting");
    let (mut methods, mut setters) = (Vec::new(), Vec::new());
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "rs") {
            continue;
        }
        let src = std::fs::read_to_string(&path).unwrap();
        for (marker, is_setter) in [
            ("add_method(", false),
            ("add_method_mut(", false),
            ("add_function(", false),
            ("add_function_mut(", false),
            ("add_field_method_set(", true),
            ("add_field_function_set(", true),
        ] {
            let out = if is_setter {
                &mut setters
            } else {
                &mut methods
            };
            for (at, _) in src.match_indices(marker) {
                let rest = src[at + marker.len()..].trim_start();
                if let Some(rest) = rest.strip_prefix('"')
                    && let Some(end) = rest.find('"')
                {
                    let name = &rest[..end];
                    if !name.is_empty() && !name.starts_with("__") {
                        out.push(name.to_owned());
                    }
                }
            }
        }
    }
    for v in [&mut methods, &mut setters] {
        v.sort();
        v.dedup();
    }
    (methods, setters)
}

/// Every method and property of a game object, its transform and each engine component,
/// called and set with bad values. Runs one object per frame.
const OBJECT_FUZZ: &str = r#"
local Fuzz = {}
local function list(s) local t = {} for x in string.gmatch(s, "[^,]+") do t[#t + 1] = x end return t end
local METHODS, SETTERS, COMPONENTS = list(METHOD_LIST), list(SETTER_LIST), list(COMPONENT_LIST)
local SKIP = {}
for _, n in ipairs(list(SKIP_METHODS)) do SKIP[n] = true end

local function values(victim)
    local nan = 0/0
    return { nil, 0, -1, nan, 1/0, -1e308, 2^53, "", "é🙂", {}, true, victim,
        Vector3.new(nan, 1/0, -1/0), Vector3.zero, function() error("cb") end }
end

local function arg_sets(victim)
    local nan = 0/0
    return { {}, {nil}, {0}, {-1}, {nan}, {1/0}, {-1e308}, {""}, {"x"}, {{}}, {true},
        {victim}, {Vector3.new(nan, nan, nan)}, {victim, nan, nan}, {-1, -1, -1, -1},
        {"", -1, {}, nan}, {function() error("cb") end}, {1e9, 1e9, 1e9} }
end

function Fuzz:Start()
    self.step = 0
    self.template = GameObject.Find("Template")
end

function Fuzz:Update()
    self.step = self.step + 1
    -- A fresh object each frame: methods may destroy, disable or reparent it.
    local name = "Victim" .. self.step
    local g = Instantiate(self.template)
    if g == nil then return end
    g.name = name
    local target, label
    if self.step == 1 then target, label = g, "GameObject"
    elseif self.step == 2 then target, label = g.transform, "Transform"
    else
        local c = COMPONENTS[self.step - 2]
        if c == nil then Debug.Log("fuzz-done") return end
        pcall(g.AddComponent, g, c)
        local ok, comp = pcall(g.GetComponent, g, c)
        target, label = ok and comp or nil, c
    end
    if target == nil then return end
    Debug.Log("fuzz-object", label)
    local sets = arg_sets(g)
    for _, m in ipairs(METHODS) do
        if not SKIP[m] then
            local ok, f = pcall(function() return target[m] end)
            if ok and type(f) == "function" then
                Debug.Log("fuzz-call", label .. ":" .. m)
                for _, a in ipairs(sets) do
                    pcall(f, target, table.unpack(a, 1, 8))
                end
            end
        end
    end
    for _, s in ipairs(SETTERS) do
        Debug.Log("fuzz-call", label .. "." .. s .. " =")
        for _, v in ipairs(values(g)) do
            pcall(function() target[s] = v end)
        end
    end
    pcall(Destroy, g)
end
return Fuzz
"#;

#[test]
fn every_lua_object_method_and_property_survives_bad_values() {
    let (methods, setters) = api_names();
    let components: Vec<String> = crate::scene::registry::components()
        .iter()
        .map(|c| c.name.replace(' ', ""))
        .collect();
    let quote = |v: &[String]| format!("{:?}", v.join(","));
    let src = OBJECT_FUZZ
        .replace("METHOD_LIST", &quote(&methods))
        .replace("SETTER_LIST", &quote(&setters))
        .replace("COMPONENT_LIST", &quote(&components))
        .replace("SKIP_METHODS", &format!("{:?}", OBJECT_SKIP.join(",")));
    let root = project(&src);
    let mut scene = Scene::new("fuzz");
    scene.spawn("Template", None);
    let e = scene.spawn("Fuzzer", None);
    scene.add(
        e,
        Scripts {
            list: vec![ScriptRef {
                path: "Assets/Scripts/Fuzz.lua".into(),
                enabled: true,
                fields: Default::default(),
            }],
        },
    );
    let outcome = drive(&mut scene, root, components.len() + 20);
    eprintln!(
        "bug finder: {} methods and {} properties on {} object kinds",
        methods.len(),
        setters.len(),
        components.len() + 2
    );
    outcome.unwrap();
}

/// Methods that would stop the hunt itself rather than test anything.
const OBJECT_SKIP: &[&str] = &[
    "Quit",
    "Break",
    "StartHost",
    "StartServer",
    "StartClient",
    "OpenURL",
];
