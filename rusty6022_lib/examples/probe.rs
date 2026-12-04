//! Opens the device, tells what it is and reads a block of both channels:
//! to see that the library and a device get along.
//!
//!     cargo run -p rusty6022_lib --example probe
//!
//! With `--reload` the device gets its firmware anew first, as it does
//! after it was plugged in.

use rusty6022_lib::protocol::{gross_samples, sampling_for};
use rusty6022_lib::{Hantek6022, Scale};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let reload = std::env::args().any(|argument| argument == "--reload");
    let mut device = Hantek6022::open_with(reload, |stage| println!("{:?}", stage))?;
    println!(
        "{}, firmware {:04x}, serial {}",
        device.model().name(),
        device.firmware_version(),
        device.serial()
    );

    let scale = Scale::V1;
    // 1 ms per division.
    let sampling = sampling_for(10e-3, 10_000, 2);
    let calibration = device.calibration().clone();
    for channel in 0..2 {
        println!(
            "CH{}: 0 V is {:.2}, gain {:.3}",
            channel + 1,
            calibration.offset(scale, channel, false),
            calibration.gain(scale, channel)
        );
        device.set_scale(channel, scale)?;
    }
    device.set_channels(2)?;
    device.set_sample_rate(sampling.id)?;
    println!("calibration output: {} Hz", device.set_cal_frequency(1000)?);

    let net = 20_000 * sampling.oversampling as usize;
    let gross = gross_samples(net, 2);
    let mut block = vec![0u8; gross * 2];
    device.start()?;
    let timeout = Hantek6022::read_timeout(block.len());
    let read = device.read(&mut block, timeout)?;
    device.stop()?;
    println!(
        "{} bytes of {} at {} S/s",
        read,
        block.len(),
        sampling.raw_rate()
    );

    let good = &block[(gross - net) * 2..read];
    for channel in 0..2 {
        let volts: Vec<f32> = good
            .chunks_exact(2 * sampling.oversampling as usize)
            .map(|chunk| {
                let sum: u32 = chunk
                    .iter()
                    .skip(channel)
                    .step_by(2)
                    .map(|s| *s as u32)
                    .sum();
                calibration.volts(
                    sum as f32 / sampling.oversampling as f32,
                    scale,
                    channel,
                    &sampling,
                )
            })
            .collect();
        let min = volts.iter().copied().fold(f32::INFINITY, f32::min);
        let max = volts.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let mean = volts.iter().sum::<f32>() / volts.len() as f32;
        let middle = (min + max) / 2.0;
        let rising = volts
            .windows(2)
            .filter(|pair| pair[0] < middle && pair[1] >= middle)
            .count();
        println!(
            "CH{}: {} samples, {:.3} V to {:.3} V, mean {:.3} V, about {:.0} Hz",
            channel + 1,
            volts.len(),
            min,
            max,
            mean,
            rising as f32 * sampling.rate as f32 / volts.len() as f32
        );
    }
    Ok(())
}
