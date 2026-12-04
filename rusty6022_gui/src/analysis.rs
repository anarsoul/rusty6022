//! What is computed from the captured traces: the math trace and the
//! spectrum.

use std::collections::VecDeque;

use crate::screen::{MATH_CHANNEL, Trace};

/// A signal no larger than this, in divisions around its mean, is taken for
/// the noise of the input: two steps of a sample.
const ALIAS_NOISE_DIVS: f32 = 0.08;
/// Up to how much a sample of a signal that is not sampled too slowly has
/// to do with the next one: the correlation of the two. A sine of a sixth
/// of the sample rate has this much, a slower one more.
const ALIAS_CORRELATION: f32 = 0.5;

/// Whether samples look like those of a signal that is too fast for the
/// rate they were taken at: each has little to do with the one beside it,
/// and they are more than noise.
///
/// The device takes every so-manieth sample for a slow time base and does
/// not filter before. What the signal has above half of the sample rate
/// comes out as something slower then, at any frequency below that half. A
/// stream of bits far faster than the samples is a band from its low level
/// to its high one, and its spectrum is flat. That can not be told for
/// sure from the samples: a signal a little below half of the sample rate
/// looks the same, and is not drawn well either.
pub fn looks_aliased(samples: &[f32]) -> bool {
    if samples.len() < 2 {
        return false;
    }
    let mean = samples.iter().sum::<f32>() / samples.len() as f32;
    let power: f32 = samples.iter().map(|v| (v - mean) * (v - mean)).sum();
    if (power / samples.len() as f32).sqrt() < ALIAS_NOISE_DIVS {
        return false;
    }
    let beside: f32 = samples
        .windows(2)
        .map(|pair| (pair[0] - mean) * (pair[1] - mean))
        .sum();
    beside / power < ALIAS_CORRELATION
}

/// What the math trace is made of the two channels.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MathOp {
    Off,
    Add,
    Sub,
    SubReverse,
    Mul,
}

impl MathOp {
    pub const ALL: [MathOp; 5] = [
        MathOp::Off,
        MathOp::Add,
        MathOp::Sub,
        MathOp::SubReverse,
        MathOp::Mul,
    ];

    pub fn label(self) -> &'static str {
        match self {
            MathOp::Off => "Off",
            MathOp::Add => "CH1 + CH2",
            MathOp::Sub => "CH1 − CH2",
            MathOp::SubReverse => "CH2 − CH1",
            MathOp::Mul => "CH1 × CH2",
        }
    }

    /// The name it is remembered by.
    pub fn name(self) -> &'static str {
        match self {
            MathOp::Off => "off",
            MathOp::Add => "add",
            MathOp::Sub => "sub",
            MathOp::SubReverse => "sub_reverse",
            MathOp::Mul => "mul",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|op| op.name() == name)
    }

    /// The unit of the result of two voltages.
    pub fn unit(self) -> &'static str {
        match self {
            MathOp::Mul => "V²",
            _ => "V",
        }
    }

    fn apply(self, ch1: f32, ch2: f32) -> f32 {
        match self {
            MathOp::Off => 0.0,
            MathOp::Add => ch1 + ch2,
            MathOp::Sub => ch1 - ch2,
            MathOp::SubReverse => ch2 - ch1,
            MathOp::Mul => ch1 * ch2,
        }
    }
}

/// How the samples of a channel become volts.
#[derive(Clone, Copy)]
pub struct Volts {
    /// Where zero volts is, in divisions from the centre of the screen.
    pub offset_div: f32,
    pub per_div: f32,
}

pub struct Math {
    /// As the traces of the channels, but with zero at the centre of the
    /// screen and with `per_div` of `unit` to the division.
    pub trace: Trace,
    pub per_div: f32,
    pub unit: &'static str,
}

