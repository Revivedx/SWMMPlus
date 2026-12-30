//! Which pipe and bank bits (`swizzle & 0x700`) a Wii U texture's data was really tiled with.
//!
//! Some tools leave them at zero in the Tex1 header while the data is tiled with the ones the Tex2 file still has, and tiles
//! of the picture then change places. The smallest mip levels aren't tiled that way, so they show how the picture must look.

use anyhow_ext::{Context, Result};

use super::gx2::{self, Surface};

pub const MASK: u32 = 0x700;

/// The swizzle to read a texture with: its picture (level 0) and its mip levels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Swizzle {
    pub image: u32,
    pub mips: u32,
}

impl Swizzle {
    pub fn of(s: &Surface) -> Self {
        Self { image: s.swizzle, mips: s.swizzle }
    }
}

/// Elements (blocks, or pixels of a format without blocks) along the side of the tile the bits move.
const TILE: usize = 8;

/// The other bits win only if the header's reading is this many times worse, plus half a step of 255.
pub const TWIN: f64 = 1.5;
/// The same with the mip levels of the main mod's Tex2, for an option without its own: they may be of another picture.
/// With wholly unrelated pictures 1.5 changed 24 right headers of 25739, and this 2.
pub const MAIN_MOD: f64 = 2.0;

fn five_six_five(b: &[u8]) -> [f64; 3] {
    let c = u16::from_le_bytes([b[0], b[1]]);
    [(c >> 11) as f64 * 255.0 / 31.0, (c >> 5 & 63) as f64 * 255.0 / 63.0, (c & 31) as f64 * 255.0 / 31.0]
}

/// One element as a few smooth values of 0 to 255. The two end values of a block are close enough to its mean.
fn values(format: u32, e: &[u8]) -> [f64; 4] {
    let signed = format & 0x200 != 0;
    let ends = |b: &[u8]| {
        let v = |x: u8| if signed { (x as i8 as f64 + 128.0) / 2.0 } else { x as f64 / 2.0 };
        v(b[0]) + v(b[1])
    };
    let colour = |b: &[u8]| {
        let (a, z) = (five_six_five(b), five_six_five(&b[2..]));
        [(a[0] + z[0]) / 2.0, (a[1] + z[1]) / 2.0, (a[2] + z[2]) / 2.0, 0.0]
    };
    match format & 0x3f {
        0x31 => colour(e),
        0x32 | 0x33 => colour(&e[8..]),
        0x34 => [ends(e), 0.0, 0.0, 0.0],
        0x35 => [ends(e), ends(&e[8..]), 0.0, 0.0],
        0x0a => {
            let c = u16::from_le_bytes([e[0], e[1]]);
            let five = |shift: u32| (c >> shift & 31) as f64 * 255.0 / 31.0;
            [five(0), five(5), five(10), (c >> 15) as f64 * 255.0]
        }
        _ => std::array::from_fn(|i| e.get(i).map_or(0.0, |v| *v as f64)),
    }
}

/// One level, all its slices, read with some bits.
struct Level {
    format: u32,
    width: usize,
    height: usize,
    bytes: usize,
    slices: Vec<Vec<u8>>,
}

impl Level {
    fn mean(&self, slice: &[u8], x: usize, y: usize, side: usize) -> [f64; 4] {
        let mut sum = [0.0; 4];
        for (yy, xx) in (y..y + side).flat_map(|yy| (x..x + side).map(move |xx| (yy, xx))) {
            let v = values(self.format, &slice[(yy * self.width + xx) * self.bytes..][..self.bytes]);
            sum.iter_mut().zip(v).for_each(|(s, v)| *s += v);
        }
        sum.map(|s| s / (side * side) as f64)
    }

