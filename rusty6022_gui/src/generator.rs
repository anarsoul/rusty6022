//! A device made in the program: it is told what the real one is and gives
//! bytes of the ADC as the real one does, of signals made here, at the
//! rate it is set to. For trying the program without a device, and for a
//! signal whose harmonics are known.

use std::f64::consts::TAU;
use std::sync::LazyLock;
use std::thread;
use std::time::{Duration, Instant};

use rusty6022_lib::protocol;
use rusty6022_lib::{Calibration, Error, Scale};

mod pdm {
    include!("../assets/pdm/edges.rs");
}

/// The bits of a sound, as `assets/pdm/make.py` took them from the device.
static PDM_BITS: &[u8] = include_bytes!("../assets/pdm/bits.bin");

/// The input of the device lets through about 20 MHz: a single pole there.
const INPUT_POLE_SECS: f64 = 1.0 / (TAU * 20e6);

/// The square of the calibration output, in volts.
const CALIBRATION_VOLTS: f64 = 2.0;

/// The noise of the ADC of the device, in steps: what is left of the PDM
/// recorded, less what the steps make, 0.29 of one.
pub const ADC_NOISE: f32 = 0.28;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Waveform {
    Off,
    #[default]
    Sine,
    Square,
    /// That of the calibration output, at its frequency.
    Calibration,
    /// The sound recorded.
    Pdm,
}

impl Waveform {
    pub const ALL: [Self; 5] = [
        Self::Off,
        Self::Sine,
        Self::Square,
        Self::Calibration,
        Self::Pdm,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Sine => "Sine",
            Self::Square => "Square",
            Self::Calibration => "Calibration",
            Self::Pdm => "PDM",
        }
    }

    /// As it is remembered.
    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Sine => "sine",
            Self::Square => "square",
            Self::Calibration => "cal",
            Self::Pdm => "pdm",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|waveform| waveform.name() == name)
    }

    pub fn hint(self) -> &'static str {
        match self {
            Self::Off => "0 V.",
            Self::Sine => "With harmonics 2 and 3 if THD asks for them.",
            Self::Square => "With the edges of the input of the device, of about 20 MHz.",
            Self::Calibration => {
                "That of the calibration output, of 2 V, at the frequency of Test signal."
            }
            Self::Pdm => {
                "Half a second of a sound as PDM at 4 Mbit/s, recorded from the device at \
                 30 MS/s, over and over."
            }
        }
    }

    /// Whether frequency and amplitude are of it.
    pub fn shaped(self) -> bool {
        matches!(self, Self::Sine | Self::Square)
    }
}

/// What a channel of the virtual device gets.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Signal {
    pub waveform: Waveform,
    /// In Hz.
    pub frequency: f64,
    /// From the lowest to the highest, in volts.
    pub amplitude: f64,
    pub offset: f64,
    /// Of a sine: the harmonics 2 and 3, alike, that make a THD of so many
    /// percent.
    pub thd: f64,
    /// Of the ADC, in steps, RMS.
    pub noise: f32,
}

/// The frequencies a signal can have, in Hz: up to what the input lets
/// through.
pub const FREQUENCIES: std::ops::RangeInclusive<f64> = 0.01..=20e6;

impl Signal {
    /// As it is remembered: `sine 1000 1 0 0 0.28`, the waveform, the
    /// frequency, the amplitude, the offset, the THD and the noise.
    pub fn text(&self) -> String {
        format!(
            "{} {} {} {} {} {}",
            self.waveform.name(),
            self.frequency,
            self.amplitude,
            self.offset,
            self.thd,
            self.noise
        )
    }

    pub fn from_text(text: &str) -> Option<Self> {
        let mut words = text.split(' ');
        let waveform = Waveform::from_name(words.next()?)?;
        let mut number = || {
            words
                .next()?
                .parse::<f64>()
                .ok()
                .filter(|value| value.is_finite())
        };
        let signal = Self {
            waveform,
            frequency: number().filter(|hz| FREQUENCIES.contains(hz))?,
            amplitude: number().filter(|volts| (0.0..=100.0).contains(volts))?,
            offset: number().filter(|volts| volts.abs() <= 100.0)?,
            thd: number().filter(|percent| (0.0..=100.0).contains(percent))?,
            noise: number().filter(|steps| (0.0..=50.0).contains(steps))? as f32,
        };
        words.next().is_none().then_some(signal)
    }
}

