//! Link's face: the sliders that move it, and the colours painted on it.

use std::{collections::HashMap, path::PathBuf, sync::Arc};

use anyhow_ext::{Context, Result};
use rayon::prelude::*;

use super::{
    game::Game,
    image::Image,
    look::{BrowFrom, HairFrom, Look, Rgb, Shape},
    math::*,
    mesh::Tris,
    ray,
};

/// Where Link's head bone is, in the rest pose.
pub const HEAD: V3 = [0., 1.51799, 0.];
/// The villagers' heads are larger than Link's.
pub const NPC_SCALE: f32 = 0.905;
/// The colour of Link's hair and brows in his own textures.
pub const LINK_HAIR: Rgb = [90, 67, 24];

const EYE: V3 = [0.048, 0.070, 0.112];
pub const MOUTH: V3 = [0., -0.012, 0.135];
const NOSE: V3 = [0., 0.022, 0.140];
const EAR: V3 = [0.095, 0.045, 0.005];
const BROW: V3 = [0.046, 0.105, 0.12];

fn near(p: V3, c: V3, r: V3) -> f32 {
    let d: f32 = (0..3).map(|k| ((p[k] - c[k]) / r[k]).powi(2)).sum();
    (-d).exp()
}

fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

/// Moves a point of the head (metres from the head bone) by the sliders.
pub fn morph(s: &Shape, p: V3) -> V3 {
    let side = if p[0] < 0. { -1. } else { 1. };
    let a = [p[0].abs(), p[1], p[2]];
    let mut d = [0f32; 3];
    // The face itself, fading towards the neck, the scalp and the ears.
    let front = smooth(0.0, 0.06, p[2]) * smooth(-0.075, -0.045, p[1]) * (1. - smooth(0.12, 0.19, p[1]));
    let low = front * (1. - smooth(-0.02, 0.05, p[1]));
    d[0] += a[0] * front * 0.14 * s.face_width;
    d[0] += a[0] * low * 0.30 * s.jaw;
    d[1] += (p[1] - 0.03) * front * 0.12 * s.face_length;
    let cheek = near(a, [0.062, 0.012, 0.085], [0.03, 0.032, 0.05]);
    d[0] += cheek * 0.012 * s.cheeks;
    d[2] += cheek * 0.006 * s.cheeks;
    let chin = near(a, [0., -0.055, 0.115], [0.04, 0.026, 0.05]);
    d[1] -= chin * 0.018 * s.chin_length;
    d[2] += chin * 0.014 * s.chin_forward;
    let nose = near(a, NOSE, [0.018, 0.020, 0.035]);
    d[2] += nose * 0.018 * s.nose_length;
    d[0] += a[0] * nose * 0.9 * s.nose_width;
    d[1] += nose * 0.010 * s.nose_height;
    d[2] += near(a, [0., 0.058, 0.125], [0.012, 0.026, 0.03]) * 0.008 * s.nose_bridge;
    d[1] += near(a, [0., 0.020, 0.155], [0.013, 0.012, 0.02]) * 0.010 * s.nose_tip;
    let eye = near(a, EYE, [0.036, 0.030, 0.06]);
    let k = eye * 0.28 * s.eye_size;
    d[0] += (a[0] - EYE[0]) * k + eye * 0.007 * s.eye_spacing;
    d[1] += (a[1] - EYE[1]) * k + eye * 0.010 * s.eye_height;
    let t = eye * 0.22 * s.eye_tilt;
    d[0] -= (a[1] - EYE[1]) * t;
    d[1] += (a[0] - EYE[0]) * t;
    d[1] += near(a, BROW, [0.045, 0.016, 0.05]) * 0.010 * s.brow_height;
    let mouth = near(a, MOUTH, [0.036, 0.017, 0.04]);
    d[0] += a[0] * mouth * 0.45 * s.mouth_width;
    d[1] += mouth * 0.010 * s.mouth_height + (a[1] - MOUTH[1]) * mouth * 0.5 * s.lips;
    d[2] += near(a, MOUTH, [0.026, 0.011, 0.03]) * 0.007 * s.lips;
    // Only the ears are this far to the side.
    let ear = smooth(0.088, 0.115, a[0]) * smooth(-0.05, 0., p[1]) * (1. - smooth(0.12, 0.14, p[1]));
    for k in 0..3 {
        d[k] += (a[k] - EAR[k]) * ear * 0.75 * s.ear_length;
    }
    d[1] += (a[0] - EAR[0]) * ear * 0.8 * s.ear_tilt;
    [p[0] + d[0] * side, p[1] + d[1], p[2] + d[2]]
}

