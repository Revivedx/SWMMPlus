//! Hair from the game's people or the player's files, fitted to Link's head and to what he wears on it.

use std::sync::Arc;

use anyhow_ext::{Context, Result, bail};
use rayon::prelude::*;

use super::{
    face::{self, HEAD, LINK_HAIR, NPC_SCALE, Pictures},
    game::Game,
    image::Image,
    import,
    look::{Hair, HairFrom, Place, Rgb},
    math::*,
    mesh::{self, Tris, Weights},
    ray,
};

/// A mesh around the head bone, in metres, with its pictures.
#[derive(Clone, Debug)]
pub struct Part {
    pub tris: Tris,
    pub colour: Option<Arc<Image>>,
    pub normal: Option<Arc<Image>>,
    pub shine: Option<Arc<Image>>,
    pub shade: Option<Arc<Image>>,
}

fn is_hair(material: &str) -> bool {
    let m = material.to_lowercase();
    m.contains("hair") && !["hairband", "chair", "hairshort", "hair_acc"].iter().any(|x| m.contains(x))
}

pub fn of_game(game: &Game, name: &str) -> Result<Part> {
    let file = game.parts(name)?;
    let m = file
        .models
        .iter()
        .find(|m| m.shapes.iter().any(|s| is_hair(&m.materials[s.material as usize].name)))
        .with_context(|| format!("{name} has no hair"))?;
    let rest = mesh::rest(&m.skeleton);
    let bone = |n: &str| m.skeleton.bones.iter().position(|b| b.name == n).map(|i| rest[i].pos());
    let (head, scale) = match bone("Head") {
        Some(h) => {
            let eye = ["Eyeball_L", "Eye_L", "Eye_Out_L", "Eyelid_U_L"].iter().find_map(|n| bone(n)).map(|e| e[1] - h[1]);
            // Link's eyes are 7 cm over the bone.
            (h, eye.filter(|e| *e > 0.01).map_or(NPC_SCALE, |e| (0.0702 / e).clamp(0.02, 2.)))
        }
        None => ([0.; 3], NPC_SCALE),
    };
    let mut tris = Tris::default();
    let mut material = None;
    for s in &m.shapes {
        let mat = &m.materials[s.material as usize];
        if is_hair(&mat.name) {
            tris.append(&mesh::read(m, s, &rest)?);
            material.get_or_insert(mat);
        }
    }
    // Heads that aren't shaped like his: a size and a height that sit well on him.
    let (size, up) = match name {
        "Npc_Shiekah_Impa" => (0.74, 0.0),
        "Npc_Scientist_M_000" => (0.88, 0.0),
        "Npc_Shiekah_Artist" => (1., -0.030),
        "Enemy_Assassin_Soldier" => (1., -0.035),
        _ => (1., 0.),
    };
    let middle = [0., 0.1, 0.];
    tris.pos.iter_mut().for_each(|p| {
        *p = add(mul(sub(mul(sub(*p, head), scale), middle), size), add(middle, [0., up, 0.]));
    });
    let images = game.images(name).unwrap_or_default();
    let texture = |starts: &str| {
        let mat = material?;
        let i = mat.samplers.iter().position(|s| s.0.starts_with(starts))?;
        images.get(mat.textures.get(i)?).cloned()
    };
    let (mut colour, mut shade) = (texture("_a0"), texture("_ao0"));
    if let Some(white) = colour.take_if(|c| mean_light(c) > 0.6) {
        // The game colours these when it draws them.
        shade.get_or_insert(white);
        if name.contains("Gerudo") {
            let mut red = (**shade.as_ref().context("no shade")?).clone();
            red.px.iter_mut().for_each(|p| *p = face::recolour(*p, [122, 34, 30], 1.));
            colour = Some(Arc::new(red));
        }
    }
    Ok(Part { tris, colour, normal: texture("_n0"), shine: texture("_s0"), shade })
}

pub fn load(game: &Game, hair: &Hair, files: &mut Pictures) -> Result<Option<Part>> {
    let mut part = match &hair.from {
        HairFrom::Link | HairFrom::None => return Ok(None),
        HairFrom::Game(n) => of_game(game, n)?,
        HairFrom::File(p) => {
            let mut p = import::load(p)?;
            p.colour = p.colour.map(|c| Arc::new(face::stored_image(Arc::unwrap_or_clone(c), face::HAIR_LIGHT)));
            p
        }
    };
    if part.tris.idx.is_empty() {
        bail!("that hair has no triangles");
    }
    if let Some(p) = &hair.texture {
        part.colour = Some(files.get(p, face::HAIR_LIGHT)?);
    }
    if hair.two_sided {
        let mut back = part.tris.clone();
        back.idx.chunks_exact_mut(3).for_each(|t| t.swap(1, 2));
        back.nrm.iter_mut().for_each(|n| *n = mul(*n, -1.));
        part.tris.append(&back);
    }
    Ok(Some(part))
}

