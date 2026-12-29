use std::{
    hash::{Hash, Hasher},
    io::BufReader,
    ops::Deref,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Weak},
};

use anyhow_ext::{Context, Result};
use dashmap::{mapref::one::MappedRef, DashMap};
use fs_err as fs;
use lenient_semver::Version;
use parking_lot::{RwLock, RwLockReadGuard, RwLockWriteGuard};
use sanitise_file_name as sfn;
use serde::{Deserialize, Serialize};
use serde_with::{serde_as, DisplayFromStr};
use smartstring::alias::String;
use uk_content::platform_prefixes;
use uk_mod::{pack::ModPacker, unpack::ModReader, Manifest, Meta, ModOption};

use crate::{
    settings::Settings,
    util::{self, extract_7z, HashMap},
};

type ManifestCache = LazyLock<RwLock<HashMap<(usize, Vec<PathBuf>), Result<Arc<Manifest>>>>>;

#[serde_as]
#[derive(Clone, Serialize, Deserialize)]
pub struct Mod {
    pub meta: Meta,
    pub enabled_options: Vec<ModOption>,
    pub enabled: bool,
    pub path: PathBuf,
    #[serde_as(as = "DisplayFromStr")]
    pub(crate) hash: usize,
    /// For a mod that changes the button icons (button_icons.rs): whether the game shows the mod's icons (true) or
    /// Savage Wind's, drawn for the device in use (false). None until the player has been asked, which counts as
    /// Savage Wind's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub button_icons: Option<bool>,
    /// The name and description the player gave the mod (SWMM 0.2.4 by fud). Shown instead of the mod's own; kept
    /// when the mod is updated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_description: Option<String>,
}

impl std::fmt::Debug for Mod {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Mod")
            .field("meta", &self.meta)
            .field("enabled_options", &self.enabled_options)
            .field("enabled", &self.enabled)
            .field("path", &self.path)
            .field("hash", &self.hash)
            .field("custom_name", &self.custom_name)
            .field("custom_description", &self.custom_description)
            .finish()
    }
}

impl Hash for Mod {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_usize(self.hash)
    }
}

impl PartialEq for Mod {
    fn eq(&self, other: &Self) -> bool {
        self.hash == other.hash
    }
}

impl Mod {
    pub fn from_reader(reader: ModReader) -> Self {
        let mut hasher = rustc_hash::FxHasher::default();
        reader.meta.hash(&mut hasher);
        Self {
            hash: hasher.finish() as usize,
            meta: reader.meta,
            enabled_options: vec![],
            path: reader.path,
            enabled: false,
            button_icons: None,
            custom_name: None,
            custom_description: None,
        }
    }

    pub fn display_name(&self) -> &str {
        self.custom_name.as_deref().unwrap_or(self.meta.name.as_str())
    }

    pub fn display_description(&self) -> &str {
        self.custom_description.as_deref().unwrap_or(self.meta.description.as_str())
    }

    /// An empty name, or the mod's own name or description, clears that custom detail.
    pub fn set_custom_details(&mut self, name: &str, description: &str) {
        let name = name.trim();
        self.custom_name = (!name.is_empty() && name != self.meta.name.as_str()).then(|| name.into());
        self.custom_description =
            (description.trim() != self.meta.description.trim()).then(|| description.into());
    }

    fn keep_custom_details(&mut self, old: &Mod) {
        self.custom_name = old.custom_name.clone();
        self.custom_description = old.custom_description.clone();
    }

    pub fn manifest(&self) -> Result<Arc<Manifest>> {
        self.manifest_with_options(&self.enabled_options)
    }

    pub fn manifest_with_options(&self, options: impl AsRef<[ModOption]>) -> Result<Arc<Manifest>> {
        static MANIFEST_CACHE: ManifestCache = LazyLock::new(|| RwLock::new(HashMap::default()));
        match MANIFEST_CACHE
            .write()
            .entry((
                self.hash,
                options.as_ref().iter().map(|o| o.path.clone()).collect(),
            ))
            .or_insert_with(|| {
                ModReader::open(&self.path, options.as_ref()).map(|r| Arc::new(r.manifest))
            }) {
            Ok(manifest) => Ok(manifest.clone()),
            Err(e) => Err(anyhow::format_err!("{:?}", e)),
        }
    }

    pub fn state_eq(&self, other: &Self) -> bool {
        self.enabled == other.enabled && self.enabled_options == other.enabled_options
    }

    /// Whether the mod brings its own button icons (button_icons.rs).
    pub fn changes_button_icons(&self) -> bool {
        crate::button_icons::mod_changes_icons(self)
    }

    #[inline(always)]
    pub fn hash(&self) -> usize {
        self.hash
    }

    pub fn enable_default_options(&mut self) {
        if !self.meta.options.is_empty() {
            for group in self.meta.options.iter_mut() {
                match group {
                    uk_mod::OptionGroup::Exclusive(group) => {
                        self.enabled_options
                            .extend(group.default.iter().filter_map(|path| {
                                group.options.iter().find(|o| &o.path == path).cloned()
                            }));
                    }
                    uk_mod::OptionGroup::Multiple(group) => {
                        self.enabled_options
                            .extend(group.defaults.iter().filter_map(|path| {
                                group.options.iter().find(|o| &o.path == path).cloned()
                            }));
                    }
                };
            }
        }
    }
}

