//! The player's game files, wherever Savage Wind has them: extracted to folders, or in the .nup file it plays from.

use std::{
    io,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
};

use anyhow_ext::{Context, Result};
use fs_err as fs;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use swmm_i18n::string_ext::LocString;
use uk_reader::{ROMError, ResourceLoader, ResourceReader};

use crate::{
    nup::{self, Nup},
    savage_wind::GameFiles,
};

/// What Savage Wind leaves beside `exefs/` when it plays from a .nup: which one, and how to know it again.
pub const RECORD: &str = "nup.txt";
const MAX_PARTS: usize = 8;

/// One of the folders of the game's files (`romfs`, or a DLC's): a real one, or the same one inside a .nup. Paths are
/// relative to it, with '/' (on Windows '\' too).
#[derive(Clone)]
pub struct GameDir(Inner);

#[derive(Clone)]
enum Inner {
    Folder(PathBuf),
    Nup(Arc<Nup>, &'static str),
}

impl std::fmt::Debug for GameDir {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "GameDir({})", self.path().display())
    }
}

impl PartialEq for GameDir {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Inner::Folder(a), Inner::Folder(b)) => a == b,
            (Inner::Nup(a, x), Inner::Nup(b, y)) => Arc::ptr_eq(a, b) && x == y,
            _ => false,
        }
    }
}

impl Eq for GameDir {}

fn slashes(rel: &Path) -> std::borrow::Cow<'_, str> {
    rel.to_string_lossy()
}

impl GameDir {
    pub fn folder(path: impl Into<PathBuf>) -> Self {
        Self(Inner::Folder(path.into()))
    }

    pub fn is_nup(&self) -> bool {
        matches!(self.0, Inner::Nup(..))
    }

    /// Where it is, to show or to log: the .nup file itself when it is in one.
    pub fn path(&self) -> &Path {
        match &self.0 {
            Inner::Folder(path) => path,
            Inner::Nup(nup, _) => nup.path(),
        }
    }

    /// The folder's own path; None in a .nup.
    pub fn as_folder(&self) -> Option<&Path> {
        match &self.0 {
            Inner::Folder(path) => Some(path),
            Inner::Nup(..) => None,
        }
    }

    pub fn read(&self, rel: impl AsRef<Path>) -> io::Result<Vec<u8>> {
        match &self.0 {
            Inner::Folder(path) => fs::read(path.join(rel)),
            Inner::Nup(nup, tree) => nup.read(tree, &slashes(rel.as_ref())),
        }
    }

    pub fn is_file(&self, rel: impl AsRef<Path>) -> bool {
        match &self.0 {
            Inner::Folder(path) => path.join(rel).is_file(),
            Inner::Nup(nup, tree) => nup.size(tree, &slashes(rel.as_ref())).is_some(),
        }
    }

    pub fn is_dir(&self, rel: impl AsRef<Path>) -> bool {
        match &self.0 {
            Inner::Folder(path) => path.join(rel).is_dir(),
            Inner::Nup(nup, tree) => nup.list(tree, &slashes(rel.as_ref())).is_some(),
        }
    }

