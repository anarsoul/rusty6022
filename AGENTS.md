# Rusty6022: notes for agents

A scope for the Hantek DSO-6022BE / 6022BL / Voltcraft DSO-2020 with the
open firmware of Ho-Ro: a library that talks to the device over USB and a
GUI on top of it. `docs/hantek6022_protocol.md` is what is known of the
device; read it before touching the library. `PLAN.md` is the plan the
project was made by.

## Layout

A cargo workspace of two crates, edition 2024.

### rusty6022_lib

No UI, no threads.

- `firmware.rs`: the Intel HEX images of the firmware, in `firmware/`, and
  their parser. `VERSION` belongs to the images: change them together,
  and the tag of Hantek6022API they are from, in the README and the code.
- `protocol.rs`: the numbers of the protocol. `Scale`, the eight scales of
  the four gains; `RATES`, the rates the firmware knows by their byte;
  `SAMPLINGS` and `sampling_for`, the rates in use and how many samples of
  the device make one, as OpenHantek has them; `Sampling::oversampled`, the
  same rate of the device as fast as it goes or is allowed to, which
  Hi-res and Peak detect have; the bytes of the calibration output and the
  coupling.
- `calibration.rs`: `Calibration`, the 80 bytes of the EEPROM decoded, and
  volts from samples; `Zeros`, the sample that 0 V makes as it was found,
  in place of the offsets of the EEPROM.
- `decimate.rs`: one sample of the many the device takes for it, as
  `Acquire` has it: the first, a CIC filter, or the mean with the least and
  the most. It takes the samples as they are read, with no seams. `Flat`,
  after the filter of Hi-res, gives back what it takes off below a quarter
  of the rate; `response` and `flat_up_to` tell what is let through.
- `trigger.rs`: finding the trigger in the samples.
- `device.rs`: `Hantek6022`. `open` finds the device, uploads the firmware
  if it has none or an older one, waits for it to come back and reads the
  calibration. Then one method for each request, and `read` for the samples.
- `examples/probe.rs`: opens the device and reads a block, to see that the
  library and a device get along. `--reload` uploads the firmware first.
- `examples/record.rs`: writes the raw samples of channel 1 to a file.

### rusty6022_gui

Ported from `hanteker_gui` of hanteker; what is the same there is best kept
the same.

