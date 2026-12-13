//! Rays against a triangle mesh.

use super::{math::*, mesh::Tris};

pub struct Hit {
    pub t: f32,
    pub tri: usize,
    pub k: V3,
}

/// Every place where the ray from `o` towards `d` goes through a triangle.
pub fn hits(m: &Tris, o: V3, d: V3, mut f: impl FnMut(Hit)) {
    for (n, c) in m.idx.chunks_exact(3).enumerate() {
        let [a, b, e] = [c[0], c[1], c[2]].map(|i| m.pos[i as usize]);
        let (e1, e2) = (sub(b, a), sub(e, a));
        let p = cross(d, e2);
        let det = dot(e1, p);
        if det.abs() < 1e-12 {
            continue;
        }
        let s = sub(o, a);
        let u = dot(s, p) / det;
        if !(-1e-4..=1.0001).contains(&u) {
            continue;
        }
        let q = cross(s, e1);
        let v = dot(d, q) / det;
        if v < -1e-4 || u + v > 1.0001 {
            continue;
        }
        let t = dot(e2, q) / det;
        if t > 1e-6 {
            f(Hit { t, tri: n, k: [1. - u - v, u, v] });
        }
    }
}

pub fn farthest(m: &Tris, o: V3, d: V3) -> Option<f32> {
    let mut best = None;
    hits(m, o, d, |h| best = Some(best.map_or(h.t, |b: f32| b.max(h.t))));
    best
}

pub fn nearest(m: &Tris, o: V3, d: V3) -> Option<Hit> {
    let mut best: Option<Hit> = None;
    hits(m, o, d, |h| {
        if best.as_ref().is_none_or(|b| h.t < b.t) {
            best = Some(h);
        }
    });
    best
}
