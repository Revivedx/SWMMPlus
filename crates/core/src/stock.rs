//! Keeps the game's own bytes for everything a mod doesn't change.
//!
//! The merger rebuilds a whole pack when a mod touches one file in it: every file inside goes through its parser and
//! comes out compressed and laid out again. The content is the same, the bytes aren't, and a re-serialized file is one
//! more thing that can go wrong on a game version the parsers weren't written for. After a merge, each file inside a
//! rebuilt pack that still says what the player's own game file says gets the game's bytes back.

use std::{io::Read, path::Path};

use anyhow_ext::{Context, Result};
use fs_err as fs;
use roead::{
    aamp::ParameterIO,
    byml::Byml,
    sarc::{Sarc, SarcWriter},
    yaz0::{compress, decompress_if},
};

use uk_content::{message::Msyt, resource::MergeableResource};
use uk_mod::room::{Room, unpacked_size};

use crate::{game_dir::GameDir, savage_wind::GameFiles};

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Restored {
    /// Files inside packs that were already the game's bytes.
    pub same: usize,
    /// Files with the game's content in other bytes, now the game's bytes again.
    pub restored: usize,
    /// Files a mod really changes or adds.
    pub modded: Vec<String>,
    /// Packs written again here: the path in the merged folder, whether it is the DLC's, and the decompressed size
    /// now and in the game. The ResourceSizeTable entry has to cover the new size.
    pub rewritten: Vec<(String, bool, usize, usize)>,
}

fn is_sarc(data: &[u8]) -> bool {
    data.len() >= 0x14 && &data[..4] == b"SARC"
}

fn is_byml(data: &[u8]) -> bool {
    data.len() >= 4 && (&data[..2] == b"BY" || &data[..2] == b"YB")
}

fn is_aamp(data: &[u8]) -> bool {
    data.len() >= 4 && &data[..4] == b"AAMP"
}

/// Whether two files say the same thing: the same bytes once decompressed, the same archive members whatever the
/// order and padding, the same parameters or texts, or the same thing to the merger. The last one matters most: the
/// merger writes an AI program with its entries renumbered and an animation list with other string types, and a
/// file it reads the same way before and after is one no mod changed.
pub fn same_content(name: &str, a: &[u8], b: &[u8]) -> bool {
    if a == b {
        return true;
    }
    let (a, b) = (decompress_if(a), decompress_if(b));
    if a == b {
        return true;
    }
    if is_sarc(&a) && is_sarc(&b) {
        let (Ok(a), Ok(b)) = (Sarc::new(a.as_ref()), Sarc::new(b.as_ref())) else {
            return false;
        };
        return a.len() == b.len()
            && a.files().all(|file| {
                file.name()
                    .and_then(|name| b.get_data(name))
                    .is_some_and(|other| same_content(file.unwrap_name(), file.data(), other))
            });
    }
    if is_byml(&a) && is_byml(&b) {
        return matches!((Byml::from_binary(&a), Byml::from_binary(&b)), (Ok(a), Ok(b)) if a == b)
            || same_to_the_merger(name, &a, &b);
    }
    if is_aamp(&a) && is_aamp(&b) {
        return matches!(
            (ParameterIO::from_binary(&a), ParameterIO::from_binary(&b)),
            (Ok(a), Ok(b)) if a == b
        ) || same_to_the_merger(name, &a, &b);
    }
    if name.ends_with(".msbt") {
        return matches!((Msyt::from_msbt_bytes(&a), Msyt::from_msbt_bytes(&b)), (Ok(a), Ok(b)) if a == b);
    }
    same_to_the_merger(name, &a, &b)
}

fn same_to_the_merger(name: &str, a: &[u8], b: &[u8]) -> bool {
    let name = Path::new(name);
    matches!(
        (MergeableResource::from_binary(name, a), MergeableResource::from_binary(name, b)),
        (Ok(Some(a)), Ok(Some(b))) if a == b
    )
}

