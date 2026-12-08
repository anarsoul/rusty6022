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

    /// What a division of the result is, of what one is of each channel:
    /// the larger of them, or their product for a product.
    pub fn per_div(self, per_div: [f32; 2]) -> f32 {
        match self {
            MathOp::Mul => per_div[0] * per_div[1],
            _ => per_div[0].max(per_div[1]),
        }
    }

    pub fn apply(self, ch1: f32, ch2: f32) -> f32 {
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
    let per_div = op.per_div([volts1.per_div, volts2.per_div]);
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

/// What the samples of a piece are weighted with before its spectrum is
/// taken. Without, a frequency that does not fit the piece a whole number
/// of times spreads all over the spectrum; each window keeps it closer to
/// where it is, at the price of a wider peak, and each tells the level of a
/// sine between two of the frequencies of the spectrum lower than another.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Window {
    Rectangular,
    #[default]
    Hann,
    Hamming,
    BlackmanHarris,
    FlatTop,
}

impl Window {
    pub const ALL: [Self; 5] = [
        Self::Rectangular,
        Self::Hann,
        Self::Hamming,
        Self::BlackmanHarris,
        Self::FlatTop,
    ];

    /// The name it is remembered by.
    pub fn name(self) -> &'static str {
        match self {
            Self::Rectangular => "rectangular",
            Self::Hann => "hann",
            Self::Hamming => "hamming",
            Self::BlackmanHarris => "blackman_harris",
            Self::FlatTop => "flat_top",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|window| window.name() == name)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Rectangular => "Rectangular",
            Self::Hann => "Hann",
            Self::Hamming => "Hamming",
            Self::BlackmanHarris => "Blackman-Harris",
            Self::FlatTop => "Flat top",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Self::Rectangular => {
                "No window: the narrowest peak, but what does not fit the piece a whole \
                 number of times spreads far. For what fits it exactly."
            }
            Self::Hann => {
                "A narrow peak and little spread: the one for most signals. A sine between \
                 two frequencies of the spectrum shows up to 1.4 dB too low."
            }
            Self::Hamming => {
                "Like Hann, the near side lobes lower and the far ones higher: for a \
                 frequency next to a strong one."
            }
            Self::BlackmanHarris => {
                "Spreads next to nothing, below -90 dB, at the price of a wider peak: for \
                 a weak frequency far from a strong one."
            }
            Self::FlatTop => {
                "Shows a sine at its level wherever it falls, within 0.02 dB, with the \
                 widest peak: for the levels of sines."
            }
        }
    }

    /// The window is the sum of cosines of these amplitudes, of each
    /// multiple of a turn over the piece: `a0 - a1 cos + a2 cos - …`.
    fn terms(self) -> &'static [f64] {
        match self {
            Self::Rectangular => &[1.0],
            Self::Hann => &[0.5, 0.5],
            Self::Hamming => &[0.54, 0.46],
            Self::BlackmanHarris => &[0.35875, 0.48829, 0.14128, 0.01168],
            Self::FlatTop => &[
                0.215_578_95,
                0.416_631_58,
                0.277_263_158,
                0.083_578_947,
                0.006_947_368,
            ],
        }
    }

    /// The weights of `count` samples.
    fn weights(self, count: usize) -> Vec<f64> {
        let turn = std::f64::consts::TAU / count as f64;
        (0..count)
            .map(|i| {
                self.terms()
                    .iter()
                    .enumerate()
                    .map(|(k, a)| {
                        let sign = if k % 2 == 0 { 1.0 } else { -1.0 };
                        sign * a * (k as f64 * i as f64 * turn).cos()
                    })
                    .sum()
            })
            .collect()
    }

    /// How much of a sine `offset` steps of the spectrum from a frequency
    /// of it shows there, of what shows of one right on it: of a piece of
    /// many samples, where the spectrum of the window is that of each of
    /// its cosines, sin(πx)/(πx) around its frequency.
    fn response(self, offset: f64) -> f64 {
        let sinc = |x: f64| {
            if x.abs() < 1e-9 {
                1.0
            } else {
                (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x)
            }
        };
        let at = |x: f64| {
            let terms = self.terms();
            terms[0] * sinc(x)
                + terms
                    .iter()
                    .enumerate()
                    .skip(1)
                    .map(|(k, a)| a / 2.0 * (sinc(x - k as f64) + sinc(x + k as f64)))
                    .sum::<f64>()
        };
        (at(offset) / at(0.0)).abs()
    }
}

/// Of how many samples the spectra can be that a capture is cut into. The
/// most is all of the 20000 of a block that the fast transform takes.
pub const SPECTRUM_POINTS: [usize; 5] = [1024, 2048, 4096, 8192, 16384];

