mod auto;
mod controls;
mod presets;
mod readout;
mod remote;
mod settings_window;
mod spectrum;
mod wheel;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, RichText};

use self::auto::Auto;
use self::presets::PresetsState;
use self::readout::ReadoutOf;
pub use self::remote::Options as RemoteOptions;
use self::remote::Remote;
use self::spectrum::{
    SPECTRUM_CAPTURES, SPECTRUM_POINTS_HINT, SpectrumState, spectrum_captures_label,
};
use self::wheel::{Turned, Wheel, stepped};
use crate::analysis::{self, Math, SPECTRUM_POINTS, Volts};
use crate::device::{self, Acquire, AcquireMode, Command, Connected, DeviceHandle, Event, Frame};
use crate::export::{self, Saved};
use crate::format::{format_math, format_scale, format_si, format_volts};
use crate::generator::Signal;
use crate::histogram::Histogram;
use crate::measure::{self, DbUnit};
use crate::retain::{self, Retain, Retained};
use crate::screen::{
    self, CHANNEL_COLORS, Graph, GraphLine, MATH_CHANNEL, Marker, Over, ScreenAction, ScreenInfo,
    Trace, Zoom,
};
use crate::settings::{
    Acquisition, BANDWIDTH_HZ, H_DIVS, NUM_CHANNELS, Settings, TimeScale, TriggerMode,
    UNITS_PER_DIV, V_DIVS,
};
use crate::state::{State, View};
use rusty6022_lib::Scale;
use rusty6022_lib::calibration::Zeros;
use rusty6022_lib::decimate;

const OK_COLOR: Color32 = Color32::from_rgb(0x4c, 0xc3, 0x6a);
const WARN_COLOR: Color32 = Color32::from_rgb(0xe0, 0xa0, 0x30);
const ERROR_COLOR: Color32 = Color32::from_rgb(0xe0, 0x5a, 0x4f);
const IDLE_COLOR: Color32 = Color32::from_rgb(0x90, 0x98, 0xa0);

/// How long the window gets to close by itself when the program is told to
/// end with a signal.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

/// What to do at the start without being asked.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Start {
    Idle,
    Connect,
    /// Connect, and capture.
    Run,
    /// Connect, and find settings that show the signal.
    Auto,
}

#[derive(PartialEq)]
enum Link {
    Disconnected,
    Connecting,
    Connected(Connected),
}

/// Of the program: what `git describe` said of its source.
pub const VERSION: &str = env!("VERSION");

/// The program, the system, and the firmware the program brings.
pub fn versions() -> String {
    format!(
        "Rusty6022 {VERSION}\n{} {}\nbundled firmware 0x{:04X}\n",
        std::env::consts::OS,
        std::env::consts::ARCH,
        rusty6022_lib::firmware::VERSION,
    )
}

/// What a bug report is to tell: the versions and the device, if one is
/// connected.
fn info(device: Option<&Connected>) -> String {
    let device = match device {
        Some(device) => device.describe(),
        None => "no device connected".to_owned(),
    };
    format!("{}{device}\n", versions())
}

/// A fundamental the samples have less of than the signal, by more than
/// they are flat to: of a channel, at a frequency, by so many dB.
#[derive(Clone, Copy, Debug)]
struct Droop {
    channel: usize,
    hz: f64,
    db: f64,
}

/// For how many captures after one that looked aliased, was clipped or
/// read its fundamental low, the screen goes on saying so. Not every capture of such a signal looks
/// like it, and what the screen says is not to change with each.
const TOLD_CAPTURES: u8 = 16;

pub struct App {
    device: DeviceHandle,
    /// What the controls are set to and what is shown how: all that is
    /// remembered for the next run.
    prefs: State,
    link: Link,
    /// What connecting is busy with, if it takes long.
    connecting: Option<&'static str>,

    /// How many captures more are taken for aliased, and for clipped, each
    /// channel: see [`TOLD_CAPTURES`].
    aliased_lately: u8,
    clipped_lately: [u8; NUM_CHANNELS],
    /// Of the last capture shown, the trace whose fundamental the samples
    /// have least of, beyond the part of the rate they are flat in; kept
    /// for as many captures after it as `droop_lately` has: the period is
    /// not found in every capture.
    droop: Option<Droop>,
    droop_lately: u8,

    /// Finding settings that show the signal.
    auto: Auto,
    /// What the trigger level was of as of the last frame: see
    /// [`App::keep_trigger_level`].
    trigger_of: Option<TriggerOf>,

    mode: AcquireMode,
    sent_acquire: Option<Acquire>,
    /// What the channels of the virtual device were told to get.
    sent_signals: Option<[Signal; NUM_CHANNELS]>,
    /// The zeros the worker was told of.
    sent_zeros: Option<Vec<(String, Zeros)>>,
    /// Whether the worker is finding zeros.
    zeroing: bool,
    waiting: bool,
    /// Whether the last capture had a trigger.
    triggered: bool,

    /// The last capture, and what is drawn of it: at the settings of
    /// `decoded`, which need not be those it was made with.
    frame: Option<Frame>,
    decoded: Option<Settings>,
    traces: Vec<Trace>,
    /// The measurements below the screen, and the capture, settings and
    /// math they were last added of: other settings start them anew.
    readout: measure::Readout,
    readout_of: Option<(u64, ReadoutOf)>,
    error: Option<String>,
    /// What went well, for the status bar.
    notice: Option<String>,

    /// Where the scope screen was in the last frame, to cut it out of a
    /// picture of the window.
    screen_rect: Option<egui::Rect>,
    /// Pictures of the window that were asked for arrive here.
    shots: (
        Sender<Arc<egui::ColorImage>>,
        Receiver<Arc<egui::ColorImage>>,
    ),
    /// How saving a file ended arrives here.
    saves: (Sender<Saved>, Receiver<Saved>),
    /// The user is being asked where to save a file.
    saving: bool,

    /// `prefs` as it was last written, and when to write it again.
    saved: State,
    save_at: Option<Instant>,
    /// What is to be written of it now: see [`App::state`].
    current: State,

    /// The presets, and the window that asks for the name of one.
    presets: PresetsState,
    /// The window that tells the keys and what the mouse does is shown.
    help: bool,
    /// The window of the settings of the program is shown.
    settings_open: bool,
    /// What the wheel of the mouse turns where the pointer is, as the
    /// screens that were drawn tell it, and what is left of its turning.
    turned: Option<Turned>,
    /// What is under the pointer on the screen, each part in its colour,
    /// for the status bar: of the draw before.
    pointed: Vec<(Color32, String)>,
    wheel: Wheel,

    /// The time base of the screen the zoom was last kept for: see
    /// [`App::keep_zoom`].
    zoom_of_scale: TimeScale,
    /// The traces of the zoom, and the capture, by `captures`, and the
    /// settings and zoom they are of.
    zoom_traces: Vec<Trace>,
    zoom_decoded: Option<ZoomOf>,
    /// The traces of the captures before, as a picture.
    retained: Retained,
    /// How often the place passed most was passed, for the legend of the
    /// graded picture: as of when the picture was made.
    retained_most: f32,
    /// What the retained traces are of: the settings they were captured at,
    /// and how they were drawn. Captures of anything else do not belong
    /// next to them.
    retained_of: Option<RetainedOf>,
    /// The histogram of the levels, gathered of the captures at the
    /// settings, math and window it is of.
    histogram: Histogram,
    histogram_of: Option<HistogramOf>,
    /// The retained traces as the screen draws them, and whether they
    /// changed since that was made.
    retained_texture: Option<egui::TextureHandle>,
    retained_changed: bool,
    /// What the spectrum keeps from one draw to the next.
    spectrum: SpectrumState,
    /// How many captures have come.
    captures: u64,

    rate_since: Instant,
    rate_count: u32,
    rate: f32,

    /// The MCP server, and what its clients wait for.
    remote: Remote,
}

