//! What another program does at the window, through the MCP server: the
//! tools it has, and what each does with the `App`.
//!
//! A tool does what a button or a control does, through the same code, and
//! is answered where the events of the worker are taken: nothing here
//! waits. What takes its time, a capture or a connection, is kept in
//! `Remote::waiting` and answered by a later frame.
//!
//! The settings as JSON, read and set, are of a `State` alone and have
//! tests.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::egui;
use rusty6022_lib::Scale;
use rusty6022_lib::calibration::GAINS;
use rusty6022_lib::decimate::CIC_ORDERS;
use rusty6022_lib::protocol::cal_frequency_byte;
use serde_json::{Map, Value, json};

use super::readout::{flat_values, named_values, thd_n_band};
use super::{App, Link, VERSION};
use crate::analysis::{self, MathOp, SPECTRUM_POINTS, Spectrum, Window};
use crate::device::AcquireMode;
use crate::export;
use crate::generator::{FREQUENCIES, Waveform};
use crate::mcp::{Answer, Call, Content, Server};
use crate::measure::{Measure, ThdNLimit};
use crate::screen::MATH_CHANNEL;
use crate::settings::{
    ADC_RATES, Acquisition, Coupling, H_DIVS, Label, NUM_CHANNELS, Probe, Settings, TimeScale,
    TriggerMode, TriggerSlope, V_DIVS,
};
use crate::state::{State, View};

/// What a client is told of the server when it connects.
const INSTRUCTIONS: &str = "Controls Rusty6022, an oscilloscope program for the Hantek \
     DSO-6022BE/BL: two channels, 8 bits, up to 30 MS/s. Every tool call shows in the window \
     as if the user had done it. Typical order: `connect` (with `virtual` for a simulated \
     scope when there is no hardware); `set` the channels, the time base and the trigger, \
     or `acquire` with mode `auto` to find them; then `acquire` with mode `single`, or \
     `run` and `wait_for_capture`; then `get_measurements`, `get_samples` or `screenshot`. \
     `get_state` returns all settings and the capture status.";

/// How long a tool waits for what it asked for, in seconds, unless told
/// with `timeout_s`, and the most it can be told: less than the server
/// gives the window to answer.
const TIMEOUT_S: f64 = 10.0;
const TIMEOUT_MOST_S: f64 = 50.0;

/// How many rows of samples `get_samples` gives unless told, and at most:
/// they are for something that reads them, a few thousand tokens each
/// hundred.
const POINTS: u64 = 500;
const POINTS_MOST: u64 = 5000;

/// How many peaks of a spectrum `get_spectrum` tells unless told, and at
/// most.
const PEAKS: usize = 10;
const PEAKS_MOST: usize = 100;

/// How long after a port could not be had it is tried again.
const RETRY: Duration = Duration::from_secs(2);

/// What the command line told of the server, for this run.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// On or off whatever is remembered.
    pub forced: Option<bool>,
    pub port: u16,
}

/// The MCP server of the window.
pub(super) struct Remote {
    options: Options,
    server: Option<Server>,
    /// Why there is none though it is on.
    error: Option<String>,
    /// When to try again for one: the port may be free by then.
    retry: Option<Instant>,
    /// Calls that are answered once what they asked for has happened.
    waiting: Vec<Waiting>,
}

struct Waiting {
    call: Call,
    wait: Wait,
    /// When it is answered whatever happened.
    until: Instant,
}

/// What a call waits for.
enum Wait {
    /// A device connected, or not.
    Linked,
    Unlinked,
    /// The single capture, after so many: a stop without one more is
    /// not it.
    Single(u64),
    /// Auto through with finding settings.
    Auto,
    /// A capture after so many, made with the settings as they are.
    Capture(u64),
    /// The zeros found, or not.
    Zeroed,
}

fn ended(what: &str, fault: Option<&str>) -> String {
    match fault {
        Some(fault) => format!("{what} {fault}"),
        None => what.to_owned(),
    }
}

/// What a tool does with a call.
enum Reply {
    Now(Vec<Content>),
    When(Wait),
}

impl Remote {
    pub(super) fn new(options: Options) -> Self {
        Self {
            options,
            server: None,
            error: None,
            retry: None,
            waiting: Vec::new(),
        }
    }

    /// Whether the command line has it on or off, and not the box.
    pub(super) fn forced(&self) -> Option<bool> {
        self.options.forced
    }

    /// Where it is to be reached, if it is.
    pub(super) fn url(&self) -> Option<String> {
        self.server.as_ref().map(Server::url)
    }

    pub(super) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
}

fn text(value: &Value) -> Vec<Content> {
    vec![Content::Text(value.to_string())]
}

impl App {
    /// Has the server be there or not, as it is set, and takes its calls.
    pub(super) fn handle_remote(&mut self, ctx: &egui::Context) {
        let wanted = self.remote.options.forced.unwrap_or(self.prefs.mcp);
        if !wanted {
            // Calls that wait are dropped: their clients are told that
            // the server was turned off.
            self.remote.server = None;
            self.remote.error = None;
            self.remote.retry = None;
            self.remote.waiting.clear();
            return;
        }
        // A port that is taken is tried again now and then: the program
        // that has it may end, and with `--mcp` the box is not there to
        // turn it off and on again.
        let now = Instant::now();
        if self.remote.server.is_none() && self.remote.retry.is_none_or(|retry| now >= retry) {
            let wake = ctx.clone();
            let port = self.remote.options.port;
            match Server::start(port, tools(), INSTRUCTIONS, move || wake.request_repaint()) {
                Ok(server) => {
                    log::info!("MCP server at {}", server.url());
                    self.remote.server = Some(server);
                    self.remote.error = None;
                    self.remote.retry = None;
                }
                Err(error) => {
                    let error = format!("Port {port}: {error}");
                    // Once, not with each try.
                    if self.remote.error.as_ref() != Some(&error) {
                        log::warn!("MCP server: {error}");
                    }
                    self.remote.error = Some(error);
                    self.remote.retry = Some(now + RETRY);
                }
            }
        }
        // Drawn again for the next try, if for nothing else.
        if let Some(retry) = self.remote.retry {
            ctx.request_repaint_after(retry.saturating_duration_since(now));
        }
        let calls: Vec<Call> = match &self.remote.server {
            Some(server) => server.calls().collect(),
            None => Vec::new(),
        };
        for call in calls {
            // Not what the client was told already was not done.
            if !call.given_up() {
                self.call(ctx, call);
            }
        }
        self.answer_waiting(ctx);
    }

    fn call(&mut self, ctx: &egui::Context, call: Call) {
        // Answered by whatever makes the picture, once it has.
        if call.tool == "screenshot" {
            return self.remote_screenshot(ctx, call);
        }
        // Before the tool does anything: a call that is refused for its
        // time is to have done nothing.
        let secs = match call.arguments.get("timeout_s") {
            Some(secs) => match number(secs, "timeout_s", 0.0..=TIMEOUT_MOST_S) {
                Ok(secs) => secs,
                Err(fault) => return call.answer(Err(fault)),
            },
            None => TIMEOUT_S,
        };
        match self.tool(&call.tool, &call.arguments) {
            Ok(Reply::Now(content)) => call.answer(Ok(content)),
            Ok(Reply::When(wait)) => self.remote.waiting.push(Waiting {
                call,
                wait,
                until: Instant::now() + Duration::from_secs_f64(secs),
            }),
            Err(fault) => call.answer(Err(fault)),
        }
    }

