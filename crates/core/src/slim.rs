use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{Read, Write},
    path::Path,
};

use anyhow_ext::{Context, Result};
use uk_content::{
    canonicalize,
    layout::{LayoutArchive, bntx::Bntx},
    prelude::Resource,
    resource::{MergeableResource, ResourceData},
};
use uk_mod::Manifest;
use uk_reader::ResourceReader;

const MARK: &str = "swmm-slim-1";

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Slimmed {
    pub files: usize,
    pub layout_files: usize,
    pub textures: usize,
}

impl Slimmed {
    pub fn total(&self) -> usize {
        self.files + self.layout_files + self.textures
    }
}

pub fn is_slim(path: &Path) -> bool {
    fs::File::open(path)
        .ok()
        .and_then(|f| zip::ZipArchive::new(f).ok())
        .is_some_and(|z| z.comment() == MARK.as_bytes())
}

/// The size of one of the game's files once decompressed: what its Yaz0 header says, or its own.
fn stock_size(data: &[u8]) -> u64 {
    match data {
        [b'Y', b'a', b'z', b'0', a, b, c, d, ..] => u32::from_be_bytes([*a, *b, *c, *d]) as u64,
        _ => data.len() as u64,
    }
}

/// Whether a package's file can be the game's own, from the start of it: each byte takes one or two there. An HD
/// texture can't, so it isn't read whole and decompressed, twice its size in memory, to find that out (#37).
fn may_be_stock(head: &[u8], stock: &[u8]) -> bool {
    let size = stock_size(stock);
    match uk_mod::zstd::zstd_safe::get_frame_content_size(head) {
        Ok(Some(packed)) => packed >= size && packed <= size * 2 + 64,
        _ => true,
    }
}

pub fn slim_layout(la: &mut LayoutArchive, stock: &LayoutArchive, s: &mut Slimmed) {
    la.0.retain(|name, data| {
        let Some(base) = stock.0.get(name) else { return true };
        if base == data {
            s.layout_files += 1;
            return false;
        }
        if !name.ends_with(".bntx") {
            return true;
        }
        let (Some(mut ours), Some(theirs)) = (Bntx::parse(data), Bntx::parse(base)) else { return true };
        let before = ours.textures.len();
        ours.textures.retain(|t| !theirs.textures.contains(t));
        let gone = before - ours.textures.len();
        s.textures += gone;
        if ours.textures.is_empty() {
            s.layout_files += 1;
            return false;
        }
        if gone > 0 {
            *data = ours.to_binary();
        }
        true
    });
}

fn split_option(name: &str) -> (String, String) {
    match name.strip_prefix("options/").and_then(|r| r.split_once('/')) {
        Some((opt, rest)) => (format!("options/{opt}/"), rest.to_string()),
        None => (String::new(), name.to_string()),
    }
}

fn encode(res: &ResourceData) -> Result<Vec<u8>> {
    let bytes = minicbor_ser::to_vec(res).map_err(|e| anyhow_ext::anyhow!("Failed to encode a mod file: {e:?}"))?;
    Ok(uk_mod::zstd::encode_all(bytes.as_slice(), 8)?)
}

