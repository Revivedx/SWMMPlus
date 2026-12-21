//! NUP files (.nup: https://github.com/a55uka/nup, SPEC.md v1), read only.
//!
//! A .nup holds files that are already decrypted, `exefs/` and `romfs/` as folders do: nothing here decrypts anything
//! or takes keys. Written from the specification. What a file says is checked before it is used, and nothing is ever
//! written to it or copied out of it to the disk.

use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

use sha2::{Digest, Sha256};

const SUPERBLOCK: usize = 0x80;
const TOC_HEAD: usize = 0x30;
const PACKAGE: usize = 0x40;
const DIRECTORY: usize = 0x18;
const FILE: usize = 0x50;
const NONE: u32 = u32::MAX;
/// The game's own table of contents, 48,000 files, takes 5 MB.
const MAX_TOC: u64 = 64 << 20;
const MAX_PACKAGES: u32 = 256;
const MAX_DEPTH: usize = 32;
/// Far over the game's largest file.
const MAX_FILE: u64 = 2 << 30;
/// How many files the RomFS of version 1.9.0 has.
const WHOLE_ROMFS: usize = 41_062;

fn bad(what: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.into())
}

fn u32_at(d: &[u8], at: usize) -> u32 {
    d.get(at..at + 4).and_then(|b| b.try_into().ok()).map_or(0, u32::from_le_bytes)
}

fn u64_at(d: &[u8], at: usize) -> u64 {
    d.get(at..at + 8).and_then(|b| b.try_into().ok()).map_or(0, u64::from_le_bytes)
}

/// The spelling a path is looked up by: Windows and macOS folders find a file whatever its case, so a .nup does too.
fn key(rel: &str) -> String {
    let rel = rel.replace('\\', "/");
    let rel = rel.trim_matches('/');
    if cfg!(any(windows, target_os = "macos")) { rel.to_lowercase() } else { rel.to_string() }
}

/// Files that systems and dump tools leave in folders. Savage Wind doesn't take them for the game's either.
fn is_junk(name: &str) -> bool {
    matches!(name, "desktop.ini" | "Thumbs.db" | ".DS_Store" | ".listing") || name.starts_with("._")
}

#[derive(Debug, Clone, Copy)]
struct Extent {
    size: u64,
    at: u64,
    stored: u64,
    zstd: bool,
}

/// One .nup file with its table of contents.
#[derive(Debug)]
struct Container {
    path: PathBuf,
    size: u64,
    blob: u64,
    sha: [u8; 32],
    toc: Vec<u8>,
    packages: usize,
    dirs: u32,
    files: u32,
    at_dirs: usize,
    at_files: usize,
    at_children: usize,
    children: u32,
    names: usize,
}

struct Package {
    root: u32,
    exefs: u32,
    romfs: u32,
    kind: u8,
}

enum Child {
    Dir(u32),
    File(u32),
}

