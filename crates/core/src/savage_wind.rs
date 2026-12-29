use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    process::{Child, Command},
    sync::Arc,
};

use anyhow_ext::{Context, Result};
use fs_err as fs;
use parking_lot::RwLock;
use uk_content::prelude::Endian;
use uk_reader::ResourceReader;

use uk_content::constants::Language;

use crate::game_dir::{self, GameDir, NupProblem};
use crate::settings::{DeployConfig, Platform, PlatformSettings, SavageWindSettings, Settings};

pub const OVERLAY_ENV: &str = "SAVAGEWIND_ROMFS_OVERLAY";

pub const DATA_ROOT_ENV: &str = "SAVAGEWIND_DATA_ROOT";

pub const SUPPORTED_VERSIONS: &[&str] = &["1.9.0", "1.8.2"];

pub const AOC_MAX: usize = 8;

#[cfg(windows)]
pub const EXE_NAMES: &[&str] = &["savagewind.exe", "SavageWind.exe"];
#[cfg(target_os = "macos")]
pub const EXE_NAMES: &[&str] = &["Savage Wind.app", "savagewind"];
#[cfg(all(unix, not(target_os = "macos")))]
pub const EXE_NAMES: &[&str] = &["savagewind", "Savage_Wind.AppImage"];

pub fn is_savage_wind_exe(path: &Path) -> bool {
    let Some(name) = path.file_name().map(|n| n.to_string_lossy().to_lowercase()) else {
        return false;
    };
    let squashed: std::string::String = name.chars().filter(|c| c.is_alphanumeric() || *c == '.').collect();
    // An AppImage only runs on Linux: elsewhere it isn't the game's executable, whatever its name.
    EXE_NAMES.iter().any(|n| n.to_lowercase() == name)
        || (cfg!(all(unix, not(target_os = "macos"))) && squashed.contains("savagewind") && name.ends_with(".appimage"))
}

fn same_file(a: &Path, b: &Path) -> bool {
    a == b
        || matches!(
            (std::fs::canonicalize(a), std::fs::canonicalize(b)),
            (Ok(x), Ok(y)) if x == y
        )
}

// Finds Savage Wind wherever it is: a running copy first, then Steam libraries, the usual folders and every local
// drive, a few folders deep, preferring a copy that's set up (SWMM 0.2.x, by fud).
const SKIP_DIRS: &[&str] = &[
    "windows",
    "$recycle.bin",
    "system volume information",
    "programdata",
    "appdata",
    "node_modules",
    "winsxs",
    "recovery",
    "perflogs",
    "microsoft",
    "windowsapps",
    "common files",
];

fn names_the_game(name: &str) -> bool {
    name.chars().filter(|c| c.is_alphanumeric()).collect::<std::string::String>().to_lowercase().contains("savage")
}

struct Search {
    seen: std::collections::HashSet<PathBuf>,
    found: Vec<PathBuf>,
    budget: usize,
}

impl Search {
    fn visit(&mut self, dir: &Path, depth: usize) {
        if self.budget == 0 || self.found.len() >= 12 || !self.seen.insert(dir.to_path_buf()) {
            return;
        }
        self.budget -= 1;
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        let mut subs = Vec::new();
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            let path = entry.path();
            if is_savage_wind_exe(&path) && (kind.is_file() || cfg!(target_os = "macos") && kind.is_dir()) {
                if !self.found.contains(&path) {
                    self.found.push(path);
                }
            } else if kind.is_dir() {
                subs.push(path);
            }
        }
        for sub in subs {
            let name = sub.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
            if name.starts_with('.') || name.starts_with('$') || SKIP_DIRS.contains(&name.as_str()) {
                continue;
            }
            let next = if names_the_game(&name) {
                depth.max(4) - 1
            } else if depth > 0 {
                depth - 1
            } else {
                continue;
            };
            self.visit(&sub, next);
        }
    }
}

pub fn running_executable() -> Option<PathBuf> {
    if crate::places::in_tests() {
        return None;
    }
    #[cfg(windows)]
    {
        crate::process::find_by_name(EXE_NAMES)
            .into_iter()
            .find(|p| p.is_file() && is_savage_wind_exe(p))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::fs::read_dir("/proc")
            .ok()?
            .flatten()
            .filter_map(|e| std::fs::read_link(e.path().join("exe")).ok())
            .find(|p| is_savage_wind_exe(p))
    }
    #[cfg(target_os = "macos")]
    {
        None
    }
}

fn steam_libraries() -> Vec<PathBuf> {
    if crate::places::in_tests() {
        return Vec::new();
    }
    let mut roots: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        for var in ["ProgramFiles(x86)", "ProgramFiles"] {
            if let Some(dir) = std::env::var_os(var) {
                roots.push(PathBuf::from(dir).join("Steam"));
            }
        }
    } else if let Some(home) = crate::places::home_dir() {
        roots.push(home.join(".steam/steam"));
        roots.push(home.join(".local/share/Steam"));
        roots.push(home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam"));
        roots.push(home.join("Library/Application Support/Steam"));
    }
    let mut libraries: Vec<PathBuf> = Vec::new();
    for root in roots {
        let Ok(text) = std::fs::read_to_string(root.join("steamapps").join("libraryfolders.vdf")) else { continue };
        libraries.push(root.join("steamapps").join("common"));
        for line in text.lines() {
            let mut parts = line.split('"').filter(|p| !p.trim().is_empty());
            if parts.next().map(str::trim) == Some("path")
                && let Some(path) = parts.next()
            {
                let library = PathBuf::from(path.replace("\\\\", "\\")).join("steamapps").join("common");
                if !libraries.contains(&library) {
                    libraries.push(library);
                }
            }
        }
    }
    libraries
}

#[cfg(windows)]
fn local_drives() -> Vec<PathBuf> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDriveTypeW(root: *const u16) -> u32;
    }
    (b'A'..=b'Z')
        .map(|letter| format!("{}:\\", letter as char))
        .filter(|root| {
            let wide: Vec<u16> = root.encode_utf16().chain(Some(0)).collect();
            let kind = unsafe { GetDriveTypeW(wide.as_ptr()) };
            kind == 2 || kind == 3
        })
        .map(PathBuf::from)
        .collect()
}

fn search_roots() -> Vec<(PathBuf, usize)> {
    if crate::places::in_tests() {
        return Vec::new();
    }
    let mut roots: Vec<(PathBuf, usize)> = Vec::new();
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
        if let Some(parent) = dir.parent() {
            roots.push((parent.to_path_buf(), 2));
        }
        roots.push((dir, 1));
    }
    for library in steam_libraries() {
        roots.push((library, 2));
    }
    for dir in [crate::places::download_dir(), crate::places::desktop_dir(), crate::places::document_dir()].into_iter().flatten() {
        roots.push((dir, 2));
    }
    if let Some(home) = crate::places::home_dir() {
        roots.push((home.join("Games"), 3));
        roots.push((home.join("Applications"), 2));
        roots.push((home, 1));
    }
    #[cfg(windows)]
    {
        for var in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(dir) = std::env::var_os(var) {
                roots.push((PathBuf::from(dir), 2));
            }
        }
        if let Some(dir) = crate::places::data_local_dir() {
            roots.push((dir.join("Programs"), 2));
        }
        for drive in local_drives() {
            roots.push((drive.join("Games"), 3));
            roots.push((drive, 2));
        }
    }
    #[cfg(target_os = "macos")]
    roots.push((PathBuf::from("/Applications"), 1));
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        roots.push((PathBuf::from("/opt"), 2));
        roots.push((PathBuf::from("/run/media"), 3));
        roots.push((PathBuf::from("/media"), 3));
        roots.push((PathBuf::from("/mnt"), 3));
    }
    roots
}

