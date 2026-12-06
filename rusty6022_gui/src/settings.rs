//! What the controls show, and what the worker is told of it.
//!
//! The device keeps next to nothing: a gain for each channel, a sample rate,
//! how many channels. Positions, the trigger and the scales between the
//! gains are made here, of the samples.

use rusty6022_lib::protocol::{Sampling, Scale, sampling_for};

use crate::decimate::CIC_ORDER;
use crate::device::{Config, TriggerConfig};
use crate::generator::Signal;

pub const NUM_CHANNELS: usize = 2;

/// Vertical divisions on the screen.
pub const V_DIVS: f32 = 8.0;
/// Horizontal divisions on the screen.
pub const H_DIVS: f32 = 10.0;
/// Positions and levels are set in steps of a division by this.
pub const UNITS_PER_DIV: f32 = 25.0;
/// The most samples a screen is made of: half of a block, so that the
/// trigger can be anywhere on the screen wherever it is found in the block.
pub const SCREEN_SAMPLES: u32 = 10_000;
/// From this rate down a block would take seconds: the samples are shown as
/// they come then, rolling through the screen, without a trigger.
pub const ROLL_RATE: u32 = 10_000;
/// What the inputs let through, about: the device has no filter before its
/// ADC, and samples at 30 MS/s at most.
pub const BANDWIDTH_HZ: f64 = 20e6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Coupling {
    Dc,
    Ac,
}

impl Coupling {
    pub const ALL: [Self; 2] = [Self::Ac, Self::Dc];

