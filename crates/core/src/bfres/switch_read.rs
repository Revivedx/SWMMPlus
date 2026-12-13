//! Reads the models of a Switch bfres (version 5.0.0.3) into the structures
//! `switch::write` takes, so that a model can be changed and written again.

use anyhow_ext::{Context, Result, bail};

use super::model::*;

struct R<'a>(&'a [u8]);

impl<'a> R<'a> {
    fn bytes(&self, o: usize, n: usize) -> Result<&'a [u8]> {
        let end = o.checked_add(n).context("bad offset in the model")?;
        self.0.get(o..end).context("the model ends too early")
    }
    fn u8(&self, o: usize) -> Result<u8> {
        Ok(self.bytes(o, 1)?[0])
    }
    fn u16(&self, o: usize) -> Result<u16> {
        Ok(u16::from_le_bytes(self.bytes(o, 2)?.try_into()?))
    }
    fn u32(&self, o: usize) -> Result<u32> {
        Ok(u32::from_le_bytes(self.bytes(o, 4)?.try_into()?))
    }
    fn p(&self, o: usize) -> Result<usize> {
        Ok(u64::from_le_bytes(self.bytes(o, 8)?.try_into()?) as usize)
    }
    fn str_at(&self, o: usize) -> Result<String> {
        if o == 0 {
            return Ok(String::new());
        }
        let n = self.u16(o)? as usize;
        Ok(String::from_utf8_lossy(self.bytes(o + 2, n)?).into_owned())
    }
    /// The string a pointer at `o` leads to.
    fn s(&self, o: usize) -> Result<String> {
        self.str_at(self.p(o)?)
    }
    fn strings(&self, at: usize, n: usize) -> Result<Vec<String>> {
        (0..n).map(|i| self.s(at + 8 * i)).collect()
    }
    fn u16s(&self, at: usize, n: usize) -> Result<Vec<u16>> {
        (0..n).map(|i| self.u16(at + 2 * i)).collect()
    }
    fn i32s(&self, at: usize, n: usize) -> Result<Vec<i32>> {
        (0..n).map(|i| Ok(self.u32(at + 4 * i)? as i32)).collect()
    }
    fn f32s(&self, at: usize, n: usize) -> Result<Vec<f32>> {
        (0..n).map(|i| Ok(f32::from_bits(self.u32(at + 4 * i)?))).collect()
    }
    fn dict(&self, at: usize) -> Result<Vec<String>> {
        if at == 0 {
            return Ok(vec![]);
        }
        (1..=self.u32(at + 4)? as usize).map(|k| self.s(at + 8 + 16 * k + 8)).collect()
    }
    fn user_data(&self, at: usize, n: usize) -> Result<Vec<UserData>> {
        (0..n)
            .map(|i| {
                let o = at + 0x40 * i;
                let data = self.p(o + 8)?;
                let count = self.u32(o + 0x10)? as usize;
                let value = match self.u8(o + 0x14)? {
                    0 => UserValue::Int(self.i32s(data, count)?),
                    1 => UserValue::Float(self.f32s(data, count)?),
                    k @ (2 | 3) => UserValue::Str(self.strings(data, count)?, k == 3),
                    4 => UserValue::Bytes(self.bytes(data, count)?.to_vec()),
                    k => bail!("user data of kind {k}"),
                };
                Ok(UserData { name: self.s(o)?, value })
            })
            .collect()
    }
}

pub fn is_switch(d: &[u8]) -> bool {
    d.starts_with(b"FRES    ") && d.get(0xc..0xe) == Some(&[0xff, 0xfe])
}

/// Of the animations only the material ones (the armours' dyes) are read: a file that has any other is refused, so that writing it again can't lose them.
pub fn read(d: &[u8]) -> Result<File> {
    load(d, false)
}

/// The models alone, whatever else the file has: for taking parts from, not for writing again.
pub fn read_parts(d: &[u8]) -> Result<File> {
    load(d, true)
}

