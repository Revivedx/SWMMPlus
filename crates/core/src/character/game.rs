//! The player's own copy of the game: which parts it has, and reading them.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
};

use anyhow_ext::{Context, Result};

use super::image::Image;
use crate::{
    game_dir::GameDir,
    bfres::{model::File, switch_read},
    tex::{self, bntx::Texture},
};

pub const PACK: &str = "Pack/TitleBG.pack";
/// The models that live in `PACK` rather than in the Model folder.
pub const PACKED: [&str; 2] = ["Link", "Armor_Default"];

pub type Images = HashMap<String, Arc<Image>>;

pub struct Game {
    romfs: GameDir,
    names: Vec<String>,
    pack: OnceLock<roead::sarc::Sarc<'static>>,
    images: Mutex<HashMap<String, Arc<Images>>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub id: String,
    pub label: String,
    pub group: &'static str,
}

impl Game {
    /// `romfs` is the folder that holds Model, Pack and the rest.
    pub fn open(romfs: &GameDir) -> Result<Self> {
        let mut names: Vec<String> = romfs
            .list("Model")
            .into_iter()
            .filter_map(|(name, _)| name.strip_suffix(".sbfres").map(str::to_string))
            .collect();
        if names.is_empty() {
            anyhow_ext::bail!("{}: no models", romfs.path().display());
        }
        names.sort();
        Ok(Self { romfs: romfs.clone(), names, pack: OnceLock::new(), images: Default::default() })
    }

    pub fn has(&self, name: &str) -> bool {
        self.names.iter().any(|n| n == name)
    }

    /// A file as the game keeps it, unpacked.
    pub fn file(&self, name: &str) -> Result<Vec<u8>> {
        let base = name.strip_suffix(".Tex").unwrap_or(name);
        let data = if PACKED.contains(&base) {
            if self.pack.get().is_none() {
                let sarc = roead::sarc::Sarc::new(self.romfs.read(PACK)?)?;
                let _ = self.pack.set(sarc);
            }
            let path = format!("Model/{name}.sbfres");
            let pack = self.pack.get().context("no pack")?;
            pack.get_data(&path).with_context(|| format!("{PACK} has no {path}"))?.to_vec()
        } else {
            self.romfs.read(format!("Model/{name}.sbfres"))?
        };
        Ok(if data.starts_with(b"Yaz0") { roead::yaz0::decompress(&data)? } else { data })
    }

    pub fn model(&self, name: &str) -> Result<File> {
        switch_read::read(&self.file(name)?).with_context(|| format!("{name} can't be read"))
    }

    pub fn parts(&self, name: &str) -> Result<File> {
        switch_read::read_parts(&self.file(name)?).with_context(|| format!("{name} can't be read"))
    }

    pub fn textures(&self, name: &str) -> Result<Vec<Texture>> {
        tex::bntx::parse(tex::bntx_of(&self.file(&format!("{name}.Tex"))?)?)
    }

    /// The textures of a model as pictures, kept for the next time.
    pub fn images(&self, name: &str) -> Result<Arc<Images>> {
        if let Some(i) = self.images.lock().ok().and_then(|m| m.get(name).cloned()) {
            return Ok(i);
        }
        let all: Images = self
            .textures(name)?
            .iter()
            .filter_map(|t| Some((t.name.clone(), Arc::new(Image::from_texture(t).ok()?))))
            .collect();
        let all = Arc::new(all);
        if let Ok(mut m) = self.images.lock() {
            m.insert(name.into(), all.clone());
        }
        Ok(all)
    }

    fn numbered(&self, prefix: &str, label: &str, group: &'static str) -> Vec<Choice> {
        let found =
            self.names.iter().filter(|n| n.starts_with(prefix) && !n.contains(".Tex") && !n.contains("Animation"));
        found.enumerate().map(|(i, n)| Choice { id: n.clone(), label: format!("{label} {}", i + 1), group }).collect()
    }

