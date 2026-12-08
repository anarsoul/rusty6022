//! Measurements taken from captured samples. The device does not hand out
//! the ones it shows on its own screen.

use std::time::{Duration, Instant};

/// A signal has to span this much, in divisions, to be measured: less is
/// noise as likely as not.
const MIN_SPAN: f32 = 0.3;
/// How far beyond the middle the signal has to go for a crossing to count,
/// as a fraction of its span.
const HYSTERESIS: f32 = 0.15;

/// Whole periods found in a trace.
#[derive(Debug, Clone, PartialEq)]
pub struct Cycles {
    /// Length of a period, in samples.
    pub period: f32,
    /// Part of the period the signal is above its middle, 0 to 1.
    pub duty: f32,
    /// Sample positions where the first and the last whole period start
    /// and end.
    pub first: f32,
    pub last: f32,
}

/// Finds the periods of a signal: by its crossings of the middle between
/// its minimum and maximum. Returns `None` unless there is at least one
/// whole period.
pub fn cycles(samples: &[f32]) -> Option<Cycles> {
    let min = samples.iter().copied().fold(f32::INFINITY, f32::min);
    let max = samples.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    if samples.len() < 3 || max - min < MIN_SPAN {
        return None;
    }
    let mid = (min + max) / 2.0;
    let margin = (max - min) * HYSTERESIS;

    // Where the signal crossed the middle, between two samples.
    let crossing = |i: usize| {
        let (a, b) = (samples[i - 1], samples[i]);
        (i - 1) as f32 + (mid - a) / (b - a)
    };

    let mut rising = Vec::new();
    let mut falling = Vec::new();
    // Which side the signal was last seen on for sure, and the last crossing
    // towards the other side, which counts once the signal gets there.
    let mut high: Option<bool> = None;
    let mut candidate: Option<f32> = None;
    for i in 0..samples.len() {
        let v = samples[i];
        if i > 0 {
            let before = samples[i - 1];
            let upwards = before < mid && v >= mid;
            let downwards = before >= mid && v < mid;
            match high {
                Some(false) if upwards => candidate = Some(crossing(i)),
                Some(true) if downwards => candidate = Some(crossing(i)),
                _ => {}
            }
        }
        if v > mid + margin {
            if high == Some(false) {
                rising.extend(candidate.take());
            }
            high = Some(true);
        } else if v < mid - margin {
            if high == Some(true) {
                falling.extend(candidate.take());
            }
            high = Some(false);
        }
    }

    let (&first, &last) = (rising.first()?, rising.last()?);
    if rising.len() < 2 {
        return None;
    }
    let span = last - first;
    // Both are in the order they came in: the fall of a period is looked
    // for from where that of the one before was found, not from the start,
    // which of the thousands of periods of noise took a millisecond.
    let mut falls = falling.iter().copied().peekable();
    let above: f32 = rising
        .windows(2)
        .filter_map(|pair| {
            while falls.next_if(|&fall| fall <= pair[0]).is_some() {}
            let fall = *falls.peek()?;
            (fall < pair[1]).then(|| fall - pair[0])
        })
        .sum();
    Some(Cycles {
        period: span / (rising.len() - 1) as f32,
        duty: above / span,
        first,
        last,
    })
}

/// The whole periods of the samples if there are any, else all of them.
/// A part of a period would weigh what is in it more than the rest.
fn periods<'a>(samples: &'a [f32], cycles: Option<&Cycles>) -> Option<&'a [f32]> {
    let range = match cycles {
        Some(cycles) => cycles.first.ceil() as usize..=cycles.last.floor() as usize,
        None => 0..=samples.len().checked_sub(1)?,
    };
    samples.get(range).filter(|part| !part.is_empty())
}

/// Root mean square of the samples, after `convert` (to volts, say). Over
/// the whole periods if there are any, else over all of the samples.
pub fn rms(samples: &[f32], cycles: Option<&Cycles>, convert: impl Fn(f32) -> f32) -> Option<f32> {
    let part = periods(samples, cycles)?;
    let sum: f32 = part.iter().map(|&v| convert(v).powi(2)).sum();
    Some((sum / part.len() as f32).sqrt())
}

