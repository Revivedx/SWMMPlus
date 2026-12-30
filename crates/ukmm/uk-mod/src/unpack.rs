mod de;
use std::{
    cell::OnceCell,
    collections::BTreeSet,
    io::{BufReader, Read, Write},
    ops::Deref,
    panic::{catch_unwind, AssertUnwindSafe},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

use anyhow_ext::{bail, Context, Result};
use botw_utils::hashes::StockHashTable;
use dashmap::DashMap;
use fs_err as fs;
use join_str::jstr;
use jwalk::WalkDir;
use lenient_semver::Version;
use mmap_rs::{Mmap, MmapOptions};
use ouroboros::self_referencing;
use parking_lot::Mutex;
use path_slash::PathExt;
use rayon::prelude::*;
use roead::{
    sarc::{Sarc, SarcWriter},
    yaz0::{compress, compress_if, decompress_if},
};
use serde::Serialize;
use smartstring::alias::String;
use uk_content::{
    canonicalize,
    constants::Language,
    platform_content, platform_prefixes,
    prelude::{Endian, Mergeable, Resource},
    resource::{MergeableResource, ResourceData, SarcMap},
    stored::{read_stored, StoredError},
    util::{HashMap, IndexSet},
};
use uk_reader::{ResourceLoader, ResourceReader};
use uk_util::PathExt as UkPathExt;

use crate::{room::Room, Manifest, Meta, ModOption, UNSTATED_API};

pub enum ZipData {
    Owned(Vec<u8>),
    Memory(Mmap),
}

impl Deref for ZipData {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        match self {
            ZipData::Owned(d) => d.as_slice(),
            ZipData::Memory(d) => d.as_slice(),
        }
    }
}

impl std::fmt::Debug for ZipData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let ptr = match self {
            ZipData::Owned(v) => v.as_ptr() as usize,
            ZipData::Memory(m) => m.as_ptr() as usize,
        };
        f.debug_struct("ZipData")
            .field(
                match self {
                    ZipData::Owned(_) => "Owned",
                    ZipData::Memory(_) => "Memory",
                },
                &format!("0x{:x}", ptr),
            )
            .finish()
    }
}

#[self_referencing]
pub struct ParallelZipReader {
    data:  ZipData,
    #[borrows(data)]
    #[covariant]
    zip:   piz::ZipArchive<'this>,
    #[borrows(zip)]
    #[covariant]
    files: HashMap<&'this Path, &'this piz::read::FileMetadata<'this>>,
}

unsafe impl Send for ParallelZipReader {}
unsafe impl Sync for ParallelZipReader {}

impl std::fmt::Debug for ParallelZipReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ParallelZipReader").finish_non_exhaustive()
    }
}

impl ParallelZipReader {
    pub fn open(path: impl AsRef<Path>, peek: bool) -> Result<Self> {
        fn inner(path: &Path, peek: bool) -> Result<ParallelZipReader> {
            let mut file = std::fs::File::open(path)?;
            let len = file.metadata()?.len() as usize;
            let self_ = ParallelZipReaderTryBuilder {
            data: if len > (1024 * 1024 * 256) || peek {
                unsafe { ZipData::Memory(MmapOptions::new(len).expect("Bad map size").with_file(&file, 0).map()?) }
            } else {
                let mut buffer = vec![0u8; len];
                file.read_exact(&mut buffer)?;
                ZipData::Owned(buffer)
            },
            zip_builder: |map: &ZipData| -> Result<piz::ZipArchive<'_>> {
                Ok(piz::ZipArchive::new(map)?)
            },
            files_builder:
                |zip: &piz::ZipArchive<'_>| -> Result<HashMap<&Path, &piz::read::FileMetadata>> {
                    Ok(zip
                        .entries()
                        .iter()
                        .map(|e| (e.path.as_std_path(), e))
                        .collect::<HashMap<_, _>>())
                },
        }
        .try_build()?;
            Ok(self_)
        }
        inner(path.as_ref(), peek)
    }

    pub fn iter(&self) -> impl Iterator<Item = &&Path> {
        self.borrow_files().iter().map(|(f, _)| f)
    }

    pub fn get_file(&self, file: impl AsRef<Path>) -> Result<Vec<u8>> {
        fn inner(self_: &ParallelZipReader, file: &Path) -> Result<Vec<u8>> {
            self_
                .borrow_files()
                .get(file)
                .with_context(|| format!("File {} not found in ZIP", file.display()))
                .and_then(|file| {
                    let mut reader = self_
                        .borrow_zip()
                        .read(file)
                        .with_context(|| format!("Failed to lookup file {} in ZIP", &file.path))?;
                    let mut buffer = vec![0u8; file.size];
                    reader
                        .read_exact(&mut buffer)
                        .with_context(|| format!("Failed to read file {} from ZIP", &file.path))?;
                    Ok(buffer)
                })
        }
        inner(self, file.as_ref())
    }

    /// The size of a file once decompressed, from the start of it; twice its size in the ZIP if that doesn't say.
    fn unpacked_size(&self, file: &Path) -> u64 {
        let Some(file) = self.borrow_files().get(file) else { return 0 };
        let mut head = Vec::with_capacity(18);
        if let Ok(reader) = self.borrow_zip().read(file) {
            reader.take(18).read_to_end(&mut head).unwrap_or(0);
        }
        match zstd::zstd_safe::get_frame_content_size(&head) {
            Ok(Some(size)) => size,
            _ => file.size as u64 * 2,
        }
    }
}

#[inline]
pub fn init_decompressor() -> Arc<Mutex<zstd::bulk::Decompressor<'static>>> {
    Arc::new(Mutex::new(
        zstd::bulk::Decompressor::with_dictionary(super::DICTIONARY).unwrap(),
    ))
}

#[derive(Clone, Serialize)]
pub struct ModReader {
    pub path: PathBuf,
    options: Vec<ModOption>,
    pub meta: Meta,
    pub manifest: Manifest,
    #[serde(skip, default = "init_decompressor")]
    decompressor: Arc<Mutex<zstd::bulk::Decompressor<'static>>>,
    #[serde(skip_serializing)]
    zip: Arc<Option<ParallelZipReader>>,
}

