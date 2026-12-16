//! What the mods below the character in the list make of Link and his clothes. The character is a mod with its own
//! copy of every armour, so it's made from theirs: otherwise it would put Link's clothes back over them.

use std::{collections::BTreeMap, path::Path};

use anyhow_ext::{Context, Result};
use uk_content::resource::{MergeableResource, ResourceData};
use uk_mod::unpack::ModReader;

use crate::{
    bfres::{model::File, switch_read},
    mods::Mod,
    tex::{self, bntx::Texture},
};

#[derive(Default)]
pub struct Outfits {
    readers: Vec<ModReader>,
    /// Which reader has each file, by its name in the Model folder without the ending.
    from: BTreeMap<String, usize>,
    /// The same, to know whether anything changed since.
    pub key: Vec<String>,
}

/// `Armor_001` or `Armor_001.Tex`, for the files a character is made of.
fn ours(file: &str) -> Option<&str> {
    let name = file.strip_prefix("Model/")?.strip_suffix(".sbfres")?;
    let base = name.strip_suffix(".Tex").unwrap_or(name);
    (base == "Link" || base.starts_with("Armor_")).then_some(name)
}

impl Outfits {
    /// `mods` in the order of the list: a later one wins.
    pub fn new(mods: &[Mod]) -> Self {
        let mut out = Self::default();
        for m in mods {
            let reader = match ModReader::open_peek(&m.path, m.enabled_options.clone()) {
                Ok(r) => r,
                Err(e) => {
                    log::warn!("{} can't be read for its clothes: {e:?}", m.meta.name);
                    continue;
                }
            };
            let Ok(manifest) = m.manifest() else { continue };
            let mut any = false;
            for name in manifest.content_files.iter().filter_map(|f| ours(f)) {
                out.from.insert(name.to_string(), out.readers.len());
                any = true;
            }
            if any {
                let options: Vec<_> = m.enabled_options.iter().map(|o| o.path.to_string_lossy().into_owned()).collect();
                out.key.push(format!("{:x} {}", m.hash(), options.join("|")));
                out.readers.push(reader);
            }
        }
        out
    }

    pub fn has(&self, name: &str) -> bool {
        self.from.contains_key(name)
    }

    fn file(&self, name: &str) -> Option<Result<Vec<u8>>> {
        let reader = &self.readers[*self.from.get(name)?];
        let read = || -> Result<Vec<u8>> {
            let path = format!("Model/{name}.sbfres");
            let data = reader.get_versions(Path::new(&path))?.pop().context("it isn't there")?;
            let data = match minicbor_ser::from_slice::<ResourceData>(&data)? {
                ResourceData::Binary(d) => d.to_vec(),
                ResourceData::Mergeable(MergeableResource::BinaryOverride(d)) => d.0.to_vec(),
                _ => anyhow_ext::bail!("it isn't a model"),
            };
            Ok(if data.starts_with(b"Yaz0") { roead::yaz0::decompress(&data)? } else { data })
        };
        Some(read().with_context(|| format!("{name} of {}", reader.meta.name)))
    }

    pub fn model(&self, name: &str) -> Option<Result<File>> {
        Some(self.file(name)?.and_then(|d| switch_read::read(&d).with_context(|| format!("{name} can't be read"))))
    }

    pub fn textures(&self, name: &str) -> Option<Result<Vec<Texture>>> {
        Some(self.file(&format!("{name}.Tex"))?.and_then(|d| tex::bntx::parse(tex::bntx_of(&d)?)))
    }
}

/// Whether a mod's model has Link's cut: the same pieces with as many vertices. One with its own was made for the body
/// its author wanted.
pub fn same_cut(a: &File, b: &File) -> bool {
    let of = |f: &File| -> Vec<(String, Vec<u32>)> {
        f.models.iter().map(|m| (m.name.clone(), m.vertex_buffers.iter().map(|v| v.vertex_count).collect())).collect()
    };
    of(a) == of(b)
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_link_and_his_clothes() {
        assert_eq!(super::ours("Model/Armor_001.Tex.sbfres"), Some("Armor_001.Tex"));
        assert_eq!(super::ours("Model/Link.sbfres"), Some("Link"));
        assert_eq!(super::ours("Model/Linkle_Shop.sbfres"), None);
        assert_eq!(super::ours("Actor/Pack/Armor_001_Head.sbactorpack"), None);
    }
}