/// Root mean square of what the samples change by: with their mean taken
/// off, over the same samples as [`rms`].
pub fn ac_rms(
    samples: &[f32],
    cycles: Option<&Cycles>,
    convert: impl Fn(f32) -> f32,
) -> Option<f32> {
    let part = periods(samples, cycles)?;
    let count = part.len() as f64;
    let mean = part.iter().map(|&v| convert(v) as f64).sum::<f64>() / count;
    let sum: f64 = part
        .iter()
        .map(|&v| (convert(v) as f64 - mean).powi(2))
        .sum();
    Some((sum / count).sqrt() as f32)
}

/// Of how many steps the histogram is that the base and the top are found
/// in.
const LEVEL_STEPS: usize = 100;

/// The base and the top of a signal: the levels it is at most often in the
/// lower and in the upper half of what it spans, as a scope takes them for
/// a pulse. Of a sine, which is at its extremes most often, those.
pub fn base_and_top(samples: &[f32]) -> Option<(f32, f32)> {
    let min = samples.iter().copied().fold(f32::INFINITY, f32::min);
    let max = samples.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    if max - min < MIN_SPAN {
        return None;
    }
    let step = (max - min) / LEVEL_STEPS as f32;
    let mut counts = [(0u32, 0f32); LEVEL_STEPS];
    for &v in samples {
        let at = (((v - min) / step) as usize).min(LEVEL_STEPS - 1);
        counts[at].0 += 1;
        counts[at].1 += v;
    }
    // The mean of the samples in the step taken most often.
    let level = |half: &[(u32, f32)]| {
        let (count, sum) = half.iter().copied().max_by_key(|(count, _)| *count)?;
        (count > 0).then(|| sum / count as f32)
    };
    let (lower, upper) = counts.split_at(LEVEL_STEPS / 2);
    Some((level(lower).unwrap_or(min), level(upper).unwrap_or(max)))
}

/// How long the edges of a signal take, in samples: the mean of those
/// that go all the way from 10 % to 90 % of the way from the base to the
/// top, or back, on the screen.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Edges {
    pub rise: Option<f32>,
    pub fall: Option<f32>,
}

pub fn edges(samples: &[f32]) -> Edges {
    let Some((base, top)) = base_and_top(samples) else {
        return Edges::default();
    };
    let low = base + 0.1 * (top - base);
    let high = base + 0.9 * (top - base);
    // Where the signal passed `level` between sample `i - 1` and `i`.
    let crossing = |i: usize, level: f32| {
        let (a, b) = (samples[i - 1], samples[i]);
        (i - 1) as f32 + (level - a) / (b - a)
    };
    // Where the edge that is under way left the base, or the top.
    let (mut from_low, mut from_high) = (None, None);
    let (mut rises, mut falls) = ((0.0, 0u32), (0.0, 0u32));
    for i in 1..samples.len() {
        let (a, b) = (samples[i - 1], samples[i]);
        if a < low && b >= low {
            from_low = Some(crossing(i, low));
        }
        if a > high && b <= high {
            from_high = Some(crossing(i, high));
        }
        if a < high
            && b >= high
            && let Some(start) = from_low.take()
        {
            rises.0 += crossing(i, high) - start;
            rises.1 += 1;
        }
        if a > low
            && b <= low
            && let Some(start) = from_high.take()
        {
            falls.0 += crossing(i, low) - start;
            falls.1 += 1;
        }
        // Back where it came from: no edge.
        if b < low {
            from_high = None;
        }
        if b > high {
            from_low = None;
        }
    }
    let mean = |(sum, count): (f32, u32)| (count > 0).then(|| sum / count as f32);
    Edges {
        rise: mean(rises),
        fall: mean(falls),
    }
}

/// Up to where THD+N is of what the samples have: all of it, or as an
/// audio analyzer has it, to the end of what is heard, of a CD, or of
/// what an amplifier is measured to.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ThdNLimit {
    /// Half the rate.
    #[default]
    None,
    Khz20,
    Khz22,
    Khz80,
}

impl ThdNLimit {
    pub const ALL: [Self; 4] = [Self::None, Self::Khz20, Self::Khz22, Self::Khz80];

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "Half the rate",
            Self::Khz20 => "20 kHz",
            Self::Khz22 => "22 kHz",
            Self::Khz80 => "80 kHz",
        }
    }

    /// In Hz, if there is one.
    pub fn hz(self) -> Option<u32> {
        match self {
            Self::None => None,
            Self::Khz20 => Some(20_000),
            Self::Khz22 => Some(22_000),
            Self::Khz80 => Some(80_000),
        }
    }

    /// The one at so many Hz.
    pub fn of_hz(hz: f64) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|limit| limit.hz().is_some_and(|of| of as f64 == hz))
    }

    /// As it is remembered: the Hz, or `none`.
    pub fn name(self) -> String {
        self.hz().map_or("none".to_owned(), |hz| hz.to_string())
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "none" => Some(Self::None),
            hz => hz.parse().ok().and_then(Self::of_hz),
        }
    }
}

