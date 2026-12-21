#![allow(deprecated)]

//! The Character page: makes another hero from the game's own parts and the player's files, shown in 3D as it changes.

use std::{
    borrow::Cow,
    collections::{HashMap, HashSet, VecDeque},
    ops::DerefMut,
    path::PathBuf,
    sync::Arc,
};

use anyhow::{Context, Result};
use flume::{Receiver, Sender};
use swmm_core::{
    character::{
        build::Editor,
        game::Choice,
        image::Image,
        import,
        look::{Body, BrowFrom, Extra, HairFrom, Kind, Look, Paint, Place, Race, Rgb, Shape},
        race,
        store, view,
    },
    game_dir::GameDir,
    savage_wind,
};
use swmm_i18n::string_ext::LocString;
use swmm_widgets::{
    egui::{
        self, load::SizedTexture, vec2, Align, Align2, Color32, ColorImage, FontId, Layout, Margin, RichText,
        ScrollArea, Sense, Stroke, TextureHandle, TextureOptions, Ui, Vec2,
    },
    icons::{icon_text_job, Icon},
    visuals,
};

use super::{chrome, jobs, App, Message};

const PANEL_WIDTH: f32 = 452.0;
const TILE: Vec2 = vec2(98.0, 112.0);
const THUMB: usize = 160;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Tab {
    Race,
    Hair,
    Face,
    Eyes,
    Brows,
    Skin,
    Beard,
}

impl Tab {
    const ALL: [Tab; 7] =
        [Tab::Race, Tab::Hair, Tab::Face, Tab::Eyes, Tab::Brows, Tab::Skin, Tab::Beard];

    fn key(self) -> &'static str {
        match self {
            Tab::Race => "Chr_Tab_Race",
            Tab::Hair => "Chr_Tab_Hair",
            Tab::Face => "Chr_Tab_Face",
            Tab::Eyes => "Chr_Tab_Eyes",
            Tab::Brows => "Chr_Tab_Brows",
            Tab::Skin => "Chr_Tab_Skin",
            Tab::Beard => "Chr_Tab_Beard",
        }
    }
}

#[derive(Clone, PartialEq)]
struct View {
    look: Look,
    armour: Option<String>,
    camera: view::Camera,
    size: [usize; 2],
    back: [u8; 3],
}

struct Thumb {
    id: String,
    look: Look,
    camera: view::Camera,
    back: [u8; 3],
}

enum Ask {
    /// The bool asks for the smooth picture instead of the quick one.
    View(Box<View>, bool),
    Thumb(Box<Thumb>),
}

enum Event {
    Opened(Result<Arc<Editor>>, Vec<(String, String)>),
    Drawn(Box<View>, bool, ColorImage),
    Thumb(String, Option<ColorImage>),
    Failed(Box<View>, String),
}

fn to_color_image(i: &Image) -> ColorImage {
    ColorImage { size: [i.w, i.h], pixels: i.px.iter().map(|p| Color32::from_rgb(p[0], p[1], p[2])).collect() }
}

/// Opens the game's parts, then draws whatever was asked for last; the small pictures wait for the large one.
fn work(romfs: GameDir, language: String, asks: Receiver<Ask>, events: Sender<Event>, ctx: egui::Context) {
    let send = |e: Event| {
        events.send(e).ok();
        ctx.request_repaint();
    };
    let editor = match Editor::open(&romfs) {
        Ok(e) => Arc::new(e),
        Err(e) => return send(Event::Opened(Err(e), vec![])),
    };
    let headgear = editor.game.headgear(&language).unwrap_or_else(|e| {
        log::warn!("The headgear's names can't be read: {e:#}");
        editor.game.armours().into_iter().map(|n| (n.clone(), n)).collect()
    });
    send(Event::Opened(Ok(editor.clone()), headgear));
    let mut thumbs: VecDeque<Box<Thumb>> = VecDeque::new();
    let mut parts: Option<(Look, Option<String>, Vec<view::Part>)> = None;
    // Pixels drawn in a second.
    let mut pace = 3e7_f32;
    loop {
        let mut new: Vec<Ask> = Vec::new();
        if thumbs.is_empty() {
            match asks.recv() {
                Ok(a) => new.push(a),
                // The page is gone.
                Err(_) => return,
            }
        } else if asks.is_disconnected() {
            return;
        }
        new.extend(asks.try_iter());
        let mut last = None;
        for a in new {
            match a {
                Ask::View(v, fine) => last = Some((v, fine)),
                Ask::Thumb(t) => thumbs.push_back(t),
            }
        }
        if let Some((v, fine)) = last {
            if !parts.as_ref().is_some_and(|(l, a, _)| *l == v.look && *a == v.armour) {
                match editor.preview(&v.look, v.armour.as_deref()) {
                    Ok(p) => parts = Some((v.look.clone(), v.armour.clone(), p)),
                    Err(e) => {
                        send(Event::Failed(v, format!("{e:#}")));
                        continue;
                    }
                }
            }
            let Some((_, _, p)) = &parts else { continue };
            // While something moves, as sharp as this computer can draw without it lagging behind.
            let all = (v.size[0] * v.size[1]) as f32;
            let k = if fine { 1.0 } else { (pace * 0.03 / all).sqrt().clamp(0.35, 1.0) };
            let [w, h] = v.size.map(|n| ((n as f32 * k) as usize).max(1));
            let start = std::time::Instant::now();
            let i = view::draw(p, &v.camera, w, h, if fine { 2 } else { 1 }, v.back);
            if !fine {
                pace = pace * 0.6 + (w * h) as f32 / start.elapsed().as_secs_f32().max(1e-4) * 0.4;
            }
            send(Event::Drawn(v, fine, to_color_image(&i)));
        } else if let Some(t) = thumbs.pop_front() {
            let i = editor.preview(&t.look, None).map(|p| view::draw(&p, &t.camera, THUMB, THUMB, 2, t.back));
            if let Err(e) = &i {
                log::warn!("{} can't be drawn: {e:#}", t.id);
            }
            send(Event::Thumb(t.id, i.ok().map(|i| to_color_image(&i))));
        }
    }
}

#[derive(Default)]
struct Lists {
    hairs: Vec<Choice>,
    beards: Vec<Choice>,
    moustaches: Vec<Choice>,
    glasses: Vec<Choice>,
    headgear: Vec<(String, String)>,
    /// Hair the player brought.
    own: Vec<PathBuf>,
}

pub struct CharacterState {
    romfs: Option<GameDir>,
    asks: Option<Sender<Ask>>,
    events: Option<Receiver<Event>>,
    editor: Option<Arc<Editor>>,
    lists: Lists,
    look: Look,
    /// Earlier looks, the newest last.
    undo: Vec<Look>,
    redo: Vec<Look>,
    /// The look before the mouse button went down: one step of undo for a whole drag.
    steady: Look,
    tab: Tab,
    two_colours: bool,
    armour: Option<String>,
    yaw: f32,
    pitch: f32,
    distance: f32,
    turned: bool,
    asked: Option<(View, bool)>,
    drawn: Option<(View, bool)>,
    picture: Option<TextureHandle>,
    thumbs: HashMap<String, Option<TextureHandle>>,
    thumbs_asked: HashSet<String>,
    error: Option<String>,
    /// Something couldn't be read or drawn since the last look at the game files.
    failed: bool,
    folder: PathBuf,
    name: String,
    conflicts: Vec<String>,
    /// How many mods were on when the conflicts were looked for.
    mods_seen: Vec<usize>,
    in_game: bool,
}

