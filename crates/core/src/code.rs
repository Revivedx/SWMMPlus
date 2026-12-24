//! Mods with code: the module for the console a mod brings in `exefs` (`subsdk1` to `subsdk9`, as exlaunch and Skyline
//! plugins ship). The modules are kept inside the mod's package, and a deploy puts those of the enabled mods in the
//! overlay's `savagewind-code/<number> <mod>/`, where Savage Wind finds them, translates them and loads them. A mod's
//! patches to the game's own code (patches.rs) go beside them.

use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
};

use anyhow_ext::{Context, Result};
use fs_err as fs;
use sha2::{Digest, Sha256};

use crate::mods::Mod;

pub const DIR: &str = "savagewind-code";

/// The modules made for another version of the game that Savage Wind brings to 1.9.0, by SHA-256, and that version.
/// Savage Wind's own list is runtime/codemods_old.h. Such a module goes in a folder with the version's name inside the
/// mod's: a Savage Wind from before the list doesn't look there, and would close as it starts with the module.
const BROUGHT: &[(&str, &str)] = &[
    // Faster Master Cycle Zero 1.0 (SavageWindRecomp#1873)
    ("b531b825e20c409649421ec46f49f9734f427fc642b6b4c3a9706e309ce29123", "1.6.0"),
];