    fn tool(&mut self, tool: &str, arguments: &Value) -> Result<Reply, String> {
        match tool {
            "get_state" => Ok(Reply::Now(text(&self.state_json(true)))),
            "connect" => {
                let map = object(arguments, "connect", &["virtual", "timeout_s"])?;
                let virtual_device = match map.get("virtual") {
                    Some(value) => boolean(value, "virtual")?,
                    None => false,
                };
                if self.link != Link::Disconnected {
                    return Err(
                        "A device is already connected. Call `disconnect` first.".to_owned()
                    );
                }
                self.connect(virtual_device);
                Ok(Reply::When(Wait::Linked))
            }
            "disconnect" => {
                if self.link == Link::Disconnected {
                    return Ok(Reply::Now(text(&self.state_json(false))));
                }
                self.disconnect();
                Ok(Reply::When(Wait::Unlinked))
            }
            "acquire" => self.remote_acquire(arguments),
            "set" => {
                if self.auto.running() {
                    return Err(
                        "Auto is running. Wait for it to finish, or call `acquire` with mode `stop`."
                            .to_owned(),
                    );
                }
                // All of it or none.
                let mut prefs = self.prefs.clone();
                set(&mut prefs, arguments)?;
                self.prefs = prefs;
                // A level that was set is where it was put: it is not to
                // go along with a scale set in the same call.
                if arguments.get("trigger").is_some_and(|trigger| {
                    trigger.get("level_v").is_some() || trigger.get("level_div").is_some()
                }) {
                    self.trigger_of = None;
                }
                // So the place of the zoom, with a time base set in the
                // same call.
                if arguments
                    .get("zoom")
                    .is_some_and(|zoom| zoom.get("position_div").is_some())
                {
                    self.zoom_of_scale = self.prefs.settings.time_scale;
                }
                // Now, not at the end of the draw: the answer is to tell
                // the level as it is after it went along with its source.
                self.keep_trigger_level();
                // And the zoom of a time base it can have.
                self.keep_zoom();
                Ok(Reply::Now(text(&settings_json(&self.prefs))))
            }
            "preset" => {
                let map = object(arguments, "preset", &["action", "name"])?;
                let name = || {
                    map.get("name")
                        .and_then(Value::as_str)
                        .ok_or("name is required: the name of the preset.".to_owned())
                };
                match map.get("action").and_then(Value::as_str) {
                    Some("list") => {}
                    Some("load") => {
                        self.load_preset(name()?)?;
                        self.keep_trigger_level();
                        self.keep_zoom();
                        return Ok(Reply::Now(text(&settings_json(&self.prefs))));
                    }
                    Some("save") => self.save_preset(name()?)?,
                    Some("delete") => self.delete_preset(name()?)?,
                    _ => {
                        return Err("action must be one of: list, load, save, delete.".to_owned());
                    }
                }
                let built_in: Vec<_> = crate::state::BUILT_INS
                    .iter()
                    .map(|(name, _)| *name)
                    .collect();
                Ok(Reply::Now(text(
                    &json!({"presets": self.preset_names(), "built_in": built_in}),
                )))
            }
            "wait_for_capture" => {
                object(arguments, "wait_for_capture", &["timeout_s"])?;
                self.capturing()?;
                Ok(Reply::When(Wait::Capture(self.captures)))
            }
            "calibrate_zero" => {
                let map = object(arguments, "calibrate_zero", &["forget", "timeout_s"])?;
                if !self.connected() {
                    return Err("No device is connected. Call `connect` first.".to_owned());
                }
                if map
                    .get("forget")
                    .map(|value| boolean(value, "forget"))
                    .transpose()?
                    == Some(true)
                {
                    if self.zeroing {
                        return Err(
                            "Zero calibration is in progress. Retry after it finishes.".to_owned()
                        );
                    }
                    self.forget_zero();
                    return Ok(Reply::Now(text(&self.zeros_json())));
                }
                if !self.has_serial() {
                    return Err(
                        "This device reports no serial number to store the zero calibration under."
                            .to_owned(),
                    );
                }
                if self.prefs.settings.enabled_channels().is_empty() {
                    return Err("No channel is enabled. Enable ch1 with `set`.".to_owned());
                }
                if !self.calibrate_zero() {
                    return Err("Zero calibration is already in progress.".to_owned());
                }
                Ok(Reply::When(Wait::Zeroed))
            }
            "get_measurements" => self.remote_measurements().map(Reply::Now),
            "get_samples" => self.remote_samples(arguments).map(Reply::Now),
            "get_spectrum" => self.remote_spectrum(arguments).map(Reply::Now),
            other => Err(format!("Unknown tool `{other}`.")),
        }
    }

    /// Whether captures are to come.
    fn capturing(&self) -> Result<(), String> {
        if !self.connected() {
            return Err("No device is connected. Call `connect` first.".to_owned());
        }
        if self.mode == AcquireMode::Stop {
            return Err("Capturing is stopped. Call `acquire` first.".to_owned());
        }
        Ok(())
    }

    fn remote_acquire(&mut self, arguments: &Value) -> Result<Reply, String> {
        let map = object(arguments, "acquire", &["mode", "timeout_s"])?;
        let mode = map
            .get("mode")
            .and_then(Value::as_str)
            .ok_or("mode must be one of: run, stop, single, auto.")?;
        if mode == "stop" {
            self.end_auto();
            self.mode = AcquireMode::Stop;
            return Ok(Reply::Now(text(&self.state_json(false))));
        }
        if !self.connected() {
            return Err("No device is connected. Call `connect` first.".to_owned());
        }
        if self.prefs.settings.enabled_channels().is_empty() {
            return Err("No channel is enabled. Enable ch1 with `set`.".to_owned());
        }
        if self.auto.running() {
            return Err(
                "Auto is running. Wait for it to finish, or call `acquire` with mode `stop`."
                    .to_owned(),
            );
        }
        match mode {
            "run" => {
                self.mode = AcquireMode::Run;
                Ok(Reply::Now(text(&self.state_json(false))))
            }
            "single" => {
                self.single();
                Ok(Reply::When(Wait::Single(self.captures)))
            }
            "auto" => {
                self.auto_set();
                Ok(Reply::When(Wait::Auto))
            }
            other => Err(format!(
                "mode: `{other}` is not valid. Use one of: run, stop, single, auto."
            )),
        }
    }

    /// Answers the calls whose wait is over, one way or the other.
    fn answer_waiting(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        for waiting in std::mem::take(&mut self.remote.waiting) {
            if let Some(answer) = self.waited(&waiting.wait) {
                waiting.call.answer(answer);
            } else if now >= waiting.until {
                let what = match waiting.wait {
                    Wait::Linked => "The device is not connected yet.",
                    Wait::Unlinked => "The device is not disconnected yet.",
                    Wait::Single(_) => {
                        "No capture yet: the signal has not crossed the trigger level. The \
                         program is still waiting for it. Call `get_state` to see whether \
                         it has stopped, or `acquire` with mode `stop` to cancel."
                    }
                    Wait::Auto => "Auto has not finished yet and is still running.",
                    Wait::Zeroed => "Zero calibration has not finished yet.",
                    Wait::Capture(_) => {
                        "No capture yet. In trigger mode Normal, a capture is taken only \
                         when the signal crosses the trigger level."
                    }
                };
                waiting.call.answer(Err(what.to_owned()));
            } else {
                // Looked at again when its time is over, if nothing else
                // has the window drawn before.
                ctx.request_repaint_after(waiting.until - now);
                self.remote.waiting.push(waiting);
            }
        }
    }

    /// The answer to a call that waited, if what it waited for is there.
    fn waited(&self, wait: &Wait) -> Option<Answer> {
        let done = match wait {
            Wait::Linked => match &self.link {
                Link::Connecting => false,
                Link::Connected(_) => true,
                Link::Disconnected => {
                    let fault = self.error.clone();
                    return Some(Err(
                        fault.unwrap_or_else(|| "The device is not connected.".to_owned())
                    ));
                }
            },
            Wait::Unlinked => self.link == Link::Disconnected,
            _ if !self.connected() => {
                return Some(Err("The device was disconnected.".to_owned()));
            }
            Wait::Zeroed => {
                if self.zeroing {
                    return None;
                }
                return Some(match &self.error {
                    Some(fault) => Err(fault.clone()),
                    None => Ok(text(&self.zeros_json())),
                });
            }
            Wait::Single(after) => {
                // The capture first, as below.
                if self.captures <= *after && self.mode == AcquireMode::Stop {
                    return Some(Err(
                        self.ended("Capturing stopped before a capture was taken.")
                    ));
                }
                self.mode == AcquireMode::Stop
            }
            Wait::Auto => {
                if self.auto.cut_short() {
                    return Some(Err(self.ended("Auto was stopped before it found settings.")));
                }
                !self.auto.running()
            }
            Wait::Capture(after) => {
                let settings = &self.prefs.settings;
                let came = self.captures > *after
                    && self.frame.as_ref().is_some_and(|frame| {
                        frame.config == settings.config()
                            && frame
                                .signals
                                .is_none_or(|signals| signals == settings.signals)
                    });
                // The capture first: with the trigger mode Single it and
                // the stop after it are taken in one draw.
                if !came && self.mode == AcquireMode::Stop {
                    return Some(Err("Capturing has stopped.".to_owned()));
                }
                came
            }
        };
        done.then(|| Ok(text(&self.state_json(false))))
    }

    /// What a call is told that waited for something that was ended and
    /// did not come: `what`, and the error there is, which may be why.
    fn ended(&self, what: &str) -> String {
        ended(what, self.error.as_deref())
    }

    /// The zeros there are for the device that is connected: what it
    /// samples at 0 V, in steps of the ADC, of each channel and gain.
    fn zeros_json(&self) -> Value {
        let Some(zeros) = self.zeros() else {
            return json!({"zeros": null});
        };
        let mut channels = Map::new();
        for channel in 0..NUM_CHANNELS {
            let mut gains = Map::new();
            for (index, gain) in GAINS.into_iter().enumerate() {
                let mut found = Map::new();
                for (speed, name) in ["below_30_msps", "at_30_msps"].into_iter().enumerate() {
                    if let Some(steps) = zeros.at(speed == 1, index, channel) {
                        found.insert(name.to_owned(), num(steps));
                    }
                }
                if !found.is_empty() {
                    gains.insert(format!("x{gain}"), Value::Object(found));
                }
            }
            if !gains.is_empty() {
                channels.insert(format!("ch{}", channel + 1), Value::Object(gains));
            }
        }
        json!({"zeros": channels})
    }

