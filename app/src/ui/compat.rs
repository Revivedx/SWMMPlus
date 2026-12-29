use swmm_core::{
    compat::{self, Entry, Status},
    origin::Origin,
};
use swmm_i18n::string_ext::LocString;
use swmm_widgets::egui::Color32;

use super::*;

/// What the result filter looks for.
#[derive(Clone, Copy, PartialEq)]
enum Seen {
    Played(bool),
    Converts(Status),
}

#[derive(Default)]
pub struct CompatState {
    pub query: String,
    result: Option<Seen>,
    origin: Option<Origin>,
    mine: Vec<Entry>,
    loaded: bool,
}

impl CompatState {
    fn load(&mut self) {
        if !self.loaded {
            self.mine = compat::mine();
            self.loaded = true;
        }
    }

    pub fn tested(&mut self, entry: Entry) {
        self.loaded = false;
        self.load();
        self.result = None;
        self.origin = None;
        self.query = entry.name;
    }

    fn shows(&self, entry: &Entry) -> bool {
        let query = self.query.trim().to_lowercase();
        let result = match self.result {
            None => true,
            Some(Seen::Played(works)) => entry.played.as_ref().is_some_and(|p| p.works == works),
            Some(Seen::Converts(status)) => entry.status == status,
        };
        result
            && self.origin.is_none_or(|o| o == entry.origin())
            && (query.is_empty()
                || entry.name.to_lowercase().contains(&query)
                || entry.file.to_lowercase().contains(&query))
    }
}

pub fn look(status: Status) -> (Color32, String) {
    match status {
        Status::Full => (visuals::GREEN, "Browse_Compat_Full".localize().to_string()),
        Status::Partial => (visuals::YELLOW, "Browse_Compat_Partial".localize().to_string()),
        Status::Failed => (visuals::RED, "Browse_Compat_Failed".localize().to_string()),
    }
}

/// The chips of a tested mod: its console, how it went in the game and how it converts (a Switch mod only installs).
pub fn chips(entry: &Entry) -> Vec<(Color32, String)> {
    let mut out = vec![(super::mod_list::origin_color(entry.origin()), entry.origin().label().to_string())];
    if let Some(played) = &entry.played {
        out.push(played_look(played.works));
    }
    out.push(if !entry.wiiu && entry.status == Status::Full {
        (visuals::GREEN, "Compat_Installs".localize().to_string())
    } else {
        look(entry.status)
    });
    out
}

fn played_look(works: bool) -> (Color32, String) {
    if works {
        (visuals::GREEN, "Compat_Works".localize().to_string())
    } else {
        (visuals::YELLOW, "Compat_Problems".localize().to_string())
    }
}

fn result_name(result: Option<Seen>) -> String {
    match result {
        None => "Compat_All".localize().to_string(),
        Some(Seen::Played(works)) => played_look(works).1,
        Some(Seen::Converts(status)) => look(status).1,
    }
}

fn origin_name(origin: Option<Origin>) -> String {
    origin.map_or_else(|| "Browse_Platform_All".localize().to_string(), |o| o.label().to_string())
}

/// What to know before using a mod that was tried in the game.
pub fn note(entry: &Entry) -> Option<String> {
    let entry = compat::played().iter().find(|e| if e.id != 0 { e.id == entry.id } else { e.name == entry.name })?;
    let key: &'static str = entry.played.as_ref()?.note.as_str();
    (!key.is_empty()).then(|| key.localize().to_string())
}

#[derive(Clone, Copy, PartialEq)]
enum By {
    You,
    Team,
    Owner,
    Swmm,
}

enum RowAction {
    Open(String),
    Forget(Entry),
}

fn render_row(ui: &mut Ui, entry: &Entry, by: By) -> Option<RowAction> {
    let yours = by == By::You;
    let palette = visuals::palette(ui);
    let mut action = None;
    super::frame::card(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width((ui.available_width() - 330.0).max(120.0));
                ui.add(Label::new(RichText::new(entry.name.as_str()).size(14.0).strong().color(palette.text)).truncate());
                if !entry.file.is_empty() {
                    ui.add(Label::new(RichText::new(entry.file.as_str()).size(12.0).color(palette.muted)).truncate());
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                ui.horizontal(|ui| {
                    for (color, label) in chips(entry).iter().rev() {
                        super::frame::chip(ui, label, *color);
                    }
                });
            });
        });
        if !entry.reason.is_empty() {
            let text = if entry.status == Status::Partial {
                format!("{} {}", "Browse_Compat_LeftOut".localize(), entry.reason)
            } else {
                entry.reason.clone()
            };
            ui.add(Label::new(RichText::new(text).size(12.0).color(palette.text)).wrap());
        }
        if let Some(text) = note(entry).filter(|_| by == By::Team) {
            ui.add(Label::new(RichText::new(text).size(12.0).color(palette.text)).wrap());
        }
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            let mut facts = vec![
                "Compat_Tested".localize().replace("{date}", entry.date()),
                match by {
                    By::You => "Compat_ByYou".localize().to_string(),
                    By::Team => "Compat_ByTeam".localize().to_string(),
                    By::Owner => "Compat_ByOwner".localize().to_string(),
                    By::Swmm => "Compat_BySwmm".localize().to_string(),
                },
            ];
            if entry.converted > 0 {
                facts.push("Compat_Converted".localize().replace("{count}", &entry.converted.to_string()));
            }
            ui.label(RichText::new(facts.join("  ·  ")).size(12.0).color(palette.muted));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if yours && ui.icon_text_button("Compat_Remove".localize(), Icon::Delete).clicked() {
                    action = Some(RowAction::Forget(entry.clone()));
                }
                if let Some(url) = entry.url() {
                    let label = if entry.page.is_empty() { "Browse_OpenPage" } else { "Compat_OpenPage" };
                    if ui.icon_text_button(label.localize(), Icon::External).clicked() {
                        action = Some(RowAction::Open(url));
                    }
                }
            });
        });
    });
    ui.add_space(6.0);
    action
}