    /// The names in a folder, and whether each is a folder too; nothing when there is no such folder.
    pub fn list(&self, rel: impl AsRef<Path>) -> Vec<(String, bool)> {
        match &self.0 {
            Inner::Folder(path) => std::fs::read_dir(path.join(rel))
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| {
                    // (a link says what it leads to only when it is followed)
                    let is_dir = match e.file_type() {
                        Ok(t) if !t.is_symlink() => t.is_dir(),
                        _ => e.path().is_dir(),
                    };
                    (e.file_name().to_string_lossy().into_owned(), is_dir)
                })
                .collect(),
            Inner::Nup(nup, tree) => nup.list(tree, &slashes(rel.as_ref())).unwrap_or_default().to_vec(),
        }
    }

    /// Every file under a folder, by its path from there with '/', and its size.
    pub fn files(&self, rel: impl AsRef<Path>) -> Vec<(String, u64)> {
        fn walk(nup: &Nup, tree: &str, root: &str, rel: &str, out: &mut Vec<(String, u64)>) {
            let join = |a: &str, b: &str| if a.is_empty() { b.to_string() } else { format!("{a}/{b}") };
            for (name, is_dir) in nup.list(tree, &join(root, rel)).unwrap_or_default() {
                let rel = join(rel, name);
                if *is_dir {
                    walk(nup, tree, root, &rel, out);
                } else if let Some(size) = nup.size(tree, &join(root, &rel)) {
                    out.push((rel, size));
                }
            }
        }
        let mut out = Vec::new();
        match &self.0 {
            Inner::Folder(path) => {
                let root = path.join(rel);
                crate::savage_wind::walk_files(&root, &root, &mut out);
            }
            Inner::Nup(nup, tree) => {
                let root = slashes(rel.as_ref()).replace('\\', "/");
                walk(nup, tree, root.trim_matches('/'), "", &mut out);
            }
        }
        out
    }

    /// The DLC that goes with this base game: beside it, or in the same .nup.
    pub fn dlc(&self) -> Option<Self> {
        match &self.0 {
            Inner::Folder(romfs) => {
                let parent = romfs.parent()?;
                [parent.join("aoc1"), parent.join("aoc"), parent.parent()?.join("DLC/romfs")]
                    .into_iter()
                    .find(|d| d.join("Pack").is_dir() || d.join("Map").is_dir())
                    .map(Self::folder)
            }
            Inner::Nup(nup, _) => Self::in_nup(nup, "aoc1"),
        }
    }

    pub fn in_nup(nup: &Arc<Nup>, tree: &'static str) -> Option<Self> {
        nup.has(tree).then(|| Self(Inner::Nup(nup.clone(), tree)))
    }
}

/// Why the .nup Savage Wind plays from can't be used.
#[derive(Debug)]
pub enum NupProblem {
    /// Not where it was: moved, renamed, or on a disk that isn't connected.
    Missing(PathBuf),
    /// Another file is there now.
    Changed(PathBuf),
    Bad(PathBuf, String),
}

impl std::error::Error for NupProblem {}

impl std::fmt::Display for NupProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (text, path, reason) = match self {
            Self::Missing(path) => ("SW_Nup_Missing", path, ""),
            Self::Changed(path) => ("SW_Nup_Changed", path, ""),
            Self::Bad(path, reason) => ("SW_Nup_Bad", path, reason.as_str()),
        };
        let text = text.localize().replace("{reason}", reason).replace("{path}", &path.display().to_string());
        f.write_str(&text)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Part {
    path: PathBuf,
    size: u64,
    sha: [u8; 32],
}

fn sha_of(hex: &str) -> Option<[u8; 32]> {
    let mut sha = [0u8; 32];
    if hex.len() != 64 || !hex.is_ascii() {
        return None;
    }
    for (i, byte) in sha.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(sha)
}

/// The record's lines, `nup <size> <sha256> <path>`; a path that isn't absolute starts at Savage Wind's data folder.
fn parse_record(text: &str, data_root: &Path) -> Option<Vec<Part>> {
    let parts = text
        .lines()
        .map(|l| l.trim_end_matches('\r'))
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|line| {
            let mut fields = line.strip_prefix("nup ")?.splitn(3, ' ');
            let size = fields.next()?.parse().ok()?;
            let sha = sha_of(fields.next()?)?;
            let path = fields.next().filter(|p| !p.is_empty())?;
            Some(Part { path: data_root.join(path), size, sha })
        })
        .collect::<Option<Vec<_>>>()?;
    (1..=MAX_PARTS).contains(&parts.len()).then_some(parts)
}

/// The folder the record is in. With the game files in another place, `extracted` has links to the folders that are
/// there, and the record is beside the real `exefs`.
fn record_dir(extracted: &Path) -> Option<PathBuf> {
    if extracted.join(RECORD).is_file() {
        return Some(extracted.to_path_buf());
    }
    let place = std::fs::canonicalize(extracted.join("exefs")).ok()?.parent()?.to_path_buf();
    place.join(RECORD).is_file().then_some(place)
}

type Opened = (Vec<Part>, Arc<Nup>);
static OPENED: LazyLock<Mutex<Option<Opened>>> = LazyLock::new(Default::default);