/// The scales of the spectrum, in dB to the division.
pub const SPECTRUM_DB_PER_DIV: [f32; 5] = [1.0, 2.0, 5.0, 10.0, 20.0];

/// Up to what frequencies the spectrum can be shown, in Hz, if not up to
/// half the sample rate.
pub const SPECTRUM_SPANS: [u32; 19] = [
    10, 20, 50, 100, 200, 500, 1_000, 2_000, 5_000, 10_000, 20_000, 50_000, 100_000, 200_000,
    500_000, 1_000_000, 2_000_000, 5_000_000, 10_000_000,
];

#[derive(Clone)]
pub struct Spectrum {
    /// The level at each frequency, from zero up in steps of `step` Hz: in
    /// dB of the RMS value of a sine of that frequency, 0 dB being 1.
    pub db: Vec<f32>,
    pub step: f64,
    /// What the samples were weighted with.
    pub window: Window,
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
        peak_of(&self.db[..last as usize + 2], self.step, self.window)
    }

    /// What a marker at `frequency` reads: the highest level within
    /// `reach` steps of it, and where that is, set right as the peak is
    /// if it is one. It holds onto a peak it is near.
    pub fn peak_near(&self, frequency: f64, reach: usize) -> Option<(f64, f32)> {
        let last = self.db.len().checked_sub(1)?;
        let at = ((frequency / self.step).round().max(0.0) as usize).min(last);
        let (first, end) = (at.saturating_sub(reach), (at + reach).min(last));
        let top = (first..=end).max_by(|&a, &b| self.db[a].total_cmp(&self.db[b]))?;
        let level = self.db[top];
        // Not at an end of the spectrum, and higher than both of its
        // neighbours: a peak.
        if top > 0 && top < last && self.db[top - 1] <= level && self.db[top + 1] <= level {
            let fitted = peak_of(&self.db[top - 1..=top + 1], self.step, self.window);
            if let Some((offset, level)) = fitted {
                return Some(((top - 1) as f64 * self.step + offset, level));
            }
        }
        Some((top as f64 * self.step, level))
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
/// The samples are weighted with `window`, which keeps a frequency that does
/// not fit them a whole number of times from smearing all over the
/// spectrum.
fn powers(samples: &[f32], window: Window) -> Vec<f64> {
    powers_with(samples, &Tables::new(samples.len(), window))
}

/// What the spectrum of so many samples needs whatever the samples are: it
/// is the same for every piece of a capture, and a sine for each sample of
/// each piece was a good part of the work of a spectrum.
struct Tables {
    /// The weights of the window.
    window: Vec<f64>,
    /// For [`fft`], if the count is a power of two: the cosine and the sine
    /// of what each step of it turns its values by, a half turn backwards
    /// in as many parts as the step has values to the half. The parts of
    /// the step of one first, then of two, of four and so on, each next to
    /// the other: the transform goes straight through them.
    turns: Vec<(f64, f64)>,
}

impl Tables {
    fn new(count: usize, window: Window) -> Self {
        let window = window.weights(count);
        let turns = if count.is_power_of_two() {
            fft_turns(count)
        } else {
            Vec::new()
        };
        Self { window, turns }
    }
}

/// What [`fft`] of `count` values, a power of two, turns them by.
fn fft_turns(count: usize) -> Vec<(f64, f64)> {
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
    // A sine of amplitude one comes out as half the sum of the window, at
    // its frequency and again at the negative of it: this makes it one,
    // whatever the window, and half of its square is that of its RMS value.
    let scale = 2.0 / window.iter().sum::<f64>() * std::f64::consts::FRAC_1_SQRT_2;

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

fn spectrum_of_powers(powers: &[f64], step: f64, window: Window) -> Spectrum {
    let db: Vec<f32> = powers
        .iter()
        .map(|power| (10.0 * power.log10()).max(FLOOR_DB as f64) as f32)
        .collect();
    let peak = peak_of(&db, step, window);
    Spectrum {
        db,
        step,
        window,
        peak,
    }
}

/// The spectrum of `samples` taken `rate` times a second, up to half of
/// that rate, of all of them at once. Of more than a few thousand samples
/// it is the spectrum of as many as a power of two, the most there are,
/// from their middle: the fast transform takes no others.
pub fn spectrum(samples: &[f32], rate: f64, window: Window) -> Option<Spectrum> {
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
        &powers(samples, window),
        rate / samples.len() as f64,
        window,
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
pub fn spectrum_of_pieces(
    samples: &[f32],
    rate: f64,
    points: usize,
    window: Window,
) -> Option<Spectrum> {
    if !points.is_power_of_two() || points < 8 || samples.len() < points {
        return spectrum(samples, rate, window);
    }
    if rate <= 0.0 {
        return None;
    }
    let mut sum = vec![0.0; points / 2 + 1];
    let mut pieces = 0;
    let tables = Tables::new(points, window);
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
    Some(spectrum_of_powers(&sum, rate / points as f64, window))
}

/// How many pieces `spectrum_of_pieces` makes of so many samples.
pub fn pieces(samples: usize, points: usize) -> usize {
    if points >= 8 && samples >= points {
        (samples - points) / (points / 2) + 1
    } else {
        1
    }
}

/// Frequency in Hz and level of the highest peak of levels `step` Hz apart,
/// of samples weighted with `window`.
fn peak_of(db: &[f32], step: f64, window: Window) -> Option<(f64, f32)> {
    // The highest bin. A sine between two bins shows in both, lower than it
    // is: the ratio of the two tells where between them it is, by the shape
    // of the peak the window makes, and how much it lost.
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
            let shift = shift_of(window, ratio);
            let lost = 1.0 / window.response(shift);
            (
                (bin as f64 + towards * shift) * step,
                top + 20.0 * lost.log10() as f32,
            )
        })
}

/// How far a sine is from the bin it shows highest in, in bins, half of
/// one at most: where what shows in the next bin is `ratio` of that.
fn shift_of(window: Window, ratio: f64) -> f64 {
    // The ratio grows with the shift, to one at half a bin.
    let ratio_at = |shift: f64| window.response(1.0 - shift) / window.response(shift);
    if ratio <= ratio_at(0.0) {
        return 0.0;
    }
    let (mut low, mut high) = (0.0, 0.5);
    for _ in 0..40 {
        let middle = (low + high) / 2.0;
        if ratio_at(middle) < ratio {
            low = middle;
        } else {
            high = middle;
        }
    }
    (low + high) / 2.0
}

/// The spectra of the last captures, to show their mean: what is in one
/// capture and not in the next, noise and what an edge that falls between
/// two samples makes of a signal, evens out.
#[derive(Default)]
pub struct SpectrumAverage {
    /// The squares of the RMS values of each spectrum, the oldest first.
    powers: VecDeque<Vec<f32>>,
    step: f64,
    window: Window,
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
        let same = self.powers.back().is_some_and(|last| {
            last.len() == spectrum.db.len()
                && self.step == spectrum.step
                && self.window == spectrum.window
        });
        if !same {
            self.powers.clear();
        }
        self.step = spectrum.step;
        self.window = spectrum.window;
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
        let peak = peak_of(&db, self.step, self.window);
        Some(Spectrum {
            db,
            step: self.step,
            window: self.window,
            peak,
        })
    }
}

