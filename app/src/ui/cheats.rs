use std::path::PathBuf;

use swmm_core::cheats::{self, Cheats, WEAR_LEVELS, WEATHERS};
use swmm_i18n::string_ext::LocString;

use super::{
    settings::{MAX_WIDTH, group, toggle},
    *,
};

/// The Cheats page edits the cheat lines of Savage Wind's savagewind.ini.
/// Savage Wind reads them when it starts and writes the file back when the
/// player changes options in game, so the page is locked while the game runs.
#[derive(Default)]
pub struct CheatsState {
    loaded: bool,
    path: Option<PathBuf>,
    cheats: Cheats,
    error: Option<String>,
    was_running: bool,
}

impl CheatsState {
    fn load(&mut self, settings: &swmm_core::settings::Settings) {
        match cheats::load(settings) {
            Ok((path, cheats)) => {
                self.path = Some(path);
                self.cheats = cheats;
                self.error = None;
            }
            Err(e) => {
                self.path = None;
                self.error = Some(e.to_string());
            }
        }
        self.loaded = true;
    }

    fn save(&mut self) {
        let Some(path) = self.path.clone() else {
            return;
        };
        self.error = cheats::save_to(&path, &self.cheats).err().map(|e| e.to_string());
    }
}

fn wear_label(value: i32) -> String {
    let value = cheats::snap_wear(value);
    if value == 0 {
        return "Cheats_Wear_Never".localize().to_string();
    }
    let times = value as f32 / 100.0;
    let speed = if times.fract() == 0.0 { format!("{}x", times as i32) } else { format!("{times:.1}x") };
    if value == 100 { format!("{speed} ({})", "Cheats_Wear_Normal".localize()) } else { speed }
}

fn weather_label(index: usize) -> String {
    const KEYS: [&str; 12] = [
        "Cheats_Weather_game",
        "Cheats_Weather_no_rain",
        "Cheats_Weather_no_storms",
        "Cheats_Weather_clear",
        "Cheats_Weather_cloudy",
        "Cheats_Weather_rain",
        "Cheats_Weather_heavy_rain",
        "Cheats_Weather_snow",
        "Cheats_Weather_heavy_snow",
        "Cheats_Weather_thunderstorm",
        "Cheats_Weather_thunder_rain",
        "Cheats_Weather_sun_shower",
    ];
    KEYS[index.min(WEATHERS.len() - 1)].localize().to_string()
}

impl App {
    pub fn render_cheats(&self, ui: &mut Ui) {
        let palette = visuals::palette(ui);
        let mut state = self.cheats.borrow_mut();
        let settings = self.core.settings().clone();
        let running = super::jobs::game_running();
        // The game may have rewritten the file while it ran: read it again once it closes.
        if !state.loaded || state.path != cheats::settings_file(&settings) || (state.was_running && !running) {
            state.load(&settings);
        }
        state.was_running = running;
        if running {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs(2));
        }
        let editable = state.path.is_some() && !running;
        let area =
            egui::ScrollArea::vertical().drag_to_scroll(false).id_source("cheatsScroll").auto_shrink([false, false]);
        area.show(ui, |ui| {
            let width = ui.available_width().min(MAX_WIDTH);
            let left = ((ui.available_width() - width) / 2.0).max(0.0);
            ui.horizontal(|ui| {
                ui.add_space(left);
                ui.vertical(|ui| {
                    ui.set_width(width);
                    if let Some(error) = state.error.clone() {
                        super::frame::card(ui, |ui| {
                            ui.horizontal(|ui| {
                                super::frame::chip(ui, &"Cheats_Problem".localize(), visuals::RED);
                                ui.add(Label::new(RichText::new(error).color(palette.text)).wrap());
                            });
                        });
                        ui.add_space(12.0);
                    }
                    let note = if running { "Cheats_Running" } else { "Cheats_NextStart" };
                    ui.add(Label::new(RichText::new(note.localize()).size(12.0).color(palette.muted)).wrap());
                    ui.add_space(12.0);
                    self.render_cheat_groups(ui, &mut state, editable, &settings);
                    ui.add_space(24.0);
                });
            });
        });
    }

    fn render_cheat_groups(
        &self,
        ui: &mut Ui,
        state: &mut CheatsState,
        editable: bool,
        settings: &swmm_core::settings::Settings,
    ) {
        let palette = visuals::palette(ui);
        let before = state.cheats.clone();
        ui.add_enabled_ui(editable, |ui| {
            let cheats = &mut state.cheats;
            group(ui, &"Cheats_Group_Player".localize(), |group| {
                group.row(&"Cheats_GodMode".localize(), "", 48.0, |ui| {
                    toggle(ui, &mut cheats.god_mode);
                });
                group.row(&"Cheats_Stamina".localize(), "", 48.0, |ui| {
                    toggle(ui, &mut cheats.infinite_stamina);
                });
            });
            group(ui, &"Cheats_Group_Combat".localize(), |group| {
                group.row(&"Cheats_Wear".localize(), "", 170.0, |ui| {
                    egui::ComboBox::from_id_source("cheatWear")
                        .width(150.0)
                        .selected_text(wear_label(cheats.weapon_wear))
                        .show_ui(ui, |ui| {
                            for value in WEAR_LEVELS {
                                ui.selectable_value(&mut cheats.weapon_wear, value, wear_label(value));
                            }
                        });
                });
                group.row(&"Cheats_Arrows".localize(), "", 48.0, |ui| {
                    toggle(ui, &mut cheats.infinite_arrows);
                });
            });
            group(ui, &"Cheats_Group_World".localize(), |group| {
                group.row(&"Cheats_Rupees".localize(), "", 48.0, |ui| {
                    toggle(ui, &mut cheats.infinite_rupees);
                });
                group.row(&"Cheats_Weather".localize(), "", 190.0, |ui| {
                    egui::ComboBox::from_id_source("cheatWeather")
                        .width(170.0)
                        .selected_text(weather_label(cheats.weather))
                        .show_ui(ui, |ui| {
                            for index in 0..WEATHERS.len() {
                                ui.selectable_value(&mut cheats.weather, index, weather_label(index));
                            }
                        });
                });
            });
        });
        let mut turn_off = false;
        let mut reload = false;
        ui.horizontal(|ui| {
            let active = state.cheats.active();
            let summary = if active == 0 {
                "Cheats_NoneOn".localize().to_string()
            } else {
                "Cheats_SomeOn".localize().replace("{count}", &active.to_string())
            };
            ui.label(RichText::new(summary).size(12.0).color(palette.muted));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(path) = state.path.clone()
                    && ui
                        .icon_text_button("Cheats_OpenFile".localize(), Icon::External)
                        .on_hover_text(path.display().to_string())
                        .clicked()
                    && path.exists()
                {
                    open::that(&path).unwrap_or(());
                }
                turn_off =
                    ui.add_enabled(editable && active > 0, egui::Button::new("Cheats_TurnOff".localize())).clicked();
                reload = ui.icon_text_button("Cheats_Reload".localize(), Icon::Refresh).clicked();
            });
        });
        if turn_off {
            state.cheats = Cheats::default();
        }
        if editable && !before.changed(&state.cheats).is_empty() {
            state.save();
        }
        if reload {
            state.load(settings);
        }
    }
}
