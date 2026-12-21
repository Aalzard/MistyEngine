//! Procedural textures of the plant species ([`super::species`]): leaf atlases (2 × 2 cells,
//! alpha = cut-out, the stem entering at the bottom centre of each cell) and tileable barks
//! with their normal maps. Written as PNGs into [`FOLDER`] when a species is first used.

use image::{Rgba, RgbaImage};

/// Project folder of the generated plant textures.
pub const FOLDER: &str = "Assets/WorldBuilder/Textures/Plants";

/// Leaf atlases (512 px) and barks (256 px, each with a "…Normal" map) by file stem.
pub const LEAVES: [&str; 5] = [
    "PalmFrond",
    "FernFrond",
    "BroadLeaf",
    "Bromeliad",
    "RainforestLeaves",
];
pub const BARKS: [&str; 4] = ["PalmBark", "SmoothBark", "TreeFernTrunk", "BananaStem"];

/// Project path of a plant texture ("Assets/WorldBuilder/Textures/Plants/PalmFrond.png").
pub fn path(stem: &str) -> String {
    format!("{FOLDER}/{stem}.png")
}

/// Every stem [`generate`] knows (bark normals included).
pub fn all() -> Vec<String> {
    LEAVES
        .iter()
        .map(|s| s.to_string())
        .chain(
            BARKS
                .iter()
                .flat_map(|b| [b.to_string(), format!("{b}Normal")]),
        )
        .collect()
}

fn hash(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32)
        .wrapping_mul(0x8da6_b343)
        .wrapping_add((y as u32).wrapping_mul(0xd816_3841))
        .wrapping_add(seed.wrapping_mul(0xcb1a_b31f));
    h ^= h >> 13;
    h = h.wrapping_mul(0x5bd1_e995);
    h ^= h >> 15;
    (h & 0x00ff_ffff) as f32 / 0x0100_0000 as f32
}

/// Smooth value noise wrapping every `period` cells (0..1).
fn value(x: f32, y: f32, period: i32, seed: u32) -> f32 {
    let (x0, y0) = (x.floor(), y.floor());
    let s = |t: f32| t * t * (3.0 - 2.0 * t);
    let (u, v) = (s(x - x0), s(y - y0));
    let at = |dx: i32, dy: i32| {
        hash(
            (x0 as i32 + dx).rem_euclid(period),
            (y0 as i32 + dy).rem_euclid(period),
            seed,
        )
    };
    let a = at(0, 0) + (at(1, 0) - at(0, 0)) * u;
    let b = at(0, 1) + (at(1, 1) - at(0, 1)) * u;
    a + (b - a) * v
}

/// Tileable fractal noise at (u, v) in 0..1 (0..1).
fn fbm(u: f32, v: f32, period: i32, octaves: u32, seed: u32) -> f32 {
    let (mut sum, mut amp, mut norm) = (0.0, 1.0, 0.0);
    for o in 0..octaves {
        let p = period << o;
        sum += amp * value(u * p as f32, v * p as f32, p, seed.wrapping_add(o));
        norm += amp;
        amp *= 0.5;
    }
    sum / norm
}

fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}

fn rgba(c: [f32; 3], alpha: f32) -> Rgba<u8> {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    Rgba([q(c[0]), q(c[1]), q(c[2]), q(alpha)])
}

/// What one atlas cell draws at (x, y): x across (-1..1, 0 = the midrib), y up (0 = the stem's
/// end at the cell's bottom .. 1 = its top); returns colour and coverage (0..1).
type Cell = dyn Fn(f32, f32, u32) -> ([f32; 3], f32);

/// A 2 × 2 atlas of `size` px from a cell painter (cell index 0..3 as its seed), with a 2 px
/// supersampled edge so the cut-out stays smooth.
fn atlas(size: u32, cell: &Cell) -> RgbaImage {
    let half = size / 2;
    RgbaImage::from_fn(size, size, |px, py| {
        let index = (px / half) + 2 * (py / half);
        let (cx, cy) = (px % half, py % half);
        let mut color = [0.0; 3];
        let mut cover = 0.0;
        // 2 × 2 samples per pixel.
        for (sx, sy) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
            let x = ((cx as f32 + sx) / half as f32) * 2.0 - 1.0;
            let y = 1.0 - (cy as f32 + sy) / half as f32;
            let (c, a) = cell(x, y, index);
            for i in 0..3 {
                color[i] += c[i] * a;
            }
            cover += a;
        }
        if cover > 0.0 {
            color = color.map(|c| c / cover);
        }
        rgba(color, cover / 4.0)
    })
}