impl std::fmt::Debug for ModReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModReader")
            .field("path", &self.path)
            .field("options", &self.options)
            .field("meta", &self.meta)
            .field("manifest", &self.manifest)
            .field("decompressor", &"zstd::bulk::Decompressor<'static>")
            .field("zip", &self.zip)
            .finish()
    }
}

#[typetag::serde]
impl ResourceLoader for ModReader {
    fn get_base_file_data(&self, name: &Path) -> uk_reader::Result<Vec<u8>> {
        self.get_file_data(name)
    }

    fn get_update_file_data(&self, name: &Path) -> uk_reader::Result<Vec<u8>> {
        self.get_file_data(name)
    }

    fn get_aoc_file_data(&self, name: &Path) -> uk_reader::Result<Vec<u8>> {
        self.get_file_data(format!("Aoc/0010/{}", name.to_string_lossy()))
    }

    fn file_exists(&self, name: &Path) -> bool {
        let name = name.to_slash_lossy();
        self.manifest.content_files.contains(name.as_ref())
            || self.manifest.aoc_files.contains(name.as_ref())
    }

    fn host_path(&self) -> &Path {
        &self.path
    }
}

impl ModReader {
    fn get_file_data(&self, name: impl AsRef<Path>) -> uk_reader::Result<Vec<u8>> {
        fn inner(self_: &ModReader, name: &Path) -> uk_reader::Result<Vec<u8>> {
            let canon = canonicalize(name);
            if let Some(zip) = self_.zip.as_ref() {
                if let Ok(data) = zip.get_file(canon.as_str()) {
                    return Ok(self_
                        .decompress(data.as_slice())
                        .with_context(|| jstr!("Failed to decompress file {&canon} from mod"))?);
                }
            } else if let Some(path) = self_.path.join(canon.as_str()).exists_then() {
                return Ok(fs::read(path)?);
            }
            for opt in &self_.options {
                let path = Path::new("options").join(&opt.path).join(canon.as_str());
                if let Some(zip) = self_.zip.as_ref() {
                    if let Ok(data) = zip.get_file(path) {
                        return Ok(self_
                            .decompress(data.as_slice())
                            .with_context(|| jstr!("Failed to decompress file {&canon} from mod"))?);
                    }
                } else if let Some(path) = self_.path.join(path).exists_then() {
                    return Ok(fs::read(path)?);
                }
            }
            Err(anyhow_ext::anyhow!(
                "Failed to read file {} (canonical path {}) from mod",
                name.display(),
                canon
            ).into())
        }
        inner(self, name.as_ref())
    }

    #[inline]
    fn decompress(&self, data: &[u8]) -> Result<Vec<u8>> {
        let mut decomp = self.decompressor.lock();
        let size = zstd::bulk::Decompressor::upper_bound(data).unwrap_or(data.len() * 1024);
        decomp
            .decompress(data, size)
            .or_else(|e| zstd::decode_all(data).context(e))
    }

    fn open_inner(path: &Path, options: Vec<ModOption>, peek: bool) -> Result<Self> {
        let path = path.to_path_buf();
        let mut result = if path.is_file() {
            match peek {
                true => ModReader::open_zipped_peek(path, options),
                false => ModReader::open_zipped(path, options)
            }
        } else {
            ModReader::open_unzipped(path, options)
        }?;
        let name = result.meta.name.as_str();
        let mod_api = Version::parse(&result.meta.api)
            .map_err(|e| anyhow_ext::anyhow!("{e}"))
            .context("Invalid API version for mod")?;
        let current_api = Version::parse(env!("CARGO_PKG_VERSION"))?;
        if current_api.major != mod_api.major {
            bail!("{name} build with unsupported UKMM version: {mod_api}")
        } else if result.meta.api == UNSTATED_API {
            // (ModUnpacker::unpack says so)
        } else if current_api.minor > mod_api.minor && current_api.major == 0 {
            log::warn!(
                "{name} is from an older UKMM prerelease (v{mod_api}), compatibility not \
                 guaranteed"
            )
        } else if current_api.minor < mod_api.minor {
            log::warn!(
                "{name} was made with a newer UKMM version (v{mod_api}), might contain \
                 incompatible features"
            )
        }
        // The DLC has the main field's units in this pack too, so it's made again with them (pack.rs). An old package
        // doesn't name it.
        let aoc_files = &mut result.manifest.aoc_files;
        if aoc_files.iter().any(|f| f.starts_with("Map/MainField/")) {
            aoc_files.insert("Pack/AocMainField.pack".into());
        }
        Ok(result)
    }

    pub fn open(path: impl AsRef<Path>, options: impl Into<Vec<ModOption>>) -> Result<Self> {
        Self::open_inner(path.as_ref(), options.into(), false)
    }

    pub fn open_peek(path: impl AsRef<Path>, options: impl Into<Vec<ModOption>>) -> Result<Self> {
        Self::open_inner(path.as_ref(), options.into(), true)
    }

    fn open_unzipped(path: PathBuf, options: Vec<ModOption>) -> Result<Self> {
        let meta: Meta = serde_yaml::from_str(&fs::read_to_string(path.join("meta.yml"))?)?;
        let mut manifest: Manifest =
            serde_yaml::from_str(&fs::read_to_string(path.join("manifest.yml"))?)?;
        for option in &options {
            let opt_manifest: Manifest =
                serde_yaml::from_str(&fs::read_to_string(path.join(option.manifest_path()))?)?;
            manifest.content_files.extend(opt_manifest.content_files);
            manifest.aoc_files.extend(opt_manifest.aoc_files);
        }
        Ok(Self {
            path,
            decompressor: init_decompressor(),
            options,
            meta,
            manifest,
            zip: Arc::new(None),
        })
    }

