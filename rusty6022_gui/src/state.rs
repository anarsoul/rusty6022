//! What is remembered from one run of the program to the next.

use std::path::{Path, PathBuf};

use rusty6022_lib::Scale;
use rusty6022_lib::calibration::Zeros;
use rusty6022_lib::protocol::cal_frequency_byte;

use crate::analysis::{MathOp, SPECTRUM_DB_PER_DIV, SPECTRUM_POINTS, SPECTRUM_SPANS, Window};
use crate::generator::Signal;
use crate::measure::{DbUnit, Measure, ThdNLimit};
use crate::retain::Retain;
use crate::screen::{MATH_CHANNEL, Zoom};
use crate::settings::{
    ADC_RATES, Acquisition, Coupling, H_DIVS, Label, NUM_CHANNELS, Probe, Settings, TimeScale,
    TriggerMode, TriggerSlope, V_DIVS,
};
use rusty6022_lib::decimate::CIC_ORDERS;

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

/// Nothing of this is worth a complaint if it can not be read or written:
/// the program then starts as if for the first time.
#[derive(Clone, Debug, PartialEq)]
pub struct State {
    /// Size of the window, in points.
    pub window: Option<[f32; 2]>,
    pub cursors_time_on: bool,
    pub cursors_time: [f32; 2],
    pub cursors_level_on: bool,
    pub cursors_level: [f32; 2],
    /// What the rows of the traces show, in the order of `Measure::ALL`,
    /// and what a level in decibels is of.
    pub measures: Vec<Measure>,
    /// Whether they are shown: folded, they leave their room to the screen.
    pub measures_on: bool,
    pub db_unit: DbUnit,
    /// Up to where THD+N is of the samples.
    pub thd_n_limit: ThdNLimit,
    /// The part of the screen shown larger below it, and what it shows:
    /// kept also where there is no zoom.
    pub zoom_on: bool,
    pub zoom: Zoom,
    /// The curve of sin(x)/x between the samples.
    pub smooth: bool,
    /// Where the last file was saved.
    pub export_dir: Option<PathBuf>,
    pub retain: Retain,
    /// The retained traces in colours for how often they pass.
    pub retain_graded: bool,
    /// The histogram of the levels, and whether by its logarithm.
    pub histogram_on: bool,
    pub histogram_log: bool,
    /// What the screen shows of a capture, and what is computed of it.
    pub view: View,
    /// Of how many samples the pieces are that a spectrum is the mean of.
    pub spectrum_points: usize,
    /// Up to what frequency the spectrum is shown, in Hz: `None` for half
    /// the sample rate. Kept as chosen when that is not below half the
    /// rate, for when it is again.
    pub spectrum_span: Option<u32>,
    /// The frequencies of the spectrum by their logarithm.
    pub spectrum_log: bool,
    /// What the samples of the spectrum are weighted with, its decibels to
    /// the division, and the level at its top if it is set, not found.
    pub spectrum_window: Window,
    pub spectrum_db_per_div: f32,
    pub spectrum_ref: Option<f32>,
    /// The markers of the spectrum, in Hz, once they were put somewhere:
    /// on the highest peak and twice its frequency before. Its cursors of
    /// levels, in its unit, once they were.
    pub spectrum_markers: Option<[f64; 2]>,
    pub spectrum_levels: Option<[f32; 2]>,
    /// The MCP server, for other programs to control this one.
    pub mcp: bool,
    /// The zeros that were found, each with the serial number of its
    /// device: see [`Zeros`].
    pub zeros: Vec<(String, Zeros)>,
    /// What the controls were set to: the device keeps none of it.
    pub settings: Settings,
}

impl Default for State {
    fn default() -> Self {
        Self {
            window: None,
            cursors_time_on: false,
            cursors_time: [-2.0, 2.0],
            cursors_level_on: false,
            cursors_level: [-1.0, 1.0],
            measures: Measure::DEFAULT.to_vec(),
            measures_on: true,
            db_unit: DbUnit::default(),
            thd_n_limit: ThdNLimit::default(),
            zoom_on: false,
            zoom: Zoom {
                time_scale: TimeScale::at_least(100e-6),
                centre_div: 0.0,
            },
            smooth: true,
            export_dir: None,
            retain: Retain::default(),
            retain_graded: false,
            histogram_on: false,
            // The rare levels between the common ones are what counts for
            // the trigger.
            histogram_log: true,
            view: View::default(),
            spectrum_points: 2048,
            spectrum_span: None,
            spectrum_log: false,
            spectrum_window: Window::default(),
            spectrum_db_per_div: 10.0,
            spectrum_ref: None,
            spectrum_markers: None,
            spectrum_levels: None,
            mcp: false,
            zeros: Vec::new(),
            settings: Settings::default(),
        }
    }
}

