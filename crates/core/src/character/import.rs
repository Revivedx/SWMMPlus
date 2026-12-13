//! Hair of the player's own: .obj, .gltf and .glb files, brought to the size and place of Link's head.

use std::{collections::HashMap, path::Path, sync::Arc};

use anyhow_ext::{Context, Result, bail};
use serde_json::Value;

use super::{face::{linear, srgb}, hair::Part, image::Image, math::*, mesh::Tris};

/// More than this and the mesh is thinned out: the game draws it up to four times a frame.
const MOST: usize = 20_000;

pub fn load(path: &Path) -> Result<Part> {
    let size = fs_err::metadata(path)?.len();
    if size > 256 << 20 {
        bail!("that file is too large");
    }
    let data = fs_err::read(path)?;
    let dir = path.parent().unwrap_or(Path::new("."));
    let kind = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    let (mut tris, colour) = match kind.as_str() {
        "obj" => obj(&String::from_utf8_lossy(&data), dir)?,
        "glb" | "gltf" => gltf(&data, dir)?,
        k => bail!("{k} files can't be imported: use .obj, .gltf or .glb"),
    };
    if tris.idx.is_empty() {
        bail!("there are no triangles in that file");
    }
    let colour = clear(&mut tris, colour);
    if tris.pos.iter().flatten().any(|x| !x.is_finite()) {
        bail!("that file has points that aren't numbers");
    }
    fit(&mut tris);
    thin(&mut tris, MOST);
    Ok(Part { tris, colour: colour.map(Arc::new), normal: None, shine: None, shade: None })
}

/// What the materials of a model look like, and which one each vertex has.
#[derive(Default)]
struct Paints {
    all: Vec<Option<Image>>,
    of: Vec<usize>,
}

/// A material with one colour. The plain grey or white every program starts with isn't anyone's choice.
fn plain(c: V3) -> Option<Image> {
    let o = srgb(c.map(|x| x.clamp(0., 1.)));
    let chosen = c[0] < 0.6 || (c[0] - c[1]).abs() > 0.02 || (c[1] - c[2]).abs() > 0.02;
    chosen.then(|| Image::new(8, 8, [o[0], o[1], o[2], 255]))
}

impl Paints {
    /// One picture for all of it: the game's hair has a single material.
    fn join(self, t: &mut Tris) -> Option<Image> {
        let mut used: Vec<usize> = self.of.clone();
        used.sort_unstable();
        used.dedup();
        let some: Vec<&Image> = used.iter().filter_map(|m| self.all.get(*m)?.as_ref()).collect();
        if some.len() < 2 && used.len() < 2 {
            return some.first().map(|i| (*i).clone());
        }
        let first = (*some.first()?).clone();
        const CELL: usize = 512;
        let side = (1..).find(|n| n * n >= used.len()).unwrap_or(1);
        let mut out = Image::new(side * CELL, side * CELL, [0, 0, 0, 255]);
        let blank = Image::new(8, 8, first.px[0]);
        for (k, m) in used.iter().enumerate() {
            let cell = self.all.get(*m).and_then(Option::as_ref).unwrap_or(&blank).resized(CELL, CELL);
            for y in 0..CELL {
                let to = (k / side * CELL + y) * out.w + k % side * CELL;
                out.px[to..to + CELL].copy_from_slice(&cell.px[y * CELL..(y + 1) * CELL]);
            }
        }
        // Pictures that repeat can't in a cell: each triangle goes to its first repeat.
        let mut pos = Tris::default();
        for c in t.idx.chunks_exact(3) {
            let uv: [[f32; 2]; 3] = std::array::from_fn(|i| t.uv[c[i] as usize]);
            let low: [f32; 2] = std::array::from_fn(|a| uv.iter().map(|u| u[a]).fold(f32::MAX, f32::min).floor());
            let k = used.iter().position(|m| *m == self.of[c[0] as usize]).unwrap_or(0);
            for (i, v) in c.iter().enumerate() {
                let v = *v as usize;
                let inside = |a: usize| (uv[i][a] - low[a]).clamp(0.004, 0.996);
                pos.idx.push(pos.pos.len() as u32);
                pos.pos.push(t.pos[v]);
                pos.nrm.push(t.nrm[v]);
                pos.weights.push(t.weights[v]);
                pos.uv.push([((k % side) as f32 + inside(0)) / side as f32, ((k / side) as f32 + inside(1)) / side as f32]);
            }
        }
        // Back to shared vertices.
        let mut seen = HashMap::new();
        let mut new = Tris::default();
        for v in 0..pos.pos.len() {
            let key = (pos.pos[v].map(f32::to_bits), pos.nrm[v].map(f32::to_bits), pos.uv[v].map(f32::to_bits));
            let i = *seen.entry(key).or_insert_with(|| {
                new.pos.push(pos.pos[v]);
                new.nrm.push(pos.nrm[v]);
                new.uv.push(pos.uv[v]);
                new.weights.push(pos.weights[v]);
                new.pos.len() as u32 - 1
            });
            new.idx.push(i);
        }
        *t = new;
        Some(out)
    }
}