/// A pinnate frond's segment: leaflets leave the midrib on both sides, angled forward.
/// `slope`: forward rise per unit out; `spacing` along the midrib; `width` of a leaflet at its
/// base; `lobes` notches each leaflet's edge (ferns).
#[allow(clippy::too_many_arguments)]
fn pinnate(
    x: f32,
    y: f32,
    seed: u32,
    slope: f32,
    spacing: f32,
    width: f32,
    length: f32,
    lobes: f32,
    green: [f32; 3],
    tip: [f32; 3],
) -> ([f32; 3], f32) {
    let rib = 0.03;
    let a = x.abs();
    let side = if x < 0.0 { 1 } else { 0 };
    // Midrib.
    if a < rib {
        return (mix(green, [0.62, 0.6, 0.38], 0.55), 1.0);
    }
    // The leaflet whose centre line passes nearest: y = y0 + (a - rib) * slope.
    let along = y - (a - rib) * slope;
    let k = (along / spacing).round();
    let y0 = k * spacing;
    let index = k as i32 * 2 + side;
    // Some leaflets are a little shorter, a few torn off.
    let len = length * (0.82 + 0.18 * hash(index, 3, seed));
    if hash(index, 7, seed) < 0.05 {
        return (green, 0.0);
    }
    let t = (a - rib) / len;
    if t > 1.0 {
        return (green, 0.0);
    }
    // Lanceolate: widest a third of the way out, pointed at the tip.
    let mut w = width * (1.0 - t).powf(0.8) * (0.6 + 0.4 * smooth(0.0, 0.3, t));
    if lobes > 0.0 {
        w *= 0.65 + 0.35 * ((t * lobes * std::f32::consts::PI).sin().abs());
    }
    let d = (along - y0).abs() / (1.0 + slope * slope).sqrt();
    let cover = smooth(w, w * 0.7, d);
    if cover <= 0.0 {
        return (green, 0.0);
    }
    // Lighter along each leaflet's own vein, yellowing towards the tips.
    let vein = 1.0 - smooth(0.0, w * 0.35, d) * 0.12;
    let c = mix(green, tip, smooth(0.55, 1.0, t) * 0.6);
    let n = fbm(x * 0.5 + 0.5, y, 4, 3, seed);
    (
        c.map(|v| v * (0.85 + 0.25 * n) * (1.12 - vein * 0.12)),
        cover,
    )
}

/// A leaf blade's segment (banana, bird's-nest fern, bromeliad): full width with a pale midrib
/// and side veins; `tears` splits it between the veins (bananas shred in the wind).
fn blade(
    x: f32,
    y: f32,
    seed: u32,
    width: f32,
    tears: f32,
    green: [f32; 3],
    edge: [f32; 3],
) -> ([f32; 3], f32) {
    let a = x.abs();
    let wobble = (fbm(0.5, y * 0.5 + 0.25, 4, 2, seed) - 0.5) * 0.08;
    let w = width + wobble;
    if a > w {
        return (green, 0.0);
    }
    let cover = smooth(w, w - 0.03, a);
    // Side veins run forward and out from the midrib.
    let vein_phase = (y - a * 0.45) * 18.0;
    if tears > 0.0 {
        let tear_at = hash(vein_phase.floor() as i32, if x < 0.0 { 1 } else { 2 }, seed);
        let near_vein = (vein_phase.fract() - 0.5).abs() < 0.07;
        if near_vein && tear_at < tears && a > w * (0.25 + 0.5 * tear_at) {
            return (green, 0.0);
        }
    }
    let vein = 1.0 - smooth(0.0, 0.1, (vein_phase.fract() - 0.5).abs()) * 0.5;
    let rib = smooth(0.06, 0.02, a);
    let n = fbm(x * 0.5 + 0.5, y, 4, 4, seed);
    let mut c = mix(green, edge, smooth(w * 0.55, w, a) * 0.8);
    c = c.map(|v| v * (0.88 + 0.2 * n) * (1.0 + vein * 0.06));
    (mix(c, [0.78, 0.82, 0.55], rib * 0.6), cover)
}