fn load(d: &[u8], parts: bool) -> Result<File> {
    let r = R(d);
    if !is_switch(d) {
        bail!("not a Switch bfres");
    }
    if d[8..12] != [3, 0, 5, 0] {
        bail!("bfres version {:?} isn't the game's", &d[8..12]);
    }
    for (o, what) in [(0xbe, "skeletal"), (0xc2, "bone visibility"), (0xc4, "shape"), (0xc6, "scene")] {
        if !parts && r.u16(o)? != 0 {
            bail!("the file has {what} animations");
        }
    }
    let models = r.p(0x28)?;
    let info = r.p(0x90)?;
    let gpu = if info == 0 { 0 } else { r.p(info + 8)? };
    let ext = r.p(0x98)?;
    let names = r.dict(r.p(0xa0)?)?;
    let external = (0..r.u16(0xc8)? as usize)
        .map(|i| {
            let o = ext + 0x10 * i;
            Ok((
                names.get(i).cloned().unwrap_or_default(),
                r.bytes(r.p(o)?, r.u32(o + 8)? as usize)?.to_vec(),
            ))
        })
        .collect::<Result<_>>()?;
    Ok(File {
        name: r.s(0x20)?,
        models: (0..r.u16(0xbc)? as usize).map(|i| model(&r, models + 0x78 * i, gpu)).collect::<Result<_>>()?,
        skeletal_anims: vec![],
        material_anims: (0..if parts { 0 } else { r.u16(0xc0)? as usize })
            .map(|i| material_anim(&r, r.p(0x48)? + 0x78 * i))
            .collect::<Result<_>>()?,
        bone_vis_anims: vec![],
        scene_anims: vec![],
        external,
        notes: vec![],
    })
}

fn curve(r: &R, c: usize) -> Result<Curve> {
    let (flags, key_count) = (r.u16(c + 0x10)?, r.u16(c + 0x12)?);
    let n = key_count as usize;
    // Frames: f32, fixed point in 16 bits or 8 bits. Keys: 4, 2 or 1 bytes each, and
    // cubic curves hold four of them, linear ones two, the rest one.
    let frame = match flags & 3 {
        0 => 4,
        1 => 2,
        2 => 1,
        k => bail!("curve frames of kind {k}"),
    };
    let key = match flags >> 2 & 3 {
        0 => 4,
        1 => 2,
        2 => 1,
        k => bail!("curve keys of kind {k}"),
    };
    let per = match flags >> 4 & 7 {
        0 => 4,
        1 => 2,
        _ => 1,
    };
    Ok(Curve {
        flags,
        key_count,
        target: r.u32(c + 0x14)?,
        start: f32::from_bits(r.u32(c + 0x18)?),
        end: f32::from_bits(r.u32(c + 0x1c)?),
        scale: r.u32(c + 0x20)?,
        offset: r.u32(c + 0x24)?,
        delta: f32::from_bits(r.u32(c + 0x28)?),
        frames: r.bytes(r.p(c)?, frame * n)?.to_vec(),
        keys: r.bytes(r.p(c + 8)?, key * per * n)?.to_vec(),
    })
}