- `main.rs`: starts eframe with the remembered window size and the icon,
  takes `--connect`, `--run`, `--auto`, `--virtual` and those of the MCP
  server, sets up the log,
  to a file with `--log`, has eframe draw with glow in place of wgpu with
  `--renderer glow`, for a GPU of OpenGL ES 2.0 alone, where nothing of
  wgpu is there to use, and with `--fallback-adapter`, or once wgpu
  failed with the adapter it took, has wgpu take an adapter that is no
  GPU. On Windows it chooses the adapter itself, Direct3D 12 before
  OpenGL before Vulkan: Intel's Vulkan driver 31.0.101.2135 crashes
  there when the device is created, on UHD 615 and UHD 620, with wgpu
  30.0.2 (gfx-rs/wgpu#9845). `assets/`: the
  icon, as SVG and made from it as PNG, ICO and ICNS, the desktop entry for
  Linux, the `Info.plist` of the `.app` the CI makes for macOS, and in
  `pdm/` the bits and edges of the PDM of the virtual device, with
  `make.py` that made them from a recording. `wix/`: what the installer
  for Windows is made of, with `cargo wix`: `main.wxs`, whose
  `UpgradeCode` never changes, and the GPL as RTF.
- `device.rs`: the worker thread. It alone owns the USB device; the UI sends
  it `Command`s and gets `Event`s over channels, and never blocks on USB. It
  makes `Frame`s of what it reads: blocks with the trigger found in them, or
  the last screen of the samples that roll. Both are read in pieces of
  40 KB, each made into samples before the next: a block of the device is
  up to 30 MB and is not kept, and what is not read within 4 ms at 30 MS/s
  is lost. Volts at the inputs, no probe,
  no position. Its tests have it capture from the virtual device, through
  `DeviceHandle` as the window does: what it does between a command and
  an event can be tried there without a device.
- `generator.rs`: the virtual device, which the worker has in place of the
  USB one: told the same, it makes the bytes of the ADC of `Signal`s at
  the rate it is set to, and takes as long as the device to give them.
- `settings.rs`: `Settings`, what the controls show, and `config`, what the
  worker is told of them. `TimeScale`, the time bases.
- `app.rs`: `App`, the window: what it has of the device, the toolbar,
  keys, status bar and the screen with its views. Below it, in `app/`,
  parts of `App` that see its fields: `controls.rs`, the panel of the
  controls; `readout.rs`, the measurements and their table; `spectrum.rs`,
  the view of the spectrum, with `SpectrumState` for what it keeps between
  draws; `auto.rs`, `Auto`, which is of the settings and a capture
  alone and has tests; `wheel.rs`, the steps the wheel of the mouse makes
  over the screen; `presets.rs`, the menu of the presets and what taking
  and keeping one does; `settings_window.rs`, the window of what is set of
  the program, not of a capture; and `remote.rs`, the tools of the MCP server and
  what each does with the `App`, as a button does: the settings as JSON
  there are of a `State` alone and have tests.
- `mcp.rs`: the MCP server, HTTP on 127.0.0.1 and JSON-RPC, on threads of
  its own that know nothing of the window: a call of a tool is a `Call`
  the `App` answers when it is drawn.
- `format.rs`: values as they are told, with their units.
- `screen.rs`: `decode` makes the traces of a frame as the settings have
  them on the screen; drawing of the screen, traces, markers, cursors, and
  of the XY and spectrum graphs. sin(x)/x interpolation.
- `histogram.rs`: how often each trace is at each level, gathered over
  the captures, and the bars of it to draw.
- `retain.rs`: the traces of past captures, kept as a picture of how often
  each place of the screen was passed, and `Palette`, the colours of the
  graded picture.
- `measure.rs`: measurements from the samples. `analysis.rs`: math trace
  and spectrum. `export.rs`: CSV and PNG. `state.rs`: what is remembered
  between runs, in `rusty6022/gui.conf` of the user's configuration folder,
  and `Presets`, the part of it that is kept under a name, a file each in
  `presets` next to it. A value added to `State` is of a preset unless
  `of_preset` leaves it out.
- `report.rs`: an error that ends the program, a panic too, written to
  `error.log` and on Windows shown in a message box. A panic of the worker
  is written only: the window stays and tells of it. On Windows a crash
  in native code, as of a graphics driver, is written too, by a filter of
  unhandled exceptions that allocates nothing: the exception, the module
  it is in and the adapter taken. `--crash-test`, which `--help` does not
  tell, crashes so to try it, under Wine as well, with the build for
  `x86_64-pc-windows-gnu`.

`README.md` tells what the GUI does as its user sees it. Keep it true when
the behaviour changes.

`CONTRIBUTING.md` tells those who send a report or a change what is asked
of it. The checks and the conventions are told there as well, shorter:
change them here and there together.

## The device

What it does that is not obvious; the protocol document has the rest.

- It has no firmware of its own. After every plug-in it is `04b4:6022` (BE),
  `04b4:602a` (BL) or `04b4:2020` (DSO-2020) and gets the image written into
  its RAM; it then leaves the bus and comes back as `04b5:6022` or
  `04b5:602a`. The upload request is of the chip, not of the firmware: it
  works whatever the device runs.
- Every request stops the sampling, the harmless ones too. After any of
  them a new start is needed. The worker keeps track of what the device was
  told and tells it only what changed.
- A start empties what waits to be read, and the first samples after it are
  of an ADC that has not settled: they are dropped. So are the first 4096
  bytes, whatever the channels: samples are often missing after the first
  2048 bytes, and now and then after 2560.
- Samples that are not read in time are lost and nothing tells. One big
  transfer has gaps as well; many small ones waiting at once have next to
  none. `start` sends them out, `read` sends each out again as it comes
  back, and every request takes them back.
- More than 30 MS/s with one channel or 15 MS/s with two does not get
  through USB. There is no channel 2 alone.
- Nothing filters before the ADC. What the signal has above half the rate
  the ADC is run at is something slower in its samples, and stays so in
  whatever is made of them.
- A request with a byte the firmware does not know fails with a pipe error.
- The EEPROM holds the calibration and, in its first eight bytes, what the
  device is to the bus. Nothing here writes to it, and nothing should
  without the user asking for exactly that.
- At 30 MS/s the ADC is a step higher than at every rate below, at all
  gains, and the EEPROM has offsets of their own for it: they are of the
  rate of the ADC, whatever is made of its samples. The factory's may be
  off by steps: the worker finds the zeros with the inputs at 0 V when
  asked, and the window keeps them in `gui.conf` by the serial number.
- Whether it has the AC modification the device can not tell.

## Building and checking

    cargo build --workspace
    cargo test --workspace
    cargo clippy --workspace --all-targets
    cargo fmt --all
    cargo build --release --workspace

All of them are to pass, without warnings, before a change is done.

`.github/workflows/ci.yml` runs the format check, clippy with warnings as
errors and the tests on every push, and builds the program for Linux,
on x86_64 and, on a runner of ARM64, on aarch64,
Windows and macOS as artifacts, for Windows an MSI too, of cargo-wix and
the WiX Toolset v3 of the runner. On a tag `v*` it makes a GitHub release of
them, once all of that passed, with the section of `CHANGELOG.md` for the
version as its notes: without one there is no release. USB is nusb, all
Rust: there is no libusb to install or build.

`.cargo/config.toml` links the C runtime into the program on Windows with
MSVC: a fresh Windows has no `VCRUNTIME140.dll`.

The tests need no device. What talks to the device can only be checked with
one: say so when a change was not tried on hardware.

## Releases

`CHANGELOG.md` is in the format of Keep a Changelog. A change its user
would notice goes under `Unreleased` in the commit that makes it. For a
release that section gets the version and the date, the versions in the
`Cargo.toml`s are set to it, and the tag is `v` and the version.

A tag with a pre-release part, `v0.1.0-rc1`, tries the release before the
one that counts: a pre-release on GitHub, of a program that is `0.1.0` in
the `Cargo.toml`s and `v0.1.0-rc1` to `git describe`, with the notes of
`0.1.0` or, before there are any, of `Unreleased`.

## Working with the device

- Tested with a DSO-6022BE on Linux, Windows and macOS: on the last two
  with the programs the CI built. AC coupling was tried by the user with
  a device that has the modification.
- Only one program can have the device. See that no `rusty6022` or
  OpenHantek of the user is running before using it.
- `cargo run -p rusty6022_lib --example probe` tells whether the library
  and the device get along.
- The GUI can be looked at without a display under `xvfb-run`, and with the
  device: `rusty6022 --run` captures without anything being clicked, the
  settings it starts with can be put into `gui.conf` before, and
  `XDG_CONFIG_HOME` keeps that away from the user's own.
- With `--mcp` the program is controlled and read without a click:
  `tools/call` posted to `http://127.0.0.1:6022/mcp`, as README tells.
  A tool added or changed is tried so, with `--virtual`.

## Conventions

- Comments tell why, and what the device does: what the code does is in the
  code. Facts about the device go next to the code that relies on them.
- Protocol knowledge belongs in the library, not in the GUI.
- Nothing in the GUI may block on USB: it goes through the worker.
- Everything in the repository is in English.
- User-facing text (tooltips, labels, status and error messages, the help
  window, README) is plain technical English, as in the datasheet or manual
  of a commercial scope. See "Writing user-facing text" below.
- Commit subjects name the part first where there is one: `GUI: ...`,
  `Lib: ...`. One change, one commit, each building and passing its tests.
- New dependencies need a reason.

## Writing user-facing text

Tooltips, labels, status bar hints, error messages, the keys and mouse
window and the README are read by people using a scope, often not native
English speakers. Write them the way a good scope manual would:

- Lead with what the control does or what the user should do, then the
  detail: "Take one capture and stop. Key: S", not "One capture, then
  stop. S".
- Use the standard terms of the field instead of describing them: Nyquist,
  aliasing, FFT length, bin, leakage, persistence, peak-to-peak, RMS, LSB,
  droop, rise time (10–90 %), V/div, trigger, roll mode. Spell them the
  same way everywhere.
- Use normal English grammar: articles, possessives ("the channel's
  scale", not "the scale of the channel the trigger is of"), and verbs.
  Prefer the imperative for actions ("Reset the histogram") and short noun
  phrases for values ("Highest sample on screen"). No contractions:
  "does not", "cannot", not "doesn't", "can't".
- One idea per sentence; keep tooltips to one to three sentences. Put
  numbers and units in: "up to 7 % overshoot", "below -90 dB".
- Say when something is unavailable and what to do about it: "Math needs
  both channels enabled", "Choose a larger V/div".
- Shortcuts go at the end of a tooltip as `Key: X`.
- Name controls exactly as the UI labels them, in backticks in Markdown.
- Keep it accurate: rewording must not change what is claimed. When in
  doubt about a number or behaviour, check the code.

Code comments and these agent notes are not bound by this, but the same
plain style is welcome there too.