/// The game's hair has no see-through parts: what's clear is left out, and its colour doesn't bleed into the rest.
fn clear(t: &mut Tris, colour: Option<Image>) -> Option<Image> {
    let mut c = colour?;
    let (sum, n) = c.px.iter().filter(|p| p[3] > 127).fold(([0u64; 3], 0u64), |(s, n), p| {
        (std::array::from_fn(|k| s[k] + p[k] as u64), n + 1)
    });
    if n == 0 || n as usize == c.px.len() {
        c.px.iter_mut().for_each(|p| p[3] = 255);
        return Some(c);
    }
    let before = t.clone();
    t.retain(|t, i| {
        let uv = i.map(|k| t.uv[k as usize]);
        let at = |a: f32, b: f32| {
            let k = [1. - a - b, a, b];
            let u: [f32; 2] = std::array::from_fn(|x| (0..3).map(|j| k[j] * uv[j][x]).sum());
            c.sample(u[0], u[1])[3]
        };
        [(0.33, 0.33), (0.1, 0.1), (0.8, 0.1), (0.1, 0.8), (0.5, 0.5), (0.5, 0.), (0., 0.5)].iter().any(|(a, b)| at(*a, *b) > 0.3)
    });
    if t.idx.is_empty() {
        *t = before;
    }
    let mean: [u8; 3] = std::array::from_fn(|k| (sum[k] / n) as u8);
    for p in &mut c.px {
        if p[3] < 128 {
            *p = [mean[0], mean[1], mean[2], 255];
        }
        p[3] = 255;
    }
    Some(c)
}

/// Only files beside the model are read, whatever it names.
fn beside(dir: &Path, name: &str) -> Option<Vec<u8>> {
    let name = name.trim().replace('\\', "/");
    let path = Path::new(&name);
    if path.is_absolute() || path.components().any(|c| !matches!(c, std::path::Component::Normal(_) | std::path::Component::CurDir)) {
        return None;
    }
    fs_err::read(dir.join(path)).ok()
}