impl App {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        state: State,
        start: Start,
        virtual_device: bool,
        remote: RemoteOptions,
    ) -> Self {
        // For a fault of drawing: what draws, and with which driver.
        if let Some(render) = &cc.wgpu_render_state {
            let adapter = render.adapter.get_info();
            log::info!(
                "GPU adapter: {}, backend {:?}, device type {:?}, driver {:?}, {:?}",
                adapter.name,
                adapter.backend,
                adapter.device_type,
                adapter.driver,
                adapter.driver_info
            );
        }
        if let Some(gl) = &cc.gl {
            use eframe::glow::HasContext as _;
            // The context is the one of the window, current while the
            // `App` is made.
            let told = |name| unsafe { gl.get_parameter_string(name) };
            log::info!(
                "OpenGL renderer: {}, version {}, vendor {}",
                told(eframe::glow::RENDERER),
                told(eframe::glow::VERSION),
                told(eframe::glow::VENDOR)
            );
        }

        let device = DeviceHandle::spawn(cc.egui_ctx.clone());

        // Asked to end from outside, with a signal or by a closing terminal:
        // the device is not to be left sampling. Closing the window does all
        // that is needed and ends the program before this gets any further.
        // A window that is not shown may not get to it, though: then the
        // device is left in order from here, and the program ended the hard
        // way, which the rest of it may not take well.
        let quit = device.quitter();
        let ctx = cc.egui_ctx.clone();
        let handler = ctrlc::set_handler(move || {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            ctx.request_repaint();
            quit();
            std::thread::sleep(CLOSE_TIMEOUT);
            std::process::exit(0);
        });
        if let Err(error) = handler {
            log::warn!("can not catch signals: {}", error);
        }

        let saved_scale = state.settings.time_scale;
        let mut app = Self {
            device,
            saved: state.clone(),
            save_at: None,
            current: state.clone(),
            prefs: state,
            link: Link::Disconnected,
            connecting: None,
            aliased_lately: 0,
            clipped_lately: [0; NUM_CHANNELS],
            droop: None,
            droop_lately: 0,
            auto: Auto::default(),
            trigger_of: None,
            mode: AcquireMode::Stop,
            sent_acquire: None,
            sent_signals: None,
            sent_zeros: None,
            zeroing: false,
            waiting: false,
            triggered: false,
            frame: None,
            decoded: None,
            traces: Vec::new(),
            readout: measure::Readout::default(),
            readout_of: None,
            presets: PresetsState::new(),
            help: false,
            settings_open: false,
            turned: None,
            pointed: Vec::new(),
            wheel: Wheel::default(),
            zoom_of_scale: saved_scale,
            zoom_traces: Vec::new(),
            zoom_decoded: None,
            retained: Retained::default(),
            retained_most: 0.0,
            retained_of: None,
            histogram: Histogram::default(),
            histogram_of: None,
            retained_texture: None,
            retained_changed: false,
            spectrum: SpectrumState::default(),
            captures: 0,
            error: None,
            notice: None,
            screen_rect: None,
            shots: channel(),
            saves: channel(),
            saving: false,
            rate_since: Instant::now(),
            rate_count: 0,
            rate: 0.0,
            remote: Remote::new(remote),
        };
        if start >= Start::Connect {
            app.connect(virtual_device);
        }
        // The worker starts once there is a device.
        match start {
            Start::Run => app.mode = AcquireMode::Run,
            Start::Auto => app.auto_set(),
            _ => {}
        }
        app
    }

    fn connected(&self) -> bool {
        matches!(self.link, Link::Connected(_))
    }

    /// To the device on USB, or to the one made in the program.
    fn connect(&mut self, virtual_device: bool) {
        // Nothing is there to connect, and to say so, after a panic of it.
        if !self.device.alive() {
            self.error = Some(device::failed());
            return;
        }
        self.error = None;
        self.link = Link::Connecting;
        self.connecting = None;
        self.sent_acquire = None;
        // What its channels get, and its zeros, before it is there.
        self.sync_signals();
        self.sync_zeros();
        self.device.send(if virtual_device {
            Command::ConnectVirtual
        } else {
            Command::Connect
        });
    }

    fn virtual_connected(&self) -> bool {
        matches!(&self.link, Link::Connected(connected) if connected.is_virtual())
    }

    fn sync_signals(&mut self) {
        if self.sent_signals != Some(self.prefs.settings.signals) {
            self.device
                .send(Command::Signals(self.prefs.settings.signals));
            self.sent_signals = Some(self.prefs.settings.signals);
        }
    }

    fn sync_zeros(&mut self) {
        if self.sent_zeros.as_ref() != Some(&self.prefs.zeros) {
            self.device.send(Command::Zeros(self.prefs.zeros.clone()));
            self.sent_zeros = Some(self.prefs.zeros.clone());
            self.forget_gathered();
        }
    }

    /// The histogram and the retained traces are of captures made with
    /// the zeros there were: with others the same level is elsewhere.
    fn forget_gathered(&mut self) {
        self.histogram.clear();
        self.clear_retained();
    }

    /// The zeros that were found for the device that is connected.
    fn zeros(&self) -> Option<&Zeros> {
        let Link::Connected(connected) = &self.link else {
            return None;
        };
        self.prefs
            .zeros
            .iter()
            .find(|(serial, _)| *serial == connected.serial)
            .map(|(_, zeros)| zeros)
    }

    /// Whether the device that is connected tells a serial number: its
    /// zeros are kept by that, and without one they would be those of
    /// every device that tells none.
    fn has_serial(&self) -> bool {
        matches!(&self.link, Link::Connected(connected) if !connected.serial.is_empty())
    }

    /// Has the worker find the zeros of the channels that are on, whose
    /// inputs are at 0 V. Whether it was asked to.
    fn calibrate_zero(&mut self) -> bool {
        let channels = [0, 1].map(|idx| self.prefs.settings.channels[idx].enabled);
        if !self.has_serial() || self.zeroing || !channels.contains(&true) {
            return false;
        }
        self.end_auto();
        self.error = None;
        self.notice = None;
        self.zeroing = true;
        self.device.send(Command::CalibrateZero(channels));
        true
    }

    /// The device that is connected is as its EEPROM has it again. Not
    /// while its zeros are being found: the worker would find them, be
    /// told to forget them, and the window be told of them after that.
    fn forget_zero(&mut self) {
        if self.zeroing {
            return;
        }
        if let Link::Connected(connected) = &self.link {
            self.prefs
                .zeros
                .retain(|(serial, _)| *serial != connected.serial);
            self.sync_zeros();
        }
    }

    fn disconnect(&mut self) {
        self.device.send(Command::Disconnect);
    }

    fn handle_events(&mut self) {
        let events: Vec<Event> = self.device.poll().collect();
        // More captures come than the window is drawn times: only the last
        // of them is seen.
        let last_frame = events
            .iter()
            .rposition(|event| matches!(event, Event::Frame(_)));
        for (idx, event) in events.into_iter().enumerate() {
            match event {
                Event::Connected(connected) => {
                    self.link = Link::Connected(connected);
                    self.connecting = None;
                    // The device knows nothing of what it was set to: it is
                    // told all that is shown.
                    self.sent_acquire = None;
                    self.frame = None;
                    self.traces.clear();
                    self.clear_retained();
                }
                Event::Connecting(stage) => self.connecting = Some(stage),
                Event::Disconnected => {
                    self.link = Link::Disconnected;
                    self.connecting = None;
                    self.end_auto();
                    self.mode = AcquireMode::Stop;
                    self.sent_acquire = None;
                    self.waiting = false;
                    self.zeroing = false;
                }
                Event::Zeroed(serial, zeros) => {
                    self.zeroing = false;
                    self.prefs.zeros.retain(|(of, _)| *of != serial);
                    self.prefs.zeros.push((serial, zeros));
                    // The worker has them: it found them.
                    self.sent_zeros = Some(self.prefs.zeros.clone());
                    self.forget_gathered();
                    self.notice = Some("Zero calibrated".to_owned());
                }
                Event::Frame(frame) => self.take_frame(frame, Some(idx) == last_frame),
                Event::Waiting => self.waiting = true,
                Event::AcquireStopped(_) => {
                    self.mode = AcquireMode::Stop;
                    self.end_auto();
                    self.waiting = false;
                    if let Some(sent) = &mut self.sent_acquire {
                        sent.mode = AcquireMode::Stop;
                    }
                }
                Event::Error(message) => {
                    if self.link == Link::Connecting {
                        self.link = Link::Disconnected;
                        self.connecting = None;
                        // Nothing to run with, nor to find settings for.
                        self.mode = AcquireMode::Stop;
                        self.end_auto();
                    }
                    // Whatever failed, no zeros are being found any more.
                    self.zeroing = false;
                    self.error = Some(message);
                }
            }
        }

        let elapsed = self.rate_since.elapsed().as_secs_f32();
        if elapsed >= 1.0 {
            self.rate = self.rate_count as f32 / elapsed;
            self.rate_count = 0;
            self.rate_since = Instant::now();
        }
    }

    /// Whether the traces of captures are kept as a picture now. Not where
    /// it is not shown, if it fades: by the time it is shown again it is
    /// of other captures anyway. One that is kept for good goes on.
    fn retains(&self) -> bool {
        match self.prefs.retain {
            Retain::Off => false,
            Retain::Forever => true,
            Retain::Secs1 | Retain::Secs5 => self.prefs.view == View::Time,
        }
    }

    /// Takes a capture. One that is not `shown`, as another has come
    /// since, is counted and goes into the picture of the retained traces
    /// if there is one, and nothing else is made of it: at hundreds of
    /// captures a second that was most of the work of the window.
    fn take_frame(&mut self, frame: Frame, shown: bool) {
        // One that was on its way when the time base was changed is of
        // another rate than what is shown now: the next is not.
        if self.mode != AcquireMode::Stop
            && (frame.config.sampling != self.prefs.settings.sampling()
                || frame.config.roll != self.prefs.settings.roll())
        {
            return;
        }
        // Samples that roll are the same ones again, a little further left.
        let retains = self.retains() && !frame.config.roll;
        let gathers = self.gathers();
        self.captures += 1;
        self.rate_count += 1;
        self.triggered = frame.triggered;
        self.waiting = false;
        if shown || retains || gathers {
            self.traces = screen::decode(&frame, &self.prefs.settings);
            self.decoded = Some(self.prefs.settings.clone());
        }
        if shown {
            self.aliased_lately = if self
                .traces
                .iter()
                .any(|trace| analysis::looks_aliased(&trace.whole))
            {
                TOLD_CAPTURES
            } else {
                self.aliased_lately.saturating_sub(1)
            };
            let droop = self
                .traces
                .iter()
                .filter_map(|trace| {
                    let cycles = measure::cycles(&trace.divs)?;
                    let secs = self.prefs.settings.time_scale.secs() / trace.per_div as f64;
                    let hz = 1.0 / (cycles.period as f64 * secs);
                    frame.config.beyond_flat(hz).then(|| Droop {
                        channel: trace.channel,
                        hz,
                        db: frame.config.droop_db(hz),
                    })
                })
                .max_by(|a, b| a.db.total_cmp(&b.db));
            self.droop_lately = if droop.is_some() {
                TOLD_CAPTURES
            } else {
                self.droop_lately.saturating_sub(1)
            };
            if droop.is_some() || self.droop_lately == 0 {
                self.droop = droop;
            }
        }
        for (lately, clipped) in self.clipped_lately.iter_mut().zip(frame.clipped) {
            *lately = if clipped {
                TOLD_CAPTURES
            } else {
                lately.saturating_sub(1)
            };
        }
        if retains {
            self.keep_retained();
            let math = self.math_trace();
            self.retained.add(
                self.traces
                    .iter()
                    .chain(math.as_ref().map(|math| &math.trace)),
                self.prefs.smooth,
                self.prefs.retain,
                Instant::now(),
            );
            self.retained_changed = true;
        }
        if gathers {
            self.keep_histogram();
            self.add_to_histogram(frame.config.roll);
        }
        if !shown {
            return;
        }
        let made_with_these = frame.config == self.prefs.settings.config();
        self.frame = Some(frame);
        if made_with_these {
            self.auto_step();
        }
    }

    /// The trigger level is a place on the screen, and what it means is
    /// volts of its channel, or of the math trace: when that is moved or
    /// scaled, the level goes along, as far as the screen reaches.
    fn keep_trigger_level(&mut self) {
        let settings = &self.prefs.settings;
        let source = settings.trigger_channel();
        let now = if source == MATH_CHANNEL {
            // Its zero is the centre of the screen.
            TriggerOf {
                channel: source,
                offset_div: 0.0,
                volts: settings.math_per_div(),
            }
        } else {
            let channel = &settings.channels[source - 1];
            TriggerOf {
                channel: source,
                offset_div: channel.offset_div,
                volts: channel.scale.volts(),
            }
        };
        if let Some(was) = self.trigger_of
            && was.channel == source
            && was != now
        {
            let volts = (self.prefs.settings.trigger_level_div - was.offset_div) * was.volts;
            let limit = V_DIVS / 2.0;
            let level = now.offset_div + volts / now.volts;
            self.prefs.settings.trigger_level_div =
                ((level * UNITS_PER_DIV).round() / UNITS_PER_DIV).clamp(-limit, limit);
        }
        self.trigger_of = Some(now);
    }

    /// Sends whatever changed in the UI to the worker.
    fn sync(&mut self) {
        self.sync_signals();
        self.sync_zeros();
        if !self.connected() {
            return;
        }
        if self.prefs.settings.enabled_channels().is_empty() {
            self.mode = AcquireMode::Stop;
        }
        // With the trigger mode Single, Run ends with the first trigger.
        let single =
            self.prefs.settings.trigger_mode == TriggerMode::Single && !self.prefs.settings.roll();
        let acquire = Acquire {
            mode: match self.mode {
                AcquireMode::Run if single => AcquireMode::Single,
                mode => mode,
            },
            config: self.prefs.settings.config(),
        };
        if self.sent_acquire.as_ref() != Some(&acquire) {
            self.device.acquire(acquire.clone());
            self.sent_acquire = Some(acquire);
        }
    }

    // ---------------------------------------------------------------- Auto

    /// Starts to find settings that show the signal.
    fn auto_set(&mut self) {
        self.auto.start(&mut self.prefs.settings);
        self.mode = AcquireMode::Run;
    }

    /// Ends it wherever it is.
    fn end_auto(&mut self) {
        self.auto.end(&mut self.prefs.settings);
    }

    /// Goes on with it, with a capture made at the settings there are.
    fn auto_step(&mut self) {
        if let Some(frame) = &self.frame
            && self
                .auto
                .step(&mut self.prefs.settings, frame, &self.traces)
        {
            // The level is where Auto put it, not where it was.
            self.trigger_of = None;
        }
    }

    // ------------------------------------------------------------------ UI

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            match &self.link {
                Link::Disconnected => {
                    if ui
                        .button("Connect")
                        .on_hover_text("Connect to the scope over USB.")
                        .clicked()
                    {
                        self.connect(false);
                    }
                    if ui
                        .button("Virtual")
                        .on_hover_text(
                            "Connect to a simulated scope, with test signals you choose \
                             under Signal. No hardware needed.",
                        )
                        .clicked()
                    {
                        self.connect(true);
                    }
                    ui.colored_label(IDLE_COLOR, "Not connected");
                }
                Link::Connecting => {
                    ui.add_enabled(false, egui::Button::new("Connect"));
                    ui.add_enabled(false, egui::Button::new("Virtual"));
                    ui.spinner();
                    if let Some(stage) = self.connecting {
                        ui.label(stage);
                    }
                }
                Link::Connected(connected) => {
                    let connected = connected.clone();
                    if ui.button("Disconnect").clicked() {
                        self.disconnect();
                    }
                    ui.colored_label(OK_COLOR, &connected.name)
                        .on_hover_text(connected.details());
                }
            }

            ui.separator();

            ui.add_enabled_ui(self.can_acquire(), |ui| {
                let running = self.mode == AcquireMode::Run;
                let label = if running { "Stop" } else { "Run" };
                if ui
                    .add(
                        egui::Button::new(label)
                            .selected(running)
                            .min_size(egui::vec2(64.0, 0.0)),
                    )
                    .on_hover_text("Start or stop continuous capture. Key: Space")
                    .clicked()
                {
                    self.toggle_run();
                }
                if ui
                    .button("Single")
                    .on_hover_text("Take one capture and stop, also while running. Key: S")
                    .clicked()
                {
                    self.single();
                }
                if ui
                    .button("Auto")
                    .on_hover_text(
                        "Automatically set scales, positions, time base and trigger level \
                         to show the signal. Key: A",
                    )
                    .clicked()
                {
                    self.auto_set();
                }
            });
            if self.auto.running() {
                ui.spinner();
                ui.label("Finding settings…");
            }

            ui.separator();
            ui.selectable_value(&mut self.prefs.view, View::Time, "Time")
                .on_hover_text("Voltage vs. time.");
            ui.selectable_value(&mut self.prefs.view, View::Xy, "XY")
                .on_hover_text("Channel 2 (Y) vs. channel 1 (X).");
            ui.selectable_value(&mut self.prefs.view, View::Spectrum, "Spectrum")
                .on_hover_text("Frequency spectrum (FFT) of the capture.");

            // What keeps and gives back, away from what captures: from the
            // right, so in reverse.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // Both windows are in the middle: one of them at a time.
                if ui
                    .add(egui::Button::new("?").selected(self.help))
                    .on_hover_text("Keyboard and mouse shortcuts. Key: ? or F1")
                    .clicked()
                {
                    self.help = !self.help;
                    self.settings_open &= !self.help;
                }
                if ui
                    .add(egui::Button::new("⚙").selected(self.settings_open))
                    .on_hover_text("Program settings: AC coupling mod, MCP server, version info.")
                    .clicked()
                {
                    self.settings_open = !self.settings_open;
                    self.help = false;
                }
                ui.add_enabled_ui(self.can_export(), |ui| {
                    ui.menu_button("Export", |ui| {
                        if ui
                            .add(egui::Button::new("CSV…").shortcut_text("Ctrl+S"))
                            .on_hover_text(
                                "Save the samples on screen: time relative to the trigger \
                                 and the voltage of each channel.",
                            )
                            .clicked()
                        {
                            self.export_csv(ui.ctx());
                        }
                        if ui
                            .add(egui::Button::new("PNG…").shortcut_text("Ctrl+P"))
                            .on_hover_text("Save an image of the scope screen.")
                            .clicked()
                        {
                            self.export_png(ui.ctx());
                        }
                    })
                    .response
                    .on_hover_text("Save the capture as CSV data or a PNG image.");
                });
                ui.add_enabled_ui(!self.auto.running(), |ui| self.presets_menu(ui));
            });
        });
    }

    /// The keys and what the mouse does, in a window of its own.
    fn help_window(&mut self, ctx: &egui::Context) {
        let rows = |ui: &mut egui::Ui, id: &str, rows: &[(&str, &str)]| {
            egui::Grid::new(id)
                .num_columns(2)
                .spacing([16.0, 4.0])
                .show(ui, |ui| {
                    for (what, does) in rows {
                        ui.label(RichText::new(*what).strong());
                        ui.label(*does);
                        ui.end_row();
                    }
                });
        };
        egui::Window::new("Keys and mouse")
            .open(&mut self.help)
            .collapsible(false)
            .resizable(false)
            // In the middle, not over the toolbar its button is in.
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                rows(ui, "keys", &KEYS);
                ui.separator();
                rows(ui, "mouse", &MOUSE);
            });
    }

    /// Whether Run, Single and Auto are to be had.
    fn can_acquire(&self) -> bool {
        self.connected()
            && !self.auto.running()
            && !self.prefs.settings.enabled_channels().is_empty()
    }

    fn can_export(&self) -> bool {
        !self.traces.is_empty() && !self.saving
    }

    fn toggle_run(&mut self) {
        self.mode = if self.mode == AcquireMode::Run {
            AcquireMode::Stop
        } else {
            AcquireMode::Run
        };
    }

    fn single(&mut self) {
        // Make sure the request is seen as a new one.
        self.sent_acquire = None;
        self.mode = AcquireMode::Single;
    }

    fn export_csv(&mut self, ctx: &egui::Context) {
        let math = self.math_trace();
        let text = export::csv(&self.traces, &self.prefs.settings, math.as_ref());
        self.save(ctx, text.into_bytes(), "csv");
    }

    fn export_png(&mut self, ctx: &egui::Context) {
        // The picture is taken of the next frame. Where it goes is asked
        // once it is there, so it shows the moment it was asked for.
        self.saving = true;
        let shots = self.shots.0.clone();
        let repaint = ctx.clone();
        ctx.request_screenshot(move |shot| {
            let _ = shots.send(shot);
            repaint.request_repaint();
        });
    }

    /// What is to be remembered for the next run, as it is now.
    fn state(&self, ctx: &egui::Context) -> State {
        // The size the window has when it is not made as large as the
        // screen: that is not a size to start with.
        let window = ctx.input(|input| {
            let viewport = input.viewport();
            let plain = viewport.maximized != Some(true)
                && viewport.fullscreen != Some(true)
                && viewport.minimized != Some(true);
            viewport
                .inner_rect
                .filter(|_| plain)
                .map(|rect| [rect.width(), rect.height()])
        });
        State {
            window: window.or(self.saved.window),
            // Not what Auto is trying.
            settings: if self.auto.running() {
                self.saved.settings.clone()
            } else {
                self.prefs.settings.clone()
            },
            ..self.prefs.clone()
        }
    }

    /// Writes what is to be remembered once it has changed and then stayed
    /// for a moment: not for every step of a window being resized.
    fn remember(&mut self, ctx: &egui::Context) {
        const SETTLE: Duration = Duration::from_secs(1);
        self.current = self.state(ctx);
        if self.current == self.saved {
            self.save_at = None;
            return;
        }
        match self.save_at {
            Some(at) if Instant::now() >= at => {
                self.current.save();
                self.saved = self.current.clone();
                self.save_at = None;
            }
            Some(_) => {}
            None => self.save_at = Some(Instant::now() + SETTLE),
        }
        ctx.request_repaint_after(SETTLE);
    }

    /// The keys that do what the buttons do. Not while something is being
    /// typed in.
    fn shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        let pressed = |modifiers: egui::Modifiers, key: egui::Key| {
            ctx.input_mut(|input| input.consume_key(modifiers, key))
        };
        let plain = egui::Modifiers::NONE;
        let command = egui::Modifiers::COMMAND;

        if pressed(plain, egui::Key::Questionmark) || pressed(plain, egui::Key::F1) {
            self.help = !self.help;
            self.settings_open &= !self.help;
        }
        if (self.help || self.settings_open) && pressed(plain, egui::Key::Escape) {
            self.help = false;
            self.settings_open = false;
        }

        if pressed(command, egui::Key::S) && self.can_export() {
            self.export_csv(ctx);
        }
        if pressed(command, egui::Key::P) && self.can_export() {
            self.export_png(ctx);
        }
        if pressed(plain, egui::Key::Space) && self.can_acquire() {
            self.toggle_run();
        }
        if pressed(plain, egui::Key::S) && self.can_acquire() {
            self.single();
        }
        if pressed(plain, egui::Key::A) && self.can_acquire() {
            self.auto_set();
        }
        if self.auto.running() {
            return;
        }

        if pressed(plain, egui::Key::ArrowRight) {
            self.step_time_base(1);
        }
        if pressed(plain, egui::Key::ArrowLeft) {
            self.step_time_base(-1);
        }
        if pressed(plain, egui::Key::ArrowUp) {
            self.step_scale(self.scale_channel(), 1);
        }
        if pressed(plain, egui::Key::ArrowDown) {
            self.step_scale(self.scale_channel(), -1);
        }
        if pressed(plain, egui::Key::T) && self.can_trigger_at_half() {
            self.trigger_at_half();
        }
        if pressed(plain, egui::Key::H) {
            self.prefs.histogram_on = !self.prefs.histogram_on;
            if self.prefs.histogram_on {
                self.prefs.view = View::Time;
            }
        }
        if pressed(plain, egui::Key::M) {
            self.prefs.measures_on = !self.prefs.measures_on;
        }
        if pressed(plain, egui::Key::Z) {
            self.prefs.zoom_on = !self.prefs.zoom_on;
            if self.prefs.zoom_on {
                self.prefs.view = View::Time;
            }
        }
        for (key, channel) in [egui::Key::Num1, egui::Key::Num2].into_iter().zip(0..) {
            if pressed(plain, key) {
                let enabled = &mut self.prefs.settings.channels[channel].enabled;
                *enabled = !*enabled;
            }
        }
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| match (&self.error, &self.notice) {
            (Some(message), _) => {
                ui.colored_label(ERROR_COLOR, format!("Error: {}", message));
                if ui.small_button("Dismiss").clicked() {
                    self.error = None;
                }
            }
            (None, notice) => {
                self.state_hint(ui);
                if let Some(notice) = notice {
                    ui.separator();
                    ui.label(notice);
                }
                // From the right: the MCP server, the captures a second,
                // and before them what is under the pointer.
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    // A program may change the settings at any time: that
                    // it can is to be seen.
                    if let Some(url) = self.remote.url() {
                        ui.label(RichText::new("MCP").strong().color(OK_COLOR))
                            .on_hover_text(format!("The MCP server is running at {url}."));
                        ui.separator();
                    } else if let Some(error) = self.remote.error() {
                        ui.label(RichText::new("MCP").strong().color(ERROR_COLOR))
                            .on_hover_text(format!(
                                "The MCP server is enabled but failed to start: {error}"
                            ));
                        ui.separator();
                    }
                    if self.mode == AcquireMode::Run {
                        ui.weak(format!("{:.1} captures/s", self.rate));
                        if !self.pointed.is_empty() {
                            ui.separator();
                        }
                    }
                    for (color, text) in self.pointed.iter().rev() {
                        ui.colored_label(*color, text);
                    }
                });
            }
        });
    }

    /// What state the program is in and what to do about it.
    fn state_hint(&self, ui: &mut egui::Ui) {
        if !self.connected() {
            ui.weak(
                "Plug in a Hantek 6022BE or 6022BL and press Connect, or press Virtual to try \
                 without one.",
            );
            return;
        }
        if self.mode == AcquireMode::Stop {
            ui.label(RichText::new("Stopped.").strong().color(WARN_COLOR));
            ui.weak("Press Run to capture.");
        } else if self.prefs.settings.roll() {
            ui.weak(
                "Running in roll mode: at this time base samples scroll in as they arrive, \
                 without a trigger.",
            );
        } else if self.waiting {
            ui.weak("Running. Waiting for a trigger.");
        } else {
            ui.weak("Running.");
        }
    }

    /// Asks the user where to save `contents` and saves them there.
    fn save(&mut self, ctx: &egui::Context, contents: Vec<u8>, extension: &'static str) {
        self.saving = true;
        self.notice = None;
        export::save(
            contents,
            extension,
            self.prefs.export_dir.clone(),
            self.saves.0.clone(),
            ctx.clone(),
        );
    }

    /// Takes what the export was waiting for: a picture of the window to
    /// save, or word of a file being saved.
    fn handle_export(&mut self, ctx: &egui::Context) {
        while let Ok(shot) = self.shots.1.try_recv() {
            self.saving = false;
            let png = match self.screen_rect {
                Some(rect) => export::png(&shot, rect, ctx.pixels_per_point()),
                None => Err("the screen is not shown".to_owned()),
            };
            match png {
                Ok(file) => self.save(ctx, file, "png"),
                Err(message) => self.error = Some(format!("no picture: {message}")),
            }
        }
        while let Ok(saved) = self.saves.1.try_recv() {
            self.saving = false;
            match saved {
                Ok(Some(path)) => {
                    self.notice = Some(format!("Saved {}", path.display()));
                    self.prefs.export_dir = path.parent().map(PathBuf::from);
                }
                Ok(None) => {}
                Err(message) => self.error = Some(format!("not saved: {message}")),
            }
        }
    }
}