    /// The device, how capturing goes and, with `settings`, what the
    /// controls are set to.
    fn state_json(&self, settings: bool) -> Value {
        let device = match &self.link {
            Link::Disconnected => json!({"link": "disconnected"}),
            Link::Connecting => json!({"link": "connecting", "busy_with": self.connecting}),
            Link::Connected(connected) => json!({
                "link": "connected",
                "name": connected.name,
                "details": connected.details(),
                "virtual": connected.is_virtual(),
                "zero_calibrated": self.zeros().is_some(),
            }),
        };
        let clipped: Vec<String> = (0..NUM_CHANNELS)
            .filter(|idx| {
                self.clipped_lately[*idx] > 0 && self.prefs.settings.channels[*idx].enabled
            })
            .map(|idx| format!("ch{}", idx + 1))
            .collect();
        let mut state = json!({
            "version": VERSION,
            "device": device,
            "acquisition": {
                "mode": match self.mode {
                    AcquireMode::Stop => "stop",
                    AcquireMode::Run => "run",
                    AcquireMode::Single => "single",
                },
                "finding_settings": self.auto.running(),
                "state": self.scope_state().0,
                "captures": self.captures,
                "captures_per_s": num(self.rate),
                "sample_rate_hz": self.prefs.settings.sampling().rate,
                "adc_sample_rate_hz": self.prefs.settings.sampling().raw_rate(),
                "roll": self.prefs.settings.roll(),
                "clipped": clipped,
                "aliasing_likely": self.aliased_lately > 0,
            },
            "error": self.error,
            "notice": self.notice,
        });
        if settings {
            state["settings"] = settings_json(&self.prefs);
        }
        state
    }

    /// Every measurement of each trace of the last capture.
    fn remote_measurements(&mut self) -> Result<Vec<Content>, String> {
        self.decode_shown();
        if self.traces.is_empty() {
            return Err("No capture yet. Call `acquire` first.".to_owned());
        }
        let math = self.math_trace();
        let mut traces = Map::new();
        for (channel, values) in self.measurements(math.as_ref(), true) {
            let mut of: Map<String, Value> = named_values(&values, channel == MATH_CHANNEL)
                .into_iter()
                .map(|(name, value)| (name.to_owned(), json!(value)))
                .collect();
            if channel == MATH_CHANNEL {
                of.insert(
                    "unit".to_owned(),
                    json!(math.as_ref().map(|math| math.unit)),
                );
                traces.insert("math".to_owned(), Value::Object(of));
                continue;
            }
            if let Some(trace) = self.trace_of(channel) {
                let secs = self.prefs.settings.time_scale.secs() / trace.per_div as f64;
                of.insert("sample_interval_s".to_owned(), json!(secs));
            }
            of.insert(
                "clipped".to_owned(),
                json!(self.clipped_lately[channel - 1] > 0),
            );
            let (droop, beyond, left_out) = flat_values(&values);
            of.insert(
                "droop_db".to_owned(),
                json!(droop.map(|droop| num(droop as f32))),
            );
            of.insert("beyond_flat".to_owned(), json!(beyond));
            of.insert("thd_harmonics_left_out".to_owned(), json!(left_out));
            of.insert(
                "thd_n_band_hz".to_owned(),
                // To a thousandth of a Hz: 50 kHz is not 49999.99999999999.
                json!(
                    thd_n_band(&values)
                        .map(|(low, high)| [low, high].map(|hz| (hz * 1e3).round() / 1e3))
                ),
            );
            traces.insert(format!("ch{channel}"), Value::Object(of));
        }
        Ok(text(&json!({
            "capture": self.captures,
            "triggered": self.triggered,
            "sample_rate_hz": self.frame.as_ref().map(|frame| frame.config.sampling.rate),
            "aliasing_likely": self.aliased_lately > 0,
            "traces": traces,
        })))
    }

    /// The samples on the screen as the CSV of the export: thinned, or
    /// whole into a file.
    fn remote_samples(&mut self, arguments: &Value) -> Result<Vec<Content>, String> {
        let map = object(arguments, "get_samples", &["max_points", "path"])?;
        let most = match map.get("max_points") {
            Some(most) => number(most, "max_points", 1.0..=POINTS_MOST as f64)? as usize,
            None => POINTS as usize,
        };
        let path = path_of(map)?;
        self.decode_shown();
        if self.traces.is_empty() {
            return Err("No capture yet. Call `acquire` first.".to_owned());
        }
        let math = self.math_trace();
        let csv = export::csv(&self.traces, &self.prefs.settings, math.as_ref());
        let rows = csv.lines().count().saturating_sub(1);
        if let Some(path) = path {
            std::fs::write(&path, csv).map_err(|error| format!("{}: {error}", path.display()))?;
            return Ok(vec![Content::Text(format!(
                "Wrote {rows} rows to {}",
                path.display()
            ))]);
        }
        // Every so many of them: what is between is left out, a spike
        // too. The file has all.
        let step = rows.div_ceil(most).max(1);
        let mut lines = csv.lines();
        let mut thinned = lines.next().unwrap_or_default().to_owned();
        for line in lines.step_by(step) {
            thinned.push('\n');
            thinned += line;
        }
        let mut content = vec![Content::Text(thinned)];
        if step > 1 {
            content.push(Content::Text(format!(
                "Every {step}th of {rows} samples. `path` writes all of them to a file."
            )));
        }
        Ok(content)
    }

    /// The spectrum of a trace of the last capture: its highest peaks, and
    /// all of it into a file. Made here of what was asked, whatever the
    /// view of the spectrum shows, with the points and the window of that
    /// unless told.
    fn remote_spectrum(&mut self, arguments: &Value) -> Result<Vec<Content>, String> {
        let keys = [
            "source",
            "points",
            "window",
            "max_frequency_hz",
            "peaks",
            "path",
        ];
        let map = object(arguments, "get_spectrum", &keys)?;
        let points = match map.get("points") {
            Some(value) => {
                let points = number(value, "points", 0.0..=f64::MAX)?;
                nearest(points, &SPECTRUM_POINTS, |points| points as f64, "points")?
            }
            None => self.prefs.spectrum_points,
        };
        let window = match map.get("window") {
            Some(value) => choice(value, "window", &Window::ALL, Window::name)?,
            None => self.prefs.spectrum_window,
        };
        let count = match map.get("peaks") {
            Some(value) => number(value, "peaks", 0.0..=PEAKS_MOST as f64)? as usize,
            None => PEAKS,
        };
        let path = path_of(map)?;
        self.decode_shown();
        if self.traces.is_empty() {
            return Err("No capture yet. Call `acquire` first.".to_owned());
        }
        let math = self.math_trace();
        let (name, trace, per_div, unit) = match map.get("source").map(Value::as_str) {
            Some(Some("math")) => {
                let math = math
                    .as_ref()
                    .ok_or("No math trace. Enable both channels and set `math`.")?;
                ("math", &math.trace, math.per_div, math.unit)
            }
            Some(Some(name @ ("ch1" | "ch2"))) => {
                let channel = if name == "ch1" { 1 } else { 2 };
                let trace = self
                    .trace_of(channel)
                    .ok_or_else(|| format!("No capture yet for {name}."))?;
                (name, trace, self.volts_of(channel).per_div, "V")
            }
            // The first there is.
            None => {
                let trace = &self.traces[0];
                let name = if trace.channel == 1 { "ch1" } else { "ch2" };
                (name, trace, self.volts_of(trace.channel).per_div, "V")
            }
            Some(_) => return Err(format!("source must be one of: {}.", SOURCES.join(", "))),
        };
        // Of all that was captured, not of the screen alone, in the unit
        // of the trace at the probe: as the view has it.
        let values: Vec<f32> = trace.whole.iter().map(|div| div * per_div).collect();
        let rate = trace.per_div as f64 / self.prefs.settings.time_scale.secs();
        let spectrum = analysis::spectrum_of_pieces(&values, rate, points, window)
            .ok_or("Too few samples for a spectrum.")?;
        let nyquist = spectrum.step * (spectrum.db.len() - 1) as f64;
        let most = match map.get("max_frequency_hz") {
            Some(value) => number(value, "max_frequency_hz", 0.0..=f64::MAX)?.min(nyquist),
            None => nyquist,
        };
        let peaks: Vec<Value> = peaks(&spectrum, count, most)
            .into_iter()
            .map(|(hz, level)| json!({"frequency_hz": hz, "level": num(level)}))
            .collect();
        let mut told = json!({
            "source": name,
            // Of the RMS value of a sine of that frequency.
            "level_unit": if unit == "V" { "dBV" } else { "dB of 1 V² RMS" },
            "sample_rate_hz": rate,
            "step_hz": spectrum.step,
            "max_frequency_hz": most,
            "window": window.name(),
            "samples": values.len(),
            "pieces": analysis::pieces(values.len(), points),
            "peaks": peaks,
        });
        if let Some(path) = path {
            let mut csv = "frequency_hz,level\n".to_owned();
            for (bin, level) in spectrum.db.iter().enumerate() {
                let hz = bin as f64 * spectrum.step;
                if hz > most {
                    break;
                }
                csv += &format!("{hz},{level:.2}\n");
            }
            std::fs::write(&path, csv).map_err(|error| format!("{}: {error}", path.display()))?;
            told["written_to"] = json!(path);
        }
        Ok(text(&told))
    }

    /// A picture of the screen or of the window, as it is drawn next.
    fn remote_screenshot(&mut self, ctx: &egui::Context, call: Call) {
        let asked = object(&call.arguments, "screenshot", &["area", "path"]).and_then(|map| {
            let rect = match map.get("area").and_then(Value::as_str) {
                None | Some("screen") => self
                    .screen_rect
                    .ok_or("The screen has not been drawn yet. Retry.")?,
                Some("window") => egui::Rect::EVERYTHING,
                Some(other) => {
                    return Err(format!(
                        "area: `{other}` is not valid. Use `screen` or `window`."
                    ));
                }
            };
            Ok((rect, path_of(map)?))
        });
        let (rect, path) = match asked {
            Ok(asked) => asked,
            Err(fault) => return call.answer(Err(fault)),
        };
        let pixels_per_point = ctx.pixels_per_point();
        ctx.request_screenshot(move |shot| {
            let answer = export::png(&shot, rect, pixels_per_point).and_then(|file| match path {
                Some(path) => std::fs::write(&path, file)
                    .map(|()| vec![Content::Text(format!("Wrote {}", path.display()))])
                    .map_err(|error| format!("{}: {error}", path.display())),
                None => Ok(vec![Content::Png(file)]),
            });
            call.answer(answer);
        });
    }
}

