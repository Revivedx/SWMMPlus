//! Draws triangles with the processor alone: the editor's 3D view, the same on every system.

use std::sync::Arc;

use rayon::prelude::*;

use super::{image::Image, math::*, mesh::Tris};

#[derive(Clone, Debug)]
pub struct Part {
    pub tris: Arc<Tris>,
    pub texture: Option<Arc<Image>>,
    /// Multiplies the texture.
    pub tint: V3,
    /// Pixels with less alpha aren't drawn.
    pub cut: f32,
    pub shine: f32,
    /// How many times lighter than its texture it is in the light.
    pub light: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub target: V3,
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
}

const SUN: V3 = [1.02, 1., 0.9];
const SHADE: V3 = [0.9, 0.86, 0.76];

/// `back` is the background. Every pixel is the mean of `quality` by `quality` samples.
pub fn draw(parts: &[Part], cam: &Camera, w: usize, h: usize, quality: usize, back: [u8; 3]) -> Image {
    let q = quality.max(1);
    let (sw, sh) = (w * q, h * q);
    let (sy, cy) = cam.yaw.sin_cos();
    let (sp, cp) = cam.pitch.sin_cos();
    // The character looks along +Z; yaw 0 sees the face.
    let forward = [-sy * cp, -sp, -cy * cp];
    let right = [cy, 0., -sy];
    let up = cross(right, forward);
    let eye = sub(cam.target, mul(forward, cam.distance));
    let focal = sh as f32 / 2. / (0.35f32).tan();
    let light = norm(add(add(mul(right, -0.5), mul(up, 0.7)), mul(forward, -0.8)));
    let fill = norm(add(mul(right, 0.8), mul(forward, -0.3)));
    struct Tri<'a> {
        p: [[f32; 3]; 3],
        n: [V3; 3],
        uv: [[f32; 2]; 3],
        part: &'a Part,
    }
    let mut tris = Vec::new();
    for part in parts {
        let t = &part.tris;
        let at: Vec<[f32; 3]> = t
            .pos
            .iter()
            .map(|p| {
                let d = sub(*p, eye);
                let z = dot(d, forward).max(1e-4);
                [sw as f32 / 2. + dot(d, right) / z * focal, sh as f32 / 2. - dot(d, up) / z * focal, 1. / z]
            })
            .collect();
        for c in t.idx.chunks_exact(3) {
            let i = [c[0] as usize, c[1] as usize, c[2] as usize];
            tris.push(Tri { p: i.map(|k| at[k]), n: i.map(|k| t.nrm[k]), uv: i.map(|k| t.uv[k]), part });
        }
    }
    let back = back.map(|c| (c as f32 / 255.).powf(2.2));
    let mut px = vec![[0u8; 4]; w * h];
    // Each strip becomes pixels at once: all the samples of a large window would be hundreds of megabytes.
    let band = 16.max(h / 64);
    px.par_chunks_mut(w * band).enumerate().for_each(|(bi, out)| {
        let top = bi * band * q;
        let n = out.len() / w * q;
        let mut rows = vec![[0f32; 4]; sw * n];
        let mut depth = vec![0f32; rows.len()];
        for t in &tris {
            let [a, b, c] = t.p;
            let lo_y = a[1].min(b[1]).min(c[1]).floor().max(top as f32) as usize;
            let hi_y = (a[1].max(b[1]).max(c[1]).ceil().max(0.) as usize).min(top + n);
            if lo_y >= hi_y {
                continue;
            }
            let lo_x = a[0].min(b[0]).min(c[0]).floor().max(0.) as usize;
            let hi_x = (a[0].max(b[0]).max(c[0]).ceil().max(0.) as usize).min(sw);
            let area = (b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1]);
            if area.abs() < 1e-9 {
                continue;
            }
            for y in lo_y..hi_y {
                for x in lo_x..hi_x {
                    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                    let w1 = ((px - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (py - a[1])) / area;
                    let w2 = ((b[0] - a[0]) * (py - a[1]) - (px - a[0]) * (b[1] - a[1])) / area;
                    let w0 = 1. - w1 - w2;
                    if w0 < 0. || w1 < 0. || w2 < 0. {
                        continue;
                    }
                    let z = w0 * a[2] + w1 * b[2] + w2 * c[2];
                    let o = (y - top) * sw + x;
                    if z <= depth[o] {
                        continue;
                    }
                    let k = [w0 * a[2] / z, w1 * b[2] / z, w2 * c[2] / z];
                    let uv: [f32; 2] = std::array::from_fn(|i| (0..3).map(|j| k[j] * t.uv[j][i]).sum());
                    let s = t.part.texture.as_ref().map_or([1.; 4], |i| i.sample(uv[0], uv[1]));
                    if s[3] < t.part.cut {
                        continue;
                    }
                    depth[o] = z;
                    let mut nn = norm((0..3).fold([0.; 3], |acc, j| add(acc, mul(t.n[j], k[j]))));
                    if dot(nn, forward) > 0.2 {
                        nn = mul(nn, -1.);
                    }
                    // The game draws two tones with a hard edge; a little of the round shape is left to judge it.
                    let l = dot(nn, light);
                    let lit = ((l + 0.12) / 0.05).clamp(0., 1.);
                    let round = 0.86 + 0.14 * l.max(0.) + 0.10 * dot(nn, fill).max(0.);
                    let d: V3 = std::array::from_fn(|i| (SUN[i] * t.part.light * lit + SHADE[i] * (1. - lit)) * round);
                    let half = norm(sub(light, forward));
                    let sp = dot(nn, half).max(0.).powi(24) * t.part.shine * lit;
                    // The textures are sRGB: light them as what they mean.
                    rows[o] = [0, 1, 2, 3].map(|i| if i == 3 { 1. } else { s[i].powf(2.2) * t.part.tint[i] * d[i] + sp });
                }
            }
        }
        for (i, p) in out.iter_mut().enumerate() {
            let (x, y) = (i % w * q, i / w * q);
            let mut sum = [0f32; 3];
            for dy in 0..q {
                for dx in 0..q {
                    let c = rows[(y + dy) * sw + x + dx];
                    for k in 0..3 {
                        sum[k] += if c[3] > 0. { c[k].min(1.) } else { back[k] };
                    }
                }
            }
            let c = sum.map(|s| ((s / (q * q) as f32).powf(1. / 2.2) * 255. + 0.5) as u8);
            *p = [c[0], c[1], c[2], 255];
        }
    });
    Image { w, h, px }
}