/// What a level in decibels is of.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum DbUnit {
    /// Of a volt RMS.
    #[default]
    Dbv,
    /// Of a milliwatt in 600 Ω: 0.775 V RMS.
    Dbu,
    /// Of a milliwatt in 50 Ω: 0.224 V RMS.
    Dbm,
}

impl DbUnit {
    pub const ALL: [Self; 3] = [Self::Dbv, Self::Dbu, Self::Dbm];

    pub fn label(self) -> &'static str {
        match self {
            Self::Dbv => "dBV",
            Self::Dbu => "dBu",
            Self::Dbm => "dBm",
        }
    }

    /// The volts RMS of 0 dB.
    pub fn volts(self) -> f64 {
        match self {
            Self::Dbv => 1.0,
            Self::Dbu => (1e-3f64 * 600.0).sqrt(),
            Self::Dbm => (1e-3f64 * 50.0).sqrt(),
        }
    }

    /// The level of so many volts RMS; none of none.
    pub fn level(self, volts: f64) -> Option<f64> {
        (volts > 0.0).then(|| 20.0 * (volts / self.volts()).log10())
    }

    /// What is added to a level in dBV to have it in this unit.
    pub fn of_dbv(self) -> f64 {
        -20.0 * self.volts().log10()
    }
}

/// What can be shown of a trace, in the order it is shown in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Measure {
    Vpp,
    Mean,
    Min,
    Max,
    Rms,
    AcRms,
    Level,
    Freq,
    Period,
    Duty,
    HighWidth,
    LowWidth,
    Rise,
    Fall,
    Thd,
    ThdN,
}

impl Measure {
    pub const ALL: [Self; 16] = [
        Self::Vpp,
        Self::Mean,
        Self::Min,
        Self::Max,
        Self::Rms,
        Self::AcRms,
        Self::Level,
        Self::Freq,
        Self::Period,
        Self::Duty,
        Self::HighWidth,
        Self::LowWidth,
        Self::Rise,
        Self::Fall,
        Self::Thd,
        Self::ThdN,
    ];

    /// Those shown as it comes.
    pub const DEFAULT: [Self; 9] = [
        Self::Vpp,
        Self::Mean,
        Self::Min,
        Self::Max,
        Self::Rms,
        Self::AcRms,
        Self::Freq,
        Self::Period,
        Self::Duty,
    ];

    /// The name it is remembered by.
    pub fn name(self) -> &'static str {
        match self {
            Self::Vpp => "vpp",
            Self::Mean => "mean",
            Self::Min => "min",
            Self::Max => "max",
            Self::Rms => "rms",
            Self::AcRms => "ac_rms",
            Self::Level => "level",
            Self::Freq => "freq",
            Self::Period => "period",
            Self::Duty => "duty",
            Self::HighWidth => "high_width",
            Self::LowWidth => "low_width",
            Self::Rise => "rise",
            Self::Fall => "fall",
            Self::Thd => "thd",
            Self::ThdN => "thd_n",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|measure| measure.name() == name)
    }

    /// As it is shown in the row.
    pub fn label(self) -> &'static str {
        match self {
            Self::Vpp => "Vpp",
            Self::Mean => "Mean",
            Self::Min => "Min",
            Self::Max => "Max",
            Self::Rms => "RMS",
            Self::AcRms => "AC RMS",
            Self::Level => "Level",
            Self::Freq => "Freq",
            Self::Period => "Period",
            Self::Duty => "Duty",
            Self::HighWidth => "+Width",
            Self::LowWidth => "-Width",
            Self::Rise => "Rise",
            Self::Fall => "Fall",
            Self::Thd => "THD",
            Self::ThdN => "THD+N",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Self::Vpp => "From the least to the most of the samples on the screen.",
            Self::Mean => "The mean of the samples on the screen: the DC part.",
            Self::Min => "The least of the samples on the screen.",
            Self::Max => "The most of the samples on the screen.",
            Self::Rms => {
                "Root mean square, of the whole periods on the screen if there are any: \
                 what heats a resistor as much as the signal does."
            }
            Self::AcRms => {
                "Root mean square with the mean taken off: of what the signal changes by, \
                 as a multimeter set to AC has it."
            }
            Self::Level => "AC RMS in decibels, of the unit chosen below.",
            Self::Freq => "Of the mean period.",
            Self::Period => {
                "The mean of the periods on the screen, from one rising pass of the middle \
                 between the least and the most to the next."
            }
            Self::Duty => "How much of a period the signal is above that middle.",
            Self::HighWidth => "How long the signal is above that middle in a period.",
            Self::LowWidth => "How long the signal is below that middle in a period.",
            Self::Rise => {
                "How long a rising edge takes from 10 % to 90 % of the way from the base to \
                 the top, the levels the signal is at most often: the mean of the edges on \
                 the screen. An edge of less than two samples is told as less than them."
            }
            Self::Fall => "The same of a falling edge, from 90 % to 10 %.",
            Self::Thd => {
                "Total harmonic distortion: the RMS value of the harmonics, the 2nd to the \
                 10th below half the sample rate, of that of the fundamental, the frequency \
                 of the period. Of a sine; of a square 42.9 %."
            }
            Self::ThdN => {
                "THD and noise: the RMS value of all but the fundamental, harmonics, noise \
                 and the rest, of that of the fundamental. The steps of an ADC of eight \
                 bits and its noise add about 0.6 % to a sine over the screen; Hi-res keeps \
                 some of it out."
            }
        }
    }
}