fn rank(exe: &Path) -> (bool, std::time::SystemTime) {
    let ready = exe.parent().is_some_and(|dir| dir.join("extracted").is_dir());
    let modified = std::fs::metadata(exe).and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
    (ready, modified)
}

pub fn detect_executable() -> Option<PathBuf> {
    if let Some(exe) = running_executable() {
        return Some(exe);
    }
    let mut search = Search {
        seen: Default::default(),
        found: Vec::new(),
        budget: 20_000,
    };
    for (root, depth) in search_roots() {
        search.visit(&root, depth);
        if search.found.iter().any(|exe| rank(exe).0) {
            break;
        }
    }
    log::debug!("Savage Wind candidates: {:?}", search.found);
    search.found.into_iter().max_by_key(|exe| rank(exe))
}

pub fn data_root(config: &SavageWindSettings) -> Option<PathBuf> {
    if let Some(root) = std::env::var_os(DATA_ROOT_ENV).filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(root));
    }
    if let Some(dir) = config.data_dir.as_ref().filter(|p| !p.as_os_str().is_empty()) {
        return Some(dir.clone());
    }
    let exe_dir = config
        .executable
        .as_ref()
        .filter(|p| !p.as_os_str().is_empty())
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    if let Some(dir) = exe_dir.as_ref() {
        if dir.join("extracted").is_dir() {
            return Some(dir.clone());
        }
    }
    #[cfg(windows)]
    {
        exe_dir
    }
    #[cfg(target_os = "macos")]
    {
        let _ = exe_dir;
        crate::places::home_dir().map(|h| h.join("Library/Application Support/local.savagewind"))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = exe_dir;
        if let Some(home) = config.executable.as_deref().and_then(appimage_portable_home) {
            return Some(home.join(".local/share/savagewind"));
        }
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| crate::places::home_dir().map(|h| h.join(".local/share")))
            .map(|d| d.join("savagewind"))
    }
}

/// A portable AppImage (run with `--appimage-portable-home`) keeps its home in `<name>.AppImage.home` beside it.
#[cfg(all(unix, not(target_os = "macos")))]
fn appimage_portable_home(exe: &Path) -> Option<PathBuf> {
    let name = exe.file_name()?.to_str()?;
    if !name.to_ascii_lowercase().ends_with(".appimage") {
        return None;
    }
    Some(exe.with_file_name(format!("{name}.home"))).filter(|home| home.is_dir())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameFiles {

    pub romfs: GameDir,

    pub aoc: Option<GameDir>,

    pub all_aoc: Vec<GameDir>,

    pub version: Option<String>,

    pub aoc_version: Option<String>,
}

impl GameFiles {
    #[inline]
    /// The folders the game's files are in: the base game's, then the DLC's, newest first.
    pub fn folders(&self) -> Vec<GameDir> {
        let mut folders = vec![self.romfs.clone()];
        folders.extend(self.all_aoc.iter().rev().cloned());
        folders
    }

    pub fn is_supported_version(&self) -> bool {
        self.version
            .as_deref()
            .map(|v| SUPPORTED_VERSIONS.contains(&v))
            .unwrap_or(false)
    }

    pub fn describe(&self) -> String {
        let mut text = self.version.clone().unwrap_or_else(|| "unknown version".into());
        if let Some(aoc) = self.aoc_version.as_ref() {
            text.push_str(" + DLC ");
            text.push_str(aoc);
        } else if self.aoc.is_some() {
            text.push_str(" + DLC");
        }
        text
    }
}

fn read_version(dir: &GameDir, file: &str) -> Option<String> {
    dir.read(Path::new("System").join(file))
        .ok()
        .and_then(|d| String::from_utf8(d).ok())
        .map(|s| s.trim().trim_matches(char::from(0)).to_string())
        .filter(|s| !s.is_empty())
}

fn aoc_romfs(dir: &Path) -> Option<PathBuf> {
    [dir.to_path_buf(), dir.join("romfs")]
        .into_iter()
        .find(|d| d.join("System").join("AocVersion.txt").is_file() || d.join("Pack").is_dir())
}

pub fn game_files(data_root: &Path) -> Result<GameFiles> {
    let extracted = data_root.join("extracted");
    // A romfs folder is what Savage Wind plays from when there is one. Without it, the .nup it was set up with.
    let folder = extracted.join("romfs");
    let nup = if folder.is_dir() { None } else { game_dir::mounted(data_root)? };
    let romfs = match nup.as_ref() {
        Some(nup) => GameDir::in_nup(nup, "romfs"),
        None => folder.is_dir().then(|| GameDir::folder(folder)),
    };
    let Some(romfs) = romfs else {
        anyhow_ext::bail!(
            "No game files found in {}. Set up your game files in Savage Wind first (the folder should contain \
             extracted\\romfs).",
            data_root.display()
        );
    };
    let version = read_version(&romfs, "Version.txt");
    let mut all_aoc = Vec::new();
    for index in 1..=AOC_MAX {
        let in_nup = nup.as_ref().and_then(|nup| match index {
            1 => GameDir::in_nup(nup, "aoc1"),
            2 => GameDir::in_nup(nup, "aoc2"),
            _ => None,
        });
        let dir = in_nup.or_else(|| aoc_romfs(&extracted.join(format!("aoc{index}"))).map(GameDir::folder));
        all_aoc.extend(dir);
    }

    let aoc = all_aoc
        .iter()
        .rev()
        .find(|d| d.is_file("Pack/AocMainField.pack"))
        .or_else(|| all_aoc.last())
        .cloned();
    let aoc_version = aoc
        .as_ref()
        .and_then(|d| read_version(d, "AocVersion.txt"));
    Ok(GameFiles {
        romfs,
        aoc,
        all_aoc,
        version,
        aoc_version,
    })
}

pub fn current_game_files(settings: &Settings) -> Result<GameFiles> {
    let root = data_root(&settings.savage_wind)
        .context("Savage Wind's data folder is unknown. Choose savagewind.exe or the game data folder in Settings first.")?;
    game_files(&root)
}

/// Whether the .nup the game files are in is still there (true when they aren't in one). It can wait for a disk or a
/// network, so not for the window's thread.
pub fn nup_there(settings: &Settings) -> bool {
    data_root(&settings.savage_wind).is_none_or(|root| crate::game_dir::nup_there(&root))
}

/// Whether the game files are set up, but in a .nup that can't be used now.
pub fn is_nup_problem(e: &anyhow_ext::Error) -> bool {
    e.chain().any(|c| c.is::<NupProblem>())
}

/// What the merger's reader is called for these game files.
fn dump_host(game: &GameFiles) -> &Path {
    match (game.romfs.as_folder(), game.aoc.as_ref()) {
        (Some(romfs), Some(_)) => romfs.parent().unwrap_or(romfs),
        _ => game.romfs.path(),
    }
}

/// Before a merge or a conversion: an error when the game's .nup can't be used now, instead of going on as if there
/// were no game files. And the merger gets the files Savage Wind plays from now, if it was set up again (from a folder
/// to a .nup, or the other way round) while SWMM+ was open.
pub fn follow_game_files(settings: &RwLock<Settings>) -> Result<()> {
    let (root, game) = {
        let settings = settings.try_read().context("Could not read settings")?;
        let game = match current_game_files(&settings) {
            Ok(game) => game,
            Err(e) if is_nup_problem(&e) => return Err(e),
            Err(_) => return Ok(()),
        };
        match settings.switch_config.as_ref() {
            Some(config) if config.dump.source().host_path() != dump_host(&game) => {}
            _ => return Ok(()),
        }
        (data_root(&settings.savage_wind).unwrap_or_default(), game)
    };
    let dump = build_dump(&root, &game)?;
    if let Some(mut settings) = settings.try_write()
        && let Some(config) = settings.switch_config.as_mut()
    {
        log::info!("The game files are in {} now", dump.source().host_path().display());
        config.dump = dump;
    }
    Ok(())
}

pub fn build_dump(data_root: &Path, game: &GameFiles) -> Result<Arc<ResourceReader>> {
    let Some(romfs) = game.romfs.as_folder() else {
        return Ok(Arc::new(game_dir::nup_reader(data_root, game.romfs.path())?));
    };
    Ok(Arc::new(
        ResourceReader::from_unpacked_dirs(
            Some(romfs),
            None::<&Path>,
            game.aoc.as_ref().and_then(GameDir::as_folder),
            Endian::Little,
        )
        .with_context(|| format!("Could not read the game files in {}", romfs.display()))?,
    ))
}

pub fn game_language(data_root: &Path) -> Option<Language> {
    let ini = std::fs::read_to_string(data_root.join("savagewind.ini")).ok()?;
    ini.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        if key.trim() != "text_language" {
            return None;
        }
        let value = value.trim().trim_matches('"');
        Language::iter().copied().find(|l| l.to_str() == value)
    })
}