/// The last harmonic counted, as an audio analyzer counts them: a signal
/// near a sine has next to nothing above it.
pub const HARMONICS_LAST: usize = 10;

/// How many periods of the fundamental the samples need for
/// [`distortion_within`]: the harmonic next to it is as many steps of their
/// spectrum away as there are periods, and Blackman-Harris keeps a sine out
/// of what is four steps or more from it, below -90 dB.
pub const DISTORTION_PERIODS: f64 = 6.0;

/// A harmonic the filter leaves less of than this, of what it leaves of
/// the fundamental, is not counted: what is left of it is more noise than
/// harmonic.
const RESPONSE_LEAST: f64 = 0.5;

/// How far a signal is from a sine.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Distortion {
    /// THD: the RMS value of the harmonics, of that of the fundamental.
    pub thd: f64,
    /// THD+N: the RMS value of all but the fundamental, harmonics, noise
    /// and what else there is, of that of the fundamental. `None` with a
    /// fundamental above the limit: what is below it, against a sine that
    /// is not in the band, is a figure of nothing.
    pub thd_n: Option<f64>,
    /// How many of the harmonics up to [`HARMONICS_LAST`] are not in THD:
    /// at half the rate or above, or held down too much to be set right.
    pub left_out: usize,
    /// What THD+N is of, from and to, as parts of the rate. The mean is
    /// all that is taken off at the low end: what has less than a period
    /// in the samples is not whole in it. Next to the fundamental nothing
    /// is left out but the sine itself.
    pub band: (f64, f64),
}

/// The cosine and the sine of a turn of `frequency` to the sample, at
/// each of `count` samples: each from the one before, and now and then
/// anew, as the small errors of each would add up over thousands.
fn turns(count: usize, frequency: f64) -> impl Iterator<Item = (f64, f64)> {
    let turn = std::f64::consts::TAU * frequency;
    let (step_sin, step_cos) = turn.sin_cos();
    let (mut cos, mut sin) = (1.0, 0.0);
    (0..count).map(move |idx| {
        if idx % 1024 == 0 {
            (sin, cos) = (turn * idx as f64).sin_cos();
        }
        let now = (cos, sin);
        (cos, sin) = (
            cos * step_cos - sin * step_sin,
            sin * step_cos + cos * step_sin,
        );
        now
    })
}