fn material_anim(r: &R, o: usize) -> Result<MaterialAnim> {
    if r.bytes(o, 4)? != b"FMAA" {
        bail!("no FMAA where a material animation should be");
    }
    let count = r.u16(o + 0x64)? as usize;
    let mats = r.p(o + 0x30)?;
    Ok(MaterialAnim {
        name: r.s(o + 0x10)?,
        path: r.s(o + 0x18)?,
        flags: r.u32(o + 0x60)?,
        frames: r.u32(o + 0x68)? as i32,
        baked_size: r.u32(o + 0x6c)?,
        bind_indices: r.u16s(r.p(o + 0x28)?, count)?,
        param_anim_count: r.u16(o + 0x70)?,
        pattern_anim_count: r.u16(o + 0x72)?,
        textures: r.strings(r.p(o + 0x40)?, r.u16(o + 0x76)? as usize)?,
        materials: (0..count)
            .map(|i| {
                let m = mats + 0x40 * i;
                let (params, patterns, curves, constants) = (r.p(m + 8)?, r.p(m + 0x10)?, r.p(m + 0x18)?, r.p(m + 0x20)?);
                let n = |k: usize| r.u16(m + k).map(|v| v as usize);
                Ok(MaterialAnimData {
                    name: r.s(m)?,
                    param_curve_begin: n(0x28)? as i16,
                    pattern_curve_begin: n(0x2a)? as i16,
                    visibility: [n(0x2c)? as i16, n(0x2e)? as i16, n(0x30)? as i16],
                    params: (0..n(0x32)?)
                        .map(|k| {
                            let e = params + 0x18 * k;
                            let v = |j: usize| r.u16(e + 8 + 2 * j);
                            Ok(ParamAnimInfo {
                                name: r.s(e)?,
                                begin_curve: v(0)?,
                                float_curves: v(1)?,
                                int_curves: v(2)?,
                                begin_constant: v(3)?,
                                constants: v(4)?,
                                sub_bind: v(5)?,
                            })
                        })
                        .collect::<Result<_>>()?,
                    patterns: (0..n(0x34)?)
                        .map(|k| {
                            let e = patterns + 0x10 * k;
                            Ok(PatternAnimInfo {
                                name: r.s(e)?,
                                curve: r.u16(e + 8)? as i16,
                                begin_constant: r.u16(e + 0xa)? as i16,
                                sub_bind: r.u8(e + 0xc)? as i8,
                            })
                        })
                        .collect::<Result<_>>()?,
                    curves: (0..n(0x38)?).map(|k| curve(r, curves + 0x30 * k)).collect::<Result<_>>()?,
                    constants: (0..n(0x36)?)
                        .map(|k| Ok((r.u32(constants + 8 * k)?, r.u32(constants + 8 * k + 4)?)))
                        .collect::<Result<_>>()?,
                })
            })
            .collect::<Result<_>>()?,
        user_data: {
            let d = r.p(o + 0x50)?;
            r.user_data(r.p(o + 0x48)?, if d == 0 { 0 } else { r.u32(d + 4)? as usize })?
        },
    })
}

fn model(r: &R, o: usize, gpu: usize) -> Result<Model> {
    if r.bytes(o, 4)? != b"FMDL" {
        bail!("no FMDL where a model should be");
    }
    let (vtx, shp, mat) = (r.p(o + 0x28)?, r.p(o + 0x30)?, r.p(o + 0x40)?);
    let count = |k: usize| r.u16(o + k).map(|n| n as usize);
    Ok(Model {
        name: r.s(o + 0x10)?,
        path: r.s(o + 0x18)?,
        skeleton: skeleton(r, r.p(o + 0x20)?)?,
        vertex_buffers: (0..count(0x68)?).map(|i| vertex_buffer(r, vtx + 0x60 * i, gpu)).collect::<Result<_>>()?,
        shapes: (0..count(0x6a)?).map(|i| shape(r, shp + 0x70 * i, gpu)).collect::<Result<_>>()?,
        materials: (0..count(0x6c)?).map(|i| material(r, mat + 0xb8 * i)).collect::<Result<_>>()?,
        user_data: r.user_data(r.p(o + 0x50)?, count(0x6e)?)?,
        total_vertices: r.u32(o + 0x70)?,
    })
}

fn skeleton(r: &R, o: usize) -> Result<Skeleton> {
    let bones = r.p(o + 0x18)?;
    let (smooth_count, rigid_count) = (r.u16(o + 0x3e)?, r.u16(o + 0x40)?);
    Ok(Skeleton {
        flags: r.u32(o + 0x38)?,
        bones: (0..r.u16(o + 0x3c)? as usize)
            .map(|i| {
                let p = bones + 0x50 * i;
                Ok(Bone {
                    name: r.s(p)?,
                    index: r.u16(p + 0x18)?,
                    parent: r.u16(p + 0x1a)?,
                    smooth: r.u16(p + 0x1c)? as i16,
                    rigid: r.u16(p + 0x1e)? as i16,
                    billboard: r.u16(p + 0x20)? as i16,
                    flags: r.u32(p + 0x24)?,
                    srt: r.f32s(p + 0x28, 10)?.try_into().unwrap_or_default(),
                    user_data: r.user_data(r.p(p + 8)?, r.u16(p + 0x22)? as usize)?,
                })
            })
            .collect::<Result<_>>()?,
        smooth_count,
        rigid_count,
        matrix_to_bone: r.u16s(r.p(o + 0x20)?, smooth_count as usize + rigid_count as usize)?,
        inverse: r.f32s(r.p(o + 0x28)?, 12 * smooth_count as usize)?,
    })
}