pub fn default_overlay_dir(settings: &Settings) -> PathBuf {
    settings.get_platform_dir(Platform::Switch).join("overlay")
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AutoConfig {
    pub found_executable: bool,
    pub configured_dump: bool,
    pub configured_deploy: bool,
}

impl AutoConfig {
    #[inline]
    pub fn changed(&self) -> bool {
        self.found_executable || self.configured_dump || self.configured_deploy
    }
}

pub fn auto_configure(settings: &mut Settings) -> Result<AutoConfig> {
    let mut result = AutoConfig::default();
    settings.current_mode = Platform::Switch;
    let has_exe = settings
        .savage_wind
        .executable
        .as_ref()
        .map(|p| !p.as_os_str().is_empty())
        .unwrap_or(false);
    if !has_exe {
        if let Some(exe) = detect_executable() {
            log::info!("Found Savage Wind at {}", exe.display());
            settings.savage_wind.executable = Some(exe);
            result.found_executable = true;
        }
    }
    let game = current_game_files(settings)?;
    if !game.is_supported_version() {
        log::warn!(
            "Savage Wind's game files say version {:?}; Savage Wind supports {:?}",
            game.version,
            SUPPORTED_VERSIONS
        );
    }

    let needs_dump = match settings.switch_config.as_ref() {
        Some(config) => config.dump.source().host_path() != dump_host(&game),
        None => true,
    };
    let root = data_root(&settings.savage_wind).unwrap_or_default();
    let language = game_language(&root).unwrap_or_default();
    let default_overlay = default_overlay_dir(settings);
    match settings.switch_config.as_mut() {
        Some(config) => {
            if needs_dump {
                config.dump = build_dump(&root, &game)?;
                result.configured_dump = true;
            }
            if config.deploy_config.is_none() {
                config.deploy_config = Some(DeployConfig {
                    output: default_overlay,
                    ..Default::default()
                });
                result.configured_deploy = true;
            }
        }
        None => {
            settings.switch_config = Some(PlatformSettings {
                language,
                profile: "Default".into(),
                dump: build_dump(&root, &game)?,
                deploy_config: Some(DeployConfig {
                    output: default_overlay,
                    ..Default::default()
                }),
            });
            result.configured_dump = true;
            result.configured_deploy = true;
        }
    }
    Ok(result)
}

pub fn overlay_dir(settings: &Settings) -> Option<PathBuf> {
    settings
        .platform_config()
        .and_then(|c| c.deploy_config.as_ref())
        .map(DeployConfig::overlay_dir)
        .filter(|p| !p.as_os_str().is_empty())
}

/// Moves the mod folder (the overlay Savage Wind reads) into the storage folder when it is still the one of the old
/// storage folder or of the default one: setting another storage folder, for example on another drive, left it behind.
/// A mod folder the player chose elsewhere stays. Returns whether it moved.
pub fn follow_storage(settings: &mut Settings, old_storage: &Path) -> bool {
    let target = default_overlay_dir(settings);
    let Some(config) = settings.platform_config_mut().and_then(|c| c.deploy_config.as_mut()) else {
        return false;
    };
    if same_file(&config.output, &target) {
        return false;
    }
    let stale = [
        old_storage.join("overlay"),
        crate::settings::default_storage().join("overlay"),
    ];
    if !stale.iter().any(|p| same_file(&config.output, p)) {
        return false;
    }
    log::info!("Moving the mod folder from {} to {}", config.output.display(), target.display());
    config.output = target;
    true
}

fn has_files(dir: &Path) -> bool {
    std::fs::read_dir(dir)
        .map(|mut entries| entries.next().is_some())
        .unwrap_or(false)
}

// SWMM put a loader DLL (pdh.dll) next to savagewind.exe, set SAVAGEWIND_ROMFS_OVERLAY for the whole user session
// and wrote it into Steam's shortcuts, so the game found the mods when started on its own. SWMM+ puts nothing in the
// game's folder or the user's environment: Savage Wind reads SWMM+'s deploy folder itself (its Mods tab), and Play
// here passes the variable to that one process only (launch_command). cleanup_legacy undoes what SWMM left behind.
const LEGACY_LOADER_DLL: &str = "pdh.dll";
const LEGACY_LOADER_CONFIG: &str = "loader.ini";
const LOADER_MARKER: &[u8] = b"SWMM-Loader";
const LEGACY_LOADER_FILES: &[&str] = &["swmm.ini", "swmm_hook.log"];

fn is_our_loader(path: &Path) -> bool {
    std::fs::read(path)
        .map(|b| {
            b.windows(LOADER_MARKER.len()).any(|w| w == LOADER_MARKER)
                || b.windows(24).any(|w| w == b"SavageWindModManagerHook")
        })
        .unwrap_or(false)
}

fn game_dir(settings: &Settings) -> Option<PathBuf> {
    settings
        .savage_wind
        .executable
        .as_ref()
        .filter(|p| p.is_file())
        .and_then(|p| p.parent().map(Path::to_path_buf))
}

/// Removes what SWMM's loader left: its DLL next to savagewind.exe (only when it carries SWMM's marker), its files,
/// the persistent SAVAGEWIND_ROMFS_OVERLAY and the Steam shortcuts' copy of it. Safe to run every start; returns what
/// it removed, for the log.
pub fn cleanup_legacy(settings: &Settings) -> Vec<std::string::String> {
    let mut done = Vec::new();
    if let Some(dir) = game_dir(settings) {
        let dll = dir.join(LEGACY_LOADER_DLL);
        if dll.is_file() && is_our_loader(&dll) && std::fs::remove_file(&dll).is_ok() {
            done.push(format!("removed SWMM's loader {}", dll.display()));
        }
        for name in LEGACY_LOADER_FILES {
            let path = dir.join(name);
            if path.is_file() && std::fs::remove_file(&path).is_ok() {
                done.push(format!("removed {}", path.display()));
            }
        }
    }
    let config = Settings::config_dir().join(LEGACY_LOADER_CONFIG);
    if config.is_file() && std::fs::remove_file(&config).is_ok() {
        done.push(format!("removed {}", config.display()));
    }
    if legacy_env_present() {
        match clear_persistent_env() {
            Ok(()) => done.push(format!("cleared the persistent {OVERLAY_ENV}")),
            Err(e) => log::warn!("Couldn't clear the persistent {OVERLAY_ENV}: {e:?}"),
        }
    }
    if cfg!(target_os = "linux") && !crate::places::in_tests() {
        let _ = Command::new("systemctl").args(["--user", "unset-environment", OVERLAY_ENV]).status();
        let exe = settings.savage_wind.executable.clone();
        match crate::steam::update_shortcuts(OVERLAY_ENV, None, |path| {
            is_savage_wind_exe(path) || exe.as_deref().is_some_and(|e| same_file(e, path))
        }) {
            Ok(0) => (),
            Ok(n) => done.push(format!("removed {OVERLAY_ENV} from {n} Steam shortcut(s)")),
            Err(e) => log::warn!("Couldn't check the Steam shortcuts: {e:?}"),
        }
    }
    done
}

fn created_dirs_record(settings: &Settings) -> PathBuf {
    settings.storage_dir.join("game-folders.txt")
}

pub fn sync_game_folders(settings: &Settings, overlay: &Path, game: &GameFiles) -> Result<usize> {
    let Some(romfs) = game.romfs.as_folder() else {
        // Nothing is made for a .nup: a romfs folder beside its record would be what Savage Wind plays from. The
        // versions that play from a .nup add a mod's new folders themselves.
        return Ok(0);
    };
    let record = created_dirs_record(settings);
    let mut previous: Vec<PathBuf> = std::fs::read_to_string(&record)
        .map(|t| t.lines().filter(|l| !l.is_empty()).map(PathBuf::from).collect())
        .unwrap_or_default();
    previous.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
    for dir in &previous {
        let _ = std::fs::remove_dir(dir);
    }
    let mut needed: BTreeSet<PathBuf> = BTreeSet::new();
    for issue in validate_overlay(overlay, game) {
        if let Some(rest) = issue.missing_dir.strip_prefix("aoc/0010/") {
            for aoc in game.all_aoc.iter().filter_map(GameDir::as_folder) {
                needed.insert(aoc.join(rest));
            }
        } else {
            needed.insert(romfs.join(&issue.missing_dir));
        }
    }
    let mut created: BTreeSet<PathBuf> = previous.into_iter().filter(|p| p.is_dir()).collect();
    for dir in &needed {
        let mut current = dir.clone();
        while !current.exists() {
            created.insert(current.clone());
            if !current.pop() {
                break;
            }
        }
        fs::create_dir_all(dir)?;
    }
    let remaining: Vec<std::string::String> = created
        .iter()
        .filter(|p| p.is_dir())
        .map(|p| p.display().to_string())
        .collect();
    if remaining.is_empty() {
        if record.exists() {
            let _ = std::fs::remove_file(&record);
        }
    } else {
        fs::write(&record, remaining.join("\n"))?;
    }
    Ok(needed.len())
}

pub fn launch_command(settings: &Settings) -> Result<Command> {
    let config = &settings.savage_wind;
    let exe = config
        .executable
        .as_ref()
        .filter(|p| !p.as_os_str().is_empty())
        .context("Savage Wind's executable isn't set. Choose it on the Settings page.")?;
    if !exe.exists() {
        anyhow_ext::bail!("Savage Wind's executable was not found at {}", exe.display());
    }
    #[cfg(windows)]
    if !exe.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) {
        anyhow_ext::bail!(
            "{} isn't a Windows program. Choose savagewind.exe on the Settings page.",
            exe.display()
        );
    }
    #[cfg(target_os = "macos")]
    let mut command = if exe.extension().map(|e| e == "app").unwrap_or(false) {
        let mut c = Command::new("open");
        c.arg("-W").arg("-a").arg(exe).arg("--args");
        c
    } else {
        Command::new(exe)
    };
    #[cfg(not(target_os = "macos"))]
    let mut command = Command::new(exe);
    if let Some(dir) = exe.parent() {
        command.current_dir(dir);
    }
    match overlay_dir(settings).filter(|d| has_files(d)) {
        Some(overlay) => {
            log::info!("Starting Savage Wind with {}={}", OVERLAY_ENV, overlay.display());
            command.env(OVERLAY_ENV, &overlay);
        }
        None => {
            log::info!("No mods deployed, starting Savage Wind without an overlay");
            command.env_remove(OVERLAY_ENV);
        }
    }

    command.env("SWMM_LAUNCHED", "1");
    Ok(command)
}