/// The `count` highest peaks of a spectrum at `most` Hz or below, the
/// highest first: where it is higher than at both sides, with the
/// frequency and the level set right as those of a marker are.
fn peaks(spectrum: &Spectrum, count: usize, most: f64) -> Vec<(f64, f32)> {
    let db = &spectrum.db;
    let mut tops: Vec<usize> = (1..db.len().saturating_sub(1))
        .filter(|&bin| db[bin] > db[bin - 1] && db[bin] >= db[bin + 1])
        .filter(|&bin| bin as f64 * spectrum.step <= most)
        .collect();
    tops.sort_by(|&a, &b| db[b].total_cmp(&db[a]));
    tops.into_iter()
        .take(count)
        .filter_map(|bin| spectrum.peak_near(bin as f64 * spectrum.step, 0))
        .collect()
}

// ------------------------------------------------------- settings as JSON

/// A number as it is written, not with the digits a float of 32 bits has
/// as one of 64.
fn num(value: f32) -> Value {
    json!(decimal(value))
}

/// The number `value` is told as: widened as it is, 0.02 is
/// 0.019999999552965164.
fn decimal(value: f32) -> f64 {
    value.to_string().parse().unwrap_or(value as f64)
}

/// The volts to the division of a channel as the window tells them, with
/// the probe in them.
fn shown_volts(scale: Scale, probe: Probe) -> f64 {
    let volts = scale.volts().to_string().parse::<f64>().unwrap_or(0.0);
    (volts * probe.factor() as f64 * 1e6).round() / 1e6
}

fn source_name(source: usize) -> String {
    match source {
        MATH_CHANNEL => "math".to_owned(),
        channel => format!("ch{channel}"),
    }
}

fn names<T: Copy>(all: &[T], name: impl Fn(T) -> &'static str) -> Vec<&'static str> {
    all.iter().map(|value| name(*value)).collect()
}

/// What the controls are set to, as `set` takes it.
pub(super) fn settings_json(prefs: &State) -> Value {
    let settings = &prefs.settings;
    let mut map = Map::new();
    for (idx, channel) in settings.channels.iter().enumerate() {
        let signal = &settings.signals[idx];
        map.insert(
            format!("ch{}", idx + 1),
            json!({
                "enabled": channel.enabled,
                "volts_per_div": shown_volts(channel.scale, channel.probe),
                "position_div": num(channel.offset_div),
                "probe": channel.probe.label(),
                "coupling": channel.coupling.label(),
                "signal": {
                    "waveform": signal.waveform.name(),
                    "frequency_hz": signal.frequency,
                    "amplitude_v": signal.amplitude,
                    "offset_v": signal.offset,
                    "thd_percent": signal.thd,
                    "noise_steps": num(signal.noise),
                },
            }),
        );
    }
    let (zero, per_div) = settings.trigger_scale();
    let rest = json!({
        "time_per_div": settings.time_scale.secs(),
        "time_position_div": num(settings.time_offset_div),
        "trigger": {
            "source": source_name(settings.trigger_source),
            "source_used": source_name(settings.trigger_channel()),
            "slope": settings.trigger_slope.label(),
            "mode": settings.trigger_mode.label(),
            "level_v": num((settings.trigger_level_div - zero) * per_div),
            "level_div": num(settings.trigger_level_div),
        },
        "acquisition": settings.acquisition.label(),
        "hi_res_order": settings.hi_res_order,
        "hi_res_flat": settings.hi_res_flat,
        "adc_rate_hz": match settings.adc_rate {
            Some(rate) => json!(rate),
            None => json!("max"),
        },
        "math": settings.math.name(),
        "cal_frequency_hz": settings.cal_frequency,
        "ac_mod": settings.ac_mod,
        "view": prefs.view.name(),
        "zoom": {
            "on": prefs.zoom_on,
            "time_per_div": prefs.zoom.time_scale.secs(),
            "position_div": num(prefs.zoom.centre_div),
        },
        "measures": names(&prefs.measures, Measure::name),
        "thd_n_limit_hz": match prefs.thd_n_limit.hz() {
            Some(hz) => json!(hz),
            None => json!("none"),
        },
        "smooth": prefs.smooth,
    });
    if let Value::Object(rest) = rest {
        map.extend(rest);
    }
    Value::Object(map)
}

/// `value` as an object with no keys but `keys`: one that is not known is
/// most likely one that was meant and written wrong.
fn object<'a>(
    value: &'a Value,
    what: &str,
    keys: &[&str],
) -> Result<&'a Map<String, Value>, String> {
    let map = value
        .as_object()
        .ok_or_else(|| format!("{what} must be an object with any of: {}.", keys.join(", ")))?;
    match map.keys().find(|key| !keys.contains(&key.as_str())) {
        Some(key) => Err(format!(
            "{what}: unknown key `{key}`. Valid keys: {}.",
            keys.join(", ")
        )),
        None => Ok(map),
    }
}

fn boolean(value: &Value, what: &str) -> Result<bool, String> {
    value
        .as_bool()
        .ok_or_else(|| format!("{what} must be true or false."))
}

fn number(value: &Value, what: &str, range: std::ops::RangeInclusive<f64>) -> Result<f64, String> {
    value
        .as_f64()
        .filter(|number| range.contains(number))
        .ok_or_else(|| {
            // Without an upper limit, f64::MAX is not one to print.
            if *range.end() == f64::MAX {
                format!("{what} must be a number, {} or greater.", range.start())
            } else {
                format!(
                    "{what} must be a number from {} to {}.",
                    range.start(),
                    range.end()
                )
            }
        })
}

/// The limits of THD+N there are, in Hz.
fn limits_hz() -> Vec<u32> {
    ThdNLimit::ALL
        .into_iter()
        .filter_map(ThdNLimit::hz)
        .collect()
}

/// The one of `all` that `name` gives the name `value` is, whatever its
/// case.
fn choice<T: Copy>(
    value: &Value,
    what: &str,
    all: &[T],
    name: impl Fn(T) -> &'static str,
) -> Result<T, String> {
    value
        .as_str()
        .and_then(|text| {
            all.iter()
                .copied()
                .find(|of| name(*of).eq_ignore_ascii_case(text))
        })
        .ok_or_else(|| format!("{what} must be one of: {}.", names(all, &name).join(", ")))
}

/// The one of `all` that is `wanted`, as near as a number written by hand
/// is.
fn nearest<T: Copy>(
    wanted: f64,
    all: &[T],
    of: impl Fn(T) -> f64,
    what: &str,
) -> Result<T, String> {
    all.iter()
        .copied()
        .find(|value| (of(*value) - wanted).abs() <= wanted.abs() * 1e-3)
        .ok_or_else(|| {
            let all: Vec<String> = all.iter().map(|value| of(*value).to_string()).collect();
            format!(
                "{what}: {wanted} is not valid. Use one of: {}.",
                all.join(", ")
            )
        })
}

/// The file a tool is to write to, if it is.
fn path_of(map: &Map<String, Value>) -> Result<Option<PathBuf>, String> {
    let Some(path) = map.get("path") else {
        return Ok(None);
    };
    // Not one from wherever the program was started in.
    path.as_str()
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .map(Some)
        .ok_or_else(|| "path must be an absolute file path.".to_owned())
}

fn set_channel(settings: &mut Settings, idx: usize, value: &Value) -> Result<(), String> {
    let what = format!("ch{}", idx + 1);
    let keys = [
        "enabled",
        "volts_per_div",
        "position_div",
        "probe",
        "coupling",
        "signal",
    ];
    let map = object(value, &what, &keys)?;
    let of = |key: &str| format!("{what}.{key}");
    let channel = &mut settings.channels[idx];
    if let Some(value) = map.get("enabled") {
        channel.enabled = boolean(value, &of("enabled"))?;
    }
    // Before the scale, which is told with it.
    if let Some(value) = map.get("probe") {
        channel.probe = choice(value, &of("probe"), &Probe::ALL, Probe::label)?;
    }
    if let Some(value) = map.get("volts_per_div") {
        let what = format!(
            "{} with the probe {}",
            of("volts_per_div"),
            channel.probe.label()
        );
        let volts = number(value, &what, 0.0..=f64::MAX)?;
        let probe = channel.probe;
        channel.scale = nearest(volts, &Scale::ALL, |scale| shown_volts(scale, probe), &what)?;
    }
    if let Some(value) = map.get("position_div") {
        let limit = (V_DIVS / 2.0) as f64;
        channel.offset_div = number(value, &of("position_div"), -limit..=limit)? as f32;
    }
    if let Some(value) = map.get("coupling") {
        channel.coupling = choice(value, &of("coupling"), &Coupling::ALL, Coupling::label)?;
    }
    if let Some(value) = map.get("signal") {
        let what = of("signal");
        let keys = [
            "waveform",
            "frequency_hz",
            "amplitude_v",
            "offset_v",
            "thd_percent",
            "noise_steps",
        ];
        let map = object(value, &what, &keys)?;
        let of = |key: &str| format!("{what}.{key}");
        let signal = &mut settings.signals[idx];
        if let Some(value) = map.get("waveform") {
            signal.waveform = choice(value, &of("waveform"), &Waveform::ALL, Waveform::name)?;
        }
        if let Some(value) = map.get("frequency_hz") {
            signal.frequency = number(value, &of("frequency_hz"), FREQUENCIES)?;
        }
        if let Some(value) = map.get("amplitude_v") {
            signal.amplitude = number(value, &of("amplitude_v"), 0.0..=100.0)?;
        }
        if let Some(value) = map.get("offset_v") {
            signal.offset = number(value, &of("offset_v"), -100.0..=100.0)?;
        }
        if let Some(value) = map.get("thd_percent") {
            signal.thd = number(value, &of("thd_percent"), 0.0..=100.0)?;
        }
        if let Some(value) = map.get("noise_steps") {
            signal.noise = number(value, &of("noise_steps"), 0.0..=50.0)? as f32;
        }
    }
    Ok(())
}

