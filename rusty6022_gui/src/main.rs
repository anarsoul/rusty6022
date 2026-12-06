#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod analysis;
mod app;
mod decimate;
mod device;
mod export;
mod generator;
mod histogram;
mod measure;
mod report;
mod retain;
mod screen;
mod settings;
mod state;
mod trigger;

const USAGE: &str = "Usage: rusty6022 [--connect | --run | --auto] [--virtual]

  --connect  connect to the device at the start
  --run      connect, and capture
  --auto     connect, and find settings that show the signal
  --virtual  to a device made in the program, of signals made in it
  --version  tell the versions of the program and the firmware it brings
  --help     tell this";

/// A program of the Windows subsystem has no console: what it prints goes
/// nowhere unless it takes that of the command line it was started from.
#[cfg(all(windows, not(debug_assertions)))]
fn attach_console() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn AttachConsole(process: u32) -> i32;
    }
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    // Without a console to take, as when started from Explorer, there is
    // nothing to be done.
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

#[cfg(not(all(windows, not(debug_assertions))))]
fn attach_console() {}

fn main() -> eframe::Result {
    pretty_env_logger::init();
    report::install_panic_hook();

    let mut start = app::Start::Idle;
    let mut virtual_device = false;
    for argument in std::env::args().skip(1) {
        match argument.as_str() {
            "--connect" => start = start.max(app::Start::Connect),
            "--run" => start = start.max(app::Start::Run),
            "--auto" => start = app::Start::Auto,
            "--virtual" => virtual_device = true,
            "--help" | "-h" => {
                attach_console();
                println!("{USAGE}");
                return Ok(());
            }
            "--version" | "-V" => {
                attach_console();
                print!("{}", app::versions());
                return Ok(());
            }
            other => {
                attach_console();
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
            .with_title(format!("Rusty6022 - {}", app::VERSION))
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

    let result = eframe::run_native(
        "Rusty6022",
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, state, start, virtual_device)))),
    );
    // Most often wgpu finds no adapter: on Windows it wants Direct3D 12 or
    // Vulkan, which a virtual machine, a remote desktop or a graphics
    // card with no driver of its maker do not have.
    if let Err(error) = &result {
        report::fatal(&format!("The window could not be made: {error}"), "");
    }
    result
}
