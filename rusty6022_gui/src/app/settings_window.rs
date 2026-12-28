//! The window of the settings: what is of the program and not of a
//! capture, set once and left.

use eframe::egui::{self, RichText};

use rusty6022_lib::calibration::{GAINS, Zeros};

use super::{App, ERROR_COLOR, Link, VERSION, info};
use crate::retain::Palette;
use crate::settings::NUM_CHANNELS;

/// The zeros that were found, a line for each channel and gain.
fn zeros_told(zeros: &Zeros) -> String {
    let mut lines = Vec::new();
    for channel in 0..NUM_CHANNELS {
        for (index, gain) in GAINS.into_iter().enumerate() {
            let [below, at] = [false, true].map(|fast| zeros.at(fast, index, channel));
            let line = match (below, at) {
                (None, None) => continue,
                (Some(below), None) => format!("{below}"),
                (None, Some(at)) => format!("{at} at 30 MS/s"),
                (Some(below), Some(at)) => format!("{below}, {at} at 30 MS/s"),
            };
            lines.push(format!("CH{} x{gain}: {line}", channel + 1));
        }
    }
    lines.join("\n")
}

impl App {
    pub(super) fn settings_window(&mut self, ctx: &egui::Context) {
        let zeros = self.zeros().map(zeros_told);
        let (zeroing, has_serial) = (self.zeroing, self.has_serial());
        let (mut calibrate, mut forget) = (false, false);
        let ac_mod = &mut self.prefs.settings.ac_mod;
        let (mcp, remote) = (&mut self.prefs.mcp, &self.remote);
        let palette = &mut self.prefs.retain_palette;
        let shown = *palette;
        let connected = match &self.link {
            Link::Connected(connected) => Some(connected),
            _ => None,
        };
        egui::Window::new("Settings")
            .open(&mut self.settings_open)
            .collapsible(false)
            .resizable(false)
            // In the middle, not over the toolbar its button is in.
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                // As the window of the keys: what a row is of, and the row.
                let of = |ui: &mut egui::Ui, what: &str| {
                    ui.label(RichText::new(what).strong());
                };
                egui::Grid::new("settings")
                    .num_columns(2)
                    .spacing([16.0, 8.0])
                    .show(ui, |ui| {
                        of(ui, "Device");
                        match connected {
                            Some(connected) => ui.label(connected.describe()),
                            None => ui.weak("Not connected"),
                        };
                        ui.end_row();
                        ui.label("");
                        ui.checkbox(ac_mod, "Modified for AC coupling")
                            .on_hover_text(
                                "A stock device is DC coupled only. With the AC coupling hardware \
                                 mod (capacitors and relays) installed, this adds a Coupling \
                                 choice to each channel. Without the mod it has no effect.",
                            );
                        ui.end_row();
                        ui.label("");
                        ui.horizontal(|ui| {
                            let hint = "Measure the 0 V offset of each gain and use it instead \
                                 of the factory calibration in the EEPROM, which may be off. \
                                 Short the inputs of the enabled channels first (probe tip to \
                                 its ground clip). Nothing is written to the device.";
                            let found = match &zeros {
                                Some(zeros) => format!(
                                    "{hint}\n\nMeasured zero levels, in ADC codes (LSB):\n{zeros}"
                                ),
                                None if connected.is_none() => {
                                    format!("{hint}\n\nNot available: no device is connected.")
                                }
                                None if !has_serial => format!(
                                    "{hint}\n\nNot available: this device reports no serial \
                                     number to store the result under."
                                ),
                                None => hint.to_owned(),
                            };
                            calibrate = ui
                                .add_enabled(
                                    has_serial && !zeroing,
                                    egui::Button::new("Calibrate zero"),
                                )
                                .on_hover_text(&found)
                                .on_disabled_hover_text(&found)
                                .clicked();
                            if zeros.is_some() {
                                let hint = "Discard the measured offsets for this device and go \
                                     back to the factory calibration in its EEPROM.";
                                forget = ui
                                    .add_enabled(!zeroing, egui::Button::new("Forget"))
                                    .on_hover_text(hint)
                                    .on_disabled_hover_text(hint)
                                    .clicked();
                            }
                        });
                        ui.end_row();

                        of(ui, "Control");
                        // What the command line told is shown, and is not to change.
                        let forced = remote.forced();
                        let mut on = forced.unwrap_or(*mcp);
                        ui.add_enabled_ui(forced.is_none(), |ui| {
                            if ui
                                .checkbox(&mut on, "MCP server")
                                .on_hover_text(
                                    "Let other programs on this computer, such as an AI \
                                     agent, control the scope and read its data. Any local \
                                     program can connect, without a password; other \
                                     computers cannot.",
                                )
                                .on_disabled_hover_text(
                                    "Set by --mcp or --no-mcp on the command line for this run.",
                                )
                                .changed()
                            {
                                *mcp = on;
                            }
                        });
                        ui.end_row();
                        // Below the box it is of, in a row of its own: the name of
                        // the row stays at the box.
                        if let Some(url) = remote.url() {
                            ui.label("");
                            if ui
                                .link(&url)
                                .on_hover_text("The address for MCP clients. Click to copy.")
                                .clicked()
                            {
                                ui.ctx().copy_text(url);
                            }
                            ui.end_row();
                        } else if let Some(error) = remote.error() {
                            ui.label("");
                            ui.colored_label(ERROR_COLOR, error);
                            ui.end_row();
                        }

                        of(ui, "Display");
                        ui.horizontal(|ui| {
                            egui::ComboBox::from_id_salt("retain_palette")
                                .selected_text(palette.label())
                                .show_ui(ui, |ui| {
                                    for option in Palette::ALL {
                                        ui.selectable_value(palette, option, option.label());
                                    }
                                })
                                .response
                                .on_hover_text(
                                    "Colour scale of graded persistence (Retain, Graded), \
                                     from rare to most frequent. Viridis and Cividis get \
                                     brighter evenly and stay readable in greyscale; \
                                     Cividis is made for red-green colour vision \
                                     deficiency. Rainbow goes from violet to red.",
                                );
                            ui.label("Graded colours");
                        });
                        ui.end_row();

                        of(ui, "Program");
                        ui.horizontal(|ui| {
                            ui.label(format!("Rusty6022 {VERSION}"));
                            if ui
                                .button("Copy info")
                                .on_hover_text(
                                    "Copy program, firmware, OS and device versions for a \
                                     bug report.",
                                )
                                .clicked()
                            {
                                ui.ctx().copy_text(info(connected));
                            }
                        });
                        ui.end_row();
                    });
            });
        if self.prefs.retain_palette != shown {
            self.retained_changed = true;
        }
        if calibrate {
            self.calibrate_zero();
        }
        if forget {
            self.forget_zero();
        }
    }
}