    /// How far the tiles are from the same places of the next smaller level: the sum over the tiles, and how many there are.
    fn against(&self, smaller: &Level) -> (f64, usize) {
        let half = TILE / 2;
        let across = (self.width / TILE).min(smaller.width / half);
        let down = (self.height / TILE).min(smaller.height / half);
        let mut sum = 0.0;
        for (a, b) in self.slices.iter().zip(&smaller.slices) {
            for (y, x) in (0..down).flat_map(|y| (0..across).map(move |x| (y, x))) {
                let (p, q) = (self.mean(a, x * TILE, y * TILE, TILE), smaller.mean(b, x * half, y * half, half));
                sum += p.iter().zip(q).map(|(p, q)| (p - q).abs()).sum::<f64>();
            }
        }
        (sum, across * down * self.slices.len())
    }
}

fn level(s: &Surface, mips: &[u8], n: u32, swizzle: u32) -> Result<Level> {
    let (bits, _) = gx2::format_bits(s.format).context("format")?;
    let l = gx2::level_info(s, n)?;
    let data = if n == 0 { &s.image[..] } else { gx2::mip_level(s, mips, n, &l).context("the mip data is cut short")?.1 };
    Ok(Level {
        format: s.format,
        width: l.width_elems as usize,
        height: l.height_elems as usize,
        bytes: bits as usize / 8,
        slices: (0..gx2::slices(s)).map(|k| gx2::untile_slice(data, k, &l, bits, swizzle)).collect::<Result<_>>()?,
    })
}

/// The distance of each level in `levels` from the next smaller one, a mean over all their tiles, and of the last one alone.
fn distance(s: &Surface, mips: &[u8], levels: std::ops::Range<u32>, bits: [u32; 2]) -> Result<Option<(f64, f64)>> {
    let read = |n: u32| level(s, mips, n, if n == 0 { bits[0] } else { bits[1] });
    let mut larger = read(levels.start)?;
    let (mut sum, mut tiles, mut last) = (0.0, 0, None);
    for n in levels {
        let smaller = read(n + 1)?;
        let (d, t) = larger.against(&smaller);
        if t > 0 {
            sum += d;
            tiles += t;
            last = Some(d / t as f64);
        }
        larger = smaller;
    }
    Ok(last.map(|last| (sum / tiles as f64, last)))
}

/// The bits to read `s` with, when its own header has none and its Tex2 twin (`other`, with the mip data `mips`) has some.
/// `None` when there is nothing to settle. The header's stay unless the data clearly says otherwise (`times`: TWIN or
/// MAIN_MOD), and the picture and the mip levels are settled apart, as an author's tool may have tiled only one of them anew.
pub fn settle(s: &Surface, mips: &[u8], other: u32, times: f64) -> Option<Swizzle> {
    let header = Swizzle::of(s);
    let tiled = |n: u32| gx2::level_info(s, n).map(|l| l.tile_mode >= 4);
    if s.swizzle & MASK != 0 || other & MASK == 0 || !tiled(0).unwrap_or(false) {
        return None;
    }
    let bits = s.swizzle | (other & MASK);
    let clearly_worse = |header: f64, other: f64| header > times * other + 0.5;
    let settled = (|| -> Result<Swizzle> {
        // the first level those bits don't move; without one nothing shows how the others must look
        let mut plain = None;
        for n in 1..s.mips {
            if !tiled(n)? {
                plain = Some(n);
                break;
            }
        }
        let Some(plain) = plain else { return Ok(header) };
        let mut out = header;
        if plain > 1 {
            let read = |b: u32| distance(s, mips, 1..plain, [b, b]);
            let (Some(a), Some(b)) = (read(s.swizzle)?, read(bits)?) else { return Ok(header) };
            if clearly_worse(a.0, b.0) && b.1 <= a.1 {
                out.mips = bits;
            } else if !clearly_worse(b.0, a.0) {
                return Ok(header); // level 1 isn't sure, so it can't tell about the picture
            }
        }
        let read = |b: u32| distance(s, mips, 0..1, [b, out.mips]);
        if let (Some(a), Some(b)) = (read(s.swizzle)?, read(bits)?)
            && clearly_worse(a.0, b.0)
        {
            out.image = bits;
        }
        Ok(out)
    })();
    Some(settled.unwrap_or(header)) // data that can't be read says nothing
}

#[cfg(test)]
mod tests {
    use super::super::{Converted, bntx, resample, wiiu_textures};
    use super::*;

    const RGBA8: u32 = 0x1a;
    const BC1: u32 = 0x31;