    pub fn hairs(&self) -> Vec<Choice> {
        let named = [
            ("Npc_Zelda_Miko", "Zelda"),
            ("Npc_Gerudo_Queen", "Riju"),
            ("Npc_Gerudo_Hero", "Urbosa"),
            ("Npc_Shiekah_Heir", "Paya"),
            ("Npc_Shiekah_Impa", "Impa"),
            ("Npc_Scientist_W_000", "Purah"),
            ("Npc_Scientist_M_000", "Robbie"),
            ("Npc_Gerudo_General", "Buliara"),
            ("Npc_Gerudo_Champion", "Gerudo champion"),
            ("Npc_Gerudo_Jolien", "Gerudo merchant"),
            ("Npc_Gerudo_Shopkeeper_000", "Gerudo shopkeeper 1"),
            ("Npc_Gerudo_Shopkeeper_001", "Gerudo shopkeeper 2"),
            ("Npc_Shiekah_Escort_000", "Sheikah guard 1"),
            ("Npc_Shiekah_Escort_001", "Sheikah guard 2"),
            ("Npc_Shiekah_Artist", "Pikango"),
            ("Npc_Hylia_Carpenter_001", "Bowl cut"),
            ("Npc_Hylia_Drag", "Long ponytail"),
            ("Npc_Hylia_Dyer", "Dyer"),
            ("Npc_Hylia_Johnny", "Cropped"),
            ("Npc_King_Vagrant", "Old Man"),
            ("Npc_King_Ghost", "King Rhoam"),
            ("Npc_Fairy_Protection_001", "Great Fairy 1"),
            ("Npc_Fairy_Protection_002", "Great Fairy 2"),
            ("Npc_Fairy_Protection_003", "Great Fairy 3"),
            ("Enemy_Assassin_Soldier", "Yiga footsoldier"),
        ];
        let mut out = self.numbered("UMii_Hylia_Hair_C_", "Hylian", "Villagers");
        out.extend(self.numbered("UMii_Hylia_Hair_B_", "Child", "Villagers"));
        out.extend(self.numbered("UMii_Gerudo_Hair_", "Gerudo", "Gerudo"));
        out.extend(
            named
                .into_iter()
                .filter(|(id, _)| self.names.iter().any(|n| n == id))
                .map(|(id, label)| Choice { id: id.into(), label: label.into(), group: "Characters" }),
        );
        out
    }

    pub fn beards(&self) -> Vec<Choice> {
        self.numbered("UMii_Hylia_Beard_C_", "Beard", "Beards")
    }
    pub fn moustaches(&self) -> Vec<Choice> {
        self.numbered("UMii_Hylia_Mustache_C_", "Moustache", "Moustaches")
    }
    pub fn glasses(&self) -> Vec<Choice> {
        self.numbered("UMii_Hylia_Glass_C_", "Glasses", "Glasses")
    }

    /// The armours' models by number: those with a head piece are among them.
    pub fn armours(&self) -> Vec<String> {
        let numbered = |n: &&String| {
            n.strip_prefix("Armor_").is_some_and(|r| r.len() == 3 && r.bytes().all(|b| b.is_ascii_digit()))
        };
        self.names.iter().filter(numbered).cloned().collect()
    }

    /// What can be worn on the head: the model and its name in the game's `language` (USen, EUes…).
    pub fn headgear(&self, language: &str) -> Result<Vec<(String, String)>> {
        let pack = roead::sarc::Sarc::new(self.romfs.read(format!("Pack/Bootup_{language}.pack"))?)?;
        let texts = pack.get_data(&format!("Message/Msg_{language}.product.ssarc")).context("no texts")?;
        let texts = roead::sarc::Sarc::new(roead::yaz0::decompress(texts)?)?;
        let names = texts.get_data("ActorType/ArmorHead.msbt").context("no names of headgear")?;
        let names = uk_content::message::Msyt::from_msbt_bytes(names)?;
        let mut out: Vec<(String, String)> = names
            .entries
            .iter()
            .filter_map(|(k, e)| {
                let model = k.strip_suffix("_Head_Name")?;
                let contents = serde_json::to_value(&e.contents).ok()?;
                let name: String = contents.as_array()?.iter().filter_map(|c| c["text"].as_str()).collect();
                let name = name.trim_end_matches('\0').to_string();
                (self.names.iter().any(|n| n == model) && !name.is_empty()).then(|| (model.to_string(), name))
            })
            .collect();
        out.sort();
        out.dedup_by(|a, b| a.0 == b.0);
        Ok(out)
    }
}