impl Container {
    fn open(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let size = file.metadata()?.len();
        let mut head = [0u8; SUPERBLOCK];
        if size < SUPERBLOCK as u64 {
            return Err(bad("not a NUP file"));
        }
        file.read_exact(&mut head)?;
        if &head[..3] == b"NUP" && head[3] != 1 {
            return Err(bad("a later version of the NUP format"));
        }
        if &head[..4] != b"NUP\x01" {
            return Err(bad("not a NUP file"));
        }
        let start = u16::from_le_bytes([head[4], head[5]]) as u64;
        let (toc_at, toc_size, blob) = (u64_at(&head, 8), u64_at(&head, 0x10), u64_at(&head, 0x38));
        let packages = u32_at(&head, 0x48);
        if u64_at(&head, 0x40) != size {
            return Err(bad("cut short: the copy or the download didn't finish"));
        }
        if u32_at(&head, 0x4c) != 0 {
            return Err(bad("a later version of the NUP format"));
        }
        if start < SUPERBLOCK as u64
            || toc_at != start
            || toc_at > size
            || toc_size < TOC_HEAD as u64
            || toc_size > MAX_TOC
            || toc_size > size - toc_at
            || blob < toc_at + toc_size
            || blob > size
            || packages == 0
            || packages > MAX_PACKAGES
        {
            return Err(bad("its header is broken"));
        }
        let mut toc = vec![0u8; toc_size as usize];
        file.seek(SeekFrom::Start(toc_at))?;
        file.read_exact(&mut toc)?;
        let sha: [u8; 32] = Sha256::digest(&toc).into();
        if sha != head[0x18..0x38] {
            return Err(bad("its table of contents is damaged"));
        }
        let (dirs, files) = (u64_at(&toc, 8), u64_at(&toc, 0x10));
        let (names, names_size) = (u64_at(&toc, 0x18), u64_at(&toc, 0x20));
        // Each count against the room there is first, so that nothing below can overflow.
        if &toc[..4] != b"TOC\x01"
            || u32_at(&toc, 4) != packages
            || dirs == 0
            || dirs > toc_size / DIRECTORY as u64
            || files > toc_size / FILE as u64
            || names > toc_size
            || names_size > toc_size - names
        {
            return Err(bad("its table of contents is broken"));
        }
        let at_dirs = TOC_HEAD + packages as usize * PACKAGE;
        let at_files = at_dirs + dirs as usize * DIRECTORY;
        let at_children = at_files + files as usize * FILE;
        if at_children > names as usize {
            return Err(bad("its table of contents is broken"));
        }
        // (the names end where the table says, whatever comes after them)
        toc.truncate((names + names_size) as usize);
        Ok(Self {
            path: path.to_path_buf(),
            size,
            blob,
            sha,
            packages: packages as usize,
            dirs: dirs as u32,
            files: files as u32,
            at_dirs,
            at_files,
            at_children,
            children: ((names as usize - at_children) / 4) as u32,
            names: names as usize,
            toc,
        })
    }

    fn package(&self, i: usize) -> io::Result<Package> {
        let at = TOC_HEAD + i * PACKAGE;
        let p = Package {
            root: u32_at(&self.toc, at + 8),
            exefs: u32_at(&self.toc, at + 12),
            romfs: u32_at(&self.toc, at + 16),
            kind: self.toc[at + 0x18],
        };
        if p.kind >= 5 {
            return Err(bad("a later version of the NUP format"));
        }
        if p.root >= self.dirs || [p.exefs, p.romfs].iter().any(|&d| d != NONE && d >= self.dirs) {
            return Err(bad("a package of it has no folder"));
        }
        Ok(p)
    }

