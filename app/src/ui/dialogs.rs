use swmm_i18n::string_ext::LocString;
use uk_mod::{Meta, ModCategory};
use net::SmartStringWrapper;

use super::*;

#[derive(Debug)]
/// The Edit details dialog: the name and description shown for a mod (SWMM 0.2.4, by fud).
pub struct ModDetailsEdit {
    hash: usize,
    original_name: String,
    original_description: String,
    name: String,
    description: String,
    focused: bool,
}

impl ModDetailsEdit {
    pub fn new(mod_: &swmm_core::mods::Mod) -> Self {
        Self {
            hash: mod_.hash(),
            original_name: mod_.meta.name.to_string(),
            original_description: mod_.meta.description.to_string(),
            name: mod_.display_name().to_string(),
            description: mod_.display_description().to_string(),
            focused: false,
        }
    }
}

#[derive(Debug)]
pub struct MetaInputModal {
    meta:   Option<Meta>,
    path:   Option<PathBuf>,
    sender: Sender<Message>,
}

impl MetaInputModal {
    pub fn new(sender: Sender<Message>) -> Self {
        Self {
            meta: None,
            path: None,
            sender,
        }
    }

    pub fn clear(&mut self) {
        self.meta = None;
        self.path = None;
        self.sender.send(Message::Noop).expect("Broken channel");
    }

    pub fn take(&mut self) -> Option<Meta> {
        self.meta.take()
    }

    pub fn is_open(&self) -> bool {
        self.meta.is_some()
    }

    pub fn ui(&mut self, ctx: &egui::Context) {
        let mut should_clear = false;
        if let Some(meta) = self.meta.as_mut() {
            egui::Window::new("Info_Provide_Label".localize())
                .collapsible(false)
                .anchor(Align2::CENTER_CENTER, Vec2::default())
                .frame(Frame::window(&ctx.style()).inner_margin(8.))
                .show(ctx, |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    ui.label("Info_Provide_Message".localize());
                    ui.label("Info_Name".localize());
                    ui.text_edit_singleline(&mut SmartStringWrapper(&mut meta.name));
                    egui::ComboBox::new("mod-meta-cat", "Info_Category".localize())
                        .selected_text(meta.category.to_loc_str().localize())
                        .show_ui(ui, |ui| {
                            ModCategory::iter().for_each(|cat| {
                                ui.selectable_value(
                                    &mut meta.category,
                                    *cat,
                                    cat.to_loc_str().localize()
                                );
                            });
                        });
                    ui.label("Info_Description".localize());
                    ui.small("Generic_MarkdownSupported".localize());
                    let string = ui.create_temp_string(
                        "mod-meta-desc",
                        Some(meta.description.as_str().into()),
                    );
                    if egui::TextEdit::multiline(string.write().deref_mut())
                        .desired_width(f32::INFINITY)
                        .show(ui)
                        .response
                        .changed()
                    {
                        meta.description = string.read().as_str().into();
                    }
                    ui.horizontal(|ui| {
                        ui.allocate_ui_with_layout(
                            Vec2::new(ui.available_width(), ui.min_size().y),
                            Layout::right_to_left(Align::Center),
                            |ui| {
                                if ui.button("Generic_OK".localize()).clicked() {
                                    self.sender
                                        .send(Message::OpenMod(
                                            self.path
                                                .take()
                                                .expect("There should be a mod path here"),
                                        ))
                                        .expect("Broken channel");
                                }
                                if ui.button("Generic_Close".localize()).clicked() {
                                    should_clear = true;
                                }
                                ui.shrink_width_to_current();
                            },
                        );
                    });
                });
            if should_clear {
                self.clear();
            }
        }
    }
}