impl App {
    fn clear_retained(&mut self) {
        if self.retained.captures() > 0 {
            self.retained.clear();
            self.retained_changed = true;
            // Only the rows traces pass are sent to it: what is left of the
            // others is to go now, before another capture comes in.
            self.retained_texture = None;
        }
    }

    /// Keeps the retained traces only as long as they are of what is
    /// captured now: at other settings the traces are elsewhere on the
    /// screen, and mean something else.
    fn keep_retained(&mut self) {
        let of = (self.prefs.retain != Retain::Off).then(|| RetainedOf {
            settings: self.prefs.settings.clone(),
            smooth: self.prefs.smooth,
        });
        if of != self.retained_of {
            self.clear_retained();
            self.retained_of = of;
        }
    }

    /// Whether the histogram of the levels is gathered now: where it is
    /// shown.
    fn gathers(&self) -> bool {
        self.prefs.histogram_on && self.prefs.view == View::Time
    }

    /// Where on the screen the histogram counts the samples, in divisions
    /// from the left: between the time cursors if they are on.
    fn histogram_window(&self) -> Option<[f32; 2]> {
        self.prefs.cursors_time_on.then(|| {
            let [a, b] = self.prefs.cursors_time.map(|div| div + H_DIVS / 2.0);
            [a.min(b), a.max(b)]
        })
    }

