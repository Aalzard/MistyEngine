//! Starting the game behind its window. The window opens first and shows the splash screen
//! (or its background colour); the renderer is made on a worker thread and the first scene's
//! textures and shaders are read on the background queues, while the window keeps answering
//! the system. The game starts (`Awake`, sound) when what it shows is ready, so nothing of it
//! is missed behind the splash screen.
//!
//! All of this used to run in one go on the main thread, with the window open but never
//! drawn: a white rectangle, not even full screen yet, until the first frame was finished.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use misty_engine::render::mesh_sdf_bakes_pending;

use crate::game::{Game, LaunchOptions};
use crate::gfx::{Gfx, Output, RendererStart};

/// Turns of the event loop before the first slow step on the main thread: the window gets its
/// full-screen size and is drawn at it first.
const TURNS_FIRST: u32 = 3;
/// Complete frames rendered unseen before the first one is shown: exposure, temporal
/// anti-aliasing and global illumination settle on the real textures.
const SETTLE_FRAMES: u32 = 8;
/// ... but never longer than this (a slow graphics card).
const SETTLE_TIME: Duration = Duration::from_millis(250);
/// Time between two turns: the splash screen needs no more.
const TURN: Duration = Duration::from_millis(8);
/// The longest wait for what is still loading before the game shows anyway (what is missing
/// then loads in place).
const LONGEST: Duration = Duration::from_secs(120);
/// The longest wait for Misty GI's mesh distance fields alone (light only gets better later).
const LONGEST_BAKES: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// The window appears; the renderer is being made from here on.
    ReadScene,
    /// The scene's models are read on the import queue.
    Models,
    /// Textures and shaders of the scene as saved.
    Preload,
    /// Scripts have run `Awake`: what they added, then a few frames to settle.
    Settle { frames: u32, since: Instant },
}

pub struct Loading {
    options: LaunchOptions,
    /// The window's surface, until the renderer takes it over.
    output: Option<Output>,
    renderer: RendererStart,
    step: Step,
    turns: u32,
    started: Instant,
    last_turn: Option<Instant>,
    /// Models still being read.
    models: Arc<AtomicUsize>,
    /// When the scene's own loads were done (waiting for bakes since).
    loaded: Option<Instant>,
}

/// What a [`Loading::turn`] came to.
pub enum Turn {
    Busy,
    /// The renderer is there: the host sets its size and quality.
    Renderer(Box<Gfx>),
    /// The game can be shown.
    Done,
}

impl Loading {
    pub fn new(output: Output, options: LaunchOptions, shader_cache: Option<&Path>) -> Self {
        Self {
            renderer: output.start_renderer(shader_cache),
            options,
            output: Some(output),
            step: Step::ReadScene,
            turns: 0,
            started: Instant::now(),
            last_turn: None,
            models: Default::default(),
            loaded: None,
        }
    }

    /// The window's surface while there is no renderer.
    pub fn output(&mut self) -> Option<&mut Output> {
        self.output.as_mut()
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    /// Do one step of the work (`gfx`: the renderer once [`Turn::Renderer`] handed it over)
    /// and draw the splash screen. `splash`: its time isn't over yet, so the game must not
    /// start.
    pub fn turn(
        &mut self,
        game: &mut Game,
        gfx: Option<&mut Gfx>,
        splash: bool,
    ) -> Result<Turn, String> {
        // (Any window event ends the event loop's wait.)
        if self.last_turn.is_some_and(|t| t.elapsed() < TURN) {
            return Ok(Turn::Busy);
        }
        self.last_turn = Some(Instant::now());
        self.turns += 1;
        if let Some(out) = self.output.as_mut() {
            out.draw_splash();
        }
        match self.step {
            Step::ReadScene => {
                if self.turns >= TURNS_FIRST {
                    game.read_first_scene(&self.options)?;
                    self.read_models(game);
                    self.step = Step::Models;
                }
                return Ok(Turn::Busy);
            }
            Step::Models => {
                if self.models.load(Ordering::Acquire) > 0 {
                    return Ok(Turn::Busy);
                }
                let first = self.output.as_ref().zip(game.view()).map(|(out, view)| {
                    let textures = out.preload(&view.meshes);
                    (view, textures)
                });
                self.renderer.first_view(first);
                self.step = Step::Preload;
                return Ok(Turn::Busy);
            }
            _ => {}
        }
        let Some(gfx) = gfx else {
            let Some(parts) = self.renderer.poll() else {
                return Ok(Turn::Busy);
            };
            let (renderer, ui) = parts?;
            let out = self.output.take().ok_or("the window's surface is gone")?;
            let gfx = Gfx::new(out, renderer, ui);
            return Ok(Turn::Renderer(Box::new(gfx)));
        };
        gfx.draw_splash();
        let pending = {
            let view = game.view();
            let frame = view.as_ref().map(|v| v.frame());
            let effects = view.as_ref().map_or(&[][..], |v| &v.effects[..]);
            gfx.load(
                frame.as_ref(),
                effects,
                &game.scene,
                &game.assets,
                game.ui_interaction(),
            )
        };
        if self.started.elapsed() < LONGEST && self.waiting(pending) {
            return Ok(Turn::Busy);
        }
        match &mut self.step {
            Step::Settle { frames, since } => {
                *frames += 1;
                if *frames >= SETTLE_FRAMES || since.elapsed() >= SETTLE_TIME {
                    return Ok(Turn::Done);
                }
            }
            _ if splash => {}
            _ => {
                game.start_first_scene(&self.options);
                self.step = Step::Settle {
                    frames: 0,
                    since: Instant::now(),
                };
            }
        }
        Ok(Turn::Busy)
    }

    /// Read the scene's models on the import queue, several at once (the first frame read them
    /// one after the other).
    fn read_models(&self, game: &Game) {
        for rel in game.scene_models() {
            self.models.fetch_add(1, Ordering::AcqRel);
            let left = Counted(self.models.clone());
            misty_engine::load_queue::imports().push(rel.clone(), move |_| {
                let _left = left;
                // (A broken model is reported where it is drawn, as before.)
                let _ = misty_engine::models::model(&rel);
                Ok(())
            });
        }
    }

    fn waiting(&mut self, pending: usize) -> bool {
        if pending > 0 {
            self.loaded = None;
            return true;
        }
        let loaded = *self.loaded.get_or_insert_with(Instant::now);
        mesh_sdf_bakes_pending() > 0 && loaded.elapsed() < LONGEST_BAKES
    }
}

/// One of the models being read; counted down when its job ends, also by a panic.
struct Counted(Arc<AtomicUsize>);

impl Drop for Counted {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}
