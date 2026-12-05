#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod analysis;
mod app;
mod decimate;
mod device;
mod export;
mod measure;
mod retain;
mod screen;
mod settings;
mod state;
mod trigger;

const USAGE: &str = "Usage: rusty6022 [--connect] [--run]

  --connect  connect to the device at the start
  --run      connect, and capture
  --auto     connect, and find settings that show the signal
  --help     tell this";

fn main() -> eframe::Result {
    pretty_env_logger::init();

    let mut start = app::Start::Idle;
    for argument in std::env::args().skip(1) {
        match argument.as_str() {
            "--connect" => start = start.max(app::Start::Connect),
            "--run" => start = start.max(app::Start::Run),
            "--auto" => start = app::Start::Auto,
            "--help" | "-h" => {
                println!("{USAGE}");
                return Ok(());
            }
            other => {
                eprintln!("{other}: not understood\n\n{USAGE}");
                std::process::exit(2);
            }
        }
    }

    let state = state::State::load();
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png"))
        .expect("the icon is a PNG");
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title(concat!("Rusty6022 - ", env!("VERSION")))
            // A window on Wayland has no icon of its own: it gets that of
            // the desktop entry named as its application, rusty6022.desktop.
            .with_app_id("rusty6022")
            .with_icon(icon)
            // High enough for the controls to need no scrolling.
            .with_inner_size(state.window.unwrap_or([1280.0, 740.0]))
            // Or the window gets no more than three quarters of the screen,
            // which is less than that on the screen of a laptop.
            .with_clamp_size_to_monitor_size(false)
            // Narrower, and the row of measurements under the screen, which
            // is 850 points next to the 300 of the controls, loses its end.
            .with_min_inner_size([1200.0, 560.0]),
        ..Default::default()
    };

    eframe::run_native(
        "Rusty6022",
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, state, start)))),
    )
}