fn obj(text: &str, dir: &Path) -> Result<(Tris, Option<Image>)> {
    let (mut v, mut vt, mut vn) = (Vec::<V3>::new(), Vec::<[f32; 2]>::new(), Vec::<V3>::new());
    let mut t = Tris::default();
    let mut seen: HashMap<(usize, usize, usize, usize), u32> = HashMap::new();
    let mut names: HashMap<String, usize> = HashMap::new();
    let mut paints = Paints { all: vec![None], of: vec![] };
    let mut now = 0;
    let mut no_normals = false;
    for line in text.lines() {
        let mut w = line.split_whitespace();
        let nums = |w: &mut std::str::SplitWhitespace| -> [f32; 3] {
            std::array::from_fn(|_| w.next().and_then(|x| x.parse().ok()).unwrap_or(0.))
        };
        match w.next() {
            Some("v") => v.push(nums(&mut w)),
            Some("vn") => vn.push(nums(&mut w)),
            Some("vt") => {
                let n = nums(&mut w);
                vt.push([n[0], 1. - n[1]]);
            }
            Some("mtllib") => {
                let Some(m) = beside(dir, &line.trim_start()[6..]) else { continue };
                for l in String::from_utf8_lossy(&m).lines().map(str::trim) {
                    let (word, rest) = l.split_once(char::is_whitespace).unwrap_or((l, ""));
                    match word {
                        "newmtl" => {
                            names.insert(rest.trim().into(), paints.all.len());
                            paints.all.push(None);
                        }
                        "Kd" if paints.all.len() > 1 && paints.all.last().is_some_and(Option::is_none) => {
                            *paints.all.last_mut().context("no material")? = plain(nums(&mut rest.split_whitespace()));
                        }
                        "map_Kd" if paints.all.len() > 1 => {
                            if let Some(i) = beside(dir, rest).and_then(|d| Image::load(&d).ok()) {
                                *paints.all.last_mut().context("no material")? = Some(i);
                            }
                        }
                        _ => {}
                    }
                }
            }
            Some("usemtl") => now = names.get(line.trim_start()[6..].trim()).copied().unwrap_or(0),
            Some("f") => {
                let mut face = Vec::new();
                for c in w {
                    let mut p = c.split('/');
                    let mut at = |n: usize| -> usize {
                        match p.next().and_then(|x| x.parse::<i64>().ok()) {
                            Some(i) if i > 0 => i as usize,
                            Some(i) if i < 0 => (n as i64 + i + 1).max(0) as usize,
                            _ => 0,
                        }
                    };
                    let key = (at(v.len()), at(vt.len()), at(vn.len()), now);
                    let pos = *key.0.checked_sub(1).and_then(|i| v.get(i)).context("a face names a point that isn't there")?;
                    let next = t.pos.len() as u32;
                    face.push(*seen.entry(key).or_insert_with(|| {
                        t.pos.push(pos);
                        paints.of.push(now);
                        t.uv.push(key.1.checked_sub(1).and_then(|i| vt.get(i)).copied().unwrap_or([0.5; 2]));
                        match key.2.checked_sub(1).and_then(|i| vn.get(i)) {
                            Some(n) => t.nrm.push(norm(*n)),
                            None => {
                                no_normals = true;
                                t.nrm.push([0., 1., 0.]);
                            }
                        }
                        next
                    }));
                }
                for k in 2..face.len() {
                    t.idx.extend([face[0], face[k - 1], face[k]]);
                }
            }
            _ => {}
        }
    }
    t.weights = vec![[(0, 0.); 4]; t.pos.len()];
    if no_normals {
        t.recompute_normals();
    }
    let colour = paints.join(&mut t);
    Ok((t, colour))
}

fn base64(s: &str) -> Vec<u8> {
    let (mut out, mut acc, mut bits) = (Vec::new(), 0u32, 0);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        };
        acc = acc << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    out
}

struct Gltf<'a> {
    json: Value,
    blob: Option<&'a [u8]>,
    dir: &'a Path,
    buffers: Vec<Vec<u8>>,
}

