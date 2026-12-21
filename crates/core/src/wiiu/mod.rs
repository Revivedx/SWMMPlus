//! Wii U mods on the Switch game.
//!
//! The conversion is crate::wiiu_convert and the modules it uses (models and animations, textures, layouts, fonts,
//! sounds, Havok physics, effects, texts, xlink), ported from SWMM 0.2.6 by fud (github.com/ustruct/SWMM). This is
//! how SWMM+'s import calls it, and what it tells the player. `tex` stays for the world map tools (maphd).

pub mod tex;

use std::path::Path;

use anyhow_ext::Result;
use parking_lot::Mutex;

/// What a conversion did, for the log and the player.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Report {
    /// Files converted for the Switch.
    pub converted: usize,
    /// Textures among them.
    pub textures: usize,
    /// Unchanged copies of the game's own files, replaced by the Switch game's.
    pub stock: usize,
    /// Files left out of the mod and why: the game keeps its own.
    pub left_out: Vec<(String, String)>,
}

impl Report {
    /// A few lines a player can read.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if self.converted > 0 {
            lines.push(format!("Converted from Wii U: {} files ({} textures)", self.converted, self.textures));
        }
        if self.stock > 0 {
            lines.push(format!("{} unchanged copies of the game's files use the Switch game's", self.stock));
        }
        if !self.left_out.is_empty() {
            lines.push(format!(
                "{} Wii U files can't be converted and were left out (the game keeps its own):",
                self.left_out.len()
            ));
            let mut reasons: Vec<(&str, usize, &str)> = Vec::new();
            for (file, reason) in &self.left_out {
                match reasons.iter_mut().find(|r| r.0 == reason) {
                    Some(entry) => entry.1 += 1,
                    None => reasons.push((reason, 1, file)),
                }
            }
            for (reason, count, example) in reasons {
                lines.push(format!("  {count} x {reason} (for example {example})"));
            }
        }
        lines
    }
}

static NOTES: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Everything the Wii U conversions since the last take_summary did (the Compatibility page's tests).
#[derive(Debug, Default, Clone)]
pub struct Summary {
    pub wiiu: bool,
    pub converted: usize,
    pub textures: usize,
    pub stock: usize,
    pub not_needed: usize,
    pub skipped: Vec<(String, String)>,
}

static SUMMARY: Mutex<Option<Summary>> = Mutex::new(None);

fn add_to_summary(report: &Report, not_needed: usize) {
    let mut summary = SUMMARY.lock();
    let s = summary.get_or_insert_with(Summary::default);
    s.wiiu = true;
    s.converted += report.converted;
    s.textures += report.textures;
    s.stock += report.stock;
    s.not_needed += not_needed;
    s.skipped.extend(report.left_out.iter().cloned());
}

pub fn take_summary() -> Summary {
    SUMMARY.lock().take().unwrap_or_default()
}

/// What the conversions since the last call have to tell the player.
pub fn take_notes() -> Vec<String> {
    std::mem::take(&mut *NOTES.lock())
}

/// Whether an unpacked mod (or one of its options) is laid out as a Wii U mod: `content` and `aoc` folders.
pub fn is_wii_u_tree(root: &Path) -> bool {
    let here = |dir: &Path| dir.join("content").is_dir() || dir.join("aoc").is_dir();
    here(root)
        || std::fs::read_dir(root.join("options"))
            .map(|options| options.filter_map(|e| e.ok()).any(|e| here(&e.path())))
            .unwrap_or(false)
}

/// Converts an unpacked Wii U mod and its options in place (`content`, `aoc/0010`), leaving out what can't be
/// converted.
///
/// `game` are the folders of the game's own files, the base game's first: what a conversion completes or compares
/// against comes from there.
pub fn convert_tree(root: &Path, game: &[crate::game_dir::GameDir]) -> Result<Report> {
    convert_tree_to(root, "content", "aoc/0010", game)
}

/// convert_tree, with the converted files put in `content` and `aoc` (the Switch's folders for a BNP, whose logs
/// are processed after the conversion).
pub fn convert_tree_to(root: &Path, content: &str, aoc: &str, game: &[crate::game_dir::GameDir]) -> Result<Report> {
    crate::origin::is_wii_u();
    let romfs = game.first();
    let done = crate::wiiu_convert::convert_bnp_dir(root, content, aoc, romfs)?;
    let report = Report {
        converted: done.converted,
        textures: done.textures,
        stock: done.stock,
        left_out: done.skipped,
    };
    for line in report.lines() {
        log::info!("{line}");
    }
    for (file, reason) in &report.left_out {
        log::debug!("Left out {file}: {reason}");
    }
    NOTES.lock().extend(report.lines());
    add_to_summary(&report, done.not_needed);
    Ok(report)
}

/// What converting a UKMM package made for Wii U did (crate::wiiu_package), for the log and the player.
pub fn note_package(converted: usize, textures: usize, stock: usize, left_out: Vec<(String, String)>) {
    crate::origin::is_wii_u();
    let report = Report { converted, textures, stock, left_out };
    for line in report.lines() {
        log::info!("{line}");
    }
    NOTES.lock().extend(report.lines());
    add_to_summary(&report, 0);
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn tells_wii_u_trees_apart() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!is_wii_u_tree(dir.path()));
        std::fs::create_dir_all(dir.path().join("options/Extra/aoc")).unwrap();
        assert!(is_wii_u_tree(dir.path()));
    }
}