/// Puts a part where the player wants it. `pivot` is what it grows and turns around.
pub fn place(t: &mut Tris, p: &Place, pivot: V3) {
    if *p == Place::default() {
        return;
    }
    let s: V3 = std::array::from_fn(|k| (p.size * p.stretch[k]).clamp(0.05, 20.));
    let turn = M34::euler(p.turn.map(f32::to_radians));
    let to = add(pivot, p.offset.map(|c| c / 100.));
    t.transform(&M34::translate(to).after(&turn).after(&M34::scale(s)).after(&M34::translate(mul(pivot, -1.))));
}

/// The three pictures of the hair's material: colour, bumps and shine.
pub fn pictures(part: &Part, hair: &Hair) -> [Image; 3] {
    let to = hair.colour;
    let colour = match (&part.colour, to) {
        (Some(c), None) => (**c).clone(),
        (Some(c), Some(to)) => {
            let mut c = (**c).clone();
            let mean = mean_light(&c);
            c.px.iter_mut().for_each(|p| *p = face::recolour(*p, to, mean));
            c
        }
        (None, to) => {
            let to = to.unwrap_or(LINK_HAIR);
            match &part.shade {
                Some(s) => {
                    let mut c = (**s).clone();
                    for p in &mut c.px {
                        // Some pictures keep the shade in the alpha alone.
                        let k = 0.45 + 0.55 * p[0].min(p[3]).max(60) as f32 / 255.;
                        let o = face::srgb(mul(face::linear(to), k));
                        *p = [o[0], o[1], o[2], 255];
                    }
                    c
                }
                None => Image::new(64, 64, [to[0], to[1], to[2], 255]),
            }
        }
    };
    let mut colour = square(colour, 512);
    colour.px.iter_mut().for_each(|p| p[3] = 255);
    let mut normal = square(part.normal.as_deref().cloned().unwrap_or_else(|| Image::new(16, 16, [128, 128, 255, 255])), 512);
    for p in &mut normal.px {
        // Two-channel pictures leave out the third number.
        let (x, y) = (p[0] as f32 / 127.5 - 1., p[1] as f32 / 127.5 - 1.);
        let z = (1. - x * x - y * y).max(0.).sqrt();
        *p = [p[0], p[1], ((z + 1.) * 127.5) as u8, 255];
    }
    let shine = square(part.shine.as_deref().cloned().unwrap_or_else(|| Image::new(16, 16, [110; 4])), 512);
    [colour, normal, shine]
}

/// Sides that are powers of two, up to `most`.
fn square(i: Image, most: usize) -> Image {
    let fit = |n: usize| n.next_power_of_two().clamp(4, most);
    let (w, h) = (fit(i.w), fit(i.h));
    i.resized(w, h)
}

fn mean_light(i: &Image) -> f32 {
    let (s, n) = i.px.iter().filter(|p| p[3] > 127).fold((0f64, 0usize), |(s, n), p| {
        (s + face::luma(face::linear([p[0], p[1], p[2]])) as f64, n + 1)
    });
    (s / n.max(1) as f64) as f32
}

/// The colour the brows and the scalp take from the hair.
pub fn main_colour(part: Option<&Part>, hair: &Hair) -> Rgb {
    if let Some(c) = hair.colour {
        return c;
    }
    let Some(c) = part.and_then(|p| p.colour.as_ref()) else { return LINK_HAIR };
    let (s, n) = c.px.iter().filter(|p| p[3] > 127).fold(([0f64; 3], 0usize), |(s, n), p| {
        let l = face::linear([p[0], p[1], p[2]]);
        (std::array::from_fn(|k| s[k] + l[k] as f64), n + 1)
    });
    if n == 0 { LINK_HAIR } else { face::srgb(s.map(|x| (x / n as f64) as f32)) }
}