impl Default for CharacterState {
    fn default() -> Self {
        Self {
            romfs: None,
            asks: None,
            events: None,
            editor: None,
            lists: Lists::default(),
            look: Look::default(),
            undo: vec![],
            redo: vec![],
            steady: Look::default(),
            tab: Tab::Race,
            two_colours: false,
            armour: None,
            yaw: 0.35,
            pitch: 0.05,
            distance: WHOLE,
            turned: false,
            asked: None,
            drawn: None,
            picture: None,
            thumbs: HashMap::new(),
            thumbs_asked: HashSet::new(),
            error: None,
            failed: false,
            folder: PathBuf::new(),
            name: String::new(),
            conflicts: vec![],
            mods_seen: vec![],
            in_game: false,
        }
    }
}

/// From how far the whole body is seen.
const WHOLE: f32 = 3.2;

fn race_key(r: Race) -> &'static str {
    match r {
        Race::Hylian => "Chr_Race_Hylian",
        Race::Sheikah => "Chr_Race_Sheikah",
        Race::Gerudo => "Chr_Race_Gerudo",
        Race::Zora => "Chr_Race_Zora",
        Race::Rito => "Chr_Race_Rito",
        Race::Goron => "Chr_Race_Goron",
        Race::Korok => "Chr_Race_Korok",
    }
}

/// One of a few to choose from.
fn chip(ui: &mut Ui, picked: bool, key: &'static str, wide: f32) -> egui::Response {
    let palette = visuals::palette(ui);
    let text = RichText::new(key.localize()).size(13.0).color(if picked { palette.text } else { palette.muted });
    let stroke = if picked { Stroke::new(2.0_f32, palette.accent_text) } else { Stroke::new(1.0_f32, palette.border) };
    let button = egui::Button::new(text).fill(if picked { palette.hover } else { palette.raised });
    ui.add(button.stroke(stroke).rounding(6.0).min_size(vec2(wide, 30.0)))
}

fn head_camera(distance: f32, up: f32, yaw: f32) -> view::Camera {
    view::Camera { target: [0., 1.58 + up, 0.02], yaw, pitch: 0.05, distance }
}

fn rgb(c: Color32) -> [u8; 3] {
    [c.r(), c.g(), c.b()]
}

impl CharacterState {
    fn start(&mut self, romfs: GameDir, language: String, folder: PathBuf, ctx: &egui::Context) {
        let (ask, asks) = flume::unbounded();
        let (event, events) = flume::unbounded();
        self.look = store::load_current(&folder).unwrap_or_default();
        self.steady = self.look.clone();
        self.two_colours = self.look.eyes.left != self.look.eyes.right;
        self.name = self.look.name.clone();
        self.folder = folder;
        self.find_own();
        self.romfs = Some(romfs.clone());
        (self.asks, self.events) = (Some(ask), Some(events));
        let ctx = ctx.clone();
        std::thread::spawn(move || work(romfs, language, asks, event, ctx));
    }

    fn find_own(&mut self) {
        let files = std::fs::read_dir(self.folder.join("files")).into_iter().flatten().flatten().map(|e| e.path());
        self.lists.own = files.filter(|p| p.extension().is_some_and(|e| e == "obj")).collect();
        self.lists.own.sort();
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let Some(events) = self.events.clone() else { return };
        while let Ok(e) = events.try_recv() {
            match e {
                Event::Opened(Ok(editor), headgear) => {
                    let g = &editor.game;
                    self.lists = Lists {
                        hairs: g.hairs(),
                        beards: g.beards(),
                        moustaches: g.moustaches(),
                        glasses: g.glasses(),
                        headgear,
                        own: std::mem::take(&mut self.lists.own),
                    };
                    self.editor = Some(editor);
                }
                Event::Opened(Err(e), _) => {
                    log::warn!("The character editor can't open the game: {e:?}");
                    self.error = Some(format!("{e:#}"));
                    self.failed = true;
                }
                Event::Drawn(v, fine, i) => {
                    self.picture = Some(ctx.load_texture("character", i, TextureOptions::LINEAR));
                    self.drawn = Some((*v, fine));
                    self.error = None;
                }
                Event::Thumb(id, i) => {
                    self.failed |= i.is_none();
                    let t = i.map(|i| ctx.load_texture(&id, i, TextureOptions::LINEAR));
                    self.thumbs.insert(id, t);
                }
                Event::Failed(v, e) => {
                    self.drawn = Some((*v, true));
                    self.error = Some(e);
                    self.failed = true;
                }
            }
        }
    }

    /// A small picture, asked for the first time it's on screen.
    fn thumb(&mut self, id: &str, back: Color32, look: impl FnOnce() -> (Look, view::Camera)) -> Option<TextureHandle> {
        if let Some(t) = self.thumbs.get(id) {
            return t.clone();
        }
        if self.thumbs_asked.insert(id.to_string()) {
            if let Some(asks) = &self.asks {
                let (look, camera) = look();
                asks.send(Ask::Thumb(Box::new(Thumb { id: id.to_string(), look, camera, back: rgb(back) }))).ok();
            }
        }
        None
    }

    fn change(&mut self, look: Look) {
        if look != self.look {
            self.undo.push(std::mem::replace(&mut self.look, look));
            self.redo.clear();
            self.keep();
        }
    }

    /// Remembers the look for the next time SWMM+ opens.
    fn keep(&mut self) {
        self.two_colours |= self.look.eyes.left != self.look.eyes.right;
        self.look.name = self.name.trim().to_string();
        self.steady = self.look.clone();
        if let Err(e) = store::save_current(&self.folder, &self.look) {
            log::warn!("The character couldn't be kept: {e:#}");
        }
    }

    /// One step of undo for everything changed while a button was down.
    fn settle(&mut self, ctx: &egui::Context) {
        if self.look != self.steady && !ctx.input(|i| i.pointer.any_down()) {
            self.undo.push(self.steady.clone());
            self.redo.clear();
            if self.undo.len() > 100 {
                self.undo.remove(0);
            }
            self.keep();
        }
    }

    fn step(&mut self, back: bool) {
        let from = if back { &mut self.undo } else { &mut self.redo };
        let Some(look) = from.pop() else { return };
        let now = std::mem::replace(&mut self.look, look);
        if back { self.redo.push(now) } else { self.undo.push(now) }
        self.keep();
    }
}

// ---- controls ----

fn title(ui: &mut Ui, key: &'static str) {
    let palette = visuals::palette(ui);
    ui.add_space(12.0);
    ui.label(RichText::new(key.localize()).size(14.0).strong().color(palette.text));
    ui.add_space(4.0);
}

fn note(ui: &mut Ui, key: &'static str) {
    let palette = visuals::palette(ui);
    ui.label(RichText::new(key.localize()).size(12.0).color(palette.muted));
}