/// The version of the game a module on the list was made for.
fn brought_from(list: &[(&str, &'static str)], data: &[u8]) -> Option<&'static str> {
    let hash = format!("{:x}", Sha256::digest(data));
    list.iter().find(|(sha, _)| *sha == hash).map(|(_, version)| *version)
}

/// Where a mod's module or patches go in its folder of the overlay.
fn place_in(list: &[(&str, &'static str)], name: &str, data: &[u8]) -> PathBuf {
    match brought_from(list, data) {
        Some(version) => Path::new(version).join(name),
        None => PathBuf::from(name),
    }
}

/// Whether a file name is one of a mod's module. The game has a `subsdk0` of its own.
fn is_module_name(name: &str) -> bool {
    matches!(name.strip_prefix("subsdk").map(str::as_bytes), Some([b'1'..=b'9']))
}

fn name_of(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The code in a mod's files, by name: its modules and, as `patches.txt`, its patches for 1.9.0. None: it has none.
pub fn find(files: &[PathBuf]) -> Option<Vec<(String, Vec<u8>)>> {
    let patches = crate::patches::find(files);
    let mut code = find_modules(files, &patches.files).unwrap_or_default();
    if !patches.list.is_empty() {
        code.push((crate::patches::FILE.into(), patches.list.into_bytes()));
    }
    (!code.is_empty()).then_some(code)
}

/// The modules in a mod's files, by name. None: it has none, or different ones for several versions with nothing that
/// says which is for 1.9.0: neither the folder's name nor a patch for it next to them.
fn find_modules(files: &[PathBuf], patches: &[PathBuf]) -> Option<Vec<(String, Vec<u8>)>> {
    let mut sets: Vec<(String, Vec<(String, Vec<u8>)>)> = Vec::new();
    for file in files {
        let name = name_of(file).to_lowercase();
        let Some(dir) = file.parent() else { continue };
        if !is_module_name(&name) || !name_of(dir).eq_ignore_ascii_case("exefs") {
            continue;
        }
        let Ok(data) = fs::read(file) else { continue };
        if !data.starts_with(b"NSO0") {
            continue;
        }
        let dir = dir.to_string_lossy().into_owned();
        match sets.iter_mut().find(|(d, _)| *d == dir) {
            Some((_, set)) => set.push((name, data)),
            None => sets.push((dir, vec![(name, data)])),
        }
    }
    for (_, set) in &mut sets {
        set.sort();
    }
    // (the same mod laid out for the console and for emulators)
    let mut unique: Vec<(String, Vec<(String, Vec<u8>)>)> = Vec::new();
    for set in sets {
        if !unique.iter().any(|u| u.1 == set.1) {
            unique.push(set);
        }
    }
    if unique.len() > 1 {
        let patched = |dir: &str| patches.iter().any(|p| p.parent().is_some_and(|d| d.to_string_lossy() == dir));
        if unique.iter().filter(|(dir, _)| patched(dir)).count() == 1 {
            unique.retain(|(dir, _)| patched(dir));
        } else {
            unique.retain(|(dir, _)| dir.contains("1.9.0") || dir.contains("190"));
        }
    }
    // Its hooks are addresses in one version of the game: in another they land in unrelated code, and the game closes.
    // Savage Wind can bring a few to this one.
    if unique.len() == 1
        && !unique[0].1.iter().all(|(_, data)| brought_from(BROUGHT, data).is_some())
        && for_another_version(Path::new(&unique[0].0), files)
    {
        return None;
    }
    (unique.len() == 1).then(|| unique.remove(0).1)
}

/// Whether a mod says its only module is for a version of the game that isn't 1.9.0: by its folder's name, or by a line
/// about the game in a text file that comes with it ("Breath of the Wild version 1.6.0").
fn for_another_version(dir: &Path, files: &[PathBuf]) -> bool {
    const OTHERS: [&str; 8] = ["1.1.0", "1.2.0", "1.3.0", "1.4.0", "1.5.0", "1.6.0", "1.8.0", "1.8.2"];
    if dir.to_string_lossy().contains("1.9.0") {
        return false;
    }
    if dir.components().any(|c| OTHERS.contains(&c.as_os_str().to_string_lossy().as_ref())) {
        return true;
    }
    let mut other = false;
    for file in files {
        let name = name_of(file).to_lowercase();
        let small = fs::metadata(file).is_ok_and(|m| m.len() <= 1 << 18);
        if !small || !(name.ends_with(".txt") || name.ends_with(".md")) {
            continue;
        }
        let Ok(text) = fs::read(file) else { continue };
        let text = String::from_utf8_lossy(&text).to_lowercase();
        if text.contains("1.9.0") {
            return false;
        }
        // (a line can also give the mod's own version: "BotW Navi v1.6.0")
        other |= text.lines().any(|line| {
            ["breath of the wild", "botw", "game"].iter().any(|game| line.contains(game))
                && OTHERS.iter().any(|v| {
                    ["version ", "update ", "wild ", "game "].iter().any(|word| line.contains(&format!("{word}{v}")))
                })
        });
    }
    other
}

/// What a mod's package may have in its code folder.
fn names() -> impl Iterator<Item = String> {
    (1..=9).map(|n| format!("subsdk{n}")).chain([crate::patches::FILE.to_string()])
}

/// The package with the code that came beside it in the same download, unless it has its own: an archive with the
/// game files as a packaged mod and an `exefs` folder next to it. A copy: the package may be the player's file.
pub fn add_from(files: &[PathBuf], package: PathBuf) -> Result<PathBuf> {
    let Some(code) = find(files) else { return Ok(package) };
    if !package.is_file() || !in_package(&package).is_empty() {
        return Ok(package);
    }
    let copy = crate::util::get_temp_folder().join(package.file_name().context("Package has no name")?);
    if copy != package {
        fs::copy(&package, &copy)?;
    }
    add_to_package(&copy, &code)?;
    Ok(copy)
}

/// Puts the modules in a mod's package.
pub fn add_to_package(package: &Path, modules: &[(String, Vec<u8>)]) -> Result<()> {
    let file = fs::OpenOptions::new().read(true).write(true).open(package)?;
    let mut zip = zip::ZipWriter::new_append(file).context("Mod package isn't a zip")?;
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, data) in modules {
        zip.start_file(format!("{DIR}/{name}"), options)?;
        zip.write_all(data)?;
    }
    zip.finish()?;
    Ok(())
}

/// The modules in a mod's package.
pub fn in_package(package: &Path) -> Vec<(String, Vec<u8>)> {
    let mut modules = Vec::new();
    if package.is_dir() {
        for name in names() {
            if let Ok(data) = fs::read(package.join(DIR).join(&name)) {
                modules.push((name, data));
            }
        }
        return modules;
    }
    let Some(mut zip) = std::fs::File::open(package).ok().and_then(|f| zip::ZipArchive::new(f).ok()) else {
        return modules;
    };
    for name in names() {
        let Ok(mut file) = zip.by_name(&format!("{DIR}/{name}")) else { continue };
        let mut data = Vec::new();
        if file.read_to_end(&mut data).is_ok() {
            modules.push((name, data));
        }
    }
    modules
}

/// Puts the code of the enabled mods with the merged game files, and takes out what isn't enabled any more. `mods` are
/// the profile's mods in load order, as SWMM+ numbers them.
pub fn write(content: &Path, mods: &[Mod]) -> Result<()> {
    let root = content.join(DIR);
    let mut wanted: Vec<(PathBuf, Vec<u8>)> = Vec::new();
    for (number, mod_) in mods.iter().enumerate().filter(|(_, m)| m.enabled) {
        let modules = in_package(&mod_.path);
        if modules.is_empty() {
            continue;
        }
        log::info!("{} brings code for Savage Wind", mod_.meta.name);
        let dir = root.join(folder_name(number + 1, &mod_.meta.name));
        wanted.extend(modules.into_iter().map(|(name, data)| (dir.join(place_in(BROUGHT, &name, &data)), data)));
    }
    if root.is_dir() {
        for file in crate::import::files_in(&root) {
            if !wanted.iter().any(|(path, _)| *path == file) {
                fs::remove_file(&file)?;
            }
        }
    }
    for (path, data) in &wanted {
        if fs::read(path).is_ok_and(|old| old == *data) {
            continue;
        }
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        // (a new file, not the old one written over: the overlay's copy may be a hard link to it)
        if path.exists() {
            fs::remove_file(path)?;
        }
        fs::write(path, data)?;
    }
    Ok(())
}

/// A folder name Savage Wind's log can show: plain characters only.
fn folder_name(number: usize, name: &str) -> String {
    let name: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_') { c } else { '_' })
        .take(60)
        .collect();
    format!("{number:03} {}", name.trim()).trim_end().to_string()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn module(dir: &Path, rel: &str, data: &[u8]) -> PathBuf {
        let path = dir.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, data).unwrap();
        path
    }

    #[test]
    fn finds_a_mods_module() {
        let dir = tempfile::tempdir().unwrap();
        let a = module(dir.path(), "Emulator/Navi/exefs/subsdk9", b"NSO0a");
        let same = module(dir.path(), "atmosphere/contents/01007EF00011E000/exefs/subsdk9", b"NSO0a");
        let game = module(dir.path(), "Emulator/Navi/exefs/subsdk0", b"NSO0b");
        let other = module(dir.path(), "1.6.0/exefs/subsdk9", b"NSO0c");
        let ours = module(dir.path(), "1.9.0/exefs/subsdk9", b"NSO0d");
        let found = |files: &[&PathBuf]| find(&files.iter().map(|f| (*f).clone()).collect::<Vec<_>>());
        assert_eq!(found(&[&a, &same, &game]), Some(vec![("subsdk9".into(), b"NSO0a".to_vec())]));
        assert_eq!(found(&[&other, &ours]), Some(vec![("subsdk9".into(), b"NSO0d".to_vec())]));
        assert_eq!(found(&[&a, &other]), None);
        assert_eq!(found(&[&game]), None);
    }

    #[test]
    fn a_module_for_another_version_is_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let a = module(dir.path(), "Bike/exefs/subsdk8", b"NSO0a");
        let old = module(dir.path(), "1.6.0/exefs/subsdk8", b"NSO0a");
        let left_out = |text: &str| {
            let readme = module(dir.path(), "README.txt", text.as_bytes());
            find(&[a.clone(), readme]).is_none()
        };
        assert!(left_out("- Breath of the Wild version 1.6.0 (Switch). Other versions will not work."));
        assert!(left_out("Needs game version 1.8.2"));
        assert!(!left_out("Breath of the Wild version 1.6.0 or 1.9.0"));
        assert!(!left_out("BotW Bike v1.6.0"));
        assert!(!left_out("Fixed in version 1.6.0 of this mod"));
        assert!(!left_out("A gearbox"));
        assert!(find(&[old]).is_none());
    }

    #[test]
    fn a_module_savage_wind_brings_over_goes_apart() {
        let hash = format!("{:x}", Sha256::digest(b"NSO0old"));
        let list = [(hash.as_str(), "1.6.0")];
        assert_eq!(place_in(&list, "subsdk8", b"NSO0old"), Path::new("1.6.0").join("subsdk8"));
        assert_eq!(place_in(&list, "subsdk8", b"NSO0new"), PathBuf::from("subsdk8"));
        assert!(BROUGHT.iter().all(|(sha, _)| sha.len() == 64 && !sha.bytes().any(|b| b.is_ascii_uppercase())));
    }

    #[test]
    fn a_package_keeps_its_module() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("mod.zip");
        let mut zip = zip::ZipWriter::new(fs::File::create(&package).unwrap());
        zip.start_file("meta.yml", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(b"name: Navi").unwrap();
        zip.finish().unwrap();
        let modules = vec![("subsdk9".to_string(), b"NSO0a".to_vec())];
        add_to_package(&package, &modules).unwrap();
        assert_eq!(in_package(&package), modules);
        assert!(zip::ZipArchive::new(std::fs::File::open(&package).unwrap()).unwrap().by_name("meta.yml").is_ok());
    }

    #[test]
    fn folder_names_are_plain() {
        assert_eq!(folder_name(4, "Navi: Zelda's *fairy*"), "004 Navi_ Zelda_s _fairy_");
    }
}