impl App {
    pub fn render_error(&mut self, ctx: &egui::Context) {
        if let Some(err) = self.error.as_ref() {
            let mut chain = err.chain();
            let label = match chain.len() {
                0 | 1 => chrome::clean_error(err),
                _ => format!(
                    "{}: {}",
                    chain.next().map(chrome::clean_error).unwrap_or_default(),
                    chain.next_back().map(chrome::clean_error).unwrap_or_default()
                ),
            };
            let error_color = ctx.style().visuals.error_fg_color;
            chrome::dialog(ctx, "errorDialog", Icon::Warning, Some(error_color), &"Error_Label".localize(), 480.0, |ui| {
                ui.label(label);
                ui.add_space(8.0);
                egui::CollapsingHeader::new("Error_Details".localize()).show(ui, |ui| {
                    egui::ScrollArea::vertical().drag_to_scroll(false).max_height(180.0).show(ui, |ui| {
                        err.chain().enumerate().for_each(|(i, e)| {
                            ui.label(RichText::new(format!("{i}. {}", chrome::clean_error(e))).code());
                        });
                    });
                });
                if let Some(context) = err.chain().find_map(|e| {
                    e.downcast_ref::<uk_content::UKError>()
                        .and_then(|e| e.context_data())
                }) {
                    egui::CollapsingHeader::new("Error_Context".localize()).show(ui, |ui| {
                        egui::ScrollArea::vertical().drag_to_scroll(false).max_height(180.0).show(ui, |ui| {
                            ui.label(format!("{:#?}", context));
                        });
                    });
                }
                chrome::dialog_buttons(ui, |ui| {
                    if chrome::fancy_button(ui, Icon::Check, &"Generic_OK".localize(), 86.0, 30.0).clicked() {
                        self.do_update(Message::CloseError);
                    }
                    if ui.icon_text_button("Generic_Copy".localize(), Icon::Copy).clicked() {
                        ui.output_mut(|o| o.copied_text = format!("{:?}", &err));
                        self.do_update(Message::Toast("Generic_Copied".localize().into()));
                    }
                });
            });
        }
    }

    pub fn render_confirm(&mut self, ctx: &egui::Context) {
        let Some((_, text)) = self.confirm.as_ref() else {
            return;
        };
        let text = text.clone();
        chrome::dialog(ctx, "confirmDialog", Icon::Help, None, &"Generic_Confirm".localize(), 420.0, |ui| {
            ui.label(text);
            chrome::dialog_buttons(ui, |ui| {
                if chrome::fancy_button(ui, Icon::Check, &"Generic_OK".localize(), 86.0, 30.0).clicked() {
                    if let Some((msg, _)) = self.confirm.take() {
                        self.do_update(msg);
                    }
                    self.do_update(Message::CloseConfirm);
                }
                if ui.add(egui::Button::new("Generic_Cancel".localize()).min_size(Vec2::new(80.0, 30.0))).clicked() {
                    self.do_update(Message::CloseConfirm);
                }
            });
        });
    }

    pub fn render_update(&mut self, ctx: &egui::Context) {
        let Some(release) = self.update.as_ref() else {
            return;
        };
        let title = "Update_Title".localize().replace("{version}", &release.version);
        let current = "Update_Current".localize().replace("{version}", env!("CARGO_PKG_VERSION"));
        let notes = release.notes.clone();
        let mut answer = None;
        chrome::dialog(ctx, "updateDialog", Icon::Download, None, &title, 520.0, |ui| {
            ui.label(current);
            if !notes.trim().is_empty() {
                ui.add_space(6.0);
                let md_cache = ui.data_mut(|d| {
                    d.get_temp_mut_or_default::<Arc<Mutex<egui_commonmark::CommonMarkCache>>>(egui::Id::new(
                        "md_cache",
                    ))
                    .clone()
                });
                egui::ScrollArea::vertical().max_height(260.0).id_source("updateNotes").show(ui, |ui| {
                    egui_commonmark::CommonMarkViewer::new("updateNotes").show(ui, &mut md_cache.lock(), &notes);
                });
            }
            ui.add_space(6.0);
            ui.label(RichText::new("Update_Restart".localize()).size(12.0).color(ui.visuals().weak_text_color()));
            chrome::dialog_buttons(ui, |ui| {
                if chrome::fancy_button(ui, Icon::Download, &"Update_Now".localize(), 150.0, 30.0).clicked() {
                    answer = Some(true);
                }
                if ui.add(egui::Button::new("Update_Later".localize()).min_size(Vec2::new(90.0, 30.0))).clicked() {
                    answer = Some(false);
                }
            });
        });
        match answer {
            Some(true) => self.do_update(Message::InstallUpdate),
            Some(false) => self.do_update(Message::CloseUpdate),
            None => {}
        }
    }