fn section(ui: &mut Ui, text: &str) {
    let palette = visuals::palette(ui);
    ui.add_space(6.0);
    ui.label(RichText::new(text).size(13.0).strong().color(palette.muted));
    ui.add_space(4.0);
}

impl App {
    pub fn render_compat(&self, ui: &mut Ui) {
        let palette = visuals::palette(ui);
        let mut state = self.compat.borrow_mut();
        state.load();
        ui.add(Label::new(RichText::new("Compat_Intro".localize()).color(palette.muted)).wrap());
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            let (filter_width, origin_width, test_width) = (170.0, 130.0, 190.0);
            // (the rest grows with the texts of the language: as wide as it was the last time)
            let rest_id = ui.id().with("compatRest");
            let least = filter_width + origin_width + test_width + 3.0 * ui.spacing().item_spacing.x;
            let rest = ui.data(|d| d.get_temp::<f32>(rest_id)).unwrap_or(least);
            super::chrome::search_box(ui, (ui.available_width() - rest).max(140.0), &mut state.query, &"Compat_Search".localize());
            let search_end = ui.min_rect().right();
            super::chrome::control_sized(ui, |ui| {
                egui::ComboBox::from_id_source("compatOrigin")
                    .width(origin_width - 16.0)
                    .selected_text(origin_name(state.origin))
                    .show_ui(ui, |ui| {
                        for origin in [None, Some(Origin::Switch), Some(Origin::WiiU)] {
                            ui.selectable_value(&mut state.origin, origin, origin_name(origin));
                        }
                    });
            });
            super::chrome::control_sized(ui, |ui| {
                egui::ComboBox::from_id_source("compatStatus")
                    .width(filter_width - 16.0)
                    .selected_text(result_name(state.result))
                    .show_ui(ui, |ui| {
                        for result in [
                            None,
                            Some(Seen::Played(true)),
                            Some(Seen::Played(false)),
                            Some(Seen::Converts(Status::Full)),
                            Some(Seen::Converts(Status::Partial)),
                            Some(Seen::Converts(Status::Failed)),
                        ] {
                            ui.selectable_value(&mut state.result, result, result_name(result));
                        }
                    });
            });
            if super::chrome::fancy_button(ui, Icon::FileImport, &"Compat_TestFile".localize(), test_width, super::chrome::CONTROL_HEIGHT)
                .on_hover_text("Compat_TestFile_Help".localize())
                .clicked()
            {
                self.do_update(Message::SelectCompatFile);
            }
            let now = ui.min_rect().right() - search_end;
            if (now - rest).abs() > 0.5 {
                ui.data_mut(|d| d.insert_temp(rest_id, now));
                ui.ctx().request_repaint();
            }
        });
        ui.add_space(8.0);
        let bundled: Vec<&Entry> = compat::bundled().iter().filter(|e| state.shows(e) && compat::played_by_id(e.id).is_none()).collect();
        let played: Vec<&Entry> = compat::played().iter().filter(|e| state.shows(e)).collect();
        let mine: Vec<Entry> = state.mine.iter().filter(|e| state.shows(e)).cloned().collect();
        let owner: Vec<&Entry> = compat::owner().iter().filter(|e| state.shows(e)).collect();
        let mut action = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            if bundled.is_empty() && played.is_empty() && mine.is_empty() && owner.is_empty() {
                ui.add_space(20.0);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("Compat_Empty".localize()).color(palette.muted));
                });
                return;
            }
            if !mine.is_empty() {
                section(ui, &"Compat_Yours".localize());
                for entry in &mine {
                    action = render_row(ui, entry, By::You).or(action.take());
                }
            }
            if !played.is_empty() {
                section(ui, &"Compat_Played".localize());
                for entry in played {
                    action = render_row(ui, entry, By::Team).or(action.take());
                }
            }
            if !owner.is_empty() {
                section(ui, &"Compat_ByOwner".localize());
                for entry in owner {
                    action = render_row(ui, entry, By::Owner).or(action.take());
                }
            }
            if !bundled.is_empty() {
                let all = compat::bundled();
                let count = |s: Status| all.iter().filter(|e| e.status == s).count().to_string();
                let title = "Compat_Bundled"
                    .localize()
                    .replace("{date}", compat::TESTED)
                    .replace("{full}", &count(Status::Full))
                    .replace("{partial}", &count(Status::Partial))
                    .replace("{failed}", &count(Status::Failed));
                section(ui, &title);
                for entry in bundled {
                    action = render_row(ui, entry, By::Swmm).or(action.take());
                }
            }
        });
        match action {
            Some(RowAction::Open(url)) => open::that(url).unwrap_or(()),
            Some(RowAction::Forget(entry)) => {
                if let Err(e) = compat::forget(&entry) {
                    self.do_update(Message::Error(e));
                }
                state.loaded = false;
            }
            None => {}
        }
    }
}