    /// Keeps the histogram only as long as it is of what is captured now,
    /// as the retained traces are, and of the same window.
    fn keep_histogram(&mut self) {
        let of = self.gathers().then(|| HistogramOf {
            settings: self.prefs.settings.clone(),
            window: self.histogram_window(),
        });
        if of != self.histogram_of {
            self.histogram.clear();
            self.histogram_of = of;
        }
    }

    /// Counts the traces of the capture shown. Samples that roll are the
    /// same ones again, further left: of them, the last capture alone.
    fn add_to_histogram(&mut self, roll: bool) {
        if roll {
            self.histogram.clear();
        }
        let window = self.histogram_window().unwrap_or([0.0, H_DIVS]);
        let math = self.math_trace();
        self.histogram.add(
            self.traces
                .iter()
                .chain(math.as_ref().map(|math| &math.trace)),
            window,
        );
    }

    /// What the histogram tells, below the screen, where it is over no
    /// trace: of how many captures, and the mean and the spread of each
    /// trace.
    fn histogram_label(&self, math: Option<&Math>) -> Vec<(egui::Color32, String)> {
        let mut lines = vec![(
            IDLE_COLOR,
            match self.histogram.captures() {
                1 => "Histogram of 1 capture:".to_owned(),
                n => format!("Histogram of {n} captures:"),
            },
        )];
        for counts in self.histogram.traces() {
            let (Some(mean), Some(spread)) = (counts.mean(), counts.spread()) else {
                continue;
            };
            let (name, mean, spread) = if counts.channel == MATH_CHANNEL {
                let Some(math) = math else { continue };
                (
                    "M".to_owned(),
                    format_math(mean * math.per_div, math.unit),
                    format_math(spread * math.per_div, math.unit),
                )
            } else {
                let channel = &self.prefs.settings.channels[counts.channel - 1];
                let per_div = channel.volts_per_div();
                (
                    format!("CH{}", counts.channel),
                    format_volts((mean - channel.offset_div) * per_div),
                    format_volts(spread * per_div),
                )
            };
            lines.push((
                screen::color_of(counts.channel),
                format!("{name}  μ {mean}  σ {spread}"),
            ));
        }
        lines
    }

    /// The retained traces for the screen, made anew only if there is
    /// another capture in them.
    fn retained_texture(&mut self, ctx: &egui::Context) -> Option<egui::TextureId> {
        if self.retained.captures() == 0 {
            self.retained_texture = None;
            self.retained_changed = false;
            return None;
        }
        let options = egui::TextureOptions::LINEAR;
        if self.retained_changed || self.retained_texture.is_none() {
            let picture = self
                .retained
                .image(self.prefs.retain_graded, self.prefs.retain_palette);
            // Only the legend of the graded picture tells it.
            if let Some(most) = picture.most {
                self.retained_most = most;
            }
            let texture = self.retained_texture.get_or_insert_with(|| {
                let clear = egui::ColorImage::filled(retain::SIZE, Color32::TRANSPARENT);
                ctx.load_texture("retained", clear, options)
            });
            // Only the rows traces passed: the rest stays clear until the
            // picture is cleared, and that drops the texture.
            if !picture.rows.is_empty() {
                texture.set_partial([0, picture.rows.start], picture.image, options);
            }
        }
        self.retained_changed = false;
        self.retained_texture.as_ref().map(|texture| texture.id())
    }

    /// The settings were changed: what was captured is shown as they have
    /// it now.
    fn decode_shown(&mut self) {
        if self.decoded.as_ref() != Some(&self.prefs.settings) {
            if let Some(frame) = &self.frame {
                self.traces = screen::decode(frame, &self.prefs.settings);
            }
            self.decoded = Some(self.prefs.settings.clone());
        }
    }

    /// What the header of the screen says of capturing, and its colour.
    fn scope_state(&self) -> (&'static str, Color32) {
        match (&self.link, self.mode) {
            (Link::Connected(_), AcquireMode::Stop) => ("STOP", ERROR_COLOR),
            (Link::Connected(_), _) if self.prefs.settings.roll() => ("ROLL", OK_COLOR),
            (Link::Connected(_), _) if self.waiting => ("WAIT", WARN_COLOR),
            // Shown without a trigger, as the mode Auto does.
            (Link::Connected(_), _) if !self.triggered => ("AUTO", WARN_COLOR),
            (Link::Connected(_), _) => ("TRIG", OK_COLOR),
            _ => ("OFFLINE", IDLE_COLOR),
        }
    }