/// What the record in dir says, with every file of it there and of its size.
fn parts_there(dir: &Path, data_root: &Path) -> Result<Vec<Part>, NupProblem> {
    let record = dir.join(RECORD);
    let parts = std::fs::read_to_string(&record)
        .ok()
        .and_then(|text| parse_record(&text, data_root))
        .ok_or_else(|| NupProblem::Bad(record.clone(), format!("{RECORD} is damaged")))?;
    for part in &parts {
        match std::fs::metadata(&part.path) {
            Ok(m) if m.is_file() && m.len() == part.size => {}
            Ok(m) if m.is_file() => return Err(NupProblem::Changed(part.path.clone())),
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                return Err(NupProblem::Bad(part.path.clone(), e.to_string()));
            }
            _ => return Err(NupProblem::Missing(part.path.clone())),
        }
    }
    Ok(parts)
}

/// Whether the .nup Savage Wind plays from is where it was, without opening it; true when it doesn't play from one
/// (a romfs folder wins over the record).
pub fn nup_there(data_root: &Path) -> bool {
    let extracted = data_root.join("extracted");
    extracted.join("romfs").is_dir() || record_dir(&extracted).is_none_or(|dir| parts_there(&dir, data_root).is_ok())
}

/// The .nup Savage Wind plays from, if it was set up with one. Opened once; that it is still there is looked at each
/// time.
pub fn mounted(data_root: &Path) -> Result<Option<Arc<Nup>>, NupProblem> {
    let Some(dir) = record_dir(&data_root.join("extracted")) else { return Ok(None) };
    let parts = parts_there(&dir, data_root)?;
    let mut opened = OPENED.lock();
    if let Some((of, nup)) = opened.as_ref()
        && *of == parts
    {
        return Ok(Some(nup.clone()));
    }
    let main = std::fs::File::open(dir.join("exefs").join("main")).ok().and_then(|f| {
        let mut head = Vec::new();
        io::Read::read_to_end(&mut io::Read::take(f, 0x48), &mut head).ok()?;
        nup::build_id(&head)
    });
    let paths: Vec<PathBuf> = parts.iter().map(|p| p.path.clone()).collect();
    let nup = Nup::open(&paths, main).map_err(|e| NupProblem::Bad(paths[0].clone(), e.to_string()))?;
    for (i, part) in parts.iter().enumerate() {
        if nup.index_sha(i) != Some(&part.sha) {
            return Err(NupProblem::Changed(part.path.clone()));
        }
    }
    log::info!("The game files are read from {}", nup.path().display());
    let nup = Arc::new(nup);
    *opened = Some((parts, nup.clone()));
    Ok(Some(nup))
}

/// The merger's way to the game files in the .nup. It keeps no more than where Savage Wind's data is: the .nup is the
/// one that is set up there when a file is asked for.
#[derive(Clone, Serialize, Deserialize)]
struct NupDump {
    data_root: PathBuf,
    nup: PathBuf,
    #[serde(skip)]
    game: Arc<Mutex<Option<(Arc<Nup>, GameFiles)>>>,
}

impl std::fmt::Debug for NupDump {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "NupDump({})", self.nup.display())
    }
}

impl NupDump {
    fn game(&self) -> uk_reader::Result<GameFiles> {
        let any = |e: anyhow_ext::Error| ROMError::Any(e);
        let Some(nup) = mounted(&self.data_root).map_err(|e| any(e.into()))? else {
            return Err(ROMError::FileNotFound(RECORD.into(), self.data_root.clone()));
        };
        let mut game = self.game.lock();
        if let Some((of, files)) = game.as_ref()
            && Arc::ptr_eq(of, &nup)
        {
            return Ok(files.clone());
        }
        let files = crate::savage_wind::game_files(&self.data_root).map_err(any)?;
        *game = Some((nup, files.clone()));
        Ok(files)
    }

    fn read(&self, dir: &GameDir, name: &Path) -> uk_reader::Result<Vec<u8>> {
        dir.read(name).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => ROMError::FileNotFound(name.to_string_lossy().into(), self.nup.clone()),
            _ => ROMError::IOError(e),
        })
    }
}

#[typetag::serde(name = "Nup")]
impl ResourceLoader for NupDump {
    fn get_base_file_data(&self, name: &Path) -> uk_reader::Result<Vec<u8>> {
        self.read(&self.game()?.romfs, name)
    }