/// From 0 at `a` to 1 at `b`, with no corners.
fn ramp(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

/// The bones that carry what hangs far from Link's own hair, where the headgear has them.
#[derive(Clone, Copy, Default)]
pub struct Hang {
    pub neck: Option<u16>,
    /// The one bone that swings behind the head.
    pub tail: Option<u16>,
}

/// Hair moves with the bones of the hair it takes the place of: each vertex follows the nearest old ones, and the
/// head for the rest. `smooth[bone]` says which bones can. Those bones are for locks of a few centimetres: a braid down
/// to the knees would be torn apart by them, so what's far from the old hair moves in one piece, with the neck.
pub fn follow(new: &mut Tris, old: &Tris, head: u16, hang: Hang, smooth: &[bool], movement: f32) {
    let most = movement.clamp(0., 1.);
    new.weights = new
        .pos
        .par_iter()
        .map(|p| {
            let mut near = [(f32::MAX, usize::MAX); 8];
            if most > 0. {
                for (i, q) in old.pos.iter().enumerate() {
                    let d = sub(*p, *q);
                    let d = dot(d, d);
                    if d < near[7].0 {
                        near[7] = (d, i);
                        let mut k = 7;
                        while k > 0 && near[k].0 < near[k - 1].0 {
                            near.swap(k, k - 1);
                            k -= 1;
                        }
                    }
                }
            }
            let mut sums: Vec<(u16, f32)> = vec![(head, 0.)];
            let mut add = |b: u16, w: f32| match sums.iter_mut().find(|s| s.0 == b) {
                Some(s) => s.1 += w,
                None => sums.push((b, w)),
            };
            let m = if near[0].1 == usize::MAX { 0. } else { most * (1. - ramp(0.03, 0.10, near[0].0.sqrt())) };
            let mut total = 0.;
            for (d, i) in near.iter().filter(|n| n.1 != usize::MAX) {
                let k = 1. / (d + 1e-5);
                total += k;
                for (b, w) in old.weights[*i] {
                    if w > 0. {
                        let b = if smooth.get(b as usize).copied().unwrap_or(false) { b } else { head };
                        add(b, w * k);
                    }
                }
            }
            if total == 0. {
                add(head, 1.);
                total = 1.;
            }
            sums.iter_mut().for_each(|s| s.1 *= m / total);
            let low = if hang.neck.is_some() { ramp(0., -0.25, p[1]) } else { 0. };
            let tail = if hang.tail.is_some() { SWING * (most - m) * low } else { 0. };
            let rest = 1. - m - tail;
            for (b, w) in [(Some(head), rest * (1. - low)), (hang.neck, rest * low), (hang.tail, tail)] {
                let Some(b) = b.filter(|_| w > 0.) else { continue };
                match sums.iter_mut().find(|s| s.0 == b) {
                    Some(s) => s.1 += w,
                    None => sums.push((b, w)),
                }
            }
            sums.sort_by(|a, b| b.1.total_cmp(&a.1));
            let mut w: Weights = [(head, 0.); 4];
            for (o, s) in w.iter_mut().zip(&sums) {
                *o = *s;
            }
            let t: f32 = w.iter().map(|x| x.1).sum();
            w.iter_mut().for_each(|x| x.1 /= t.max(1e-6));
            w
        })
        .collect();
}

/// Keeps hair under what's worn over it, down to `low`. All the meshes are in head space.
pub fn tuck(hair: &mut Tris, hat: &Tris, skull: &Tris, low: f32, cut: &[bool]) {
    let cut = |k: usize| cut.get(k).copied().unwrap_or(false);
    if hat.idx.is_empty() {
        hair.retain(|_, i| !i.iter().any(|k| cut(*k as usize)));
        return;
    }
    let moved: Vec<V3> = hair
        .pos
        .par_iter()
        .map(|p| {
            // Chin straps and collars don't push hair aside.
            let much = ((p[1] - low) / 0.04).clamp(0., 1.);
            if much == 0. {
                return *p;
            }
            let v = sub(*p, MIDDLE);
            let (r, d) = (len(v), norm(v));
            let Some(out) = ray::farthest(hat, MIDDLE, d).filter(|out| r >= out - 0.004) else { return *p };
            let skin = ray::farthest(skull, MIDDLE, d).unwrap_or(0.5 * out);
            let to = (out - 0.006).max(skin.min(out) * 0.97).min(r);
            add(MIDDLE, mul(d, r + (to - r) * much))
        })
        .collect();
    // A braid or a bun that stands far out would be stretched, not hidden: it goes whole, with what hangs from it.
    let piece = pieces(hair);
    let count = piece.iter().max().map_or(0, |n| n + 1);
    let mut size = vec![0usize; count];
    let mut far = vec![0f32; count];
    let mut lost = vec![0usize; count];
    for (k, p) in piece.iter().enumerate() {
        size[*p] += 1;
        lost[*p] += cut(k) as usize;
        far[*p] = far[*p].max(len(sub(moved[k], hair.pos[k])));
    }
    let largest = size.iter().copied().max().unwrap_or(0);
    let mut gone: Vec<bool> = (0..count).map(|p| (far[p] > 0.045 || lost[p] * 4 > size[p]) && size[p] * 3 < largest).collect();
    if gone.iter().any(|g| *g) {
        let touching = |a: usize, b: usize| {
            let of = |x: usize| piece.iter().enumerate().filter(move |(_, p)| **p == x).map(|(k, _)| hair.pos[k]);
            of(a).any(|p| of(b).any(|q| len(sub(p, q)) < 0.035))
        };
        let top = |x: usize| {
            piece.iter().enumerate().filter(|(_, p)| **p == x).map(|(k, _)| hair.pos[k][1]).fold(f32::MIN, f32::max)
        };
        let mut todo: Vec<usize> = (0..count).filter(|p| gone[*p]).collect();
        while let Some(a) = todo.pop() {
            for b in 0..count {
                if !gone[b] && size[b] * 3 < largest && top(b) < top(a) && touching(a, b) {
                    gone[b] = true;
                    todo.push(b);
                }
            }
        }
    }
    hair.pos = moved;
    hair.retain(|_, i| !gone[piece[i[0] as usize]] && !i.iter().any(|k| cut(*k as usize)));
}

/// Which loose piece of the mesh each vertex belongs to. Vertices in the same place are one.
fn pieces(t: &Tris) -> Vec<usize> {
    let mut at = std::collections::HashMap::new();
    let mut up: Vec<usize> = (0..t.pos.len())
        .map(|k| *at.entry(t.pos[k].map(|x| (x * 20_000.).round() as i32)).or_insert(k))
        .collect();
    fn root(up: &mut [usize], mut k: usize) -> usize {
        while up[k] != k {
            up[k] = up[up[k]];
            k = up[k];
        }
        k
    }
    for c in t.idx.chunks_exact(3) {
        let a = root(&mut up, c[0] as usize);
        for k in [c[1], c[2]] {
            let b = root(&mut up, k as usize);
            up[b] = a;
        }
    }
    let mut number = std::collections::HashMap::new();
    (0..up.len())
        .map(|k| {
            let (r, next) = (root(&mut up, k), number.len());
            *number.entry(r).or_insert(next)
        })
        .collect()
}

/// How much of the tail bone's swing long hair takes.
const SWING: f32 = 0.3;

const MIDDLE: V3 = [0., 0.065, 0.];

/// Headgear comes with Link's hair cut away where it doesn't fit, such as behind a mask. Marks the vertices of the new hair there:
/// `whole` is his hair with nothing on, `left` what the headgear leaves of it.
pub fn trim(hair: &Tris, whole: &Tris, left: &Tris) -> Vec<bool> {
    let directions = |t: &Tris| -> Vec<V3> { t.pos.iter().map(|p| norm(sub(*p, MIDDLE))).collect() };
    let (whole, left) = (directions(whole), directions(left));
    let closest = |l: &[V3], d: V3| l.iter().map(|o| dot(*o, d)).fold(-1., f32::max);
    hair.pos
        .par_iter()
        .map(|p| {
            let d = norm(sub(*p, MIDDLE));
            p[1] > -0.06 && closest(&whole, d) > 0.97 && closest(&left, d) < 0.92
        })
        .collect()
}

/// From the model's rest pose to head space and back.
pub fn to_head(t: &mut Tris) {
    t.pos.iter_mut().for_each(|p| *p = sub(*p, HEAD));
}
pub fn from_head(t: &mut Tris) {
    t.pos.iter_mut().for_each(|p| *p = add(*p, HEAD));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn far_hair_moves_in_one_piece() {
        // A lock on each side of the head, bones 1 and 2; the neck is 3.
        let old = Tris {
            pos: vec![[-0.1, 0., 0.], [0.1, 0., 0.]],
            weights: vec![[(1, 1.), (0, 0.), (0, 0.), (0, 0.)], [(2, 1.), (0, 0.), (0, 0.), (0, 0.)]],
            ..Default::default()
        };
        let mut new = Tris { pos: vec![[-0.1, 0., 0.], [-0.05, -0.8, 0.], [0.05, -0.8, 0.]], ..Default::default() };
        follow(&mut new, &old, 0, Hang { neck: Some(3), tail: None }, &[true; 4], 0.7);
        let of = |k: usize, b: u16| new.weights[k].iter().filter(|w| w.0 == b).map(|w| w.1).sum::<f32>();
        assert!(of(0, 1) > 0.6);
        for k in [1, 2] {
            assert!((of(k, 3) - 1.).abs() < 1e-4, "{:?}", new.weights[k]);
        }
    }
}
