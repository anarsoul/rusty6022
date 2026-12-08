//! What the controls show, and what the worker is told of it.
//!
//! The device keeps next to nothing: a gain for each channel, a sample rate,
//! how many channels. Positions, the trigger and the scales between the
//! gains are made here, of the samples.

use rusty6022_lib::protocol::{Sampling, Scale, fastest_rate, sampling_for};

use crate::analysis::MathOp;
use crate::device::{BLOCK_SAMPLES, Config, TriggerConfig, TriggerSource};
use crate::generator::Signal;
use crate::screen::MATH_CHANNEL;
pub use rusty6022_lib::decimate::Acquisition;
use rusty6022_lib::decimate::CIC_ORDER;
pub use rusty6022_lib::trigger::Slope as TriggerSlope;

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
/// The least samples of the screen the zoom shows: five to the division.
pub const ZOOM_SAMPLES: f64 = 50.0;
/// From this rate down a block would take seconds: the samples are shown as
/// they come then, rolling through the screen, without a trigger.
pub const ROLL_RATE: u32 = 10_000;

/// The most samples of the device, of each channel, that a block is made
/// of. A block takes as long whatever the device samples at; this is of
/// the work it is to make the samples of it. As it is it holds nothing
/// back: the longest block is a second, of 30 MS/s.
pub const HI_RES_BLOCK_MOST: u64 = 32_000_000;
/// The rates of the device there are to choose from for the most the ADC
/// samples at, below the fastest: see [`Settings::adc_rate`].
pub const ADC_RATES: [u32; 12] = [
    24_000_000, 16_000_000, 15_000_000, 12_000_000, 10_000_000, 8_000_000, 6_000_000, 5_000_000,
    4_000_000, 3_000_000, 2_000_000, 1_000_000,
];
/// The most the ADC samples at as it comes: see [`Settings::adc_rate`].
pub const ADC_RATE: u32 = ADC_RATES[0];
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

/// What the controls call a choice that the library has: it has no words
/// for the window.
pub trait Label {
    fn label(self) -> &'static str;
}

impl Label for TriggerSlope {
    fn label(self) -> &'static str {
        match self {
            Self::Rising => "Rising",
            Self::Falling => "Falling",
            Self::Both => "Both",
        }
    }
}

impl Label for Acquisition {
    fn label(self) -> &'static str {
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
    /// 1-based channel number, or `MATH_CHANNEL`.
    pub trigger_source: usize,
    pub trigger_slope: TriggerSlope,
    pub trigger_mode: TriggerMode,
    /// Trigger level, in divisions from screen centre.
    pub trigger_level_div: f32,
    /// Of the square on the calibration output, in Hz.
    pub cal_frequency: u32,
    /// The device has the modification for AC coupling. It can not tell.
    pub ac_mod: bool,
    /// What a sample is made of at the rates below the one the device
    /// takes them at, and with it that one: see [`Settings::sampling`].
    pub acquisition: Acquisition,
    /// The order of the filter of Hi-res.
    pub hi_res_order: u8,
    /// Hi-res has `Flat` after its filter: see [`rusty6022_lib::decimate::Flat`].
    pub hi_res_flat: bool,
    /// The most the ADC is to sample at where it samples as fast as it
    /// can, or `None` for that. What is next to a multiple of the rate of
    /// the ADC, and to 0 Hz, is in what is made of its samples: a stream
    /// of bits has least of its noise next to the multiples of its own
    /// rate, and most between them. 24 MS/s as it comes: at 30 MS/s the
    /// ADC of a DSO-6022BE made harmonics of a sine that it did not at 24
    /// and 16 MS/s, the second 7 to 12 dB more and the third and the
    /// fifth where there were none.
    pub adc_rate: Option<u32>,
    /// What the channels of the virtual device get.
    pub signals: [Signal; NUM_CHANNELS],
    /// The trace computed from both channels. Kept as set while it is not
    /// shown, with a channel off.
    pub math: MathOp,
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
            hi_res_flat: true,
            adc_rate: Some(ADC_RATE),
            signals: Default::default(),
            math: MathOp::Off,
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
    /// more than `SCREEN_SAMPLES`, and that gets through USB. Where the
    /// samples are made of all the device takes for them, it takes as
    /// many as it can, or as `adc_rate` allows: see
    /// [`Sampling::oversampled`]. `Sample` leaves the device at the rate
    /// OpenHantek has for the time base.
    pub fn sampling(&self) -> Sampling {
        let channels = self.sampled_channels();
        let sampling = sampling_for(
            H_DIVS as f64 * self.time_scale.secs(),
            SCREEN_SAMPLES,
            channels,
        );
        if self.acquisition == Acquisition::Sample {
            return sampling;
        }
        // Samples that roll are in no block.
        let block = if sampling.rate <= ROLL_RATE {
            0.0
        } else {
            BLOCK_SAMPLES as f64 / sampling.rate as f64
        };
        let fastest = fastest_rate(channels).min(self.adc_rate.unwrap_or(u32::MAX));
        sampling.oversampled(block, HI_RES_BLOCK_MOST, fastest)
    }

