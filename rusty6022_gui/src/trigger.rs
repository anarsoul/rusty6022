//! The trigger. The device has none: it sends what it samples, and where in
//! it the signal passes the level is found here.

use crate::settings::TriggerSlope;

/// Where `samples` pass `level` in the direction of `slope`, with at least
/// `before` samples before and `after` after: the place of the first such
/// passing, in samples from the first, to a part of a sample.
///
/// A passing counts only if the signal was `hysteresis` beyond the level on
/// the side it comes from since it last passed: noise around the level is
/// not a trigger.
pub fn find(
    samples: &[f32],
    level: f32,
    hysteresis: f32,
    slope: TriggerSlope,
    before: usize,
    after: usize,
) -> Option<f32> {
    let end = samples.len().checked_sub(after)?;
    // Which side the signal was last well on: below, above, or not yet
    // known.
    let mut side = 0i8;
    for (idx, pair) in samples.windows(2).enumerate() {
        let (last, next) = (pair[0], pair[1]);
        if last <= level - hysteresis {
            side = -1;
        } else if last >= level + hysteresis {
            side = 1;
        }
        let at = idx + 1;
        if at > end {
            break;
        }
        let rising = side < 0 && last < level && next >= level;
        let falling = side > 0 && last > level && next <= level;
        let wanted = match slope {
            TriggerSlope::Rising => rising,
            TriggerSlope::Falling => falling,
            TriggerSlope::Both => rising || falling,
        };
        if rising || falling {
            // It passed: to pass again it has to come back first.
            side = 0;
        }
        if wanted && at >= before.max(1) {
            // On the straight line between the two samples.
            return Some(idx as f32 + (level - last) / (next - last));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(count: usize, period: f32) -> Vec<f32> {
        (0..count)
            .map(|idx| (idx as f32 / period * std::f32::consts::TAU).sin())
            .collect()
    }

    #[test]
    fn slopes() {
        let samples = sine(1000, 100.0);
        // Rising through zero at every whole period: the first one is not
        // known to come from below.
        let at = find(&samples, 0.0, 0.1, TriggerSlope::Rising, 0, 0).unwrap();
        assert!((at - 100.0).abs() < 0.01, "{at}");
        let at = find(&samples, 0.0, 0.1, TriggerSlope::Falling, 0, 0).unwrap();
        assert!((at - 50.0).abs() < 0.01, "{at}");
        let at = find(&samples, 0.0, 0.1, TriggerSlope::Both, 0, 0).unwrap();
        assert!((at - 50.0).abs() < 0.01, "{at}");
        let at = find(&samples, 0.0, 0.1, TriggerSlope::Both, 60, 0).unwrap();
        assert!((at - 100.0).abs() < 0.01, "{at}");
    }

    #[test]
    fn room() {
        let samples = sine(1000, 100.0);
        let at = find(&samples, 0.0, 0.1, TriggerSlope::Rising, 250, 0).unwrap();
        assert!((at - 300.0).abs() < 0.01, "{at}");
        let at = find(&samples, 0.0, 0.1, TriggerSlope::Rising, 250, 650);
        assert!(at.is_some());
        assert_eq!(
            find(&samples, 0.0, 0.1, TriggerSlope::Rising, 350, 650),
            None
        );
        assert_eq!(
            find(&samples, 0.0, 0.1, TriggerSlope::Rising, 0, 2000),
            None
        );
    }

    #[test]
    fn part_of_a_sample() {
        // From -1 to 3: zero is a quarter of the way.
        let samples = [-1.0, -1.0, 3.0, 3.0];
        assert_eq!(
            find(&samples, 0.0, 0.5, TriggerSlope::Rising, 0, 0),
            Some(1.25)
        );
    }

    #[test]
    fn levels() {
        let samples = sine(1000, 100.0);
        assert_eq!(find(&samples, 2.0, 0.1, TriggerSlope::Both, 0, 0), None);
        assert_eq!(find(&[], 0.0, 0.1, TriggerSlope::Both, 0, 0), None);
        assert_eq!(find(&[1.0], 0.0, 0.1, TriggerSlope::Both, 0, 0), None);
    }

    #[test]
    fn noise() {
        // A slow ramp with noise on it passes the level many times: only
        // the first counts, and none of a signal that never leaves the
        // level by more than the noise.
        let noisy: Vec<f32> = (0..1000)
            .map(|idx| (idx as f32 - 500.0) / 500.0 + if idx % 2 == 0 { 0.05 } else { -0.05 })
            .collect();
        let at = find(&noisy, 0.0, 0.2, TriggerSlope::Rising, 0, 0).unwrap();
        assert!((at - 500.0).abs() < 30.0, "{at}");
        let after = at.ceil() as usize + 1;
        assert_eq!(
            find(&noisy[after..], 0.0, 0.2, TriggerSlope::Rising, 0, 0),
            None
        );
        let flat: Vec<f32> = (0..1000)
            .map(|idx| if idx % 2 == 0 { 0.05 } else { -0.05 })
            .collect();
        assert_eq!(find(&flat, 0.0, 0.2, TriggerSlope::Both, 0, 0), None);
    }
}