pub fn launch(settings: &Settings) -> Result<Child> {
    let mut command = launch_command(settings)?;
    command.spawn().context("Failed to start Savage Wind")
}

/// Starts Savage Wind's Configuration window as a process of its own, so that it outlives SWMM+.
pub fn open_configuration(settings: &Settings) -> Result<Child> {
    let mut command = launch_command(settings)?;
    command.arg("--config").env_remove("SWMM_LAUNCHED");
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        command.creation_flags(CREATE_NEW_PROCESS_GROUP);
    }
    command.spawn().context("Failed to open Savage Wind's Configuration")
}

/// Whether SWMM's persistent SAVAGEWIND_ROMFS_OVERLAY is still set for the user (Windows: HKCU\Environment;
/// elsewhere: its environment.d file).
fn legacy_env_present() -> bool {
    if crate::places::in_tests() {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        Command::new("reg")
            .args(["query", r"HKCU\Environment", "/v", OVERLAY_ENV])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }
    #[cfg(not(windows))]
    {
        crate::places::config_dir()
            .map(|d| d.join("environment.d").join("60-savagewind-overlay.conf").exists())
            .unwrap_or(false)
    }
}

fn clear_persistent_env() -> Result<()> {
    if crate::places::in_tests() {
        anyhow_ext::bail!("Not from a test");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        Command::new("reg")
            .args(["delete", r"HKCU\Environment", "/v", OVERLAY_ENV, "/f"])
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .context("Failed to run reg")?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let file = crate::places::config_dir()
            .context("No config folder")?
            .join("environment.d")
            .join("60-savagewind-overlay.conf");
        if file.exists() {
            fs::remove_file(&file)?;
        }
        Ok(())
    }
}