/// The math trace of the traces of both channels. It is drawn at the larger
/// of their scales, or at the product of their scales if it is one.
pub fn math(op: MathOp, traces: [(&Trace, Volts); 2]) -> Option<Math> {
    let [(ch1, volts1), (ch2, volts2)] = traces;
    if op == MathOp::Off || ch1.divs.len() != ch2.divs.len() {
        return None;
    }
    let per_div = match op {
        MathOp::Mul => volts1.per_div * volts2.per_div,
        _ => volts1.per_div.max(volts2.per_div),
    };
    let combine = |ch1: &[f32], ch2: &[f32]| -> Vec<f32> {
        ch1.iter()
            .zip(ch2)
            .map(|(a, b)| {
                op.apply(
                    (a - volts1.offset_div) * volts1.per_div,
                    (b - volts2.offset_div) * volts2.per_div,
                ) / per_div
            })
            .collect()
    };
    Some(Math {
        trace: Trace {
            channel: MATH_CHANNEL,
            divs: combine(&ch1.divs, &ch2.divs),
            per_div: ch1.per_div,
            start_div: ch1.start_div,
            // Right for sums and differences. The curve of a product has
            // more to it than that of its factors, but not that it shows.
            curve: combine(&ch1.curve, &ch2.curve),
            curve_step: ch1.curve_step,
            whole: combine(&ch1.whole, &ch2.whole),
            band: Vec::new(),
        },
        per_div,
        unit: op.unit(),
    })
}

#[derive(Clone)]
pub struct Spectrum {
    /// The level at each frequency, from zero up in steps of `step` Hz: in
    /// dB of the RMS value of a sine of that frequency, 0 dB being 1.
    pub db: Vec<f32>,
    pub step: f64,
    /// Frequency in Hz and level of the highest peak.
    pub peak: Option<(f64, f32)>,
}

impl Spectrum {
    /// The highest peak at `most` Hz or below: of the part of the spectrum
    /// that is shown.
    pub fn peak_below(&self, most: f64) -> Option<(f64, f32)> {
        let last = (most / self.step).floor();
        if last + 1.0 >= self.db.len() as f64 {
            return self.peak;
        }
        // The bin after the last one too: `peak_of` looks to both sides.
        peak_of(&self.db[..last as usize + 2], self.step)
    }
}

/// Levels below this are not told apart, in dB.
const FLOOR_DB: f32 = -200.0;

/// The most samples a spectrum is made of one frequency at a time, which
/// takes as many steps as their number squared.
const DIRECT_MOST: usize = 2048;

/// The fast Fourier transform of as many values as a power of two, in
/// place. `turns` are what the values are turned by, as [`Tables`] has
/// them.
fn fft(re: &mut [f64], im: &mut [f64], turns: &[(f64, f64)]) {
    let count = re.len();
    debug_assert!(count.is_power_of_two() && im.len() == count);
    debug_assert!(count < 2 || turns.len() == count - 1);
    if count < 2 {
        return;
    }
    // Each value to the place its index has with its bits in reverse.
    let bits = count.trailing_zeros();
    for idx in 0..count {
        let other = idx.reverse_bits() >> (usize::BITS - bits);
        if other > idx {
            re.swap(idx, other);
            im.swap(idx, other);
        }
    }
    // The first step turns nothing: a sum and a difference of each two.
    // On its own, as half of all the pieces there are to go through are
    // those of this step, each a loop of one.
    for values in [&mut *re, &mut *im] {
        for [a, b] in values.as_chunks_mut::<2>().0 {
            (*a, *b) = (*a + *b, *a - *b);
        }
    }
    let mut half = 2;
    while half < count {
        // From the table, not each from the one before by a product: that
        // has every step wait for the last, and took most of the time.
        let turns = &turns[half - 1..2 * half - 1];
        for (re, im) in re
            .chunks_exact_mut(2 * half)
            .zip(im.chunks_exact_mut(2 * half))
        {
            let (a_re, b_re) = re.split_at_mut(half);
            let (a_im, b_im) = im.split_at_mut(half);
            let both = a_re.iter_mut().zip(a_im).zip(b_re.iter_mut().zip(b_im));
            for (((a_re, a_im), (b_re, b_im)), (w_re, w_im)) in both.zip(turns) {
                let turned_re = *b_re * w_re - *b_im * w_im;
                let turned_im = *b_re * w_im + *b_im * w_re;
                *b_re = *a_re - turned_re;
                *b_im = *a_im - turned_im;
                *a_re += turned_re;
                *a_im += turned_im;
            }
        }
        half *= 2;
    }
}

