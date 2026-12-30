use std::sync::Arc;

use anyhow_ext::{Context, Result};
use parking_lot::{RwLock, RwLockReadGuard, RwLockWriteGuard};

use crate::{deploy, mods, settings::Settings};

#[derive(Debug, Clone)]
pub struct Manager {
    mod_manager: Arc<RwLock<mods::Manager>>,
    deploy_manager: Arc<RwLock<deploy::Manager>>,
    settings: Arc<RwLock<Settings>>,
}

impl std::panic::RefUnwindSafe for Manager {}

impl Manager {
    pub fn init() -> Result<Self> {
        let manager = Self::with_settings(Settings::load())?;
        if !crate::places::in_tests() {
            std::thread::spawn(crate::util::remove_old_system_temp);
        }
        Ok(manager)
    }

    /// A manager over these settings instead of the player's own: what a test uses.
    pub fn with_settings(settings: Arc<RwLock<Settings>>) -> Result<Self> {
        crate::util::set_temp_root(settings.read().storage_dir.join("tmp"));
        let mod_manager = Arc::new(RwLock::new(
            mods::Manager::init(&settings).context("Failed to initialize mod manager")?,
        ));
        let manager = Self {
            deploy_manager: Arc::new(RwLock::new(
                deploy::Manager::init(&settings, &mod_manager)
                    .context("Failed to initialize deployment manager")?,
            )),
            mod_manager,
            settings,
        };
        manager.follow_replaced_profile();
        Ok(manager)
    }

    /// Another profile than the one last used is active, since that one can't be read: what is left to deploy was
    /// that one's, so it's compared again, as after any switch.
    fn follow_replaced_profile(&self) {
        if self.mod_manager.read().replaced_profile().is_none() {
            return;
        }
        let deploy = self.deploy_manager.read();
        if let Err(e) = deploy.reset_pending().and_then(|_| deploy.save()) {
            log::warn!("Couldn't compare the profile with the deployed files: {e:?}");
        }
    }

    pub fn reload(&self) -> Result<()> {
        self.settings.write().reload();
        crate::util::set_temp_root(self.settings.read().storage_dir.join("tmp"));
        *self.mod_manager.write() =
            mods::Manager::init(&self.settings).context("Failed to initialize mod manager")?;
        *self.deploy_manager.write() = deploy::Manager::init(&self.settings, &self.mod_manager)
            .context("Failed to initialize deployment manager")?;
        self.follow_replaced_profile();
        Ok(())
    }

    pub fn change_profile(&self, profile: impl AsRef<str>) -> Result<()> {
        let profile = profile.as_ref();
        {
            let mut mods = self.mod_manager.write();
            // (a folder that is there but can't be read stays as it is: an empty profile would be saved over it)
            if self.settings.read().profiles_dir().join(profile).is_dir() {
                mods.ensure_profile(profile)?;
            }
            mods.set_profile(profile)?;
        }
        self.remember_profile(profile);
        Ok(())
    }

    fn remember_profile(&self, profile: &str) {
        let mut settings = self.settings.write();
        if let Some(config) = settings.platform_config_mut() {
            config.profile = profile.into();
        }
        if let Err(e) = settings.save() {
            log::warn!("Couldn't save which profile is active: {e:?}");
        }
    }

    /// Renames a profile, and remembers the new name when it's the active one (SWMM 0.2.x, by fud).
    pub fn rename_profile(&self, old: &str, new: &str) -> Result<()> {
        let was_current = {
            let mut mods = self.mod_manager.write();
            let was_current = mods.current_profile() == old;
            mods.rename_profile(old, new)?;
            was_current
        };
        if was_current {
            self.remember_profile(new.trim());
        }
        Ok(())
    }