pub trait LookupMod {
    fn as_map_id(&self) -> usize;
}

impl LookupMod for Mod {
    #[inline(always)]
    fn as_map_id(&self) -> usize {
        self.hash
    }
}

impl LookupMod for &Mod {
    #[inline(always)]
    fn as_map_id(&self) -> usize {
        self.hash
    }
}

impl LookupMod for usize {
    #[inline(always)]
    fn as_map_id(&self) -> usize {
        *self
    }
}

#[derive(Debug, Serialize, Deserialize, Default)]
pub struct Profile {
    mods: RwLock<HashMap<usize, Mod>>,
    load_order: RwLock<Vec<usize>>,
}

impl Clone for Profile {
    fn clone(&self) -> Self {
        Self {
            mods: RwLock::new(self.mods.read().clone()),
            load_order: RwLock::new(self.load_order.read().clone()),
        }
    }
}

impl Profile {
    pub fn mods(&self) -> RwLockReadGuard<'_, HashMap<usize, Mod>> {
        self.mods.read()
    }

    pub fn mods_mut(&self) -> RwLockWriteGuard<'_, HashMap<usize, Mod>> {
        self.mods.write()
    }

    #[allow(unused)]
    pub fn load_order(&self) -> RwLockReadGuard<'_, Vec<usize>> {
        self.load_order.read()
    }

    pub fn load_order_mut(&self) -> RwLockWriteGuard<'_, Vec<usize>> {
        self.load_order.write()
    }

    pub fn iter(self_: MappedRef<'_, String, Profile, Profile>) -> ModIterator<'_> {
        ModIterator {
            profile: self_,
            index:   0,
        }
    }

    pub fn validate(&mut self, all_mods: &HashMap<String, Mod>) -> () {
        let mut mods = self.mods.write();
        let mut mods_by_invalid_hash = HashMap::<usize, Mod>::default();
        mods.retain(|h, m| {
            match all_mods.get(&m.meta.name) {
                None => {
                    log::warn!(
                        "{} not found at {}, removing from mod list...",
                        m.meta.name,
                        m.path.display()
                    );
                    false
                },
                Some(m_) => {
                    if m.path != m_.path {
                        log::warn!(
                            "{} not found at {}, loading from {} instead...",
                            m.meta.name,
                            m.path.display(),
                            m_.path.display()
                        );
                        m.path = m_.path.clone();
                    }
                    if *h != m_.hash {
                        log::info!(
                            "{} has a hash mismatch. Reassigning hash...",
                            m.meta.name
                        );
                        m.hash = m_.hash;
                        mods_by_invalid_hash.insert(*h, m.clone());
                        false
                    } else {
                        true
                    }
                },
            }
        });
        for m in mods_by_invalid_hash.values() {
            mods.insert(m.hash, m.clone());
        }
        let mut load_order = self.load_order.write();
        for i in 0..load_order.len() {
            if let Some(mod_) = mods_by_invalid_hash.get(&load_order[i]) {
                load_order[i] = mod_.hash;
            }
        }
        for h in load_order.iter() {
            if !mods.contains_key(h) {
                if let Some((_, m)) = all_mods.iter().find(|(_, m)| *h == m.hash) {
                    log::warn!(
                        "{} found in load order but not in profile mod list. Adding to profile \
                        with no options selected. You will need to reselect mod options from the \
                        Info tab if you want this mod to continue working.",
                        m.meta.name
                    );
                    mods.insert(*h, m.clone());
                }
            }
        }
        load_order.retain(|k| mods.contains_key(k));
        let keys_missing_from_order = mods.keys()
            .filter(|&k| !load_order.contains(k))
            .collect::<Vec<_>>();
        load_order.extend(keys_missing_from_order);
    }
}

pub struct ModIterator<'a> {
    profile: MappedRef<'a, String, Profile, Profile>,
    index:   usize,
}

impl<'a> Iterator for ModIterator<'a> {
    type Item = Mod;

    fn next(&mut self) -> Option<Self::Item> {
        let loads = self.profile.load_order();
        let mods = self.profile.mods();
        // (the window lists the mods while another thread adds or removes one: a mod missing from either list is skipped)
        while let Some(hash) = loads.get(self.index) {
            self.index += 1;
            if let Some(mod_) = mods.get(hash) {
                return Some(mod_.clone());
            }
        }
        None
    }
}

#[derive(Debug)]
pub struct Manager {
    dir: PathBuf,
    profiles: DashMap<String, Profile>,
    current_profile: String,
    settings: Weak<RwLock<Settings>>,
    unreadable: Vec<UnreadableProfile>,
    replaced: Option<String>,
}

/// A profile's folder without a profile in it that can be read. It's left as it is, for the player to look at.
#[derive(Debug, Clone)]
pub struct UnreadableProfile {
    pub name: String,
    pub path: PathBuf,
    /// Its profile.yml is there and has errors. Without: there is none (a copy cut off halfway, #40 on SWMMPlus).
    pub damaged: bool,
}

