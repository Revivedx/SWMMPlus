use std::{
    path::{Path, PathBuf},
    sync::{atomic::AtomicBool, LazyLock},
};

use anyhow_ext::Context;
use parking_lot::{MappedRwLockReadGuard, RwLock, RwLockReadGuard};
pub use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

pub fn copy_dir<T: AsRef<Path>, U: AsRef<Path>>(src: T, dst: U) -> anyhow_ext::Result<()> {
    for p in jwalk::WalkDir::new(&src) {
        let from = p?.path();
        let to = dst.as_ref().join(from.strip_prefix(&src)?);
        if from.is_dir() && !to.exists() {
            std::fs::create_dir(to)?;
        } else if from.is_file() {
            std::fs::copy(from, to)?;
        }
    }
    Ok(())
}

pub fn hardlink_dir<T: AsRef<Path>, U: AsRef<Path>>(src: T, dst: U) -> anyhow_ext::Result<()> {
    for p in jwalk::WalkDir::new(&src) {
        let from = p?.path();
        let to = dst.as_ref().join(from.strip_prefix(&src)?);
        if from.is_dir() && !to.exists() {
            std::fs::create_dir(to)?;
        } else if from.is_file() {
            std::fs::hard_link(from, to)?;
        }
    }
    Ok(())
}

pub fn remove_dir_all(dir: impl AsRef<std::path::Path>) -> anyhow_ext::Result<()> {
    fn inner(dir: &Path) -> anyhow_ext::Result<()> {
        // Another program (an antivirus scanning newly merged files) may hold a file open for a moment: wait and try
        // again, and if it still can't be deleted, move it into the temporary folder, which a later start clears.
        #[cfg(windows)]
        {
            let mut result = remove_dir_all::remove_dir_all(dir);
            for attempt in 1..=6 {
                if result.is_ok() || std::fs::symlink_metadata(dir).is_err() {
                    return Ok(());
                }
                std::thread::sleep(std::time::Duration::from_millis(100 * attempt));
                result = remove_dir_all::remove_dir_all(dir);
            }
            if let Err(e) = result {
                if std::fs::symlink_metadata(dir).is_err() {
                    return Ok(());
                }
                if move_aside(dir) {
                    log::warn!(
                        "{} couldn't be deleted ({e}), moved it to the temporary folder instead",
                        dir.display()
                    );
                    return Ok(());
                }
                return Err(e).with_context(|| dir.to_string_lossy().to_string());
            }
        }
        #[cfg(not(windows))]
        fs_err::remove_dir_all(dir).or_else(|e| match e.kind() {
            // (as on Windows above)
            std::io::ErrorKind::NotFound => Ok(()),
            _ => Err(e),
        })?;
        Ok(())
    }
    inner(dir.as_ref())
}

#[cfg(windows)]
fn move_aside(dir: &Path) -> bool {
    let root = temp_root();
    if dir.starts_with(&root) {
        return false;
    }
    let Ok(target) = tempfile::Builder::new().tempdir_in(&root) else {
        return false;
    };
    let target = target.keep();
    let dest = target.join("removed");
    if std::fs::rename(dir, &dest).is_err() {
        std::fs::remove_dir(&target).unwrap_or(());
        return false;
    }
    remove_dir_all::remove_dir_all(&target).unwrap_or(());
    true
}

#[inline(always)]
pub fn is_symlink(link: &Path) -> bool {
    #[cfg(windows)]
    {
        junction::exists(link).unwrap_or(false) || link.is_symlink()
    }
    #[cfg(unix)]
    {
        link.is_symlink()
    }
}

#[inline(always)]
pub fn is_symlink_to(link: &Path, dest: &Path) -> bool {
    #[cfg(windows)]
    {
        (junction::exists(link).unwrap_or(false)
            && junction::get_target(link).expect("Path does not exist") == dest)
            || (link.is_symlink() && link.read_link().expect("Path does not exist") == dest)
    }
    #[cfg(unix)]
    {
        link.is_symlink() && link.read_link().expect("Path does not exist") == dest
    }
}