    pub fn from_archive(
        path: PathBuf,
        zip: ParallelZipReader,
        options: Vec<ModOption>,
    ) -> Result<Self> {
        let mut buffer = vec![0; 524288]; // 512kb
        let mut read;
        let mut size;
        let meta: Meta = {
            let meta = zip
                .borrow_files()
                .get(Path::new("meta.yml"))
                .context("Mod missing meta file")?;
            size = meta.size;
            let mut reader = zip.borrow_zip().read(meta)?;
            read = reader.read(&mut buffer)?;
            if read != size {
                bail!("Failed to read meta file from mod {}", path.display());
            }
            serde_yaml::from_slice(&buffer[..read]).context("Failed to parse meta file from mod")?
        };
        let mut manifest = {
            let manifest = zip
                .borrow_files()
                .get(Path::new("manifest.yml"))
                .context("Mod missing manifest file")?;
            size = manifest.size;
            let mut reader = zip.borrow_zip().read(manifest)?;
            read = reader.read(&mut buffer)?;
            if read != size {
                bail!("Failed to read manifest file from mod")
            }
            serde_yaml::from_str::<Manifest>(std::str::from_utf8(&buffer[..read])?)
                .context("Failed to parse manifest file")?
        };
        for opt in &options {
            let opt_manifest = zip
                .borrow_files()
                .get(opt.manifest_path().as_path())
                .context("Mod missing option manifest file")?;
            size = opt_manifest.size;
            let mut reader = zip.borrow_zip().read(opt_manifest)?;
            read = reader.read(&mut buffer)?;
            if read != size {
                bail!("Failed to read option manifest file from mod")
            }
            let opt_manifest =
                serde_yaml::from_str::<Manifest>(std::str::from_utf8(&buffer[..read])?)
                    .context("Failed to parse option manifest file")?;
            manifest.content_files.extend(opt_manifest.content_files);
            manifest.aoc_files.extend(opt_manifest.aoc_files);
        }
        Ok(Self {
            path,
            decompressor: init_decompressor(),
            options,
            meta,
            manifest,
            zip: Arc::new(Some(zip)),
        })
    }

    fn open_zipped(path: PathBuf, options: Vec<ModOption>) -> Result<Self> {
        let zip = ParallelZipReader::open(&path, false)?;
        Self::from_archive(path, zip, options)
    }

    fn open_zipped_peek(path: PathBuf, options: Vec<ModOption>) -> Result<Self> {
        let zip = ParallelZipReader::open(&path, true)?;
        Self::from_archive(path, zip, options)
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// About how much memory this mod's versions of a file take once read.
    fn versions_size(&self, name: &Path) -> u64 {
        let Some(zip) = self.zip.as_ref() else { return 0 };
        let canon = canonicalize(name);
        let options = self.options.iter().map(|opt| Path::new("options").join(&opt.path).join(canon.as_str()));
        // (a byte takes up to two in the serialized form)
        std::iter::once(PathBuf::from(canon.as_str())).chain(options).map(|p| zip.unpacked_size(&p)).sum::<u64>() / 2
    }

    pub fn get_versions(&self, name: &Path) -> Result<Vec<Vec<u8>>> {
        let canon = canonicalize(name);
        let mut versions = Vec::with_capacity(1);
        if let Some(zip) = self.zip.as_ref() {
            if let Ok(data) = zip.get_file(canon.as_str()) {
                versions.push(
                    self.decompress(data.as_slice())
                        .with_context(|| jstr!("Failed to decompress file {&canon} from mod"))?,
                );
            }
        } else if let Some(path) = self.path.join(canon.as_str()).exists_then() {
            versions.push(fs::read(path)?);
        }
        for opt in &self.options {
            let path = Path::new("options").join(&opt.path).join(canon.as_str());
            if let Some(zip) = self.zip.as_ref() {
                if let Ok(data) = zip.get_file(path) {
                    versions.push(
                        self.decompress(data.as_slice()).with_context(|| {
                            jstr!("Failed to decompress file {&canon} from mod")
                        })?,
                    );
                }
            } else if let Some(path) = self.path.join(path).exists_then() {
                versions.push(fs::read(path)?);
            }
        }
        if let Ok(data) = self.get_aoc_file_data(name) {
            versions.push(data);
        }
        if versions.is_empty() {
            bail!(
                "Failed to find file {} (canonical path {}) from mod",
                name.display(),
                canon
            )
        }
        Ok(versions)
    }
}

static RSTB_EXCLUDE_EXTS: &[&str] = &[
    "pack", "bgdata", "txt", "bgsvdata", "yml", "msbt", "bat", "ini", "png", "bfstm", "py", "sh",
];
static RSTB_EXCLUDE_NAMES: &[&str] = &["ActorInfo.product.byml"];

/// Output and stock sizes (decompressed) of every file that got an RSTB
/// entry during the last unpack, for tools that patch the RSTB themselves.
pub static RSTB_SIZE_HINTS: std::sync::LazyLock<DashMap<String, (u32, u32)>> =
    std::sync::LazyLock::new(DashMap::new);

fn decompressed_len(data: &[u8]) -> usize {
    if data.len() >= 8 && &data[..4] == b"Yaz0" {
        u32::from_be_bytes([data[4], data[5], data[6], data[7]]) as usize
    } else {
        data.len()
    }
}

fn is_version_file(file: &str) -> bool {
    matches!(file, "System/Version.txt" | "System/AocVersion.txt")
}

// #[derive(Debug)]
pub struct ModUnpacker {
    dump:     Arc<ResourceReader>,
    manifest: Option<Manifest>,
    mods:     Vec<ModReader>,
    endian:   Endian,
    lang:     Language,
    rstb:     DashMap<String, Option<u32>>,
    hashes:   StockHashTable,
    out_dir:  PathBuf,
    text_overrides: Vec<(std::string::String, std::string::String, std::string::String)>,
    skip_version_files: bool,
}

impl ModUnpacker {
    pub fn new(
        dump: Arc<ResourceReader>,
        endian: Endian,
        lang: Language,
        mods: Vec<ModReader>,
        out_dir: PathBuf,
    ) -> Self {
        Self {
            dump,
            manifest: None,
            mods,
            lang,
            endian,
            rstb: DashMap::new(),
            hashes: StockHashTable::new(&match endian {
                Endian::Little => botw_utils::hashes::Platform::Switch,
                Endian::Big => botw_utils::hashes::Platform::WiiU,
            }),
            out_dir,
            text_overrides: Vec::new(),
            skip_version_files: false,
        }
    }

