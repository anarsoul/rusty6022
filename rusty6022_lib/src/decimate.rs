//! One sample of the many the device takes for it.
//!
//! The device samples faster than the time base needs, and up to
//! `protocol::OVERSAMPLING_MOST` of its samples make one of those shown.
//! How they make it is what `Acquire` chooses, and with it how fast the
//! device samples: see `Sampling::oversampled`.

/// What a sample is made of where the device takes more than one for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Acquisition {
    /// The first of them alone.
    Sample,
    /// All of them, through a filter: see the top of this file.
    HiRes,
    /// Their mean, with the least and the most of them next to it.
    PeakDetect,
}

impl Acquisition {
    pub const ALL: [Self; 3] = [Self::Sample, Self::HiRes, Self::PeakDetect];
}

/// The orders the filter of Hi-res can have, and the one it has as it
/// comes.
pub const CIC_ORDERS: std::ops::RangeInclusive<u8> = 2..=4;
pub const CIC_ORDER: u8 = 3;

/// With fewer samples of the device to one than this the plain mean is
/// taken: the filter has next to nothing to work with.
const CIC_RATIO_LEAST: usize = 4;

/// A cascaded integrator-comb filter that leaves one sample of every
/// `ratio`: `order` sums of all that came, one after another, at the rate
/// of the device, and as many differences of what is left of them at the
/// rate of the samples. That is the mean of `ratio` samples taken `order`
/// times over, without a multiplication.
///
/// The mean lets through what is too fast for the samples 13 dB down at
/// best, this `order` times as many dB. Where there is nothing of it at
/// all, at the multiples of the rate of the samples, is the same.
///
/// The sums grow without end and wrap around. That is as it is meant: the
/// differences are right as long as the result fits, and that is of eight
/// bits and `order` times those of `ratio`: 58.2 of the 64 there are, at
/// the most of both.
struct Cic {
    order: usize,
    integrators: [i64; 4],
    combs: [i64; 4],
    /// What a sample comes out multiplied by: `ratio` to the `order`.
    gain: f64,
}

impl Cic {
    fn new(order: usize, ratio: usize) -> Self {
        Self {
            order,
            integrators: [0; 4],
            combs: [0; 4],
            gain: (ratio as f64).powi(order as i32),
        }
    }

    /// The sample after every `ratio` of the device, in its steps.
    fn comb(&mut self) -> f32 {
        let mut value = self.integrators[self.order - 1];
        for comb in &mut self.combs[..self.order] {
            let last = std::mem::replace(comb, value);
            value = value.wrapping_sub(last);
        }
        (value as f64 / self.gain) as f32
    }
}

/// Whether there is a filter at so many samples of the device to one.
pub fn filters(ratio: usize) -> bool {
    ratio >= CIC_RATIO_LEAST
}

/// How much of a sine the filter of `order` leaves, of one at `frequency`
/// as a part of the rate of the device.
pub fn cic_response(order: u8, ratio: usize, frequency: f64) -> f64 {
    let angle = std::f64::consts::PI * frequency;
    if angle.sin().abs() < 1e-12 {
        return 1.0;
    }
    ((angle * ratio as f64).sin() / (ratio as f64 * angle.sin()))
        .abs()
        .powi(order as i32)
}

/// What the filter of Hi-res, or the mean, leaves of a sine at `frequency`,
/// as a part of the rate of the samples: see [`response`], which has
/// [`Flat`] as well.
fn made_response(acquisition: Acquisition, order: u8, ratio: usize, frequency: f64) -> f64 {
    if acquisition == Acquisition::Sample || ratio <= 1 {
        return 1.0;
    }
    let order = if acquisition == Acquisition::HiRes && filters(ratio) {
        clamped(order)
    } else {
        1
    };
    cic_response(order, ratio, frequency / ratio as f64)
}

/// The order the filter of Hi-res has where `order` is asked for: one of
/// [`CIC_ORDERS`]. What tells of the filter tells of that one.
fn clamped(order: u8) -> u8 {
    order.clamp(*CIC_ORDERS.start(), *CIC_ORDERS.end())
}

