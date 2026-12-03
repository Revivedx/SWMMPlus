//! Colour LUTs for Savage Wind from the Free LUT Mega Vault (github.com/Hoggormino/free-lut-mega-vault).
//!
//! The vault's index lists every LUT; SWMM+ shows the ones Savage Wind can use, downloads one on the player's PC to
//! preview it on its own screenshots, and on accept copies it into `<data root>/luts/` and names it in
//! `savagewind.ini` (`colour_lut`, `colour_lut_strength`). Nothing from the vault ships with SWMM+.
//!
//! The vault's index doesn't tell 1D LUTs apart and lists LUTs bigger than Savage Wind reads: read_lut makes every
//! one a 3D LUT of at most 64 points, which is what gets previewed and installed.
//!
//! The preview grades like Savage Wind's `grade_lut.frag`: on the sRGB-encoded picture, the LUT sampled trilinearly
//! after DOMAIN_MIN / DOMAIN_MAX, mixed in by the strength.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

/// The vault's files, raw.
pub const VAULT_RAW: &str = "https://raw.githubusercontent.com/Hoggormino/free-lut-mega-vault/main/";
/// Its index of every LUT.
pub const VAULT_INDEX: &str = "https://raw.githubusercontent.com/Hoggormino/free-lut-mega-vault/main/lut_index.json";
/// The vault's page, for the credit.
pub const VAULT_PAGE: &str = "https://github.com/Hoggormino/free-lut-mega-vault";

/// Colour spaces of LUTs made for camera log or HDR footage: on the game's picture they look washed out or burnt.
const NOT_FOR_GAMES: &[&str] = &[
    "Camera-Log-Universal",
    "Apple-Log-v1",
    "Apple-Log-2",
    "Sony-SLog-Cine",
    "ARRI-RED-Log",
    "ACES-AgX-HDR",
];
/// The largest LUT Savage Wind reads (LUT_3D_SIZE 2..64).
pub const MAX_SIZE: u32 = 64;

#[derive(Debug, Deserialize)]
struct IndexEntry {
    filename: String,
    path: String,
    #[serde(default)]
    category: String,
    #[serde(default)]
    color_space: String,
    #[serde(default)]
    style: String,
    #[serde(default)]
    grid_size: String,
    #[serde(default)]
    size_kb: u64,
}

/// A LUT of the vault that Savage Wind can use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultLut {
    /// The name shown: the file's name without the vault's [tags] and extension.
    pub name: String,
    pub file_name: String,
    /// Its path in the vault.
    pub path: String,
    /// The vault's folder, without its number ("Analog Film Print Stocks").
    pub category: String,
    /// The folder as the vault names it ("05_Analog_Film_Print_Stocks"), for the vault's order.
    pub folder: String,
    pub style: String,
    /// Points per side (17, 33, 64...).
    pub size: u32,
    pub size_kb: u64,
}

impl VaultLut {
    /// Where to download it.
    pub fn url(&self) -> String {
        let mut url = VAULT_RAW.to_string();
        for b in self.path.bytes() {
            match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => url.push(b as char),
                _ => url.push_str(&format!("%{b:02X}")),
            }
        }
        url
    }

    /// The file name it gets in Savage Wind's LUT folder, which Savage Wind shows without the extension.
    pub fn install_name(&self) -> String {
        let name: String = self
            .name
            .chars()
            .map(|c| if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() { '_' } else { c })
            .collect();
        let name = name.trim().trim_end_matches('.');
        format!("{}.cube", if name.is_empty() { "LUT" } else { name })
    }
}

/// "[A][B][17pt]_Kodak_2383.cube" -> "Kodak 2383".
fn display_name(file_name: &str) -> String {
    let mut rest = file_name.strip_suffix(".cube").or_else(|| file_name.strip_suffix(".CUBE")).unwrap_or(file_name);
    while let Some(after) = rest.strip_prefix('[').and_then(|r| r.split_once(']')).map(|(_, r)| r) {
        rest = after;
    }
    let name = rest.trim_start_matches(['_', '-', ' ']).replace('_', " ");
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() { file_name.to_string() } else { name }
}

