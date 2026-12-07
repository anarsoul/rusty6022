//! The numbers of the protocol (section 4) and what follows from them.

/// Vendor requests of the firmware.
pub const SET_GAIN_CH1: u8 = 0xe0;
pub const SET_GAIN_CH2: u8 = 0xe1;
pub const SET_SAMPLE_RATE: u8 = 0xe2;
pub const START_STOP: u8 = 0xe3;
pub const SET_CHANNELS: u8 = 0xe4;
pub const SET_COUPLING: u8 = 0xe5;
pub const SET_CAL_FREQUENCY: u8 = 0xe6;
pub const EEPROM: u8 = 0xa2;
/// Of the FX2 itself, not of the firmware: writes its RAM.
pub const FIRMWARE_LOAD: u8 = 0xa0;
/// The register that holds the 8051 in reset.
pub const CPUCS: u16 = 0xe600;

/// The bulk endpoint the samples come from.
pub const ENDPOINT: u8 = 0x86;

/// The bytes of a packet of that endpoint, at high speed: what the device
/// sends comes in these.
pub const PACKET_BYTES: usize = 512;

/// What a sample is at 0 V, without calibration.
pub const ZERO: f32 = 128.0;

/// Volts per division. The device has four gains only: the eight steps are
/// those the calibration has an entry each for, in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Scale {
    Mv20,
    Mv50,
    Mv100,
    Mv200,
    Mv500,
    V1,
    V2,
    V5,
}

impl Scale {
    pub const ALL: [Scale; 8] = [
        Scale::Mv20,
        Scale::Mv50,
        Scale::Mv100,
        Scale::Mv200,
        Scale::Mv500,
        Scale::V1,
        Scale::V2,
        Scale::V5,
    ];

    /// The index into the calibration.
    pub fn index(self) -> usize {
        self as usize
    }

    /// Volts per division, at the input.
    pub fn volts(self) -> f32 {
        match self {
            Scale::Mv20 => 0.02,
            Scale::Mv50 => 0.05,
            Scale::Mv100 => 0.1,
            Scale::Mv200 => 0.2,
            Scale::Mv500 => 0.5,
            Scale::V1 => 1.0,
            Scale::V2 => 2.0,
            Scale::V5 => 5.0,
        }
    }

    /// The gain to set the device to: the byte it is told.
    pub fn gain(self) -> u8 {
        match self {
            Scale::Mv20 | Scale::Mv50 | Scale::Mv100 => 10,
            Scale::Mv200 => 5,
            Scale::Mv500 => 2,
            Scale::V1 | Scale::V2 | Scale::V5 => 1,
        }
    }

    /// Steps of the ADC for a volt at the input, with what is known of the
    /// errors of the front end in them (section 5.4).
    pub fn steps_per_volt(self) -> f32 {
        match self.gain() {
            10 => 250.0,
            5 => 126.25,
            2 => 49.5,
            _ => 24.75,
        }
    }

    /// The most the input can be before the ADC clips, in volts either way.
    pub fn range(self) -> f32 {
        ZERO / self.steps_per_volt()
    }
}

/// Samples per second of each channel that the firmware can be set to, with
/// the byte that says so. Not a formula: 103, 106, 113 and 164 are not what
/// the others make believe.
pub const RATES: [(u8, u32); 25] = [
    (102, 20_000),
    (103, 32_000),
    (104, 40_000),
    (105, 50_000),
    (106, 64_000),
    (110, 100_000),
    (113, 128_000),
    (120, 200_000),
    (140, 400_000),
    (150, 500_000),
    (164, 640_000),
    (1, 1_000_000),
    (2, 2_000_000),
    (3, 3_000_000),
    (4, 4_000_000),
    (5, 5_000_000),
    (6, 6_000_000),
    (8, 8_000_000),
    (10, 10_000_000),
    (12, 12_000_000),
    (15, 15_000_000),
    (16, 16_000_000),
    (24, 24_000_000),
    (30, 30_000_000),
    (48, 48_000_000),
];

/// The rate a byte stands for.
pub fn rate_of(id: u8) -> Option<u32> {
    RATES
        .iter()
        .find(|(known, _)| *known == id)
        .map(|(_, rate)| *rate)
}

/// A rate as the user has it: the device samples `oversampling` times as
/// fast, and each sample is made of so many of the device. That is how
/// rates below 20 kS/s are had at all, and it is worth bits of resolution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sampling {
    /// Samples per second of each channel, after averaging.
    pub rate: u32,
    /// What the device is told.
    pub id: u8,
    pub oversampling: u32,
}