const RSTB_PATH: &str = "System/Resource/ResourceSizeTable.product.srsizetable";

pub(crate) fn rstb_name(path: &str) -> String {
    match path.rfind('.') {
        Some(dot)
            if path[dot + 1..].starts_with('s')
                && &path[dot..] != ".sarc"
                && !path[dot..].contains('/') =>
        {
            format!("{}{}", &path[..dot + 1], &path[dot + 2..])
        }
        _ => path.to_string(),
    }
}

pub(crate) fn walk_files(root: &Path, dir: &Path, out: &mut Vec<(String, u64)>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.filter_map(|e| e.ok()) {
        let path = entry.path();
        match entry.file_type() {
            Ok(t) if t.is_dir() => walk_files(root, &path, out),
            Ok(_) => {
                if let (Ok(rel), Ok(meta)) = (path.strip_prefix(root), entry.metadata()) {
                    out.push((rel.to_string_lossy().replace('\\', "/"), meta.len()));
                }
            }
            Err(_) => {}
        }
    }
}

// Sizes for the ResourceSizeTable measured from the files as they're deployed, so converted and rebuilt files get
// enough room in the game's resource heaps (SWMM 0.2.x, by fud).
#[derive(Clone, Copy)]
enum RstbRule {
    Over(u32),
    Line(f64, u32),
    Scale(f64),
}

const RSTB_BASE: u32 = 448;

const RSTB_RULES: &[(&str, RstbRule)] = &[
    ("Tex.bfres", RstbRule::Over(8192)),
    ("bitemico", RstbRule::Over(8192)),
    ("bmaptex", RstbRule::Over(8192)),
    ("bstftex", RstbRule::Over(8192)),
    ("breviewtex", RstbRule::Over(8192)),
    ("bmapopen", RstbRule::Over(8192)),
    ("jpg", RstbRule::Over(8192)),
    ("bfarc", RstbRule::Over(8192)),
    ("blarc", RstbRule::Over(4096)),
    ("esetlist", RstbRule::Over(16736)),
    ("genvb", RstbRule::Over(6624)),
    ("hktmrb", RstbRule::Over(1344)),
    ("bars", RstbRule::Over(840)),
    ("bactorpack", RstbRule::Over(576)),
    ("beventpack", RstbRule::Over(512)),
    ("stats", RstbRule::Over(512)),
    ("sarc", RstbRule::Over(552)),
    ("byml", RstbRule::Over(456)),
    ("bxml", RstbRule::Over(2424)),
    ("baischedule", RstbRule::Over(1088)),
    ("bumii", RstbRule::Over(1088)),
    ("bdemo", RstbRule::Over(3232)),
    ("bawareness", RstbRule::Over(3264)),
    ("blod", RstbRule::Over(1344)),
    ("brgconfig", RstbRule::Over(17504)),
    ("brgcon", RstbRule::Over(7096)),
    ("mubin", RstbRule::Over(9696)),
    ("baniminfo", RstbRule::Over(1160)),
    ("hkcl", RstbRule::Line(2.113, 0)),
    ("brgbw", RstbRule::Line(5.472, 1088)),
    ("batcl", RstbRule::Line(4.343, 1440)),
    ("batcllist", RstbRule::Line(3.52, 1408)),
    ("bbonectrl", RstbRule::Line(4.33, 2656)),
    ("bcamanim", RstbRule::Line(1.311, 9024)),
    ("brgconfiglist", RstbRule::Line(3.359, 2360)),
    ("bmscdef", RstbRule::Line(4.606, 0)),
    ("bdmgparam", RstbRule::Line(5.628, 0)),
    ("bassetting", RstbRule::Line(5.93, 0)),
    ("bfres", RstbRule::Scale(1.04)),
    ("bas", RstbRule::Scale(1.012)),
    ("hknm2", RstbRule::Scale(1.015)),
];

fn rstb_kind(name: &str) -> &str {
    let file = name.rsplit('/').next().unwrap_or(name);
    if file.contains(".Tex") && (file.ends_with("bfres")) {
        return "Tex.bfres";
    }
    let ext = file.rsplit('.').next().unwrap_or("");
    match ext.strip_prefix('s') {
        Some(rest) if ext != "sarc" && ext != "stats" && ext != "stera" => rest,
        _ => ext,
    }
}

pub fn rstb_estimate(data: &[u8], name: &str) -> Option<u32> {
    let size = if data.len() >= 8 && data.starts_with(b"Yaz0") {
        u32::from_be_bytes([data[4], data[5], data[6], data[7]]) as u64
    } else {
        data.len() as u64
    };
    let rounded = (size + 31) & !31;
    let parsed = rstb::calc::estimate_from_slice_and_name(data, name, rstb::Endian::Little).map(u64::from);
    let rule = RSTB_RULES.iter().find(|(k, _)| *k == rstb_kind(name)).map(|(_, r)| *r);
    let ruled = match rule {
        Some(RstbRule::Over(o)) => Some(rounded + o as u64),
        Some(RstbRule::Line(a, b)) => Some((rounded as f64 * a).ceil() as u64 + b as u64),
        Some(RstbRule::Scale(k)) => parsed.map(|p| (p as f64 * k).ceil() as u64),
        None => None,
    };
    let floor = rounded + RSTB_BASE as u64;
    let best = [parsed.map(|p| p + 32), ruled, Some(floor)].into_iter().flatten().max()?;
    Some(((best + 31) & !31).min(u32::MAX as u64) as u32)
}

fn estimate_into(
    name: &str,
    data: &[u8],
    prefix: &str,
    wanted: &std::collections::HashSet<String>,
    rebuilt: bool,
    out: &mut Deployed,
) {
    let decoded;
    let data = if data.starts_with(b"Yaz0") {
        match roead::yaz0::decompress(data) {
            Ok(d) => {
                decoded = d;
                decoded.as_slice()
            }
            Err(_) => return,
        }
    } else {
        data
    };
    let key = format!("{prefix}{name}");
    if !rebuilt {
        out.kept.insert(crc32(key.as_bytes()));
        out.kept.insert(crc32(name.as_bytes()));
    }
    if wanted.contains(&key)
        && let Some(value) = rstb_estimate(data, name) {
            let slot = out.sizes.entry(key).or_insert(0);
            *slot = (*slot).max(value);
        }
    if data.len() > 4 && &data[..4] == b"SARC"
        && let Ok(sarc) = roead::sarc::Sarc::new(data) {
            for file in sarc.files() {
                if let Some(inner) = file.name {
                    estimate_into(&rstb_name(inner), file.data, prefix, wanted, rebuilt, out);
                }
            }
        }
}