/// A slider with the way back to where it was.
fn slider(ui: &mut Ui, key: &'static str, value: &mut f32, range: std::ops::RangeInclusive<f32>, rest: f32) {
    let palette = visuals::palette(ui);
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(130.0, 22.0), Sense::hover());
        ui.painter().with_clip_rect(rect).text(
            rect.left_center(),
            Align2::LEFT_CENTER,
            key.localize(),
            FontId::proportional(13.0),
            palette.text,
        );
        ui.spacing_mut().slider_width = 220.0;
        ui.add(egui::Slider::new(value, range).show_value(false));
        if (*value - rest).abs() > 1e-4 {
            let reset = egui::Button::new(Icon::Reset.rich(10.0).color(palette.muted)).frame(false);
            if ui.add(reset).on_hover_text("Chr_Default".localize()).clicked() {
                *value = rest;
            }
        }
    });
}

/// A free colour, the way back to the original, and a row of ready ones.
fn colour(
    ui: &mut Ui,
    id: &str,
    key: &'static str,
    value: &mut Option<Rgb>,
    start: Rgb,
    ready: &[Rgb],
    none: &'static str,
) {
    let palette = visuals::palette(ui);
    ui.push_id(id, |ui| {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(key.localize()).size(13.0).color(palette.text));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let mut c = value.unwrap_or(start);
                if ui.color_edit_button_srgb(&mut c).on_hover_text("Chr_Any_Colour".localize()).changed() {
                    *value = Some(c);
                }
                let plain = egui::Button::new(RichText::new(none.localize()).size(12.0)).rounding(6.0);
                let plain = if value.is_none() {
                    plain.fill(palette.hover).stroke(Stroke::new(2.0_f32, palette.accent_text))
                } else {
                    plain
                };
                if ui.add(plain).clicked() {
                    *value = None;
                }
            });
        });
        if ready.is_empty() {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
            for c in ready {
                let (r, response) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
                ui.painter().rect_filled(r, 6.0, Color32::from_rgb(c[0], c[1], c[2]));
                let stroke = if *value == Some(*c) {
                    Stroke::new(2.0_f32, palette.accent_text)
                } else {
                    Stroke::new(1.0_f32, palette.border)
                };
                ui.painter().rect_stroke(r, 6.0, stroke);
                if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    *value = Some(*c);
                }
            }
        });
    });
}

fn place(ui: &mut Ui, p: &mut Place) {
    slider(ui, "Chr_Size", &mut p.size, 0.5..=2.0, 1.);
    slider(ui, "Chr_Up", &mut p.offset[1], -10.0..=10.0, 0.);
    slider(ui, "Chr_Forward", &mut p.offset[2], -10.0..=10.0, 0.);
    slider(ui, "Chr_Side", &mut p.offset[0], -10.0..=10.0, 0.);
    slider(ui, "Chr_Wide", &mut p.stretch[0], 0.5..=2.0, 1.);
    slider(ui, "Chr_Tall", &mut p.stretch[1], 0.5..=2.0, 1.);
    slider(ui, "Chr_Deep", &mut p.stretch[2], 0.5..=2.0, 1.);
    slider(ui, "Chr_Nod", &mut p.turn[0], -180.0..=180.0, 0.);
    slider(ui, "Chr_Turn", &mut p.turn[1], -180.0..=180.0, 0.);
    slider(ui, "Chr_Lean", &mut p.turn[2], -180.0..=180.0, 0.);
}

struct Tile<'a> {
    id: String,
    label: Cow<'a, str>,
    picked: bool,
    look: Box<dyn FnOnce() -> (Look, view::Camera) + 'a>,
}

/// A grid of small pictures. Returns the one clicked.
fn tiles(ui: &mut Ui, state: &mut CharacterState, all: Vec<Tile>) -> Option<usize> {
    let palette = visuals::palette(ui);
    let mut clicked = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        for (n, t) in all.into_iter().enumerate() {
            let (rect, response) = ui.allocate_exact_size(TILE, Sense::click());
            if !ui.is_rect_visible(rect) {
                continue;
            }
            let fill = if response.hovered() { palette.hover } else { palette.raised };
            ui.painter().rect_filled(rect, 8.0, fill);
            let inside = egui::Rect::from_min_size(rect.min + vec2(5.0, 4.0), Vec2::splat(TILE.x - 10.0));
            match state.thumb(&t.id, palette.raised, t.look) {
                Some(p) => {
                    egui::Image::from_texture(SizedTexture::from_handle(&p)).rounding(6.0).paint_at(ui, inside);
                }
                None if state.thumbs.contains_key(&t.id) => {
                    let (at, font) = (inside.center(), FontId::new(16.0, swmm_widgets::icons::icon_family()));
                    let glyph = Icon::Warning.glyph().to_string();
                    ui.painter().text(at, Align2::CENTER_CENTER, glyph, font, palette.muted);
                }
                None => {
                    ui.painter().circle_filled(inside.center(), 3.0, palette.border);
                }
            }
            let stroke =
                if t.picked { Stroke::new(2.0_f32, palette.accent_text) } else { Stroke::new(1.0_f32, palette.border) };
            ui.painter().rect_stroke(rect, 8.0, stroke);
            ui.painter().with_clip_rect(rect.shrink(3.0)).text(
                egui::pos2(rect.center().x, rect.bottom() - 4.0),
                Align2::CENTER_BOTTOM,
                &t.label,
                FontId::proportional(11.0),
                if t.picked { palette.text } else { palette.muted },
            );
            if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                clicked = Some(n);
            }
        }
    });
    clicked
}

/// Link's own hair, as the game shows it.
const LINK_SHOWN: Rgb = [170, 127, 46];
const HAIR_COLOURS: [Rgb; 24] = [
    [28, 22, 20],
    [52, 34, 24],
    [78, 48, 28],
    [108, 70, 38],
    [140, 98, 50],
    [176, 130, 66],
    [214, 176, 100],
    [232, 208, 150],
    [236, 230, 218],
    [170, 172, 180],
    [110, 112, 122],
    [120, 36, 20],
    [168, 60, 24],
    [200, 90, 40],
    [170, 40, 60],
    [214, 120, 160],
    [150, 50, 130],
    [124, 80, 160],
    [70, 60, 130],
    [50, 80, 150],
    [80, 150, 200],
    [50, 130, 140],
    [70, 120, 70],
    [120, 160, 80],
];
const BODY_COLOURS: [Rgb; 10] = [
    [60, 120, 200],
    [60, 160, 170],
    [80, 160, 90],
    [200, 170, 70],
    [214, 120, 50],
    [196, 60, 60],
    [210, 110, 160],
    [130, 100, 200],
    [120, 130, 140],
    [225, 225, 215],
];
const EYE_COLOURS: [Rgb; 10] = [
    [40, 110, 170],
    [90, 170, 210],
    [60, 150, 90],
    [130, 170, 70],
    [130, 85, 40],
    [75, 48, 32],
    [190, 130, 40],
    [150, 150, 165],
    [130, 70, 170],
    [180, 40, 40],
];
const SKIN_COLOURS: [Rgb; 10] = [
    [255, 226, 204],
    [252, 208, 172],
    [244, 190, 146],
    [226, 168, 124],
    [204, 146, 104],
    [176, 120, 84],
    [146, 96, 66],
    [112, 74, 52],
    [80, 54, 42],
    [160, 200, 170],
];
const LIP_COLOURS: [Rgb; 8] = [
    [190, 120, 110],
    [170, 90, 85],
    [190, 60, 75],
    [150, 30, 50],
    [110, 40, 45],
    [200, 110, 130],
    [120, 60, 120],
    [50, 30, 40],
];

