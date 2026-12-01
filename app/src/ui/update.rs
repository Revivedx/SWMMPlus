//! SWMM+ updates itself from its GitHub releases.
//!
//! At start (Settings > Check for updates, on by default) the latest release is read from GitHub. When it is newer
//! than this build, the player is asked; on yes the release's file for this system is downloaded, checked against the
//! release's SHA256SUMS.txt, and installed:
//! - Windows, installed with the .msi (or from a folder the player can't write to): the new .msi runs, and SWMM+ opens
//!   again when it is done.
//! - Windows portable (.zip): the running swmm.exe is renamed to swmm.exe.old (removed at the next start), the new one
//!   takes its place and starts.
//! - Linux, Steam Deck and macOS (.tar.xz): unpacked with the system's tar, the new program replaces the old one in
//!   place and starts.
//! The new program starts with the same arguments (--portable stays) and SWMM_UPDATED set, so it waits for this one to
//! close and says it was updated.

use std::{
    io::Read,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::AtomicU64,
};

use anyhow::{Context, Result};
use fs_err as fs;
use sha2::{Digest, Sha256};

const LATEST: &str = "https://api.github.com/repos/Revivedx/SWMMPlus/releases/latest";
/// Set in the environment of the program an update starts: the version it came from.
pub const UPDATED_ENV: &str = "SWMM_UPDATED";

#[derive(Debug, Clone)]
pub struct Release {
    /// "1.0.5"
    pub version: String,
    /// The release notes (Markdown).
    pub notes: String,
    asset: String,
    asset_url: String,
    sums_url: String,
}

fn newer(latest: &str, current: &str) -> bool {
    match (lenient_semver::parse(latest), lenient_semver::parse(current)) {
        (Ok(latest), Ok(current)) => latest > current,
        _ => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Installed by the .msi: the .msi updates it.
    WindowsInstaller,
    /// The program file itself is replaced.
    InPlace,
}

fn current_exe() -> Result<PathBuf> {
    let exe = std::env::current_exe().context("Couldn't find SWMM+'s own program file")?;
    Ok(fs::canonicalize(&exe).unwrap_or(exe))
}

fn writable(dir: &Path) -> bool {
    let probe = dir.join(".swmm-update-probe");
    let ok = std::fs::write(&probe, b"").is_ok();
    std::fs::remove_file(&probe).ok();
    ok
}

fn kind(exe: &Path) -> Kind {
    if cfg!(windows) {
        let dir = exe.parent().unwrap_or(Path::new("."));
        let program_files = ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"]
            .iter()
            .filter_map(|v| std::env::var_os(v))
            .any(|p| dir.starts_with(Path::new(&p)));
        if program_files || !writable(dir) {
            return Kind::WindowsInstaller;
        }
    }
    Kind::InPlace
}

/// The release file for this system, None where there is none.
fn asset_name(kind: Kind) -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH, kind) {
        ("windows", "x86_64", Kind::WindowsInstaller) => Some("swmm-x86_64-windows.msi"),
        ("windows", "x86_64", Kind::InPlace) => Some("swmm-x86_64-windows.zip"),
        ("linux", "x86_64", _) => Some("swmm-x86_64-linux.tar.xz"),
        ("macos", "aarch64", _) => Some("swmm-aarch64-macos.tar.xz"),
        _ => None,
    }
}