/// What the merged folder holds, for its ResourceSizeTable.
#[derive(Default)]
pub struct Deployed {
    /// The wanted files' sizes, from their data.
    pub sizes: std::collections::HashMap<String, u32>,
    /// The table's hashes of every file this merge left as it was, also those inside packs, with and without the DLC's
    /// prefix.
    pub kept: std::collections::HashSet<u32>,
}

pub fn deployed_rstb_estimates(
    roots: &[(PathBuf, &str)],
    wanted: &std::collections::HashSet<String>,
    rebuilt: &std::collections::HashSet<String>,
) -> Deployed {
    use uk_mod::room::{Room, unpacked_size};
    let mut files = Vec::new();
    for (root, prefix) in roots {
        let mut found = Vec::new();
        walk_files(root, root, &mut found);
        files.extend(found.into_iter().map(|(rel, _)| (root.clone(), *prefix, rel)));
    }
    let mut all = Deployed::default();
    for (_, prefix, rel) in files.iter().filter(|(_, prefix, rel)| !rebuilt.contains(&format!("{prefix}{rel}"))) {
        let name = rstb_name(rel);
        all.kept.insert(crc32(format!("{prefix}{name}").as_bytes()));
        all.kept.insert(crc32(name.as_bytes()));
    }
    let read = files.iter().filter(|(_, prefix, rel)| {
        let name = format!("{prefix}{}", rstb_name(rel));
        wanted.contains(&name) || matches!(rstb_kind(rel), "pack" | "bactorpack" | "beventpack" | "sarc" | "bmodelsh" | "blarc" | "bfarc" | "genvb" | "bgenv" | "stera" | "stats" | "ssarc")
    });
    // (as many at once as there is memory for: a texture of an HD pack can be 150 MB, SWMMPlus#39)
    let room = Room::default();
    let found = parking_lot::Mutex::new(Deployed::default());
    log::trace!("PROGRESSMeasuring the files for the ResourceSizeTable");
    rayon::in_place_scope(|scope| {
        for (root, prefix, rel) in read {
            let path = root.join(rel);
            let held = room.take(unpacked_size(&path));
            let found = &found;
            scope.spawn(move |_| {
                let _held = held;
                let mut out = Deployed::default();
                if let Ok(data) = std::fs::read(&path) {
                    let again = rebuilt.contains(&format!("{prefix}{rel}"));
                    estimate_into(&rstb_name(rel), &data, prefix, wanted, again, &mut out);
                }
                let mut found = found.lock();
                for (k, v) in out.sizes {
                    let slot = found.sizes.entry(k).or_insert(0);
                    *slot = (*slot).max(v);
                }
                found.kept.extend(out.kept);
            });
        }
    });
    log::trace!("CLEARPROGRESS");
    let read = found.into_inner();
    all.sizes = read.sizes;
    all.kept.extend(read.kept);
    all
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawRstb {
    crc: Vec<(u32, u32)>,
    names: Vec<([u8; 128], u32)>,
}

fn crc32(data: &[u8]) -> u32 {
    static TABLE: std::sync::LazyLock<[u32; 256]> = std::sync::LazyLock::new(|| {
        let mut table = [0u32; 256];
        for (i, entry) in table.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
            *entry = c;
        }
        table
    });
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc = TABLE[((crc ^ b as u32) & 0xFF) as usize] ^ (crc >> 8);
    }
    crc ^ 0xFFFF_FFFF
}

impl RawRstb {

    pub fn parse(d: &[u8]) -> Option<Self> {
        let u32_at = |o: usize| -> Option<u32> {
            d.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        };
        if d.get(0..4)? != b"RSTB" {
            return None;
        }
        let ncrc = u32_at(4)? as usize;
        let nname = u32_at(8)? as usize;
        if 12 + ncrc * 8 + nname * 132 > d.len() {
            return None;
        }
        let crc = (0..ncrc)
            .map(|i| Some((u32_at(12 + i * 8)?, u32_at(16 + i * 8)?)))
            .collect::<Option<Vec<_>>>()?;
        let base = 12 + ncrc * 8;
        let names = (0..nname)
            .map(|i| {
                let o = base + i * 132;
                let mut name = [0u8; 128];
                name.copy_from_slice(d.get(o..o + 128)?);
                Some((name, u32_at(o + 128)?))
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Self { crc, names })
    }

    pub fn read(path: &Path) -> Option<Self> {
        Self::from_file(std::fs::read(path).ok()?)
    }

    /// The table in a file's bytes, compressed as the game's own is or not.
    pub fn from_file(bytes: Vec<u8>) -> Option<Self> {
        let bytes = if bytes.starts_with(b"Yaz0") {
            roead::yaz0::decompress(bytes).ok()?
        } else {
            bytes
        };
        Self::parse(&bytes)
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(12 + self.crc.len() * 8 + self.names.len() * 132);
        out.extend_from_slice(b"RSTB");
        out.extend_from_slice(&(self.crc.len() as u32).to_le_bytes());
        out.extend_from_slice(&(self.names.len() as u32).to_le_bytes());
        for (crc, size) in &self.crc {
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&size.to_le_bytes());
        }
        for (name, size) in &self.names {
            out.extend_from_slice(name);
            out.extend_from_slice(&size.to_le_bytes());
        }
        out
    }

    fn name_index(&self, name: &str) -> Option<usize> {
        let bytes = name.as_bytes();
        self.names.iter().position(|(n, _)| {
            let len = n.iter().position(|&b| b == 0).unwrap_or(128);
            &n[..len] == bytes
        })
    }

    pub fn get(&self, name: &str) -> Option<u32> {
        if let Some(i) = self.name_index(name) {
            return Some(self.names[i].1);
        }
        let crc = crc32(name.as_bytes());
        self.crc
            .binary_search_by_key(&crc, |(c, _)| *c)
            .ok()
            .map(|i| self.crc[i].1)
    }

    pub fn set(&mut self, name: &str, value: u32) {
        if let Some(i) = self.name_index(name) {
            self.names[i].1 = value;
            return;
        }
        let crc = crc32(name.as_bytes());
        match self.crc.binary_search_by_key(&crc, |(c, _)| *c) {
            Ok(i) => self.crc[i].1 = value,
            Err(i) => self.crc.insert(i, (crc, value)),
        }
    }

    /// Takes a name's entry out. Returns whether it had one.
    pub fn remove(&mut self, name: &str) -> bool {
        if let Some(i) = self.name_index(name) {
            self.names.remove(i);
            return true;
        }
        let crc = crc32(name.as_bytes());
        match self.crc.binary_search_by_key(&crc, |(c, _)| *c) {
            Ok(i) => {
                self.crc.remove(i);
                true
            }
            Err(_) => false,
        }
    }

    pub fn raise(&mut self, name: &str, value: u32) -> bool {
        if self.get(name).map(|v| v < value).unwrap_or(true) {
            self.set(name, value);
            true
        } else {
            false
        }
    }
}

