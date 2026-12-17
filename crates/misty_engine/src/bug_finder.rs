//! Bug finder: throws broken and hostile input at every parser a game reads from disk or the
//! network, and checks that it never panics (a panic there is a crash a player or a remote peer
//! can trigger). Seeded, so a failure repeats exactly.
//!
//! `cargo test -p misty_engine --lib bug_finder` runs a short pass (CI). For a deep hunt:
//! `MISTY_FUZZ_ITERS=200000 cargo test --release -p misty_engine --lib bug_finder -- --nocapture`
//! and `MISTY_FUZZ_SEED=<n>` to try other random streams. Inputs that panic are written to
//! `target/bug-finder/` so they can become regression tests.

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Once;

use serde_json::Value;

/// Small, fast, seedable random numbers (xorshift64*).
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    pub fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    pub fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next() % n as u64) as usize
        }
    }
    pub fn chance(&mut self, one_in: usize) -> bool {
        self.below(one_in) == 0
    }
    pub fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| self.next() as u8).collect()
    }
}

fn iterations(default: usize) -> usize {
    std::env::var("MISTY_FUZZ_ITERS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(default)
}

fn base_seed() -> u64 {
    std::env::var("MISTY_FUZZ_SEED")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0x004D_4953_5459)
}

/// Bytes that often sit on a boundary in a decoder.
const EDGE_BYTES: [u8; 8] = [0x00, 0x01, 0x7F, 0x80, 0xFE, 0xFF, 0x20, 0x3F];

/// One random change to a byte buffer: bit flips, edge values, cuts, copies, inserts.
pub fn mutate_bytes(rng: &mut Rng, data: &mut Vec<u8>) {
    let len = data.len();
    match rng.below(8) {
        0 if len > 0 => {
            let i = rng.below(len);
            data[i] ^= 1 << rng.below(8);
        }
        1 if len > 0 => {
            let i = rng.below(len);
            data[i] = EDGE_BYTES[rng.below(EDGE_BYTES.len())];
        }
        2 if len > 0 => data.truncate(rng.below(len)),
        3 if len > 0 => {
            let at = rng.below(len);
            let n = rng.below((len - at).min(16) + 1);
            data.drain(at..at + n);
        }
        4 if len > 0 => {
            let at = rng.below(len);
            let n = rng.below((len - at).min(32) + 1);
            let chunk = data[at..at + n].to_vec();
            let to = rng.below(len + 1);
            data.splice(to..to, chunk);
        }
        5 => {
            let to = rng.below(len + 1);
            let n = 1 + rng.below(8);
            let extra = rng.bytes(n);
            data.splice(to..to, extra);
        }
        6 if len >= 8 => {
            // A huge little-endian length or count where one might be.
            let i = rng.below(len - 7);
            let v: u64 = [u64::MAX, u32::MAX as u64, 1 << 31, 1 << 40, 0][rng.below(5)];
            data[i..i + 8].copy_from_slice(&v.to_le_bytes());
        }
        _ => {
            let to = rng.below(len + 1);
            data.insert(to, rng.next() as u8);
        }
    }
}

/// Text from bytes, keeping multi-byte characters around (slicing bugs live there).
fn text_mutation(rng: &mut Rng, text: &str) -> String {
    const SPICE: [&str; 14] = [
        "é", "日本", "🙂", "<", ">", "</", "=", "\"", "#", "\u{0}", "\\", "{", ",", "\n",
    ];
    let mut s = text.to_owned();
    for _ in 0..1 + rng.below(4) {
        let mut at = rng.below(s.len() + 1);
        while !s.is_char_boundary(at) {
            at -= 1;
        }
        match rng.below(4) {
            0 => s.insert_str(at, SPICE[rng.below(SPICE.len())]),
            1 => {
                let mut end = (at + rng.below(6)).min(s.len());
                while !s.is_char_boundary(end) {
                    end += 1;
                }
                s.replace_range(at..end, "");
            }
            2 => {
                let mut b = s.clone().into_bytes();
                mutate_bytes(rng, &mut b);
                s = String::from_utf8_lossy(&b).into_owned();
            }
            _ => s.truncate(at),
        }
    }
    s
}