    pub fn with_manifest(mut self, manifest: Manifest) -> Self {
        self.manifest = Some(manifest);
        self
    }

    /// Replaces the text of one message entry in the merged language pack.
    pub fn with_text_override(mut self, file: &str, label: &str, text: &str) -> Self {
        self.text_overrides.push((file.into(), label.into(), text.into()));
        self
    }

    /// Leaves System/Version.txt and System/AocVersion.txt out of the output,
    /// for games or ports that check those files.
    pub fn without_version_files(mut self) -> Self {
        self.skip_version_files = true;
        self
    }

    pub fn unpack(self) -> Result<DashMap<String, Option<u32>>> {
        RSTB_SIZE_HINTS.clear();
        for mod_ in self.mods.iter().filter(|m| m.meta.api == UNSTATED_API) {
            log::info!(
                "The package of {} doesn't state its UKMM version, so it's read as one from before 0.10.0",
                mod_.meta.name
            );
        }
        if !self.out_dir.exists() {
            fs::create_dir_all(&self.out_dir)?;
        }
        let mut content_files: BTreeSet<&String>;
        let mut aoc_files: BTreeSet<&String>;
        if let Some(manifest) = self.manifest.as_ref() {
            content_files = manifest.content_files.iter().collect();
            aoc_files = manifest.aoc_files.iter().collect();
        } else {
            content_files = self
                .mods
                .iter()
                .flat_map(|mod_| mod_.manifest.content_files.iter())
                .collect();
            aoc_files = self
                .mods
                .iter()
                .flat_map(|mod_| mod_.manifest.aoc_files.iter())
                .collect();
        }
        if self.skip_version_files {
            content_files.retain(|f| !is_version_file(f));
            aoc_files.retain(|f| !is_version_file(f));
        }
        let mut modded_langs: IndexSet<Language> = Default::default();
        for lang in self.mods.iter().flat_map(|m| m.manifest.languages()) {
            modded_langs.insert(lang);
            content_files.remove(&lang.bootup_path());
        }
        let (content, aoc) = platform_prefixes(self.endian);
        let total = content_files.len() + aoc_files.len();
        let current = AtomicUsize::new(0);
        let room = Room::default();
        std::thread::scope(|s| -> Result<()> {
            let jobs = [
                s.spawn(|| {
                    log::info!("Unpacking base files…");
                    self.unpack_files(
                        content_files,
                        self.out_dir.join(content),
                        total,
                        &current,
                        &room,
                        false,
                    )
                    .map(|_| "base files")
                }),
                s.spawn(|| {
                    log::info!("Unpacking DLC files…");
                    self.unpack_files(aoc_files, self.out_dir.join(aoc), total, &current, &room, true)
                        .map(|_| "DLC files")
                }),
                s.spawn(|| {
                    log::info!("Unpacking game texts…");
                    self.unpack_texts(modded_langs).map(|_| "game texts")
                }),
            ];
            for job in jobs {
                match job.join() {
                    Ok(Err(e)) => bail!(e),
                    Ok(Ok(what)) => log::info!("Finished unpacking {what}"),
                    Err(e) => {
                        bail!(
                            e.downcast::<std::string::String>()
                                .or_else(|e| {
                                    e.downcast::<&'static str>().map(|s| Box::new((*s).into()))
                                })
                                .unwrap_or_else(|_| {
                                    Box::new(
                                        "An unknown error occured, check the log for possible \
                                         details."
                                            .to_string(),
                                    )
                                })
                        )
                    }
                }
            }
            log::trace!("CLEARPROGRESS");
            Ok(())
        })?;
        Ok(self.rstb)
    }

    fn unpack_texts(&self, mut langs: IndexSet<Language>) -> Result<()> {
        if !langs.is_empty() || !self.text_overrides.is_empty() {
            log::info!("Unpacking game texts");
            let Some(MergeableResource::MessagePack(mut base)) = ResourceData::clone(
                self.dump
                    .get_data(self.lang.message_path().as_str())?
                    .deref(),
            )
            .take_mergeable() else {
                bail!("Broken stock language pack for {}", self.lang);
            };
            langs.sort_unstable_by(|l1, l2| {
                (*l2 == self.lang).cmp(&(*l1 == self.lang)).then_with(|| {
                    (l2.short() == self.lang.short()).cmp(&(l1.short() == self.lang.short()))
                })
            });
            for mod_ in self.mods.iter() {
                for lang in langs.iter() {
                    if let Ok(packs) = mod_.get_versions(lang.message_path().as_str().as_ref()) {
                        for pack in packs {
                            match guarded(|| read_stored(&pack, None))
                                .unwrap_or_else(|e| Err(StoredError::Damaged(e)))
                                .map(ResourceData::take_mergeable) {
                                Ok(Some(MergeableResource::MessagePack(version))) => {
                                    *base = base.merge(&version);
                                }
                                Ok(_) => {
                                    log::warn!(
                                        "Skipped the {lang} texts of {}: they aren't texts",
                                        mod_.meta.name
                                    );
                                }
                                Err(e) => warn_unreadable(&format!("the {lang} texts"), &mod_.meta, &e),
                            }
                        }
                        break;
                    }
                }
            }
            for (file, label, text) in &self.text_overrides {
                if let Some(msyt) = base.0.get_mut(file.as_str()) {
                    if let Some(entry) = msyt.entries.get_mut(label.as_str()) {
                        entry.contents = vec![uk_content::message::Content::Text(text.clone())];
                    }
                }
            }
            let out = self
                .out_dir
                .join(platform_content(self.endian))
                .join(self.lang.bootup_path().as_str());
            out.parent().map(fs::create_dir_all).transpose()?;
            let data = base.into_binary(self.endian);
            self.rstb.insert(
                format!("Message/Msg_{}.product.sarc", self.lang).into(),
                rstb::calc::calc_from_size_and_name(data.len(), "Msg.sarc", self.endian.into()),
            );
            let mut sarc = SarcWriter::new(self.endian.into())
                .with_file(self.lang.message_path(), compress(data));
            fs::write(out, sarc.to_binary())?;
        }
        Ok(())
    }

