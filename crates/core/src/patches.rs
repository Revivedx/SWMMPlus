//! Patches to the game's own code: `.pchtxt` (IPSwitch) and `.ips` files, as mods bring them in `exefs`. Those for the
//! 1.9.0 game are written as one list, `patches.txt`, a line for each change: `<build id of the module> <offset in its
//! image> <bytes>`, in hex. Savage Wind translates the functions they change again (its runtime/codemods.c).

use std::path::{Path, PathBuf};

use fs_err as fs;

pub const FILE: &str = "patches.txt";

/// The 1.9.0 game's modules: main, subsdk0, sdk. A patch names the one it is for by its build id.
const BUILD_IDS: [&str; 3] = [
    "cd57b23fa4bbad65803d9788c01821ee",
    "f39f4c431234c72eb520cfdd1001bbcf02b3e885",
    "574284b40c06cf1821a44857939083bee5716820",
];
/// An IPS counts from the start of the module's file, its header included.
const HEADER: i64 = 0x100;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Change {
    module: &'static str,
    offset: u32,
    bytes: Vec<u8>,
}

#[derive(Debug, Default)]
pub struct Found {
    /// The lines of `patches.txt`; empty: no patches for 1.9.0.
    pub list: String,
    /// The files they came from.
    pub files: Vec<PathBuf>,
}

fn module(id: &str) -> Option<&'static str> {
    let id = id.trim().trim_end_matches('0').to_lowercase();
    BUILD_IDS.into_iter().find(|known| id.len() >= 16 && known.starts_with(&id))
}

fn hex(text: &str) -> Option<Vec<u8>> {
    if text.is_empty() || text.len() % 2 != 0 || !text.is_ascii() {
        return None;
    }
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok()).collect()
}

fn number(text: &str) -> Option<i64> {
    let (sign, text) = text.strip_prefix('-').map_or((1, text), |t| (-1, t));
    let value = match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(digits) => i64::from_str_radix(digits, 16),
        None => text.parse(),
    };
    value.ok().map(|v| v * sign)
}

/// A value's bytes: hex digits, or a text in quotes (written with its closing zero).
fn value(text: &str, little_endian: bool) -> Option<Vec<u8>> {
    if let Some(text) = text.strip_prefix('"') {
        let mut out = Vec::new();
        let mut chars = text.chars();
        loop {
            match chars.next()? {
                '"' => break,
                '\\' => out.push(match chars.next()? {
                    'n' => b'\n',
                    'r' => b'\r',
                    't' => b'\t',
                    '0' => 0,
                    c @ ('"' | '\\' | '\'') => c as u8,
                    _ => return None,
                }),
                c => out.extend(c.to_string().as_bytes()),
            }
        }
        out.push(0);
        return Some(out);
    }
    let mut bytes = hex(text.split("//").next()?.split_whitespace().next()?)?;
    if little_endian {
        bytes.reverse();
    }
    Some(bytes)
}

/// The changes a `.pchtxt` makes as its author left it: the parts under `@enabled`.
fn read_pchtxt(text: &str) -> Vec<Change> {
    let mut out = Vec::new();
    let (mut to, mut enabled, mut shift, mut little_endian) = (None, false, 0, false);
    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
        let mut words = line.split_whitespace();
        let first = words.next().unwrap_or_default();
        if let Some(tag) = first.strip_prefix('@') {
            let tag = tag.to_lowercase();
            if let Some(id) = tag.strip_prefix("nsobid-") {
                (to, enabled, shift) = (module(id), false, 0);
            }
            match tag.as_str() {
                "enabled" => enabled = true,
                "disabled" => enabled = false,
                "little-endian" => little_endian = true,
                "big-endian" => little_endian = false,
                "stop" => break,
                "flag" => match (words.next(), words.next()) {
                    (Some("offset_shift"), Some(by)) => shift = number(by).unwrap_or(0),
                    (Some("nsobid"), Some(id)) => (to, enabled, shift) = (module(id), false, 0),
                    (Some("le"), _) => little_endian = true,
                    (Some("be"), _) => little_endian = false,
                    _ => {}
                },
                _ => {}
            }
            continue;
        }
        let (Some(module), true, 8) = (to, enabled, first.len()) else { continue };
        let Ok(offset) = u32::from_str_radix(first, 16) else { continue };
        let Some(bytes) = value(line[8..].trim_start(), little_endian) else { continue };
        if let Ok(offset) = u32::try_from(offset as i64 + shift - HEADER) {
            out.push(Change { module, offset, bytes });
        }
    }
    out
}

/// The changes in an `.ips` (or IPS32) file, which is named after the build id. None: it is cut short or isn't one.
fn read_ips(module: &'static str, data: &[u8]) -> Option<Vec<Change>> {
    let (wide, end): (usize, &[u8]) = match data.get(..5)? {
        b"PATCH" => (3, b"EOF"),
        b"IPS32" => (4, b"EEOF"),
        _ => return None,
    };
    let mut out = Vec::new();
    let mut at = 5;
    let mut take = |n: usize| {
        at += n;
        data.get(at - n..at)
    };
    let big = |b: &[u8]| b.iter().fold(0usize, |v, b| v << 8 | *b as usize);
    loop {
        let offset = take(wide)?;
        if offset == end {
            return Some(out);
        }
        let offset = big(offset) as i64;
        let bytes = match big(take(2)?) {
            0 => {  // (a byte repeated)
                let count = big(take(2)?);
                vec![take(1)?[0]; count]
            }
            size => take(size)?.to_vec(),
        };
        if let Ok(offset) = u32::try_from(offset - HEADER) {
            out.push(Change { module, offset, bytes });
        }
    }
}

