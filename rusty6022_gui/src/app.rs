use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, RichText};
use rusty6022_lib::Scale;
use rusty6022_lib::protocol::CAL_FREQUENCIES;

use crate::analysis::{self, Math, MathOp, Spectrum, SpectrumAverage, Volts};
use crate::decimate::{self, CIC_ORDERS};
use crate::device::{self, Acquire, AcquireMode, Command, Connected, DeviceHandle, Event, Frame};
use crate::export::{self, Saved};
use crate::generator::{
    ADC_NOISE, FREQUENCIES, Signal, Waveform, format_frequency, parse_frequency,
};
use crate::histogram::Histogram;
use crate::measure::{self, DbUnit, Measure};
use crate::retain::{self, Retain, Retained};
use crate::screen::{
    self, CHANNEL_COLORS, Graph, GraphLine, MATH_CHANNEL, Marker, ScreenAction, ScreenInfo, Trace,
    Zoom,
};
use crate::settings::{
    Acquisition, BANDWIDTH_HZ, Coupling, H_DIVS, NUM_CHANNELS, Probe, Settings, TimeScale,
    TriggerMode, TriggerSlope, UNITS_PER_DIV, V_DIVS, format_cal_frequency, format_scale,
    format_volts,
};
use crate::state::State;

const OK_COLOR: Color32 = Color32::from_rgb(0x4c, 0xc3, 0x6a);
const WARN_COLOR: Color32 = Color32::from_rgb(0xe0, 0xa0, 0x30);
const ERROR_COLOR: Color32 = Color32::from_rgb(0xe0, 0x5a, 0x4f);
const IDLE_COLOR: Color32 = Color32::from_rgb(0x90, 0x98, 0xa0);

/// How long the window gets to close by itself when the program is told to
/// end with a signal.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

/// What the scope screen shows of a capture.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum View {
    /// Volts over time.
    #[default]
    Time,
    /// Channel 2 over channel 1.
    Xy,
    /// Levels over frequency.
    Spectrum,
}

impl View {
    pub const ALL: [Self; 3] = [Self::Time, Self::Xy, Self::Spectrum];

    /// The name it is remembered by.
    pub fn name(self) -> &'static str {
        match self {
            Self::Time => "time",
            Self::Xy => "xy",
            Self::Spectrum => "spectrum",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|view| view.name() == name)
    }
}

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
        "Rusty6022 {VERSION}\n{} {}\nfirmware it brings 0x{:04X}\n",
        std::env::consts::OS,
        std::env::consts::ARCH,
        rusty6022_lib::firmware::VERSION,
    )
}

/// What a bug report is to tell: the versions and the device, if one is
/// connected.
fn info(device: Option<&Connected>) -> String {
    let device = match device {
        Some(device) => format!("{}, {}", device.name, device.details()),
        None => "no device connected".to_owned(),
    };
    format!("{}{device}\n", versions())
}

/// For how many captures after one that looked aliased, or was clipped,
/// the screen goes on saying so. Not every capture of such a signal looks
/// like it, and what the screen says is not to change with each.
const TOLD_CAPTURES: u8 = 16;

/// The time bases `Auto` looks for the period of the signal at, by the
/// seconds of a division: a block is 0.7 ms at the first, 20 ms at the
/// second and a second at the third. The fastest first, where nothing that
/// can be seen at all is aliased.
const AUTO_TIME_SCALES: [f64; 3] = [100e-9, 1e-3, 50e-3];

/// How often `Auto` tries another gain to find the scales.
const AUTO_SCALE_TRIES: u8 = 3;

/// How many divisions of the screen `Auto` lets a signal take.
const AUTO_SPAN_DIVS: f32 = 6.0;

/// A signal of less than this many divisions has no period to look for.
const AUTO_FLAT_DIVS: f32 = 0.5;

/// What `Auto` is at: it sets something, and goes on with the capture that
/// is made with it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum AutoStep {
    /// Finding the scale and the position of each channel, with so many
    /// tries left.
    Scales(u8),
    /// Finding the time base, at this one of `AUTO_TIME_SCALES`.
    Period(usize),
}

pub struct App {
    device: DeviceHandle,
    link: Link,
    /// What connecting is busy with, if it takes long.
    connecting: Option<&'static str>,

    settings: Settings,
    /// How many captures more are taken for aliased, and for clipped, each
    /// channel: see [`TOLD_CAPTURES`].
    aliased_lately: u8,
    clipped_lately: [u8; NUM_CHANNELS],

    /// Finding settings that show the signal.
    auto: Option<AutoStep>,
    /// What `Acquire` was before Auto made it `Sample` to find the scales,
    /// to have it so again.
    auto_acquisition: Option<Acquisition>,
    /// The channel of the trigger, its position and its volts to the
    /// division as of the last frame: see [`App::keep_trigger_level`].
    trigger_of: Option<(usize, f32, f32)>,

    mode: AcquireMode,
    sent_acquire: Option<Acquire>,
    /// What the channels of the virtual device were told to get.
    sent_signals: Option<[Signal; NUM_CHANNELS]>,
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
    readout_of: Option<(u64, Settings, MathOp)>,
    /// The same for the highest peak of the spectrum, and what the spectrum
    /// was of.
    peak_readout: measure::Readout,
    peak_readout_of: Option<(u64, Settings, PeakOf)>,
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
    /// Where the last file was saved: the next is offered to go there, too.
    export_dir: Option<PathBuf>,

    /// What is remembered for the next run, as it was last written, and
    /// when to write it again.
    saved: State,
    save_at: Option<Instant>,
    /// The same as it is now.
    current: State,

    /// Cursors on the scope screen, in divisions from its centre.
    cursors_time_on: bool,
    cursors_time: [f32; 2],
    cursors_level_on: bool,
    cursors_level: [f32; 2],
    /// What the row of a trace shows, in the order of `Measure::ALL`, and
    /// what its level in decibels is of.
    measures: Vec<Measure>,
    db_unit: DbUnit,
    /// Show a part of the screen larger, below it.
    zoom_on: bool,
    /// What it shows, kept also where there is no zoom.
    zoom: Zoom,
    /// The time base of the screen the zoom was last kept for: see
    /// [`App::keep_zoom`].
    zoom_of_scale: TimeScale,
    /// The traces of the zoom, and the capture, by `captures`, and the
    /// settings and zoom they are of.
    zoom_traces: Vec<Trace>,
    zoom_decoded: Option<(u64, Settings, Zoom)>,
    /// Draw a curve through the samples where they are far apart.
    smooth: bool,
    /// How long the traces of past captures stay on the screen.
    retain: Retain,
    /// The retained traces in colours for how often they pass a place, not
    /// in those of their channels.
    retain_graded: bool,
    retained: Retained,
    /// How often the place passed most was passed, for the legend of the
    /// graded picture: as of when the picture was made.
    retained_most: f32,
    /// What the retained traces are of: the settings they were captured at,
    /// and how they were drawn. Captures of anything else do not belong
    /// next to them.
    retained_of: Option<(Settings, bool, MathOp)>,
    /// The histogram of the levels, gathered of the captures at the
    /// settings, math and window it is of.
    histogram_on: bool,
    histogram_log: bool,
    histogram: Histogram,
    histogram_of: Option<(Settings, MathOp, Option<[f32; 2]>)>,
    /// The retained traces as the screen draws them, and whether they
    /// changed since that was made.
    retained_texture: Option<egui::TextureHandle>,
    retained_changed: bool,
    view: View,
    math: MathOp,
    /// The channel the spectrum is of, or `MATH_CHANNEL`.
    spectrum_of: usize,
    /// Of how many captures the spectrum shown is the mean: 1 for the last
    /// one alone.
    spectrum_captures: usize,
    /// Of how many samples each of the spectra is that a capture is cut
    /// into for the mean of them: see [`analysis::spectrum_of_pieces`].
    spectrum_points: usize,
    /// Up to what frequency the spectrum is shown, in Hz, if not up to half
    /// the sample rate. Kept as chosen when that is not below half the
    /// rate, for when it is again.
    spectrum_span: Option<u32>,
    /// What the samples of the spectrum are weighted with.
    spectrum_window: analysis::Window,
    /// Decibels to the division of the spectrum, and the level at its top
    /// in the unit of `db_unit` if it is set, not found to fit the scale
    /// of the trace.
    spectrum_db_per_div: f32,
    spectrum_ref: Option<f32>,
    /// The level at the top of the spectrum as it was drawn last, and as
    /// it was when the levels began to be dragged.
    spectrum_top: f32,
    spectrum_drag_from: Option<f32>,
    /// The markers of the spectrum, in Hz, and its cursors of levels, in
    /// its unit: where they were put, once they were shown.
    spectrum_markers: Option<[f64; 2]>,
    spectrum_levels: Option<[f32; 2]>,
    /// What the markers and the cursors of levels read, for the rows of
    /// the cursors.
    spectrum_marks: SpectrumMarks,
    spectrum_average: SpectrumAverage,
    /// The spectrum of the last capture alone, and what it was made of:
    /// the capture, by `captures`, the settings its traces were decoded
    /// with, the channel, the math trace and the samples to the piece. It
    /// is made once, not every time the window is drawn.
    spectrum_last: Option<(SpectrumOf, Option<Spectrum>)>,
    /// The capture the last spectrum in the mean is of, by `captures`, and
    /// what it was made of: the channel, its volts to the division, and the
    /// math trace if it was that.
    spectrum_averaged: Option<(u64, (usize, u32, MathOp, analysis::Window))>,
    /// How many captures have come.
    captures: u64,

    rate_since: Instant,
    rate_count: u32,
    rate: f32,
}

