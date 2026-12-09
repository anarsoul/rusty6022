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
                                "A stock device is DC coupled only. With the AC coupling hardware \
                                 mod (capacitors and relays) installed, this adds a Coupling \
                                 choice to each channel. Without the mod it has no effect.",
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
    }
}
