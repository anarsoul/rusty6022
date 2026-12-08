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
    /// What the samples of the spectrum are weighted with, its decibels to
    /// the division, and the level at its top if it is set, not found.
    pub spectrum_window: Window,
    pub spectrum_db_per_div: f32,
    pub spectrum_ref: Option<f32>,
    /// The markers of the spectrum, in Hz, and its cursors of levels, in
    /// its unit, once they were put somewhere.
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
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            match key {
                "window" => {
                    state.window = pair(value).filter(|size| size[0] > 0.0 && size[1] > 0.0)
                }
                "cursors_time_on" => state.cursors_time_on = value == "true",
                "cursors_time" => state.cursors_time = pair(value).unwrap_or(state.cursors_time),
                "cursors_level_on" => state.cursors_level_on = value == "true",
                "cursors_level" => state.cursors_level = pair(value).unwrap_or(state.cursors_level),
                // None is a choice too. What is not known is left out.
                "measures" => {
                    let named: Vec<Measure> =
                        value.split(',').filter_map(Measure::from_name).collect();
                    state.measures = Measure::ALL
                        .into_iter()
                        .filter(|measure| named.contains(measure))
                        .collect();
                }
                "thd_n_limit" => {
                    state.thd_n_limit = ThdNLimit::from_name(value).unwrap_or(state.thd_n_limit)
                }
                "db_unit" => {
                    state.db_unit =
                        named(&DbUnit::ALL, DbUnit::label, value).unwrap_or(state.db_unit)
                }
                "zoom_on" => state.zoom_on = value == "true",
                "zoom_scale" => {
                    if let Some(scale) = value.parse().ok().and_then(TimeScale::from_index) {
                        state.zoom.time_scale = scale;
                    }
                }
                "zoom_position" => {
                    if let Some(div) = position(value, H_DIVS / 2.0) {
                        state.zoom.centre_div = div;
                    }
                }
                "zero" => {
                    if let Some((serial, zeros)) = zeros_of(value) {
                        state.zeros.retain(|(of, _)| *of != serial);
                        state.zeros.push((serial, zeros));
                    }
                }
                "smooth" => state.smooth = value != "false",
                "export_dir" if !value.is_empty() => state.export_dir = Some(PathBuf::from(value)),
                "retain" => state.retain = Retain::from_name(value).unwrap_or(state.retain),
                "retain_graded" => state.retain_graded = value == "true",
                "histogram" => state.histogram_on = value == "true",
                "histogram_log" => state.histogram_log = value == "true",
                "view" => state.view = View::from_name(value).unwrap_or(state.view),
                "math" => {
                    state.settings.math = MathOp::from_name(value).unwrap_or(state.settings.math)
                }
                "spectrum_points" => {
                    state.spectrum_points = value
                        .parse()
                        .ok()
                        .filter(|points| SPECTRUM_POINTS.contains(points))
                        .unwrap_or(state.spectrum_points)
                }
                "spectrum_span" => {
                    state.spectrum_span = match value {
                        "full" => None,
                        value => value
                            .parse()
                            .ok()
                            .filter(|span| SPECTRUM_SPANS.contains(span))
                            .or(state.spectrum_span),
                    }
                }
                "spectrum_window" => {
                    state.spectrum_window =
                        Window::from_name(value).unwrap_or(state.spectrum_window)
                }
                "spectrum_db_per_div" => {
                    state.spectrum_db_per_div = value
                        .parse()
                        .ok()
                        .filter(|db| SPECTRUM_DB_PER_DIV.contains(db))
                        .unwrap_or(state.spectrum_db_per_div)
                }
                "spectrum_top" => {
                    state.spectrum_ref = match value {
                        "auto" => None,
                        value => value
                            .parse::<f32>()
                            .ok()
                            .filter(|db| (-200.0..=100.0).contains(db))
                            .or(state.spectrum_ref),
                    }
                }
                "spectrum_markers" => {
                    if let Some([a, b]) =
                        pair(value).filter(|pair| pair.iter().all(|hz| *hz >= 0.0))
                    {
                        state.spectrum_markers = Some([a as f64, b as f64]);
                    }
                }
                "spectrum_levels" => {
                    if let Some(levels) = pair(value) {
                        state.spectrum_levels = Some(levels);
                    }
                }
                "mcp" => state.mcp = value == "true",
                key => take_setting(&mut state.settings, key, value),
            }
        }
        state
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
        text += &format!("spectrum_window={}\n", self.spectrum_window.name());
        text += &format!("spectrum_db_per_div={}\n", self.spectrum_db_per_div);
        match self.spectrum_ref {
            Some(top) => text += &format!("spectrum_top={top}\n"),
            None => text += "spectrum_top=auto\n",
        }
        if let Some([a, b]) = self.spectrum_markers {
            text += &format!("spectrum_markers={} {}\n", a as f32, b as f32);
        }
        if let Some([a, b]) = self.spectrum_levels {
            text += &format!("spectrum_levels={a} {b}\n");
        }
        text += &format!("mcp={}\n", self.mcp);
        for (serial, zeros) in &self.zeros {
            text += &format!("zero={}\n", zeros_text(serial, zeros));
        }
        text += &settings_text(&self.settings);
        text
    }

    /// Where the state is kept: with the settings of the user's programs.
    fn path() -> Option<PathBuf> {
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
        Some(dir.join("rusty6022").join("gui.conf"))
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
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut new = path.as_os_str().to_owned();
        new.push(".new");
        std::fs::write(&new, self.to_text())?;
        std::fs::rename(&new, path)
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
}
