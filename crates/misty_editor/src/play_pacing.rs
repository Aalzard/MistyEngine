//! How fast Play mode draws in the editor.
//!
//! The editor's VSync is off by default (the Game view's VSync toggle), so the Game view shows
//! what a frame really costs. Without a limit, Play mode then draws as many frames as the PC
//! can: an empty scene runs at hundreds of frames a second and keeps a CPU core busy for
//! nothing (a tester saw ~10 % CPU in an empty scene). This keeps the measuring use case
//! (focused window, no target: unlimited, like Unity) and limits the rest:
//! - Project Settings ▸ Player ▸ Target Frame Rate is honoured when VSync is off, as in a build.
//! - The editor window in the background (another app focused): at most 30 frames a second.
//! - Minimised: at most 10 frames a second (the game keeps running, nothing is shown).

use std::time::{Duration, Instant};

/// Frame rate while the editor window is not focused.
pub const BACKGROUND_FPS: f64 = 30.0;
/// Frame rate while the editor window is minimised.
pub const MINIMIZED_FPS: f64 = 10.0;

/// The window and settings that decide the pace.
#[derive(Clone, Copy, Debug, Default)]
pub struct Pace {
    pub focused: bool,
    pub minimized: bool,
    /// The editor waits for the display's refresh.
    pub vsync: bool,
    /// Player settings' Target Frame Rate (-1 = none).
    pub target_frame_rate: i32,
}

impl Pace {
    /// Shortest time between two Play mode frames; `None` = draw again right away.
    pub fn interval(self) -> Option<Duration> {
        let mut fps: Option<f64> = None;
        let mut cap = |f: f64| fps = Some(fps.map_or(f, |o: f64| o.min(f)));
        if !self.vsync && self.target_frame_rate > 0 {
            cap(self.target_frame_rate as f64);
        }
        if !self.focused {
            cap(BACKGROUND_FPS);
        }
        if self.minimized {
            cap(MINIMIZED_FPS);
        }
        fps.map(|f| Duration::from_secs_f64(1.0 / f))
    }
}

/// Paces Play mode frames. egui shortens a repaint delay by its predicted frame time and the
/// frame's own work adds to it, so the delay is tuned from the measured time between frames
/// until that matches the interval.
#[derive(Default)]
pub struct PlayPacer {
    last: Option<Instant>,
    delay: Duration,
}

impl PlayPacer {
    /// Ask for the next Play mode frame: right away, or after the pace's interval.
    pub fn request_next(&mut self, ctx: &egui::Context, pace: Pace) {
        match self.next_delay(Instant::now(), pace) {
            None => ctx.request_repaint(),
            Some(delay) => ctx.request_repaint_after(delay),
        }
    }

    /// The delay to ask for at `now` (`None`: no limit, draw again right away).
    fn next_delay(&mut self, now: Instant, pace: Pace) -> Option<Duration> {
        let last = self.last.replace(now);
        let Some(interval) = pace.interval() else {
            self.delay = Duration::ZERO;
            return None;
        };
        let period = last.map(|l| now.saturating_duration_since(l));
        self.delay = match period {
            // Too slow: wait less next time; too fast: wait more.
            Some(p) if p < interval * 4 => {
                let d = self.delay.as_secs_f64() + (interval.as_secs_f64() - p.as_secs_f64());
                Duration::from_secs_f64(d.clamp(0.0, 2.0 * interval.as_secs_f64()))
            }
            // First frame, or back from a long stall (window moved, breakpoint): start over.
            _ => interval / 2,
        };
        Some(self.delay)
    }

    /// Play mode stopped: the next Play starts fresh.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// Window state as egui sees it (unknown counts as focused and shown).
pub fn window(ctx: &egui::Context) -> (bool, bool) {
    ctx.input(|i| {
        let v = i.viewport();
        (v.focused.unwrap_or(true), v.minimized.unwrap_or(false))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pace(focused: bool, minimized: bool, vsync: bool, target: i32) -> Pace {
        Pace {
            focused,
            minimized,
            vsync,
            target_frame_rate: target,
        }
    }

    fn fps(p: Pace) -> Option<u32> {
        p.interval().map(|d| (1.0 / d.as_secs_f64()).round() as u32)
    }

    #[test]
    fn focused_without_a_target_is_unlimited() {
        assert_eq!(fps(pace(true, false, false, -1)), None);
        assert_eq!(fps(pace(true, false, true, -1)), None);
    }

    #[test]
    fn target_frame_rate_applies_only_without_vsync() {
        assert_eq!(fps(pace(true, false, false, 60)), Some(60));
        assert_eq!(fps(pace(true, false, true, 60)), None);
    }

    #[test]
    fn background_and_minimised_windows_slow_down() {
        assert_eq!(fps(pace(false, false, false, -1)), Some(30));
        assert_eq!(fps(pace(false, false, true, -1)), Some(30));
        assert_eq!(fps(pace(false, true, false, -1)), Some(10));
        // The lower limit wins.
        assert_eq!(fps(pace(false, false, false, 20)), Some(20));
        assert_eq!(fps(pace(false, false, false, 144)), Some(30));
    }

    #[test]
    fn the_delay_settles_on_the_interval() {
        let p = pace(true, false, false, 50);
        let interval = Duration::from_millis(20);
        let work = Duration::from_millis(6);
        let mut pacer = PlayPacer::default();
        let mut now = Instant::now();
        assert_eq!(pacer.next_delay(now, p), Some(interval / 2));
        for _ in 0..20 {
            // egui waits the delay asked for minus its predicted frame time (1/60 s), at least
            // as long as the frame's work.
            now += work.max(
                pacer
                    .delay
                    .saturating_sub(Duration::from_secs_f64(1.0 / 60.0)),
            );
            pacer.next_delay(now, p);
        }
        let period = work.max(
            pacer
                .delay
                .saturating_sub(Duration::from_secs_f64(1.0 / 60.0)),
        );
        assert!(
            period.abs_diff(interval) < Duration::from_millis(1),
            "{period:?}"
        );
    }

    #[test]
    fn no_limit_asks_for_no_delay() {
        let mut pacer = PlayPacer::default();
        assert_eq!(
            pacer.next_delay(Instant::now(), pace(true, false, false, -1)),
            None
        );
    }
}
