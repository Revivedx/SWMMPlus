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
        fs_err::remove_dir_all(dir)?;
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
    builder.tempdir_in(&root).or_else(|_| builder.tempdir()).map(tempfile::TempDir::keep)
}

fn temp_builder() -> (tempfile::Builder<'static, 'static>, PathBuf) {
    (tempfile::Builder::new(), temp_root())
}

#[allow(clippy::unwrap_used)]
pub fn get_temp_folder() -> MappedRwLockReadGuard<'static, PathBuf> {
    let (builder, root) = temp_builder();
    let temp = builder.tempdir_in(&root).or_else(|_| tempfile::tempdir()).unwrap().keep();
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

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod temp_tests {
    use super::*;

    #[test]
    fn temp_files_go_to_the_root() {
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
