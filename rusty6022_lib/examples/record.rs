//! Records the raw samples of channel 1, as the device takes them, to a
//! file: a byte for each, 128 for 0 V.
//!
//!     cargo run -p rusty6022_lib --example record -- FILE [SECS] [MS/S] [SCALE]
//!
//! The rate is one the firmware knows, 30 by default; the scale is in
//! volts for 1x, 1 by default. What is written is what came after the ADC
//! settled, and the offset and gain of the calibration for it.

use std::fs::File;
use std::io::Write;

use rusty6022_lib::protocol::{RATES, SETTLE_BYTES, high_speed};
use rusty6022_lib::{Hantek6022, Scale};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(path) = args.first() else {
        return Err("a file to write to is needed".into());
    };
    let secs: f64 = args.get(1).map_or(Ok(0.5), |secs| secs.parse())?;
    let mega: u32 = args.get(2).map_or(Ok(30), |rate| rate.parse())?;
    let volts: f32 = args.get(3).map_or(Ok(1.0), |volts| volts.parse())?;
    let (id, rate) = RATES
        .iter()
        .copied()
        .find(|(_, rate)| *rate == mega * 1_000_000)
        .ok_or("no such rate")?;
    let scale = Scale::ALL
        .into_iter()
        .find(|scale| scale.volts() == volts)
        .ok_or("no such scale")?;

    let mut device = Hantek6022::open(|stage| eprintln!("{:?}", stage))?;
    device.set_scale(0, scale)?;
    device.set_channels(1)?;
    device.set_sample_rate(id)?;

    let net = (secs * rate as f64) as usize;
    let mut block = vec![0u8; net + SETTLE_BYTES];
    device.start()?;
    // Small reads one after another: the transfers stay out between them,
    // and none of the samples is lost.
    let mut got = 0;
    while got < block.len() {
        let end = (got + (1 << 16)).min(block.len());
        got += device.read(&mut block[got..end], Hantek6022::read_timeout(end - got))?;
    }
    device.stop()?;

    let calibration = device.calibration();
    eprintln!(
        "{} samples at {} S/s, {} V: 0 V is {:.2}, gain {:.3}",
        net,
        rate,
        scale.volts(),
        calibration.offset(scale, 0, high_speed(rate)),
        calibration.gain(scale, 0)
    );
    File::create(path)?.write_all(&block[SETTLE_BYTES..])?;
    Ok(())
}