    fn scope(&mut self, ui: &mut egui::Ui) {
        self.pointed.clear();
        self.keep_retained();
        let retained = if self.prefs.view == View::Time {
            self.retained_texture(ui.ctx())
        } else {
            None
        };

        self.decode_shown();
        // A histogram started anew while nothing comes in has what is
        // shown in it.
        if self.gathers() {
            self.keep_histogram();
            if self.histogram.captures() == 0 && self.frame.is_some() {
                self.add_to_histogram(self.prefs.settings.roll());
            }
        } else {
            self.keep_histogram();
        }
        self.keep_zoom();
        let zoom = self.zoom_shown();
        match (zoom, &self.frame) {
            (Some(zoom), Some(frame)) => {
                let of = ZoomOf {
                    capture: self.captures,
                    settings: self.prefs.settings.clone(),
                    zoom,
                };
                if self.zoom_decoded.as_ref() != Some(&of) {
                    self.zoom_traces = screen::decode_zoom(frame, &self.prefs.settings, Some(zoom));
                    self.zoom_decoded = Some(of);
                }
            }
            _ => {
                self.zoom_traces.clear();
                self.zoom_decoded = None;
            }
        }

        let settings = &self.prefs.settings;

        let mut caption = String::new();
        for (idx, channel) in settings.channels.iter().enumerate() {
            if channel.enabled {
                let scale = format_scale(channel.scale, channel.probe);
                caption += &format!("CH{} {}/div    ", idx + 1, scale);
            }
        }
        caption += &format!("H {}/div", settings.time_scale.label());
        if self.prefs.retain != Retain::Off && self.prefs.view == View::Time {
            caption += &format!("    {} retained", self.retained.captures());
        }

        let (state, state_color) = self.scope_state();

        let offsets: Vec<Marker> = settings
            .channels
            .iter()
            .enumerate()
            .filter(|(_, channel)| channel.enabled)
            .map(|(idx, channel)| Marker {
                channel: idx + 1,
                div: channel.offset_div,
                told: format!(
                    "CH{} {:+.2} div, {}",
                    idx + 1,
                    channel.offset_div,
                    format_volts(channel.offset_div * channel.volts_per_div())
                ),
            })
            .collect();

        let math = self.math_trace();
        if let Some(math) = &math {
            caption += &format!("    M {}/div", format_math(math.per_div, math.unit));
        }
        // The measurements, the row of what is shown and how, and those
        // of the cursors, which XY has none of; the spectrum has a row of
        // its own besides.
        let table = self.readout_table(ui, math.as_ref(), ui.available_width());
        let rows = match self.prefs.view {
            View::Time => 3,
            View::Xy => 1,
            View::Spectrum => 4,
        };
        // What the histogram found has one too.
        let lines = self.readout_lines(&table) + rows + self.gathers() as usize;
        let readout_height = 24.0 * lines as f32;
        let mut size = ui.available_size();
        size.y = (size.y - readout_height).max(100.0);

        self.screen_rect = Some(egui::Rect::from_min_size(ui.cursor().min, size));
        // Coming back to the spectrum starts its mean anew.
        if self.prefs.view != View::Spectrum {
            self.spectrum.averaged = None;
        }
        // Painted after all of the header, over it.
        let mut trigger_mark = None;
        match self.prefs.view {
            View::Xy => self.xy_view(ui, size, state, state_color),
            View::Spectrum => {
                self.spectrum_view(ui, size, math.as_ref(), state, state_color);
            }
            View::Time => {
                // The zoom takes two thirds of the height, the screen above
                // it the rest.
                let mut screen_size = size;
                if zoom.is_some() {
                    screen_size.y = (size.y / 3.0).floor();
                }
                let mut action = screen::show(
                    ui,
                    screen_size,
                    &ScreenInfo {
                        traces: &self.traces,
                        math: math.as_ref().map(|math| &math.trace),
                        h_divs: H_DIVS as usize,
                        offsets: &offsets,
                        // Samples that roll have none.
                        trigger: self.trigger_marker(),
                        time_div: (!settings.roll()).then_some(settings.time_offset_div),
                        zoom: zoom.map(|zoom| {
                            let half = zoom.half_width(settings.time_scale);
                            [zoom.centre_div - half, zoom.centre_div + half]
                        }),
                        cursors_time: self
                            .prefs
                            .cursors_time_on
                            .then_some(self.prefs.cursors_time),
                        cursors_level: self
                            .prefs
                            .cursors_level_on
                            .then_some(self.prefs.cursors_level),
                        smooth: self.prefs.smooth,
                        retained,
                        retained_alone: self.prefs.retain_graded,
                        histogram: self.gathers().then_some(&self.histogram),
                        histogram_log: self.prefs.histogram_log,
                        stale: !self.connected(),
                        caption: &caption,
                        state,
                        state_color,
                    },
                );

                trigger_mark = action.trigger_mark.take();
                let unit = math.as_ref().map(|math| (math.per_div, math.unit));
                self.screen_action(action, Turned::TimeBase, unit, |div| div);
                if let Some(zoom) = zoom {
                    let size =
                        egui::vec2(size.x, size.y - screen_size.y - ui.spacing().item_spacing.y);
                    self.zoom_view(ui, size, zoom, &offsets);
                }
            }
        }

        if let Some(outer) = self.screen_rect {
            self.rate_badge(ui, outer, state);
            if retained.is_some() && self.prefs.retain_graded {
                self.graded_legend(ui, outer, &caption);
            }
        }
        if let Some(mark) = trigger_mark {
            ui.painter().add(mark);
        }

        self.turn_wheel(ui.ctx());

        self.measure(ui.ctx(), math.as_ref());
        self.readout(ui, math.as_ref(), &table);
        self.shown_row(ui);
        if self.gathers() {
            ui.horizontal(|ui| {
                for (color, text) in self.histogram_label(math.as_ref()) {
                    ui.colored_label(color, text);
                }
            });
        }
        if self.prefs.view != View::Xy {
            self.cursor_readout(ui);
        }
        if self.prefs.view == View::Spectrum {
            self.spectrum_row(ui);
        }
    }

    /// What the colours of the graded picture stand for, in the header of
    /// the screen after its caption: so it is in a PNG of the screen too.
    fn graded_legend(&self, ui: &mut egui::Ui, outer: egui::Rect, caption: &str) {
        const BAR: egui::Vec2 = egui::vec2(72.0, 8.0);
        const STEPS: usize = 24;

        let font = egui::FontId::proportional(12.0);
        let painter = ui.painter();
        let width = |text: &str| {
            painter
                .layout_no_wrap(text.to_owned(), font.clone(), IDLE_COLOR)
                .size()
                .x
        };
        // The caption begins at the left edge of the graticule, 18 from
        // that of the screen.
        let mut x = outer.left() + 18.0 + width(caption) + 16.0;
        let top = outer.top() + 5.0;
        let start = x;
        x = painter
            .text(
                egui::pos2(x, top),
                egui::Align2::LEFT_TOP,
                "1",
                font.clone(),
                IDLE_COLOR,
            )
            .right()
            + 5.0;
        let step = BAR.x / STEPS as f32;
        for idx in 0..STEPS {
            painter.rect_filled(
                egui::Rect::from_min_size(
                    egui::pos2(x + idx as f32 * step, top + 4.0),
                    egui::vec2(step + 0.5, BAR.y),
                ),
                0.0,
                retain::grade(self.prefs.retain_palette, idx as f32 / (STEPS - 1) as f32),
            );
        }
        x += BAR.x + 5.0;
        let most = retain::graded_most(self.retained_most);
        let end = painter.text(
            egui::pos2(x, top),
            egui::Align2::LEFT_TOP,
            format!("{most:.0}"),
            font,
            IDLE_COLOR,
        );
        let rect = egui::Rect::from_min_max(egui::pos2(start, top), end.max);
        ui.interact(rect, ui.scope_id().with("graded"), egui::Sense::hover())
            .on_hover_text(
                "How many retained traces passed through each pixel, from one up to the \
                 maximum. The colour scale is logarithmic, so rare events stay visible next \
                 to frequent ones.",
            );
    }