/// How far `samples` are from a sine of `period` samples: the levels of its
/// harmonics and of all the rest, against that of the fundamental. Each
/// harmonic is taken at its very frequency, a multiple of that of the
/// period, not at the nearest of those of a spectrum. Those at half the
/// rate and above are not in the samples as such: they are not counted.
///
/// `response` is how much of a sine at a frequency, as a part of the rate,
/// came through to the samples: each harmonic is set right by it, against
/// the fundamental. Not the rest: a filter that keeps noise out does what
/// it is for.
///
/// With `limit`, a part of the rate, THD+N is of what is up to it alone:
/// a wall, as an analyzer has one at 20 kHz. Two of them compare only
/// over the same band, and without a limit the band is the rate's. The
/// harmonics of THD are counted as without it, those above the limit
/// too: THD+N is the less of the two where they are most of it.
///
/// `None` with fewer than [`DISTORTION_PERIODS`] periods.
pub fn distortion_within(
    samples: &[f32],
    period: f64,
    response: impl Fn(f64) -> f64,
    limit: Option<f64>,
) -> Option<Distortion> {
    let count = samples.len();
    if period.is_nan() || period < 2.0 || (count as f64) < DISTORTION_PERIODS * period {
        return None;
    }
    let window = Window::BlackmanHarris.weights(count);
    let sum: f64 = window.iter().sum();
    let mean = samples
        .iter()
        .zip(&window)
        .map(|(&value, weight)| value as f64 * weight)
        .sum::<f64>()
        / sum;
    let weighted: Vec<f64> = samples
        .iter()
        .zip(&window)
        .map(|(&value, weight)| (value as f64 - mean) * weight)
        .collect();
    // The square of the RMS value of the sine at `frequency`, in turns to
    // the sample, as the spectrum has it.
    let power_at = |frequency: f64| {
        let (re, im) = weighted
            .iter()
            .zip(turns(count, frequency))
            .fold((0.0, 0.0), |(re, im), (value, (cos, sin))| {
                (re + value * cos, im - value * sin)
            });
        // An amplitude of one comes out as half the sum of the window.
        let amplitude = 2.0 * re.hypot(im) / sum;
        amplitude * amplitude / 2.0
    };

    let frequency = 1.0 / period;
    let fundamental = power_at(frequency);
    if fundamental <= 0.0 {
        return None;
    }
    let passed = response(frequency);
    let counted: Vec<f64> = (2..=HARMONICS_LAST)
        .map(|harmonic| harmonic as f64 * frequency)
        .take_while(|&frequency| frequency < 0.5)
        .filter_map(|frequency| {
            let left = response(frequency) / passed;
            (left >= RESPONSE_LEAST).then(|| power_at(frequency) / (left * left))
        })
        .collect();
    // One at half the rate or above keeps nothing out.
    let limit = limit.filter(|limit| *limit < 0.5);
    let thd_n = if limit.is_some_and(|limit| frequency > limit) {
        None
    } else {
        Some(rest_of_sine(samples, &window, frequency, limit)?.sqrt())
    };
    Some(Distortion {
        thd: (counted.iter().sum::<f64>() / fundamental).sqrt(),
        thd_n,
        left_out: HARMONICS_LAST - 1 - counted.len(),
        band: (1.0 / count as f64, limit.unwrap_or(0.5)),
    })
}

/// What is left of `samples` when the sine of `frequency` that fits them
/// best and their mean are taken off, of that sine: the squares of their
/// RMS values, each sample weighing the square of its weight in `window`,
/// as much as it does in the levels of the harmonics.
///
/// The rest as all there is less the sine would be off by what the noise
/// has in common with the sine, by chance: more than the noise itself of
/// a sine on the screen of eight bits.
///
/// With `limit`, a part of the rate and less than half of it, only what
/// of the rest is at frequencies up to it.
fn rest_of_sine(
    samples: &[f32],
    window: &[f64],
    frequency: f64,
    limit: Option<f64>,
) -> Option<f64> {
    // The sums the best fit of a + b cos + c sin is found from.
    let mut normal = [[0.0f64; 3]; 3];
    let mut right = [0.0f64; 3];
    for ((&value, weight), (cos, sin)) in samples
        .iter()
        .zip(window)
        .zip(turns(samples.len(), frequency))
    {
        let weight = weight * weight;
        let basis = [1.0, cos, sin];
        for row in 0..3 {
            for col in 0..3 {
                normal[row][col] += weight * basis[row] * basis[col];
            }
            right[row] += weight * basis[row] * value as f64;
        }
    }
    let [a, b, c] = solve3(normal, right)?;
    // What is left of each sample, weighted: the squares of these are
    // summed.
    let left = samples
        .iter()
        .zip(window)
        .zip(turns(samples.len(), frequency))
        .map(|((&value, weight), (cos, sin))| weight * (value as f64 - a - b * cos - c * sin));
    let rest: f64 = match limit {
        None => left.map(|left| left * left).sum(),
        Some(limit) => {
            // The sum of the squares is that of the squares of their
            // transform, by their number: of those up to the limit, each
            // there twice but the one at zero. Zeros after them, up to a
            // power of two, add nothing to either sum.
            let count = samples.len().next_power_of_two();
            let mut re: Vec<f64> = left.collect();
            re.resize(count, 0.0);
            let mut im = vec![0.0; count];
            fft(&mut re, &mut im, &fft_turns(count));
            let square = |bin: usize| re[bin] * re[bin] + im[bin] * im[bin];
            // The one at half the rate is there once, too: the limit is
            // below it.
            let last = ((limit * count as f64) as usize).min(count / 2 - 1);
            let both: f64 = (1..=last).map(square).sum();
            (square(0) + 2.0 * both) / count as f64
        }
    };
    let weights: f64 = window.iter().map(|weight| weight * weight).sum();
    let sine = (b * b + c * c) / 2.0;
    (sine > 0.0).then(|| rest / weights / sine)
}

