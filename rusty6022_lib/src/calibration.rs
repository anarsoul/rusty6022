//! The calibration the device keeps in its EEPROM (section 6), and volts
//! from samples with it.

use crate::protocol::{Sampling, Scale, ZERO};

/// Where the calibration is in the EEPROM. The eight bytes before it are
/// what the device is to the bus without firmware: never to be written.
pub const ADDRESS: u16 = 8;
pub const LENGTH: usize = 80;

/// For each scale and channel: the sample that 0 V makes, at the rates below
/// 30 MS/s and at those from there on, and what the gain is off by.
#[derive(Clone, Debug, PartialEq)]
pub struct Calibration {
    offset: [[[f32; 2]; 8]; 2],
    gain: [[f32; 2]; 8],
}

impl Default for Calibration {
    fn default() -> Self {
        Self {
            offset: [[[ZERO; 2]; 8]; 2],
            gain: [[1.0; 2]; 8],
        }
    }
}

/// The gains of the device, as it is told them: a zero is of a gain, and
/// of every scale that has it.
pub const GAINS: [u8; 4] = [10, 5, 2, 1];

/// The sample that 0 V makes, as it was found with the inputs at 0 V: for
/// each of [`GAINS`] and each channel, at the rates below 30 MS/s and at
/// those from there on. The EEPROM has the same, of the factory or of
/// OpenHantek, and may be off by steps; nothing here writes there, and
/// these are kept elsewhere.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Zeros {
    pub steps: [[[Option<f32>; 2]; 4]; 2],
}

impl Zeros {
    pub fn is_empty(&self) -> bool {
        self.steps.iter().flatten().flatten().all(Option::is_none)
    }

    /// The one of the gain that is so many in [`GAINS`], if it was found.
    pub fn at(&self, high_speed: bool, gain: usize, channel: usize) -> Option<f32> {
        self.steps[high_speed as usize][gain][channel]
    }

    /// These, and of `other` what is not among them.
    pub fn or(&self, other: &Zeros) -> Zeros {
        let mut zeros = self.clone();
        for speed in 0..2 {
            for gain in 0..GAINS.len() {
                for channel in 0..2 {
                    let zero = &mut zeros.steps[speed][gain][channel];
                    *zero = zero.or(other.steps[speed][gain][channel]);
                }
            }
        }
        zeros
    }
}

/// 0x00 and 0xff are what an EEPROM has where nothing was written.
fn set(byte: u8) -> Option<f32> {
    (byte != 0x00 && byte != 0xff).then_some(byte as f32)
}

impl Calibration {
    /// From the 80 bytes at `ADDRESS`: five groups of 16, each with a byte
    /// for each scale and channel, channel 1 first.
    pub fn from_eeprom(bytes: &[u8; LENGTH]) -> Self {
        let mut calibration = Self::default();
        for scale in 0..8 {
            for channel in 0..2 {
                let at = 2 * scale + channel;
                for speed in 0..2 {
                    // The factory writes whole steps; the part of a step is
                    // of the calibration of OpenHantek, and may not be there.
                    // The whole steps alone are still better than nothing.
                    if let Some(whole) = set(bytes[speed * 16 + at]) {
                        let part = set(bytes[48 + speed * 16 + at])
                            .map_or(0.0, |part| (part - 128.0) / 250.0);
                        calibration.offset[speed][scale][channel] = whole + part;
                    }
                }
                if let Some(gain) = set(bytes[32 + at]) {
                    calibration.gain[scale][channel] = 1.0 + (gain - 128.0) / 500.0;
                }
            }
        }
        calibration
    }

    /// The sample that 0 V makes.
    pub fn offset(&self, scale: Scale, channel: usize, high_speed: bool) -> f32 {
        self.offset[high_speed as usize][scale.index()][channel]
    }

    pub fn gain(&self, scale: Scale, channel: usize) -> f32 {
        self.gain[scale.index()][channel]
    }

    /// This with the zeros that were found in place of its own, for every
    /// scale of their gain.
    pub fn with_zeros(&self, zeros: &Zeros) -> Self {
        let mut calibration = self.clone();
        for scale in Scale::ALL {
            let Some(gain) = GAINS.iter().position(|gain| *gain == scale.gain()) else {
                continue;
            };
            for speed in 0..2 {
                for channel in 0..2 {
                    if let Some(zero) = zeros.steps[speed][gain][channel] {
                        calibration.offset[speed][scale.index()][channel] = zero;
                    }
                }
            }
        }
        calibration
    }