/// A random node of the tree (the root, or deeper with odds 3 in 4 at each level).
fn pick_node<'a>(rng: &mut Rng, node: &'a mut Value) -> &'a mut Value {
    let len = match node {
        Value::Array(a) => a.len(),
        Value::Object(o) => o.len(),
        _ => 0,
    };
    if len == 0 || rng.chance(4) {
        return node;
    }
    let i = rng.below(len);
    match node {
        Value::Array(a) => pick_node(rng, &mut a[i]),
        Value::Object(o) => pick_node(rng, o.values_mut().nth(i).expect("index below len")),
        _ => unreachable!(),
    }
}

/// One random change somewhere in a JSON tree: wrong types, extreme numbers, emptied
/// collections, removed or duplicated entries. Keeps the document valid JSON so the
/// parser gets past syntax and into the code that uses the values.
pub fn mutate_json(rng: &mut Rng, v: &mut Value) {
    let node = pick_node(rng, v);
    let replacement = match rng.below(12) {
        0 => Value::Null,
        1 => Value::from(-1),
        2 => Value::from(0),
        3 => Value::from(u64::MAX),
        4 => Value::from(i64::MIN),
        5 => Value::from(1e30),
        6 => Value::from(-1e30),
        7 => Value::from(""),
        8 => Value::Array(Vec::new()),
        9 => Value::Object(Default::default()),
        10 => Value::from(true),
        _ => {
            match node {
                Value::Array(a) if !a.is_empty() => {
                    // Cut the array, or repeat an element (duplicate ids, extra entries).
                    if rng.chance(2) {
                        a.truncate(rng.below(a.len()));
                    } else {
                        let e = a[rng.below(a.len())].clone();
                        a.push(e);
                    }
                    return;
                }
                Value::Object(o) if !o.is_empty() => {
                    let key = o
                        .keys()
                        .nth(rng.below(o.len()))
                        .cloned()
                        .unwrap_or_default();
                    o.remove(&key);
                    return;
                }
                Value::String(s) => {
                    *s = text_mutation(rng, s);
                    return;
                }
                Value::Number(n) => {
                    let f = n.as_f64().unwrap_or(0.0);
                    Value::from([-f, f * 1e6, f + 1.0, f - 1.0][rng.below(4)])
                }
                _ => Value::Null,
            }
        }
    };
    *node = replacement;
}

/// Panics found in one target: (input that panicked, panic message).
#[derive(Default)]
pub struct Finds {
    pub hits: Vec<(Vec<u8>, String)>,
}

thread_local! {
    /// Set while this thread probes a target: its panics are recorded, not printed.
    static PROBING: Cell<bool> = const { Cell::new(false) };
    static PANIC_MESSAGE: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Wraps the panic hook once: probing threads record the message, all others (the rest of
/// the test suite) print as usual.
fn install_hook() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if !PROBING.with(Cell::get) {
                return previous(info);
            }
            let loc = info
                .location()
                .map(|l| format!("{}:{}", l.file(), l.line()))
                .unwrap_or_default();
            let msg = info
                .payload()
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| info.payload().downcast_ref::<String>().cloned())
                .unwrap_or_default();
            // Messages often hold the bad value; the site is what identifies the bug.
            let short: String = msg.chars().take(160).collect();
            PANIC_MESSAGE.with(|m| {
                m.borrow_mut()
                    .get_or_insert_with(|| format!("{loc}: {short}"));
            });
        }));
    });
}

/// Runs `f` with panics recorded instead of printed, and returns the first one's site and
/// message (also for panics something inside `f` caught, such as Lua's `pcall`).
pub fn watch_panics<R>(f: impl FnOnce() -> R) -> (std::thread::Result<R>, Option<String>) {
    install_hook();
    PANIC_MESSAGE.with(|m| m.borrow_mut().take());
    PROBING.with(|p| p.set(true));
    let result = catch_unwind(AssertUnwindSafe(f));
    PROBING.with(|p| p.set(false));
    (result, PANIC_MESSAGE.with(|m| m.borrow_mut().take()))
}

