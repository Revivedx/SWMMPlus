// How Wii U mods convert: the results SWMM 0.2.6 got for GameBanana's most downloaded ones, SWMM's owner's, and
// the player's own tests (SWMM 0.2, by fud). Also the mods SWMM+'s team tried in the game, for either console.
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::{LazyLock, RwLock},
};

use anyhow_ext::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::origin::Origin;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Full,
    Partial,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    #[serde(default)]
    pub id: u64,
    #[serde(default)]
    pub name: String,
    pub status: Status,
    #[serde(default)]
    pub left_out: usize,
    #[serde(default)]
    pub converted: usize,
    #[serde(default)]
    pub file: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub date: String,
    #[serde(default)]
    pub wiiu: bool,
    /// The mod's page when it isn't on GameBanana.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub page: String,
    /// How it went in the game, when someone tried it there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub played: Option<Played>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Played {
    pub works: bool,
    /// What to know before using it: the key of a text in the app's language.
    #[serde(default)]
    pub note: String,
}

impl Entry {
    /// The console the mod was made for.
    pub fn origin(&self) -> Origin {
        if self.wiiu { Origin::WiiU } else { Origin::Switch }
    }

    pub fn date(&self) -> &str {
        if self.date.is_empty() { TESTED } else { &self.date }
    }

    pub fn url(&self) -> Option<String> {
        if !self.page.is_empty() {
            return Some(self.page.clone());
        }
        (self.id != 0).then(|| format!("https://gamebanana.com/mods/{}", self.id))
    }

    fn same(&self, other: &Entry) -> bool {
        self.id == other.id && self.file == other.file
    }
}

static LIST: LazyLock<Vec<Entry>> =
    LazyLock::new(|| serde_json::from_str::<Vec<Entry>>(include_str!("wiiu_compat.json")).unwrap_or_default());

static OWNER: LazyLock<Vec<Entry>> =
    LazyLock::new(|| serde_json::from_str::<Vec<Entry>>(include_str!("owner_compat.json")).unwrap_or_default());

static PLAYED: LazyLock<Vec<Entry>> =
    LazyLock::new(|| serde_json::from_str::<Vec<Entry>>(include_str!("played_compat.json")).unwrap_or_default());

static BY_ID: LazyLock<HashMap<u64, &'static Entry>> =
    LazyLock::new(|| PLAYED.iter().chain(OWNER.iter()).chain(LIST.iter()).filter(|e| e.id != 0).rev().map(|e| (e.id, e)).collect());

pub const TESTED: &str = "2026-11-22";

pub fn bundled() -> &'static [Entry] {
    &LIST
}

/// The mods tried in the game.
pub fn played() -> &'static [Entry] {
    &PLAYED
}

pub fn played_by_id(id: u64) -> Option<&'static Entry> {
    PLAYED.iter().find(|e| id != 0 && e.id == id)
}

pub fn owner() -> &'static [Entry] {
    &OWNER
}

fn known(id: u64) -> Option<&'static Entry> {
    BY_ID.get(&id).copied()
}

pub fn lookup(id: u64) -> Option<Entry> {
    let found = MINE.read().ok().and_then(|list| list.iter().find(|e| e.id == id).cloned());
    let mut entry = found.or_else(|| known(id).cloned())?;
    // A test of the player's says how the file converts; how the mod goes in the game still holds.
    if entry.played.is_none() {
        entry.played = played_by_id(id).and_then(|e| e.played.clone());
    }
    Some(entry)
}

fn user_file() -> PathBuf {
    crate::settings::Settings::config_dir().join("compat.json")
}