/// The squares of the RMS values of the sines `samples` are made of, at
/// each frequency from zero to half of the rate they were taken at. Their
/// mean is taken off before, so there is nothing at zero.
///
/// The samples are weighted with a Hann window, which keeps a frequency that
/// does not fit them a whole number of times from smearing all over the
/// spectrum.
fn powers(samples: &[f32]) -> Vec<f64> {
    powers_with(samples, &Tables::new(samples.len()))
}

/// What the spectrum of so many samples needs whatever the samples are: it
/// is the same for every piece of a capture, and a sine for each sample of
/// each piece was a good part of the work of a spectrum.
struct Tables {
    /// The Hann window.
    window: Vec<f64>,
    /// For [`fft`], if the count is a power of two: the cosine and the sine
    /// of what each step of it turns its values by, a half turn backwards
    /// in as many parts as the step has values to the half. The parts of
    /// the step of one first, then of two, of four and so on, each next to
    /// the other: the transform goes straight through them.
    turns: Vec<(f64, f64)>,
}

impl Tables {
    fn new(count: usize) -> Self {
        let turn = std::f64::consts::TAU / count as f64;
        let window = (0..count)
            .map(|i| 0.5 - 0.5 * (i as f64 * turn).cos())
            .collect();
        let turns = if count.is_power_of_two() {
            let halves = (0..count.trailing_zeros()).map(|step| 1usize << step);
            halves
                .flat_map(|half| {
                    (0..half).map(move |part| {
                        let angle = -std::f64::consts::PI * part as f64 / half as f64;
                        let (sin, cos) = angle.sin_cos();
                        (cos, sin)
                    })
                })
                .collect()
        } else {
            Vec::new()
        };
        Self { window, turns }
    }
}

/// [`powers`] with the tables given, for as many values as there are
/// samples.
fn powers_with(samples: &[f32], tables: &Tables) -> Vec<f64> {
    let count = samples.len();
    let window = &tables.window;
    debug_assert_eq!(window.len(), count);
    // The mean as the window weighs it: the plain one is off where the
    // capture does not hold whole periods, and what it is off by would show
    // as a level at zero.
    let mean = samples
        .iter()
        .zip(window)
        .map(|(&value, weight)| value as f64 * weight)
        .sum::<f64>()
        / window.iter().sum::<f64>();
    let mut weighted: Vec<f64> = samples
        .iter()
        .zip(window)
        .map(|(&value, weight)| (value as f64 - mean) * weight)
        .collect();
    // The window sums up to half the count: this makes a sine of amplitude
    // one come out as one, and half of its square is that of its RMS value.
    let scale = 2.0 / (0.5 * count as f64) * std::f64::consts::FRAC_1_SQRT_2;

    let squares: Vec<f64> = if count.is_power_of_two() {
        let mut im = vec![0.0; count];
        fft(&mut weighted, &mut im, &tables.turns);
        weighted
            .iter()
            .zip(&im)
            .take(count / 2 + 1)
            .map(|(re, im)| re * re + im * im)
            .collect()
    } else {
        // One frequency at a time: as many steps as the count squared.
        let turn = std::f64::consts::TAU / count as f64;
        let (sin, cos): (Vec<f64>, Vec<f64>) =
            (0..count).map(|i| (i as f64 * turn).sin_cos()).unzip();
        (0..=count / 2)
            .map(|bin| {
                let (mut re, mut im) = (0.0, 0.0);
                let mut angle = 0;
                for &value in &weighted {
                    re += value * cos[angle];
                    im -= value * sin[angle];
                    angle += bin;
                    if angle >= count {
                        angle -= count;
                    }
                }
                re * re + im * im
            })
            .collect()
    };
    squares
        .into_iter()
        .map(|square| square * scale * scale)
        .collect()
}

