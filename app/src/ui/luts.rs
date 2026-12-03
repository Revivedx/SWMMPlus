#![allow(deprecated)]

//! The LUT page: browse the Free LUT Mega Vault, preview a LUT on Savage Wind screenshots, and set it in the game.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
    time::{Duration, SystemTime},
};

use anyhow::{Context, Result};
use flume::{Receiver, Sender};
use swmm_core::{
    luts::{self, Cube, VaultLut},
    savage_wind,
};
use swmm_i18n::string_ext::LocString;
use swmm_widgets::{
    egui::{
        self, load::SizedTexture, Align, ColorImage, Layout, Margin, RichText, ScrollArea, Sense, Stroke,
        TextureHandle, TextureOptions, Ui, Vec2,
    },
    icons::Icon,
    visuals,
};

use super::{chrome, App, Message};

const LIST_WIDTH: f32 = 320.0;
const ROW_HEIGHT: f32 = 44.0;
/// How long the downloaded list of LUTs is used before asking for it again.
const INDEX_TIME: Duration = Duration::from_secs(3 * 24 * 60 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Scene {
    Field,
    Water,
    Sky,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Time {
    Day,
    Evening,
    Night,
}

impl Scene {
    const ALL: [Scene; 3] = [Scene::Field, Scene::Water, Scene::Sky];

    fn key(self) -> &'static str {
        match self {
            Scene::Field => "Lut_Scene_Field",
            Scene::Water => "Lut_Scene_Water",
            Scene::Sky => "Lut_Scene_Sky",
        }
    }
}

impl Time {
    const ALL: [Time; 3] = [Time::Day, Time::Evening, Time::Night];

    fn key(self) -> &'static str {
        match self {
            Time::Day => "Lut_Time_Day",
            Time::Evening => "Lut_Time_Evening",
            Time::Night => "Lut_Time_Night",
        }
    }
}

/// Our own screenshots of the game, original colours, no LUT.
fn shot(scene: Scene, time: Time) -> &'static [u8] {
    match (scene, time) {
        (Scene::Field, Time::Day) => include_bytes!("../../../assets/lut-previews/campo_dia.jpg"),
        (Scene::Field, Time::Evening) => include_bytes!("../../../assets/lut-previews/campo_tarde.jpg"),
        (Scene::Field, Time::Night) => include_bytes!("../../../assets/lut-previews/campo_noche.jpg"),
        (Scene::Water, Time::Day) => include_bytes!("../../../assets/lut-previews/agua_dia.jpg"),
        (Scene::Water, Time::Evening) => include_bytes!("../../../assets/lut-previews/agua_tarde.jpg"),
        (Scene::Water, Time::Night) => include_bytes!("../../../assets/lut-previews/agua_noche.jpg"),
        (Scene::Sky, Time::Day) => include_bytes!("../../../assets/lut-previews/cielo_dia.jpg"),
        (Scene::Sky, Time::Evening) => include_bytes!("../../../assets/lut-previews/cielo_tarde.jpg"),
        (Scene::Sky, Time::Night) => include_bytes!("../../../assets/lut-previews/cielo_noche.jpg"),
    }
}

fn decode(scene: Scene, time: Time) -> Option<Arc<image::RgbaImage>> {
    image::load_from_memory(shot(scene, time)).ok().map(|i| Arc::new(i.to_rgba8()))
}

fn to_color_image(image: &image::RgbaImage) -> ColorImage {
    ColorImage::from_rgba_unmultiplied([image.width() as usize, image.height() as usize], image.as_raw())
}

/// A downloaded LUT being previewed: not in the game until accepted.
struct Preview {
    lut: VaultLut,
    file: PathBuf,
    cube: Arc<Cube>,
}

type GradeKey = (Scene, Time, String, u32);

enum LutEvent {
    Index(Result<Vec<VaultLut>>),
    Downloaded(VaultLut, Result<(PathBuf, Cube)>),
    Graded(GradeKey, ColorImage),
}

/// A row of the list: a folder of the vault (or the player's own LUTs), or a LUT in an open folder.
#[derive(Clone)]
enum Row {
    Folder { folder: String, label: String, count: usize, open: bool },
    Lut(usize),
}