/// The zeros of a device as a line has them: sixteen of them, `-` where
/// there is none, in the order of [`Zeros::steps`], and the serial
/// number, which is the rest of the line whatever it has.
fn zeros_of(text: &str) -> Option<(String, Zeros)> {
    let mut fields = text.splitn(17, ' ');
    let mut zeros = Zeros::default();
    for zero in zeros.steps.iter_mut().flatten().flatten() {
        *zero = match fields.next()? {
            "-" => None,
            steps => Some(
                steps
                    .parse::<f32>()
                    .ok()
                    .filter(|steps| steps.is_finite())?,
            ),
        };
    }
    Some((fields.next()?.to_owned(), zeros))
}

fn zeros_text(serial: &str, zeros: &Zeros) -> String {
    let fields: Vec<String> = zeros
        .steps
        .iter()
        .flatten()
        .flatten()
        .map(|zero| zero.map_or("-".to_owned(), |steps| steps.to_string()))
        .collect();
    format!("{} {serial}", fields.join(" "))
}

fn pair(text: &str) -> Option<[f32; 2]> {
    let (a, b) = text.split_once(' ')?;
    let pair = [a.parse::<f32>().ok()?, b.parse::<f32>().ok()?];
    pair.iter().all(|value| value.is_finite()).then_some(pair)
}

/// A position, in divisions from the centre, no further than `limit`.
fn position(text: &str, limit: f32) -> Option<f32> {
    let div = text.parse::<f32>().ok()?;
    (div.abs() <= limit).then_some(div)
}

/// The one of `all` that `label` gives this name.
fn named<T: Copy>(all: &[T], label: impl Fn(T) -> &'static str, name: &str) -> Option<T> {
    all.iter().copied().find(|value| label(*value) == name)
}

/// Takes a value of the settings, if `key` is one of them. What is not
/// understood stays as it is.
fn take_setting(settings: &mut Settings, key: &str, value: &str) {
    fn set<T>(to: &mut T, value: Option<T>) {
        if let Some(value) = value {
            *to = value;
        }
    }
    let on = Some(value == "true");
    for (idx, channel) in settings.channels.iter_mut().enumerate() {
        let Some(key) = key.strip_prefix(&format!("ch{}_", idx + 1)) else {
            continue;
        };
        match key {
            "enabled" => set(&mut channel.enabled, on),
            "scale" => set(
                &mut channel.scale,
                value
                    .parse::<usize>()
                    .ok()
                    .and_then(|index| Scale::ALL.get(index).copied()),
            ),
            "position" => set(&mut channel.offset_div, position(value, V_DIVS / 2.0)),
            "probe" => set(&mut channel.probe, named(&Probe::ALL, Probe::label, value)),
            "coupling" => set(
                &mut channel.coupling,
                named(&Coupling::ALL, Coupling::label, value),
            ),
            "signal" => set(&mut settings.signals[idx], Signal::from_text(value)),
            _ => {}
        }
        return;
    }
    match key {
        "time_scale" => set(
            &mut settings.time_scale,
            value.parse().ok().and_then(TimeScale::from_index),
        ),
        "time_position" => set(&mut settings.time_offset_div, position(value, H_DIVS / 2.0)),
        "trigger_source" => set(
            &mut settings.trigger_source,
            value
                .parse()
                .ok()
                .filter(|channel| (1..=NUM_CHANNELS).contains(channel) || *channel == MATH_CHANNEL),
        ),
        "trigger_slope" => set(
            &mut settings.trigger_slope,
            named(&TriggerSlope::ALL, TriggerSlope::label, value),
        ),
        "trigger_mode" => set(
            &mut settings.trigger_mode,
            named(&TriggerMode::ALL, TriggerMode::label, value),
        ),
        "trigger_level" => set(
            &mut settings.trigger_level_div,
            position(value, V_DIVS / 2.0),
        ),
        // One the device can do, as it does it.
        "cal_frequency" => set(
            &mut settings.cal_frequency,
            value
                .parse()
                .ok()
                .and_then(cal_frequency_byte)
                .map(|(_, hz)| hz),
        ),
        "ac_mod" => set(&mut settings.ac_mod, on),
        "acquire" => set(
            &mut settings.acquisition,
            named(&Acquisition::ALL, Acquisition::label, value),
        ),
        // As it was before there were three of them.
        "hi_res" => set(
            &mut settings.acquisition,
            on.map(|on| {
                if on {
                    Acquisition::HiRes
                } else {
                    Acquisition::Sample
                }
            }),
        ),
        "hi_res_flat" => set(&mut settings.hi_res_flat, on),
        "hi_res_order" => set(
            &mut settings.hi_res_order,
            value
                .parse()
                .ok()
                .filter(|order| CIC_ORDERS.contains(order)),
        ),
        // `max`, or anything else, is as fast as it goes.
        "adc_rate" => set(
            &mut settings.adc_rate,
            Some(value.parse().ok().filter(|rate| ADC_RATES.contains(rate))),
        ),
        _ => {}
    }
}

