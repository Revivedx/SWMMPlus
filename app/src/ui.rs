mod actions;
mod character;
mod chrome;
mod dialogs;
mod frame;
mod intro;
mod browser;
mod luts;
mod compat;
mod conflicts;
mod crash;
pub(crate) mod jobs;
mod menus;
mod mod_info;
mod mod_list;
mod mod_options;
mod mod_state;
pub(crate) mod net;
mod profiles;
mod settings;
pub mod update;
mod window;
use std::{
    cell::{Cell, RefCell},
    collections::{HashSet, VecDeque},
    fmt::Write,
    ops::DerefMut,
    path::PathBuf,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use eframe::{
    egui::IconData,
    NativeOptions,
};
use egui_notify::Toast;
use flume::Receiver;
use fs_err as fs;
use parking_lot::{
    MappedRwLockReadGuard, MappedRwLockWriteGuard, Mutex, RwLock, RwLockReadGuard, RwLockWriteGuard,
};
use mod_list::ModListState;
use mod_state::MessageSender;
use serde::{Deserialize, Serialize};
use uk_content::util::HashMap;
use swmm_i18n::*;
use swmm_i18n::string_ext::LocString;
use swmm_core::{
    core::Manager,
    mods::{LookupMod, Mod, Unapplied},
    settings::{Platform, Settings},
};
use uk_mod::{Manifest, ModPlatform};
pub use swmm_widgets::visuals;
use swmm_widgets::{
    egui::{
        self, epaint::Margin, Align, Align2, Frame, Id, Label, LayerId, Layout, RichText, Ui, Vec2,
        ViewportBuilder,
    },
    ext::UiExt,
    icons::{Icon, IconButtonExt},
};

use crate::ui::dialogs::MetaInputModal;

pub use frame::Page;

#[derive(Debug, PartialEq, Eq)]
pub enum FocusedPane {
    ModList,
    None,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Sort {
    Enabled,
    Name,
    Category,
    Version,
    Priority,
}

type Orderer = dyn Fn(&(usize, Mod), &(usize, Mod)) -> std::cmp::Ordering;

impl Sort {
    pub fn orderer(&self) -> Box<Orderer> {
        match self {
            Sort::Enabled => {
                Box::new(|(_, a): &(_, Mod), (_, b): &(_, Mod)| a.enabled.cmp(&b.enabled))
            }
            Sort::Name => {
                Box::new(|(_, a): &(_, Mod), (_, b): &(_, Mod)| {
                    a.display_name().to_lowercase().cmp(&b.display_name().to_lowercase())
                })
            }
            Sort::Category => {
                Box::new(|(_, a): &(_, Mod), (_, b): &(_, Mod)| {
                    a.meta.category.u8().cmp(&b.meta.category.u8())
                })
            }
            Sort::Version => {
                Box::new(|(_, a): &(_, Mod), (_, b): &(_, Mod)| {
                    a.meta
                        .version
                        .partial_cmp(&b.meta.version)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
            }
            Sort::Priority => Box::new(|&(a, _), &(b, _)| a.cmp(&b)),
        }
    }
}

#[derive(Debug)]
pub enum Message {
    AddMod(Mod),
    /// A mod's new version is in the profile: what changes with it.
    UpdatedMod(Manifest),
    AddToProfile(smartstring::alias::String),
    AddProfile,
    Apply,
    /// A mod's button icons (true) or Savage Wind's (false), then the message that was waiting for the answer.
    SetButtonIcons(usize, bool, Box<Message>),
    ChangeProfile(String),
    ChangeSort(Sort, bool),
    CleanProfile(String),
    ClearDrag,
    ClearSelect,
    CloseAbout,
    CloseLicenses,
    CloseConfirm,
    CloseError,
    CloseChangelog,
    GameCrashed(Box<swmm_core::crash::CrashReport>),
    CloseCrash,
    EditMod(Mod),
    ReinstallMods(Option<Vec<Mod>>),
    SelectAll,
    SaveModDetails(usize, String, String),
    BackupSaves,
    RestoreSaves(PathBuf),
    SavesChanged(Option<String>),
    SelectCompatFile,
    TestCompat { path: PathBuf, id: u64, name: String, file: String, downloaded: bool },
    CompatTested(Box<swmm_core::compat::Entry>),
    ShowCompat(String),
    Confirm(Box<Message>, String),
    DeleteProfile(String),
    Deploy,
    Deselect(usize),
    DuplicateProfile(String),
    Error(anyhow_ext::Error),
    HandleMod(Mod),
    HandleSettings,
    InstallMod(Mod),
    ModUpdate,
    MoveSelected(usize),
    /// Something the player should read: stays up until closed.
    Notice(String),
    NewProfile,
    Noop,
    /// Whether the .nup is where it was (watch_nup).
    NupLooked(bool),
    OpenMod(PathBuf),
    OpenDownloadedMod(PathBuf, swmm_core::source::SourceInfo),
    RefreshModsDisplay,
    Remerge,
    ReloadProfiles,
    SelectModpack,
    ImportModpack(PathBuf),
    ExportModpack(String),
    ModpackImported(String),
    ModpackSaved(usize),
    RemoveMods(Vec<Mod>),
    RenameProfile(String, String),
    RequestOptions(Mod, bool),
    ResetMods(Option<Manifest>),
    ResetPending,
    ResetSettings,
    SaveSettings,
    SelectAlso(usize),
    SelectFile,
    SelectFolder,
    InstallLink,
    InstallFromLink,
    SelectOnly(usize),
    SelectThrough(usize),
    SetFocus(FocusedPane),
    SetLanguage(LocLang),
    SetTheme(swmm_widgets::visuals::Theme),
    ShowAbout,
    ShowLicenses,
    StartDrag(usize),
    Toast(String),
    /// What a look for updates found: a newer SWMM+ to ask about, or None (said only after Help > Check for updates).
    UpdateChecked(Option<update::Release>),
    /// Help > Check for updates.
    CheckUpdate,
    UpToDate,
    InstallUpdate,
    CloseUpdate,
    ToggleMods(Option<Vec<Mod>>, bool),
    UninstallMods(Option<Vec<Mod>>),
    UpdateOptions(Mod),
    SetPage(Page),
    Launch,
    Launched,
    OpenConfiguration,
    Quit,
    SwAutoDetect,
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct UiState {
    theme: swmm_widgets::visuals::Theme,
    list_state: ModListState,
    window: window::WindowState,
}

impl UiState {
    fn load() -> Self {
        fs::read_to_string(swmm_core::settings::Settings::config_dir().join("ui.json"))
            .context("")
            .and_then(|s| serde_json::from_str(&s).context(""))
            .unwrap_or_default()
    }
}

#[derive(Serialize)]
struct UiStateRef<'a> {
    theme: swmm_widgets::visuals::Theme,
    list_state: &'a ModListState,
    window: window::WindowState,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            theme: visuals::Theme::Dark,
            list_state: ModListState::default(),
            window: Default::default(),
        }
    }
}

pub struct App {
    core: Arc<Manager>,
    channel: (MessageSender, Receiver<Message>),
    mods: Vec<Mod>,
    /// The profile `mods` is of: a task can change to another one before the window hears of it.
    mods_profile: String,
    displayed_mods: Vec<Mod>,
    mod_list_filter: String,
    selected: Vec<Mod>,
    install_queue: VecDeque<PathBuf>,
    update_mod: Option<Mod>,
    error_queue: VecDeque<anyhow_ext::Error>,
    drag_index: Option<usize>,
    hover_index: Option<usize>,
    list_state: ModListState,
    profiles_state: RefCell<profiles::ProfileManagerState>,
    meta_input: dialogs::MetaInputModal,
    page: Page,
    browser: RefCell<browser::BrowserState>,
    character: RefCell<character::CharacterState>,
    luts: RefCell<luts::LutState>,
    conflicts: RefCell<conflicts::ConflictCache>,
    compat: RefCell<compat::CompatState>,
    game_status: frame::GameStatus,
    /// Play and Deploy merge the profile's mods first, as after an update that merges differently (needs_merge).
    merge_waits: bool,
    /// When the .nup was last looked for (watch_nup); None while a thread is looking.
    nup_looked: Option<Instant>,
    focused: FocusedPane,
    error: Option<anyhow_ext::Error>,
    new_profile: Option<String>,
    edit_mod: Option<dialogs::ModDetailsEdit>,
    install_link: Option<String>,
    confirm: Option<(Message, String)>,
    /// A mod that changes the button icons and hasn't been asked about yet, and what to do once it is (Apply...).
    icon_choice: Option<(Mod, Message)>,
    /// A newer SWMM+ the player hasn't answered about yet (render_update).
    update: Option<update::Release>,
    busy: Cell<bool>,
    show_about: bool,
    show_licenses: bool,
    dirty: RwLock<HashMap<String, Manifest>>,
    /// Each profile's list where it isn't applied yet (mod_state::unapplied_rows).
    unapplied_rows: RefCell<HashMap<String, Vec<(usize, bool)>>>,
    /// The unapplied changes last written to each profile's unapplied.yml (SWMM 0.2.2, by fud), and the folder
    /// those profiles are in.
    saved_dirty: RefCell<HashMap<String, Unapplied>>,
    profiles_dir: PathBuf,
    options_mod: Option<(Mod, bool)>,
    temp_settings: Settings,
    toasts: egui_notify::Toasts,
    theme: swmm_widgets::visuals::Theme,
    window: window::WindowState,
    intro: intro::Intro,
    theme_fade: Option<intro::ThemeFade>,
    changelog: Option<String>,
    crash: Option<Box<swmm_core::crash::CrashReport>>,
    saves: RefCell<Option<(f64, Vec<swmm_core::saves::Backup>)>>,
}

/// What every profile has waiting to be applied.
fn load_unapplied(core: &Manager) -> HashMap<String, Unapplied> {
    let settings = core.settings();
    let dir = settings.profiles_dir();
    settings.profiles().map(|p| (p.as_str().into(), swmm_core::mods::load_unapplied(&dir, p.as_str()))).collect()
}

/// The font whose characters come first: Chinese, Japanese and Korean share many that each draws its own way.
fn cjk_font(language: LocLang) -> &'static str {
    match language {
        LocLang::SimpleChinese => "NotoSC",
        LocLang::Korean => "NotoKR",
        _ => "NotoJP",
    }
}

impl App {
    fn new(cc: &eframe::CreationContext, ui_state: UiState) -> Self {
        #[cfg(not(windows))]
        if std::env::var("XDG_SESSION_TYPE").unwrap_or_default() == "wayland" {
            cc.egui_ctx.set_pixels_per_point(
                std::env::var("WINIT_X11_SCALE_FACTOR")
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(1.0),
            );
        }
        let core = Arc::new(Manager::init().unwrap());
        swmm_widgets::load_fonts(&cc.egui_ctx, cjk_font(core.settings().lang));
        // Before any text is made: the notices of the start came out in English.
        LOCALIZATION.write().update_language(&core.settings().lang);
        frame::auto_configure_on_start(&core);
        ui_state.theme.set_theme(&cc.egui_ctx);
        #[cfg(windows)]
        {
            chrome::round_window(cc, ui_state.theme.palette().border);
            let shutdown_core = core.clone();
            chrome::close_when_minimized(cc, move || {
                window::save_tracked(&shutdown_core.settings().state_file());
                shutdown(&shutdown_core);
            });
        }
        ui_state.window.restore(cc);
        // Changes not applied yet survive switching profiles and restarting (SWMM 0.2.2, by fud).
        let profiles_dir = core.settings().profiles_dir();
        let unapplied = load_unapplied(&core);
        let mods_profile = core.mod_manager().current_profile().to_string();
        let rows = unapplied.get(mods_profile.as_str()).map(|u| u.mods.as_slice()).unwrap_or_default();
        let mods = mod_state::with_unapplied_rows(rows, core.mod_manager().all_mods().collect());
        let mut temp = mods.iter().cloned().enumerate().collect::<Vec<_>>();
        temp.sort_by(ui_state.list_state.sort.orderer());
        let displayed_mods = if ui_state.list_state.descending {
            temp.into_iter().rev().map(|(_, m)| m).collect()
        } else {
            temp.into_iter().map(|(_, m)| m).collect()
        };
        let (send, recv) = flume::unbounded();
        let send = MessageSender::new(send, cc.egui_ctx.clone());
        jobs::UI_SENDER.set(send.clone()).unwrap_or(());
        if let Ok(from) = std::env::var(update::UPDATED_ENV) {
            let text = "Update_Done".localize().replace("{old}", &from).replace("{new}", env!("CARGO_PKG_VERSION"));
            send.send(Message::Toast(text)).ok();
        }
        for text in profiles::unreadable_notices(&core) {
            send.send(Message::Notice(text)).ok();
        }
        if core.settings().savage_wind.check_updates {
            let sender = send.clone();
            thread::spawn(move || match update::check() {
                Ok(Some(release)) => {
                    sender.send(Message::UpdateChecked(Some(release))).ok();
                }
                Ok(None) => {}
                Err(e) => log::warn!("Couldn't check for a newer SWMM+: {e:?}"),
            });
        }
        let temp_settings = core.settings().clone();
        let merge_waits = core.deploy_manager().needs_merge();
        Self {
            selected: mods.first().cloned().into_iter().collect(),
            drag_index: None,
            hover_index: None,
            list_state: ui_state.list_state,
            profiles_state: RefCell::new(profiles::ProfileManagerState::new(&core)),
            meta_input: MetaInputModal::new(send.clone()),
            intro: intro::Intro::new(),
            theme_fade: None,
            displayed_mods,
            mod_list_filter: "".parse().unwrap(),
            mods,
            mods_profile,
            temp_settings,
            crash: None,
            saves: RefCell::new(None),
            changelog: {
                let settings = core.settings();
                let first_run = settings.last_version.is_none() || settings.platform_config().is_none();
                drop(settings);
                first_run.then(|| "Intro_Message".localize().to_string())
            },
            channel: (send, recv),
            page: Page::Home,
            browser: RefCell::new(browser::BrowserState::default()),
            character: RefCell::new(character::CharacterState::default()),
            luts: RefCell::new(luts::LutState::default()),
            conflicts: Default::default(),
            compat: Default::default(),
            game_status: frame::GameStatus::check(&core),
            merge_waits,
            nup_looked: Some(Instant::now()),
            focused: FocusedPane::None,
            error: None,
            new_profile: None,
            edit_mod: None,
            install_link: None,
            confirm: None,
            icon_choice: None,
            update: None,
            show_about: false,
            show_licenses: false,
            busy: Cell::new(false),
            dirty: RwLock::new(unapplied.iter().map(|(p, u)| (p.clone(), u.files.clone())).collect()),
            unapplied_rows: RefCell::new(unapplied.iter().map(|(p, u)| (p.clone(), u.mods.clone())).collect()),
            saved_dirty: RefCell::new(unapplied),
            profiles_dir,
            options_mod: None,
            toasts: egui_notify::Toasts::new().with_anchor(egui_notify::Anchor::BottomRight),
            theme: ui_state.theme,
            window: ui_state.window,
            install_queue: Default::default(),
            update_mod: Default::default(),
            error_queue: Default::default(),
            core,
        }
    }

    #[inline(always)]
    fn platform(&self) -> Platform {
        self.core.settings().current_mode
    }

    #[inline(always)]
    /// Frees cached images and memory once Savage Wind is running (SWMM 0.2.4, by fud).
    fn release_memory(&self, ctx: &egui::Context) {
        mod_info::release_previews();
        self.browser.borrow_mut().release_images();
        *self.conflicts.borrow_mut() = Default::default();
        ctx.forget_all_images();
        crate::release_allocator_memory();
        log::info!("Freed cached images and memory while Savage Wind runs");
    }

    fn persist_dirty(&self) {
        let dirty = self.dirty.read();
        let mut rows = self.unapplied_rows.borrow_mut();
        {
            let manager = self.core.mod_manager();
            if manager.current_profile() == self.mods_profile {
                // (with no files to change there is no Apply either: a switch kept then would never be true)
                let list = match dirty.get(&self.mods_profile) {
                    Some(files) if !files.is_empty() => {
                        mod_state::unapplied_rows(&self.mods, &manager.all_mods().collect::<Vec<_>>())
                    }
                    _ => vec![],
                };
                rows.insert(self.mods_profile.clone(), list);
            }
        }
        let mut saved = self.saved_dirty.borrow_mut();
        let profiles: HashSet<&String> = dirty.keys().chain(rows.keys()).collect();
        for profile in profiles {
            let changes = Unapplied {
                files: dirty.get(profile).cloned().unwrap_or_default(),
                mods: rows.get(profile).cloned().unwrap_or_default(),
            };
            if saved.get(profile).unwrap_or(&Unapplied::default()) == &changes {
                continue;
            }
            match swmm_core::mods::save_unapplied(&self.profiles_dir, profile, &changes) {
                Ok(()) => {
                    saved.insert(profile.clone(), changes);
                }
                Err(e) => log::warn!("Couldn't save the unapplied changes of {profile}: {e:?}"),
            }
        }
    }

    /// Reads the current profile's mods again, with what isn't applied yet in the list.
    fn reload_mods(&mut self) {
        let manager = self.core.mod_manager();
        self.mods_profile = manager.current_profile().to_string();
        let rows = self.unapplied_rows.borrow();
        let rows = rows.get(&self.mods_profile).map(Vec::as_slice).unwrap_or_default();
        self.mods = mod_state::with_unapplied_rows(rows, manager.all_mods().collect());
        drop(manager);
        self.merge_waits = self.core.deploy_manager().needs_merge();
    }

    /// After the settings were saved: the changes that aren't applied yet stay, unless the profiles are now others.
    fn follow_settings(&mut self) {
        let dir = self.core.settings().profiles_dir();
        if dir != self.profiles_dir {
            let unapplied = load_unapplied(&self.core);
            *self.dirty.write() = unapplied.iter().map(|(p, u)| (p.clone(), u.files.clone())).collect();
            *self.unapplied_rows.borrow_mut() = unapplied.iter().map(|(p, u)| (p.clone(), u.mods.clone())).collect();
            *self.saved_dirty.borrow_mut() = unapplied;
            self.profiles_dir = dir;
        }
        let unapplied = self.dirty().clone();
        self.do_update(Message::ClearSelect);
        self.do_update(Message::ResetMods(Some(unapplied)));
    }

    /// The current profile's unapplied changes; each profile keeps its own, never another's (SWMM 0.2.2, by fud).
    fn dirty(&self) -> MappedRwLockReadGuard<'_, uk_mod::Manifest> {
        static NO_CHANGES: std::sync::LazyLock<Manifest> = std::sync::LazyLock::new(Manifest::default);
        let key = self.core.mod_manager().profile().key().to_string();
        let dirty = self.dirty.read();
        RwLockReadGuard::map(dirty, |dirty| dirty.get(key.as_str()).unwrap_or(&NO_CHANGES))
    }

    #[inline(always)]
    fn dirty_mut(&self) -> MappedRwLockWriteGuard<'_, uk_mod::Manifest> {
        let key = self.core.mod_manager().profile().key().to_string();
        let dirty = self.dirty.write();
        RwLockWriteGuard::map(dirty, |dirty| dirty.entry(key.as_str().into()).or_default())
    }

    #[inline(always)]
    fn modal_open(&self) -> bool {
        self.error.is_some()
            || self.busy.get()
            || self.options_mod.is_some()
            || self.confirm.is_some()
            || self.icon_choice.is_some()
            || self.update.is_some()
            || self.show_about
            || self.show_licenses
            || self.new_profile.is_some()
            || self.edit_mod.is_some()
            || self.install_link.is_some()
            || self.meta_input.is_open()
            || self.changelog.is_some()
            || self.crash.is_some()
    }

    fn do_update(&self, message: Message) {
        self.channel.0.send(message).unwrap();
    }

    /// The .nup the game files are in may go away while SWMM+ is open, and come back: its disk, say. Another thread
    /// looks, because a disk or a network that is gone can take seconds to say so.
    fn watch_nup(&mut self, ctx: &eframe::egui::Context) {
        const LOOK_AGAIN: Duration = Duration::from_secs(2);
        // (while the game runs from it, it is there)
        if !self.game_status.nup || (!self.game_status.nup_gone && jobs::game_running()) {
            return;
        }
        let Some(looked) = self.nup_looked else { return };
        if let Some(left) = LOOK_AGAIN.checked_sub(looked.elapsed()).filter(|left| !left.is_zero()) {
            ctx.request_repaint_after(left);
        } else {
            self.nup_looked = None;
            let (sender, settings) = (self.channel.0.clone(), self.core.settings().clone());
            thread::spawn(move || {
                let _ = sender.send(Message::NupLooked(swmm_core::savage_wind::nup_there(&settings)));
            });
        }
    }

    /// Before applying: an enabled mod that changes the button icons and hasn't been asked about yet gets the
    /// question first (render_icon_choice), and `then` runs once it is answered. False when there is nothing to ask.
    fn ask_button_icons(&mut self, then: Message) -> bool {
        let Some(mod_) = self
            .mods
            .iter()
            .find(|m| m.enabled && m.button_icons.is_none() && m.changes_button_icons())
        else {
            return false;
        };
        log::info!("{} changes the button icons: asking which ones to use", mod_.meta.name);
        self.icon_choice = Some((mod_.clone(), then));
        true
    }

    fn do_task(
        &self,
        task: impl 'static
        + Send
        + Sync
        + FnOnce(Arc<Manager>) -> Result<Message>
        + std::panic::UnwindSafe,
    ) {
        let sender = self.channel.0.clone();
        let core = self.core.clone();
        let task = Box::new(task);
        self.busy.set(true);
        thread::spawn(move || {
            // One task at a time, in the order they were asked for: two at once (a profile's remerge and Play's
            // deploy, say) would clear and fill the same merged and overlay folders under each other (#26).
            static ONE_AT_A_TIME: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
            let _turn = ONE_AT_A_TIME.lock();
            let response = match std::panic::catch_unwind(|| task(core.clone())) {
                Ok(Ok(msg)) => msg,
                Ok(Err(e)) => Message::Error(e),
                Err(e) => {
                    Message::Error(anyhow::format_err!(
                        "{}",
                        e.downcast::<String>().unwrap_or_else(|_| {
                            Box::new(
                                "An unknown error occurred, check the log for possible details."
                                    .to_string(),
                            )
                        })
                    ).context(std::backtrace::Backtrace::force_capture()))
                }
            };
            if let Some(d) = core.settings().dump() {
                d.clear_cache()
            }
            sender.send(response).unwrap();
        });
    }

    fn handle_drops(&mut self, ctx: &eframe::egui::Context) {
        let files = ctx.input(|i| i.raw.dropped_files.clone());
        if !(self.modal_open() || files.is_empty()) {
            let first = files.first().and_then(|f| f.path.clone()).unwrap();
            self.install_queue
                .extend(files.iter().skip(1).filter_map(|f| f.path.clone()));
            self.error_queue.clear();
            self.do_task(move |core| jobs::open_mod(&core, &first, None));
        }
    }

    fn save_ui_state(&self) {
        let state = UiStateRef {
            theme: self.theme,
            list_state: &self.list_state,
            window: self.window,
        };
        if let Ok(text) = serde_json::to_string_pretty(&state) {
            fs::write(self.core.settings().state_file(), text).unwrap_or(());
        }
    }

    fn filtered_mods(&self, filter: &str) -> Vec<(usize, &Mod)> {
        self.displayed_mods
            .iter()
            .enumerate()
            .filter(|(_, _mod)| {
                let filter = filter.to_lowercase();
                _mod.display_name().to_lowercase().contains(&filter) || _mod.meta.name.to_lowercase().contains(&filter)
            }
            )
            .collect::<Vec<_>>()
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &eframe::egui::Context, frame: &mut eframe::Frame) {
        self.handle_update(ctx, frame);
        chrome::set_calm(jobs::game_running() || !ctx.input(|i| i.focused));
        fit_small_screen(ctx);
        let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        if !minimized {
            self.window.track(ctx, frame);
        }
        let size = ctx.screen_rect().size();
        if minimized || size.x < 200.0 || size.y < 200.0 {
            return;
        }
        self.watch_nup(ctx);
        self.render_title_bar(ctx, frame);
        self.render_status_bar(ctx);
        self.render_nav(ctx);
        self.render_page(ctx);
        chrome::paint_modal_dim(ctx, self.modal_open());
        self.render_error(ctx);
        self.render_confirm(ctx);
        self.render_icon_choice(ctx);
        self.render_update(ctx);
        self.render_new_profile(ctx);
        self.render_edit_mod(ctx);
        self.render_install_link(ctx);
        self.render_about(ctx);
        self.render_licenses(ctx);
        self.render_option_picker(ctx);
        self.render_changelog(ctx);
        self.render_crash(ctx);
        self.meta_input.ui(ctx);
        self.render_busy(ctx, frame);
        self.toasts.show(ctx);
        let hovering_files = ctx.input(|i| !i.raw.hovered_files.is_empty());
        chrome::paint_drop_overlay(ctx, hovering_files && !self.modal_open());
        if self.theme_fade.as_ref().is_some_and(|fade| !fade.paint(ctx)) {
            self.theme_fade = None;
        }
        if self.intro.active() {
            let palette = self.theme.palette();
            let tint = if ctx.style().visuals.dark_mode {
                swmm_widgets::egui::Color32::WHITE
            } else {
                swmm_widgets::egui::Color32::BLACK
            };
            self.intro.show(ctx, &palette, frame::logo_texture(ctx), tint);
        }
        chrome::paint_window_border(ctx, &self.theme.palette());
        if ctx.input(|i| i.key_pressed(egui::Key::F11)) {
            chrome::toggle_fullscreen(ctx);
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape) && i.viewport().fullscreen.unwrap_or(false)) && !self.modal_open() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }
        chrome::handle_resize(ctx);
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_ui_state();
        shutdown(&self.core);
    }
}