impl Sampling {
    /// Samples per second of each channel that the device takes.
    pub fn raw_rate(&self) -> u32 {
        self.rate * self.oversampling
    }

    /// The calibration has offsets of their own for the fastest rates: of
    /// the device, whatever is made of its samples.
    pub fn high_speed(&self) -> bool {
        high_speed(self.raw_rate())
    }

    /// The same rate made of the most samples of the device there can be:
    /// the fastest rate of the device, `fastest` at most, that is this one
    /// by a whole number, [`OVERSAMPLING_MOST`] at most, and at which
    /// `secs` are no more than `most` samples of the device. As it is
    /// where there is none. `fastest` is what USB takes with the channels
    /// there are, [`fastest_rate`], or less where less is wanted.
    ///
    /// The device has no filter before its ADC: what the signal has above
    /// half the rate of the ADC shows as something slower, and no filter
    /// after it takes that out again. The faster the ADC, the less there
    /// is of it. What is next to a multiple of the rate of the ADC is in
    /// what is made of its samples: for a stream of bits, whose noise is
    /// least next to the multiples of its own rate, a rate that is one of
    /// those is better than the fastest.
    pub fn oversampled(self, secs: f64, most: u64, fastest: u32) -> Self {
        RATES
            .iter()
            .rev()
            .find(|(_, raw)| {
                *raw <= fastest
                    && raw.is_multiple_of(self.rate)
                    && raw / self.rate <= OVERSAMPLING_MOST
                    && *raw as f64 * secs <= most as f64
            })
            .filter(|(_, raw)| *raw > self.raw_rate())
            .map_or(self, |(id, raw)| Self {
                rate: self.rate,
                id: *id,
                oversampling: raw / self.rate,
            })
    }
}

/// The most samples of the device that are made into one. The sums of the
/// filter of `decimate` have 64 bits, and need the eight of a sample and,
/// with its highest order of 4, four times those of this: 58.2.
pub const OVERSAMPLING_MOST: u32 = 6000;

/// Whether the offsets of the calibration for the fastest rates are those
/// of samples the device takes at `rate`, of each channel in a second
/// (section 6).
pub fn high_speed(rate: u32) -> bool {
    rate >= 30_000_000
}

const fn sampling(rate: u32, id: u8, oversampling: u32) -> Sampling {
    Sampling {
        rate,
        id,
        oversampling,
    }
}

/// The rates in use, slowest first: those of OpenHantek (section 5.3),
/// without 48 MS/s, which USB never keeps up with.
pub const SAMPLINGS: [Sampling; 20] = [
    sampling(100, 102, 200),
    sampling(200, 104, 200),
    sampling(500, 110, 200),
    sampling(1_000, 120, 200),
    sampling(2_000, 140, 200),
    sampling(5_000, 1, 200),
    sampling(10_000, 1, 100),
    sampling(20_000, 2, 100),
    sampling(50_000, 5, 100),
    sampling(100_000, 10, 100),
    sampling(200_000, 10, 50),
    sampling(500_000, 10, 20),
    sampling(1_000_000, 10, 10),
    sampling(2_000_000, 10, 5),
    sampling(5_000_000, 10, 2),
    sampling(10_000_000, 10, 1),
    sampling(12_000_000, 12, 1),
    sampling(15_000_000, 15, 1),
    sampling(24_000_000, 24, 1),
    sampling(30_000_000, 30, 1),
];

/// The fastest that gets through USB without gaps: there is no telling when
/// it does not, the samples are just not there.
pub fn fastest_rate(channels: u8) -> u32 {
    if channels >= 2 {
        15_000_000
    } else {
        30_000_000
    }
}

/// The fastest rate at which `secs` are no more than `most` samples.
pub fn sampling_for(secs: f64, most: u32, channels: u8) -> Sampling {
    let fastest = fastest_rate(channels);
    SAMPLINGS
        .iter()
        .rev()
        .find(|sampling| sampling.rate <= fastest && sampling.rate as f64 * secs <= most as f64)
        .copied()
        .unwrap_or(SAMPLINGS[0])
}

/// Bytes of all channels together that are of no use after a start. The
/// ADC has not settled in them, and what comes after the first 2048 bytes,
/// four packets, is not next to them: in most blocks samples are missing
/// there, in some after the fifth packet too, seldom after the sixth. It
/// is in bytes and not in samples: with one channel 2048 samples are not
/// enough.
pub const SETTLE_BYTES: usize = 4096;