fn settings_text(settings: &Settings) -> String {
    let mut text = String::new();
    for (idx, channel) in settings.channels.iter().enumerate() {
        let ch = idx + 1;
        text += &format!("ch{ch}_enabled={}\n", channel.enabled);
        text += &format!("ch{ch}_scale={}\n", channel.scale.index());
        text += &format!("ch{ch}_position={}\n", channel.offset_div);
        text += &format!("ch{ch}_probe={}\n", channel.probe.label());
        text += &format!("ch{ch}_coupling={}\n", channel.coupling.label());
        text += &format!("ch{ch}_signal={}\n", settings.signals[idx].text());
    }
    text += &format!("time_scale={}\n", settings.time_scale.index());
    text += &format!("time_position={}\n", settings.time_offset_div);
    text += &format!("trigger_source={}\n", settings.trigger_source);
    text += &format!("trigger_slope={}\n", settings.trigger_slope.label());
    text += &format!("trigger_mode={}\n", settings.trigger_mode.label());
    text += &format!("trigger_level={}\n", settings.trigger_level_div);
    text += &format!("cal_frequency={}\n", settings.cal_frequency);
    text += &format!("ac_mod={}\n", settings.ac_mod);
    text += &format!("acquire={}\n", settings.acquisition.label());
    text += &format!("hi_res_order={}\n", settings.hi_res_order);
    text += &format!("hi_res_flat={}\n", settings.hi_res_flat);
    match settings.adc_rate {
        Some(rate) => text += &format!("adc_rate={rate}\n"),
        None => text += "adc_rate=max\n",
    }
    text
}

impl State {
    /// A line for each value: its name, `=`, the value. What is missing or
    /// not understood stays as it is by default.
    fn from_text(text: &str) -> Self {
        let mut state = Self::default();
        state.take_text(text, |_| true);
        state
    }