impl Gltf<'_> {
    fn uri(&self, u: &str) -> Option<Vec<u8>> {
        match u.strip_prefix("data:") {
            Some(d) => d.split_once(";base64,").map(|x| base64(x.1)),
            None => beside(self.dir, &u.replace("%20", " ")),
        }
    }

    fn view(&self, n: &Value) -> Option<(&[u8], usize)> {
        let v = &self.json["bufferViews"][n.as_u64()? as usize];
        let b = self.buffers.get(v["buffer"].as_u64()? as usize)?;
        let at = v["byteOffset"].as_u64().unwrap_or(0) as usize;
        let len = v["byteLength"].as_u64()? as usize;
        Some((b.get(at..at.checked_add(len)?)?, v["byteStride"].as_u64().unwrap_or(0) as usize))
    }

    /// An accessor's numbers, `parts` for each element.
    fn numbers(&self, n: &Value, parts: usize) -> Result<Vec<f32>> {
        let a = &self.json["accessors"][n.as_u64().context("no accessor")? as usize];
        if !a["sparse"].is_null() {
            bail!("that file keeps its points in a way this can't read (sparse)");
        }
        let (data, stride) =
            self.view(&a["bufferView"]).context("that file is compressed or damaged: export it without Draco")?;
        let count = a["count"].as_u64().unwrap_or(0) as usize;
        let at = a["byteOffset"].as_u64().unwrap_or(0) as usize;
        let kind = a["componentType"].as_u64().unwrap_or(0);
        let size = match kind {
            5120 | 5121 => 1,
            5122 | 5123 => 2,
            5125 | 5126 => 4,
            k => bail!("numbers of kind {k}"),
        };
        let stride = if stride == 0 { size * parts } else { stride };
        let scaled = a["normalized"].as_bool().unwrap_or(false);
        let mut out = Vec::new();
        for i in 0..count {
            for k in 0..parts {
                let o = at + i * stride + k * size;
                let b = data.get(o..o + size).context("that file is cut short")?;
                out.push(match kind {
                    5121 => b[0] as f32 / if scaled { 255. } else { 1. },
                    5120 => b[0] as i8 as f32 / if scaled { 127. } else { 1. },
                    5123 => u16::from_le_bytes([b[0], b[1]]) as f32 / if scaled { 65535. } else { 1. },
                    5122 => i16::from_le_bytes([b[0], b[1]]) as f32 / if scaled { 32767. } else { 1. },
                    5125 => u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32,
                    _ => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
                });
            }
        }
        Ok(out)
    }

    fn node(&self, n: usize, above: &M34, depth: usize, out: &mut Tris, of: &mut Vec<usize>) -> Result<()> {
        let node = &self.json["nodes"][n];
        if node.is_null() || depth > 64 {
            return Ok(());
        }
        let list = |v: &Value, or: &[f32]| -> Vec<f32> {
            match v.as_array() {
                Some(a) if a.len() == or.len() => a.iter().map(|x| x.as_f64().unwrap_or(0.) as f32).collect(),
                _ => or.to_vec(),
            }
        };
        let here = if node["matrix"].is_array() {
            let m = list(&node["matrix"], &[1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.]);
            M34(std::array::from_fn(|r| std::array::from_fn(|c| m[c * 4 + r])))
        } else {
            let (t, r, s) = (
                list(&node["translation"], &[0.; 3]),
                list(&node["rotation"], &[0., 0., 0., 1.]),
                list(&node["scale"], &[1.; 3]),
            );
            M34::translate([t[0], t[1], t[2]])
                .after(&M34::quaternion([r[0], r[1], r[2], r[3]]))
                .after(&M34::scale([s[0], s[1], s[2]]))
        };
        let here = above.after(&here);
        if let Some(m) = node["mesh"].as_u64() {
            for p in self.json["meshes"][m as usize]["primitives"].as_array().into_iter().flatten() {
                if p["mode"].as_u64().unwrap_or(4) != 4 {
                    continue;
                }
                let a = &p["attributes"];
                let pos = self.numbers(&a["POSITION"], 3)?;
                let n = pos.len() / 3;
                let mut t = Tris { pos: pos.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect(), ..Default::default() };
                t.uv = match self.numbers(&a["TEXCOORD_0"], 2) {
                    Ok(u) if u.len() == 2 * n => u.chunks_exact(2).map(|c| [c[0], c[1]]).collect(),
                    _ => vec![[0.5; 2]; n],
                };
                t.idx = match &p["indices"] {
                    Value::Null => (0..n as u32).collect(),
                    i => self.numbers(i, 1)?.iter().map(|x| *x as u32).collect(),
                };
                t.idx.truncate(t.idx.len() / 3 * 3);
                if t.idx.iter().any(|i| *i as usize >= n) {
                    bail!("a triangle names a point that isn't there");
                }
                match self.numbers(&a["NORMAL"], 3) {
                    Ok(u) if u.len() == 3 * n => t.nrm = u.chunks_exact(3).map(|c| norm([c[0], c[1], c[2]])).collect(),
                    _ => t.recompute_normals(),
                }
                t.weights = vec![[(0, 0.); 4]; n];
                t.transform(&here);
                out.append(&t);
                // The last one stands for none.
                let count = self.json["materials"].as_array().map_or(0, Vec::len);
                of.extend(std::iter::repeat_n(p["material"].as_u64().map_or(count, |m| (m as usize).min(count)), n));
            }
        }
        for c in node["children"].as_array().into_iter().flatten().filter_map(|c| c.as_u64()) {
            self.node(c as usize, &here, depth + 1, out, of)?;
        }
        Ok(())
    }
}

