use std::{
    hash::{Hash, Hasher},
    io::{BufReader, Read},
    sync::{Arc, LazyLock},
};

use anyhow::Result;
use parking_lot::RwLock;
use rustc_hash::{FxHashMap, FxHasher};
use swmm_i18n::string_ext::LocString;
use swmm_core::mods::Mod;
use uk_mod::Manifest;
#[allow(deprecated)]
use swmm_widgets::egui_extras::RetainedImage;
use swmm_widgets::{
    egui::{self, Ui},
    PathNode,
};

#[repr(transparent)]
pub struct ModInfo<'a>(pub &'a Mod);

impl ModInfo<'_> {
    #[allow(deprecated)]
    pub fn preview(&self) -> Option<Arc<RetainedImage>> {
        fn load_preview(mod_: &Mod) -> Result<Option<Arc<RetainedImage>>> {
            let mut zip = zip::ZipArchive::new(BufReader::new(std::fs::File::open(&mod_.path)?))?;
            for ext in ["jpg", "jpeg", "png", "svg"] {
                if let Ok(mut file) = zip.by_name(&format!("thumb.{}", ext)) {
                    let mut vec = vec![0; file.size() as usize];
                    file.read_exact(&mut vec)?;
                    return Ok(Some(Arc::new(
                        super::frame::fitted_image(mod_.meta.name.as_str(), &vec, 960, 540)
                            .map_err(|e| anyhow::anyhow!("{}", e))?,
                    )));
                }
            }
            Ok(None)
        }
        if let Some(found) = PREVIEW.read().get(&self.0.hash()) {
            return found.clone();
        }
        let loaded = match load_preview(self.0) {
            Ok(pre) => pre,
            Err(e) => {
                log::error!("Error loading mod preview: {}", e);
                None
            }
        };
        PREVIEW.write().entry(self.0.hash()).or_insert(loaded).clone()
    }
}

#[allow(deprecated)]
static PREVIEW: LazyLock<RwLock<FxHashMap<usize, Option<Arc<RetainedImage>>>>> =
    LazyLock::new(|| RwLock::new(FxHashMap::default()));

/// Drops the cached previews and file trees; they load again when shown (SWMM 0.2.4, by fud).
pub fn release_previews() {
    let mut previews = PREVIEW.write();
    previews.clear();
    previews.shrink_to_fit();
    let mut roots = ROOTS.write();
    roots.clear();
    roots.shrink_to_fit();
}

pub static ROOTS: LazyLock<RwLock<FxHashMap<u64, PathNode>>> =
    LazyLock::new(|| RwLock::new(FxHashMap::default()));

pub fn render_manifest(manifest: &Manifest, ui: &mut Ui) {
    ui.scope(|ui| {
        ui.style_mut().override_text_style = Some(egui::TextStyle::Body);
        ui.spacing_mut().item_spacing.y = 4.;
        if !manifest.content_files.is_empty() {
            let mut hasher = FxHasher::default();
            manifest.content_files.hash(&mut hasher);
            let mut roots = ROOTS.write();
            let content_root = roots.entry(hasher.finish()).or_insert_with(|| {
                let val = "Info_Manifest_BaseFiles".localize();
                let mut root = PathNode::dir(&val);
                manifest.content_files.iter().for_each(|file| {
                    root.build_tree(&file.split('/').map(|s| s.to_owned()).collect(), 0);
                });
                root
            });
            content_root.render_dir(ui);
        }
        if !manifest.aoc_files.is_empty() {
            let mut hasher = FxHasher::default();
            manifest.aoc_files.hash(&mut hasher);
            let mut roots = ROOTS.write();
            let aoc_root = roots.entry(hasher.finish()).or_insert_with(|| {
                let val = "Info_Manifest_DLCFiles".localize();
                let mut root = PathNode::dir(&val);
                manifest.aoc_files.iter().for_each(|file| {
                    root.build_tree(&file.split('/').map(|s| s.to_owned()).collect(), 0);
                });
                root
            });
            aoc_root.render_dir(ui);
        }
    });
}