/// How much of a sine at `frequency`, as a part of the rate of the samples,
/// comes through to the samples `acquisition` makes of `ratio` of the
/// device each: what the filter of Hi-res leaves of it, or the mean, which
/// Peak detect shows and Hi-res takes below the least for the filter; and
/// with `flat`, of Hi-res, what [`Flat`] makes of that.
pub fn response(
    acquisition: Acquisition,
    order: u8,
    ratio: usize,
    flat: bool,
    frequency: f64,
) -> f64 {
    let made = made_response(acquisition, order, ratio, frequency);
    match Flat::of(acquisition, order, ratio, flat) {
        Some(flat) => made * flat.response(frequency).abs(),
        None => made,
    }
}

/// Up to what part of the rate of the samples [`response`] is within
/// [`FLAT_DB`] of all there is: half the rate where nothing is taken off.
pub fn flat_up_to(acquisition: Acquisition, order: u8, ratio: usize, flat: bool) -> f64 {
    const STEPS: usize = 1000;
    let corrected = Flat::of(acquisition, order, ratio, flat);
    let least = 10f64.powf(-FLAT_DB / 20.0);
    (1..=STEPS)
        .map(|step| 0.5 * step as f64 / STEPS as f64)
        .find(|&frequency| {
            let made = made_response(acquisition, order, ratio, frequency);
            let response = corrected.map_or(made, |flat| made * flat.response(frequency).abs());
            response < least || response > 1.0 / least
        })
        .map_or(0.5, |beyond| beyond - 0.5 / STEPS as f64)
}

/// How far from all of it a sine may read for the samples to be flat.
pub const FLAT_DB: f64 = 0.1;

/// The samples [`Flat`] takes either side of the one it makes.
const FLAT_REACH: usize = 2;

/// Up to what part of the rate of the samples [`Flat`] is fitted.
const FLAT_FITTED: f64 = 0.25;

/// A filter after that of Hi-res, at the rate of the samples, that gives
/// back what that one takes off below a quarter of the rate: of order 3,
/// 1.7 dB at a fifth of it. Five samples, alike either side of the middle
/// one, so that a sample is of the same time whatever its frequency.
///
/// What it costs: more of what is near half the rate, of what folds in
/// there too, 6 dB of order 3 at half of it; the noise 1.27 times as
/// much; and an edge overshoots by up to 7 %. So it is a choice.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flat {
    /// Of the samples one and two away from the middle, each side; that
    /// of the middle one is what makes them all add up to one.
    taps: [f64; FLAT_REACH],
}

impl Flat {
    /// The one fitted, by least squares, to what Hi-res of `order` has at
    /// `ratio`, the filter or the mean; `None` where there is nothing
    /// taken off, or `flat` is not asked for, or not of Hi-res.
    pub fn of(acquisition: Acquisition, order: u8, ratio: usize, flat: bool) -> Option<Self> {
        if !flat || acquisition != Acquisition::HiRes || ratio <= 1 {
            return None;
        }
        // The middle tap is 1 - 2 (a + b): with what is left at the middle
        // and the differences of each pair to it, a level passes as it is.
        // H(f) = 1 + a d1(f) + b d2(f), dk(f) = 2 cos(2π k f) - 2. H(f) R(f)
        // is to be one: two unknowns, from the normal equations.
        const POINTS: usize = 64;
        let (mut normal, mut right) = ([[0.0f64; 2]; 2], [0.0f64; 2]);
        for point in 0..=POINTS {
            let frequency = FLAT_FITTED * point as f64 / POINTS as f64;
            let made = made_response(acquisition, order, ratio, frequency);
            let basis = [1, 2]
                .map(|k| made * (2.0 * (std::f64::consts::TAU * k as f64 * frequency).cos() - 2.0));
            for row in 0..2 {
                for col in 0..2 {
                    normal[row][col] += basis[row] * basis[col];
                }
                right[row] += basis[row] * (1.0 - made);
            }
        }
        let det = normal[0][0] * normal[1][1] - normal[0][1] * normal[1][0];
        let a = (right[0] * normal[1][1] - right[1] * normal[0][1]) / det;
        let b = (normal[0][0] * right[1] - normal[1][0] * right[0]) / det;
        Some(Self { taps: [a, b] })
    }