impl App {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        state: State,
        start: Start,
        virtual_device: bool,
    ) -> Self {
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
            link: Link::Disconnected,
            connecting: None,
            settings: state.settings,
            aliased_lately: 0,
            clipped_lately: [0; NUM_CHANNELS],
            auto: None,
            auto_acquisition: None,
            trigger_of: None,
            mode: AcquireMode::Stop,
            sent_acquire: None,
            sent_signals: None,
            waiting: false,
            triggered: false,
            frame: None,
            decoded: None,
            traces: Vec::new(),
            readout: measure::Readout::default(),
            readout_of: None,
            peak_readout: measure::Readout::default(),
            peak_readout_of: None,
            cursors_time_on: state.cursors_time_on,
            cursors_time: state.cursors_time,
            cursors_level_on: state.cursors_level_on,
            cursors_level: state.cursors_level,
            measures: state.measures,
            db_unit: state.db_unit,
            zoom_on: state.zoom_on,
            zoom: state.zoom,
            zoom_of_scale: saved_scale,
            zoom_traces: Vec::new(),
            zoom_decoded: None,
            smooth: state.smooth,
            retain: state.retain,
            retain_graded: state.retain_graded,
            retained: Retained::default(),
            retained_most: 0.0,
            retained_of: None,
            histogram_on: state.histogram,
            histogram_log: state.histogram_log,
            histogram: Histogram::default(),
            histogram_of: None,
            retained_texture: None,
            retained_changed: false,
            view: state.view,
            math: state.math,
            spectrum_of: 1,
            spectrum_captures: 1,
            spectrum_points: state.spectrum_points,
            spectrum_span: state.spectrum_span,
            spectrum_window: state.spectrum_window,
            spectrum_db_per_div: state.spectrum_db_per_div,
            spectrum_ref: state.spectrum_ref,
            spectrum_top: 0.0,
            spectrum_drag_from: None,
            spectrum_markers: state.spectrum_markers,
            spectrum_levels: state.spectrum_levels,
            spectrum_marks: SpectrumMarks::default(),
            spectrum_average: SpectrumAverage::default(),
            spectrum_averaged: None,
            spectrum_last: None,
            captures: 0,
            error: None,
            notice: None,
            screen_rect: None,
            shots: channel(),
            saves: channel(),
            saving: false,
            export_dir: state.export_dir,
            rate_since: Instant::now(),
            rate_count: 0,
            rate: 0.0,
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
        // What its channels get, before it is there.
        self.sync_signals();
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
        if self.sent_signals != Some(self.settings.signals) {
            self.device.send(Command::Signals(self.settings.signals));
            self.sent_signals = Some(self.settings.signals);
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
        match self.retain {
            Retain::Off => false,
            Retain::Forever => true,
            Retain::Secs1 | Retain::Secs5 => self.view == View::Time,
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
            && (frame.config.sampling != self.settings.sampling()
                || frame.config.roll != self.settings.roll())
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
            self.traces = screen::decode(&frame, &self.settings);
            self.decoded = Some(self.settings.clone());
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
                self.smooth,
                self.retain,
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
        let made_with_these = frame.config == self.settings.config();
        self.frame = Some(frame);
        if made_with_these {
            self.auto_step();
        }
    }

    /// The trigger level is a place on the screen, and what it means is
    /// volts of its channel: when that channel is moved or scaled, the
    /// level goes along, as far as the screen reaches.
    fn keep_trigger_level(&mut self) {
        let source = self.settings.trigger_channel();
        let channel = &self.settings.channels[source - 1];
        let now = (source, channel.offset_div, channel.scale.volts());
        if let Some(was) = self.trigger_of
            && was.0 == source
            && (was.1 != now.1 || was.2 != now.2)
        {
            let volts = (self.settings.trigger_level_div - was.1) * was.2;
            let limit = V_DIVS / 2.0;
            let level = now.1 + volts / now.2;
            self.settings.trigger_level_div =
                ((level * UNITS_PER_DIV).round() / UNITS_PER_DIV).clamp(-limit, limit);
        }
        self.trigger_of = Some(now);
    }

    /// Sends whatever changed in the UI to the worker.
    fn sync(&mut self) {
        self.sync_signals();
        if !self.connected() {
            return;
        }
        if self.settings.enabled_channels().is_empty() {
            self.mode = AcquireMode::Stop;
        }
        // With the trigger mode Single, Run ends with the first trigger.
        let single = self.settings.trigger_mode == TriggerMode::Single && !self.settings.roll();
        let acquire = Acquire {
            mode: match self.mode {
                AcquireMode::Run if single => AcquireMode::Single,
                mode => mode,
            },
            config: self.settings.config(),
        };
        if self.sent_acquire.as_ref() != Some(&acquire) {
            self.device.acquire(acquire.clone());
            self.sent_acquire = Some(acquire);
        }
    }

    // ---------------------------------------------------------------- Auto

    /// Starts to find settings that show the signal: scales first, with
    /// the gain that takes the most, then the time base.
    fn auto_set(&mut self) {
        for channel in &mut self.settings.channels {
            channel.scale = Scale::V1;
            channel.offset_div = 0.0;
        }
        self.settings.time_scale = TimeScale::MS1;
        self.settings.time_offset_div = 0.0;
        self.settings.trigger_mode = TriggerMode::Auto;
        self.settings.trigger_slope = TriggerSlope::Rising;
        self.settings.trigger_source = self.settings.trigger_channel();
        self.settings.trigger_level_div = 0.0;
        // The scales are to take all of the signal, what the mean of
        // Hi-res evens out too: of a stream of bits far faster than the
        // samples that is next to all of it.
        self.auto_acquisition
            .get_or_insert(self.settings.acquisition);
        self.settings.acquisition = Acquisition::Sample;
        self.mode = AcquireMode::Run;
        self.auto = Some(AutoStep::Scales(AUTO_SCALE_TRIES));
    }

    /// Ends it wherever it is, with what it changed for its own use as it
    /// was.
    fn end_auto(&mut self) {
        self.auto = None;
        if let Some(acquisition) = self.auto_acquisition.take() {
            self.settings.acquisition = acquisition;
        }
    }

    /// Goes on with it, with a capture made at the settings there are.
    fn auto_step(&mut self) {
        let (Some(step), Some(frame)) = (self.auto, &self.frame) else {
            return;
        };
        match step {
            AutoStep::Scales(tries) => {
                let mut other_gain = false;
                for (channel, volts) in &frame.channels {
                    let settings = &mut self.settings.channels[channel - 1];
                    let (scale, offset_div) = auto_scale(volts);
                    other_gain |= scale.gain() != settings.scale.gain();
                    settings.scale = scale;
                    settings.offset_div = offset_div;
                }
                // At another gain the samples are finer, or no longer
                // clipped: what was found is found again of those.
                self.auto = Some(if other_gain && tries > 0 {
                    AutoStep::Scales(tries - 1)
                } else {
                    self.settings.time_scale = TimeScale::at_least(AUTO_TIME_SCALES[0]);
                    if let Some(acquisition) = self.auto_acquisition.take() {
                        self.settings.acquisition = acquisition;
                    }
                    AutoStep::Period(0)
                });
            }
            AutoStep::Period(at) => {
                // Of the trigger channel if it has a signal, of the other
                // one if only that has.
                let source = self.settings.trigger_channel();
                let cycles = [source, NUM_CHANNELS + 1 - source]
                    .into_iter()
                    .filter_map(|channel| {
                        let trace = self.traces.iter().find(|trace| trace.channel == channel)?;
                        let (min, max, _) = trace.min_max_mean()?;
                        (max - min >= AUTO_FLAT_DIVS).then_some(())?;
                        Some((channel, measure::cycles(&trace.whole)?))
                    })
                    .next();
                let rate = frame.config.sampling.rate as f64;
                match cycles {
                    Some((channel, cycles)) => {
                        // Two and a half periods on the screen, or more.
                        let period = cycles.period as f64 / rate;
                        self.settings.time_scale =
                            TimeScale::at_least(period * 2.5 / H_DIVS as f64);
                        self.settings.trigger_source = channel;
                        // The middle of the signal is the middle of the
                        // screen by now.
                        self.settings.trigger_level_div = 0.0;
                        self.trigger_of = None;
                        self.auto = None;
                    }
                    None if at + 1 < AUTO_TIME_SCALES.len() => {
                        self.settings.time_scale = TimeScale::at_least(AUTO_TIME_SCALES[at + 1]);
                        self.auto = Some(AutoStep::Period(at + 1));
                    }
                    None => {
                        self.settings.time_scale = TimeScale::MS1;
                        self.auto = None;
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------------ UI

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            match &self.link {
                Link::Disconnected => {
                    if ui
                        .button("Connect")
                        .on_hover_text("To the device on USB.")
                        .clicked()
                    {
                        self.connect(false);
                    }
                    if ui
                        .button("Virtual")
                        .on_hover_text(
                            "To a device made in the program, of signals made in it, chosen \
                             under Signal.",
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
                    .on_hover_text("Space")
                    .clicked()
                {
                    self.toggle_run();
                }
                if ui
                    .add_enabled(self.can_single(), egui::Button::new("Single"))
                    .on_hover_text("One capture, then stop. S")
                    .clicked()
                {
                    self.single();
                }
                if ui
                    .button("Auto")
                    .on_hover_text(
                        "Finds scales, positions, a time base and a trigger level that \
                         show the signal. A",
                    )
                    .clicked()
                {
                    self.auto_set();
                }
            });
            if self.auto.is_some() {
                ui.spinner();
                ui.label("Finding settings…");
            }

            ui.separator();
            ui.add_enabled_ui(self.can_export(), |ui| {
                if ui
                    .button("CSV")
                    .on_hover_text(
                        "Saves the samples on the screen: the time from the trigger \
                         point and the volts of each channel. Ctrl+S",
                    )
                    .clicked()
                {
                    self.export_csv(ui.ctx());
                }
                if ui
                    .button("PNG")
                    .on_hover_text("Saves a picture of the screen. Ctrl+P")
                    .clicked()
                {
                    self.export_png(ui.ctx());
                }
            });

            if self.mode == AcquireMode::Run {
                ui.separator();
                ui.label(format!("{:.1} captures/s", self.rate));
            }
        });
    }

    /// Whether Run, Single and Auto are to be had.
    fn can_acquire(&self) -> bool {
        self.connected() && self.auto.is_none() && !self.settings.enabled_channels().is_empty()
    }

    fn can_single(&self) -> bool {
        self.can_acquire() && self.mode != AcquireMode::Run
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
        let text = export::csv(&self.traces, &self.settings, math.as_ref());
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
            cursors_time_on: self.cursors_time_on,
            cursors_time: self.cursors_time,
            cursors_level_on: self.cursors_level_on,
            cursors_level: self.cursors_level,
            measures: self.measures.clone(),
            db_unit: self.db_unit,
            zoom_on: self.zoom_on,
            zoom: self.zoom,
            smooth: self.smooth,
            export_dir: self.export_dir.clone(),
            retain: self.retain,
            retain_graded: self.retain_graded,
            histogram: self.histogram_on,
            histogram_log: self.histogram_log,
            view: self.view,
            math: self.math,
            spectrum_points: self.spectrum_points,
            spectrum_span: self.spectrum_span,
            spectrum_window: self.spectrum_window,
            spectrum_db_per_div: self.spectrum_db_per_div,
            spectrum_ref: self.spectrum_ref,
            spectrum_markers: self.spectrum_markers,
            spectrum_levels: self.spectrum_levels,
            // Not what Auto is trying.
            settings: if self.auto.is_some() {
                self.saved.settings.clone()
            } else {
                self.settings.clone()
            },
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

        if pressed(command, egui::Key::S) && self.can_export() {
            self.export_csv(ctx);
        }
        if pressed(command, egui::Key::P) && self.can_export() {
            self.export_png(ctx);
        }
        if pressed(plain, egui::Key::Space) && self.can_acquire() {
            self.toggle_run();
        }
        if pressed(plain, egui::Key::S) && self.can_single() {
            self.single();
        }
        if pressed(plain, egui::Key::A) && self.can_acquire() {
            self.auto_set();
        }
        if self.auto.is_some() {
            return;
        }

        // The time bases are in order, the fastest first.
        let scales: Vec<TimeScale> = TimeScale::all().collect();
        if let Some(at) = scales.iter().position(|s| *s == self.settings.time_scale) {
            if pressed(plain, egui::Key::ArrowRight) && at > 0 {
                self.settings.time_scale = scales[at - 1];
            }
            if pressed(plain, egui::Key::ArrowLeft) && at + 1 < scales.len() {
                self.settings.time_scale = scales[at + 1];
            }
        }
        if pressed(plain, egui::Key::H) {
            self.histogram_on = !self.histogram_on;
            if self.histogram_on {
                self.view = View::Time;
            }
        }
        if pressed(plain, egui::Key::Z) {
            self.zoom_on = !self.zoom_on;
            if self.zoom_on {
                self.view = View::Time;
            }
        }
        for (key, channel) in [egui::Key::Num1, egui::Key::Num2].into_iter().zip(0..) {
            if pressed(plain, key) {
                let enabled = &mut self.settings.channels[channel].enabled;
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
            }
        });
    }

    /// What state the program is in and what to do about it.
    fn state_hint(&self, ui: &mut egui::Ui) {
        if !self.connected() {
            ui.weak("Connect a Hantek 6022BE or 6022BL over USB and press Connect");
            return;
        }
        if self.mode == AcquireMode::Stop {
            ui.label(RichText::new("Stopped.").strong().color(WARN_COLOR));
            ui.weak("Press Run to capture.");
        } else if self.settings.roll() {
            ui.weak(
                "Running. At this time base the samples are shown as they come, without a \
                 trigger.",
            );
        } else if self.waiting {
            ui.weak("Running. Waiting for the signal to pass the trigger level.");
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
            self.export_dir.clone(),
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
                    self.export_dir = path.parent().map(PathBuf::from);
                }
                Ok(None) => {}
                Err(message) => self.error = Some(format!("not saved: {message}")),
            }
        }
    }

    fn controls(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().show(ui, |ui| {
            for idx in 0..NUM_CHANNELS {
                self.channel_controls(ui, idx);
            }
            self.horizontal_controls(ui);
            self.trigger_controls(ui);
            self.test_signal_controls(ui);
            if self.virtual_connected() {
                self.signal_controls(ui);
            }
            self.device_controls(ui);
        });
    }

    /// The square on the calibration output of the device.
    fn test_signal_controls(&mut self, ui: &mut egui::Ui) {
        let settings = &mut self.settings;
        section(ui, "Test signal", None, true, |ui| {
            grid(ui, "test_signal", |ui| {
                ui.label("Frequency").on_hover_text(
                    "Of the square on the calibration output of the device, of about 2 V.",
                );
                stepper(
                    ui,
                    "cal_frequency",
                    &mut settings.cal_frequency,
                    CAL_FREQUENCIES.into_iter(),
                    |hz| format_cal_frequency(*hz),
                );
                ui.end_row();
            });
        });
    }

    /// What the channels of the virtual device get.
    fn signal_controls(&mut self, ui: &mut egui::Ui) {
        let signals = &mut self.settings.signals;
        section(ui, "Signal", None, true, |ui| {
            for (idx, signal) in signals.iter_mut().enumerate() {
                ui.colored_label(CHANNEL_COLORS[idx], format!("Channel {}", idx + 1));
                grid(ui, ("signal", idx), |ui| {
                    ui.label("Waveform");
                    egui::ComboBox::from_id_salt(("waveform", idx))
                        .selected_text(signal.waveform.label())
                        .show_ui(ui, |ui| {
                            for waveform in Waveform::ALL {
                                ui.selectable_value(
                                    &mut signal.waveform,
                                    waveform,
                                    waveform.label(),
                                )
                                .on_hover_text(waveform.hint());
                            }
                        })
                        .response
                        .on_hover_text(signal.waveform.hint());
                    ui.end_row();
                    if signal.waveform.shaped() {
                        ui.label("Frequency");
                        let speed = signal.frequency * 0.005;
                        ui.add(
                            egui::DragValue::new(&mut signal.frequency)
                                .range(FREQUENCIES)
                                .speed(speed)
                                .custom_formatter(|hz, _| format_frequency(hz))
                                .custom_parser(parse_frequency),
                        );
                        ui.end_row();
                        ui.label("Amplitude")
                            .on_hover_text("From the lowest to the highest.");
                        ui.add(
                            egui::DragValue::new(&mut signal.amplitude)
                                .range(0.0..=100.0)
                                .speed(0.01)
                                .suffix(" V"),
                        );
                        ui.end_row();
                        ui.label("Offset");
                        ui.add(
                            egui::DragValue::new(&mut signal.offset)
                                .range(-100.0..=100.0)
                                .speed(0.01)
                                .suffix(" V"),
                        );
                        ui.end_row();
                    }
                    if signal.waveform == Waveform::Sine {
                        ui.label("THD").on_hover_text(
                            "The harmonics 2 and 3, as much of each, that make a THD of so \
                             many percent.",
                        );
                        ui.add(
                            egui::DragValue::new(&mut signal.thd)
                                .range(0.0..=100.0)
                                .speed(0.01)
                                .suffix(" %"),
                        );
                        ui.end_row();
                    }
                    if signal.waveform != Waveform::Off {
                        ui.label("Noise").on_hover_text(format!(
                            "Of the ADC, RMS, in its steps: about {ADC_NOISE} on the device."
                        ));
                        ui.add(
                            egui::DragValue::new(&mut signal.noise)
                                .range(0.0..=50.0)
                                .speed(0.01)
                                .suffix(" steps"),
                        );
                        ui.end_row();
                    }
                });
            }
        });
    }

    /// What the device can not tell of itself, and what the program and the
    /// device are, for a bug report.
    fn device_controls(&mut self, ui: &mut egui::Ui) {
        let settings = &mut self.settings;
        let connected = match &self.link {
            Link::Connected(connected) => Some(connected),
            _ => None,
        };
        section(ui, "Device", None, false, |ui| {
            ui.label(format!("Rusty6022 {VERSION}"));
            if let Some(connected) = connected {
                ui.label(format!("{}, {}", connected.name, connected.details()));
            }
            if ui
                .button("Copy info")
                .on_hover_text(
                    "Copies the versions of the program and the firmware, the system and the \
                     device, for a bug report.",
                )
                .clicked()
            {
                ui.ctx().copy_text(info(connected));
            }
            ui.checkbox(&mut settings.ac_mod, "Modified for AC coupling")
                .on_hover_text(
                    "A device as it is sold is DC coupled only. One that has the capacitors \
                     and relays of the AC modification put in can be switched: this lets the \
                     coupling of the channels be chosen. On a device without them it does \
                     nothing.",
                );
        });
    }

    fn channel_controls(&mut self, ui: &mut egui::Ui, idx: usize) {
        let color = CHANNEL_COLORS[idx];
        let ac_mod = self.settings.ac_mod;
        let channel = &mut self.settings.channels[idx];
        // The scale is told with the probe in it.
        let probe = channel.probe;
        section(
            ui,
            &format!("Channel {}", idx + 1),
            Some(color),
            true,
            |ui| {
                ui.checkbox(&mut channel.enabled, "Enabled");
                ui.add_enabled_ui(channel.enabled, |ui| {
                    grid(ui, ("channel", idx), |ui| {
                        ui.label("Scale");
                        stepper(
                            ui,
                            ("scale", idx),
                            &mut channel.scale,
                            Scale::ALL.into_iter(),
                            |v| format!("{}/div", format_scale(*v, probe)),
                        );
                        ui.end_row();

                        ui.label("Position");
                        ui.add(
                            egui::Slider::new(
                                &mut channel.offset_div,
                                -V_DIVS / 2.0..=V_DIVS / 2.0,
                            )
                            .step_by(1.0 / UNITS_PER_DIV as f64)
                            .fixed_decimals(2)
                            .suffix(" div"),
                        );
                        ui.end_row();

                        if ac_mod {
                            ui.label("Coupling");
                            ui.horizontal(|ui| {
                                for option in Coupling::ALL {
                                    ui.selectable_value(
                                        &mut channel.coupling,
                                        option,
                                        option.label(),
                                    );
                                }
                            });
                            ui.end_row();
                        }

                        ui.label("Probe");
                        ui.horizontal(|ui| {
                            for option in Probe::ALL {
                                ui.selectable_value(&mut channel.probe, option, option.label());
                            }
                        });
                        ui.end_row();
                    });
                });
            },
        );
    }

    fn horizontal_controls(&mut self, ui: &mut egui::Ui) {
        let settings = &mut self.settings;
        let (zoom_on, zoom) = (&mut self.zoom_on, &mut self.zoom);
        let view = &mut self.view;
        section(ui, "Horizontal", None, true, |ui| {
            grid(ui, "horizontal", |ui| {
                ui.label("Time base");
                stepper(
                    ui,
                    "time_scale",
                    &mut settings.time_scale,
                    TimeScale::all(),
                    |v| format!("{}/div", v.label()),
                );
                ui.end_row();

                ui.label("Position");
                ui.add(
                    egui::Slider::new(&mut settings.time_offset_div, -H_DIVS / 2.0..=H_DIVS / 2.0)
                        .step_by(1.0 / UNITS_PER_DIV as f64)
                        .fixed_decimals(2)
                        .suffix(" div"),
                );
                ui.end_row();

                ui.label("Zoom").on_hover_text(ZOOM_HINT);
                let faster: Vec<TimeScale> = TimeScale::all()
                    .take_while(|scale| *scale != settings.time_scale)
                    .collect();
                ui.add_enabled_ui(!faster.is_empty(), |ui| {
                    ui.horizontal(|ui| {
                        if ui.checkbox(zoom_on, "").on_hover_text(ZOOM_HINT).changed() && *zoom_on {
                            *view = View::Time;
                        }
                        ui.add_enabled_ui(*zoom_on, |ui| {
                            stepper(
                                ui,
                                "zoom_scale",
                                &mut zoom.time_scale,
                                faster.into_iter(),
                                |v| format!("{}/div", v.label()),
                            );
                        });
                    });
                })
                .response
                .on_disabled_hover_text("There is no time base faster than that of the screen.");
                ui.end_row();

                ui.label("Acquire").on_hover_text(ACQUIRE_HINT);
                egui::ComboBox::from_id_salt("acquisition")
                    .selected_text(settings.acquisition.label())
                    .show_ui(ui, |ui| {
                        for acquisition in Acquisition::ALL {
                            ui.selectable_value(
                                &mut settings.acquisition,
                                acquisition,
                                acquisition.label(),
                            );
                        }
                    })
                    .response
                    .on_hover_text(ACQUIRE_HINT);
                ui.end_row();

                ui.label("Filter").on_hover_text(FILTER_HINT);
                ui.add_enabled_ui(settings.acquisition != Acquisition::Sample, |ui| {
                    egui::ComboBox::from_id_salt("hi_res_order")
                        .selected_text(format!("Order {}", settings.hi_res_order))
                        .show_ui(ui, |ui| {
                            for order in CIC_ORDERS {
                                ui.selectable_value(
                                    &mut settings.hi_res_order,
                                    order,
                                    format!("Order {order}"),
                                );
                            }
                        })
                        .response
                        .on_hover_text(FILTER_HINT);
                });
                ui.end_row();
            });
        });
    }

    fn trigger_controls(&mut self, ui: &mut egui::Ui) {
        let settings = &mut self.settings;
        // Samples that are shown as they come have none.
        let rolls = settings.roll();
        section(ui, "Trigger", None, true, |ui| {
            ui.add_enabled_ui(!rolls, |ui| {
                trigger_grid(ui, settings);
            })
            .response
            .on_disabled_hover_text(
                "At this time base the samples are shown as they come, without a trigger.",
            );
        });
    }
}

/// The controls of the trigger.
fn trigger_grid(ui: &mut egui::Ui, settings: &mut Settings) {
    grid(ui, "trigger", |ui| {
        ui.label("Source");
        ui.horizontal(|ui| {
            for ch in 1..=NUM_CHANNELS {
                let text = RichText::new(format!("CH{}", ch)).color(CHANNEL_COLORS[ch - 1]);
                ui.selectable_value(&mut settings.trigger_source, ch, text);
            }
        });
        ui.end_row();

        ui.label("Mode");
        ui.horizontal(|ui| {
            for option in TriggerMode::ALL {
                ui.selectable_value(&mut settings.trigger_mode, option, option.label());
            }
        });
        ui.end_row();

        ui.label("Slope");
        ui.horizontal(|ui| {
            for option in TriggerSlope::ALL {
                ui.selectable_value(&mut settings.trigger_slope, option, option.label());
            }
        });
        ui.end_row();

        ui.label("Level");
        ui.add(
            egui::Slider::new(
                &mut settings.trigger_level_div,
                -V_DIVS / 2.0..=V_DIVS / 2.0,
            )
            .step_by(1.0 / UNITS_PER_DIV as f64)
            .fixed_decimals(2)
            .suffix(" div"),
        );
        ui.end_row();
    });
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
        let same = self.retain != Retain::Off
            && self
                .retained_of
                .as_ref()
                .is_some_and(|(settings, smooth, math)| {
                    *settings == self.settings && *smooth == self.smooth && *math == self.math
                });
        if !same {
            self.clear_retained();
            self.retained_of = (self.retain != Retain::Off)
                .then(|| (self.settings.clone(), self.smooth, self.math));
        }
    }

    /// Whether the histogram of the levels is gathered now: where it is
    /// shown.
    fn gathers(&self) -> bool {
        self.histogram_on && self.view == View::Time
    }

    /// Where on the screen the histogram counts the samples, in divisions
    /// from the left: between the time cursors if they are on.
    fn histogram_window(&self) -> Option<[f32; 2]> {
        self.cursors_time_on.then(|| {
            let [a, b] = self.cursors_time.map(|div| div + H_DIVS / 2.0);
            [a.min(b), a.max(b)]
        })
    }

    /// Keeps the histogram only as long as it is of what is captured now,
    /// as the retained traces are, and of the same window.
    fn keep_histogram(&mut self) {
        let of = self
            .gathers()
            .then(|| (self.settings.clone(), self.math, self.histogram_window()));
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

    /// What the histogram tells, for the screen: of how many captures,
    /// and the mean and the spread of each trace.
    fn histogram_label(&self, math: Option<&Math>) -> Vec<(egui::Color32, String)> {
        let mut lines = vec![(
            IDLE_COLOR,
            match self.histogram.captures() {
                1 => "Histogram of 1 capture".to_owned(),
                n => format!("Histogram of {n} captures"),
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
                let channel = &self.settings.channels[counts.channel - 1];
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
            let picture = self.retained.image(self.retain_graded);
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

    fn scope(&mut self, ui: &mut egui::Ui) {
        self.keep_retained();
        let retained = if self.view == View::Time {
            self.retained_texture(ui.ctx())
        } else {
            None
        };

        // The settings were changed: what was captured is shown as they
        // have it now.
        if self.decoded.as_ref() != Some(&self.settings) {
            if let Some(frame) = &self.frame {
                self.traces = screen::decode(frame, &self.settings);
            }
            self.decoded = Some(self.settings.clone());
        }
        // A histogram started anew while nothing comes in has what is
        // shown in it.
        if self.gathers() {
            self.keep_histogram();
            if self.histogram.captures() == 0 && self.frame.is_some() {
                self.add_to_histogram(self.settings.roll());
            }
        } else {
            self.keep_histogram();
        }
        self.keep_zoom();
        let zoom = self.zoom_shown();
        match (zoom, &self.frame) {
            (Some(zoom), Some(frame)) => {
                let of = (self.captures, self.settings.clone(), zoom);
                if self.zoom_decoded.as_ref() != Some(&of) {
                    self.zoom_traces = screen::decode_zoom(frame, &self.settings, Some(zoom));
                    self.zoom_decoded = Some(of);
                }
            }
            _ => {
                self.zoom_traces.clear();
                self.zoom_decoded = None;
            }
        }

        let settings = &self.settings;

        let mut caption = String::new();
        for (idx, channel) in settings.channels.iter().enumerate() {
            if channel.enabled {
                let scale = format_scale(channel.scale, channel.probe);
                caption += &format!("CH{} {}/div    ", idx + 1, scale);
            }
        }
        caption += &format!("H {}/div", settings.time_scale.label());
        if self.retain != Retain::Off && self.view == View::Time {
            caption += &format!("    {} retained", self.retained.captures());
        }

        let (state, state_color) = match (&self.link, self.mode) {
            (Link::Connected(_), AcquireMode::Stop) => ("STOP", ERROR_COLOR),
            (Link::Connected(_), _) if settings.roll() => ("ROLL", OK_COLOR),
            (Link::Connected(_), _) if self.waiting => ("WAIT", WARN_COLOR),
            // Shown without a trigger, as the mode Auto does.
            (Link::Connected(_), _) if !self.triggered => ("AUTO", WARN_COLOR),
            (Link::Connected(_), _) => ("TRIG", OK_COLOR),
            _ => ("OFFLINE", IDLE_COLOR),
        };

        let offsets: Vec<Marker> = settings
            .channels
            .iter()
            .enumerate()
            .filter(|(_, channel)| channel.enabled)
            .map(|(idx, channel)| Marker {
                channel: idx + 1,
                div: channel.offset_div,
            })
            .collect();

        let math = self.math_trace();
        if let Some(math) = &math {
            caption += &format!("    M {}/div", format_math(math.per_div, math.unit));
        }
        let histogram_label = if self.gathers() {
            self.histogram_label(math.as_ref())
        } else {
            Vec::new()
        };

        // The measurements, the two rows of cursors and the row of the
        // views.
        let table = self.readout_table(ui, math.as_ref(), ui.available_width());
        // The spectrum has a second row of its own.
        let lines = self.readout_lines(&table) + 3 + (self.view == View::Spectrum) as usize;
        let readout_height = 24.0 * lines as f32;
        let mut size = ui.available_size();
        size.y = (size.y - readout_height).max(100.0);

        self.screen_rect = Some(egui::Rect::from_min_size(ui.cursor().min, size));
        // Coming back to the spectrum starts its mean anew.
        if self.view != View::Spectrum {
            self.spectrum_averaged = None;
        }
        match self.view {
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
                let action = screen::show(
                    ui,
                    screen_size,
                    &ScreenInfo {
                        traces: &self.traces,
                        math: math.as_ref().map(|math| &math.trace),
                        h_divs: H_DIVS as usize,
                        offsets: &offsets,
                        // Samples that roll have none.
                        trigger: (!settings.roll()).then(|| Marker {
                            channel: settings.trigger_channel(),
                            div: settings.trigger_level_div,
                        }),
                        time_div: (!settings.roll()).then_some(settings.time_offset_div),
                        zoom: zoom.map(|zoom| {
                            let half = zoom.half_width(settings.time_scale);
                            [zoom.centre_div - half, zoom.centre_div + half]
                        }),
                        cursors_time: self.cursors_time_on.then_some(self.cursors_time),
                        cursors_level: self.cursors_level_on.then_some(self.cursors_level),
                        smooth: self.smooth,
                        retained,
                        retained_alone: self.retain_graded,
                        histogram: self.gathers().then_some(&self.histogram),
                        histogram_log: self.histogram_log,
                        histogram_label: &histogram_label,
                        caption: &caption,
                        state,
                        state_color,
                    },
                );

                self.screen_action(action, |div| div);
                if let Some(zoom) = zoom {
                    let size =
                        egui::vec2(size.x, size.y - screen_size.y - ui.spacing().item_spacing.y);
                    self.zoom_view(ui, size, zoom, &offsets);
                }
            }
        }

        if let Some(outer) = self.screen_rect {
            self.rate_badge(ui, outer, state);
            if retained.is_some() && self.retain_graded {
                self.graded_legend(ui, outer, &caption);
            }
        }

        self.measure(ui.ctx(), math.as_ref());
        self.readout(ui, math.as_ref(), &table);
        self.cursor_readout(ui);
        self.analysis_row(ui);
        if self.view == View::Spectrum {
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
                retain::grade(idx as f32 / (STEPS - 1) as f32),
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
                "How many of the retained traces passed a place of the screen, from one \
                 to the most that passed any. Each step of colour is as many times more: \
                 what is rare shows next to what is not.",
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
        let order = frame.config.order;
        // Whether the samples came through the filter of Hi-res.
        let filtered = frame.config.acquisition == Acquisition::HiRes && decimate::filters(times);
        let stopband = format!(
            "The filter of Hi-res lets through nothing at the multiples of {rate} and \
             holds down all above {rate} by {:.0} dB or more. Between {nyquist} and {rate} \
             it holds down less, by {:.0} dB at {nyquist}: what the signal has there shows \
             as something slower, smaller than it is.",
            decimate::cic_stopband_db(order),
            -20.0 * decimate::cic_response(order, times, 0.5 / times as f64).log10(),
        );
        let clipped: Vec<usize> = (0..NUM_CHANNELS)
            .filter(|idx| self.clipped_lately[*idx] > 0 && self.settings.channels[*idx].enabled)
            .collect();
        let (text, color, hover) = if !clipped.is_empty() {
            let names: Vec<String> = clipped.iter().map(|idx| format!("CH{}", idx + 1)).collect();
            let limits: Vec<String> = clipped
                .iter()
                .map(|idx| {
                    let channel = &frame.config.scales[*idx];
                    let probe = self.settings.channels[*idx].probe.factor();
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
                    "The signal is beyond what the input takes at this scale: {}. What is \
                     shown of it is cut off there, and the measurements are of that. A \
                     larger scale takes more, up to ±5 V at the input, ten times that with \
                     a x10 probe.",
                    limits.join(", ")
                ),
            )
        } else if self.aliased_lately > 0 {
            (
                format!("Aliasing likely: Fs/2 {nyquist}"),
                WARN_COLOR,
                format!(
                    "The samples of a capture had little to do with each other: it looks \
                     like a signal at or above {nyquist}, half of the {rate} this time base \
                     is sampled at. Such a signal shows as something slower, in the trace \
                     and in the spectrum: the device has no filter before its ADC.\n\n{}",
                    if filtered {
                        format!("{stopband} A faster time base samples faster.")
                    } else {
                        "A faster time base samples faster. At the time bases the device \
                         samples faster for than they need, `Hi-res` keeps out most of what \
                         is too fast."
                            .to_owned()
                    }
                ),
            )
        } else {
            let made = match (times, frame.config.acquisition) {
                (1, _) => "Each is one sample of the device.".to_owned(),
                (_, Acquisition::Sample) => {
                    format!("Each is one of {times} samples the device took at {raw_rate}.")
                }
                (_, Acquisition::HiRes) if filtered => format!(
                    "Each is made of the samples the device took at {raw_rate}, {times} to \
                     one, by a filter of order {order}: worth about {:.0} bits where what \
                     is in the way is noise.",
                    decimate::hi_res_bits(times)
                ),
                (_, Acquisition::HiRes) => {
                    format!("Each is the mean of {times} samples the device took at {raw_rate}.")
                }
                (_, Acquisition::PeakDetect) => format!(
                    "Each is the mean of {times} samples the device took at {raw_rate}, \
                     with the least and the most of them as a band behind it."
                ),
            };
            let beyond = if filtered {
                stopband
            } else {
                format!(
                    "The inputs let through up to about {}, and nothing filters before the \
                     ADC: what the signal has above {nyquist} would show as something slower.",
                    format_si(BANDWIDTH_HZ, "Hz")
                )
            };
            let text = match frame.config.acquisition {
                Acquisition::HiRes if times > 1 => {
                    format!("Hi-res, ~{:.0} bit    {rate}", decimate::hi_res_bits(times))
                }
                Acquisition::PeakDetect if times > 1 => format!("Peak detect    {rate}"),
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

    /// The part of the screen the zoom shows, larger.
    fn zoom_view(&mut self, ui: &mut egui::Ui, size: egui::Vec2, zoom: Zoom, offsets: &[Marker]) {
        let settings = &self.settings;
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
            trigger: (!settings.roll()).then(|| Marker {
                channel: settings.trigger_channel(),
                div: settings.trigger_level_div,
            }),
            time_div: (!settings.roll()).then(|| of_screen(settings.time_offset_div)),
            zoom: None,
            cursors_time: self
                .cursors_time_on
                .then(|| self.cursors_time.map(of_screen)),
            cursors_level: self.cursors_level_on.then_some(self.cursors_level),
            smooth: self.smooth,
            retained: None,
            retained_alone: false,
            histogram: None,
            histogram_log: false,
            histogram_label: &[],
            caption: &caption,
            state: "",
            state_color: IDLE_COLOR,
        };
        let action = ui.push_id("zoom", |ui| screen::show(ui, size, &info)).inner;
        self.screen_action(action, |div| zoom.centre_div + div * ratio);
    }

    /// How the samples of a channel, 1 or 2, become volts.
    fn volts_of(&self, channel: usize) -> Volts {
        let settings = &self.settings.channels[channel - 1];
        Volts {
            offset_div: settings.offset_div,
            per_div: settings.volts_per_div(),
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
            self.math,
            [(of(1)?, self.volts_of(1)), (of(2)?, self.volts_of(2))],
        )
    }

    /// The zoom, if it is shown: in the time view, with a time base faster
    /// than that of the screen.
    fn zoom_shown(&self) -> Option<Zoom> {
        (self.zoom_on
            && self.view == View::Time
            && self.zoom.time_scale.index() < self.settings.time_scale.index())
        .then_some(self.zoom)
    }

    /// The zoom keeps its place in time from the trigger point when the
    /// time base of the screen changes, and a time base faster than it;
    /// and it stays on the screen.
    fn keep_zoom(&mut self) {
        let screen = self.settings.time_scale;
        if screen != self.zoom_of_scale {
            let offset = self.settings.time_offset_div;
            let secs = (self.zoom.centre_div - offset) as f64 * self.zoom_of_scale.secs();
            self.zoom.centre_div = (secs / screen.secs()) as f32 + offset;
            if self.zoom.time_scale.index() >= screen.index()
                && let Some(faster) = screen.index().checked_sub(1)
            {
                self.zoom.time_scale = TimeScale::from_index(faster).unwrap_or(screen);
            }
            self.zoom_of_scale = screen;
        }
        let limit = (H_DIVS / 2.0 - self.zoom.half_width(screen)).max(0.0);
        self.zoom.centre_div = self.zoom.centre_div.clamp(-limit, limit);
    }

    /// What was dragged on a screen, in divisions of the screen: `to_screen`
    /// makes those of the zoom so. The sync that follows every frame sends
    /// it to the worker.
    fn screen_action(&mut self, action: ScreenAction, to_screen: impl Fn(f32) -> f32) {
        if let Some((channel, div)) = action.channel_offset {
            self.settings.channels[channel - 1].offset_div = div;
        }
        if let Some(div) = action.trigger_level {
            self.settings.trigger_level_div = div;
        }
        if let Some(div) = action.time_div {
            self.settings.time_offset_div = to_screen(div).clamp(-H_DIVS / 2.0, H_DIVS / 2.0);
        }
        if let Some(div) = action.zoom_centre {
            self.zoom.centre_div = div;
        }
        if let Some((idx, div)) = action.cursor_time {
            self.cursors_time[idx] = to_screen(div);
        }
        if let Some((idx, div)) = action.cursor_level {
            self.cursors_level[idx] = div;
        }
    }

    /// Channel 2 over channel 1.
    fn xy_view(&mut self, ui: &mut egui::Ui, size: egui::Vec2, state: &str, state_color: Color32) {
        // What a sample can be reaches a little beyond the eight divisions
        // of the screen: ten take all of it.
        const DIVS: usize = 10;
        let mut lines = Vec::new();
        if let (Some(x), Some(y)) = (self.trace_of(1), self.trace_of(2)) {
            let (x, y) = if self.smooth && !x.curve.is_empty() && x.curve.len() == y.curve.len() {
                (&x.curve, &y.curve)
            } else {
                (&x.divs, &y.divs)
            };
            lines.push(GraphLine {
                color: CHANNEL_COLORS[1],
                points: x
                    .iter()
                    .zip(y)
                    .map(|(x, y)| [x + DIVS as f32 / 2.0, y + V_DIVS / 2.0])
                    .collect(),
            });
        }
        let scale = |idx: usize| {
            let channel = &self.settings.channels[idx];
            format_scale(channel.scale, channel.probe)
        };
        let caption = format!("X CH1 {}/div    Y CH2 {}/div", scale(0), scale(1));
        screen::show_graph(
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
    }

    /// The spectrum of one of the traces, and its highest peak.
    fn spectrum_view(
        &mut self,
        ui: &mut egui::Ui,
        size: egui::Vec2,
        math: Option<&Math>,
        state: &str,
        state_color: Color32,
    ) {
        let db_per_div = self.spectrum_db_per_div;
        let window = self.spectrum_window;

        // Out of `self` while `source` has the traces of it.
        let mut average = std::mem::take(&mut self.spectrum_average);
        let mut averaged = self.spectrum_averaged;
        let mut kept = self.spectrum_last.take();

        // Of what there is, if what was chosen is not there.
        let source = if self.spectrum_of == MATH_CHANNEL {
            math.map(|math| (&math.trace, math.per_div, math.unit))
        } else {
            None
        }
        .or_else(|| {
            let trace = self
                .trace_of(self.spectrum_of)
                .or_else(|| self.traces.first())?;
            Some((trace, self.volts_of(trace.channel).per_div, "V"))
        });
        let time_scale = self.settings.time_scale.secs();
        let points = self.spectrum_points;
        let of_capture = |(trace, per_div, _): (&Trace, f32, &str)| {
            let values: Vec<f32> = trace.whole.iter().map(|div| div * per_div).collect();
            analysis::spectrum_of_pieces(
                &values,
                trace.per_div as f64 / time_scale,
                points,
                self.spectrum_window,
            )
        };
        let spectrum = if self.spectrum_captures <= 1 {
            average.clear();
            averaged = None;
            let made_of = (self.captures, self.spectrum_of, self.math, points, window);
            match kept.take() {
                Some(((of, settings), spectrum)) if of == made_of && settings == self.settings => {
                    kept = Some(((of, settings), spectrum.clone()));
                    spectrum
                }
                _ => {
                    let spectrum = source.and_then(of_capture);
                    kept = Some(((made_of, self.settings.clone()), spectrum.clone()));
                    spectrum
                }
            }
        } else if let Some(source) = source {
            // Each capture that is drawn goes into the mean once. It starts
            // anew only when it would be of something else.
            let made_of = (source.0.channel, source.1.to_bits(), self.math, window);
            let (last, last_made_of) = averaged.unzip();
            let new = last != Some(self.captures);
            let other = last_made_of != Some(made_of);
            if other {
                average.clear();
            }
            if (new || other)
                && let Some(spectrum) = of_capture(source)
            {
                average.add(&spectrum, self.spectrum_captures);
            }
            averaged = Some((self.captures, made_of));
            average.spectrum()
        } else {
            None
        };
        let average_count = average.count();

        let mut lines = Vec::new();
        let mut mark = None;
        let mut x_labels = Vec::new();
        let mut y_labels = Vec::new();
        let mut caption = "Spectrum".to_owned();
        // The unit of the levels, what the spectrum is of and its peak.
        let mut peak = None;
        let mut drawn_top = None;
        // Where the markers and the cursors of levels are on the graph, and
        // what each marker reads there; the span and the bottom of it.
        let mut markers = None;
        let mut marked = [None; 2];
        let mut readings = [None; 2];
        let mut cursors_level = None;
        let mut graph = None;
        if let (Some((trace, per_div, unit)), Some(spectrum)) = (source, &spectrum) {
            let name = if trace.channel == MATH_CHANNEL {
                "Math".to_owned()
            } else {
                format!("CH{}", trace.channel)
            };
            // The levels are of one volt RMS. In the unit chosen only if
            // it is volts.
            let (db, shift) = self.db_of(unit);
            // The largest sine the screen takes, four divisions of
            // amplitude, is to stay below the top.
            let full =
                20.0 * (V_DIVS / 2.0 * per_div * std::f32::consts::FRAC_1_SQRT_2).log10() + shift;
            let top = self
                .spectrum_ref
                .unwrap_or((full / db_per_div).ceil() * db_per_div);
            drawn_top = Some(top);
            let bottom = top - V_DIVS * db_per_div;
            let nyquist = spectrum.step * (spectrum.db.len() - 1) as f64;
            let span = self.span_below(nyquist).map_or(nyquist, f64::from);
            let x_of = |frequency: f64| (frequency / span) as f32 * H_DIVS;
            let y_of = |level: f32| (level + shift - bottom) / db_per_div;

            // Up to the first level past the span: the graph is clipped at
            // its edge.
            let shown = ((span / spectrum.step).ceil() as usize + 1).min(spectrum.db.len());
            lines.push(GraphLine {
                color: screen::color_of(trace.channel),
                points: spectrum.db[..shown]
                    .iter()
                    .enumerate()
                    .map(|(bin, &level)| [x_of(bin as f64 * spectrum.step), y_of(level).max(0.0)])
                    .collect(),
            });
            for div in (0..=H_DIVS as usize).step_by(2) {
                let frequency = span * div as f64 / H_DIVS as f64;
                let label = if div == 0 {
                    "0 Hz".to_owned()
                } else {
                    format_si(frequency, "Hz")
                };
                x_labels.push((div as f32, label));
            }
            for div in 0..=V_DIVS as usize {
                let level = bottom + div as f32 * db_per_div;
                y_labels.push((div as f32, format!("{:.0}", level)));
            }
            caption = format!(
                "Spectrum of {}    {} dB/div, in {}    {}",
                name,
                db_per_div,
                db,
                format_si(nyquist * 2.0, "Sa/s"),
            );
            let pieces = analysis::pieces(trace.whole.len(), points);
            if pieces > 1 {
                caption += &format!("    {pieces} pieces of {points}");
            }
            if self.spectrum_captures > 1 {
                caption += &format!(
                    "    mean of {} of {}",
                    average_count, self.spectrum_captures
                );
            }
            // The highest of what is shown.
            let highest = spectrum.peak_below(span);
            if let Some((frequency, level)) = highest {
                mark = Some([x_of(frequency), y_of(level)]);
            }
            graph = Some((span, bottom));
            if self.cursors_time_on {
                let places = self.spectrum_markers.unwrap_or([span / 4.0, span / 2.0]);
                // A marker holds onto the highest level within a few
                // points of it, of those that are drawn there.
                let bins = span / spectrum.step;
                let points_per_bin = (size.x - 70.0).max(1.0) as f64 / bins;
                let reach = (MARKER_REACH / points_per_bin).floor() as usize;
                for (idx, place) in places.into_iter().enumerate() {
                    let at = place.min(span);
                    readings[idx] = spectrum.peak_near(at, reach);
                    marked[idx] = readings[idx]
                        .map(|(frequency, level)| [x_of(frequency), y_of(level).max(0.0)]);
                }
                markers = Some(places.map(|place| x_of(place.min(span))));
            }
            if self.cursors_level_on {
                let levels = self
                    .spectrum_levels
                    .unwrap_or([top - 2.0 * db_per_div, top - 5.0 * db_per_div]);
                cursors_level = Some(levels.map(|level| (level - bottom) / db_per_div));
            }
            let made_of = (
                trace.channel,
                per_div.to_bits(),
                self.math,
                self.spectrum_captures,
                points,
                span.to_bits(),
                window,
                self.cursors_time_on
                    .then(|| self.spectrum_markers.map(|places| places.map(f64::to_bits))),
            );
            peak = Some((db, shift, made_of, highest));
        }

        if let Some(top) = drawn_top {
            self.spectrum_top = top;
        }
        self.spectrum_average = average;
        self.spectrum_averaged = averaged;
        self.spectrum_last = kept;

        // Told as the measurements are, three times a second: the mark on
        // the graph stays with the line drawn.
        let told = peak.and_then(|(db, shift, made_of, peak)| {
            let of = (self.captures, self.settings.clone(), made_of);
            if self.peak_readout_of.as_ref() != Some(&of) {
                if self
                    .peak_readout_of
                    .as_ref()
                    .is_none_or(|(_, settings, made_of)| (settings, made_of) != (&of.1, &of.2))
                {
                    self.peak_readout.clear();
                }
                // The peak, then what each marker reads.
                let values = [peak, readings[0], readings[1]]
                    .into_iter()
                    .flat_map(|reading| match reading {
                        Some((frequency, level)) => [Some(frequency), Some(level as f64)],
                        None => [None, None],
                    })
                    .collect();
                self.peak_readout.add(vec![(made_of.0, values)]);
                self.peak_readout_of = Some(of);
            }
            if let Some(due) = self.peak_readout.update(Instant::now()) {
                ui.ctx().request_repaint_after(due);
            }
            let values = self.peak_readout.row(made_of.0)?;
            let reads = |at: usize| {
                self.cursors_time_on
                    .then_some((values[at]?, values[at + 1]? + shift as f64))
            };
            self.spectrum_marks.markers = [reads(2), reads(4)];
            self.spectrum_marks.unit = db;
            Some(format!(
                "Peak {}   {:.1} {}",
                format_si(values[0]?, "Hz"),
                values[1]? + shift as f64,
                db
            ))
        });

        let action = screen::show_graph(
            ui,
            size,
            &Graph {
                h_divs: H_DIVS as usize,
                v_divs: V_DIVS as usize,
                square: false,
                axes: false,
                lines: &lines,
                mark,
                mark_label: told.as_deref(),
                x_labels: &x_labels,
                y_labels: &y_labels,
                message: lines.is_empty().then_some("No data captured yet."),
                caption: &caption,
                state,
                state_color,
                levels_movable: !lines.is_empty(),
                markers,
                marked,
                cursors_level,
            },
        );
        if told.is_none() {
            self.spectrum_marks.markers = [None, None];
        }
        self.spectrum_marks.levels = cursors_level.and_then(|_| {
            let (_, bottom) = graph?;
            Some(self.spectrum_levels.unwrap_or([
                bottom + (V_DIVS - 2.0) * db_per_div,
                bottom + (V_DIVS - 5.0) * db_per_div,
            ]))
        });
        // Dragged: put where they were dragged to, and the other where it
        // is shown.
        if let Some((span, bottom)) = graph {
            if let Some((idx, div)) = action.marker {
                let mut places = self.spectrum_markers.unwrap_or([span / 4.0, span / 2.0]);
                places[idx] = div as f64 / H_DIVS as f64 * span;
                self.spectrum_markers = Some(places);
            }
            if let Some((idx, div)) = action.cursor_level {
                let mut levels = self.spectrum_levels.unwrap_or([
                    bottom + (V_DIVS - 2.0) * db_per_div,
                    bottom + (V_DIVS - 5.0) * db_per_div,
                ]);
                levels[idx] = bottom + div * db_per_div;
                self.spectrum_levels = Some(levels);
            }
        }
        // The levels are dragged in steps of a division, from where they
        // were when that began; a double click has them fit the trace.
        match action.levels {
            Some(Some(divs)) => {
                let from = *self.spectrum_drag_from.get_or_insert(self.spectrum_top);
                self.spectrum_ref = Some(from - divs.round() * db_per_div);
            }
            Some(None) => {
                self.spectrum_ref = None;
                self.spectrum_drag_from = None;
            }
            None => self.spectrum_drag_from = None,
        }
    }

    /// The unit of levels of the spectrum of what is in `unit`, and what is
    /// added to those in dB of one of it to have them so: of volts in the
    /// one chosen, of anything else in dB of one of it.
    fn db_of(&self, unit: &str) -> (&'static str, f32) {
        if unit == "V" {
            (self.db_unit.label(), self.db_unit.of_dbv() as f32)
        } else {
            ("dB", 0.0)
        }
    }

    /// The second row of the spectrum: its window and its levels.
    fn spectrum_row(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Window");
            egui::ComboBox::from_id_salt("spectrum_window")
                .selected_text(self.spectrum_window.label())
                .show_ui(ui, |ui| {
                    for window in analysis::Window::ALL {
                        ui.selectable_value(&mut self.spectrum_window, window, window.label())
                            .on_hover_text(window.hint());
                    }
                })
                .response
                .on_hover_text(self.spectrum_window.hint());
            ui.separator();
            ui.label("Scale");
            egui::ComboBox::from_id_salt("spectrum_db_per_div")
                .width(64.0)
                .selected_text(format!("{} dB/div", self.spectrum_db_per_div))
                .show_ui(ui, |ui| {
                    for db in SPECTRUM_DB_PER_DIV {
                        ui.selectable_value(
                            &mut self.spectrum_db_per_div,
                            db,
                            format!("{db} dB/div"),
                        );
                    }
                });
            ui.separator();
            let hint = "The level at the top of the graph. Auto has the largest sine the \
                        screen takes below it. Drag the levels on the left of the graph to \
                        move them; a double click there is Auto.";
            ui.label("Top").on_hover_text(hint);
            let mut auto = self.spectrum_ref.is_none();
            if ui.checkbox(&mut auto, "Auto").on_hover_text(hint).changed() {
                self.spectrum_ref = (!auto).then_some(self.spectrum_top);
            }
            if let Some(top) = &mut self.spectrum_ref {
                let step = self.spectrum_db_per_div as f64;
                ui.add(
                    egui::DragValue::new(top)
                        .speed(step / 4.0)
                        .range(-200.0..=100.0)
                        .custom_formatter(|value, _| format!("{value:.0}"))
                        .custom_parser(|text| text.trim().parse().ok()),
                )
                .on_hover_text(hint);
            }
            ui.separator();
            ui.label("Unit");
            egui::ComboBox::from_id_salt("db_unit")
                .width(56.0)
                .selected_text(self.db_unit.label())
                .show_ui(ui, |ui| {
                    for unit in DbUnit::ALL {
                        ui.selectable_value(&mut self.db_unit, unit, unit.label())
                            .on_hover_text(db_unit_hint(unit));
                    }
                })
                .response
                .on_hover_text(
                    "What the levels of the spectrum of volts are of, and those the \
                     measurements tell.",
                );
        });
    }

    /// The span chosen, if it is below `nyquist`: else all is shown.
    fn span_below(&self, nyquist: f64) -> Option<u32> {
        self.spectrum_span.filter(|&span| (span as f64) < nyquist)
    }

    /// The choice of the span of the spectrum, of those that fit the rate
    /// of the time base.
    fn span_choice(&mut self, ui: &mut egui::Ui) {
        let nyquist = self.settings.sampling().rate as f64 / 2.0;
        let label =
            |span: Option<u32>| span.map_or("Full".to_owned(), |hz| format_si(hz as f64, "Hz"));
        ui.label("Span").on_hover_text(SPECTRUM_SPAN_HINT);
        egui::ComboBox::from_id_salt("spectrum_span")
            .width(72.0)
            .selected_text(label(self.span_below(nyquist)))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.spectrum_span, None, label(None));
                // Less than a hundredth of the rate is a few levels of it.
                for span in SPECTRUM_SPANS
                    .into_iter()
                    .filter(|&span| (span as f64) < nyquist && span as f64 >= nyquist / 100.0)
                    .rev()
                {
                    ui.selectable_value(&mut self.spectrum_span, Some(span), label(Some(span)));
                }
            })
            .response
            .on_hover_text(SPECTRUM_SPAN_HINT);
    }

    /// What is shown of the capture, and what is computed from it.
    fn analysis_row(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("View");
            ui.selectable_value(&mut self.view, View::Time, "Time");
            ui.selectable_value(&mut self.view, View::Xy, "XY")
                .on_hover_text("Channel 2 over channel 1.");
            ui.selectable_value(&mut self.view, View::Spectrum, "Spectrum")
                .on_hover_text("The levels of the frequencies in the capture.");

            // The math trace needs both channels: what it is set to is kept
            // for when they are on.
            let both = self.settings.enabled_channels().len() == NUM_CHANNELS;
            if both {
                ui.separator();
                ui.label(RichText::new("Math").color(screen::MATH_COLOR));
                egui::ComboBox::from_id_salt("math")
                    .selected_text(self.math.label())
                    .show_ui(ui, |ui| {
                        for op in MathOp::ALL {
                            ui.selectable_value(&mut self.math, op, op.label());
                        }
                    })
                    .response
                    .on_hover_text(
                        "A trace computed from both channels, in volts. It is drawn around \
                         the centre of the screen.",
                    );
            }

            if self.view == View::Spectrum {
                // Of what there is. With one choice the caption of the graph
                // tells what it is of.
                let mut of: Vec<(usize, String)> = self
                    .settings
                    .enabled_channels()
                    .into_iter()
                    .map(|channel| (channel, format!("CH{channel}")))
                    .collect();
                if both && self.math != MathOp::Off {
                    of.push((MATH_CHANNEL, "Math".to_owned()));
                }
                if of.len() > 1 {
                    ui.separator();
                    ui.label("Of");
                    for (channel, name) in of {
                        ui.selectable_value(&mut self.spectrum_of, channel, name);
                    }
                }
                ui.separator();
                ui.label("Points").on_hover_text(SPECTRUM_POINTS_HINT);
                egui::ComboBox::from_id_salt("spectrum_points")
                    .width(56.0)
                    .selected_text(self.spectrum_points.to_string())
                    .show_ui(ui, |ui| {
                        for points in SPECTRUM_POINTS {
                            ui.selectable_value(
                                &mut self.spectrum_points,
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
                    .selected_text(spectrum_captures_label(self.spectrum_captures))
                    .show_ui(ui, |ui| {
                        for captures in SPECTRUM_CAPTURES {
                            ui.selectable_value(
                                &mut self.spectrum_captures,
                                captures,
                                spectrum_captures_label(captures),
                            );
                        }
                    })
                    .response
                    .on_hover_text(
                        "Shows the mean of the spectra of the last captures. What is in one \
                         capture and not in the next evens out: noise, and the harmonics an \
                         edge makes that falls between two samples.",
                    );
            }
        });
    }

    /// The cursors: whether they are shown and what they read.
    fn cursor_readout(&mut self, ui: &mut egui::Ui) {
        let name = |text: &str| RichText::new(text).color(screen::CURSOR_COLOR);

        let spectrum = self.view == View::Spectrum;
        ui.horizontal(|ui| {
            if spectrum {
                ui.checkbox(&mut self.cursors_time_on, name("Markers"))
                    .on_hover_text(
                        "Two markers to drag along the spectrum. Each reads the frequency and \
                         the level of the highest point within a few points of it: it holds \
                         onto a peak it is near.",
                    );
                if self.cursors_time_on {
                    self.marker_readout(ui);
                }
            } else {
                ui.checkbox(&mut self.cursors_time_on, name("Time cursors"))
                    .on_hover_text(
                        "Two cursors to drag on the screen. Times are from the trigger point.",
                    );
            }
            if self.cursors_time_on && !spectrum {
                let secs_per_div = self.settings.time_scale.secs();
                let time = |div: f32| (div - self.settings.time_offset_div) as f64 * secs_per_div;
                let [x1, x2] = self.cursors_time.map(time);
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
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.checkbox(&mut self.smooth, "Smooth").on_hover_text(
                    "At the fastest time bases the samples are far apart. This draws the \
                     curve sin(x)/x interpolation puts through them, not straight lines.",
                );
                if self.view == View::Time {
                    ui.separator();
                    ui.checkbox(&mut self.histogram_on, "Histogram")
                        .on_hover_text(
                            "How often each trace is at each level, as bars over the last \
                             division, gathered over the captures until Clear or a change of \
                             the settings: which levels a signal has, and where between them \
                             the trigger is to be. Of what is between the time cursors if \
                             they are on. With the mean and the standard deviation. (H)",
                        );
                    if self.histogram_on {
                        ui.checkbox(&mut self.histogram_log, "Log").on_hover_text(
                            "Bars by the logarithm of how often, five decades of it: the \
                             rare levels next to the common ones.",
                        );
                    }
                }
                ui.separator();
                let clears = self.retain != Retain::Off || self.gathers();
                if clears && ui.button("Clear").clicked() {
                    self.clear_retained();
                    self.histogram.clear();
                }
                if self.retain != Retain::Off
                    && ui
                        .checkbox(&mut self.retain_graded, "Graded")
                        .on_hover_text(
                            "Shows the retained traces in colours for how often they pass \
                             a place, violet where one did to red where most do, in \
                             place of the colours of the channels: which widths of a \
                             pulse are the usual ones and which the rare, how far an \
                             edge moves and where it mostly is.",
                        )
                        .changed()
                {
                    self.retained_changed = true;
                }
                egui::ComboBox::from_id_salt("retain")
                    .selected_text(self.retain.label())
                    .width(48.0)
                    .show_ui(ui, |ui| {
                        for retain in Retain::ALL {
                            ui.selectable_value(&mut self.retain, retain, retain.label());
                        }
                    })
                    .response
                    .on_hover_text(
                        "Keeps the traces of the captures before on the screen, for this long \
                         or for good: brighter where they pass often. It shows an eye, and \
                         what happens once in many captures. A change of the settings starts \
                         it anew.",
                    );
                ui.label("Retain");
            });
        });

        ui.horizontal(|ui| {
            if spectrum {
                ui.checkbox(&mut self.cursors_level_on, name("Level cursors"))
                    .on_hover_text("Two cursors to drag on the spectrum, read in its unit.");
                let marks = &self.spectrum_marks;
                if self.cursors_level_on
                    && let Some([y1, y2]) = marks.levels
                {
                    ui.label(format!("Y1 {y1:.1} {}", marks.unit));
                    ui.separator();
                    ui.label(format!("Y2 {y2:.1} {}", marks.unit));
                    ui.separator();
                    ui.label(format!("ΔY {:.1} dB", y2 - y1));
                }
            } else {
                ui.checkbox(&mut self.cursors_level_on, name("Voltage cursors"))
                    .on_hover_text(
                        "Two cursors to drag on the screen, read in the scale of each channel.",
                    );
            }
            if self.cursors_level_on && !spectrum {
                let [y1, y2] = self.cursors_level;
                for (idx, channel) in self.settings.channels.iter().enumerate() {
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
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.measure_menu(ui);
            });
        });
    }

    /// Adds the measurements of a capture that is new, or of the last one
    /// at settings that are, to what is shown.
    fn measure(&mut self, ctx: &egui::Context, math: Option<&Math>) {
        let of = (self.captures, self.settings.clone(), self.math);
        if self.readout_of.as_ref() != Some(&of) {
            if self
                .readout_of
                .as_ref()
                .is_none_or(|(_, settings, math)| (settings, *math) != (&of.1, of.2))
            {
                self.readout.clear();
            }
            self.readout.add(self.measurements(math));
            self.readout_of = Some(of);
        }
        // Drawn again when it is due, whether captures come or not.
        if let Some(due) = self.readout.update(Instant::now()) {
            ctx.request_repaint_after(due);
        }
    }

    /// Simple measurements of what is on screen: a row for each trace, in
    /// volts and seconds, `MEASURE_*` being where each is in it.
    fn measurements(&self, math: Option<&Math>) -> Vec<measure::Row> {
        // Of a trace with zero at `zero` divisions and `per_div` to the
        // division.
        let min_max_mean = |trace: &Trace, zero: f32, per_div: f32| {
            let (min, max, mean) = trace.min_max_mean()?;
            let level = |div: f32| Some(((div - zero) * per_div) as f64);
            Some(vec![
                Some(((max - min) * per_div) as f64),
                level(mean),
                level(min),
                level(max),
            ])
        };
        let mut rows = Vec::new();
        if let Some(math) = math
            && let Some(values) = min_max_mean(&math.trace, 0.0, math.per_div)
        {
            rows.push((MATH_CHANNEL, values));
        }
        for trace in &self.traces {
            let secs_per_sample = self.settings.time_scale.secs() / trace.per_div as f64;
            let channel = &self.settings.channels[trace.channel - 1];
            let volts_per_div = channel.volts_per_div();
            let volts = |div: f32| (div - channel.offset_div) * volts_per_div;
            let Some(mut values) = min_max_mean(trace, channel.offset_div, volts_per_div) else {
                continue;
            };
            let cycles = measure::cycles(&trace.divs);
            let rms = measure::rms(&trace.divs, cycles.as_ref(), volts);
            let ac_rms = measure::ac_rms(&trace.divs, cycles.as_ref(), volts);
            // Of the curve where it is drawn: an edge of few samples is
            // more of it than of them.
            let edges = if self.smooth && !trace.curve.is_empty() {
                let step = trace.curve_step as f32;
                let edges = measure::edges(&trace.curve);
                measure::Edges {
                    rise: edges.rise.map(|rise| rise / step),
                    fall: edges.fall.map(|fall| fall / step),
                }
            } else {
                measure::edges(&trace.divs)
            };
            let secs = |samples: f32| samples as f64 * secs_per_sample;
            // Of a dozen passes over the samples: only when it is shown.
            let distortion = cycles
                .as_ref()
                .filter(|_| {
                    self.measures
                        .iter()
                        .any(|measure| matches!(measure, Measure::Thd | Measure::ThdN))
                })
                .and_then(|cycles| {
                    analysis::distortion(&trace.divs, cycles.period as f64, |frequency| {
                        self.frame.as_ref().map_or(1.0, |frame| {
                            let config = &frame.config;
                            decimate::response(
                                config.acquisition,
                                config.order,
                                config.sampling.oversampling as usize,
                                frequency,
                            )
                        })
                    })
                });
            values.extend([
                rms.map(f64::from),
                cycles.as_ref().map(|cycles| secs(cycles.period)),
                cycles.as_ref().map(|cycles| cycles.duty as f64),
                ac_rms.map(f64::from),
                edges.rise.map(secs),
                edges.fall.map(secs),
                distortion.map(|distortion| distortion.thd),
                distortion.map(|distortion| distortion.thd_n),
            ]);
            rows.push((trace.channel, values));
        }
        rows
    }

    /// What the table of the measurements is: the rows, of the channels
    /// and the math trace, and the widths of its columns, the first that of
    /// the names of the rows; and the columns in each block, as many as fit
    /// `width` side by side. A block that does not fit goes below the one
    /// before. All of it as wide as the values get, not as they are: the
    /// table is not to change with each capture.
    fn readout_table(&self, ui: &egui::Ui, math: Option<&Math>, width: f32) -> ReadoutTable {
        let font = egui::TextStyle::Body.resolve(ui.style());
        let width_of = |text: &str| {
            ui.painter()
                .layout_no_wrap(text.to_owned(), font.clone(), Color32::WHITE)
                .size()
                .x
        };
        let mut rows: Vec<usize> = self.traces.iter().map(|trace| trace.channel).collect();
        if math.is_some() {
            rows.push(MATH_CHANNEL);
        }
        let label = ["CH1", "CH2", "M"]
            .into_iter()
            .map(width_of)
            .fold(0.0, f32::max);
        let math_widest = math.map(|math| {
            if math.unit == "V" {
                WIDEST_VOLTS
            } else {
                WIDEST_MATH
            }
        });
        let columns: Vec<f32> = self
            .measures
            .iter()
            .map(|&measure| {
                let mut widest = width_of(measure.label()).max(width_of(widest(measure)));
                if let Some(math_widest) = math_widest.filter(|_| MATH_MEASURES.contains(&measure))
                {
                    widest = widest.max(width_of(math_widest));
                }
                widest + READOUT_GAP
            })
            .collect();
        let spacing = ui.spacing().item_spacing.x;
        let mut blocks: Vec<std::ops::Range<usize>> = Vec::new();
        let mut used = label + spacing;
        for (idx, column) in columns.iter().enumerate() {
            match blocks.last_mut() {
                Some(block) if used + column + spacing <= width => block.end = idx + 1,
                _ => {
                    blocks.push(idx..idx + 1);
                    used = label + spacing;
                }
            }
            used += column + spacing;
        }
        ReadoutTable {
            rows,
            label,
            columns,
            blocks,
        }
    }

    /// How many lines the measurements take.
    fn readout_lines(&self, table: &ReadoutTable) -> usize {
        if self.traces.is_empty() || table.blocks.is_empty() {
            return 1;
        }
        table
            .blocks
            .iter()
            .map(|block| 1 + self.block_rows(table, block).count())
            .sum()
    }

    /// The rows of a block of the table: not that of the math trace if it
    /// has none of the measurements there.
    fn block_rows<'a>(
        &self,
        table: &'a ReadoutTable,
        block: &std::ops::Range<usize>,
    ) -> impl Iterator<Item = usize> + 'a {
        let math = self.measures[block.clone()]
            .iter()
            .any(|measure| MATH_MEASURES.contains(measure));
        table
            .rows
            .iter()
            .copied()
            .filter(move |row| *row != MATH_CHANNEL || math)
    }

    /// The measurements as `measure` has them shown: a table with a column
    /// for each, a row for each trace.
    fn readout(&self, ui: &mut egui::Ui, math: Option<&Math>, table: &ReadoutTable) {
        if self.traces.is_empty() {
            ui.weak("No data captured yet.");
            return;
        }
        if table.blocks.is_empty() {
            ui.weak("Nothing to measure is chosen: see Measure.");
            return;
        }
        let font = egui::TextStyle::Body.resolve(ui.style());
        let height = ui.spacing().interact_size.y;
        let text_color = ui.visuals().text_color();
        let weak = ui.visuals().weak_text_color();
        // A cell, the text at its right: a value that gets longer or
        // shorter from one capture to the next, a sign coming and going,
        // is not to move its last digits.
        let cell = |ui: &mut egui::Ui, width: f32, text: &str, color: Color32| {
            let (rect, response) =
                ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
            ui.painter().text(
                rect.right_center(),
                egui::Align2::RIGHT_CENTER,
                text,
                font.clone(),
                color,
            );
            response
        };
        let label = |ui: &mut egui::Ui, text: &str, color: Color32| {
            let (rect, response) =
                ui.allocate_exact_size(egui::vec2(table.label, height), egui::Sense::hover());
            ui.painter().text(
                rect.left_center(),
                egui::Align2::LEFT_CENTER,
                text,
                font.clone(),
                color,
            );
            response
        };
        for block in &table.blocks {
            ui.horizontal(|ui| {
                label(ui, "", weak);
                for idx in block.clone() {
                    let measure = self.measures[idx];
                    cell(ui, table.columns[idx], measure.label(), weak)
                        .on_hover_text(measure.hint());
                }
            });
            for row in self.block_rows(table, block) {
                let Some(values) = self.readout.row(row) else {
                    // Its place is kept: the table is not to jump.
                    ui.allocate_space(egui::vec2(0.0, height));
                    continue;
                };
                ui.horizontal(|ui| {
                    if row == MATH_CHANNEL {
                        label(ui, "M", screen::MATH_COLOR).on_hover_text(self.math.label());
                    } else {
                        label(ui, &format!("CH{row}"), CHANNEL_COLORS[row - 1]);
                    }
                    let secs_per_sample = self.trace_of(row).map_or(1.0, |trace| {
                        self.settings.time_scale.secs() / trace.per_div as f64
                    });
                    for idx in block.clone() {
                        let measure = self.measures[idx];
                        let width = table.columns[idx];
                        if row == MATH_CHANNEL {
                            // Of the math trace, only its levels.
                            let value =
                                MATH_MEASURES
                                    .iter()
                                    .position(|of| *of == measure)
                                    .map(|at| {
                                        values[at].map_or(NO_VALUE.to_owned(), |v| {
                                            format_math(
                                                v as f32,
                                                math.map_or("V", |math| math.unit),
                                            )
                                        })
                                    });
                            cell(ui, width, value.as_deref().unwrap_or(""), text_color);
                            continue;
                        }
                        let value = self.measured(measure, values, secs_per_sample);
                        let needs = match measure {
                            Measure::Freq
                            | Measure::Period
                            | Measure::Duty
                            | Measure::HighWidth
                            | Measure::LowWidth => values[MEASURE_PERIOD].is_none().then_some(
                                "Needs at least one whole period of the signal on the screen.",
                            ),
                            Measure::Rise => values[MEASURE_RISE]
                                .is_none()
                                .then_some("Needs a rising edge on the screen, from base to top."),
                            Measure::Fall => values[MEASURE_FALL]
                                .is_none()
                                .then_some("Needs a falling edge on the screen, from top to base."),
                            Measure::Thd | Measure::ThdN => {
                                values[MEASURE_THD].is_none().then_some(DISTORTION_NEEDS)
                            }
                            _ => None,
                        };
                        let response =
                            cell(ui, width, value.as_deref().unwrap_or(NO_VALUE), text_color);
                        if let Some(needs) = needs {
                            response.on_hover_text(needs);
                        }
                    }
                });
            }
        }
    }

    /// The text of a measurement of a row, if it has a value.
    fn measured(
        &self,
        measure: Measure,
        values: &[Option<f64>],
        secs_per_sample: f64,
    ) -> Option<String> {
        let volts = |idx: usize| values[idx].map(|v| format_volts(v as f32));
        let period = values[MEASURE_PERIOD];
        let duty = values[MEASURE_DUTY];
        // What took less than two samples was not measured: the samples
        // are too far apart to tell.
        let edge = |idx: usize| {
            let least = 2.0 * secs_per_sample;
            values[idx].map(|secs| {
                if secs < least {
                    format!("< {}", format_si(least, "s"))
                } else {
                    format_si(secs, "s")
                }
            })
        };
        match measure {
            Measure::Vpp => volts(MEASURE_PP),
            Measure::Mean => volts(MEASURE_MEAN),
            Measure::Min => volts(MEASURE_MIN),
            Measure::Max => volts(MEASURE_MAX),
            Measure::Rms => volts(MEASURE_RMS),
            Measure::AcRms => volts(MEASURE_AC_RMS),
            Measure::Level => values[MEASURE_AC_RMS]
                .and_then(|volts| self.db_unit.level(volts))
                .map(|level| format!("{level:.1} {}", self.db_unit.label())),
            // Of the mean period: the mean of frequencies is not the
            // frequency of it.
            Measure::Freq => period.map(|period| format_si(1.0 / period, "Hz")),
            Measure::Period => period.map(|period| format_si(period, "s")),
            Measure::Duty => duty.map(|duty| format!("{:.1} %", duty * 100.0)),
            Measure::HighWidth => period
                .zip(duty)
                .map(|(period, duty)| format_si(period * duty, "s")),
            Measure::LowWidth => period
                .zip(duty)
                .map(|(period, duty)| format_si(period * (1.0 - duty), "s")),
            Measure::Rise => edge(MEASURE_RISE),
            Measure::Fall => edge(MEASURE_FALL),
            Measure::Thd => values[MEASURE_THD].map(format_distortion),
            Measure::ThdN => values[MEASURE_THD_N].map(format_distortion),
        }
    }

    /// What the markers of the spectrum read, and how far apart they are.
    fn marker_readout(&self, ui: &mut egui::Ui) {
        let marks = &self.spectrum_marks;
        let unit = marks.unit;
        for (idx, reading) in marks.markers.iter().enumerate() {
            match reading {
                Some((frequency, level)) => ui.label(format!(
                    "M{} {}  {level:.1} {unit}",
                    idx + 1,
                    format_si(*frequency, "Hz")
                )),
                None => ui.weak(format!("M{} —", idx + 1)),
            };
            ui.separator();
        }
        if let [Some((f1, l1)), Some((f2, l2))] = marks.markers {
            ui.label(format!("Δf {}", format_si(f2 - f1, "Hz")));
            ui.separator();
            ui.label(format!("ΔL {:.1} dB", l2 - l1));
        }
    }

    /// The menu of what the rows of the traces show.
    fn measure_menu(&mut self, ui: &mut egui::Ui) {
        ui.menu_button("Measure", |ui| {
            for measure in Measure::ALL {
                let mut on = self.measures.contains(&measure);
                if ui
                    .checkbox(&mut on, measure.label())
                    .on_hover_text(measure.hint())
                    .changed()
                {
                    self.measures = Measure::ALL
                        .into_iter()
                        .filter(|of| {
                            if *of == measure {
                                on
                            } else {
                                self.measures.contains(of)
                            }
                        })
                        .collect();
                }
            }
            ui.separator();
            ui.label("Level in");
            for unit in DbUnit::ALL {
                ui.radio_value(&mut self.db_unit, unit, unit.label())
                    .on_hover_text(db_unit_hint(unit));
            }
        })
        .response
        .on_hover_text("What the rows of the channels show.");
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

/// What a spectrum is of: see `App::spectrum_last`.
type SpectrumOf = ((u64, usize, MathOp, usize, analysis::Window), Settings);

/// What the peak of a spectrum is of: the channel, or `MATH_CHANNEL`, its
/// volts to the division as bits, the math, of how many captures the
/// spectrum is the mean, the samples to the piece and the span as bits.
type PeakOf = (
    usize,
    u32,
    MathOp,
    usize,
    usize,
    u64,
    analysis::Window,
    Option<Option<[u64; 2]>>,
);

/// What the markers of the spectrum read, as told: frequency and level in
/// `unit`; and the levels of its cursors.
#[derive(Default)]
struct SpectrumMarks {
    markers: [Option<(f64, f64)>; 2],
    levels: Option<[f32; 2]>,
    unit: &'static str,
}

/// How far a marker of the spectrum reaches for a peak, in points.
const MARKER_REACH: f64 = 4.0;

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.handle_events();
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
                ui.add_enabled_ui(self.auto.is_none(), |ui| self.controls(ui));
            });
        egui::CentralPanel::default().show(ui, |ui| self.scope(ui));

        self.keep_trigger_level();
        self.sync();
    }
}