#[inline(always)]
pub fn create_symlink(link: &Path, target: &Path) -> anyhow_ext::Result<()> {
    #[cfg(windows)]
    junction::create(target, link).or_else(|_| std::os::windows::fs::symlink_dir(target, link))?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).with_context(|| {
        format!(
            "Failed to symlink {} to {}",
            target.display(),
            link.display()
        )
    })?;
    Ok(())
}

#[inline(always)]
pub fn remove_symlink(link: impl AsRef<std::path::Path>) -> anyhow_ext::Result<()> {
    fn inner(link: &Path) -> anyhow_ext::Result<()> {
        #[cfg(windows)]
        fs_err::remove_dir(link)?;
        #[cfg(not(windows))]
        fs_err::remove_file(link)?;
        Ok(())
    }
    inner(link.as_ref())
}

static TEMP_FS: LazyLock<RwLock<HashSet<PathBuf>>> =
    LazyLock::new(|| RwLock::new(HashSet::default()));

thread_local! {
    /// The temporary files and folders made on this thread since a `TempScope` began.
    static SCOPE: std::cell::RefCell<Option<Vec<PathBuf>>> = const { std::cell::RefCell::new(None) };
}

fn note_temp(path: &Path) {
    SCOPE.with(|s| {
        if let Some(list) = s.borrow_mut().as_mut() {
            list.push(path.to_path_buf());
        }
    });
}

/// Removes a temporary file or folder now, instead of when SWMM+ closes.
pub fn remove_temp(path: &Path) {
    TEMP_FS.write().remove(path);
    if path.is_dir() {
        remove_dir_all(path).unwrap_or(());
    } else if path.exists() {
        std::fs::remove_file(path).unwrap_or(());
    }
}

/// SWMM+ 1.0.4 and older unpacked mods in the system's temp folder, and an install that failed or a closed window
/// left them there: tens of GB for an HD pack (#12 on SWMMPlus). Removes those leftovers, a day old or more: only
/// `.tmp` folders the `tempfile` crate made that hold a Breath of the Wild mod, so nothing of another program's goes.
pub fn remove_old_system_temp() {
    let system = std::env::temp_dir();
    if TEMP_ROOT.read().as_ref().is_some_and(|r| r.starts_with(&system)) {
        return;
    }
    let Ok(entries) = std::fs::read_dir(&system) else { return };
    let mut freed = 0u64;
    for entry in entries.filter_map(|e| e.ok()) {
        let path = entry.path();
        let named = entry.file_name().to_string_lossy().starts_with(".tmp");
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age.as_secs() >= 24 * 60 * 60);
        if !named || !old || !path.is_dir() {
            continue;
        }
        let has = |name: &str| path.join(name).exists();
        let is_mod = has("01007EF00011E000")
            || has("01007EF00011F001")
            || ((has("rules.txt") || has("info.json")) && (has("content") || has("aoc")));
        if !is_mod {
            continue;
        }
        freed += jwalk::WalkDir::new(&path)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter_map(|e| e.metadata().ok())
            .filter(|m| m.is_file())
            .map(|m| m.len())
            .sum::<u64>();
        remove_dir_all(&path).unwrap_or(());
    }
    if freed > 0 {
        log::info!("Removed {} MB an older SWMM left in the system's temp folder", freed / 1_000_000);
    }
}

/// Removes the temporary folders that hold `path` now.
pub fn release_temp(path: &Path) {
    let owners: Vec<PathBuf> = TEMP_FS.read().iter().filter(|t| path.starts_with(t)).cloned().collect();
    for tmp in owners {
        remove_temp(&tmp);
    }
    if path.exists() && is_temp(path) {
        remove_temp(path);
    }
}

/// Removes the empty folders that held `path`, up to the temp root.
pub fn remove_empty_temp_parents(path: &Path) {
    let root = temp_root();
    let mut dir = path.parent();
    while let Some(d) = dir {
        if d == root || !d.starts_with(&root) || std::fs::remove_dir(d).is_err() {
            break;
        }
        TEMP_FS.write().remove(d);
        dir = d.parent();
    }
}

/// Whether `path` is inside SWMM+'s temporary folder.
pub fn is_temp(path: &Path) -> bool {
    path.starts_with(temp_root())
}