/// The folder of the player's own LUTs: Savage Wind's LUT folder and the files they add.
const OWN_FOLDER: &str = "";
const LOCAL: &str = "local:";

pub struct LutState {
    /// The player's own LUTs first, then the vault's.
    luts: Arc<Vec<VaultLut>>,
    vault: Vec<VaultLut>,
    own: Vec<VaultLut>,
    rows: Vec<Row>,
    matches: usize,
    open: HashSet<String>,
    query: String,
    loading: bool,
    loaded_once: bool,
    error: Option<String>,
    selected: Option<usize>,
    scene: Scene,
    time: Time,
    strength: u32,
    preview: Option<Preview>,
    downloading: Option<String>,
    originals: HashMap<(Scene, Time), (Arc<image::RgbaImage>, TextureHandle)>,
    graded: Option<(GradeKey, TextureHandle)>,
    grading: Option<GradeKey>,
    current: Option<(String, u32)>,
    tx: Sender<LutEvent>,
    rx: Receiver<LutEvent>,
}

impl Default for LutState {
    fn default() -> Self {
        let (tx, rx) = flume::unbounded();
        Self {
            luts: Arc::new(Vec::new()),
            vault: Vec::new(),
            own: Vec::new(),
            rows: Vec::new(),
            matches: 0,
            open: [OWN_FOLDER.to_string()].into_iter().collect(),
            query: String::new(),
            loading: false,
            loaded_once: false,
            error: None,
            selected: None,
            scene: Scene::Field,
            time: Time::Day,
            strength: 100,
            preview: None,
            downloading: None,
            originals: HashMap::new(),
            graded: None,
            grading: None,
            current: None,
            tx,
            rx,
        }
    }
}

/// The vault's list: the copy in SWMM+'s storage folder while it's recent, otherwise downloaded again (the old copy
/// if that fails).
fn load_index(cache: PathBuf) -> Result<Vec<VaultLut>> {
    let fresh = std::fs::metadata(&cache)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .is_some_and(|age| age < INDEX_TIME);
    if fresh {
        if let Ok(luts) = std::fs::read(&cache).map_err(anyhow::Error::from).and_then(|d| luts::parse_index(&d)) {
            return Ok(luts);
        }
    }
    let fetched = super::net::response_with_status(luts::VAULT_INDEX).and_then(|(status, data)| {
        anyhow::ensure!((200..300).contains(&status), "GitHub answered with HTTP {status}");
        let luts = luts::parse_index(&data)?;
        std::fs::write(&cache, &data).ok();
        Ok(luts)
    });
    match fetched {
        Ok(luts) => Ok(luts),
        Err(e) => {
            log::warn!("Couldn't download the LUT list: {e:?}");
            std::fs::read(&cache)
                .map_err(anyhow::Error::from)
                .and_then(|d| luts::parse_index(&d))
                .map_err(|_| e.context("Couldn't download the list of LUTs"))
        }
    }
}

/// A ReShade-style PNG strip as Savage Wind reads one (runtime/color_grade.c read_strip): N slices of N x N side by
/// side, the slice blue, x in a slice red, y green.
fn read_strip(path: &std::path::Path) -> Result<Cube> {
    let image = image::open(path).context("Couldn't read the picture")?.to_rgba8();
    let (w, h) = (image.width() as usize, image.height() as usize);
    anyhow::ensure!((2..=64).contains(&h) && w == h * h, "{w} x {h} is not a LUT strip (N*N x N, e.g. 1024 x 32)");
    let n = h;
    let mut rgb = vec![0f32; n * n * n * 3];
    for b in 0..n {
        for g in 0..n {
            for r in 0..n {
                let px = image.get_pixel((b * n + r) as u32, g as u32);
                let o = ((b * n + g) * n + r) * 3;
                for k in 0..3 {
                    rgb[o + k] = px[k] as f32 / 255.0;
                }
            }
        }
    }
    Ok(Cube { size: n, rgb, domain_min: [0.0; 3], domain_max: [1.0; 3] })
}