    /// What it makes of a sine at `frequency`, as a part of the rate.
    pub fn response(&self, frequency: f64) -> f64 {
        self.taps
            .iter()
            .zip(1..)
            .map(|(tap, k)| {
                tap * (2.0 * (std::f64::consts::TAU * k as f64 * frequency).cos() - 2.0)
            })
            .sum::<f64>()
            + 1.0
    }

    /// The sample in the middle of `around`, the two before it and the
    /// two after.
    fn apply(&self, around: &[f32; 2 * FLAT_REACH + 1]) -> f32 {
        let middle = around[FLAT_REACH];
        let mut value = middle as f64;
        for (k, tap) in self.taps.iter().enumerate() {
            let apart = around[FLAT_REACH - 1 - k] + around[FLAT_REACH + 1 + k] - 2.0 * middle;
            value += tap * apart as f64;
        }
        value as f32
    }
}

/// By how many dB at least the filter of `order` holds down what is above
/// the rate of the samples: the highest of what it lets through between the
/// places it lets nothing through.
pub fn cic_stopband_db(order: u8) -> f64 {
    13.26 * order as f64
}

/// How many bits a sample of Hi-res is worth, of `ratio` of the device:
/// half a bit more for every doubling, if what is in the way is noise.
pub fn hi_res_bits(ratio: usize) -> f64 {
    8.0 + 0.5 * (ratio as f64).log2()
}

/// What was made of the samples of a channel, in steps of the ADC.
#[derive(Default, Debug, PartialEq)]
pub struct Decimated {
    pub samples: Vec<f32>,
    /// Peak detect: the least and the most of what went into each sample.
    pub least: Vec<f32>,
    pub most: Vec<f32>,
    /// Peak detect: the samples Hi-res would have made, to find the trigger
    /// in. Later than `samples` by [`Decimator::trigger_delay`].
    pub filtered: Vec<f32>,
}

#[cfg(test)]
impl Decimated {
    /// The samples the trigger is found in.
    pub fn trigger(&self) -> &[f32] {
        if self.filtered.is_empty() {
            &self.samples
        } else {
            &self.filtered
        }
    }
}

/// Makes the samples of one channel of those of the device, as they are
/// read: what it is given in pieces comes out as if given at once.
pub struct Decimator {
    acquisition: Acquisition,
    ratio: usize,
    order: usize,
    cic: Option<Cic>,
    flat: Option<Flat>,
    /// The last samples, the one [`Flat`] makes in their middle: those it
    /// came after first, those it is made of after.
    around: [f32; 2 * FLAT_REACH + 1],
    /// How many of them came, up to all of them.
    filled: usize,
    /// Samples still to drop: the first ones of the filter are of fewer
    /// samples of the device than the others, as if there had been zeros
    /// before.
    skip: usize,
    /// How many samples of the device there are of the next one.
    phase: usize,
    first: u8,
    sum: u32,
    least: u8,
    most: u8,
    clipped: bool,
}

impl Decimator {
    /// With `flat`, Hi-res has [`Flat`] after its filter.
    pub fn new(acquisition: Acquisition, order: u8, ratio: usize, flat: bool) -> Self {
        let flat = Flat::of(acquisition, order, ratio, flat);
        let order = clamped(order) as usize;
        let cic =
            (acquisition != Acquisition::Sample && filters(ratio)).then(|| Cic::new(order, ratio));
        Self {
            acquisition,
            ratio: ratio.max(1),
            order,
            skip: if cic.is_some() { order - 1 } else { 0 },
            cic,
            flat,
            around: [0.0; 2 * FLAT_REACH + 1],
            filled: 0,
            phase: 0,
            first: 0,
            sum: 0,
            least: 0,
            most: 0,
            clipped: false,
        }
    }

    /// How many samples of the device make `samples`.
    pub fn raw_for(&self, samples: usize) -> usize {
        (samples + self.skip + self.flat_extra()) * self.ratio
    }

    /// The samples of the filter that [`Flat`] makes none of: those either
    /// side of the first and the last.
    fn flat_extra(&self) -> usize {
        if self.flat.is_some() {
            2 * FLAT_REACH
        } else {
            0
        }
    }