    /// Says in the header of the screen, left of the state, at what rate
    /// the device samples, dim. In place of that, as a warning: that a
    /// channel is clipped, or that what is shown looks aliased.
    fn rate_badge(&self, ui: &mut egui::Ui, outer: egui::Rect, state: &str) {
        let Some(frame) = &self.frame else {
            return;
        };
        let sampling = frame.config.sampling;
        let rate = format_si(sampling.rate as f64, "Sa/s");
        let nyquist = format_si(sampling.rate as f64 / 2.0, "Hz");
        let times = sampling.oversampling as usize;
        let raw_rate = format_si(sampling.raw_rate() as f64, "Sa/s");
        let raw_nyquist = format_si(sampling.raw_rate() as f64 / 2.0, "Hz");
        let order = frame.config.order;
        // Whether the samples came through the filter of Hi-res.
        let filtered = frame.config.acquisition == Acquisition::HiRes && decimate::filters(times);
        let stopband = format!(
            "The Hi-res filter attenuates everything above {rate} by at least {:.0} dB. \
             Between {nyquist} and {rate} it attenuates less ({:.0} dB at {nyquist}), so \
             what gets through there aliases to a lower frequency. Content above \
             {raw_nyquist}, the device's Nyquist frequency, aliases before the filter.",
            decimate::cic_stopband_db(order),
            -20.0 * decimate::cic_response(order, times, 0.5 / times as f64).log10(),
        );
        // What a trace reads low by, and the hover that tells why.
        let enabled = |droop: &Droop| {
            (self.prefs.settings.channels.get(droop.channel - 1))
                .is_some_and(|channel| channel.enabled)
        };
        let droop = self.droop.filter(enabled).map(|droop| {
            let hz = format_si(droop.hz, "Hz");
            let of = match frame.config.acquisition {
                Acquisition::PeakDetect => "The Peak detect averaging",
                _ if filtered && frame.config.flat => "The Hi-res filter, even with Flat,",
                _ if filtered => "The Hi-res filter",
                _ => "The Hi-res averaging",
            };
            let flat = if frame.config.acquisition == Acquisition::HiRes && !frame.config.flat {
                " Enable Flat (next to Filter) to compensate up to a quarter of the sample rate."
            } else {
                ""
            };
            let told = format!(
                "{of} rolls off near Nyquist (half of {rate}, this time base's rate): \
                 CH{1} at {hz} is attenuated by {0:.1} dB, so its amplitude reads that much \
                 low. A faster time base samples faster.{flat}",
                droop.db, droop.channel
            );
            (droop, told)
        });
        let clipped: Vec<usize> = (0..NUM_CHANNELS)
            .filter(|idx| {
                self.clipped_lately[*idx] > 0 && self.prefs.settings.channels[*idx].enabled
            })
            .collect();
        let (text, color, hover) = if !clipped.is_empty() {
            let names: Vec<String> = clipped.iter().map(|idx| format!("CH{}", idx + 1)).collect();
            let limits: Vec<String> = clipped
                .iter()
                .map(|idx| {
                    let channel = &frame.config.scales[*idx];
                    let probe = self.prefs.settings.channels[*idx].probe.factor();
                    format!(
                        "CH{} ±{}",
                        idx + 1,
                        format_volts(channel.range() * probe).trim_start_matches('-')
                    )
                })
                .collect();
            (
                format!("{} clipped", names.join(", ")),
                ERROR_COLOR,
                format!(
                    "The signal exceeds the input range at this scale ({}). The trace and \
                     the measurements are clipped. Choose a larger V/div.",
                    limits.join(", ")
                ),
            )
        } else if self.aliased_lately > 0 {
            let aliased = format!(
                "Consecutive samples are barely correlated: the signal probably has content \
                 at or above {nyquist}, the Nyquist frequency of this time base ({rate}), \
                 which shows up as a false, lower frequency. A faster time base samples \
                 faster.{}",
                if filtered {
                    format!("\n\n{stopband}")
                } else {
                    " Hi-res filters out most of it.".to_owned()
                }
            );
            // A sine below half the rate looks so too, from a sixth of it
            // on: what it reads low by is told as well.
            match &droop {
                Some((droop, told)) => (
                    format!(
                        "Aliasing likely: Fs/2 {nyquist} · CH{} -{:.1} dB",
                        droop.channel, droop.db
                    ),
                    WARN_COLOR,
                    format!("{aliased}\n\nIf it is not aliasing: {told}"),
                ),
                None => (
                    format!("Aliasing likely: Fs/2 {nyquist}"),
                    WARN_COLOR,
                    aliased,
                ),
            }
        } else if let Some((droop, told)) = droop {
            (
                format!(
                    "CH{} {} reads {:.1} dB low",
                    droop.channel,
                    format_si(droop.hz, "Hz"),
                    droop.db
                ),
                WARN_COLOR,
                told,
            )
        } else {
            let made = match (times, frame.config.acquisition) {
                (1, _) => "Every ADC sample is shown.".to_owned(),
                (_, Acquisition::Sample) => {
                    format!("One of every {times} ADC samples (at {raw_rate}) is kept.")
                }
                (_, Acquisition::HiRes) if filtered => format!(
                    "The ADC runs at {raw_rate}; an order-{order} CIC filter decimates its \
                     samples {times}:1, giving about {:.0} bits of resolution when the \
                     signal is noise-limited.{}",
                    decimate::hi_res_bits(times),
                    if frame.config.flat {
                        " Flat compensates the filter's droop up to a quarter of the sample \
                         rate."
                    } else {
                        ""
                    }
                ),
                (_, Acquisition::HiRes) => {
                    format!("Each point averages {times} ADC samples taken at {raw_rate}.")
                }
                (_, Acquisition::PeakDetect) => format!(
                    "Each point averages {times} ADC samples taken at {raw_rate}; the band \
                     behind it spans their minimum and maximum."
                ),
            };
            let beyond = if filtered {
                stopband
            } else {
                format!(
                    "The analog bandwidth is about {}, with no anti-aliasing filter before \
                     the ADC: content above {nyquist} would alias to a lower frequency.",
                    format_si(BANDWIDTH_HZ, "Hz")
                )
            };
            let text = match frame.config.acquisition {
                Acquisition::HiRes if times > 1 => {
                    format!(
                        "Hi-res, ~{:.0} bit    {raw_rate} → {rate}",
                        decimate::hi_res_bits(times)
                    )
                }
                Acquisition::PeakDetect if times > 1 => {
                    format!("Peak detect    {raw_rate} → {rate}")
                }
                _ => rate.clone(),
            };
            (
                text,
                IDLE_COLOR,
                format!("This time base is sampled at {rate}. {made}\n\n{beyond}"),
            )
        };
        let font = egui::FontId::proportional(12.0);
        let painter = ui.painter();
        // Room for the widest of the states, so that this does not move
        // when the state goes from one to another.
        let state_width = [state, "OFFLINE", "STOP", "WAIT", "AUTO", "TRIG", "ROLL"]
            .into_iter()
            .map(|state| {
                painter
                    .layout_no_wrap(state.to_owned(), font.clone(), color)
                    .size()
                    .x
            })
            .fold(0.0, f32::max);
        // The state is at the right end of the header, 18 from the edge.
        let at = egui::pos2(outer.right() - 18.0 - state_width - 16.0, outer.top() + 5.0);
        let rect = painter.text(at, egui::Align2::RIGHT_TOP, text, font, color);
        ui.interact(rect, ui.scope_id().with("rate"), egui::Sense::hover())
            .on_hover_text(hover);
    }

    /// The wheel of the mouse over a screen: a step for each notch, up for
    /// closer. The time base, or with Shift the scale of a channel.
    fn turn_wheel(&mut self, ctx: &egui::Context) {
        let Some(turned) = self.turned.take().filter(|_| !self.auto.running()) else {
            self.wheel.away();
            return;
        };
        let steps = self.wheel.turn(Wheel::moved(ctx));
        if steps == 0 {
            return;
        }
        let shift = ctx.input(|input| input.modifiers.shift);
        match turned {
            Turned::Scale(channel) => self.step_scale(channel, steps),
            _ if shift => self.step_scale(self.scale_channel(), steps),
            Turned::TimeBase => self.step_time_base(steps),
            Turned::Zoom => {
                let scales = self.prefs.settings.zoom_scales();
                if let Some(at) = scales
                    .iter()
                    .position(|scale| *scale == self.prefs.zoom.time_scale)
                {
                    self.prefs.zoom.time_scale = scales[stepped(scales.len(), at, -steps)];
                }
            }
            Turned::Span => self.step_span(steps),
        }
    }

    /// The time base `by` steps faster than it is.
    fn step_time_base(&mut self, by: i32) {
        // In order, the fastest first.
        let scales: Vec<TimeScale> = TimeScale::all().collect();
        if let Some(at) = scales
            .iter()
            .position(|scale| *scale == self.prefs.settings.time_scale)
        {
            self.prefs.settings.time_scale = scales[stepped(scales.len(), at, -by)];
        }
    }

    /// The scale of a channel, 1-based, `by` steps smaller than it is: the
    /// trace as much larger.
    fn step_scale(&mut self, channel: usize, by: i32) {
        let scale = &mut self.prefs.settings.channels[channel - 1].scale;
        if let Some(at) = Scale::ALL.iter().position(|of| of == scale) {
            *scale = Scale::ALL[stepped(Scale::ALL.len(), at, -by)];
        }
    }

    /// The channel whose scale the keys and the wheel with Shift are of:
    /// the one the trigger is of, which is on if any is, or channel 1
    /// where that is the math trace.
    fn scale_channel(&self) -> usize {
        match self.prefs.settings.trigger_channel() {
            MATH_CHANNEL => 1,
            channel => channel,
        }
    }

    /// The marker of the trigger level, which tells it in volts, or in the
    /// unit of the math trace. Samples that roll have none.
    fn trigger_marker(&self) -> Option<Marker> {
        let settings = &self.prefs.settings;
        let (zero, per_div) = settings.trigger_scale();
        (!settings.roll()).then(|| Marker {
            channel: settings.trigger_channel(),
            div: settings.trigger_level_div,
            told: format!(
                "Trigger {}",
                format_math(
                    (settings.trigger_level_div - zero) * per_div,
                    settings.trigger_unit()
                )
            ),
        })
    }

    /// Puts the trigger level halfway between the least and the most of
    /// what the trigger is of, as it is on the screen.
    fn trigger_at_half(&mut self) {
        let middle = match self.prefs.settings.trigger_channel() {
            MATH_CHANNEL => self.math_trace().and_then(|math| math.trace.middle()),
            channel => self.trace_of(channel).and_then(Trace::middle),
        };
        if let Some(middle) = middle {
            let limit = V_DIVS / 2.0;
            self.prefs.settings.trigger_level_div =
                ((middle * UNITS_PER_DIV).round() / UNITS_PER_DIV).clamp(-limit, limit);
        }
    }

    /// Whether there is a trigger level to put anywhere: not of samples
    /// that roll, nor while `Auto` finds one.
    fn can_trigger_at_half(&self) -> bool {
        !self.prefs.settings.roll() && !self.auto.running() && !self.traces.is_empty()
    }

    /// The part of the screen the zoom shows, larger.
    fn zoom_view(&mut self, ui: &mut egui::Ui, size: egui::Vec2, zoom: Zoom, offsets: &[Marker]) {
        let settings = &self.prefs.settings;
        // Divisions of the zoom from those of the screen and back.
        let ratio = zoom.half_width(settings.time_scale) / (H_DIVS / 2.0);
        let of_screen = |div: f32| (div - zoom.centre_div) / ratio;
        let math = self.math_of(&self.zoom_traces);
        let mut caption = format!("Zoom    H {}/div", zoom.time_scale.label());
        if let Some(math) = &math {
            caption += &format!("    M {}/div", format_math(math.per_div, math.unit));
        }
        // Its markers are those of the screen again: other ids.
        let info = ScreenInfo {
            traces: &self.zoom_traces,
            math: math.as_ref().map(|math| &math.trace),
            h_divs: H_DIVS as usize,
            offsets,
            trigger: self.trigger_marker(),
            time_div: (!settings.roll()).then(|| of_screen(settings.time_offset_div)),
            zoom: None,
            cursors_time: self
                .prefs
                .cursors_time_on
                .then(|| self.prefs.cursors_time.map(of_screen)),
            cursors_level: self
                .prefs
                .cursors_level_on
                .then_some(self.prefs.cursors_level),
            smooth: self.prefs.smooth,
            retained: None,
            retained_alone: false,
            histogram: None,
            histogram_log: false,
            stale: !self.connected(),
            caption: &caption,
            state: "",
            state_color: IDLE_COLOR,
        };
        let mut action = ui.push_id("zoom", |ui| screen::show(ui, size, &info)).inner;
        if let Some(mark) = action.trigger_mark.take() {
            ui.painter().add(mark);
        }
        let unit = math.as_ref().map(|math| (math.per_div, math.unit));
        self.screen_action(action, Turned::Zoom, unit, |div| {
            zoom.centre_div + div * ratio
        });
    }

    /// How the samples of a channel, 1 or 2, become volts.
    fn volts_of(&self, channel: usize) -> Volts {
        let settings = &self.prefs.settings.channels[channel - 1];
        Volts {
            offset_div: settings.offset_div,
            per_div: settings.volts_per_div(),
        }
    }