/// Removes the temporary folder (or file) under the temp root that holds `path`. Nothing outside it is touched.
pub fn remove_temp_holding(path: &Path) {
    let root = temp_root();
    let Ok(rel) = path.strip_prefix(&root) else { return };
    if let Some(first) = rel.components().next() {
        remove_temp(&root.join(first));
    }
}

/// Everything one install unpacks, converts or stages on this thread. When the scope ends it's removed, apart from
/// the folder holding the finished package (`keep`): an HD texture pack leaves tens of GB there, and an install that
/// failed used to leave them until SWMM+ closed (#12 on SWMMPlus).
pub struct TempScope {
    keep: Option<PathBuf>,
}

impl TempScope {
    pub fn begin() -> Self {
        SCOPE.with(|s| *s.borrow_mut() = Some(Vec::new()));
        Self { keep: None }
    }

    /// Keeps the temporary folder or file that holds `path` when the scope ends.
    pub fn keep(&mut self, path: &Path) {
        self.keep = Some(path.to_path_buf());
    }
}

impl Drop for TempScope {
    fn drop(&mut self) {
        let made = SCOPE.with(|s| s.borrow_mut().take()).unwrap_or_default();
        for path in made {
            if self.keep.as_ref().is_some_and(|k| k.starts_with(&path)) {
                continue;
            }
            remove_temp(&path);
        }
    }
}

/// Where SWMM+ unpacks, converts and packages mods: `tmp` in the storage folder, set by `set_temp_root` when the
/// settings load. Not the system's temp folder: on many Linux systems /tmp lives in RAM, and an HD texture pack takes
/// tens of GB there (#11 on SWMMPlus). Without a root (tests, before the settings load) the system's is used.
static TEMP_ROOT: RwLock<Option<PathBuf>> = RwLock::new(None);

/// Puts SWMM+'s temporary files in `dir`, and removes what an earlier run left there (a crash or a closed window
/// mid-install) a day ago or more: a SWMM+ open at the same time may be using the newer ones.
pub fn set_temp_root(dir: impl AsRef<Path>) {
    let dir = dir.as_ref().to_path_buf();
    if TEMP_ROOT.read().as_ref() == Some(&dir) {
        return;
    }
    if let Err(e) = std::fs::create_dir_all(&dir) {
        log::warn!("Couldn't create {}, temporary files go to the system's temp folder: {e}", dir.display());
        return;
    }
    let in_use = TEMP_FS.read().clone();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.filter_map(|e| e.ok()) {
            let path = entry.path();
            let old = entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age.as_secs() >= 24 * 60 * 60);
            if !old || in_use.contains(&path) {
                continue;
            }
            if path.is_dir() {
                remove_dir_all(&path).unwrap_or(());
            } else {
                std::fs::remove_file(&path).unwrap_or(());
            }
        }
    }
    log::debug!("Temporary files go to {}", dir.display());
    *TEMP_ROOT.write() = Some(dir);
}

/// The folder SWMM+'s temporary files go to (set_temp_root).
pub fn temp_root() -> PathBuf {
    TEMP_ROOT.read().clone().unwrap_or_else(std::env::temp_dir)
}

/// A new temporary folder under temp_root that stays until the caller removes it (or the day-old cleanup does).
pub fn new_temp_dir() -> std::io::Result<PathBuf> {
    let (builder, root) = temp_builder();
    let dir = builder.tempdir_in(&root).or_else(|_| builder.tempdir()).map(tempfile::TempDir::keep)?;
    note_temp(&dir);
    Ok(dir)
}

fn temp_builder() -> (tempfile::Builder<'static, 'static>, PathBuf) {
    (tempfile::Builder::new(), temp_root())
}

#[allow(clippy::unwrap_used)]
pub fn get_temp_folder() -> MappedRwLockReadGuard<'static, PathBuf> {
    let (builder, root) = temp_builder();
    let temp = builder.tempdir_in(&root).or_else(|_| tempfile::tempdir()).unwrap().keep();
    note_temp(&temp);
    TEMP_FS.write().insert(temp.clone());
    RwLockReadGuard::map(TEMP_FS.read(), |tmps| unsafe {
        tmps.get(&temp).unwrap_unchecked()
    })
}