    /// Whether any sample that counted since this was asked last is at an
    /// end of what the ADC can tell. Those `Sample` leaves out do not
    /// count.
    pub fn take_clipped(&mut self) -> bool {
        std::mem::take(&mut self.clipped)
    }

    /// By how many samples what the trigger is found in is later than the
    /// samples: a place found there is this much less in them.
    ///
    /// The filter is the mean taken `order` times over, and each time puts
    /// what comes out half a mean later: (`ratio` - 1)/2 samples of the
    /// device. The samples of Peak detect are the mean taken once.
    pub fn trigger_delay(&self) -> f32 {
        if self.acquisition == Acquisition::PeakDetect && self.cic.is_some() {
            ((self.order - 1) * (self.ratio - 1)) as f32 / (2 * self.ratio) as f32
        } else {
            0.0
        }
    }

    /// Where in the samples of the device a place in the samples made of
    /// them is, counted from the first that was given. Nothing needs it
    /// but the tests: all that is shown of a capture is later by the same,
    /// and what is not is put right by [`Self::trigger_delay`].
    #[cfg(test)]
    pub fn raw_at(&self, index: f32) -> f32 {
        let ratio = self.ratio as f32;
        let dropped = if self.cic.is_some() {
            self.order - 1
        } else {
            0
        } as f32;
        let first = match (self.acquisition, &self.cic) {
            (Acquisition::Sample, _) => 0.0,
            (Acquisition::HiRes, Some(_)) => {
                // The last sample that went into it, less the delay.
                (dropped + 1.0) * ratio - 1.0 - self.order as f32 * (ratio - 1.0) / 2.0
            }
            _ => dropped * ratio + (ratio - 1.0) / 2.0,
        };
        // Flat makes each of the middle of five: the first is of the third.
        let flat = (self.flat_extra() / 2) as f32;
        first + (index + flat) * ratio
    }

