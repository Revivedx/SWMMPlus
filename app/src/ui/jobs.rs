#![allow(unstable_name_collisions)]
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result};
use swmm_core::{
    bnp::convert_bnp,
    core::Manager,
    mods::Mod,
};
use uk_mod::{
    pack::ModPacker,
    unpack::ModReader,
    Manifest, Meta,
};

use super::Message;
use crate::INTERFACE;

use swmm_i18n::string_ext::LocString;

fn is_probably_a_bnp(path: &Path) -> bool {
    match path
        .extension()
        .and_then(|e| e.to_str().map(|e| e.to_lowercase()))
        .unwrap_or_default()
        .as_str() {
        "" => {
            let is_a_mod = ["content", "aoc", "01007EF00011E000", "01007EF00011F001", "logs"]
                .into_iter()
                .any(|root| path.join(root).exists());
            let has_meta = path.join("info.json").exists();
            is_a_mod && has_meta
        },
        "bnp" => {
            match sevenz_rust::Archive::open(path) {
                Ok(sz) => {
                    let mut is_a_mod = false;
                    let mut has_meta = false;
                    for entry in sz.files.iter() {
                        is_a_mod = is_a_mod || [
                            "content",
                            "aoc",
                            "01007EF00011E000",
                            "01007EF00011F001",
                            "logs"
                        ]
                            .into_iter()
                            .any(|root| entry.name.ends_with(root));
                        has_meta = has_meta || entry.name.ends_with("info.json");
                        if is_a_mod && has_meta {
                            break;
                        }
                    }
                    is_a_mod && has_meta
                },
                Err(_) => false
            }
        },
        "json" => {
            let is_a_mod = ["content", "aoc", "01007EF00011E000", "01007EF00011F001", "logs"]
                .into_iter()
                .any(|root| path.parent().map(|p| p.join(root).exists()).unwrap_or(false));
            let has_meta = path.file_name().map(|f| f == "info.json").unwrap_or(false);
            is_a_mod && has_meta
        }
        _ => false
    }
}

/// Converts a mod file without installing it, for the Compatibility page (SWMM 0.2, by fud).
pub fn test_compat(core: &Manager, path: &Path, id: u64, name: &str, file: &str, downloaded: bool) -> Result<Message> {
    log::info!("Testing how {file} converts…");
    if let Err(e) = swmm_core::savage_wind::current_game_files(&core.settings()) {
        if downloaded {
            swmm_core::util::remove_temp(path);
        }
        return Err(e).context("Compat_NeedsGame".localize().to_string());
    }
    let test = swmm_core::compat::test_file(core, path);
    if downloaded {
        swmm_core::util::remove_temp(path);
    }
    let entry = test.entry(id, name, file);
    swmm_core::compat::remember(&entry)?;
    log::info!("{}: {:?} {}", entry.name, entry.status, entry.reason);
    Ok(Message::CompatTested(Box::new(entry)))
}

pub fn is_modpack(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(swmm_core::modpack::EXTENSION))
}

pub fn import_modpack(core: &Manager, path: &Path) -> Result<Message> {
    log::info!("Importing the modpack {}", path.display());
    let profile = swmm_core::modpack::import(core, path)?;
    Ok(Message::ModpackImported(profile))
}

pub fn export_modpack(core: &Manager, profile: &str, dest: &Path) -> Result<Message> {
    let count = swmm_core::modpack::export(core, profile, dest)?;
    Ok(Message::ModpackSaved(count))
}

pub fn open_mod(core: &Manager, path: &Path, meta: Option<Meta>) -> Result<Message> {
    // A modpack dropped on the window installs as a new profile.
    if is_modpack(path) {
        return import_modpack(core, path);
    }
    let mut scope = swmm_core::util::TempScope::begin();
    let mod_ = read_mod(core, path, meta)?;
    scope.keep(&mod_.path);
    Ok(Message::HandleMod(mod_))
}