    /// Volts at the input for a sample, or a mean of samples.
    pub fn volts(&self, sample: f32, scale: Scale, channel: usize, sampling: &Sampling) -> f32 {
        (sample - self.offset(scale, channel, sampling.high_speed())) / scale.steps_per_volt()
            * self.gain(scale, channel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::SAMPLINGS;

    #[test]
    fn nothing_written() {
        assert_eq!(
            Calibration::from_eeprom(&[0xff; LENGTH]),
            Calibration::default()
        );
        assert_eq!(
            Calibration::from_eeprom(&[0x00; LENGTH]),
            Calibration::default()
        );
    }

    #[test]
    fn decoded() {
        let mut bytes = [0xff; LENGTH];
        // Channel 2 at 50 mV: the fourth of each group.
        bytes[3] = 0x7e;
        bytes[16 + 3] = 0x82;
        bytes[32 + 3] = 0x80 + 50;
        bytes[48 + 3] = 0x80 + 125;
        // Channel 1 at 5 V: whole steps only.
        bytes[14] = 0x83;
        let calibration = Calibration::from_eeprom(&bytes);
        assert_eq!(calibration.offset(Scale::Mv50, 1, false), 126.5);
        assert_eq!(calibration.offset(Scale::Mv50, 1, true), 130.0);
        assert_eq!(calibration.gain(Scale::Mv50, 1), 1.1);
        assert_eq!(calibration.offset(Scale::V5, 0, false), 131.0);
        assert_eq!(calibration.offset(Scale::V5, 0, true), 128.0);
        assert_eq!(calibration.gain(Scale::V5, 0), 1.0);
        assert_eq!(calibration.offset(Scale::Mv50, 0, false), 128.0);
    }

    #[test]
    fn zeros() {
        let mut bytes = [0xff; LENGTH];
        bytes[14] = 0x83;
        let calibration = Calibration::from_eeprom(&bytes);
        assert_eq!(calibration.with_zeros(&Zeros::default()), calibration);
        let mut zeros = Zeros::default();
        assert!(zeros.is_empty());
        // Channel 1 at the gain of 1, at 30 MS/s; channel 2 at 10, below.
        zeros.steps[1][3][0] = Some(133.1);
        zeros.steps[0][0][1] = Some(127.5);
        assert!(!zeros.is_empty());
        let with = calibration.with_zeros(&zeros);
        for scale in [Scale::V1, Scale::V2, Scale::V5] {
            assert_eq!(with.offset(scale, 0, true), 133.1);
        }
        for scale in [Scale::Mv20, Scale::Mv50, Scale::Mv100] {
            assert_eq!(with.offset(scale, 1, false), 127.5);
        }
        // The others are as they were, and so is the gain.
        assert_eq!(with.offset(Scale::V5, 0, false), 131.0);
        assert_eq!(with.offset(Scale::Mv200, 0, true), 128.0);
        assert_eq!(with.offset(Scale::V1, 1, true), 128.0);
        assert_eq!(with.gain(Scale::V1, 0), calibration.gain(Scale::V1, 0));
        // Every scale has one of the gains.
        assert!(Scale::ALL.iter().all(|scale| GAINS.contains(&scale.gain())));

        let mut other = Zeros::default();
        other.steps[1][3][0] = Some(1.0);
        other.steps[1][2][0] = Some(2.0);
        let both = zeros.or(&other);
        assert_eq!(both.steps[1][3][0], Some(133.1));
        assert_eq!(both.steps[1][2][0], Some(2.0));
        assert_eq!(both.steps[0][0][1], Some(127.5));
    }

    #[test]
    fn volts() {
        let slow = SAMPLINGS[0];
        let calibration = Calibration::default();
        assert_eq!(calibration.volts(128.0, Scale::V1, 0, &slow), 0.0);
        assert_eq!(calibration.volts(128.0 + 24.75, Scale::V1, 0, &slow), 1.0);
        assert_eq!(calibration.volts(128.0 - 25.0, Scale::Mv20, 1, &slow), -0.1);
    }
}
