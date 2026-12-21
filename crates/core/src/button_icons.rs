//! Mods that bring their own button icons.
//!
//! The game draws its button prompts with the characters of one font, `External_00.bffnt`, inside
//! `Font/Font_*.sbfarc`. Savage Wind recognises that font's sheet when the game loads it and draws the icons of the
//! device in use into it (keyboard, Xbox, PlayStation, Steam Deck, with the player's bindings). A mod that changes the
//! font (an HD texture pack, a "PlayStation buttons" mod for the Switch) changes the sheet, Savage Wind no longer
//! recognises it, and the game shows the mod's icons whatever the player uses.
//!
//! The player chooses for each such mod (Mod::button_icons): its icons, or Savage Wind's. With Savage Wind's, the
//! merged font archives get the game's own `External_00.bffnt` back after the merge, and the mod's other fonts stay.

use std::{path::Path, sync::LazyLock};

use fs_err as fs;
use parking_lot::RwLock;
use roead::{
    sarc::{Sarc, SarcWriter},
    yaz0::{compress, decompress_if},
};
use uk_content::resource::{MergeableResource, ResourceData};
use uk_mod::unpack::ModReader;

use crate::{game_dir::GameDir, mods::Mod, util::HashMap};

/// The font with the button icons, inside each `Font/Font_*.sbfarc`.
pub const ICON_FONT: &str = "External_00.bffnt";

/// The game's glyph sheet in that font: 0x20000 bytes from 0x2000 (BC4, 256x1024), the same in every region and
/// language of 1.9.0, and its FNV-1a. Savage Wind recognises the sheet by the same hash (runtime/nvn/glyphs.c).
const SHEET: std::ops::Range<usize> = 0x2000..0x22000;
const SHEET_HASH: u64 = 0x726127a3b63fbd95;

fn fnv1a(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf29ce484222325, |h, b| (h ^ *b as u64).wrapping_mul(0x100000001b3))
}

/// Whether an `External_00.bffnt` draws other icons than the game's.
fn other_icons(font: &[u8]) -> bool {
    let font = decompress_if(font);
    font.get(SHEET).is_none_or(|sheet| fnv1a(sheet) != SHEET_HASH)
}

/// Whether a font archive as the mod stores it holds an icon font with other icons: the fonts that differ from the
/// game's (FontArchive), or a whole archive stored as it is.
fn resource_changes_icons(data: &[u8]) -> bool {
    let Ok(resource) = minicbor_ser::from_slice::<ResourceData>(data) else {
        return false;
    };
    let archive = match &resource {
        ResourceData::Mergeable(MergeableResource::FontArchive(fonts)) => {
            return fonts.0.get(ICON_FONT).is_some_and(|font| other_icons(font));
        }
        ResourceData::Mergeable(MergeableResource::BinaryOverride(data)) => &data.0,
        ResourceData::Binary(data) => data,
        _ => return false,
    };
    let archive = decompress_if(archive);
    Sarc::new(archive.as_ref())
        .ok()
        .and_then(|sarc| sarc.get_data(ICON_FONT).map(other_icons))
        .unwrap_or(false)
}

/// Whether the mod, with its enabled options, changes the icon font of a font archive.
fn scan(mod_: &Mod) -> bool {
    let reader = match ModReader::open_peek(&mod_.path, mod_.enabled_options.clone()) {
        Ok(reader) => reader,
        Err(e) => {
            log::debug!("Couldn't open {} to look for button icons: {e:?}", mod_.meta.name);
            return false;
        }
    };
    let fonts: Vec<_> = reader
        .manifest
        .content_files
        .iter()
        .filter(|f| f.starts_with("Font/Font_") && f.ends_with(".sbfarc"))
        .cloned()
        .collect();
    fonts.iter().any(|font| {
        reader
            .get_versions(Path::new(font.as_str()))
            .is_ok_and(|versions| versions.iter().any(|data| resource_changes_icons(data)))
    })
}

/// Whether `mod_` changes the button icons (looked up once per mod and set of options).
pub fn mod_changes_icons(mod_: &Mod) -> bool {
    type Key = (usize, Vec<std::path::PathBuf>);
    static CACHE: LazyLock<RwLock<HashMap<Key, bool>>> = LazyLock::new(|| RwLock::new(HashMap::default()));
    let key = (mod_.hash(), mod_.enabled_options.iter().map(|o| o.path.clone()).collect());
    if let Some(found) = CACHE.read().get(&key) {
        return *found;
    }
    let found = scan(mod_);
    if found {
        log::info!("{} changes the button icons", mod_.meta.name);
    }
    CACHE.write().insert(key, found);
    found
}

/// Whether the merged mods keep their own icons: the choice of the last enabled mod in the load order that changes them
/// (its font is the one the merge keeps). Without any such mod there is nothing to keep.
pub fn keep_mod_icons<'a>(mods: impl IntoIterator<Item = &'a Mod>) -> bool {
    mods.into_iter()
        .filter(|m| m.enabled && m.changes_button_icons())
        .last()
        .is_some_and(|m| m.button_icons == Some(true))
}