    fn get_update_file_data(&self, _name: &Path) -> uk_reader::Result<Vec<u8>> {
        // (the base game has its update in it, as the extracted folder does)
        Err(ROMError::MissingDumpDir("Update", self.nup.clone()))
    }

    fn get_aoc_file_data(&self, name: &Path) -> uk_reader::Result<Vec<u8>> {
        match self.game()?.aoc {
            Some(aoc) => self.read(&aoc, name),
            None => Err(ROMError::MissingDumpDir("DLC", self.nup.clone())),
        }
    }

    fn file_exists(&self, name: &Path) -> bool {
        self.game().is_ok_and(|game| {
            std::iter::once(&game.romfs).chain(game.aoc.as_ref()).any(|d| d.is_file(name) || d.is_dir(name))
        })
    }

    fn host_path(&self) -> &Path {
        &self.nup
    }
}

/// The merger's reader for the game files in the .nup of `data_root`.
pub fn nup_reader(data_root: &Path, nup: &Path) -> Result<ResourceReader> {
    reader_of(serde_json::json!({ "data_root": data_root, "nup": nup }))
}

// A reader takes a loader of ours only as saved settings do: by its type's name.
fn reader_of(mut source: serde_json::Value) -> Result<ResourceReader> {
    source["type"] = "Nup".into();
    let saved = serde_json::json!({ "bin_type": "Nintendo", "endian": uk_content::prelude::Endian::Little, "source": source });
    serde_json::from_value(saved).context("Could not set up the NUP file's reader")
}

/// How the settings keep the reader of the game files. A .nup's is written as the extracted folders it stands for,
/// with two fields more, because a version of SWMM+ from before this can't read settings with a kind of source it
/// doesn't know, and would start again from empty ones. Such a version says that the game files aren't there.
pub mod saved_reader {
    use serde::{Deserializer, Serializer, de::Error as _, ser::Error as _};

    use super::*;

    pub fn serialize<S: Serializer>(reader: &Arc<ResourceReader>, to: S) -> Result<S::Ok, S::Error> {
        let source: serde_json::Value = serde_json::from_str(&reader.source_ser()).map_err(S::Error::custom)?;
        if source["type"] != "Nup" {
            return reader.as_ref().serialize(to);
        }
        let extracted = source["data_root"].as_str().map(|root| Path::new(root).join("extracted")).unwrap_or_default();
        serde_json::json!({
            "bin_type": "Nintendo",
            "endian": uk_content::prelude::Endian::Little,
            "source": {
                "type": "Unpacked",
                "host_path": extracted,
                "content_dir": extracted.join("romfs"),
                "update_dir": null,
                "aoc_dir": null,
                "data_root": source["data_root"],
                "nup": source["nup"],
            },
        })
        .serialize(to)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Arc<ResourceReader>, D::Error> {
        let saved = serde_json::Value::deserialize(from)?;
        let source = &saved["source"];
        let reader = if source["nup"].is_string() {
            reader_of(serde_json::json!({ "data_root": source["data_root"], "nup": source["nup"] }))
                .map_err(D::Error::custom)?
        } else {
            serde_json::from_value(saved).map_err(D::Error::custom)?
        };
        Ok(Arc::new(reader))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::{
        nup::testing::{Package, main_module, write},
        savage_wind::{build_dump, game_files, is_nup_problem},
    };

    fn packages() -> Vec<Package<'static>> {
        vec![
            (0, vec![
                ("exefs/main", main_module(9)),
                ("romfs/System/Version.txt", b"1.9.0".to_vec()),
                ("romfs/Pack/Bootup.pack", vec![3; 9000]),
                ("romfs/Voice/USen/a.bars", b"voice".to_vec()),
                ("romfs/Map/MainField/A-1/A-1.00_Clustering.sblwp", b"map".to_vec()),
            ]),
            (2, vec![
                ("romfs/System/AocVersion.txt", b"3.0".to_vec()),
                ("romfs/Pack/AocMainField.pack", b"field".to_vec()),
            ]),
            (2, vec![("romfs/System/AocVersion.txt", b"3.0".to_vec())]),
        ]
    }

    /// A data folder set up with a .nup, as Savage Wind leaves it, and the same game in folders.
    fn set_up(root: &Path) -> (PathBuf, PathBuf, PathBuf) {
        let (nup, with_nup, with_folders) = (root.join("Game files.nup"), root.join("a"), root.join("b"));
        write(&nup, &packages());
        std::fs::create_dir_all(with_nup.join("extracted/exefs")).unwrap();
        std::fs::write(with_nup.join("extracted/exefs/main"), main_module(9)).unwrap();
        record(&with_nup.join("extracted"), &nup, &nup.display().to_string());
        for (i, (_, files)) in packages().iter().enumerate() {
            for (path, data) in files {
                let path = if i == 0 { path.to_string() } else { path.replace("romfs/", &format!("aoc{i}/")) };
                let path = with_folders.join("extracted").join(path);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, data).unwrap();
            }
        }
        (nup, with_nup, with_folders)
    }