// ------------------------------------------------------------------ helpers

const ZOOM_HINT: &str = "Shows a part of the screen larger, below it, at a faster time base. \
     What it shows is marked on the screen: drag it there, double click to centre it. Key Z.";

const ACQUIRE_HINT: &str = "What a sample is made of at the time bases the device samples \
     faster for than they need, up to 200 times: the slower ones, from 500 ns per division \
     on.\n\nSample takes the first of them alone: the noise and the spikes there are \
     show, and so does what is too fast, as something slower.\n\nHi-res makes it of all \
     of them with a filter: less noise, more than the eight bits of the ADC, and what is \
     too fast for the rate is kept out. The header of the screen tells how many bits it is \
     worth.\n\nPeak detect shows their mean, and behind it a band from the least to the \
     most of them: a spike too short for the time base still shows. Min, Max and Vpp are \
     of the band. The trigger is of the filtered signal, as with Hi-res.";

const FILTER_HINT: &str = "How well Hi-res keeps out what is too fast for the rate, and Peak \
     detect out of its trigger: the mean of the samples the device took, taken so many \
     times over. Each order holds what is too fast down by 13 dB more, and takes 4 dB more \
     off what is just below half the rate. At 2 MS/s and above the device takes too few \
     samples for it, and it is the plain mean.";