    /// Takes the values of the lines whose names `takes` lets through.
    /// What is missing or not understood stays as it is.
    fn take_text(&mut self, text: &str, takes: impl Fn(&str) -> bool) {
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            if !takes(key) {
                continue;
            }
            match key {
                "window" => self.window = pair(value).filter(|size| size[0] > 0.0 && size[1] > 0.0),
                "cursors_time_on" => self.cursors_time_on = value == "true",
                "cursors_time" => self.cursors_time = pair(value).unwrap_or(self.cursors_time),
                "cursors_level_on" => self.cursors_level_on = value == "true",
                "cursors_level" => self.cursors_level = pair(value).unwrap_or(self.cursors_level),
                "measures_on" => self.measures_on = value != "false",
                // None is a choice too. What is not known is left out.
                "measures" => {
                    let named: Vec<Measure> =
                        value.split(',').filter_map(Measure::from_name).collect();
                    self.measures = Measure::ALL
                        .into_iter()
                        .filter(|measure| named.contains(measure))
                        .collect();
                }
                "thd_n_limit" => {
                    self.thd_n_limit = ThdNLimit::from_name(value).unwrap_or(self.thd_n_limit)
                }
                "db_unit" => {
                    self.db_unit = named(&DbUnit::ALL, DbUnit::label, value).unwrap_or(self.db_unit)
                }
                "zoom_on" => self.zoom_on = value == "true",
                "zoom_scale" => {
                    if let Some(scale) = value.parse().ok().and_then(TimeScale::from_index) {
                        self.zoom.time_scale = scale;
                    }
                }
                "zoom_position" => {
                    if let Some(div) = position(value, H_DIVS / 2.0) {
                        self.zoom.centre_div = div;
                    }
                }
                "zero" => {
                    if let Some((serial, zeros)) = zeros_of(value) {
                        self.zeros.retain(|(of, _)| *of != serial);
                        self.zeros.push((serial, zeros));
                    }
                }
                "smooth" => self.smooth = value != "false",
                "export_dir" if !value.is_empty() => self.export_dir = Some(PathBuf::from(value)),
                "retain" => self.retain = Retain::from_name(value).unwrap_or(self.retain),
                "retain_graded" => self.retain_graded = value == "true",
                "histogram" => self.histogram_on = value == "true",
                "histogram_log" => self.histogram_log = value == "true",
                "view" => self.view = View::from_name(value).unwrap_or(self.view),
                "math" => {
                    self.settings.math = MathOp::from_name(value).unwrap_or(self.settings.math)
                }
                "spectrum_points" => {
                    self.spectrum_points = value
                        .parse()
                        .ok()
                        .filter(|points| SPECTRUM_POINTS.contains(points))
                        .unwrap_or(self.spectrum_points)
                }
                "spectrum_span" => {
                    self.spectrum_span = match value {
                        "full" => None,
                        value => value
                            .parse()
                            .ok()
                            .filter(|span| SPECTRUM_SPANS.contains(span))
                            .or(self.spectrum_span),
                    }
                }
                "spectrum_log" => self.spectrum_log = value == "true",
                "spectrum_window" => {
                    self.spectrum_window = Window::from_name(value).unwrap_or(self.spectrum_window)
                }
                "spectrum_db_per_div" => {
                    self.spectrum_db_per_div = value
                        .parse()
                        .ok()
                        .filter(|db| SPECTRUM_DB_PER_DIV.contains(db))
                        .unwrap_or(self.spectrum_db_per_div)
                }
                "spectrum_top" => {
                    self.spectrum_ref = match value {
                        "auto" => None,
                        value => value
                            .parse::<f32>()
                            .ok()
                            .filter(|db| (-200.0..=100.0).contains(db))
                            .or(self.spectrum_ref),
                    }
                }
                "spectrum_markers" => {
                    if value == "peak" {
                        self.spectrum_markers = None;
                    } else if let Some([a, b]) =
                        pair(value).filter(|pair| pair.iter().all(|hz| *hz >= 0.0))
                    {
                        self.spectrum_markers = Some([a as f64, b as f64]);
                    }
                }
                "spectrum_levels" => {
                    if value == "auto" {
                        self.spectrum_levels = None;
                    } else if let Some(levels) = pair(value) {
                        self.spectrum_levels = Some(levels);
                    }
                }
                "mcp" => self.mcp = value == "true",
                key => take_setting(&mut self.settings, key, value),
            }
        }
    }

    fn to_text(&self) -> String {
        let mut text = String::new();
        if let Some([width, height]) = self.window {
            text += &format!("window={} {}\n", width, height);
        }
        text += &format!("cursors_time_on={}\n", self.cursors_time_on);
        text += &format!(
            "cursors_time={} {}\n",
            self.cursors_time[0], self.cursors_time[1]
        );
        text += &format!("cursors_level_on={}\n", self.cursors_level_on);
        text += &format!(
            "cursors_level={} {}\n",
            self.cursors_level[0], self.cursors_level[1]
        );
        let measures: Vec<&str> = self.measures.iter().map(|measure| measure.name()).collect();
        text += &format!("measures={}\n", measures.join(","));
        text += &format!("measures_on={}\n", self.measures_on);
        text += &format!("db_unit={}\n", self.db_unit.label());
        text += &format!("thd_n_limit={}\n", self.thd_n_limit.name());
        text += &format!("zoom_on={}\n", self.zoom_on);
        text += &format!("zoom_scale={}\n", self.zoom.time_scale.index());
        text += &format!("zoom_position={}\n", self.zoom.centre_div);
        text += &format!("smooth={}\n", self.smooth);
        // A path that is not text, or has a line break in it, is not kept.
        if let Some(dir) = self.export_dir.as_ref().and_then(|dir| dir.to_str())
            && !dir.contains(['\n', '\r'])
        {
            text += &format!("export_dir={}\n", dir);
        }
        text += &format!("retain={}\n", self.retain.name());
        text += &format!("retain_graded={}\n", self.retain_graded);
        text += &format!("histogram={}\n", self.histogram_on);
        text += &format!("histogram_log={}\n", self.histogram_log);
        text += &format!("view={}\n", self.view.name());
        text += &format!("math={}\n", self.settings.math.name());
        text += &format!("spectrum_points={}\n", self.spectrum_points);
        match self.spectrum_span {
            Some(span) => text += &format!("spectrum_span={span}\n"),
            None => text += "spectrum_span=full\n",
        }
        text += &format!("spectrum_log={}\n", self.spectrum_log);
        text += &format!("spectrum_window={}\n", self.spectrum_window.name());
        text += &format!("spectrum_db_per_div={}\n", self.spectrum_db_per_div);
        match self.spectrum_ref {
            Some(top) => text += &format!("spectrum_top={top}\n"),
            None => text += "spectrum_top=auto\n",
        }
        match self.spectrum_markers {
            Some([a, b]) => text += &format!("spectrum_markers={} {}\n", a as f32, b as f32),
            None => text += "spectrum_markers=peak\n",
        }
        match self.spectrum_levels {
            Some([a, b]) => text += &format!("spectrum_levels={a} {b}\n"),
            None => text += "spectrum_levels=auto\n",
        }
        text += &format!("mcp={}\n", self.mcp);
        for (serial, zeros) in &self.zeros {
            text += &format!("zero={}\n", zeros_text(serial, zeros));
        }
        text += &settings_text(&self.settings);
        text
    }

    /// Where the state is kept.
    fn path() -> Option<PathBuf> {
        Some(folder()?.join("gui.conf"))
    }

    pub fn load() -> Self {
        Self::path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map_or_else(Self::default, |text| Self::from_text(&text))
    }

    pub fn save(&self) {
        let Some(path) = Self::path() else {
            return;
        };
        if let Err(error) = self.save_to(&path) {
            log::debug!("can not write {}: {}", path.display(), error);
        }
    }

    /// Written beside the file and put in its place once it is whole: the
    /// program may be ended while it writes, by a signal.
    fn save_to(&self, path: &Path) -> std::io::Result<()> {
        write_whole(path, &self.to_text())
    }

    /// What a preset has of it, as lines.
    fn preset_text(&self) -> String {
        self.to_text()
            .lines()
            .filter(|line| line.split_once('=').is_some_and(|(key, _)| of_preset(key)))
            .flat_map(|line| [line, "\n"])
            .collect()
    }
}