/// A LUT on this PC (the player's own), as a list entry.
fn own_lut(path: &std::path::Path) -> Option<VaultLut> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if ext != "cube" && ext != "png" {
        return None;
    }
    Some(VaultLut {
        name: path.file_stem()?.to_string_lossy().into_owned(),
        file_name: path.file_name()?.to_string_lossy().into_owned(),
        path: format!("{LOCAL}{}", path.display()),
        category: "Lut_YourLuts".localize().into_owned(),
        folder: OWN_FOLDER.to_string(),
        style: ext.to_uppercase(),
        size: 0,
        size_kb: std::fs::metadata(path).map(|m| m.len().div_ceil(1024)).unwrap_or(0),
    })
}

/// The LUTs in Savage Wind's LUT folder.
fn own_luts(data_root: Option<&std::path::Path>) -> Vec<VaultLut> {
    let Some(folder) = data_root.map(luts::lut_folder) else { return Vec::new() };
    let mut found: Vec<VaultLut> = std::fs::read_dir(folder)
        .map(|entries| entries.filter_map(|e| e.ok()).filter_map(|e| own_lut(&e.path())).collect())
        .unwrap_or_default();
    found.sort_by_key(|l| l.name.to_lowercase());
    found
}

fn download(lut: &VaultLut) -> Result<(PathBuf, Cube)> {
    let cube = if let Some(path) = lut.path.strip_prefix(LOCAL) {
        let path = std::path::Path::new(path);
        if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")) {
            read_strip(path)?
        } else {
            let text = std::fs::read_to_string(path).context("Couldn't read the LUT")?;
            luts::read_lut(&text).context("SWMM+ can't read this LUT")?
        }
    } else {
        let (status, data) = super::net::response_with_status(&lut.url()).context("Couldn't reach GitHub")?;
        anyhow::ensure!((200..300).contains(&status), "GitHub answered with HTTP {status}");
        let text = String::from_utf8_lossy(&data);
        luts::read_lut(&text).context("SWMM+ can't read this LUT")?
    };
    let folder = swmm_core::util::temp_root().join("lut-preview");
    std::fs::create_dir_all(&folder)?;
    let file = folder.join(lut.install_name());
    std::fs::write(&file, cube.to_text(&lut.name))?;
    Ok((file, cube))
}

fn format_kb(kb: u64) -> String {
    if kb >= 1024 { format!("{:.1} MB", kb as f64 / 1024.0) } else { format!("{kb} KB") }
}

impl LutState {
    /// The list again: the player's LUTs, then the vault's, each folder with the LUTs that match the search (all
    /// of them open while searching).
    fn refilter(&mut self) {
        let mut all = self.own.clone();
        all.extend(self.vault.iter().cloned());
        self.luts = Arc::new(all);
        let words: Vec<String> = self.query.to_lowercase().split_whitespace().map(str::to_string).collect();
        let mut rows = Vec::new();
        let mut matches = 0;
        let mut i = 0;
        while i < self.luts.len() {
            let folder = self.luts[i].folder.clone();
            let label = if folder == OWN_FOLDER { "Lut_YourLuts".localize().into_owned() } else { self.luts[i].category.clone() };
            let mut inside = Vec::new();
            while i < self.luts.len() && self.luts[i].folder == folder {
                let l = &self.luts[i];
                let hay = format!("{} {} {}", l.name, l.style, l.category).to_lowercase();
                if words.iter().all(|w| hay.contains(w)) {
                    inside.push(i);
                }
                i += 1;
            }
            if inside.is_empty() && !(folder == OWN_FOLDER && words.is_empty()) {
                continue;
            }
            matches += inside.len();
            let open = !words.is_empty() || self.open.contains(&folder);
            rows.push(Row::Folder { folder, label, count: inside.len(), open });
            if open {
                rows.extend(inside.into_iter().map(Row::Lut));
            }
        }
        self.rows = rows;
        self.matches = matches;
    }