    fn name(&self, record: usize) -> io::Result<&str> {
        let (at, len) = (u32_at(&self.toc, record) as usize, u32_at(&self.toc, record + 4) as usize);
        let name = (1..=255)
            .contains(&len)
            .then(|| self.toc.get(self.names.checked_add(at)?..)?.get(..len))
            .flatten()
            .and_then(|b| std::str::from_utf8(b).ok())
            .filter(|n| !n.chars().any(|c| c.is_control() || r#"/\:*?"<>|"#.contains(c)))
            .filter(|n| !n.ends_with(['.', ' ']));
        name.ok_or_else(|| bad("a name in it isn't a file name"))
    }

    fn children(&self, dir: u32) -> io::Result<Vec<(&str, Child)>> {
        let at = self.at_dirs + dir as usize * DIRECTORY;
        let (first, count) = (u32_at(&self.toc, at + 8), u32_at(&self.toc, at + 12));
        if first > self.children || count > self.children - first {
            return Err(bad("a folder in it is broken"));
        }
        (first..first + count)
            .map(|i| {
                let id = u32_at(&self.toc, self.at_children + i as usize * 4);
                if id < self.dirs {
                    Ok((self.name(self.at_dirs + id as usize * DIRECTORY)?, Child::Dir(id)))
                } else if id - self.dirs < self.files {
                    let file = id - self.dirs;
                    Ok((self.name(self.at_files + file as usize * FILE)?, Child::File(file)))
                } else {
                    Err(bad("a folder in it is broken"))
                }
            })
            .collect()
    }

    /// A file under a folder by its path, as it is spelled there.
    fn find(&self, mut dir: u32, path: &str) -> io::Result<Option<u32>> {
        let mut parts = path.split('/').peekable();
        while let Some(part) = parts.next() {
            let last = parts.peek().is_none();
            match self.children(dir)?.into_iter().find(|(n, c)| *n == part && last == matches!(c, Child::File(_))) {
                Some((_, Child::File(f))) => return Ok(Some(f)),
                Some((_, Child::Dir(d))) => dir = d,
                None => return Ok(None),
            }
        }
        Ok(None)
    }

    fn extent(&self, file: u32) -> io::Result<Extent> {
        let at = self.at_files + file as usize * FILE;
        let (codec, flags) = (self.toc[at + 0x40], self.toc[at + 0x41]);
        let e = Extent {
            size: u64_at(&self.toc, at + 8),
            at: u64_at(&self.toc, at + 0x10),
            stored: u64_at(&self.toc, at + 0x18),
            zstd: codec == 1,
        };
        if codec > 1 || flags != 0 {
            return Err(bad("a later version of the NUP format"));
        }
        let empty = e.size == 0 && e.stored == 0;
        if !empty
            && (e.stored == 0
                || e.at < self.blob
                || e.at > self.size
                || e.stored > self.size - e.at
                || (!e.zstd && e.stored != e.size)
                || e.size > MAX_FILE)
        {
            return Err(bad("a file in it is broken"));
        }
        Ok(e)
    }

    /// The first `max` bytes of a file, or all of it.
    fn read(&self, e: Extent, max: u64) -> io::Result<Vec<u8>> {
        let size = e.size.min(max);
        let mut out = Vec::new();
        out.try_reserve_exact(size as usize).map_err(|_| io::Error::from(io::ErrorKind::OutOfMemory))?;
        if e.stored == 0 {
            return Ok(out);
        }
        // Opened for each file, as a file of a folder is: the player can move the .nup or take its disk away.
        let mut file = File::open(&self.path)?;
        if file.metadata()?.len() != self.size {
            return Err(bad(format!("{} is another file now", self.path.display())));
        }
        file.seek(SeekFrom::Start(e.at))?;
        let stored = file.take(e.stored);
        // (one more than there should be, to notice a file longer than the table says)
        let wanted = if size == e.size { size + 1 } else { size };
        if e.zstd {
            zstd::Decoder::new(stored)?.take(wanted).read_to_end(&mut out)?;
        } else {
            stored.take(wanted).read_to_end(&mut out)?;
        }
        if out.len() as u64 != size {
            return Err(bad("a file in it is damaged"));
        }
        Ok(out)
    }

    fn text(&self, file: u32) -> io::Result<String> {
        let raw = self.read(self.extent(file)?, 64)?;
        let text = String::from_utf8_lossy(&raw);
        Ok(text.trim_start_matches('\u{feff}').trim_matches(|c: char| c.is_whitespace() || c == '\0').to_string())
    }
}

#[derive(Debug, Clone, Copy)]
struct Entry {
    container: usize,
    extent: Extent,
}

/// One of the folders the game's files are in, with every path under it.
#[derive(Debug, Default)]
struct Tree {
    files: HashMap<String, Entry>,
    /// Each folder's entries by name, and whether they are folders.
    dirs: HashMap<String, Vec<(String, bool)>>,
}

impl Tree {
    fn insert(&mut self, path: &str, entry: Entry) {
        self.files.insert(key(path), entry);
        let (mut path, mut is_dir) = (path, false);
        loop {
            let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
            let known = self.dirs.contains_key(&key(dir));
            self.dirs.entry(key(dir)).or_default().push((name.to_string(), is_dir));
            if known || dir.is_empty() {
                return;
            }
            (path, is_dir) = (dir, true);
        }
    }

    fn sort(&mut self) {
        // The order Windows lists a folder in.
        for entries in self.dirs.values_mut() {
            entries.sort_by_cached_key(|(name, _)| name.to_uppercase());
        }
    }
}

/// The game in one .nup, or in several (the game, its update and the DLC).
#[derive(Debug)]
pub struct Nup {
    containers: Vec<Container>,
    /// "romfs", "aoc1" and "aoc2", as the folders Savage Wind extracts a dump to are called.
    trees: HashMap<&'static str, Tree>,
}

/// A main module's build id (its first 8 bytes), which tells the version of the game.
pub fn build_id(main: &[u8]) -> Option<[u8; 8]> {
    (main.get(..4)? == b"NSO0").then(|| main.get(0x40..0x48)?.try_into().ok()).flatten()
}

impl Nup {
    /// Opens the files as one set. `game` is the build id of the game Savage Wind runs: its package is the one read.
    pub fn open(paths: &[PathBuf], game: Option<[u8; 8]>) -> io::Result<Self> {
        let containers = paths.iter().map(|p| Container::open(p)).collect::<io::Result<Vec<_>>>()?;
        let mut nup = Self { containers, trees: HashMap::new() };
        nup.plan(game)?;
        Ok(nup)
    }

    /// Picks the files as Savage Wind does (runtime/nup.c, nup_plan).
    fn plan(&mut self, game: Option<[u8; 8]>) -> io::Result<()> {
        let mut layers: Vec<(usize, u32)> = Vec::new();
        let mut found = false;
        let mut dlc = Dlc::default();
        for (k, c) in self.containers.iter().enumerate() {
            for p in (0..c.packages).map(|i| c.package(i)) {
                let p = p?;
                if p.exefs != NONE && !found {
                    if let Some(main) = c.find(p.exefs, "main")? {
                        let id = build_id(&c.read(c.extent(main)?, 0x48)?);
                        if id.is_some() && (game.is_none() || id == game) {
                            found = true;
                            layers.extend((p.romfs != NONE).then_some((k, p.romfs)));
                        }
                    }
                }
                // The DLC: a package of its own, or a folder beside the game's (a folder packed as it is).
                if p.romfs != NONE {
                    dlc.look(c, k, p.romfs)?;
                } else {
                    dlc.look(c, k, p.root)?;
                }
                for (_, child) in c.children(p.root)?.into_iter().take(16) {
                    if let Child::Dir(d) = child
                        && d != p.romfs
                        && d != p.exefs
                    {
                        dlc.look(c, k, d)?;
                    }
                }
            }
        }
        if !found {
            return Err(bad("the version of the game Savage Wind was set up with isn't in it"));
        }
        // An update with only its own files goes over the base game's.
        let first = layers.first().copied();
        for (k, c) in self.containers.iter().enumerate() {
            for p in (0..c.packages).map(|i| c.package(i)) {
                let p = p?;
                if p.kind == 0 && p.romfs != NONE && Some((k, p.romfs)) != first {
                    layers.push((k, p.romfs));
                }
            }
        }
        let mut romfs = Tree::default();
        for (k, dir) in layers {
            // (with the whole RomFS there, what only the base game has is what the update dropped)
            if romfs.files.len() >= WHOLE_ROMFS {
                break;
            }
            self.add(&mut romfs, k, dir)?;
        }
        if romfs.files.is_empty() {
            return Err(bad("it has no romfs"));
        }
        romfs.sort();
        self.trees.insert("romfs", romfs);
        if let (Some((data, data_dir)), Some((mark, mark_file))) = (dlc.data, dlc.mark) {
            let mut aoc = Tree::default();
            self.add(&mut aoc, data, data_dir)?;
            aoc.sort();
            self.trees.insert("aoc1", aoc);
            // The other DLC is one file: its version.
            let mut aoc = Tree::default();
            let extent = self.containers[mark].extent(mark_file)?;
            aoc.insert("System/AocVersion.txt", Entry { container: mark, extent });
            self.trees.insert("aoc2", aoc);
        }
        Ok(())
    }

    fn add(&self, tree: &mut Tree, container: usize, dir: u32) -> io::Result<()> {
        fn walk(
            c: &Container,
            container: usize,
            (dir, path, depth): (u32, &str, usize),
            seen: &mut HashSet<u32>,
            out: &mut Vec<(String, Entry)>,
        ) -> io::Result<()> {
            // A tree: no folder twice in it.
            if depth > MAX_DEPTH || !seen.insert(dir) {
                return Err(bad("its folders aren't a tree"));
            }
            for (name, child) in c.children(dir)? {
                let path = if path.is_empty() { name.to_string() } else { format!("{path}/{name}") };
                match child {
                    Child::Dir(d) => walk(c, container, (d, &path, depth + 1), seen, out)?,
                    Child::File(_) if is_junk(name) => {}
                    Child::File(f) => out.push((path, Entry { container, extent: c.extent(f)? })),
                }
                if out.len() > c.files as usize {
                    return Err(bad("its folders aren't a tree"));
                }
            }
            Ok(())
        }
        let mut files = Vec::new();
        walk(&self.containers[container], container, (dir, "", 0), &mut HashSet::new(), &mut files)?;
        for (path, entry) in files {
            if !tree.files.contains_key(&key(&path)) {
                tree.insert(&path, entry);
            }
        }
        Ok(())
    }

    /// The .nup file, or the first of them.
    pub fn path(&self) -> &Path {
        &self.containers[0].path
    }

    /// The SHA-256 of a container's table of contents: another .nup, or the same one packed again, has another.
    pub fn index_sha(&self, i: usize) -> Option<&[u8; 32]> {
        self.containers.get(i).map(|c| &c.sha)
    }

    pub fn has(&self, tree: &str) -> bool {
        self.trees.contains_key(tree)
    }

    pub fn size(&self, tree: &str, rel: &str) -> Option<u64> {
        Some(self.trees.get(tree)?.files.get(&key(rel))?.extent.size)
    }

    pub fn list(&self, tree: &str, dir: &str) -> Option<&[(String, bool)]> {
        Some(self.trees.get(tree)?.dirs.get(&key(dir))?.as_slice())
    }

    pub fn read(&self, tree: &str, rel: &str) -> io::Result<Vec<u8>> {
        let entry = self.trees.get(tree).and_then(|t| t.files.get(&key(rel)));
        let Some(entry) = entry else {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("{tree}/{rel} isn't in {}", self.path().display()),
            ));
        };
        let container = &self.containers[entry.container];
        container.read(entry.extent, u64::MAX).map_err(|e| {
            io::Error::new(e.kind(), format!("can't read {tree}/{rel} in {}: {e}", container.path.display()))
        })
    }
}