const PICTURES: [&str; 4] = ["png", "jpg", "jpeg", "webp"];

fn pick(title: &'static str, kinds: &[&str]) -> Option<PathBuf> {
    rfd::FileDialog::new().set_title(title.localize()).add_filter(kinds.join(", "), kinds).pick_file()
}

/// A bald head with one thing on it, for the small pictures.
fn bald(change: impl FnOnce(&mut Look)) -> Look {
    let mut l = Look::default();
    l.hair.from = HairFrom::None;
    change(&mut l);
    l
}

impl CharacterState {
    fn own_picture(&mut self, ui: &mut Ui, key: &'static str, value: &mut Option<PathBuf>) {
        ui.horizontal(|ui| {
            let job = icon_text_job(ui, Icon::Image, &key.localize(), None);
            if ui.button(job).clicked() {
                if let Some(p) = pick(key, &PICTURES) {
                    match store::add_picture(&self.folder, &p) {
                        Ok(p) => *value = Some(p),
                        Err(e) => self.error = Some(format!("{e:#}")),
                    }
                }
            }
            if let Some(p) = value.clone() {
                if ui.button(Icon::Reset.rich(11.0)).on_hover_text("Chr_Default".localize()).clicked() {
                    *value = None;
                }
                let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
                ui.add(egui::Label::new(RichText::new(name).size(12.0)).truncate());
            }
        });
    }