/// A rainforest twig with elliptic, glossy, drip-tipped leaves (alternate along it).
fn rainforest_twig(x: f32, y: f32, seed: u32) -> ([f32; 3], f32) {
    let green = [0.13, 0.3, 0.1];
    // Twig.
    if x.abs() < 0.018 && y < 0.92 {
        return ([0.3, 0.24, 0.16], 1.0);
    }
    let mut best: ([f32; 3], f32) = (green, 0.0);
    for i in 0..7 {
        let fi = i as f32;
        let at = 0.1 + fi * 0.13;
        let side = if i % 2 == 0 { 1.0 } else { -1.0 };
        let tilt = (0.85 + 0.3 * hash(i, 1, seed)) * side;
        // Leaf frame: base on the twig, pointing out and up.
        let dir = glam::Vec2::new(tilt, 1.0 - tilt.abs() * 0.4).normalize();
        let p = glam::Vec2::new(x, y) - glam::Vec2::new(0.0, at);
        let along = p.dot(dir);
        let across = p.perp_dot(dir);
        let len = 0.6 + 0.2 * hash(i, 2, seed);
        let t = along / len;
        if !(0.0..=1.0).contains(&t) {
            continue;
        }
        // Ellipse with a narrow drip tip.
        let w = 0.2
            * (std::f32::consts::PI * t.powf(0.8)).sin().powf(0.7)
            * (1.0 - smooth(0.82, 1.0, t) * 0.75);
        let cover = smooth(w, w * 0.8, across.abs());
        if cover > best.1 {
            let rib = smooth(0.012, 0.0, across.abs());
            let shine = (1.0 - (across / w.max(1e-3)).abs()).max(0.0) * 0.25;
            let tone = 0.85 + 0.3 * hash(i, 9, seed);
            let c = mix(
                green.map(|v| v * tone + shine * 0.2),
                [0.5, 0.6, 0.3],
                rib * 0.5,
            );
            best = (c, cover);
        }
    }
    best
}

/// Leaf atlas of a stem in [`LEAVES`].
fn leaves(stem: &str, size: u32) -> Option<RgbaImage> {
    Some(match stem {
        // Coconut and açaí: long narrow leaflets angled forward along a stiff midrib.
        "PalmFrond" => atlas(size, &|x, y, cell| {
            let slope = 0.35 + 0.15 * cell as f32;
            pinnate(
                x,
                y,
                cell + 11,
                slope,
                0.075,
                0.045,
                0.95,
                0.0,
                [0.24, 0.42, 0.14],
                [0.55, 0.55, 0.22],
            )
        }),
        // Sword fern and tree fern: close, lobed pinnae.
        "FernFrond" => atlas(size, &|x, y, cell| {
            pinnate(
                x,
                y,
                cell + 21,
                0.18 + 0.06 * cell as f32,
                0.11,
                0.05,
                0.92,
                9.0,
                [0.2, 0.42, 0.12],
                [0.34, 0.5, 0.16],
            )
        }),
        // Banana and bird's-nest fern blades (cells 0-1 torn, 2-3 whole).
        "BroadLeaf" => atlas(size, &|x, y, cell| {
            let tears = if cell < 2 { 0.35 } else { 0.0 };
            blade(
                x,
                y,
                cell + 31,
                0.92,
                tears,
                [0.24, 0.48, 0.16],
                [0.36, 0.55, 0.2],
            )
        }),
        // Guzmania: glossy strap leaves, some with a wine-red blush (cards tile along each leaf,
        // so the tint is even along a cell).
        "Bromeliad" => atlas(size, &|x, y, cell| {
            let (c, a) = blade(
                x,
                y,
                cell + 43,
                0.62,
                0.0,
                [0.2, 0.42, 0.14],
                [0.3, 0.5, 0.18],
            );
            let blush = [0.0, 0.0, 0.12, 0.3][cell as usize];
            (mix(c, [0.5, 0.14, 0.14], blush), a)
        }),
        // Canopy trees: three twig clusters, cell 3 an epiphyte rosette (bromeliad).
        "RainforestLeaves" => atlas(size, &|x, y, cell| {
            if cell == 3 {
                let (c, a) = blade(
                    x,
                    y,
                    51,
                    0.55 * (1.0 - y * 0.6),
                    0.0,
                    [0.3, 0.46, 0.16],
                    [0.6, 0.2, 0.16],
                );
                (c, a)
            } else {
                rainforest_twig(x, y, cell + 53)
            }
        }),
        _ => return None,
    })
}

