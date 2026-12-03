use std::path::{Path, PathBuf};

use anyhow_ext::{Context, Result};
use fs_err as fs;

use crate::settings::Settings;

pub const SETTINGS_FILE: &str = "savagewind.ini";

pub const WEAR_LEVELS: [i32; 7] = [0, 50, 100, 150, 200, 250, 300];

pub const WEATHERS: [&str; 12] = [
    "game",
    "no_rain",
    "no_storms",
    "clear",
    "cloudy",
    "rain",
    "heavy_rain",
    "snow",
    "heavy_snow",
    "thunderstorm",
    "thunder_rain",
    "sun_shower",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Cheat {
    GodMode,
    InfiniteStamina,
    InfiniteArrows,
    InfiniteRupees,
    WeaponWear,
    Weather,
}

impl Cheat {
    pub const ALL: [Cheat; 6] = [
        Cheat::GodMode,
        Cheat::InfiniteStamina,
        Cheat::InfiniteArrows,
        Cheat::InfiniteRupees,
        Cheat::WeaponWear,
        Cheat::Weather,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Cheat::GodMode => "god_mode",
            Cheat::InfiniteStamina => "infinite_stamina",
            Cheat::InfiniteArrows => "infinite_arrows",
            Cheat::InfiniteRupees => "infinite_rupees",
            Cheat::WeaponWear => "weapon_wear",
            Cheat::Weather => "weather",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cheats {
    pub god_mode: bool,
    pub infinite_stamina: bool,
    pub infinite_arrows: bool,
    pub infinite_rupees: bool,
    pub weapon_wear: i32,
    pub weather: usize,
}

impl Default for Cheats {
    fn default() -> Self {
        Self {
            god_mode: false,
            infinite_stamina: false,
            infinite_arrows: false,
            infinite_rupees: false,
            weapon_wear: 100,
            weather: 0,
        }
    }
}

fn split_line(line: &str) -> Option<(&str, &str)> {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') || trimmed.starts_with(';') {
        return None;
    }
    let (key, value) = trimmed.split_once('=')?;
    Some((key.trim(), value.trim().trim_matches('"')))
}

fn flag(value: &str) -> bool {
    matches!(value.to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes")
}

fn number(value: &str) -> Option<i32> {
    value.parse::<f64>().ok().filter(|v| v.is_finite()).map(|v| v.round() as i32)
}

pub fn snap_wear(value: i32) -> i32 {
    WEAR_LEVELS.iter().copied().min_by_key(|v| (v - value).abs()).unwrap_or(100)
}

impl Cheats {
    pub fn parse(text: &str) -> Self {
        let mut cheats = Self::default();
        let mut no_wear = false;
        for (key, value) in text.lines().filter_map(split_line) {
            match key {
                "god_mode" => cheats.god_mode = flag(value),
                "infinite_stamina" => cheats.infinite_stamina = flag(value),
                "infinite_arrows" => cheats.infinite_arrows = flag(value),
                "infinite_rupees" => cheats.infinite_rupees = flag(value),
                "no_weapon_wear" => no_wear = flag(value),
                "weapon_wear" => {
                    if let Some(v) = number(value) {
                        cheats.weapon_wear = snap_wear(v);
                    }
                }
                "weather" => {
                    let lower = value.to_ascii_lowercase();
                    cheats.weather = WEATHERS
                        .iter()
                        .position(|w| *w == lower)
                        .or_else(|| lower.parse::<usize>().ok().filter(|i| *i < WEATHERS.len()))
                        .unwrap_or(0);
                }
                _ => {}
            }
        }
        if no_wear {
            cheats.weapon_wear = 0;
        }
        cheats
    }

    pub fn changed(&self, other: &Cheats) -> Vec<Cheat> {
        Cheat::ALL.iter().copied().filter(|c| self.value(*c) != other.value(*c)).collect()
    }

    pub fn active(&self) -> usize {
        let defaults = Self::default();
        Cheat::ALL.iter().filter(|c| self.value(**c) != defaults.value(**c)).count()
    }

    pub fn value(&self, cheat: Cheat) -> String {
        let on = |b: bool| if b { "1" } else { "0" }.to_string();
        match cheat {
            Cheat::GodMode => on(self.god_mode),
            Cheat::InfiniteStamina => on(self.infinite_stamina),
            Cheat::InfiniteArrows => on(self.infinite_arrows),
            Cheat::InfiniteRupees => on(self.infinite_rupees),
            Cheat::WeaponWear => snap_wear(self.weapon_wear).to_string(),
            Cheat::Weather => WEATHERS[self.weather.min(WEATHERS.len() - 1)].to_string(),
        }
    }

    pub fn apply_to(&self, text: &str) -> String {
        let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let mut written = [false; Cheat::ALL.len()];
        let mut wrote_no_wear = false;
        let mut lines: Vec<String> = Vec::new();
        for line in text.lines() {
            let Some((key, _)) = split_line(line) else {
                lines.push(line.to_string());
                continue;
            };
            if key == "no_weapon_wear" {
                if !wrote_no_wear {
                    lines.push("no_weapon_wear = 0".to_string());
                    wrote_no_wear = true;
                }
                continue;
            }
            match Cheat::ALL.iter().position(|c| c.key() == key) {
                Some(index) if written[index] => {}
                Some(index) => {
                    written[index] = true;
                    lines.push(format!("{key} = {}", self.value(Cheat::ALL[index])));
                }
                None => lines.push(line.to_string()),
            }
        }
        for (index, cheat) in Cheat::ALL.iter().enumerate() {
            if !written[index] {
                lines.push(format!("{} = {}", cheat.key(), self.value(*cheat)));
            }
        }
        let mut out = lines.join(newline);
        out.push_str(newline);
        out
    }
}

pub fn settings_file(settings: &Settings) -> Option<PathBuf> {
    crate::savage_wind::data_root(&settings.savage_wind).map(|root| root.join(SETTINGS_FILE))
}

fn read_text(path: &Path) -> Result<String> {
    if !path.exists() {
        return Ok(String::new());
    }
    let bytes = fs::read(path)?;
    Ok(String::from_utf8_lossy(&bytes).trim_start_matches('\u{feff}').to_string())
}

pub fn load_from(path: &Path) -> Result<Cheats> {
    Ok(Cheats::parse(&read_text(path)?))
}

pub fn save_to(path: &Path, cheats: &Cheats) -> Result<()> {
    let text = read_text(path)?;
    let out = cheats.apply_to(&text);
    if out == text {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let temp = path.with_extension("ini.swmmplus");
    fs::write(&temp, out.as_bytes())?;
    fs::rename(&temp, path).with_context(|| format!("Could not write {}", path.display()))?;
    Ok(())
}

pub fn load(settings: &Settings) -> Result<(PathBuf, Cheats)> {
    let path = settings_file(settings)
        .context("Savage Wind's data folder is unknown. Choose savagewind.exe in Settings first.")?;
    let cheats = load_from(&path)?;
    Ok((path, cheats))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_other_lines_and_writes_cheats() {
        let text = "# comment\r\nfps = 60\r\ngod_mode = 0\r\nno_weapon_wear = 1\r\n";
        let mut cheats = Cheats::parse(text);
        assert_eq!(cheats.weapon_wear, 0);
        cheats.god_mode = true;
        cheats.weather = 3;
        let out = cheats.apply_to(text);
        assert!(out.starts_with("# comment\r\nfps = 60\r\ngod_mode = 1\r\nno_weapon_wear = 0\r\n"));
        assert!(out.contains("\r\nweapon_wear = 0\r\n"));
        assert!(out.contains("weather = clear\r\n"));
        assert_eq!(Cheats::parse(&out), cheats);
        assert_eq!(cheats.active(), 3);
    }
}