pub fn linear(c: Rgb) -> V3 {
    c.map(|x| (x as f32 / 255.).powf(2.2))
}
pub fn srgb(c: V3) -> Rgb {
    c.map(|x| (x.clamp(0., 1.).powf(1. / 2.2) * 255. + 0.5) as u8)
}
pub fn luma(c: V3) -> f32 {
    dot(c, [0.2126, 0.7152, 0.0722])
}
fn rgb(c: [u8; 4]) -> Rgb {
    [c[0], c[1], c[2]]
}
fn bytes(s: [f32; 4]) -> [u8; 4] {
    s.map(|x| (x * 255. + 0.5) as u8)
}

pub struct Face {
    /// Where on the head each texel is, in head space with the sides folded together; NaN where nothing uses it.
    pub at: Vec<V3>,
    /// Where each texel falls on the villagers' make-up pictures.
    npc: Vec<[f32; 2]>,
    scalp: Vec<bool>,
    /// Link's head texture without his brows.
    bare: Image,
    own: Image,
    brow_mask: Vec<f32>,
    /// Where the scalp's hair is painted, and the same with some room around it.
    hair_mask: Vec<f32>,
    hairline: Vec<f32>,
    pub skin: Rgb,
}

pub const SIZE: usize = 512;

fn hairy(c: Rgb) -> f32 {
    let v = linear(c);
    let r = v[0].max(1e-4);
    (1. - smooth(0.10, 0.24, v[2] / r)) * smooth(0.36, 0.46, v[1] / r)
}

/// `shapes`: the face's and the scalp's triangles in head space; true marks the scalp's.
pub fn prepare(game: &Game, shapes: &[(Tris, bool)], own: &Image) -> Result<Face> {
    let file = game.parts("UMii_Hylia_Face_M_001")?;
    let m = file.models.first().context("the villagers' face is empty")?;
    let rest = super::mesh::rest(&m.skeleton);
    let s = m.shapes.iter().find(|s| m.materials[s.material as usize].name == "Mt_Face").context("no villager face")?;
    let mut npc = super::mesh::read(m, s, &rest)?;
    let u1 = super::mesh::attribute(&m.vertex_buffers[s.vertex_buffer as usize], "_u1")?.context("no make-up layer")?;
    npc.uv = u1.iter().map(|u| [u[0].abs(), u[1]]).collect();
    let head = m.skeleton.bones.iter().position(|b| b.name == "Null_Head").map_or([0., 0.16, 0.], |i| rest[i].pos());
    npc.pos.iter_mut().for_each(|p| *p = mul(sub(*p, head), NPC_SCALE));

    let n = SIZE * SIZE;
    let mut at = vec![[f32::NAN; 3]; n];
    let mut on_npc = vec![[f32::NAN; 2]; n];
    let mut scalp = vec![false; n];
    let centre = [0., 0.05, 0.02];
    for (t, is_scalp) in shapes {
        // The villager's skin in front of or behind each vertex, seen from the middle of the head.
        let uv: Vec<[f32; 2]> = t
            .pos
            .par_iter()
            .map(|p| {
                let d = norm(sub([p[0].abs(), p[1], p[2]], centre));
                let Some(h) = ray::nearest(&npc, add(centre, mul(d, 0.4)), mul(d, -1.)) else { return [f32::NAN; 2] };
                let i = &npc.idx[h.tri * 3..][..3];
                std::array::from_fn(|k| (0..3).map(|j| h.k[j] * npc.uv[i[j] as usize][k]).sum())
            })
            .collect();
        for c in t.idx.chunks_exact(3) {
            let i = [c[0] as usize, c[1] as usize, c[2] as usize];
            let p = i.map(|k| t.uv[k].map(|x| x * SIZE as f32));
            let area = (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[2][0] - p[0][0]) * (p[1][1] - p[0][1]);
            if area.abs() < 1e-6 {
                continue;
            }
            let range = |k: usize| {
                let lo = p.iter().map(|q| q[k]).fold(f32::MAX, f32::min).floor() as i64 - 1;
                let hi = p.iter().map(|q| q[k]).fold(f32::MIN, f32::max).ceil() as i64 + 1;
                lo..hi
            };
            for y in range(1) {
                for x in range(0) {
                    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                    let w1 = ((px - p[0][0]) * (p[2][1] - p[0][1]) - (p[2][0] - p[0][0]) * (py - p[0][1])) / area;
                    let w2 = ((p[1][0] - p[0][0]) * (py - p[0][1]) - (px - p[0][0]) * (p[1][1] - p[0][1])) / area;
                    let k = [1. - w1 - w2, w1, w2];
                    let o = y.rem_euclid(SIZE as i64) as usize * SIZE + x.rem_euclid(SIZE as i64) as usize;
                    // A little past the edge too, so that blending doesn't reach unpainted texels.
                    let edge = k.iter().copied().fold(f32::MAX, f32::min);
                    if edge < -0.06 || edge < 0. && !at[o][0].is_nan() {
                        continue;
                    }
                    let q: V3 = std::array::from_fn(|a| (0..3).map(|j| k[j] * t.pos[i[j]][a]).sum());
                    at[o] = [q[0].abs(), q[1], q[2]];
                    on_npc[o] = std::array::from_fn(|a| (0..3).map(|j| k[j] * uv[i[j]][a]).sum());
                    scalp[o] = *is_scalp;
                }
            }
        }
    }
    let own = own.resized(SIZE, SIZE);
    // The brows are the hair-coloured texels of the front; the scalp's are the rest.
    let brow_mask: Vec<f32> = (0..n)
        .map(|i| {
            let p = at[i];
            let front = !scalp[i] && p[0] < 0.075 && p[2] > 0.06 && p[1] > 0.075 && p[1] < 0.15;
            if front { hairy(rgb(own.px[i])) } else { 0. }
        })
        .collect();
    let (mut sum, mut count) = ([0f32; 3], 0f32);
    for i in 0..n {
        let p = at[i];
        if !scalp[i] && p[2] > 0.08 && (0.11..0.16).contains(&p[1]) && brow_mask[i] < 0.02 {
            sum = add(sum, linear(rgb(own.px[i])));
            count += 1.;
        }
    }
    let skin = if count > 0. { srgb(mul(sum, 1. / count)) } else { [160, 120, 92] };
    // (the nostrils and the frown have the same colour)
    let around = |i: usize| scalp[i] || at[i][0].is_nan() || at[i][0] > 0.075 || at[i][1] > 0.12 || at[i][2] < 0.08;
    let hair_mask: Vec<f32> =
        (0..n).map(|i| if brow_mask[i] == 0. && around(i) { hairy(rgb(own.px[i])) } else { 0. }).collect();
    let mut bare = own.clone();
    for (i, k) in grow(&brow_mask, SIZE).into_iter().enumerate() {
        if k > 0. && !scalp[i] {
            bare.blend(i, skin, (k * 1.6).min(1.));
        }
    }
    let hairline = grow(&hair_mask, SIZE).into_iter().map(|k| (k * 1.6).min(1.)).collect();
    Ok(Face { at, npc: on_npc, scalp, bare, own, brow_mask, hair_mask, hairline, skin })
}