impl Manager {
    /// The folders among the profiles that hold none SWMM+ can read, found at the start.
    pub fn unreadable_profiles(&self) -> &[UnreadableProfile] {
        &self.unreadable
    }

    /// The profile last used, when it can't be read and another is active instead.
    pub fn replaced_profile(&self) -> Option<&str> {
        self.replaced.as_deref()
    }

    /// Whether a profile that can't be read may have mods: which ones isn't known, so no package is deleted then.
    pub fn has_damaged_profile(&self) -> bool {
        self.unreadable.iter().any(|p| p.damaged && p.path.is_dir())
    }

    #[inline(always)]
    pub fn path(&self) -> PathBuf {
        self.dir.join(self.current_profile.as_str())
    }

    /// A missing profile is made empty instead of panicking (SWMM 0.2.2, by fud).
    fn profile_named(&self, name: &str) -> MappedRef<'_, String, Profile, Profile> {
        loop {
            if let Some(profile) = self.profiles.get(name) {
                return profile.map(|f| f);
            }
            log::warn!("Profile {name} is missing, using an empty one");
            self.profiles.entry(name.into()).or_default();
        }
    }

    #[inline(always)]
    pub fn profile(&self) -> MappedRef<'_, String, Profile, Profile> {
        self.profile_named(self.current_profile.as_str())
    }

    #[inline(always)]
    pub fn get_profile(&self, profile: Option<&String>) -> MappedRef<'_, String, Profile, Profile> {
        let profile = profile.unwrap_or(&self.current_profile);
        self.profile_named(profile.as_str())
    }

    pub fn add_profile(&self, name: String) -> Result<()> {
        let path = self.dir.join(name.as_str()).join("profile.yml");
        let text = fs_err::read_to_string(&path).with_context(|| format!("Couldn't read the profile {name}"))?;
        let profile = serde_yaml::from_str(&text).with_context(|| format!("The profile {name} has errors"))?;
        self.profiles.insert(name, profile);
        Ok(())
    }

    /// Copies a profile under a new name. The copy is made in the temporary folder and moved among the profiles once
    /// it's complete, so closing SWMM+ halfway leaves nothing there (#40 on SWMMPlus). Its merged files aren't
    /// copied (20 GB with an HD texture pack): they're made again once the copy is used (ensure_merged). Neither
    /// are the changes not applied yet, which that merge has too.
    pub fn duplicate_profile(&self, name: &str, copy: &str) -> Result<()> {
        if self.current_profile == name {
            self.save()?;
        }
        let from = self.dir.join(name).join("profile.yml");
        let text = fs::read_to_string(&from).with_context(|| format!("Couldn't read the profile {name}"))?;
        serde_yaml::from_str::<Profile>(&text).with_context(|| format!("The profile {name} has errors"))?;
        let to = self.dir.join(copy);
        if to.exists() {
            anyhow_ext::bail!("A profile named {copy} already exists");
        }
        let temp = util::new_temp_dir()?;
        let staging = temp.join("profile");
        let made = fs::create_dir(&staging)
            .and_then(|_| fs::write(staging.join("profile.yml"), &text))
            .and_then(|_| {
                fs::rename(&staging, &to).or_else(|_| {
                    // (the profiles are on another disk than the temporary folder)
                    fs::create_dir(&to)?;
                    fs::write(to.join("profile.yml"), &text)
                })
            });
        util::remove_temp(&temp);
        made.with_context(|| format!("Couldn't make the profile {copy}"))?;
        self.add_profile(copy.into())?;
        log::info!("Copied the profile {name} as {copy}");
        Ok(())
    }

    /// Deletes a profile that isn't the current one. Its folder leaves the profiles at once and is emptied after:
    /// closing SWMM+ halfway leaves no part of it there.
    pub fn delete_profile(&self, name: &str) -> Result<()> {
        let path = self.dir.join(name);
        let temp = util::new_temp_dir()?;
        if fs::rename(&path, temp.join("profile")).is_ok() {
            util::remove_temp(&temp);
        } else {
            util::remove_temp(&temp);
            util::remove_dir_all(path)?;
        }
        self.forget_profile(name);
        Ok(())
    }

    /// Renames a profile's folder and the loaded profile with it, saving it first when it's the current one
    /// (SWMM 0.2.x, by fud).
    pub fn rename_profile(&mut self, old: &str, new: &str) -> Result<()> {
        let new = new.trim();
        if new.is_empty() || new == old {
            return Ok(());
        }
        let (from, to) = (self.dir.join(old), self.dir.join(new));
        let only_case_differs = old.eq_ignore_ascii_case(new);
        if to.exists() && !only_case_differs {
            anyhow_ext::bail!("A profile named {new} already exists");
        }
        if old == self.current_profile && from.is_dir() {
            self.save().context("Couldn't save the profile before renaming it")?;
        }
        fs::rename(&from, &to).with_context(|| format!("Couldn't rename the profile {old}"))?;
        if let Some((_, profile)) = self.profiles.remove(old) {
            self.profiles.insert(new.into(), profile);
        }
        if self.current_profile == old {
            self.current_profile = new.into();
        }
        log::info!("Renamed profile {old} to {new}");
        Ok(())
    }

    pub fn current_profile(&self) -> &str {
        &self.current_profile
    }

    /// Forgets a profile that isn't the current one (a modpack that failed to install).
    pub fn forget_profile(&self, name: &str) {
        if name != self.current_profile {
            self.profiles.remove(name);
        }
    }

    /// Loads a profile from its folder if it isn't loaded yet.
    pub fn ensure_profile(&self, name: &str) -> Result<()> {
        if self.profiles.contains_key(name) {
            return Ok(());
        }
        if !self.dir.join(name).join("profile.yml").is_file() {
            anyhow_ext::bail!("The profile {name} doesn't exist: its folder has no profile.yml");
        }
        self.add_profile(name.into())
    }

    pub fn create_profile_if(&self, profile: &str) -> Result<()> {
        let path = self.dir.join(profile);
        if !path.exists() {
            log::info!("Profile {profile} does not exist, creating it now");
            fs::create_dir_all(path)?;
            self.profiles.insert(profile.into(), Default::default());
            self.save()?;
        }
        Ok(())
    }

    pub fn set_profile(&mut self, profile: &str) -> Result<()> {
        // The profile being left is saved first, so switching back doesn't bring back an older copy of it (SWMM
        // 0.2.2, by fud).
        if self.current_profile != profile
            && self.path().is_dir()
            && self.profiles.contains_key(self.current_profile.as_str())
        {
            self.save().context("Couldn't save the current profile before switching")?;
        }
        self.current_profile = profile.into();
        self.create_profile_if(profile)?;
        Ok(())
    }

    pub fn init(settings: &Arc<RwLock<Settings>>) -> Result<Self> {
        log::info!("Initializing mod manager");
        let all_mods = glob::glob(
            &settings.read().mods_dir().join("*.zip").to_string_lossy()
        )?.filter_map(|p| {
            // A file that isn't one of our packages (a download put there by hand, a damaged one) is left out: it kept
            // SWMM+ from opening at all (#21).
            let path = p.inspect_err(|e| log::warn!("Could not read a file of the mods folder: {e}")).ok()?;
            match ModReader::open(&path, vec![]) {
                Ok(reader) => {
                    let mod_ = Mod::from_reader(reader);
                    Some((mod_.meta.name.clone(), mod_))
                }
                Err(e) => {
                    log::warn!("{} is not a mod SWMM+ can read, leaving it out: {e:?}", path.display());
                    None
                }
            }
        }).collect::<HashMap<String, Mod>>();
        let current_profile = settings
            .read()
            .platform_config()
            .as_ref()
            .map(|c| c.profile.clone())
            .unwrap_or_else(|| "Default".into());
        log::info!("Current profile: {}", current_profile);
        let path = settings.read().profiles_dir();
        let folders: Vec<String> = settings.read().profile_folders().collect();
        let profiles = DashMap::new();
        let mut unreadable = vec![];
        for name in &folders {
            let folder = path.join(name.as_str());
            let profile_path = folder.join("profile.yml");
            let read = fs::read_to_string(&profile_path)
                .map_err(anyhow_ext::Error::from)
                .and_then(|text| Ok(serde_yaml::from_str::<Profile>(&text)?));
            match read {
                Ok(mut profile) => {
                    profile.validate(&all_mods);
                    profiles.insert(name.clone(), profile);
                }
                // One folder without a good profile kept SWMM+ from opening at all (#40 on SWMMPlus).
                Err(e) => {
                    log::warn!("There is no profile SWMM+ can read in {}, leaving it as it is: {e:?}", folder.display());
                    unreadable.push(UnreadableProfile { name: name.clone(), path: folder, damaged: profile_path.exists() });
                }
            }
        }
        // The profile last used is one of those: another one, or a new one with a name no folder has.
        let mut current_profile = current_profile;
        let mut replaced = None;
        if !profiles.contains_key(current_profile.as_str())
            && unreadable.iter().any(|p| p.name.eq_ignore_ascii_case(&current_profile))
        {
            let mut names: Vec<String> = profiles.iter().map(|p| p.key().clone()).collect();
            names.sort_by_key(|n| (n != "Default", n.to_lowercase()));
            let other = names.into_iter().next().unwrap_or_else(|| {
                (2..).map(|k| String::from(format!("Default ({k})")))
                    .find(|n| !folders.iter().any(|f| f.eq_ignore_ascii_case(n)))
                    .unwrap_or_default()
            });
            log::warn!("The profile {current_profile} can't be read, using {other}");
            if let Some(config) = settings.write().platform_config_mut() {
                config.profile = other.clone();
            }
            replaced = Some(std::mem::replace(&mut current_profile, other));
        }
        let self_ = Self {
            dir: path,
            profiles,
            current_profile: current_profile.clone(),
            settings: Arc::downgrade(settings),
            unreadable,
            replaced,
        };
        self_.create_profile_if(&current_profile)?;
        Ok(self_)
    }

    /// Saves a profile by name, making its folder if it's new.
    pub fn save_profile(&self, name: &str) -> Result<()> {
        let dir = self.dir.join(name);
        fs::create_dir_all(&dir)?;
        let name: String = name.into();
        fs::write(dir.join("profile.yml"), serde_yaml::to_string(self.get_profile(Some(&name)).deref())?)?;
        log::info!("Saved profile {name}");
        Ok(())
    }

    pub fn save(&self) -> Result<()> {
        fs::write(
            self.path().join("profile.yml"),
            serde_yaml::to_string(self.profile().deref())?,
        )?;
        log::info!("Saved profile data");
        log::debug!("{:#?}", &self.profile());
        Ok(())
    }

    pub fn all_mods(&self) -> ModIterator<'_> {
        Profile::iter(self.profile())
    }

    pub fn mods(&self) -> impl Iterator<Item = Mod> + '_ {
        self.all_mods().filter(|m| m.enabled)
    }

    pub fn mods_by_manifest<'a: 'm, 'm>(
        &'a self,
        ref_manifest: &'m Manifest,
    ) -> impl Iterator<Item = Mod> + 'm {
        let ref_edits_text = !ref_manifest.languages().is_empty();
        self.mods().filter(move |mod_| {
            match mod_.manifest() {
                Ok(manifest) => {
                    !ref_manifest.content_files.is_disjoint(&manifest.content_files)
                    || !ref_manifest.aoc_files.is_disjoint(&manifest.aoc_files)
                    || (ref_edits_text && !manifest.languages().is_empty())
                }
                Err(_) => false,
            }
        })
    }

    /// Removes from a stored package what it copies unchanged from the game, so it can't undo another mod's changes
    /// and takes less room (SWMM 0.2, by fud).
    fn slim_stored(&self, path: &Path, name: &str) {
        if !path.is_file() {
            return;
        }
        let Some(dump) = self.settings.upgrade().and_then(|s| s.read().dump()) else { return };
        match crate::slim::slim_mod(path, &dump) {
            Ok(s) if s.total() > 0 => log::info!(
                "Removed what {name} copies unchanged from the game: {} files, {} layout files, {} textures",
                s.files,
                s.layout_files,
                s.textures
            ),
            Ok(_) => {}
            Err(e) => log::warn!("Could not remove unchanged game files from {name}: {e:?}"),
        }
    }

    pub fn add(&self, mod_path: &Path, profile: Option<&String>) -> Result<Mod> {
        let mut old_version = None;
        let (mod_name, new_hash) = {
            let peeker = ModReader::open_peek(mod_path, vec![])?;
            let name = peeker.meta.name.as_str();
            if let Some(mod_) =
                Profile::iter(self.get_profile(profile)).find(|m| m.meta.name == name)
            {
                if Version::parse(peeker.meta.version.as_str())
                    .and_then(|pv| Version::parse(mod_.meta.version.as_str()).map(|mv| pv > mv))
                    .map_err(|e| anyhow_ext::anyhow!("{e}"))
                    .context("Bad version strings")?
                {
                    log::info!("Updating {name} to version {}", peeker.meta.version);
                    old_version = Some(mod_);
                } else {
                    anyhow_ext::bail!("Mod \"{}\" already installed", peeker.meta.name);
                }
            }
            let name = peeker.meta.name.clone();
            (name, Some(Mod::from_reader(peeker).hash))
        };
        let san_opts: sfn::Options<Option<char>> = sfn::Options {
            url_safe: true,
            collapse_replacements: true,
            ..Default::default()
        };
        let sanitized = sfn::sanitise_with_options(&mod_name, &san_opts);
        let mods_dir = self.settings.upgrade().context("Settings are unavailable")?.read().mods_dir();
        let profile_name = profile.unwrap_or(&self.current_profile).to_string();
        let mut stored_path = mods_dir.join(sanitized.clone() + ".zip");
        // Another mod or another version is stored under the same name: it's overwritten only when it's the version
        // being updated and no other profile uses it, otherwise this one gets a free name (SWMM 0.2.x, by fud).
        if stored_path.exists() && meta_hash(&stored_path) != new_hash {
            let can_overwrite = old_version.as_ref().is_some_and(|old| {
                path_key(&old.path) == path_key(&stored_path) && !self.path_used_elsewhere(&stored_path, &profile_name)
            });
            if !can_overwrite {
                stored_path = Self::free_stored_path(&mods_dir, &sanitized, new_hash);
                log::info!(
                    "Another version of {mod_name} is already stored, keeping this one as {}",
                    stored_path.display()
                );
            }
        }
        if stored_path.exists() && meta_hash(&stored_path) == new_hash {
            log::debug!("Mod already stored, no need to store it");
        } else {
            stored_path.parent().map(fs::create_dir_all).transpose()?;
            if mod_path.is_file() {
                // A package SWMM+ just made is moved, not copied: an HD pack would need twice its size for a moment.
                let moved = util::is_temp(mod_path) && fs::rename(mod_path, &stored_path).is_ok();
                if !moved {
                    fs::copy(mod_path, &stored_path).context("Failed to copy mod to storage folder")?;
                }
            } else {
                util::copy_dir(mod_path, &stored_path)
                    .context("Failed to copy mod to storage folder")?;
            }
            // Only what the mod really changes is kept (SWMM 0.2, by fud).
            self.slim_stored(&stored_path, &mod_name);
        }
        // What's left of the package SWMM+ made goes now, not when SWMM+ closes: the package, and its folder once
        // nothing else is in it (a modpack keeps its other mods there until they're installed).
        if util::is_temp(mod_path) {
            if mod_path.is_file() {
                fs::remove_file(mod_path).unwrap_or(());
            }
            util::remove_empty_temp_parents(mod_path);
        }
        let reader = ModReader::open_peek(&stored_path, vec![])?;
        let mut mod_ = Mod::from_reader(reader);
        mod_.enabled = true;
        if let Some(old_mod) = &old_version {
            // The update keeps the old version's place in the load order, whether it was on, and the name the
            // player gave it; the old file goes once no profile uses it (SWMM 0.2.x, by fud).
            mod_.enabled = old_mod.enabled;
            mod_.keep_custom_details(old_mod);
        }
        let profile_data = self.get_profile(profile);
        profile_data.load_order_mut().push(mod_.hash);
        profile_data.mods_mut().insert(mod_.hash, mod_.clone());
        if let Some(old_mod) = old_version {
            let mut order = profile_data.load_order_mut();
            order.retain(|h| *h != mod_.hash);
            if let Some(idx) = order.iter().position(|h| *h == old_mod.hash) {
                order[idx] = mod_.hash;
            } else {
                order.push(mod_.hash);
            }
            drop(order);
            if old_mod.hash != mod_.hash {
                profile_data.mods_mut().remove(&old_mod.hash);
            }
            drop(profile_data);
            if path_key(&old_mod.path) != path_key(&stored_path) && !self.path_used_elsewhere(&old_mod.path, "") {
                let removed = if old_mod.path.is_dir() {
                    util::remove_dir_all(&old_mod.path)
                } else {
                    fs::remove_file(&old_mod.path).map_err(Into::into)
                };
                if let Err(e) = removed {
                    log::warn!("Couldn't remove the old version of {}: {e}", old_mod.meta.name);
                }
            }
            log::info!(
                "Updated mod {} in profile {} to version {}",
                mod_.meta.name,
                profile.unwrap_or(&self.current_profile).as_str(),
                mod_.meta.version
            );
        } else {
            log::info!(
                "Added mod {} to profile {}",
                mod_.meta.name,
                profile.unwrap_or(&self.current_profile).as_str()
            );
        }
        log::debug!("{:#?}", mod_);
        Ok(mod_)
    }

    fn path_used_elsewhere(&self, path: &Path, except: &str) -> bool {
        let key = path_key(path);
        self.has_damaged_profile() || self.profiles.iter().any(|p| {
            p.key().as_str() != except && p.value().mods().values().any(|m| path_key(&m.path) == key)
        })
    }

    fn free_stored_path(mods_dir: &Path, sanitized: &str, hash: Option<usize>) -> PathBuf {
        let mut k = 2;
        loop {
            let candidate = mods_dir.join(format!("{sanitized}-{k}.zip"));
            if !candidate.exists() || (hash.is_some() && meta_hash(&candidate) == hash) {
                return candidate;
            }
            k += 1;
        }
    }

    pub fn del(&self, mod_: impl LookupMod, profile: Option<&String>) -> Result<Arc<Manifest>> {
        let hash = mod_.as_map_id();
        let profile_data = self.get_profile(profile);
        // (out of the load order first, and even if its file can't be deleted below)
        profile_data.load_order_mut().retain(|m| m != &hash);
        let mod_ = profile_data.mods_mut().remove(&hash);
        if let Some(mod_) = mod_ {
            let manifest = mod_.manifest()?;

            if !self.has_damaged_profile()
                && !self
                    .profiles
                    .iter()
                    .any(|p| p.value().mods().contains_key(&hash))
            {
                if mod_.path.is_dir() {
                    util::remove_dir_all(&mod_.path)?;
                } else {
                    fs::remove_file(&mod_.path)?;
                }
            }
            log::info!(
                "Deleted mod {} from profile {}",
                mod_.meta.name,
                profile.unwrap_or(&self.current_profile).as_str()
            );
            Ok(manifest)
        } else {
            log::warn!("Mod with ID {} does not exist, doing nothing", hash);
            Ok(Default::default())
        }
    }

    pub fn replace(&self, mut mod_: Mod, old_hash: usize) -> Result<Mod> {
        let profile_data = self.profile();
        let old_mod = profile_data
            .mods_mut()
            .remove(&old_hash)
            .expect("The old mod has to be in the profile");
        mod_.enabled = old_mod.enabled;
        mod_.keep_custom_details(&old_mod);
        mod_.path = old_mod.path;
        profile_data.mods_mut().insert(mod_.hash, mod_.clone());
        let mut load_order = profile_data.load_order_mut();
        if let Some(idx) = load_order.iter().position(|m| *m == old_hash) {
            load_order[idx] = mod_.hash;
        }
        Ok(mod_)
    }

    pub fn set_enabled(
        &self,
        mod_: impl LookupMod,
        enabled: bool,
        profile: Option<&String>,
    ) -> Result<Arc<Manifest>> {
        let hash = mod_.as_map_id();
        let manifest;
        let profile_data = self.get_profile(profile);
        if let Some(mod_) = profile_data.mods_mut().get_mut(&hash) {
            mod_.enabled = enabled;
            manifest = mod_.manifest()?;
            log::info!(
                "{} mod {} in profile {}",
                if enabled { "Enabled" } else { "Disabled" },
                mod_.meta.name,
                profile.unwrap_or(&self.current_profile).as_str()
            );
        } else {
            log::warn!("Mod with ID {} does not exist, doing nothing", hash);
            return Ok(Default::default());
        }
        Ok(manifest)
    }

    pub fn set_enabled_options(
        &self,
        mod_: impl LookupMod,
        options: Vec<ModOption>,
    ) -> Result<Arc<Manifest>> {
        let hash = mod_.as_map_id();
        let manifest;
        if let Some(mod_) = self.profile().mods_mut().get_mut(&hash) {
            manifest = mod_.manifest_with_options(&options)?;
            mod_.enabled_options = options;
        } else {
            log::warn!("Mod with ID {} does not exist, doing nothing", hash);
            return Ok(Default::default());
        }
        Ok(manifest)
    }

    pub fn set_button_icons(&self, mod_: impl LookupMod, choice: Option<bool>) {
        let hash = mod_.as_map_id();
        if let Some(mod_) = self.profile().mods_mut().get_mut(&hash) {
            if mod_.button_icons != choice {
                log::info!(
                    "{} uses {} button icons",
                    mod_.meta.name,
                    if choice == Some(true) { "its own" } else { "Savage Wind's" }
                );
            }
            mod_.button_icons = choice;
        }
    }

    /// Sets the name and description the player gave a mod, in every profile that has it, and saves those
    /// profiles (SWMM 0.2.4 by fud).
    pub fn set_custom_details(&self, hash: usize, name: &str, description: &str) -> Result<Mod> {
        let mut updated = None;
        let mut changed = vec![];
        for profile in self.profiles.iter() {
            if let Some(mod_) = profile.value().mods_mut().get_mut(&hash) {
                mod_.set_custom_details(name, description);
                updated.get_or_insert_with(|| mod_.clone());
                changed.push(profile.key().clone());
            }
        }
        let updated = updated.context("The mod isn't installed")?;
        for name in changed {
            let dir = self.dir.join(name.as_str());
            if !dir.is_dir() {
                continue;
            }
            let text = serde_yaml::to_string(self.get_profile(Some(&name)).deref())?;
            fs::write(dir.join("profile.yml"), text).with_context(|| format!("Couldn't save the profile {name}"))?;
        }
        log::info!("Set the details of {} (shown as {})", updated.meta.name, updated.display_name());
        Ok(updated)
    }

    pub fn set_order(&self, order: Vec<usize>) {
        *self.profile().load_order_mut() = order;
    }

    pub fn get_mod(&self, hash: usize) -> Option<Mod> {
        self.profile().mods().get(&hash).cloned()
    }
}