fn shutdown(core: &Manager) {
    crate::logger::LOGGER.save_log();
    core.settings_mut().last_version = Some(env!("CARGO_PKG_VERSION").into());
    core.settings().save().unwrap_or(());
    swmm_core::util::clear_temp();
}

const MIN_WINDOW: egui::Vec2 = egui::Vec2::new(900.0, 560.0);

/// A notice's text in lines that fit the smallest window. egui-notify draws each line whole, however long it is, and
/// what doesn't fit is cut off at the window's edge.
fn notice_lines(ctx: &egui::Context, text: &str) -> String {
    const WIDTH: f32 = 640.0;
    let font = ctx.style().override_font_id.clone().unwrap_or_else(|| egui::FontId::proportional(16.0));
    let galley = ctx.fonts(|f| f.layout(text.to_owned(), font, egui::Color32::WHITE, WIDTH));
    let lines: Vec<_> = galley.rows.iter().map(|row| row.text().trim_end().to_owned()).collect();
    lines.join("\n")
}

/// On a screen smaller than SWMM+'s smallest window (a Steam Deck, a scaled laptop) everything is zoomed out and the
/// window moved and sized to fit it (SWMM 0.1.4, by fud).
fn fit_small_screen(ctx: &egui::Context) {
    let (monitor, inner) = ctx.input(|i| (i.viewport().monitor_size, i.viewport().inner_rect));
    let Some(monitor) = monitor.filter(|m| m.x > 0.0 && m.y > 0.0) else { return };
    let zoom = ctx.zoom_factor();
    let base_id = egui::Id::new("swmm_base_zoom");
    let pending_id = egui::Id::new("swmm_zoom_pending");
    let base = ctx.data_mut(|d| *d.get_temp_mut_or_insert_with(base_id, || zoom.max(0.5)));
    if ctx.data(|d| d.get_temp::<egui::Vec2>(pending_id)) == Some(monitor) {
        return;
    }
    ctx.data_mut(|d| d.remove::<egui::Vec2>(pending_id));
    let unzoomed = monitor * zoom;
    let fit = (unzoomed.x / MIN_WINDOW.x).min(unzoomed.y / MIN_WINDOW.y);
    let target = fit.clamp(0.5, base);
    if (target - zoom).abs() > 0.01 {
        ctx.set_zoom_factor(target);
        ctx.data_mut(|d| d.insert_temp(pending_id, monitor));
        ctx.request_repaint();
        return;
    }
    let Some(inner) = inner else { return };
    let id = egui::Id::new("swmm_fitted_monitor");
    let fitted = ctx.data(|d| d.get_temp::<egui::Vec2>(id));
    if fitted != Some(monitor) && (inner.width() > monitor.x + 1.0 || inner.height() > monitor.y + 1.0) {
        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(MIN_WINDOW.min(monitor)));
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(inner.size().min(monitor)));
        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(0.0, 0.0)));
        ctx.data_mut(|d| d.insert_temp(id, monitor));
    }
}