fn spectrum_of_powers(powers: &[f64], step: f64) -> Spectrum {
    let db: Vec<f32> = powers
        .iter()
        .map(|power| (10.0 * power.log10()).max(FLOOR_DB as f64) as f32)
        .collect();
    let peak = peak_of(&db, step);
    Spectrum { db, step, peak }
}

/// The spectrum of `samples` taken `rate` times a second, up to half of
/// that rate, of all of them at once. Of more than a few thousand samples
/// it is the spectrum of as many as a power of two, the most there are,
/// from their middle: the fast transform takes no others.
pub fn spectrum(samples: &[f32], rate: f64) -> Option<Spectrum> {
    let samples = if samples.len() > DIRECT_MOST {
        let count = 1 << samples.len().ilog2();
        let first = (samples.len() - count) / 2;
        &samples[first..first + count]
    } else {
        samples
    };
    if samples.len() < 8 || rate <= 0.0 {
        return None;
    }
    Some(spectrum_of_powers(
        &powers(samples),
        rate / samples.len() as f64,
    ))
}

/// The spectrum of `samples` as the mean of the spectra of pieces of them,
/// each of `points` samples, a power of two, and each half over the one
/// before: the method of Welch.
///
/// The spectrum of noise, and of what looks like it as a stream of bits
/// does, is itself noise: each level of it is as likely half as it is twice
/// of what it is the level of, however many samples it is made of. More
/// samples only make more of such levels, closer together. The mean of the
/// spectra of the pieces is what evens that out: with an eighth of the
/// samples to the piece, to a quarter. The price is that the levels are
/// eight times as far apart then.
///
/// Fewer samples than `points` give the spectrum of all there are.
pub fn spectrum_of_pieces(samples: &[f32], rate: f64, points: usize) -> Option<Spectrum> {
    if !points.is_power_of_two() || points < 8 || samples.len() < points {
        return spectrum(samples, rate);
    }
    if rate <= 0.0 {
        return None;
    }
    let mut sum = vec![0.0; points / 2 + 1];
    let mut pieces = 0;
    let tables = Tables::new(points);
    for first in (0..=samples.len() - points).step_by(points / 2) {
        let piece = &samples[first..first + points];
        for (sum, power) in sum.iter_mut().zip(powers_with(piece, &tables)) {
            *sum += power;
        }
        pieces += 1;
    }
    for sum in &mut sum {
        *sum /= pieces as f64;
    }
    Some(spectrum_of_powers(&sum, rate / points as f64))
}

/// How many pieces `spectrum_of_pieces` makes of so many samples.
pub fn pieces(samples: usize, points: usize) -> usize {
    if points >= 8 && samples >= points {
        (samples - points) / (points / 2) + 1
    } else {
        1
    }
}

/// Frequency in Hz and level of the highest peak of levels `step` Hz apart.
fn peak_of(db: &[f32], step: f64) -> Option<(f64, f32)> {
    // The highest bin. A sine between two bins shows in both, lower than it
    // is: with a Hann window, the ratio of the two tells where between them
    // it is and how much it lost.
    (1..db.len().saturating_sub(1))
        .max_by(|&a, &b| db[a].total_cmp(&db[b]))
        .filter(|&bin| db[bin] > FLOOR_DB)
        .map(|bin| {
            let (left, top, right) = (db[bin - 1], db[bin], db[bin + 1]);
            let (next, towards) = if right > left {
                (right, 1.0)
            } else {
                (left, -1.0)
            };
            let ratio = 10f64.powf((next - top) as f64 / 20.0);
            let shift = ((2.0 * ratio - 1.0) / (ratio + 1.0)).clamp(0.0, 0.5);
            let angle = std::f64::consts::PI * shift;
            let lost = if shift > 1e-6 {
                angle / angle.sin() * (1.0 - shift * shift)
            } else {
                1.0
            };
            (
                (bin as f64 + towards * shift) * step,
                top + 20.0 * lost.log10() as f32,
            )
        })
}