    /// Whether the samples roll through the screen as they come.
    pub fn roll(&self) -> bool {
        self.sampling().rate <= ROLL_RATE
    }

    /// The time bases the zoom can have, the fastest first: faster than
    /// that of the screen, and none that leaves it less than
    /// [`ZOOM_SAMPLES`] of the samples of the screen, where it would show
    /// little but the curve between them.
    pub fn zoom_scales(&self) -> Vec<TimeScale> {
        let rate = self.sampling().rate as f64;
        TimeScale::all()
            .take_while(|scale| *scale != self.time_scale)
            .filter(|scale| rate * scale.secs() * H_DIVS as f64 >= ZOOM_SAMPLES)
            .collect()
    }

    /// Whether there is a math trace: with both channels and an operation.
    pub fn math_shown(&self) -> bool {
        self.math != MathOp::Off && self.channels.iter().all(|channel| channel.enabled)
    }

    /// What a division of the math trace is, in its unit.
    pub fn math_per_div(&self) -> f32 {
        self.math
            .per_div([0, 1].map(|idx| self.channels[idx].volts_per_div()))
    }

    /// What the trigger is of: the math trace, `MATH_CHANNEL`, if it is
    /// chosen and there is one, or a channel, 1-based: the one chosen if
    /// it is on, the other one if only that is. Channel 1 where the math
    /// trace was chosen and is not there.
    pub fn trigger_channel(&self) -> usize {
        if self.trigger_source == MATH_CHANNEL && self.math_shown() {
            return MATH_CHANNEL;
        }
        let chosen = match self.trigger_source {
            MATH_CHANNEL => 1,
            chosen => chosen.clamp(1, NUM_CHANNELS),
        };
        if self.channels[chosen - 1].enabled || !self.channels[NUM_CHANNELS - chosen].enabled {
            chosen
        } else {
            NUM_CHANNELS + 1 - chosen
        }
    }

    /// Where on the screen the zero of what the trigger is of is, in
    /// divisions from the centre, and what a division of it is, with the
    /// probe: the trigger level is told in that.
    pub fn trigger_scale(&self) -> (f32, f32) {
        match self.trigger_channel() {
            MATH_CHANNEL => (0.0, self.math_per_div()),
            channel => {
                let channel = &self.channels[channel - 1];
                (channel.offset_div, channel.volts_per_div())
            }
        }
    }

