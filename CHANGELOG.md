# Changelog

What changed from one release of Rusty6022 to the next. The format is that
of [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the
versions follow [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- On Windows, a crash in native code, such as in the graphics driver,
  writes `error.log` with the module that crashed and what to try.
- `Graded colours` in the `Settings` window: the colour scale of `Graded`
  retain, `Viridis`, `Cividis` or `Rainbow`.

### Changed

- `Graded` retain uses the perceptually uniform `Viridis` by default in
  place of the rainbow: equal steps in the count look like equal steps in
  colour, and it reads with colour vision deficiency and in greyscale.

### Fixed

- The trigger point marker above the screen is drawn over the header: the
  legend of `Graded` retain and the sample rate no longer hide it.

## [0.2.0] - 2026-12-12

### Added

- `Zoom`: a part of the screen larger, below it, at a faster time base of
  its own; dragged on the screen, and the key `Z`.
- Measurements `AC RMS`, `Level` in dBV, dBu or dBm, `+Width`, `-Width`,
  `Rise` and `Fall`, and `Measure` to choose which a row shows.
- The spectrum: a choice of window, `Hann` as before, `Flat top`,
  `Blackman-Harris`, `Hamming` and `Rectangular`; its scale, 1 to 20 dB to
  the division; the level at its top, found or set and dragged; levels in
  dBV, dBu or dBm.
- A histogram of the levels in a strip right of the screen, gathered
  over the captures, of the screen or between the time cursors, with a
  logarithmic scale and, below the screen, the mean and the spread of
  each trace. The key `H`.
- Markers on the spectrum, that read the frequency and the level of the
  peak they are near, and follow the highest peak and twice its
  frequency while `To peak` is down; and cursors of levels.
- The wheel of the mouse over the screen: the time base, that of the zoom
  over the zoom, the span over the spectrum; with Shift the scale of
  the channel the trigger is of, and over the marker of a channel the
  scale of that channel.
- The keys `↑` and `↓` for the scale of the channel the trigger is of,
  and `?` or `F1`, and `?` in the toolbar, for a window that tells the
  keys and what the mouse does.
- `Presets` in the toolbar: the settings, and how a capture is shown, kept
  under a name and set again with it; files in `rusty6022/presets` of the
  configuration folder, and `preset` of the MCP server.
- The measurements fold away, with the box before `Measure` and the key
  `M`, and leave their room to the screen.
- `Log`, after `Span`: the frequencies of the spectrum by their
  logarithm, each decade as wide as the next.
- Arrows at the top and the bottom of the screen where a trace is
  beyond them: before, it was cut at the edge and nothing told.
- The status bar tells what is under the pointer on the screen: the time
  and the volts of each trace, the frequency and the level over the
  spectrum.
- Measurements `THD` and `THD+N` of a sine, as a percent and in dB.
- `Virtual` and `--virtual`: a device made in the program, of a sine, a
  square, the calibration output or a recorded PDM, chosen under `Signal`.
- An error that stops the program, a window that can not be made or a
  panic, is written to `error.log` and, on Windows, shown in a message
  box: before, nothing was to be seen of it there.
- `--log FILE` writes the log to a file, and the log tells the GPU adapter
  that draws the window: its name, backend, type and driver.
- `--fallback-adapter` draws without the GPU, with a software adapter.
  The program takes one by itself where the GPU fails as the window is
  made.
- `--renderer glow` draws with OpenGL in place of wgpu, for a GPU that
  has OpenGL ES 2.0 or OpenGL 2.1 and no more, as a Mali-400 with lima.
- A build for Linux on ARM64, `aarch64-linux`, among those of a release.
- An MCP server, for an agent to control the program and read the
  measurements, the samples, the spectrum and the screen: `MCP server`
  in the settings, `--mcp`, `--no-mcp` and `--mcp-port`. On 127.0.0.1 only,
  and off unless turned on; `MCP` in the status bar while it is on.
- The trigger on the math trace: `Math` as the trigger source, where there
  is a math trace.
- `ADC`: the most the device samples at with `Hi-res` and `Peak detect`,
  24 MS/s as it comes, `Max` or a rate from 24 MS/s down, and
  `adc_rate_hz` of the MCP server. What the signal has next to a multiple
  of that rate shows as something slow, and the zero of the device at
  30 MS/s is another than below it. At 30 MS/s, `Max` with one channel,
  the ADC is less linear: a sine has harmonics there that it has not at
  24 MS/s.
- `Flat`, next to `Filter`, on as it comes, and `hi_res_flat` of the MCP
  server: `Hi-res` gives back what its filter takes off below a quarter
  of the rate, where a sine read up to 2.7 dB less with order 3. It costs
  a third of a bit of noise, and an edge overshoots by up to 7 %.
- Where the samples of `Hi-res` or `Peak detect` have less of the
  fundamental than the signal, by more than 0.1 dB, the header says by
  how much: `CH1 600.0 Hz reads 0.6 dB low`. `get_measurements` has it
  as `droop_db` and `beyond_flat`, and `thd_harmonics_left_out`, how many
  harmonics THD does not count; pointing at `THD` tells the same.
- Pointing at `THD+N` tells the band it is of, up to half the sample
  rate: it has all the noise of that band, the more the faster the time
  base. `get_measurements` has it as `thd_n_band_hz`.
- `THD+N up to` in `Measure`, and `thd_n_limit_hz` of the MCP server: a
  band for `THD+N` that ends at 20, 22 or 80 kHz in place of half the
  sample rate, for figures that compare from one time base to another.
  `THD` is not of it, and a signal above it has no `THD+N`.
- `Calibrate zero`, and `calibrate_zero` of the MCP server:
  what the device samples at 0 V, found with the inputs shorted and kept
  by the program for that device, in place of the offsets in its EEPROM,
  which may be off by steps. Nothing is written to the device.
- An installer for Windows, `rusty6022-<version>-x86_64-windows.msi`,
  beside the `.exe`: the program in `Program Files` and a folder in
  the Start menu with three shortcuts: the program, the program with
  `--renderer glow` and the program with `--fallback-adapter`.

### Changed

- The version of the program with `Copy info`, `Modified for AC
  coupling`, what the connected device is, and `Calibrate zero` with
  `Forget` are in a window of the settings, opened by `⚙` in the
  toolbar, left of `?`, and no longer under `Device`, which has `Test
  signal` alone.
- `Hi-res` and `Peak detect` have the device sample at 24 MS/s with one
  channel and 15 MS/s with two, at every time base down to 200 ms per
  division, where it was 10 MS/s and less at the slow ones. It is a
  whole multiple of the rate shown: 15 MS/s at 200 µs per division,
  12 MS/s with two channels at 500 µs, and 10 MS/s as before at 100 µs.
  What the signal has in the MHz no longer shows as noise in what is
  slower: of a stream of bits at 4 Mbit/s, 1 mV where it was 12 to
  75 mV. The header tells both rates. `Sample` is as it was.
- Warnings are logged to the standard error without `RUST_LOG` being
  set: before, errors alone were, and the program logs none.
- The measurements are a table, a column for each, that goes on below
  where the window is too narrow.
- Where the trigger source chosen is not there, a channel that is off,
  an arrow next to the sources tells which channel the trigger is of.
- The trigger level is told and set in volts under `Trigger`, where it
  was in divisions, and can be typed in. `50 %` next to it and the key `T`
  put it halfway between the least and the most of the signal.
- A marker at the edge of the screen that is pointed at or dragged tells
  what it is at: the trigger level in volts, the position of a channel in
  divisions and in volts.
- `Single` and the key `S` take one capture while running too: before,
  it had to be stopped first.
- The measurements of a channel that clips are red, and so are those of
  the math trace then: all but the times of the period. `Vpp` is told as
  `>` what is left of it.
- `Time`, `XY` and `Spectrum` are in the toolbar, where they were below
  the screen after `View`. Below the screen `Measure`, `Smooth`, `Retain`,
  `Histogram` with its `Log`, and `Clear` are one row, the cursors the
  rows below it, and what the histogram found a row of its own. `XY` has
  no rows of cursors.
- `Math` is a section of the panel after the channels, and is there, and
  says why it is not shown, with a channel off. `Test signal` is a line of
  `Device`, which is open as it comes. A channel that is off shows
  `Enabled` alone.
- `Presets` and `Export`, a menu that has `CSV…` and `PNG…`, are at the
  right of the toolbar, before `⚙` and `?`, and the captures a second at
  the right of the status bar.
- What is told when a control is pointed at is a few lines, of what it
  is and what to choose, where it was half a screen for `Acquire`, `ADC`
  and `Calibrate zero`: the rest is in README. `Acquire` tells each of
  its three where it is chosen.
- The hover texts, the keys and mouse help, the hints of the status bar
  and the descriptions of the MCP tools are in plain technical English,
  with the usual terms: Nyquist, aliasing, leakage, LSB.
- So are `--help`, `--version`, which says `bundled firmware`, and the
  errors of the MCP server: each says what is wrong and what to call or
  change.
- The markers of the spectrum are on the highest peak and on twice its
  frequency, and stay with them, until one is dragged: before, they
  started at a quarter and at half of the span, where nothing is. `To
  peak` puts them back.
- With no device the traces of the last capture are dim: before, they
  looked as they do while it comes in, next to a grey `OFFLINE`.
- The zoom goes down to the time base that leaves it 50 samples of the
  screen, not further: beyond that it showed three samples and the curve
  between them.
- On Windows the window is drawn with Direct3D 12 where the GPU has it,
  then with OpenGL, and with Vulkan last, which came first before: with
  an Intel UHD 620 the program started and showed no window. The
  environment variable `WGPU_BACKEND` chooses one of them, as before.

### Fixed

- Memory use grew by about 1 KB at every change of the settings, or
  `Connect`, with `Retain` on.
- The Windows build starts on an install without the Visual C++
  redistributable: before, it failed there with `VCRUNTIME140.dll` missing.
  The C runtime is linked into the `.exe`.
- In `XY` the state, `TRIG`, was drawn over the sample rate in the header
  of the screen.
- No trigger point marker on the samples that roll: they have no trigger.
- `Run` pressed while a single capture was under way could leave the
  window saying it had stopped, with the captures going on.
- A fault in the part of the program that has the device is told in the
  window, which says it is not connected: before, it went on saying it was
  running.
- Blocks that come short again and again are an error, not a window that
  says it is running and shows nothing new.
- A read the system does not give back when it is taken back no longer
  keeps the program from going on, or from ending.
- With CH2 on, CH1 turned off and on again while the samples roll had
  its samples of before right next to the new ones, until a screen had
  passed.
- Zeros forgotten or found: a level that stays had a step in the samples
  that roll, and the histogram and the retained traces kept the captures
  made with the zeros before.
- `acquire` of the MCP server with `single` or `auto` answered as done
  when capturing was stopped, or failed, before the capture came or Auto
  was through: that is an error now.

## [0.1.0] - 2026-12-05

### Added

- A scope for the Hantek DSO-6022BE and DSO-6022BL and the Voltcraft
  DSO-2020, with the open firmware of Ho-Ro, uploaded at every plug-in, and
  the calibration of the EEPROM.
- Two channels, their scales and positions, DC and, with the AC
  modification, AC coupling; time bases of 100 ns to 10 s, the slow ones
  rolling; the test signal of the calibration output.
- Trigger on either channel, on a rising, falling or either edge, in the
  modes `Auto`, `Normal` and `Single`.
- `Acquire`: `Sample`, `Hi-res` through a CIC filter, or `Peak detect`.
- `Auto`, which finds settings that show the signal.
- sin(x)/x interpolation.
- Measurements, time and voltage cursors, and `Retain`, the traces of the
  captures before, faded or graded in colours.
- The views `Time`, `XY` and `Spectrum`, the last with `Points`, `Average`
  and `Span`; a math trace of the sum, difference or product of the
  channels.
- Saving the screen as CSV and PNG.
- Keys for what is used most; settings and the window remembered between
  runs; `--connect`, `--run` and `--auto`.
- The version in the title bar, `--version`, and under `Device` the
  versions of the program and the firmware, the USB ID of the device, and
  `Copy info` for a bug report.
- Builds for Linux x86_64 (glibc 2.35 or newer), Windows x86_64 and macOS
  on Apple silicon and Intel, the last as an application, `Rusty6022.app`,
  and a release of them on a tag.

[Unreleased]: https://github.com/anarsoul/rusty6022/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/anarsoul/rusty6022/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/anarsoul/rusty6022/releases/tag/v0.1.0
