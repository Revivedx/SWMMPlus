//! Shapes of a game model as plain triangles in the model's rest pose, and back.

use anyhow_ext::{Context, Result, bail};

use super::math::*;
use crate::bfres::model::{Attribute, Buffer, Mesh, Model, Shape, Skeleton, VertexBuffer};

pub type Weights = [(u16, f32); 4];

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tris {
    pub pos: Vec<V3>,
    pub nrm: Vec<V3>,
    pub uv: Vec<[f32; 2]>,
    /// Bone indices of the skeleton the triangles came from, and how much each pulls.
    pub weights: Vec<Weights>,
    pub idx: Vec<u32>,
}

impl Tris {
    pub fn transform(&mut self, m: &M34) {
        let back = m.inverse();
        // The inverse transposed keeps normals right when the sizes differ by axis.
        let turn = |n: V3| norm(std::array::from_fn(|i| (0..3).map(|k| back.0[k][i] * n[k]).sum()));
        self.pos.iter_mut().for_each(|p| *p = m.point(*p));
        self.nrm.iter_mut().for_each(|n| *n = turn(*n));
        if dot(m.dir([1., 0., 0.]), cross(m.dir([0., 1., 0.]), m.dir([0., 0., 1.]))) < 0. {
            self.idx.chunks_exact_mut(3).for_each(|t| t.swap(1, 2));
        }
    }

    pub fn append(&mut self, o: &Tris) {
        let base = self.pos.len() as u32;
        self.pos.extend(&o.pos);
        self.nrm.extend(&o.nrm);
        self.uv.extend(&o.uv);
        self.weights.extend(&o.weights);
        self.idx.extend(o.idx.iter().map(|i| i + base));
    }

    pub fn bounds(&self) -> (V3, V3) {
        self.pos.iter().fold(([f32::MAX; 3], [f32::MIN; 3]), |(lo, hi), p| {
            (std::array::from_fn(|k| lo[k].min(p[k])), std::array::from_fn(|k| hi[k].max(p[k])))
        })
    }

    pub fn recompute_normals(&mut self) {
        let mut sums: std::collections::HashMap<[i32; 3], V3> = Default::default();
        let key = |p: V3| p.map(|x| (x * 20000.).round() as i32);
        for t in self.idx.chunks_exact(3) {
            let [a, b, c] = [t[0], t[1], t[2]].map(|i| self.pos[i as usize]);
            let n = cross(sub(b, a), sub(c, a));
            for p in [a, b, c] {
                let s = sums.entry(key(p)).or_default();
                *s = add(*s, n);
            }
        }
        self.nrm = self.pos.iter().map(|p| norm(sums.get(&key(*p)).copied().unwrap_or([0., 1., 0.]))).collect();
    }

    /// Drops the triangles `keep` says no to, and the vertices nobody uses then.
    pub fn retain(&mut self, keep: impl Fn(&Tris, [u32; 3]) -> bool) {
        let idx: Vec<u32> =
            self.idx.chunks_exact(3).filter(|t| keep(self, [t[0], t[1], t[2]])).flatten().copied().collect();
        let mut map = vec![u32::MAX; self.pos.len()];
        let mut out = Tris::default();
        for i in idx {
            let m = &mut map[i as usize];
            if *m == u32::MAX {
                *m = out.pos.len() as u32;
                out.pos.push(self.pos[i as usize]);
                out.nrm.push(self.nrm[i as usize]);
                out.uv.push(self.uv[i as usize]);
                out.weights.push(self.weights[i as usize]);
            }
            out.idx.push(*m);
        }
        *self = out;
    }
}

fn half(b: u16) -> f32 {
    let (s, e, m) = (b >> 15, (b >> 10 & 31) as i32, (b & 1023) as f32);
    let v = match e {
        0 => m / 1024. * 2f32.powi(-14),
        31 => f32::INFINITY,
        e => (1. + m / 1024.) * 2f32.powi(e - 15),
    };
    if s == 1 { -v } else { v }
}

fn to_half(v: f32) -> u16 {
    let b = v.to_bits();
    let s = (b >> 16 & 0x8000) as u16;
    let e = (b >> 23 & 255) as i32 - 112;
    let m = b & 0x7f_ffff;
    if e >= 31 {
        return s | 0x7bff;
    }
    if e <= 0 {
        if e < -10 {
            return s;
        }
        let m = m | 0x80_0000;
        let shift = 14 - e;
        return s | ((m + (1 << (shift - 1))) >> shift) as u16;
    }
    let r = ((e as u32) << 10 | m >> 13) + (m >> 12 & 1);
    s | r.min(0x7bff) as u16
}