/// A frequency as it is set, to a millionth: `440 Hz`, `2.5005 kHz`.
pub fn format_frequency(hz: f64) -> String {
    let (value, unit) = if hz >= 1e6 {
        (hz / 1e6, "MHz")
    } else if hz >= 1e3 {
        (hz / 1e3, "kHz")
    } else {
        (hz, "Hz")
    };
    let text = format!("{:.6}", value);
    let text = text.trim_end_matches('0').trim_end_matches('.');
    format!("{text} {unit}")
}

/// What is typed for one: `1000`, `1k`, `2.5 kHz`, `3 MHz`.
pub fn parse_frequency(text: &str) -> Option<f64> {
    let text = text.trim();
    let text = text
        .strip_suffix("Hz")
        .or_else(|| text.strip_suffix("hz"))
        .unwrap_or(text)
        .trim_end();
    let (number, factor) = if let Some(number) = text.strip_suffix(['k', 'K']) {
        (number, 1e3)
    } else if let Some(number) = text.strip_suffix('M') {
        (number, 1e6)
    } else {
        (text, 1.0)
    };
    let hz = number.trim().parse::<f64>().ok()? * factor;
    FREQUENCIES.contains(&hz).then_some(hz)
}

impl Default for Signal {
    fn default() -> Self {
        Self {
            waveform: Waveform::Sine,
            frequency: 1000.0,
            amplitude: 1.0,
            offset: 0.0,
            thd: 0.0,
            noise: ADC_NOISE,
        }
    }
}

/// The PDM: for each bit of the recording what a level in it is of, and
/// the levels there are.
struct Pdm {
    /// The two bits before each bit, itself and the one after, the first
    /// of them the highest: the edge before it and the two after are of
    /// these, and no other is near enough to be seen. Those at the ends
    /// have the bits of the other end: the recording goes round.
    around: Vec<u8>,
    /// Volts for each of the 16 there are of four bits, at each of
    /// `PDM_PLACES` in the bit.
    levels: Vec<f32>,
}

/// Places in a bit that have a level of their own, as a power of two: half
/// a nanosecond each, a quarter of a part of the tables of the edges. More
/// of them would not be in the cache with the rest that a sample needs.
const PDM_PLACE_BITS: u32 = 8;
const PDM_PLACES: usize = 1 << PDM_PLACE_BITS;

static PDM: LazyLock<Pdm> = LazyLock::new(|| {
    let bits: Vec<bool> = PDM_BITS
        .iter()
        .flat_map(|byte| (0..8).rev().map(move |bit| byte >> bit & 1 == 1))
        .collect();
    let len = bits.len() as i64;
    Pdm {
        around: (0..len)
            .map(|at| {
                (-2..=1).fold(0, |around, of| {
                    around << 1 | bits[(at + of).rem_euclid(len) as usize] as u8
                })
            })
            .collect(),
        // In the middle of each place.
        levels: (0..16)
            .flat_map(|around| {
                (0..PDM_PLACES)
                    .map(move |place| pdm_level(around, (place as f64 + 0.5) / PDM_PLACES as f64))
            })
            .collect(),
    }
});

/// Volts `into` a bit, 0 to 1 of it, with the bits `around` it as `Pdm`
/// has them.
fn pdm_level(around: u8, into: f64) -> f32 {
    // The bit so many after the one this is in.
    let bit = |after: i32| around >> (1 - after) & 1 == 1;
    let mut level = bit(0) as u8 as f32;
    // Each edge near enough to be seen in its table: they start
    // `EDGE_BEFORE` samples before it and are a little over two bits.
    let parts = pdm::EDGE_PARTS as f64;
    for edge in -1..=1 {
        let (before, after) = (bit(edge - 1), bit(edge));
        if before == after {
            continue;
        }
        let samples = (into - edge as f64) * pdm::BIT_SAMPLES;
        let index = (samples + pdm::EDGE_BEFORE as f64) * parts;
        if index < 0.0 || index >= pdm::RISING.len() as f64 {
            continue;
        }
        if after {
            level += pdm::RISING[index as usize];
        } else {
            level -= pdm::FALLING[index as usize];
        }
    }
    pdm::LOW + (pdm::HIGH - pdm::LOW) * level
}