/// The latest release when it is newer than this build and has a file for this system.
pub fn check() -> Result<Option<Release>> {
    // (SWMM_UPDATE_FEED: another address with the same answer, for testing updates)
    let feed = std::env::var("SWMM_UPDATE_FEED").unwrap_or_else(|_| LATEST.to_string());
    let body = super::net::response(&feed).context("Couldn't read SWMM+'s latest release from GitHub")?;
    let json: serde_json::Value = serde_json::from_slice(&body).context("GitHub's answer wasn't readable")?;
    let tag = json["tag_name"].as_str().unwrap_or_default();
    let version = tag.trim_start_matches('v').to_string();
    let current = env!("CARGO_PKG_VERSION");
    if !newer(&version, current) {
        log::info!("SWMM+ {current} is up to date (latest release: {tag})");
        return Ok(None);
    }
    let Some(asset) = asset_name(kind(&current_exe()?)) else {
        log::info!("SWMM+ {version} is out, with no file for this system to update from");
        return Ok(None);
    };
    let url_of = |name: &str| {
        json["assets"].as_array().and_then(|assets| {
            assets
                .iter()
                .find(|a| a["name"].as_str() == Some(name))
                .and_then(|a| a["browser_download_url"].as_str())
                .map(str::to_string)
        })
    };
    let (Some(asset_url), Some(sums_url)) = (url_of(asset), url_of("SHA256SUMS.txt")) else {
        log::info!("SWMM+ {version} is out, but its release doesn't have {asset} and its checksums yet");
        return Ok(None);
    };
    log::info!("SWMM+ {version} is out (this is {current})");
    Ok(Some(Release {
        version,
        notes: json["body"].as_str().unwrap_or_default().to_string(),
        asset: asset.to_string(),
        asset_url,
        sums_url,
    }))
}

fn sha256(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0; 1 << 20];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// The checksum SHA256SUMS.txt lists for `name` ("<hex>  <name>" lines).
fn listed_sum(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let (sum, file) = (parts.next()?, parts.next()?);
        (file.trim_start_matches('*') == name).then(|| sum.to_ascii_lowercase())
    })
}

/// Starts the program at `exe` again with this one's arguments, marked as updated from this version.
fn start_again(exe: &Path) -> Result<()> {
    Command::new(exe)
        .args(std::env::args_os().skip(1))
        .env(UPDATED_ENV, env!("CARGO_PKG_VERSION"))
        .spawn()
        .with_context(|| format!("Couldn't start {}", exe.display()))?;
    Ok(())
}

/// Downloads, checks and installs `release`; with `restart`, starts the new SWMM+ (the caller closes this one).
/// Only the program file (and its LICENSE) changes: mods, profiles, settings and what is deployed live in the data and
/// config folders, which stay as they are.
pub fn install(release: &Release, done: &AtomicU64, total: &AtomicU64, restart: bool) -> Result<()> {
    let exe = current_exe()?;
    let kind = kind(&exe);
    let dir = std::env::temp_dir().join(format!("swmm-update-{}", release.version));
    std::fs::remove_dir_all(&dir).ok();
    fs::create_dir_all(&dir)?;
    let file = dir.join(&release.asset);
    log::info!("Downloading SWMM+ {} ({})", release.version, release.asset);
    super::net::download_file(&release.asset_url, &file, done, total)
        .with_context(|| format!("Couldn't download {}", release.asset))?;
    let sums = String::from_utf8_lossy(&super::net::response(&release.sums_url)?).into_owned();
    let expected = listed_sum(&sums, &release.asset)
        .with_context(|| format!("SHA256SUMS.txt doesn't list {}", release.asset))?;
    let actual = sha256(&file)?;
    if actual != expected {
        anyhow::bail!(
            "The download of {} is damaged (SHA-256 {actual}, the release lists {expected}). Nothing was changed; try \
             again later.",
            release.asset
        );
    }
    log::info!("{} matches the release's SHA-256", release.asset);
    match kind {
        Kind::WindowsInstaller => run_installer(&file, &exe, restart)?,
        Kind::InPlace if cfg!(windows) => replace_windows(&file, &dir, &exe)?,
        Kind::InPlace => replace_unix(&file, &dir, &exe)?,
    }
    if restart && kind == Kind::InPlace {
        start_again(&exe)?;
    }
    Ok(())
}