/// Run `f` on `input`; a panic is recorded (with its message) instead of failing the test.
fn probe(finds: &mut Finds, input: &[u8], f: &dyn Fn(&[u8])) {
    let (result, msg) = watch_panics(|| f(input));
    if result.is_err() || msg.is_some() {
        finds
            .hits
            .push((input.to_vec(), msg.unwrap_or_else(|| "panic".into())));
    }
}

/// Runs every target with a quiet panic hook and reports all finds together.
pub struct Hunt {
    report: Vec<String>,
    out_dir: PathBuf,
}

impl Hunt {
    pub fn new() -> Self {
        install_hook();
        let out_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/bug-finder");
        Self {
            report: Vec::new(),
            out_dir,
        }
    }

    /// Fuzz a byte decoder from `seeds` (valid inputs) plus pure noise.
    pub fn bytes(&mut self, name: &str, seeds: &[Vec<u8>], iters: usize, f: &dyn Fn(&[u8])) {
        let mut rng = Rng::new(base_seed() ^ hash(name));
        let mut finds = Finds::default();
        for s in seeds {
            probe(&mut finds, s, f);
        }
        for i in 0..iters {
            let mut data = if seeds.is_empty() || i % 8 == 0 {
                let n = rng.below(64);
                rng.bytes(n)
            } else {
                seeds[rng.below(seeds.len())].clone()
            };
            for _ in 0..1 + rng.below(4) {
                mutate_bytes(&mut rng, &mut data);
            }
            probe(&mut finds, &data, f);
        }
        self.record(name, finds);
    }

    /// Fuzz a text parser with character-level changes.
    pub fn text(&mut self, name: &str, seeds: &[&str], iters: usize, f: &dyn Fn(&str)) {
        let mut rng = Rng::new(base_seed() ^ hash(name));
        let mut finds = Finds::default();
        let run = |b: &[u8]| f(std::str::from_utf8(b).unwrap_or(""));
        for s in seeds {
            probe(&mut finds, s.as_bytes(), &run);
        }
        for _ in 0..iters {
            let seed = seeds[rng.below(seeds.len())];
            let t = text_mutation(&mut rng, seed);
            probe(&mut finds, t.as_bytes(), &run);
        }
        self.record(name, finds);
    }

    /// Fuzz a JSON reader with structure-aware changes.
    pub fn json(&mut self, name: &str, seeds: &[Value], iters: usize, f: &dyn Fn(&str)) {
        let mut rng = Rng::new(base_seed() ^ hash(name));
        let mut finds = Finds::default();
        let run = |b: &[u8]| f(std::str::from_utf8(b).unwrap_or(""));
        for _ in 0..iters {
            let mut v = seeds[rng.below(seeds.len())].clone();
            for _ in 0..1 + rng.below(3) {
                mutate_json(&mut rng, &mut v);
            }
            let t = v.to_string();
            probe(&mut finds, t.as_bytes(), &run);
        }
        self.record(name, finds);
    }

    fn record(&mut self, name: &str, finds: Finds) {
        if finds.hits.is_empty() {
            return;
        }
        // Group by panic site: one line per distinct bug, smallest input kept.
        let mut by_site: std::collections::BTreeMap<String, Vec<u8>> = Default::default();
        for (input, msg) in finds.hits {
            let e = by_site.entry(msg).or_insert_with(|| input.clone());
            if input.len() < e.len() {
                *e = input;
            }
        }
        let _ = std::fs::create_dir_all(&self.out_dir);
        for (i, (msg, input)) in by_site.into_iter().enumerate() {
            let file = self
                .out_dir
                .join(format!("{}-{i}.bin", name.replace(['/', ' '], "_")));
            let _ = std::fs::write(&file, &input);
            self.report.push(format!(
                "{name}: {msg}\n    input ({} bytes): {}",
                input.len(),
                file.display()
            ));
        }
    }

    /// Fails the test with every distinct panic found.
    pub fn finish(self) {
        assert!(
            self.report.is_empty(),
            "bug finder found {} crash(es):\n{}",
            self.report.len(),
            self.report.join("\n")
        );
    }
}

fn hash(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ b as u64).wrapping_mul(0x100_0000_01b3)
    })
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod lua_api;

#[cfg(test)]
mod scene_ops;
