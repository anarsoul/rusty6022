//! Values as they are told: with their units, and as many digits as are
//! of use.

use rusty6022_lib::Scale;

use crate::measure::DbUnit;
use crate::settings::Probe;

/// What a division of a channel is worth with its probe: `10 V` for 1 V
/// with a x10 probe.
pub fn format_scale(scale: Scale, probe: Probe) -> String {
    let millivolts = (scale.volts() * probe.factor() * 1000.0).round() as u64;
    match millivolts {
        0..1_000 => format!("{} mV", millivolts),
        1_000..1_000_000 => format!("{} V", millivolts / 1_000),
        _ => format!("{} kV", millivolts / 1_000_000),
    }
}

/// Volts with three digits, whatever their size: `-888 mV`, `8.88 V`,
/// `88.8 V`, `888 V`, `8.88 kV`. The unit and the place of the point are
/// those of the rounded value, so that it never has a digit more, and is
/// never wider than `-888 mV`: the measurements rely on that to stay where
/// they are.
pub fn format_volts(volts: f32) -> String {
    // Adding zero makes a plain one of a negative zero.
    let millis = (volts * 1000.0).round() + 0.0;
    if millis.abs() < 1000.0 {
        return format!("{:.0} mV", millis);
    }
    let (value, unit) = if volts.abs() < 999.5 {
        (volts, "V")
    } else {
        (volts / 1000.0, "kV")
    };
    let decimals = if value.abs() < 9.995 {
        2
    } else if value.abs() < 99.95 {
        1
    } else {
        0
    };
    format!("{:.*} {}", decimals, value, unit)
}

/// What is typed for volts, or for volts squared: `0.5`, `500 mV`, `500m`,
/// `-1.2 V`, `2 kV`. A number alone is volts.
pub fn parse_volts(text: &str) -> Option<f64> {
    let text = text.trim();
    let text = text.strip_suffix('²').unwrap_or(text);
    let text = text.strip_suffix(['V', 'v']).unwrap_or(text).trim_end();
    let (number, factor) = if let Some(number) = text.strip_suffix('m') {
        (number, 1e-3)
    } else if let Some(number) = text.strip_suffix(['k', 'K']) {
        (number, 1e3)
    } else {
        (text, 1.0)
    };
    let volts = number.trim().parse::<f64>().ok()? * factor;
    volts.is_finite().then_some(volts)
}

/// A frequency of the calibration output: `1.2 kHz`.
pub fn format_cal_frequency(hz: u32) -> String {
    if hz < 1000 {
        format!("{} Hz", hz)
    } else if hz.is_multiple_of(1000) {
        format!("{} kHz", hz / 1000)
    } else {
        format!("{:.1} kHz", hz as f32 / 1000.0)
    }
}

/// A value of the math trace: volts, or volts squared.
pub fn format_math(value: f32, unit: &str) -> String {
    if unit == "V" {
        return format_volts(value);
    }
    let abs = value.abs();
    let decimals = if abs >= 100.0 {
        0
    } else if abs >= 1.0 {
        2
    } else {
        4
    };
    format!("{:.*} {}", decimals, value, unit)
}

/// A distortion, a part of the fundamental, as a percent and in dB of it:
/// `0.53 % (-45.5 dB)`. With three digits at most, the last of them less
/// than the noise of the measurement.
pub fn format_distortion(ratio: f64) -> String {
    let percent = ratio * 100.0;
    let decimals = match percent {
        p if p < 10.0 => 2,
        p if p < 100.0 => 1,
        _ => 0,
    };
    match DbUnit::Dbv.level(ratio) {
        Some(db) => format!("{percent:.decimals$} % ({db:.1} dB)"),
        None => format!("{percent:.decimals$} %"),
    }
}

