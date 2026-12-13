//! Game textures as plain RGBA pictures and back.

use anyhow_ext::{Context, Result, bail};

use crate::tex::{bntx::Texture, resample};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Image {
    pub w: usize,
    pub h: usize,
    pub px: Vec<[u8; 4]>,
}

fn c565(c: u16) -> [u16; 3] {
    let (r, g, b) = (c >> 11, c >> 5 & 63, c & 31);
    [r << 3 | r >> 2, g << 2 | g >> 4, b << 3 | b >> 2]
}

fn colour_block(b: &[u8], four: bool) -> [[u8; 4]; 16] {
    let (c0, c1) = (u16::from_le_bytes([b[0], b[1]]), u16::from_le_bytes([b[2], b[3]]));
    let (a, z) = (c565(c0), c565(c1));
    let mix = |p: u16, q: u16, d: u16| -> [u8; 4] {
        let m = |i: usize| ((a[i] * p + z[i] * q) / d) as u8;
        [m(0), m(1), m(2), 255]
    };
    let pal = if four || c0 > c1 {
        [mix(1, 0, 1), mix(0, 1, 1), mix(2, 1, 3), mix(1, 2, 3)]
    } else {
        [mix(1, 0, 1), mix(0, 1, 1), mix(1, 1, 2), [0; 4]]
    };
    let bits = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
    std::array::from_fn(|i| pal[(bits >> (2 * i) & 3) as usize])
}

fn value_block(b: &[u8]) -> [u8; 16] {
    let (a, z) = (b[0] as u32, b[1] as u32);
    let pal: [u8; 8] = std::array::from_fn(|i| {
        let i = i as u32;
        (match (i, a > z) {
            (0, _) => a,
            (1, _) => z,
            (i, true) => ((8 - i) * a + (i - 1) * z) / 7,
            (6, false) => 0,
            (7, false) => 255,
            (i, false) => ((6 - i) * a + (i - 1) * z) / 5,
        }) as u8
    });
    let bits = u64::from_le_bytes([b[2], b[3], b[4], b[5], b[6], b[7], 0, 0]);
    std::array::from_fn(|i| pal[(bits >> (3 * i) & 7) as usize])
}

fn encode_value_block(v: &[u8; 16]) -> [u8; 8] {
    let (hi, lo) = (*v.iter().max().unwrap_or(&0), *v.iter().min().unwrap_or(&0));
    let mut out = [0u8; 8];
    out[0] = hi;
    out[1] = lo;
    if hi == lo {
        return out;
    }
    let (a, z) = (hi as u32, lo as u32);
    let pal: [u32; 8] =
        std::array::from_fn(|i| if i < 2 { [a, z][i] } else { ((8 - i as u32) * a + (i as u32 - 1) * z) / 7 });
    let mut bits = 0u64;
    for (i, x) in v.iter().enumerate() {
        let k = (0..8).min_by_key(|&k| pal[k].abs_diff(*x as u32)).unwrap_or(0);
        bits |= (k as u64) << (3 * i);
    }
    out[2..].copy_from_slice(&bits.to_le_bytes()[..6]);
    out
}

impl Image {
    pub fn new(w: usize, h: usize, c: [u8; 4]) -> Self {
        Self { w, h, px: vec![c; w * h] }
    }

    /// The largest level of a texture, with its channel swizzle applied.
    pub fn from_texture(t: &Texture) -> Result<Self> {
        let (w, h) = (t.width as usize, t.height as usize);
        let d = t.levels.first().context("a texture without pixels")?;
        let mut img = Self::new(w, h, [0, 0, 0, 255]);
        let size = match t.format >> 8 {
            0x1a | 0x1d => 8,
            0x1b | 0x1c | 0x1e => 16,
            0x0b => {
                for (p, c) in img.px.iter_mut().zip(d.chunks_exact(4)) {
                    p.copy_from_slice(c);
                }
                0
            }
            f => bail!("{}: texture format {f:#x} isn't supported here", t.name),
        };
        if size > 0 {
            let across = w.div_ceil(4);
            if d.len() < across * h.div_ceil(4) * size {
                bail!("{}: the texture is cut short", t.name);
            }
            for (n, b) in d.chunks_exact(size).take(across * h.div_ceil(4)).enumerate() {
                let px: [[u8; 4]; 16] = match t.format >> 8 {
                    0x1a => colour_block(b, false),
                    0x1b => {
                        let mut c = colour_block(&b[8..], true);
                        c.iter_mut().enumerate().for_each(|(i, p)| p[3] = (b[i / 2] >> (4 * (i % 2)) & 15) * 17);
                        c
                    }
                    0x1c => {
                        let (a, mut c) = (value_block(b), colour_block(&b[8..], true));
                        c.iter_mut().zip(a).for_each(|(p, a)| p[3] = a);
                        c
                    }
                    0x1d => value_block(b).map(|v| [v, 0, 0, 255]),
                    _ => {
                        let (r, g) = (value_block(b), value_block(&b[8..]));
                        std::array::from_fn(|i| [r[i], g[i], 0, 255])
                    }
                };
                for (i, p) in px.iter().enumerate() {
                    let (x, y) = (n % across * 4 + i % 4, n / across * 4 + i / 4);
                    if x < w && y < h {
                        img.px[y * w + x] = *p;
                    }
                }
            }
        }
        for p in &mut img.px {
            let c = *p;
            *p = t.channels.map(|k| match k {
                0 => 0,
                1 => 255,
                k => c[(k - 2) as usize & 3],
            });
        }
        Ok(img)
    }