/// Gives every merged `Font/Font_*.sbfarc` under `content` the game's own `External_00.bffnt` (from `romfs`). Returns
/// the archives written again: the path in the merged folder, false (not the DLC's), and the decompressed size now and
/// in the game, for the ResourceSizeTable.
pub fn restore_game_icons(content: &Path, romfs: &GameDir) -> Vec<(String, bool, usize, usize)> {
    let mut rewritten = Vec::new();
    let Ok(entries) = std::fs::read_dir(content.join("Font")) else {
        return rewritten;
    };
    for entry in entries.filter_map(|e| e.ok()) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !(name.starts_with("Font_") && name.ends_with(".sbfarc")) {
            continue;
        }
        let rel = format!("Font/{name}");
        match restore_one(&entry.path(), romfs, &rel) {
            Ok(Some((size, game_size))) => {
                log::info!("{rel}: the game's button icons, for Savage Wind to draw the device's own");
                rewritten.push((rel, false, size, game_size));
            }
            Ok(None) => {}
            Err(e) => log::warn!("Couldn't give {rel} the game's button icons: {e:?}"),
        }
    }
    rewritten
}

fn restore_one(merged: &Path, game: &GameDir, rel: &str) -> anyhow_ext::Result<Option<(usize, usize)>> {
    if !game.is_file(rel) {
        return Ok(None);
    }
    let built = fs::read(merged)?;
    let stock = game.read(rel)?;
    let (inner, inner_game) = (decompress_if(&built), decompress_if(&stock));
    let sarc = Sarc::new(inner.as_ref())?;
    let game_sarc = Sarc::new(inner_game.as_ref())?;
    let Some(game_font) = game_sarc.get_data(ICON_FONT) else {
        return Ok(None);
    };
    if sarc.get_data(ICON_FONT) == Some(game_font) {
        return Ok(None);
    }
    let mut writer = SarcWriter::from_sarc(&sarc);
    writer.files.insert(ICON_FONT.into(), game_font.to_vec());
    let data = writer.to_binary();
    let size = data.len();
    let data = if built.starts_with(b"Yaz0") { compress(data) } else { data };
    fs::write(merged, data)?;
    Ok(Some((size, inner_game.len())))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use roead::Endian;

    fn sarc(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = SarcWriter::new(Endian::Little);
        for (name, data) in files {
            writer.add_file(*name, data.to_vec());
        }
        writer.to_binary()
    }

    #[test]
    fn tells_the_game_sheet_apart() {
        assert!(other_icons(&[0u8; 0x100]));
        assert!(other_icons(&vec![0u8; 0x22000]));
        // With the player's own game files (SWMM_TEST_ROMFS): the game's font is the game's, a changed sheet isn't.
        let Ok(romfs) = std::env::var("SWMM_TEST_ROMFS") else { return };
        let arc = std::fs::read(Path::new(&romfs).join("Font/Font_US.sbfarc")).unwrap();
        let arc = decompress_if(&arc);
        let font = Sarc::new(arc.as_ref()).unwrap().get_data(ICON_FONT).unwrap().to_vec();
        assert!(!other_icons(&font));
        let mut changed = font.clone();
        changed[0x3000] ^= 0xFF;
        assert!(other_icons(&changed));
        let fonts = uk_content::font::FontArchive([(ICON_FONT.to_string().into(), changed)].into_iter().collect());
        let stored = minicbor_ser::to_vec(&ResourceData::Mergeable(MergeableResource::FontArchive(Box::new(fonts))))
            .unwrap();
        assert!(resource_changes_icons(&stored));
    }

    #[test]
    fn restores_only_the_icon_font() {
        let dir = std::env::temp_dir().join(format!("swmm-icons-{}", std::process::id()));
        let (content, romfs) = (dir.join("content"), dir.join("romfs"));
        std::fs::create_dir_all(content.join("Font")).unwrap();
        std::fs::create_dir_all(romfs.join("Font")).unwrap();
        let game = sarc(&[(ICON_FONT, b"game icons"), ("Normal_00.bffnt", b"game text")]);
        let modded = sarc(&[(ICON_FONT, b"HD icons, bigger"), ("Normal_00.bffnt", b"HD text")]);
        std::fs::write(romfs.join("Font/Font_US.sbfarc"), compress(&game)).unwrap();
        std::fs::write(content.join("Font/Font_US.sbfarc"), compress(&modded)).unwrap();
        let rewritten = restore_game_icons(&content, &GameDir::folder(&romfs));
        assert_eq!(rewritten.len(), 1);
        assert_eq!(rewritten[0].0, "Font/Font_US.sbfarc");
        let merged = std::fs::read(content.join("Font/Font_US.sbfarc")).unwrap();
        let merged = decompress_if(&merged);
        let merged = Sarc::new(merged.as_ref()).unwrap();
        assert_eq!(merged.get_data(ICON_FONT).unwrap(), b"game icons");
        assert_eq!(merged.get_data("Normal_00.bffnt").unwrap(), b"HD text");
        // A second pass has nothing left to do.
        assert!(restore_game_icons(&content, &GameDir::folder(&romfs)).is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }
}