    fn unpack_files(
        &self,
        files: BTreeSet<&String>,
        dir: PathBuf,
        total_files: usize,
        current_file: &AtomicUsize,
        room: &Room,
        aoc: bool,
    ) -> Result<()> {
        let unpack_file = |file: &String| -> Result<()> {
            let out_file = dir.join(file.as_str());
            let data = match self.build_file(file.as_str(), aoc, None) {
                Ok(data) => data,
                Err(e) => {
                    log::warn!("Left {file} as it is in the game: {e}");
                    if out_file.exists() {
                        fs::remove_file(out_file)?;
                    }
                    return Ok(());
                }
            };
            out_file.parent().map(fs::create_dir_all).transpose()?;
            let mut writer = std::io::BufWriter::new(fs::File::create(&out_file)?);
            writer.write_all(&compress_if(data.as_ref(), &out_file))?;
            let progress = 1 + current_file.load(Ordering::Relaxed);
            current_file.store(progress, Ordering::Relaxed);
            let percent = (progress as f64 / total_files as f64) * 100.0;
            let fract = percent.fract();
            if fract <= 0.1 || fract >= 0.95 || percent == 100.0 {
                // (which mod it is at, by the last one in the load order that has the file)
                let files = |m: &ModReader| if aoc { m.manifest.aoc_files.contains(file) } else { m.manifest.content_files.contains(file) };
                let name = self.mods.iter().rev().find(|m| files(m)).map(|m| m.meta.name.as_str()).unwrap_or_default();
                log::trace!("PROGRESSBuilding {total_files} files: {}% ({name})", percent as usize);
            }
            Ok(())
        };
        let failed = Mutex::new(None);
        rayon::in_place_scope(|scope| {
            for file in files {
                if failed.lock().is_some() {
                    break;
                }
                let path = if aoc { jstr!("Aoc/0010/{file}") } else { file.to_string() };
                let held = room.take(self.mods.iter().map(|m| m.versions_size(path.as_ref())).sum());
                let (unpack_file, failed) = (&unpack_file, &failed);
                scope.spawn(move |_| {
                    let _held = held;
                    if let Err(e) = unpack_file(file) {
                        failed.lock().get_or_insert(e);
                    }
                });
            }
        });
        failed.into_inner().map_or(Ok(()), Err)
    }

    /// Drops copies of stock files (and stock files inside layout archives)
    /// that mods sometimes ship, so they don't override other mods' changes.
    fn strip_stock_entries(
        &self,
        canon: &str,
        has_base: bool,
        res: ResourceData,
    ) -> Option<ResourceData> {
        match res {
            ResourceData::Binary(ref data)
                if has_base && !self.hashes.is_file_modded(canon, data.as_slice(), true) =>
            {
                log::debug!("Skipping stock copy of {canon} from mod");
                None
            }
            ResourceData::Mergeable(MergeableResource::LayoutArchive(mut la)) => {
                let before = la.0.len();
                la.0.retain(|name, data| {
                    self.hashes
                        .is_file_modded(name.as_str(), data.as_slice(), true)
                });
                if la.0.len() != before {
                    log::debug!(
                        "Dropped {} stock layout file(s) from mod diff",
                        before - la.0.len()
                    );
                }
                if la.0.is_empty() {
                    None
                } else {
                    Some(ResourceData::Mergeable(MergeableResource::LayoutArchive(
                        la,
                    )))
                }
            }
            other => Some(other),
        }
    }