    pub fn resized(&self, w: usize, h: usize) -> Self {
        if (w, h) == (self.w, self.h) {
            return self.clone();
        }
        let out = resample::resize_rgba(&self.px.concat(), self.w, self.h, w, h);
        Self { w, h, px: out.chunks_exact(4).map(|c| [c[0], c[1], c[2], c[3]]).collect() }
    }

    fn encode(&self, kind: u32) -> Vec<u8> {
        let rgba = self.px.concat();
        if kind == 0x0b {
            return rgba;
        }
        let mut out = Vec::new();
        for by in 0..self.h.div_ceil(4) {
            for bx in 0..self.w.div_ceil(4) {
                let channel = |k: usize| -> [u8; 16] {
                    std::array::from_fn(|i| {
                        let (x, y) = ((bx * 4 + i % 4).min(self.w - 1), (by * 4 + i / 4).min(self.h - 1));
                        self.px[y * self.w + x][k]
                    })
                };
                let colours = || {
                    let c = [channel(0), channel(1), channel(2)];
                    encode_colour_block(&std::array::from_fn(|i| [c[0][i] as f32, c[1][i] as f32, c[2][i] as f32]))
                };
                match kind {
                    0x1a => out.extend(colours()),
                    0x1c => {
                        out.extend(encode_value_block(&channel(3)));
                        out.extend(colours());
                    }
                    0x1d => out.extend(encode_value_block(&channel(0))),
                    _ => {
                        out.extend(encode_value_block(&channel(0)));
                        out.extend(encode_value_block(&channel(1)));
                    }
                }
            }
        }
        out
    }

    /// A texture in `format` (RGBA8, BC1, BC3, BC4 or BC5), with every mip level.
    pub fn to_texture(&self, name: &str, format: u32, channels: [u8; 4]) -> Texture {
        let mut levels = vec![self.encode(format >> 8)];
        let mut img = self.clone();
        while img.w > 1 || img.h > 1 {
            img = img.halved();
            levels.push(img.encode(format >> 8));
        }
        Texture {
            name: name.into(),
            format,
            width: self.w as u32,
            height: self.h as u32,
            channels,
            levels,
            layers: 1,
            array: false,
            user_data: vec![],
        }
    }

    fn halved(&self) -> Self {
        let (w, h) = ((self.w / 2).max(1), (self.h / 2).max(1));
        let px = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w * 2, i / w * 2);
                let at = |dx: usize, dy: usize| self.px[(y + dy).min(self.h - 1) * self.w + (x + dx).min(self.w - 1)];
                let four = [at(0, 0), at(1, 0), at(0, 1), at(1, 1)];
                std::array::from_fn(|k| ((four.iter().map(|p| p[k] as u32).sum::<u32>() + 2) / 4) as u8)
            })
            .collect();
        Self { w, h, px }
    }

    /// The colour at (u, v), repeated past the edges and blended between pixels.
    pub fn sample(&self, u: f32, v: f32) -> [f32; 4] {
        let (x, y) = (u * self.w as f32 - 0.5, v * self.h as f32 - 0.5);
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        let at = |dx: i64, dy: i64| {
            let x = (x0 as i64 + dx).rem_euclid(self.w as i64) as usize;
            let y = (y0 as i64 + dy).rem_euclid(self.h as i64) as usize;
            self.px[y * self.w + x]
        };
        let (a, b, c, d) = (at(0, 0), at(1, 0), at(0, 1), at(1, 1));
        std::array::from_fn(|k| {
            let top = a[k] as f32 * (1. - fx) + b[k] as f32 * fx;
            let bottom = c[k] as f32 * (1. - fx) + d[k] as f32 * fx;
            (top * (1. - fy) + bottom * fy) / 255.
        })
    }

    /// Lays `top` over this picture through its alpha times `strength`.
    pub fn blend(&mut self, i: usize, c: [u8; 3], a: f32) {
        let p = &mut self.px[i];
        for k in 0..3 {
            p[k] = (p[k] as f32 * (1. - a) + c[k] as f32 * a + 0.5) as u8;
        }
    }

    pub fn load(data: &[u8]) -> Result<Self> {
        let img = image::load_from_memory(data).context("that picture can't be read")?.to_rgba8();
        let (w, h) = (img.width() as usize, img.height() as usize);
        if w == 0 || h == 0 || w > 8192 || h > 8192 {
            bail!("a picture of {w} x {h} isn't usable");
        }
        Ok(Self { w, h, px: img.pixels().map(|p| p.0).collect() })
    }

    pub fn png(&self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        let mut e = png::Encoder::new(&mut out, self.w as u32, self.h as u32);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        e.write_header()?.write_image_data(&self.px.concat())?;
        Ok(out)
    }
}