fn time_scale(value: &Value, what: &str) -> Result<TimeScale, String> {
    let secs = number(value, what, 0.0..=f64::MAX)?;
    let all: Vec<TimeScale> = TimeScale::all().collect();
    nearest(secs, &all, TimeScale::secs, what)
}

const SOURCES: [&str; 3] = ["ch1", "ch2", "math"];

fn set_trigger(settings: &mut Settings, value: &Value) -> Result<(), String> {
    // `source_used` is told, not set: it is taken for the settings to be
    // taken back as they are told, where it is so. See the end.
    let keys = [
        "source",
        "source_used",
        "slope",
        "mode",
        "level_v",
        "level_div",
    ];
    let map = object(value, "trigger", &keys)?;
    if let Some(value) = map.get("source") {
        settings.trigger_source = match value.as_str() {
            Some("ch1") => 1,
            Some("ch2") => 2,
            Some("math") => MATH_CHANNEL,
            _ => {
                return Err(format!(
                    "trigger.source must be one of: {}.",
                    SOURCES.join(", ")
                ));
            }
        };
    }
    if let Some(value) = map.get("slope") {
        settings.trigger_slope = choice(value, "trigger.slope", &TriggerSlope::ALL, Label::label)?;
    }
    if let Some(value) = map.get("mode") {
        settings.trigger_mode =
            choice(value, "trigger.mode", &TriggerMode::ALL, TriggerMode::label)?;
    }
    let limit = V_DIVS / 2.0;
    if let Some(value) = map.get("level_v") {
        // Of what the trigger is of now, at the scale that has now.
        let (zero, per_div) = settings.trigger_scale();
        // As decimal numbers, as they are told: the edge of the screen
        // at 20 mV to the division is 0.08, not the 0.0799999982 that
        // f32 has for it.
        let (zero64, per_div64) = (decimal(zero), decimal(per_div));
        let volts = |div: f32| ((div as f64 - zero64) * per_div64 * 1e6).round() / 1e6;
        let (least, most) = (volts(-limit), volts(limit));
        // What `settings_json` tells of a level at the edge is made in
        // f32 and may be a hair beyond: it is taken, and put at the edge.
        let slack = per_div64 * 1e-4;
        let level = value
            .as_f64()
            .filter(|level| (least - slack..=most + slack).contains(level))
            .ok_or_else(|| {
                format!(
                    "trigger.level_v must be a number from {least} to {most}: the level \
                     has to be on screen at the scale and position of its source."
                )
            })?;
        settings.trigger_level_div = (zero + level as f32 / per_div).clamp(-limit, limit);
    } else if let Some(value) = map.get("level_div") {
        let limit = limit as f64;
        settings.trigger_level_div = number(value, "trigger.level_div", -limit..=limit)? as f32;
    }
    // The channels, the math and the source are set by now: one that
    // names another than the trigger is of meant to set it, or the level
    // of it.
    if let Some(value) = map.get("source_used") {
        let used = source_name(settings.trigger_channel());
        if value.as_str() != Some(&used) {
            return Err(format!(
                "trigger.source_used is read-only (currently {used} with these settings). \
                 Set trigger.source instead, with its channel enabled or `math` set."
            ));
        }
    }
    Ok(())
}

/// Sets what `arguments` has of the settings, as [`settings_json`] tells
/// them. On an error some of it may be set: it is for a copy.
pub(super) fn set(prefs: &mut State, arguments: &Value) -> Result<(), String> {
    let keys = [
        "ch1",
        "ch2",
        "time_per_div",
        "time_position_div",
        "trigger",
        "acquisition",
        "hi_res_order",
        "hi_res_flat",
        "adc_rate_hz",
        "math",
        "cal_frequency_hz",
        "ac_mod",
        "view",
        "zoom",
        "measures",
        "thd_n_limit_hz",
        "smooth",
    ];
    let map = object(arguments, "set", &keys)?;
    let settings = &mut prefs.settings;
    for idx in 0..NUM_CHANNELS {
        if let Some(value) = map.get(&format!("ch{}", idx + 1)) {
            set_channel(settings, idx, value)?;
        }
    }
    if let Some(value) = map.get("time_per_div") {
        settings.time_scale = time_scale(value, "time_per_div")?;
    }
    if let Some(value) = map.get("time_position_div") {
        let limit = (H_DIVS / 2.0) as f64;
        settings.time_offset_div = number(value, "time_position_div", -limit..=limit)? as f32;
    }
    if let Some(value) = map.get("acquisition") {
        settings.acquisition = choice(value, "acquisition", &Acquisition::ALL, Label::label)?;
    }
    if let Some(value) = map.get("hi_res_order") {
        let range = *CIC_ORDERS.start() as f64..=*CIC_ORDERS.end() as f64;
        settings.hi_res_order = number(value, "hi_res_order", range)?.round() as u8;
    }
    if let Some(value) = map.get("hi_res_flat") {
        settings.hi_res_flat = boolean(value, "hi_res_flat")?;
    }
    if let Some(value) = map.get("adc_rate_hz") {
        let max = value
            .as_str()
            .is_some_and(|text| text.eq_ignore_ascii_case("max"));
        let rate = value
            .as_f64()
            .and_then(|rate| ADC_RATES.into_iter().find(|of| *of as f64 == rate));
        if !max && rate.is_none() {
            return Err(format!(
                "adc_rate_hz must be \"max\" or one of: {}.",
                ADC_RATES.map(|rate| rate.to_string()).join(", ")
            ));
        }
        settings.adc_rate = rate;
    }
    if let Some(value) = map.get("math") {
        settings.math = choice(value, "math", &MathOp::ALL, MathOp::name)?;
    }
    if let Some(value) = map.get("cal_frequency_hz") {
        // One the device can do, as it does it.
        settings.cal_frequency = value
            .as_f64()
            .and_then(|hz| cal_frequency_byte(hz.round() as u32))
            .map(|(_, hz)| hz)
            .ok_or("cal_frequency_hz must be a number from 32 to 100000.")?;
    }
    if let Some(value) = map.get("ac_mod") {
        settings.ac_mod = boolean(value, "ac_mod")?;
    }
    // After the channels, the scales and the math: the level is of them.
    if let Some(value) = map.get("trigger") {
        set_trigger(settings, value)?;
    }
    if let Some(value) = map.get("view") {
        prefs.view = choice(value, "view", &View::ALL, View::name)?;
    }
    if let Some(value) = map.get("zoom") {
        let zoom = object(value, "zoom", &["on", "time_per_div", "position_div"])?;
        if let Some(value) = zoom.get("on") {
            prefs.zoom_on = boolean(value, "zoom.on")?;
            // It is of the view of time, as the box has it, unless another
            // is asked for with it.
            if prefs.zoom_on && !map.contains_key("view") {
                prefs.view = View::Time;
            }
        }
        if let Some(value) = zoom.get("time_per_div") {
            prefs.zoom.time_scale = time_scale(value, "zoom.time_per_div")?;
        }
        if let Some(value) = zoom.get("position_div") {
            let limit = (H_DIVS / 2.0) as f64;
            prefs.zoom.centre_div = number(value, "zoom.position_div", -limit..=limit)? as f32;
        }
    }
    if let Some(value) = map.get("measures") {
        let fault = || {
            format!(
                "measures must be a list of any of: {}.",
                names(&Measure::ALL, Measure::name).join(", ")
            )
        };
        let named = value
            .as_array()
            .ok_or_else(fault)?
            .iter()
            .map(|name| name.as_str().and_then(Measure::from_name).ok_or_else(fault))
            .collect::<Result<Vec<Measure>, String>>()?;
        // In their own order, as the menu has them.
        prefs.measures = Measure::ALL
            .into_iter()
            .filter(|measure| named.contains(measure))
            .collect();
    }
    if let Some(value) = map.get("thd_n_limit_hz") {
        let none = value
            .as_str()
            .is_some_and(|text| text.eq_ignore_ascii_case("none"));
        let limit = value.as_f64().and_then(ThdNLimit::of_hz);
        prefs.thd_n_limit = match limit {
            Some(limit) => limit,
            None if none => ThdNLimit::None,
            None => {
                let limits: Vec<String> = limits_hz().iter().map(u32::to_string).collect();
                return Err(format!(
                    "thd_n_limit_hz must be \"none\" or one of: {}.",
                    limits.join(", ")
                ));
            }
        };
    }
    if let Some(value) = map.get("smooth") {
        prefs.smooth = boolean(value, "smooth")?;
    }
    Ok(())
}

