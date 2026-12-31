//! The Tooltip component while playing: once the pointer has rested on an object (or a child of
//! it) for the delay, a box with the text is added under the canvas, drawn on top, beside the
//! pointer and inside the canvas. It follows the pointer and goes when the pointer leaves or
//! presses.

use glam::Vec2;
use hecs::Entity;

use super::input::ancestor;
use super::text::{builtin_font, text_size};
use super::tree::UiLayout;
use crate::scene::{LayoutElement, RectTransform, Scene, TextAnchor, UiImage, UiText, UiTooltip};

/// Space around the text (canvas units).
const PADDING: Vec2 = Vec2::new(8.0, 5.0);
/// The box's top-left corner from the pointer (canvas units, y up): clear of the cursor.
const OFFSET: Vec2 = Vec2::new(14.0, -20.0);

#[derive(Clone, Copy, Debug, PartialEq)]
struct Shown {
    panel: Entity,
    text: Entity,
}

/// The object whose tooltip is waiting or showing.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct TooltipState {
    target: Option<Entity>,
    /// Seconds the pointer has rested on `target`.
    rested: f32,
    shown: Option<Shown>,
}

fn has_tooltip(scene: &Scene, e: Entity) -> bool {
    scene
        .world
        .get::<&UiTooltip>(e)
        .is_ok_and(|t| t.enabled && !t.text.is_empty())
}

impl TooltipState {
    /// `resting`: the UI object under the pointer and the pointer in its canvas' pixels (None
    /// while a button is held).
    pub(super) fn update(
        &mut self,
        scene: &mut Scene,
        l: &UiLayout,
        resting: Option<(Entity, Vec2)>,
        dt: f32,
    ) {
        let over = resting.and_then(|(hit, p)| Some((ancestor(scene, hit, has_tooltip)?, hit, p)));
        let target = over.map(|o| o.0);
        if target != self.target {
            self.hide(scene);
            self.target = target;
            self.rested = 0.0;
        } else {
            self.rested += dt;
        }
        let Some((e, hit, p)) = over else {
            return;
        };
        let Ok(tip) = scene.world.get::<&UiTooltip>(e).map(|t| (*t).clone()) else {
            return;
        };
        if self.rested >= tip.delay {
            self.show(scene, l, hit, p, &tip);
        }
    }

    fn hide(&mut self, scene: &mut Scene) {
        if let Some(s) = self.shown.take()
            && alive(scene, &s)
        {
            scene.despawn(s.panel);
        }
    }

    fn show(&mut self, scene: &mut Scene, l: &UiLayout, hit: Entity, p: Vec2, tip: &UiTooltip) {
        let Some(canvas) = l.node(hit).and_then(|n| l.node(n.canvas)) else {
            return;
        };
        let size = box_size(tip);
        let room = canvas.rect.size();
        // The pointer from the canvas' lower-left corner, in canvas units.
        let px = p - canvas.screen.min;
        let at = Vec2::new(px.x, canvas.screen.size().y - px.y) / canvas.scale.max(1e-6);
        let rect = RectTransform {
            anchor_min: Vec2::ZERO,
            anchor_max: Vec2::ZERO,
            pivot: Vec2::ZERO,
            anchored_position: place(at, size, room),
            size_delta: size,
        };
        let shown = match self.shown.filter(|s| alive(scene, s)) {
            Some(s) => s,
            None => {
                let s = spawn(scene, canvas.entity);
                self.shown = Some(s);
                s
            }
        };
        if let Ok(mut r) = scene.world.get::<&mut RectTransform>(shown.panel) {
            *r = rect;
        }
        if let Ok(mut i) = scene.world.get::<&mut UiImage>(shown.panel) {
            i.color = tip.background_color;
        }
        if let Ok(mut t) = scene.world.get::<&mut UiText>(shown.text) {
            t.font_size = tip.font_size;
            t.color = tip.text_color;
            if t.text != tip.text {
                t.text.clone_from(&tip.text);
            }
        }
    }
}

/// Both objects still are the box this made (a scene load may have replaced everything).
fn alive(scene: &Scene, s: &Shown) -> bool {
    scene.contains(s.panel) && scene.contains(s.text) && scene.parent(s.text) == Some(s.panel)
}

fn spawn(scene: &mut Scene, canvas: Entity) -> Shown {
    let panel = scene.spawn("Tooltip", Some(canvas));
    scene.add(panel, RectTransform::default());
    scene.add(
        panel,
        UiImage {
            raycast_target: false,
            ..Default::default()
        },
    );
    scene.add(
        panel,
        LayoutElement {
            ignore_layout: true,
            ..Default::default()
        },
    );
    let text = scene.spawn("Text", Some(panel));
    let mut inner = RectTransform::stretched();
    inner.set_offsets(PADDING, -PADDING);
    scene.add(text, inner);
    scene.add(
        text,
        UiText {
            raycast_target: false,
            wrap: true,
            alignment: TextAnchor::MiddleLeft,
            ..Default::default()
        },
    );
    Shown { panel, text }
}