    /// The unit of what the trigger is of: volts, or that of the math
    /// trace.
    pub fn trigger_unit(&self) -> &'static str {
        match self.trigger_channel() {
            MATH_CHANNEL => self.math.unit(),
            _ => "V",
        }
    }

    /// The source of the trigger for the worker, its level and the
    /// hysteresis, both in the unit of the source.
    fn trigger_of(&self) -> (TriggerSource, f32, f32) {
        // More than the noise: of what the screen shows, and of the steps
        // of the ADC, which are a fifth of a division at the finest scale.
        const NOISE_DIVS: f32 = 0.15;
        const NOISE_STEPS: f32 = 2.0;
        let source = self.trigger_channel();
        if source == MATH_CHANNEL {
            // The math trace is of volts at the probes, with zero at the
            // centre of the screen.
            let probes = [0, 1].map(|idx| self.channels[idx].probe.factor());
            let per_div = self.math_per_div();
            let steps = [0, 1]
                .map(|idx| NOISE_STEPS / self.channels[idx].scale.steps_per_volt() * probes[idx]);
            let steps = match self.math {
                // A step of one channel is as much of the product as the
                // other channel is large: taken to be a division.
                MathOp::Mul => {
                    steps[0] * self.channels[1].volts_per_div()
                        + steps[1] * self.channels[0].volts_per_div()
                }
                _ => steps[0] + steps[1],
            };
            (
                TriggerSource::Math {
                    op: self.math,
                    probes,
                },
                self.trigger_level_div * per_div,
                (NOISE_DIVS * per_div).max(steps),
            )
        } else {
            // In volts at the input, which the worker has.
            let channel = &self.channels[source - 1];
            let volts = channel.scale.volts();
            (
                TriggerSource::Channel(source - 1),
                (self.trigger_level_div - channel.offset_div) * volts,
                (NOISE_DIVS * volts).max(NOISE_STEPS / channel.scale.steps_per_volt()),
            )
        }
    }

    /// What the worker is to capture and how.
    pub fn config(&self) -> Config {
        let sampling = self.sampling();
        let per_div = sampling.rate as f64 * self.time_scale.secs();
        let (source, level, hysteresis) = self.trigger_of();
        Config {
            scales: [self.channels[0].scale, self.channels[1].scale],
            enabled: [self.channels[0].enabled, self.channels[1].enabled],
            dc: [0, 1].map(|idx| !self.ac_mod || self.channels[idx].coupling == Coupling::Dc),
            sampling,
            acquisition: self.acquisition,
            order: self.hi_res_order,
            flat: self.hi_res_flat,
            roll: self.roll(),
            cal_frequency: self.cal_frequency,
            trigger: TriggerConfig {
                source,
                slope: self.trigger_slope,
                mode: self.trigger_mode,
                level,
                hysteresis,
                before: ((H_DIVS / 2.0 + self.time_offset_div) as f64 * per_div) as f32,
                screen: (H_DIVS as f64 * per_div) as f32,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_scales() {
        let labels = |settings: &Settings| -> Vec<String> {
            let scales = settings.zoom_scales();
            [scales.first(), scales.last()]
                .into_iter()
                .flatten()
                .map(|scale| scale.label())
                .collect()
        };
        // Of 1 MS/s, 50 samples are 50 µs.
        let mut settings = Settings {
            time_scale: TimeScale::MS1,
            ..Settings::default()
        };
        assert_eq!(labels(&settings), ["5 µs", "500 µs"]);
        // Of the 5 kS/s that roll there, 10 ms.
        settings.time_scale = TimeScale::at_least(0.2);
        assert_eq!(labels(&settings), ["1 ms", "100 ms"]);
        // Nothing is faster than the fastest.
        settings.time_scale = TimeScale::all().next().unwrap();
        assert!(settings.zoom_scales().is_empty());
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
        // Hi-res has the ADC at 24 MS/s, Sample at what the time base
        // has, and Max as fast as USB takes it.
        assert_eq!(settings.sampling().raw_rate(), 24_000_000);
        let fastest = |acquisition, adc_rate| {
            Settings {
                acquisition,
                adc_rate,
                ..Settings::default()
            }
            .sampling()
            .raw_rate()
        };
        assert_eq!(fastest(Acquisition::Sample, Some(ADC_RATE)), 10_000_000);
        assert_eq!(fastest(Acquisition::HiRes, None), 30_000_000);
        assert_eq!(fastest(Acquisition::PeakDetect, None), 30_000_000);
        assert_eq!(fastest(Acquisition::PeakDetect, Some(ADC_RATE)), 24_000_000);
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
        assert_eq!(config.trigger.source, TriggerSource::Channel(0));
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
    fn trigger_on_the_math() {
        let mut settings = Settings {
            trigger_source: MATH_CHANNEL,
            trigger_level_div: 1.5,
            math: MathOp::Sub,
            ..Settings::default()
        };
        // Without a math trace, with one channel, it is channel 1.
        assert_eq!(settings.trigger_channel(), 1);
        assert_eq!(settings.config().trigger.source, TriggerSource::Channel(0));

        // 2 V and, with the probe, 5 V to the division: the math trace
        // has 5 V, wherever the channels are on the screen.
        settings.channels[1].enabled = true;
        settings.channels[0].scale = Scale::V2;
        settings.channels[0].offset_div = -1.0;
        settings.channels[1].scale = Scale::Mv500;
        settings.channels[1].probe = Probe::X10;
        assert_eq!(settings.trigger_channel(), MATH_CHANNEL);
        let trigger = settings.config().trigger;
        assert_eq!(
            trigger.source,
            TriggerSource::Math {
                op: MathOp::Sub,
                probes: [1.0, 10.0]
            }
        );
        assert_eq!(trigger.level, 7.5);
        assert_eq!(trigger.hysteresis, 0.75);

        // Of a product, V²: 2 V times 5 V to the division.
        settings.math = MathOp::Mul;
        assert_eq!(settings.config().trigger.level, 15.0);

        // With a channel as the source the worker is told nothing of the
        // math, and nothing new when it changes.
        settings.trigger_source = 2;
        let config = settings.config();
        settings.math = MathOp::Add;
        assert_eq!(settings.config(), config);

        settings.trigger_source = MATH_CHANNEL;
        settings.math = MathOp::Off;
        assert_eq!(settings.trigger_channel(), 1);
    }

    #[test]
    fn couplings() {
        let mut settings = Settings::default();
        settings.channels[0].coupling = Coupling::Ac;
        assert_eq!(settings.config().dc, [true, true]);
        settings.ac_mod = true;
        assert_eq!(settings.config().dc, [false, true]);
    }
}