/// How often the measurements change: more often than this they can not be
/// read.
pub const READOUT_INTERVAL: Duration = Duration::from_millis(333);

/// The values of one row of measurements, of the trace with this channel
/// number.
pub type Row = (usize, Vec<Option<f64>>);

/// The measurements as they are shown: the mean of those of the captures
/// since they were shown last, as a scope or a multimeter does it.
#[derive(Default)]
pub struct Readout {
    /// The sum of each value of each row and of how many captures had it.
    sums: Vec<(usize, Vec<(f64, u32)>)>,
    shown: Vec<Row>,
    shown_at: Option<Instant>,
}

impl Readout {
    /// Forgets what was added and shown: the next values are shown at once.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Adds the values of a capture.
    pub fn add(&mut self, rows: Vec<Row>) {
        let same_rows = self.sums.len() == rows.len()
            && self
                .sums
                .iter()
                .zip(&rows)
                .all(|((a, sums), (b, values))| a == b && sums.len() == values.len());
        if !same_rows {
            self.sums = rows
                .iter()
                .map(|(row, values)| (*row, vec![(0.0, 0); values.len()]))
                .collect();
        }
        for ((_, sums), (_, values)) in self.sums.iter_mut().zip(rows) {
            for (sum, value) in sums.iter_mut().zip(values) {
                if let Some(value) = value {
                    sum.0 += value;
                    sum.1 += 1;
                }
            }
        }
    }

    /// Shows the mean of what was added if it is time to. Returns how long
    /// it is until then if something waits to be shown.
    pub fn update(&mut self, now: Instant) -> Option<Duration> {
        if self.sums.is_empty() {
            return None;
        }
        if let Some(since) = self.shown_at.map(|at| now.saturating_duration_since(at))
            && since < READOUT_INTERVAL
        {
            return Some(READOUT_INTERVAL - since);
        }
        self.shown = self
            .sums
            .drain(..)
            .map(|(row, sums)| {
                let means = sums
                    .into_iter()
                    .map(|(sum, count)| (count > 0).then(|| sum / count as f64))
                    .collect();
                (row, means)
            })
            .collect();
        self.shown_at = Some(now);
        None
    }

    /// The values of a row as they are shown, if there is one.
    pub fn row(&self, row: usize) -> Option<&[Option<f64>]> {
        self.shown
            .iter()
            .find(|(of, _)| *of == row)
            .map(|(_, values)| values.as_slice())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32, tolerance: f32) -> bool {
        (a - b).abs() <= tolerance
    }

    #[test]
    fn sine() {
        let samples: Vec<f32> = (0..600)
            .map(|i| 2.0 * (i as f32 * std::f32::consts::TAU / 83.7 + 1.0).sin() + 0.5)
            .collect();
        let cycles = cycles(&samples).unwrap();
        assert!(close(cycles.period, 83.7, 0.05), "{cycles:?}");
        assert!(close(cycles.duty, 0.5, 0.01), "{cycles:?}");
        let rms = rms(&samples, Some(&cycles), |v| v - 0.5).unwrap();
        assert!(close(rms, 2.0 / 2f32.sqrt(), 0.01), "{rms}");
    }