/// Takes back to the game's own value every entry a mod raised but those of the files this merge left as they were
/// (`kept`) and didn't change anywhere (`updated`: they get their new size next). The table is kept between partial
/// merges and entries only ever
/// went up: those of a mod turned off stayed, the game set that much memory aside for nothing, and with many mods it
/// ran out and loaded forever until the profile was merged whole again (#26). Returns how many entries changed.
pub fn forget_rstb(
    state: &mut RawRstb,
    vanilla: &RawRstb,
    kept: &std::collections::HashSet<u32>,
    updated: &std::collections::HashSet<String>,
) -> usize {
    let updated: std::collections::HashSet<u32> = updated.iter().map(|n| crc32(n.as_bytes())).collect();
    let stale = |crc: u32| !kept.contains(&crc) || updated.contains(&crc);
    let mut changed = 0;
    let game: std::collections::HashMap<u32, u32> = vanilla.crc.iter().copied().collect();
    state.crc.retain_mut(|(crc, size)| {
        let own = game.get(crc).copied();
        if own == Some(*size) || !stale(*crc) {
            return true;
        }
        changed += 1;
        match own {
            Some(own) => {
                *size = own;
                true
            }
            None => false,
        }
    });
    let game: std::collections::HashMap<[u8; 128], u32> = vanilla.names.iter().copied().collect();
    for (name, size) in state.names.iter_mut() {
        let len = name.iter().position(|&b| b == 0).unwrap_or(128);
        if let Some(own) = game.get(name).copied().filter(|own| own != size)
            && stale(crc32(&name[..len]))
        {
            *size = own;
            changed += 1;
        }
    }
    changed
}

pub fn game_rstb(romfs: &GameDir) -> Result<RawRstb> {
    let bytes = romfs.read(RSTB_PATH).with_context(|| format!("Could not read the game's {RSTB_PATH}"))?;
    RawRstb::from_file(bytes).with_context(|| format!("The game's {RSTB_PATH} isn't a size table"))
}

pub fn adjust_rstb(table: &mut RawRstb, vanilla: &RawRstb, romfs: &GameDir) -> usize {
    let mut raised = 0;

    const HUD_LAYOUTS_MAX: u32 = 4 * (0x80 + 0x2000);
    if let Some(base) = vanilla.get("Layout/Common.blarc") {
        let grow = ((HUD_LAYOUTS_MAX + 31) & !31) + 32;
        raised += table.raise("Layout/Common.blarc", base.saturating_add(grow)) as usize;
    }

    let mut banks: Vec<(String, String, u64)> = Vec::new();
    for (lang_name, is_dir) in romfs.list("Voice") {
        if !is_dir || lang_name.eq_ignore_ascii_case("Common") {
            continue;
        }
        for (file, size) in romfs.files(Path::new("Voice").join(&lang_name)) {
            if file.ends_with(".bars") {
                banks.push((lang_name.clone(), file, size));
            }
        }
    }
    let mut biggest: std::collections::HashMap<&str, u64> = std::collections::HashMap::new();
    for (_, file, size) in &banks {
        let entry = biggest.entry(file.as_str()).or_insert(0);
        *entry = (*entry).max(*size);
    }
    for (lang, file, size) in &banks {
        let max = biggest.get(file.as_str()).copied().unwrap_or(*size);
        if max <= *size {
            continue;
        }
        let name = format!("Voice/{lang}/{file}");
        if let Some(base) = vanilla.get(&name) {
            let grow = (((max - size) + 31) & !31) as u32 + 32;
            raised += table.raise(&name, base.saturating_add(grow)) as usize;
        }
    }

    let merged_dlc = romfs.is_file("System/AocVersion.txt") || romfs.is_file("Pack/AocMainField.pack");
    if merged_dlc {
        for (file, _) in romfs.files("") {
            let name = rstb_name(&file);
            let aoc = format!("Aoc/0010/{name}");
            if let (Some(base), Some(dlc)) = (vanilla.get(&name), vanilla.get(&aoc)) {
                if dlc > base {
                    raised += table.raise(&name, dlc) as usize;
                }
            }
        }
    }
    raised
}

/// Whether the game sizes this file from the file itself: its packs (Pack/Bootup.pack, Pack/TitleBG.pack...) have no
/// ResourceSizeTable entry, and they load at any size without one. An entry written for a mod's pack stayed after the
/// mod was turned off; when it was smaller than the game's own pack, the game couldn't load that pack any more and
/// crashed while it started (read at 0x38) unless the mod was on again (#13, #14, #20).
fn sized_from_file(name: &str, vanilla: &RawRstb) -> bool {
    let rel = name.strip_prefix("Aoc/0010/").unwrap_or(name);
    rel.starts_with("Pack/") && rel.ends_with(".pack") && vanilla.get(name).is_none()
}

/// Takes the entries of such packs out of a table an earlier version wrote.
fn drop_pack_entries(state: &mut RawRstb, vanilla: &RawRstb, romfs: &GameDir) {
    let mut names = vec!["Pack/AocMainField.pack".to_string()];
    names.extend(romfs.list("Pack").into_iter().map(|(name, _)| format!("Pack/{name}")));
    for name in names.iter().flat_map(|n| [n.clone(), format!("Aoc/0010/{n}")]) {
        if sized_from_file(&name, vanilla) && state.remove(&name) {
            log::info!("ResourceSizeTable: {name} has no entry again, as in the game");
        }
    }
}