fn path_key(path: &Path) -> String {
    path.to_string_lossy().replace('/', "\\").to_lowercase().into()
}

fn meta_hash(path: &Path) -> Option<usize> {
    ModReader::open_peek(path, vec![]).ok().map(|r| Mod::from_reader(r).hash)
}

/// What was changed in a profile and isn't applied yet.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unapplied {
    /// The files that change with it.
    #[serde(flatten)]
    pub files: Manifest,
    /// The mods in their order and whether each is on; empty when that is as the profile has it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mods: Vec<(usize, bool)>,
}

/// The changes of a profile that weren't applied yet, kept in its folder (SWMM 0.2.2, by fud).
pub fn load_unapplied(profiles_dir: &Path, profile: &str) -> Unapplied {
    let path = profiles_dir.join(profile).join(UNAPPLIED_FILE);
    match fs::read_to_string(&path) {
        Ok(text) => serde_yaml::from_str(&text).unwrap_or_else(|e| {
            log::warn!("Couldn't read the unapplied changes of {profile}: {e}");
            Unapplied::default()
        }),
        Err(_) => Unapplied::default(),
    }
}

pub fn save_unapplied(profiles_dir: &Path, profile: &str, changes: &Unapplied) -> Result<()> {
    let dir = profiles_dir.join(profile);
    let path = dir.join(UNAPPLIED_FILE);
    if changes.files.is_empty() && changes.mods.is_empty() {
        if path.exists() {
            fs::remove_file(&path)?;
        }
    } else if dir.is_dir() {
        fs::write(&path, serde_yaml::to_string(changes)?)?;
    }
    Ok(())
}

