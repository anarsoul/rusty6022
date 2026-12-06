//! How often each trace is at each level of the screen, gathered over the
//! captures: which levels a signal has, and between which the trigger is
//! to be.

use crate::screen::Trace;
use crate::settings::V_DIVS;

/// Bins to the division. Fine enough for the steps of the ADC to fall in
/// bins of their own at every scale: there are some 25 of them to the
/// division.
const BINS_PER_DIV: f32 = 400.0;
const BINS: usize = (V_DIVS * BINS_PER_DIV) as usize;

/// The bars of a level are drawn at least this many points high.
const BAR_POINTS: f32 = 2.0;

/// The counts of one trace.
pub struct Counts {
    /// 1-based channel number, or that of the math trace.
    pub channel: usize,
    bins: Vec<u64>,
    total: u64,
    /// Of the values counted, in divisions from the centre: for the mean
    /// and the spread.
    sum: f64,
    sum_of_squares: f64,
}

/// A bar of the histogram: from and to, in divisions from the centre of
/// the screen, and how many samples are in it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Bar {
    pub from: f32,
    pub to: f32,
    pub count: u64,
}

#[derive(Default)]
pub struct Histogram {
    traces: Vec<Counts>,
    captures: u64,
}

impl Histogram {
    pub fn clear(&mut self) {
        self.traces.clear();
        self.captures = 0;
    }

    /// How many captures are in it.
    pub fn captures(&self) -> u64 {
        self.captures
    }

    pub fn traces(&self) -> &[Counts] {
        &self.traces
    }

    /// Counts the samples of a capture that are between `window`, in
    /// divisions from the left edge, and on the screen.
    pub fn add<'a>(&mut self, traces: impl Iterator<Item = &'a Trace>, window: [f32; 2]) {
        let [from, to] = window;
        for trace in traces {
            let at = match self.traces.iter().position(|c| c.channel == trace.channel) {
                Some(at) => at,
                None => {
                    self.traces.push(Counts {
                        channel: trace.channel,
                        bins: vec![0; BINS],
                        total: 0,
                        sum: 0.0,
                        sum_of_squares: 0.0,
                    });
                    self.traces.len() - 1
                }
            };
            let counts = &mut self.traces[at];
            for [x, y] in trace.samples() {
                if x < from || x > to {
                    continue;
                }
                let bin = ((y + V_DIVS / 2.0) * BINS_PER_DIV).round();
                if !(0.0..BINS as f32).contains(&bin) {
                    continue;
                }
                counts.bins[bin as usize] += 1;
                counts.total += 1;
                counts.sum += y as f64;
                counts.sum_of_squares += (y as f64).powi(2);
            }
        }
        self.captures += 1;
    }
}

impl Counts {
    /// How many samples were counted.
    #[cfg(test)]
    pub fn total(&self) -> u64 {
        self.total
    }

    /// The mean of what was counted, in divisions from the centre.
    pub fn mean(&self) -> Option<f32> {
        (self.total > 0).then(|| (self.sum / self.total as f64) as f32)
    }

    /// The standard deviation of what was counted, in divisions.
    pub fn spread(&self) -> Option<f32> {
        let mean = self.sum / self.total.max(1) as f64;
        (self.total > 0).then(|| {
            (self.sum_of_squares / self.total as f64 - mean * mean)
                .max(0.0)
                .sqrt() as f32
        })
    }

    /// The bars to draw at `points_per_div`. Samples are often of the steps
    /// of the ADC, a few points apart, with nothing between: a bar of a
    /// fixed height for each few points would have every other empty, a
    /// comb. Where the levels taken are that far apart, then, there is a
    /// bar for each, as high as the least distance of two; where they are
    /// closer, as `Hi-res` and the math trace make them, a bar for each
    /// `BAR_POINTS`.
    pub fn bars(&self, points_per_div: f32) -> Vec<Bar> {
        let taken: Vec<usize> = (0..BINS).filter(|&bin| self.bins[bin] > 0).collect();
        let div_of = |bin: f32| bin / BINS_PER_DIV - V_DIVS / 2.0;
        let bar_bins = BAR_POINTS / points_per_div.max(1e-3) * BINS_PER_DIV;
        let least = taken.windows(2).map(|pair| pair[1] - pair[0]).min();
        let height = match (taken.len(), least) {
            (0, _) => return Vec::new(),
            (1, _) => Some(bar_bins.max(1.0)),
            (_, Some(least)) if least as f32 >= bar_bins => Some(least as f32),
            _ => None,
        };
        if let Some(height) = height {
            return taken
                .into_iter()
                .map(|bin| Bar {
                    from: div_of(bin as f32 - height / 2.0),
                    to: div_of(bin as f32 + height / 2.0),
                    count: self.bins[bin],
                })
                .collect();
        }
        // So many that they are put together, `bar_bins` of them to a bar.
        let mut bars: Vec<Bar> = Vec::new();
        for bin in taken {
            let group = (bin as f32 / bar_bins).floor();
            let from = div_of(group * bar_bins);
            match bars.last_mut() {
                Some(bar) if bar.from == from => bar.count += self.bins[bin],
                _ => bars.push(Bar {
                    from,
                    to: div_of((group + 1.0) * bar_bins),
                    count: self.bins[bin],
                }),
            }
        }
        bars
    }
}