/// The scale at which a signal of these volts takes no more than
/// `AUTO_SPAN_DIVS` and the input is not driven beyond what it takes, and
/// the position that puts its middle on that of the screen.
fn auto_scale(volts: &[f32]) -> (Scale, f32) {
    let min = volts.iter().copied().fold(f32::INFINITY, f32::min);
    let max = volts.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    if min > max {
        return (Scale::V1, 0.0);
    }
    let scale = Scale::ALL
        .into_iter()
        .find(|scale| {
            max - min <= AUTO_SPAN_DIVS * scale.volts()
                && min.abs().max(max.abs()) <= 0.9 * scale.range()
        })
        .unwrap_or(Scale::V5);
    let offset_div = -(min + max) / 2.0 / scale.volts();
    let limit = V_DIVS / 2.0;
    (
        scale,
        ((offset_div * UNITS_PER_DIV).round() / UNITS_PER_DIV).clamp(-limit, limit),
    )
}

/// Of how many samples the spectra can be that a capture is cut into. The
/// most is all of the 20000 of a block that the fast transform takes.
pub const SPECTRUM_POINTS: [usize; 5] = [1024, 2048, 4096, 8192, 16384];

/// The scales of the spectrum, in dB to the division.
pub const SPECTRUM_DB_PER_DIV: [f32; 5] = [1.0, 2.0, 5.0, 10.0, 20.0];

