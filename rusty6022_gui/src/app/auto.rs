//! Auto: finding settings that show the signal. It sets something, and
//! goes on with the capture that is made with it: of the settings and a
//! capture alone, so it can be tried without a window.

use rusty6022_lib::Scale;

use crate::device::Frame;
use crate::measure;
use crate::screen::{MATH_CHANNEL, Trace};
use crate::settings::{
    Acquisition, H_DIVS, NUM_CHANNELS, Settings, TimeScale, TriggerMode, TriggerSlope,
    UNITS_PER_DIV, V_DIVS,
};

/// The time bases the period of the signal is looked for at, by the
/// seconds of a division: a block is 0.7 ms at the first, 20 ms at the
/// second and a second at the third. The fastest first, where nothing that
/// can be seen at all is aliased.
const TIME_SCALES: [f64; 3] = [100e-9, 1e-3, 50e-3];

/// How often another gain is tried to find the scales.
const SCALE_TRIES: u8 = 3;

/// How many divisions of the screen a signal is let take.
const SPAN_DIVS: f32 = 6.0;

/// A signal of less than this many divisions has no period to look for.
const FLAT_DIVS: f32 = 0.5;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Step {
    /// Finding the scale and the position of each channel, with so many
    /// tries left.
    Scales(u8),
    /// Finding the time base, at this one of `TIME_SCALES`.
    Period(usize),
}

#[derive(Default)]
pub struct Auto {
    /// What it is at, if it is at anything.
    step: Option<Step>,
    /// What `Acquire` was before it was made `Sample` to find the scales,
    /// to have it so again.
    acquisition: Option<Acquisition>,
    /// Whether it was ended before it was through, when it ran last.
    cut_short: bool,
}

/// The channel the trigger is to be of. Not the math trace: the scales and
/// the middle of the signal are found of the channels.
fn trigger_channel(settings: &Settings) -> usize {
    match settings.trigger_channel() {
        MATH_CHANNEL => 1,
        channel => channel,
    }
}

impl Auto {
    pub fn running(&self) -> bool {
        self.step.is_some()
    }

    /// Whether it was ended before it was through, when it ran last: what
    /// the settings are then is not what it would have found.
    pub fn cut_short(&self) -> bool {
        self.cut_short
    }

    /// Starts: scales first, with the gain that takes the most, then the
    /// time base. The captures to go on with are to be made by whoever
    /// starts it.
    pub fn start(&mut self, settings: &mut Settings) {
        for channel in &mut settings.channels {
            channel.scale = Scale::V1;
            channel.offset_div = 0.0;
        }
        settings.time_scale = TimeScale::MS1;
        settings.time_offset_div = 0.0;
        settings.trigger_mode = TriggerMode::Auto;
        settings.trigger_slope = TriggerSlope::Rising;
        settings.trigger_source = trigger_channel(settings);
        settings.trigger_level_div = 0.0;
        // The scales are to take all of the signal, what the mean of
        // Hi-res evens out too: of a stream of bits far faster than the
        // samples that is next to all of it.
        self.acquisition.get_or_insert(settings.acquisition);
        settings.acquisition = Acquisition::Sample;
        self.step = Some(Step::Scales(SCALE_TRIES));
        self.cut_short = false;
    }

    /// Ends it wherever it is, with what it changed for its own use as it
    /// was.
    pub fn end(&mut self, settings: &mut Settings) {
        // It is ended after it is through as well, with every stop.
        self.cut_short |= self.step.take().is_some();
        if let Some(acquisition) = self.acquisition.take() {
            settings.acquisition = acquisition;
        }
    }