/// Eight bytes for sixteen colours: the ends are the farthest apart along the line the colours lie on.
fn encode_colour_block(px: &[[f32; 3]; 16]) -> [u8; 8] {
    use super::math::{add, dot, mul, norm, sub};
    let mean = mul(px.iter().fold([0.; 3], |s, p| add(s, *p)), 1. / 16.);
    let mut axis = [0.299f32, 0.587, 0.114];
    for _ in 0..8 {
        let next = px.iter().fold([0.; 3], |s, p| {
            let d = sub(*p, mean);
            add(s, mul(d, dot(d, axis)))
        });
        if dot(next, next) < 1e-6 {
            // At right angles to the first guess, or a single colour.
            let far = px.iter().map(|p| sub(*p, mean)).max_by(|a, b| dot(*a, *a).total_cmp(&dot(*b, *b)));
            match far {
                Some(d) if dot(d, d) > 1e-3 && dot(d, axis).abs() < 1e-3 => axis = norm(d),
                _ => break,
            }
        } else {
            axis = norm(next);
        }
    }
    let (lo, hi) = px.iter().map(|p| dot(sub(*p, mean), axis)).fold((f32::MAX, f32::MIN), |(a, b), t| (a.min(t), b.max(t)));
    let pack = |t: f32| -> u16 {
        let c = add(mean, mul(axis, t));
        let q = |v: f32, n: f32| (v.clamp(0., 255.) / 255. * n + 0.5) as u16;
        q(c[0], 31.) << 11 | q(c[1], 63.) << 5 | q(c[2], 31.)
    };
    let (mut a, mut b) = (pack(hi), pack(lo));
    if a < b {
        std::mem::swap(&mut a, &mut b);
    }
    let mut out = [0u8; 8];
    out[..2].copy_from_slice(&a.to_le_bytes());
    out[2..4].copy_from_slice(&b.to_le_bytes());
    if a == b {
        return out;
    }
    let open = |c: u16| [(c >> 11) as f32 * 255. / 31., (c >> 5 & 63) as f32 * 255. / 63., (c & 31) as f32 * 255. / 31.];
    let (ca, cb) = (open(a), open(b));
    let set = [ca, cb, add(mul(ca, 2. / 3.), mul(cb, 1. / 3.)), add(mul(ca, 1. / 3.), mul(cb, 2. / 3.))];
    let bits = px.iter().enumerate().fold(0u32, |bits, (i, p)| {
        let off = |k: &usize| {
            let d = sub(*p, set[*k]);
            dot(d, d)
        };
        let best = (0..4).min_by(|x, y| off(x).total_cmp(&off(y))).unwrap_or(0);
        bits | (best as u32) << (2 * i)
    });
    out[4..].copy_from_slice(&bits.to_le_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_survive() {
        let mut img = Image::new(16, 16, [0; 4]);
        for (i, p) in img.px.iter_mut().enumerate() {
            let (x, y) = ((i % 16) as u8, (i / 16) as u8);
            *p = [x * 16, 120, 255 - x * 16, y * 16];
        }
        for (format, channels, parts) in
            [(0x0b06u32, [2, 3, 4, 5], 0..4), (0x1c06, [2, 3, 4, 5], 0..4), (0x1a06, [2, 3, 4, 5], 0..3), (0x1e01, [2, 3, 1, 1], 0..2)]
        {
            let t = img.to_texture("t", format, channels);
            assert_eq!(t.levels.len(), 5);
            let back = Image::from_texture(&t).unwrap();
            for (a, b) in img.px.iter().zip(&back.px) {
                for k in parts.clone() {
                    assert!(a[k].abs_diff(b[k]) < 20, "{format:x} {a:?} {b:?}");
                }
            }
        }
    }
}
