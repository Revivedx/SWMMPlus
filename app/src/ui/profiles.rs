use std::path::PathBuf;

use fs_err as fs;
use smartstring::alias::String as SmartString;
use swmm_core::mods::Profile as ProfileData;
use swmm_i18n::string_ext::LocString;
use uk_content::util::{HashMap, HashSet};

#[derive(Debug, Default)]
pub struct ProfileManagerState {
    pub dir: PathBuf,
    pub profiles: HashMap<SmartString, ProfileData>,
    pub selected: Option<SmartString>,
    pub rename: Option<String>,
}

impl ProfileManagerState {
    pub fn new(core: &swmm_core::core::Manager) -> Self {
        let settings = core.settings();
        let dir = settings.profiles_dir();
        let profiles = settings
            .profiles()
            .filter_map(|name| -> Option<(SmartString, ProfileData)> {
                let path = dir.join(name.as_str()).join("profile.yml");
                let text = fs::read_to_string(path).ok()?;
                let data = serde_yaml::from_str(&text).ok()?;
                Some((name, data))
            })
            .collect::<_>();
        Self {
            dir,
            profiles,
            selected: None,
            rename: None,
        }
    }

    pub fn reload(&mut self, core: &swmm_core::core::Manager) {
        let settings = core.settings();
        self.profiles = settings
            .profiles()
            .filter_map(|name| -> Option<(SmartString, ProfileData)> {
                let path = self.dir.join(name.as_str()).join("profile.yml");
                let text = fs::read_to_string(path).ok()?;
                let data = serde_yaml::from_str(&text).ok()?;
                Some((name, data))
            })
            .collect::<_>();
    }

    #[inline]
    pub fn all_assigned_mod_hashes(&self) -> HashSet<usize> {
        self.profiles
            .values()
            .map(|m| m.mods()
                .keys()
                .copied()
                .collect::<Vec<_>>()
            )
            .flatten()
            .collect()
    }
}

/// What to tell the player about the profiles that can't be read: which, where, and which one is active instead.
pub fn unreadable_notices(core: &swmm_core::core::Manager) -> Vec<String> {
    let mods = core.mod_manager();
    let mut texts: Vec<String> = mods
        .unreadable_profiles()
        .iter()
        .map(|p| {
            if p.damaged { "Profile_Damaged" } else { "Profile_Missing" }
                .localize()
                .replace("{name}", &p.name)
                .replace("{path}", &p.path.display().to_string())
        })
        .collect();
    if mods.replaced_profile().is_some() {
        texts.push("Profile_Replaced".localize().replace("{name}", mods.current_profile()));
    }
    texts
}
