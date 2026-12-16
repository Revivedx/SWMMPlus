//! The player's characters: kept as files, and put in the game as a mod like any other.

use std::path::{Path, PathBuf};

use anyhow_ext::{Context, Result};
use uk_mod::{Manifest, Meta, ModPlatform};

use super::{
    build::{Editor, write_mod},
    import,
    look::Look,
    outfits::Outfits,
};
use crate::{core::Manager, mods::Mod, util};

/// The mod's name in the list of mods.
pub const MOD_NAME: &str = "My character";

/// Where the characters are, with the hair and pictures they use.
pub fn folder(core: &Manager) -> PathBuf {
    core.settings().storage_dir.join("characters")
}

fn file_name(name: &str) -> String {
    let clean: String = name.chars().map(|c| if c.is_alphanumeric() || " -_".contains(c) { c } else { '_' }).collect();
    let clean = clean.trim();
    if clean.is_empty() { "character".into() } else { clean.chars().take(60).collect() }
}

/// The saved characters, by name.
pub fn list(folder: &Path) -> Vec<(String, PathBuf)> {
    let mut all: Vec<(String, PathBuf)> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .filter_map(|p| Some((p.file_stem()?.to_str()?.to_string(), p)))
        .filter(|(n, _)| n != CURRENT)
        .collect();
    all.sort_by_key(|(n, _)| n.to_lowercase());
    all
}

/// The character being made, to go on with it the next time.
const CURRENT: &str = "_current";

pub fn save(folder: &Path, name: &str, look: &Look) -> Result<PathBuf> {
    fs_err::create_dir_all(folder)?;
    let path = folder.join(file_name(name) + ".json");
    fs_err::write(&path, look.to_json())?;
    Ok(path)
}

pub fn save_current(folder: &Path, look: &Look) -> Result<()> {
    fs_err::create_dir_all(folder)?;
    Ok(fs_err::write(folder.join(format!("{CURRENT}.json")), look.to_json())?)
}

pub fn load(path: &Path) -> Result<Look> {
    Look::from_json(&fs_err::read_to_string(path)?).context("That isn't a character")
}

pub fn load_current(folder: &Path) -> Option<Look> {
    load(&folder.join(format!("{CURRENT}.json"))).ok()
}

/// A name nothing in `dir` has.
fn free(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let stem = file_name(stem);
    let first = dir.join(format!("{stem}.{ext}"));
    let others = (2..).map(|n| dir.join(format!("{stem} {n}.{ext}")));
    std::iter::once(first).chain(others).find(|p| !p.exists()).unwrap_or_default()
}

fn stem(path: &Path) -> &str {
    path.file_stem().and_then(|s| s.to_str()).unwrap_or("file")
}

/// Keeps a copy of a hair model, already on Link's head, so that the character doesn't need the original again.
pub fn add_hair(folder: &Path, from: &Path) -> Result<PathBuf> {
    let part = import::load(from)?;
    let dir = folder.join("files");
    fs_err::create_dir_all(&dir)?;
    let to = free(&dir, stem(from), "obj");
    import::save(&part.tris, part.colour.as_deref(), &to)?;
    Ok(to)
}

pub fn add_picture(folder: &Path, from: &Path) -> Result<PathBuf> {
    let image = super::image::Image::load(&fs_err::read(from)?).context("That picture can't be read")?;
    let most = image.w.max(image.h);
    let image = if most > 1024 {
        let fit = |n: usize| (n * 1024 / most).max(1);
        image.resized(fit(image.w), fit(image.h))
    } else {
        image
    };
    let dir = folder.join("files");
    fs_err::create_dir_all(&dir)?;
    let to = free(&dir, stem(from), "png");
    fs_err::write(&to, image.png()?)?;
    Ok(to)
}