/// Bark height (0 = deepest) at (u, v) in 0..1, tileable, for a stem in [`BARKS`].
fn bark_height(stem: &str, u: f32, v: f32) -> Option<f32> {
    Some(match stem {
        // Ring scars of fallen fronds.
        "PalmBark" => {
            let ring = ((v + 0.03 * fbm(u, v, 4, 2, 61)) * 9.0).fract();
            let scar = smooth(0.0, 0.08, ring) * smooth(0.3, 0.12, ring);
            0.55 + 0.25 * fbm(u, v, 8, 4, 63) - 0.4 * scar
        }
        // Kapok, fig: smooth pale bark, soft patches.
        "SmoothBark" => 0.6 + 0.25 * fbm(u, v, 4, 5, 71) + 0.1 * fbm(u, v, 16, 2, 73),
        // Tree fern: diamond frond scars in a fibrous mat.
        "TreeFernTrunk" => {
            let (a, b) = (
                (u * 6.0 + v * 6.0).fract(),
                (u * 6.0 - v * 6.0 + 10.0).fract(),
            );
            let scar = smooth(0.4, 0.1, (a - 0.5).abs().max((b - 0.5).abs()));
            0.5 + 0.3 * fbm(u, v, 16, 3, 81) - 0.35 * scar
        }
        // Banana pseudostem: overlapping sheaths, long streaks.
        "BananaStem" => {
            let sheath = (u * 5.0 + 0.2 * fbm(u, v, 2, 2, 91)).fract();
            0.6 + 0.2 * smooth(0.0, 0.9, sheath) + 0.15 * fbm(u * 0.25, v, 4, 3, 93)
        }
        _ => return None,
    })
}

fn bark_color(stem: &str, u: f32, v: f32, height: f32) -> [f32; 3] {
    let n = fbm(u, v, 4, 3, 101);
    let (low, high) = match stem {
        "PalmBark" => ([0.3, 0.27, 0.22], [0.62, 0.58, 0.5]),
        "SmoothBark" => ([0.45, 0.45, 0.4], [0.72, 0.71, 0.64]),
        "TreeFernTrunk" => ([0.12, 0.08, 0.05], [0.38, 0.27, 0.16]),
        _ => ([0.32, 0.34, 0.18], [0.6, 0.62, 0.36]),
    };
    let c = mix(low, high, height);
    // Lichen and moss blotches on the smooth barks.
    let lichen = if stem == "SmoothBark" {
        smooth(0.62, 0.7, fbm(u, v, 8, 3, 107)) * 0.5
    } else {
        0.0
    };
    mix(c.map(|x| x * (0.85 + 0.3 * n)), [0.62, 0.68, 0.5], lichen)
}

fn bark(stem: &str, size: u32) -> Option<RgbaImage> {
    bark_height(stem, 0.0, 0.0)?;
    let s = size as f32;
    Some(RgbaImage::from_fn(size, size, |x, y| {
        let (u, v) = (x as f32 / s, y as f32 / s);
        let h = bark_height(stem, u, v).unwrap_or(0.5);
        rgba(bark_color(stem, u, v, h), 1.0)
    }))
}

/// Tangent-space normal map from the bark's height.
fn bark_normal(stem: &str, size: u32) -> Option<RgbaImage> {
    bark_height(stem, 0.0, 0.0)?;
    let s = size as f32;
    let at = |x: i64, y: i64| {
        let (u, v) = (
            x.rem_euclid(size as i64) as f32 / s,
            y.rem_euclid(size as i64) as f32 / s,
        );
        bark_height(stem, u, v).unwrap_or(0.5)
    };
    Some(RgbaImage::from_fn(size, size, |x, y| {
        let (x, y) = (x as i64, y as i64);
        let strength = 6.0;
        let dx = (at(x + 1, y) - at(x - 1, y)) * strength;
        let dy = (at(x, y + 1) - at(x, y - 1)) * strength;
        let n = glam::Vec3::new(-dx, dy, 1.0).normalize();
        rgba([n.x * 0.5 + 0.5, n.y * 0.5 + 0.5, n.z * 0.5 + 0.5], 1.0)
    }))
}

/// The texture of a stem (see [`all`]); `None` for unknown names.
pub fn generate(stem: &str) -> Option<RgbaImage> {
    if let Some(base) = stem.strip_suffix("Normal") {
        return bark_normal(base, 256);
    }
    leaves(stem, 512).or_else(|| bark(stem, 256))
}

/// Write the textures `stems` names that the project lacks (`root` = project folder).
pub fn write_missing<'a>(
    root: &std::path::Path,
    stems: impl IntoIterator<Item = &'a str>,
) -> Result<usize, String> {
    let mut written = 0;
    for stem in stems {
        let file = root.join(path(stem));
        if file.exists() {
            continue;
        }
        let Some(img) = generate(stem) else {
            continue;
        };
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        img.save(&file)
            .map_err(|e| format!("{}: {e}", file.display()))?;
        written += 1;
    }
    Ok(written)
}