// --------------------------------------------------------------- the tools

/// The tools as `tools/list` tells them.
fn tools() -> Value {
    let nothing = json!({"type": "object", "properties": {}, "additionalProperties": false});
    let timeout = json!({
        "type": "number",
        "description": format!(
            "Seconds to wait before answering that it has not happened yet. Default \
             {TIMEOUT_S}, maximum {TIMEOUT_MOST_S}."
        ),
    });
    let path = |of: &str| {
        json!({
            "type": "string",
            "description": format!(
                "Full path of a file to write {of} to, on the computer running the program, \
                 instead of returning it in the answer. An existing file is overwritten."
            ),
        })
    };
    let per_div = |of: &str| {
        let all: Vec<f64> = TimeScale::all().map(TimeScale::secs).collect();
        json!({"type": "number", "description": format!("Seconds per division {of}."), "enum": all})
    };
    let signal = json!({
        "type": "object",
        "description": "Signal the virtual device feeds to this channel. No effect on a real \
                        device.",
        "properties": {
            "waveform": {
                "type": "string",
                "enum": names(&Waveform::ALL, Waveform::name),
                "description": "`cal` is the square wave of the calibration output, `pdm` a \
                                recorded PDM bitstream.",
            },
            "frequency_hz": {"type": "number"},
            "amplitude_v": {"type": "number", "description": "Peak-to-peak."},
            "offset_v": {"type": "number"},
            "thd_percent": {
                "type": "number",
                "description": "For a sine: adds 2nd and 3rd harmonics.",
            },
            "noise_steps": {"type": "number", "description": "ADC noise, RMS, in LSB."},
        },
        "additionalProperties": false,
    });
    let channel = |number: usize| {
        json!({
            "type": "object",
            "description": format!("Channel {number}. Channel 2 cannot be sampled alone: with \
                                    channel 1 off the device still samples both."),
            "properties": {
                "enabled": {"type": "boolean"},
                "volts_per_div": {
                    "type": "number",
                    "description": "V/div as shown on screen, including the probe factor: \
                                    with x1 one of 0.02, 0.05, 0.1, 0.2, 0.5, 1, 2, 5; with \
                                    x10 ten times those. The screen is 8 divisions high.",
                },
                "position_div": {
                    "type": "number",
                    "description": "Position of 0 V, in divisions from the screen centre, \
                                    -4 to 4.",
                },
                "probe": {"type": "string", "enum": names(&Probe::ALL, Probe::label)},
                "coupling": {
                    "type": "string",
                    "enum": names(&Coupling::ALL, Coupling::label),
                    "description": "Needs `ac_mod`: a stock device is DC coupled only.",
                },
                "signal": signal,
            },
            "additionalProperties": false,
        })
    };
    let trigger = json!({
        "type": "object",
        "description": "Not used at 100 ms per division and slower (roll mode): samples \
                        scroll across the screen as they arrive.",
        "properties": {
            "source": {
                "type": "string",
                "enum": SOURCES,
                "description": "`math` is available only while there is a math trace.",
            },
            "source_used": {
                "type": "string",
                "enum": SOURCES,
                "description": "Read-only: the source the trigger actually uses. It differs \
                                from `source` when the selected channel is off or there is \
                                no math trace. `level_v` refers to it. Setting it to any \
                                other value is refused.",
            },
            "slope": {"type": "string", "enum": names(&TriggerSlope::ALL, Label::label)},
            "mode": {
                "type": "string",
                "enum": names(&TriggerMode::ALL, TriggerMode::label),
                "description": "Auto shows an untriggered capture when there is no trigger; \
                                Normal waits for a trigger; Single is Normal that stops \
                                after the first capture.",
            },
            "level_v": {
                "type": "number",
                "description": "Trigger level in volts of the source in use, at the probe \
                                tip. It must be on screen at that source's scale and \
                                position.",
            },
            "level_div": {
                "type": "number",
                "description": "Trigger level as a screen position, in divisions from the \
                                centre, -4 to 4. `level_v` expresses the same level and \
                                takes precedence if both are given.",
            },
        },
        "additionalProperties": false,
    });
    let settings = json!({
        "type": "object",
        "properties": {
            "ch1": channel(1),
            "ch2": channel(2),
            "time_per_div": per_div("of the screen, which is 10 divisions wide. The sample \
                                     rate follows from it"),
            "time_position_div": {
                "type": "number",
                "description": "Position of the trigger point, in divisions from the screen \
                                centre, -5 to 5.",
            },
            "trigger": trigger,
            "acquisition": {
                "type": "string",
                "enum": names(&Acquisition::ALL, Label::label),
                "description": "How each displayed sample is made when the ADC samples \
                                faster than the time base needs: the first ADC sample, a \
                                filter over all of them, or their average with a min-max \
                                band.",
            },
            "hi_res_order": {"type": "integer", "enum": CIC_ORDERS.collect::<Vec<u8>>()},
            "hi_res_flat": {
                "type": "boolean",
                "description": "Compensate the droop of the Hi-res filter up to a quarter \
                                of the sample rate. Default true. A sine then reads its \
                                amplitude within 0.1 dB there; without it, order 3 \
                                attenuates 1.7 dB at a fifth of the rate. Costs about a \
                                third of a bit of noise, and edges overshoot by up to 7 %.",
            },
            "adc_rate_hz": {
                "anyOf": [
                    {"type": "string", "enum": ["max"]},
                    {"type": "integer", "enum": ADC_RATES},
                ],
                "description": "Maximum ADC rate for Hi-res and Peak detect. Default \
                                24000000. `max` is the fastest possible: 30 MS/s with one \
                                channel, 15 MS/s with two. At 30 MS/s the ADC is less \
                                linear: a sine shows harmonics that are absent at 24 MS/s. \
                                The device uses the fastest rate up to this limit that is \
                                an integer multiple of the sample rate; \
                                `adc_sample_rate_hz` in `get_state` reports it. Signal \
                                content near a multiple of the ADC rate aliases to low \
                                frequencies: for audio in a PDM bitstream, an ADC rate \
                                that is an integer multiple of the bit rate gives the \
                                least noise (24000000 or 16000000 for 4 or 8 Mbit/s).",
            },
            "math": {
                "type": "string",
                "enum": names(&MathOp::ALL, MathOp::name),
                "description": "A trace computed from both channels. Needs both channels \
                                enabled.",
            },
            "cal_frequency_hz": {
                "type": "number",
                "description": "Frequency of the ~2 V square wave on the calibration \
                                output, 32 to 100000, rounded to the nearest the device can \
                                generate.",
            },
            "ac_mod": {
                "type": "boolean",
                "description": "Whether the device has the AC coupling hardware mod. The \
                                device cannot detect it.",
            },
            "view": {"type": "string", "enum": names(&View::ALL, View::name)},
            "zoom": {
                "type": "object",
                "description": "A magnified part of the screen, shown below it.",
                "properties": {
                    "on": {"type": "boolean"},
                    "time_per_div": per_div(
                        "of the zoom: faster than that of the screen, and slow enough to \
                         leave the zoom at least 50 samples"
                    ),
                    "position_div": {"type": "number"},
                },
                "additionalProperties": false,
            },
            "measures": {
                "type": "array",
                "items": {"type": "string", "enum": names(&Measure::ALL, Measure::name)},
                "description": "Measurements shown in the table below the screen. \
                                `get_measurements` returns all of them regardless.",
            },
            "thd_n_limit_hz": {
                "anyOf": [
                    {"type": "string", "enum": ["none"]},
                    {"type": "integer", "enum": limits_hz()},
                ],
                "description": "Upper band limit for thd_n. `none`, the default, is \
                                Nyquist (half the sample rate), so the band differs at \
                                every time base. With 20000, the band audio analyzers use, \
                                a sine reads the same at every time base with Hi-res at a \
                                sample rate of 40 kS/s or more. `thd_n_band_hz` in \
                                `get_measurements` reports the band. thd counts harmonics \
                                up to Nyquist regardless of this limit, so thd_n may read \
                                lower than thd; a signal above the limit has no thd_n.",
            },
            "smooth": {
                "type": "boolean",
                "description": "Draw a sin(x)/x interpolated curve through the samples.",
            },
        },
        "additionalProperties": false,
    });
    let read_only = json!({"readOnlyHint": true});
    json!([
        {
            "name": "get_state",
            "description": "Returns the connected device, the capture status and all \
                settings, in the form `set` takes. `acquisition.state` is what the screen \
                header shows: OFFLINE, STOP, TRIG (triggered captures), AUTO (untriggered \
                captures, shown because there is no trigger), WAIT (waiting for a trigger), \
                ROLL (roll mode at slow time bases: samples shown as they arrive). `clipped` \
                lists the channels whose signal exceeds the input range at their scale: \
                their measurements are wrong.",
            "inputSchema": nothing,
            "annotations": read_only,
        },
        {
            "name": "connect",
            "description": "Connects to the device over USB, uploading its firmware if it \
                has none, or with `virtual` to a simulated device whose signals are set \
                with `set`. Returns once connected.",
            "inputSchema": {
                "type": "object",
                "properties": {"virtual": {"type": "boolean"}, "timeout_s": timeout},
                "additionalProperties": false,
            },
        },
        {
            "name": "disconnect",
            "description": "Disconnects from the device.",
            "inputSchema": nothing,
        },
        {
            "name": "calibrate_zero",
            "description": "Measures the 0 V offset of the enabled channels at each gain, \
                below 30 MS/s and at 30 MS/s, and uses it instead of the factory \
                calibration in the device, which may be off by a tenth of a division, \
                mostly at 30 MS/s. The inputs of those channels must be at 0 V: ask the \
                user to short them (probe tip to its own ground clip) before calling this, \
                and do not call it otherwise. It takes about a second, is refused if an \
                input is not at 0 V, and returns the zero levels in LSB of the ADC. The \
                program stores them for this device; nothing is written to the device. \
                `device.zero_calibrated` in `get_state` reports whether any are stored. \
                With `forget`, the stored zero levels of the device are discarded.",
            "inputSchema": {
                "type": "object",
                "properties": {"forget": {"type": "boolean"}, "timeout_s": timeout},
                "additionalProperties": false,
            },
        },
        {
            "name": "acquire",
            "description": "Starts or stops capturing. `run` captures until stopped. \
                `single` takes one capture and stops: it returns once the capture is there, \
                and needs a trigger unless the trigger mode is Auto. `auto` finds scales, \
                positions, a time base and a trigger level that show the signal, returns \
                when done, and keeps capturing. `stop` stops any of them: a pending \
                `single` or `auto` then returns an error, as it does when capturing fails.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "mode": {"type": "string", "enum": ["run", "stop", "single", "auto"]},
                    "timeout_s": timeout,
                },
                "required": ["mode"],
                "additionalProperties": false,
            },
        },
        {
            "name": "set",
            "description": "Changes any of the settings; settings left out keep their \
                value. A call is applied completely or not at all. Returns the resulting \
                settings. The previous capture is redrawn at the new scales and positions, \
                but a new time base, trigger or acquisition needs a new capture: use \
                `wait_for_capture` or `acquire`.",
            "inputSchema": settings,
        },
        {
            "name": "preset",
            "description": "Manages presets: named sets of settings, covering what `set` \
                takes plus the display options: measurements, cursors, histogram and \
                spectrum. `list` returns user names in `presets` and read-only names in \
                `built_in`. Built-in names cannot be saved or deleted, regardless of case. \
                `save` stores the current settings \
                under `name`, replacing a preset of that name. `load` applies the preset \
                and returns the settings as `set` does; a new capture is needed afterwards. \
                `delete` removes one. All actions except `load` return the names. The AC \
                coupling mod setting and the virtual device signals are not part of a \
                preset.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["list", "load", "save", "delete"]},
                    "name": {"type": "string"},
                },
                "required": ["action"],
                "additionalProperties": false,
            },
        },
        {
            "name": "wait_for_capture",
            "description": "While capturing: returns once a capture taken with the current \
                settings has arrived. Use it after `set` and before `get_measurements`.",
            "inputSchema": {
                "type": "object",
                "properties": {"timeout_s": timeout},
                "additionalProperties": false,
            },
            "annotations": read_only,
        },
        {
            "name": "get_measurements",
            "description": "Measures the last capture. For each channel: vpp, mean, min, \
                max, rms, ac_rms in volts at the probe tip; level in dBV; freq in Hz; \
                period, high_width, low_width, rise, fall in seconds; duty, thd, thd_n as \
                ratios. For the math trace: only its levels, in `unit`. A value that cannot \
                be measured is null: freq and related values need a full period on screen, \
                thd six periods, rise and fall a complete edge from base to top. An edge \
                shorter than two `sample_interval_s` is too short to measure. All values \
                are measured on what is on screen: set the time base to show a few periods. \
                `thd_n_band_hz`, [low, high], is the band of thd_n: all the noise in the \
                samples up to Nyquist (half the sample rate), so it grows with a faster \
                time base, or up to `thd_n_limit_hz` of `set`. Only compare thd_n readings \
                over the same band; audio analyzers usually quote 20 Hz to 20 kHz, which a \
                limit of 20000 gives and a time base with 40 to 50 kS/s approximates. Both \
                are null, while thd has a value, when the fundamental is above the limit.",
            "inputSchema": nothing,
            "annotations": read_only,
        },
        {
            "name": "get_samples",
            "description": "Returns the samples on screen as CSV: seconds relative to the \
                trigger point, then the voltage of each channel and of the math trace. \
                There are up to 10000 rows: at most `max_points` are returned, evenly \
                decimated, or all are written to a file with `path`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "max_points": {
                        "type": "integer",
                        "description": format!("Default {POINTS}, maximum {POINTS_MOST}."),
                    },
                    "path": path("the CSV"),
                },
                "additionalProperties": false,
            },
            "annotations": read_only,
        },
        {
            "name": "get_spectrum",
            "description": "Returns the spectrum of one trace of the last capture: its \
                highest peaks, each with its frequency and its level in dBV (RMS of a sine \
                at that frequency, at the probe tip); with `path`, every bin from 0 Hz up \
                is also written as CSV to a file. The spectrum reaches up to Nyquist (half \
                the sample rate) with a resolution of `step_hz`: a slower time base gives \
                finer resolution, a faster one reaches higher. Signal content above Nyquist \
                aliases to a lower frequency. The spectrum is computed from the capture \
                with the arguments given here, whatever the window shows.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "source": {
                        "type": "string",
                        "enum": SOURCES,
                        "description": "Default: the first enabled channel.",
                    },
                    "points": {
                        "type": "integer",
                        "enum": SPECTRUM_POINTS,
                        "description": "FFT length. The capture, of up to 20000 samples, is \
                            split into segments of this many samples whose spectra are \
                            averaged: fewer gives a smoother spectrum, more gives finer \
                            frequency resolution. Default: as set in the window.",
                    },
                    "window": {
                        "type": "string",
                        "enum": names(&Window::ALL, Window::name),
                        "description": "Window function applied to the samples. Default: \
                            as set in the window.",
                    },
                    "max_frequency_hz": {
                        "type": "number",
                        "description": "Report peaks and levels only up to this frequency.",
                    },
                    "peaks": {
                        "type": "integer",
                        "description": format!("Number of peaks to report. Default {PEAKS}."),
                    },
                    "path": path("the CSV of the levels"),
                },
                "additionalProperties": false,
            },
            "annotations": read_only,
        },
        {
            "name": "screenshot",
            "description": "Returns a PNG image of the scope screen as it is drawn, or with \
                `area` of the whole window: including the controls, the measurements and, \
                in the spectrum view, the spectrum.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "area": {"type": "string", "enum": ["screen", "window"]},
                    "path": path("the PNG"),
                },
                "additionalProperties": false,
            },
            "annotations": read_only,
        },
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::retain::Retain;

    #[test]
    fn settings_there_and_back() {
        let mut state = State::default();
        let told = json!({
            "ch1": {"probe": "x10", "volts_per_div": 5, "position_div": -1.52},
            "ch2": {
                "enabled": true,
                "volts_per_div": 0.05,
                "coupling": "ac",
                "signal": {"waveform": "square", "frequency_hz": 2500.5, "noise_steps": 0.5},
            },
            "time_per_div": 2e-5,
            "time_position_div": 3.2,
            "trigger": {"source": "ch2", "slope": "falling", "mode": "Normal", "level_v": 0.06},
            "acquisition": "peak detect",
            "hi_res_order": 4,
            "hi_res_flat": false,
            "adc_rate_hz": 24_000_000,
            "math": "sub",
            "cal_frequency_hz": 2500,
            "ac_mod": true,
            "view": "spectrum",
            "zoom": {"time_per_div": 1e-6, "position_div": 1.5},
            "measures": ["rise", "vpp"],
            "thd_n_limit_hz": 80000,
            "smooth": false,
        });
        set(&mut state, &told).unwrap();
        let settings = &state.settings;
        assert_eq!(settings.channels[0].scale, Scale::Mv500);
        assert_eq!(settings.channels[0].probe, Probe::X10);
        assert_eq!(settings.channels[0].offset_div, -1.52);
        assert!(settings.channels[1].enabled);
        assert_eq!(settings.channels[1].scale, Scale::Mv50);
        assert_eq!(settings.channels[1].coupling, Coupling::Ac);
        assert_eq!(settings.signals[1].waveform, Waveform::Square);
        assert_eq!(settings.signals[1].frequency, 2500.5);
        assert_eq!(settings.signals[1].amplitude, 1.0);
        assert_eq!(settings.time_scale, TimeScale::at_least(20e-6));
        assert_eq!(settings.trigger_source, 2);
        assert_eq!(settings.trigger_slope, TriggerSlope::Falling);
        assert_eq!(settings.trigger_mode, TriggerMode::Normal);
        // 60 mV at 50 mV to the division.
        assert!((settings.trigger_level_div - 1.2).abs() < 1e-5);
        assert_eq!(settings.acquisition, Acquisition::PeakDetect);
        assert_eq!(settings.hi_res_order, 4);
        assert!(!settings.hi_res_flat);
        assert_eq!(settings.adc_rate, Some(24_000_000));
        assert_eq!(settings.math, MathOp::Sub);
        assert_eq!(settings.cal_frequency, 2500);
        assert!(settings.ac_mod);
        assert_eq!(state.view, View::Spectrum);
        assert_eq!(state.zoom.time_scale, TimeScale::at_least(1e-6));
        assert_eq!(state.measures, [Measure::Vpp, Measure::Rise]);
        assert_eq!(state.thd_n_limit, ThdNLimit::Khz80);
        assert!(!state.smooth);
        // What it does not know of stays.
        assert_eq!(state.retain, Retain::default());

        // As it is told, it is taken again, and is the same then.
        let json = settings_json(&state);
        assert_eq!(json["ch1"]["volts_per_div"], 5.0);
        assert_eq!(json["ch2"]["volts_per_div"], 0.05);
        assert_eq!(json["trigger"]["level_v"], 0.06);
        assert_eq!(json["time_per_div"], 2e-5);
        let mut again = State::default();
        set(&mut again, &json).unwrap();
        assert_eq!(again, state);
        assert_eq!(settings_json(&again), json);
    }

    #[test]
    fn level_of_its_source() {
        // With the position of the channel and the probe in it.
        let mut state = State::default();
        let told = json!({
            "ch1": {"probe": "x10", "volts_per_div": 20, "position_div": -2},
            "trigger": {"level_v": 30},
        });
        set(&mut state, &told).unwrap();
        assert_eq!(state.settings.trigger_level_div, -0.5);
        // Off the screen: 2 V to the division, zero two below the centre.
        let fault = set(&mut state, &json!({"trigger": {"level_v": 130}})).unwrap_err();
        assert!(fault.contains("from -40 to 120"), "{fault}");

        // Of the math trace: zero at the centre, the larger of the scales.
        let told = json!({
            "ch2": {"enabled": true, "volts_per_div": 0.5},
            "math": "add",
            "trigger": {"source": "math", "level_v": -30},
        });
        set(&mut state, &told).unwrap();
        assert_eq!(state.settings.trigger_level_div, -1.5);
        assert_eq!(settings_json(&state)["trigger"]["level_v"], -30.0);
        // The place on the screen, if that is what is told.
        set(&mut state, &json!({"trigger": {"level_div": 2.5}})).unwrap();
        assert_eq!(state.settings.trigger_level_div, 2.5);
    }

    #[test]
    fn source_used() {
        // What the trigger is of where the source chosen is not there:
        // the level is of that, and is told so.
        let mut state = State::default();
        let told = json!({
            "ch1": {"volts_per_div": 1},
            "ch2": {"volts_per_div": 0.1},
            "trigger": {"source": "ch2", "level_div": 1},
        });
        set(&mut state, &told).unwrap();
        let trigger = &settings_json(&state)["trigger"];
        assert_eq!(trigger["source"], "ch2");
        assert_eq!(trigger["source_used"], "ch1");
        assert_eq!(trigger["level_v"], 1.0);
        // Taken back as it is told, and it changes nothing.
        let json = settings_json(&state);
        let mut again = State::default();
        set(&mut again, &json).unwrap();
        assert_eq!(again, state);
        // One that is not so is refused: it would be taken for set.
        for used in [json!("ch2"), json!("math"), json!(1)] {
            let told = json!({"trigger": {"source_used": used}});
            assert!(set(&mut state.clone(), &told).is_err(), "{used}");
        }
        // It is of the settings as they are after all of `set`.
        let told = json!({"ch2": {"enabled": true}, "trigger": {"source_used": "ch2"}});
        set(&mut state.clone(), &told).unwrap();

        set(&mut state, &json!({"ch2": {"enabled": true}})).unwrap();
        let trigger = &settings_json(&state)["trigger"];
        assert_eq!(trigger["source_used"], "ch2");
        assert_eq!(trigger["level_v"], 0.1);

        // Math chosen with no math trace.
        set(&mut state, &json!({"trigger": {"source": "math"}})).unwrap();
        let trigger = &settings_json(&state)["trigger"];
        assert_eq!(
            (&trigger["source"], &trigger["source_used"]),
            (&json!("math"), &json!("ch1"))
        );
    }

    #[test]
    fn level_at_the_edge() {
        // The edge of the screen is on it, at every scale and wherever
        // the channel is, and what is told of a level there can be set.
        for scale in Scale::ALL {
            for position in [0.0, 0.3, -1.7, 2.5] {
                let mut state = State::default();
                state.settings.channels[0].scale = scale;
                state.settings.channels[0].offset_div = position;
                for edge in [-4.0, 4.0] {
                    state.settings.trigger_level_div = edge;
                    let told = settings_json(&state)["trigger"]["level_v"].clone();
                    state.settings.trigger_level_div = 0.0;
                    set(&mut state, &json!({"trigger": {"level_v": told}}))
                        .unwrap_or_else(|fault| panic!("{scale:?} at {position}: {fault}"));
                    let level = state.settings.trigger_level_div;
                    assert!(
                        (level - edge).abs() < 1e-3,
                        "{scale:?} at {position}: {level}"
                    );
                }
            }
        }
        let mut state = State::default();
        set(&mut state, &json!({"ch1": {"volts_per_div": 0.02}})).unwrap();
        set(&mut state, &json!({"trigger": {"level_v": 0.08}})).unwrap();
        assert_eq!(state.settings.trigger_level_div, 4.0);
        let fault = set(&mut state, &json!({"trigger": {"level_v": 0.081}})).unwrap_err();
        assert!(fault.contains("from -0.08 to 0.08"), "{fault}");
    }

    #[test]
    fn what_can_not_be_set() {
        let faults = [
            (json!([]), "set must be an object"),
            (json!({"timebase": 1e-3}), "unknown key `timebase`"),
            (json!({"time_per_div": 3e-3}), "is not valid"),
            (
                json!({"ch1": {"volts_per_div": 0.3}}),
                "0.3 is not valid. Use one of: 0.02, 0.05",
            ),
            (
                json!({"ch1": {"probe": "x10", "volts_per_div": 0.1}}),
                "one of: 0.2, 0.5",
            ),
            (json!({"ch1": {"position_div": 4.5}}), "from -4 to 4"),
            (json!({"ch3": {}}), "unknown key `ch3`"),
            (
                json!({"ch2": {"signal": {"waveform": "saw"}}}),
                "one of: off, sine",
            ),
            (
                json!({"trigger": {"mode": "never"}}),
                "one of: Auto, Normal, Single",
            ),
            (
                json!({"trigger": {"source": "ch3"}}),
                "one of: ch1, ch2, math",
            ),
            (
                json!({"measures": ["vpp", "nonsense"]}),
                "a list of any of: vpp",
            ),
            (json!({"cal_frequency_hz": 7}), "from 32 to 100000"),
            (json!({"hi_res_order": 7}), "from 2 to 4"),
            (json!({"hi_res_flat": "yes"}), "true or false"),
            (
                json!({"thd_n_limit_hz": 30000}),
                "\"none\" or one of: 20000",
            ),
            (
                json!({"adc_rate_hz": 7_000_000}),
                "\"max\" or one of: 24000000",
            ),
            (json!({"smooth": 1}), "true or false"),
        ];
        for (told, part) in faults {
            let fault = set(&mut State::default(), &told).unwrap_err();
            assert!(fault.contains(part), "{told}: {fault}");
        }
    }

    #[test]
    fn peaks_of_a_spectrum() {
        // 1 V and 0.1 V of amplitude at 1 kHz and 3 kHz, sampled at 100 kHz.
        let samples: Vec<f32> = (0..20_000)
            .map(|idx| {
                let turns = idx as f32 / 100.0;
                (std::f32::consts::TAU * turns).sin()
                    + 0.1 * (std::f32::consts::TAU * 3.0 * turns).sin()
            })
            .collect();
        let spectrum = analysis::spectrum_of_pieces(&samples, 1e5, 4096, Window::Hann).unwrap();
        let found = peaks(&spectrum, 2, 5e4);
        assert_eq!(found.len(), 2);
        assert!((found[0].0 - 1000.0).abs() < 2.0, "{found:?}");
        assert!((found[0].1 + 3.01).abs() < 0.1, "{found:?}");
        assert!((found[1].0 - 3000.0).abs() < 2.0, "{found:?}");
        assert!((found[1].1 + 23.01).abs() < 0.1, "{found:?}");
        // Below 2 kHz there is the one.
        let found = peaks(&spectrum, 1, 2e3);
        assert!((found[0].0 - 1000.0).abs() < 2.0, "{found:?}");
        assert!(
            peaks(&spectrum, 3, 500.0)
                .iter()
                .all(|peak| peak.0 <= 500.0 + spectrum.step)
        );
    }

    #[test]
    fn tools_told() {
        let tools = tools();
        let tools = tools.as_array().unwrap();
        for tool in tools {
            assert!(tool["name"].is_string());
            assert!(tool["description"].is_string());
            assert_eq!(tool["inputSchema"]["type"], "object");
        }
        // What `set` takes is what the settings are told as, but for the
        // level as a place, which is told for reading.
        let set = tools.iter().find(|tool| tool["name"] == "set").unwrap();
        let taken = &set["inputSchema"]["properties"];
        let told = settings_json(&State::default());
        fn same_keys(taken: &Value, told: &Value, of: &str) {
            let Some(told) = told.as_object() else {
                return;
            };
            let taken = taken.as_object().unwrap_or_else(|| panic!("{of}"));
            let mut names: Vec<&String> = taken.keys().collect();
            names.sort();
            let mut told_names: Vec<&String> = told.keys().collect();
            told_names.sort();
            assert_eq!(names, told_names, "{of}");
            for (name, value) in told {
                same_keys(&taken[name]["properties"], value, name);
            }
        }
        same_keys(taken, &told, "set");
    }
}