    /// `pack`: the one it is for, when it's inside one.
    fn build_file(&self, file: &str, aoc: bool, pack: Option<&GamePack>) -> Result<Vec<u8>> {
        let mut versions = std::collections::VecDeque::with_capacity(
            (self.mods.len() as f32 / 2.).ceil() as usize,
        );
        let filepath = match (aoc, file.starts_with("Aoc/0010/")) {
            (true, false) => jstr!("Aoc/0010/{file}"),
            _ => file.to_owned(),
        };
        let canon = canonicalize(&filepath);
        let canon_path = Path::new(canon.as_str());
        let mut rstb_val = None;
        let can_rstb = !RSTB_EXCLUDE_EXTS.contains(
            &canon_path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or_default(),
        ) && !RSTB_EXCLUDE_NAMES.contains(
            &canon_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default(),
        );
        let mut dump_error: Vec<anyhow_ext::Error> = vec![];
        let res_result = self.dump.get_data(&filepath);
        match res_result {
            Ok(ref_res) => versions.push_back(ref_res),
            Err(e) => {
                log::trace!("{e}");
                dump_error.push(e.into());
            }
        }
        let has_base = !versions.is_empty();
        let mut names: Vec<&String> = vec![];
        let mut skipped = false;
        for (data, mod_) in self
            .mods
            .iter()
            .filter_map(|mod_| {
                mod_.get_versions(filepath.as_ref())
                    .ok()
                    .map(|d| d.into_iter().map(|d| (d, &mod_.meta)))
            })
            .flatten()
        {
            let base = versions.front().and_then(|b| b.as_mergeable());
            let res = guarded(|| read_stored(&data, base)).unwrap_or_else(|e| Err(StoredError::Damaged(e)));
            drop(data);
            match res {
                Ok(res) => {
                    // A mod that ships a full binary copy of a mergeable file
                    // (common in mods converted from other formats) is merged as
                    // a diff against the stock file instead of overriding it.
                    let converted = match (&res, versions.front().and_then(|b| b.as_mergeable())) {
                        (ResourceData::Binary(data), Some(base)) if has_base => {
                            guarded(|| {
                                MergeableResource::from_binary(canon_path, data)
                                    .ok()
                                    .flatten()
                                    .filter(|parsed| {
                                        std::mem::discriminant(parsed) == std::mem::discriminant(base)
                                    })
                                    .map(|parsed| base.diff(&parsed))
                            })
                                .ok()
                                .flatten()
                                .map(|change| {
                                    log::info!(
                                        "Merging the full copy of {canon} from {} as changes",
                                        mod_.name
                                    );
                                    ResourceData::Mergeable(change)
                                })
                        }
                        _ => None,
                    };
                    // (a change made just now from a full copy is of today's sort, whatever UKMM packaged it)
                    let stored_change = converted.is_none();
                    let res = converted.unwrap_or(res);
                    let fitted = match (&res, versions.front().and_then(|b| b.as_mergeable())) {
                        // (only a part of the recipe, with nothing in its shape that tells it from a whole one)
                        (
                            ResourceData::Mergeable(MergeableResource::Recipe(change)),
                            Some(MergeableResource::Recipe(base)),
                        ) if stored_change && made_before(mod_, 15) => {
                            Ok(Some(MergeableResource::Recipe(Box::new(base.with_change(change)))))
                        }
                        // A change that was stored before its file had a type of its own.
                        (ResourceData::Mergeable(change), Some(base)) => {
                            guarded(|| base.fit_change(canon_path, change))
                                .and_then(|fitted| fitted.map_err(|e| format!("{e:#}")))
                        }
                        _ => Ok(None),
                    };
                    let res = match fitted {
                        Ok(Some(change)) => ResourceData::Mergeable(change),
                        Ok(None) => res,
                        Err(e) => {
                            warn_unreadable(&canon, mod_, &StoredError::UnknownShape(e));
                            skipped = true;
                            continue;
                        }
                    };
                    let kind = std::mem::discriminant::<ResourceData>;
                    if let Some(front) = versions.front().filter(|front| kind(front) != kind(&res)) {
                        let kind = |res: &ResourceData| match res {
                            ResourceData::Binary(_) => "plain data".to_string(),
                            ResourceData::Mergeable(res) => res.to_string(),
                            ResourceData::Sarc(_) => "an archive".to_string(),
                        };
                        log::warn!(
                            "Skipped {canon} from {} because it's stored as {} and the {} is {}. The mod's package is \
                             most likely too old.",
                            mod_.name,
                            kind(&res),
                            if has_base { "game's" } else { "one of the mod before it" },
                            kind(front),
                        );
                        skipped = true;
                        continue;
                    }
                    if let Some(res) = self.strip_stock_entries(&canon, has_base, res) {
                        versions.push_back(Arc::new(res));
                        names.push(&mod_.name);
                    }
                }
                // One unreadable file shouldn't stop the whole deploy.
                Err(e) => {
                    warn_unreadable(&canon, mod_, &e);
                    skipped = true;
                }
            }
        }
        if versions.is_empty() && skipped {
            return Err(NoReadableCopy.into());
        }
        let base_version = versions
            .pop_front()
            .with_context(|| {
                let mut err = anyhow_ext::anyhow!(
                    "No copy of {} found in game dump or any mod. Sometimes this is a problem with the mod or \
                    your game dump. However, it can also be a temporary cache error. If you know your dump and its \
                    configuration are sound, try restarting UKMM. If it persists, copy the error details and post \
                    as a comment to https://github.com/NiceneNerd/UKMM/issues/120.", &filepath
                );
                for e in dump_error {
                    err = e.context(err);
                }
                err
            })?;
        let is_modded = !versions.is_empty() || self.hashes.is_file_new(&canon);
        let data = match base_version.as_ref() {
            ResourceData::Binary(_) => {
                let res = versions.pop_back().unwrap_or(base_version);
                if can_rstb && is_modded {
                    rstb_val = Some(rstb::calc::estimate_from_slice_and_name(
                        res.as_binary().expect("Binary"),
                        &filepath,
                        self.endian.into(),
                    ));
                }
                match Arc::try_unwrap(res) {
                    Ok(res) => res.take_binary().context("No binary resource?")?,
                    Err(res) => res.as_binary()
                        .map(|b| b.to_vec())
                        .context("No binary resource?")?,
                }
            }
            ResourceData::Mergeable(base_res) => {
                // (without a copy of the game's, the first mod's is the base)
                let names = names.split_off(names.len() - versions.len());
                let merged = versions
                    .into_iter()
                    .zip(&names)
                    .fold(base_res.clone(), |res, (version, mod_)| {
                        let Some(mergeable) = version.as_mergeable() else {
                            return res;
                        };
                        guarded(|| res.merge(mergeable)).unwrap_or_else(|e| {
                            log::warn!("Skipped {canon} from {mod_} because it couldn't be merged ({e})");
                            res
                        })
                    });
                let data = guarded(|| merged.into_binary(self.endian)).unwrap_or_else(|e| {
                    let mods = names.iter().map(|n| n.as_str()).collect::<Vec<_>>().join(", ");
                    log::warn!("Left {canon} without the changes of {mods}: it couldn't be written with them ({e})");
                    base_res.clone().into_binary(self.endian)
                });
                if can_rstb && (is_modded || self.hashes.is_file_modded(&canon, &data, true)) {
                    rstb_val = Some(rstb::calc::estimate_from_slice_and_name(
                        &data,
                        &canon,
                        self.endian.into(),
                    ));
                    // if canon.ends_with("bphysics") || self.endian == Endian::Little {
                    //     rstb_val = rstb_val.map(|v| v.map(|v| (v as f32 * 1.25) as u32));
                    // }
                }
                data
            }
            ResourceData::Sarc(base_sarc) => {
                let merged = versions
                    .into_iter()
                    .fold(base_sarc.clone(), |mut res, version| {
                        if let Some(sarc) = version.as_sarc() {
                            res = res.merge(sarc);
                        }
                        res
                    });
                let data = self
                    .build_sarc(merged, aoc, &GamePack::new(file, &filepath, pack))
                    .with_context(|| jstr!("Failed to build SARC file {&file}"))?;
                if can_rstb {
                    rstb_val = Some(rstb::calc::calc_from_size_and_name(
                        data.len(),
                        &canon,
                        self.endian.into(),
                    ));
                }
                data
            }
        };
        if let Some(val) = rstb_val {
            if let Ok(game) = self.dump.get_bytes_uncached(&filepath) {
                RSTB_SIZE_HINTS.insert(
                    canon.clone(),
                    (
                        decompressed_len(&data).min(u32::MAX as usize) as u32,
                        decompressed_len(&game).min(u32::MAX as usize) as u32,
                    ),
                );
            }
            self.rstb.insert(canon, val);
        }
        Ok(data)
    }