/// What 0 dB of a unit is.
fn db_unit_hint(unit: DbUnit) -> &'static str {
    match unit {
        DbUnit::Dbv => "0 dBV is 1 V RMS.",
        DbUnit::Dbu => "0 dBu is a milliwatt in 600 Ω: 775 mV RMS.",
        DbUnit::Dbm => "0 dBm is a milliwatt in 50 Ω: 224 mV RMS.",
    }
}

const SPECTRUM_POINTS_HINT: &str = "The capture is cut into pieces of so many samples, each \
     half over the one before, and what is shown is the mean of their spectra. The \
     spectrum of noise is noise itself, and so is that of a stream of bits: the mean of \
     many pieces evens it out. Fewer points make more pieces and a calmer spectrum, more \
     points tell frequencies apart that are closer together. With 16384 it is one \
     spectrum of all of the capture. Samples that roll are fewer: theirs is of all there \
     are.";

/// Up to what frequencies the spectrum can be shown, in Hz, if not up to
/// half the sample rate.
pub const SPECTRUM_SPANS: [u32; 19] = [
    10, 20, 50, 100, 200, 500, 1_000, 2_000, 5_000, 10_000, 20_000, 50_000, 100_000, 200_000,
    500_000, 1_000_000, 2_000_000, 5_000_000, 10_000_000,
];