fn write_whole(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut new = path.as_os_str().to_owned();
    new.push(".new");
    std::fs::write(&new, text)?;
    std::fs::rename(&new, path)
}

/// The folder of the program with the settings of the user's programs.
fn folder() -> Option<PathBuf> {
    let var = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    let dir = if cfg!(windows) {
        PathBuf::from(var("APPDATA")?)
    } else if cfg!(target_os = "macos") {
        PathBuf::from(var("HOME")?).join("Library/Application Support")
    } else {
        match var("XDG_CONFIG_HOME") {
            Some(dir) => PathBuf::from(dir),
            None => PathBuf::from(var("HOME")?).join(".config"),
        }
    };
    Some(dir.join("rusty6022"))
}

/// Whether a value is of a preset: what the controls show and how the
/// capture is shown. Not what is of the program, the window, where files
/// go and the MCP server, nor of what is plugged in: the zeros of a
/// device, its AC modification, the signals of the virtual one.
fn of_preset(key: &str) -> bool {
    !matches!(key, "window" | "export_dir" | "mcp" | "zero" | "ac_mod")
        && !(key.starts_with("ch") && key.ends_with("_signal"))
}

/// The most characters the name of a preset has.
const PRESET_NAME_MOST: usize = 64;

/// The name of a preset as it is kept: what a file can be called on every
/// system, without the spaces around it.
pub fn preset_name(name: &str) -> Result<&str, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("A preset needs a name.".to_owned());
    }
    if name.chars().count() > PRESET_NAME_MOST {
        return Err(format!(
            "A preset name can have at most {PRESET_NAME_MOST} characters."
        ));
    }
    let bad = |c: char| c.is_control() || r#"/\:*?"<>|"#.contains(c);
    if name.starts_with('.') || name.ends_with('.') || name.contains(bad) {
        return Err(
            r#"A preset name cannot contain / \ : * ? " < > | or start or end with a dot."#
                .to_owned(),
        );
    }
    // Windows has these for devices, in every folder, whatever the case
    // and whatever follows a dot after them: a file of that name is not
    // one.
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    let numbered = |prefix: &str| {
        stem.len() == 4
            && stem.is_char_boundary(3)
            && stem[..3].eq_ignore_ascii_case(prefix)
            && stem[3..].chars().all(|c| c.is_ascii_digit())
    };
    if ["CON", "PRN", "AUX", "NUL"]
        .iter()
        .any(|device| stem.eq_ignore_ascii_case(device))
        || numbered("COM")
        || numbered("LPT")
    {
        return Err(format!("`{stem}` is the name of a device on Windows."));
    }
    Ok(name)
}

/// Read-only presets bundled with the GUI, as (name, configuration text) pairs.
pub const BUILT_INS: &[(&str, &str)] = &[
    ("Edges", include_str!("presets/Edges.conf")),
    (
        "Probe compensation",
        include_str!("presets/Probe compensation.conf"),
    ),
];

