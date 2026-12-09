//! The window of the settings: what is of the program and not of a
//! capture, set once and left.

use eframe::egui::{self, RichText};

use super::{App, ERROR_COLOR, Link, VERSION, info};

impl App {
    pub(super) fn settings_window(&mut self, ctx: &egui::Context) {
        let ac_mod = &mut self.prefs.settings.ac_mod;
        let (mcp, remote) = (&mut self.prefs.mcp, &self.remote);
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
                        ui.checkbox(ac_mod, "Modified for AC coupling")
                            .on_hover_text(
                                "A device as it is sold is DC coupled only. One that has the \
                                 capacitors and relays of the AC modification put in can be \
                                 switched: this lets the coupling of the channels be chosen. \
                                 On a device without them it does nothing.",
                            );
                        ui.end_row();

                        of(ui, "Control");
                        // What the command line told is shown, and is not to change.
                        let forced = remote.forced();
                        let mut on = forced.unwrap_or(*mcp);
                        ui.add_enabled_ui(forced.is_none(), |ui| {
                            if ui
                                .checkbox(&mut on, "MCP server")
                                .on_hover_text(
                                    "Lets other programs of this computer, an agent most \
                                     of all, control this one and read what it shows. Any \
                                     program of this computer can, without a password; \
                                     none of another.",
                                )
                                .on_disabled_hover_text("Set with --mcp or --no-mcp for this run.")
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
                                .on_hover_text("What a client is given to connect. Click to copy.")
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

                        of(ui, "Program");
                        ui.horizontal(|ui| {
                            ui.label(format!("Rusty6022 {VERSION}"));
                            if ui
                                .button("Copy info")
                                .on_hover_text(
                                    "Copies the versions of the program and the firmware, \
                                     the system and the device, for a bug report.",
                                )
                                .clicked()
                            {
                                ui.ctx().copy_text(info(connected));
                            }
                        });
                        ui.end_row();
                    });
            });
    }
}