/// Where in the recording a sample is, and how far from it the next: in
/// bits, the lower half of the number the part of one.
struct PdmPlace {
    at: u64,
    step: u64,
}

impl Pdm {
    /// Bits a second.
    fn rate() -> f64 {
        30e6 / pdm::BIT_SAMPLES
    }

    #[cfg(test)]
    fn bit(&self, at: i64) -> bool {
        self.around[at.rem_euclid(self.around.len() as i64) as usize] >> 1 & 1 == 1
    }

    /// The bit a time in seconds is in and how far into it: the bits over
    /// and over.
    fn position(&self, secs: f64) -> f64 {
        (secs * Self::rate()).rem_euclid(self.around.len() as f64)
    }

    /// Volts at a time in seconds.
    fn volts(&self, secs: f64) -> f64 {
        let position = self.position(secs);
        // The last bit, should the rounding have made it the one after.
        let at = (position as usize).min(self.around.len() - 1);
        pdm_level(self.around[at], position - at as f64) as f64
    }

    /// For the samples from a time on, at a rate. With the device at
    /// 30 MS/s whatever the time base a sample has 33 ns: where each is in
    /// the recording is not found of its time, a division and more, but
    /// counted from the first. What the step is off by adds up to nothing
    /// that matters over a piece that is read.
    fn place(&self, secs: f64, rate: f64) -> PdmPlace {
        let whole = (1u64 << 32) as f64;
        PdmPlace {
            at: (self.position(secs) * whole) as u64,
            step: (Self::rate() / rate * whole) as u64,
        }
    }

    /// Volts of the sample at a place, which is then that of the next:
    /// what `volts` gives, but for the middle of the place in the bit.
    #[inline]
    fn next(&self, place: &mut PdmPlace) -> f32 {
        let len = self.around.len();
        let mut bit = (place.at >> 32) as usize;
        while bit >= len {
            place.at -= (len as u64) << 32;
            bit -= len;
        }
        let into = (place.at >> (32 - PDM_PLACE_BITS)) as usize & (PDM_PLACES - 1);
        place.at += place.step;
        self.levels[(self.around[bit] as usize) << PDM_PLACE_BITS | into]
    }
}

/// A square through the pole of the input, between `low` and `high`, high
/// first: where it is at `secs`, settled to the edges as they come.
fn square(secs: f64, frequency: f64, low: f64, high: f64) -> f64 {
    let half = 0.5 / frequency;
    let into = (secs * frequency).rem_euclid(1.0) / frequency;
    let (from, to, since) = if into < half {
        (low, high, into)
    } else {
        (high, low, into - half)
    };
    // Where a half starts is where the one before left off, as far from the
    // middle as the end of this one: of a fast square, less than `from`.
    let middle = (low + high) / 2.0;
    let start = middle + (from - middle) * (half / 2.0 / INPUT_POLE_SECS).tanh();
    to + (start - to) * (-since / INPUT_POLE_SECS).exp()
}

impl Signal {
    /// Volts at a time in seconds; `cal_frequency` is that of the
    /// calibration output.
    pub fn volts(&self, secs: f64, cal_frequency: f64) -> f64 {
        let half = self.amplitude / 2.0;
        match self.waveform {
            Waveform::Off => 0.0,
            Waveform::Sine => {
                let turn = TAU * self.frequency * secs;
                let mut volts = turn.sin();
                if self.thd > 0.0 {
                    let harmonic = self.thd / 100.0 / 2f64.sqrt();
                    volts += harmonic * ((2.0 * turn).sin() + (3.0 * turn).sin());
                }
                self.offset + half * volts
            }
            Waveform::Square => {
                square(secs, self.frequency, self.offset - half, self.offset + half)
            }
            Waveform::Calibration => square(secs, cal_frequency, 0.0, CALIBRATION_VOLTS),
            Waveform::Pdm => PDM.volts(secs),
        }
    }