/// Puts the character in the active profile, over the one there was. Returns the files that changed.
pub fn install(core: &Manager, editor: &Editor, look: &Look) -> Result<Manifest> {
    let mut scope = util::TempScope::begin();
    let dir = util::get_temp_folder().to_path_buf();
    let mods = core.mod_manager().all_mods().collect::<Vec<_>>();
    let outfits = Outfits::new(&below(&mods));
    let files = editor.export(look, &outfits)?;
    anyhow_ext::ensure!(!files.is_empty(), "This is Link as he comes: change something first.");
    write_mod(&files, &dir.join("romfs"))?;
    let old = core.mod_manager().all_mods().find(|m| m.meta.name == MOD_NAME);
    let mut changes = Manifest::default();
    let notes = folder(core).join(IN_GAME);
    // Never a number that's in use: another profile's character may have it.
    let mut version = last_note(&notes) + 1;
    if let Some(old) = &old {
        changes.extend(old.manifest()?.as_ref());
        version = version.max(number(old) + 1);
    }
    let meta = Meta {
        api: env!("UK_MOD_VERSION").into(),
        name: MOD_NAME.into(),
        version: format!("{version}.0.0").as_str().into(),
        author: Default::default(),
        category: uk_mod::ModCategory::Player,
        description: "Made in SWMM+'s Character page.".into(),
        platform: ModPlatform::Specific(uk_content::prelude::Endian::Little),
        url: None,
        options: vec![],
        masters: Default::default(),
    };
    let package = crate::import::convert_any(core, &dir, Some(meta))?;
    scope.keep(&package);
    let mods = core.mod_manager();
    let added = mods.add(&package, None)?;
    if !added.enabled {
        mods.set_enabled(added.hash(), true, None)?;
    }
    mods.save()?;
    changes.extend(added.manifest()?.as_ref());
    let note = Note { look: look.clone(), outfits: outfits.key };
    let save = || -> Result<()> {
        fs_err::create_dir_all(&notes)?;
        Ok(fs_err::write(notes.join(format!("{version}.json")), serde_json::to_string(&note)?)?)
    };
    if let Err(e) = save() {
        log::warn!("The character won't follow the other mods' clothes: {e:#}");
    }
    Ok(changes)
}

/// Beside the characters: the look of each one put in the game and the mods whose clothes it was made from.
const IN_GAME: &str = "in game";

#[derive(serde::Serialize, serde::Deserialize)]
struct Note {
    look: Look,
    outfits: Vec<String>,
}

fn number(m: &Mod) -> u32 {
    m.meta.version.split('.').next().and_then(|v| v.parse().ok()).unwrap_or(0)
}

fn last_note(notes: &Path) -> u32 {
    let all = std::fs::read_dir(notes).into_iter().flatten().flatten();
    all.filter_map(|e| e.path().file_stem()?.to_str()?.parse().ok()).max().unwrap_or(0)
}

/// The mods that are on and come before the character in the list: it's laid over them.
fn below(mods: &[Mod]) -> Vec<Mod> {
    mods.iter().take_while(|m| m.meta.name != MOD_NAME).filter(|m| m.enabled).cloned().collect()
}

/// Makes the character again when the mods whose clothes it was made from are others now. Returns the files that
/// changed. One put in the game by SWMM+ 1.3.1 or earlier stays as it is until the player puts it in again.
pub fn refresh(core: &Manager) -> Result<Option<Manifest>> {
    let mods = core.mod_manager().all_mods().collect::<Vec<_>>();
    let Some(ours) = mods.iter().find(|m| m.enabled && m.meta.name == MOD_NAME) else { return Ok(None) };
    let path = folder(core).join(IN_GAME).join(format!("{}.json", number(ours)));
    let Ok(text) = std::fs::read_to_string(path) else { return Ok(None) };
    let note: Note = serde_json::from_str(&text)?;
    if note.outfits == Outfits::new(&below(&mods)).key {
        return Ok(None);
    }
    log::info!("Making the character again with the clothes of the mods there are now");
    let romfs = crate::savage_wind::current_game_files(&core.settings())?.romfs;
    install(core, &Editor::open(&romfs)?, &note.look).map(Some)
}

/// What to merge: `dirty` and what the character changed by following the other mods' clothes.
pub fn with_character(core: &Manager, dirty: Option<Manifest>) -> Option<Manifest> {
    let changes = match refresh(core) {
        Ok(c) => c,
        Err(e) => {
            log::warn!("The character stays as it was: {e:#}");
            None
        }
    };
    match (dirty, changes) {
        (Some(mut d), Some(c)) => {
            d.extend(&c);
            Some(d)
        }
        (d, _) => d,
    }
}

/// Takes the character out of the active profile. None when there wasn't one.
pub fn remove(core: &Manager) -> Result<Option<Manifest>> {
    let mods = core.mod_manager();
    let Some(old) = mods.all_mods().find(|m| m.meta.name == MOD_NAME) else { return Ok(None) };
    let changes = old.manifest()?.as_ref().clone();
    mods.del(old.hash(), None)?;
    mods.save()?;
    Ok(Some(changes))
}