/// One attribute of one vertex: up to four numbers, whole ones for the integer kinds.
fn fetch(d: &[u8], format: u32) -> Result<[f32; 4]> {
    let u8s = |n: usize, k: f32| -> [f32; 4] { std::array::from_fn(|i| if i < n { d[i] as f32 * k } else { 0. }) };
    let i8s = |n: usize| -> [f32; 4] { std::array::from_fn(|i| if i < n { (d[i] as i8 as f32 / 127.).max(-1.) } else { 0. }) };
    let u = |i: usize| u16::from_le_bytes([d[2 * i], d[2 * i + 1]]);
    let f = |i: usize| f32::from_le_bytes([d[4 * i], d[4 * i + 1], d[4 * i + 2], d[4 * i + 3]]);
    Ok(match format {
        0x1505 => [half(u(0)), half(u(1)), half(u(2)), half(u(3))],
        0x1805 => [f(0), f(1), f(2), 1.],
        0x1905 => [f(0), f(1), f(2), f(3)],
        0x1705 => [f(0), f(1), 0., 0.],
        0x1205 => [half(u(0)), half(u(1)), 0., 0.],
        0x1201 => [u(0) as f32 / 65535., u(1) as f32 / 65535., 0., 0.],
        0x1202 => [(u(0) as i16 as f32 / 32767.).max(-1.), (u(1) as i16 as f32 / 32767.).max(-1.), 0., 0.],
        0x0e02 => {
            let b = u32::from_le_bytes([d[0], d[1], d[2], d[3]]);
            let c = |s: u32| (((b >> s & 1023) as i32) << 22 >> 22) as f32 / 511.;
            [c(0).max(-1.), c(10).max(-1.), c(20).max(-1.), 0.]
        }
        0x0b02 => i8s(4),
        0x0902 => i8s(2),
        0x0b01 => u8s(4, 1. / 255.),
        0x0901 => u8s(2, 1. / 255.),
        0x0201 => u8s(1, 1. / 255.),
        0x0b03 => u8s(4, 1.),
        0x0903 => u8s(2, 1.),
        0x0203 => u8s(1, 1.),
        f => bail!("vertex format {f:#x} isn't known"),
    })
}

fn size_of(format: u32) -> Result<usize> {
    Ok(match format >> 8 {
        0x02 => 1,
        0x09 => 2,
        0x0b | 0x0e | 0x12 => 4,
        0x15 | 0x17 => 8,
        0x18 => 12,
        0x19 => 16,
        f => bail!("vertex format {f:#x} isn't known"),
    })
}

fn store(v: [f32; 4], format: u32) -> Result<Vec<u8>> {
    let sn = |x: f32, m: f32| (x.clamp(-1., 1.) * m).round();
    Ok(match format {
        0x1505 => v.iter().flat_map(|x| to_half(*x).to_le_bytes()).collect(),
        0x1205 => v[..2].iter().flat_map(|x| to_half(*x).to_le_bytes()).collect(),
        0x1201 => v[..2].iter().flat_map(|x| ((x.clamp(0., 1.) * 65535.).round() as u16).to_le_bytes()).collect(),
        0x1202 => v[..2].iter().flat_map(|x| (sn(*x, 32767.) as i16).to_le_bytes()).collect(),
        0x0e02 => {
            let c = |x: f32| (sn(x, 511.) as i32 & 1023) as u32;
            (c(v[0]) | c(v[1]) << 10 | c(v[2]) << 20).to_le_bytes().to_vec()
        }
        0x0b02 => v.iter().map(|x| sn(*x, 127.) as i8 as u8).collect(),
        0x0b01 => v.iter().map(|x| (x.clamp(0., 1.) * 255.).round() as u8).collect(),
        0x0b03 => v.iter().map(|x| *x as u8).collect(),
        0x0903 => v[..2].iter().map(|x| *x as u8).collect(),
        0x0203 => vec![v[0] as u8],
        0x1805 => v[..3].iter().flat_map(|x| x.to_le_bytes()).collect(),
        f => bail!("vertex format {f:#x} can't be written"),
    })
}