fn gltf(data: &[u8], dir: &Path) -> Result<(Tris, Option<Image>)> {
    let word = |o: usize| data.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let (json, blob) = if data.starts_with(b"glTF") {
        let n = word(12).context("that file is cut short")?;
        let json = data.get(20..20 + n).context("that file is cut short")?;
        let blob = word(20 + n).and_then(|b| data.get(28 + n..28 + n + b));
        (json, blob)
    } else {
        (data, None)
    };
    let mut g = Gltf { json: serde_json::from_slice(json)?, blob, dir, buffers: vec![] };
    let list = g.json["buffers"].as_array().cloned().unwrap_or_default();
    g.buffers = list
        .iter()
        .map(|b| match b["uri"].as_str() {
            Some(u) => g.uri(u).with_context(|| format!("{u} isn't beside the model")),
            None => Ok(g.blob.unwrap_or_default().to_vec()),
        })
        .collect::<Result<_>>()?;
    let (mut t, mut paints) = (Tris::default(), Paints::default());
    let scene = &g.json["scenes"][g.json["scene"].as_u64().unwrap_or(0) as usize]["nodes"];
    let roots: Vec<usize> = match scene.as_array() {
        Some(a) => a.iter().filter_map(|n| Some(n.as_u64()? as usize)).collect(),
        None => (0..g.json["nodes"].as_array().map_or(0, Vec::len)).collect(),
    };
    for n in roots {
        g.node(n, &M34::ID, 0, &mut t, &mut paints.of)?;
    }
    for m in g.json["materials"].as_array().into_iter().flatten() {
        let m = &m["pbrMetallicRoughness"];
        let by: V3 = std::array::from_fn(|k| m["baseColorFactor"][k].as_f64().unwrap_or(1.) as f32);
        let image = || -> Option<Image> {
            let t = &g.json["textures"][m["baseColorTexture"]["index"].as_u64()? as usize];
            let source = t["source"].as_u64().or_else(|| t["extensions"]["EXT_texture_webp"]["source"].as_u64())?;
            let i = &g.json["images"][source as usize];
            let data = match i["uri"].as_str() {
                Some(u) => g.uri(u)?,
                None => g.view(&i["bufferView"])?.0.to_vec(),
            };
            let mut i = Image::load(&data).ok()?;
            if by.iter().any(|x| *x < 0.99) {
                for p in &mut i.px {
                    let l = linear([p[0], p[1], p[2]]);
                    let o = srgb(std::array::from_fn(|k| l[k] * by[k]));
                    *p = [o[0], o[1], o[2], p[3]];
                }
            }
            Some(i)
        };
        paints.all.push(image().or_else(|| plain(by)));
    }
    let picture = paints.join(&mut t);
    Ok((t, picture))
}

/// Whether the hair was made around Link's head already, at its size: then it stays where it is.
fn fits(t: &Tris) -> bool {
    let (lo, hi) = t.bounds();
    let (wide, middle) = (hi[0] - lo[0], (hi[0] + lo[0]) / 2.);
    (0.17..0.7).contains(&wide) && middle.abs() < 0.05 && (0.15..0.45).contains(&hi[1]) && lo[1] > -1.5
}

/// Hair as wide as Link's, its top where his is, around the middle of the head.
fn fit(t: &mut Tris) {
    if fits(t) {
        return;
    }
    let (lo, hi) = t.bounds();
    let tall = hi[1] - lo[1];
    // Long hair spreads lower down: the crown's width is what has to match.
    let cut = hi[1] - tall.min((hi[0] - lo[0]) * 0.8).max(tall * 0.2);
    let crown = t.pos.iter().filter(|p| p[1] >= cut);
    let (a, b) = crown.fold(([f32::MAX; 3], [f32::MIN; 3]), |(a, b), p| {
        (std::array::from_fn(|k| a[k].min(p[k])), std::array::from_fn(|k| b[k].max(p[k])))
    });
    let wide = (b[0] - a[0]).max((b[2] - a[2]) * 0.8).max(1e-6);
    let s = 0.275 / wide;
    let from = [(a[0] + b[0]) / 2., hi[1], (a[2] + b[2]) / 2.];
    t.pos.iter_mut().for_each(|p| *p = add(mul(sub(*p, from), s), [0., 0.262, 0.015]));
}