const UNAPPLIED_FILE: &str = "unapplied.yml";

pub fn convert_gfx(
    core: &crate::core::Manager,
    path: &Path,
    meta: Option<Meta>,
) -> Result<PathBuf> {
    log::info!("Attempting to convert mod at {}", path.display());
    let path = if path.is_file() {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_uppercase();

        let find_rules = |path: &Path| -> Option<PathBuf> {
            jwalk::WalkDir::new(path)
                .into_iter()
                .filter_map(Result::ok)
                .find_map(|f| {
                    [Some("rules.txt"), Some("info.json")].contains(&f.file_name().to_str())
                        .then(|| f.parent_path().into())
                })
        };

        let find_root = |path: &Path| -> Option<PathBuf> {
            let (content, dlc) = platform_prefixes(core.settings().current_mode.into());
            jwalk::WalkDir::new(path)
                .into_iter()
                .filter_map(Result::ok)
                .find_map(|f| {
                    (f.path().join(content).exists() || f.path().join(dlc).exists())
                        .then(|| f.path())
                        .or_else(|| {
                            [Some(content), Some(dlc)].contains(&f.file_name().to_str())
                                .then(|| f.parent_path().into())
                        })
                })
        };

        if ext == "ZIP" {
            log::info!("Extracting ZIP file...");
            let tmpdir = util::get_temp_folder();
            zip::ZipArchive::new(BufReader::new(fs::File::open(path)?))
                .context("Failed to open ZIP")?
                .extract(&*tmpdir)
                .context("Failed to extract ZIP")?;
            if meta.is_none() {
                find_rules(&tmpdir).context("Could not find rules.txt in extracted mod")?
            } else {
                find_root(&tmpdir)
                    .context("Could not find base or DLC content folder in extracted mod")?
            }
        } else if ext == "7Z" {
            log::info!("Extracting 7Z file...");
            let tmpdir = util::get_temp_folder();
            extract_7z(path, &tmpdir).context("Failed to extract 7Z file")?;
            if meta.is_none() {
                find_rules(&tmpdir).context("Could not find rules.txt in extracted mod")?
            } else {
                find_root(&tmpdir)
                    .context("Could not find base or DLC content folder in extracted mod")?
            }
        } else if ext == "RAR" {
            log::info!("Extracting RAR file...");
            let tmpdir = util::get_temp_folder();
            let mut archive = unrar::Archive::new(path)
                .open_for_processing()
                .context("Failed to open RAR for extraction")?;
            while let Some(header) = archive.read_header()
                .context("Failed to read header")? {
                archive = if header.entry().is_file() {
                    log::info!("Extracting {}...", header.entry().filename.to_string_lossy());
                    header.extract_with_base::<&Path>(tmpdir.as_ref())
                        .context("Failed to extract file")?
                } else {
                    header.skip().context("Failed to skip folder")?
                };
            }
            if meta.is_none() {
                find_rules(&tmpdir).context("Could not find rules.txt in extracted mod")?
            } else {
                find_root(&tmpdir)
                    .context("Could not find base or DLC content folder in extracted mod")?
            }
        } else if path.file_name().context("No file name")?.to_str() == Some("rules.txt") {
            path.parent()
                .expect("Parent path gotta' exist, right?")
                .to_owned()
        } else {
            log::error!("{} is not a supported mod archive", path.display());
            anyhow_ext::bail!("{} files are not supported", ext)
        }
    } else {
        log::info!("Unpacked mod, that's easy");
        path.to_path_buf()
    };
    let temp = util::get_temp_folder();
    log::debug!("Temp folder: {}", temp.display());
    log::info!("Attempting to convert mod...");
    let packer = ModPacker::new(path, &*temp, meta, vec![
        core.settings()
            .dump()
            .context("No dump available for current platform")?,
    ])?;
    let result_path = packer.pack()?;
    log::info!("Conversion complete");
    Ok(result_path)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
#[test]
fn san_test() {
    let mut san_opts = sanitise_file_name::Options::DEFAULT;
    san_opts.url_safe = true;
    let sanitized = sanitise_file_name::sanitise_with_options(
        Path::new("mod8378&$*#*FIDIFKHLGF*&#KFDJK2020..+=.zip")
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .trim_start_matches('.'),
        &san_opts,
    );
    dbg!(sanitized);
}

/// The window lists the mods each frame, also while another thread takes one out (#18).
#[cfg(test)]
#[test]
fn iterate_while_a_mod_is_removed() {
    let profiles: DashMap<String, Profile> = DashMap::new();
    let profile = Profile::default();
    profile.load_order_mut().extend([1, 2]);
    profiles.insert("Default".into(), profile);
    let profile = profiles.get("Default").expect("just added").map(|p| p);
    assert_eq!(Profile::iter(profile).count(), 0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_not_applied_yet_comes_back_from_its_file() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("Default")).unwrap();
        let mut changes = Unapplied::default();
        changes.files.content_files.insert("Actor/ActorInfo.product.sbyml".into());
        changes.mods = vec![(usize::MAX, false), (7, true)];
        save_unapplied(dir.path(), "Default", &changes).unwrap();
        assert_eq!(load_unapplied(dir.path(), "Default"), changes);
        save_unapplied(dir.path(), "Default", &Unapplied::default()).unwrap();
        assert!(!dir.path().join("Default").join(UNAPPLIED_FILE).exists());
        // (as 1.4.3 and older wrote it)
        let older = serde_yaml::to_string(&changes.files).unwrap();
        fs::write(dir.path().join("Default").join(UNAPPLIED_FILE), older).unwrap();
        assert_eq!(load_unapplied(dir.path(), "Default"), Unapplied { files: changes.files, mods: vec![] });
    }
}