/// How long a bar is drawn, from 0 to 1 of the longest: by how many
/// samples there are in each division of its height, as bars are not all
/// of one height, or by the logarithm of that, `DECADES` of it shown.
pub fn length(bar: &Bar, longest: f32, log: bool) -> f32 {
    const DECADES: f32 = 5.0;
    let density = density(bar);
    if longest <= 0.0 || density <= 0.0 {
        return 0.0;
    }
    if log {
        (1.0 + (density / longest).log10() / DECADES).max(0.0)
    } else {
        density / longest
    }
}

/// Samples to the division of a bar's height.
pub fn density(bar: &Bar) -> f32 {
    bar.count as f32 / (bar.to - bar.from).max(1e-6)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trace(channel: usize, divs: Vec<f32>) -> Trace {
        Trace {
            channel,
            per_div: divs.len() as f32 / 10.0,
            divs,
            start_div: 0.0,
            curve: Vec::new(),
            curve_step: 1,
            whole: Vec::new(),
            band: Vec::new(),
        }
    }

    #[test]
    fn levels_of_the_adc() {
        // Two levels a fifth of a division apart, and one a long way off:
        // 2 points to the bar at 50 points to the division are 16 bins,
        // the steps 80.
        let divs = [0.0, 0.2, 0.2, 0.2, -2.0];
        let mut histogram = Histogram::default();
        histogram.add([trace(1, divs.repeat(20))].iter(), [0.0, 10.0]);
        let bars = histogram.traces()[0].bars(50.0);
        assert_eq!(bars.len(), 3);
        for bar in &bars {
            assert!((bar.to - bar.from - 0.2).abs() < 1e-4, "{bar:?}");
        }
        assert!((bars[0].from + 2.1).abs() < 1e-4, "{:?}", bars[0]);
        assert_eq!(
            bars.iter().map(|bar| bar.count).collect::<Vec<_>>(),
            [20, 20, 60]
        );
        assert_eq!(histogram.captures(), 1);
    }

    #[test]
    fn a_ramp_is_put_together() {
        // A level every 0.01 division from -2 to 2: 4 bins apart, closer
        // than the 16 of a bar.
        let divs: Vec<f32> = (0..400).map(|i| -2.0 + i as f32 * 0.01).collect();
        let mut histogram = Histogram::default();
        histogram.add([trace(1, divs)].iter(), [0.0, 10.0]);
        let bars = histogram.traces()[0].bars(50.0);
        assert_eq!(bars.len(), 100);
        assert_eq!(bars.iter().map(|bar| bar.count).sum::<u64>(), 400);
        assert!(bars.iter().all(|bar| bar.count == 4), "{bars:?}");
        assert!(
            bars.iter()
                .all(|bar| (bar.to - bar.from - 0.04).abs() < 1e-4)
        );
        // One alone is as high as a bar.
        let mut histogram = Histogram::default();
        histogram.add([trace(2, vec![1.0; 10])].iter(), [0.0, 10.0]);
        let bars = histogram.traces()[0].bars(50.0);
        assert_eq!(bars.len(), 1);
        assert!((bars[0].to - bars[0].from - 0.04).abs() < 1e-4);
        assert_eq!(histogram.traces()[0].channel, 2);
    }

    #[test]
    fn only_what_is_on_the_screen_and_in_the_window() {
        let mut histogram = Histogram::default();
        // Ten samples, one to the division, at 0 to 9 divisions from the
        // left; two of them above and below the screen.
        let mut divs = vec![1.0; 10];
        divs[3] = 4.5;
        divs[7] = -5.0;
        let trace = trace(1, divs);
        histogram.add([&trace].into_iter(), [0.0, 10.0]);
        assert_eq!(histogram.traces()[0].total(), 8);
        histogram.clear();
        assert_eq!(histogram.captures(), 0);
        histogram.add([&trace].into_iter(), [1.5, 5.0]);
        histogram.add([&trace].into_iter(), [1.5, 5.0]);
        // 2, 4 and 5, twice.
        assert_eq!(histogram.traces()[0].total(), 6);
        assert_eq!(histogram.captures(), 2);
    }

    #[test]
    fn mean_and_spread() {
        let mut histogram = Histogram::default();
        histogram.add([trace(1, vec![1.0, 3.0, 1.0, 3.0])].iter(), [0.0, 10.0]);
        let counts = &histogram.traces()[0];
        assert!((counts.mean().unwrap() - 2.0).abs() < 1e-6);
        assert!((counts.spread().unwrap() - 1.0).abs() < 1e-6);
        histogram.clear();
        histogram.add([trace(1, vec![9.0])].iter(), [0.0, 10.0]);
        assert_eq!(histogram.traces()[0].mean(), None);
    }

    #[test]
    fn lengths() {
        let bar = |count| Bar {
            from: 0.0,
            to: 0.5,
            count,
        };
        let longest = density(&bar(1000));
        assert_eq!(length(&bar(1000), longest, false), 1.0);
        assert!((length(&bar(100), longest, false) - 0.1).abs() < 1e-6);
        assert_eq!(length(&bar(1000), longest, true), 1.0);
        assert!((length(&bar(100), longest, true) - 0.8).abs() < 1e-6);
        assert_eq!(length(&bar(0), longest, true), 0.0);
        // Five decades below: nothing.
        assert_eq!(length(&bar(1), longest * 1000.0, true), 0.0);
    }
}