/// Joins points that are close together until few enough are left.
fn thin(t: &mut Tris, most: usize) {
    let mut cell = 0.0008;
    while t.pos.len() > most && cell < 0.05 {
        let mut groups: HashMap<([i32; 3], [i32; 2]), u32> = HashMap::new();
        let mut out = Tris::default();
        let mut count: Vec<f32> = Vec::new();
        let map: Vec<u32> = (0..t.pos.len())
            .map(|i| {
                let key = (t.pos[i].map(|x| (x / cell).floor() as i32), t.uv[i].map(|x| (x * 24.).floor() as i32));
                *groups.entry(key).or_insert_with(|| {
                    out.pos.push([0.; 3]);
                    out.nrm.push([0.; 3]);
                    out.uv.push([0.; 2]);
                    out.weights.push(t.weights[i]);
                    count.push(0.);
                    out.pos.len() as u32 - 1
                })
            })
            .collect();
        for (i, m) in map.iter().enumerate() {
            let m = *m as usize;
            out.pos[m] = add(out.pos[m], t.pos[i]);
            out.nrm[m] = add(out.nrm[m], t.nrm[i]);
            out.uv[m] = [out.uv[m][0] + t.uv[i][0], out.uv[m][1] + t.uv[i][1]];
            count[m] += 1.;
        }
        for m in 0..out.pos.len() {
            out.pos[m] = mul(out.pos[m], 1. / count[m]);
            out.nrm[m] = norm(out.nrm[m]);
            out.uv[m] = out.uv[m].map(|x| x / count[m]);
        }
        for c in t.idx.chunks_exact(3) {
            let [a, b, d] = [c[0], c[1], c[2]].map(|i| map[i as usize]);
            if a != b && b != d && a != d {
                out.idx.extend([a, b, d]);
            }
        }
        *t = out;
        cell *= 1.5;
    }
}