/// How many samples of each channel of `channels` are to be asked for to
/// have `net` good ones at the end, after [`SETTLE_BYTES`]. A multiple of
/// 1024, for the transfer to end with a full packet.
pub fn gross_samples(net: usize, channels: usize) -> usize {
    (net + SETTLE_BYTES.div_ceil(channels.max(1))).div_ceil(1024) * 1024
}

/// The frequencies of the square on the calibration output that are offered,
/// in Hz. The device makes them as 2 MHz by a whole number.
pub const CAL_FREQUENCIES: [u32; 38] = [
    32, 40, 50, 60, 80, 100, 120, 160, 200, 250, 300, 400, 440, 500, 600, 660, 800, 1_000, 1_200,
    1_600, 2_000, 2_500, 3_000, 4_000, 5_000, 6_000, 8_000, 10_000, 12_000, 16_000, 20_000, 25_000,
    30_000, 40_000, 50_000, 60_000, 80_000, 100_000,
];

/// The byte that sets the calibration output to a frequency, of 32 Hz to
/// 100 kHz, and the frequency it then has (section 4.3).
pub fn cal_frequency_byte(hz: u32) -> Option<(u8, u32)> {
    match hz {
        32..1000 => {
            let tens = ((hz + 5) / 10).max(3);
            // 100 Hz has a byte of its own.
            let byte = if tens == 10 { 0 } else { 100 + tens };
            Some((byte as u8, if tens == 3 { 32 } else { tens * 10 }))
        }
        1000..=5500 if !hz.is_multiple_of(1000) => {
            let hundreds = (hz + 50) / 100;
            Some(((200 + hundreds) as u8, hundreds * 100))
        }
        1000..=100_000 => {
            let thousands = (hz + 500) / 1000;
            Some((thousands as u8, thousands * 1000))
        }
        _ => None,
    }
}