    /// The colour of a trace as it is drawn: dim with no device, which
    /// the capture on the screen is then not of any more.
    fn live(&self, color: Color32) -> Color32 {
        if self.connected() {
            color
        } else {
            screen::stale(color)
        }
    }

    fn trace_of(&self, channel: usize) -> Option<&Trace> {
        self.traces.iter().find(|trace| trace.channel == channel)
    }

    /// The math trace, if it is on and both channels are captured.
    fn math_trace(&self) -> Option<Math> {
        self.math_of(&self.traces)
    }

    /// The math trace of these traces of the channels.
    fn math_of(&self, traces: &[Trace]) -> Option<Math> {
        let of = |channel: usize| traces.iter().find(|trace| trace.channel == channel);
        analysis::math(
            self.prefs.settings.math,
            [(of(1)?, self.volts_of(1)), (of(2)?, self.volts_of(2))],
        )
    }

    /// The zoom, if it is shown: in the time view, with a time base it can
    /// have. Where there is none for it, it keeps the one it had and is
    /// not shown.
    fn zoom_shown(&self) -> Option<Zoom> {
        (self.prefs.zoom_on
            && self.prefs.view == View::Time
            && self
                .prefs
                .settings
                .zoom_scales()
                .contains(&self.prefs.zoom.time_scale))
        .then_some(self.prefs.zoom)
    }

    /// The zoom keeps its place in time from the trigger point when the
    /// time base of the screen changes, and a time base it can have; and
    /// it stays on the screen.
    fn keep_zoom(&mut self) {
        let screen = self.prefs.settings.time_scale;
        if screen != self.zoom_of_scale {
            let offset = self.prefs.settings.time_offset_div;
            let secs = (self.prefs.zoom.centre_div - offset) as f64 * self.zoom_of_scale.secs();
            self.prefs.zoom.centre_div = (secs / screen.secs()) as f32 + offset;
            self.zoom_of_scale = screen;
        }
        // Of the time bases it can have, whatever it was set to.
        let scales = self.prefs.settings.zoom_scales();
        if let (Some(fastest), Some(slowest)) = (scales.first(), scales.last()) {
            let index = self.prefs.zoom.time_scale.index();
            let index = index.clamp(fastest.index(), slowest.index());
            self.prefs.zoom.time_scale = TimeScale::from_index(index).unwrap_or(*slowest);
        }
        let limit = (H_DIVS / 2.0 - self.prefs.zoom.half_width(screen)).max(0.0);
        self.prefs.zoom.centre_div = self.prefs.zoom.centre_div.clamp(-limit, limit);
    }

    /// What was dragged on a screen, in divisions of the screen: `to_screen`
    /// makes those of the zoom so. The sync that follows every frame sends
    /// it to the worker. `math` is what a division of the math trace is,
    /// if it is shown.
    fn screen_action(
        &mut self,
        action: ScreenAction,
        time_base: Turned,
        math: Option<(f32, &'static str)>,
        to_screen: impl Fn(f32) -> f32,
    ) {
        // Under the pointer: the time from the trigger point, from the
        // right edge of samples that roll, which have none; and what each
        // trace would be at there.
        if let Some([x, y]) = action.pointer {
            let settings = &self.prefs.settings;
            let from = if settings.roll() {
                H_DIVS / 2.0
            } else {
                settings.time_offset_div
            };
            let time = (to_screen(x) - from) as f64 * settings.time_scale.secs();
            self.pointed
                .push((IDLE_COLOR, format!("t {}", format_si(time, "s"))));
            for channel in settings.enabled_channels() {
                let of = &settings.channels[channel - 1];
                let volts = (y - of.offset_div) * of.volts_per_div();
                self.pointed.push((
                    screen::color_of(channel),
                    format!("CH{channel} {}", format_volts(volts)),
                ));
            }
            if let Some((per_div, unit)) = math {
                self.pointed.push((
                    screen::MATH_COLOR,
                    format!("M {}", format_math(y * per_div, unit)),
                ));
            }
        }
        // The wheel is of the time base of the screen the pointer is over,
        // and of the scale of the channel whose marker it is over.
        match action.over {
            Some(Over::Screen) => self.turned = Some(time_base),
            Some(Over::Channel(channel)) => self.turned = Some(Turned::Scale(channel)),
            None => {}
        }
        if let Some((channel, div)) = action.channel_offset {
            self.prefs.settings.channels[channel - 1].offset_div = div;
        }
        if let Some(div) = action.trigger_level {
            self.prefs.settings.trigger_level_div = div;
        }
        if let Some(div) = action.time_div {
            self.prefs.settings.time_offset_div = to_screen(div).clamp(-H_DIVS / 2.0, H_DIVS / 2.0);
        }
        if let Some(div) = action.zoom_centre {
            self.prefs.zoom.centre_div = div;
        }
        if let Some((idx, div)) = action.cursor_time {
            self.prefs.cursors_time[idx] = to_screen(div);
        }
        if let Some((idx, div)) = action.cursor_level {
            self.prefs.cursors_level[idx] = div;
        }
    }

    /// Channel 2 over channel 1.
    fn xy_view(&mut self, ui: &mut egui::Ui, size: egui::Vec2, state: &str, state_color: Color32) {
        // What a sample can be reaches a little beyond the eight divisions
        // of the screen: ten take all of it.
        const DIVS: usize = 10;
        let mut lines = Vec::new();
        if let (Some(x), Some(y)) = (self.trace_of(1), self.trace_of(2)) {
            let (x, y) =
                if self.prefs.smooth && !x.curve.is_empty() && x.curve.len() == y.curve.len() {
                    (&x.curve, &y.curve)
                } else {
                    (&x.divs, &y.divs)
                };
            lines.push(GraphLine {
                color: self.live(CHANNEL_COLORS[1]),
                points: x
                    .iter()
                    .zip(y)
                    .map(|(x, y)| [x + DIVS as f32 / 2.0, y + V_DIVS / 2.0])
                    .collect(),
            });
        }
        let scale = |idx: usize| {
            let channel = &self.prefs.settings.channels[idx];
            format_scale(channel.scale, channel.probe)
        };
        let caption = format!("X CH1 {}/div    Y CH2 {}/div", scale(0), scale(1));
        let action = screen::show_graph(
            ui,
            size,
            &Graph {
                h_divs: DIVS,
                v_divs: V_DIVS as usize,
                square: true,
                axes: true,
                lines: &lines,
                mark: None,
                mark_label: None,
                x_labels: &[],
                x_lines: None,
                y_labels: &[],
                message: lines
                    .is_empty()
                    .then_some("XY takes a capture of both channels."),
                caption: &caption,
                state,
                state_color,
                levels_movable: false,
                markers: None,
                marked: [None; 2],
                cursors_level: None,
            },
        );
        // Under the pointer: what each channel would be at there.
        if let Some(pointer) = action.pointer {
            let centre = [DIVS as f32 / 2.0, V_DIVS / 2.0];
            for (idx, channel) in self.prefs.settings.channels.iter().enumerate() {
                let volts =
                    (pointer[idx] - centre[idx] - channel.offset_div) * channel.volts_per_div();
                self.pointed.push((
                    CHANNEL_COLORS[idx],
                    format!("CH{} {}", idx + 1, format_volts(volts)),
                ));
            }
        }
    }

    /// What is shown of the capture and how: the measurements, and what
    /// is of the drawing, or in the spectrum what it is computed of.
    fn shown_row(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.prefs.measures_on, "").on_hover_text(
                "Show or hide the measurements; hidden, they give their room to the screen. Key: M",
            );
            self.measure_menu(ui);
            ui.separator();

            if self.prefs.view == View::Spectrum {
                self.spectrum_choices(ui);
                return;
            }

            ui.checkbox(&mut self.prefs.smooth, "Smooth").on_hover_text(
                "At the fastest time bases samples are far apart. Draw a sin(x)/x \
                 interpolated curve through them instead of straight lines.",
            );
            if self.prefs.view != View::Time {
                return;
            }
            ui.separator();
            ui.label("Retain");
            egui::ComboBox::from_id_salt("retain")
                .selected_text(self.prefs.retain.label())
                .width(48.0)
                .show_ui(ui, |ui| {
                    for retain in Retain::ALL {
                        ui.selectable_value(&mut self.prefs.retain, retain, retain.label());
                    }
                })
                .response
                .on_hover_text(
                    "Persistence: keep previous traces on screen for this long (or \
                     forever), brighter where they overlap more often. Good for eye \
                     diagrams and catching rare glitches.",
                );
            if self.prefs.retain != Retain::Off
                && ui
                    .checkbox(&mut self.prefs.retain_graded, "Graded")
                    .on_hover_text(
                        "Colour the retained traces by how often they hit each point, from \
                         rare to most frequent, instead of the channel colours. The colour \
                         scale is chosen in the Settings window.",
                    )
                    .changed()
            {
                self.retained_changed = true;
            }
            ui.separator();
            ui.checkbox(&mut self.prefs.histogram_on, "Histogram")
                .on_hover_text(
                    "Distribution of voltage levels for each trace, shown as bars to the \
                     right of the screen and accumulated until Clear. Limited to the span \
                     between the time cursors when they are on. Key: H",
                );
            if self.prefs.histogram_on {
                ui.checkbox(&mut self.prefs.histogram_log, "Log")
                    .on_hover_text(
                        "Logarithmic bar length over five decades, so rare levels stay \
                         visible next to common ones.",
                    );
            }
            let clears = self.prefs.retain != Retain::Off || self.gathers();
            if clears {
                ui.separator();
                if ui
                    .button("Clear")
                    .on_hover_text("Reset the retained traces and the histogram.")
                    .clicked()
                {
                    self.clear_retained();
                    self.histogram.clear();
                }
            }
        });
    }

    /// What the spectrum is of and how it is computed.
    fn spectrum_choices(&mut self, ui: &mut egui::Ui) {
        // Of what there is. With one choice the caption of the graph
        // tells what it is of.
        let mut of: Vec<(usize, String)> = self
            .prefs
            .settings
            .enabled_channels()
            .into_iter()
            .map(|channel| (channel, format!("CH{channel}")))
            .collect();
        if self.prefs.settings.math_shown() {
            of.push((MATH_CHANNEL, "Math".to_owned()));
        }
        if of.len() > 1 {
            ui.label("Of");
            for (channel, name) in of {
                ui.selectable_value(&mut self.spectrum.channel, channel, name);
            }
            ui.separator();
        }
        ui.label("Points").on_hover_text(SPECTRUM_POINTS_HINT);
        egui::ComboBox::from_id_salt("spectrum_points")
            .width(56.0)
            .selected_text(self.prefs.spectrum_points.to_string())
            .show_ui(ui, |ui| {
                for points in SPECTRUM_POINTS {
                    ui.selectable_value(
                        &mut self.prefs.spectrum_points,
                        points,
                        points.to_string(),
                    );
                }
            })
            .response
            .on_hover_text(SPECTRUM_POINTS_HINT);
        self.span_choice(ui);
        ui.label("Average");
        egui::ComboBox::from_id_salt("spectrum_captures")
            .selected_text(spectrum_captures_label(self.spectrum.captures))
            .show_ui(ui, |ui| {
                for captures in SPECTRUM_CAPTURES {
                    ui.selectable_value(
                        &mut self.spectrum.captures,
                        captures,
                        spectrum_captures_label(captures),
                    );
                }
            })
            .response
            .on_hover_text(
                "Average the spectra of the last N captures. This smooths out noise \
                 and the spurious harmonics from edges that fall between samples.",
            );
    }

    /// The cursors, a row for each: whether they are shown and what they
    /// read. Of the time view and the spectrum.
    fn cursor_readout(&mut self, ui: &mut egui::Ui) {
        let name = |text: &str| RichText::new(text).color(screen::CURSOR_COLOR);

        let spectrum = self.prefs.view == View::Spectrum;
        ui.horizontal(|ui| {
            if spectrum {
                ui.checkbox(&mut self.prefs.cursors_time_on, name("Markers"))
                    .on_hover_text(
                        "Two draggable markers, initially on the highest peak and at twice \
                         its frequency. Each reads the frequency and level of the highest \
                         point within a few pixels of it, so it holds onto a nearby peak.",
                    );
                if self.prefs.cursors_time_on {
                    self.marker_readout(ui);
                }
            } else {
                ui.checkbox(&mut self.prefs.cursors_time_on, name("Time cursors"))
                    .on_hover_text(
                        "Two draggable vertical cursors. Times are relative to the trigger.",
                    );
            }
            if self.prefs.cursors_time_on && !spectrum {
                let secs_per_div = self.prefs.settings.time_scale.secs();
                let time =
                    |div: f32| (div - self.prefs.settings.time_offset_div) as f64 * secs_per_div;
                let [x1, x2] = self.prefs.cursors_time.map(time);
                ui.label(format!("X1 {}", format_si(x1, "s")));
                ui.separator();
                ui.label(format!("X2 {}", format_si(x2, "s")));
                ui.separator();
                let delta = x2 - x1;
                ui.label(format!("Δt {}", format_si(delta, "s")));
                ui.separator();
                if delta == 0.0 {
                    ui.weak("1/Δt —");
                } else {
                    ui.label(format!("1/Δt {}", format_si(1.0 / delta.abs(), "Hz")));
                }
            }
        });

        ui.horizontal(|ui| {
            if spectrum {
                ui.checkbox(&mut self.prefs.cursors_level_on, name("Level cursors"))
                    .on_hover_text(
                        "Two draggable horizontal cursors, read in the spectrum's unit.",
                    );
                let marks = &self.spectrum.marks;
                if self.prefs.cursors_level_on
                    && let Some([y1, y2]) = marks.levels
                {
                    ui.label(format!("Y1 {y1:.1} {}", marks.unit));
                    ui.separator();
                    ui.label(format!("Y2 {y2:.1} {}", marks.unit));
                    ui.separator();
                    ui.label(format!("ΔY {:.1} dB", y2 - y1));
                }
            } else {
                ui.checkbox(&mut self.prefs.cursors_level_on, name("Voltage cursors"))
                    .on_hover_text(
                        "Two draggable horizontal cursors, read in each channel's scale.",
                    );
            }
            if self.prefs.cursors_level_on && !spectrum {
                let [y1, y2] = self.prefs.cursors_level;
                for (idx, channel) in self.prefs.settings.channels.iter().enumerate() {
                    if !channel.enabled {
                        continue;
                    }
                    let volts_per_div = channel.volts_per_div();
                    let volts = |div: f32| (div - channel.offset_div) * volts_per_div;
                    ui.colored_label(
                        CHANNEL_COLORS[idx],
                        RichText::new(format!("CH{}", idx + 1)).strong(),
                    );
                    ui.label(format!("Y1 {}", format_volts(volts(y1))));
                    ui.separator();
                    ui.label(format!("Y2 {}", format_volts(volts(y2))));
                    ui.separator();
                    ui.label(format!("ΔV {}", format_volts((y2 - y1) * volts_per_div)));
                    ui.add_space(12.0);
                }
            }
        });
    }
}