#[allow(clippy::unwrap_used)]
pub fn get_temp_file() -> MappedRwLockReadGuard<'static, PathBuf> {
    let (builder, root) = temp_builder();
    let temp = builder
        .tempfile_in(&root)
        .or_else(|_| tempfile::NamedTempFile::new())
        .unwrap()
        .keep()
        .unwrap()
        .1;
    note_temp(&temp);
    TEMP_FS.write().insert(temp.clone());
    RwLockReadGuard::map(TEMP_FS.read(), |tmps| unsafe {
        tmps.get(&temp).unwrap_unchecked()
    })
}

pub fn clear_temp() {
    TEMP_FS.write().drain().for_each(|tmp| {
        if tmp.is_file() {
            fs_err::remove_file(tmp).unwrap_or(());
        } else {
            remove_dir_all(tmp).unwrap_or(());
        }
    });
}

pub static USE_SZ: AtomicBool = AtomicBool::new(true);

pub fn extract_7z(file: &Path, folder: &Path) -> anyhow_ext::Result<()> {
    static SZ_EXISTS: LazyLock<bool> = LazyLock::new(|| {
        match std::process::Command::new("7z")
            .stdout(std::process::Stdio::null())
            .spawn()
        {
            Ok(_) => {
                log::trace!("7z found");
                true
            }
            Err(_) => {
                log::trace!("7z not found");
                false
            }
        }
    });

    if *SZ_EXISTS && USE_SZ.load(std::sync::atomic::Ordering::Relaxed) {
        let output = std::process::Command::new("7z")
            .arg("x")
            .arg(file)
            .arg(format!("-o{}", folder.display()))
            .output()?;
        if !output.stderr.is_empty() {
            anyhow_ext::bail!("{}", std::string::String::from_utf8_lossy(&output.stderr))
        } else {
            Ok(())
        }
    } else {
        Ok(sevenz_rust::decompress_file(file, folder)?)
    }
}

/// The tests that set the temp root or keep files in it take turns: there is one for the whole program.
#[cfg(test)]
pub(crate) static TEMP_ROOT_TURN: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod temp_tests {
    use super::*;

    #[test]
    fn temp_files_go_to_the_root() {
        let _turn = TEMP_ROOT_TURN.lock();
        let root = std::env::temp_dir().join(format!("swmm-temp-root-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let stale = root.join("left-by-a-crash.zip");
        let yesterday = std::time::SystemTime::now() - std::time::Duration::from_secs(25 * 60 * 60);
        std::fs::File::create(&stale).unwrap().set_modified(yesterday).unwrap();
        let fresh = root.join("another-swmm-is-using-it");
        std::fs::create_dir_all(&fresh).unwrap();
        set_temp_root(&root);
        assert!(get_temp_folder().starts_with(&root));
        assert!(get_temp_file().starts_with(&root));
        assert!(fresh.exists());
        assert!(!stale.exists());
        clear_temp();
        std::fs::remove_dir_all(&root).ok();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod temp_scope_tests {
    use super::*;

    #[test]
    fn scope_removes_all_but_the_package() {
        let _turn = TEMP_ROOT_TURN.lock();
        let root = tempfile::tempdir().unwrap();
        set_temp_root(root.path());
        let (unpacked, package_dir) = {
            let mut scope = TempScope::begin();
            let unpacked = get_temp_folder().to_path_buf();
            std::fs::write(unpacked.join("big.bin"), b"x").unwrap();
            let package_dir = new_temp_dir().unwrap();
            let package = package_dir.join("mod.zip");
            std::fs::write(&package, b"zip").unwrap();
            scope.keep(&package);
            (unpacked, package_dir)
        };
        assert!(!unpacked.exists());
        assert!(package_dir.join("mod.zip").exists());
        remove_temp_holding(&package_dir.join("mod.zip"));
        assert!(!package_dir.exists());
        // A failed install keeps nothing.
        let made = {
            let _scope = TempScope::begin();
            new_temp_dir().unwrap()
        };
        assert!(!made.exists());
        assert!(root.path().exists());
    }
}