pub fn overlay_rstb(
    state: Option<RawRstb>,
    vanilla: &RawRstb,
    romfs: &GameDir,
    updates: impl IntoIterator<Item = (String, Option<u32>, Option<(u32, u32)>)>,
) -> (RawRstb, Option<RawRstb>) {
    let mut state = state.unwrap_or_else(|| vanilla.clone());
    drop_pack_entries(&mut state, vanilla, romfs);
    let mut raised = 0usize;
    for (name, size, sizes) in updates {
        if sized_from_file(&name, vanilla) {
            continue;
        }

        let scaled = match (vanilla.get(&name), sizes) {
            (Some(entry), Some((built, game))) if built > game && game > 0 => {
                let entry = entry as u64;
                let grown = entry + (entry * (built - game) as u64).div_ceil(game as u64);
                Some((((grown + 31) & !31) + 32).min(u32::MAX as u64) as u32)
            }
            _ => None,
        };

        let Some(value) = size.into_iter().chain(scaled).max() else { continue };
        if state.raise(&name, value) {
            raised += 1;
        }
    }
    log::info!("ResourceSizeTable: {raised} entries raised for the mods");
    if state == *vanilla {
        log::info!("No mod needs a bigger ResourceSizeTable entry: Savage Wind keeps the game's own table");
        return (state, None);
    }
    let mut deployed = state.clone();
    let fixes = adjust_rstb(&mut deployed, vanilla, romfs);
    log::info!("ResourceSizeTable: Savage Wind's own adjustments applied ({fixes} entries)");
    (state, Some(deployed))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayIssue {

    pub file: String,

    pub missing_dir: String,
}

pub fn validate_overlay(overlay: &Path, game: &GameFiles) -> Vec<OverlayIssue> {
    fn walk(root: &Path, rel: &Path, out: &mut Vec<PathBuf>, skip_aoc: bool) {
        let Ok(entries) = std::fs::read_dir(root.join(rel)) else { return };
        for entry in entries.filter_map(|e| e.ok()) {
            let name = entry.file_name();
            if skip_aoc && rel.as_os_str().is_empty() && name.to_string_lossy().eq_ignore_ascii_case("aoc") {
                continue;
            }
            let rel_path = rel.join(&name);
            match entry.file_type() {
                Ok(t) if t.is_dir() => walk(root, &rel_path, out, skip_aoc),
                Ok(_) => out.push(rel_path),
                Err(_) => {}
            }
        }
    }
    let mut issues = Vec::new();
    let mut reported: BTreeSet<String> = BTreeSet::new();

    let mut parts = vec![(overlay.to_path_buf(), "", false)];
    if !game.all_aoc.is_empty() {
        parts.push((overlay.join("aoc").join("0010"), "aoc/0010/", true));
    }
    for (dir, prefix, is_aoc) in parts {
        if !dir.is_dir() {
            continue;
        }
        let mut files = Vec::new();
        walk(&dir, Path::new(""), &mut files, !is_aoc);
        for file in files {
            let Some(parent) = file.parent() else { continue };
            if parent.as_os_str().is_empty() {
                continue;
            }

            let present = if is_aoc {
                game.all_aoc.iter().any(|a| a.is_dir(parent))
            } else {
                game.romfs.is_dir(parent)
            };
            if present {
                continue;
            }
            let key = format!("{prefix}{}", file.to_string_lossy().replace('\\', "/"));
            if reported.insert(key.clone()) {
                issues.push(OverlayIssue {
                    file: key,
                    missing_dir: format!("{prefix}{}", parent.to_string_lossy().replace('\\', "/")),
                });
            }
        }
    }
    issues
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rstb_names() {
        assert_eq!(rstb_name("Map/MainField/D-7/D-7_Dynamic.smubin"), "Map/MainField/D-7/D-7_Dynamic.mubin");
        assert_eq!(rstb_name("Pack/Bootup.pack"), "Pack/Bootup.pack");
        assert_eq!(rstb_name("Layout/Common.sarc"), "Layout/Common.sarc");
        assert_eq!(rstb_name("Voice/USen/Demo131_0.bars"), "Voice/USen/Demo131_0.bars");
    }

    #[test]
    fn raw_rstb() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        let mut t = RawRstb { crc: vec![], names: vec![] };
        t.set("Actor/Pack/A.bactorpack", 100);
        t.set("Actor/Pack/B.bactorpack", 200);
        assert!(t.raise("Actor/Pack/A.bactorpack", 150));
        assert!(!t.raise("Actor/Pack/B.bactorpack", 150));
        let parsed = RawRstb::parse(&t.to_bytes()).unwrap();
        assert_eq!(parsed, t);
        assert_eq!(parsed.get("Actor/Pack/A.bactorpack"), Some(150));
        let (state, deployed) = overlay_rstb(None, &t, &GameDir::folder("/nonexistent"), vec![("Actor/Pack/B.bactorpack".to_string(), Some(10), None)]);
        assert_eq!(state, t);
        assert!(deployed.is_none());
        let (_, deployed) = overlay_rstb(None, &t, &GameDir::folder("/nonexistent"), vec![("Actor/Pack/B.bactorpack".to_string(), Some(300), None)]);
        assert_eq!(deployed.unwrap().get("Actor/Pack/B.bactorpack"), Some(300));
    }

    #[test]
    fn game_table_is_read_compressed() {
        let mut t = RawRstb { crc: vec![], names: vec![] };
        t.set("Actor/Pack/A.bactorpack", 100);
        let romfs = tempfile::tempdir().unwrap();
        let file = romfs.path().join(RSTB_PATH);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        for bytes in [roead::yaz0::compress(t.to_bytes()), t.to_bytes()] {
            fs::write(&file, bytes).unwrap();
            assert_eq!(game_rstb(&GameDir::folder(romfs.path())).unwrap(), t);
        }
        fs::write(&file, b"Yaz0 cut short").unwrap();
        assert!(game_rstb(&GameDir::folder(romfs.path())).unwrap_err().to_string().contains("isn't a size table"));
        fs::remove_file(&file).unwrap();
        assert!(game_rstb(&GameDir::folder(romfs.path())).unwrap_err().to_string().contains("Could not read"));
    }

    #[test]
    fn entries_of_mods_turned_off_go_back() {
        let set = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<std::collections::HashSet<_>>();
        let crcs = |names: &[&str]| names.iter().map(|n| crc32(n.as_bytes())).collect::<std::collections::HashSet<_>>();
        let mut game = RawRstb { crc: vec![], names: vec![] };
        for name in ["Model/Off.bfres", "Model/On.bfres", "Model/Again.bfres"] {
            game.set(name, 100);
        }
        let mut state = game.clone();
        for name in ["Model/Off.bfres", "Model/On.bfres", "Model/Again.bfres", "Model/New.bfres", "Model/NewOff.bfres"] {
            state.set(name, 900);
        }
        let kept = crcs(&["Model/On.bfres", "Model/Again.bfres", "Model/New.bfres"]);
        assert_eq!(forget_rstb(&mut state, &game, &kept, &set(&["Model/Again.bfres"])), 3);
        assert_eq!(state.get("Model/Off.bfres"), Some(100));
        assert_eq!(state.get("Model/On.bfres"), Some(900));
        assert_eq!(state.get("Model/Again.bfres"), Some(100));
        assert_eq!(state.get("Model/New.bfres"), Some(900));
        assert_eq!(state.get("Model/NewOff.bfres"), None);
    }

    #[test]
    fn packs_get_no_entry() {
        let romfs = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(romfs.path().join("Pack")).unwrap();
        std::fs::write(romfs.path().join("Pack/TitleBG.pack"), b"pack").unwrap();
        let mut game = RawRstb { crc: vec![], names: vec![] };
        game.set("Model/Link.bfres", 100);
        // What a mod's merge asks for: the pack keeps no entry, the model gets its own.
        let updates = || vec![
            ("Pack/TitleBG.pack".to_string(), Some(50), None),
            ("Aoc/0010/Pack/AocMainField.pack".to_string(), Some(50), None),
            ("Model/Link.bfres".to_string(), Some(300), None),
        ];
        let (state, deployed) = overlay_rstb(None, &game, &GameDir::folder(romfs.path()), updates());
        let deployed = deployed.unwrap();
        assert_eq!(deployed.get("Pack/TitleBG.pack"), None);
        assert_eq!(deployed.get("Aoc/0010/Pack/AocMainField.pack"), None);
        assert_eq!(deployed.get("Model/Link.bfres"), Some(300));
        assert_eq!(state.get("Pack/TitleBG.pack"), None);
        // A table from an earlier version with a pack's entry left by a mod turned off since.
        let mut old = game.clone();
        old.set("Pack/TitleBG.pack", 50);
        let (state, deployed) = overlay_rstb(Some(old), &game, &GameDir::folder(romfs.path()), vec![]);
        assert_eq!(state, game);
        assert!(deployed.is_none());
    }

    #[test]
    fn exe_names() {
        assert_eq!(
            is_savage_wind_exe(Path::new("Savage_Wind-0.4.0-alpha.4-x86_64.AppImage")),
            cfg!(all(unix, not(target_os = "macos")))
        );
        assert!(!is_savage_wind_exe(Path::new("other.exe")));
    }
}