/// The solution of three equations of three unknowns, if there is one.
fn solve3(mut a: [[f64; 3]; 3], mut b: [f64; 3]) -> Option<[f64; 3]> {
    for col in 0..3 {
        let pivot = (col..3).max_by(|&x, &y| a[x][col].abs().total_cmp(&a[y][col].abs()))?;
        if a[pivot][col].abs() < 1e-300 {
            return None;
        }
        a.swap(col, pivot);
        b.swap(col, pivot);
        for row in col + 1..3 {
            let factor = a[row][col] / a[col][col];
            for k in col..3 {
                a[row][k] -= factor * a[col][k];
            }
            b[row] -= factor * b[col];
        }
    }
    let mut x = [0.0; 3];
    for row in (0..3).rev() {
        let known: f64 = (row + 1..3).map(|k| a[row][k] * x[k]).sum();
        x[row] = (b[row] - known) / a[row][row];
    }
    Some(x)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`distortion_within`] with no limit.
    fn distortion(
        samples: &[f32],
        period: f64,
        response: impl Fn(f64) -> f64,
    ) -> Option<Distortion> {
        distortion_within(samples, period, response, None)
    }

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
        let spectrum = spectrum(&samples, 1000.0, Window::Hann).unwrap();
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
    fn windows() {
        // 1 V of amplitude, 0.71 V RMS, -3.01 dB, in 4096 samples a second:
        // a step of the spectrum is a hertz.
        let sine = |hz: f64| -> Vec<f32> {
            (0..4096)
                .map(|i| (i as f64 * std::f64::consts::TAU * hz / 4096.0).sin() as f32)
                .collect()
        };
        for window in Window::ALL {
            // On a frequency of the spectrum: there at its level, whatever
            // the window.
            let on = spectrum(&sine(500.0), 4096.0, window).unwrap();
            assert!(
                (on.db[500] + 3.01).abs() < 0.01,
                "{window:?} {}",
                on.db[500]
            );
            let (frequency, level) = on.peak.unwrap();
            assert!((frequency - 500.0).abs() < 0.01, "{window:?} {frequency}");
            assert!((level + 3.01).abs() < 0.01, "{window:?} {level}");

            // Between two, and a quarter of the way: the peak where it is
            // and at its level, by the shape of the window.
            for hz in [500.5, 500.25, 499.8] {
                let between = spectrum(&sine(hz), 4096.0, window).unwrap();
                let (frequency, level) = between.peak.unwrap();
                assert!((frequency - hz).abs() < 0.02, "{window:?} {hz} {frequency}");
                assert!((level + 3.01).abs() < 0.05, "{window:?} {hz} {level}");
            }
        }

        // What they are for: Hann loses 1.4 dB halfway, flat top next to
        // nothing; Blackman-Harris spreads least far off.
        let level_at = |window: Window, hz: f64, bin: usize| {
            spectrum(&sine(hz), 4096.0, window).unwrap().db[bin]
        };
        assert!((level_at(Window::Hann, 500.5, 500) + 3.01 + 1.42).abs() < 0.02);
        assert!((level_at(Window::FlatTop, 500.5, 500) + 3.01).abs() < 0.02);
        // Eight steps off.
        assert!(level_at(Window::BlackmanHarris, 500.5, 508) < -90.0);
        assert!(level_at(Window::Hann, 500.5, 508) > -70.0);
        assert!(level_at(Window::Rectangular, 500.5, 508) > -35.0);
        // A sine the piece holds whole has nothing beside it without one.
        assert!(level_at(Window::Rectangular, 500.0, 501) < -100.0);
    }

    #[test]
    fn marker_holds_onto_a_peak() {
        // 2 V of amplitude, 1.41 V RMS, 3 dB, at 60.3 Hz.
        let samples: Vec<f32> = (0..1200)
            .map(|i| 2.0 * (i as f32 * std::f32::consts::TAU * 60.3 / 1000.0).sin())
            .collect();
        let spectrum = spectrum(&samples, 1000.0, Window::Hann).unwrap();
        // A few steps off: the peak, where it is and at its level.
        let (frequency, level) = spectrum.peak_near(58.0, 4).unwrap();
        assert!((frequency - 60.3).abs() < 0.01, "{frequency}");
        assert!((level - 3.01).abs() < 0.02, "{level}");
        // Too far off for it: what is there.
        let (frequency, level) = spectrum.peak_near(200.0, 2).unwrap();
        assert!(
            (frequency - 200.0).abs() <= 2.5 * spectrum.step,
            "{frequency}"
        );
        assert!(level < -40.0, "{level}");
        // Beyond the end: at the end.
        let (frequency, _) = spectrum.peak_near(1e6, 1).unwrap();
        assert!(frequency >= 499.0, "{frequency}");
        assert_eq!(spectrum.peak_near(0.0, 0).unwrap().0, 0.0);
    }

    #[test]
    fn spectrum_of_many() {
        // A block of 20000 samples: the 16384 in its middle, the fast way.
        let samples: Vec<f32> = (0..20_000)
            .map(|i| 1.0 + 2.0 * (i as f32 * std::f32::consts::TAU * 60.3 / 1000.0).sin())
            .collect();
        let spectrum = spectrum(&samples, 1000.0, Window::Hann).unwrap();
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
        let fast = spectrum(&samples[..256], 256.0, Window::Hann).unwrap();
        let direct = spectrum(&samples, 256.0, Window::Hann).unwrap();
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
        let spectrum = spectrum_of_pieces(&sine, 1000.0, 2048, Window::Hann).unwrap();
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
        let whole = spread(&super::spectrum(&noise, 1000.0, Window::Hann).unwrap());
        let mean = spread(&spectrum_of_pieces(&noise, 1000.0, 2048, Window::Hann).unwrap());
        assert!(whole > 4.0, "{whole}");
        assert!(mean < 1.5, "{mean}");

        // Fewer samples than a piece: all there are, at once.
        let few = spectrum_of_pieces(&sine[..1200], 1000.0, 2048, Window::Hann).unwrap();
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
        average.add(&spectrum(&sine(1.0), 1000.0, Window::Hann).unwrap(), 4);
        average.add(&spectrum(&sine(7.0), 1000.0, Window::Hann).unwrap(), 4);
        assert_eq!(average.count(), 2);
        let mean = average.spectrum().unwrap();
        let (frequency, level) = mean.peak.unwrap();
        assert!((frequency - 60.0).abs() < 0.01, "{frequency}");
        let five = 20.0 * (5.0 * std::f32::consts::FRAC_1_SQRT_2).log10();
        assert!((level - five).abs() < 0.02, "{level}");

        // No more than the last ones are kept.
        for _ in 0..4 {
            average.add(&spectrum(&sine(1.0), 1000.0, Window::Hann).unwrap(), 4);
        }
        assert_eq!(average.count(), 4);
        let (_, level) = average.spectrum().unwrap().peak.unwrap();
        assert!((level + 3.01).abs() < 0.02, "{level}");

        // Other frequencies: nothing of what was before stays.
        average.add(&spectrum(&sine(1.0), 2000.0, Window::Hann).unwrap(), 4);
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

    /// A sine of amplitude 2 on 1, of `period` samples, with harmonics of
    /// the amplitudes given, from the second on, each at a phase of its own.
    fn harmonic_sine(count: usize, period: f64, harmonics: &[f64]) -> Vec<f32> {
        (0..count)
            .map(|i| {
                let turn = std::f64::consts::TAU * i as f64 / period;
                let mut value = 1.0 + 2.0 * (turn + 0.4).sin();
                for (idx, amplitude) in harmonics.iter().enumerate() {
                    let harmonic = (idx + 2) as f64;
                    value += amplitude * (harmonic * turn + 0.7 * harmonic).sin();
                }
                value as f32
            })
            .collect()
    }

    #[test]
    fn distortion_of_harmonics() {
        // 1 % of the second, 0.5 % of the third: 1.118 %. Of a period that
        // is not a whole number of samples, the samples not a whole number
        // of periods.
        let samples = harmonic_sine(2000, 37.3, &[0.02, 0.01]);
        let found = distortion(&samples, 37.3, |_| 1.0).unwrap();
        let thd = (0.01f64.powi(2) + 0.005f64.powi(2)).sqrt();
        assert!((found.thd - thd).abs() < 1e-5, "{found:?}");
        assert!((found.thd_n.unwrap() - thd).abs() < 1e-4, "{found:?}");

        // A pure one: nothing.
        let pure = distortion(&harmonic_sine(2000, 37.3, &[]), 37.3, |_| 1.0).unwrap();
        assert!(pure.thd < 1e-6 && pure.thd_n.unwrap() < 1e-5, "{pure:?}");

        // In steps of eight bits over ±2.5: the steps are noise, 0.4 % of
        // the sine, and they make harmonics of their own, less.
        let step = 5.0 / 256.0;
        let quantized: Vec<f32> = samples
            .iter()
            .map(|value| (value / step).round() * step)
            .collect();
        let found = distortion(&quantized, 37.3, |_| 1.0).unwrap();
        assert!((found.thd - thd).abs() < 0.001, "{found:?}");
        let noise = step as f64 / 12f64.sqrt() / 2f64.sqrt();
        let thd_n = (thd * thd + noise * noise).sqrt();
        assert!(
            (found.thd_n.unwrap() - thd_n).abs() < 0.001,
            "{found:?} {thd_n}"
        );
    }

    #[test]
    fn distortion_with_noise() {
        // Noise even from -0.1 to 0.1: an RMS value of 0.1 / √3, 4.08 % of
        // that of the sine, √2.
        let mut state = 12345u32;
        let samples: Vec<f32> = harmonic_sine(4000, 51.7, &[])
            .into_iter()
            .map(|value| {
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                value + ((state >> 8) as f32 / (1 << 24) as f32 - 0.5) * 0.2
            })
            .collect();
        let found = distortion(&samples, 51.7, |_| 1.0).unwrap();
        let thd_n = 0.1 / 3f64.sqrt() / 2f64.sqrt();
        assert!(
            (found.thd_n.unwrap() / thd_n - 1.0).abs() < 0.05,
            "{found:?} {thd_n}"
        );
        // Of the noise, at the harmonics there is little.
        assert!(found.thd < thd_n / 5.0, "{found:?}");
    }

    #[test]
    fn distortion_within_a_limit() {
        // Noise even over the rate, and a second harmonic of 3 % at 0.2
        // of the rate. Up to 0.1 of the rate: a fifth of the noise, and
        // no harmonic. Up to 0.3: three fifths, and the harmonic. THD is
        // of the harmonic whatever the limit.
        let mut state = 4321u32;
        let samples: Vec<f32> = harmonic_sine(10_000, 10.0, &[0.06])
            .into_iter()
            .map(|value| {
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                value + ((state >> 8) as f32 / (1 << 24) as f32 - 0.5) * 0.2
            })
            .collect();
        let noise = (0.1f64 / 3f64.sqrt() / 2f64.sqrt()).powi(2);
        let whole = distortion(&samples, 10.0, |_| 1.0).unwrap();
        assert_eq!(whole.band, (1e-4, 0.5));
        let all = (noise + 0.03f64.powi(2)).sqrt();
        assert!(
            (whole.thd_n.unwrap() / all - 1.0).abs() < 0.03,
            "{whole:?} {all}"
        );
        for (limit, harmonic) in [(0.1, 0.0), (0.3, 0.03f64)] {
            let found = distortion_within(&samples, 10.0, |_| 1.0, Some(limit)).unwrap();
            assert_eq!(found.band, (1e-4, limit));
            let thd_n = (noise * limit / 0.5 + harmonic.powi(2)).sqrt();
            assert!(
                (found.thd_n.unwrap() / thd_n - 1.0).abs() < 0.05,
                "{limit}: {found:?} {thd_n}"
            );
            assert_eq!(found.thd, whole.thd);
        }
        // Without the harmonic, which THD has: the less of the two.
        let found = distortion_within(&samples, 10.0, |_| 1.0, Some(0.1)).unwrap();
        assert!(found.thd_n.unwrap() < found.thd, "{found:?}");
        // A limit at half the rate or above is none.
        let found = distortion_within(&samples, 10.0, |_| 1.0, Some(0.7)).unwrap();
        assert_eq!(found, whole);
        // The sine is at 0.1 of the rate: with a limit below it there is
        // no THD+N, and THD as ever.
        let found = distortion_within(&samples, 10.0, |_| 1.0, Some(0.05)).unwrap();
        assert_eq!(found.thd_n, None);
        assert_eq!(found.thd, whole.thd);
    }

    #[test]
    fn distortion_of_square() {
        // The odd harmonics, 1/3, 1/5 and so on of the fundamental: up to the
        // ninth 42.9 %, all of them 48.3 %, as of the calibration output.
        let period = 100.3;
        let square: Vec<f32> = (0..2000)
            .map(|i| {
                if (i as f64 / period).fract() < 0.5 {
                    1.0
                } else {
                    -1.0
                }
            })
            .collect();
        let found = distortion(&square, period, |_| 1.0).unwrap();
        let nine: f64 = [3.0f64, 5.0, 7.0, 9.0].iter().map(|k| k.powi(-2)).sum();
        assert!((found.thd - nine.sqrt()).abs() < 0.005, "{found:?}");
        let all = (std::f64::consts::PI.powi(2) / 8.0 - 1.0).sqrt();
        assert!((found.thd_n.unwrap() - all).abs() < 0.005, "{found:?}");
    }

    #[test]
    fn distortion_near_half_the_rate() {
        // 7.5 samples a period: the second and the third are below half the
        // rate, the fourth would be beyond and is not there.
        let samples = harmonic_sine(1000, 7.5, &[0.04, 0.02]);
        let found = distortion(&samples, 7.5, |_| 1.0).unwrap();
        let thd = (0.02f64.powi(2) + 0.01f64.powi(2)).sqrt();
        assert!((found.thd - thd).abs() < 1e-4, "{found:?}");
        // The fourth to the tenth.
        assert_eq!(found.left_out, 7);

        // A filter that leaves 0.8 of the second and a quarter of the
        // third, the fundamental whole: the second is set right, the third
        // is not counted.
        let response = |frequency: f64| {
            if frequency > 0.3 {
                0.25
            } else if frequency > 0.2 {
                0.8
            } else {
                1.0
            }
        };
        let filtered = harmonic_sine(1000, 7.5, &[0.04 * 0.8, 0.02 * 0.25]);
        let found = distortion(&filtered, 7.5, response).unwrap();
        assert!((found.thd - 0.02).abs() < 1e-4, "{found:?}");
        assert_eq!(found.left_out, 8);
        // Of what the samples have.
        let thd_n = (0.016f64.powi(2) + 0.0025f64.powi(2)).sqrt();
        assert!((found.thd_n.unwrap() - thd_n).abs() < 1e-4, "{found:?}");
    }

    #[test]
    fn distortion_through_hi_res() {
        // A sine at 0.06 of the rate with its fifth at 0.3 and its seventh
        // at 0.42, 1 % each, made into samples by Hi-res of order 3, 50 to
        // one. Without Flat the filter leaves 0.40 of the seventh of what
        // it leaves of the fundamental, too little to set right: it is
        // left out, and told. With Flat both are set right.
        use rusty6022_lib::decimate::{self, Acquisition, Decimated, Decimator};
        const RATIO: usize = 50;
        let frequency = 0.06;
        for flat in [false, true] {
            let mut decimator = Decimator::new(Acquisition::HiRes, 3, RATIO, flat);
            let mut state = 5u32;
            let raw = (0..decimator.raw_for(6000)).map(|idx| {
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                let dither = (state >> 8) as f64 / (1 << 24) as f64 - 0.5;
                let turn = std::f64::consts::TAU * frequency * idx as f64 / RATIO as f64;
                let volts = turn.sin() + 0.01 * (5.0 * turn).sin() + 0.01 * (7.0 * turn).sin();
                (128.0 + 100.0 * volts + dither).round() as u8
            });
            let mut out = Decimated::default();
            decimator.push(raw, &mut out);
            let response = |part| decimate::response(Acquisition::HiRes, 3, RATIO, flat, part);
            let found = distortion(&out.samples, 1.0 / frequency, response).unwrap();
            let (thd, left_out) = if flat {
                (0.02f64.sqrt() / 10.0, 1)
            } else {
                (0.01, 3)
            };
            assert!((found.thd - thd).abs() < 0.0005, "{flat}: {found:?}");
            // The ninth and the tenth are beyond half the rate; without
            // Flat the seventh and the eighth are held down too much.
            assert_eq!(found.left_out, left_out + 1, "{flat}: {found:?}");
        }
    }

    #[test]
    fn distortion_needs_periods() {
        let samples = harmonic_sine(500, 100.0, &[0.02]);
        assert!(distortion(&samples, 100.0, |_| 1.0).is_none());
        assert!(distortion(&samples, 80.0, |_| 1.0).is_some());
        assert!(distortion(&samples, 1.5, |_| 1.0).is_none());
        assert!(distortion(&samples, f64::NAN, |_| 1.0).is_none());
        assert!(distortion(&[0.0; 1000], 100.0, |_| 1.0).is_none());
    }

    #[test]
    fn spectrum_of_nothing() {
        assert!(spectrum(&[0.0; 4], 1000.0, Window::Hann).is_none());
        let flat = spectrum(&[1.0; 100], 1000.0, Window::Hann).unwrap();
        assert!(flat.peak.is_none());
    }
}