pub fn open_downloaded_mod(
    core: &Manager,
    path: &Path,
    source: swmm_core::source::SourceInfo,
) -> Result<Message> {
    let mut scope = swmm_core::util::TempScope::begin();
    let mod_ = read_mod(core, path, None);
    // The download itself isn't needed once it's been read, whatever came of it, unless it's the package itself.
    let is_package = mod_.as_ref().is_ok_and(|m| m.path == path);
    if !is_package && path.starts_with(swmm_core::util::temp_root()) {
        swmm_core::util::remove_temp(path);
    }
    let mod_ = mod_?;
    match swmm_core::source::apply(&mod_.path, &source)
        .and_then(|updated| ModReader::open_peek(updated, vec![]))
    {
        Ok(reader) => {
            scope.keep(&reader.path);
            // The details from GameBanana rename the mod: what it came as goes with it.
            swmm_core::origin::renamed(
                &core.settings().platform_dir(),
                (&mod_.meta.name, &mod_.meta.version),
                (&reader.meta.name, &reader.meta.version),
            );
            Ok(Message::HandleMod(Mod::from_reader(reader)))
        }
        Err(e) => {
            log::warn!("Could not use the GameBanana details for {}: {e:?}", mod_.meta.name);
            scope.keep(&mod_.path);
            Ok(Message::HandleMod(mod_))
        }
    }
}