/// The byte that sets the coupling of both channels: a bit for each that is
/// DC. Only a device with the modification of section 8 does anything on it.
pub fn coupling_byte(ch1_dc: bool, ch2_dc: bool) -> u8 {
    (ch1_dc as u8) | (ch2_dc as u8) << 4
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales() {
        for (index, scale) in Scale::ALL.iter().enumerate() {
            assert_eq!(scale.index(), index);
        }
        assert_eq!(Scale::Mv100.gain(), 10);
        assert_eq!(Scale::Mv200.gain(), 5);
        assert_eq!(Scale::Mv500.gain(), 2);
        assert_eq!(Scale::V5.gain(), 1);
        // Four divisions either way are within the range at the scales that
        // are not zoomed.
        assert!(Scale::Mv100.range() > 0.4);
        assert!(Scale::V1.range() > 4.0);
    }

    #[test]
    fn samplings() {
        for pair in SAMPLINGS.windows(2) {
            assert!(pair[0].rate < pair[1].rate);
        }
        for sampling in SAMPLINGS {
            assert_eq!(rate_of(sampling.id), Some(sampling.raw_rate()));
        }
        assert_eq!(rate_of(7), None);
    }

    #[test]
    fn sampling_for_screen() {
        // 1 ms per division, ten of them.
        assert_eq!(sampling_for(10e-3, 10_000, 2).rate, 1_000_000);
        // No faster than USB lets through.
        assert_eq!(sampling_for(1e-6, 10_000, 2).rate, 15_000_000);
        assert_eq!(sampling_for(1e-6, 10_000, 1).rate, 30_000_000);
        // Nor slower than there is.
        assert_eq!(sampling_for(1000.0, 10_000, 1).rate, 100);
        assert_eq!(sampling_for(1.0, 10_000, 1).rate, 10_000);
    }

    #[test]
    fn oversampled() {
        let of = |rate: u32| *SAMPLINGS.iter().find(|s| s.rate == rate).unwrap();
        let all = u64::MAX;
        // As fast as USB takes it.
        let fast = of(500_000).oversampled(0.04, all, fastest_rate(1));
        assert_eq!(
            (fast.rate, fast.raw_rate(), fast.oversampling),
            (500_000, 30_000_000, 60)
        );
        assert_eq!(rate_of(fast.id), Some(30_000_000));
        assert_eq!(
            of(500_000)
                .oversampled(0.04, all, fastest_rate(2))
                .raw_rate(),
            15_000_000
        );
        assert_eq!(
            of(20_000)
                .oversampled(1.0, all, fastest_rate(1))
                .oversampling,
            1500
        );
        // No more samples than asked for: 16 MS/s for 0.2 s are 3.2 M.
        assert_eq!(
            of(100_000)
                .oversampled(0.2, 4_000_000, fastest_rate(1))
                .raw_rate(),
            16_000_000
        );
        // Never slower than the table has it.
        assert_eq!(
            of(100_000).oversampled(0.2, 1000, fastest_rate(1)),
            of(100_000)
        );
        // No more to one than the filter has bits for.
        assert_eq!(
            of(5_000).oversampled(1.0, all, fastest_rate(1)).raw_rate(),
            30_000_000
        );
        assert_eq!(
            of(2_000).oversampled(1.0, all, fastest_rate(1)).raw_rate(),
            12_000_000
        );
        assert_eq!(
            of(100).oversampled(1.0, all, fastest_rate(1)).raw_rate(),
            500_000
        );
        // What is as fast as it gets stays, and so does 12 MS/s with two
        // channels, which 15 MS/s is no whole number of.
        assert_eq!(
            of(30_000_000).oversampled(1e-3, all, fastest_rate(1)),
            of(30_000_000)
        );
        assert_eq!(
            of(12_000_000).oversampled(1e-3, all, fastest_rate(2)),
            of(12_000_000)
        );
        assert_eq!(
            of(12_000_000)
                .oversampled(1e-3, all, fastest_rate(1))
                .raw_rate(),
            24_000_000
        );
        for sampling in SAMPLINGS {
            for channels in 1..=2 {
                let made = sampling.oversampled(1.0, all, fastest_rate(channels));
                assert_eq!(made.rate, sampling.rate);
                assert_eq!(rate_of(made.id), Some(made.raw_rate()));
                assert!(made.oversampling <= OVERSAMPLING_MOST);
                assert!(made.raw_rate() >= sampling.raw_rate());
                assert!(made.raw_rate() <= fastest_rate(channels).max(sampling.raw_rate()));
            }
        }
        // No faster than wanted: the rate itself where the samples are a
        // whole number of it, the next below that are where not, and
        // never slower than the table has it.
        let at_most = |rate: u32, fastest: u32| of(rate).oversampled(1e-3, all, fastest).raw_rate();
        assert_eq!(at_most(500_000, 24_000_000), 24_000_000);
        assert_eq!(at_most(500_000, 16_000_000), 16_000_000);
        assert_eq!(at_most(5_000_000, 24_000_000), 15_000_000);
        assert_eq!(at_most(500_000, 1_000_000), of(500_000).raw_rate());
        assert!(!of(500_000).oversampled(1e-3, all, 24_000_000).high_speed());
        // The offsets of the calibration are those of the ADC at its rate.
        assert!(fast.high_speed() && !of(500_000).high_speed());
    }

    #[test]
    fn blocks() {
        // The example of section 5.2: two channels.
        assert_eq!(gross_samples(20_000, 2), 22_528);
        // With one channel more samples go for the same bytes.
        assert_eq!(gross_samples(20_000, 1), 24_576);
        for channels in 1..=2 {
            for net in [1, 1024, 20_000, 200_000] {
                let gross = gross_samples(net, channels);
                assert_eq!(gross % 1024, 0);
                assert!((gross - net) * channels >= SETTLE_BYTES);
            }
        }
    }

    #[test]
    fn cal_frequencies() {
        assert_eq!(cal_frequency_byte(32), Some((103, 32)));
        assert_eq!(cal_frequency_byte(40), Some((104, 40)));
        assert_eq!(cal_frequency_byte(100), Some((0, 100)));
        assert_eq!(cal_frequency_byte(440), Some((144, 440)));
        assert_eq!(cal_frequency_byte(800), Some((180, 800)));
        assert_eq!(cal_frequency_byte(1_000), Some((1, 1_000)));
        assert_eq!(cal_frequency_byte(1_200), Some((212, 1_200)));
        assert_eq!(cal_frequency_byte(2_500), Some((225, 2_500)));
        assert_eq!(cal_frequency_byte(5_000), Some((5, 5_000)));
        assert_eq!(cal_frequency_byte(12_000), Some((12, 12_000)));
        assert_eq!(cal_frequency_byte(100_000), Some((100, 100_000)));
        assert_eq!(cal_frequency_byte(31), None);
        assert_eq!(cal_frequency_byte(100_001), None);
        // All that are offered are had as they are.
        for hz in CAL_FREQUENCIES {
            assert_eq!(cal_frequency_byte(hz).map(|(_, set)| set), Some(hz));
        }
    }

    #[test]
    fn couplings() {
        assert_eq!(coupling_byte(true, true), 0x11);
        assert_eq!(coupling_byte(true, false), 0x01);
        assert_eq!(coupling_byte(false, true), 0x10);
        assert_eq!(coupling_byte(false, false), 0x00);
    }
}
