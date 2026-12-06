//! Savage Wind's Better controllers (its Configuration, Home): the button packs a player can turn on in one click,
//! downloaded from their author's GameBanana page and converted for the Switch game on the player's PC. Nothing of
//! them is shipped with Savage Wind or SWMM+: both are Proofeek's, CC BY-NC-ND 4.0.
//!
//! `swmm controllers install xbox|ps5` downloads the pack's UKMM file (a pinned file, checked by size and SHA-256),
//! installs it with its Standard layout, keeps its own button icons (button_icons.rs: Savage Wind then moves them to
//! the player's bindings) and deploys. The other pack goes first: one at a time. `remove [pack]` takes it off again,
//! `status` says which is on, as JSON. Lines starting with "progress " carry the download's bytes done and total.

use std::{
    io::Write,
    path::Path,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};

use anyhow_ext::{Context, Result, bail};
use sha2::{Digest, Sha256};
use swmm_core::mods::{LookupMod, Mod};
use uk_mod::Manifest;

use crate::cli::Runner;

struct Pack {
    key: &'static str,
    name: &'static str,
    page: &'static str,
    url: &'static str,
    file: &'static str,
    size: u64,
    sha256: &'static str,
}

/// The layout every pack is installed with: Savage Wind moves the icons to the player's own bindings, so the packs'
/// other layouts (made for players who swap buttons in Cemu) would show the wrong ones.
const LAYOUT: &str = "OE";

const PACKS: &[Pack] = &[
    Pack {
        key: "xbox",
        name: "Ultimate Xbox UI",
        page: "https://gamebanana.com/mods/373804",
        url: "https://gamebanana.com/dl/988213",
        file: "ultimate_xboxui_ukmm_23a.zip",
        size: 522792,
        sha256: "3fbd84f0fac2021456127e07161aa1422921166694fb505e0f2d15081edb5776",
    },
    Pack {
        key: "ps5",
        name: "Ultimate PS5 UI",
        page: "https://gamebanana.com/mods/406620",
        url: "https://gamebanana.com/dl/988217",
        file: "ultimate_ps5ui_ukmm_13a.zip",
        size: 1610630,
        sha256: "9e45d880e04bc793800c68894153e7839ae52de78427c74cad33e86ad60d36f7",
    },
];

fn pack(key: &str) -> Result<&'static Pack> {
    PACKS.iter().find(|p| p.key == key).with_context(|| format!("No button pack called {key}: xbox or ps5"))
}

/// The installed mods that are this pack: by its name and author (a Wii U pack keeps them when converted).
fn installed(runner: &Runner, p: &Pack) -> Vec<Mod> {
    runner
        .core()
        .mod_manager()
        .mods()
        .filter(|m| m.meta.name.as_str() == p.name && m.meta.author.as_str() == "Proofeek")
        .collect()
}

fn remove(runner: &Runner, p: &Pack, manifests: &mut Manifest) -> Result<bool> {
    let found = installed(runner, p);
    let mods = runner.core().mod_manager();
    for m in &found {
        println!("Removing {}...", m.meta.name);
        manifests.extend(mods.del(m, None)?.as_ref());
    }
    if !found.is_empty() {
        mods.save()?;
    }
    Ok(!found.is_empty())
}

fn download(p: &Pack, dest: &Path) -> Result<()> {
    println!("Downloading {} from {}...", p.name, p.page);
    let (done, total, finished) = (AtomicU64::new(0), AtomicU64::new(p.size), AtomicBool::new(false));
    let result = std::thread::scope(|s| {
        s.spawn(|| {
            while !finished.load(Ordering::Relaxed) {
                println!("progress {} {}", done.load(Ordering::Relaxed), total.load(Ordering::Relaxed));
                let _ = std::io::stdout().flush();
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
        });
        let r = crate::ui::net::download_file(p.url, dest, &done, &total);
        finished.store(true, Ordering::Relaxed);
        r
    });
    result.with_context(|| format!("Could not download {} from GameBanana", p.name))?;
    let data = std::fs::read(dest)?;
    let hash = Sha256::digest(&data).iter().map(|b| format!("{b:02x}")).collect::<String>();
    if data.len() as u64 != p.size || hash != p.sha256 {
        bail!(
            "GameBanana sent another file than the {} this version knows ({} bytes, SHA-256 {hash}): the author may \
             have updated it. Look for a newer Savage Wind or SWMM+.",
            p.name,
            data.len()
        );
    }
    println!("progress {} {}", p.size, p.size);
    Ok(())
}

fn install(runner: &Runner, p: &Pack) -> Result<()> {
    let mut manifests = Manifest::default();
    for other in PACKS {
        remove(runner, other, &mut manifests)?;
    }
    if !manifests.content_files.is_empty() || !manifests.aoc_files.is_empty() {
        runner.core().deploy_manager().apply(Some(manifests))?;
    }
    let dir = swmm_core::util::temp_root().join("controllers");
    std::fs::create_dir_all(&dir)?;
    let file = dir.join(p.file);
    download(p, &file)?;
    let installed = runner.install_mod(&file, None, Some(LAYOUT));
    let _ = std::fs::remove_file(&file);
    let mod_ = installed?.with_context(|| format!("{} could not be installed", p.name))?;
    let mods = runner.core().mod_manager();
    mods.set_button_icons(mod_.as_map_id(), Some(true));
    mods.save()?;
    runner.deploy()?;
    println!("Done! {} by Proofeek is on ({}).", p.name, p.page);
    Ok(())
}

fn status(runner: &Runner) -> Result<()> {
    let packs = PACKS
        .iter()
        .map(|p| {
            let found = installed(runner, p);
            (p.key.to_string(), serde_json::json!({
                "name": p.name,
                "page": p.page,
                "installed": !found.is_empty(),
                "enabled": found.iter().any(|m| m.enabled),
            }))
        })
        .collect::<serde_json::Map<_, _>>();
    println!("{}", serde_json::to_string(&packs)?);
    Ok(())
}

pub fn run(runner: &Runner, action: &str, key: Option<&str>) -> Result<()> {
    match action {
        "install" => install(runner, pack(key.context("Which pack: xbox or ps5")?)?),
        "remove" => {
            let mut manifests = Manifest::default();
            let mut any = false;
            for p in PACKS.iter().filter(|p| key.is_none_or(|k| k == p.key)) {
                any |= remove(runner, p, &mut manifests)?;
            }
            if any {
                println!("Applying changes to merge...");
                runner.core().deploy_manager().apply(Some(manifests))?;
                runner.deploy()?;
            }
            println!("Done!");
            Ok(())
        }
        "status" => status(runner),
        other => bail!("Unknown action {other}: install, remove or status"),
    }
}