    fn record(dir: &Path, nup: &Path, written_as: &str) {
        let sha: String = Nup::open(&[nup.to_path_buf()], None)
            .unwrap()
            .index_sha(0)
            .unwrap()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let size = std::fs::metadata(nup).unwrap().len();
        std::fs::write(dir.join(RECORD), format!("# Savage Wind\r\nnup {size} {sha} {written_as}\r\n")).unwrap();
    }

    #[test]
    fn a_nup_gives_what_the_folders_give() {
        let temp = tempfile::tempdir().unwrap();
        let (nup, a, b) = set_up(temp.path());
        let (from_nup, from_folders) = (game_files(&a).unwrap(), game_files(&b).unwrap());
        assert_eq!(from_nup.version, from_folders.version);
        assert_eq!(from_nup.aoc_version, from_folders.aoc_version);
        assert_eq!(from_nup.all_aoc.len(), from_folders.all_aoc.len());
        assert_eq!(from_nup.romfs.path(), nup);
        for (x, y) in from_nup.folders().iter().zip(from_folders.folders()) {
            let sorted = |d: &GameDir, rel: &str| {
                let mut files = d.files(rel);
                files.sort();
                files
            };
            assert_eq!(sorted(x, ""), sorted(&y, ""));
            assert_eq!(sorted(x, "Voice/USen"), sorted(&y, "Voice/USen"));
            #[cfg(windows)]
            assert_eq!(sorted(x, "Voice\\USen"), sorted(&y, "Voice\\USen"));
            for (file, size) in y.files("") {
                assert_eq!(x.read(&file).unwrap(), y.read(&file).unwrap());
                assert_eq!(x.read(&file).unwrap().len() as u64, size);
                assert!(x.is_file(&file) && !x.is_dir(&file));
            }
            assert!(x.is_dir("System") && x.is_dir("") && !x.is_dir("None") && x.list("None").is_empty());
        }
        assert_eq!(from_nup.romfs.dlc().unwrap().read("Pack/AocMainField.pack").unwrap(), b"field");
        // The merger's readers.
        let (x, y) = (build_dump(&a, &from_nup).unwrap(), build_dump(&b, &from_folders).unwrap());
        assert_eq!(x.source().host_path(), nup);
        for file in ["Pack/Bootup.pack", "System/Version.txt"] {
            assert_eq!(x.source().get_base_file_data(file.as_ref()).unwrap(), y.source().get_base_file_data(file.as_ref()).unwrap());
        }
        for file in ["Pack/AocMainField.pack", "Pack/Bootup.pack", "Voice", "None.pack"] {
            assert_eq!(x.source().file_exists(file.as_ref()), y.source().file_exists(file.as_ref()), "{file}");
        }
        assert_eq!(x.source().get_aoc_file_data("Pack/AocMainField.pack".as_ref()).unwrap(), b"field");
        assert!(matches!(x.source().get_base_file_data("None".as_ref()), Err(ROMError::FileNotFound(..))));
        // Nothing was put in the data folder.
        assert!(!a.join("extracted/romfs").exists());
    }