impl Drop for App {
    /// What changed in the last moment is to be remembered, too.
    fn drop(&mut self) {
        if self.current != self.saved {
            self.current.save();
        }
    }
}

/// What the trigger level is of: the channel of the trigger, its position
/// and its volts to the division.
#[derive(Clone, Copy, PartialEq)]
struct TriggerOf {
    channel: usize,
    offset_div: f32,
    volts: f32,
}

/// What the traces of the zoom are of: the capture, by `App::captures`.
#[derive(Clone, PartialEq)]
struct ZoomOf {
    capture: u64,
    settings: Settings,
    zoom: Zoom,
}

/// What the retained traces are of: the settings they were captured at,
/// and how they were drawn.
#[derive(Clone, PartialEq)]
struct RetainedOf {
    settings: Settings,
    smooth: bool,
}

/// What the histogram is of: `window` as `App::histogram_window` has it.
#[derive(Clone, PartialEq)]
struct HistogramOf {
    settings: Settings,
    window: Option<[f32; 2]>,
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        // wgpu keeps the views and bind groups of a texture that is gone
        // in a list it only empties in `poll`, and nothing else calls
        // that: the texture of the retained traces goes at every change
        // of the settings, and what was of it stayed for good.
        if let Some(render) = frame.wgpu_render_state() {
            let _ = render.device.poll(eframe::wgpu::PollType::Poll);
        }
        self.handle_events();
        self.handle_remote(ui.ctx());
        self.handle_export(ui.ctx());
        self.shortcuts(ui.ctx());
        self.remember(ui.ctx());

        egui::Panel::top("toolbar").show(ui, |ui| {
            ui.add_space(4.0);
            self.toolbar(ui);
            ui.add_space(4.0);
        });
        egui::Panel::bottom("status").show(ui, |ui| {
            ui.add_space(2.0);
            self.status_bar(ui);
            ui.add_space(2.0);
        });
        egui::Panel::right("controls")
            .resizable(false)
            .exact_size(300.0)
            .show(ui, |ui| {
                // Not while Auto is setting them.
                ui.add_enabled_ui(!self.auto.running(), |ui| self.controls(ui));
            });
        egui::CentralPanel::default().show(ui, |ui| self.scope(ui));
        self.help_window(ui.ctx());
        self.settings_window(ui.ctx());
        self.preset_window(ui.ctx());

        self.keep_trigger_level();
        self.sync();
    }
}

// ------------------------------------------------------------------ helpers

/// The keys, as the window of `?` tells them: README has the same.
const KEYS: [(&str, &str); 13] = [
    ("Space", "Run or Stop"),
    ("S", "Single"),
    ("A", "Auto"),
    ("← →", "Slower or faster time base"),
    ("↑ ↓", "Smaller or larger V/div of the trigger channel"),
    ("1 2", "Toggle channel 1 or 2"),
    ("T", "Trigger level to 50 %"),
    ("Z", "Toggle zoom"),
    ("H", "Toggle histogram"),
    ("M", "Show or hide measurements"),
    ("Ctrl+S", "Save as CSV"),
    ("Ctrl+P", "Save as PNG"),
    ("? F1", "This help"),
];

/// What the mouse does on the screen.
const MOUSE: [(&str, &str); 7] = [
    (
        "Wheel",
        "Time base; zoom time base over the zoom; span over the spectrum",
    ),
    ("Shift+Wheel", "Scale (V/div) of the trigger channel"),
    ("Wheel on a channel marker", "Scale of that channel"),
    (
        "Drag a marker",
        "Channel position, trigger level, trigger point",
    ),
    ("Double-click a marker", "Centre it"),
    (
        "Drag a cursor",
        "Move it, on the main screen or in the zoom",
    ),
    (
        "Drag the zoomed part",
        "Move the zoom window; double-click to centre it",
    ),
];

/// What 0 dB of a unit is.
fn db_unit_hint(unit: DbUnit) -> &'static str {
    match unit {
        DbUnit::Dbv => "0 dBV = 1 V RMS.",
        DbUnit::Dbu => "0 dBu = 1 mW into 600 Ω = 775 mV RMS.",
        DbUnit::Dbm => "0 dBm = 1 mW into 50 Ω = 224 mV RMS.",
    }
}

fn section(
    ui: &mut egui::Ui,
    title: &str,
    color: Option<Color32>,
    open: bool,
    contents: impl FnOnce(&mut egui::Ui),
) {
    let mut text = RichText::new(title).strong();
    if let Some(color) = color {
        text = text.color(color);
    }
    egui::CollapsingHeader::new(text)
        .id_salt(title)
        .default_open(open)
        .show(ui, contents);
}

fn grid(ui: &mut egui::Ui, id: impl egui::AsIdSalt, contents: impl FnOnce(&mut egui::Ui)) {
    egui::Grid::new(id)
        .num_columns(2)
        .spacing([10.0, 6.0])
        .show(ui, contents);
}

/// A combo box with buttons to go to the previous and next value, for
/// settings that are a ladder of values.
fn stepper<T: PartialEq + Clone>(
    ui: &mut egui::Ui,
    id: impl egui::AsIdSalt,
    value: &mut T,
    options: impl Iterator<Item = T>,
    label: impl Fn(&T) -> String,
) {
    let options: Vec<T> = options.collect();
    let position = options.iter().position(|option| option == value);

    ui.horizontal(|ui| {
        let previous = position.and_then(|p| p.checked_sub(1));
        if ui
            .add_enabled(previous.is_some(), egui::Button::new("-"))
            .clicked()
        {
            *value = options[previous.unwrap()].clone();
        }

        egui::ComboBox::from_id_salt(id)
            .width(110.0)
            .selected_text(label(value))
            .show_ui(ui, |ui| {
                for option in &options {
                    ui.selectable_value(value, option.clone(), label(option));
                }
            });

        let next = position.map(|p| p + 1).filter(|&p| p < options.len());
        if ui
            .add_enabled(next.is_some(), egui::Button::new("+"))
            .clicked()
        {
            *value = options[next.unwrap()].clone();
        }
    });
}