    fn start_preview(&mut self, lut: VaultLut, ctx: &egui::Context) {
        self.error = None;
        self.downloading = Some(lut.path.clone());
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = download(&lut);
            tx.send(LutEvent::Downloaded(lut, result)).ok();
            ctx.request_repaint();
        });
    }

    fn reload(&mut self, storage: PathBuf) {
        self.loading = true;
        self.error = None;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            std::fs::create_dir_all(&storage).ok();
            tx.send(LutEvent::Index(load_index(storage.join("lut-index.json")))).ok();
        });
    }

    fn drop_preview(&mut self) {
        if let Some(preview) = self.preview.take() {
            std::fs::remove_file(&preview.file).ok();
        }
        self.graded = None;
        self.grading = None;
    }

    fn poll(&mut self, ctx: &egui::Context) {
        while let Ok(event) = self.rx.try_recv() {
            match event {
                LutEvent::Index(Ok(luts)) => {
                    self.loading = false;
                    let selected = self.selected.and_then(|i| self.luts.get(i)).map(|l| l.path.clone());
                    self.vault = luts;
                    self.refilter();
                    self.selected = selected.and_then(|p| self.luts.iter().position(|l| l.path == p));
                }
                LutEvent::Index(Err(e)) => {
                    self.loading = false;
                    self.error = Some(format!("{e:#}"));
                }
                LutEvent::Downloaded(lut, result) => {
                    if self.downloading.as_deref() != Some(lut.path.as_str()) {
                        if let Ok((file, _)) = result {
                            std::fs::remove_file(file).ok();
                        }
                        continue;
                    }
                    self.downloading = None;
                    match result {
                        Ok((file, cube)) => {
                            self.drop_preview();
                            self.preview = Some(Preview { lut, file, cube: Arc::new(cube) });
                        }
                        Err(e) => {
                            log::warn!("LUT preview: {e:?}");
                            self.error = Some(format!("{e:#}"));
                        }
                    }
                }
                LutEvent::Graded(key, image) => {
                    if self.grading.as_ref() == Some(&key) {
                        self.grading = None;
                    }
                    let texture = ctx.load_texture("lut-graded", image, TextureOptions::LINEAR);
                    self.graded = Some((key, texture));
                }
            }
            ctx.request_repaint();
        }
    }

    fn original(&mut self, ctx: &egui::Context, scene: Scene, time: Time) -> Option<(Arc<image::RgbaImage>, TextureHandle)> {
        if let Some(found) = self.originals.get(&(scene, time)) {
            return Some(found.clone());
        }
        let image = decode(scene, time)?;
        let texture = ctx.load_texture(format!("lut-shot-{scene:?}-{time:?}"), to_color_image(&image), TextureOptions::LINEAR);
        self.originals.insert((scene, time), (image.clone(), texture.clone()));
        Some((image, texture))
    }

    /// The graded picture for the scene shown, made in the background when the scene, LUT or strength change.
    fn graded_texture(&mut self, ctx: &egui::Context, image: Arc<image::RgbaImage>) -> Option<TextureHandle> {
        let preview = self.preview.as_ref()?;
        let key: GradeKey = (self.scene, self.time, preview.lut.path.clone(), self.strength);
        let have = self.graded.as_ref().is_some_and(|(k, _)| k == &key);
        if !have && self.grading.as_ref() != Some(&key) {
            self.grading = Some(key.clone());
            let (cube, tx, ctx) = (preview.cube.clone(), self.tx.clone(), ctx.clone());
            let strength = self.strength as f32 / 100.0;
            std::thread::spawn(move || {
                let mut pixels = (*image).clone();
                cube.apply(&mut pixels, strength);
                tx.send(LutEvent::Graded(key, to_color_image(&pixels))).ok();
                ctx.request_repaint();
            });
        }
        // (the last graded picture while the next is made: no flash of the original)
        self.graded.as_ref().map(|(_, t)| t.clone())
    }
}

fn segmented<T: Copy + PartialEq>(ui: &mut Ui, value: &mut T, items: &[T], label: impl Fn(T) -> String) {
    let palette = visuals::palette(ui);
    egui::Frame::none()
        .fill(palette.raised)
        .stroke(Stroke::new(1.0_f32, palette.border))
        .rounding(8.0)
        .inner_margin(Margin::same(3.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for item in items {
                    let picked = *value == *item;
                    let text = RichText::new(label(*item)).size(13.0).color(if picked { palette.text } else { palette.muted });
                    let button = egui::Button::new(text)
                        .fill(if picked { palette.hover } else { egui::Color32::TRANSPARENT })
                        .stroke(Stroke::NONE)
                        .rounding(6.0)
                        .min_size(Vec2::new(70.0, 26.0));
                    if ui.add(button).clicked() {
                        *value = *item;
                    }
                }
            });
        });
}