fn read_mod(core: &Manager, path: &Path, meta: Option<Meta>) -> Result<Mod> {
    let mod_ = read_any_mod(core, path, meta);
    // A Wii U mod was converted on the way: the player is told, with what was converted and what was left out.
    let notes = swmm_core::wiiu::take_notes();
    if mod_.is_ok() && !notes.is_empty() {
        send_message(Message::Notice(format!("{}

{}", "WiiU_Notice".localize(), notes.join("
"))));
    }
    // A mod with code of its own runs it on this PC.
    if swmm_core::import::take_code() && mod_.is_ok() {
        send_message(Message::Notice("Code_Notice".localize().to_string()));
    }
    // And a mod with code patches Savage Wind can't run.
    if swmm_core::import::take_code_patches() && mod_.is_ok() {
        send_message(Message::Notice("CodePatches_Notice".localize().to_string()));
    }
    // So was a mod made for another version of the game.
    if swmm_core::rebase::take_report().is_some() && mod_.is_ok() {
        send_message(Message::Notice("Version_Notice".localize().to_string()));
    }
    mod_
}

fn read_any_mod(core: &Manager, path: &Path, meta: Option<Meta>) -> Result<Mod> {
    log::info!("Opening mod at {}", path.display());
    if is_probably_a_bnp(path) {
        let mod_ = convert_bnp(core, path).context("Failed to convert the BNP mod")?;
        return Ok(Mod::from_reader(
            ModReader::open_peek(mod_, vec![]).context("Failed to open converted mod")?,
        ));
    }
    let direct = if meta.is_none() {
        ModReader::open_peek(path, vec![])
    } else {
        Err(anyhow_ext::anyhow!("Converting with provided details"))
    };
    let mod_ = match direct {
        // A package made for Wii U is converted for the Switch game (SWMM 0.2, by fud).
        Ok(reader) if swmm_core::import::is_wiiu_meta(core, &reader.meta) => {
            log::info!("{} is a package made for Wii U: converting it", path.display());
            let converted = swmm_core::import::convert_any(core, path, None)
                .context("Failed to convert the Wii U package")?;
            Mod::from_reader(ModReader::open_peek(converted, vec![]).context("Failed to open converted mod")?)
        }
        Ok(reader) => Mod::from_reader(reader),
        Err(err) => {
            log::info!("Not a packaged mod ({err}), looking inside it");
            let converted = swmm_core::import::convert_any(core, path, meta).with_context(|| {
                format!(
                    "Failed to open mod {}",
                    path.file_name().and_then(|n| n.to_str()).unwrap_or_default()
                )
            })?;
            Mod::from_reader(
                ModReader::open_peek(converted, vec![]).context("Failed to open converted mod")?,
            )
        }
    };
    Ok(mod_)
}

pub fn apply_changes(core: &Manager, mods: Vec<Mod>, dirty: Option<Manifest>) -> Result<Message> {
    let mod_manager = core.mod_manager();
    log::info!("Applying pending changes to mod configuration");
    if !mods.is_empty() {
        log::info!("Updating mod states");
        mods.iter()
            .try_for_each(|m| -> Result<()> {
                let mod_ = mod_manager
                    .all_mods()
                    .find(|m2| m2.hash() == m.hash())
                    .unwrap();
                if !mod_.state_eq(m) {
                    mod_manager
                        .set_enabled(m.hash(), m.enabled, None)
                        .with_context(|| {
                            format!(
                                "Failed to {} {}",
                                if m.enabled { "enable" } else { "disable" },
                                m.meta.name.as_str()
                            )
                        })?;
                    mod_manager
                        .set_enabled_options(m.hash(), m.enabled_options.clone())
                        .with_context(|| {
                            format!("Failed to update options on {}", m.meta.name.as_str())
                        })?;
                }
                Ok(())
            })
            .context("Failed to update mod state")?;
        log::info!("Updating load order");
        let order = mods.iter().map(|m| m.hash()).collect();
        mod_manager.set_order(order);
        mod_manager
            .save()
            .context("Failed to save mod configuration for current profile")?;
    }
    let dirty = swmm_core::character::store::with_character(core, dirty);
    log::info!("Applying changes");
    let deploy_manager = core.deploy_manager();
    deploy_manager
        .apply(dirty)
        .context("Failed to apply pending mod changes")?;
    if core
        .settings()
        .platform_config()
        .and_then(|c| c.deploy_config.as_ref().map(|c| c.auto))
        .unwrap_or(false)
    {
        log::info!("Deploying changes");
        deploy_manager
            .deploy()
            .context("Failed to deploy update to merged mod(s)")?;
        drop(deploy_manager);
        after_deploy(core);
    }
    log::info!("Done");
    Ok(Message::ResetMods(None))
}

pub static UI_SENDER: std::sync::OnceLock<flume::Sender<Message>> = std::sync::OnceLock::new();
/// To wake a window that is idle: it looks at its messages only when it draws.
pub static UI_CONTEXT: std::sync::OnceLock<swmm_widgets::egui::Context> = std::sync::OnceLock::new();

pub fn send_message(message: Message) {
    if let Some(sender) = UI_SENDER.get() {
        sender.send(message).unwrap_or(());
    }
}

/// Undoes what SWMM's loader left in the game's folder, the user's environment and Steam (savage_wind.rs).
pub fn cleanup_legacy(settings: &swmm_core::settings::Settings) {
    for done in swmm_core::savage_wind::cleanup_legacy(settings) {
        log::info!("SWMM leftovers: {done}");
    }
}

pub fn after_deploy(core: &Manager) {
    use swmm_core::savage_wind;
    let settings = core.settings();
    let Some(overlay) = savage_wind::overlay_dir(&settings) else {
        return;
    };
    match savage_wind::current_game_files(&settings) {
        Ok(game) => match savage_wind::sync_game_folders(&settings, &overlay, &game) {
            Ok(0) => (),
            Ok(count) => log::info!("Prepared {count} new game folder(s) so Savage Wind can load every mod file"),
            Err(e) => log::warn!("Could not prepare the game folders for new mod files: {e:?}"),
        },
        Err(e) => log::warn!("Game files unavailable: {e:?}"),
    }
}

/// After a profile switch: merges the profile's mods again if its merged folder holds other ones (unless it has
/// changes not applied yet, which Apply merges), and compares it with what is deployed.
pub fn refresh_pending(core: Arc<Manager>, unapplied: Manifest) -> Result<Message> {
    let deploy = core.deploy_manager();
    if unapplied.is_empty() {
        match deploy.ensure_merged() {
            Ok(true) => log::info!("Merged the profile's mods again"),
            Ok(false) => (),
            Err(e) => log::warn!("Couldn't merge the profile's mods again: {e:?}"),
        }
    }
    match deploy.reset_pending().and_then(|_| deploy.save()) {
        Ok(()) => log::info!("{} files differ from the deployed profile", deploy.pending_len()),
        Err(e) => log::warn!("Couldn't compare the profile with the deployed files: {e:?}"),
    }
    Ok(Message::ResetMods(Some(unapplied)))
}

pub fn launch_savage_wind(core: &Manager, mods: Vec<Mod>, dirty: Manifest) -> Result<Message> {
    if !dirty.is_empty() {
        log::info!("Applying pending changes before starting Savage Wind");
        apply_changes(core, mods, Some(dirty))?;
    }
    log::info!("Checking the overlay before starting Savage Wind");
    core.deploy_manager()
        .ensure_merged()
        .context("Failed to merge the profile's mods again before starting Savage Wind")?;
    core.deploy_manager()
        .deploy()
        .context("Failed to deploy the mods before starting Savage Wind")?;
    after_deploy(core);
    let settings = core.settings().clone();
    backup_saves_before_launch(&settings);
    let child = swmm_core::savage_wind::launch(&settings)?;
    log::info!("Savage Wind started (process {})", child.id());
    GAME_RUNNING.store(true, std::sync::atomic::Ordering::Relaxed);
    // If it closes with an error, the mods its log names are offered to turn off (SWMM 0.2, by fud).
    let mods: Vec<Mod> = core.mod_manager().all_mods().collect();
    std::thread::spawn(move || watch_game(child, settings, mods));
    Ok(Message::Launched)
}

/// Waits until savagewind.log hasn't changed for 10 s: the game may still be writing it after its process ended.
fn wait_until_log_is_quiet(settings: &swmm_core::settings::Settings) {
    let Some(path) = swmm_core::crash::log_path(settings) else {
        return;
    };
    let start = std::time::Instant::now();
    while start.elapsed() < std::time::Duration::from_secs(12 * 3600) {
        std::thread::sleep(std::time::Duration::from_secs(3));
        let age = std::fs::metadata(&path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .unwrap_or_default();
        if age > std::time::Duration::from_secs(10) {
            break;
        }
    }
}

pub static GAME_RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether a Savage Wind SWMM+ started is still running.
pub fn game_running() -> bool {
    GAME_RUNNING.load(std::sync::atomic::Ordering::Relaxed)
}

fn backup_saves_before_launch(settings: &swmm_core::settings::Settings) {
    if !settings.savage_wind.backup_saves {
        return;
    }
    let Some(dir) = swmm_core::saves::save_dir(settings) else {
        return;
    };
    log::info!("Backing up the saves");
    match swmm_core::saves::backup(&dir, true) {
        Ok(Some(path)) => log::info!("Saves backed up to {}", path.display()),
        Ok(None) => {}
        Err(e) => log::warn!("Couldn't back up the saves: {e:?}"),
    }
}

fn watch_game(mut child: std::process::Child, settings: swmm_core::settings::Settings, mods: Vec<Mod>) {
    let waited = child.wait();
    GAME_RUNNING.store(false, std::sync::atomic::Ordering::Relaxed);
    let Ok(status) = waited else {
        return;
    };
    let exit_ok = status.success();
    log::info!("Savage Wind's process ended ({status})");
    if exit_ok {
        wait_until_log_is_quiet(&settings);
    }
    if let Some(report) = swmm_core::crash::check(&settings, exit_ok, &mods) {
        log::warn!("Savage Wind stopped unexpectedly: {}", report.reason);
        send_message(Message::GameCrashed(Box::new(report)));
    }
}

pub fn open_configuration(core: &Manager, mods: Vec<Mod>, dirty: Manifest) -> Result<Message> {
    if !dirty.is_empty() {
        log::info!("Applying pending changes before opening Savage Wind's Configuration");
        apply_changes(core, mods, Some(dirty))?;
    }
    let child = swmm_core::savage_wind::open_configuration(&core.settings())?;
    log::info!("Savage Wind's Configuration opened (process {}), closing SWMM+", child.id());
    Ok(Message::Quit)
}

pub fn sw_auto_detect(core: Arc<Manager>) -> Result<Message> {
    let result = {
        let mut settings = core.settings_mut();
        let result = swmm_core::savage_wind::auto_configure(&mut settings);
        settings.save()?;
        result
    };
    core.reload()?;
    let result = result?;
    log::info!("Savage Wind auto-detect: {:?}", result);
    send_message(Message::Toast(if result.changed() {
        "SW_AutoDetect_Done".localize().into()
    } else {
        "SW_AutoDetect_Nothing".localize().into()
    }));
    Ok(Message::HandleSettings)
}

pub struct PackageJob {
    pub source: PathBuf,
    pub dest: PathBuf,
    pub meta: Meta,
}

pub fn package_mod(core: &Manager, builder: PackageJob) -> Result<Message> {
    core.follow_game_files()?;
    let Some(dump) = core.settings().dump() else {
        anyhow::bail!("No dump for current platform")
    };
    ModPacker::new(
        builder.source,
        builder.dest,
        Some(builder.meta),
        [dump].into_iter().collect(),
    )
    .context("Failed to initialize mod packager")?
    .pack()
    .context("Failed to package mod")?;
    Ok(Message::Noop)
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
enum IpcMessage {
    OpenMod(PathBuf),
}

fn forward_to_ui(message: Message) {
    std::thread::spawn(move || {
        let mut sender = UI_SENDER.get();
        while sender.is_none() {
            std::thread::sleep(std::time::Duration::from_millis(50));
            sender = UI_SENDER.get();
        }
        if let Some(sender) = sender {
            sender.send(message).unwrap_or(());
        }
        if let Some(ctx) = UI_CONTEXT.get() {
            ctx.request_repaint();
        }
    });
}

pub fn wait_ipc() {
    std::thread::spawn(|| match INTERFACE.claim() {
        Ok(sock) => {
            let mut buf = [0; 4096];
            loop {
                match sock.recv(&mut buf) {
                    Ok(len) => match serde_json::from_slice::<IpcMessage>(&buf[..len]) {
                        Ok(IpcMessage::OpenMod(path)) => forward_to_ui(Message::OpenMod(path)),
                        Err(e) => log::warn!("Ignored a broken message from another SWMM window: {e}"),
                    },
                    Err(e) => log::error!("IPC error: {e}"),
                }
            }
        }
        Err(e) => log::warn!("Another SWMM window may already be open: {e}"),
    });
}

/// Whether an SWMM+ window is open to take a mod: it holds the port. A message sent to nobody (UDP) succeeds too.
fn window_listens(interface: &ssilide::Interface) -> bool {
    interface.claim().is_err_and(|e| e.kind() == std::io::ErrorKind::AddrInUse)
}

pub fn handle_mod_arg(path: PathBuf) {
    if !path.exists() {
        return;
    }
    if window_listens(&INTERFACE) {
        if let Ok(client) = INTERFACE.connect() {
            if let Ok(buf) = serde_json::to_vec(&IpcMessage::OpenMod(path.clone())) {
                if client.send(&buf).is_ok() {
                    std::process::exit(0);
                }
            }
        }
    }
    log::info!("Opening mod at {} for installation", path.display());
    forward_to_ui(Message::OpenMod(path));
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use swmm_core::{
        core::Manager,
        savage_wind,
        settings::{DeployConfig, PlatformSettings, Settings},
    };

    #[test]
    fn the_tests_have_folders_of_their_own() {
        for path in [Settings::path(), Settings::config_dir(), &swmm_core::settings::default_storage()] {
            assert!(path.starts_with(swmm_core::places::test_folder()), "{}", path.display());
        }
    }

    #[test]
    fn a_mod_is_handed_over_only_to_an_open_window() {
        let port = std::net::UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let interface = ssilide::Interface::new(port);
        assert!(!super::window_listens(&interface));
        let window = interface.claim().unwrap();
        assert!(super::window_listens(&interface));
        drop(window);
        assert!(!super::window_listens(&interface));
    }

    /// With made-up game files in a temporary folder, never with the settings of the SWMM+ this PC has
    /// (`Manager::init`): this merges and deploys.
    #[test]
    fn remerge() {
        let temp = tempfile::tempdir().unwrap();
        let (game, storage, overlay) = (temp.path().join("game"), temp.path().join("storage"), temp.path().join("overlay"));
        for (file, data) in [("System/Version.txt", "1.9.0"), ("Map/MainField/A-1/A-1.00_Clustering.sblwp", "map")] {
            let file = game.join("extracted/romfs").join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, data).unwrap();
        }
        let mut settings = Settings { storage_dir: storage.clone(), ..Default::default() };
        settings.savage_wind.data_dir = Some(game.clone());
        // (SAVAGEWIND_DATA_ROOT would win over it)
        assert_eq!(savage_wind::data_root(&settings.savage_wind).as_ref(), Some(&game));
        settings.switch_config = Some(PlatformSettings {
            language: Default::default(),
            profile: "Default".into(),
            dump: savage_wind::build_dump(&game, &savage_wind::game_files(&game).unwrap()).unwrap(),
            deploy_config: Some(DeployConfig { output: overlay.clone(), ..Default::default() }),
        });
        let core = Manager::with_settings(std::sync::Arc::new(parking_lot::RwLock::new(settings))).unwrap();
        // Left by a mod turned off since.
        let left = [core.settings().merged_dir().join("01007EF00011E000/romfs/Model/Old.sbfres"), overlay.join("Model/Old.sbfres")];
        for file in &left {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "old").unwrap();
        }
        super::apply_changes(&core, vec![], None).unwrap();
        assert!(left.iter().all(|file| !file.exists()));
        assert!(core.deploy_manager().merged_is_current() && !core.deploy_manager().pending());
        assert!(storage.join("pending.yml").is_file());
    }
}