    pub fn render_icon_choice(&mut self, ctx: &egui::Context) {
        let Some((mod_, _)) = self.icon_choice.as_ref() else {
            return;
        };
        let name = mod_.meta.name.to_string();
        let text = "Icons_Choice_Text".localize().replace("{mod_name}", &name);
        let mut answer = None;
        chrome::dialog(ctx, "iconChoiceDialog", Icon::Help, None, &"Icons_Choice_Title".localize(), 460.0, |ui| {
            ui.label(text);
            ui.add_space(6.0);
            ui.label(RichText::new("Icons_Choice_Later".localize()).size(12.0).color(ui.visuals().weak_text_color()));
            chrome::dialog_buttons(ui, |ui| {
                if chrome::fancy_button(ui, Icon::Check, &"Icons_Use_SW".localize(), 190.0, 30.0).clicked() {
                    answer = Some(false);
                }
                if ui
                    .add(egui::Button::new("Icons_Use_Mod".localize()).min_size(Vec2::new(150.0, 30.0)))
                    .clicked()
                {
                    answer = Some(true);
                }
            });
        });
        if let Some(own) = answer {
            if let Some((mod_, then)) = self.icon_choice.take() {
                self.do_update(Message::SetButtonIcons(mod_.hash(), own, Box::new(then)));
            }
        }
    }

    pub fn render_new_profile(&mut self, ctx: &egui::Context) {
        if self.new_profile.is_none() {
            return;
        }
        let mut close = false;
        chrome::dialog(ctx, "newProfileDialog", Icon::People, None, &"Profile_New".localize(), 380.0, |ui| {
            ui.label("Profile_New_Label".localize());
            ui.add_space(6.0);
            let name = self.new_profile.as_mut().unwrap();
            let response = ui.add(
                egui::TextEdit::singleline(name)
                    .desired_width(f32::INFINITY)
                    .margin(Vec2::new(8.0, 5.0)),
            );
            response.request_focus();
            let valid = !name.trim().is_empty();
            let submit = valid && response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            chrome::dialog_buttons(ui, |ui| {
                let ok = ui
                    .add_enabled_ui(valid, |ui| chrome::fancy_button(ui, Icon::Add, &"Generic_OK".localize(), 86.0, 30.0))
                    .inner;
                if ok.clicked() || submit {
                    self.do_update(Message::AddProfile);
                }
                if ui.add(egui::Button::new("Generic_Cancel".localize()).min_size(Vec2::new(80.0, 30.0))).clicked()
                    || ui.input(|i| i.key_pressed(egui::Key::Escape))
                {
                    close = true;
                }
            });
        });
        if close {
            self.new_profile = None;
        }
    }

    pub fn render_install_link(&mut self, ctx: &egui::Context) {
        if self.install_link.is_none() {
            return;
        }
        let mut close = false;
        chrome::dialog(ctx, "installLinkDialog", Icon::Download, None, &"Link_Title".localize(), 460.0, |ui| {
            ui.label("Link_Label".localize());
            ui.add_space(6.0);
            let url = self.install_link.as_mut().unwrap();
            let response = ui.add(
                egui::TextEdit::singleline(url)
                    .hint_text("https://…/mod.zip")
                    .desired_width(f32::INFINITY)
                    .margin(Vec2::new(8.0, 5.0)),
            );
            response.request_focus();
            let trimmed = url.trim();
            let valid = trimmed.starts_with("https://") || trimmed.starts_with("http://");
            ui.add_space(6.0);
            ui.label(
                RichText::new("Link_Notice".localize())
                    .size(12.0)
                    .color(visuals::palette(ui).muted),
            );
            let submit = valid && response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            chrome::dialog_buttons(ui, |ui| {
                let ok = ui
                    .add_enabled_ui(valid, |ui| {
                        chrome::fancy_button(ui, Icon::Download, &"Browse_Install".localize(), 110.0, 30.0)
                    })
                    .inner;
                if ok.clicked() || submit {
                    self.do_update(Message::InstallFromLink);
                }
                if ui.add(egui::Button::new("Generic_Cancel".localize()).min_size(Vec2::new(80.0, 30.0))).clicked()
                    || ui.input(|i| i.key_pressed(egui::Key::Escape))
                {
                    close = true;
                }
            });
        });
        if close {
            self.install_link = None;
        }
    }