/// Every vertex's value of an attribute, or nothing when the shape hasn't it.
pub fn attribute(v: &VertexBuffer, name: &str) -> Result<Option<Vec<[f32; 4]>>> {
    let Some(a) = v.attributes.iter().find(|a| a.name == name) else { return Ok(None) };
    let b = v.buffers.get(a.buffer as usize).context("a vertex buffer is missing")?;
    let size = size_of(a.format)?;
    (0..v.vertex_count as usize)
        .map(|i| {
            let o = i * b.stride as usize + a.offset as usize;
            fetch(b.data.get(o..o + size).context("a vertex buffer is cut short")?, a.format)
        })
        .collect::<Result<Vec<_>>>()
        .map(Some)
}

/// Writes one attribute back where it was.
pub fn set_attribute(v: &mut VertexBuffer, name: &str, values: &[[f32; 4]]) -> Result<()> {
    let a = v.attributes.iter().find(|a| a.name == name).context("the shape hasn't that attribute")?.clone();
    let b = &mut v.buffers[a.buffer as usize];
    for (i, x) in values.iter().enumerate() {
        let bytes = store(*x, a.format)?;
        let o = i * b.stride as usize + a.offset as usize;
        b.data.get_mut(o..o + bytes.len()).context("a vertex buffer is cut short")?.copy_from_slice(&bytes);
    }
    Ok(())
}

pub fn local(b: &crate::bfres::model::Bone) -> M34 {
    let s = &b.srt;
    let r = if b.flags & 0x7000 == 0x1000 { M34::euler([s[3], s[4], s[5]]) } else { M34::quaternion([s[3], s[4], s[5], s[6]]) };
    M34::translate([s[7], s[8], s[9]]).after(&r).after(&M34::scale([s[0], s[1], s[2]]))
}

/// Where each bone is, in the model's space, at rest.
pub fn rest(s: &Skeleton) -> Vec<M34> {
    let mut out: Vec<M34> = Vec::with_capacity(s.bones.len());
    for b in &s.bones {
        let m = local(b);
        out.push(match out.get(b.parent as usize) {
            Some(p) => p.after(&m),
            None => m,
        });
    }
    out
}

pub fn read(m: &Model, shape: &Shape, rest: &[M34]) -> Result<Tris> {
    let v = m.vertex_buffers.get(shape.vertex_buffer as usize).context("a shape without vertices")?;
    let p = attribute(v, "_p0")?.context("a shape without positions")?;
    let n = attribute(v, "_n0")?.unwrap_or_else(|| vec![[0., 1., 0., 0.]; p.len()]);
    let uv = attribute(v, "_u0")?.unwrap_or_else(|| vec![[0.; 4]; p.len()]);
    let (i0, w0) = (attribute(v, "_i0")?, attribute(v, "_w0")?);
    let count = shape.vertex_skin_count as usize;
    let mut t = Tris { uv: uv.iter().map(|c| [c[0], c[1]]).collect(), ..Default::default() };
    for k in 0..p.len() {
        let mut w: Weights = [(shape.bone, 0.); 4];
        match &i0 {
            Some(i0) if count > 0 => {
                for j in 0..count.min(4) {
                    let bone = *m.skeleton.matrix_to_bone.get(i0[k][j] as usize).context("a vertex names a bone that isn't there")?;
                    w[j] = (bone, if count == 1 { 1. } else { w0.as_ref().map_or(0., |w| w[k][j]) });
                }
            }
            _ => w[0].1 = 1.,
        }
        // Shapes tied to a single bone are stored around that bone.
        let at = if count <= 1 { *rest.get(w[0].0 as usize).context("a bone is missing")? } else { M34::ID };
        t.pos.push(at.point([p[k][0], p[k][1], p[k][2]]));
        t.nrm.push(norm(at.dir([n[k][0], n[k][1], n[k][2]])));
        t.weights.push(w);
    }
    let mesh = shape.meshes.first().context("a shape without triangles")?;
    let width = match mesh.index_format {
        0 => 1,
        1 => 2,
        _ => 4,
    };
    t.idx = mesh
        .indices
        .chunks_exact(width)
        .take(mesh.index_count as usize)
        .map(|c| c.iter().rev().fold(0u32, |a, b| a << 8 | *b as u32) + mesh.first_vertex)
        .collect();
    if t.idx.iter().any(|i| *i as usize >= t.pos.len()) {
        bail!("a triangle names a vertex that isn't there");
    }
    Ok(t)
}

