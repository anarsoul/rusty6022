//! The presets: the menu of them in the toolbar, and what taking, keeping
//! and deleting one does, for the menu and the MCP server alike.

use eframe::egui;

use super::App;
use crate::state::{BUILT_INS, Presets, built_in, preset_name};

/// What the window has of the presets between draws.
pub(super) struct PresetsState {
    files: Presets,
    /// Those there are, as of when the menu was last opened or one was
    /// kept or deleted.
    names: Vec<String>,
    /// The last name usable in `Save as…`, or empty if a new name is needed.
    last: String,
    /// The name being typed in the window of `Save as…`, while it is
    /// shown, and whether it is to have the keys from now on.
    naming: Option<String>,
    focus: bool,
}

impl PresetsState {
    pub(super) fn new() -> Self {
        let files = Presets::new();
        Self {
            names: files.names(),
            files,
            last: String::new(),
            naming: None,
            focus: false,
        }
    }
}

fn save_as_name(name: &str) -> &str {
    if built_in(name).is_some() {
        ""
    } else {
        preset_name(name).unwrap_or_default()
    }
}

#[test]
fn preset_save_as_name() {
    assert_eq!(save_as_name("user:edges"), "");
    assert_eq!(save_as_name("Edges"), "");
    assert_eq!(save_as_name(" Audio "), "Audio");
}

impl App {
    /// The names of the presets there are.
    pub(super) fn preset_names(&mut self) -> &[String] {
        self.presets.names = self.presets.files.names();
        &self.presets.names
    }

    /// Sets what the preset has. Not while Auto is setting them.
    pub(super) fn load_preset(&mut self, name: &str) -> Result<(), String> {
        if self.auto.running() {
            return Err("Auto is running. Wait for it to finish.".to_owned());
        }
        self.prefs = self.presets.files.load(name, &self.prefs)?;
        // The level is where the preset has it: it is not to go along
        // with the scale that came with it.
        self.trigger_of = None;
        // Nor is the zoom to be moved for the time base that came with
        // it: its place is the preset's.
        self.zoom_of_scale = self.prefs.settings.time_scale;
        self.presets.last = save_as_name(name).to_owned();
        Ok(())
    }

    /// Keeps the settings as they are under the name.
    pub(super) fn save_preset(&mut self, name: &str) -> Result<(), String> {
        if self.auto.running() {
            return Err("Auto is running. Wait for it to finish.".to_owned());
        }
        self.presets.last = self.presets.files.save(name, &self.prefs)?;
        self.presets.names = self.presets.files.names();
        Ok(())
    }

    pub(super) fn delete_preset(&mut self, name: &str) -> Result<(), String> {
        let done = self.presets.files.delete(name);
        if done.is_ok() && self.presets.last == name.trim() {
            self.presets.last.clear();
        }
        self.presets.names = self.presets.files.names();
        done
    }

    /// Tells in the status bar how it went.
    fn preset_done(&mut self, done: Result<(), String>, went: String) {
        match done {
            Ok(()) => self.notice = Some(went),
            Err(error) => self.error = Some(error),
        }
    }

    pub(super) fn presets_menu(&mut self, ui: &mut egui::Ui) {
        let menu = ui.menu_button("Presets", |ui| {
            ui.weak("Built-in");
            for &(name, _) in BUILT_INS {
                if ui.button(name).clicked() {
                    let done = self.load_preset(name);
                    self.preset_done(done, format!("Preset `{name}` set."));
                }
            }
            ui.separator();
            ui.weak("User presets");
            let names = self.presets.names.clone();
            for name in &names {
                if ui.button(name).clicked() {
                    let done = self.load_preset(name);
                    self.preset_done(done, format!("Preset `{name}` set."));
                }
            }
            if names.is_empty() {
                ui.weak("No presets saved yet.");
            }
            ui.separator();
            if ui.button("Save as…").clicked() {
                self.presets.naming = Some(self.presets.last.clone());
                self.presets.focus = true;
            }
            ui.add_enabled_ui(!names.is_empty(), |ui| {
                ui.menu_button("Delete", |ui| {
                    for name in &names {
                        if ui.button(name).clicked() {
                            let done = self.delete_preset(name);
                            self.preset_done(done, format!("Preset `{name}` deleted."));
                        }
                    }
                });
            });
        });
        // A file may have been put there since.
        if menu.response.clicked() {
            self.presets.names = self.presets.files.names();
        }
        menu.response
            .on_hover_text("Named sets of settings: the controls and the display options.");
    }

    /// The window of `Save as…`.
    pub(super) fn preset_window(&mut self, ctx: &egui::Context) {
        let Some(mut name) = self.presets.naming.take() else {
            return;
        };
        let checked = if built_in(&name).is_some() {
            Err("Choose a different name for a copy of a built-in preset.".to_owned())
        } else {
            preset_name(&name).map(str::to_owned)
        };
        let replaces = checked
            .as_ref()
            .is_ok_and(|name| Presets::kept_as(&self.presets.names, name).is_some());
        let (mut save, mut close) = (false, false);
        let mut open = true;
        egui::Window::new("Save preset")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Name");
                    let field = ui.add(egui::TextEdit::singleline(&mut name).desired_width(220.0));
                    if std::mem::take(&mut self.presets.focus) {
                        field.request_focus();
                    }
                    if field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                        save = true;
                    }
                });
                match &checked {
                    Err(error) if !name.trim().is_empty() => {
                        ui.colored_label(super::ERROR_COLOR, error);
                    }
                    _ if replaces => {
                        ui.weak("A preset with this name exists and will be replaced.");
                    }
                    _ => {
                        ui.weak("Save the current settings under this name.");
                    }
                }
                ui.horizontal(|ui| {
                    let label = if replaces { "Replace" } else { "Save" };
                    if ui
                        .add_enabled(checked.is_ok(), egui::Button::new(label))
                        .clicked()
                    {
                        save = true;
                    }
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                });
                if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                    close = true;
                }
            });
        if save && let Ok(checked) = &checked {
            let done = self.save_preset(checked);
            // Under the name of the one it is in place of.
            let kept = self.presets.last.clone();
            self.preset_done(done, format!("Preset `{kept}` saved."));
            close = true;
        }
        if open && !close {
            self.presets.naming = Some(name);
        }
    }
}