    #[test]
    fn a_nup_that_cant_be_used_says_why() {
        let temp = tempfile::tempdir().unwrap();
        let (nup, a, b) = set_up(temp.path());
        let reader = build_dump(&a, &game_files(&a).unwrap()).unwrap();
        let moved = temp.path().join("moved.nup");
        assert!(nup_there(&a));
        std::fs::rename(&nup, &moved).unwrap();
        assert!(!nup_there(&a));
        let error = game_files(&a).unwrap_err();
        assert!(is_nup_problem(&error));
        assert!(matches!(error.downcast_ref::<NupProblem>(), Some(NupProblem::Missing(p)) if *p == nup));
        assert!(format!("{error:?}").contains("Game files.nup"));
        assert!(reader.source().get_base_file_data("System/Version.txt".as_ref()).is_err());
        // Another file there, of another size and of the same one.
        std::fs::write(&nup, b"other").unwrap();
        assert!(!nup_there(&a));
        assert!(matches!(mounted(&a), Err(NupProblem::Changed(_))));
        let mut other = packages();
        other[0].1[2].0 = "romfs/Pack/Bootuq.pack";
        write(&nup, &other);
        assert_eq!(std::fs::metadata(&nup).unwrap().len(), std::fs::metadata(&moved).unwrap().len());
        *OPENED.lock() = None;
        assert!(matches!(mounted(&a), Err(NupProblem::Changed(_))));
        // Back in its place it works again, and the reader made before does too.
        std::fs::rename(&moved, &nup).unwrap();
        assert!(nup_there(&a));
        assert!(game_files(&a).unwrap().romfs.is_nup());
        assert_eq!(reader.source().get_base_file_data("System/Version.txt".as_ref()).unwrap(), b"1.9.0");
        std::fs::write(a.join("extracted").join(RECORD), "nup 12 zz\n").unwrap();
        assert!(matches!(mounted(&a), Err(NupProblem::Bad(..))));
        assert!(!nup_there(&a));
        // Folders win over the record, and a data folder without either isn't a problem of a .nup.
        std::fs::create_dir_all(a.join("extracted/romfs/System")).unwrap();
        assert!(nup_there(&a));
        assert!(!game_files(&a).unwrap().romfs.is_nup());
        std::fs::remove_dir_all(b.join("extracted/romfs")).unwrap();
        assert!(!is_nup_problem(&game_files(&b).unwrap_err()));
    }

    #[test]
    fn a_path_in_the_record_starts_at_the_data_folder() {
        let temp = tempfile::tempdir().unwrap();
        let (nup, a, _) = set_up(temp.path());
        std::fs::rename(&nup, a.join("Juego ñ.nup")).unwrap();
        record(&a.join("extracted"), &a.join("Juego ñ.nup"), "Juego ñ.nup");
        assert_eq!(game_files(&a).unwrap().romfs.read("System/Version.txt").unwrap(), b"1.9.0");
    }

    #[test]
    fn saved_settings_keep_the_reader_and_older_versions_can_read_them() {
        #[derive(Serialize, Deserialize)]
        struct Saved {
            #[serde(with = "saved_reader")]
            dump: Arc<ResourceReader>,
        }
        #[derive(Deserialize)]
        struct Before {
            dump: Arc<ResourceReader>,
        }
        let temp = tempfile::tempdir().unwrap();
        let (nup, a, b) = set_up(temp.path());
        let dump = build_dump(&a, &game_files(&a).unwrap()).unwrap();
        let text = serde_yaml::to_string(&Saved { dump }).unwrap();
        let back: Saved = serde_yaml::from_str(&text).unwrap();
        assert_eq!(back.dump.source().host_path(), nup);
        assert_eq!(back.dump.source().get_base_file_data("System/Version.txt".as_ref()).unwrap(), b"1.9.0");
        let before: Before = serde_yaml::from_str(&text).unwrap();
        assert_eq!(before.dump.source().host_path(), a.join("extracted"));
        // Folders are saved as they always were.
        let dump = build_dump(&b, &game_files(&b).unwrap()).unwrap();
        let plain = serde_yaml::to_string(&*dump).unwrap();
        let text = serde_yaml::to_string(&Saved { dump }).unwrap();
        assert!(plain.lines().all(|l| text.contains(l.trim())));
        let back: Saved = serde_yaml::from_str(&text).unwrap();
        assert_eq!(back.dump.source().host_path(), b.join("extracted"));
    }
}