/// Spreads a mask a little, to lay plain skin over the soft edges too.
fn grow(mask: &[f32], wide: usize) -> Vec<f32> {
    (0..mask.len())
        .into_par_iter()
        .map(|i| {
            let (x, y) = ((i % wide) as i64, (i / wide) as i64);
            let mut best = 0f32;
            for (dx, dy) in (-4..=4i64).flat_map(|dy| (-4..=4i64).map(move |dx| (dx, dy))) {
                let (a, b) = (x + dx, y + dy);
                if (0..wide as i64).contains(&a) && (0..(mask.len() / wide) as i64).contains(&b) {
                    let fall = 1. - smooth(2., 5., ((dx * dx + dy * dy) as f32).sqrt());
                    best = best.max(mask[b as usize * wide + a as usize] * fall);
                }
            }
            best
        })
        .collect()
}

/// Repaints a skin-coloured texture: what isn't skin (hair, cloth, teeth) stays.
/// `sure` are pixels known to be skin whatever their colour.
pub fn tint_skin(img: &mut Image, from: Rgb, to: Rgb, sure: impl Fn(usize) -> bool + Sync) {
    let (a, b) = (linear(from), linear(to));
    let ratio: V3 = std::array::from_fn(|k| b[k] / a[k].max(1e-4));
    img.px.par_iter_mut().enumerate().for_each(|(i, p)| {
        let v = linear(rgb(*p));
        let r = v[0].max(1e-4);
        let (g, bl) = (v[1] / r, v[2] / r);
        let is =
            smooth(0.14, 0.22, bl) * (1. - smooth(0.62, 0.80, bl)) * smooth(0.22, 0.32, g) * (1. - smooth(0.8, 0.95, g));
        let is = if sure(i) { 1. } else { is };
        let to = srgb(std::array::from_fn(|k| v[k] * ratio[k]));
        for k in 0..3 {
            p[k] = (p[k] as f32 * (1. - is) + to[k] as f32 * is + 0.5) as u8;
        }
    });
}