    /// What there is of it at 0 Hz, which AC coupling keeps out.
    fn dc(&self) -> f64 {
        match self.waveform {
            Waveform::Off => 0.0,
            Waveform::Sine | Waveform::Square => self.offset,
            Waveform::Calibration => CALIBRATION_VOLTS / 2.0,
            Waveform::Pdm => ((pdm::LOW + pdm::HIGH) / 2.0) as f64,
        }
    }
}

/// Noise of a normal distribution, of xorshift and Box-Muller: nothing in
/// it needs to be better.
///
/// A logarithm, a root and a cosine for each sample took as long as the
/// rest of a sample: values of it made once are taken at random instead.
struct Noise {
    state: u64,
}

/// How many values of the noise there are to take from.
const NORMALS: usize = 1 << 16;

static NORMAL: LazyLock<Vec<f32>> = LazyLock::new(|| {
    let mut noise = Noise {
        state: 0x2545_f491_4f6c_dd1d,
    };
    (0..NORMALS)
        .map(|_| {
            let (a, b) = (noise.uniform(), noise.uniform());
            ((-2.0 * a.ln()).sqrt() * (TAU * b).cos()) as f32
        })
        .collect()
});

impl Noise {
    fn next(&mut self) -> u64 {
        self.state ^= self.state << 13;
        self.state ^= self.state >> 7;
        self.state ^= self.state << 17;
        self.state
    }