    fn race_tab(&mut self, ui: &mut Ui, look: &mut Look) {
        let Some(editor) = self.editor.clone() else { return };
        let (mut race, mut kind) = (look.body.race, look.body.kind);
        title(ui, "Chr_Race");
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            for r in Race::ALL {
                if chip(ui, r == race, race_key(r), 98.0).clicked() {
                    race = r;
                }
            }
        });
        title(ui, "Chr_Type");
        if race.has_kinds() {
            ui.horizontal(|ui| {
                for (k, key) in [(Kind::A, "Chr_Type_A"), (Kind::B, "Chr_Type_B")] {
                    if chip(ui, k == kind, key, 202.0).clicked() {
                        kind = k;
                    }
                }
            });
        } else {
            note(ui, "Chr_One_Type");
        }
        if race == Race::Gerudo && kind == Kind::A {
            note(ui, "Chr_Gerudo_Men");
        }
        let all = editor.game.bodies(race, kind);
        if (race, kind) != (look.body.race, look.body.kind) {
            look.become_race(race, kind);
            if !race.human() {
                look.body.model = all.first().map(|c| c.id.clone());
            }
            self.distance = self.distance.max(WHOLE);
        }

        title(ui, "Chr_Who");
        note(ui, if race.human() { "Chr_Who_Desc" } else { "Chr_Who_Whole" });
        ui.add_space(4.0);
        let camera = || view::Camera { target: [0., 1.08, 0.02], yaw: 0.4, pitch: 0.05, distance: 3.0 };
        let mut t = vec![];
        if race.human() {
            t.push(Tile {
                id: format!("body:{race:?}{kind:?}"),
                label: "Chr_Yours".localize(),
                picked: look.body.model.is_none(),
                look: Box::new(move || {
                    let mut l = Look::default();
                    l.become_race(race, kind);
                    (l, camera())
                }),
            });
        }
        let own = t.len();
        t.extend(all.iter().map(|c| Tile {
            id: format!("body:{}", c.id),
            label: c.label.as_str().into(),
            picked: look.body.model.as_ref() == Some(&c.id),
            look: Box::new(move || {
                (Look { body: Body { race, kind, model: Some(c.id.clone()), ..Default::default() }, ..Default::default() }, camera())
            }),
        }));
        if let Some(n) = tiles(ui, self, t) {
            let model = n.checked_sub(own).map(|n| all[n].id.clone());
            if model != look.body.model {
                let body = Body { model, colours: vec![], hue: 0., ..look.body.clone() };
                look.body = body;
                self.distance = self.distance.max(WHOLE);
            }
        }

        if look.body.model.is_none() {
            title(ui, "Chr_Figure");
            let f = &mut look.body.figure;
            for (k, v) in [
                ("Chr_Bust", &mut f.bust),
                ("Chr_Waist", &mut f.waist),
                ("Chr_Hips", &mut f.hips),
                ("Chr_Arms", &mut f.arms),
                ("Chr_Legs", &mut f.legs),
            ] {
                let range = if k == "Chr_Bust" { 0.0..=2.0 } else { -1.0..=1.0 };
                slider(ui, k, v, range, 0.);
            }
            if f.bust > 0.05 {
                colour(ui, "band", "Chr_Band", &mut look.body.band, race::BAND, &[], "Chr_Original");
            }
            return;
        }
        title(ui, "Chr_Clothes");
        if matches!(race, Race::Goron | Race::Korok) {
            note(ui, "Chr_No_Armour");
        } else {
            ui.horizontal(|ui| {
                for (armour, key) in [(false, "Chr_Own_Clothes"), (true, "Chr_Link_Armour")] {
                    if chip(ui, look.body.armour == armour, key, 202.0).clicked() {
                        look.body.armour = armour;
                    }
                }
            });
            note(ui, if look.body.armour { "Chr_Link_Armour_Desc" } else { "Chr_Own_Clothes_Desc" });
        }
        title(ui, "Chr_Colour");
        // The colours the model comes with, whatever the player has done to them.
        let plain = Body { colours: vec![], hue: 0., bulk: 0., ..look.body.clone() };
        let slots = match editor.fitted(&plain) {
            Ok(f) => {
                let slots = f.map_or(vec![], |f| f.slots.clone());
                look.body.colours.resize(slots.len(), None);
                slots
            }
            // (it couldn't be read now: the player's colours stay)
            Err(_) => vec![],
        };
        for (n, (value, start)) in look.body.colours.iter_mut().zip(&slots).enumerate() {
            const KEYS: [&str; 4] = ["Chr_Colour_1", "Chr_Colour_2", "Chr_Colour_3", "Chr_Colour_4"];
            let Some(key) = KEYS.get(n) else { break };
            let ready: &[Rgb] = if n == 0 { &BODY_COLOURS } else { &[] };
            colour(ui, key, key, value, *start, ready, "Chr_Original");
        }
        slider(ui, "Chr_Hue", &mut look.body.hue, -1.0..=1.0, 0.);
        title(ui, "Chr_Figure");
        slider(ui, "Chr_Bulk", &mut look.body.bulk, -1.0..=1.0, 0.);
    }

    fn hair_tab(&mut self, ui: &mut Ui, look: &mut Look) {
        fn of(from: HairFrom) -> Box<dyn FnOnce() -> (Look, view::Camera)> {
            Box::new(move || {
                let mut l = Look::default();
                l.hair.two_sided = matches!(from, HairFrom::File(_));
                l.hair.from = from;
                (l, head_camera(0.74, 0.0, 0.6))
            })
        }
        title(ui, "Chr_Colour");
        let hair = &mut look.hair;
        colour(ui, "hair", "Chr_Hair_Colour", &mut hair.colour, LINK_SHOWN, &HAIR_COLOURS, "Chr_Original");
        if !matches!(hair.from, HairFrom::Link | HairFrom::None) {
            ui.add_space(4.0);
            self.own_picture(ui, "Chr_Hair_Texture", &mut hair.texture);
            egui::CollapsingHeader::new("Chr_Fit".localize()).show(ui, |ui| {
                slider(ui, "Chr_Movement", &mut hair.movement, 0.0..=1.0, 0.7);
                place(ui, &mut hair.place);
                ui.checkbox(&mut hair.two_sided, "Chr_Two_Sided".localize())
                    .on_hover_text("Chr_Two_Sided_Desc".localize());
            });
        }

        title(ui, "Chr_Hair_Yours");
        note(ui, "Chr_Hair_Yours_Desc");
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            let job = icon_text_job(ui, Icon::FileImport, &"Chr_Import_Hair".localize(), None);
            if ui.button(job).clicked() {
                if let Some(p) = pick("Chr_Import_Hair", &["glb", "gltf", "obj"]) {
                    match store::add_hair(&self.folder, &p) {
                        Ok(p) => {
                            look.hair =
                                swmm_core::character::look::Hair { from: HairFrom::File(p), two_sided: true, ..Default::default() };
                            self.find_own();
                        }
                        Err(e) => self.error = Some(format!("{e:#}")),
                    }
                }
            }
            let job = icon_text_job(ui, Icon::Save, &"Chr_Save_Head".localize(), None);
            if ui.button(job).on_hover_text("Chr_Save_Head_Desc".localize()).clicked() {
                let to = rfd::FileDialog::new().set_file_name("head.obj").add_filter("obj", &["obj"]).save_file();
                if let (Some(e), Some(p)) = (&self.editor, to) {
                    if let Err(e) = import::save(e.head(), None, &p) {
                        self.error = Some(format!("{e:#}"));
                    }
                }
            }
        });
        let own = self.lists.own.clone();
        if !own.is_empty() {
            ui.add_space(6.0);
            let all = own
                .iter()
                .map(|p| Tile {
                    id: format!("own:{}", p.display()),
                    label: p.file_stem().unwrap_or_default().to_string_lossy(),
                    picked: look.hair.from == HairFrom::File(p.clone()),
                    look: of(HairFrom::File(p.clone())),
                })
                .collect();
            if let Some(n) = tiles(ui, self, all) {
                look.hair.from = HairFrom::File(own[n].clone());
                look.hair.two_sided = true;
            }
        }

        let mut groups: Vec<(&'static str, Vec<(HairFrom, String)>)> = vec![(
            "Chr_Group_Link",
            vec![(HairFrom::Link, "Link".into()), (HairFrom::None, "Chr_Bald".localize().into_owned())],
        )];
        for (key, group) in
            [("Chr_Group_Characters", "Characters"), ("Chr_Group_Gerudo", "Gerudo"), ("Chr_Group_Villagers", "Villagers")]
        {
            let all = self.lists.hairs.iter().filter(|c| c.group == group);
            groups.push((key, all.map(|c| (HairFrom::Game(c.id.clone()), c.label.clone())).collect()));
        }
        for (key, all) in groups {
            title(ui, key);
            let t = all
                .iter()
                .map(|(from, label)| Tile {
                    id: format!("hair:{from:?}"),
                    label: label.as_str().into(),
                    picked: look.hair.from == *from,
                    look: of(from.clone()),
                })
                .collect();
            if let Some(n) = tiles(ui, self, t) {
                look.hair.from = all[n].0.clone();
                look.hair.two_sided = false;
            }
        }
    }

    fn face_tab(&mut self, ui: &mut Ui, s: &mut Shape) {
        let group = |ui: &mut Ui, key: &'static str, all: &mut [(&'static str, &mut f32)]| {
            title(ui, key);
            for (k, v) in all {
                ui.push_id((key, *k), |ui| slider(ui, k, v, -1.0..=1.0, 0.));
            }
        };
        group(ui, "Chr_Head", &mut [
            ("Chr_Face_Width", &mut s.face_width),
            ("Chr_Face_Length", &mut s.face_length),
            ("Chr_Cheeks", &mut s.cheeks),
            ("Chr_Jaw", &mut s.jaw),
            ("Chr_Chin_Length", &mut s.chin_length),
            ("Chr_Chin_Forward", &mut s.chin_forward),
        ]);
        group(ui, "Chr_Nose", &mut [
            ("Chr_Nose_Length", &mut s.nose_length),
            ("Chr_Nose_Width", &mut s.nose_width),
            ("Chr_Nose_Height", &mut s.nose_height),
            ("Chr_Nose_Bridge", &mut s.nose_bridge),
            ("Chr_Nose_Tip", &mut s.nose_tip),
        ]);
        group(ui, "Chr_Mouth", &mut [
            ("Chr_Mouth_Width", &mut s.mouth_width),
            ("Chr_Mouth_Height", &mut s.mouth_height),
            ("Chr_Lips", &mut s.lips),
        ]);
        group(ui, "Chr_Ears", &mut [("Chr_Ear_Length", &mut s.ear_length), ("Chr_Ear_Tilt", &mut s.ear_tilt)]);
    }

    fn eyes_tab(&mut self, ui: &mut Ui, look: &mut Look) {
        const START: Rgb = [30, 110, 135];
        let e = &mut look.eyes;
        title(ui, "Chr_Colour");
        if self.two_colours {
            colour(ui, "left", "Chr_Eye_Left", &mut e.left, START, &EYE_COLOURS, "Chr_Original");
            colour(ui, "right", "Chr_Eye_Right", &mut e.right, START, &EYE_COLOURS, "Chr_Original");
        } else {
            colour(ui, "both", "Chr_Eye_Both", &mut e.left, START, &EYE_COLOURS, "Chr_Original");
            e.right = e.left;
        }
        ui.checkbox(&mut self.two_colours, "Chr_Eye_Two".localize());
        colour(ui, "white", "Chr_Eye_White", &mut e.white, [165, 165, 165], &[], "Chr_Original");
        colour(ui, "lashes", "Chr_Lashes", &mut e.lashes, [30, 20, 15], &[], "Chr_Original");
        slider(ui, "Chr_Iris", &mut e.iris_size, 0.5..=1.6, 1.);
        self.own_picture(ui, "Chr_Eye_Picture", &mut e.picture);
        title(ui, "Chr_Shape");
        let s = &mut look.shape;
        for (k, v) in [
            ("Chr_Eye_Size", &mut s.eye_size),
            ("Chr_Eye_Height", &mut s.eye_height),
            ("Chr_Eye_Spacing", &mut s.eye_spacing),
            ("Chr_Eye_Tilt", &mut s.eye_tilt),
        ] {
            slider(ui, k, v, -1.0..=1.0, 0.);
        }
    }

    fn brows_tab(&mut self, ui: &mut Ui, look: &mut Look) {
        title(ui, "Chr_Colour");
        colour(ui, "brow", "Chr_Brow_Colour", &mut look.brows.colour, LINK_SHOWN, &HAIR_COLOURS, "Chr_As_Hair");
        let b = &mut look.brows;
        egui::CollapsingHeader::new("Chr_Fit".localize()).default_open(true).show(ui, |ui| {
            slider(ui, "Chr_Size", &mut b.size, 0.5..=1.6, 1.);
            slider(ui, "Chr_Thick", &mut b.thickness, 0.4..=2.5, 1.);
            slider(ui, "Chr_Up", &mut b.offset[1], -12.0..=12.0, 0.);
            slider(ui, "Chr_Apart", &mut b.offset[0], -12.0..=12.0, 0.);
            slider(ui, "Chr_Tilt", &mut b.tilt, -40.0..=40.0, 0.);
            slider(ui, "Chr_Brow_Ridge", &mut look.shape.brow_height, -1.0..=1.0, 0.);
        });
        title(ui, "Chr_Brow_Kind");
        let mut own = if let BrowFrom::File(p) = &b.from { Some(p.clone()) } else { None };
        let before = own.clone();
        self.own_picture(ui, "Chr_Brow_Picture", &mut own);
        if own != before {
            b.from = own.map_or(BrowFrom::Link, BrowFrom::File);
        }
        ui.add_space(6.0);
        let mut all = vec![(BrowFrom::Link, Cow::from("Link")), (BrowFrom::None, "Chr_None".localize())];
        all.extend((0..24).map(|n| (BrowFrom::Game(n), (n + 1).to_string().into())));
        let t = all
            .iter()
            .map(|(from, label)| Tile {
                id: format!("brow:{from:?}"),
                label: label.clone(),
                picked: b.from == *from,
                look: Box::new(|| (bald(|l| l.brows.from = from.clone()), head_camera(0.34, 0.015, 0.0))),
            })
            .collect();
        if let Some(n) = tiles(ui, self, t) {
            b.from = all[n].0.clone();
        }
    }

    fn skin_tab(&mut self, ui: &mut Ui, look: &mut Look) {
        let skin = self.editor.as_ref().map_or([250, 190, 144], |e| e.skin());
        title(ui, "Chr_Colour");
        colour(ui, "skin", "Chr_Skin_Colour", &mut look.skin, skin, &SKIN_COLOURS, "Chr_Original");
        colour(ui, "lips", "Chr_Lip_Colour", &mut look.lips, [170, 90, 85], &LIP_COLOURS, "Chr_Original");
        title(ui, "Chr_Paint");
        note(ui, "Chr_Paint_Desc");
        ui.add_space(4.0);
        let mut own = None;
        self.own_picture(ui, "Chr_Paint_Picture", &mut own);
        if own.is_some() {
            look.paints.push(Paint { file: own, ..Default::default() });
        }
        let named = |kind: &str, key: &'static str, range: std::ops::Range<usize>, first: usize| -> Vec<(String, String)> {
            range.map(|n| (format!("{kind}_Alb.{n:02}"), format!("{} {}", key.localize(), n + first))).collect()
        };
        let mut names = named("Make", "Chr_Makeup", 0..12, 1);
        names.extend(named("Line", "Chr_Lines", 0..12, 1));
        let mut gone = None;
        for (n, p) in look.paints.iter_mut().enumerate() {
            let label = match (&p.game, &p.file) {
                (Some(g), _) => names.iter().find(|x| x.0 == *g).map_or(g.clone(), |x| x.1.clone()),
                (_, Some(f)) => f.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
                _ => String::new(),
            };
            ui.push_id(("paint", n), |ui| {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Chr_Remove".localize()).clicked() {
                        gone = Some(n);
                    }
                    ui.add(egui::Label::new(RichText::new(label).strong()).truncate());
                });
                colour(ui, "paint", "Chr_Colour", &mut p.colour, [150, 60, 50], &[], "Chr_Original");
                slider(ui, "Chr_Strength", &mut p.strength, 0.0..=1.0, 1.);
                if p.file.is_some() {
                    slider(ui, "Chr_Size", &mut p.size, 1.0..=20.0, 4.);
                    slider(ui, "Chr_Apart", &mut p.offset[0], 0.0..=10.0, 4.);
                    slider(ui, "Chr_Up", &mut p.offset[1], -8.0..=12.0, 0.);
                }
            });
        }
        if let Some(n) = gone {
            look.paints.remove(n);
        }
        ui.add_space(8.0);
        let t = names
            .iter()
            .map(|(id, label)| Tile {
                id: format!("paint:{id}"),
                label: label.as_str().into(),
                picked: look.paints.iter().any(|p| p.game.as_ref() == Some(id)),
                look: Box::new(|| {
                    let paint = Paint { game: Some(id.clone()), ..Default::default() };
                    (bald(|l| l.paints.push(paint)), head_camera(0.40, -0.01, 0.35))
                }),
            })
            .collect();
        if let Some(n) = tiles(ui, self, t) {
            let id = &names[n].0;
            let before = look.paints.len();
            look.paints.retain(|p| p.game.as_ref() != Some(id));
            if look.paints.len() == before {
                look.paints.push(Paint { game: Some(id.clone()), ..Default::default() });
            }
        }
    }

    fn extra(&mut self, ui: &mut Ui, look: &mut Look, kind: &'static str) {
        fn of<'a>(l: &'a mut Look, kind: &str) -> &'a mut Extra {
            match kind {
                "Chr_Beards" => &mut l.beard,
                "Chr_Moustaches" => &mut l.moustache,
                _ => &mut l.glasses,
            }
        }
        let (choices, none, colours): (_, _, &[Rgb]) = match kind {
            "Chr_Beards" => (self.lists.beards.clone(), "Chr_As_Hair", &HAIR_COLOURS),
            "Chr_Moustaches" => (self.lists.moustaches.clone(), "Chr_As_Hair", &HAIR_COLOURS),
            _ => (self.lists.glasses.clone(), "Chr_Original", &[]),
        };
        title(ui, kind);
        let e = of(look, kind);
        let mut t = vec![Tile {
            id: "bald".into(),
            label: "Chr_None".localize(),
            picked: e.model.is_none(),
            look: Box::new(|| (bald(|_| ()), head_camera(0.62, 0.0, 0.5))),
        }];
        t.extend(choices.iter().enumerate().map(|(n, c)| Tile {
            id: format!("extra:{}", c.id),
            label: (n + 1).to_string().into(),
            picked: e.model.as_ref() == Some(&c.id),
            look: Box::new(|| (bald(|l| of(l, kind).model = Some(c.id.clone())), head_camera(0.62, 0.0, 0.5))),
        }));
        if let Some(n) = tiles(ui, self, t) {
            e.model = n.checked_sub(1).map(|n| choices[n].id.clone());
        }
        if e.model.is_some() {
            colour(ui, kind, "Chr_Colour", &mut e.colour, [60, 40, 25], colours, none);
            ui.push_id(kind, |ui| {
                egui::CollapsingHeader::new("Chr_Fit".localize()).show(ui, |ui| place(ui, &mut e.place));
            });
        }
    }

    /// The big picture: drag to turn it, the wheel to come closer.
    fn draw(&mut self, ui: &mut Ui, size: Vec2) {
        let palette = visuals::palette(ui);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
        ui.painter().rect_filled(rect, 10.0, palette.raised);
        if response.dragged() {
            self.turned = true;
            let d = response.drag_delta();
            self.yaw = (self.yaw - d.x * 0.01).rem_euclid(std::f32::consts::TAU);
            self.pitch = (self.pitch + d.y * 0.007).clamp(-0.7, 1.0);
        }
        if response.hovered() {
            let wheel = ui.input(|i| i.smooth_scroll_delta.y);
            self.distance = (self.distance * (1.0 - wheel * 0.002)).clamp(0.3, 4.0);
        }
        if response.double_clicked() {
            (self.yaw, self.pitch) = (0.0, 0.05);
            self.distance = if self.tab == Tab::Race { WHOLE } else { 0.85 };
        }
        if self.editor.is_none() {
            if self.error.is_none() {
                let ring = egui::Rect::from_center_size(rect.center(), Vec2::splat(28.0));
                chrome::paint_ring(ui, ring, palette.accent_text);
            }
            return;
        }
        let scale = ui.ctx().pixels_per_point();
        // One pixel of the picture for each of the screen's.
        let pixels = |x: f32| ((x * scale).round() as usize).clamp(16, 8192);
        let corner = egui::pos2((rect.min.x * scale).round() / scale, (rect.min.y * scale).round() / scale);
        // From further away the whole body comes in.
        let low = ((self.distance - 1.0) / 2.0).clamp(0.0, 1.0) * 0.62;
        let want = View {
            look: self.look.clone(),
            armour: self.armour.clone(),
            camera: view::Camera {
                target: [0., 1.58 - low, 0.02],
                yaw: self.yaw,
                pitch: self.pitch,
                distance: self.distance,
            },
            size: [pixels(rect.width()), pixels(rect.height())],
            back: rgb(palette.raised),
        };
        let have = |x: &Option<(View, bool)>| x.as_ref().filter(|(v, _)| *v == want).map(|(_, fine)| *fine);
        // Quick while something moves, then smooth. The worker only draws the last one it was asked for.
        let next = match have(&self.asked) {
            None => Some(false),
            Some(false) if have(&self.drawn).is_some() && !ui.input(|i| i.pointer.any_down()) => Some(true),
            _ => None,
        };
        if let (Some(fine), Some(asks)) = (next, &self.asks) {
            asks.send(Ask::View(Box::new(want.clone()), fine)).ok();
            self.asked = Some((want, fine));
        }
        if let Some(t) = &self.picture {
            let size = vec2(pixels(rect.width()) as f32, pixels(rect.height()) as f32) / scale;
            let at = egui::Rect::from_min_size(corner, size);
            egui::Image::from_texture(SizedTexture::new(t.id(), size)).rounding(10.0).paint_at(ui, at);
        }
        ui.painter().rect_stroke(rect, 10.0, Stroke::new(1.0_f32, palette.border));
        if !self.turned {
            // Until it's been used once.
            let font = FontId::proportional(12.0);
            let text = ui.painter().layout(
                "Chr_View_Help".localize().into_owned(),
                font,
                palette.text,
                rect.width() - 40.0,
            );
            let at = egui::pos2(rect.center().x - text.size().x / 2.0, rect.bottom() - 14.0 - text.size().y);
            let under = egui::Rect::from_min_size(at, text.size()).expand2(vec2(10.0, 5.0));
            ui.painter().rect_filled(under, 8.0, Color32::from_black_alpha(170));
            ui.painter().galley(at, text, palette.text);
        }
    }
}