pub fn main() -> Result<(), eframe::Error> {
    crate::logger::init();
    log::debug!("Logger initialized");
    log::info!("Started SWMM v{}", env!("CARGO_PKG_VERSION"));
    let ui_state = UiState::load();
    eframe::run_native(
        "SWMM+",
        NativeOptions {
            viewport: ViewportBuilder {
                icon: Some(
                    IconData {
                        height: 512,
                        width:  512,
                        rgba:   image::load_from_memory(include_bytes!("../../assets/icon.png"))
                            .unwrap()
                            .to_rgba8()
                            .into_vec(),
                    }
                    .into(),
                ),
                title: Some("Savage Wind Mod Manager +".into()),
                app_id: Some("swmm".into()),
                decorations: Some(false),
                transparent: Some(!cfg!(windows)),
                resizable: Some(true),
                min_inner_size: Some(MIN_WINDOW),
                inner_size: Some(ui_state.window.initial_size(egui::Vec2::new(1180.0, 740.0), MIN_WINDOW)),
                ..Default::default()
            },
            // (in the middle of the screen, not where the system puts a new window; ui_state.window may move it)
            centered: true,
            ..Default::default()
        },
        Box::new(|cc| Ok(Box::new(App::new(cc, ui_state)))),
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    #[test]
    fn long_notices_are_broken_into_lines() {
        let ctx = eframe::egui::Context::default();
        let long = "The folder has no profile in it, so it may be an unfinished copy. ".repeat(8);
        let path = format!("C:\\{}", "NoSpacesInThisName".repeat(20));
        let text = format!("Short\n\n{long}\n{path}");
        let _ = ctx.run(Default::default(), |ctx| {
            let lines = super::notice_lines(ctx, &text);
            assert!(lines.starts_with("Short\n\nThe folder"));
            let font = ctx.style().override_font_id.clone().unwrap_or_else(|| eframe::egui::FontId::proportional(16.0));
            let white = eframe::egui::Color32::WHITE;
            let width = ctx.fonts(|f| f.layout(lines.clone(), font, white, f32::INFINITY)).rect.width();
            assert!(width <= 641.0, "{width}");
            let letters = |t: &str| t.split_whitespace().collect::<String>();
            assert_eq!(letters(&lines), letters(&text));
            assert_eq!(super::notice_lines(ctx, "Settings saved"), "Settings saved");
        });
    }
}