/// The box around the text, wrapped at the tooltip's Max Width.
fn box_size(tip: &UiTooltip) -> Vec2 {
    let plain = super::rich::parse(&tip.text).plain();
    let px = tip.font_size.max(1.0);
    let width = tip.max_width.max(px);
    let text = text_size(builtin_font(), &plain, px, 1.0, Some(width));
    // A little slack: bold words are wider than measured, and a rounded-down width would wrap.
    Vec2::new((text.x * 1.05 + 2.0).min(width + 2.0), text.y).ceil() + PADDING * 2.0
}

/// Lower-left corner of a `size` box for a pointer at `at` on a `room` sized canvas (y up):
/// below and right of the pointer, above it when there is no room below, never past an edge
/// it fits in.
fn place(at: Vec2, size: Vec2, room: Vec2) -> Vec2 {
    let mut min = Vec2::new(at.x + OFFSET.x, at.y + OFFSET.y - size.y);
    if min.y < 0.0 {
        min.y = at.y + 6.0;
    }
    min.min(room - size).max(Vec2::ZERO)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Canvas, CanvasScaler, UiScaleMode};
    use crate::ui::{PointerInput, UiInteraction, layout, presets};

    const SCREEN: Vec2 = Vec2::new(800.0, 600.0);

    struct Rig {
        scene: Scene,
        ui: UiInteraction,
        button: Entity,
    }

    impl Rig {
        /// A tooltip button in the middle of a canvas drawn at `scale`.
        fn new(scale: f32) -> Self {
            let mut scene = Scene::new("UI");
            let canvas = scene.spawn("Canvas", None);
            scene.add(canvas, RectTransform::stretched());
            scene.add(canvas, Canvas::default());
            scene.add(
                canvas,
                CanvasScaler {
                    mode: UiScaleMode::ConstantPixelSize,
                    scale_factor: scale,
                    ..Default::default()
                },
            );
            let button = presets::button(&mut scene, "Slot", canvas);
            let tip = UiTooltip {
                text: "<b>Axe</b>\n+5 damage".into(),
                ..Default::default()
            };
            scene.add(button, tip);
            Self {
                scene,
                ui: UiInteraction::default(),
                button,
            }
        }

        fn frame(&mut self, x: f32, y: f32, held: bool) {
            let input = PointerInput {
                position: Some(Vec2::new(x, y)),
                held,
                screen: SCREEN,
                dt: 0.1,
                ..Default::default()
            };
            self.ui.update(&mut self.scene, &input);
        }

        fn tip(&self) -> Option<Entity> {
            let mut all = self.scene.walk().into_iter().map(|(e, _)| e);
            all.find(|e| self.scene.name(*e) == "Tooltip")
        }
    }

    #[test]
    fn shows_after_the_delay_beside_the_pointer_and_goes_when_it_leaves() {
        for scale in [1.0, 2.0] {
            let mut r = Rig::new(scale);
            for _ in 0..3 {
                r.frame(400.0, 300.0, false);
            }
            assert_eq!(r.tip(), None, "still waiting");
            for _ in 0..4 {
                r.frame(410.0, 300.0, false);
            }
            let tip = r.tip().expect("shown");
            let b = layout(&r.scene, SCREEN).node(tip).unwrap().screen;
            assert!((b.min.x - (410.0 + 14.0 * scale)).abs() < 1.5, "{b:?}");
            assert!((b.min.y - (300.0 + 20.0 * scale)).abs() < 1.5, "{b:?}");
            // The box doesn't take the pointer from the button.
            assert_eq!(r.ui.hovered, Some(r.button));
            // New text shows at once, in the same box.
            r.scene.world.get::<&mut UiTooltip>(r.button).unwrap().text = "Shield".into();
            r.frame(410.0, 300.0, false);
            assert_eq!(r.tip(), Some(tip));
            let label = r.scene.children(tip)[0];
            assert_eq!(r.scene.world.get::<&UiText>(label).unwrap().text, "Shield");
            r.frame(10.0, 10.0, false);
            assert_eq!(r.tip(), None, "left");
        }
    }

    #[test]
    fn a_press_hides_it_and_an_empty_or_disabled_one_never_shows() {
        let mut r = Rig::new(1.0);
        for _ in 0..8 {
            r.frame(400.0, 300.0, false);
        }
        assert!(r.tip().is_some());
        r.frame(400.0, 300.0, true);
        assert_eq!(r.tip(), None);
        r.scene
            .world
            .get::<&mut UiTooltip>(r.button)
            .unwrap()
            .text
            .clear();
        for _ in 0..8 {
            r.frame(400.0, 300.0, false);
        }
        assert_eq!(r.tip(), None);
    }

    #[test]
    fn stays_inside_the_canvas() {
        let (size, room) = (Vec2::new(100.0, 40.0), Vec2::new(800.0, 600.0));
        assert_eq!(
            place(Vec2::new(300.0, 300.0), size, room),
            Vec2::new(314.0, 240.0)
        );
        // Bottom-right corner: above the pointer and moved left.
        assert_eq!(
            place(Vec2::new(790.0, 10.0), size, room),
            Vec2::new(700.0, 16.0)
        );
    }
}