const SPECTRUM_SPAN_HINT: &str = "Up to what frequency the spectrum is shown, from 0 Hz. Full \
     is up to half the sample rate, all that the samples hold. A span does not tell \
     frequencies apart that are closer together: Points does. It stays as it is when the \
     time base changes, and shows all where half the rate is less.";

/// Of how many captures the spectrum can be the mean.
const SPECTRUM_CAPTURES: [usize; 4] = [1, 4, 16, 64];

fn spectrum_captures_label(captures: usize) -> String {
    match captures {
        0 | 1 => "Off".to_owned(),
        captures => format!("{captures} captures"),
    }
}

/// As wide as what `format_volts` makes gets, with a sign and without one,
/// and what `format_math` makes of volts squared.
const WIDEST_VOLTS: &str = "-888 mV";
const WIDEST_VOLTS_POSITIVE: &str = "888 mV";
const WIDEST_MATH: &str = "-88.8888 V²";
/// The same of `format_si` in hertz and in seconds, and of an edge that is
/// too fast to measure.
const WIDEST_HZ: &str = "888.888 kHz";
const WIDEST_SECS: &str = "888.888 ms";
const WIDEST_EDGE: &str = "< 888.888 ns";
/// Where each measurement is in a row of `App::measurements`. The math
/// trace has the first four.
const MEASURE_PP: usize = 0;
const MEASURE_MEAN: usize = 1;
const MEASURE_MIN: usize = 2;
const MEASURE_MAX: usize = 3;
const MEASURE_RMS: usize = 4;
const MEASURE_PERIOD: usize = 5;
const MEASURE_DUTY: usize = 6;
const MEASURE_AC_RMS: usize = 7;
const MEASURE_RISE: usize = 8;
const MEASURE_FALL: usize = 9;
const MEASURE_THD: usize = 10;
const MEASURE_THD_N: usize = 11;
/// In place of a measurement there is none of.
const NO_VALUE: &str = "—";