    /// A picture with its mip levels, one list of levels for each slice, and the bits its data is tiled with.
    #[derive(Clone)]
    struct Made {
        format: u32,
        side: u32,
        slices: Vec<Vec<Vec<u8>>>,
        image_bits: u32,
        mip_bits: u32,
    }

    fn halved(px: &[u8], side: usize) -> Vec<u8> {
        let half = side / 2;
        let at = |x: usize, y: usize, c: usize| px[(y * side + x) * 4 + c] as u32;
        (0..half * half * 4)
            .map(|i| {
                let (x, y, c) = (i / 4 % half * 2, i / 4 / half * 2, i % 4);
                ((at(x, y, c) + at(x + 1, y, c) + at(x, y + 1, c) + at(x + 1, y + 1, c)) / 4) as u8
            })
            .collect()
    }

    fn levels(format: u32, side: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> Vec<Vec<u8>> {
        let mut px: Vec<u8> = (0..side * side).flat_map(|i| pixel(i % side, i / side)).collect();
        let mut out = Vec::new();
        let mut n = side as usize;
        while n >= 4 {
            out.push(if format == BC1 { resample::encode_bc1(&px, n, n) } else { px.clone() });
            px = halved(&px, n);
            n /= 2;
        }
        out
    }

    fn made(format: u32, side: u32, bits: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> Made {
        Made { format, side, slices: vec![levels(format, side, pixel)], image_bits: bits, mip_bits: bits }
    }

    /// Circles on a gradient.
    fn scene(x: u32, y: u32) -> [u8; 4] {
        let inside = |cx: i32, cy: i32, r: i32| (x as i32 - cx).pow(2) + (y as i32 - cy).pow(2) < r * r;
        match (inside(70, 60, 45), inside(180, 170, 60), inside(200, 40, 25)) {
            (true, ..) => [220, 40, 30, 255],
            (_, true, _) => [30, 200, 60, 255],
            (.., true) => [250, 250, 90, 255],
            _ => [(x / 2) as u8, (y / 2) as u8, 128, 255],
        }
    }

    impl Made {
        fn surface(&self, header: u32) -> Surface {
            let mut s = Surface {
                name: "Test_Nrm".into(),
                dim: if self.slices.len() > 1 { gx2::DIM_2D_ARRAY } else { 1 },
                width: self.side,
                height: self.side,
                depth: self.slices.len() as u32,
                mips: self.slices[0].len() as u32,
                format: self.format,
                aa: 0,
                image_size: 0,
                mip_size: 0,
                tile_mode: 4,
                swizzle: header,
                alignment: 0,
                pitch: 0,
                mip_offsets: [0; 13],
                comp_sel: [0, 1, 2, 3],
                image: vec![],
                mip_data: vec![],
                data_at: None,
                mip_at: None,
                user_data: vec![],
            };
            let bpp = gx2::format_bits(s.format).unwrap().0;
            let bytes = bpp as usize / 8;
            for level in 0..s.mips {
                let l = gx2::level_info(&s, level).unwrap();
                let slices = self.slices.len();
                let room = l.size as usize * if level > 0 { slices.next_power_of_two() } else { slices };
                let mut data = vec![0u8; room];
                let bits = if level == 0 { self.image_bits } else { self.mip_bits };
                for (k, slice) in self.slices.iter().enumerate() {
                    for (i, e) in slice[level as usize].chunks(bytes).enumerate() {
                        let (x, y) = (i as u32 % l.width_elems, i as u32 / l.width_elems);
                        let at = gx2::address_in_slice(x, y, k as u32, &l, bpp, bits) as usize;
                        data[at..at + bytes].copy_from_slice(e);
                    }
                }
                if level == 0 {
                    (s.pitch, s.image_size, s.alignment) = (l.pitch, room as u32, l.base_align);
                    s.image = data;
                } else {
                    let at = s.mip_data.len().next_multiple_of(l.base_align as usize);
                    s.mip_data.resize(at, 0);
                    s.mip_data.extend(data);
                    s.mip_offsets[level as usize - 1] = if level == 1 { room as u32 } else { at as u32 };
                }
            }
            s.mip_size = s.mip_data.len() as u32;
            s
        }

        /// Its Tex1 and Tex2 files, with these bits in their headers.
        fn files(&self, tex1: u32, tex2: u32) -> (Vec<u8>, Vec<u8>) {
            let s = self.surface(tex1);
            let twin = Surface { swizzle: tex2, image: s.mip_data.clone(), ..s.clone() };
            (file(&s), file(&twin))
        }

        fn whole(&self) -> Vec<Vec<u8>> {
            (0..self.slices[0].len()).map(|l| self.slices.iter().flat_map(|s| s[l].clone()).collect()).collect()
        }
    }

    /// A Wii U BFRES with this one texture and nothing else.
    fn file(s: &Surface) -> Vec<u8> {
        let (group, ftex, name) = (0x40usize, 0x80usize, 0x144usize);
        let data = 0x200usize;
        let mut b = vec![0u8; data];
        let mut put = |o: usize, v: u32| b[o..o + 4].copy_from_slice(&v.to_be_bytes());
        put(0, u32::from_be_bytes(*b"FRES"));
        put(8, 0xfeff_0000);
        put(0x24, (group - 0x24) as u32);
        put(group + 4, 1);
        put(group + 24 + 12, (ftex - group - 36) as u32);
        put(ftex, u32::from_be_bytes(*b"FTEX"));
        for (k, v) in [s.dim, s.width, s.height, s.depth, s.mips, s.format, s.aa].into_iter().enumerate() {
            put(ftex + 4 + 4 * k, v);
        }
        put(ftex + 0x24, s.image_size);
        put(ftex + 0x2c, s.mip_size);
        put(ftex + 0x34, s.tile_mode);
        put(ftex + 0x38, s.swizzle);
        put(ftex + 0x3c, s.alignment);
        put(ftex + 0x40, s.pitch);
        for (k, v) in s.mip_offsets.into_iter().enumerate() {
            put(ftex + 0x44 + 4 * k, v);
        }
        put(ftex + 0x88, u32::from_be_bytes(s.comp_sel));
        put(ftex + 0xa8, (name - ftex - 0xa8) as u32);
        put(ftex + 0xb0, (data - ftex - 0xb0) as u32);
        put(name - 4, s.name.len() as u32);
        b[name..name + s.name.len()].copy_from_slice(s.name.as_bytes());
        b.extend(&s.image);
        b
    }

    fn convert(m: &Made, tex1: u32, tex2: u32) -> (Vec<Vec<u8>>, Converted) {
        let (a, b) = m.files(tex1, tex2);
        let (mut t, r): (Vec<bntx::Texture>, _) = wiiu_textures(&[&a], &[&b], &[]).unwrap();
        (t.remove(0).levels, r)
    }

    fn all_bits() -> impl Iterator<Item = u32> {
        (1..8).map(|b| b << 8)
    }

    #[test]
    fn a_header_without_its_bits_takes_them_from_tex2() {
        for format in [RGBA8, BC1] {
            let one = made(format, 256, 0, scene);
            for bits in all_bits() {
                let m = Made { image_bits: bits, mip_bits: bits, ..one.clone() };
                let (levels, r) = convert(&m, 0, bits);
                assert!(levels == m.whole(), "format {format:#x}, bits {bits:#x}");
                let want = format!("Test_Nrm: picture and mip levels read with swizzle {bits:#x} from Tex2, Tex1 says 0x0");
                assert_eq!((r.reswizzled, r.zero_kept), (vec![want], 0));
            }
        }
    }

    #[test]
    fn a_right_header_stays() {
        for format in [RGBA8, BC1] {
            let zero = made(format, 256, 0, scene); // truly tiled with zero, and Tex2 says something else
            for bits in all_bits() {
                let (levels, r) = convert(&zero, 0, bits);
                assert!(levels == zero.whole(), "format {format:#x}, bits {bits:#x}");
                assert_eq!((r.reswizzled, r.zero_kept), (vec![], 1));
                let m = Made { image_bits: bits, mip_bits: bits, ..zero.clone() };
                for other in [0, bits ^ 0x700, bits] {
                    let (levels, r) = convert(&m, bits, other);
                    assert!(levels == m.whole(), "format {format:#x}, bits {bits:#x}, Tex2 {other:#x}");
                    assert_eq!((r.reswizzled, r.zero_kept), (vec![], 0));
                }
            }
        }
    }

    #[test]
    fn picture_and_mip_levels_are_settled_apart() {
        for bits in all_bits() {
            for (image_bits, mip_bits, part) in [(0, bits, "mip levels"), (bits, 0, "picture")] {
                let m = Made { image_bits, mip_bits, ..made(RGBA8, 256, 0, scene) };
                let (levels, r) = convert(&m, 0, bits);
                assert!(levels == m.whole(), "{part}, bits {bits:#x}");
                assert!(r.reswizzled[0].starts_with(&format!("Test_Nrm: {part} read")), "{:?}", r.reswizzled);
            }
        }
    }

    #[test]
    fn arrays_are_settled_with_all_their_slices() {
        for bits in all_bits() {
            let mut m = made(RGBA8, 128, bits, scene);
            m.slices.push(levels(RGBA8, 128, |x, y| scene(y, x)));
            m.slices.push(levels(RGBA8, 128, |x, y| scene(255 - x, y)));
            assert!(convert(&m, 0, bits).0 == m.whole(), "bits {bits:#x}");
        }
    }

    #[test]
    fn data_that_says_nothing_changes_nothing() {
        let as_the_header_says = |s: &Surface, mips: &[u8]| {
            assert_eq!(settle(s, mips, 0x300, TWIN), Some(Swizzle { image: 0, mips: 0 }));
        };
        let flat = made(RGBA8, 256, 0x300, |_, _| [90, 120, 200, 255]).surface(0);
        as_the_header_says(&flat, &flat.mip_data);

        let whole = made(RGBA8, 256, 0x300, scene).surface(0);
        as_the_header_says(&whole, &whole.mip_data[..whole.mip_data.len() / 2]); // mip data cut short
        as_the_header_says(&whole, &[]);
        as_the_header_says(&Surface { mips: 1, ..whole.clone() }, &[]);
        as_the_header_says(&Surface { mips: 3, ..whole.clone() }, &whole.mip_data); // no level that isn't shuffled

        // and nothing to settle: no bits in Tex2, bits in Tex1, or a texture those bits don't move
        assert_eq!(settle(&whole, &whole.mip_data, 0, TWIN), None);
        assert_eq!(settle(&Surface { swizzle: 0x100, ..whole.clone() }, &whole.mip_data, 0x300, TWIN), None);
        assert_eq!(settle(&Surface { tile_mode: 2, ..whole }, &[], 0x300, TWIN), None);
    }

    #[test]
    fn without_a_tex2_the_header_is_used() {
        let m = made(RGBA8, 256, 0x300, scene);
        let (a, _) = m.files(0, 0);
        let (t, r) = wiiu_textures(&[&a], &[], &[]).unwrap();
        assert!(t[0].levels == [gx2::untile_all(&m.surface(0), None).unwrap().remove(0)]);
        assert_eq!((r.reswizzled, r.zero_kept), (vec![], 0));
    }

    /// An option of a mod with only the Tex1: the main part's Tex2 gives the bits, and none of its mip levels.
    #[test]
    fn an_option_without_a_tex2_looks_at_the_main_mods() {
        for format in [RGBA8, BC1] {
            let one = made(format, 256, 0, scene);
            let other = made(format, 256, 0, |x, y| {
                let [r, g, b, a] = scene(x, y); // the option's picture has other colours
                [b, r / 2 + 60, g, a]
            });
            for bits in all_bits() {
                let main = Made { image_bits: bits, mip_bits: bits, ..one.clone() }.files(bits, bits).1;
                for (picture, tiled) in [(&one, bits), (&one, 0), (&other, bits), (&other, 0)] {
                    let m = Made { image_bits: tiled, ..picture.clone() };
                    let (t, r) = wiiu_textures(&[&m.files(0, 0).0], &[], &[&main]).unwrap();
                    assert_eq!(t[0].levels.len(), 1);
                    let right = t[0].levels[0] == m.whole()[0];
                    // a right header stays right whatever the main mod's picture is
                    assert!(right || (tiled != 0 && std::ptr::eq(picture, &other)), "format {format:#x}, bits {bits:#x}");
                    assert_eq!(r.reswizzled.len(), (tiled != 0 && right) as usize);
                }
            }
        }
        let m = made(RGBA8, 256, 0x300, scene);
        let (a, b) = m.files(0, 0x300);
        let (t, _) = wiiu_textures(&[&a], &[], &[b"broken"]).unwrap(); // one that can't be read is no reason to stop
        assert_eq!(t[0].levels.len(), 1);
        assert!(wiiu_textures(&[&a], &[&b], &[b"broken"]).unwrap().0[0].levels == m.whole());
    }

    /// The same through a whole BNP: the main part's Tex2 in a pack or loose, the option's Tex1 loose or in a pack.
    #[test]
    fn a_bnps_option_looks_in_the_main_mods_files() {
        // (the tests that set the temporary folder remove it when they end)
        let _turn = crate::util::TEMP_ROOT_TURN.lock();
        use roead::{Endian, sarc::SarcWriter};
        let m = made(BC1, 256, 0x500, scene);
        let (tex1, tex2) = m.files(0, 0x500);
        let put = |root: &std::path::Path, packed: bool, name: &str, data: &[u8]| {
            let (path, data) = if packed {
                let mut w = SarcWriter::new(Endian::Big);
                w.add_file(&format!("Model/{name}"), data.to_vec());
                (root.join("Pack/TitleBG.pack"), w.to_binary())
            } else {
                (root.join("Model").join(name), roead::yaz0::compress(data))
            };
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, data).unwrap();
        };
        for (main_packed, option_packed) in [(true, false), (false, false), (true, true), (false, true)] {
            let dir = crate::util::new_temp_dir().unwrap();
            let option = dir.join("options/Red hair");
            put(&dir.join("content"), false, "Link.Tex1.sbfres", &tex1);
            put(&dir.join("content"), main_packed, "Link.Tex2.sbfres", &tex2);
            put(&option.join("content"), option_packed, "Link.Tex1.sbfres", &tex1);
            crate::wiiu_convert::convert_bnp_dir(&dir, "content", "aoc", None).unwrap();
            let read = |root: &std::path::Path, packed: bool| {
                let d = if packed {
                    let pack = std::fs::read(root.join("content/Pack/TitleBG.pack")).unwrap();
                    roead::sarc::Sarc::new(pack.as_slice()).unwrap().get_data("Model/Link.Tex.sbfres").unwrap().to_vec()
                } else {
                    std::fs::read(root.join("content/Model/Link.Tex.sbfres")).unwrap()
                };
                let d = if d.starts_with(b"Yaz0") { roead::yaz0::decompress(&d).unwrap() } else { d };
                bntx::parse(super::super::bntx_of(&d).unwrap()).unwrap().remove(0).levels
            };
            let case = format!("main mod's Tex2 in a pack: {main_packed}, option's Tex1 in a pack: {option_packed}");
            assert!(read(&dir, main_packed) == m.whole(), "main part; {case}");
            assert!(read(&option, option_packed)[0] == m.whole()[0], "option; {case}");
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    /// And through a UKMM package made for Wii U.
    #[test]
    fn a_packages_option_looks_in_the_main_mods_files() {
        let _turn = crate::util::TEMP_ROOT_TURN.lock();
        use uk_content::{prelude::Endian, resource::ResourceData};
        use uk_mod::{Meta, ModPlatform};
        let m = made(BC1, 256, 0x500, scene);
        let (tex1, tex2) = m.files(0, 0x500);
        let dir = crate::util::new_temp_dir().unwrap();
        let option = dir.join("options/Red hair");
        let put = |root: &std::path::Path, name: &str, data: &[u8]| {
            let bytes = minicbor_ser::to_vec(&ResourceData::Binary(data.to_vec())).unwrap();
            std::fs::create_dir_all(root.join("Model")).unwrap();
            std::fs::write(root.join("Model").join(name), uk_mod::zstd::encode_all(bytes.as_slice(), 3).unwrap()).unwrap();
        };
        put(&dir, "Link.Tex1.bfres", &tex1);
        put(&dir, "Link.Tex2.bfres", &tex2);
        put(&option, "Link.Tex1.bfres", &tex1);
        let meta = Meta {
            api: Default::default(),
            name: "Test".into(),
            version: "1".into(),
            author: Default::default(),
            category: uk_mod::ModCategory::None,
            description: Default::default(),
            platform: ModPlatform::Specific(Endian::Big),
            url: None,
            options: vec![],
            masters: Default::default(),
        };
        std::fs::write(dir.join("meta.yml"), serde_yaml::to_string(&meta).unwrap()).unwrap();
        crate::wiiu_package::convert_dir(&dir, None).unwrap();
        let read = |root: &std::path::Path| {
            let d = uk_mod::zstd::decode_all(&*std::fs::read(root.join("Model/Link.Tex.bfres")).unwrap()).unwrap();
            let ResourceData::Binary(d) = minicbor_ser::from_slice(&d).unwrap() else { panic!("not a plain file") };
            bntx::parse(super::super::bntx_of(&d).unwrap()).unwrap().remove(0).levels
        };
        assert!(read(&dir) == m.whole());
        assert!(read(&option)[0] == m.whole()[0]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The property that matters: whatever the picture looks like, a header that is right is never changed.
    #[test]
    fn zero_right_headers_broken() {
        let mut state = 0x2545_f491_4f6c_dd1du64;
        let mut random = |n: u32| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            ((state >> 33) as u32) % n
        };
        let mut fixed = 0;
        const PICTURES: u32 = 48;
        for n in 0..PICTURES {
            let noise: Vec<u8> = (0..256).map(|_| random(256) as u8).collect();
            let (a, b, step, loud) = (random(256), random(256), 1 << random(8), random(64) + 1);
            let pixel = |x: u32, y: u32| {
                let grain = noise[((x * 7 + y * 13) ^ (x / 3 * y)) as usize & 255] as u32;
                let v = match n % 6 {
                    0 => grain,                                                   // noise
                    1 => if (x / step + y / step) % 2 == 0 { a } else { b },       // a chessboard, also of whole tiles
                    2 => if x / step % 2 == 0 { a } else { b },                    // stripes
                    3 => a + grain % loud,                                        // nearly flat
                    4 => noise[(y / 8 * 16 + x / 8) as usize & 255] as u32,        // tiles that have nothing in common
                    _ => (x * a / 256 + y * b / 256) / 2 + grain % loud,           // a gradient with grain
                };
                [v.min(255) as u8, (v / 2).min(255) as u8, 128, 255]
            };
            let slices = vec![levels(RGBA8, 128, pixel)];
            // mip levels of a tool that doesn't average: lighter, and with contrast of its own
            let slices = if n % 2 == 0 { slices } else {
                slices.into_iter().map(|s| s.into_iter().enumerate().map(|(l, d)| {
                    d.into_iter().map(|v| if l == 0 { v } else { (v as u32 * 9 / 8 + random(9)).min(255) as u8 }).collect()
                }).collect()).collect()
            };
            for bits in all_bits() {
                for (image_bits, mip_bits) in [(0, 0), (bits, 0), (0, bits), (bits, bits)] {
                    let s = Made { format: RGBA8, side: 128, slices: slices.clone(), image_bits, mip_bits }.surface(0);
                    let got = settle(&s, &s.mip_data, bits, TWIN).unwrap();
                    assert!(image_bits != 0 || got.image == 0, "picture {n}, bits {bits:#x}, {got:x?}");
                    assert!(mip_bits != 0 || got.mips == 0, "mip levels of picture {n}, bits {bits:#x}, {got:x?}");
                    fixed += (image_bits != 0 && got.image == bits) as u32;
                }
            }
        }
        assert!(fixed > PICTURES * 14 / 3, "only {fixed} of {} wrong pictures were put right", PICTURES * 14);
    }
}