    fn uniform(&mut self) -> f64 {
        ((self.next() >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    }

    fn normal(&mut self) -> f32 {
        NORMAL[(self.next() >> 48) as usize % NORMALS]
    }
}

/// The virtual device.
pub struct Generator {
    scales: [Scale; 2],
    channels: usize,
    rate: u32,
    dc: [bool; 2],
    cal_frequency: u32,
    signals: [Signal; 2],
    calibration: Calibration,
    /// Its time starts with it: a block starts where it is then.
    epoch: Instant,
    /// When it was started, and where its time was then, if it was.
    started: Option<(Instant, f64)>,
    /// Bytes given since the start.
    given: u64,
    noise: Noise,
}

impl Generator {
    pub fn new(signals: [Signal; 2]) -> Self {
        Self {
            scales: [Scale::V1; 2],
            channels: 2,
            rate: 1_000_000,
            dc: [true; 2],
            cal_frequency: 1000,
            signals,
            calibration: Calibration::default(),
            epoch: Instant::now(),
            started: None,
            given: 0,
            noise: Noise {
                state: 0x9e37_79b9_7f4a_7c15,
            },
        }
    }

    pub fn calibration(&self) -> &Calibration {
        &self.calibration
    }

    pub fn set_signals(&mut self, signals: [Signal; 2]) {
        self.signals = signals;
    }

    pub fn set_scale(&mut self, channel: usize, scale: Scale) -> Result<(), Error> {
        self.scales[channel] = scale;
        self.started = None;
        Ok(())
    }

    pub fn set_channels(&mut self, channels: u8) -> Result<(), Error> {
        self.channels = channels as usize;
        self.started = None;
        Ok(())
    }

    pub fn set_sample_rate(&mut self, id: u8) -> Result<(), Error> {
        // The real one fails as well with a byte it does not know.
        self.rate = protocol::rate_of(id).ok_or(Error::Timeout)?;
        self.started = None;
        Ok(())
    }

    pub fn set_coupling(&mut self, ch1_dc: bool, ch2_dc: bool) -> Result<(), Error> {
        self.dc = [ch1_dc, ch2_dc];
        self.started = None;
        Ok(())
    }

    pub fn set_cal_frequency(&mut self, hz: u32) -> Result<u32, Error> {
        let (_, set) = protocol::cal_frequency_byte(hz).ok_or(Error::CalFrequency(hz))?;
        self.cal_frequency = set;
        self.started = None;
        Ok(set)
    }

    pub fn start(&mut self) -> Result<(), Error> {
        self.started = Some((Instant::now(), self.epoch.elapsed().as_secs_f64()));
        self.given = 0;
        Ok(())
    }

    pub fn stop(&mut self) -> Result<(), Error> {
        self.started = None;
        Ok(())
    }

    /// As that of the device: the bytes of the channels in turn, once they
    /// would have been sampled. Without a start there are none.
    pub fn read(&mut self, samples: &mut [u8], timeout: Duration) -> Result<usize, Error> {
        let Some((since, time)) = self.started else {
            return Err(Error::Timeout);
        };
        let per_second = self.rate as f64 * self.channels as f64;
        let due = since
            + Duration::from_secs_f64((self.given + samples.len() as u64) as f64 / per_second);
        let deadline = Instant::now() + timeout;
        // Made while they would be sampled, not after.
        self.fill(time, samples);
        thread::sleep(due.min(deadline).saturating_duration_since(Instant::now()));
        Ok(samples.len())
    }

    /// The bytes after those given, of a start at `time`.
    pub(crate) fn fill(&mut self, time: f64, samples: &mut [u8]) {
        let channels = self.channels as u64;
        let rate = self.rate as f64;
        let high_speed = protocol::high_speed(self.rate);
        for at in 0..self.channels {
            // The first byte of this channel, and which sample of it it is.
            let first = (channels - (self.given + channels - at as u64) % channels) % channels;
            let sample = (self.given + first) / channels;
            let signal = self.signals[at];
            let scale = self.scales[at];
            let zero = self.calibration.offset(scale, at, high_speed) as f64;
            let steps_per_volt =
                scale.steps_per_volt() as f64 / self.calibration.gain(scale, at) as f64;
            let dc = if self.dc[at] { 0.0 } else { signal.dc() };
            let cal_frequency = self.cal_frequency as f64;
            let bytes = samples
                .iter_mut()
                .skip(first as usize)
                .step_by(self.channels);
            if signal.waveform == Waveform::Pdm {
                let pdm = &*PDM;
                let mut place = pdm.place(time + sample as f64 / rate, rate);
                let zero = (zero - dc * steps_per_volt) as f32;
                let steps_per_volt = steps_per_volt as f32;
                for byte in bytes {
                    let steps = zero
                        + pdm.next(&mut place) * steps_per_volt
                        + signal.noise * self.noise.normal();
                    *byte = (steps.clamp(0.0, 255.0) + 0.5) as u8;
                }
                continue;
            }
            for (count, byte) in bytes.enumerate() {
                let secs = time + (sample + count as u64) as f64 / rate;
                let volts = signal.volts(secs, cal_frequency) - dc;
                let steps =
                    zero + volts * steps_per_volt + (signal.noise * self.noise.normal()) as f64;
                // Rounded: `round` is a call.
                *byte = (steps.clamp(0.0, 255.0) + 0.5) as u8;
            }
        }
        self.given += samples.len() as u64;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn generator(signal: Signal, rate_id: u8) -> Generator {
        let mut generator = Generator::new([signal, Signal::default()]);
        generator.set_channels(1).unwrap();
        generator.set_sample_rate(rate_id).unwrap();
        generator
    }

    #[test]
    fn frequencies() {
        assert_eq!(format_frequency(440.0), "440 Hz");
        assert_eq!(format_frequency(1000.0), "1 kHz");
        assert_eq!(format_frequency(2500.5), "2.5005 kHz");
        assert_eq!(format_frequency(3e6), "3 MHz");
        assert_eq!(format_frequency(0.5), "0.5 Hz");
        for (text, hz) in [
            ("1000", 1000.0),
            ("1k", 1000.0),
            ("2.5 kHz", 2500.0),
            ("3 MHz", 3e6),
            (" 440 Hz ", 440.0),
        ] {
            assert_eq!(parse_frequency(text), Some(hz), "{text}");
        }
        assert_eq!(parse_frequency("50 MHz"), None);
        assert_eq!(parse_frequency("fast"), None);
        assert_eq!(parse_frequency(&format_frequency(2500.5)), Some(2500.5));
    }

    #[test]
    fn remembered() {
        let signal = Signal {
            waveform: Waveform::Square,
            frequency: 2500.5,
            amplitude: 0.25,
            offset: -1.5,
            thd: 3.0,
            noise: 1.5,
        };
        assert_eq!(Signal::from_text(&signal.text()), Some(signal));
        assert_eq!(
            Signal::from_text(&Signal::default().text()),
            Some(Signal::default())
        );
        for bad in [
            "",
            "saw 1000 1 0 0 0.28",
            "sine 0 1 0 0 0.28",
            "sine 1000 1 0 0",
            "sine 1000 1 0 0 0.28 7",
            "sine 1000 nan 0 0 0.28",
        ] {
            assert_eq!(Signal::from_text(bad), None, "{bad}");
        }
    }

    #[test]
    fn sine_in_steps() {
        // 1 V at the top at 1 V/div is 24.75 steps over 128; 10 kHz at
        // 1 MS/s is 100 samples to a period.
        let signal = Signal {
            amplitude: 2.0,
            frequency: 10_000.0,
            noise: 0.0,
            ..Signal::default()
        };
        let mut generator = generator(signal, 1);
        generator.set_scale(0, Scale::V1).unwrap();
        let mut bytes = [0; 1000];
        generator.start().unwrap();
        generator.fill(0.0, &mut bytes);
        assert_eq!(bytes[0], 128);
        assert_eq!(bytes[25], 153);
        assert_eq!(bytes[75], 103);
        assert_eq!(bytes[100], 128);
        assert_eq!(*bytes.iter().max().unwrap(), 153);
    }

    #[test]
    fn clipped_and_ac() {
        let signal = Signal {
            amplitude: 0.0,
            offset: 10.0,
            noise: 0.0,
            ..Signal::default()
        };
        let mut generator = generator(signal, 1);
        let mut bytes = [0; 4];
        generator.start().unwrap();
        generator.fill(0.0, &mut bytes);
        assert_eq!(bytes, [255; 4]);
        generator.set_coupling(false, true).unwrap();
        generator.start().unwrap();
        generator.fill(0.0, &mut bytes);
        assert_eq!(bytes, [128; 4]);
    }

    #[test]
    fn channels_in_turn() {
        let mut generator = Generator::new([
            Signal {
                waveform: Waveform::Off,
                noise: 0.0,
                ..Signal::default()
            },
            Signal {
                amplitude: 0.0,
                offset: 1.0,
                noise: 0.0,
                ..Signal::default()
            },
        ]);
        generator.set_channels(2).unwrap();
        let mut bytes = [0; 5];
        generator.start().unwrap();
        generator.fill(0.0, &mut bytes);
        assert_eq!(bytes, [128, 153, 128, 153, 128]);
        // The next read goes on with the second channel.
        let mut more = [0; 1];
        generator.fill(0.0, &mut more);
        assert_eq!(more, [153]);
    }

    #[test]
    fn time_goes_on() {
        let signal = Signal {
            noise: 0.0,
            ..Signal::default()
        };
        // 1 kHz at 20 kS/s: 20 samples to a period, so a read of 20 bytes
        // takes a millisecond; the next goes on where it ended.
        let mut generator = generator(signal, 102);
        generator.start().unwrap();
        let mut first = [0; 25];
        let since = Instant::now();
        generator.read(&mut first, Duration::from_secs(1)).unwrap();
        assert!(since.elapsed() >= Duration::from_micros(1250));
        let mut next = [0; 5];
        generator.read(&mut next, Duration::from_secs(1)).unwrap();
        assert_eq!(next, first[5..10]);
        // Not started, nothing comes.
        generator.stop().unwrap();
        assert!(generator.read(&mut next, Duration::ZERO).is_err());
    }

    #[test]
    fn square_through_the_pole() {
        // Low long enough to have settled, then a rising edge at 0.
        let frequency = 1000.0;
        let at = |secs: f64| square(secs, frequency, 0.0, 2.0);
        assert!((at(-1e-6) - 0.0).abs() < 1e-9);
        assert!((at(0.0) - 0.0).abs() < 1e-9);
        // One time constant on: 1 - 1/e of the way.
        assert!((at(INPUT_POLE_SECS) - 2.0 * (1.0 - (-1f64).exp())).abs() < 1e-6);
        assert!((at(1e-6) - 2.0).abs() < 1e-9);
        // So fast that it never settles: it goes as far either way.
        let fast = |secs: f64| square(secs, 50e6, -1.0, 1.0);
        let low = fast(0.0);
        let high = fast(10e-9);
        assert!(low > -1.0 && high < 1.0);
        assert!((low + high).abs() < 1e-9);
    }

    #[test]
    fn pdm_levels() {
        // Long runs of the same bit are at the levels; the mean of the
        // sound is near the middle.
        let pdm = &*PDM;
        let count = 100_000;
        let mut sum = 0.0;
        for i in 0..count {
            let volts = pdm.volts(i as f64 / 30e6);
            assert!((-0.1..0.6).contains(&volts), "{volts}");
            sum += volts;
        }
        let middle = ((pdm::LOW + pdm::HIGH) / 2.0) as f64;
        assert!((sum / count as f64 - middle).abs() < 0.03);
        let run = (2..pdm.around.len() as i64)
            .find(|&at| (at - 2..at + 3).all(|bit| pdm.bit(bit)))
            .unwrap();
        let secs = (run as f64 + 0.5) / Pdm::rate();
        assert!((pdm.volts(secs) - pdm::HIGH as f64).abs() < 0.01);
    }

    #[test]
    fn pdm_is_the_recording() {
        // At 30 MS/s each bit is 7.5 samples: sampled in the middle of
        // each, the levels tell the bits.
        let pdm = &*PDM;
        let middle = ((pdm::LOW + pdm::HIGH) / 2.0) as f64;
        for at in 0..10_000 {
            let secs = (at as f64 + 0.5) / Pdm::rate();
            assert_eq!(pdm.volts(secs) > middle, pdm.bit(at), "bit {at}");
        }
    }
    #[test]
    fn pdm_counted_is_the_pdm() {
        // The bytes of the PDM, where each is counted from the one
        // before, against the level at the time of each: a place in a bit
        // is finer than a part of an edge, which is 0.08 of the step
        // between the levels where it is steepest, so that is how far
        // apart the two may be, and mostly they are not. Fast and slow,
        // and over the end of the recording.
        let signal = Signal {
            waveform: Waveform::Pdm,
            noise: 0.0,
            ..Signal::default()
        };
        let scale = Scale::Mv200;
        let per_volt = scale.steps_per_volt() as f64;
        let most = 0.1 * (pdm::HIGH - pdm::LOW) as f64 * per_volt + 0.5;
        let end = PDM.around.len() as f64 / Pdm::rate();
        for (rate_id, rate) in [(30, 30e6), (102, 20e3)] {
            let mut generator = generator(signal, rate_id);
            generator.set_scale(0, scale).unwrap();
            let zero = generator.calibration.offset(scale, 0, rate_id == 30) as f64;
            let gain = generator.calibration.gain(scale, 0) as f64;
            // Three rounds and all but the last samples of a fourth.
            let time = 4.0 * end - 2000.0 / rate;
            let mut bytes = vec![0; 3000];
            generator.fill(time, &mut bytes[..1000]);
            generator.fill(time, &mut bytes[1000..]);
            let mut sum = 0.0;
            for (i, byte) in bytes.iter().enumerate() {
                let volts = signal.volts(time + i as f64 / rate, 0.0);
                let off = (*byte as f64 - (zero + volts * per_volt / gain)).abs();
                assert!(off <= most, "{rate} Sa/s, sample {i}: off by {off}");
                sum += off;
            }
            let mean = sum / bytes.len() as f64;
            assert!(mean < 0.5, "{rate} Sa/s: off by {mean} in the mean");
        }
    }
}