fn vertex_buffer(r: &R, o: usize, gpu: usize) -> Result<VertexBuffer> {
    let (attrs, sizes, strides) = (r.p(o + 0x10)?, r.p(o + 0x38)?, r.p(o + 0x40)?);
    let mut at = gpu + r.u32(o + 0x50)? as usize;
    let mut buffers = Vec::new();
    for i in 0..r.u8(o + 0x55)? as usize {
        let size = r.u32(sizes + 0x10 * i)? as usize;
        at = at.next_multiple_of(8);
        buffers.push(Buffer { stride: r.u32(strides + 0x10 * i)?, data: r.bytes(at, size)?.to_vec() });
        at += size;
    }
    Ok(VertexBuffer {
        vertex_count: r.u32(o + 0x58)?,
        skin_count: r.u8(o + 0x5c)?,
        attributes: (0..r.u8(o + 0x54)? as usize)
            .map(|i| {
                let p = attrs + 0x10 * i;
                Ok(Attribute {
                    name: r.s(p)?,
                    buffer: r.u16(p + 0xe)? as u8,
                    offset: r.u16(p + 0xc)?,
                    format: r.u32(p + 8)?,
                    gx2_format: 0,
                })
            })
            .collect::<Result<_>>()?,
        buffers,
    })
}

fn shape(r: &R, o: usize, gpu: usize) -> Result<Shape> {
    let at = r.p(o + 0x20)?;
    let meshes: Vec<Mesh> = (0..r.u8(o + 0x67)? as usize)
        .map(|k| {
            let p = at + 0x38 * k;
            let (subs, size) = (r.p(p)?, r.p(p + 0x18)?);
            Ok(Mesh {
                primitive: r.u32(p + 0x24)?,
                index_format: r.u32(p + 0x28)?,
                index_count: r.u32(p + 0x2c)?,
                first_vertex: r.u32(p + 0x30)?,
                sub_meshes: (0..r.u16(p + 0x34)? as usize)
                    .map(|i| Ok((r.u32(subs + 8 * i)?, r.u32(subs + 8 * i + 4)?)))
                    .collect::<Result<_>>()?,
                indices: r.bytes(gpu + r.u32(p + 0x20)? as usize, r.u32(size)? as usize)?.to_vec(),
            })
        })
        .collect::<Result<_>>()?;
    // One box for each sub mesh and one for the whole mesh; one radius for each mesh.
    let boxes: usize = meshes.iter().map(|m| m.sub_meshes.len() + 1).sum();
    Ok(Shape {
        name: r.s(o + 0x10)?,
        flags: r.u32(o + 0x58)?,
        index: r.u16(o + 0x5c)?,
        material: r.u16(o + 0x5e)?,
        bone: r.u16(o + 0x60)?,
        vertex_buffer: r.u16(o + 0x62)?,
        skin_bones: r.u16s(r.p(o + 0x28)?, r.u16(o + 0x64)? as usize)?,
        vertex_skin_count: r.u8(o + 0x66)?,
        target_attributes: r.u8(o + 0x69)?,
        bounding_boxes: r.f32s(r.p(o + 0x40)?, 6 * boxes)?,
        radii: r.f32s(r.p(o + 0x48)?, meshes.len())?,
        meshes,
    })
}