impl App {
    pub fn render_character(&mut self, ui: &mut Ui) {
        let palette = visuals::palette(ui);
        let mut state = std::mem::take(self.character.borrow_mut().deref_mut());
        state.poll(ui.ctx());
        // With the .nup gone, the page says so, and opens again with the same look when it's back.
        if std::mem::take(&mut state.failed)
            && savage_wind::current_game_files(&self.core.settings()).is_err_and(|e| savage_wind::is_nup_problem(&e))
        {
            state.keep();
            let CharacterState { tab, armour, yaw, pitch, distance, turned, .. } = state;
            state = CharacterState { tab, armour, yaw, pitch, distance, turned, ..Default::default() };
        }
        if state.romfs.is_none() {
            let (game, language) = {
                let settings = self.core.settings();
                let language = settings.platform_config().map(|c| format!("{:?}", c.language));
                (savage_wind::current_game_files(&settings), language.unwrap_or("USen".into()))
            };
            match game {
                Ok(g) => state.start(g.romfs, language, store::folder(&self.core), ui.ctx()),
                Err(e) if savage_wind::is_nup_problem(&e) => {
                    ui.label(RichText::new(chrome::clean_error(&e)).color(palette.text));
                    *self.character.borrow_mut() = state;
                    return;
                }
                Err(e) => {
                    ui.label(RichText::new("Chr_Needs_Game".localize()).color(palette.text));
                    ui.label(RichText::new(chrome::clean_error(&e)).size(12.0).color(palette.muted));
                    return;
                }
            }
        }
        let on: Vec<usize> = self.mods.iter().filter(|m| m.enabled).map(|m| m.hash()).collect();
        if on != state.mods_seen {
            state.mods_seen = on;
            state.conflicts = store::conflicts(&self.core);
            state.in_game = self.mods.iter().any(|m| m.meta.name == store::MOD_NAME && m.enabled);
        }

        egui::SidePanel::left("characterParts")
            .resizable(false)
            .exact_width(PANEL_WIDTH)
            .show_separator_line(false)
            .frame(egui::Frame::none().inner_margin(Margin { right: 18.0, ..Default::default() }))
            .show_inside(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                    for t in Tab::ALL {
                        let picked = state.tab == t;
                        let text = RichText::new(t.key().localize())
                            .size(13.0)
                            .color(if picked { palette.text } else { palette.muted });
                        let button = egui::Button::new(text)
                            .fill(if picked { palette.hover } else { Color32::TRANSPARENT })
                            .stroke(if picked { Stroke::new(1.0_f32, palette.border) } else { Stroke::NONE })
                            .rounding(6.0)
                            .min_size(vec2(44.0, 28.0));
                        if ui.add(button).clicked() {
                            if (t == Tab::Race) != (state.tab == Tab::Race) && state.look.body.model.is_none() {
                                state.distance = if t == Tab::Race { WHOLE } else { 0.85 };
                            }
                            state.tab = t;
                        }
                    }
                });
                ui.add_space(4.0);
                ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
                ui.spacing_mut().scroll.bar_width = 8.0;
                ScrollArea::vertical().id_source(("characterTab", state.tab)).auto_shrink([false, false]).show(ui, |ui| {
                    if state.editor.is_none() {
                        return;
                    }
                    let mut look = state.look.clone();
                    if state.tab != Tab::Race && look.body.model.is_some() {
                        ui.add_space(12.0);
                        note(ui, "Chr_Whole");
                        return;
                    }
                    match state.tab {
                        Tab::Race => state.race_tab(ui, &mut look),
                        Tab::Hair => state.hair_tab(ui, &mut look),
                        Tab::Face => state.face_tab(ui, &mut look.shape),
                        Tab::Eyes => state.eyes_tab(ui, &mut look),
                        Tab::Brows => state.brows_tab(ui, &mut look),
                        Tab::Skin => state.skin_tab(ui, &mut look),
                        Tab::Beard => {
                            for kind in ["Chr_Beards", "Chr_Moustaches", "Chr_Glasses"] {
                                state.extra(ui, &mut look, kind);
                            }
                        }
                    }
                    ui.add_space(20.0);
                    state.look = look;
                });
            });

        egui::CentralPanel::default().frame(egui::Frame::none()).show_inside(ui, |ui| {
            self.character_bar(ui, &mut state);
            ui.add_space(10.0);
            let lines = state.conflicts.len().min(1) + state.error.iter().len();
            let below = 84.0 + 24.0 * lines as f32;
            let size = vec2(ui.available_width(), (ui.available_height() - below).max(160.0));
            state.draw(ui, size);
            ui.add_space(8.0);
            let warn = ui.visuals().warn_fg_color;
            let warning = |ui: &mut Ui, text: String| {
                ui.add(egui::Label::new(RichText::new(&text).size(12.5).color(warn)).truncate()).on_hover_text(text);
            };
            if let Some(e) = &state.error {
                warning(ui, chrome::clean_error(e));
            }
            if !state.conflicts.is_empty() {
                warning(ui, "Chr_Conflicts".localize().replace("{mods}", &state.conflicts.join(", ")));
            }
            ui.allocate_ui_with_layout(vec2(ui.available_width(), 38.0), Layout::right_to_left(Align::Center), |ui| {
                let link = Look { name: state.look.name.clone(), ..Default::default() };
                ui.add_enabled_ui(state.editor.is_some() && state.look != link, |ui| {
                    if chrome::fancy_button(ui, Icon::Check, &"Chr_Put_In".localize(), 170.0, 36.0).clicked() {
                        self.put_character(&state);
                    }
                });
                let out = egui::Button::new("Chr_Take_Out".localize()).min_size(vec2(0.0, 34.0));
                if state.in_game && ui.add(out).clicked() {
                    self.take_character_out();
                }
            });
            ui.add(egui::Label::new(RichText::new("Chr_Note".localize()).size(11.5).color(palette.muted)).truncate());
        });
        state.settle(ui.ctx());
        *self.character.borrow_mut() = state;
    }

    /// Above the picture: what's worn in it, undo, and the saved characters.
    fn character_bar(&self, ui: &mut Ui, state: &mut CharacterState) {
        ui.horizontal(|ui| {
            let worn = state.armour.as_ref().and_then(|a| state.lists.headgear.iter().find(|h| h.0 == *a));
            let text = worn.map_or("Chr_Bare".localize(), |h| h.1.clone().into());
            egui::ComboBox::from_id_source("characterHeadgear").selected_text(text).width(136.0).height(420.0).show_ui(
                ui,
                |ui| {
                    ui.selectable_value(&mut state.armour, None, "Chr_Bare".localize());
                    for (id, name) in &state.lists.headgear {
                        ui.selectable_value(&mut state.armour, Some(id.clone()), name);
                    }
                },
            );
            for (back, icon, key) in [(true, Icon::Reset, "Chr_Undo"), (false, Icon::Refresh, "Chr_Redo")] {
                let some = !if back { &state.undo } else { &state.redo }.is_empty();
                let button = egui::Button::new(icon.rich(12.0)).min_size(vec2(30.0, 0.0));
                if ui.add_enabled(some, button).on_hover_text(key.localize()).clicked() {
                    state.step(back);
                }
            }
            if ui.button("Chr_Random".localize()).clicked() {
                if let Some(e) = state.editor.clone() {
                    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
                    let seed = now.map_or(1, |t| t.as_nanos() as u64);
                    let body = state.look.body.clone();
                    let mut look = Look { body, ..store::random(&e, seed) };
                    if look.body.model.is_some() {
                        // Someone else of the same race.
                        let all = e.game.bodies(look.body.race, look.body.kind);
                        look.body.model = all.get((seed / 100) as usize % all.len().max(1)).map(|c| c.id.clone());
                        look.body.colours.clear();
                        look.body.hue = 0.;
                    }
                    state.change(look);
                }
            }
            if ui.button("Chr_Reset".localize()).clicked() {
                state.change(Look::default());
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.menu_button("Chr_Saved".localize(), |ui| self.saved_characters(ui, state));
            });
        });
    }

    fn saved_characters(&self, ui: &mut Ui, state: &mut CharacterState) {
        ui.set_min_width(260.0);
        ui.horizontal(|ui| {
            let name = egui::TextEdit::singleline(&mut state.name).hint_text("Chr_Name".localize()).desired_width(160.0);
            ui.add(name);
            let save = egui::Button::new("Chr_Save".localize());
            if ui.add_enabled(!state.name.trim().is_empty(), save).clicked() {
                state.keep();
                match store::save(&state.folder, &state.name, &state.look) {
                    Ok(_) => {
                        let text = "Chr_Saved_As".localize().replace("{name}", state.name.trim());
                        self.do_update(Message::Toast(text));
                    }
                    Err(e) => state.error = Some(format!("{e:#}")),
                }
                ui.close_menu();
            }
        });
        ui.separator();
        let all = store::list(&state.folder);
        if all.is_empty() {
            note(ui, "Chr_None_Saved");
        }
        ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
            for (name, path) in all {
                ui.horizontal(|ui| {
                    if ui.add(egui::Button::new(&name).frame(false)).clicked() {
                        match store::load(&path) {
                            Ok(l) => {
                                state.name = name.clone();
                                state.change(l);
                            }
                            Err(e) => state.error = Some(format!("{e:#}")),
                        }
                        ui.close_menu();
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        // Twice, so that a slip doesn't lose a character.
                        let id = egui::Id::new(("deleteCharacter", &name));
                        let sure = ui.data(|d| d.get_temp(id)).unwrap_or(false);
                        let text = if sure { "Chr_Delete_Sure" } else { "Chr_Delete" };
                        if ui.button(RichText::new(text.localize()).size(11.0)).clicked() {
                            if sure {
                                if let Err(e) = std::fs::remove_file(&path) {
                                    state.error = Some(e.to_string());
                                }
                            }
                            ui.data_mut(|d| d.insert_temp(id, !sure));
                        }
                    });
                });
            }
        });
    }

    fn put_character(&self, state: &CharacterState) {
        let Some(editor) = state.editor.clone() else { return };
        let (look, mods) = (state.look.clone(), self.mods.clone());
        let dirty = std::mem::take(self.dirty_mut().deref_mut());
        // (its locks only guard caches: a panic can't leave anything half done)
        let editor = std::panic::AssertUnwindSafe(editor);
        self.do_task(move |core| {
            // What was waiting to be applied goes first, as when the game is started.
            if !dirty.is_empty() {
                jobs::apply_changes(&core, mods, Some(dirty))?;
            }
            core.follow_game_files()?;
            log::info!("Making the character's files");
            let editor = editor;
            let changes = store::install(&core, &editor, &look).context("The character couldn't be put in the game")?;
            jobs::apply_changes(&core, vec![], Some(changes))?;
            jobs::send_message(Message::Toast("Chr_Done".localize().into_owned()));
            Ok(Message::ResetMods(None))
        });
    }

    fn take_character_out(&self) {
        let mods = self.mods.clone();
        let dirty = std::mem::take(self.dirty_mut().deref_mut());
        self.do_task(move |core| {
            if !dirty.is_empty() {
                jobs::apply_changes(&core, mods, Some(dirty))?;
            }
            if let Some(changes) = store::remove(&core)? {
                jobs::apply_changes(&core, vec![], Some(changes))?;
            }
            Ok(Message::ResetMods(None))
        });
    }
}