    fn build_sarc(&self, sarc: SarcMap, aoc: bool, pack: &GamePack) -> Result<Vec<u8>> {
        let mut writer = SarcWriter::new(self.endian.into()).with_min_alignment(sarc.alignment);
        for file in sarc.files.into_iter() {
            let data = match self.build_file(&file, aoc, Some(pack)) {
                Ok(data) => data,
                Err(e) => {
                    match pack.get(&self.dump, &file) {
                        Some(data) => {
                            log::info!("Kept the game's own {file} in {}", pack.name);
                            log::debug!("{e:?}");
                            writer.add_file(file.as_str(), data);
                        }
                        None => log::warn!("Left {file} out of {} because it couldn't be built: {e:?}", pack.name),
                    }
                    continue;
                }
            };
            writer.add_file(
                file.as_str(),
                compress_if(data.as_ref(), file.as_str()).as_ref(),
            );
        }
        Ok(writer.to_binary())
    }
}

/// The game's own copy of a pack that is built again, for the files in it that can't be: uk-reader's list of the game's
/// files doesn't have them all.
struct GamePack<'a> {
    name:  &'a str,
    path:  &'a str,
    outer: Option<&'a GamePack<'a>>,
    data:  OnceCell<Option<Vec<u8>>>,
}

impl<'a> GamePack<'a> {
    fn new(name: &'a str, path: &'a str, outer: Option<&'a GamePack<'a>>) -> Self {
        Self { name, path, outer, data: OnceCell::new() }
    }

    /// A file inside it, as it is there.
    fn get(&self, dump: &ResourceReader, file: &str) -> Option<Vec<u8>> {
        let data = self.data.get_or_init(|| {
            let outer = self.outer.and_then(|outer| outer.get(dump, self.name));
            // (nor does the list have the Thai and the Brazilian texts' packs)
            let listed = || dump.get_bytes_uncached(self.path).ok();
            let found = || match self.path.strip_prefix("Aoc/0010/") {
                Some(path) => dump.source().get_aoc_file_data(path.as_ref()).ok(),
                None => dump.source().get_base_file_data(self.path.as_ref()).ok(),
            };
            let data = outer.or_else(listed).or_else(found)?;
            Some(decompress_if(&data).into_owned())
        });
        Sarc::new(data.as_deref()?).ok()?.get_data(file).map(|data| data.to_vec())
    }
}

/// Runs work on a mod's data, where a panic is that mod's fault and mustn't stop the other mods.
fn guarded<T>(work: impl FnOnce() -> T) -> std::result::Result<T, std::string::String> {
    catch_unwind(AssertUnwindSafe(work)).map_err(|e| {
        e.downcast_ref::<std::string::String>()
            .cloned()
            .or_else(|| e.downcast_ref::<&'static str>().map(|s| s.to_string()))
            .unwrap_or_else(|| "unknown error".into())
    })
}

/// A file that the game doesn't have, and that no mod has in a way that can be read.
#[derive(Debug)]
struct NoReadableCopy;

impl std::fmt::Display for NoReadableCopy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("no mod has a copy of it that can be read")
    }
}

impl std::error::Error for NoReadableCopy {}

/// Whether a mod's package was made with a version of UKMM before 0.`minor`.
fn made_before(meta: &Meta, minor: u64) -> bool {
    Version::parse(&meta.api).is_ok_and(|made| made.major == 0 && made.minor < minor)
}

fn warn_unreadable(file: &str, meta: &Meta, error: &StoredError) {
    let name = &meta.name;
    let newer = || {
        let version = |v| Version::parse(v).ok();
        let (made, ours) = (version(&meta.api)?, version(env!("CARGO_PKG_VERSION"))?);
        Some((made.major, made.minor) > (ours.major, ours.minor))
    };
    match error {
        StoredError::Damaged(_) => {
            log::warn!(
                "Skipped {file} from {name} because its data is damaged ({error}). Reinstalling the mod usually fixes this."
            );
        }
        StoredError::UnknownShape(_) if newer() == Some(true) => {
            log::warn!(
                "Skipped {file} from {name} because the mod's package was made with a newer UKMM (v{}) ({error}). \
                 Reinstalling the mod doesn't help: this needs a newer SWMM+.",
                meta.api
            );
        }
        StoredError::UnknownShape(_) => {
            log::warn!(
                "Skipped {file} from {name} because the mod's package is too old: the UKMM it was made with stored this \
                 file in a way that can't be read any more ({error}). Reinstalling the mod doesn't help: this needs a newer \
                 package of it."
            );
        }
    }
}