    pub fn render_edit_mod(&mut self, ctx: &egui::Context) {
        let Some(edit) = self.edit_mod.as_mut() else {
            return;
        };
        let palette = visuals::ctx_palette(ctx);
        let mut close = false;
        let mut save = false;
        chrome::dialog(ctx, "editModDialog", Icon::Pen, None, &"SW_EditDetails_Title".localize(), 460.0, |ui| {
            ui.add(
                Label::new(RichText::new("SW_EditDetails_Hint".localize()).size(12.5).color(palette.muted)).wrap(),
            );
            ui.add_space(8.0);
            ui.label("Info_Name".localize());
            let name = ui.add(
                egui::TextEdit::singleline(&mut edit.name)
                    .hint_text(edit.original_name.as_str())
                    .desired_width(f32::INFINITY)
                    .margin(Vec2::new(8.0, 5.0)),
            );
            if !edit.focused {
                name.request_focus();
                edit.focused = true;
            }
            let submit = name.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.label(
                RichText::new(format!("{} {}", "SW_EditDetails_Originally".localize(), edit.original_name))
                    .size(12.0)
                    .color(palette.muted),
            );
            ui.add_space(8.0);
            ui.label("Info_Description".localize());
            ui.small("Generic_MarkdownSupported".localize());
            egui::ScrollArea::vertical().drag_to_scroll(false).max_height(220.0).show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut edit.description)
                        .desired_rows(6)
                        .desired_width(f32::INFINITY),
                );
            });
            chrome::dialog_buttons(ui, |ui| {
                if chrome::fancy_button(ui, Icon::Check, &"Generic_Save".localize(), 86.0, 30.0).clicked() || submit {
                    save = true;
                }
                if ui.add(egui::Button::new("Generic_Cancel".localize()).min_size(Vec2::new(80.0, 30.0))).clicked()
                    || ui.input(|i| i.key_pressed(egui::Key::Escape))
                {
                    close = true;
                }
                if ui
                    .add(egui::Button::new("Generic_Reset".localize()).min_size(Vec2::new(80.0, 30.0)))
                    .on_hover_text("SW_EditDetails_Reset".localize())
                    .clicked()
                {
                    edit.name = edit.original_name.clone();
                    edit.description = edit.original_description.clone();
                }
            });
        });
        if save {
            if let Some(edit) = self.edit_mod.as_ref() {
                self.do_update(Message::SaveModDetails(edit.hash, edit.name.clone(), edit.description.clone()));
            }
        } else if close {
            self.edit_mod = None;
        }
    }

    pub fn render_busy(&self, ctx: &egui::Context, _frame: &eframe::Frame) {
        if !self.busy.get() {
            return;
        }
        let palette = visuals::ctx_palette(ctx);
        let style = ctx.style();
        let t = chrome::window_in(ctx, Id::new("busyDialog"), 0.24);
        egui::Window::new("Busy_Working".localize())
            .id(Id::new("busyDialog"))
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::new(0.0, (1.0 - t) * 16.0))
            .min_width(340.0)
            .max_width(340.0)
            .frame(Frame::window(&style).inner_margin(Margin::same(20.0)).rounding(12.0))
            .show(ctx, |ui| {
                ui.set_width(340.0);
                ui.horizontal(|ui| {
                    chrome::progress_ring(ui, 34.0, palette.accent_text);
                    ui.add_space(6.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(
                            RichText::new("Busy_Processing".localize())
                                .family(egui::FontFamily::Name("Bold".into()))
                                .size(15.0)
                                .color(palette.text),
                        );
                        let progress = crate::logger::LOGGER
                            .get_progress()
                            .unwrap_or_else(|| "Busy_Working".localize().into_owned());
                        ui.add(
                            Label::new(RichText::new(progress).size(12.0).color(palette.muted))
                                .wrap_mode(egui::TextWrapMode::Truncate),
                        );
                    });
                });
                ui.add_space(14.0);
                let (track, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 3.0), egui::Sense::hover());
                ui.painter().rect_filled(track, 1.5, palette.border);
                chrome::indeterminate_bar(ui.painter(), track, ui.input(|i| i.time), visuals::ACCENT);
            });
    }

    pub fn render_about(&self, ctx: &egui::Context) {
        if !self.show_about {
            chrome::appear(ctx, Id::new("aboutLogo"), false, 0.5);
            return;
        }
        let palette = visuals::ctx_palette(ctx);
        let style = ctx.style();
        let t_in = chrome::window_in(ctx, Id::new("aboutDialog"), 0.24);
        egui::Window::new("Menu_Help_About".localize())
            .id(Id::new("aboutDialog"))
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::new(0.0, (1.0 - t_in) * 16.0))
            .min_width(420.0)
            .max_width(420.0)
            .frame(Frame::window(&style).inner_margin(Margin::same(24.0)).rounding(12.0))
            .show(ctx, |ui| {
                ui.set_width(420.0);
                ui.vertical_centered(|ui| {
                    let t = chrome::appear(ctx, Id::new("aboutLogo"), true, 0.5);
                    ui.add_space((1.0 - t) * 10.0);
                    super::frame::logo(ui, 64.0 + 8.0 * t);
                    ui.add_space(6.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new("SWMM+")
                                .family(egui::FontFamily::Name(swmm_widgets::TITLE_FAMILY.into()))
                                .size(34.0)
                                .color(palette.text),
                        )
                        .selectable(false),
                    );
                    ui.add_space(2.0);
                    ui.label(RichText::new("Savage Wind Mod Manager +").color(palette.muted));
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION")))
                            .size(11.5)
                            .color(chrome::mix(palette.muted, palette.panel, 0.35)),
                    );
                });
                ui.add_space(14.0);
                egui::Grid::new("aboutLinks").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
                    for (name, text, url) in [
                        ("Savage Wind", "github.com/Revivedx/SavageWindRecomp", "https://github.com/Revivedx/SavageWindRecomp"),
                        ("SWMM+", "github.com/Revivedx/SWMMPlus", "https://github.com/Revivedx/SWMMPlus"),
                        ("Mods", "gamebanana.com", "https://gamebanana.com/games/6386"),
                        ("Web", "revi.contact", "https://revi.contact"),
                    ] {
                        ui.label(RichText::new(name).color(palette.muted));
                        if ui.link(text).clicked() {
                            open::that(url).unwrap_or(());
                        }
                        ui.end_row();
                    }
                });
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.label(RichText::new("Free software under the GNU GPL v3  ·").size(11.5).color(palette.muted));
                    if ui
                        .add(egui::Label::new(RichText::new("Licenses").size(11.5).color(palette.accent_text)).sense(egui::Sense::click()))
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        self.do_update(Message::ShowLicenses);
                    }
                });
                chrome::dialog_buttons(ui, |ui| {
                    if chrome::fancy_button(ui, Icon::Check, &"Generic_OK".localize(), 86.0, 30.0).clicked() {
                        self.do_update(Message::CloseAbout);
                    }
                });
            });
    }

    pub fn render_licenses(&self, ctx: &egui::Context) {
        if !self.show_licenses {
            return;
        }
        chrome::dialog(ctx, "licensesDialog", Icon::Info, None, "Licenses", 500.0, |ui| {
            let palette = visuals::palette(ui);
            let heading = |ui: &mut Ui, text: &str| {
                ui.label(
                    RichText::new(text)
                        .family(egui::FontFamily::Name("Bold".into()))
                        .size(14.0)
                        .color(palette.text),
                );
            };
            let body = |ui: &mut Ui, text: &str| {
                ui.add(egui::Label::new(RichText::new(text).size(12.5).color(palette.muted)).wrap());
            };
            egui::ScrollArea::vertical().drag_to_scroll(false).max_height(360.0).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                heading(ui, "SWMM+");
                body(ui, crate::COPYRIGHT);
                body(
                    ui,
                    "SWMM is based on U-King Mod Manager (UKMM) by Caleb Smith and Ginger Chody, used under the GNU \
                     General Public License v3.",
                );
                ui.add_space(8.0);
                heading(ui, "GNU General Public License v3");
                body(
                    ui,
                    "SWMM is free software: you can redistribute it and/or modify it under the terms of the GNU General \
                     Public License as published by the Free Software Foundation, either version 3 of the License, or \
                     (at your option) any later version. It is distributed without any warranty.",
                );
                if ui.link("Read the full license").clicked() {
                    open::that("https://www.gnu.org/licenses/gpl-3.0.html").unwrap_or(());
                }
                ui.add_space(8.0);
                heading(ui, "Third-party assets");
                body(ui, "Icons: Font Awesome Free, SIL Open Font License 1.1.");
                if ui.link("fontawesome.com").clicked() {
                    open::that("https://fontawesome.com").unwrap_or(());
                }
                body(ui, "Title font: The Wild Breath of Zelda by Chequered Ink (freeware).");
            });
            chrome::dialog_buttons(ui, |ui| {
                if chrome::fancy_button(ui, Icon::Check, &"Generic_OK".localize(), 86.0, 30.0).clicked() {
                    self.do_update(Message::CloseLicenses);
                }
            });
        });
    }

    pub fn render_changelog(&self, ctx: &egui::Context) {
        let Some(text) = self.changelog.as_ref() else {
            return;
        };
        chrome::dialog(ctx, "welcomeDialog", Icon::Wind, None, &"SW_Welcome_Title".localize(), 560.0, |ui| {
            egui::ScrollArea::vertical().drag_to_scroll(false).max_height(380.0).show(ui, |ui| {
                chrome::rich_text(ui, text);
            });
            chrome::dialog_buttons(ui, |ui| {
                if chrome::fancy_button(ui, Icon::Check, &"Generic_OK".localize(), 96.0, 30.0).clicked() {
                    self.do_update(Message::CloseChangelog);
                }
            });
        });
    }
}