/// The spectra of the last captures, to show their mean: what is in one
/// capture and not in the next, noise and what an edge that falls between
/// two samples makes of a signal, evens out.
#[derive(Default)]
pub struct SpectrumAverage {
    /// The squares of the RMS values of each spectrum, the oldest first.
    powers: VecDeque<Vec<f32>>,
    step: f64,
}

impl SpectrumAverage {
    pub fn clear(&mut self) {
        self.powers.clear();
    }

    /// How many spectra the mean is of.
    pub fn count(&self) -> usize {
        self.powers.len()
    }

    /// Takes one more spectrum and keeps no more than the last `most`. One
    /// of other frequencies than those before starts the mean anew.
    pub fn add(&mut self, spectrum: &Spectrum, most: usize) {
        let same = self
            .powers
            .back()
            .is_some_and(|last| last.len() == spectrum.db.len() && self.step == spectrum.step);
        if !same {
            self.powers.clear();
        }
        self.step = spectrum.step;
        self.powers.push_back(
            spectrum
                .db
                .iter()
                .map(|&db| 10f32.powf(db / 10.0))
                .collect(),
        );
        while self.powers.len() > most.max(1) {
            self.powers.pop_front();
        }
    }

    /// The mean of what was taken: of the powers, as the levels are of RMS
    /// values.
    pub fn spectrum(&self) -> Option<Spectrum> {
        let bins = self.powers.back()?.len();
        let db: Vec<f32> = (0..bins)
            .map(|bin| {
                let power: f32 = self.powers.iter().map(|powers| powers[bin]).sum::<f32>()
                    / self.powers.len() as f32;
                (10.0 * power.log10()).max(FLOOR_DB)
            })
            .collect();
        let peak = peak_of(&db, self.step);
        Some(Spectrum {
            db,
            step: self.step,
            peak,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trace(channel: usize, divs: Vec<f32>) -> Trace {
        Trace {
            channel,
            whole: divs.clone(),
            band: Vec::new(),
            divs,
            per_div: 100.0,
            start_div: 0.0,
            curve: Vec::new(),
            curve_step: 0,
        }
    }

    #[test]
    fn math_ops() {
        let ch1 = trace(1, vec![1.0, 2.0, -1.0]);
        let ch2 = trace(2, vec![0.0, 1.0, 3.0]);
        // 2 V, 4 V and -2 V against 0.5 V, 1 V and 2 V.
        let volts = [
            Volts {
                offset_div: 0.0,
                per_div: 2.0,
            },
            Volts {
                offset_div: -1.0,
                per_div: 0.5,
            },
        ];
        let of = |op| math(op, [(&ch1, volts[0]), (&ch2, volts[1])]).unwrap();

        let sum = of(MathOp::Add);
        assert_eq!(sum.per_div, 2.0);
        assert_eq!(sum.trace.divs, vec![1.25, 2.5, 0.0]);
        assert_eq!(sum.trace.whole, sum.trace.divs);
        assert_eq!(of(MathOp::Sub).trace.divs, vec![0.75, 1.5, -2.0]);
        assert_eq!(of(MathOp::SubReverse).trace.divs, vec![-0.75, -1.5, 2.0]);
        let product = of(MathOp::Mul);
        assert_eq!((product.per_div, product.unit), (1.0, "V²"));
        assert_eq!(product.trace.divs, vec![1.0, 4.0, -4.0]);

        assert!(math(MathOp::Off, [(&ch1, volts[0]), (&ch2, volts[1])]).is_none());
        let short = trace(2, vec![0.0]);
        assert!(math(MathOp::Add, [(&ch1, volts[0]), (&short, volts[1])]).is_none());
    }

    #[test]
    fn spectrum_of_sine() {
        // 2 V of amplitude on 1 V, 60.3 Hz, sampled a thousand times a
        // second: between two of the steps of 0.83 Hz.
        let samples: Vec<f32> = (0..1200)
            .map(|i| 1.0 + 2.0 * (i as f32 * std::f32::consts::TAU * 60.3 / 1000.0).sin())
            .collect();
        let spectrum = spectrum(&samples, 1000.0).unwrap();
        assert_eq!(spectrum.db.len(), 601);
        assert!((spectrum.step - 1000.0 / 1200.0).abs() < 1e-9);

        let (frequency, level) = spectrum.peak.unwrap();
        assert!((frequency - 60.3).abs() < 0.01, "{frequency}");
        // 1.41 V RMS is 3 dB.
        assert!((level - 3.01).abs() < 0.02, "{level}");
        // Nothing of the 1 V, and little far off the sine.
        assert!(spectrum.db[0] < -60.0);
        assert!(spectrum.db[300] < -60.0);

        // A span that holds it has the same; one that does not, none above
        // it: here, below the sine, only the leak of the window.
        assert_eq!(spectrum.peak_below(100.0), spectrum.peak);
        assert_eq!(spectrum.peak_below(1e6), spectrum.peak);
        let (below, _) = spectrum.peak_below(50.0).unwrap();
        assert!(below <= 50.0 + spectrum.step, "{below}");
    }

    #[test]
    fn spectrum_of_many() {
        // A block of 20000 samples: the 16384 in its middle, the fast way.
        let samples: Vec<f32> = (0..20_000)
            .map(|i| 1.0 + 2.0 * (i as f32 * std::f32::consts::TAU * 60.3 / 1000.0).sin())
            .collect();
        let spectrum = spectrum(&samples, 1000.0).unwrap();
        assert_eq!(spectrum.db.len(), 8193);
        assert!((spectrum.step - 1000.0 / 16384.0).abs() < 1e-9);
        let (frequency, level) = spectrum.peak.unwrap();
        assert!((frequency - 60.3).abs() < 0.01, "{frequency}");
        assert!((level - 3.01).abs() < 0.02, "{level}");
        assert!(spectrum.db[0] < -60.0);
        assert!(spectrum.db[4000] < -60.0);
    }

    #[test]
    fn fft_as_direct() {
        // The same either way: of 256 samples the fast way, and of those
        // and one more, which is no power of two, one frequency at a time.
        let samples: Vec<f32> = (0..257)
            .map(|i| (i as f32 * 0.37).sin() + 0.5 * (i as f32 * 1.1).cos())
            .collect();
        let fast = spectrum(&samples[..256], 256.0).unwrap();
        let direct = spectrum(&samples, 256.0).unwrap();
        let (fast_at, fast_level) = fast.peak.unwrap();
        let (direct_at, direct_level) = direct.peak.unwrap();
        assert!((fast_at - direct_at).abs() < 0.05, "{fast_at} {direct_at}");
        assert!((fast_level - direct_level).abs() < 0.05);
    }

    #[test]
    fn spectrum_in_pieces() {
        // A sine is as high in the mean of the pieces as in the whole.
        let sine: Vec<f32> = (0..20_000)
            .map(|i| 2.0 * (i as f32 * std::f32::consts::TAU * 60.3 / 1000.0).sin())
            .collect();
        let spectrum = spectrum_of_pieces(&sine, 1000.0, 2048).unwrap();
        assert_eq!(spectrum.db.len(), 1025);
        assert!((spectrum.step - 1000.0 / 2048.0).abs() < 1e-9);
        let (frequency, level) = spectrum.peak.unwrap();
        assert!((frequency - 60.3).abs() < 0.02, "{frequency}");
        assert!((level - 3.01).abs() < 0.05, "{level}");
        assert_eq!(pieces(20_000, 2048), 18);
        assert_eq!(pieces(2048, 2048), 1);
        assert_eq!(pieces(1000, 2048), 1);

        // Noise: how far its levels are from each other, from one to the
        // next, is far less in the mean of 18 pieces than in one.
        let mut state = 12345u32;
        let noise: Vec<f32> = (0..20_000)
            .map(|_| {
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                (state >> 8) as f32 / (1 << 24) as f32 - 0.5
            })
            .collect();
        let spread = |spectrum: &Spectrum| {
            let db = &spectrum.db[1..spectrum.db.len() - 1];
            let mean = db.iter().sum::<f32>() / db.len() as f32;
            (db.iter().map(|db| (db - mean).powi(2)).sum::<f32>() / db.len() as f32).sqrt()
        };
        let whole = spread(&super::spectrum(&noise, 1000.0).unwrap());
        let mean = spread(&spectrum_of_pieces(&noise, 1000.0, 2048).unwrap());
        assert!(whole > 4.0, "{whole}");
        assert!(mean < 1.5, "{mean}");

        // Fewer samples than a piece: all there are, at once.
        let few = spectrum_of_pieces(&sine[..1200], 1000.0, 2048).unwrap();
        assert_eq!(few.db.len(), 601);
    }

    #[test]
    fn spectrum_average() {
        let sine = |amplitude: f32| -> Vec<f32> {
            (0..1200)
                .map(|i| amplitude * (i as f32 * std::f32::consts::TAU * 60.0 / 1000.0).sin())
                .collect()
        };
        let mut average = SpectrumAverage::default();
        assert!(average.spectrum().is_none());

        // 1 V and 7 V of amplitude: the mean of their powers is that of 5 V.
        average.add(&spectrum(&sine(1.0), 1000.0).unwrap(), 4);
        average.add(&spectrum(&sine(7.0), 1000.0).unwrap(), 4);
        assert_eq!(average.count(), 2);
        let mean = average.spectrum().unwrap();
        let (frequency, level) = mean.peak.unwrap();
        assert!((frequency - 60.0).abs() < 0.01, "{frequency}");
        let five = 20.0 * (5.0 * std::f32::consts::FRAC_1_SQRT_2).log10();
        assert!((level - five).abs() < 0.02, "{level}");

        // No more than the last ones are kept.
        for _ in 0..4 {
            average.add(&spectrum(&sine(1.0), 1000.0).unwrap(), 4);
        }
        assert_eq!(average.count(), 4);
        let (_, level) = average.spectrum().unwrap().peak.unwrap();
        assert!((level + 3.01).abs() < 0.02, "{level}");

        // Other frequencies: nothing of what was before stays.
        average.add(&spectrum(&sine(1.0), 2000.0).unwrap(), 4);
        assert_eq!(average.count(), 1);
        average.clear();
        assert!(average.spectrum().is_none());
    }

    #[test]
    fn aliased() {
        let sine = |period: f32, amplitude: f32| -> Vec<f32> {
            (0..1200)
                .map(|i| amplitude * (i as f32 * std::f32::consts::TAU / period).sin())
                .collect()
        };
        // Bits far faster than the samples: each sample is of another bit.
        let bits: Vec<f32> = (0..1200u32)
            .map(|i| {
                if i.wrapping_mul(2654435761) >> 31 == 0 {
                    -1.0
                } else {
                    1.0
                }
            })
            .collect();
        assert!(looks_aliased(&bits));
        // Three samples a period, and two.
        assert!(looks_aliased(&sine(3.0, 2.0)));
        assert!(looks_aliased(&sine(2.1, 2.0)));

        assert!(!looks_aliased(&sine(80.0, 2.0)));
        assert!(!looks_aliased(&sine(8.0, 2.0)));
        // A square of 100 samples, with its edges.
        let square: Vec<f32> = (0..1200)
            .map(|i| if i / 50 % 2 == 0 { -1.5 } else { 1.5 })
            .collect();
        assert!(!looks_aliased(&square));
        // The noise of an input with nothing on it: a step up, a step down.
        let noise: Vec<f32> = bits.iter().map(|bit| bit * 0.02).collect();
        assert!(!looks_aliased(&noise));
        assert!(!looks_aliased(&[0.0; 1200]));
        assert!(!looks_aliased(&[]));
    }

    #[test]
    fn spectrum_of_nothing() {
        assert!(spectrum(&[0.0; 4], 1000.0).is_none());
        let flat = spectrum(&[1.0; 100], 1000.0).unwrap();
        assert!(flat.peak.is_none());
    }
}