/// The hair of the nape is painted on the body's texture. `to`: the new colour, or none to make it skin.
pub fn nape(img: &mut Image, to: Option<Rgb>, skin: Rgb) {
    let (w, h) = (img.w, img.h);
    let here = |i: usize| {
        let (u, v) = ((i % w) as f32 / w as f32, (i / w) as f32 / h as f32);
        v < 0.075 && (0.19..0.31).contains(&u)
    };
    let mean = luma(linear(LINK_HAIR));
    let mask: Vec<f32> = (0..w * h).map(|i| if here(i) { hairy(rgb(img.px[i])) } else { 0. }).collect();
    match to {
        Some(to) => (0..w * h).filter(|i| mask[*i] > 0.).for_each(|i| {
            let c = img.px[i];
            img.blend(i, rgb(recolour(c, to, mean)), mask[i]);
        }),
        None => grow(&mask, w).into_iter().enumerate().filter(|(_, k)| *k > 0.).for_each(|(i, k)| {
            img.blend(i, skin, (k * 1.6).min(1.));
        }),
    }
}

/// How many times lighter than its textures the game draws what the sun reaches, measured in the game.
pub const HAIR_LIGHT: f32 = 4.;
pub const SKIN_LIGHT: f32 = 3.;
pub const EYE_LIGHT: f32 = 2.2;

/// What a texture needs for the game to show a colour.
pub fn stored(c: Rgb, light: f32) -> Rgb {
    srgb(mul(linear(c), 1. / light))
}

/// The colour the game shows for what's in a texture.
pub fn shown(c: Rgb, light: f32) -> Rgb {
    srgb(linear(c).map(|x| (x * light).min(1.)))
}

pub fn stored_image(mut i: Image, light: f32) -> Image {
    let table: [u8; 256] = std::array::from_fn(|v| stored([v as u8; 3], light)[0]);
    i.px.iter_mut().for_each(|p| *p = [table[p[0] as usize], table[p[1] as usize], table[p[2] as usize], p[3]]);
    i
}

/// Keeps the light and dark of a picture and gives it another colour. `mean` is the light the new colour stands for.
pub fn recolour(c: [u8; 4], to: Rgb, mean: f32) -> [u8; 4] {
    let l = luma(linear(rgb(c))) / mean.max(1e-4);
    let o = srgb(mul(linear(to), l.min(6.)));
    [o[0], o[1], o[2], c[3]]
}

/// The face texture with everything the look puts on it.
pub fn paint(game: &Game, f: &Face, look: &Look, files: &mut Pictures, hair: Rgb) -> Result<Image> {
    let b = &look.brows;
    let keep_brows = super::look::Brows { colour: None, ..b.clone() } == Default::default();
    let mut img = if keep_brows { f.own.clone() } else { f.bare.clone() };
    let brow_colour = b.colour.unwrap_or(hair);
    let mean = luma(linear(LINK_HAIR));
    // The scalp and Link's own brows take the hair's colour.
    let bald = look.hair.from == HairFrom::None;
    for i in 0..img.px.len() {
        let c = img.px[i];
        if bald && f.hairline[i] > 0. && f.brow_mask[i] == 0. {
            img.blend(i, f.skin, f.hairline[i]);
        } else if f.hair_mask[i] > 0. {
            // The edge of the scalp and the sideburns are painted on the face too.
            if !bald && hair != LINK_HAIR {
                img.blend(i, rgb(recolour(c, hair, mean)), f.hair_mask[i]);
            }
        } else if keep_brows && f.brow_mask[i] > 0. && brow_colour != LINK_HAIR {
            img.blend(i, rgb(recolour(c, brow_colour, mean)), f.brow_mask[i]);
        }
    }
    let skin = look.skin.unwrap_or(f.skin);
    if look.skin.is_some() {
        // The nostrils and the frown are as brown as the hair.
        let sure = |i: usize| {
            let p = f.at[i];
            !f.scalp[i] && f.brow_mask[i] == 0. && p[0] < 0.03 && p[2] > 0.08 && (MOUTH[1] + 0.01..0.12).contains(&p[1])
        };
        tint_skin(&mut img, f.skin, skin, sure);
    }
    if let Some(c) = look.lips {
        let base = luma(linear(skin)).max(1e-4);
        for i in 0..img.px.len() {
            let p = f.at[i];
            if f.scalp[i] || p[0].is_nan() || p[2] < 0.10 {
                continue;
            }
            let tall = 0.0125 * (1. - (p[0] / 0.034).powi(2) * 0.5).max(0.1);
            let d = ((p[0] / 0.029).powi(2) + ((p[1] - MOUTH[1]) / tall).powi(2)).sqrt();
            let a = (1. - smooth(0.75, 1.05, d)) * 0.75;
            if a > 0. {
                let shade = (luma(linear(rgb(img.px[i]))) / base).clamp(0.3, 1.3);
                img.blend(i, srgb(mul(linear(c), shade)), a);
            }
        }
    }
    for p in &look.paints {
        lay(game, f, p, files, hair, &mut img)?;
    }
    if !keep_brows {
        brows(game, f, look, files, brow_colour, &mut img)?;
    }
    Ok(img)
}