    #[test]
    fn square_with_noise() {
        // 50 samples per period, about a quarter of it high, quantized like the
        // device does, with a glitch around the middle on every edge.
        let samples: Vec<f32> = (0..600)
            .map(|i| {
                let phase = (i + 7) % 50;
                let level = match phase {
                    0 => 1.0,
                    1 => 0.92,
                    2 => 1.04,
                    3..=12 => 2.0,
                    _ => 0.0,
                };
                let noise = if i % 3 == 0 { 0.04 } else { -0.04 };
                ((level + noise) * 25.0_f32).round() / 25.0
            })
            .collect();
        let cycles = cycles(&samples).unwrap();
        assert!(close(cycles.period, 50.0, 0.1), "{cycles:?}");
        // The edge itself takes three of the samples.
        assert!((0.20..=0.26).contains(&cycles.duty), "{cycles:?}");
    }

    #[test]
    fn nothing_to_measure() {
        // Flat, noise only.
        let flat: Vec<f32> = (0..600).map(|i| (i % 2) as f32 * 0.04).collect();
        assert_eq!(cycles(&flat), None);
        // Less than a period.
        let part: Vec<f32> = (0..600).map(|i| (i as f32 / 400.0).sin()).collect();
        assert_eq!(cycles(&part), None);
        assert_eq!(cycles(&[]), None);
        assert_eq!(rms(&[], None, |v| v), None);
    }

    #[test]
    fn ac_rms_of_a_sine_with_an_offset() {
        let samples: Vec<f32> = (0..600)
            .map(|i| 2.0 * (i as f32 * std::f32::consts::TAU / 83.7).sin() + 1.5)
            .collect();
        let found = cycles(&samples);
        let ac = ac_rms(&samples, found.as_ref(), |v| v * 2.0).unwrap();
        assert!(close(ac, 4.0 / 2f32.sqrt(), 0.01), "{ac}");
        let all = rms(&samples, found.as_ref(), |v| v * 2.0).unwrap();
        assert!(close(all, (8.0f32 + 9.0).sqrt(), 0.02), "{all}");

        // A square from 0 to 2, high a quarter of the time: its AC part
        // is 2 √(¼ · ¾).
        let square: Vec<f32> = (0..400)
            .map(|i| if i % 40 < 10 { 2.0 } else { 0.0 })
            .collect();
        let found = cycles(&square);
        let ac = ac_rms(&square, found.as_ref(), |v| v).unwrap();
        assert!(close(ac, 2.0 * (0.25f32 * 0.75).sqrt(), 0.01), "{ac}");
        assert_eq!(ac_rms(&[], None, |v| v), None);
    }

    /// A trapezoid from 0 to 4: low, rising over `rise` samples, high,
    /// falling over `fall`, each part `flat` long.
    fn trapezoid(rise: usize, fall: usize, flat: usize, periods: usize) -> Vec<f32> {
        let mut samples = Vec::new();
        for _ in 0..periods {
            samples.extend(std::iter::repeat_n(0.0, flat));
            samples.extend((0..rise).map(|i| 4.0 * i as f32 / rise as f32));
            samples.extend(std::iter::repeat_n(4.0, flat));
            samples.extend((0..fall).map(|i| 4.0 - 4.0 * i as f32 / fall as f32));
        }
        samples
    }

    #[test]
    fn edges_of_a_trapezoid() {
        // 10 % to 90 % of an edge of 20 samples is 16 of them.
        let samples = trapezoid(20, 50, 100, 4);
        assert_eq!(base_and_top(&samples), Some((0.0, 4.0)));
        let edges = edges(&samples);
        assert!(close(edges.rise.unwrap(), 16.0, 0.01), "{edges:?}");
        assert!(close(edges.fall.unwrap(), 40.0, 0.01), "{edges:?}");

        // With noise on the base and the top they stay where they are.
        let noisy: Vec<f32> = samples
            .iter()
            .enumerate()
            .map(|(i, v)| v + if i % 2 == 0 { 0.04 } else { -0.04 })
            .collect();
        let (base, top) = base_and_top(&noisy).unwrap();
        assert!(
            close(base, 0.0, 0.05) && close(top, 4.0, 0.05),
            "{base} {top}"
        );
        let edges = super::edges(&noisy);
        assert!(close(edges.rise.unwrap(), 16.0, 0.5), "{edges:?}");

        // An edge that is under way at the start of the screen is not
        // one: the first rise here starts before it.
        let cut = &samples[110..];
        let edges = super::edges(cut);
        assert!(close(edges.rise.unwrap(), 16.0, 0.01), "{edges:?}");
    }