/// Rebuilds `built` (a decompressed SARC) with the game's bytes for every member that matches `stock`'s. None when
/// nothing needed it.
fn restore_sarc(built: &[u8], stock: &[u8], prefix: &str, out: &mut Restored) -> Option<Vec<u8>> {
    let built_sarc = Sarc::new(built).ok()?;
    let stock_sarc = Sarc::new(stock).ok()?;
    let mut writer = SarcWriter::from_sarc(&built_sarc);
    let mut changed = false;
    for file in built_sarc.files() {
        let Some(name) = file.name() else { continue };
        let full = format!("{prefix}{name}");
        let Some(game) = stock_sarc.get_data(name) else {
            out.modded.push(full);
            continue;
        };
        if file.data() == game {
            out.same += 1;
        } else if same_content(name, file.data(), game) {
            writer.files.insert(name.into(), game.to_vec());
            out.restored += 1;
            changed = true;
        } else {
            let (inner, inner_game) = (decompress_if(file.data()), decompress_if(game));
            if is_sarc(&inner) && is_sarc(&inner_game) {
                if let Some(data) = restore_sarc(&inner, &inner_game, &format!("{full}//"), out) {
                    let data = if file.data().starts_with(b"Yaz0") { compress(data) } else { data };
                    writer.files.insert(name.into(), data);
                    changed = true;
                }
            } else {
                out.modded.push(full);
            }
        }
    }
    changed.then(|| writer.to_binary())
}

/// Whether the file is a pack, compressed or not, from its first bytes. Compressed, they are as they are: the first
/// block's flags say eight bytes follow, and "SARC" repeats nothing that could be a reference.
fn is_pack(path: &Path) -> bool {
    let mut head = Vec::with_capacity(0x15);
    let read = std::fs::File::open(path).and_then(|f| f.take(0x15).read_to_end(&mut head));
    read.is_ok() && (head.starts_with(b"SARC") || (head.starts_with(b"Yaz0") && head.get(0x11..0x15) == Some(b"SARC")))
}

fn restore_file(path: &Path, game: &GameDir, rel: &str, name: &str, dlc: bool, out: &mut Restored) -> Result<()> {
    let stock = game.read(rel)?;
    let built = fs::read(path)?;
    if built == stock {
        return Ok(());
    }
    let (inner, inner_game) = (decompress_if(&built), decompress_if(&stock));
    if !is_sarc(&inner) || !is_sarc(&inner_game) {
        return Ok(());
    }
    if let Some(data) = restore_sarc(&inner, &inner_game, &format!("{name}//"), out) {
        out.rewritten.push((name.to_string(), dlc, data.len(), inner_game.len()));
        let data = if built.starts_with(b"Yaz0") { compress(data) } else { data };
        fs::write(path, data).with_context(|| format!("Failed to write {}", path.display()))?;
    }
    Ok(())
}

fn walk(root: &Path, dir: &Path, files: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.filter_map(|e| e.ok()) {
        let path = entry.path();
        match entry.file_type() {
            Ok(t) if t.is_dir() => walk(root, &path, files),
            Ok(_) => {
                if let Ok(rel) = path.strip_prefix(root) {
                    files.push(rel.to_string_lossy().replace('\\', "/"));
                }
            }
            Err(_) => {}
        }
    }
}

impl Restored {
    /// (each thread's own, added up in the order of the files)
    fn add(&mut self, other: Restored) {
        self.same += other.same;
        self.restored += other.restored;
        self.modded.extend(other.modded);
        self.rewritten.extend(other.rewritten);
    }
}