/// The two DLC as they are found: the one with the data of both, and the one that is only a version.
#[derive(Default)]
struct Dlc {
    data: Option<(usize, u32)>,
    mark: Option<(usize, u32)>,
}

impl Dlc {
    fn look(&mut self, c: &Container, container: usize, dir: u32) -> io::Result<()> {
        let Some(version) = c.find(dir, "System/AocVersion.txt")? else { return Ok(()) };
        if c.find(dir, "System/Version.txt")?.is_some() {
            return Ok(());
        }
        let (slot, id) = if c.find(dir, "Pack/AocMainField.pack")?.is_some() {
            (&mut self.data, dir)
        } else {
            (&mut self.mark, version)
        };
        // (an older version of it may be beside the last one)
        if slot.is_none() || c.text(version)? == "3.0" {
            *slot = Some((container, id));
        }
        Ok(())
    }
}

/// Makes small .nup files for the tests.
#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub mod testing {
    use super::*;
    use std::collections::BTreeMap;

    /// A package: its kind (0 the game, 1 an update, 2 a DLC) and its files by path ("romfs/Pack/Bootup.pack").
    pub type Package<'a> = (u8, Vec<(&'a str, Vec<u8>)>);

    #[derive(Default)]
    struct Dir {
        dirs: BTreeMap<String, usize>,
        files: BTreeMap<String, usize>,
    }

    /// A main module with this build id and nothing else.
    pub fn main_module(id: u8) -> Vec<u8> {
        let mut main = vec![0u8; 0x100];
        main[..4].copy_from_slice(b"NSO0");
        main[0x40..0x48].fill(id);
        main
    }

    pub fn write(path: &Path, packages: &[Package]) {
        let mut dirs: Vec<Dir> = Vec::new();
        let mut dir_names: Vec<String> = Vec::new();
        let mut files: Vec<(String, Vec<u8>)> = Vec::new();
        let mut heads = Vec::new();
        let mut new_dir = |dirs: &mut Vec<Dir>, name: &str| {
            dirs.push(Dir::default());
            dir_names.push(name.to_string());
            dirs.len() - 1
        };
        for (kind, list) in packages {
            let root = new_dir(&mut dirs, "package");
            for (path, data) in list {
                let (mut at, parts) = (root, path.split('/').collect::<Vec<_>>());
                for part in &parts[..parts.len() - 1] {
                    at = match dirs[at].dirs.get(*part) {
                        Some(&d) => d,
                        None => {
                            let d = new_dir(&mut dirs, part);
                            dirs[at].dirs.insert(part.to_string(), d);
                            d
                        }
                    };
                }
                let name = parts[parts.len() - 1].to_string();
                dirs[at].files.insert(name.clone(), files.len());
                files.push((name, data.clone()));
            }
            let sub = |n: &str| dirs[root].dirs.get(n).map_or(NONE, |&d| d as u32);
            heads.push((*kind, root as u32, sub("exefs"), sub("romfs")));
        }
        let (mut names, mut children, mut dir_records, mut file_records, mut blob) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut name = |n: &str| {
            names.extend_from_slice(n.as_bytes());
            [(names.len() - n.len()) as u32, n.len() as u32]
        };
        let put = |out: &mut Vec<u8>, v: &[u32]| v.iter().for_each(|x| out.extend(x.to_le_bytes()));
        for (dir, n) in dirs.iter().zip(&dir_names) {
            let first = children.len() as u32;
            children.extend(dir.dirs.values().map(|&d| d as u32));
            children.extend(dir.files.values().map(|&f| (dirs.len() + f) as u32));
            let [at, len] = name(n);
            put(&mut dir_records, &[at, len, first, children.len() as u32 - first, 0, 0]);
        }
        let at_children = TOC_HEAD + heads.len() * PACKAGE + dirs.len() * DIRECTORY + files.len() * FILE;
        let names_len: usize = dir_names.iter().map(String::len).sum::<usize>() + files.iter().map(|f| f.0.len()).sum::<usize>();
        let toc_len = at_children + children.len() * 4 + names_len;
        let blob_at = (SUPERBLOCK + toc_len).next_multiple_of(16);
        for (i, (n, data)) in files.iter().enumerate() {
            // Every other one compressed, as a real one has both.
            let zstd = i % 2 == 0 && !data.is_empty();
            let stored = if zstd { zstd::encode_all(data.as_slice(), 3).unwrap() } else { data.clone() };
            put(&mut file_records, &name(n));
            for v in [data.len(), blob_at + blob.len(), stored.len()] {
                file_records.extend((v as u64).to_le_bytes());
            }
            file_records.extend([0u8; 32]);
            file_records.extend([zstd as u8, 0]);
            file_records.extend([0u8; 14]);
            blob.extend(stored);
            blob.resize(blob.len().next_multiple_of(16), 0);
        }
        let mut toc = b"TOC\x01".to_vec();
        put(&mut toc, &[heads.len() as u32]);
        for v in [dirs.len(), files.len(), at_children + children.len() * 4, names.len(), 0] {
            toc.extend((v as u64).to_le_bytes());
        }
        for (kind, root, exefs, romfs) in &heads {
            put(&mut toc, &[0, 0, *root, *exefs, *romfs, 0, *kind as u32, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        }
        toc.extend(dir_records);
        toc.extend(file_records);
        put(&mut toc, &children);
        toc.extend(names);
        assert_eq!(toc.len(), toc_len);
        let mut out = b"NUP\x01".to_vec();
        out.extend([SUPERBLOCK as u8, 0, 0, 0]);
        out.extend((SUPERBLOCK as u64).to_le_bytes());
        out.extend((toc.len() as u64).to_le_bytes());
        out.extend(Sha256::digest(&toc));
        out.extend((blob_at as u64).to_le_bytes());
        out.extend(((blob_at + blob.len()) as u64).to_le_bytes());
        put(&mut out, &[heads.len() as u32, 0]);
        out.resize(SUPERBLOCK, 0);
        out.extend(toc);
        out.resize(blob_at, 0);
        out.extend(blob);
        std::fs::write(path, out).unwrap();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::{testing::*, *};

    fn text(s: &str) -> Vec<u8> {
        s.as_bytes().to_vec()
    }

    #[test]
    fn reads_the_game_and_its_dlc() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("game.nup");
        let big: Vec<u8> = (0..300_000u32).flat_map(|i| (i / 7).to_le_bytes()).collect();
        write(&path, &[
            (0, vec![("exefs/main", main_module(1)), ("romfs/System/Version.txt", text("1.0.0"))]),
            (1, vec![
                ("exefs/main", main_module(9)),
                ("romfs/System/Version.txt", text("1.9.0")),
                ("romfs/Pack/Bootup.pack", big.clone()),
                ("romfs/Pack/a.pack", text("a")),
                ("romfs/Pack/desktop.ini", text("junk")),
                ("romfs/Empty.bin", vec![]),
            ]),
            (2, vec![("romfs/System/AocVersion.txt", text("3.0")), ("romfs/Pack/AocMainField.pack", text("dlc"))]),
            (2, vec![("romfs/System/AocVersion.txt", text("3.0"))]),
        ]);
        let nup = Nup::open(&[path], Some([9; 8])).unwrap();
        assert_eq!(nup.read("romfs", "System/Version.txt").unwrap(), b"1.9.0");
        assert_eq!(nup.read("romfs", "Pack\\Bootup.pack").unwrap(), big);
        assert_eq!(nup.read("romfs", "Empty.bin").unwrap(), b"");
        assert_eq!(nup.read("aoc1", "Pack/AocMainField.pack").unwrap(), b"dlc");
        assert_eq!(nup.size("aoc2", "System/AocVersion.txt"), Some(3));
        assert_eq!(nup.list("romfs", "Pack").unwrap(), [("a.pack".to_string(), false), ("Bootup.pack".to_string(), false)]);
        let top = nup.list("romfs", "").unwrap();
        assert_eq!(top, [("Empty.bin".to_string(), false), ("Pack".to_string(), true), ("System".to_string(), true)]);
        assert_eq!(nup.read("romfs", "Pack/None.pack").unwrap_err().kind(), io::ErrorKind::NotFound);
        assert_eq!(nup.size("romfs", "pack/bootup.pack").is_some(), cfg!(any(windows, target_os = "macos")));
    }

    #[test]
    fn an_update_goes_over_the_base_game() {
        let dir = tempfile::tempdir().unwrap();
        let (game, update) = (dir.path().join("game.nup"), dir.path().join("update.nup"));
        write(&game, &[(0, vec![
            ("exefs/main", main_module(1)),
            ("romfs/System/Version.txt", text("1.0.0")),
            ("romfs/Model/Link.sbfres", text("base")),
        ])]);
        write(&update, &[(1, vec![("exefs/main", main_module(9)), ("romfs/System/Version.txt", text("1.9.0"))])]);
        let nup = Nup::open(&[game.clone(), update], Some([9; 8])).unwrap();
        assert_eq!(nup.read("romfs", "System/Version.txt").unwrap(), b"1.9.0");
        assert_eq!(nup.read("romfs", "Model/Link.sbfres").unwrap(), b"base");
        assert!(!nup.has("aoc1"));
        assert!(Nup::open(&[game], Some([9; 8])).is_err());
    }

    #[test]
    fn broken_files_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("game.nup");
        write(&path, &[(0, vec![
            ("exefs/main", main_module(9)),
            ("romfs/System/Version.txt", text("1.9.0")),
            ("romfs/Pack/Bootup.pack", vec![7; 5000]),
        ])]);
        let good = std::fs::read(&path).unwrap();
        let refused = |data: &[u8]| {
            std::fs::write(&path, data).unwrap();
            Nup::open(&[path.clone()], None).is_err()
        };
        assert!(!refused(&good));
        assert!(refused(b"PK"));
        assert!(refused(&good[..good.len() - 1]));
        assert!(refused(&good[..0x40]));
        // Any byte of the header's used part or the table changed: an error, never a crash.
        let toc_end = SUPERBLOCK + u64_at(&good, 0x10) as usize;
        for at in (SUPERBLOCK..toc_end).step_by(7) {
            let mut data = good.clone();
            data[at] ^= 0x81;
            assert!(refused(&data), "byte {at:#x}");
            // With the hash right again it may open or not, and what opens can be read or not.
            let sha = Sha256::digest(&data[SUPERBLOCK..toc_end]);
            data[0x18..0x38].copy_from_slice(&sha);
            std::fs::write(&path, &data).unwrap();
            if let Ok(nup) = Nup::open(&[path.clone()], None) {
                let _ = nup.read("romfs", "Pack/Bootup.pack");
            }
        }
        // A file's own bytes damaged: that file can't be read.
        let mut data = good.clone();
        let last = data.len() - 24;
        data[last..].fill(0xff);
        std::fs::write(&path, &data).unwrap();
        let nup = Nup::open(&[path.clone()], None).unwrap();
        assert!(["Pack/Bootup.pack", "System/Version.txt"].iter().any(|f| {
            nup.read("romfs", f).map_or(true, |d| d != b"1.9.0" && d != [7; 5000])
        }));
        // Another file in its place.
        std::fs::write(&path, &good).unwrap();
        let nup = Nup::open(&[path.clone()], None).unwrap();
        std::fs::write(&path, b"something else").unwrap();
        assert!(nup.read("romfs", "Pack/Bootup.pack").is_err());
    }
}