/// The .msi runs once this SWMM+ is closed (it replaces this program), then SWMM+ opens again.
fn run_installer(msi: &Path, exe: &Path, restart: bool) -> Result<()> {
    let mut script = format!("timeout /t 2 /nobreak >nul & msiexec /i \"{}\" /passive", msi.display());
    if restart {
        script.push_str(&format!(" & start \"\" \"{}\"", exe.display()));
    }
    let mut command = Command::new("cmd");
    command.arg("/c").arg(script).env(UPDATED_ENV, env!("CARGO_PKG_VERSION"));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command.spawn().context("Couldn't start the SWMM+ installer")?;
    log::info!("The SWMM+ installer runs once this window closes");
    Ok(())
}

fn old_exe(exe: &Path) -> PathBuf {
    let mut name = exe.file_name().unwrap_or_default().to_os_string();
    name.push(".old");
    exe.with_file_name(name)
}

/// Removes what an update left: the old program file a Windows update renamed.
pub fn cleanup() {
    if let Ok(exe) = current_exe() {
        let old = old_exe(&exe);
        if old.exists() {
            // (the old program may still be closing)
            for _ in 0..20 {
                if std::fs::remove_file(&old).is_ok() {
                    log::info!("Removed {}", old.display());
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
        }
    }
}

fn replace_windows(zip_path: &Path, dir: &Path, exe: &Path) -> Result<()> {
    let mut zip = zip::ZipArchive::new(std::io::BufReader::new(fs::File::open(zip_path)?))?;
    let new = dir.join("swmm.exe");
    {
        let mut entry = zip.by_name("swmm.exe").context("The update has no swmm.exe")?;
        std::io::copy(&mut entry, &mut fs::File::create(&new)?)?;
    }
    if let Ok(mut license) = zip.by_name("LICENSE") {
        if let Ok(mut out) = std::fs::File::create(exe.with_file_name("LICENSE")) {
            std::io::copy(&mut license, &mut out).ok();
        }
    }
    let old = old_exe(exe);
    std::fs::remove_file(&old).ok();
    // A running program can be renamed on Windows, not overwritten.
    fs::rename(exe, &old)?;
    if let Err(e) = fs::copy(&new, exe) {
        fs::rename(&old, exe).ok();
        return Err(e).context("Couldn't put the new swmm.exe in place; SWMM+ was left as it was");
    }
    Ok(())
}

fn replace_unix(archive: &Path, dir: &Path, exe: &Path) -> Result<()> {
    let unpacked = dir.join("unpacked");
    fs::create_dir_all(&unpacked)?;
    let status = Command::new("tar")
        .arg("-xJf")
        .arg(archive)
        .arg("-C")
        .arg(&unpacked)
        .status()
        .context("Couldn't run tar to unpack the update")?;
    if !status.success() {
        anyhow::bail!("tar couldn't unpack the update ({status})");
    }
    let new = unpacked.join("swmm");
    if !new.is_file() {
        anyhow::bail!("The update has no swmm program");
    }
    // Written next to the old one, then renamed over it: the running program keeps its file until it closes.
    let staged = exe.with_file_name(".swmm.new");
    fs::copy(&new, &staged)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))?;
    }
    fs::rename(&staged, exe).context("Couldn't put the new program in place; SWMM+ was left as it was")?;
    for extra in ["LICENSE", "swmm.png"] {
        let from = unpacked.join(extra);
        if from.is_file() {
            std::fs::copy(&from, exe.with_file_name(extra)).ok();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(newer("1.0.5", "1.0.4"));
        assert!(newer("1.1.0", "1.0.10"));
        assert!(!newer("1.0.4", "1.0.4"));
        assert!(!newer("1.0.3", "1.0.4"));
        assert!(!newer("", "1.0.4"));
    }

    #[test]
    fn sums() {
        let sums = "abc123  swmm-x86_64-windows.zip\nDEF456 *swmm-x86_64-linux.tar.xz\n";
        assert_eq!(listed_sum(sums, "swmm-x86_64-windows.zip").as_deref(), Some("abc123"));
        assert_eq!(listed_sum(sums, "swmm-x86_64-linux.tar.xz").as_deref(), Some("def456"));
        assert_eq!(listed_sum(sums, "swmm-x86_64-windows.msi"), None);
    }
}