/// Runs over the merged mods (`content` and `aoc` are the merged folders for the base game and the DLC) after a
/// merge. `only` limits it to the files that merge rebuilt; None checks everything.
pub fn restore_merged(
    content: &Path,
    aoc: &Path,
    game: &GameFiles,
    only: Option<&dyn Fn(&str, bool) -> bool>,
) -> Restored {
    let mut packs = Vec::new();
    for (root, dlc) in [(content, false), (aoc, true)] {
        let mut files = Vec::new();
        walk(root, root, &mut files);
        for file in files {
            let path = root.join(&file);
            // (an HD texture pack is gigabytes of files that aren't packs, SWMMPlus#39)
            if only.is_none_or(|only| only(&file, dlc)) && is_pack(&path) {
                packs.push((path, file, dlc));
            }
        }
    }
    let room = Room::default();
    let mut done: Vec<Restored> = packs.iter().map(|_| Restored::default()).collect();
    rayon::in_place_scope(|scope| {
        for (i, ((path, file, dlc), out)) in packs.iter().zip(done.iter_mut()).enumerate() {
            log::trace!("PROGRESSComparing packs with the game's: {} of {}", i + 1, packs.len());
            let rel = file.strip_prefix("Aoc/0010/").unwrap_or(file);
            let game_dir = if *dlc {
                game.all_aoc.iter().rev().find(|a| a.is_file(rel))
            } else {
                Some(&game.romfs).filter(|r| r.is_file(rel))
            };
            let Some(game_dir) = game_dir else { continue };
            let held = room.take(unpacked_size(path));
            scope.spawn(move |_| {
                let _held = held;
                if let Err(e) = restore_file(path, game_dir, rel, file, *dlc, out) {
                    log::warn!("Couldn't compare {file} with the game's own: {e:?}");
                }
            });
        }
    });
    log::trace!("CLEARPROGRESS");
    let mut out = Restored::default();
    done.into_iter().for_each(|r| out.add(r));
    log::info!(
        "Packs the mods touch: {} files inside kept the game's bytes, {} got them back, {} are modded",
        out.same,
        out.restored,
        out.modded.len()
    );
    for name in &out.modded {
        log::debug!("Modded: {name}");
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use roead::Endian;

    fn sarc(files: &[(&str, &[u8])], alignment: usize) -> Vec<u8> {
        let mut writer = SarcWriter::new(Endian::Little).with_min_alignment(alignment);
        for (name, data) in files {
            writer.add_file(*name, data.to_vec());
        }
        writer.to_binary()
    }

    #[test]
    fn same_content_ignores_packaging() {
        let text = b"0123456789abcdef0123456789abcdef0123456789abcdef".to_vec();
        assert!(same_content("a.bin", &compress(&text), &text));
        assert!(!same_content("a.bin", &compress(&text), b"other"));
        let a = sarc(&[("a.bin", &text), ("b.bin", b"bee")], 4);
        let b = sarc(&[("b.bin", b"bee"), ("a.bin", &compress(&text))], 0x100);
        assert_ne!(a, b);
        assert!(same_content("p.pack", &a, &b));
        assert!(!same_content("p.pack", &a, &sarc(&[("a.bin", &text)], 4)));
    }

    #[test]
    fn a_pack_is_told_from_its_first_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file");
        let pack = sarc(&[("a.bin", b"0123456789abcdef0123456789abcdef")], 4);
        for (data, is) in [
            (pack.clone(), true),
            (compress(&pack), true),
            (compress(b"FRES    SARC SARC SARC SARC"), false),
            (b"FRES".to_vec(), false),
            (Vec::new(), false),
        ] {
            fs::write(&path, data).unwrap();
            assert_eq!(is_pack(&path), is);
        }
    }

    #[test]
    fn more_at_once_only_with_memory_to_spare() {
        use uk_mod::room::{fits, free_memory};
        const MB: u64 = 1 << 20;
        // As ever with little memory, and not even asked for what always fits.
        assert!(fits(256 * MB, || unreachable!()));
        assert!(!fits(257 * MB, || 0));
        assert!(!fits(300 * MB, || 2900 * MB));
        assert!(fits(300 * MB, || 2948 * MB));
        assert!(!fits(1024 * MB, || 5119 * MB));
        assert!(fits(1024 * MB, || 5120 * MB));
        // Never more, however much there is.
        assert!(!fits(1025 * MB, || u64::MAX));
        #[cfg(any(windows, target_os = "linux"))]
        assert!(free_memory() > 0);
    }

    #[test]
    fn restore_keeps_only_the_mod_changes() {
        let text = b"0123456789abcdef0123456789abcdef0123456789abcdef".to_vec();
        let packed = compress(&text);
        let nested_game = sarc(&[("x.bin", &packed), ("y.bin", b"why")], 4);
        let game = sarc(&[("keep.sbin", &packed), ("edit.bin", b"old"), ("in.pack", &nested_game)], 4);
        // What a merger makes: the same content written out again, one real change at each level and a new file.
        let nested_built = sarc(&[("x.bin", &text), ("y.bin", b"WHY")], 4);
        let built = sarc(
            &[("keep.sbin", &text), ("edit.bin", b"new"), ("in.pack", &nested_built), ("added.bin", b"+")],
            4,
        );
        let mut out = Restored::default();
        let fixed_bytes = restore_sarc(&built, &game, "P//", &mut out).expect("something to restore");
        let fixed = Sarc::new(fixed_bytes.as_slice()).unwrap();
        assert_eq!(fixed.get_data("keep.sbin").unwrap(), packed.as_slice());
        assert_eq!(fixed.get_data("edit.bin").unwrap(), b"new");
        assert_eq!(fixed.get_data("added.bin").unwrap(), b"+");
        let nested = Sarc::new(fixed.get_data("in.pack").unwrap()).unwrap();
        assert_eq!(nested.get_data("x.bin").unwrap(), packed.as_slice());
        assert_eq!(nested.get_data("y.bin").unwrap(), b"WHY");
        assert_eq!(out.restored, 2);
        let mut modded = out.modded.clone();
        modded.sort();
        assert_eq!(modded, ["P//added.bin", "P//edit.bin", "P//in.pack//y.bin"]);
        // A second pass has nothing left to do.
        assert!(restore_sarc(&fixed_bytes, &game, "P//", &mut Restored::default()).is_none());
    }
}