fn tangents(t: &Tris) -> Vec<[f32; 4]> {
    let mut sums = vec![([0f32; 3], [0f32; 3]); t.pos.len()];
    for c in t.idx.chunks_exact(3) {
        let [a, b, d] = [c[0] as usize, c[1] as usize, c[2] as usize];
        let (e1, e2) = (sub(t.pos[b], t.pos[a]), sub(t.pos[d], t.pos[a]));
        let (u1, v1) = (t.uv[b][0] - t.uv[a][0], t.uv[b][1] - t.uv[a][1]);
        let (u2, v2) = (t.uv[d][0] - t.uv[a][0], t.uv[d][1] - t.uv[a][1]);
        let det = u1 * v2 - u2 * v1;
        if det.abs() < 1e-12 {
            continue;
        }
        let tan = mul(sub(mul(e1, v2), mul(e2, v1)), 1. / det);
        let bi = mul(sub(mul(e2, u1), mul(e1, u2)), 1. / det);
        for i in [a, b, d] {
            sums[i].0 = add(sums[i].0, tan);
            sums[i].1 = add(sums[i].1, bi);
        }
    }
    sums.iter()
        .zip(&t.nrm)
        .map(|((tan, bi), n)| {
            let mut x = sub(*tan, mul(*n, dot(*n, *tan)));
            if len(x) < 1e-9 {
                x = cross(*n, if n[0].abs() < 0.9 { [1., 0., 0.] } else { [0., 1., 0.] });
            }
            let x = norm(x);
            [x[0], x[1], x[2], if dot(cross(*n, x), *bi) < 0. { -1. } else { 1. }]
        })
        .collect()
}

