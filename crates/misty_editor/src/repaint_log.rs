//! `MISTY_REPAINT_LOG=1`: once a second, print how many frames the editor drew and which
//! `request_repaint` calls asked for them (file:line). An idle editor should draw ~0 frames a
//! second; anything that shows up here while nothing moves is burning CPU.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

struct Log {
    since: Instant,
    frames: u32,
    causes: BTreeMap<String, u32>,
}

static LOG: Mutex<Option<Log>> = Mutex::new(None);

fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MISTY_REPAINT_LOG").is_some())
}

/// Call once per editor frame.
pub fn frame(ctx: &egui::Context) {
    if !enabled() {
        return;
    }
    let mut guard = LOG.lock().unwrap_or_else(|e| e.into_inner());
    let log = guard.get_or_insert_with(|| Log {
        since: Instant::now(),
        frames: 0,
        causes: BTreeMap::new(),
    });
    log.frames += 1;
    for c in ctx.repaint_causes() {
        let key = format!("{}:{} {}", c.file, c.line, c.reason);
        *log.causes.entry(key).or_default() += 1;
    }
    if log.since.elapsed() >= Duration::from_secs(1) {
        let causes: Vec<String> = log
            .causes
            .iter()
            .map(|(k, n)| format!("  {n:>4}x {k}"))
            .collect();
        eprintln!("[repaint] {} frames/s\n{}", log.frames, causes.join("\n"));
        *log = Log {
            since: Instant::now(),
            frames: 0,
            causes: BTreeMap::new(),
        };
    }
    // Wake once a second so the log still prints while idle (that frame counts itself).
    ctx.request_repaint_after(Duration::from_secs(1));
}