fn read(file: &Path) -> Vec<Change> {
    let ext = file.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if ext != "ips" && ext != "pchtxt" {
        return Vec::new();
    }
    let Ok(data) = fs::read(file) else { return Vec::new() };
    if ext == "pchtxt" {
        return read_pchtxt(&String::from_utf8_lossy(&data));
    }
    let name = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    module(&name).and_then(|m| read_ips(m, &data)).unwrap_or_default()
}

/// Whether two sets of changes put different bytes in the same place: a download's alternatives, not parts of a whole.
fn clash(a: &[Change], b: &[Change]) -> bool {
    a.iter().any(|x| {
        b.iter().filter(|y| x.module == y.module).any(|y| {
            let from = x.offset.max(y.offset) as u64;
            let to = (x.offset as u64 + x.bytes.len() as u64).min(y.offset as u64 + y.bytes.len() as u64);
            (from..to).any(|o| x.bytes[(o - x.offset as u64) as usize] != y.bytes[(o - y.offset as u64) as usize])
        })
    })
}

/// The patches for 1.9.0 in a mod's files. Several files add up, except one that changes the same places another way.
pub fn find(files: &[PathBuf]) -> Found {
    let mut all: Vec<Change> = Vec::new();
    let mut found = Found::default();
    for file in files {
        let changes = read(file);
        if changes.is_empty() {
            continue;
        }
        if clash(&all, &changes) {
            log::warn!("{} is another version of the patches before it: left out", file.display());
            continue;
        }
        found.files.push(file.clone());
        for change in changes {
            if !all.contains(&change) {
                all.push(change);
            }
        }
    }
    for change in &all {
        // (lines of at most 16 KB: Savage Wind reads them into a fixed buffer)
        for (i, part) in change.bytes.chunks(0x4000).enumerate() {
            let bytes: String = part.iter().map(|b| format!("{b:02x}")).collect();
            found.list += &format!("{} {:x} {bytes}\n", change.module, change.offset as usize + i * 0x4000);
        }
    }
    found
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const MAIN: &str = BUILD_IDS[0];

    fn change(offset: u32, bytes: &[u8]) -> Change {
        Change { module: MAIN, offset, bytes: bytes.to_vec() }
    }

    #[test]
    fn reads_a_pchtxt() {
        let text = "@nsobid-CD57B23FA4BBAD65803D9788C01821EE\n# a title\n@flag print_values\n@flag offset_shift 0x100\n\n\
                    00000010 AABBCCDD\n@enabled\n// 420 to 1000\n00d92a78 9FA20F71 // why\n00001000 \"a\\n\"\n\
                    @disabled\n00000020 00000000\n@enabled\n@little-endian\n00000030 11223344\n\
                    @nsobid-8E9978D50BDD20B4C8395A106C27FFDE\n@enabled\n00000040 00000000\n@stop\n00000050 00000000";
        assert_eq!(read_pchtxt(text), vec![
            change(0xd92a78, &[0x9f, 0xa2, 0x0f, 0x71]),
            change(0x1000, b"a\n\0"),
            change(0x30, &[0x44, 0x33, 0x22, 0x11]),
        ]);
        // (without a shift the offsets count the file's header)
        assert_eq!(read_pchtxt("@flag nsobid CD57B23FA4BBAD65803D9788C01821EE\n@enabled\n00000110 01020304"), vec![
            change(0x10, &[1, 2, 3, 4])
        ]);
    }

    #[test]
    fn reads_an_ips() {
        let main = module("CD57B23FA4BBAD65803D9788C01821EE00000000000000000000000000000000").unwrap();
        let data = b"PATCH\x00\x01\x10\x00\x02\xaa\xbb\x00\x02\x00\x00\x00\x00\x03\xccEOF";
        assert_eq!(read_ips(main, data).unwrap(), vec![change(0x10, &[0xaa, 0xbb]), change(0x100, &[0xcc; 3])]);
        let wide = b"IPS32\x01\x00\x01\x10\x00\x01\xaaEEOF";
        assert_eq!(read_ips(main, wide).unwrap(), vec![change(0x1000010, &[0xaa])]);
        assert_eq!(read_ips(main, &data[..12]), None);
        assert_eq!(module("8E9978D50BDD20B4C8395A106C27FFDE"), None);
        assert_eq!(module("CD57"), None);
    }

    #[test]
    fn adds_up_the_files_for_this_version() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, id: &str, body: &str| {
            let path = dir.path().join(name);
            fs::write(&path, format!("@nsobid-{id}\n@flag offset_shift 0x100\n@enabled\n{body}\n")).unwrap();
            path
        };
        let a = file("a.pchtxt", MAIN, "00000010 01020304");
        let same = file("b.pchtxt", MAIN, "00000010 01020304\n00000020 05");
        let other = file("c.pchtxt", MAIN, "00000010 01020305");
        let old = file("d.pchtxt", "8E9978D50BDD20B4C8395A106C27FFDE", "00000030 01");
        let found = find(&[a.clone(), same.clone(), other, old]);
        assert_eq!(found.list, format!("{MAIN} 10 01020304\n{MAIN} 20 05\n"));
        assert_eq!(found.files, vec![a, same]);
    }
}