/// Turns `t` into a shape of `m` that looks like `like` (its material and flags) with the attributes of `old`. With
/// `skinned` the weights name bones of `m`'s skeleton that move vertices smoothly; without, the triangles are around
/// `like`'s bone, which holds them. At most 65,535 vertices.
pub fn write(m: &mut Model, like: &Shape, old: &VertexBuffer, name: &str, t: &Tris, skinned: bool) -> Result<Shape> {
    if t.pos.is_empty() || t.idx.is_empty() {
        bail!("{name} has no triangles");
    }
    if t.pos.len() > 0xffff {
        bail!("{name} has {} vertices; a shape takes 65,535", t.pos.len());
    }
    let smooth = m.skeleton.smooth_count as usize;
    let matrix = |bone: u16| m.skeleton.matrix_to_bone[..smooth].iter().position(|b| *b == bone);
    let mut used: Vec<u16> =
        if skinned { t.weights.iter().flatten().filter(|w| w.1 > 0.).map(|w| w.0).collect() } else { vec![] };
    used.sort_unstable();
    used.dedup();
    if let Some(b) = used.iter().find(|b| matrix(**b).is_none()) {
        bail!("the model can't move vertices with its bone {b}");
    }
    let tan = tangents(t);
    let colour = match attribute(old, "_c0")? {
        Some(c) => std::array::from_fn(|k| c.iter().map(|x| x[k]).sum::<f32>() / c.len().max(1) as f32),
        None => [1.; 4],
    };
    let uv_fits = t.uv.iter().flatten().all(|x| (0. ..=1.).contains(x));
    let mut attributes = Vec::new();
    let mut values: Vec<(u32, Vec<[f32; 4]>)> = Vec::new();
    let mut offset = 0u16;
    for a in &old.attributes {
        let (format, v): (u32, Vec<[f32; 4]>) = match a.name.as_str() {
            "_p0" => (0x1505, t.pos.iter().map(|p| [p[0], p[1], p[2], 1.]).collect()),
            "_n0" => (0x0e02, t.nrm.iter().map(|p| [p[0], p[1], p[2], 0.]).collect()),
            "_t0" => (0x0b02, tan.clone()),
            "_b0" => (
                0x0b02,
                tan.iter()
                    .zip(&t.nrm)
                    .map(|(x, n)| {
                        let b = mul(cross(*n, [x[0], x[1], x[2]]), x[3]);
                        [b[0], b[1], b[2], x[3]]
                    })
                    .collect(),
            ),
            "_c0" => (0x0b01, vec![colour; t.pos.len()]),
            n if n.starts_with("_u") => {
                (if uv_fits { 0x1201 } else { 0x1205 }, t.uv.iter().map(|u| [u[0], u[1], 0., 0.]).collect())
            }
            "_i0" | "_w0" => continue,
            n => bail!("{name}: the game's shape has an attribute {n} this can't fill"),
        };
        attributes.push(Attribute { name: a.name.clone(), buffer: 0, offset, format, gx2_format: 0 });
        offset += size_of(format)? as u16;
        values.push((format, v));
    }
    // Four bones a vertex, with weights that add up to exactly 255.
    let (mut i0, mut w0) = (Vec::new(), Vec::new());
    for w in t.weights.iter().filter(|_| skinned) {
        let sum: f32 = w.iter().map(|x| x.1).sum();
        let mut q = w.map(|x| (x.1 / sum.max(1e-6) * 255.).round() as i32);
        let top = (0..4).max_by_key(|k| q[*k]).unwrap_or(0);
        q[top] += 255 - q.iter().sum::<i32>();
        i0.push(std::array::from_fn(|k| matrix(w[k].0).unwrap_or(0) as f32));
        w0.push(q.map(|x| x as f32 / 255.));
    }
    for (n, format, v) in [("_i0", 0x0b03, i0), ("_w0", 0x0b01, w0)].into_iter().filter(|_| skinned) {
        attributes.push(Attribute { name: n.into(), buffer: 0, offset, format, gx2_format: 0 });
        offset += 4;
        values.push((format, v));
    }
    let mut data = Vec::with_capacity(offset as usize * t.pos.len());
    for k in 0..t.pos.len() {
        for (format, v) in &values {
            data.extend(store(v[k], *format)?);
        }
    }
    let (lo, hi) = t.bounds();
    let centre = mul(add(lo, hi), 0.5);
    let extent = mul(sub(hi, lo), 0.5);
    let mut boxes = Vec::new();
    for _ in 0..2 {
        boxes.extend(centre);
        boxes.extend(extent);
    }
    m.vertex_buffers.push(VertexBuffer {
        vertex_count: t.pos.len() as u32,
        skin_count: if skinned { 4 } else { 0 },
        attributes,
        buffers: vec![Buffer { stride: offset as u32, data }],
    });
    let old_mesh = like.meshes.first().context("a shape without triangles")?;
    Ok(Shape {
        name: name.into(),
        flags: like.flags,
        index: 0,
        material: like.material,
        bone: like.bone,
        vertex_buffer: m.vertex_buffers.len() as u16 - 1,
        skin_bones: if skinned { used } else { vec![like.bone] },
        vertex_skin_count: if skinned { 4 } else { 0 },
        target_attributes: like.target_attributes,
        meshes: vec![Mesh {
            primitive: old_mesh.primitive,
            index_format: 1,
            index_count: t.idx.len() as u32,
            first_vertex: 0,
            sub_meshes: vec![(0, t.idx.len() as u32)],
            indices: t.idx.iter().flat_map(|i| (*i as u16).to_le_bytes()).collect(),
        }],
        bounding_boxes: boxes,
        radii: vec![t.pos.iter().map(|p| len(*p)).fold(0., f32::max)],
    })
}

/// Drops the shapes `keep` says no to with their vertices, and numbers the rest again.
pub fn retain_shapes(m: &mut Model, keep: impl Fn(&Shape) -> bool) {
    m.shapes.retain(|s| keep(s));
    let old = std::mem::take(&mut m.vertex_buffers);
    let mut map: Vec<Option<u16>> = vec![None; old.len()];
    for (i, s) in m.shapes.iter_mut().enumerate() {
        s.index = i as u16;
        let v = s.vertex_buffer as usize;
        s.vertex_buffer = *map[v].get_or_insert_with(|| {
            m.vertex_buffers.push(old[v].clone());
            m.vertex_buffers.len() as u16 - 1
        });
    }
    m.total_vertices = m.vertex_buffers.iter().map(|v| v.vertex_count).sum();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_survive() {
        for v in [0f32, 1., -0.5, 0.1234, 1.6789, -0.00012, 65000.] {
            assert!((half(to_half(v)) - v).abs() <= v.abs() * 0.001 + 1e-7, "{v}");
        }
        let n = [0.6, -0.8, 0.];
        let back = fetch(&store([n[0], n[1], n[2], 0.], 0x0e02).unwrap(), 0x0e02).unwrap();
        assert!((0..3).all(|k| (back[k] - n[k]).abs() < 0.003));
    }
}