/// Returns the built-in preset text, ignoring surrounding whitespace and ASCII case.
pub fn built_in(name: &str) -> Option<&'static str> {
    BUILT_INS
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name.trim()))
        .map(|(_, text)| *text)
}

/// The presets: settings kept under a name, each a file of the lines of
/// `gui.conf`, `NAME.conf` in `presets` next to it, to be copied and given
/// away.
pub struct Presets {
    dir: Option<PathBuf>,
}

impl Presets {
    const EXTENSION: &str = "conf";

    pub fn new() -> Self {
        Self {
            dir: folder().map(|folder| folder.join("presets")),
        }
    }

    fn path(&self, name: &str) -> Result<PathBuf, String> {
        let name = preset_name(name)?;
        if built_in(name).is_some() {
            return Err(format!("Preset `{name}` is built-in and read-only."));
        }
        self.file_path(name)
    }

    fn file_path(&self, name: &str) -> Result<PathBuf, String> {
        let dir = self
            .dir
            .as_ref()
            .ok_or("No configuration folder is available to store presets.")?;
        Ok(dir.join(format!("{name}.{}", Self::EXTENSION)))
    }

    // A colon cannot occur in a saved name. Only existing built-in names
    // need this escape, and only for reading or removing the user's file.
    fn user_path(&self, name: &str) -> Result<PathBuf, String> {
        match name.trim().strip_prefix("user:") {
            Some(original) if built_in(original).is_some() => {
                self.file_path(preset_name(original)?)
            }
            _ => self.path(name),
        }
    }

    /// The names of those there are, in order.
    pub fn names(&self) -> Vec<String> {
        let Some(files) = self
            .dir
            .as_ref()
            .and_then(|dir| std::fs::read_dir(dir).ok())
        else {
            return Vec::new();
        };
        let mut names: Vec<String> = files
            .flatten()
            .map(|file| file.path())
            .filter(|path| path.extension().is_some_and(|of| of == Self::EXTENSION))
            .filter_map(|path| Some(path.file_stem()?.to_str()?.to_owned()))
            .filter(|name| preset_name(name) == Ok(name))
            .map(|name| {
                if built_in(&name).is_some() {
                    format!("user:{name}")
                } else {
                    name
                }
            })
            .collect();
        names.sort_by_key(|name| (name.to_lowercase(), name.clone()));
        names
    }

    /// The name there is one kept under that is `name` but for the case of
    /// its letters: to the file systems of Windows and macOS they are the
    /// same file.
    pub fn kept_as(names: &[String], name: &str) -> Option<String> {
        let name = name.trim();
        let lower = name.to_lowercase();
        // The very name first: where the case counts there may be both.
        names
            .iter()
            .find(|kept| *kept == name)
            .or_else(|| names.iter().find(|kept| kept.to_lowercase() == lower))
            .cloned()
    }

    /// Keeps what a preset has of `state` under `name`, in place of one
    /// of that name, and tells the name it is kept under: that of the one
    /// it is in place of, which may be of other case.
    pub fn save(&self, name: &str, state: &State) -> Result<String, String> {
        let name = preset_name(name)?;
        let name = Self::kept_as(&self.names(), name).unwrap_or(name.to_owned());
        let path = self.path(&name)?;
        write_whole(&path, &state.preset_text())
            .map_err(|error| format!("Cannot write {}: {error}", path.display()))?;
        Ok(name)
    }