    /// Goes on with a capture made at `settings`, and its traces as they
    /// are on the screen. Tells whether it set the trigger level to where
    /// the signal is now: that is its last step, if it found a signal.
    pub fn step(&mut self, settings: &mut Settings, frame: &Frame, traces: &[Trace]) -> bool {
        let Some(step) = self.step else {
            return false;
        };
        match step {
            Step::Scales(tries) => {
                let mut other_gain = false;
                for (channel, volts) in &frame.channels {
                    let of = &mut settings.channels[channel - 1];
                    let (scale, offset_div) = auto_scale(volts);
                    other_gain |= scale.gain() != of.scale.gain();
                    of.scale = scale;
                    of.offset_div = offset_div;
                }
                // At another gain the samples are finer, or no longer
                // clipped: what was found is found again of those.
                self.step = Some(if other_gain && tries > 0 {
                    Step::Scales(tries - 1)
                } else {
                    settings.time_scale = TimeScale::at_least(TIME_SCALES[0]);
                    if let Some(acquisition) = self.acquisition.take() {
                        settings.acquisition = acquisition;
                    }
                    Step::Period(0)
                });
                false
            }
            Step::Period(at) => {
                // Of the trigger channel if it has a signal, of the other
                // one if only that has.
                let source = trigger_channel(settings);
                let cycles = [source, NUM_CHANNELS + 1 - source]
                    .into_iter()
                    .filter_map(|channel| {
                        let trace = traces.iter().find(|trace| trace.channel == channel)?;
                        let (min, max, _) = trace.min_max_mean()?;
                        (max - min >= FLAT_DIVS).then_some(())?;
                        Some((channel, measure::cycles(&trace.whole)?))
                    })
                    .next();
                let rate = frame.config.sampling.rate as f64;
                match cycles {
                    Some((channel, cycles)) => {
                        // Two and a half periods on the screen, or more.
                        let period = cycles.period as f64 / rate;
                        settings.time_scale = TimeScale::at_least(period * 2.5 / H_DIVS as f64);
                        settings.trigger_source = channel;
                        // The middle of the signal is the middle of the
                        // screen by now.
                        settings.trigger_level_div = 0.0;
                        self.step = None;
                        true
                    }
                    None if at + 1 < TIME_SCALES.len() => {
                        settings.time_scale = TimeScale::at_least(TIME_SCALES[at + 1]);
                        self.step = Some(Step::Period(at + 1));
                        false
                    }
                    None => {
                        settings.time_scale = TimeScale::MS1;
                        self.step = None;
                        false
                    }
                }
            }
        }
    }
}