/// What the table of the measurements is: see `App::readout_table`.
struct ReadoutTable {
    rows: Vec<usize>,
    label: f32,
    columns: Vec<f32>,
    blocks: Vec<std::ops::Range<usize>>,
}

/// Room between the columns of the measurements.
const READOUT_GAP: f32 = 12.0;

/// The measurements the math trace has, in the order of its row.
const MATH_MEASURES: [Measure; 4] = [Measure::Vpp, Measure::Mean, Measure::Min, Measure::Max];

/// As wide as the text of a measurement of a channel gets.
fn widest(measure: Measure) -> &'static str {
    match measure {
        Measure::Vpp | Measure::Rms | Measure::AcRms => WIDEST_VOLTS_POSITIVE,
        Measure::Mean | Measure::Min | Measure::Max => WIDEST_VOLTS,
        Measure::Level => "-88.8 dBV",
        Measure::Freq => WIDEST_HZ,
        Measure::Period | Measure::HighWidth | Measure::LowWidth => WIDEST_SECS,
        Measure::Duty => "100.0 %",
        Measure::Rise | Measure::Fall => WIDEST_EDGE,
        Measure::Thd | Measure::ThdN => "88.88 % (-88.8 dB)",
    }
}

/// What THD and THD+N need to be measured.
const DISTORTION_NEEDS: &str = "Needs at least six whole periods of the signal on the screen.";