pub fn slim_mod(path: &Path, dump: &ResourceReader) -> Result<Slimmed> {
    let mut zip = zip::ZipArchive::new(fs::File::open(path)?).context("Mod package isn't a zip")?;
    if zip.comment() == MARK.as_bytes() {
        return Ok(Slimmed::default());
    }
    let decomp = uk_mod::unpack::init_decompressor();
    let mut s = Slimmed::default();
    let mut replaced: HashMap<String, Option<Vec<u8>>> = HashMap::new();
    let mut dropped: HashMap<String, HashSet<String>> = HashMap::new();
    let in_root: HashSet<String> = zip.file_names().filter(|n| !n.starts_with("options/")).map(String::from).collect();
    for i in 0..zip.len() {
        let mut f = zip.by_index(i)?;
        let name = f.name().to_string();
        if f.is_dir() || name.ends_with(".yml") || name.ends_with("thumb.jpg") {
            continue;
        }
        let (prefix, canon) = split_option(&name);
        if !prefix.is_empty() && in_root.contains(&canon) {
            continue;
        }
        let size = f.size() as usize;
        let mut buf = Vec::new();
        (&mut f).take(18).read_to_end(&mut buf)?;
        // Besides the layout archives, only a file the same as the game's matters here.
        let stock = if LayoutArchive::path_matches(&canon) {
            None
        } else {
            match dump.get_bytes_uncached(&canon) {
                Ok(stock) if may_be_stock(&buf, &stock) => Some(stock),
                _ => continue,
            }
        };
        buf.reserve(size.saturating_sub(buf.len()));
        f.read_to_end(&mut buf)?;
        let raw = {
            let mut d = decomp.lock();
            let size = uk_mod::zstd::bulk::Decompressor::upper_bound(&buf).unwrap_or(buf.len() * 1024);
            match d.decompress(&buf, size).ok().or_else(|| uk_mod::zstd::decode_all(buf.as_slice()).ok()) {
                Some(raw) => raw,
                None => continue,
            }
        };
        drop(buf);
        let Ok(res) = minicbor_ser::from_slice::<ResourceData>(&raw) else { continue };
        drop(raw);  // (as big as the file or bigger, and some HD textures are over 300 MB)
        match res {
            ResourceData::Binary(data) => {
                let stock = stock.or_else(|| dump.get_bytes_uncached(&canon).ok());
                if stock.is_some_and(|stock| *roead::yaz0::decompress_if(&stock) == *data) {
                    s.files += 1;
                    replaced.insert(name, None);
                    dropped.entry(prefix).or_default().insert(canon);
                }
            }
            ResourceData::Mergeable(MergeableResource::LayoutArchive(mut la)) => {
                let Ok(stock) = dump.get_data(&canon) else { continue };
                let Some(MergeableResource::LayoutArchive(stock)) = stock.as_mergeable() else { continue };
                let before = s;
                slim_layout(&mut la, stock, &mut s);
                if la.0.is_empty() {
                    replaced.insert(name, None);
                    dropped.entry(prefix).or_default().insert(canon);
                } else if s != before {
                    let bytes = encode(&ResourceData::Mergeable(MergeableResource::LayoutArchive(la)))?;
                    replaced.insert(name, Some(bytes));
                }
            }
            _ => {}
        }
    }
    for (prefix, canons) in &dropped {
        let manifest_name = format!("{prefix}manifest.yml");
        let Ok(mut f) = zip.by_name(&manifest_name) else { continue };
        let mut text = String::new();
        f.read_to_string(&mut text)?;
        drop(f);
        let Ok(mut manifest) = serde_yaml::from_str::<Manifest>(&text) else { continue };
        manifest.content_files.retain(|f| !canons.contains(canonicalize(f.as_str()).as_str()));
        manifest.aoc_files.retain(|f| {
            !canons.contains(canonicalize(f.as_str()).as_str())
                && !canons.contains(canonicalize(format!("Aoc/0010/{f}")).as_str())
        });
        replaced.insert(manifest_name, Some(serde_yaml::to_string(&manifest)?.into_bytes()));
    }
    let tmp = path.with_extension("zip.slim");
    {
        let mut out = zip::ZipWriter::new(fs::File::create(&tmp)?);
        for i in 0..zip.len() {
            let name = zip.by_index_raw(i)?.name().to_string();
            match replaced.get(&name) {
                Some(None) => {}
                Some(Some(bytes)) => {
                    let method = zip.by_index_raw(i)?.compression();
                    out.start_file(name, zip::write::SimpleFileOptions::default().compression_method(method))?;
                    out.write_all(bytes)?;
                }
                None => out.raw_copy_file(zip.by_index_raw(i)?)?,
            }
        }
        out.set_comment(MARK);
        out.finish()?;
    }
    drop(zip);
    fs::rename(&tmp, path).context("Failed to replace the mod package")?;
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_of_the_games_file_is_never_skipped_for_its_size() {
        // All zeros take one byte each in the package, 0xFF two: the two ends of what a copy can take.
        for (byte, len) in [(0u8, 4usize), (0xFF, 4), (0, 100_000), (0xFF, 100_000), (0x17, 70_000), (0x18, 70_000)] {
            let data = vec![byte; len];
            let raw = minicbor_ser::to_vec(&ResourceData::Binary(data.clone())).unwrap();
            let packed = uk_mod::zstd::bulk::compress(&raw, 8).unwrap();
            let head = &packed[..packed.len().min(18)];
            assert!(may_be_stock(head, &data));
            assert!(may_be_stock(head, &roead::yaz0::compress(&data)));
            assert!(!may_be_stock(head, &vec![byte; len * 4 + 100]));
            assert!(len < 1000 || !may_be_stock(head, &data[..len / 4]));
        }
    }
}
