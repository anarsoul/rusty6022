# Plan: rusty6022

A Rust application for the Hantek DSO-6022BE / 6022BL / Voltcraft DSO-2020
running the open firmware of Ho-Ro. Protocol: `docs/hantek6022_protocol.md`.
The UI is that of `~/src/hanteker/hanteker_gui`, without the multimeter and
the generator.

## Layout

A cargo workspace, edition 2024, licence GPL-3.0 (the GUI code comes from
hanteker, and the firmware is GPL as well).

### `rusty6022_lib`: the protocol, no UI, no threads

- finds the device (BE / BL / DSO-2020), uploads the firmware from the
  embedded hex files (`firmware/`, version 0x0210), waits for it to
  re-enumerate;
- the control requests `E0..E6`;
- reads the calibration from the EEPROM. Nothing writes to the EEPROM;
- tables of sample rates and gains, ADC values to volts;
- tests that need no device, and a `probe` example to check on hardware.

### `rusty6022_gui`: egui/eframe 0.38, ported from `hanteker_gui`

- nearly as they are: `screen`, `retain`, `measure`, `analysis`, `export`,
  `state`;
- rewritten: `device.rs` (the worker thread, sole owner of the USB device)
  and `settings.rs`;
- new: `trigger.rs`, the software trigger: Auto / Normal / Single,
  Rising / Falling / Both, aligned to a part of a sample.

## Acquisition

- Normal: a block of 20000 samples × oversampling in one bulk read, the
  start of the block dropped, averaged, triggered, a frame to the UI.
- Acquisition modes, as the device samples up to 200 times faster than the
  time base needs: `Hi-res` (each sample is the mean of those taken for it,
  the default) and `Sample` (the first of them alone).
- Slow time bases (effective rate ≤ 10 kS/s, from 100 ms/div on): a
  continuous stream, shown rolling.
- Time bases 100 ns/div … 10 s/div. At most 30 MS/s with one channel and
  15 MS/s with two; 48 MS/s is not used.
- Clipping of the ADC (0x00 / 0xFF) is told in the header of the screen.

## UI

- Toolbar: Connect, the name of the device, Run/Stop, Single, Auto, CSV,
  PNG, captures/s. No Multimeter / Generator tabs.
- `--connect`, `--run` and `--auto` do at the start what the buttons do.
- On the right: Channel 1/2 (Enabled, Scale 20 mV…5 V, Position, Probe;
  Coupling AC/DC only with "AC mod" ticked), Horizontal, Trigger, Test
  signal (frequency of the calibration output).
- Below: measurements, cursors, Retain / Graded, Smooth, View Time / XY /
  Spectrum, Math.
- The keys of hanteker; settings in `~/.config/rusty6022/gui.conf`.

## Steps

- [x] 1. The library, checked on hardware: connect, calibration, a block of
      the calibration output.
- [x] 2. Port of the GUI, the worker thread, the software trigger.
- [x] 3. Roll mode.
- [x] 4. Auto in software: picks V/div, time base and trigger level.
- [x] 5. README, AGENTS.md, `cargo test` / `clippy` / `fmt`, checked on the
      device and under `xvfb-run`.

## Not done

- Checked on a DSO-6022BE only. The 6022BL, the DSO-2020 and AC coupling on
  a modified device are as the protocol document has them, untried.
- Calibration: the one in the EEPROM is used, there is no way to make one.
- The isochronous interface, and capturing without gaps between blocks.
- Windows and macOS builds were not tried.