/// A distortion, a part of the fundamental, as a percent and in dB of it:
/// `0.53 % (-45.5 dB)`. With three digits at most, the last of them less
/// than the noise of the measurement.
fn format_distortion(ratio: f64) -> String {
    let percent = ratio * 100.0;
    let decimals = match percent {
        p if p < 10.0 => 2,
        p if p < 100.0 => 1,
        _ => 0,
    };
    match DbUnit::Dbv.level(ratio) {
        Some(db) => format!("{percent:.decimals$} % ({db:.1} dB)"),
        None => format!("{percent:.decimals$} %"),
    }
}

/// Formats a value in a base unit with a fitting prefix: `0.0123` V as
/// `12.30 mV`.
fn format_si(value: f64, unit: &str) -> String {
    const PREFIXES: [(f64, &str); 6] = [
        (1e6, "M"),
        (1e3, "k"),
        (1.0, ""),
        (1e-3, "m"),
        (1e-6, "µ"),
        (1e-9, "n"),
    ];
    let abs = value.abs();
    let (factor, prefix) = PREFIXES
        .iter()
        // What rounds to a thousand of a prefix is one of the next: no
        // `1000.0 Hz` between `999.9 Hz` and `1.000 kHz`.
        .find(|(factor, _)| abs >= *factor * 0.99995)
        .copied()
        .unwrap_or(if abs == 0.0 { (1.0, "") } else { (1e-9, "n") });
    let scaled = value / factor;
    let decimals = if scaled.abs() >= 100.0 {
        1
    } else if scaled.abs() >= 10.0 {
        2
    } else {
        3
    };
    format!("{:.*} {}{}", decimals, scaled, prefix, unit)
}

/// A value of the math trace: volts, or volts squared.
fn format_math(value: f32, unit: &str) -> String {
    if unit == "V" {
        return format_volts(value);
    }
    let abs = value.abs();
    let decimals = if abs >= 100.0 {
        0
    } else if abs >= 1.0 {
        2
    } else {
        4
    };
    format!("{:.*} {}", decimals, value, unit)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn si() {
        assert_eq!(format_si(999.94, "Hz"), "999.9 Hz");
        assert_eq!(format_si(999.96, "Hz"), "1.000 kHz");
        assert_eq!(format_si(1000.2, "Hz"), "1.000 kHz");
        assert_eq!(format_si(0.99996e-3, "s"), "1.000 ms");
        assert_eq!(format_si(12.5e6, "Hz"), "12.50 MHz");
        assert_eq!(format_si(0.0, "s"), "0.000 s");
        assert_eq!(format_si(-2.5e-9, "s"), "-2.500 ns");
    }

    #[test]
    fn distortion_text() {
        assert_eq!(format_distortion(0.0053), "0.53 % (-45.5 dB)");
        assert_eq!(format_distortion(0.4288), "42.9 % (-7.4 dB)");
        assert_eq!(format_distortion(1.5), "150 % (3.5 dB)");
        assert_eq!(format_distortion(0.0), "0.00 %");
        for ratio in [1e-5, 0.0123, 0.0999, 0.5, 9.99] {
            assert!(format_distortion(ratio).len() <= widest(Measure::Thd).len());
        }
    }

    #[test]
    fn auto_scales() {
        // The calibration output through a x10 probe: 0 to 0.2 V.
        assert_eq!(auto_scale(&[0.0, 0.2]), (Scale::Mv50, -2.0));
        // 0 to 3.3 V: six divisions of 1 V take it.
        assert_eq!(auto_scale(&[0.0, 3.3]), (Scale::V1, -1.64));
        // A small signal on 3 V: the gain that takes 3 V, moved down.
        let (scale, offset_div) = auto_scale(&[2.99, 3.01]);
        assert_eq!((scale, offset_div), (Scale::V1, -3.0));
        // Clipped either way at the gain that takes the most.
        assert_eq!(auto_scale(&[-5.2, 5.2]), (Scale::V5, 0.0));
        assert_eq!(auto_scale(&[]), (Scale::V1, 0.0));
    }
}