/// The mods that are on, come after the character in the list and change Link or his clothes: theirs show instead.
pub fn conflicts(core: &Manager) -> Vec<String> {
    let ours = |f: &str| {
        let Some(n) = f.strip_prefix("Model/") else { return false };
        n.starts_with("Link.") || n.starts_with("Armor_")
    };
    core.mod_manager()
        .all_mods()
        .skip_while(|m| m.meta.name != MOD_NAME)
        .skip(1)
        .filter(|m| m.enabled)
        .filter(|m| m.manifest().is_ok_and(|f| f.content_files.iter().any(|f| ours(f))))
        .map(|m| m.display_name().to_string())
        .collect()
}

/// Something to start from.
pub fn random(editor: &Editor, seed: u64) -> Look {
    use super::look::*;
    let mut state = seed | 1;
    let mut next = move |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 11) as usize % n.max(1)
    };
    let hairs = editor.game.hairs();
    let colours: [Rgb; 12] = [
        [35, 26, 22], [70, 42, 24], [110, 70, 36], [150, 105, 50], [205, 165, 90], [225, 215, 195], [140, 45, 25],
        [170, 70, 30], [120, 125, 135], [60, 90, 150], [200, 110, 150], [90, 140, 100],
    ];
    let eyes: [Rgb; 7] =
        [[50, 120, 170], [70, 150, 80], [130, 85, 40], [80, 55, 35], [150, 150, 165], [120, 70, 160], [190, 130, 40]];
    let skins: [Option<Rgb>; 7] = [
        None, None, Some([205, 165, 135]), Some([228, 190, 165]), Some([125, 85, 60]), Some([90, 58, 42]), Some([170, 125, 88]),
    ];
    let lips: [Option<Rgb>; 5] = [None, None, Some([150, 70, 65]), Some([170, 60, 80]), Some([110, 45, 45])];
    let mut look = Look::default();
    look.hair.from = HairFrom::Game(hairs.get(next(hairs.len())).map(|h| h.id.clone()).unwrap_or_default());
    look.hair.colour = Some(colours[next(colours.len())]);
    look.skin = skins[next(skins.len())];
    look.lips = lips[next(lips.len())];
    let eye = eyes[next(eyes.len())];
    look.eyes.left = Some(eye);
    look.eyes.right = Some(if next(12) == 0 { eyes[next(eyes.len())] } else { eye });
    look.brows.from = if next(4) == 0 { BrowFrom::Link } else { BrowFrom::Game(next(24) as u8) };
    let s = &mut look.shape;
    for v in [
        &mut s.face_width, &mut s.face_length, &mut s.cheeks, &mut s.jaw, &mut s.chin_length, &mut s.nose_length,
        &mut s.nose_width, &mut s.nose_height, &mut s.eye_size, &mut s.eye_height, &mut s.eye_spacing, &mut s.eye_tilt,
        &mut s.mouth_width, &mut s.lips, &mut s.ear_length,
    ] {
        // Most faces stay near the middle.
        *v = (next(100) as f32 - next(100) as f32) / 140.;
    }
    if next(5) == 0 {
        let all = editor.game.beards();
        look.beard.model = all.get(next(all.len())).map(|c| c.id.clone());
    }
    if next(6) == 0 {
        let all = editor.game.moustaches();
        look.moustache.model = all.get(next(all.len())).map(|c| c.id.clone());
    }
    if next(8) == 0 {
        let all = editor.game.glasses();
        look.glasses.model = all.get(next(all.len())).map(|c| c.id.clone());
    }
    look
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn characters_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let mut look = Look { name: "Ayla: 1/2".into(), ..Default::default() };
        look.hair.colour = Some([1, 2, 3]);
        let path = save(dir.path(), &look.name, &look).unwrap();
        save_current(dir.path(), &look).unwrap();
        assert_eq!(load(&path).unwrap(), look);
        assert_eq!(load_current(dir.path()).unwrap(), look);
        assert_eq!(list(dir.path()).len(), 1);
        // A character from a later version, with parts this one doesn't know.
        assert_eq!(Look::from_json(r#"{"hair":{"colour":[1,2,3],"new":1}}"#).unwrap().hair.colour, Some([1, 2, 3]));
    }
}