fn lay(game: &Game, f: &Face, p: &super::look::Paint, files: &mut Pictures, hair: Rgb, img: &mut Image) -> Result<()> {
    let name = p.game.as_deref().unwrap_or("");
    let pic = match &p.file {
        Some(path) => files.get(path, SKIN_LIGHT)?,
        None => match game.images("UMii_Hylia_Face_Edit")?.get(name) {
            Some(i) => i.clone(),
            None => return Ok(()),
        },
    };
    let own = p.file.is_some();
    // The lines are dark on white; the beards a white shape; the rest carry their own colours.
    let (line, beard) = (!own && name.starts_with("Line"), !own && name.starts_with("Beard"));
    for i in 0..img.px.len() {
        let at = f.at[i];
        if f.scalp[i] || at[0].is_nan() {
            continue;
        }
        let uv = if own {
            let (w, h) = (p.size / 100., p.size / 100. * pic.h as f32 / pic.w as f32);
            let uv = [(at[0] - p.offset[0] / 100.) / w + 0.5, 0.5 - (at[1] - 0.04 - p.offset[1] / 100.) / h];
            if at[2] < 0.03 { [f32::NAN; 2] } else { uv }
        } else {
            f.npc[i]
        };
        if !uv.iter().all(|x| (0. ..1.).contains(x)) {
            continue;
        }
        let s = pic.sample(uv[0], uv[1]);
        let (c, a) = if line {
            (p.colour.unwrap_or([70, 40, 30]), 1. - s[0])
        } else if beard {
            (p.colour.unwrap_or(hair), s[3] * s[0])
        } else {
            (p.colour.unwrap_or(rgb(bytes(s))), s[3])
        };
        if a > 0. {
            img.blend(i, c, (a * p.strength).clamp(0., 1.));
        }
    }
    Ok(())
}

fn brows(game: &Game, f: &Face, look: &Look, files: &mut Pictures, colour: Rgb, img: &mut Image) -> Result<()> {
    const CELL: f32 = 0.0012;
    let b = &look.brows;
    let pic: Option<(Arc<Image>, bool)> = match &b.from {
        BrowFrom::None => return Ok(()),
        BrowFrom::Link => None,
        BrowFrom::Game(n) => {
            let all = game.images("UMii_Hylia_Face_Edit")?;
            Some((all.get(&format!("Brow_L_Alb.{n:02}")).context("the game hasn't that brow")?.clone(), true))
        }
        BrowFrom::File(p) => Some((files.get(p, SKIN_LIGHT)?, false)),
    };
    // Link's own brows, moved, are read back from where his texture has them.
    let mut grid: HashMap<(i32, i32), Vec<([f32; 2], f32)>> = HashMap::new();
    if pic.is_none() {
        for i in (0..img.px.len()).filter(|i| !f.scalp[*i] && f.at[*i][2] > 0.06) {
            let p = [f.at[i][0] - BROW[0], f.at[i][1] - BROW[1]];
            grid.entry(((p[0] / CELL).floor() as i32, (p[1] / CELL).floor() as i32)).or_default().push((p, f.brow_mask[i]));
        }
    }
    let (sin, cos) = b.tilt.to_radians().sin_cos();
    for i in 0..img.px.len() {
        let at = f.at[i];
        if f.scalp[i] || at[0].is_nan() || at[2] < 0.04 || !(0.05..0.19).contains(&at[1]) {
            continue;
        }
        let (x, y) = (at[0] - BROW[0] - b.offset[0] / 1000., at[1] - BROW[1] - b.offset[1] / 1000.);
        let q = [(x * cos + y * sin) / b.size.max(0.1), (y * cos - x * sin) / (b.size * b.thickness).max(0.1)];
        let a = match &pic {
            Some((pic, from_game)) => {
                // A villager's brow fills a little over half of its picture.
                let (u, v) = (q[0] / 0.105 + 0.53, 0.5 - q[1] / 0.105);
                if !(0. ..1.).contains(&u) || !(0. ..1.).contains(&v) {
                    continue;
                }
                let s = pic.sample(u, v);
                if !from_game && b.colour.is_none() {
                    img.blend(i, rgb(bytes(s)), s[3]);
                    continue;
                }
                s[3]
            }
            None => {
                let (cx, cy) = ((q[0] / CELL).floor() as i32, (q[1] / CELL).floor() as i32);
                let (mut sum, mut w) = (0f32, 0f32);
                for (dx, dy) in (-1..=1).flat_map(|dy| (-1..=1).map(move |dx| (dx, dy))) {
                    for (p, m) in grid.get(&(cx + dx, cy + dy)).into_iter().flatten() {
                        let k = (-((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2)) / (CELL * CELL * 0.5)).exp();
                        sum += m * k;
                        w += k;
                    }
                }
                if w > 0.05 { sum / w } else { 0. }
            }
        };
        if a > 0.01 {
            img.blend(i, colour, a.min(1.));
        }
    }
    Ok(())
}