    #[inline(always)]
    pub fn settings(&self) -> RwLockReadGuard<'_, Settings> {
        self.settings.read()
    }

    #[inline(always)]
    pub fn settings_mut(&self) -> RwLockWriteGuard<'_, Settings> {
        self.settings.write()
    }

    /// savage_wind::follow_game_files, for what converts or merges mods.
    pub fn follow_game_files(&self) -> Result<()> {
        crate::savage_wind::follow_game_files(&self.settings)
    }

    #[inline(always)]
    pub fn mod_manager(&self) -> RwLockReadGuard<'_, mods::Manager> {
        self.mod_manager.read()
    }

    #[inline(always)]
    pub fn mod_manager_mut(&self) -> RwLockWriteGuard<'_, mods::Manager> {
        self.mod_manager.write()
    }

    #[inline(always)]
    pub fn deploy_manager(&self) -> RwLockReadGuard<'_, deploy::Manager> {
        self.deploy_manager.read()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::{
        savage_wind,
        settings::{DeployConfig, PlatformSettings},
    };

    const EMPTY: &str = "mods: {}\nload_order: []\n";

    fn write(file: std::path::PathBuf, text: &str) {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    /// With made-up game files, all in `temp`.
    fn start(temp: &Path, profile: &str) -> Manager {
        let game = temp.join("game");
        write(game.join("extracted/romfs/System/Version.txt"), "1.9.0");
        write(game.join("extracted/romfs/Map/MainField/A-1/A-1.00_Clustering.sblwp"), "map");
        let mut settings = Settings { storage_dir: temp.join("storage"), ..Default::default() };
        settings.savage_wind.data_dir = Some(game.clone());
        settings.switch_config = Some(PlatformSettings {
            language: Default::default(),
            profile: profile.into(),
            dump: savage_wind::build_dump(&game, &savage_wind::game_files(&game).unwrap()).unwrap(),
            deploy_config: Some(DeployConfig { output: temp.join("overlay"), ..Default::default() }),
        });
        Manager::with_settings(Arc::new(RwLock::new(settings))).unwrap()
    }

    fn names(core: &Manager) -> Vec<String> {
        let mut names: Vec<String> = core.settings().profiles().map(|p| p.to_string()).collect();
        names.sort();
        names
    }

    #[test]
    fn a_broken_profile_folder_does_not_stop_the_start() {
        let _turn = crate::util::TEMP_ROOT_TURN.lock();
        let temp = tempfile::tempdir().unwrap();
        let profiles = temp.path().join("storage/profiles");
        write(profiles.join("Good/profile.yml"), EMPTY);
        // A copy closed halfway, and a file cut off.
        write(profiles.join("Good copy/merged/01007EF00011E000/romfs/Model/A.sbfres"), "part");
        write(profiles.join("Cut/profile.yml"), "mods: {\"12");
        let core = start(temp.path(), "Good");
        assert_eq!(names(&core), ["Cut", "Good"]);
        let mods = core.mod_manager();
        let mut found: Vec<_> = mods.unreadable_profiles().iter().map(|p| (p.name.to_string(), p.damaged)).collect();
        found.sort();
        assert_eq!(found, [("Cut".to_string(), true), ("Good copy".to_string(), false)]);
        assert!(mods.has_damaged_profile());
        assert_eq!((mods.current_profile(), mods.replaced_profile()), ("Good", None));
        drop(mods);
        // Neither can be switched to, its name stays taken, and nothing in it is touched.
        assert!(core.change_profile("Cut").is_err() && core.change_profile("Good copy").is_err());
        assert_eq!(core.mod_manager().current_profile(), "Good");
        assert_eq!(crate::modpack::free_profile_name(&core, "Good copy"), "Good copy (2)");
        assert_eq!(std::fs::read_to_string(profiles.join("Cut/profile.yml")).unwrap(), "mods: {\"12");
        assert!(profiles.join("Good copy/merged/01007EF00011E000/romfs/Model/A.sbfres").is_file());
        assert!(!profiles.join("Good copy/profile.yml").exists());
    }

    #[test]
    fn a_broken_active_profile_is_replaced() {
        let _turn = crate::util::TEMP_ROOT_TURN.lock();
        for (others, wanted) in [(vec!["Other", "Default"], "Default"), (vec!["Other"], "Other"), (vec![], "Default (2)")] {
            let temp = tempfile::tempdir().unwrap();
            let profiles = temp.path().join("storage/profiles");
            for name in &others {
                write(profiles.join(name).join("profile.yml"), EMPTY);
            }
            let broken = if others.is_empty() { "Default" } else { "Broken" };
            write(profiles.join(broken).join("merged/file"), "part");
            let core = start(temp.path(), broken);
            assert_eq!(core.mod_manager().current_profile(), wanted);
            assert_eq!(core.mod_manager().replaced_profile(), Some(broken));
            assert_eq!(core.settings().profile_dir(), profiles.join(wanted));
            assert!(profiles.join(wanted).join("profile.yml").is_file());
            assert!(!profiles.join(broken).join("profile.yml").exists());
        }
    }

    #[test]
    fn a_copy_is_whole_and_merges_its_own_files() {
        let _turn = crate::util::TEMP_ROOT_TURN.lock();
        let temp = tempfile::tempdir().unwrap();
        let profiles = temp.path().join("storage/profiles");
        write(profiles.join("Good/profile.yml"), EMPTY);
        write(profiles.join("Good/merged/01007EF00011E000/romfs/Model/A.sbfres"), "merged");
        let core = start(temp.path(), "Good");
        core.mod_manager().duplicate_profile("Good", "Good copy").unwrap();
        assert_eq!(names(&core), ["Good", "Good copy"]);
        let made: Vec<_> = std::fs::read_dir(profiles.join("Good copy")).unwrap().map(|f| f.unwrap().file_name()).collect();
        assert_eq!(made, ["profile.yml"]);
        assert_eq!(std::fs::read_dir(temp.path().join("storage/tmp")).unwrap().count(), 0);
        assert!(core.mod_manager().duplicate_profile("Good", "Good copy").is_err());
        core.change_profile("Good copy").unwrap();
        // Changes to one mod aren't merged into a folder that isn't whole, here one a merge cut off left: everything is.
        let left = profiles.join("Good copy/merged/01007EF00011E000/romfs/Model/B.sbfres");
        write(left.clone(), "part");
        assert!(!core.deploy_manager().merged_is_current());
        core.deploy_manager().apply(Some(Default::default())).unwrap();
        assert!(core.deploy_manager().merged_is_current() && !left.exists());
        core.mod_manager().delete_profile("Good").unwrap();
        assert_eq!(names(&core), ["Good copy"]);
        assert!(!profiles.join("Good").exists());
    }

    #[test]
    fn mods_merged_by_another_version_wait_for_a_merge() {
        let _turn = crate::util::TEMP_ROOT_TURN.lock();
        let temp = tempfile::tempdir().unwrap();
        write(temp.path().join("storage/profiles/Good/profile.yml"), EMPTY);
        let core = start(temp.path(), "Good");
        // A new SWMM+: nothing merged, and no mod to merge.
        assert!(!core.deploy_manager().merged_is_current() && !core.deploy_manager().needs_merge());
        let files = temp.path().join("mod");
        write(
            files.join("meta.yml"),
            "api: 0.13.0\nname: Test\nversion: '1'\nauthor: Test\ncategory: Other\ndescription: ''\n\
             platform: !Specific Switch\nurl: null\noption_groups: []\nmasters: {}\n",
        );
        write(files.join("manifest.yml"), "content: []\naoc: []\n");
        let added = core.mod_manager().add(&files, None).unwrap();
        assert!(added.enabled && core.deploy_manager().needs_merge());
        core.deploy_manager().apply(None).unwrap();
        assert!(!core.deploy_manager().needs_merge());
        let state = temp.path().join("storage/profiles/Good/merged/swmm-merge-state");
        let merged = std::fs::read_to_string(&state).unwrap();
        write(state, &merged.replacen("merge ", "merge 0", 1));
        assert!(core.deploy_manager().needs_merge());
        core.mod_manager().set_enabled(added.hash(), false, None).unwrap();
        assert!(!core.deploy_manager().needs_merge());
    }
}