    /// `state` with what the preset `name` has: what it has not stays.
    pub fn load(&self, name: &str, state: &State) -> Result<State, String> {
        if let Some(text) = built_in(name) {
            let mut state = state.clone();
            state.take_text(text, of_preset);
            return Ok(state);
        }
        let path = self.user_path(name)?;
        let text = std::fs::read_to_string(&path).map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => format!("Preset `{}` does not exist.", name.trim()),
            _ => format!("Cannot read {}: {error}", path.display()),
        })?;
        let mut state = state.clone();
        state.take_text(&text, of_preset);
        Ok(state)
    }

    pub fn delete(&self, name: &str) -> Result<(), String> {
        let path = self.user_path(name)?;
        std::fs::remove_file(&path).map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => format!("Preset `{}` does not exist.", name.trim()),
            _ => format!("Cannot delete {}: {error}", path.display()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generator::Waveform;

    #[test]
    fn there_and_back() {
        let mut settings = Settings {
            time_scale: TimeScale::at_least(20e-6),
            time_offset_div: -3.2,
            trigger_source: 2,
            trigger_slope: TriggerSlope::Both,
            trigger_mode: TriggerMode::Normal,
            trigger_level_div: 1.48,
            cal_frequency: 2500,
            ac_mod: true,
            acquisition: Acquisition::PeakDetect,
            hi_res_order: 4,
            hi_res_flat: false,
            adc_rate: Some(24_000_000),
            math: MathOp::SubReverse,
            ..Settings::default()
        };
        settings.channels[1].enabled = true;
        settings.channels[1].scale = Scale::Mv200;
        settings.channels[1].offset_div = -2.04;
        settings.channels[1].probe = Probe::X10;
        settings.channels[1].coupling = Coupling::Ac;
        settings.signals[1] = Signal {
            waveform: Waveform::Pdm,
            noise: 0.5,
            ..Signal::default()
        };
        let state = State {
            window: Some([1180.0, 720.5]),
            cursors_time_on: true,
            cursors_time: [-1.25, 3.5],
            cursors_level_on: false,
            cursors_level: [0.04, 2.0],
            measures: vec![Measure::Vpp, Measure::Level, Measure::Rise, Measure::ThdN],
            measures_on: false,
            db_unit: DbUnit::Dbm,
            thd_n_limit: ThdNLimit::Khz22,
            zoom_on: true,
            zoom: Zoom {
                time_scale: TimeScale::at_least(2e-6),
                centre_div: -1.75,
            },
            smooth: false,
            export_dir: Some(PathBuf::from("/home/user/my captures=1")),
            retain: Retain::Secs5,
            retain_graded: true,
            histogram_on: true,
            histogram_log: true,
            view: View::Spectrum,
            spectrum_points: 8192,
            spectrum_span: Some(200_000),
            spectrum_log: true,
            spectrum_window: Window::FlatTop,
            spectrum_db_per_div: 2.0,
            spectrum_ref: Some(-14.0),
            spectrum_markers: Some([1250.5, 3e6]),
            spectrum_levels: Some([-20.0, -47.5]),
            mcp: true,
            zeros: vec![
                ("40B291D1B941".to_owned(), {
                    let mut zeros = Zeros::default();
                    zeros.steps[0][0][0] = Some(132.41);
                    zeros.steps[1][3][0] = Some(133.5);
                    zeros.steps[0][2][1] = Some(127.0);
                    zeros
                }),
                // A serial number is what the device says it is.
                ("of two = words".to_owned(), Zeros::default()),
            ],
            settings,
        };
        assert_eq!(State::from_text(&state.to_text()), state);
        assert_eq!(
            State::from_text(&State::default().to_text()),
            State::default()
        );
    }

    #[test]
    fn saved() {
        let dir = std::env::temp_dir().join(format!("rusty6022-state-{}", std::process::id()));
        let path = dir.join("rusty6022").join("gui.conf");
        let state = State {
            cursors_time_on: true,
            ..State::default()
        };
        state.save_to(&path).unwrap();
        // Over what was there, and nothing left beside it.
        State::default().save_to(&path).unwrap();
        state.save_to(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let files = std::fs::read_dir(path.parent().unwrap()).unwrap().count();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(State::from_text(&text), state);
        assert_eq!(files, 1);
    }

    #[test]
    fn built_in_presets() {
        let presets = Presets { dir: None };
        for &(name, text) in BUILT_INS {
            let state = presets.load(name, &State::default()).unwrap();
            let channel = &state.settings.channels[0];
            assert_eq!(channel.scale, Scale::Mv50);
            assert_eq!(channel.offset_div, -2.0);
            assert_eq!(channel.coupling, Coupling::Dc);
            let saved = state.preset_text();
            for line in text.lines() {
                assert!(saved.lines().any(|item| item == line), "{name}: {line}");
            }
            assert!(
                presets
                    .save(&name.to_lowercase(), &state)
                    .unwrap_err()
                    .contains("built-in")
            );
            assert!(presets.delete(name).unwrap_err().contains("built-in"));
        }
    }

    #[test]
    fn presets() {
        let dir = std::env::temp_dir().join(format!("rusty6022-presets-{}", std::process::id()));
        let presets = Presets {
            dir: Some(dir.clone()),
        };
        assert!(presets.names().is_empty());
        let mut kept = State {
            window: Some([1300.0, 800.0]),
            view: View::Spectrum,
            measures_on: false,
            mcp: true,
            ..State::default()
        };
        kept.settings.time_scale = TimeScale::at_least(20e-3);
        kept.settings.ac_mod = true;
        kept.settings.channels[0].probe = Probe::X10;
        assert_eq!(presets.save(" Audio ", &kept).unwrap(), "Audio");
        std::fs::write(dir.join("edges.conf"), "ch1_position=1\n").unwrap();
        assert!(presets.names().contains(&"user:edges".to_owned()));
        let user = presets.load("user:edges", &kept).unwrap();
        assert_eq!(user.settings.channels[0].offset_div, 1.0);
        assert!(presets.save("user:edges", &kept).is_err());
        assert!(presets.delete("edges").is_err());
        presets.delete("user:edges").unwrap();
        assert!(!dir.join("edges.conf").exists());

        presets.save("b", &State::default()).unwrap();
        // In place of the one that differs by the case alone.
        assert_eq!(presets.save("audio", &kept).unwrap(), "Audio");
        assert_eq!(presets.names(), ["Audio", "b"]);

        // What is of the program and of the device stays as it is.
        let mut now = State::default();
        now.settings.signals[0].noise = 3.0;
        let taken = presets.load("Audio", &now).unwrap();
        let mut expected = kept.clone();
        expected.window = None;
        expected.mcp = false;
        expected.settings.ac_mod = false;
        expected.settings.signals = now.settings.signals;
        assert_eq!(taken, expected);

        // Of a file of one line, that line alone.
        std::fs::write(dir.join("one.conf"), "time_scale=3\nwindow=5 5\n").unwrap();
        let taken = presets.load("one", &kept).unwrap();
        let mut expected = kept.clone();
        expected.settings.time_scale = TimeScale::from_index(3).unwrap();
        assert_eq!(taken, expected);

        presets.delete("b").unwrap();
        assert!(presets.delete("b").is_err());
        assert!(presets.load("b", &now).is_err());
        assert_eq!(presets.names(), ["Audio", "one"]);
        std::fs::remove_dir_all(&dir).unwrap();

        for bad in ["", "  ", "a/b", "..", ".hidden", "a\\b", "what?", "a\nb"] {
            assert!(preset_name(bad).is_err(), "{bad:?}");
        }
        for device in ["NUL", "con", "Com1", "lpt9", "aux.old", "nul .x"] {
            assert!(preset_name(device).is_err(), "{device:?}");
        }
        for fine in ["null", "COM", "COM10", "comet", "x.nul", "CONé"] {
            assert_eq!(preset_name(fine), Ok(fine));
        }
        assert!(preset_name(&"a".repeat(65)).is_err());
        assert_eq!(preset_name(" 20 kHz, x10 "), Ok("20 kHz, x10"));
    }

    #[test]
    fn measures() {
        // In their own order whatever the order written, what is not known
        // left out; none is a choice.
        let state = State::from_text("measures=rise,nonsense,vpp\n");
        assert_eq!(state.measures, [Measure::Vpp, Measure::Rise]);
        let state = State::from_text("measures=\n");
        assert!(state.measures.is_empty());
        assert_eq!(State::from_text(&state.to_text()), state);
    }

    #[test]
    fn bad_text() {
        let state = State::from_text(
            "window=0 100\ncursors_time=1 nan\nnonsense\nwhat=ever\nretain=a while\nview=sideways\nmath=div\nspectrum_points=3000\nspectrum_span=3000\n\
             ch1_scale=8\nch1_signal=sine 1000\nch2_probe=x2\nch3_enabled=true\nch1_position=4.5\ntime_scale=25\n\
             time_position=nan\ntrigger_source=4\ntrigger_mode=Never\ncal_frequency=7\n\
             zoom_scale=99\nzoom_position=7\ndb_unit=dBW\nthd_n_limit=21000\n\
             spectrum_window=kaiser\nspectrum_db_per_div=3\nspectrum_top=nan\n\
             spectrum_markers=-5 7\nspectrum_levels=1 inf\n",
        );
        assert_eq!(state, State::default());
    }

    #[test]
    fn markers_on_the_peak() {
        // Put somewhere, and back on the peak: a preset can say either.
        let mut state = State::from_text("spectrum_markers=1000 2000\n");
        assert_eq!(state.spectrum_markers, Some([1000.0, 2000.0]));
        assert!(state.to_text().contains("spectrum_markers=1000 2000\n"));
        state.take_text("spectrum_markers=peak\n", |_| true);
        assert_eq!(state.spectrum_markers, None);
        assert!(state.to_text().contains("spectrum_markers=peak\n"));
        // The cursors of levels as well: where they were never put.
        state.take_text("spectrum_levels=-20 -47.5\n", |_| true);
        assert_eq!(state.spectrum_levels, Some([-20.0, -47.5]));
        state.take_text("spectrum_levels=auto\n", |_| true);
        assert_eq!(state.spectrum_levels, None);
        assert!(state.to_text().contains("spectrum_levels=auto\n"));
    }
}