/// The player's pictures, read once, ready for a texture.
#[derive(Default)]
pub struct Pictures(HashMap<(PathBuf, u32), Arc<Image>>);

impl Pictures {
    pub fn get(&mut self, path: &std::path::Path, light: f32) -> Result<Arc<Image>> {
        let key = (path.to_path_buf(), light.to_bits());
        if let Some(i) = self.0.get(&key) {
            return Ok(i.clone());
        }
        let i = Image::load(&fs_err::read(path)?).with_context(|| format!("{} can't be used", path.display()))?;
        let i = Arc::new(stored_image(i, light));
        self.0.insert(key, i.clone());
        Ok(i)
    }
}

/// An eye: the iris and the white take the chosen colours.
pub fn eye(own: &Image, look: &Look, to: Option<Rgb>, files: &mut Pictures) -> Result<Image> {
    let e = &look.eyes;
    if to.is_none() && e.white.is_none() && e.iris_size == 1. && e.picture.is_none() {
        return Ok(own.clone());
    }
    let pic = e.picture.as_ref().map(|p| files.get(p, EYE_LIGHT)).transpose()?;
    let n = 256;
    let mut out = Image::new(n, n, [165, 165, 165, 255]);
    let bright = luma(linear([30, 110, 135]));
    let mix = |a: [u8; 4], b: [u8; 4], k: f32| -> [u8; 4] {
        std::array::from_fn(|i| (a[i] as f32 * (1. - k) + b[i] as f32 * k + 0.5) as u8)
    };
    let size = e.iris_size.clamp(0.3, 2.);
    for (i, p) in out.px.iter_mut().enumerate() {
        let (u, v) = (((i % n) as f32 + 0.5) / n as f32, ((i / n) as f32 + 0.5) / n as f32);
        let (x, y) = ((u - 0.5) / size + 0.5, (v - 0.5) / size + 0.5);
        let inside = (0. ..1.).contains(&x) && (0. ..1.).contains(&y);
        let mut o = bytes(if inside { own.sample(x, y) } else { own.sample(0.02, 0.02) });
        // The iris is an ellipse in the middle of the picture, half as wide.
        let r = (((x - 0.5) / 0.25).powi(2) + ((y - 0.5) / 0.28).powi(2)).sqrt();
        let iris = 1. - smooth(1.0, 1.08, r);
        if let Some(w) = e.white {
            o = mix(o, recolour(o, w, luma(linear([165, 165, 165]))), 1. - iris);
        }
        if let Some(pic) = &pic {
            let s = pic.sample(((x - 0.5) / 0.5 + 0.5).clamp(0., 0.999), ((y - 0.5) / 0.56 + 0.5).clamp(0., 0.999));
            o = mix(o, bytes([s[0], s[1], s[2], 1.]), s[3] * iris);
        }
        if let Some(to) = to {
            o = mix(o, recolour(o, to, bright), iris);
        }
        *p = [o[0], o[1], o[2], 255];
    }
    Ok(out)
}