    #[test]
    fn edges_of_a_sine() {
        // From -0.8 to 0.8 of the amplitude: 2 asin(0.8) of a turn.
        let period = 200.0;
        let samples: Vec<f32> = (0..1000)
            .map(|i| 2.0 * (i as f32 * std::f32::consts::TAU / period).sin())
            .collect();
        let expected = 2.0 * 0.8f32.asin() / std::f32::consts::TAU * period;
        let edges = edges(&samples);
        assert!(
            close(edges.rise.unwrap(), expected, 1.0),
            "{edges:?} {expected}"
        );
        assert!(
            close(edges.fall.unwrap(), expected, 1.0),
            "{edges:?} {expected}"
        );
    }

    #[test]
    fn edges_too_fast_and_none() {
        // A step in a sample: less than one.
        let samples = trapezoid(1, 1, 30, 3);
        let edges = edges(&samples);
        assert!(edges.rise.unwrap() <= 1.0, "{edges:?}");
        // Flat, and nothing.
        assert_eq!(super::edges(&[1.0; 100]), Edges::default());
        assert_eq!(super::edges(&[]), Edges::default());
        // A rise that turns back before the top is no edge.
        let mut back = trapezoid(20, 20, 50, 1);
        back.extend((0..30).map(|i| (i as f32 * 0.1).min(2.0)));
        back.extend(std::iter::repeat_n(0.0, 30));
        let edges = super::edges(&back);
        assert!(close(edges.rise.unwrap(), 16.0, 0.01), "{edges:?}");
    }

    #[test]
    fn decibels() {
        assert_eq!(DbUnit::Dbv.level(1.0), Some(0.0));
        assert!(close(DbUnit::Dbv.level(0.1).unwrap() as f32, -20.0, 1e-4));
        assert!(close(DbUnit::Dbu.level(1.0).unwrap() as f32, 2.218, 0.001));
        assert!(close(DbUnit::Dbm.level(1.0).unwrap() as f32, 13.01, 0.01));
        assert_eq!(DbUnit::Dbv.level(0.0), None);
        // 1 V RMS is more than 0 dBu and 0 dBm.
        assert_eq!(DbUnit::Dbv.of_dbv(), 0.0);
        assert!(close(DbUnit::Dbu.of_dbv() as f32, 2.218, 0.001));
        assert!(close(DbUnit::Dbm.of_dbv() as f32, 13.01, 0.01));
    }

    #[test]
    fn readout_shows_the_mean_of_an_interval() {
        let start = Instant::now();
        let mut readout = Readout::default();
        // The first is shown at once.
        readout.add(vec![(1, vec![Some(1.0), None])]);
        assert_eq!(readout.update(start), None);
        assert_eq!(readout.row(1), Some(&[Some(1.0), None][..]));
        assert_eq!(readout.row(2), None);

        // The next wait until it is time, and are shown as their mean; a
        // value that only some had is the mean of those.
        readout.add(vec![(1, vec![Some(2.0), None])]);
        readout.add(vec![(1, vec![Some(4.0), Some(3.0)])]);
        let soon = start + READOUT_INTERVAL / 3;
        assert_eq!(
            readout.update(soon),
            Some(READOUT_INTERVAL - READOUT_INTERVAL / 3)
        );
        assert_eq!(readout.row(1), Some(&[Some(1.0), None][..]));
        assert_eq!(readout.update(start + READOUT_INTERVAL), None);
        assert_eq!(readout.row(1), Some(&[Some(3.0), Some(3.0)][..]));

        // Nothing waits: the values stay.
        assert_eq!(readout.update(start + READOUT_INTERVAL * 5), None);
        assert_eq!(readout.row(1), Some(&[Some(3.0), Some(3.0)][..]));

        // After a clear, at once again.
        readout.clear();
        assert_eq!(readout.row(1), None);
        readout.add(vec![(2, vec![Some(5.0)])]);
        assert_eq!(readout.update(start + READOUT_INTERVAL * 5), None);
        assert_eq!(readout.row(2), Some(&[Some(5.0)][..]));
    }
}