/// Formats a value in a base unit with a fitting prefix: `0.0123` V as
/// `12.30 mV`.
pub fn format_si(value: f64, unit: &str) -> String {
    const PREFIXES: [(f64, &str); 6] = [
        (1e6, "M"),
        (1e3, "k"),
        (1.0, ""),
        (1e-3, "m"),
        (1e-6, "µ"),
        (1e-9, "n"),
    ];
    let abs = value.abs();
    let (factor, prefix) = PREFIXES
        .iter()
        // What rounds to a thousand of a prefix is one of the next: no
        // `1000.0 Hz` between `999.9 Hz` and `1.000 kHz`.
        .find(|(factor, _)| abs >= *factor * 0.99995)
        .copied()
        .unwrap_or(if abs == 0.0 { (1.0, "") } else { (1e-9, "n") });
    let scaled = value / factor;
    let decimals = if scaled.abs() >= 100.0 {
        1
    } else if scaled.abs() >= 10.0 {
        2
    } else {
        3
    };
    format!("{:.*} {}{}", decimals, scaled, prefix, unit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn si() {
        assert_eq!(format_si(999.94, "Hz"), "999.9 Hz");
        assert_eq!(format_si(999.96, "Hz"), "1.000 kHz");
        assert_eq!(format_si(1000.2, "Hz"), "1.000 kHz");
        assert_eq!(format_si(0.99996e-3, "s"), "1.000 ms");
        assert_eq!(format_si(12.5e6, "Hz"), "12.50 MHz");
        assert_eq!(format_si(0.0, "s"), "0.000 s");
        assert_eq!(format_si(-2.5e-9, "s"), "-2.500 ns");
    }

    #[test]
    fn distortion_text() {
        assert_eq!(format_distortion(0.0053), "0.53 % (-45.5 dB)");
        assert_eq!(format_distortion(0.4288), "42.9 % (-7.4 dB)");
        assert_eq!(format_distortion(1.5), "150 % (3.5 dB)");
        assert_eq!(format_distortion(0.0), "0.00 %");
    }

    #[test]
    fn scales_with_probes() {
        assert_eq!(format_scale(Scale::Mv20, Probe::X1), "20 mV");
        assert_eq!(format_scale(Scale::Mv100, Probe::X10), "1 V");
        assert_eq!(format_scale(Scale::V5, Probe::X1000), "5 kV");
    }

    #[test]
    fn volts() {
        assert_eq!(format_volts(0.0), "0 mV");
        assert_eq!(format_volts(-0.0003), "0 mV");
        assert_eq!(format_volts(-0.1234), "-123 mV");
        assert_eq!(format_volts(0.9994), "999 mV");
        // Not `1000 mV`, nor `10.00 V`.
        assert_eq!(format_volts(0.9996), "1.00 V");
        assert_eq!(format_volts(-3.3), "-3.30 V");
        assert_eq!(format_volts(9.996), "10.0 V");
        assert_eq!(format_volts(-99.96), "-100 V");
        assert_eq!(format_volts(999.4), "999 V");
        assert_eq!(format_volts(999.6), "1.00 kV");
        assert_eq!(format_volts(-5000.0), "-5.00 kV");
    }

    #[test]
    fn volts_typed() {
        assert_eq!(parse_volts("0.5"), Some(0.5));
        assert_eq!(parse_volts(" 500 mV "), Some(0.5));
        assert_eq!(parse_volts("500m"), Some(0.5));
        assert_eq!(parse_volts("-1.2 V"), Some(-1.2));
        assert_eq!(parse_volts("2kV"), Some(2000.0));
        assert_eq!(parse_volts("0.25 V²"), Some(0.25));
        // What `format_volts` and `format_math` tell is taken back.
        assert_eq!(parse_volts(&format_volts(-0.123)), Some(-0.123));
        assert_eq!(parse_volts(&format_math(1.5, "V²")), Some(1.5));
        assert_eq!(parse_volts("mV"), None);
        assert_eq!(parse_volts("1.2 Hz"), None);
        assert_eq!(parse_volts("inf"), None);
    }

    #[test]
    fn cal_frequencies() {
        assert_eq!(format_cal_frequency(32), "32 Hz");
        assert_eq!(format_cal_frequency(1000), "1 kHz");
        assert_eq!(format_cal_frequency(2500), "2.5 kHz");
    }
}