    pub fn label(self) -> &'static str {
        match self {
            Self::Dc => "DC",
            Self::Ac => "AC",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Probe {
    X1,
    X10,
    X100,
    X1000,
}

impl Probe {
    pub const ALL: [Self; 4] = [Self::X1, Self::X10, Self::X100, Self::X1000];

    pub fn factor(self) -> f32 {
        match self {
            Self::X1 => 1.0,
            Self::X10 => 10.0,
            Self::X100 => 100.0,
            Self::X1000 => 1000.0,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::X1 => "x1",
            Self::X10 => "x10",
            Self::X100 => "x100",
            Self::X1000 => "x1000",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriggerMode {
    /// Shows what there is if there is no trigger.
    Auto,
    /// Shows nothing new until there is a trigger.
    Normal,
    /// As `Normal`, and stops with the first.
    Single,
}

impl TriggerMode {
    pub const ALL: [Self; 3] = [Self::Auto, Self::Normal, Self::Single];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Normal => "Normal",
            Self::Single => "Single",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriggerSlope {
    Rising,
    Falling,
    Both,
}

impl TriggerSlope {
    pub const ALL: [Self; 3] = [Self::Rising, Self::Falling, Self::Both];

    pub fn label(self) -> &'static str {
        match self {
            Self::Rising => "Rising",
            Self::Falling => "Falling",
            Self::Both => "Both",
        }
    }
}

/// What a sample is made of where the device takes more than one for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Acquisition {
    /// The first of them alone.
    Sample,
    /// All of them, through a filter: see [`crate::decimate`].
    HiRes,
    /// Their mean, with the least and the most of them next to it.
    PeakDetect,
}

impl Acquisition {
    pub const ALL: [Self; 3] = [Self::Sample, Self::HiRes, Self::PeakDetect];

    pub fn label(self) -> &'static str {
        match self {
            Self::Sample => "Sample",
            Self::HiRes => "Hi-res",
            Self::PeakDetect => "Peak detect",
        }
    }
}

/// Seconds per horizontal division: 1, 2 and 5 of each decade from 100 ns
/// to 10 s, by their place in that row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct TimeScale(u8);

impl TimeScale {
    const COUNT: u8 = 25;
    pub const MS1: Self = Self(12);

    /// The fastest first.
    pub fn all() -> impl Iterator<Item = Self> {
        (0..Self::COUNT).map(Self)
    }

    fn parts(self) -> (u32, i32) {
        ([1, 2, 5][self.0 as usize % 3], self.0 as i32 / 3 - 7)
    }

    pub fn secs(self) -> f64 {
        let (digit, exponent) = self.parts();
        digit as f64 * 10f64.powi(exponent)
    }

    /// `500 µs`
    pub fn label(self) -> String {
        let (digit, exponent) = self.parts();
        // Nanoseconds: whole numbers all the way.
        let nanos = digit as u64 * 10u64.pow((exponent + 9) as u32);
        match nanos {
            0..1_000 => format!("{} ns", nanos),
            1_000..1_000_000 => format!("{} µs", nanos / 1_000),
            1_000_000..1_000_000_000 => format!("{} ms", nanos / 1_000_000),
            _ => format!("{} s", nanos / 1_000_000_000),
        }
    }

    /// The name it is remembered by.
    pub fn index(self) -> u8 {
        self.0
    }

    pub fn from_index(index: u8) -> Option<Self> {
        (index < Self::COUNT).then_some(Self(index))
    }

    /// The fastest at which a division is no less than `secs`, or the
    /// slowest there is.
    pub fn at_least(secs: f64) -> Self {
        Self::all()
            .find(|scale| scale.secs() >= secs * 0.999)
            .unwrap_or(Self(Self::COUNT - 1))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChannelSettings {
    pub enabled: bool,
    /// Only a device modified for it can be anything but DC.
    pub coupling: Coupling,
    pub probe: Probe,
    pub scale: Scale,
    /// Vertical position, in divisions from screen centre.
    pub offset_div: f32,
}

impl ChannelSettings {
    /// Volts per division as the probe sees them.
    pub fn volts_per_div(&self) -> f32 {
        self.scale.volts() * self.probe.factor()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub channels: [ChannelSettings; NUM_CHANNELS],
    pub time_scale: TimeScale,
    /// Where the trigger point is, in divisions from screen centre.
    pub time_offset_div: f32,
    /// 1-based channel number.
    pub trigger_source: usize,
    pub trigger_slope: TriggerSlope,
    pub trigger_mode: TriggerMode,
    /// Trigger level, in divisions from screen centre.
    pub trigger_level_div: f32,
    /// Of the square on the calibration output, in Hz.
    pub cal_frequency: u32,
    /// The device has the modification for AC coupling. It can not tell.
    pub ac_mod: bool,
    /// What a sample is made of at the rates below the 10 MS/s the device
    /// takes them at.
    pub acquisition: Acquisition,
    /// The order of the filter of Hi-res.
    pub hi_res_order: u8,
    /// What the channels of the virtual device get.
    pub signals: [Signal; NUM_CHANNELS],
}

impl Default for Settings {
    fn default() -> Self {
        let channel = |enabled| ChannelSettings {
            enabled,
            coupling: Coupling::Dc,
            probe: Probe::X1,
            scale: Scale::V1,
            offset_div: 0.0,
        };
        Self {
            channels: [channel(true), channel(false)],
            time_scale: TimeScale::MS1,
            time_offset_div: 0.0,
            trigger_source: 1,
            trigger_slope: TriggerSlope::Rising,
            trigger_mode: TriggerMode::Auto,
            trigger_level_div: 0.0,
            cal_frequency: 1000,
            ac_mod: false,
            acquisition: Acquisition::HiRes,
            hi_res_order: CIC_ORDER,
            signals: Default::default(),
        }
    }
}

impl Settings {
    /// 1-based numbers of the channels that are on.
    pub fn enabled_channels(&self) -> Vec<usize> {
        (1..=NUM_CHANNELS)
            .filter(|ch| self.channels[ch - 1].enabled)
            .collect()
    }

    /// How many channels the device is to sample: there is no channel 2
    /// without channel 1.
    pub fn sampled_channels(&self) -> u8 {
        if self.channels[1].enabled { 2 } else { 1 }
    }

    /// The rate for the time base: the fastest at which the screen is no
    /// more than `SCREEN_SAMPLES`, and that gets through USB.
    pub fn sampling(&self) -> Sampling {
        sampling_for(
            H_DIVS as f64 * self.time_scale.secs(),
            SCREEN_SAMPLES,
            self.sampled_channels(),
        )
    }

    /// Whether the samples roll through the screen as they come.
    pub fn roll(&self) -> bool {
        self.sampling().rate <= ROLL_RATE
    }

    /// The channel the trigger is of, 1-based: the one chosen if it is on,
    /// the other one if only that is.
    pub fn trigger_channel(&self) -> usize {
        let chosen = self.trigger_source.clamp(1, NUM_CHANNELS);
        if self.channels[chosen - 1].enabled || !self.channels[NUM_CHANNELS - chosen].enabled {
            chosen
        } else {
            NUM_CHANNELS + 1 - chosen
        }
    }

    /// What the worker is to capture and how.
    pub fn config(&self) -> Config {
        let sampling = self.sampling();
        let per_div = sampling.rate as f64 * self.time_scale.secs();
        let source = self.trigger_channel() - 1;
        let channel = &self.channels[source];
        let volts = channel.scale.volts();
        Config {
            scales: [self.channels[0].scale, self.channels[1].scale],
            enabled: [self.channels[0].enabled, self.channels[1].enabled],
            dc: [0, 1].map(|idx| !self.ac_mod || self.channels[idx].coupling == Coupling::Dc),
            sampling,
            acquisition: self.acquisition,
            order: self.hi_res_order,
            roll: self.roll(),
            cal_frequency: self.cal_frequency,
            trigger: TriggerConfig {
                source,
                slope: self.trigger_slope,
                mode: self.trigger_mode,
                level: (self.trigger_level_div - channel.offset_div) * volts,
                // More than the noise: of what the screen shows, and of the
                // steps of the ADC, which are a fifth of a division at the
                // finest scale.
                hysteresis: (0.15 * volts).max(2.0 / channel.scale.steps_per_volt()),
                before: ((H_DIVS / 2.0 + self.time_offset_div) as f64 * per_div) as f32,
                screen: (H_DIVS as f64 * per_div) as f32,
            },
        }
    }
}

/// What a division of a channel is worth with its probe: `10 V` for 1 V
/// with a x10 probe.
pub fn format_scale(scale: Scale, probe: Probe) -> String {
    let millivolts = (scale.volts() * probe.factor() * 1000.0).round() as u64;
    match millivolts {
        0..1_000 => format!("{} mV", millivolts),
        1_000..1_000_000 => format!("{} V", millivolts / 1_000),
        _ => format!("{} kV", millivolts / 1_000_000),
    }
}

/// Volts with three digits, whatever their size: `-888 mV`, `8.88 V`,
/// `88.8 V`, `888 V`, `8.88 kV`. The unit and the place of the point are
/// those of the rounded value, so that it never has a digit more, and is
/// never wider than `-888 mV`: the measurements rely on that to stay where
/// they are.
pub fn format_volts(volts: f32) -> String {
    // Adding zero makes a plain one of a negative zero.
    let millis = (volts * 1000.0).round() + 0.0;
    if millis.abs() < 1000.0 {
        return format!("{:.0} mV", millis);
    }
    let (value, unit) = if volts.abs() < 999.5 {
        (volts, "V")
    } else {
        (volts / 1000.0, "kV")
    };
    let decimals = if value.abs() < 9.995 {
        2
    } else if value.abs() < 99.95 {
        1
    } else {
        0
    };
    format!("{:.*} {}", decimals, value, unit)
}

/// A frequency of the calibration output: `1.2 kHz`.
pub fn format_cal_frequency(hz: u32) -> String {
    if hz < 1000 {
        format!("{} Hz", hz)
    } else if hz.is_multiple_of(1000) {
        format!("{} kHz", hz / 1000)
    } else {
        format!("{:.1} kHz", hz as f32 / 1000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_with_probes() {
        assert_eq!(format_scale(Scale::Mv20, Probe::X1), "20 mV");
        assert_eq!(format_scale(Scale::Mv100, Probe::X10), "1 V");
        assert_eq!(format_scale(Scale::V5, Probe::X1000), "5 kV");
    }

    #[test]
    fn volts() {
        assert_eq!(format_volts(0.0), "0 mV");
        assert_eq!(format_volts(-0.0003), "0 mV");
        assert_eq!(format_volts(-0.1234), "-123 mV");
        assert_eq!(format_volts(0.9994), "999 mV");
        // Not `1000 mV`, nor `10.00 V`.
        assert_eq!(format_volts(0.9996), "1.00 V");
        assert_eq!(format_volts(-3.3), "-3.30 V");
        assert_eq!(format_volts(9.996), "10.0 V");
        assert_eq!(format_volts(-99.96), "-100 V");
        assert_eq!(format_volts(999.4), "999 V");
        assert_eq!(format_volts(999.6), "1.00 kV");
        assert_eq!(format_volts(-5000.0), "-5.00 kV");
    }

    #[test]
    fn time_scales() {
        let all: Vec<TimeScale> = TimeScale::all().collect();
        assert_eq!(all[0].label(), "100 ns");
        assert_eq!(all[1].label(), "200 ns");
        assert_eq!(all[5].label(), "5 µs");
        assert_eq!(TimeScale::MS1.label(), "1 ms");
        assert_eq!(all[24].label(), "10 s");
        assert!((TimeScale::MS1.secs() - 1e-3).abs() < 1e-12);
        assert!((all[0].secs() - 100e-9).abs() < 1e-15);
        for pair in all.windows(2) {
            assert!(pair[0].secs() < pair[1].secs());
        }
        for scale in all {
            assert_eq!(TimeScale::from_index(scale.index()), Some(scale));
            assert_eq!(TimeScale::at_least(scale.secs()), scale);
        }
        assert_eq!(TimeScale::from_index(25), None);
        assert_eq!(TimeScale::at_least(3e-3).label(), "5 ms");
        assert_eq!(TimeScale::at_least(100.0).label(), "10 s");
    }

    #[test]
    fn rates() {
        let mut settings = Settings::default();
        assert_eq!(settings.sampling().rate, 1_000_000);
        assert!(!settings.roll());
        // As fast as one channel gets through, and as two do.
        settings.time_scale = TimeScale::all().next().unwrap();
        assert_eq!(settings.sampling().rate, 30_000_000);
        settings.channels[1].enabled = true;
        assert_eq!(settings.sampling().rate, 15_000_000);
        // Channel 2 alone is sampled as both.
        settings.channels[0].enabled = false;
        assert_eq!(settings.sampled_channels(), 2);
        assert_eq!(settings.sampling().rate, 15_000_000);

        settings.time_scale = TimeScale::at_least(50e-3);
        assert_eq!(settings.sampling().rate, 20_000);
        assert!(!settings.roll());
        settings.time_scale = TimeScale::at_least(100e-3);
        assert_eq!(settings.sampling().rate, 10_000);
        assert!(settings.roll());
    }

    #[test]
    fn trigger() {
        let mut settings = Settings::default();
        settings.channels[0].scale = Scale::V2;
        settings.channels[0].offset_div = -1.0;
        settings.trigger_level_div = 0.5;
        settings.time_offset_div = -2.0;
        let config = settings.config();
        assert_eq!(config.trigger.source, 0);
        assert_eq!(config.trigger.level, 3.0);
        // 1000 samples to the division at 1 ms.
        assert_eq!(config.trigger.before, 3000.0);
        assert_eq!(config.trigger.screen, 10_000.0);

        // The source that is off gives way to the one that is on.
        settings.trigger_source = 2;
        assert_eq!(settings.trigger_channel(), 1);
        settings.channels[1].enabled = true;
        assert_eq!(settings.trigger_channel(), 2);
        settings.channels[0].enabled = false;
        settings.trigger_source = 1;
        assert_eq!(settings.trigger_channel(), 2);
    }

    #[test]
    fn couplings() {
        let mut settings = Settings::default();
        settings.channels[0].coupling = Coupling::Ac;
        assert_eq!(settings.config().dc, [true, true]);
        settings.ac_mod = true;
        assert_eq!(settings.config().dc, [false, true]);
    }

    #[test]
    fn cal_frequencies() {
        assert_eq!(format_cal_frequency(32), "32 Hz");
        assert_eq!(format_cal_frequency(1000), "1 kHz");
        assert_eq!(format_cal_frequency(2500), "2.5 kHz");
    }
}