impl App {
    fn lut_data_root(&self) -> Option<PathBuf> {
        savage_wind::data_root(&self.core.settings().savage_wind)
    }

    pub fn render_luts(&mut self, ui: &mut Ui) {
        let storage = self.core.settings().storage_dir.clone();
        let data_root = self.lut_data_root();
        let sender = self.channel.0.clone();
        let mut state = self.luts.borrow_mut();
        state.poll(ui.ctx());
        if !state.loaded_once {
            state.loaded_once = true;
            state.current = data_root.as_deref().and_then(luts::current);
            state.own = own_luts(data_root.as_deref());
            state.refilter();
            state.reload(storage.clone());
        }
        let palette = visuals::palette(ui);

        // Search and category.
        let mut changed = false;
        ui.horizontal(|ui| {
            let filter_width = 190.0;
            let search_width = (ui.available_width() - filter_width - ui.spacing().item_spacing.x).max(160.0);
            egui::Frame::none()
                .fill(palette.raised)
                .stroke(Stroke::new(1.0_f32, palette.border))
                .rounding(8.0)
                .inner_margin(Margin::symmetric(10.0, 6.0))
                .show(ui, |ui| {
                    ui.set_width(search_width - 22.0);
                    ui.horizontal(|ui| {
                        ui.label(Icon::Search.rich(12.0).color(palette.muted));
                        let search = ui.add(
                            egui::TextEdit::singleline(&mut state.query)
                                .frame(false)
                                .hint_text("Lut_Search".localize())
                                .desired_width(f32::INFINITY),
                        );
                        changed |= search.changed();
                    });
                });
            let label = swmm_widgets::icons::icon_text_job(ui, Icon::FileImport, &"Lut_AddOwn".localize(), None);
            let button = ui
                .add(egui::Button::new(label).truncate().min_size(Vec2::new(filter_width, 32.0)))
                .on_hover_text("Lut_AddOwn_Desc".localize());
            if button.clicked() {
                if let Some(path) = rfd::FileDialog::new().add_filter("LUT", &["cube", "png"]).pick_file() {
                    match own_lut(&path) {
                        Some(lut) => {
                            state.own.retain(|l| l.path != lut.path);
                            state.own.insert(0, lut.clone());
                            state.open.insert(OWN_FOLDER.to_string());
                            state.query.clear();
                            state.refilter();
                            state.selected = state.luts.iter().position(|l| l.path == lut.path);
                            state.start_preview(lut, ui.ctx());
                        }
                        None => state.error = Some("Lut_AddOwn_Bad".localize().into_owned()),
                    }
                }
            }
        });
        if changed {
            state.refilter();
        }
        ui.add_space(14.0);

        // The list.
        egui::SidePanel::left("lutList")
            .resizable(false)
            .exact_width(LIST_WIDTH)
            .show_separator_line(false)
            .frame(egui::Frame::none().inner_margin(Margin { right: 18.0, ..Default::default() }))
            .show_inside(ui, |ui| {
                egui::TopBottomPanel::bottom("lutCredit")
                    .show_separator_line(false)
                    .frame(egui::Frame::none().inner_margin(Margin { top: 8.0, ..Default::default() }))
                    .show_inside(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            ui.label(
                                RichText::new(format!("{} {}", state.matches, "Lut_Count".localize()))
                                    .size(12.0)
                                    .color(palette.muted),
                            );
                            ui.label(RichText::new("·").size(12.0).color(palette.muted));
                            ui.hyperlink_to(RichText::new("Free LUT Mega Vault").size(12.0), luts::VAULT_PAGE);
                        });
                    });
                egui::CentralPanel::default().frame(egui::Frame::none()).show_inside(ui, |ui| {
                    if state.loading && state.luts.is_empty() {
                        ui.centered_and_justified(|ui| chrome::progress_ring(ui, 28.0, palette.accent_text));
                        return;
                    }
                    if state.rows.is_empty() {
                        ui.centered_and_justified(|ui| {
                            ui.label(RichText::new("Lut_Empty".localize()).color(palette.muted));
                        });
                        return;
                    }
                    let rows = state.rows.clone();
                    let luts_list = state.luts.clone();
                    let in_game = state.current.as_ref().map(|(id, _)| id.clone());
                    let mut toggle: Option<String> = None;
                    ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
                    ui.spacing_mut().scroll.bar_width = 8.0;
                    ScrollArea::vertical()
                        .id_source("lutScroll")
                        .auto_shrink([false, false])
                        .show_rows(ui, ROW_HEIGHT, rows.len(), |ui, range| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            for row in &rows[range] {
                                let (rect, response) =
                                    ui.allocate_exact_size(Vec2::new(ui.available_width() - 10.0, ROW_HEIGHT), Sense::click());
                                let painter = ui.painter().with_clip_rect(rect.shrink(2.0));
                                match row {
                                    Row::Folder { folder, label, count, open } => {
                                        if response.hovered() {
                                            ui.painter().rect_filled(rect.shrink2(Vec2::new(0.0, 2.0)), 6.0, palette.hover.gamma_multiply(0.5));
                                        }
                                        let icons = egui::FontId::new(12.0, swmm_widgets::icons::icon_family());
                                        let chevron = if *open { Icon::ChevronDown } else { Icon::ChevronRight };
                                        painter.text(
                                            egui::pos2(rect.left() + 10.0, rect.center().y),
                                            egui::Align2::LEFT_CENTER,
                                            chevron.glyph().to_string(),
                                            egui::FontId::new(10.0, swmm_widgets::icons::icon_family()),
                                            palette.muted,
                                        );
                                        let folder_icon = if *open { Icon::FolderOpen } else { Icon::Folder };
                                        painter.text(
                                            egui::pos2(rect.left() + 26.0, rect.center().y),
                                            egui::Align2::LEFT_CENTER,
                                            folder_icon.glyph().to_string(),
                                            icons,
                                            palette.accent_text,
                                        );
                                        painter.text(
                                            egui::pos2(rect.left() + 46.0, rect.center().y),
                                            egui::Align2::LEFT_CENTER,
                                            label,
                                            egui::FontId::proportional(13.5),
                                            palette.text,
                                        );
                                        painter.text(
                                            egui::pos2(rect.right() - 10.0, rect.center().y),
                                            egui::Align2::RIGHT_CENTER,
                                            count.to_string(),
                                            egui::FontId::proportional(11.5),
                                            palette.muted,
                                        );
                                        if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                            toggle = Some(folder.clone());
                                        }
                                    }
                                    Row::Lut(index) => {
                                        let index = *index;
                                        let lut = &luts_list[index];
                                        let selected = state.selected == Some(index);
                                        let previewing = state.preview.as_ref().is_some_and(|p| p.lut.path == lut.path);
                                        let active = in_game.as_deref() == Some(lut.install_name().as_str())
                                            || (lut.folder == OWN_FOLDER && in_game.as_deref() == Some(lut.file_name.as_str()));
                                        if selected || response.hovered() {
                                            ui.painter().rect_filled(
                                                rect.shrink2(Vec2::new(0.0, 2.0)),
                                                6.0,
                                                palette.hover.gamma_multiply(if selected { 1.0 } else { 0.5 }),
                                            );
                                        }
                                        let left = rect.left() + 28.0;
                                        let name_color =
                                            if selected { palette.text } else { chrome::mix(palette.muted, palette.text, 0.7) };
                                        painter.text(
                                            egui::pos2(left, rect.top() + 6.0),
                                            egui::Align2::LEFT_TOP,
                                            &lut.name,
                                            egui::FontId::proportional(13.5),
                                            name_color,
                                        );
                                        let meta = if lut.folder == OWN_FOLDER {
                                            format!("{} · {}", lut.style, format_kb(lut.size_kb))
                                        } else {
                                            format!("{} · {}pt", lut.style, lut.size)
                                        };
                                        painter.text(
                                            egui::pos2(left, rect.top() + 25.0),
                                            egui::Align2::LEFT_TOP,
                                            meta,
                                            egui::FontId::proportional(11.5),
                                            palette.muted,
                                        );
                                        let mark = if previewing {
                                            Some((Icon::Eye, palette.accent_text))
                                        } else if active {
                                            Some((Icon::Check, visuals::GREEN))
                                        } else {
                                            None
                                        };
                                        if let Some((icon, color)) = mark {
                                            ui.painter().text(
                                                egui::pos2(rect.right() - 12.0, rect.center().y),
                                                egui::Align2::RIGHT_CENTER,
                                                icon.glyph().to_string(),
                                                egui::FontId::new(12.0, swmm_widgets::icons::icon_family()),
                                                color,
                                            );
                                        }
                                        if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                            state.selected = Some(index);
                                        }
                                    }
                                }
                            }
                        });
                    if let Some(folder) = toggle {
                        if !state.open.remove(&folder) {
                            state.open.insert(folder);
                        }
                        state.refilter();
                    }
                });
            });

        // The preview.
        egui::CentralPanel::default().frame(egui::Frame::none()).show_inside(ui, |ui| {
            ui.horizontal(|ui| {
                let mut scene = state.scene;
                segmented(ui, &mut scene, &Scene::ALL, |s| s.key().localize().into_owned());
                state.scene = scene;
                ui.add_space(8.0);
                let mut time = state.time;
                segmented(ui, &mut time, &Time::ALL, |t| t.key().localize().into_owned());
                state.time = time;
            });
            ui.add_space(10.0);
            let (scene, time) = (state.scene, state.time);
            let Some((image, original)) = state.original(ui.ctx(), scene, time) else { return };
            let graded = state.graded_texture(ui.ctx(), image);
            let controls_height = 180.0;
            let width = ui.available_width().min((ui.available_height() - controls_height).max(120.0) * 16.0 / 9.0);
            let size = Vec2::new(width, width * 9.0 / 16.0);
            let (rect, picture) = ui.allocate_exact_size(size, Sense::click_and_drag());
            let comparing = picture.is_pointer_button_down_on();
            let texture = if comparing { None } else { graded.as_ref() };
            let texture = texture.unwrap_or(&original);
            egui::Image::from_texture(SizedTexture::from_handle(texture))
                .rounding(8.0)
                .paint_at(ui, rect);
            if state.grading.is_some() && graded.is_none() || state.downloading.is_some() {
                let center = rect.center();
                let ring = egui::Rect::from_center_size(center, Vec2::splat(40.0));
                ui.painter().rect_filled(ring.expand(8.0), 12.0, palette.base.gamma_multiply(0.8));
                ui.allocate_ui_at_rect(ring, |ui| {
                    chrome::progress_ring(ui, 22.0, palette.accent_text);
                });
            }
            if state.preview.is_some() {
                let tag = if comparing { "Lut_Original".localize() } else { "Lut_HoldToCompare".localize() };
                let pos = rect.left_bottom() + Vec2::new(10.0, -10.0);
                let galley = ui.painter().layout_no_wrap(tag.into_owned(), egui::FontId::proportional(12.0), palette.text);
                let bg = egui::Rect::from_min_size(pos - Vec2::new(0.0, galley.size().y + 8.0), galley.size() + Vec2::new(16.0, 8.0));
                ui.painter().rect_filled(bg, 6.0, palette.base.gamma_multiply(0.75));
                ui.painter().galley(bg.min + Vec2::new(8.0, 4.0), galley, palette.text);
            }
            ui.add_space(12.0);

            if let Some(error) = state.error.clone() {
                ui.horizontal(|ui| {
                    ui.label(Icon::Warning.rich(13.0).color(ui.visuals().warn_fg_color));
                    ui.label(RichText::new(error).size(12.5).color(ui.visuals().warn_fg_color));
                });
                ui.add_space(6.0);
            }

            let selected = state.selected.and_then(|i| state.luts.get(i).cloned());
            let previewing = state.preview.as_ref().map(|p| p.lut.clone());
            ui.horizontal(|ui| {
                let shown = previewing.clone().or(selected.clone());
                let info_width = (ui.available_width() - 360.0).max(160.0);
                ui.allocate_ui(Vec2::new(info_width, 60.0), |ui| ui.vertical(|ui| {
                    ui.set_width(info_width);
                    match &shown {
                        Some(lut) => {
                            ui.add(egui::Label::new(RichText::new(&lut.name).size(16.0).color(palette.text)).truncate());
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!("{} · {} · {}pt", lut.category, lut.style, lut.size))
                                        .size(12.0)
                                        .color(palette.muted),
                                )
                                .truncate(),
                            );
                        }
                        None => {
                            ui.label(RichText::new("Lut_PickOne".localize()).color(palette.muted));
                        }
                    }
                    let now = match &state.current {
                        Some((id, strength)) => format!(
                            "{} {} ({strength}%)",
                            "Lut_InGame".localize(),
                            id.strip_prefix("sw:").unwrap_or(id).trim_end_matches(".cube")
                        ),
                        None => format!("{} {}", "Lut_InGame".localize(), "Lut_None".localize()),
                    };
                    ui.add(egui::Label::new(RichText::new(now).size(12.0).color(palette.muted)).truncate());
                }));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let Some(preview_lut) = &previewing {
                        if ui
                            .add(egui::Button::new(RichText::new("Lut_Accept".localize()).color(egui::Color32::WHITE))
                                .fill(visuals::ACCENT)
                                .min_size(Vec2::new(110.0, 32.0)))
                            .clicked()
                        {
                            let result = data_root
                                .as_deref()
                                .context("Savage Wind isn't set up in Settings yet")
                                .and_then(|root| {
                                    let file = state.preview.as_ref().map(|p| p.file.clone()).context("no preview")?;
                                    luts::install(root, &file, &preview_lut.install_name(), state.strength)?;
                                    Ok(root.to_path_buf())
                                });
                            match result {
                                Ok(root) => {
                                    state.drop_preview();
                                    state.current = luts::current(&root);
                                    let selected = state.selected.and_then(|i| state.luts.get(i)).map(|l| l.path.clone());
                                    state.own = own_luts(Some(&root));
                                    state.refilter();
                                    state.selected = selected.and_then(|p| state.luts.iter().position(|l| l.path == p));
                                    state.error = None;
                                    sender
                                        .send(Message::Toast("Lut_Applied".localize().replace("{name}", &preview_lut.name)))
                                        .ok();
                                }
                                Err(e) => state.error = Some(format!("{e:#}")),
                            }
                        }
                        if ui.add(egui::Button::new("Lut_Cancel".localize()).min_size(Vec2::new(90.0, 32.0))).clicked() {
                            state.drop_preview();
                        }
                    }
                    let can_preview = selected.as_ref().is_some_and(|s| previewing.as_ref().is_none_or(|p| p.path != s.path));
                    if let Some(lut) = selected.filter(|_| can_preview) {
                        let busy = state.downloading.is_some();
                        let text = format!("{}  ({})", "Lut_Preview".localize(), format_kb(lut.size_kb));
                        let job = swmm_widgets::icons::icon_text_job(ui, Icon::Eye, &text, None);
                        if ui.add_enabled(!busy, egui::Button::new(job).min_size(Vec2::new(130.0, 32.0))).clicked() {
                            state.start_preview(lut, ui.ctx());
                        }
                    }
                    if previewing.is_none() && state.current.is_some() {
                        if ui.add(egui::Button::new("Lut_TurnOff".localize()).min_size(Vec2::new(90.0, 32.0))).clicked() {
                            if let Some(root) = data_root.as_deref() {
                                match luts::turn_off(root) {
                                    Ok(()) => state.current = None,
                                    Err(e) => state.error = Some(format!("{e:#}")),
                                }
                            }
                        }
                    }
                });
            });
            if state.preview.is_some() {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Lut_Strength".localize()).size(12.5).color(palette.muted));
                    ui.spacing_mut().slider_width = 220.0;
                    let mut strength = state.strength;
                    ui.add(egui::Slider::new(&mut strength, 0..=100).suffix("%"));
                    state.strength = strength;
                });
            }
            ui.add_space(6.0);
            ui.label(RichText::new("Lut_Note".localize()).size(11.5).color(palette.muted));
        });
    }
}