    pub fn push(&mut self, mut raw: impl Iterator<Item = u8>, out: &mut Decimated) {
        if self.ratio == 1 {
            // As they come.
            for sample in raw {
                self.clipped |= sample == u8::MIN || sample == u8::MAX;
                out.samples.push(sample as f32);
                if self.acquisition == Acquisition::PeakDetect {
                    out.least.push(sample as f32);
                    out.most.push(sample as f32);
                }
            }
            return;
        }
        loop {
            // Those of one sample at a time, with what is counted of them
            // at hand: at 30 MS/s this loop is most of what a capture
            // costs.
            let left = self.ratio - self.phase;
            let (mut sum, mut least, mut most) = (0, u8::MAX, u8::MIN);
            let mut first = None;
            let mut taken = 0;
            if let Some(cic) = &mut self.cic {
                // All four sums, whatever the order: those above it are of
                // no use and cost less than asking.
                let [mut a, mut b, mut c, mut d] = cic.integrators;
                for sample in raw.by_ref().take(left) {
                    first.get_or_insert(sample);
                    sum += sample as u32;
                    least = least.min(sample);
                    most = most.max(sample);
                    a = a.wrapping_add(sample as i64);
                    b = b.wrapping_add(a);
                    c = c.wrapping_add(b);
                    d = d.wrapping_add(c);
                    taken += 1;
                }
                cic.integrators = [a, b, c, d];
            } else {
                for sample in raw.by_ref().take(left) {
                    first.get_or_insert(sample);
                    sum += sample as u32;
                    least = least.min(sample);
                    most = most.max(sample);
                    taken += 1;
                }
            }
            if taken == 0 {
                // No more came.
                return;
            }
            // Of those that came now: told once, and as they come.
            self.clipped |= match self.acquisition {
                Acquisition::Sample => {
                    self.phase == 0
                        && first.is_some_and(|first| first == u8::MIN || first == u8::MAX)
                }
                _ => least == u8::MIN || most == u8::MAX,
            };
            if self.phase == 0 {
                self.first = first.unwrap_or(0);
            } else {
                sum += self.sum;
                least = least.min(self.least);
                most = most.max(self.most);
            }
            (self.sum, self.least, self.most) = (sum, least, most);
            self.phase += taken;
            if self.phase < self.ratio {
                return;
            }
            self.phase = 0;
            let filtered = self.cic.as_mut().map(Cic::comb);
            if self.skip > 0 {
                self.skip -= 1;
                continue;
            }
            let mean = sum as f32 / self.ratio as f32;
            match self.acquisition {
                Acquisition::Sample => out.samples.push(self.first as f32),
                Acquisition::HiRes => {
                    let sample = filtered.unwrap_or(mean);
                    match &self.flat {
                        Some(flat) => {
                            self.around.copy_within(1.., 0);
                            *self.around.last_mut().unwrap() = sample;
                            self.filled = (self.filled + 1).min(self.around.len());
                            if self.filled == self.around.len() {
                                out.samples.push(flat.apply(&self.around));
                            }
                        }
                        None => out.samples.push(sample),
                    }
                }
                Acquisition::PeakDetect => {
                    out.samples.push(mean);
                    out.least.push(least as f32);
                    out.most.push(most as f32);
                    if let Some(filtered) = filtered {
                        out.filtered.push(filtered);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trigger::{self, Slope};

    fn run(acquisition: Acquisition, order: u8, ratio: usize, raw: &[u8]) -> Decimated {
        run_flat(acquisition, order, ratio, false, raw)
    }

    fn run_flat(
        acquisition: Acquisition,
        order: u8,
        ratio: usize,
        flat: bool,
        raw: &[u8],
    ) -> Decimated {
        let mut out = Decimated::default();
        Decimator::new(acquisition, order, ratio, flat).push(raw.iter().copied(), &mut out);
        out
    }

    #[test]
    fn sample_and_mean() {
        let raw = [100, 102, 104, 0, 7, 255];
        let sample = run(Acquisition::Sample, 3, 2, &raw);
        assert_eq!(sample.samples, [100.0, 104.0, 7.0]);
        // Below the least for the filter: the plain mean, none dropped.
        let mean = run(Acquisition::HiRes, 3, 2, &raw);
        assert_eq!(mean.samples, [101.0, 52.0, 131.0]);
        let peak = run(Acquisition::PeakDetect, 3, 2, &raw);
        assert_eq!(peak.samples, mean.samples);
        assert_eq!(peak.least, [100.0, 0.0, 7.0]);
        assert_eq!(peak.most, [102.0, 104.0, 255.0]);
        assert!(peak.filtered.is_empty());
        // As it comes.
        for acquisition in Acquisition::ALL {
            assert_eq!(run(acquisition, 3, 1, &raw).samples.len(), 6);
        }

        // What Sample leaves out is not clipped.
        let mut decimator = Decimator::new(Acquisition::Sample, 3, 2, false);
        decimator.push([5, 0, 7, 255].into_iter(), &mut Decimated::default());
        assert!(!decimator.take_clipped());
        let mut decimator = Decimator::new(Acquisition::HiRes, 3, 2, false);
        decimator.push([5, 0, 7, 255].into_iter(), &mut Decimated::default());
        assert!(decimator.take_clipped());
        assert!(!decimator.take_clipped());
    }

    #[test]
    fn settles() {
        // Something that does not change comes out as it is from the first
        // sample that is not dropped, at every order and the largest
        // ratio, where the sums are longest; flat or not, and of the mean.
        for order in CIC_ORDERS {
            for ratio in [
                2,
                4,
                5,
                50,
                200,
                crate::protocol::OVERSAMPLING_MOST as usize,
            ] {
                for flat in [false, true] {
                    let decimator = Decimator::new(Acquisition::HiRes, order, ratio, flat);
                    let raw = vec![255u8; decimator.raw_for(6)];
                    let out = run_flat(Acquisition::HiRes, order, ratio, flat, &raw);
                    assert_eq!(out.samples, [255.0; 6], "{order} {ratio} {flat}");
                }
            }
        }
    }

    /// The amplitude of what `samples` have at `cycles` periods a sample.
    fn amplitude(samples: &[f32], cycles: f64) -> f64 {
        let (mut re, mut im) = (0.0, 0.0);
        for (i, &sample) in samples.iter().enumerate() {
            let (sin, cos) = (std::f64::consts::TAU * cycles * i as f64).sin_cos();
            re += sample as f64 * cos;
            im += sample as f64 * sin;
        }
        2.0 * re.hypot(im) / samples.len() as f64
    }

    /// A sine of 1 kHz, 40 steps high, with a square of 4.29 MHz on it, 200
    /// steps high, at 10 MS/s: what is left of each in the samples at
    /// 200 kS/s, as amplitudes in steps.
    ///
    /// The square is off 4 MHz: right at it none of them leaves anything.
    /// It is three sevenths of the rate of the device, so the same seven
    /// samples again and again, and shows at three sevenths of 200 kS/s.
    /// Of a square at any odd frequency the sampling of the device itself
    /// puts some where the sine is, and no filter after it takes that out.
    fn sine_and_square(acquisition: Acquisition, order: u8) -> (f64, f64) {
        const RATIO: usize = 50;
        let raw: Vec<u8> = (0..40_000 * RATIO)
            .map(|i| {
                let at = i as f64 / 10e6;
                let sine = 20.0 * (std::f64::consts::TAU * 1000.0 * at).sin();
                let square = if (at * 30e6 / 7.0).fract() < 0.5 {
                    100.0
                } else {
                    -100.0
                };
                (128.0 + sine + square).round() as u8
            })
            .collect();
        let samples = run(acquisition, order, RATIO, &raw).samples;
        // Whole periods of both.
        let samples = &samples[..samples.len() / 1400 * 1400];
        (
            amplitude(samples, 1000.0 / 200e3),
            amplitude(samples, 3.0 / 7.0),
        )
    }

    #[test]
    fn keeps_out_what_is_too_fast() {
        // The first of 50 alone: all of the square, as something slower.
        let (sine, square) = sine_and_square(Acquisition::Sample, 3);
        assert!((sine - 20.0).abs() < 0.5, "{sine}");
        assert!(square > 100.0, "{square}");

        // The mean, which is the filter of order one: Peak detect has it
        // as its samples. A fiftieth of the square is left.
        let (sine, mean) = sine_and_square(Acquisition::PeakDetect, 3);
        assert!((sine - 20.0).abs() < 0.05, "{sine}");
        assert!(mean > 1.5 && mean < 4.0, "{mean}");

        let left: Vec<f64> = CIC_ORDERS
            .map(|order| {
                let (sine, square) = sine_and_square(Acquisition::HiRes, order);
                // The sine is less by what the filter takes off at 1 kHz,
                // which is next to nothing, and no more.
                let droop = cic_response(order, 50, 1000.0 / 10e6);
                assert!(droop > 0.999 && droop < 1.0, "{droop}");
                assert!((sine - 20.0 * droop).abs() < 0.05, "{order}: {sine}");
                square
            })
            .collect();
        // Order two leaves a twentieth of what the mean leaves, order
        // three a tenth of that: 50 dB less than the mean.
        assert!(left[0] < mean / 20.0, "{left:?} {mean}");
        assert!(left[1] < left[0] / 10.0, "{left:?}");
        assert!(left[1] < mean / 300.0, "{left:?} {mean}");
        assert!(left[2] <= left[1], "{left:?}");
        // As the filter is said to do.
        assert!(cic_response(3, 50, 3.0 / 7.0) < 1e-5);
        assert!((cic_response(1, 50, 0.03) * 10f64.powf(13.26 / 20.0) - 1.0).abs() < 0.05);
    }

    #[test]
    fn response_of_each() {
        // A quarter of the rate of the samples.
        let at = |acquisition, ratio| response(acquisition, 3, ratio, false, 0.25);
        assert_eq!(at(Acquisition::Sample, 50), 1.0);
        assert_eq!(at(Acquisition::HiRes, 1), 1.0);
        // The filter, and the mean below the least for it and of Peak detect.
        assert_eq!(at(Acquisition::HiRes, 50), cic_response(3, 50, 0.25 / 50.0));
        assert_eq!(at(Acquisition::HiRes, 2), cic_response(1, 2, 0.125));
        assert_eq!(
            at(Acquisition::PeakDetect, 50),
            cic_response(1, 50, 0.25 / 50.0)
        );
        // The mean of two leaves cos(π/8) of a quarter of the rate.
        assert!((at(Acquisition::HiRes, 2) - (std::f64::consts::PI / 8.0).cos()).abs() < 1e-12);
    }

    #[test]
    fn no_seams() {
        // The same given at once and in pieces of all sizes.
        let mut state = 7u32;
        let raw: Vec<u8> = (0..5000)
            .map(|_| {
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                (state >> 24) as u8
            })
            .collect();
        for (acquisition, flat) in Acquisition::ALL
            .into_iter()
            .map(|acquisition| (acquisition, false))
            .chain([(Acquisition::HiRes, true)])
        {
            for order in CIC_ORDERS {
                let whole = run_flat(acquisition, order, 20, flat, &raw);
                let dropped = match acquisition {
                    Acquisition::Sample => 0,
                    _ => order as usize - 1,
                } + if flat { 2 * FLAT_REACH } else { 0 };
                assert_eq!(whole.samples.len(), 250 - dropped);
                let mut pieces = Decimated::default();
                let mut decimator = Decimator::new(acquisition, order, 20, flat);
                let mut rest = &raw[..];
                let mut size = 1;
                while !rest.is_empty() {
                    let (piece, more) = rest.split_at(size.min(rest.len()));
                    decimator.push(piece.iter().copied(), &mut pieces);
                    rest = more;
                    size = size % 97 + 3;
                }
                assert_eq!(whole, pieces, "{acquisition:?} {order} {flat}");
            }
        }
    }

    #[test]
    fn step_is_where_it_is() {
        // A step in the samples of the device: where the trigger finds it
        // in the samples made of them is where it is.
        for (ratio, step_at) in [(50usize, 30_017usize), (200, 100_050), (4, 2_001)] {
            let raw: Vec<u8> = (0..ratio * 1200)
                .map(|i| if i < step_at { 100 } else { 180 })
                .collect();
            // Between the last low sample and the first high one.
            let truth = step_at as f32 - 0.5;
            for order in CIC_ORDERS {
                for flat in [false, true] {
                    let decimator = Decimator::new(Acquisition::HiRes, order, ratio, flat);
                    let out = run_flat(Acquisition::HiRes, order, ratio, flat, &raw);
                    let at = trigger::find(out.trigger(), 140.0, 5.0, Slope::Rising, 0, 0).unwrap();
                    let raw_at = decimator.raw_at(at);
                    // To a small part of a sample: the line between two
                    // samples is not quite the edge the filter makes.
                    assert!(
                        (raw_at - truth).abs() < 0.12 * ratio as f32,
                        "{ratio} {order} {flat}: {raw_at} {truth}"
                    );
                }

                // Peak detect: found in the filtered ones, put right for
                // the means, whose step is half way up where the edge is.
                let decimator = Decimator::new(Acquisition::PeakDetect, order, ratio, true);
                // Flat is of Hi-res alone.
                let out = run_flat(Acquisition::PeakDetect, order, ratio, true, &raw);
                assert_eq!(out.filtered.len(), out.samples.len());
                let found = trigger::find(out.trigger(), 140.0, 5.0, Slope::Rising, 0, 0).unwrap();
                let at = found - decimator.trigger_delay();
                assert!(
                    (decimator.raw_at(at) - truth).abs() < 0.12 * ratio as f32,
                    "{ratio} {order}: {} {truth}",
                    decimator.raw_at(at)
                );
                // And the band opens there: the one sample with both in it.
                let open = out
                    .least
                    .iter()
                    .zip(&out.most)
                    .position(|(least, most)| least != most);
                if let Some(open) = open {
                    assert!((open as f32 - at).abs() <= 0.5 + 0.12, "{open} {at}");
                }
            }
        }
    }

    /// A sine at `frequency`, a part of the rate of the samples, of 100
    /// steps, made into samples of Hi-res of `order`, `ratio` to one: the
    /// amplitude they have of it, of the 100. The steps of the ADC are
    /// made noise by a dither, or they would be in the fundamental.
    fn sine_through(order: u8, ratio: usize, flat: bool, frequency: f64) -> f64 {
        const SAMPLES: usize = 2000;
        let decimator = Decimator::new(Acquisition::HiRes, order, ratio, flat);
        let mut state = 1u32;
        let raw: Vec<u8> = (0..decimator.raw_for(SAMPLES))
            .map(|i| {
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                let dither = (state >> 8) as f64 / (1 << 24) as f64 - 0.5;
                let turn = std::f64::consts::TAU * frequency * i as f64 / ratio as f64;
                (128.0 + 100.0 * (turn + 0.3).sin() + dither).round() as u8
            })
            .collect();
        let samples = run_flat(Acquisition::HiRes, order, ratio, flat, &raw).samples;
        assert_eq!(samples.len(), SAMPLES);
        // Whole periods at every frequency asked.
        amplitude(&samples, frequency) / 100.0
    }

    #[test]
    fn flat_up_to_a_quarter() {
        let db = |ratio: f64| 20.0 * ratio.log10();
        for order in CIC_ORDERS {
            for ratio in [4, 50, 500] {
                for frequency in [0.02, 0.1, 0.2, 0.25, 0.3] {
                    // Without: as the filter is said to do, which is next to
                    // sinc to the order at a large ratio.
                    let without = sine_through(order, ratio, false, frequency);
                    let filter = cic_response(order, ratio, frequency / ratio as f64);
                    assert!(
                        (db(without) - db(filter)).abs() < 0.05,
                        "{order} {ratio} {frequency}: {without} {filter}"
                    );
                    assert_eq!(
                        response(Acquisition::HiRes, order, ratio, false, frequency),
                        filter
                    );
                    if ratio == 500 {
                        let sinc = (std::f64::consts::PI * frequency).sin()
                            / (std::f64::consts::PI * frequency);
                        let sinc = sinc.powi(order as i32);
                        assert!((db(without) - db(sinc)).abs() < 0.05, "{without} {sinc}");
                    }

                    // With: as `response` has it, and all of it up to a
                    // quarter of the rate.
                    let with = sine_through(order, ratio, true, frequency);
                    let told = response(Acquisition::HiRes, order, ratio, true, frequency);
                    assert!(
                        (db(with) - db(told)).abs() < 0.05,
                        "{order} {ratio} {frequency}: {with} {told}"
                    );
                    if frequency <= FLAT_FITTED {
                        assert!(
                            db(with).abs() < FLAT_DB,
                            "{order} {ratio} {frequency}: {with}"
                        );
                    }
                }
                // Beyond the flat part at 0.3, flat or not.
                let up_to = flat_up_to(Acquisition::HiRes, order, ratio, true);
                assert!(
                    (FLAT_FITTED..0.3).contains(&up_to),
                    "{order} {ratio}: {up_to}"
                );
                let without = flat_up_to(Acquisition::HiRes, order, ratio, false);
                assert!(without < 0.1, "{order} {ratio}: {without}");
            }
        }
        // The mean below the least for the filter is made flat as well.
        let up_to = flat_up_to(Acquisition::HiRes, 3, 2, true);
        assert!(up_to >= FLAT_FITTED, "{up_to}");
        // Nothing taken off: flat to half the rate.
        assert_eq!(flat_up_to(Acquisition::Sample, 3, 50, true), 0.5);
        assert_eq!(flat_up_to(Acquisition::HiRes, 3, 1, true), 0.5);
        // An order there is none of is the nearest there is, of the filter
        // and of what is told of it alike.
        for (asked, is) in [(0, 2), (9, 4)] {
            for flat in [false, true] {
                assert_eq!(
                    response(Acquisition::HiRes, asked, 50, flat, 0.2),
                    response(Acquisition::HiRes, is, 50, flat, 0.2)
                );
                let raw = vec![7u8; 5000];
                assert_eq!(
                    run_flat(Acquisition::HiRes, asked, 50, flat, &raw),
                    run_flat(Acquisition::HiRes, is, 50, flat, &raw)
                );
            }
        }
        // Peak detect has no Flat: of its mean, the filter of order one.
        assert_eq!(
            flat_up_to(Acquisition::PeakDetect, 3, 50, true),
            flat_up_to(Acquisition::PeakDetect, 3, 50, false)
        );
        assert!(flat_up_to(Acquisition::PeakDetect, 3, 50, true) < 0.1);
    }

    #[test]
    fn bits() {
        assert_eq!(hi_res_bits(1), 8.0);
        assert_eq!(hi_res_bits(4), 9.0);
        assert!((hi_res_bits(50) - 10.82).abs() < 0.01);
    }
}