fn read_mine() -> Vec<Entry> {
    std::fs::read_to_string(user_file())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

static MINE: LazyLock<RwLock<Vec<Entry>>> = LazyLock::new(|| RwLock::new(read_mine()));

pub fn mine() -> Vec<Entry> {
    MINE.read().map(|list| list.clone()).unwrap_or_default()
}

fn update(change: impl FnOnce(&mut Vec<Entry>)) -> Result<()> {
    let mut list = read_mine();
    change(&mut list);
    save(&list)?;
    if let Ok(mut cache) = MINE.write() {
        *cache = list;
    }
    Ok(())
}

fn save(list: &[Entry]) -> Result<()> {
    let path = user_file();
    if let Some(dir) = path.parent() {
        fs_err::create_dir_all(dir)?;
    }
    fs_err::write(&path, serde_json::to_string_pretty(list)?).context("Couldn't save the compatibility results")?;
    Ok(())
}

pub fn remember(entry: &Entry) -> Result<()> {
    update(|list| {
        list.retain(|e| !e.same(entry));
        list.insert(0, entry.clone());
    })
}

pub fn forget(entry: &Entry) -> Result<()> {
    update(|list| list.retain(|e| !e.same(entry)))
}

pub struct Test {
    pub name: String,
    pub status: Status,
    pub converted: usize,
    pub textures: usize,
    pub stock: usize,
    pub not_needed: usize,
    pub left_out: Vec<(String, String)>,
    pub kinds: BTreeMap<String, usize>,
    pub wiiu: bool,
    pub rebased: bool,
    pub options: usize,
    pub error: Option<String>,
    pub error_chain: Vec<String>,
}

fn short(error: &anyhow_ext::Error) -> String {
    let text = format!("{error:?}");
    let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or_default().trim().to_string();
    let deepest = error.chain().last().map(|e| e.to_string()).unwrap_or_default();
    if deepest.is_empty() || first.contains(&deepest) { first } else { format!("{first}: {deepest}") }
}

pub fn reason_kind(reason: &str) -> String {
    let lower = reason.to_lowercase();
    if lower.contains("effect") {
        "effects".into()
    } else if lower.contains("shader") || lower.contains("can't convert from wii u yet") {
        "shaders and other formats".into()
    } else {
        reason.split('(').next().unwrap_or(reason).trim().to_string()
    }
}

fn clean(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(" at `") {
        out.push_str(&rest[..at]);
        match rest[at + 5..].find('`') {
            Some(end) => rest = &rest[at + 5 + end + 1..],
            None => {
                rest = &rest[at..];
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

fn kind_name(kind: &str, count: usize) -> String {
    let kind = clean(kind);
    let names = match kind.to_lowercase().as_str() {
        "effects" => Some(("effect file", "effect files")),
        "shaders and other formats" => Some(("file in a format SWMM+ can't convert", "files in formats SWMM+ can't convert")),
        "model swmm can't convert yet" => Some(("model SWMM+ can't convert yet", "models SWMM+ can't convert yet")),
        _ => None,
    };
    match names {
        Some((one, many)) => (if count == 1 { one } else { many }).to_string(),
        None => kind.replace("swmm", "SWMM+"),
    }
}

impl Test {
    pub fn reason(&self) -> String {
        match self.status {
            Status::Full => String::new(),
            Status::Failed => {
                let chain: Vec<String> = if self.error_chain.is_empty() {
                    vec![clean(self.error.as_deref().unwrap_or_default())]
                } else {
                    self.error_chain.iter().map(|c| clean(c)).collect()
                };
                let last = chain.last().cloned().unwrap_or_default();
                let parsed = chain
                    .iter()
                    .filter(|c| c.starts_with("Failed to parse resource ") && !c.contains(" in SARC "))
                    .last();
                match parsed {
                    Some(p) => format!("{} can't be read: {last}", p.trim_start_matches("Failed to parse resource ")),
                    None => last,
                }
            }
            Status::Partial => {
                let mut kinds: Vec<_> = self.kinds.iter().collect();
                kinds.sort_by(|a, b| b.1.cmp(a.1));
                kinds.iter().map(|(k, n)| format!("{n} {}", kind_name(k, **n))).collect::<Vec<_>>().join(", ")
            }
        }
    }

    pub fn entry(&self, id: u64, name: &str, file: &str) -> Entry {
        let name = if id == 0 && !self.name.trim().is_empty() { self.name.trim() } else { name };
        Entry {
            id,
            name: name.to_string(),
            status: self.status,
            left_out: self.left_out.len(),
            converted: self.converted,
            file: file.to_string(),
            reason: self.reason(),
            date: chrono::Local::now().format("%Y-%m-%d").to_string(),
            wiiu: self.wiiu,
            page: String::new(),
            played: None,
        }
    }
}

/// Converts a mod file the way an install does, without installing it, and says how it went.
pub fn test_file(core: &crate::core::Manager, path: &Path) -> Test {
    let scope = crate::util::TempScope::begin();
    let _ = crate::wiiu::take_summary();
    let _ = crate::wiiu::take_notes();
    let _ = crate::rebase::take_report();
    let _ = crate::import::take_code_patches();
    let outcome = crate::import::convert_any(core, path, None)
        .and_then(|p| uk_mod::unpack::ModReader::open_peek(&p, vec![]).map(|r| (r.meta.name.to_string(), r.meta.options.len())));
    let summary = crate::wiiu::take_summary();
    let _ = crate::wiiu::take_notes();
    let rebased = crate::rebase::take_report().is_some();
    let _ = crate::import::take_code_patches();
    let _ = crate::import::take_code();
    drop(scope);
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    for (_, reason) in &summary.skipped {
        *kinds.entry(reason_kind(reason)).or_default() += 1;
    }
    let (name, status, options, error, error_chain) = match outcome {
        Ok((name, options)) => {
            let status = if summary.skipped.is_empty() { Status::Full } else { Status::Partial };
            (name, status, options, None, vec![])
        }
        Err(e) => (String::new(), Status::Failed, 0, Some(short(&e)), e.chain().map(|c| c.to_string()).collect()),
    };
    Test {
        name,
        status,
        converted: summary.converted,
        textures: summary.textures,
        stock: summary.stock,
        not_needed: summary.not_needed,
        left_out: summary.skipped,
        kinds,
        wiiu: summary.wiiu,
        rebased,
        options,
        error,
        error_chain,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lists_read() {
        assert!(serde_json::from_str::<Vec<Entry>>(include_str!("played_compat.json")).is_ok());
        assert!(!bundled().is_empty() && !owner().is_empty() && !played().is_empty());
        assert!(played().iter().all(|e| e.played.is_some() && e.url().is_some()));
        // What was seen in the game comes before how the file converts.
        assert!(known(406768).is_some_and(|e| e.played.is_some()));
        // Results saved before there was a console or a game test still read.
        let old: Entry = serde_json::from_str(r#"{"name":"a","status":"full"}"#).unwrap();
        assert!(old.played.is_none() && old.origin() == Origin::Switch);
    }
}