/// "05_Analog_Film_Print_Stocks" -> "Analog Film Print Stocks".
fn category_name(folder: &str) -> String {
    let rest = folder.split_once('_').filter(|(n, _)| n.chars().all(|c| c.is_ascii_digit())).map_or(folder, |(_, r)| r);
    rest.replace('_', " ")
}

/// The LUTs of the vault's index that Savage Wind can use, sorted by category and name.
pub fn parse_index(data: &[u8]) -> Result<Vec<VaultLut>> {
    let entries: Vec<IndexEntry> = serde_json::from_slice(data).context("The LUT list isn't what SWMM+ expected")?;
    let mut luts: Vec<VaultLut> = entries
        .into_iter()
        .filter_map(|e| {
            if !e.filename.to_ascii_lowercase().ends_with(".cube")
                || NOT_FOR_GAMES.contains(&e.color_space.as_str())
                || e.style == "Technical-Conversion"
            {
                return None;
            }
            let size: u32 = e.grid_size.split('x').next()?.trim().parse().ok()?;
            if size < 2 {
                return None;
            }
            Some(VaultLut {
                name: display_name(&e.filename),
                category: category_name(&e.category),
                folder: e.category.clone(),
                style: e.style.replace('-', " "),
                file_name: e.filename,
                path: e.path,
                size,
                size_kb: e.size_kb,
            })
        })
        .collect();
    luts.sort_by(|a, b| a.folder.cmp(&b.folder).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    luts.dedup_by(|a, b| a.path == b.path);
    Ok(luts)
}

/// A 3D LUT as Savage Wind reads it (runtime/color_grade.c read_cube).
#[derive(Debug, Clone)]
pub struct Cube {
    pub size: usize,
    /// size^3 RGB entries, red fastest.
    pub rgb: Vec<f32>,
    pub domain_min: [f32; 3],
    pub domain_max: [f32; 3],
}

fn three(s: &str) -> Option<[f32; 3]> {
    let mut it = s.split_whitespace().map(|v| v.parse::<f32>());
    let v = [it.next()?.ok()?, it.next()?.ok()?, it.next()?.ok()?];
    Some(v)
}

/// Reads a .cube with Savage Wind's rules, so a LUT that previews also loads in the game.
pub fn parse_cube(text: &str) -> Result<Cube> {
    let mut size = 0usize;
    let mut rgb = Vec::new();
    let (mut domain_min, mut domain_max) = ([0.0f32; 3], [1.0f32; 3]);
    for line in text.lines() {
        let s = line.trim_start_matches(['\u{feff}', ' ', '\t']).trim_end();
        if s.is_empty() || s.starts_with('#') {
            continue;
        }
        if let Some(n) = s.strip_prefix("LUT_3D_SIZE") {
            let n: usize = n.trim().parse().context("bad LUT_3D_SIZE")?;
            if size != 0 || !(2..=MAX_SIZE as usize).contains(&n) {
                bail!("LUT_3D_SIZE not 2..64");
            }
            size = n;
            rgb.reserve(n * n * n * 3);
        } else if s.starts_with("LUT_1D_SIZE") {
            bail!("a 1D LUT (Savage Wind reads only 3D LUTs)");
        } else if let Some(v) = s.strip_prefix("DOMAIN_MIN") {
            domain_min = three(v).context("bad DOMAIN_MIN")?;
        } else if let Some(v) = s.strip_prefix("DOMAIN_MAX") {
            domain_max = three(v).context("bad DOMAIN_MAX")?;
        } else if s.starts_with(|c: char| c.is_ascii_alphabetic()) {
            continue;
        } else if let Some(v) = three(s) {
            if size == 0 {
                bail!("data before LUT_3D_SIZE");
            }
            if rgb.len() == size * size * size * 3 {
                bail!("more data than LUT_3D_SIZE");
            }
            rgb.extend_from_slice(&v);
        } else {
            bail!("a line that isn't a keyword or three numbers");
        }
    }
    if size == 0 {
        bail!("no LUT_3D_SIZE");
    }
    if rgb.len() != size * size * size * 3 {
        bail!("less data than LUT_3D_SIZE");
    }
    if (0..3).any(|i| domain_max[i] <= domain_min[i]) {
        bail!("DOMAIN_MAX not above DOMAIN_MIN");
    }
    Ok(Cube { size, rgb, domain_min, domain_max })
}

/// A 1D LUT: one curve per channel.
struct Curves {
    size: usize,
    rgb: Vec<f32>,
    domain_min: [f32; 3],
    domain_max: [f32; 3],
}

impl Curves {
    fn sample(&self, c: [f32; 3]) -> [f32; 3] {
        let last = (self.size - 1) as f32;
        let mut out = [0f32; 3];
        for i in 0..3 {
            let t = ((c[i] - self.domain_min[i]) / (self.domain_max[i] - self.domain_min[i])).clamp(0.0, 1.0) * last;
            let f = t.floor().min(last - 1.0);
            let k = f as usize;
            let w = t - f;
            out[i] = self.rgb[k * 3 + i] * (1.0 - w) + self.rgb[(k + 1) * 3 + i] * w;
        }
        out
    }
}

/// The size of the 3D LUT SWMM+ makes from a 1D LUT or from a 3D LUT too big for Savage Wind.
const CONVERTED_SIZE: usize = 64;

fn range(v: &str) -> Option<[f32; 2]> {
    let mut it = v.split_whitespace().map(|x| x.parse::<f32>());
    Some([it.next()?.ok()?, it.next()?.ok()?])
}

/// Reads any .cube (3D, 1D, a 1D shaper before a 3D table, or bigger than 64 points) as a 3D LUT Savage Wind can
/// read: the vault's index doesn't tell 1D LUTs apart, and they look the same once made 3D.
pub fn read_lut(text: &str) -> Result<Cube> {
    let (mut size1, mut size3) = (0usize, 0usize);
    let (mut data1, mut data3) = (Vec::new(), Vec::new());
    let (mut min1, mut max1, mut min3, mut max3) = ([0.0f32; 3], [1.0f32; 3], [0.0f32; 3], [1.0f32; 3]);
    let (mut dmin, mut dmax) = (None, None);
    for line in text.lines() {
        let s = line.trim_start_matches(['\u{feff}', ' ', '\t']).trim_end();
        if s.is_empty() || s.starts_with('#') {
            continue;
        }
        if let Some(n) = s.strip_prefix("LUT_3D_SIZE") {
            size3 = n.trim().parse().context("bad LUT_3D_SIZE")?;
            anyhow::ensure!((2..=256).contains(&size3), "LUT_3D_SIZE {size3}");
        } else if let Some(n) = s.strip_prefix("LUT_1D_SIZE") {
            size1 = n.trim().parse().context("bad LUT_1D_SIZE")?;
            anyhow::ensure!((2..=65536).contains(&size1), "LUT_1D_SIZE {size1}");
        } else if let Some(v) = s.strip_prefix("DOMAIN_MIN") {
            dmin = Some(three(v).context("bad DOMAIN_MIN")?);
        } else if let Some(v) = s.strip_prefix("DOMAIN_MAX") {
            dmax = Some(three(v).context("bad DOMAIN_MAX")?);
        } else if let Some(v) = s.strip_prefix("LUT_1D_INPUT_RANGE") {
            let [a, b] = range(v).context("bad LUT_1D_INPUT_RANGE")?;
            (min1, max1) = ([a; 3], [b; 3]);
        } else if let Some(v) = s.strip_prefix("LUT_3D_INPUT_RANGE") {
            let [a, b] = range(v).context("bad LUT_3D_INPUT_RANGE")?;
            (min3, max3) = ([a; 3], [b; 3]);
        } else if s.starts_with(|c: char| c.is_ascii_alphabetic()) {
            continue;
        } else if let Some(v) = three(s) {
            // (a 1D shaper's lines come before the 3D table's)
            if size1 > 0 && data1.len() < size1 * 3 {
                data1.extend_from_slice(&v);
            } else if size3 > 0 && data3.len() < size3 * size3 * size3 * 3 {
                data3.extend_from_slice(&v);
            } else {
                bail!("more data than the LUT's size");
            }
        } else {
            bail!("a line that isn't a keyword or three numbers");
        }
    }
    anyhow::ensure!(size1 > 0 || size3 > 0, "no LUT_3D_SIZE or LUT_1D_SIZE");
    anyhow::ensure!(
        data1.len() == size1 * 3 && data3.len() == size3 * size3 * size3 * 3,
        "less data than the LUT's size"
    );
    // DOMAIN_MIN / MAX belong to the 1D table if there is one, else to the 3D one.
    if size1 > 0 {
        min1 = dmin.unwrap_or(min1);
        max1 = dmax.unwrap_or(max1);
    } else {
        min3 = dmin.unwrap_or(min3);
        max3 = dmax.unwrap_or(max3);
    }
    for (lo, hi) in [(min1, max1), (min3, max3)] {
        anyhow::ensure!((0..3).all(|i| hi[i] > lo[i]), "DOMAIN_MAX not above DOMAIN_MIN");
    }
    let cube = (size3 > 0).then(|| Cube { size: size3, rgb: data3, domain_min: min3, domain_max: max3 });
    if size1 == 0 {
        if let Some(cube) = cube.as_ref().filter(|c| c.size <= MAX_SIZE as usize) {
            return Ok(cube.clone());
        }
    }
    let curves = (size1 > 0).then(|| Curves { size: size1, rgb: data1, domain_min: min1, domain_max: max1 });
    let (domain_min, domain_max) = match &curves {
        Some(c) => (c.domain_min, c.domain_max),
        None => (min3, max3),
    };
    let n = CONVERTED_SIZE;
    let at = |i: usize, v: usize| domain_min[i] + (domain_max[i] - domain_min[i]) * v as f32 / (n - 1) as f32;
    let mut rgb = Vec::with_capacity(n * n * n * 3);
    for b in 0..n {
        for g in 0..n {
            for r in 0..n {
                let mut c = [at(0, r), at(1, g), at(2, b)];
                if let Some(curves) = &curves {
                    c = curves.sample(c);
                }
                if let Some(cube) = &cube {
                    c = cube.sample(c);
                }
                rgb.extend_from_slice(&c);
            }
        }
    }
    Ok(Cube { size: n, rgb, domain_min, domain_max })
}

impl Cube {
    /// The LUT as a .cube Savage Wind reads.
    pub fn to_text(&self, title: &str) -> String {
        use std::fmt::Write;
        let mut out = String::with_capacity(self.rgb.len() * 9 + 256);
        let title = title.replace('"', "'");
        let _ = writeln!(out, "# Made by SWMM+ from the Free LUT Mega Vault");
        let _ = writeln!(out, "TITLE \"{title}\"");
        let _ = writeln!(out, "LUT_3D_SIZE {}", self.size);
        let [a, b, c] = self.domain_min;
        let _ = writeln!(out, "DOMAIN_MIN {a} {b} {c}");
        let [a, b, c] = self.domain_max;
        let _ = writeln!(out, "DOMAIN_MAX {a} {b} {c}");
        for v in self.rgb.chunks_exact(3) {
            let _ = writeln!(out, "{:.6} {:.6} {:.6}", v[0], v[1], v[2]);
        }
        out
    }

    fn at(&self, r: usize, g: usize, b: usize) -> [f32; 3] {
        let i = ((b * self.size + g) * self.size + r) * 3;
        [self.rgb[i], self.rgb[i + 1], self.rgb[i + 2]]
    }

    /// The LUT's colour for an sRGB-encoded one (0..1), sampled trilinearly like the game's 3D texture.
    pub fn sample(&self, c: [f32; 3]) -> [f32; 3] {
        let last = (self.size - 1) as f32;
        let mut base = [0usize; 3];
        let mut frac = [0f32; 3];
        for i in 0..3 {
            let t = ((c[i] - self.domain_min[i]) / (self.domain_max[i] - self.domain_min[i])).clamp(0.0, 1.0) * last;
            let f = t.floor().min(last - 1.0);
            base[i] = f as usize;
            frac[i] = t - f;
        }
        let [r, g, b] = base;
        let mut out = [0f32; 3];
        for (db, wb) in [(0, 1.0 - frac[2]), (1, frac[2])] {
            for (dg, wg) in [(0, 1.0 - frac[1]), (1, frac[1])] {
                for (dr, wr) in [(0, 1.0 - frac[0]), (1, frac[0])] {
                    let w = wb * wg * wr;
                    if w == 0.0 {
                        continue;
                    }
                    let v = self.at(r + dr, g + dg, b + db);
                    for k in 0..3 {
                        out[k] += v[k] * w;
                    }
                }
            }
        }
        out
    }

    /// Grades an RGBA8 picture (sRGB) in place, mixed in by `strength` (0..1).
    pub fn apply(&self, rgba: &mut [u8], strength: f32) {
        let s = strength.clamp(0.0, 1.0);
        for px in rgba.chunks_exact_mut(4) {
            let c = [px[0] as f32 / 255.0, px[1] as f32 / 255.0, px[2] as f32 / 255.0];
            let l = self.sample(c);
            for k in 0..3 {
                let v = c[k] + (l[k] - c[k]) * s;
                px[k] = (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            }
        }
    }
}

/// Savage Wind's LUT folder.
pub fn lut_folder(data_root: &Path) -> PathBuf {
    data_root.join("luts")
}

fn ini_path(data_root: &Path) -> PathBuf {
    data_root.join("savagewind.ini")
}

/// The LUT the game uses now (its id: a file name in the LUT folder, or "sw:..." for one of its own) and its strength.
pub fn current(data_root: &Path) -> Option<(String, u32)> {
    let ini = std::fs::read_to_string(ini_path(data_root)).ok()?;
    let mut lut = None;
    let mut strength = 100;
    for line in ini.lines() {
        let Some((key, value)) = line.split_once('=') else { continue };
        match key.trim() {
            "colour_lut" => lut = Some(value.trim().to_string()).filter(|v| !v.is_empty() && v != "none"),
            "colour_lut_strength" => strength = value.trim().parse().unwrap_or(100),
            _ => {}
        }
    }
    lut.map(|l| (l, strength))
}

/// Sets `colour_lut` and `colour_lut_strength` in the ini text, keeping everything else and its line endings.
fn set_keys(ini: &str, lut: &str, strength: u32) -> String {
    let newline = if ini.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out = String::with_capacity(ini.len() + 64);
    let (mut lut_done, mut strength_done) = (false, false);
    for line in ini.split_inclusive('\n') {
        let key = line.split_once('=').map(|(k, _)| k.trim());
        match key {
            Some("colour_lut") if !lut_done => {
                out.push_str(&format!("colour_lut = {lut}{newline}"));
                lut_done = true;
            }
            Some("colour_lut_strength") if !strength_done => {
                out.push_str(&format!("colour_lut_strength = {strength}{newline}"));
                strength_done = true;
            }
            Some("colour_lut") | Some("colour_lut_strength") => {}
            _ => out.push_str(line),
        }
    }
    if !(lut_done && strength_done) && !out.is_empty() && !out.ends_with('\n') {
        out.push_str(newline);
    }
    if !lut_done {
        out.push_str(&format!("colour_lut = {lut}{newline}"));
    }
    if !strength_done {
        out.push_str(&format!("colour_lut_strength = {strength}{newline}"));
    }
    out
}

/// Copies a downloaded LUT into Savage Wind's LUT folder as `install_name` and makes it the game's LUT at
/// `strength` percent. Savage Wind makes its settings file on its first start: without it nothing is written (the
/// game would take a file with only these keys for an old one).
pub fn install(data_root: &Path, downloaded: &Path, install_name: &str, strength: u32) -> Result<PathBuf> {
    let ini_file = ini_path(data_root);
    let ini = std::fs::read_to_string(&ini_file).with_context(|| {
        format!("Savage Wind has no settings file yet ({}). Start it once, then accept the LUT again.", ini_file.display())
    })?;
    let text = std::fs::read_to_string(downloaded).context("Couldn't read the downloaded LUT")?;
    parse_cube(&text).context("Savage Wind can't read this LUT")?;
    let folder = lut_folder(data_root);
    std::fs::create_dir_all(&folder).with_context(|| format!("Couldn't make {}", folder.display()))?;
    let dest = folder.join(install_name);
    // (a LUT already in the folder is only turned on: copying a file onto itself would empty it)
    let same = std::fs::canonicalize(downloaded).ok().zip(std::fs::canonicalize(&dest).ok()).is_some_and(|(a, b)| a == b);
    if !same {
        std::fs::copy(downloaded, &dest).with_context(|| format!("Couldn't copy the LUT to {}", dest.display()))?;
    }
    std::fs::write(&ini_file, set_keys(&ini, install_name, strength.min(100)))
        .with_context(|| format!("Couldn't write {}", ini_file.display()))?;
    log::info!("Savage Wind's colour LUT is now {install_name} at {strength}%");
    Ok(dest)
}

/// Turns the game's LUT off (`colour_lut = none`), keeping the files.
pub fn turn_off(data_root: &Path) -> Result<()> {
    let ini_file = ini_path(data_root);
    let ini = std::fs::read_to_string(&ini_file).with_context(|| format!("Couldn't read {}", ini_file.display()))?;
    let strength = current(data_root).map_or(100, |(_, s)| s);
    std::fs::write(&ini_file, set_keys(&ini, "none", strength))
        .with_context(|| format!("Couldn't write {}", ini_file.display()))?;
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn identity(n: usize) -> String {
        let mut s = format!("TITLE \"id\"\nLUT_3D_SIZE {n}\n");
        for b in 0..n {
            for g in 0..n {
                for r in 0..n {
                    let f = |v: usize| v as f32 / (n - 1) as f32;
                    s.push_str(&format!("{} {} {}\n", f(r), f(g), f(b)));
                }
            }
        }
        s
    }

    #[test]
    fn identity_keeps_the_picture() {
        let cube = parse_cube(&identity(17)).unwrap();
        let mut px: Vec<u8> = (0..=255u8).flat_map(|v| [v, 255 - v, v / 2, 255]).collect();
        let before = px.clone();
        cube.apply(&mut px, 1.0);
        for (a, b) in px.iter().zip(&before) {
            assert!(a.abs_diff(*b) <= 1);
        }
    }

    #[test]
    fn red_fastest_and_strength() {
        // A 2-point LUT that swaps red and blue.
        let text = "LUT_3D_SIZE 2\n0 0 0\n0 0 1\n0 1 0\n0 1 1\n1 0 0\n1 0 1\n1 1 0\n1 1 1\n";
        let cube = parse_cube(text).unwrap();
        assert_eq!(cube.sample([1.0, 0.0, 0.0]), [0.0, 0.0, 1.0]);
        let mut px = [255, 0, 0, 255];
        cube.apply(&mut px, 0.5);
        assert_eq!(px, [128, 0, 128, 255]);
    }

    #[test]
    fn one_d_and_big_luts_become_game_luts() {
        // A 1D LUT that inverts green only.
        let cube = read_lut("LUT_1D_SIZE 3\n0 1 0\n0.5 0.5 0.5\n1 0 1\n").unwrap();
        assert_eq!(cube.size, CONVERTED_SIZE);
        let out = cube.sample([0.25, 0.25, 0.75]);
        assert!((out[0] - 0.25).abs() < 1e-3 && (out[1] - 0.75).abs() < 1e-3 && (out[2] - 0.75).abs() < 1e-3);
        // What it writes is what the game reads.
        assert_eq!(parse_cube(&cube.to_text("t")).unwrap().size, CONVERTED_SIZE);
        // A 65-point identity becomes a 64-point one.
        let mut big = String::from("LUT_3D_SIZE 65\n");
        for b in 0..65 {
            for g in 0..65 {
                for r in 0..65 {
                    big.push_str(&format!("{} {} {}\n", r as f32 / 64.0, g as f32 / 64.0, b as f32 / 64.0));
                }
            }
        }
        let cube = read_lut(&big).unwrap();
        assert_eq!(cube.size, 64);
        let out = cube.sample([0.3, 0.6, 0.9]);
        assert!((out[0] - 0.3).abs() < 1e-3 && (out[1] - 0.6).abs() < 1e-3 && (out[2] - 0.9).abs() < 1e-3);
        // A 3D LUT the game reads stays as it is.
        assert_eq!(read_lut(&identity(17)).unwrap().size, 17);
    }

    #[test]
    fn rejects_what_the_game_rejects() {
        assert!(parse_cube("LUT_3D_SIZE 65\n").is_err());
        assert!(parse_cube("LUT_1D_SIZE 1024\n").is_err());
        assert!(parse_cube("LUT_3D_SIZE 2\n0 0 0\n").is_err());
    }

    #[test]
    fn index_keeps_game_luts() {
        let json = r#"[
            {"filename":"[Film-Print-Stock][Film-Stock-Emulation][33pt]_BillyDu-TJ_NexFilm_Kodak_2383.cube","path":"luts/00_Base/[x].cube","category":"05_Analog_Film_Print_Stocks","color_space":"Film-Print-Stock","style":"Film-Stock-Emulation","grid_size":"33x33x33","size_kb":21},
            {"filename":"a.cube","path":"luts/a.cube","category":"01_Apple_Log","color_space":"Apple-Log-2","style":"Cinematic-Balanced","grid_size":"33x33x33","size_kb":1},
            {"filename":"b.cube","path":"luts/b.cube","category":"09_Desktop","color_space":"Desktop-65pt","style":"Cinematic-Balanced","grid_size":"65x65x65","size_kb":1},
            {"filename":"c.cube","path":"luts/c.cube","category":"07_Rec","color_space":"Rec709-Creative","style":"Technical-Conversion","grid_size":"33x33x33","size_kb":1}
        ]"#;
        let luts = parse_index(json.as_bytes()).unwrap();
        assert_eq!(luts.len(), 2);
        let luts: Vec<_> = luts.into_iter().filter(|l| l.size == 33).collect();
        assert_eq!(luts[0].name, "BillyDu-TJ NexFilm Kodak 2383");
        assert_eq!(luts[0].category, "Analog Film Print Stocks");
        assert_eq!(luts[0].size, 33);
        assert_eq!(luts[0].url(), format!("{VAULT_RAW}luts/00_Base/%5Bx%5D.cube"));
        assert_eq!(luts[0].install_name(), "BillyDu-TJ NexFilm Kodak 2383.cube");
    }

    #[test]
    fn ini_keys_replaced_or_added() {
        let ini = "a = 1\r\ncolour_lut = none\r\nb = 2\r\n";
        let out = set_keys(ini, "X.cube", 60);
        assert_eq!(out, "a = 1\r\ncolour_lut = X.cube\r\nb = 2\r\ncolour_lut_strength = 60\r\n");
        let out = set_keys("a = 1", "Y.cube", 100);
        assert_eq!(out, "a = 1\ncolour_lut = Y.cube\ncolour_lut_strength = 100\n");
    }
}