/// The scale at which a signal of these volts takes no more than
/// `SPAN_DIVS` and the input is not driven beyond what it takes, and the
/// position that puts its middle on that of the screen.
fn auto_scale(volts: &[f32]) -> (Scale, f32) {
    let min = volts.iter().copied().fold(f32::INFINITY, f32::min);
    let max = volts.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    if min > max {
        return (Scale::V1, 0.0);
    }
    let scale = Scale::ALL
        .into_iter()
        .find(|scale| {
            max - min <= SPAN_DIVS * scale.volts()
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::BLOCK_SAMPLES;
    use crate::screen;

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

    /// Has Auto go on, with captures of what `volts` are at a time in
    /// seconds on channel 1, until it ends. Tells how many captures that
    /// took, and whether it set the trigger level.
    fn run(auto: &mut Auto, settings: &mut Settings, volts: impl Fn(f64) -> f32) -> (usize, bool) {
        let mut set = false;
        for captures in 0..20 {
            if !auto.running() {
                return (captures, set);
            }
            let config = settings.config();
            let rate = config.sampling.rate as f64;
            let frame = Frame {
                channels: vec![(
                    1,
                    (0..BLOCK_SAMPLES)
                        .map(|at| volts(at as f64 / rate))
                        .collect(),
                )],
                extremes: Vec::new(),
                config,
                trigger_at: (BLOCK_SAMPLES / 2) as f32,
                triggered: true,
                clipped: [false; 2],
                signals: None,
            };
            let traces = screen::decode(&frame, settings);
            set |= auto.step(settings, &frame, &traces);
        }
        panic!("Auto does not end");
    }

    fn sine(hz: f64, amplitude: f32, offset: f32) -> impl Fn(f64) -> f32 {
        move |secs| offset + amplitude * (std::f64::consts::TAU * hz * secs).sin() as f32
    }

    #[test]
    fn tells_when_cut_short() {
        let mut settings = Settings::default();
        let mut auto = Auto::default();
        assert!(!auto.cut_short());
        // Through, and ended after: as a stop does.
        auto.start(&mut settings);
        run(&mut auto, &mut settings, sine(1e3, 1.0, 0.0));
        auto.end(&mut settings);
        assert!(!auto.cut_short());
        // Ended while it ran, and then anew.
        auto.start(&mut settings);
        auto.end(&mut settings);
        assert!(!auto.running() && auto.cut_short());
        auto.end(&mut settings);
        assert!(auto.cut_short());
        auto.start(&mut settings);
        assert!(!auto.cut_short());
    }

    #[test]
    fn finds_a_sine() {
        // Settings that show nothing of it, and Peak detect, which is to
        // be had again after.
        let mut settings = Settings {
            time_scale: TimeScale::at_least(1.0),
            time_offset_div: 3.0,
            trigger_level_div: -3.0,
            trigger_mode: TriggerMode::Normal,
            acquisition: Acquisition::PeakDetect,
            ..Settings::default()
        };
        settings.channels[0].scale = Scale::Mv20;
        settings.channels[0].offset_div = 2.0;
        // A trigger on a math trace that is not there: on channel 1 then.
        settings.trigger_source = MATH_CHANNEL;
        let mut auto = Auto::default();
        auto.start(&mut settings);
        assert!(auto.running());
        assert_eq!(settings.trigger_source, 1);
        assert_eq!(settings.acquisition, Acquisition::Sample);
        assert_eq!(settings.channels[0].scale, Scale::V1);

        // 1 kHz from -0.3 to 0.7 V: a volt over six divisions of 200 mV,
        // its middle moved to that of the screen; two and a half periods
        // are 2.5 ms, which ten divisions of 500 µs take. One capture for
        // the scale, one more at its gain, and two for the period: the
        // block of the fastest time base is less than one.
        let (captures, set) = run(&mut auto, &mut settings, sine(1000.0, 0.5, 0.2));
        assert_eq!((captures, set), (4, true));
        assert_eq!(settings.channels[0].scale, Scale::Mv200);
        assert_eq!(settings.channels[0].offset_div, -1.0);
        assert_eq!(settings.time_scale, TimeScale::at_least(500e-6));
        assert_eq!(settings.trigger_level_div, 0.0);
        assert_eq!(settings.trigger_mode, TriggerMode::Auto);
        assert_eq!(settings.acquisition, Acquisition::PeakDetect);
    }

    #[test]
    fn finds_a_slow_one() {
        // 20 Hz: no period in the blocks of the first two time bases,
        // which are 0.7 and 20 ms.
        //
        // The scales are found in a block of 20 ms, which is not all of
        // a signal this slow: here the part from 0 to 2 V, each time, and
        // the scale is the one for that, not for the -2 to 2 V there are.
        // With a device the blocks are of other parts each time.
        let mut settings = Settings::default();
        let mut auto = Auto::default();
        auto.start(&mut settings);
        let (captures, set) = run(&mut auto, &mut settings, sine(20.0, 2.0, 0.0));
        assert_eq!((captures, set), (5, true));
        assert_eq!(settings.channels[0].scale, Scale::Mv500);
        // 125 ms on the screen, or more.
        assert_eq!(settings.time_scale, TimeScale::at_least(12.5e-3));
    }

    #[test]
    fn nothing_to_find() {
        // No signal: the finest scale, and the time base it starts with,
        // once it has looked at all three.
        let mut settings = Settings::default();
        let mut auto = Auto::default();
        auto.start(&mut settings);
        let (captures, set) = run(&mut auto, &mut settings, |_| 0.0);
        assert_eq!((captures, set), (5, false));
        assert_eq!(settings.channels[0].scale, Scale::Mv20);
        assert_eq!(settings.time_scale, TimeScale::MS1);
    }

    #[test]
    fn ended_on_the_way() {
        let mut settings = Settings {
            acquisition: Acquisition::HiRes,
            ..Settings::default()
        };
        let mut auto = Auto::default();
        auto.start(&mut settings);
        // Started again while it runs: what was before is still Hi-res.
        auto.start(&mut settings);
        auto.end(&mut settings);
        assert!(!auto.running());
        assert_eq!(settings.acquisition, Acquisition::HiRes);
    }
}