fn material(r: &R, o: usize) -> Result<Material> {
    let (ns, nt, np) = (r.u8(o + 0xa8)? as usize, r.u8(o + 0xa9)? as usize, r.u16(o + 0xaa)? as usize);
    let (infos, params, sampler_infos) = (r.p(o + 0x18)?, r.p(o + 0x58)?, r.p(o + 0x48)?);
    let sampler_names = r.dict(r.p(o + 0x50)?)?;
    if sampler_names.len() != ns {
        bail!("a material lists {} sampler names for {ns} samplers", sampler_names.len());
    }
    let sa = r.p(o + 0x28)?;
    let pairs = |k: usize| -> Result<Vec<(String, String)>> {
        let values = r.p(sa + 0x10 + 0x10 * k)?;
        r.dict(r.p(sa + 0x18 + 0x10 * k)?)?
            .into_iter()
            .enumerate()
            .map(|(i, key)| Ok((key, r.s(values + 8 * i)?)))
            .collect()
    };
    Ok(Material {
        name: r.s(o + 0x10)?,
        flags: r.u32(o + 0xa0)?,
        render_infos: (0..r.u16(o + 0xa6)? as usize)
            .map(|i| {
                let p = infos + 0x18 * i;
                let (data, n) = (r.p(p + 8)?, r.u16(p + 0x10)? as usize);
                let value = match r.u8(p + 0x12)? {
                    0 => RenderValue::Int(r.i32s(data, n)?),
                    1 => RenderValue::Float(r.f32s(data, n)?),
                    2 => RenderValue::Str(r.strings(data, n)?),
                    k => bail!("render info of kind {k}"),
                };
                Ok(RenderInfo { name: r.s(p)?, value })
            })
            .collect::<Result<_>>()?,
        shader_assign: ShaderAssign {
            archive: r.s(sa)?,
            model: r.s(sa + 8)?,
            revision: r.u32(sa + 0x40)?,
            attributes: pairs(0)?,
            samplers: pairs(1)?,
            options: pairs(2)?,
        },
        textures: r.strings(r.p(o + 0x38)?, nt)?,
        samplers: sampler_names
            .into_iter()
            .enumerate()
            .map(|(i, n)| Ok((n, r.bytes(sampler_infos + 0x20 * i, 0x20)?.try_into()?)))
            .collect::<Result<_>>()?,
        params: (0..np)
            .map(|i| {
                let q = params + 0x20 * i;
                Ok(ShaderParam {
                    name: r.s(q + 8)?,
                    kind: r.u8(q + 0x10)?,
                    size: r.u8(q + 0x11)?,
                    offset: r.u16(q + 0x12)?,
                    unknown: r.u32(q + 0x14)? as i32,
                    depended: r.u16(q + 0x18)?,
                    depend: r.u16(q + 0x1a)?,
                })
            })
            .collect::<Result<_>>()?,
        param_data: r.bytes(r.p(o + 0x68)?, r.u16(o + 0xae)? as usize)?.to_vec(),
        volatile_count: r.u16(o + 0xac)?,
        volatile_flags: match r.p(o + 0x80)? {
            0 => vec![],
            at => r.bytes(at, np.div_ceil(64).max(1) * 8)?.to_vec(),
        },
        raw_param_size: r.u16(o + 0xb0)?,
        user_data: r.user_data(r.p(o + 0x70)?, r.u16(o + 0xb2)? as usize)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every model of a dump (SWMM_TEST_ROMFS) read, written and read again is the same.
    #[test]
    #[ignore = "needs a game dump"]
    fn round_trip() {
        let dir = std::path::PathBuf::from(std::env::var("SWMM_TEST_ROMFS").unwrap()).join("Model");
        let filter = std::env::var("SWMM_TEST_MODELS").unwrap_or_else(|_| "UMii_Hylia,Armor_".into());
        let filter: Vec<&str> = filter.split(',').collect();
        let (mut same, mut exact, mut refused, mut bad) = (0, 0, std::collections::BTreeMap::new(), vec![]);
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.contains(".Tex") || !filter.iter().any(|f| name.starts_with(f)) {
                continue;
            }
            let raw = roead::yaz0::decompress(std::fs::read(e.path()).unwrap()).unwrap();
            let file = match read(&raw) {
                Ok(f) => f,
                Err(e) => {
                    *refused.entry(e.to_string()).or_insert(0) += 1;
                    continue;
                }
            };
            let out = super::super::switch::write(&file).unwrap();
            match read(&out) {
                Ok(again) if format!("{again:?}") == format!("{file:?}") => same += 1,
                Ok(_) => bad.push(name),
                Err(e) => bad.push(format!("{name}: {e}")),
            }
            exact += (out == raw) as usize;
        }
        println!("same {same}, byte for byte {exact}, refused {refused:?}, bad {}: {:?}", bad.len(), &bad[..bad.len().min(8)]);
        assert!(bad.is_empty());
    }
}