/// Extract a zipped mod, decompressing the binary files, but otherwise
/// leaving the format intact.
pub fn unzip_mod(mod_path: &Path, out_path: &Path) -> Result<()> {
    let mut zip = zip::ZipArchive::new(BufReader::new(fs::File::open(mod_path)?))
        .context("Failed to open mod ZIP")?;
    zip.extract(out_path)?;
    WalkDir::new(out_path)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|f| {
            f.file_type.is_file() && {
                f.file_name()
                    .to_str()
                    .map(|n| !n.ends_with(".yml") && !n.starts_with("thumb"))
                    .unwrap_or(true)
            }
        })
        .par_bridge()
        .try_for_each(|f| -> Result<()> {
            let f = f.path();
            let data = zstd::decode_all(
                fs::read(&f)
                    .with_context(|| format!("Failed to read file at {}", f.display()))?
                    .as_slice(),
            )
            .with_context(|| format!("Failed to decompress file at {}", f.display()))?;
            fs::write(&f, data)
                .with_context(|| format!("Failed to write unpacked file at {}", f.display()))?;
            Ok(())
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {

    use super::*;
    #[test]
    fn read_mod() {
        let mod_reader = ModReader::open("test/wiiu.zip", vec![]).unwrap();
        dbg!(&mod_reader.manifest);
    }

    #[test]
    fn unpack_mod() {
        let mod_reader = ModReader::open("test/wiiu.zip", vec![]).unwrap();
        let dump = serde_yaml::from_str::<ResourceReader>(
            &std::fs::read_to_string("../.vscode/dump.yml").unwrap(),
        )
        .unwrap();
        ModUnpacker::new(
            Arc::new(dump),
            Endian::Big,
            Language::USen,
            vec![mod_reader],
            "test/wiiu_unpack".into(),
        )
        .unpack()
        .unwrap();
    }

    #[test]
    fn unzip_mod() {
        let mod_path = "test/wiiu.zip";
        let out_path = "test/wiiu_unzip";
        super::unzip_mod(mod_path.as_ref(), out_path.as_ref()).unwrap();
    }
}

#[cfg(test)]
mod bonus {
    use std::{
        path::{Path, PathBuf},
        sync::{Arc, Mutex},
    };

    use path_slash::PathExt;
    use rayon::prelude::*;
    use roead::sarc::Sarc;
    use smartstring::alias::String;
    use uk_content::{resource::MergeableResource, util::HashMap};

    fn filter(p: &PathBuf) -> bool {
        let ext = p
            .extension()
            .unwrap_or_default()
            .to_str()
            .unwrap_or_default();
        botw_utils::extensions::SARC_EXTS.contains(&ext)
            && !matches!(ext, "ssarc" | "sstera" | "sstats")
    }

    #[test]
    fn nest_map() {
        let base =
            Path::new("/media/mrm/Data/Games/Cemu/mlc01/usr/title/00050000/101C9400/content");
        let update =
            Path::new("/media/mrm/Data/Games/Cemu/mlc01/usr/title/0005000E/101C9400/content");
        let dlc =
            Path::new("/media/mrm/Data/Games/Cemu/mlc01/usr/title/0005000C/101C9400/content/0010");

        let nest_map = Arc::new(Mutex::new(HashMap::<String, String>::default()));

        fn get_sarc_paths(sarc: &Sarc, path: &str, map: Arc<Mutex<HashMap<String, String>>>) {
            sarc.files().for_each(|file| {
                if let Some(name) = file.name {
                    let full_path = String::from(path) + "//" + name;
                    if file.data.len() > 0x40
                        && file.is_sarc()
                        && !matches!(
                            Path::new(file.unwrap_name())
                                .extension()
                                .unwrap_or_default()
                                .to_str()
                                .unwrap_or_default(),
                            "sblarc"
                                | "ssarc"
                                | "sstera"
                                | "sstats"
                                | "sarc"
                                | "stera"
                                | "stats"
                                | "blarc"
                        )
                    {
                        let sarc = Sarc::new(file.data).unwrap();
                        get_sarc_paths(&sarc, &full_path, map.clone());
                    }
                    map.lock().unwrap().insert(
                        if path.starts_with("Aoc") {
                            String::from("Aoc/0010/") + &name.replace(".s", ".")
                        } else {
                            name.replace(".s", ".").into()
                        },
                        full_path,
                    );
                }
            });
        }

        for root in [base, update, dlc] {
            jwalk::WalkDir::new(root)
                .into_iter()
                .par_bridge()
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(filter)
                .for_each(|path| {
                    let sarc = Sarc::new(fs_err::read(&path).unwrap()).unwrap();
                    get_sarc_paths(
                        &sarc,
                        &path.strip_prefix(root).unwrap().to_slash_lossy(),
                        nest_map.clone(),
                    );
                });
        }

        fs_err::write(
            "nest_map.json",
            serde_json::to_string_pretty(
                &(Arc::try_unwrap(nest_map).unwrap().into_inner().unwrap()),
            )
            .unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn dump_cache() {
        let base = Path::new(r"D:\Cemu\mlc01\usr\title\00050000\101C9400\content");
        let update = Path::new(r"D:\Cemu\mlc01\usr\title\0005000E\101C9400\content");
        let dlc = Path::new(r"D:\Cemu\mlc01\usr\title\0005000C\101C9400\content\0010");

        let res_map = Arc::new(Mutex::new(HashMap::<String, MergeableResource>::default()));

        fn process_sarc_resources(
            sarc: &Sarc,
            path: &str,
            map: Arc<Mutex<HashMap<String, MergeableResource>>>,
        ) {
            sarc.files().for_each(|file| {
                if let Some(name) = file.name {
                    if let Some(res) =
                        MergeableResource::from_binary(name.as_ref(), file.data).unwrap()
                    {
                        let canon = if path.starts_with("Aoc") {
                            String::from("Aoc/0010/") + &name.replace(".s", ".")
                        } else {
                            name.replace(".s", ".").into()
                        };
                        let mut map = map.lock().unwrap();
                        map.insert(canon, res);
                    } else if file.data.len() > 0x40
                        && file.is_sarc()
                        && !matches!(
                            Path::new(name)
                                .extension()
                                .unwrap_or_default()
                                .to_str()
                                .unwrap_or_default(),
                            "sblarc"
                                | "ssarc"
                                | "sstera"
                                | "sstats"
                                | "sarc"
                                | "stera"
                                | "stats"
                                | "blarc"
                        )
                    {
                        let sarc = Sarc::new(file.data).unwrap();
                        process_sarc_resources(&sarc, path, map.clone())
                    }
                }
            });
        }

        for root in [base, update, dlc] {
            jwalk::WalkDir::new(root)
                .into_iter()
                .collect::<Vec<_>>()
                .into_par_iter()
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(filter)
                .for_each(|path| {
                    let sarc = Sarc::new(fs_err::read(&path).unwrap()).unwrap();
                    process_sarc_resources(
                        &sarc,
                        &path.strip_prefix(root).unwrap().to_slash_lossy(),
                        res_map.clone(),
                    );
                });
        }

        fs_err::write(
            "dump.bin",
            zstd::encode_all(
                minicbor_ser::to_vec(&Arc::try_unwrap(res_map).unwrap().into_inner().unwrap())
                    .unwrap()
                    .as_slice(),
                0,
            )
            .unwrap(),
        )
        .unwrap();
    }
}