/// Writes a mesh around the head as an .obj other programs open, with its picture beside it.
pub fn save(t: &Tris, picture: Option<&Image>, dest: &Path) -> Result<()> {
    use std::fmt::Write;
    let name = dest.file_stem().and_then(|n| n.to_str()).context("no name")?;
    let mut o = String::from("# metres; +Y is up and the face looks along +Z\n");
    if let Some(p) = picture {
        fs_err::write(dest.with_extension("png"), p.png()?)?;
        fs_err::write(dest.with_extension("mtl"), format!("newmtl hair\nmap_Kd {name}.png\n"))?;
        writeln!(o, "mtllib {name}.mtl\nusemtl hair")?;
    }
    for p in &t.pos {
        writeln!(o, "v {:.6} {:.6} {:.6}", p[0], p[1], p[2])?;
    }
    for p in &t.uv {
        writeln!(o, "vt {:.6} {:.6}", p[0], 1. - p[1])?;
    }
    for p in &t.nrm {
        writeln!(o, "vn {:.5} {:.5} {:.5}", p[0], p[1], p[2])?;
    }
    for c in t.idx.chunks_exact(3) {
        let [a, b, c] = [c[0] + 1, c[1] + 1, c[2] + 1];
        writeln!(o, "f {a}/{a}/{a} {b}/{b}/{b} {c}/{c}/{c}")?;
    }
    Ok(fs_err::write(dest, o)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obj_and_gltf() {
        let text = "v -1 0 0\nv 1 0 0\nv 1 2 0\nv -1 2 0\nvt 0 0\nvt 1 0\nvt 1 1\nvt 0 1\nf 1/1 2/2 3/3 4/4\n";
        let (t, _) = obj(text, Path::new(".")).unwrap();
        assert_eq!((t.pos.len(), t.idx.len()), (4, 6));
        assert!(t.nrm[0][2] > 0.99);
        assert_eq!(t.uv[0], [0., 1.]);

        let mut bin = Vec::new();
        for p in [[0f32, 0., 0.], [1., 0., 0.], [0., 1., 0.]] {
            bin.extend(p.iter().flat_map(|x| x.to_le_bytes()));
        }
        let mut json = br#"{"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0,"translation":[5,0,0]}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
            "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}],
            "bufferViews":[{"buffer":0,"byteLength":36}],"buffers":[{"byteLength":36}]}"#
            .to_vec();
        while json.len() % 4 != 0 {
            json.push(b' ');
        }
        let mut f = b"glTF\x02\0\0\0\0\0\0\0".to_vec();
        f.extend((json.len() as u32).to_le_bytes());
        f.extend(b"JSON");
        f.extend(&json);
        f.extend((bin.len() as u32).to_le_bytes());
        f.extend(b"BIN\0");
        f.extend(&bin);
        let (t, _) = gltf(&f, Path::new(".")).unwrap();
        assert_eq!(t.pos[1], [6., 0., 0.]);
        assert_eq!(t.idx, [0, 1, 2]);
    }

    #[test]
    fn several_materials() {
        let dir = tempfile::tempdir().unwrap();
        fs_err::write(dir.path().join("a.mtl"), "newmtl r\nKd 0.5 0 0\nnewmtl g\nmap_Kd g.png\n").unwrap();
        fs_err::write(dir.path().join("g.png"), Image::new(4, 4, [0, 200, 0, 255]).png().unwrap()).unwrap();
        let text = "mtllib a.mtl\nv 0 0 0\nv 1 0 0\nv 0 1 0\nvt 0 0\nvt 1 0\nvt 0 1\nusemtl r\nf 1/1 2/2 3/3\nusemtl g\nf 1/1 2/2 3/3\n";
        let (t, i) = obj(text, dir.path()).unwrap();
        let i = i.unwrap();
        let at = |k: usize| {
            let m: [f32; 2] = std::array::from_fn(|a| (0..3).map(|j| t.uv[t.idx[k * 3 + j] as usize][a] / 3.).sum());
            i.sample(m[0], m[1]).map(|x| (x * 255.).round() as u8)
        };
        assert_eq!((at(0), at(1)), ([186, 0, 0, 255], [0, 200, 0, 255]));
    }

    #[test]
    fn saved_hair_stays_where_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let t = Tris {
            pos: vec![[-0.13, 0.2, 0.], [0.13, 0.2, 0.], [0., 0.26, 0.1]],
            nrm: vec![[0., 1., 0.]; 3],
            uv: vec![[0., 0.], [1., 0.], [0.5, 1.]],
            weights: vec![[(0, 0.); 4]; 3],
            idx: vec![0, 1, 2],
        };
        let path = dir.path().join("hair.obj");
        save(&t, Some(&Image::new(8, 8, [200, 10, 10, 255])), &path).unwrap();
        let back = load(&path).unwrap();
        assert_eq!((&back.tris.idx, &back.tris.uv), (&t.idx, &t.uv));
        assert!(back.tris.pos.iter().zip(&t.pos).all(|(a, b)| len(sub(*a, *b)) < 1e-5));
        assert_eq!(back.colour.unwrap().px[0], [200, 10, 10, 255]);
    }

    #[test]
    fn stays_beside_the_model() {
        for n in ["../secret.png", "/etc/passwd", "C:\\x.png", "a/../../b"] {
            assert!(beside(Path::new("."), n).is_none(), "{n}");
        }
        assert_eq!(base64("aGk="), b"hi");
    }

    #[test]
    fn thins_and_fits() {
        let mut t = Tris::default();
        for i in 0..200u32 {
            for j in 0..200u32 {
                t.pos.push([i as f32, j as f32, (i as f32 * 0.1).sin()]);
                t.nrm.push([0., 0., 1.]);
                t.uv.push([0.5; 2]);
                t.weights.push([(0, 0.); 4]);
                if i > 0 && j > 0 {
                    let a = i * 200 + j;
                    t.idx.extend([a, a - 1, a - 200]);
                }
            }
        }
        fit(&mut t);
        thin(&mut t, 5000);
        assert!(t.pos.len() <= 5000 && !t.idx.is_empty());
        let (lo, hi) = t.bounds();
        assert!((hi[0] - lo[0] - 0.275).abs() < 0.02 && (hi[1] - 0.262).abs() < 0.01, "{lo:?} {hi:?}");
    }
}
