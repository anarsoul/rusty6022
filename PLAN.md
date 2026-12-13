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
  the default; a CIC filter since, see below) and `Sample` (the first of
  them alone).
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

## Hi-res with a CIC filter, Peak detect

The mean of the R samples the device takes for one lets through what is
too fast, 13 dB down at best: a stream of bits at some MHz buries the
audio in it at 5 ms/div.

- [x] 1. `decimate.rs`: a CIC decimator of order N (2 to 4, 3 as it comes),
      integrators at the rate of the device, combs at that of the samples,
      in `i64`, divided by R^N. Below R = 4 the plain mean. One for each
      channel, taking the samples as they are read: no seams between the
      reads of the samples that roll. The first N - 1 samples after a start
      are dropped, and a block reads as many more.
- [x] 2. Acquire: `Sample`, `Hi-res`, `Peak detect`. Peak detect keeps the
      least and the most of the R samples next to their mean, drawn as a
      band behind the trace; Min, Max and Vpp are of the band.
- [x] 3. The trigger is found in the filtered samples, with the hysteresis
      there is: in Hi-res those shown, in Peak detect the same filter next
      to the band, and the place found is put right by the delay of the
      filter, (N - 1)(R - 1)/2 samples of the device later than the mean.
- [x] 4. The spectrum is of the samples as Acquire made them. What the
      header tells of aliasing is of the filter with Hi-res, of the inputs
      without. Hi-res tells its resolution there: 8 + log2(R)/2 bits.
- [x] 5. The order of the filter in the controls and in `gui.conf`.
- [x] 6. Tests: a 1 kHz sine with a large 4 MHz square at N = 1, 2, 3; one
      block against many small ones; a step lands on the trigger point.
      On the device: the PDM stream at 5 ms/div. A steady tone was not
      tried.

Not planned: a FIR against the droop of the filter in its passband, at
most N x 3.9 dB at half the rate of the samples.

## CI

`.github/workflows/ci.yml`, on every push and pull request, as hanteker has
it.

- [x] 1. `check`, on Linux: `cargo fmt --check`, clippy with warnings as
      errors, the tests.
- [x] 2. `build`: the release build for Linux x86_64 (on Ubuntu 22.04, for
      an older glibc), Windows x86_64, macOS arm64 and x86_64. On Linux the
      libusb of the system; elsewhere the one libusb1-sys builds into the
      program.
- [x] 3. Artifacts: `rusty6022.exe` for Windows, a tarball of `rusty6022`
      for the others, as artifacts lose the executable bit.
- [x] 4. README: where the programs come from, and what Windows needs to
      let libusb at the device.

- [x] 5. Releases: on a tag `v*`, once all of that passed, a GitHub release
      of the programs, named for version and target, with the section of
      `CHANGELOG.md` for the version as notes. Artifacts are for those
      logged in to GitHub only, and for 90 days: no link to give on a
      forum.

Not planned: a universal binary, signing. The `.app` bundle was not
planned either, and is now: see 13 under the first release.

## CPU use

Measured on a DSO-6022BE, release build, 1 µs/div, Hi-res, one channel:
the window thread takes 40 to 50 % of a core, the USB thread 6 to 18 %.
The window draws 60 times a second and takes 240 captures a second, each
worked through in full. Of a second of the window thread, in ms:

| what                                             | ms         |
|--------------------------------------------------|------------|
| `decode`, nearly all of it the sin(x)/x curve    | 55 to 150  |
| `looks_aliased`                                  | 20 to 50   |
| `Retained::add`, also when the view is not Time  | 90 to 120  |
| `Retained::image` and `most`, Time view          | 150 and 70 |
| the spectrum, Spectrum view                      | 140        |
| egui outside `ui`: the lines of 10000 points     | about 150  |

- [x] 1. `screen::interpolate`: the weights of the kernel once for each of
      the `step` places between two samples, not two sines for each tap of
      each point.
- [x] 2. Of the captures that came since the window was last drawn only
      the last is decoded and checked for aliasing. All of them are still
      counted, and with retention all of them still go into the picture.
- [x] 3. `Retained`: fading as one factor kept beside the weights, not a
      pass over every cell with each capture. `most` only for the graded
      picture. The image skips the rows nothing is seen in, and rounds
      without a call.
- [x] 4. The spectrum: the window and the turns of the transform once for
      all the pieces, the turns from a table, and a spectrum only of a
      capture that has none yet, not with every draw.
- [x] 5. A line of more points than the screen has pixels across is drawn
      as the least and the most of each pixel.
- [x] 6. `measure::cycles`: the fall of each period found from where the
      one before was, not from the start: a millisecond of noise.
- [x] 7. Retention that fades is left out while the view is XY or
      Spectrum, where it is not shown. `∞` goes on there.
- [x] 8. Measured again, on the device.

The window thread after, the same way: Time without retention 23 % (was
41), Time with retention of a second 39 % (was 48), Spectrum 36 % (was 44
to 51). The USB thread is as it was.

What is left, of a second of the window thread in ms: the spectrum 140
(18 transforms of 2048 with each draw), the image of the retained traces
160, the measurements 30, egui for the controls and outside `ui` about
160. The governor keeps the clock slow at this load: the same code is two
to three times as fast in a benchmark.

Not done: both spectra of two pieces from one transform, which halves
them; drawing fewer than 60 times a second, which halves all of it.

Seen on the way, and so on the device: the mean of spectra started anew
when more than one capture came between two draws (`captures != last + 1`
in `spectrum_view`), so above 60 captures a second it was never of more
than one: as noisy with 64 as without. It is now of the captures that are
drawn, and starts anew only when what it is of changes or the spectrum is
shown again after another view.

## Review

A reading of all of the code found these; each is a commit of its own,
but the first, which a pull request put right.

- [x] 1. The mean of spectra: with more captures than draws it found a gap
      between two draws, started anew and was never of more than one (seen
      under CPU use above). Put right by pull request #1.
- [x] 2. `open_with` with `reload`: the device is back when one is there at
      another address, on the same port where that is known. A fixed wait
      and the first device of the right kind took the one that had not left
      yet, or another scope on the bus.
      Checked on a DSO-6022BE: `probe` on a device without firmware, then
      `probe --reload` three times: back each time, at a new address.
- [x] 3. The worker: an error after which the device does not take a stop
      either is an unplugged device, whatever the error was. Unplugged in
      the middle of a read it may be an I/O error, and the window went on
      saying it is connected.
      Checked on a DSO-6022BE: unplugged while capturing both channels at
      1 ms/div, the read failed with an I/O error, not with `NoDevice`: the
      window says the device was unplugged and is not connected.
- [x] 4. `gui.conf` is written to a file beside it and renamed over it: a
      program ended while writing it left half of it.

## First release, 0.1

Tested on a DSO-6022BE under Linux, macOS and Windows. On Windows Zadig had
to install WinUSB twice, as for OpenHantek6022: for the device before it
has the firmware and for it after.

- [x] 1. README, Windows: the two steps of the driver, with the IDs of the
      device before and after the firmware, as the images have them in
      their device descriptors: `04B5:6022` of the 6022BE image, which the
      DSO-2020 gets too, `04B5:602A` of the 6022BL one. Nothing to do with
      the driver of OpenHantek6022. A device found, given the firmware and
      lost is one without the second step.
- [x] 2. README, Tested: Linux, Windows x86_64 and macOS on Apple silicon,
      with a DSO-6022BE; the build for macOS on Intel, the 6022BL, the
      DSO-2020 and the AC modification untried.
- [x] 3. Releases from tags: under CI, 5. `CHANGELOG.md`, in the format of
      Keep a Changelog.
- [x] 4. Linux on Ubuntu 22.04: glibc 2.35 or newer, which the README
      tells.
- [x] 5. macOS: both, aarch64 and x86_64, as two archives. One universal
      binary would be one download less and twice the size of each.
- [x] 6. Versions: `--version`; under `Device` the version of the program
      and, connected, the device, its firmware and its USB ID; `Copy info`
      with these and the system. On Windows `--version` and `--help` take
      the console of the command line, as the program has none of its own.
      Not tried on Windows.
- [x] 7. The firmware: the images are byte for byte those of the tag 2.10.9
      of Hantek6022API, commit `fc1432c`. The README and `firmware.rs` say
      so.
- [x] 8. Discoverability. The `Cargo.toml`s have keywords, categories, the
      repository, and `publish = false`: not on crates.io while the library
      API changes. The GitHub topics hantek6022, hantek, oscilloscope, egui,
      rust, usb, fx2, set on the repository by its owner.
- [x] 9. README: a pair of screenshots of the same PDM signal at a slow
      time base, `Sample` against `Hi-res` with a CIC filter of order 3: the
      sound coming out of the stream of bits: 4 MHz PDM at 2 ms/div,
      100 mV/div. With them `Sample` at 1 µs/div and at 2 ms/div, with
      `Retain` and with `Retain` and `Graded`, and why the bits are not
      square.
- [x] 10. Before the tag, on the device: an hour with `Retain` and
      `Spectrum`, watching the memory; unplugged and plugged in again while
      running. The results here. A laptop put to sleep with the scope
      connected is not tried.

      The hour, under Xvfb on Linux, with the PDM signal: 1 µs/div,
      `Hi-res`, `Retain` of a second, graded, 16384 points, the view
      turned between Time and Spectrum every five minutes. 168 captures a
      second in Time, 146 in Spectrum, to the end. The memory of the
      program's own, `RssAnon`, 47 to 53 MB, its heap 29 to 34 MB, 48 MB
      at the end: nothing grows. The threads 39 all along. `VmRSS` is
      about 365 MB, nearly all of it the libraries of the graphics
      drivers, mapped from files: NVIDIA's, LLVM and Mesa's.

      On the desktop, Wayland: `RssAnon` 38 MB, 18 threads, the same
      libraries. Unplugged while running: the status bar says `Error: The
      device was unplugged.`, the program goes on. Plugged in again,
      `Connect` gave it the firmware and `Run` captured. The threads 18 and
      the memory 36 MB after.

- [x] 11. A release candidate first, `v0.1.0-rc1`, to try the release of
      the CI before the one that counts. A tag with a pre-release part,
      `-rc1`, makes a pre-release on GitHub: the `Cargo.toml`s are checked
      for the version without it, `0.1.0`, and the notes are the section of
      `0.1.0` or, while there is none, `Unreleased`. The program tells
      `v0.1.0-rc1` already, from `git describe`. A plain tag is as it was.
      `AGENTS.md`, under Releases, says so. Nothing for `CHANGELOG.md`: it
      is not a change its user sees.
- [x] 12. `main` and the tag pushed; the run watched; the pre-release
      looked at: its files, their names, the notes, and the programs from
      it run.
- [x] 13. macOS: an `.app`. The bare program, opened from Finder, is
      opened in Terminal, whose window comes up beside the program's: seen
      with `v0.1.0-rc1`. In a bundle Finder starts it as an application.
      - `rusty6022_gui/assets/Info.plist`: the name, `Rusty6022`, the
        identifier `io.github.anarsoul.rusty6022`, the executable, the
        icon, high resolution, macOS 11 at least; the version put in by
        the CI.
      - `rusty6022_gui/assets/icon.icns`, made from the SVG at 16 to 1024
        pixels, as the PNG and the ICO are. The PNG of 256 is too small
        for a Dock of today.
      - CI, the macOS builds: `Rusty6022.app/Contents/` with `MacOS/rusty6022`,
        `Resources/icon.icns` and `Info.plist`, signed ad hoc as a whole
        (`codesign -s -`: the linker signs only the program, and a bundle
        whose seal does not match is refused on Apple silicon), packed with
        `ditto` as `rusty6022-<version>-<arch>-macos.zip`, which Finder
        opens.
      - README: the files, the quarantine with `xattr -dr` of the bundle,
        the options through `Rusty6022.app/Contents/MacOS/rusty6022`.
        `CHANGELOG.md`: the build for macOS is an `.app`.
      - Tried: the bundle checked in the CI with `codesign --verify` and
        `plutil -lint`; a `v0.1.0-rc2` for the user to open on macOS.

      `v0.1.0-rc1` to `rc3`: pre-releases with the four files, named for
      the version and the system, and the notes of `Unreleased`. The build
      for Linux from it run here with the device: `--version` tells
      `v0.1.0-rc1`, glibc 2.35 is the newest it needs. `rc1` on macOS
      opened Terminal beside it: 13. `rc2` on Windows forgot `Smooth`: 14.
      `rc3` tried by the user on Linux, Windows and macOS: all well, the
      `.app` opened from Finder alone.
- [x] 14. `Smooth` remembered between runs, as `Retain` is: seen on
      Windows with `v0.1.0-rc2`, and so everywhere, as `State` did not have
      it. `smooth` in `gui.conf`, on when it is not there; the test of the
      state there and back with it off; the README among what is
      remembered.

Then: `CHANGELOG.md`'s `Unreleased` to `0.1.0` with the date, its links,
and the tag `v0.1.0`.

## Not done

- Checked on a DSO-6022BE only. The 6022BL, the DSO-2020 and AC coupling on
  a modified device are as the protocol document has them, untried.
- Calibration: the one in the EEPROM is used, there is no way to make one.
- The isochronous interface, and capturing without gaps between blocks.

## Calmer measurements

The measurements changed with every capture shown, up to 60 times a
second: too fast to read. Large scopes show them a few times a second.

- [x] `measure::Readout`: the values of each row of measurements, gathered
      from the captures shown and given out as their mean three times a
      second. A value that some captures have and others not is the mean
      of those that have it; none if none had it. Frequency is of the mean
      period.
- [x] The first capture after a pause is shown at once, and so are the
      values after a change of the settings or of the math: these start
      anew, values of other settings are not mixed in. A capture that waits
      to be shown asks for a draw when it is due.
- [x] Only the captures that are shown count: the others are not decoded,
      at hundreds a second that was most of the work of the window.
- [x] README: the measurements are the mean of three times a second.
- [x] The peak told below the spectrum the same way, with a `Readout` of
      its own: its frequency and level. It starts anew when the settings,
      the trace the spectrum is of, its volts to the division, the math,
      `Average` or `Points` change. The mark on the graph stays with the
      line drawn.
- [x] README: the peak is told as the measurements are.

## Span of the spectrum

The spectrum always went up to half the sample rate: 7.5 MHz from the
fastest time base up to 50 µs/div with both channels. That is right for
what the samples hold, and frequencies folded down from above show where
they are; but a part of it is to be looked at closer, as large scopes do
with their span.

- [x] `Span`, next to `Points`: `Full`, up to half the sample rate, or a
      span of 1-2-5 Hz from 0 Hz, 10 Hz to 10 MHz. Offered are those below
      half the rate and no less than a hundredth of it; one that is not
      below half the rate shows all, as `Full`. Hz, not a part of the rate:
      a span stays as it is when the time base changes.
- [x] The labels of the frequencies are of the span; the peak told and
      marked is the highest in it. A change of the span starts the peak
      readout anew.
- [x] Remembered in `gui.conf`, as `Points` is.
- [x] README.

## Less work for each capture, from hanteker

The last three commits of `develop` of hanteker that make the window
thread work less. Of them `measure::cycles` and the weights of the
sin(x)/x curve are here already, and so is fading as one factor of the
retained traces.

- [x] 1. The worker asks for a draw a millisecond later, not at once: egui
      draws twice for a request to draw at once, so the window was drawn
      twice for every capture. 1 ms/div, 38 captures a second: drawn 60
      times a second before, 41 after; 2 ms/div, 20 captures: 42 and 23.
      Above 60 captures a second the window is drawn 60 times either way.
- [x] 2. `Retained`: the rows any trace passed are kept, and only those are
      gone through and sent to the texture, with `set_partial`. The
      colours from a table of steps of the weight, not a logarithm or a
      square root for each cell. The passes of all layers summed once.
      The texture is dropped when the picture is cleared, not only when
      it is next drawn: a capture that comes in between would leave the
      rows of the traces before it on the screen.
- [ ] 3. Not done: the spectrum of a count that is no power of two by the
      way of Bluestein. In hanteker a capture is 1200 samples, done one
      frequency at a time; here a block is 20000 and its pieces are a
      power of two, all through the fast transform already. It is only of
      use with fewer samples than `Points`, rolling, 10000 at most: there
      it would take all of them, not the 8192 in their middle, and that
      took the window thread from 18 % of a core to 27 % (100 ms/div,
      `Points` 16384). The user chose to leave it out.
- [x] 4. Measured before and after, on the device: the window thread, at
      2 µs/div, Hi-res, one channel: Time, Time with retention of a second,
      graded and not, XY, Spectrum.

The window thread, DSO-6022BE, 2 µs/div, Hi-res, one channel, 240
captures a second, 10 s each:

| view                                | before | after |
|-------------------------------------|--------|-------|
| Time                                | 19 %   | 20 %  |
| Time, retention of a second         | 44 %   | 35 %  |
| Time, retention of a second, graded | 54 %   | 38 %  |
| XY, both channels                   | 20 %   | 19 %  |
| Spectrum, `Points` 2048             | 32 %   | 32 %  |

At this many captures the window is drawn 60 times a second either way:
step 1 shows below 60 captures a second, see there.

## The row of the views with one channel, and the peak on the graph

With `Span` and `Average` the row of the views has no room left for the
peak readout: it is cut off at the right edge of the window. And `Math`
and the choice of what the spectrum is of offer what is not there when a
channel is off.

- [x] 1. The peak readout is drawn on the spectrum graph, in the top right
      corner inside the grid, in the colour of its mark and on the
      background, not in the row below: it fits whatever the width, and
      a PNG of the screen has it.
- [x] 2. `Math` is shown only with both channels on: the math trace needs
      both. What it was set to is kept for when they are.
- [x] 3. `Of` offers the channels that are on, and `Math` if it is on and
      both channels are. With one choice it is not shown: the caption of
      the graph tells what the spectrum is of.
- [x] 4. README.

## Retention: the cells of the picture

Profiled with perf, DSO-6022BE, 500 ns/div, Hi-res, one channel, about 58
captures a second: retention of a second takes the window thread from
20 % of a core to 33–38 %. A third of the window thread is
`Retained::image`, nearly all of it giving the cells of the rows a trace
passed their colours one by one.

- [x] 1. `Retained::image` goes through the cells in blocks of 16. A block
      that holds nothing to be seen is passed over, which is told by a
      comparison of all its cells at once. On the device that passes over
      little: of the rows the trace passed a third of the cells and four
      blocks in five hold something, the trace being noisy. What took the
      time there was the question whether a cell is seen, a branch taken
      at random. So `Steps` has a value for nothing below the least that
      is seen, and the steps of the cells of a block are worked out
      together, with no branch, in vector instructions; only their
      colours are looked up one by one. The picture is the same to the
      bit: a scene of two channels, 40 captures, graded and not, compared
      before and after.
- [x] 2. Making the buffers of the picture anew with each capture costs
      nothing worth keeping them for: the kernel is 3.6 % of the window
      thread, nearly all of it the graphics driver, and `malloc` and
      `free` are 1 %. Nothing done.
- [x] 3. Measured before and after, on the device, the same way.

`Retained::image` went from 21 % of the samples of the program to 11 %.
The window thread, % of a core, 12 s each, three runs:

| retention of a second | before   | after    |
|-----------------------|----------|----------|
| off                   | 15–20 %  | 19–20 %  |
| on                    | 33–38 %  | 32–34 %  |
| on, graded            | 36–39 %  | 32–34 %  |

What is left of retention is `Retained::add` (about 10 % of the window
thread), the rest of `image`, and the texture sent to the GPU (about 4 %).

## The start of a block, in bytes

On a PDM signal (a 4 MHz bit clock), 500 ns/div, one channel at 30 MS/s,
graded retention showed now and then a trace off the others. Not at 15 MS/s
with two channels. Blocks read raw from a DSO-6022BE, 300 of each, and the
phase of the bit clock followed through each: it jumps where samples are
missing, and the jumps are at the ends of USB packets.

| bytes from the start | 30 MS/s, 1 ch | 24 MS/s, 1 ch | 15 MS/s, 2 ch |
|----------------------|---------------|---------------|---------------|
| 2048                 | 228           | 220           | 202           |
| 2560                 | 24            | 7             | 10            |
| 3072                 | 4             | 0             | 0             |
| 3584 to 7680         | 0             | 0             | 0             |
| each 512 later, about| 7             | 7             | 10            |

What comes first after a start is not next to what follows it, counted in
bytes and not in samples. The samples dropped are 2528 of each channel:
5056 bytes with two channels, past all of it, but 2528 with one, and the
jump at 2560 then comes 32 samples into the block: at 500 ns/div about one
division, right where the trigger is put. The jumps later in a block are
rarer and far from the screen; they are the gaps the protocol document
tells of, and nothing is done about them here.

- [x] 1. Lib: `protocol::SETTLE_BYTES`, 4096: what is dropped after a
      start, of all channels together. `gross_samples` takes the channels
      and drops at least that; with two channels it asks for as many as
      before. The roll drops the same bytes.
- [x] 2. The protocol document and AGENTS.md: what the start of a block
      is.
- [x] 3. Checked on the device: no jumps in the first samples kept, at
      30 MS/s with one channel. 600 blocks more: jumps after 2048 bytes in
      433, after 2560 in 25, after 3072 in 6, and none in the first 1024
      samples kept.

## The read waiting before the start

The jump after 2048 bytes may be of the host and not of the device: 2048
bytes are the four packets of the FX2's FIFO, quad-buffered, full 68 µs
after `E3 01` at 30 MS/s, and the bulk read is sent only after the start
was answered. If the GPIF overruns until the host polls, a read that waits
before the start would have no jump there.

- [x] 1. A grabber, in the scratchpad and not in the repository: blocks raw
      from byte 0, three ways. As now: start, then read. Read first: the
      read on a thread, `E3 01` a millisecond after it went out. Queued:
      libusb's own async transfers, sent before the start and sent again as
      each comes back. Before a read that waits, the device is stopped and
      what its FIFO holds is read away: it is always 2048 bytes, four
      packets, and a read sent while it still samples gets the old run.
- [x] 2. An analysis: the phase of the PDM bit clock, 4 MHz, for each
      packet of 512 bytes, as the mean of the edges in it. Between packets
      it varies by less than 0.1 samples; a jump is more than 0.3. The old
      blocks of 2d3996b give 276, 26 and 5 blocks of 300 with a jump after
      2048, 2560 and 3072 bytes, as was found then.
- [x] 3. Measured on a DSO-6022BE, 480M on an xHCI port, 300 blocks of
      24576 bytes with one channel and 45056 with two, each way:

| way                  | rate      | jump before 4096 (2048, 2560, 3072) | later, per 100 KB | blocks without |
|----------------------|-----------|-------------------------------------|-------------------|----------------|
| start, then read     | 30 MS/s   | 282 (279, 16, 2)                    | 5.20              | 8              |
| again                | 30 MS/s   | 273 (270, 25, 3)                    | 4.65              | 16             |
| read first           | 30 MS/s   | 74 (34, 42, 6)                      | 2.00              | 162            |
| queued, 8 x 16 KB    | 30 MS/s   | 78 (33, 46, 10)                     | 1.52              | 175            |
| queued, 4 x 64 KB    | 30 MS/s   | 73 (27, 50, 5)                      | 3.33              | 141            |
| queued, 32 x 4 KB    | 30 MS/s   | 74 (36, 43, 4)                      | 0.78              | 217            |
| queued, 64 x 4 KB    | 30 MS/s   | 62 (26, 39, 1)                      | 0.12              | 234            |
| queued, 64 x 2 KB    | 30 MS/s   | 74 (32, 46, 9)                      | 0.05              | 225            |
| start, then read     | 24 MS/s   | 277 (276, 11, 0)                    | 6.32              | 13             |
| read first           | 24 MS/s   | 54 (36, 22, 0)                      | 2.72              | 157            |
| queued, 8 x 16 KB    | 24 MS/s   | 48 (28, 21, 2)                      | 1.78              | 191            |
| queued, 32 x 4 KB    | 24 MS/s   | 34 (20, 19, 1)                      | 1.28 (3 blocks)   | 265            |
| start, then read     | 15 MS/s x2| 247 (245, 13, 3)                    | 7.84              | 9              |
| read first           | 15 MS/s x2| 60 (21, 39, 5)                      | 4.99              | 95             |
| queued, 8 x 16 KB    | 15 MS/s x2| 69 (30, 40, 5)                      | 1.72              | 149            |
| queued, 4 x 64 KB    | 15 MS/s x2| 53 (22, 34, 4)                      | 5.57              | 84             |
| queued, 32 x 4 KB    | 15 MS/s x2| 63 (22, 41, 3)                      | 0.07              | 229            |
| queued, 64 x 2 KB    | 15 MS/s x2| 65 (34, 31, 7)                      | 0.01              | 234            |

- [x] 4. The jumps at the start do not go: a read that waits makes them
      four times rarer, in one block of four or five, and no smaller
      transfers or more of them do better. They are where four or five
      packets are full, 68 to 85 µs at 30 MB/s: the host comes to a
      waiting read so late, as if it asked an endpoint that said NAK only
      once a microframe. That is of the host controller and not to be
      helped from here, nor by the firmware: the FIFO of EP6 is already
      the most a bulk endpoint of the FX2 can have. A bulk packet at high
      speed is 512 bytes, a buffer holds one packet whatever its size, and
      four buffers are the most (EZ-USB TRM 001-13670, Table 8-1, 1.17 and
      EPxCFG). While the FIFO is full the GPIF waits (10.4.3.1) and the
      ADC goes on. So `SETTLE_BYTES` stays 4096: jumps are seen up to
      3584. The ADC needs none of it: on this signal the first sample of a
      block is as good as any, in the levels of each packet and in the
      first samples.

What was not looked for and was found: the jumps later in a block, the
gaps of the bulk reads, are many, in half the blocks read as now and in
three of four with two channels, and nearly all go when the read is many
small transfers that wait in the queue. Not done here: it needs the async
transfers of libusb, which rusb does not have, so another crate or unsafe
code of our own.

## Queued reads with nusb

Many small transfers waiting at once all but end the gaps in a block. rusb
has no async transfers; nusb has them, in pure Rust, on Linux, Windows
(WinUSB, as libusb needs too) and macOS. Two USB crates on one device do
not go, so the library moves to nusb whole, and libusb goes from the build.

The early jump is there whatever is done, and its 4096 bytes are dropped
anyway: the transfers need not wait before the start. Sent after it there
is nothing old to tell from the new, and no stop and drain before each
block.

- [x] 1. The scratch grabber on nusb: one big transfer, 64 of 2 KB sent
      before the start (stopped and drained), and the same sent right
      after it. 300 blocks of each at 30, 24 and 15 MS/s. Wanted: no jump
      at or after 4096 bytes from the start that the old way did not have,
      and the gaps later on as rare as with libusb. And the library as it
      is now, `start` and `read`, as the GUI has them:

| way                      | rate       | jump before 4096 (2048, 2560, 3072) | later, per 100 KB | blocks without |
|--------------------------|------------|-------------------------------------|-------------------|----------------|
| one big transfer         | 30 MS/s    | 274 (274, 15, 6)                    | 1.77              | 21             |
| 64 x 2 KB before start   | 30 MS/s    | 96 (40, 54, 7)                      | 0                 | 204            |
| 64 x 2 KB after start    | 30 MS/s    | 272 (268, 29, 3)                    | 0.02              | 28             |
| the library              | 30 MS/s    | 267 (265, 14, 3)                    | 0                 | 33             |
| one big transfer         | 24 MS/s    | 268 (268, 9, 0)                     | 3.67              | 24             |
| 64 x 2 KB before start   | 24 MS/s    | 65 (38, 27, 0)                      | 0                 | 235            |
| 64 x 2 KB after start    | 24 MS/s    | 222 (222, 6, 0)                     | 0                 | 78             |
| the library              | 24 MS/s    | 218 (217, 9, 0)                     | 0                 | 82             |
| one big transfer         | 15 MS/s x2 | 246 (245, 14, 0)                    | 5.67              | 25             |
| 64 x 2 KB before start   | 15 MS/s x2 | 69 (36, 33, 6)                      | 0.01              | 231            |
| 64 x 2 KB after start    | 15 MS/s x2 | 251 (246, 18, 3)                    | 0                 | 49             |
| the library              | 15 MS/s x2 | 256 (250, 23, 0)                    | 0                 | 44             |

      Sent after the start, the transfers give the early jumps as before,
      never past 3072, and no gaps later: in the 900 blocks of the library
      none. Before the start would make the early jumps rarer, which is of
      no use with 4096 bytes dropped, and costs a stop and a drain that
      waits for its timeout every block.
- [x] 2. Lib: `rusb` for `nusb`: finding the device, the firmware upload,
      the requests, the calibration, the serial. `read` keeps a queue of
      small transfers out until the block is full and cancels the rest;
      the size and number from 1. Errors as before: device gone, timeout.
      `start` sends them, `read` sends each again, a request takes them
      back. A transfer is of about a millisecond of samples, 512 to 2048
      bytes: one comes back only when full, and at 20 kS/s 2 KB would be
      100 ms. What talks to the device takes `&mut self`: an endpoint of
      nusb is used so.
- [x] 3. GUI: what it uses of the library stays; the roll reads through the
      queue too, which then is kept out between reads, so that nothing is
      lost between them.
- [x] 4. CI and README: no libusb to install or build. The protocol
      document and AGENTS.md: reads are queued, and why.
- [x] 5. Checked on the device: probe, the grabber's numbers through the
      library, the GUI under xvfb with `--run`, unplugging while it runs.
      Done: the probe, with the firmware uploaded through nusb after a
      plug-in; the library's blocks, in the table of 1; the GUI at 500
      ns/div, 170.9 captures/s where the build with rusb has 165.6, and
      rolling at 200 ms/div. Unplugged while it ran, by the user.

## The overshoot of the PDM edges

At 10x on the 6022BE every edge of the PDM has an overshoot; at 1x there
is none. A scope of 70 MHz (a Hantek 2C72) shows the same bits square at
10x and as smooth at 1x, and the probe, compensated on the 6022BE's own
calibration output, gives a flat 1 kHz square. So the overshoot is of the
input of the 6022BE, brought out by fast edges; at 1x the probe lets
through only up to about 6 MHz.

- [x] 1. Docs: the README says so where it explains why the bits are not
      square, with a screenshot of the same bits through a probe at 1x,
      `Smooth` off, with the settings the user has.
      Taken under Xvfb with the user's `gui.conf`: 1 V/div, 500 ns/div,
      `Hi-res` of order 3, `Retain` of a second, graded.

## The zoom, more measurements, the spectrum

Four things a scope is used for often that this has not, in the order
they are to be done: the zoom, more measurements, the scale and window of
the spectrum, and cursors on the spectrum. The scale comes before the cursors: these read levels in the unit it chooses. Each
step one commit, with its tests, the README and a line under `Unreleased`
in `CHANGELOG.md` where the user sees it.

### The zoom

A capture is looked at whole and in part at once: the screen as it is, and
below it a part of it larger. Large scopes have it as a second, faster time
base. A block is 20000 samples and the screen shows 10000 at most: at the
slow time bases the zoom has samples of its own to show, at the fast ones
the sin(x)/x curve.

- [x] 1. `screen::decode_zoom` takes the time base and the place of the
      zoom as arguments, not from `Settings`: the zoom is the same capture
      decoded once more, with its own. `decode` is it without a zoom. Tests: the same traces as before
      for the settings; a zoom of the middle has the samples of the middle.
- [x] 2. `Zoom` under `Horizontal`, next to the time base it goes with,
      for `Time` alone, and the key `Z`. The screen
      is shared: the whole above, the zoom below, a third of the height and
      two thirds, as the scopes have it. The zoom has its own time base,
      1-2-5 from the one faster than that of the screen down to 100 ns, and
      ten divisions; its caption tells it. On the screen above, the part
      the zoom shows is a band, brighter than the rest, to be dragged; a
      double click centres it. What is beyond the screen above is not
      shown: the band stays on it.
- [x] 3. In the zoom the traces as on the screen: the math trace, the band
      of `Peak detect`, the dots of the samples, `Smooth`. The time cursors
      where their times fall, the voltage cursors as on the screen; they
      can be dragged on either, and so can the trigger point and the
      markers of the channels. Not the retained traces: their picture
      is of the screen above.
- [x] 4. Rolling too: the same decode, the screen from the end.
- [x] 5. The measurements stay of the screen above. The PNG is of both, the
      CSV of the screen above, as before.
- [x] 6. `Zoom`, its time base and its place remembered in `gui.conf`. When
      the time base of the screen changes, the zoom keeps its own if it is
      still faster, else the next faster; its place stays in time from the
      trigger point.
- [x] 7. Tried on the device: slow time bases with a block, rolling, and
      the fastest, under xvfb with `--run` and by the user. With the PDM:
      the bits at 2 µs/div zoomed to 500 ns, the cursors where their times
      are; 200 ns zoomed to 100 ns, the curve and the trigger point where
      the edge passes the level; the sound in Hi-res at 2 ms zoomed to
      100 µs; rolling at 200 ms zoomed to 5 ms.

### More measurements

The row of a channel has Vpp, Mean, Min, Max, RMS, Freq, Period, Duty.
Missing are those of the AC part of a signal, of its edges, and some for
audio. More of them do not fit the row: what is
shown is chosen.

- [x] 1. `Measure`, a menu of checkboxes: which measurements a row has. As
      it comes the ones there were and `AC RMS`; remembered in `gui.conf`.
      Each keeps its width, as now; the row is as long as those chosen.
      The math row has those of its four that are chosen. The menu is at
      the right end of the row of the voltage cursors.
- [x] 2. `AC RMS`: the RMS of the signal less its mean, over whole periods
      as `RMS` is. `measure::rms` gets the mean taken off. Chosen as it
      comes. Tests: a sine with an offset, a square.
- [x] 3. `Level`: of `AC RMS`, 0 dBV a volt RMS; dBu and dBm of 50 Ω as a
      choice in the menu. Of the mean `AC RMS`, not the mean of levels. Not chosen as it
      comes.
- [x] 4. `Rise` and `Fall`: 10 to 90 % between the base and the top, the
      most common levels of the lower and the upper half of the samples, or
      the least and the most if there are none; the crossings between
      samples, of the curve where `Smooth` has one. The mean of the edges on
      the screen. An edge of less than two samples is told as `< ` the time
      of two: it is not measured, the rate is too low. Tests: an edge of
      known slope, a sine, too fast an edge.
- [x] 5. `+Width` and `-Width`, from the same crossings as `Duty`: the
      width of the parts above and below the middle, of the mean period
      and duty.
- [x] 6. Not done, the user chose to leave it out: `THD`, of the spectrum of the block, the
      harmonics up to half the rate against the fundamental at the
      frequency measured; `Power` in a load of 1 to 1000 Ω, of `RMS`; and
      `Note`, the note of the frequency and how many cents off. These are
      used less.
- [x] 7. README: what each is and when it has no value.
- [x] 8. Tried on the device, with the PDM: 2 µs/div with and without
      `Smooth`, `AC RMS` as √(RMS² − Mean²), the levels in each unit of
      it, the widths adding up to the period; a rise of about 2.3 samples,
      the falls under two, told as `< 66.67 ns`. 2 ms/div in Hi-res.
- [x] 9. A row of all of them is wider than most windows. The
      measurements are a table: a column for each, its name once on top, a
      row for each trace, the values of one measurement under each other.
      What does not fit the width goes to a block of columns below, with
      its own names; the math row only in a block that has one of its
      four. The widths are of the widest values, not of those shown: the
      blocks change only with the window and the choice, and the screen
      above gets the height that is left. Not a scroll, nor buttons to
      move the row: what was chosen is all to be seen at once.

### The scale and window of the spectrum

The spectrum is 10 dB a division, its top the first ten above the largest
sine the screen takes, and the window is always Hann. Too coarse to see a
small difference, and Hann tells the level of a sine between two bins up
to 1.4 dB too low.

- [x] 1. `Scale`: 1, 2, 5, 10, 20 dB/div; 10 as it comes. `Top`: the
      level at the top, `Auto` as before, or one set; dragged on the
      left edge in steps of the division, a double click there is `Auto`.
      A second row below that of the views, for there is no room left in
      it: `Window`, `Scale`, `Top`, `Unit`.
- [x] 2. The unit: dBV as now, dBu and dBm of 50 Ω, the same choice as in
      `Measure`; one setting for both.
- [x] 3. `Window`: `Hann` as it comes, `Rectangular`, `Hamming`,
      `Blackman-Harris`, `Flat top`. Each scaled so that a sine shows at its
      level whatever the window: then only the floor of the noise and the
      width of a peak differ. The tables made for a count and a window.
      Tests: a sine in the middle of a bin and between two, each window; the
      sum of a Hann as before. The peak told is set right by the shape of
      the peak of each window, which was of Hann alone: where the ratio of
      the two highest bins puts the sine, and what it lost there.
- [x] 4. A change of any of them starts the peak readout and `Average`
      anew where it is of something else: the window does, the scale and the
      unit do not. Remembered in `gui.conf`.
- [x] 5. README: which window for what: `Flat top` for levels, `Hann` and
      `Blackman-Harris` for frequencies close together, `Rectangular` for
      what fits the piece exactly.

### Cursors on the spectrum

The cursors are of `Time` alone. On the spectrum a scope has markers: a
frequency, and the level of the spectrum there.

- [x] 1. `show_graph` gives back what was dragged, as `screen::show` does;
      the cursors drawn there, of the same colour.
- [x] 2. With `Spectrum` the row of the time cursors is of two markers:
      dragged along the frequencies, each reads its frequency and the level
      of the spectrum there, of the highest bin within a few points of it,
      so that it holds onto a peak. Then Δf and ΔdB. The row of the voltage
      cursors reads levels on the graph, in the unit of the spectrum. Their
      places are their own, in Hz, not those of the time cursors; they
      stay when the span changes, and are clipped to it. `Markers` and
      `Level cursors` there, on and off with the time and voltage cursors.
      A few points are 4: `Spectrum::peak_near`, the highest bin within
      as many bins as are in them, set right by the window if it is a peak.
- [x] 3. What they read changes three times a second, as the peak does: a
      `Readout` of their own, started anew when the peak's is. Their values
      are in the row of the peak, which also starts anew when one is
      moved: what it reads then is told at once.
- [x] 4. Remembered in `gui.conf`; README.
- [x] 5. Tried on the device, the PDM at 30 MS/s: put a little off the
      lines of the bit rate, they read 4.000 and 8.000 MHz; one dragged
      towards 12 MHz reads 12.00. A cursor of levels dragged.

## The histogram of the levels

How often the trace of each channel is at each level, as bars from the
right edge of the screen into its last division: next to the marker of the
trigger level, where it shows which levels a signal has, and between which
the trigger is to be. OpenHantek6022 has it of the last capture alone; the
scopes of Keysight, Tektronix and others gather it over the captures until
it is cleared, in a window of the screen, with a linear or a logarithmic
scale, and tell its mean and spread. At 100 ns/div a capture has 30
samples on the screen: of one alone a histogram is noise.

- [x] 1. `histogram.rs`: `Histogram`, the counts of the samples of a trace
      in fine bins over the height of the screen, 400 to the division,
      what is off the screen left out; how many captures, and the sum and
      the sum of the squares of the values, for the mean and the spread.
      Bars from it for so many rows of points: samples of `Sample` are of
      the steps of the ADC, at 20 mV/div a fifth of a division apart, and
      bars of a fixed height would be empty between them, a comb. So where
      the levels taken are few, no more than half the rows, a bar for each,
      from halfway to the level below to halfway to the one above; where
      they are many, as `Hi-res` makes them, a bar for each two rows.
      Tests: levels of the ADC, a ramp, what is off the screen, the mean
      and the spread, the log scale.
- [x] 2. Gathered of each capture shown, of the samples on the screen, or
      between the time cursors if they are on: the window of the scopes,
      without one of its own. A change of the settings, of the math, or of
      a cursor that bounds it starts it anew, and so does `Clear`. Samples
      that roll are the same ones again further left: of them, the last
      capture alone.
- [x] 3. On the screen of `Time`, over its last division, on the
      background: the bars of each trace, the math trace's too, in its
      colour, the longest as long as the division, the others to it, by
      count or by its logarithm. Above it, left of it, on the background:
      of how many captures, and the mean and the spread of each trace. Of
      the screen above the zoom, not on the zoom.
- [x] 4. `Histogram` and `Log`, next to `Smooth`; `Clear` clears it and
      the retained traces both. The key `H`. Remembered in `gui.conf`.
- [x] 5. README, AGENTS.md for the new file; tried on the device, the PDM
      at 1 µs/div: a bar of one level of the ADC for each of the two the
      bits settle at, as long as the division, the edges and the ringing
      between them, which `Log` shows; between the cursors; rolling at
      2 s/div, of the last screen. The bars go over the traces, which
      show through.

### A strip of its own

Over the last division it is hard to see: the trace is there too, in the
same colour, and in a linear scale the one or two levels of the ADC a
signal settles at are a division long, as thin as the trace's flat parts
and on them, and the rest short. The scopes of Keysight and R&S give it a
strip of its own beside the graticule.

- [x] 6. With the histogram on, the graticule is narrower and the strip is
      right of it, past the marker of the trigger level, which points into
      it: its own background, the levels of the screen as lines across,
      bars from its left edge, opaque enough to read, two channels showing
      through each other; at least 2 points high. The zoom keeps the
      whole width.
- [x] 7. `Log` is on unless it was turned off: for the trigger the rare
      levels between the common ones are what counts.
- [x] 8. README; tried on the device, the PDM at 1 µs/div with and
      without `Log`, and with the zoom and both channels. The state is
      told at the right of the whole screen, as before, so the rate left
      of it does not run into it.

Left for later: the histogram across, of the times the edges pass a level,
for their jitter; a window of levels; the median, the mode and the parts
within one, two and three spreads of the mean.

## A shorter README

The README grew with each feature, one paragraph after another, and says
some things twice: the firmware upload in `Getting it` and in `Using it`,
the 20 MHz of the inputs in three places. Fewer words, the same facts.

- [x] 1. The same sections and pictures, in the same order; the stream of
      bits gets a section of its own after what the device does, since
      the spectrum refers to it.
- [x] 2. What is said twice, once; long sentences cut, lists kept as
      lists. Nothing the user should know is dropped.
- [x] 3. The stream of bits, in time and its spectrum, with what they show,
      goes to `docs/pdm.md`; the README keeps a link to it.

## The screenshots again

The screenshots are of the program before the zoom, the table of the
measurements, the rows of the spectrum and the histogram: they are taken
again of the program as it is, of the same signals with the same settings,
under Xvfb at 1280×740 with a `gui.conf` of their own, `--run`, and
`import -window root` once `Retain` has filled.

- [x] 1. `time.png`: CH1 on the calibration output, 1 kHz, 50 mV/div,
      200 µs/div, `Hi-res`, `Smooth`, time and voltage cursors on a period.
- [x] 2. The PDM at 10x: `pdm-bits.png`, `pdm-bits-graded.png` at 1 µs/div
      and `pdm-band.png`, `pdm-band-graded.png` at 2 ms/div, 100 mV/div,
      `Sample`, `Retain` of a second; `pdm-hires.png` at 2 ms/div, `Hi-res`
      of order 3, no `Retain`.
- [x] 3. The PDM at 1x: `pdm-bits-1x.png`, 1 V/div, 500 ns/div, `Hi-res`
      of order 3, `Retain` of a second, graded, `Smooth` off;
      `spectrum.png`, 1 V/div, 1 µs/div, `Sample`, 2048 points, the mean
      of 16, `Hann`.
- [x] 4. `docs/pdm.md` and the README checked against the new pictures:
      the bits of the header, the peak, the arches and lines.

The PDM is of a sound, and what it shows changes from one moment to the
next: `pdm-hires.png` and `spectrum.png` are the ones of a series, a
picture a second, most like what the text tells. In some of the spectra a
line stands near the top of each arch, at about 2, 6, 10 and 14 MHz: 0101
over a while, of a quiet part. `Average` is not remembered: it is chosen
with xdotool. None of the pictures has the AC modification ticked, which
the device at hand does not have.

## THD

How far a sine is from a pure one: of an amplifier, a generator, a sound
card. Two measurements of each channel, `THD` and `THD+N`, as a percent
and in dB of the fundamental: `0.53 % (-45.5 dB)`.

- `THD`: the RMS of the harmonics 2 to 10, those below half the rate, of
  that of the fundamental.
- `THD+N`: the RMS of all but the fundamental, harmonics, noise and what
  else there is, of that of the fundamental.

Of the samples on the screen, as the other measurements. The period is
the one `cycles` finds; each harmonic is taken at its exact frequency, a
multiple of that, not at the nearest of the frequencies of a spectrum: a
transform at one frequency over all of the samples, weighted with
Blackman-Harris, which keeps the fundamental out of the harmonics below
-90 dB from four periods off. So at least six whole periods are needed on
the screen. The whole power, for `THD+N`, is taken with the same weights.

`Hi-res` holds down what is near half the rate: a harmonic there shows
smaller than it is. Each harmonic is set right by what the filter leaves of
it, against what it leaves of the fundamental, as `cic_response` tells;
one it holds down by more than 6 dB is not counted: what is left of it is
more noise than harmonic. Not `THD+N`, which is of what the samples have:
the filter keeps noise out, and that is what it is for.

An ADC of eight bits: a sine over the whole screen has a noise of about
0.6 % to it, so `THD+N` will not be less than that, `Hi-res` brings it
down. `THD` can be measured lower, its harmonics stand out of the noise
with many samples; the ADC is not quite linear itself, and how low it goes
is to be found on the device.

- [x] 1. `analysis::distortion`: the levels of the fundamental and its
      harmonics at their frequencies, set right by a response given, and
      the whole power; `THD` and `THD+N` of them. Tests: a sine with known
      harmonics, of a period that is not a whole number of samples, with an
      offset, quantized to eight bits; noise for `THD+N`; too few periods;
      harmonics beyond half the rate; a response that holds some down.
- [x] 2. `Measure::Thd`, `Measure::ThdN`: in the menu, not in a row as it
      comes, remembered as `thd` and `thd_n`; their hints and what they
      need when there is no value. Computed only when chosen.
- [x] 3. README and CHANGELOG.
- [x] 4. On the device: the 1 kHz square of the calibration output, whose
      THD is known, 48.3 % (-6.3 dB) of a perfect one, less with the
      harmonics above the 10th left out: 42.9 %, 9 harmonics of 1 kHz.
      Measured, `THD` and `THD+N`:

      | | `Sample` | `Hi-res` |
      | --- | --- | --- |
      | 100 Hz, 10 ms/div | 42.9 %, 48.3 % | 42.9 %, 48.1 % |
      | 1 kHz, 1 ms/div | 42.9 %, 48.3 % | 42.9 %, 48.0 % |
      | 1 kHz, 2 ms/div | 42.9 %, 48.3 % | 42.9 %, 47.7 % |
      | 1 kHz, 5 ms/div | | 42.9 %, 46.9 % |
      | 10 kHz, 100 µs/div | 42.6 %, 47.6 % | 42.6 %, 47.6 % |
      | 100 kHz, 10 µs/div | 41.0 %, 45.1 % | |

      `THD` is the same with the filter as without: what it holds down is
      set right. `THD+N` is not, and goes down with it as it keeps out the
      harmonics above the 10th, the more the slower the rate. At 10 and
      100 kHz the edges of the output, not perfect, have less of the
      harmonics. At 200 µs/div, two periods: no value, and why.
- [ ] 5. A sine of a generator or a sound card, `Sample` and `Hi-res`, at a
      few time bases; whether `THD+N` of a clean sine over the screen is
      about 0.6 %, as the README and the hint say. That is of a model of
      the ADC: steps of eight bits and a noise of 0.28 of one, as the
      device has it. 1 % was a guess. What the ADC is off from
      straight is not in it. To be done when there is a sine.

Left for later: the harmonics marked on the spectrum; SINAD and ENOB.

## A virtual device

Signals to look at without a device, or without a source of them: a
sine, a square and the PDM of a sound, made as the device would sample
them, so that all the program does with samples is done with them too:
the scales, the rates, `Hi-res` and `Peak detect`, the trigger, the
samples that roll, the measurements. For `THD` above all, which wants a
sine of known harmonics; and for trying the program out.

- `Virtual` next to `Connect` under `Device`, and `--virtual`: connects to
  a device made in the program, `Virtual 6022`. It is told the same as
  the real one and gives bytes of the ADC as it does, at the rate it is
  set to: a read takes as long as the samples it has would take to be
  sampled, and a block starts where the time is then, so blocks are not
  next to each other, as on the device.
- What each channel gets, under `Signal`, shown while it is connected:
  - `Sine`: frequency, amplitude, offset, and the harmonics 2 and 3 as
    much as `THD` asks for, in percent;
  - `Square`: frequency, amplitude, offset; the edges of an input of about
    20 MHz, a single pole;
  - `Calibration`: the square of the calibration output, 2 V, at the
    frequency `Cal` sets;
  - `PDM`: half a second of the bits of a sound, recorded from the device
    at 30 MS/s, played over and over with the edges as recorded;
  - `Off`: 0 V.
  And to each the noise of the ADC, in steps, 0.28 of one as on the
  device by default: what is left of the PDM below, less the 0.29 of
  the steps themselves. Steps of eight bits, those beyond 0 and 255
  clipped, with the calibration of a device that has none.
- The PDM. `examples/record.rs` of the library writes the bytes of
  channel 1 as they come. Three seconds at 30 MS/s of the clip have no
  gap: each edge is within 0.04 bit of a clock of 7.500435 samples. The
  bits are taken at the middle of each; the levels, and how the rising and
  falling edges go from a perfect step, a table of a sixteenth of a sample
  from 3 samples before to 15 after, are a least-squares fit to the
  samples. The edges take a sample: so small a part of a bit is a lot,
  and the clock of the bits wanders against that of the samples, by 0.04
  of a sample RMS, which the fit follows, of each 0.1 ms. The bits with
  those edges are the samples again to within 0.40 of a step RMS; on a
  clock that does not wander, 0.96, and with a table of a quarter of a
  sample, 0.89. The bits, packed, are an asset; the levels and the edges
  constants; how they were got a script next to them.
- Remembered: the signal of each channel; not whether the virtual device
  was connected.

- [x] 1. `examples/record.rs`.
- [x] 2. `generator.rs`: the signals, the ADC, the time; the PDM. Tests:
      a sine of so many steps; the time going on from a read to the next
      and jumping at a start; the PDM bits at the rate they were recorded
      at being the recording, and at another its levels.
- [x] 3. The worker: a device that is the USB one or the virtual one,
      `Command::ConnectVirtual` and `Command::Signals`.
- [x] 4. The UI: `Virtual`, `--virtual`, `Signal`; remembered.
- [x] 5. README, CHANGELOG; tried with the GUI, against the recording.

## Errors told where they can be seen

On Windows the program is of the Windows subsystem: it has no console, and
an error that ends it, of `run_native` or a panic, is printed to nowhere.
For its user nothing happens. What can end it before a window opens is
the renderer: wgpu may find no adapter it can use, in a virtual machine
of no 3D, or fail with the one it finds, with a driver at fault. Windows
11 itself has Direct3D 12 on every computer it runs on.

- `report.rs`: `fatal(text)` writes the versions, the time and the text to
  `error.log`, and on Windows shows them in a `MessageBoxW` that names the
  log. The log is where logs of the user's programs go:
  `%LOCALAPPDATA%\rusty6022\error.log`, `~/Library/Logs/rusty6022/` on
  macOS, `$XDG_STATE_HOME/rusty6022/` (`~/.local/state`) elsewhere. It is
  added to, never cut.
- A panic hook: the hook of the standard library first, as before, then
  `fatal` with the message, the place, the thread and a backtrace.
- `main`: an error of `run_native` goes to `fatal`, then is returned as
  before.
- No new dependency: `MessageBoxW` is declared as `AttachConsole` is; the
  time in UTC is made from the seconds of `SystemTime`.

- [x] 1. `report.rs`, the hook, `main`; a test of the time.
- [x] 2. README (where the log is, for a bug report), CHANGELOG.
- [ ] 3. Tried: on Linux, a panic forced and no display; on Windows,
      by the user.

## Review of the architecture and the code

A reading of all of both crates, but the tests and the drawing of
`screen.rs`; tests, clippy and the format check passed before it. Nothing
of it was tried on a device, and no fault was seen happening: they are
what the code says.

What is well as it is: the library has no UI and no threads, and reads
the EEPROM only; one thread has the device and the window talks to it over
channels; the virtual device stands in for the real one below all that is
done with samples; the numbers (CIC, trigger, spectrum, THD, measurements)
have tests that say what they are to do.

### Faults, likely

- [x] 1. `Single`, then `Run` while the capture is under way: the window
      says STOP and the worker goes on capturing. The worker ends the
      single capture and says so, then takes the `Run` that was waiting;
      the window takes the word of the end for an answer to its `Run`,
      and has `sent_acquire` say the worker was told to stop. Nothing
      tells either otherwise after.
      Each `Acquire` gets a number, the worker says which one it ended,
      and the end of any but the last one sent is not passed on.
      `run_while_single_is_under_way` failed before, with the virtual
      device: captures went on after the window was told of the end.
- [x] 2. `Samples::cancel` waits for ever for a transfer that does not
      come back, a warning each second: it is before every request, the
      stop of `Drop` too, and the window waits for the worker to end. It
      gives up after one wait, and the request fails with `Timeout`.
      Not tried: it takes a device, and one that does it.
- [x] 3. A panic of the worker is in the log and nowhere in the window,
      which goes on saying it is connected and running. The thread tells
      the window as it ends: not connected, and an error that names the
      log. `Connect` after it says the same and does not wait.
      A test of a thread that panics; not seen in the window.
- [x] 4. A block that comes short is a warning in the log, again and
      again, and a window that says it is running with nothing new on it.
      The third in a row is an error, as a read of nothing is.
      Not tried: the virtual device gives all that is asked for.

### What helps with them

- [x] 5. Tests of the worker with the virtual device, through
      `DeviceHandle` as the window has it: a capture with its trigger
      where the signal passes the level, a single one that ends, and
      fault 1. Before the faults are put right, to see 1 happen.

### The architecture

Nothing of it is to change what the program does. Each is a commit of
its own; the window is looked at with the virtual device after those that
move what it draws.

- [x] 6. `state.rs` takes `View` and `SPECTRUM_*` from `app.rs`, which
      takes `State` from it. `View` is what is remembered and goes to
      `state.rs`; what a spectrum can be of goes to `analysis.rs`.
- [x] 7. Of the protocol in the GUI: the 512 of a packet in the worker,
      and `rate >= 30_000_000` in `generator.rs` and `record.rs`, which is
      `Sampling::high_speed`. `protocol::PACKET_BYTES` and
      `protocol::high_speed`. `Hantek6022::set_sample_rate` is `rate_of`
      again. `ROLL_READ_MOST` stays: it is how the worker reads, not what
      the device is.
- [x] 8. What is remembered is in `State`, again in the fields of `App`,
      copied in `App::new` and back in `App::state`, and in `from_text`,
      `to_text` and the test: one more of it is seven places. `App` holds
      the one struct, as `prefs`: three places.
- [x] 9. The keys of what is made once are tuples without names, `PeakOf`
      of eight; the measurements of a row are a `Vec` by `MEASURE_*`.
      Structs with names for the keys; the places of a row an enum.
- [x] 10. `app.rs` is 3586 lines and `App` some 90 fields. Modules below
      it, which see its fields: `app/auto.rs`, Auto as something of the
      settings and a capture, with tests; `app/spectrum.rs`, the view
      and its rows, what it keeps between draws a struct of its own;
      `app/readout.rs`, the measurements and their table;
      `app/controls.rs`, the panel of the controls. `format.rs` for the
      `format_*` of `app.rs` and `settings.rs`.

### The library, more than the device

Its user said to move them: nothing else uses the library.

- [x] 11. `decimate.rs` and `trigger.rs` need no UI: into the library, as
      `decimate` and `trigger`, with what they are told by, `Acquisition`
      and `TriggerSlope` of `settings.rs`, the last as `trigger::Slope`.
      `settings.rs` gives both by the names they had. `probe.rs` keeps its
      mean of one block.

### What a second reading found

A review of the commits of this section before they were pushed. Each is
put right in the commit that brought it.

- [x] 12. Of 2: `request` ended with the `Timeout` of `cancel` before it
      told the device anything, so the stop of `Drop` and of the worker's
      `fail` never arrived and the device went on sampling; and `fail`,
      which takes a stop that is refused for a device that left, got a
      `Timeout` that says nothing of it. The request is sent whatever
      `cancel` said: its error tells whether the device is there, and the
      `Timeout` of `cancel` is what is left if it has none. A second of
      nothing was the end at once: the transfers are taken back once more
      and get another second.
      Not tried, but that `probe` reads as before: it takes a device,
      and a system, that keeps a transfer.
- [x] 13. Of 4: the blocks counted as short in a row are counted over a
      stop and other settings. A new `Acquire` begins the count again.
- [x] 14. Of 3: the hook of `report.rs` says `Rusty6022 stopped` of every
      panic, in a box on Windows, and the window says the program is to be
      started again. A panic of the worker's thread is written to the log
      and not shown: the window tells of it. AGENTS.md and the README say
      so.
- [x] 15. Of 11: `Acquisition::label` and `Slope::label` are the words of
      the controls, and the library has no UI. They are in `settings.rs`
      again, as a trait the two have.

### Not done

- Auto finds the scales in a block at 1 ms/div, 20 ms: of a signal slower
  than some 50 Hz that is a part, and the scale is the one for the part.
  The test `finds_a_slow_one` has it so. The scales could be found again
  once the time base is.
- Small: `Generator::set_sample_rate` fails with `Timeout`, the device with
  a stall; `set_scale` takes any channel but 0 for the second;
  `SpectrumAverage::spectrum` is made with every draw; `untriggered_since`
  stays over a change of the trigger mode; clippy runs on Linux only, so
  not on what is for Windows.

## The log in a file, and the GPU

For a fault of drawing that is of the GPU or its driver, on a system of
another: what the program logs is to be had as a file, on Windows too,
where it has no console; it tells which adapter wgpu took; and the
program can be told to draw without the GPU, to see whether the fault
stays.

- [x] 1. `--log FILE`: the log goes to the file, made anew, in place of
      the standard error, each line with its time and without colours.
      At the level `info` where `RUST_LOG` does not say another: the
      default, errors alone, would leave the file empty. The logger is
      set up after the arguments are read. A file that can not be made
      ends the program as an argument not understood does. No new
      dependency: the builder of `pretty_env_logger` and the
      `env_logger` it brings.
- [x] 2. The adapter, logged at `info` once the window is made: name,
      backend, device type, driver and what the driver tells of itself,
      from `wgpu_render_state` of the `CreationContext`.
- [x] 3. `--fallback-adapter`: as `force_fallback_adapter` of wgpu,
      which egui-wgpu has no option for and always asks for as false:
      a `native_adapter_selector` that takes the first adapter of the
      type `Cpu` that can draw to the window, as wgpu does for the
      flag, and fails, to `error.log`, where there is none.
- [x] 4. `USAGE`, the README, AGENTS.md and the CHANGELOG tell of both.

- [x] 5. Without `RUST_LOG` the standard error gets warnings and above,
      where it got errors alone: the program and the library log no
      error, and what they tell of the device is a warning.

In the file `zbus` and `tracing` are kept to warnings: at `info` the
accessibility bus of Linux tells every byte it sends.

Tried on Linux, X11, with `--virtual`: the file, with times and without
colours; the adapter in it and, with `RUST_LOG=info`, on the standard
error; `--fallback-adapter` failing with the adapters named, there being
no software one for Vulkan here, and with `LIBGL_ALWAYS_SOFTWARE=1
WGPU_BACKEND=gl` taking llvmpipe.

Tried by the user on Windows 10 with an Intel HD Graphics 4000, which has
no driver for Direct3D 12 or Vulkan: wgpu finds it for GL alone, OpenGL
4.0, and WARP, "Microsoft Basic Render Driver", for Dx12. Without the
flag it takes the Intel one with GL, with it WARP; the file of `--log`
names each, and has no warning but that of egui-wgpu of a software
rasterizer. The window is drawn right with both, and with WARP no slower
to the eye. Of the two fields of the driver one is empty with each: GL
has no `driver`, Dx12 no `driver_info`.

On macOS, by the user: the adapter is "Apple M5", backend Metal. wgpu has
Metal alone there and no software adapter for it, so `--fallback-adapter`
has nothing to take and ends the program with the adapters named.

## The icon of the program file, built for Windows elsewhere

`build.rs` puts the icon into the program file under `#[cfg(windows)]`,
and `winresource` is a build dependency of `cfg(windows)`: both are of
the system that builds, not of the one built for. A program built for
Windows on Linux, `--target x86_64-pc-windows-gnu`, has no icon.

- [x] 1. `winresource` a build dependency on every system, without its
      default feature `toml`, which reads what the `Cargo.toml` has for
      it and brings a parser: there is nothing for it there. `build.rs`
      asks what is built for, `CARGO_CFG_TARGET_OS`, alone. `winresource`
      then calls the `windres` of MinGW by the name of the target, or
      `llvm-rc` for MSVC.
- [x] 2. The README tells how to build for Windows on Linux.

Tried on Linux: the program for `x86_64-pc-windows-gnu` has a `.rsrc`
section of the size of the icon, where it had none. Not looked at on
Windows; the build of the CI, on Windows for MSVC, is as it was but for
the feature left out.

## The software adapter, taken when the GPU fails

Where wgpu fails to make the window with the adapter it took, the program
is to try once more as with `--fallback-adapter`, without being told to.

What can be helped so: without the flag wgpu already has the software
adapters among those it chooses of, after the GPUs, so a search that
finds none finds no software one either. It is what comes after the
search that the second try is for: a device the adapter does not give,
`RequestDeviceError`, or a surface of no format, with a driver at fault.
A GPU that draws wrong, or a driver that crashes, is not known to the
program: the flag stays for those.

eframe does all of that before it makes the `App`, and with
`run_and_return`, its default, gives the error back from `run_native`,
keeping the event loop of winit for a second call.

- [x] 1. `main.rs`: the options made by a function, of the state and
      whether the software adapter is to be taken. `run_native` once;
      on `Error::Wgpu`, and where the flag was not given, a warning with
      the error and `run_native` again with the selector. The second
      failing as well, `fatal` tells the first error, and the second
      below it. Any other error ends the program as before.
- [x] 2. `USAGE`, the README, AGENTS.md and the CHANGELOG.
- [x] 3. Tried on Linux, X11 of `xvfb`, with a fault made for it, not
      kept: a device asked of every adapter but the software ones for a
      texture larger than any has. With llvmpipe of Vulkan there, the
      warning, then the window with llvmpipe; with it kept away,
      `VK_LOADER_DRIVERS_DISABLE='*lvp*'`, the program ends and
      `error.log` has the error of the device and, below it, that there
      is no software adapter.

Not tried on Windows or macOS, nor with a GPU that fails by itself.

## The trigger on the math trace

The trigger source is to be `Math` as well as a channel: the trigger is
then where the math trace passes the level.

The math trace is made in the window, of the traces; the trigger is found
by the worker, in volts at the inputs, before there is a frame. So the
worker has to make the math of the two channels itself, for the trigger
alone, and to be told the operation and the probes, which it knows
nothing of otherwise: the math trace is of volts at the probes.

- [x] 1. `MathOp` goes from the preferences into `Settings`, as it is now
      of what the worker is told. `gui.conf` keeps its key `math`.
      `MathOp::per_div` tells the scale of the math trace of the scales
      of the channels, for `analysis::math` and the settings both.
- [x] 2. `Settings::trigger_source` is a channel or `MATH_CHANNEL`, as
      the source of the spectrum is. `trigger_channel` gives the math
      only while there is a math trace, both channels on and an
      operation chosen, and a channel as before otherwise.
- [x] 3. `TriggerConfig::source` is a `TriggerSource`: a channel, or the
      math with its operation and the probe factors. `Settings::config`
      makes the level of the place on the screen, at the scale of the
      math trace and with zero at the centre, and the hysteresis: 0.15
      of a division, or two steps of the ADC of each channel if that is
      more; for a product, the steps of each at a division of the other.
      A config with a channel as the source has nothing of the math in
      it: changing the operation then starts no new capture.
- [x] 4. The worker: with the math as the source, the operation on what
      the trigger of each channel is found in, and `trigger::find` in
      that. A test with the virtual device.
- [x] 5. The window: `Math` next to the channels under `Source`, where
      there is a math trace. The marker of the level in the colour of
      the math. The level keeps its value when the scale of the math
      trace changes, as it does with a channel.
- [x] 6. `Auto` puts the trigger on a channel: the scales it finds are
      of the channels.
- [x] 7. README, CHANGELOG.

Can be tried with the virtual device; whether it was tried with a real
one is to be said.

## An MCP server, to control the program

Another program, an agent most of all, is to do what the user does at
the window: connect, set the controls, capture, and read what was
measured. As an MCP server in the program, off unless asked for.

What it is:

- Streamable HTTP of MCP on `127.0.0.1`, port 6022, at `/mcp`: what
  clients connect to as they are, on Linux, Windows and macOS alike. A
  request is a POST with one JSON-RPC message and is answered with JSON;
  there is no stream from the server, GET is refused with 405, and no
  session. `initialize`, `ping`, `tools/list` and `tools/call` are all
  it knows.
- Written here, with `std::net` and a thread for each connection: the
  SDK would bring tokio and an HTTP server into a program that has
  neither. `serde_json` is the one new dependency, for the JSON.
- Local only, and without a password: any program of the computer can
  reach it, which is why it is off by default. A page in a browser is
  kept out: a request with an `Origin` that is not of this computer, or
  a `Host` that is not, is refused, so a name made to point at 127.0.0.1
  does not help either.
- The server threads know nothing of the window. A call of a tool goes
  to the `App` over a channel, with a repaint asked for, and the `App`
  answers it where it handles the events of the worker: what a tool does
  is what a button or a control does, through the same code. A window
  that is not drawn, hidden on Wayland, does not answer: the call then
  ends with an error that says so, after a minute.
- On with `MCP server` under `Device`, remembered as `mcp` in `gui.conf`;
  `--mcp` and `--no-mcp` have it on or off for one run whatever is
  remembered, and change nothing of that; `--mcp-port` is another port,
  for one run too. A port that can not be had is told under the box.

The tools:

- `get_state`: the device, whether it captures and how that goes, the
  rate, what the screen warns of, the error, and all the settings.
- `connect`, with `virtual`; `disconnect`.
- `acquire`, with `mode`: `run`, `stop`, `single` or `auto`. `single`
  and `auto` answer when they are done, or after `timeout_s` with word
  that they are not.
- `set`: the settings, each as the window tells it: volts per division
  with the probe in it, seconds per division, the trigger level in
  volts of its source. All of a call or none of it: one that can not be
  is an error that names what can.
- `wait_for_capture`: answers once a capture made with the settings as
  they are has come, for a measurement after `set`.
- `get_measurements`: of each trace, every measurement by its name, as
  numbers in volts, seconds, hertz and ratios.
- `get_samples`: the CSV of the export, thinned to `max_points`, or
  whole into a file at `path`.
- `get_spectrum`: of a trace of the last capture, made for the call
  whatever the window shows: the highest peaks, with frequency and level
  in dBV, and all the levels as CSV into a file at `path`. Of one
  capture: the mean over captures is of the view alone.
- `screenshot`: the screen or the window as a PNG, or into a file.

Steps:

- [x] 1. `mcp.rs`: the HTTP of one request and its answer, JSON-RPC,
      the server and its threads, a `Call` for the window. Tests over a
      socket.
- [x] 2. `app/remote.rs`: the tools and what they do with the `App`;
      `set` and the settings as JSON are of a `State` alone, with tests.
- [x] 3. `mcp` in `State`, the box under `Device`, `--mcp`, `--no-mcp`,
      `--mcp-port`.
- [x] 4. Tried with the virtual device under Xvfb, every tool, from a
      script that posts the calls. Not with a client of MCP, and not
      with a device: nothing here is of the device.
- [x] 5. README, CHANGELOG, AGENTS.

Not done: the cursors, the markers and the scale of the spectrum view,
retention and the histogram are neither set nor read; a screenshot shows
them.

### Review

What a review of it found, and what was done of it:

- [x] 1. `wait_for_capture` with the trigger mode Single told "Capturing
      has stopped." of a capture that came: the capture and the stop
      after it are taken in one draw, and the stop was looked at first.
      The capture is, now.
- [x] 2. A `timeout_s` that can not be was refused after the tool had
      connected, or started Single or Auto. It is looked at before.
- [x] 3. `set` told the trigger level as it was before it went along
      with a position or scale set in the call: `keep_trigger_level` ran
      at the end of the draw, after the answer. It runs before it.
- [x] 4. `trigger.level_v` at the edge of the screen was refused at some
      scales, 0.08 at 20 mV to the division: the range was of f32 made
      wider. It is of the decimal numbers, and a level a hair beyond the
      edge, as `settings_json` may tell one, is taken and put there.
- [x] 5. CHANGELOG: the entry was within that of `--fallback-adapter`.

Tried with the virtual device under Xvfb; 4 has a test.

Not done:

- `wait_for_capture` after `set` of a signal of the virtual device may
  answer with a capture of the signal as it was: the signals go to the
  worker as `Command::Signals`, not in `Config`, so a frame on its way
  has the config waited for. The worker could tell when it took them, or
  the wait could count the captures from the draw that sent them.
- `screenshot` takes an `area` that is no string for `screen`;
  `get_state`, `disconnect` and `get_measurements` take arguments they
  have none of. The first is set right since: an `area` that is neither
  `screen` nor `window` is refused.
- The thread that accepts does not pause after an error of `accept`:
  with no descriptors left it takes a core.

## Hi-res: the ADC as fast as it goes

Asked for after a measurement in onebitdawn (its `agents/hardware.md`,
commit 35ddcc9): sines in a PDM stream of 8 Mbit/s, Hi-res of order 3.
The noise from 20 Hz to 20 kHz was 17 to 21 mV RMS at one time base and
60 mV at the slower one, of 50 kS/s. It went with the rate, not with the
signal.

Why: the device has no filter before its ADC, and the slower the time
base, the slower the ADC is run: 10 MS/s down to 100 kS/s, then 5, 2 and
1 MS/s, less in roll. The shaped noise of the PDM, 0.5 to 4 MHz, is then
above half the rate of the ADC and folds into the sound before the CIC
filter sees it. No filter takes it out again.

So with `Hi-res` and `Peak detect` the ADC is run as fast as USB takes
it, 30 MS/s with one channel and 15 MS/s with two, and the CIC filter
makes the rate of the time base of that. `Sample` stays as it is: the
first of the samples of the table of OpenHantek, which shows aliasing as
it is. `Peak detect` goes along with `Hi-res`: its trigger is of the same
filter, and its band is of spikes the shorter the faster the ADC.

What was asked for and is not done so:

- A budget of 4 M samples of a channel for a capture. That is what a
  block has today at the slow time bases, 20000 × 200: at 50 ms/div the
  block of two screens is a second, and 4 M would make 4 MS/s of it, with
  the noise of the PDM still above half of that. The noise can only be the
  same from 1 to 50 ms/div with the same 30 MS/s at all of them, 30 M
  samples at 50 ms/div. A block takes as long whatever the rate, so the
  captures in a second stay as they are; the budget bounds only the work
  of the filter and what goes over USB. It is a constant,
  `HI_RES_BLOCK_MOST`, 32 M to begin with, and the measurement of step 7
  says whether it stays.
- What bounds the rate besides: the sums of the filter are of 8 bits and
  the order times those of the ratio, and have 64. With order 4 that is a
  ratio of 6000 at most: 30 MS/s down to 5 kS/s, 12 MS/s for 2 kS/s, and
  so on down in roll.
- The ratio is a whole number at every rate of the time bases with some
  rate of the device: nothing is resampled and no rate is bent.
- The warning of aliasing is not of a bandwidth: it is of samples that
  have little to do with each other, and stays so. What it tells is put
  right: with Hi-res what folds for good is above half the rate of the
  ADC, and what the filter holds down less is named as before.

Steps:

- [x] 1. `protocol.rs`: `Sampling::oversampled`, the fastest rate of
      `RATES` for a rate of the time base that USB takes with the
      channels, by a whole ratio of 6000 at most, with no more samples in
      `secs` than a budget; the one of the table where there is none.
      `Sampling::high_speed` is of the rate of the device, not of the
      samples made: the offsets of the calibration for 30 MS/s are those
      of the ADC at 30 MS/s. Tests.
- [x] 2. `decimate.rs`: ratios up to 6000 with order 4, in pieces as at
      once; the text at its top.
- [x] 3. `Settings::sampling`: the table for `Sample`, `oversampled` of
      it otherwise. Roll and the samples of the screen are of the rate of
      the time base, as before.
- [x] 4. The worker, a block: read in pieces and made into samples as
      they come, the decimators kept from one piece to the next and begun
      after what is dropped for `SETTLE_BYTES`. The block of the device
      is not kept. A piece that came short is as a block that came short.
- [x] 5. The worker, roll: a read of 40 ms is more than the 78 packets it
      is held to; a frame for each of them at 30 MS/s would be 750 in a
      second. A frame every 40 ms, of as many reads as that takes.
- [x] 6. A test with the virtual device and its PDM, Hi-res, 1 to
      50 ms/div: what is captured against the same time of the signal at
      30 MS/s through the filter at once, sample for sample where the
      rate is 30 MS/s, and the noise from 20 Hz to 20 kHz the same within
      a few percent at all of them. Written first, to tell what it is
      today.
- [x] 7. CPU and captures in a second at 20, 50 and 100 ms/div, one
      channel and two, release build, with the virtual device and with
      the DSO-6022BE; gaps at 30 MS/s over a second, by the phase of the
      bit clock of the PDM. On the machine at hand; the X230 is the
      user's to try.
- [x] 8. The header: `Hi-res, ~13 bit` of the real ratio, and both rates,
      `30 MSa/s → 500 kSa/s`; what pointing at it tells, and the warning
      of aliasing. `get_state` of the MCP server tells the rate of the
      ADC too.
- [x] 9. On the device, with the PDM of onebitdawn: the noise from 20 Hz
      to 20 kHz at 1 to 50 ms/div. The numbers into its `hardware.md` are
      the user's to put there.
- [x] 10. README, CHANGELOG, AGENTS, `docs/hantek6022_protocol.md` where
      it tells of the oversampling.

What came of it.

6 is of the stream of the worker and the generator, not of a worker that
runs: a block of the virtual device takes as long as one of the real, and
the test would take seconds. What the stream makes of the PDM in pieces
is, sample for sample, what `Decimator` makes of the same bytes at once,
at 1 to 50 ms/div. Against that, in the means of 50 µs, with the PDM at
200 mV/div: two channels, at 15 MS/s, 0.4 to 0.5 mV RMS at every time
base; the rates of the table 1.9 mV at 10 MS/s, 3.1 mV at 5 MS/s and
8.0 mV at 2 MS/s.

9, on the DSO-6022BE: the 1 kHz sine of onebitdawn in its PDM, the probe
at 10x on GPIO5, 1 V/div, Hi-res of order 3, one channel. The noise from
200 Hz to 10 kHz of a screen, without the sine and its harmonics, in mV
RMS, three captures each:

| time base | before, ADC at | before | now, ADC at 30 MS/s |
|-----------|----------------|--------|---------------------|
| 2 ms      | 10 MS/s        | 12.9   | 1.2                 |
| 5 ms      | 10 MS/s        | 12.6   | 1.1                 |
| 10 ms     | 10 MS/s        | 12.2   | 1.2                 |
| 20 ms     | 5 MS/s         | 24.1   | 1.1                 |
| 50 ms     | 2 MS/s         | 74.5   | 1.0                 |

So 10 MS/s was too slow for these bits as well. 1 ms/div was not
measured. Not repeated as onebitdawn had it: its `thd-speaker.bin`, 250 Hz
and 4 kHz, 20 Hz to 20 kHz; its `hardware.md` is not touched.

7, release build, i7-9750H, Linux, in percent of a core. The loop of
`Decimator::push` was written anew for it, one sample made at a time with
what is counted at hand: 30 M samples of the device took 210 ms and take
60, and the worker 35 % before that.

| | worker | captures in a second |
|---|---|---|
| 1 ms/div, one channel | 25 | 40 |
| 50 ms/div, one channel | 27 | 1.0 |
| 50 ms/div, two channels | 24 | 1.0 |
| 50 ms/div, Peak detect | 22 | 1.0 |
| 100 ms/div, roll | 22 | frames 24 |

The budget stays at 32 M: it holds nothing back. Not done of 7: the
X230; gaps over a block of a second at 30 MS/s were not looked for. A
piece of 40 KB comes in 1.3 ms and is worked through in a tenth of that,
and the transfers of the library are good for 4 ms.

Not done:

- The virtual device does not make 30 MS/s in the time they take: 10 M
  samples of its PDM took 0.62 s and take 0.39 s, without `rem_euclid`,
  `floor` and `round` for each, a sine 0.30 s, a square 0.45 s. Its
  worker is at a whole core, and a block of the PDM takes a quarter
  longer than one of the device: 0.8 captures in a second at 50 ms/div,
  1.8 at 20 ms/div. A thread of its own for the generator would take the
  filter off it, a fifth, which is not enough: its samples are to be made
  on several threads at once, the noise begun anew for each part. The
  PDM no longer, nor the sine and the square: see "The PDM of the
  virtual device, in the time it takes" below and the section after it,
  which needed no thread.
- A capture is not given up when the settings change: at 50 ms/div a
  command waits for the block, a second, as before.

## The PDM of the virtual device, in the time it takes

At 30 MS/s a sample has 33 ns, and one of the PDM of the virtual device
takes 42: a block of it is late, as told above. Measured, release build,
i7-9750H, 10 M samples: the noise is 3 to 6 ns of the 42 and is left as it
is; the rest is the time of each sample found by a division, where it is
in the recording, and three edges looked for with branches on bits that
are as good as random.

What a sample is depends on the bit it is in, the two before, the one
after, and where in the bit it is. So:

- A table of the levels, in volts: the 16 of those four bits by 256 places
  in a bit, 16 KB, made once of what makes a level now. A place is 0.5 ns
  wide; the edges are in parts of 2 ns as before.
- For each bit of the recording the four around it, in place of the bit
  alone: no more memory, and nothing to wrap round at its ends.
- Where a sample is in the recording is counted, a fixed step added for
  each: found of the time once for each piece that is filled, so that
  nothing adds up.
- `Signal::volts` of the PDM stays what it is, the level at a time, and is
  what the table is checked against.

A prototype of this took 7.5 ns a sample. All rates go this way, not only
the fastest.

- [x] 1. `generator.rs`: the table, the four bits, the count; `fill` with
      a loop of its own for the PDM. A test: the bytes of blocks, at
      30 MS/s and at 20 kS/s, over the end of the recording, against those
      `Signal::volts` gives: no further off than a part of an edge is
      high, and less than half a step of the ADC in the mean.
- [x] 2. Measured again, below.
- [x] 3. PLAN, where it has this as not done above. Nothing for the
      CHANGELOG: the virtual device was in no release yet.

10 M samples of the PDM took 418 ms and take 78, 7.8 ns each, with one
channel and with two. With `--virtual` under Xvfb, Hi-res, the PDM,
through the MCP server:

| | worker | captures in a second | before |
|---|---|---|---|
| 50 ms/div, one channel | 40 | 1.0 | 0.8 |
| 20 ms/div, one channel | 39 | 2.5 | 1.8 |
| 50 ms/div, two channels | 41 | 1.0 | |
| 20 ms/div, two channels | 38 | 2.5 | |

The worker was at a whole core. The level of a sample is now that of the
middle of its place in the bit, not that of the part of the edge its time
is in: up to 0.08 of the step between the levels apart, on an edge.

Not in this: the sine, 30 ns a sample, and the square, 45 ns, which are
late as well at 30 MS/s. They have a section of their own, the next.

## The sine and the square of the virtual device, in the time they take

As the PDM before: at 30 MS/s a sample of the sine takes 30 ns and one of
the square 45, of the 33 there are. A sine is a call of `sin`, three with
a THD, and a division for its time; a square a remainder, a `tanh` and an
`exp`.

- Where a sample is in its period is counted, as for the PDM: the whole of
  a `u64` is a period, so it goes round by itself, and two and three times
  it are the harmonics. Found of the time once for each piece.
- The sine: a table of a period, 4096 places, and a line between two of
  them: off by 3e-7 of the amplitude at most, far below a step of the ADC
  and what Hi-res makes of them.
- The square: what is left of an edge after a time, `exp`, in a table of
  2048 places over 20 time constants of the input, after which nothing is
  left. A place is 0.08 ns wide. The `tanh` is of the signal, not of a
  sample.
- `Signal::volts` stays as what the counted ones are checked against, and
  is of the tests alone then.

- [x] 1. `generator.rs`: the count, the tables, a loop for each waveform
      in `fill`. Tests: the bytes against those `Signal::volts` gives, for
      a sine with a THD and without, a square slow, at 20 MHz and with
      more than a period to a sample, and the calibration output, at
      30 MS/s and at 20 kS/s: the sine within the rounding, the square
      within that and 0.006 of its step.
- [x] 2. Measured, below.
- [x] 3. PLAN, where it has this as not done above.

10 M samples at 30 MS/s, release build, i7-9750H, in ms:

| | before | now |
|---|---|---|
| no signal | | 56 |
| sine | 303 | 85 |
| sine with a THD | | 137 |
| square, 1 kHz and 20 MHz | 450 | 110 |
| calibration output | | 109 |
| PDM | 418, then 78 | 77 |

What is left with no signal is the noise and the byte made of the volts.
With `--virtual` under Xvfb, Hi-res, one channel, 1 kHz, through the MCP
server: the sine with a THD has the worker at 52 % of a core and the
square at 45 %, both with 1.0 captures in a second at 50 ms/div, and the
square 2.5 at 20 ms/div.

Nothing for the CHANGELOG, as for the PDM.

## What a review of the commits not pushed found

Of the trigger on the math trace, the MCP server, the ADC as fast as it
goes and the virtual device in its time. To be done of it:

- A call the client gave up on is still done. The window answers when it
  is drawn; one that is hidden is not, the client is told after 60 s that
  it did not answer, and the `Call` stays where the window takes them:
  shown again, the window connects, captures and writes the files of all
  that were asked meanwhile, each as often as it was tried. The thread
  that waited marks the call as given up, and the window does none that
  is.
- A port that could not be had was tried once. With `--mcp` the box that
  would try again is disabled. It is tried again every two seconds, with
  the box or without, and the log has it once, not each time.
- `initialize` with a version that is not known was answered in
  `2025-06-18`, not in the last there is here, `2025-11-25`, as the
  protocol has it.
- README and CHANGELOG have the ADC at 15 MS/s with two channels at every
  time base down to 200 ms per division. At 500 µs it is 12 MS/s, which
  2 MS/s is a whole number of, and at 100 µs the 10 MS/s of the samples.
  And the plain mean is not at 10 MS/s and above alone: with two channels
  5 MS/s are three of 15 MS/s.

- [x] 1. `mcp.rs`: `Call::given_up`, set when the wait for the answer
      ends; how long that is goes into `Shared`, for a test that does not
      take a minute. `remote.rs`: a call given up is dropped. Test: a
      call not answered in time is told so and is given up.
- [x] 2. `remote.rs`: the port tried again. `controls.rs` as it is: the
      error shows until it is had.
- [x] 3. `mcp.rs`: the last version for one not known, with its test.
- [x] 4. README, CHANGELOG.
- [x] 5. Tried with `--virtual --mcp` under Xvfb: the port taken by
      another program and then left, and `initialize`.

Under Xvfb, with the port held by another program for six seconds: the
log has the warning once and the server two seconds after the port was
left; a version not known is answered in `2025-11-25`, `2025-03-26` in
its own. That a call given up is not done has the test of `mcp.rs` alone:
a window is not hidden under Xvfb. Nothing for the CHANGELOG but the
entry put right: the server is not released yet.

Not done:

- `trigger.source` of the settings as JSON is the source as chosen, and
  `level_v` is of the one the trigger is of: `ch2` with channel 2 off, or
  `math` with no math trace, has the volts of channel 1. The window shows
  the same: `Math` chosen and disabled.
- `timeout_s` is looked at of every tool, of those that have none too.
  Set right since: the tools that have none refuse it.
- `protocol::gross_samples` is of `examples/probe.rs` alone now: the
  worker reads a block of any length, not a multiple of 1024.
- `HI_RES_BLOCK_MOST` holds nothing back, and is of Peak detect as well.
- CHANGELOG: an empty line after the entry of `Hi-res` under `Changed`.

## The zero at 30 MS/s, and the rate of the ADC chosen

Of what was measured of a clock's sound pins (a stream of bits at 4 and
8 Mbit/s, x10, 1 V a division), two things were the scope's: every level
0.14 V higher than the day before, and noise in the sound that is the
stream's near 30 MHz.

### The zero

Measured on the DSO-6022BE, the probe on a pin at rest (3.6 V), 1 M
samples of channel 1 at each rate, twice, the mean of the bytes:

| gain | 100 kS/s to 24 MS/s | 30 MS/s |
|---|---|---|
| x10 | 222.38 to 222.54 | 223.50, 223.52 |
| x5 | 177.82 to 177.95 | 178.95, 178.96 |
| x2 | 149.83 to 149.97 | 150.99, 150.99 |
| x1 | 141.00 | 142.05, 142.06 |

The ADC is a step higher at 30 MS/s and nowhere else, whatever the gain:
the offsets for it are of the rate of the ADC, as a6e03f0 has it. The
EEPROM of this device, written by the factory alone, has the zero of
channel 1 at 132 below 30 MS/s and at 130 there, at every scale: two
lower where the ADC is one higher. So 30 MS/s reads 3.1 steps more than
the rates below, 12 mV at the input at x10, 0.12 V through the probe:
what was seen. Which of the two is off the samples do not tell; a pin
that is driven low read 0.03 V with the offsets below 30 MS/s and 0.16 V
with those of it, so it is those of 30 MS/s, by three steps.

Nothing in the program is wrong there, and nothing writes the EEPROM.
Not done, to be decided by the user: a zero of the program's own, found
with the inputs shorted and kept in `gui.conf` (as the `ini` of
OpenHantek), or the calibration of OpenHantek, which writes the EEPROM.
Until then a rate of the ADC below 30 MS/s has the offsets that are
right on this device.

- [x] 1. The virtual device has a calibration with the zero at 30 MS/s
      apart from the one below, as a device has: that the worker takes
      the one of the rate of the ADC has a test then. Test: a level that
      does not change reads the same in Sample and in Hi-res, with one
      channel and two, at time bases of both.

### The rate of the ADC

At 30 MS/s what the signal has within 20 kHz of 30 MHz is in the sound.
For a stream of bits at 4 Mbit/s that is 7.5 times its rate, between its
images, where its shaped noise is most. At a rate of the ADC that is the
rate of the bits by a whole number, 24 or 16 MS/s, it is what the stream
has next to a multiple of its rate: as little as next to 0 Hz, and less
by the null of the bits' own shape there.

- `Settings::adc_rate`: `None`, as fast as it goes, or the most the ADC
  is to sample at with Hi-res and Peak detect. The rate it has is the
  fastest of the device that is no more than that, gets through USB with
  the channels there are, and is the rate of the samples by a whole
  number; never slower than Sample has it. So 24 MS/s is 24 MS/s where
  the time base allows (not at 5 MS/s, nor with two channels: 12 MS/s
  there if chosen), and the header and `get_state` tell what it is.
- The choice: `Max` and the rates of the device from 24 MS/s down to
  1 MS/s. `ADC` in the controls, below `Filter`, disabled with Sample;
  `adc_rate_hz` of `set`, `"max"` or one of them; `adc_rate` in
  `gui.conf`.

- [x] 2. Lib: `Sampling::oversampled` takes the fastest rate allowed in
      place of the channels. Tests.
- [x] 3. GUI: the setting, the control, `gui.conf`, the MCP server, with
      their tests. README, CHANGELOG, the protocol document, the skill.
- [x] 4. Tried on the device, through the MCP server under Xvfb: below.
      Not with `--virtual`, which the tests have.

The test of 1 fails with the zero taken by the rate of the samples:
0.339 V for 0.3 V.

On the DSO-6022BE, GPIO5 of the clock (open drain, 4 Mbit/s), x10, 1 V a
division, Hi-res of order 3, 200 kS/s, three captures of 10 000 samples
each; harmonics 2 to 10 fitted, the noise what is left from 20 Hz to
20 kHz:

| ADC | at rest | middle of the sine | 2nd | 3rd | 4th | 5th | THD | noise, sine | noise, rest |
|---|---|---|---|---|---|---|---|---|---|
| 30 MS/s | 3.737 V | 2.334 V | -49.5 dBc | -58 to -59 | -67 to -76 | -63 to -64 | 0.36 % | 1.8 mV | 2.1 mV |
| 24 MS/s | 3.613 V | 2.205 V | -57 | -82 to -91 | -69 to -71 | -73 to -81 | 0.15 % | 2.2 to 2.3 mV | 1.9 mV |
| 16 MS/s | 3.613 V | 2.206 V | -56 to -57 | -71 to -83 | -71 to -76 | -70 to -76 | 0.15 to 0.17 % | 3.4 to 3.6 mV | 1.7 to 2.0 mV |

The spectrum of the program has the same: the second at -49.5 dBc, the
third at -58 and the fifth at -62 at 30 MS/s; the second at -57 and none
of the odd ones at 24 and 16 MS/s. Sample at 10 MS/s reads 3.64 V at
rest.

- The level is as said: 0.12 V less below 30 MS/s.
- The noise of this pin is not less at 24 or 16 MS/s. At 30 MS/s it is
  what the scope has with nothing playing; under the sine it grows as
  the ADC gets slower, by more than the fewer samples would make it.
  The pin that had 4 to 9 mV at 30 MS/s, GPIO20 at 8 Mbit/s, was not
  measured: the probe was not on it.
- The harmonics are of the rate of the ADC: at 30 MS/s the second is
  7 dB more and the third and the fifth are there, which they are not
  at 24 and 16 MS/s, alike in both. So a part of what 30 MS/s shows of
  a stream of bits is the scope's: the ADC at 30 MS/s is not as below,
  its zero tells as much, and samples of a stream that goes from rail to
  rail between them may be told wrong by what the one before was. Not
  known which; an analogue low-pass before the probe would tell. README
  has that 30 MS/s is to be compared with 24 MS/s.

Not done:

- The zero of the program's own: below, the user chose it.
- Whether `Max` should be 24 MS/s where a stream of bits is measured, or
  at all: one device and one signal do not tell.

## A zero of the program's own

The offsets of the EEPROM may be off by steps, those for 30 MS/s by
three on the device at hand, and nothing here writes the EEPROM. The
program finds the zero itself, with the inputs at 0 V, and keeps it in
`gui.conf`, for the device with that serial number.

- Lib, `calibration.rs`: `Zeros`, the sample that 0 V makes for each of
  the four gains and each channel, below 30 MS/s and at it, where it was
  found; `Calibration::with_zeros` has them in place of the offsets of
  the EEPROM, for every scale of the gain. The gain is not touched.
- The worker, `Command::CalibrateZero(channels)`: for each gain, the
  mean of 100 000 samples of each channel asked for at 10 MS/s, and of
  channel 1 at 30 MS/s with it alone: channel 2 is never sampled at
  30 MS/s. As OpenHantek has it, an input is not at 0 V whose samples
  are more than 10 steps apart or whose mean is more than 20 from 128:
  then it is an error and nothing is changed. `Event::Zeroed` has the
  serial number and the zeros; the device is told anew what is asked
  for and goes on.
- `Command::Zeros`, the zeros there are for each serial number, which
  the worker has before it connects and uses for the device that has
  one of them: no capture is made with others. `Connected` has the
  serial number; the virtual device is `virtual`.
- The window: `Calibrate zero` under `Device`, of the channels that are
  on, and `Forget` where the device has one; the status bar tells what
  was found. `zero=` in `gui.conf`, a line for each device.
- The MCP server: `calibrate_zero`, with `forget`; it answers with the
  zeros when they are found.

- [x] 1. Lib: `Zeros`, `with_zeros`. Tests.
- [x] 2. GUI: the worker, with tests on the virtual device: the zeros
      found are those of its calibration; with 20 mV at the inputs a
      level reads 20 mV less after it, at both rates; a sine is refused
      and changes nothing.
- [x] 3. GUI: the window, `gui.conf`, the MCP server, with tests.
      README, CHANGELOG, AGENTS, the protocol document.
- [x] 4. On the device, the probe shorted: the zeros, and the level of
      the short and of a pin at 30 and 24 MS/s after it.

On the DSO-6022BE, the probe of channel 1 shorted to its clip, x10, 1 V a
division, through the MCP server under Xvfb. Before, with the offsets of
the EEPROM: 0.160 V with the ADC at 30 MS/s, 0.037 V at 24 MS/s, 0.039 V
with Sample at 10 MS/s. With the probe on a pin at 3.6 V it was refused.
The zeros found, in steps:

| gain | below 30 MS/s | at 30 MS/s | EEPROM |
|---|---|---|---|
| x10 | 132.95 | 134.00 | 132, 130 |
| x5 | 132.27 | 133.49 | 132, 130 |
| x2 | 131.93 | 133.01 | 132, 130 |
| x1 | 131.74 | 133.00 | 132, 130 |

After: -0.1 mV at 30 MS/s, -1.0 mV at 24 MS/s, 1.0 mV with Sample; at
0.2, 2, 5 and 10 V a division within 6 mV at both rates, but for 48 mV at
10 V a division and 24 MS/s, a tenth of a step there.

A zero is no better than the noise lets the mean be: where the samples
are all the same, at the gain of 1 and at 30 MS/s, it is that sample, and
what 0 V makes may be half a step from it.

The probe at x1, shorted, against the zeros found at x10: within 0.08 of
a step at all four gains, at 30 and at 24 MS/s. The zeros are not of the
probe: one set for a device is enough.

The probe back on the pin, x10, as before the zeros: 3.580 V at rest at
30 MS/s, 3.577 V at 24 and at 16 MS/s, where it was 3.737 V and 3.613 V;
the middle of the sine 2.174 V at 30 MS/s and 2.167 V at 24 and 16 MS/s.
The harmonics and the noise are as they were, at each rate: they are not
of the zero.

GPIO20 of the clock (push-pull, 8 Mbit/s), the same way, with the zeros,
a 1 kHz sine, eight captures at each rate, one after the other in turn:

| ADC | at rest | middle of the sine | 2nd | 3rd | THD | noise, sine | noise, rest |
|---|---|---|---|---|---|---|---|
| 30 MS/s | 3 mV | 1.572 V | -52 to -55 dBc | -58 to -60 | 0.22 to 0.28 % | 4.0 to 6.6 mV, 5.9 | 1.2 mV |
| 24 MS/s | 1.4 mV | 1.563 V | -67 to -83 | -58 to -63 | 0.09 to 0.15 % | 3.1 to 8.6 mV, 5.6 | 0.7 mV |
| 16 MS/s | 2 mV | 1.564 V | -64 to -81 | -59 to -64 | 0.08 to 0.14 % | 3.7 to 8.0 mV, 5.4 | 0.7 mV |

- The noise under the sine is not of the rate of the ADC here either:
  what the stream has near 30 MHz is not what it is. It differs more
  from one capture to the next than between the rates, and is not there
  at rest, where the pin has no edges.
- The second harmonic at 30 MS/s is the scope's on this pin: it is not
  there at 24 and 16 MS/s. The third is at all three.

## What a review of the zeros and the rate of the ADC found

The six commits from `a24b78e` on, read before they were pushed. Each
builds and passes its tests. What is to be set right:

1. `Forget` while zeros are being found. The worker finds them, tells of
   them, and then takes the zeros without those of the device that
   `Forget` sent meanwhile; the window takes what it is told of as kept
   and as known to the worker. It shows the device as calibrated, writes
   the zeros to `gui.conf`, and the worker has those of the EEPROM until
   the program is started again. `Forget` is not to be had while zeros
   are being found: the button is off, `App::forget_zero` does nothing,
   and `calibrate_zero` of the MCP server with `forget` is refused.
2. A device that tells no serial number is `""` to the worker, and so
   are all of them: the zeros of one would be those of the next. The
   firmware of Ho-Ro always tells one, so it is not met; `Calibrate
   zero` is not to be had for such a device, in the window and in the
   MCP server, and says why.
3. README: the sentence on `error.log` belongs to `Copy info` and the
   bug report, not to the paragraph on `Calibrate zero` that came
   between them.
4. AGENTS: a line of `protocol.rs` longer than the others.

No test has the window: 1 and 2 are of `App`, which is not made without
a display. They are tried through the MCP server, with `--virtual`.

- [x] 1, 2, 3, 4: set right in the commits before they were pushed,
      `24629c7` and those before it.

Tried with `--virtual --mcp` under Xvfb, the inputs at 0 V: `forget`
sent 20, 50 and 100 ms after `calibrate_zero` is refused with "Zeros are
being found", and the zeros are kept and told after it; 300 ms after, the
virtual device was done already and they were forgotten, as asked. 2 is
not tried: the virtual device has a serial number, and every device with
the firmware of Ho-Ro has one.

## Small things of the MCP server, and the CHANGELOG

Of what was left not done above, by how much it matters: what makes a
client get what is not so, or takes a core.

- The thread that accepts goes on at once after an error of `accept`:
  with no descriptors left, `EMFILE`, it fails again at once and takes a
  core until a client is done. It waits 100 ms after an error, and the
  log has the error once, not each time, until a client is accepted.
- `wait_for_capture` after `set` of a signal of the virtual device may
  answer with a capture of the signal as it was: the wait is for a frame
  of the config shown, and the signals are not of the config. A `Frame`
  of the virtual device has the signals it was made of, and the wait is
  for one of the signals shown. The generator makes the bytes as they are
  read, so a block read after the signals were taken is of them alone;
  the samples that roll are not, and are begun anew when the signals
  change, as with a change of the config.
- `trigger.source` of the settings as JSON is the source as chosen, and
  `level_v` is of what the trigger is of. The settings get
  `trigger.source_used`, what it is of, which `level_v` is of; `set`
  takes it back and does nothing with it, as the settings are taken back
  whole. The window says it too, next to the sources, where it is not the
  one chosen.
- CHANGELOG: the empty line in the list under `Changed`, and the line
  longer than the others in the entry of `Hi-res`.

- [x] 1. `mcp.rs`: the wait after an error of `accept`. Tried under
      `prlimit` with the descriptors used up: the CPU of the thread.
- [x] 2. `device.rs`: `Frame::signals`, the roll begun anew;
      `remote.rs`: the wait. Test: after `Signals` a capture of a level
      has the level, its frame the signals, rolling too.
- [x] 3. `remote.rs`: `source_used`, with its tests; `controls.rs`: the
      source used told. README where it tells the trigger.
- [x] 4. CHANGELOG.

With `--virtual --mcp` under Xvfb, the limit of descriptors put at five
more than it had, 40 connections that send nothing: the thread that
accepts took 3.01 s of CPU in 3 s before, none after, and the log has
the error once for each time it began to fail.

Of 2, without the screen that rolls begun anew the test fails: 0.2 V off,
the level before. Through the MCP server under Xvfb, `set` of the
amplitude of the sine of channel 1 and `wait_for_capture` at once, six
times at 1 ms and at 200 ms a division: the Vpp after each is of the
amplitude just set, at 200 ms three quarters of it, which Hi-res takes
of 1 kHz there.

On the DSO-6022BE, through the MCP server under Xvfb, CH1 x10 on the
sound pin of the clock playing a sine of 1 kHz (2.8 V peak to peak about
2.34 V), Hi-res at 1 ms a division: with `ch2` chosen and channel 2 off,
`source_used` is `ch1`, and Normal at `level_v` 2.3 has three captures
in a row, triggered, the window an arrow to CH1; with channel 2 on it is
`ch2`, with `math` and no math trace `ch1`, which triggers. At 200 ms a
division the samples roll and `wait_for_capture` answers with each: a
frame of the device has no signals, and the wait is as it was.

## What the review of the small things found

Of the commits `7197ac9` to `bc7aa39`, before they are pushed. Nothing
that is wrong; what is to be set right:

1. `Command::Signals` begins the screen that rolls anew whatever the
   signals are, those the worker has already too: the first the window
   sends after it connected are. It is begun anew where they are others.
   That a change of a signal empties the screen that rolls is kept: the
   wait is for a frame of the signals alone.
2. `set` takes any `trigger.source_used`, a number too, and one that is
   not what the trigger is of. It is refused unless it is what the
   trigger is of once all of `set` is taken: the settings as they are
   told are still taken back whole.
3. The arm of `MATH_CHANNEL` where `controls.rs` names the source used is
   never reached: the trigger is of the math trace only where that is
   chosen. It is kept: without it the colour would be looked up beyond
   the channels, should that change.
4. The log tells that `accept` began to fail and not that it no longer
   does. It tells so, at `debug`, with the first connection after.

- [x] 1. `device.rs`: the roll begun anew for other signals alone. Test:
      the same signals sent again, and the samples that roll go on.
- [x] 2. `remote.rs`: `source_used` refused where it is not so, with its
      test.
- [x] 4. `mcp.rs`: the log.

Without 1 the test fails: the frames have 9, 129, 249, 369 and 489
samples, and after the same signals 9 again. 2 and 4 are not tried
through the MCP server: 2 is of `set` alone, which the test has, and 4 is
a line of the log.

## Hi-res: the ADC at 24 MS/s, and flat to a quarter of its rate

Two things that Hi-res and Peak detect get wrong as they come.

The rate of the ADC. With one channel at 30 MS/s the ADC of the
DSO-6022BE is less linear than below it: of a sine of 1 kHz on GPIO5 the
second harmonic is at -49.5 dBc and the third at -58 at 30 MS/s, the
second at -57 and no odd ones at 24 and 16 MS/s; on GPIO20 the second is
at -52 to -55 at 30 MS/s and under -64 at 24 and 16 MS/s (above). The
noise from 20 Hz to 20 kHz is next to the same: 1.8 mV at 30 MS/s, 2.2 at
24. `Max` is what Hi-res and Peak detect have as they come.

The droop. The filter of Hi-res of order N, R samples of the device to
one, leaves of a sine at f, as a part of the rate of the samples,
`[sin(π f) / (R sin(π f / R))]^N`, about sinc(f)^N. Of order 3: 0.11 dB
less at 0.05 of the rate, 0.43 at 0.1, 1.7 at 0.2, 4 at 0.3, 7.3 at 0.4.
A sine of 1 kHz at 200 ms a division, 5 kS/s, reads three quarters of its
amplitude (above), and nothing tells that it is the filter and not the
signal. THD sets each harmonic right by it already, and leaves out those
it holds down to less than half of what it leaves of the fundamental,
without saying so.

### The rate of the ADC

- `Settings::adc_rate` is 24 MS/s as it comes. Sample has no use for it,
  and with two channels it is 15 MS/s or less anyway: what changes is
  Hi-res and Peak detect with one channel. `Max` stays to be chosen.
- A `gui.conf` with `adc_rate=max` keeps it: every one written so far
  has it, as `save` writes it whatever it is (the user chose so). The
  CHANGELOG says to choose 24 MS/s where that is wanted.
- `Max` in the controls says what it costs: `Max (30 MS/s, less linear)`
  with one channel, `Max (15 MS/s)` with two. The hint too.
- MCP: `adc_rate_hz` of the schema, its default. README, CHANGELOG, the
  skill.

### Flat

After the filter of Hi-res, at the rate of the samples, a symmetric FIR
of five taps with the shape of the inverse of what Hi-res has at that
order and ratio: the filter, or the mean below `CIC_RATIO_LEAST`. It is
fitted when the `Decimator` is made, by least squares from 0 to a quarter
of the rate, its taps adding up to one so that a level comes out as it
went in. Order 3, ratio 50: 1.432, -0.250, 0.034. Within 0.03 dB up to a
quarter of the rate, 0.1 dB up to 0.27 of it; order 2 to 0.29, order 4 to
0.26.

What it costs, of order 3, with the noise of the ADC as it is folded by
the filter: the noise 1.27 times as much (2 dB, a third of a bit), what
the signal has next to half the rate 6 dB more, of what folds in there
too, and an edge that overshoots by up to 6 %. So it is a choice:
`Flat`, next to `Filter`, on as it comes, off with Sample and Peak detect;
`hi_res_flat` in `gui.conf` and of `set`/`get_state`. Peak detect has
none: its band is what it is for, and what its trigger is found in is
as it was. The bits the header tells stay as they are: a guess, ~.

- Each sample is of the middle of five: the first two after those the
  filter drops are dropped as well, and two more are read at the end.
  `raw_for` and `raw_at` have them; everything shown is of the same
  samples, and the trigger of Hi-res is found in them.
- `decimate::response` has the FIR in it: THD sets the harmonics right
  by what is let through.
- `decimate::flat_up_to(acquisition, order, ratio, flat)`: up to what
  part of the rate the samples are within 0.1 dB of the signal. Half the
  rate for Sample and where there is one sample of the device to one.

### Telling it

- Of each trace, the frequency of the mean period: where it is above
  `flat_up_to`, the header, after clipped and aliasing, says
  `1 kHz reads 1.7 dB low`, with the hover telling that Hi-res (or the
  mean of Peak detect) holds it down at this rate and that a faster time
  base does not. Of the setting and the frequency alone, in `Config` of
  the worker, with tests.
- `get_measurements`, of each channel: `droop_db`, what the samples have
  less of the fundamental than the signal, and `beyond_flat`.
- THD: each harmonic set right, as now; `thd_harmonics_left_out`, how
  many of the second to the tenth are not counted, being at or above half
  the rate or held down too much, in `get_measurements`, and in the hover
  of THD in the readout.
- (c) of the request, more samples at slow time bases where the signal
  is fast for them, is not done: with the FIR and the warning a faster
  time base is what is said.

### Steps

- [x] 1. GUI: `adc_rate` 24 MS/s as it comes, the label of `Max`, the
      schema; tests that meant `Max` say so. README, CHANGELOG, the
      skill.
- [x] 2. Lib: the FIR, `response` and `flat_up_to` with it, the delay.
      Tests: sines at 0.02, 0.1, 0.2, 0.25 and 0.3 of the rate, orders 2
      to 4, ratios 4, 50 and 500: within 0.1 dB up to a quarter with it,
      and as `cic_response` has it, within 0.05 dB, without; beyond the
      flat part at 0.3. A level stays as it is, the step where it is, no
      seams.
- [x] 3. GUI: `Flat`, `gui.conf`, `set`/`get_state`, with their tests.
      Test with the virtual device: a sine at 0.02 to 0.3 of the rate,
      Hi-res, the amplitude of its samples, as above.
- [x] 4. GUI: the warning, `droop_db`, `beyond_flat`,
      `thd_harmonics_left_out`. Tests: the virtual sine with its second
      and third at a time base where the third is at 0.3 of the rate,
      THD as set; the fifth of a sine made into samples by the
      `Decimator`, near 0.3 of the rate, set right, and beyond the limit
      told as left out. README, CHANGELOG, the skill.
- [x] 5. Through the MCP server with `--virtual` under Xvfb: 1 kHz at
      200 ms a division, its Vpp with and without `Flat`, the warning.
      On the device, if it is at hand: the same, of the calibration
      output.

The warning that aliasing is likely is of any sine above a sixth of the
rate, and `Flat` is flat up to 0.27 of it: with `Flat` the droop alone
would never be told in the header. Where both are, the header has both,
`Aliasing likely: Fs/2 2.500 kHz · CH1 -0.3 dB`, and its hover what each
is. Without `Flat`, from 0.05 to a sixth of the rate, the droop is told
alone: `CH1 600.0 Hz reads 0.6 dB low`.

With `--virtual --mcp` under Xvfb, a fresh `gui.conf`: 24 MS/s and `Flat`
as it comes. A sine of 2 V peak to peak, 0.7071 V AC RMS, at 200 ms a
division, 5 kS/s:

| | AC RMS, `Flat` | `droop_db` | AC RMS, without | `droop_db` |
|---|---|---|---|---|
| 1 kHz, 0.2 of the rate | 0.7084 V | -0.02, flat | 0.5788 V | 1.74 |
| 1.5 kHz, 0.3 of the rate | 0.6847 V | 0.28 | 0.4472 V | 3.98 |
| 600 Hz, 0.12 of the rate | | | 0.6583 V | 0.62 |

Each reads low by what `droop_db` says, to 0.01 dB. Vpp reads less than
AC RMS has it: of five samples to a period the peaks are not among them.
`thd_harmonics_left_out` is 8 at 1 kHz, all but the second at half the
rate or above.

On the DSO-6022BE, CH1 x10 on the sound pin of the clock playing a sine
of 1 kHz, through the MCP server under Xvfb, two captures at each:

| time base | rate | AC RMS | THD | THD+N |
|---|---|---|---|---|
| 1 ms | 1 MS/s | 0.808 to 0.811 V | 0.22 to 0.28 % | 39 to 40 % |
| 10 ms | 100 kS/s | 0.752 V | 0.26 % | 0.6 % |
| 20 ms | 50 kS/s | 0.752 V | 0.25 % | 0.4 % |
| 50 ms | 20 kS/s | 0.752 V | 0.25 % | 0.37 % |
| 200 ms, `Flat` | 5 kS/s | 0.754 V | 0.24 % | 0.5 to 0.6 % |
| 200 ms, without | 5 kS/s | 0.616 V | 0.25 % | |

At 200 ms a division `Flat` reads the sine as from 10 to 50 ms, 0.02 dB
more, and without it 1.74 dB less, as told. At 1 ms the noise of the
stream of bits up to 500 kHz is in the AC RMS. Not of the calibration
output: the sine was at hand, and a square has harmonics that fold.

### After the review

What a review of the commits found, before they are pushed:

- [x] The droop in the header is kept for `TOLD_CAPTURES` captures after
      the one it was found in, as `Aliasing likely` and `Clipped` are:
      the period is not found in every capture of a signal near the
      limit, or of noise, and the header is not to change with each.
- [x] It is not told of a channel that was switched off since.
- [x] An edge overshoots by up to 7 %, not 6: 6.2 to 6.4 % of orders 3
      and 4, 6.6 to 7.2 % of order 2, of a step at every place between
      two samples, ratios 4, 24 and 500.
- [x] `droop_db` of nothing taken off is 0, not -0: it is in the JSON of
      `get_measurements`.
- [x] The comment of `thd_of_harmonics_near_the_limit`: the third, at 0.3
      of the rate, reads 3.5 dB less than the fundamental without
      `Flat`, not 2.7.
- [x] README: the lines of `ADC` and `THD` as long as the others.
- [x] Lib: an order that is none of `CIC_ORDERS` is the nearest of them
      for `response`, `flat_up_to` and `Flat` as it is for the filter.
      It was so already, the review had it wrong: both now take it from
      `clamped`, and a test holds it.

## The band of THD+N

On the same sine of 1 kHz `THD+N` read 39 to 40 % at 1 ms a division,
1 MS/s, and 0.4 to 0.6 % from 10 to 200 ms (above). Not distortion: at
1 MS/s the noise of the stream of bits up to 500 kHz is in it. Each is
right for the band it is of, and nothing tells which band that is.

The measurement stays as it is. What it is of: the samples with their
mean and the sine that fits them best taken off. The mean is all that is
kept out at the low end, so the band begins where a period is as long as
the samples, the rate by their number; nothing is kept out next to the
fundamental but the sine itself; and it ends at half the rate.

- `Distortion::band`: the two ends of it, as parts of the rate.
- The hover of the cell of `THD+N` tells it, `Of all from 100.0 Hz to
  500.0 kHz, half the sample rate`, and that two of them compare only
  over the same band. The cell stays.
- `get_measurements` has `thd_n_band_hz`, `[low, high]`, null where
  there is no `thd_n`. The description of the tool tells of it, that
  the figures compare only over the same band, and that audio analyzers
  have 20 Hz to 20 kHz.
- README, of the measurements: a sentence of it, and of the time base
  for a figure of the audio band.

A limit, as it is cheap: `THD+N up to` in the menu `Measure`, `Half the
rate` as it comes, 20, 22 or 80 kHz, and `thd_n_limit_hz` of `set`. What
is left of the samples, weighted, is filled up with zeros to a power of
two and transformed, and the squares up to the limit are summed: a wall,
nothing of what is above it. The hover and `thd_n_band_hz` have the limit
then. A limit at half the rate or above is none. Kept in `gui.conf` as
`thd_n_limit`. `THD` is not of it: its harmonics are counted as before.

- [x] 1. `analysis`: `Distortion::band`. GUI: the hover. MCP:
      `thd_n_band_hz` and the description. README, CHANGELOG.
      Test, with the virtual device: a sine of 1 kHz with noise of so
      many steps, without Hi-res, at two time bases; `THD+N` is the noise
      there is in the band told.
- [x] 2. The limit: `analysis::distortion_within`, `ThdNLimit` in
      `measure`, the menu, `gui.conf`, `set`. Tests: noise up to a part
      of the rate is that part of it, a harmonic above the limit is not
      in it; with the virtual device and Hi-res, at two time bases
      `THD+N` up to 20 kHz is the same, and without the limit it is not.
- [x] 3. Tried through the MCP server with `--virtual`.

With `--virtual --mcp` under Xvfb, a fresh `gui.conf`: Hi-res, the ADC at
24 MS/s. A sine of 1 kHz, 2 V peak to peak at 500 mV a division, with
noise of 8 steps, which is 0.93 % of the sine in 20 kHz. `thd_n` and
`thd_n_band_hz` of `get_measurements`, one capture each:

| time base | rate | no limit | its band | 20 kHz | 80 kHz | band of 80 kHz |
|---|---|---|---|---|---|---|
| 1 ms | 1 MS/s | 4.30 % | 100 Hz to 500 kHz | 0.97 % | 1.98 % | to 80 kHz |
| 10 ms | 100 kS/s | 1.39 % | 10 Hz to 50 kHz | 0.92 % | 1.39 % | to 50 kHz |
| 20 ms | 50 kS/s | 0.98 % | 5 Hz to 25 kHz | 0.93 % | 0.98 % | to 25 kHz |

A limit that is none of the three is refused and the one before stays.
Where there is no `thd_n` the band is null. The hover and the menu are
not reached by the tools: not looked at. Not tried on the device.

What a review of the two commits found, before they are pushed:

- [x] 1. With a limit `THD+N` may be less than `THD`: the harmonics above
      the limit are in `THD`, to half the rate, and not in `THD+N`.
      Meant so, and told nowhere: the hover of the cell, that of
      `THD+N up to` in the menu, README and the description of
      `thd_n_limit_hz` tell it.
- [x] 2. A fundamental above the limit: what is below the limit, against
      a sine that is not in the band, is no figure of anything.
      `Distortion::thd_n` is an `Option`, `None` then, and so is the band
      for the window and `thd_n_band_hz`; `THD` stays. The cell is `—`
      and its hover tells why. Test.
- [x] 3. `distortion` is of the tests alone and has the description, and
      two comments point at it, which `cargo doc` finds broken: the
      description goes to `distortion_within`, the comments point there,
      and `distortion` to the tests of `analysis`; those of `device` call
      `distortion_within`.
- [x] 4. `rest_of_sine`: the frequency at half the rate is never reached
      with a limit, which is below it: what counted it once is taken out,
      and the last one summed is kept below it.
- [x] 5. `limits_hz` of `remote` names the three limits again: of
      `ThdNLimit::ALL` those that have Hz.
- [x] 6. `set` takes `thd_n_limit_hz` where its keys have it, after
      `measures`. The table above had two columns named `band`. The
      skill `rusty6022-mcp`, which is not of the repository, tells of
      `thd_n_band_hz` and `thd_n_limit_hz`.

Tried with `--virtual --mcp` under Xvfb, Hi-res, a sine of 2 V with a
third harmonic of 3 % and noise of one step:

| sine | limit | `thd` | `thd_n` | `thd_n_band_hz` |
|---|---|---|---|---|
| 10 kHz | none | 2.98 % | 4.21 % | 1 kHz to 5 MHz |
| 10 kHz | 20 kHz | 3.01 % | 1.40 % | 1 kHz to 20 kHz |
| 50 kHz | 20 kHz | 2.97 % | null | null |
| 50 kHz | 80 kHz | 3.05 % | 0.18 % | 5 kHz to 80 kHz |

A limit of 30000 is refused as before. The hovers are not reached by the
tools: not looked at. Not tried on the device.

## A review of the UX

The window was looked at with `--virtual --mcp` under Xvfb, in every view,
with the zoom, the histogram, the cursors and all the measurements, with a
signal that clips and with none connected, and next to the code. Nothing
was dragged or pointed at: what the mouse does is from the code. Not
looked at with the device. What was found, the first first:

Shown wrong:

- [x] 1. In `XY` the state is drawn over the rate: `Hi-res, ~10 TRIG`.
      The screen is a square there and too narrow for both. The header
      of a graph is over its room now, caption and state, not over the
      square in it.
- [x] 2. The label of the histogram, of how many captures and the mean
      and deviation of each trace, is on the screen, over the traces and
      the `Y1` and `Y2` of the cursors; with the zoom, which leaves the
      screen a third of the height, over most of its right. It belongs
      above the strip or below the screen. Below: at the right of the row
      of `View`, which has room in the time view, the only one with a
      histogram; the strip is too narrow to have it above. A PNG of the
      screen has it no more.
- [x] 3. The measurements of a channel that clips look as good as any:
      `Vpp 1.02 V` of 3 V at 100 mV per division, and only the header
      says `CH1 clipped`. The row is to tell: its colour, or `>` before
      `Vpp`, `Min` and `Max`. What is of the levels is red, all but
      `Freq`, `Period`, `Duty` and the widths, for as long as the header
      says it; `Vpp` has `>`; the row of the math trace too when either
      channel clips; the name of the row tells why when pointed at.

Missing in what is done most:

- [x] 4. The trigger level is set in divisions, `0.00 div`, and is a
      voltage everywhere else: README, `level_v` of the MCP server. Volts
      in the panel, the unit of the math trace for it, and the value next
      to the marker while it is dragged. The positions of the channels
      may stay in divisions, with the volts told.
- [x] 5. The wheel of the mouse does nothing on the screen. The time
      base; with Shift, or over the marker of a channel, its scale; in
      the zoom its time base; in the spectrum the span.
- [x] 6. `Single` is not to be had while running: two presses, `Stop`
      and `Single`, where a scope takes one.
- [x] 7. No keys for the scale of a channel or the trigger level, at
      half of the signal, and the keys are told in README alone: a list
      of them in the window, with `?` or `F1`.
- [x] 8. Presets of the settings: what the controls show, kept under a
      name and had back with it. A menu in the toolbar: the presets,
      `Save as…`, `Delete`. What a preset holds is `Settings` and what
      is of the view with it: the view, the measurements, the zoom, the
      cursors, the spectrum; not the window, the MCP server or the zeros.
      Kept as files of the format of `gui.conf`, one for each, in
      `rusty6022/presets` of the configuration folder, so that they can
      be copied and given away; `state.rs` reads and writes them. A tool
      of the MCP server for them. To decide before it is made: whether
      the probe and `ac_mod` are of a preset, being of what is plugged
      in and not of what is measured, and whether some come with the
      program, as for audio: `Hi-res`, 20 ms per division, `THD+N up to`
      20 kHz.

The layout:

- [x] 9. The rows below the screen have no order: cursors, `Retain`,
      `Clear`, `Log`, `Histogram`, `Smooth`, `Measure`, `View`, `Math`,
      and others with each view. `Log` is left of the `Histogram` it is
      of, and `Clear` does not say of what. `View` to the toolbar; what
      is of the drawing, `Smooth`, `Retain`, `Histogram` and its `Log`,
      together; the cursors by themselves.
- [x] 10. `Math` is in the row of `View` and is a trace, as the channels
      are: a section of its own in the panel. It goes without a word when
      channel 2 is turned off.
- [x] 11. The table of the measurements takes the height of the screen:
      seven rows with all sixteen of two channels and the math trace, and
      a window of 1200 by 560 with the zoom has little screen left. A
      line or two of `name value`, or a table that folds.
- [x] 12. `XY` has the rows of the time and voltage cursors, which are
      not there. In roll the zoom at 100 µs of 200 ms per division is
      three samples and the curve between them: not offered so far down.
- [x] 13. `Signal` and `Device` are below the fold at 740 of height, and
      `Device`, closed, has `Calibrate zero` and `MCP server`. `Test
      signal`, a line, into `Device`.

The spectrum:

- [x] 14. No logarithmic axis of the frequencies. For sound, which `THD`,
      `THD+N` and dBu are of, all that matters is in the first pixels of
      0 to 500 kHz. `Lin` and `Log`; `Span` is not in place of it.
- [x] 15. The markers start where nothing is, 124.8 and 249.1 kHz at
      -73.7 dBV: on the peak and its second harmonic when first turned
      on, and a button that puts one on the peak.

Small things:

- [x] 16. A signal beyond the screen that does not clip, 1 V at 100 mV
      per division, is cut by the edges and nothing tells: arrows at the
      edge.
- [x] 17. The status bar says `Running.` and little else, and the
      captures a second are in the toolbar. The time and the voltage
      under the pointer could be there.
- [x] 18. The hovers of `Acquire`, `ADC` and `Calibrate zero` are half a
      screen of text. A line of what it is first, the rest below or in
      README.
- [x] 19. With no device the last capture stays as it was, with a grey
      `OFFLINE`, and looks alive: the traces dimmed.

### 4 to 7: what is done most

How each is made, before it is:

4. The level in volts.
   - `Level` in the panel stays a slider of `trigger_level_div`, which
     keeps the steps of the screen, and tells and takes volts of what the
     trigger is of, as `level_v` of the MCP server does: the unit of the
     math trace for it. `format::parse_volts` reads what is typed: `0.5`,
     `500 mV`, `500m`, `1.2 V`.
   - `50 %` next to it, and the key `T`: the level halfway between the
     least and the most of the trace the trigger is of, on the screen.
     `Settings` and the traces alone: a function with a test.
   - A `Marker` has what it tells, drawn next to it while it is pointed
     at or dragged: the trigger level in volts, a channel its position in
     divisions and in volts. On the zoom as well.
5. The wheel, over the screen, a step of the ladder for each notch; a
   touchpad, which tells points, 50 of them for one.
   - Up is closer: a faster time base; over the zoom, that of the zoom;
     over the spectrum, a smaller span.
   - With Shift, the scale of a channel, up for a smaller one: the
     channel the trigger is of, channel 1 where that is the math trace.
     Over the marker of a channel at the left, the scale of that one,
     without Shift.
   - `ScreenAction` and `GraphAction` tell what the pointer is over;
     `App` does the steps. Not while `Auto` finds settings.
6. `Single` while running: `can_single` is `can_acquire`. The tool
   `acquire` of the MCP server does so already.
7. Keys.
   - `↑` and `↓`: the scale of the channel as with Shift and the wheel,
     `↑` for a smaller one, a larger trace.
   - `T`: the trigger level at half, as `50 %`.
   - `?` and `F1`: a window with the keys and what the mouse does, and a
     `?` at the right end of the toolbar; `Esc` closes it. README has the
     same.

Done so, and tried with `--virtual --mcp` and `xdotool` on an Xvfb of
1400 by 900: the level typed and told in volts, `50 %` and `T`, the
markers telling what they are at, the wheel over the screen, the zoom,
the marker of a channel and the spectrum, and not over the panel, `↑`
and `↓`, `S` while running, and the window of `?`. Not looked at with
the device, nor with a mouse or a touchpad: a notch of `xdotool`, the
press and the release of button 4, came as two events of a line each
and made two steps, which a wheel on a real pointer should not.

### 8 to 13: presets and the layout

How each is made, before it is:

8. Presets.
   - A preset is a file of lines as `gui.conf` has them, `NAME.conf` in
     `rusty6022/presets` next to it. It has what the controls show and
     how the capture is shown: the settings, the view, the measurements
     and whether they are shown, the zoom, the cursors, `Smooth`,
     `Retain`, the histogram and the spectrum. Not the window, the
     folder of the exports, the MCP server, the zeros, `ac_mod` and the
     signals of the virtual device: those are of the program and of what
     is plugged in. The probe is in it: the scale says nothing without
     it. None come with the program.
   - Taking a preset sets what its file has and leaves the rest: a file
     of three lines written by hand sets those three. `State::take_text`
     does so, and `from_text` is that over the defaults.
   - A name is what a file can be called on every system: no `/ \ : * ?
     " < > |`, no control character, no dot first, 64 characters at
     most.
   - `Presets` in the toolbar: the names, which take one; `Save as…`, a
     small window with the name, the last one taken or saved in it, and
     `Save`, `Replace` where there is one of that name; `Delete`, a menu
     of the names. The status bar tells what was done, or why not.
   - `preset` of the MCP server: `action` of `list`, `load`, `save`,
     `delete`, and `name`. `load` answers with the settings.
9. The rows below the screen.
   - `View` to the toolbar, after `CSV` and `PNG`.
   - The first row below the measurements is of what is shown and how:
     `Measure`, then `Smooth`, `Retain` with `Graded`, `Histogram` with
     its `Log` after it, and `Clear`, which says of what when pointed at
     and is next to what it clears. In the spectrum, in place of those of
     the drawing, `Of`, `Points`, `Span`, `Average`.
   - Then the cursors, a row for each, by themselves. What the histogram
     found is at the right of the row of the time cursors, which its
     window is of.
10. `Math` is a section of the panel after the channels, in its colour.
    With a channel off it is there, disabled, and says that it needs
    both.
11. The measurements fold: a checkbox before `Measure`, and the key `M`.
    Folded, they take no line.
12. `XY` has no rows of cursors. The zoom is offered down to the time
    base that leaves it 50 samples of the screen, five to the division,
    and is kept there: `Settings::zoom_scales`, for the panel, the wheel
    and `set` of the MCP server.
13. `Test signal` is a line of `Device`, which is open as it comes. A
    channel that is off shows `Enabled` alone.

Done so, and tried with `--virtual --mcp` and `xdotool` on an Xvfb, at
1280 by 740 and at 1200 by 560: a preset kept with `Save as…` and Enter,
taken and deleted in the menu, and all of it with `preset`; the three
views, the measurements folded with `M`, the zoom asked for at 100 ns of
2 ms per division and kept at 10 µs. What the histogram found is a row of
its own, not at the right of the time cursors as planned: with three
traces it did not fit there, nor in any other row. Not looked at with the
device.

### 18: the hovers

A hover says what the thing is and what to choose, in three lines or
so; why it is so is in README, which has all of it already. `Acquire`
tells each of its three where it is chosen, and of the one that is on.
So `Acquire`, `Filter`, `Flat`, `ADC`, `Calibrate zero`, `MCP server`,
`Points`, `Span`, `Retain`, `Graded`, `Histogram`, `THD+N up to`, and
what the header of the screen tells when its rate, `clipped`, `Aliasing
likely` or `reads low` is pointed at: those keep their figures.

### The toolbar

It had six groups of buttons with a separator between each. At the left
stay the three that are of capturing: the device, `Run`, `Single` and
`Auto`, and the views. `Presets`, `CSV` and `PNG`, which keep and give
back, are at the right before `?`, with the room between as what parts
them. The captures a second are told at the right of the status bar:
half of 17 of the review.

### 14 to 17 and 19: the spectrum and small things

How each is made, before it is:

14. The frequencies on a logarithmic axis.
    - `Log` after `Span`, kept as `spectrum_log` and of a preset. The
      axis is then from the first level above 0 Hz, the step of the
      spectrum, to the span: 0 Hz has no place on it.
    - The lines across are at 1 to 9 of each decade, in place of the ten
      divisions, with the decades told below, and 2 and 5 of them where
      there are few. `Graph` takes where its lines are.
    - The markers stay at their frequency, and are dragged along the
      axis as it is. How far one reaches for a peak is of the points
      between two levels where it is, which is not the same all along.
15. The markers, not put anywhere yet, are on the highest peak of the
    span and on twice its frequency, and stay with them from capture to
    capture: `M1`, `M2` and `ΔL` then tell the second harmonic against
    the fundamental. Dragging one leaves both where they are. `To peak`
    in their row puts them back. A file of settings has
    `spectrum_markers=peak` for it, so a preset can say so.
16. Where a trace is beyond the top or the bottom of the screen, an
    arrow of its colour at that edge points to where it went: at each
    place it leaves, not closer to one another than 24 points. Of the
    band of `Peak detect` as well, on the zoom too, whether it clips
    or not.
17. The status bar tells, at its right before the captures a second,
    what is under the pointer: over the screen and the zoom the time
    from the trigger point, from the right edge of samples that roll,
    and the volts of each channel and of the math trace there, each in
    its colour; over the spectrum the frequency and the level; over XY
    the volts of both channels. `ScreenAction` and `GraphAction` have
    where the pointer is.
19. With no device the traces are drawn at less than half of their
    colour, the retained ones and those of the spectrum and XY too.
    Stopped is not that: its capture is of a device that is there.

Done so, and tried with `--virtual --mcp` and `xdotool` on an Xvfb at
1280 by 800: the axis by the logarithm at 2 ms and 5 ms per division,
the markers on 1 and 2 kHz of a sine with 1 % of THD, one dragged to
3 kHz and both put back with `To peak`; the arrows of a sine of 1 V at
200 mV per division, of the square below it and of their sum, on the
screen and the zoom; what is under the pointer in the three views; the
traces dim after `disconnect`, the bars of the histogram with them,
which the plan did not say. Not looked at with the device.

Where the fundamental is in the first levels of the spectrum, 1 kHz at
2 MS/s with 2048 points, the axis by the logarithm begins at it: a
slower time base or more points have it further right.

### What a review of the commits not pushed yet found

Eight things, of what was added since 0.1.0: none is of a release, so
`CHANGELOG.md` has nothing of them. How each is put right, before it is:

1. A preset with another time base had its zoom moved, as if the time
   base had been changed by hand. `load_preset` sets `zoom_of_scale` to
   the time base that came with it: the place of the zoom is the
   preset's.
2. `50 %` and `T` with `Peak detect` took the middle of the band, where
   the trigger, which is of the means, may never pass. `Trace::middle`
   is of `divs` alone.
3. Where no time base is left to the zoom, a faster one of a preset, of
   `gui.conf` or of `set` stayed and was shown with fewer than 50
   samples; the row of `Zoom` was all grey, its box too, and told there
   was no faster time base. `zoom_shown` shows only a time base of
   `zoom_scales`; the box stays to be ticked, the time base alone is
   grey and tells of the 50 samples.
4. A preset kept with the cursors of levels of the spectrum never
   dragged did not put them back. `spectrum_levels=auto`, as
   `spectrum_markers=peak`.
5. `preset_name` let through the names Windows has for devices, `CON`,
   `NUL`, `COM1` and the like, with or without an extension. They are
   refused, and `Save as…` tells of replacing whatever the case of the
   letters, as the file systems of Windows and macOS have it; the name
   then kept is the one there is.
6. A swipe sideways on a touchpad turned the time base. Sideways counts
   only with Shift, as the event has it.
7. The wheel and `Span` chose among the spans of the rate of the
   settings, the graph is of the rate of the capture: not the same once
   the time base is changed while stopped. Both are of the spectrum
   that is shown, where there is one.
8. The comment of `measures` in `take_text` is above `measures_on`. Back
   to where it belongs.

Trying 1 with `--virtual --mcp` showed the same of `set`: a place of the
zoom given with a time base in one call was moved for that time base.
It is where it was put, as the trigger level set with a scale is.

## The screenshots, a third time

The screenshots are of the program before the presets, the rows below
the screen put in order, the trigger level in volts, `ADC` and `Flat`,
the zeros found and what is under the pointer. They are taken again, of
the same signals with the same settings as in "The screenshots again",
under Xvfb at 1280×740 with a `gui.conf` of their own, with `--run
--mcp`: the picture is that of `screenshot` with `"area": "window"`,
what the settings file does not have is set with `set`, and `Average`,
which neither has, with xdotool, which also takes the pointer off the
screen: what is under it is told in the status bar. The zeros of the
device are taken over from the `gui.conf` of the user, so that 0 V is
where it is.

- [x] 1. `time.png`: CH1 on the calibration output, 1 kHz, 500 mV/div,
      200 µs/div, `Hi-res`, `Smooth`, time and voltage cursors on a
      period.
- [x] 2. The PDM at 10x: `pdm-bits.png`, `pdm-bits-graded.png` at
      1 µs/div and `pdm-band.png`, `pdm-band-graded.png` at 2 ms/div,
      1 V/div, `Sample`, `Retain` of a second; `pdm-hires.png` at
      2 ms/div, `Hi-res` of order 3, no `Retain`.
- [x] 3. The PDM at 1x: `pdm-bits-1x.png`, 1 V/div, 500 ns/div, `Hi-res`
      of order 3 with `ADC` at `Max`, `Retain` of a second, graded,
      `Smooth` off; `spectrum.png`, 1 V/div, 1 µs/div, `Sample`, 2048
      points, the mean of 16, `Hann`, the frequencies not by their
      logarithm.
- [x] 4. `docs/pdm.md` and the README checked against the new pictures.

The probe is told as it is, x10 where it is at 10x: the pictures before
had x1 there and a tenth of the volts. `Hi-res` has the ADC at 24 MS/s as
it comes, but for the bits at 1x, which the text tells of at 30 MS/s.
`pdm-hires.png` and `spectrum.png` are again the ones of a series most
like what the text tells: the spectrum without the line of 0101 at 2 MHz
that a quiet part of the sound puts on the first arch. The pictures went
through `optipng`.

Read against the pictures, the README told of `Hi-res` at 30 MS/s where
`ADC` has it at 24 MS/s as it comes, of `Clear` next to `Retain`, which
is at the end of the row, of `Of`, which is there only with more than
one trace, and of the row of `Window` as the second below the spectrum,
which is below those of the markers. `docs/pdm.md` tells that the bits at
1x have `ADC` at `Max`, and what the sound of `Hi-res` is made of.

## What a review of the architecture found

`REVIEW.md`, of another session, has four findings. Read against the
code, all four are as it tells; none loses samples or harms the device.

1. Samples that roll, CH2 on, CH1 off and on again: real. `Stream::fits`
   knows how many channels the device samples and not which are shown,
   and with CH2 on that number stays 2. `push` leaves CH1 out meanwhile,
   its filter and its samples stay as they were, and the new ones go
   right after the old. The traces end at the right edge, so CH1 has a
   seam with samples of another time left of it, until a screen has
   passed.
2. Zeros changed while the samples roll: real, and small. Only `Forget`
   of the zeros gets there: the zeros the worker finds itself begin the
   screen anew. The step is of a few steps of the ADC and lasts a screen.
   The histogram and the retained traces keep captures of the zeros
   before in the same way.
3. `acquire` with `single` answered as done after a stop: real. A stop
   from the window or another call, or an error that stops capturing,
   answers with the state and no error, though no capture came. `auto`
   alike. `Wait::Capture` has it right already.
4. `Place` without the bus: real as read, and far: two scopes on two
   host controllers at the same ports, one with the firmware and one
   without. `find` takes the first scope there is anyway: with two of
   them nothing chooses.

### Before 0.2.0

Small, and tried without a device, a commit each with its test:

- [x] 1. GUI: `Stream` keeps `enabled` and `fits` compares it: with
      other channels shown the screen that rolls begins anew, as with
      any other config. A test with the virtual device: CH1 off and on
      with CH2 on, both traces of one length after it.
- [x] 2. GUI: `Command::Zeros` begins the screen that rolls anew when
      the calibration is another after it. In the window, zeros that
      changed, forgotten or found, clear the histogram and the retained
      traces. A test of the worker: no step in a constant signal.
- [x] 3. GUI: `Wait::Single` keeps the count of captures as
      `Wait::Capture` does: stopped with a capture since is the answer,
      stopped without one an error, with what failed if something did.
      `Auto` tells whether it was ended before it was through, and
      `Wait::Auto` answers with an error then. A test in `auto.rs`; tried
      over `--mcp` with `--virtual`: a `single` that waits for a trigger
      and an `auto`, each stopped by another call, answer with the error,
      and both as before when left alone. README and CHANGELOG tell it.

### Backlog, after 0.2.0

- [ ] 4. Lib: `Place` with `bus_id`. A line, but in the way the device
      comes back after the firmware, on three systems, and whether the
      bus is told the same before and after is to be tried on each with
      a device. Not in a release candidate for a case nobody has.
- [ ] 5. What the review tells of the architecture: one place for what
      makes gathered data stale, numbers for the requests to acquire,
      the coordination out of `App`. Worth it once a third such bug
      comes; 1 to 3 above are fixed where they are.

## CONTRIBUTING.md

For those who want to send a report or a change, and are no agent:
AGENTS.md has the layout and the device for those who work on the code,
CONTRIBUTING.md what is asked of what is sent. What both need, the checks
and the conventions, stays in AGENTS.md and is told short here, with a
link, not twice in full.

- [x] 1. `CONTRIBUTING.md`: reports and what they should have (the
      version, the system, the device, the log); devices nobody tried;
      working without a device; the checks before a change is sent; what
      a change brings with it (tests, README, CHANGELOG, whether it was
      tried on hardware); commits; the firmware and the EEPROM; the
      licence; changes made with an agent, which are welcome and are
      to be told as such: in the pull request, by a `Co-Authored-By`
      in the commit, and in a report.
- [x] 2. README and AGENTS.md point at it.

Nothing for the CHANGELOG: the program is as it was.

## A window for the settings of the program

`Device` in the panel has what is of the device and what is of the
program in one section. What is of the program, and is set once and left,
goes to a window of its own, `Settings`, opened by `⚙` in the toolbar,
left of `?`.

- In the window: `Modified for AC coupling`; `MCP server` with its
  address or its error; the version of the program with `Copy info`,
  which copies it, last, as what is about a program is.
- Laid out as the window of the keys is, a grid: what a row is of in
  strong letters at the left, `Device`, `Control`, `Program`, and the
  row at the right. The names of the boxes are as they were under
  `Device`.
- Left under `Device`: the device and its firmware once connected,
  `Test signal`, `Calibrate zero` and `Forget`.
- The window is as that of the keys: in the middle, not to be resized,
  closed by its cross, its button or Escape. One of the two at a time:
  opening one closes the other, as both are in the middle.
- No key for it: it is not opened often.

- [x] 1. GUI: `app/settings_window.rs` with the window, `settings_open`
      in `App`, the button; the three out of `device_controls`. README,
      CHANGELOG and AGENTS.md tell it. Looked at under Xvfb with
      `--virtual`.

## `CSV` and `PNG` in one menu

Two buttons of the toolbar that do alike, saving what the screen shows,
become one menu, `Export`, where they were: after `Presets`, before `⚙`.

- Its entries: `CSV…` and `PNG…`, each with its key, Ctrl+S and Ctrl+P,
  at the right of the entry, and what is told when it is pointed at as
  the buttons had it. The keys stay.
- The menu is not to be had when nothing can be saved, as the buttons
  were.
- `Export` and not `Save`: `Presets` has a `Save as…` of its own.

- [x] 1. GUI: the menu in the toolbar. README, CHANGELOG and
      CONTRIBUTING.md name it. Looked at under Xvfb with `--virtual`.

## The screenshots, a fourth time

The screenshots are of the program before the window of the settings,
`⚙` in the toolbar, the menu `Export` in place of `CSV` and `PNG`, and
`MCP` in the status bar. They are taken again of the device, of the same
signals with the same settings as in "The screenshots, a third time" and
in the same way: under Xvfb at 1280×740 with a `gui.conf` of their own
that has the zeros of the user's, `--run --mcp`, `screenshot` with
`"area": "window"`, `Average` with xdotool, `optipng`.

- [x] 1. `time.png`: CH1 on the calibration output, 1 kHz, 500 mV/div,
      200 µs/div, `Hi-res`, `Smooth`, time and voltage cursors on a
      period.
- [x] 2. The PDM at 10x: `pdm-bits.png`, `pdm-bits-graded.png` at
      1 µs/div and `pdm-band.png`, `pdm-band-graded.png` at 2 ms/div,
      1 V/div, `Sample`, `Retain` of a second; `pdm-hires.png` at
      2 ms/div, `Hi-res` of order 3, no `Retain`.
- [x] 3. The PDM at 1x: `pdm-bits-1x.png`, 1 V/div, 500 ns/div, `Hi-res`
      of order 3 with `ADC` at `Max`, `Retain` of a second, graded,
      `Smooth` off; `spectrum.png`, 1 V/div, 1 µs/div, `Sample`, 2048
      points, the mean of 16, `Hann`, the frequencies not by their
      logarithm.
- [x] 4. `docs/pdm.md` and the README checked against the new pictures.

`pdm-hires.png` and `spectrum.png` are again the ones of a series, of
eight each, most like what the text tells. Display 99 was taken by an
Xvfb of 640×480 left from before, and `xvfb-run -n 99` used that one
without a word: the window is drawn at its own size all the same, but
the pointer does not get below 480, and `Average` was out of its reach.
The spectrum is of a display of its own, of the size of the window.

Read against the pictures, `docs/pdm.md` and the README are as they
were: nothing they tell has changed.

## Plain English for --help, --version and MCP errors

a581db1 left three groups of user-facing text in the old style. Wording
only: options, JSON fields, error conditions and behaviour stay.

- [x] 1. `USAGE` in `main.rs`: CLI style, each line checked against the
      code (`--mcp-port` alone does not enable the server; `--log`
      truncates the file). The three messages of `refuse` with it.
- [x] 2. `versions()` in `app.rs`: `bundled firmware 0x…`. Nothing parses
      it: CI, README and CONTRIBUTING.md only name `--version`.
- [x] 3. Every error returned to an MCP client, in `remote.rs` and
      `mcp.rs`, and those of the presets in `presets.rs` and `state.rs`
      that the `preset` tool passes on: what is wrong, then what to call
      or change. The fragments the tests match with them.
- [x] 4. CHANGELOG line, the checks, `--help` and `--version` run and
      read, an error or two read over `--mcp --virtual`.

## `Device` in the window of the settings, and markers that stay put

Three things seen in the window:

- The readings of the markers of the spectrum are as wide as what they
  read, and `To peak`, right of them, moves with every capture.
- Under `Device` the virtual device is `Virtual 6022, made in the
  program`, which is not how the program tells things.
- Under `Device` a real one is `Hantek DSO-6022BE, firmware 0x0210, USB
  04B5:6022`, too long for the panel: the ID is on a line of its own.

What is done:

- `M1`, `M2`, `Δf` and `ΔL` are each in a place as wide as the widest
  they can read, a marker that reads nothing too.
- The virtual device is `Virtual 6022, simulated device`, wherever it is
  told: the hover in the toolbar, `Copy info`, `state` of the MCP server.
- What the device is goes to the row `Device` of the `Settings` window,
  `Not connected` without one, and `Calibrate zero` with `Forget` below
  `Modified for AC coupling` there. Under `Device` in the panel only
  `Test signal` is left.

- [x] 1. GUI: the places of the readings of the markers.
- [x] 2. GUI: `Connected::describe`, the rows of the window,
      `device_controls` with `Test signal` alone. README and CHANGELOG
      tell it. Looked at under Xvfb with `--virtual`.

The screenshots show `Calibrate zero` under `Device` still: they are of
the device and the PDM, and are taken again with the next that changes
them.

## The C runtime linked in on Windows

On a fresh Windows 11 the program does not start: `VCRUNTIME140.dll` is
missing. It is of the Visual C++ redistributable, which the MSVC target
links to unless told otherwise.

What is done:

- `.cargo/config.toml` has `-C target-feature=+crt-static` for the targets
  that are Windows with MSVC: the builds of the CI and those made by hand
  are the same, and nothing is to be set in the workflow. The gnu target,
  cross-compiled on Linux, is as it was: it links `msvcrt.dll`, which is
  of Windows.
- `RUSTFLAGS` set in the environment would take the place of it: the
  workflow sets none.

- [x] 1. CI: `.cargo/config.toml`, CHANGELOG and AGENTS.md tell it.

Not tried on Windows here: the `.exe` of the CI run is to be looked at
there, on an install without the redistributable.

## An installer for Windows

The `.exe` of a release is the program alone: nothing puts it into the
Start menu, and nothing takes it away again. An MSI does both, and is
made beside the `.exe`, which stays as it is for those who want no
installer.

`cargo-wix` makes it, with the WiX Toolset: v3.14.1, which the Windows
runner of GitHub has. `cargo-wix` 0.3.9 takes that one unless told
otherwise, and v4 and later are installed another way and ask a fee of
those who earn with them. It is a tool of the CI, not a dependency of the
program.

What it is to do:

- `rusty6022_gui/wix/main.wxs`, from the template of `cargo wix init`
  with what is not needed taken out: the program in
  `Program Files\Rusty6022\bin`, for all users, a shortcut in the Start
  menu, which the template has none of, the icon and the link in
  `Apps & features`, and `PATH` for those who ask for it, which is not the
  default: the program is one of a window.
- `wix/License.rtf`, the GPL as `cargo wix init` writes it: the installer
  shows it and puts it next to the program.
- The `UpgradeCode` stays what it is for good: by it a newer installer
  knows the older program and takes its place.
- The version of the MSI is that of `Cargo.toml`, three numbers, as that
  of `Info.plist`: Windows Installer knows no `-rc1`. The name of the file
  has what `git describe` says, as the `.exe`:
  `rusty6022-<version>-x86_64-windows.msi`.
- The CI, on Windows, after the `.exe` is copied: `cargo install
  cargo-wix`, a version named, then `cargo wix --no-build` of what was
  built already, into `dist`. Both files are in the one artifact, and both
  are attached to a release without a change to that job.
- The WinUSB driver is not installed by it: an `.inf` for it would have
  to be signed. README tells of Zadig as before, and that the installer
  is not signed either.

- [x] 1. CI: `wix/main.wxs`, `wix/License.rtf`, the step of the workflow.
      README, CHANGELOG and AGENTS.md tell it.

Not tried: there is no WiX here. `main.wxs` is XML that parses, no more
is known of it until a run of the CI made the MSI, and that is to be
installed on Windows, and taken away again.

The first run compiled it and did not link it: the icon and the license
were not found. `cargo wix` looks for them from the folder of the
manifest it is given, and `--package` alone leaves that the one of the
workspace.

- [x] 2. CI: `rusty6022_gui/Cargo.toml` named to `cargo wix`.

A review of the installer asked for four things. What is of each:

- An installer over one of the same version: real. Windows Installer
  compares three numbers, and rc3, every build of the CI after it and
  0.2.0 itself are all `0.2.0`. `MajorUpgrade` takes away what is older
  only, so the second installer puts its program over the first and
  leaves two entries in `Apps`, and taking one away takes the files of
  the other. rc3 is out with an MSI. `AllowSameVersionUpgrades='yes'`
  has it take the place of the same version too. ICE61 is then a warning
  of the linker, not an error.
- The key of the Start menu component in HKLM in place of HKCU: not
  done. HKCU is what ICE43 asks of a component with a shortcut that is
  not advertised, and the run of the CI has no ICE57 as it is, only
  ICE69, a warning. With HKLM it is ICE43 and ICE57 that are expected,
  as errors. What HKCU costs is one value left in the registry of the
  user who installed, when another one takes the program away.
- `cargo-wix` kept between the runs: not done, a minute of a run.
- Tried on Windows, with what the CI made:
  - [x] Installed anew: the program in `Program Files\Rusty6022\bin`,
        the shortcut starts it, `Apps` has the icon and the link.
  - [x] The MSI of one run over that of another, or over rc3: one entry
        in `Apps`, and the program starts.
  - [x] Taken away: the folder and the shortcut are gone, `gui.conf`,
        the presets and the zeros stay.
  - [x] The `.exe` alone on a Windows without the Visual C++
        redistributable.

- [x] 3. Installer: `AllowSameVersionUpgrades`.

`PATH` for those who ask for it is taken out again: the program is one
of a window, and who wants it in a terminal has the `.exe`. The
component and its feature go from `main.wxs`; README and CHANGELOG tell
of it no more. The folder stays `Program Files\Rusty6022\bin`. With one feature
left there is nothing to choose in a tree of them: the dialogs are those
of `WixUI_InstallDir`, the license and the folder.
An rc3 installed with `PATH` loses it with the upgrade, which takes the
older program away first.

- [x] 4. Installer: no `PATH` feature.

All four were tried by the user on Windows with the MSI and the `.exe`
of the run of the CI for item 4, and passed: installed anew, over an
installed one of the same version, taken away, and the `.exe` on a
Windows without the Visual C++ redistributable.

## An hour with the device

The program run for an hour with the DSO-6022BE, to see what only time
shows: memory that grows, a worker that stops, transfers that fail, an
MCP call left without an answer. Nothing of the program is changed
unless the run finds something.

The signal is the PDM of a clock on channel 1, probe x10: a 1 kHz sine
in a 4 Mbit/s stream, started again before each step, as it lasts only
seconds.

- [x] 1. The release build of `main`, under `xvfb-run` without
      `WAYLAND_DISPLAY`, with `--mcp --log` and a copy of the user's
      `gui.conf` and presets under an `XDG_CONFIG_HOME` of its own: the
      zeros of the device are in it.
- [x] 2. A script that goes round these for an hour, each a `set`, a
      `wait_for_capture` and what is read of the capture:
      - the bits: 30 MS/s, `Sample`, 1 µs/div, trigger `Normal`;
      - the audio: `Hi-res` at 10 ms/div, where 1 kHz and its level are
        known, and at 24 MS/s and `max`;
      - `Peak detect` at 1 ms/div;
      - two channels, 15 MS/s;
      - roll mode, 200 ms/div, for a screen and more;
      - the spectrum view, `get_spectrum`, `get_samples`, a screenshot;
      - the presets `PDM - audio` and `PDM - bits`, which have what
        `set` does not reach;
      - `single`, `stop`, `run`; `auto`; once a round `disconnect` and
        `connect`.
      After each step, to a file: the time the calls took, errors,
      `state`, and of the process the RSS, the threads, the open files
      and the CPU time.
- [x] 3. What it found: the growth of the RSS over the hour, steps that
      failed, what the log and `error.log` have, the frequency and the
      level of the sine over the run.

Done on 2026-12-10, `v0.2.0-rc3-3-g6340551`, DSO-6022BE, firmware
0x0210, Linux; the window under Xvfb, drawn by the GTX 1650.

- 68 rounds of 16 steps in 3604 s, 1083 steps: none failed. No error
  in `get_state`, the link never lost, no `error.log`, and in the log
  only what winit says of Xvfb as it starts. 247 thousand captures, 67
  times `disconnect` and `connect`.
- RSS 520 MB as it starts, 545 after two minutes, once every view had
  been shown, and then 546.2, 547.0 and 548.0 MB as the mean of each
  twenty minutes: under 1 MB in twenty minutes, which an hour does not
  tell from a heap settling. 40 threads and 68 open files throughout.
- 0.93 of a core, the same in each third of the hour.
- Captures a second, the least and the most over the hour: the bits
  at 30 MS/s 151 to 175, two channels 144 to 156, the spectrum 22.3
  to 22.7. Nothing got slower.
- The sine at 10 ms/div, `Hi-res`, 24 MS/s, 68 times: 999.929 to
  999.967 Hz, 0.7549 to 0.7564 V, THD 0.20 to 0.26 %. At `max`:
  0.7523 to 0.7527 V, THD 0.30 to 0.41 %. Rolling at 200 ms/div:
  999.937 to 999.948 Hz.
- The clip is 1000.00000 Hz of 31250 samples a second (decoded from
  `thd-speaker.bin` of the clock's sources), and the clock plays it at
  160 MHz over 40 and 128 bits a sample, whole dividers, nothing
  resampled: what is 57 ppm low is the two crystals, the clock's and
  the scope's, and which of them this does not tell.
- At 50 ms/div the step read 935 to 939 Hz and a THD of 60 to 400 %,
  64 times of 67. Not the program: the script started the clip again
  1.7 s after the step before had, the line rests for 35 ms as the
  clock does that, and the half second of the capture had it.

## Four hours with the device

Whether the RSS goes on growing: an hour had it at under 1 MB in twenty
minutes, which may be a leak or a heap settling. The same rounds for
four hours, with the RSS told apart into what is anonymous, of files
and shared, as `/proc/PID/status` has it. The step at 50 ms/div waits
for the clip before it to end.

- [x] 1. The run.
- [x] 2. The RSS by the half hour, and what else the four hours show.

Done on 2026-12-10, the same build, device and Xvfb as the hour.

- 235 rounds in 14404 s, 3756 steps: none failed. No error in
  `get_state`, the link never lost, no `error.log`, the log as in the
  hour. 868 thousand captures, 234 times `disconnect` and `connect`.
  40 threads and 68 open files throughout; 0.86, 0.86, 0.85 and 0.86
  of a core by the hour; captures a second as in the hour, the first
  twenty rounds and the last alike.
- Of the RSS, 550 MB at the end, 367.0 MB are of files and 88.8 MB
  shared, and neither moved by a kilobyte after the first round: the
  libraries of the GPU and what is shared with it. What moves is the
  anonymous part:

      30 min   58.0 MB      150 min   81.9 MB
      60 min   79.4 MB      180 min   82.7 MB
      90 min   80.0 MB      210 min   83.3 MB
     120 min   81.0 MB      240 min   84.6 MB

  - One step of 21 MB in the round at 30 minutes, 8 MB of it as the
    preset `PDM - bits` was loaded and 11 MB in the step at 50 ms/div;
    level for twenty minutes before it, and the same round passed 29
    times before and 205 after with nothing like it. Not explained.
  - After it 1.6 MB an hour, a line within 0.4 MB over three and a half
    hours (1.7, 1.4 and 1.5 MB by the hour). It does grow. A leak or a
    heap that frays, this does not tell: 59 MB of the 83 at the end are
    the `[heap]` of the process, the arena of the thread of the window.
- The sine, 235 times: 999.926 to 999.962 Hz, 0.7540 to 0.7564 V, THD
  0.21 to 0.31 %; at 50 ms/div, with the clip let end before, 999.937
  to 1000.030 Hz and the same THD.
- Once, at 83 minutes, the clock reset the connection of a `/play` and
  the screen that rolled had the end of the clip: the clock, not the
  scope.

Not done: what grows. The same rounds with `--virtual` under a heap
profiler would name it, if the virtual device shows the growth too.

## What grows

The anonymous memory grew 1.6 MB an hour over four hours with the
device. To find what does it, without the device and with nothing
installed (there is no heap profiler here, and gdb may not attach):
the rounds split among six programs with `--virtual`, an hour each at
once, and the growth of each compared.

- [x] 1. Six programs, each its own port, configuration and Xvfb:
      - `all`: the whole round, to see that the virtual device has the
        growth at all;
      - `fast`: the bits at 1 µs and 100 ns per division, two channels;
      - `slow`: `Hi-res` and `Peak detect` at 10 and 50 ms/div, the two
        that roll;
      - `views`: the spectrum and the two presets, with screenshots;
      - `churn`: `single`, the sweep of the time bases, `auto`,
        `disconnect` and `connect`;
      - `idle`: a capture left to run at 1 µs/div, `get_state` every
        ten seconds and nothing else.
- [ ] 2. Which of them grow, and by what a step; then the code of what
      the growing ones have that the others have not.

Done so far, all with `--virtual` under Xvfb, no step failing:

- The six programs told nothing of the growth. Each of them, `idle`
  with no command too, had its anonymous memory go up by about 20 MB
  once, between the 7th and the 27th minute, four minutes apart in the
  order they were started. Whatever that is, no step makes it; and
  with it in the way an hour did not show a slope. Two later programs
  did not have the jump in 90 minutes. Not explained.
- heaptrack, which the user installed, over 20 and over 80 minutes of
  the whole round, with a build that has frame pointers and line
  tables: the heap it counts as live went from 57 to 114 MB, 26 MB of
  it from `decimate.rs:474` under `capture_block` and 14 MB from the
  meshes of epaint. The process had none of that: its anonymous
  memory stayed at 90 MB. Both are memory one thread takes and
  another gives back; heaptrack seems to lose those frees. Its
  figures are not believed. It needs `--record-only`, or it opens its
  GUI at the end.
- `mallinfo2` of glibc written every 30 s by a preloaded library, 90
  minutes, two programs. With a capture left to run and no command
  the heap in use stayed at 54.6 to 54.7 MB and the arena at 60.80 MB
  from the 15th minute to the end, and the anonymous memory at
  53.9 MB: nothing grows there. With the whole round the heap in use
  was 55.4, 55.4, 55.9, 56.5, 57.0 MB as the mean of each quarter of
  an hour from the 15th minute, +1.5 to +1.8 MB an hour, and the
  anonymous memory 59.1, 60.0, 60.7, 60.9, 61.0 MB. `mallinfo2` has
  the main arena only, which is that of the window's thread.

So the growth is real, is that of the device run, and comes with
commands, about 25 KB a round of 16 steps: a capture alone does not
have it.

- [x] 3. Four programs with the logger, an hour each, a group of
      steps each, to find which commands it comes with. No step
      failed. The heap in use, MB an hour from the 15th minute:
      - the time bases and acquisition modes, 1740 steps: +0.9;
      - two channels, roll and spectrum, 634 steps: +0.5;
      - presets, `single`, the sweep and `auto`, 1039 steps: +3.2;
      - `disconnect` and `connect` alone, 8671 steps: +6.7, which is
        0.8 KB each.
- [x] 4. Whether it is of the calls of the MCP server: 24 000
      `get_state` in ten minutes to one program, `tools/list` without
      a pause to another. The heap in use stayed at 55.0 MB in both.
      It is not.

What is known: the growth comes with what changes the settings or the
link, about 0.8 KB a `connect` and 15 KB a round of presets, `single`,
sweep and `auto`; not with captures, not with calls that only read.
The 1.6 MB an hour with the device were of 16 such steps a minute for
four hours, which nobody does by hand. Where it is allocated is not
found: `handle_events` and what the window keeps in vectors show
nothing, and heaptrack does not tell. Left to do, if it is worth it:
a build with an allocator that counts what lives by where it was
allocated, run with `connect` and `disconnect` alone.

## Where it is allocated

Asked for: the exact place of what grows with `connect` and
`disconnect`. Nothing of this is committed: the allocator is a patch
for the search, taken out after.

- [x] 1. `alloc_count.rs`, a global allocator around the system's: a
      header before each block with its size and its site, the site
      being the return addresses of the stack as `_Unwind_Backtrace`
      of libgcc gives them, hashed; a table of fixed size with the
      bytes and blocks that live of each site. With `ALLOC_DUMP` set
      a thread writes the table to a file every minute, with the
      address the program is loaded at.
- [x] 2. A build with line tables in `target/prof`, `--virtual` under
      Xvfb, `disconnect` and `connect` alone for 25 minutes; the
      dumps of the 5th and the last minute compared, the sites that
      grew most named with `addr2line`.
- [x] 3. The code of those sites read, the cause told, and a fix
      planned if it is ours.

Found, 2396 `connect`s in 25 minutes: 2394 `BindGroup`s of 304 bytes
and 2394 `TextureView`s of 176 bytes of wgpu-core lived at the end,
made in `Renderer::update_texture` of egui-wgpu, and the vector
`Device::deferred_destroy` had grown to 262 KB. `clear_retained` drops
the texture of the retained traces, as it should; wgpu-core 30.0.2
then puts what was of the texture into that list, as weak references
that keep the memory, and empties it in `Device::poll` only, which
neither eframe nor egui-wgpu calls. With `Retain` off there is no such
texture and nothing grows.

Tried: with `device.poll` once a draw, 963 `connect`s in 10 minutes
left the blocks that live at 5322 to 5387, and the bytes where they
were.

- [x] 4. The fix: `App::ui` polls the device once a draw. The
      allocator and its build are gone. Not tried with the device,
      and not for hours.

## What the poll costs

Asked for: the CPU time of the program before and after the fix.

- [x] 1. Two release builds, without and with the poll. Each with
      `--virtual` under Xvfb, one at a time, in turns: a capture left
      to run for 3 minutes, twice each; `disconnect` and `connect`
      alone for 3 minutes, once each. CPU seconds a second of the
      process and captures a second compared.

Release builds, `--virtual` under Xvfb, GTX 1650, the last 150 s of
each 3 minutes, CPU seconds a second:

- a capture left to run, without the poll 0.960 and 0.972, with it
  0.968 and 0.967; 30 900 to 31 200 captures in each;
- `disconnect` and `connect` alone, 469 of them: 1.077 without, 1.077
  with; the anonymous memory went up by 0.53 MB without and by
  0.12 MB with.

The poll costs nothing that can be told from one run to the next,
which differ by 1 %.

## An hour with the device, with the poll

Asked for after the fix, v0.2.0-rc3-5-g3b84a80, the same round and
signal as the hours before, the logger of the heap with it.

- [x] 60 rounds, 955 steps, none failed; 216 000 captures; nothing in
      the log, the link never lost; 0.87 of a core, 41 threads, 68
      descriptors. The sine at 24 MS/s: 999.928 to 999.956 Hz, 0.7571
      to 0.7599 V, THD 0.17 to 0.21 %.
- [x] The anonymous memory, the mean of each ten minutes: 56.1, 56.6,
      56.8, 56.8, 56.8, 57.2 MB. The four hours without the poll had
      56.0, 57.3, 57.3, 76.6, 78.5, 78.7 MB in their first: the jump
      of 20 MB did not come this time, which the poll may or may not
      have to do with, as two runs without it had none either. The
      heap in use: 48.1, 50.9, 53.0, 51.2, 51.3, 50.8 MB, level from
      the 30th minute.

## A window larger than the screen

Told by a user: on a ThinkPad T480 with Windows 11, Intel graphics
alone, nothing comes of starting the program, and there is no
`error.log`. Started from `cmd` the process is there and its window is
not.

Taken for the cause, and wrongly: that Windows shows no window larger
than the screen, as eframe says where it holds the size to the
monitor's, which `with_clamp_size_to_monitor_size(false)` had off since
`b758920` of hanteker. That the window was missing on an X230 with a
larger scale was misread of what was told of the T480. On the X230,
Windows 10, 1366x768, the program of before the change shows its window
at 125 %, 150 % and 200 %, each a screen smaller than the 1280x740 it
starts with.

- [x] 1. GUI: the line and its comment out of `options`, the default of
      eframe being to hold the size. `CHANGELOG.md`, under `Fixed`.
      `02d1970`, whose message and entry tell a cause that was not
      shown.
- [x] 2. The checks. Under Xvfb with a screen of 1280x720 the window
      is 1280x720.
- [x] 3. On the T480, the program the CI built of `02d1970`: no
      window, as before. The entry is out of `CHANGELOG.md`.
- [x] 4. On the T480 `--fallback-adapter` gives the window: it is the
      adapter of the Intel graphics, or its driver, that the first
      frame never comes of.
- [x] 5. Which backend: `WGPU_BACKEND` as `dx12`, `vulkan` and `gl`,
      the file of `--log` with `RUST_LOG=debug`, the version of the
      driver. Then what the program is to do of itself: another
      backend first on Windows, if one works, or the software adapter
      when no frame came in time. Done on 2026-12-12 on a second
      machine, not the T480: Intel UHD 615, `8086:591C`, the same
      driver 31.0.101.2135, Windows 11 build 26100, with `v0.2.0-rc3`,
      which has no selector yet. Without `WGPU_BACKEND` wgpu takes the
      Intel through Vulkan, and the log ends 1 ms later with
      `Supported extensions` of `wgpu_hal::vulkan::adapter`, which is
      written before `vkCreateDevice`: the device never comes, no
      shader of egui is read, nothing is told. With `dx12` the same
      GPU has its device, the shaders of FXC and the surface within
      3 s, and the window is there until it is closed, with no warning
      in the log. `gl` was not tried. What the program does of itself
      is the next section. It is a crash and no hang: see "Intel's
      Vulkan crashes at device creation".

## Direct3D 12 first on Windows

The log of the T480, of a start that gave no window, ends with the
adapters wgpu found: Intel UHD 620 through Vulkan, the same through
Dx12, driver 31.0.101.2135, the Microsoft Basic Render Driver, and the
Intel through Gl. Nothing after it. Of the same kind of device wgpu
takes the first, and Vulkan is asked first. With `--fallback-adapter`,
the Basic Render Driver, there is a window. Reports of others have the
Vulkan driver of Intel's Gen9 graphics crash or hang programs of wgpu
on Windows, and Dx12 work. That Dx12 works on the T480 is not told yet.

Asked for: Dx12 first, Gl second, Vulkan last.

- [x] 1. GUI: on Windows a selector of the adapter. Of those that can
      draw to the window, a GPU before what is none, by
      `WGPU_POWER_PREF` as wgpu has it, and among the same Dx12, Gl,
      Vulkan. `WGPU_BACKEND` leaves only its own to choose of, as
      before. `rank` is of the kind and the backend alone, with a
      test. The adapter taken goes to the log.
- [x] 2. `README.md`, `AGENTS.md`, `CHANGELOG.md` under `Changed`.
- [x] 3. The checks.
- [x] 4. On the T480 of the user who told of it, Windows 11, with the
      program the CI built of `6f3eb1b`: the window is there.
- [x] 5. On the X230, Windows 10, where Vulkan worked: the same
      program has its window there as well.

## OpenGL ES 2 with `--renderer glow`

A Mali-400 with lima has OpenGL ES 2.0 and OpenGL 2.1, no more. wgpu
asks for ES 3.0 or OpenGL 3.3 and finds no adapter of the GPU there:
the window is drawn by llvmpipe, if at all. egui has a second renderer,
egui_glow, with shaders for ES 2.0 and OpenGL 2.1, which eframe has
with its feature `glow`.

Asked for: glow with `--renderer glow`. wgpu stays what draws without
it.

- [x] 1. GUI: the feature `glow` of eframe. `--renderer wgpu|glow`,
      `wgpu` when it is not given; anything else is refused, and so is
      `glow` with `--fallback-adapter`, which is of the adapters of
      wgpu: Mesa draws without the GPU with `LIBGL_ALWAYS_SOFTWARE=1`.
      A window glow could not make is told as it is, with no second
      try.
- [x] 2. GUI: with glow the log has what draws: the renderer, the
      version and the vendor OpenGL tells.
- [x] 3. `README.md`, `AGENTS.md`, `CHANGELOG.md` under `Added`.
- [x] 4. The checks.
- [x] 5. Tried under Xvfb with `--virtual --run --mcp --renderer glow`:
      a capture and a screenshot, the same with wgpu to compare. With
      llvmpipe as OpenGL 4.6, and held to OpenGL ES 2.0 with
      `MESA_GLES_VERSION_OVERRIDE=2.0` and `MESA_GL_VERSION_OVERRIDE=2.1`:
      the screen is the same as of wgpu.
- [x] 6. Built for aarch64, for the user to try on the Mali-400: on a
      Pinebook, Mali-400 with lima, there is the window, and with the
      PDM test signal some 66.8 captures a second at 500 ns/div, and
      8 to 10 with Hi-res at 2 ms/div.

## Linux on ARM64 from the CI

Asked for: the CI builds the program for ARM64, with glow in it.

GitHub has runners of ARM64 for public repositories, `ubuntu-22.04-arm`
among them: the program is built there as on x86_64, with no cross
compiler and no glibc newer than that of Ubuntu 22.04, 2.35. glow is
in every build since `--renderer glow`: the feature of eframe is not of
a target.

- [x] 1. `ci.yml`: `aarch64-linux` in the matrix of the build, on
      `ubuntu-22.04-arm`, target `aarch64-unknown-linux-gnu`. Packed
      as the one of x86_64, and of the release with the others.
- [x] 2. `README.md`: the file among those of a release. `AGENTS.md`.
      `CHANGELOG.md` under `Added`.
- [x] 3. The checks; the workflow read as YAML.
- [x] 4. Pushed, and the run looked at: the job passes and its
      artifact has a program of aarch64 that asks for glibc 2.35 at
      most. So it is, of `78caad1`: all the jobs pass, and the program
      of `rusty6022-aarch64-linux` is of aarch64, asks for glibc 2.35
      and has egui_glow in it.
- [x] 5. The program of that artifact on the Pinebook of the user,
      with the scope: it works there. `README.md` tells it under
      `Tested`.

## Three shortcuts in the Start menu

Asked for: the installer for Windows puts a group into the Start menu
with three shortcuts in place of the one: the program as it is, with
`--renderer glow` and with `--fallback-adapter`. glow is in the build
for Windows as in every other: who has a GPU or a driver wgpu does not
get along with has the way around it a click away, with no command line.

The group is a folder `Rusty6022` of the Start menu, of the same
component as the shortcut was, which now has the three and removes the
folder when uninstalled. The value of the registry that tells it is
installed gets another name, so the component another GUID: it is not
the one of the installers before. Those are removed whole before the new
one puts its files, as `MajorUpgrade` is scheduled, and their shortcut
with them.

- [x] 1. `wix/main.wxs`: the folder, `Rusty6022`, `Rusty6022 (OpenGL
      renderer)` and `Rusty6022 (software renderer)`, the last two
      with `Arguments`.
- [x] 2. `README.md`: what the installer adds, and the shortcuts where
      the options are told. `CHANGELOG.md`: the entry of the
      installer, which is not released yet.
- [x] 3. The file read as XML. No WiX here: the MSI is the CI's to
      build.
- [x] 4. Pushed, and the run looked at: the MSI is built, and ICE has
      nothing new to say. So it is, of `081ea90`: ICE61 as before, and
      ICE69, that a shortcut is of another component than the file it
      starts, once for each shortcut where it was once: both are of
      one feature, which is what it asks for.
- [x] 5. The MSI on Windows: the group, each shortcut starting the
      program with its renderer, as the log tells; over an installed
      older one, whose shortcut is gone; uninstalled, the folder gone.
      Tried by the user, the MSI of `081ea90`: all of it works. On the
      X230 glow is the faster by much: 128 captures a second, and 90
      with wgpu.

## Three hours with the device

Asked for: a run of three hours with the DSO-6022BE, v0.2.0-rc5-4-g93f3d64,
the first so long since the poll of the device and since `--renderer
glow`. Nothing of the program is changed unless the run finds something.

The round and the signal are those of "Four hours with the device": the
1 kHz sine of the clock as PDM on channel 1, probe x10, started again
before each step; the release build under Xvfb with `--mcp --log` and a
copy of the user's configuration; after each step what it read, the
state, and of the process the memory, the threads, the open files and
the CPU time.

- [x] 1. The run: a first round looked at, then the three hours.
- [x] 2. What it found: steps that failed, the log and `error.log`, the
      anonymous memory by the half hour, the CPU, the captures a
      second, the sine over the run; all against the four hours and
      the hour with the poll.

Done on 2026-12-11, the release build, Xvfb, GTX 1650 with Vulkan.

- 179 rounds in 10801 s, 2861 steps: none failed. No error or notice
  in `get_state`, the link never lost, no `error.log`, and the log has
  nothing after the line of the MCP server. 648 thousand captures, 178
  times `disconnect` and `connect`. 40 threads and 68 open files
  throughout; 0.87, 0.86 and 0.86 of a core by the hour. Captures a
  second, the first twenty rounds and the last: 169 and 167 at
  1 us/div, 172 and 172 at 100 ns/div, 154 and 154 with two channels,
  22.4 and 22.4 with the spectrum.
- The anonymous memory, of an RSS of 526 MB whose other parts did not
  move:

      30 min   55.5 MB      120 min   55.9 MB
      60 min   55.6 MB      150 min   56.6 MB
      90 min   55.8 MB      180 min   56.6 MB

  Not a slope. Taken at the same step of each round it is level to
  10 KB for half an hour and more, and goes up in steps: 56.41 to
  56.64 MB from the 5th to the 40th minute, ever slower; then 56.65
  to the 75th, +0.20 at the 80th, 56.92 to the 120th, +0.23, +0.13
  and +0.37 at the 122nd, 132nd and 144th, and 57.65 for the last 35
  minutes. 1.2 MB in all, where the four hours without the poll had
  1.6 MB an hour, and no jump of 20 MB. No round leaks; what the
  steps are of is not looked at, and they came more often in the
  second half than in the first, which a warm-up would not have.
- The sine, 179 times: at 24 MS/s 999.928 to 999.960 Hz, 0.7546 to
  0.7564 V, THD 0.24 to 0.30 %; at 50 ms/div 999.940 to 1000.026 Hz
  and the same THD; in roll mode at 200 ms/div 999.938 to 999.949 Hz.
  The clock answered every `/play`.

Nothing found that asks for a change.

## A night with the device

Asked for: the same run until 8 in the morning, 530 minutes from
23:08, to see whether the steps of the anonymous memory end. With the
logger of `mallinfo2` preloaded, every 30 s: whether what is in use
grows or the arena alone.

- [x] 1. The run.
- [x] 2. What it found, as of the three hours; the steps of the memory
      by the step of the round they came in, and against the heap in
      use.

Done from 23:08 on 2026-12-11 to 07:58, the same build, device and
Xvfb as the three hours.

- 527 rounds in 31804 s, 8432 steps: none failed. No error or notice
  in `get_state`, the link never lost, no `error.log`, nothing in the
  log after the line of the MCP server. 1.91 million captures, 526
  times `disconnect` and `connect`. 41 threads, one of them the
  logger's, and 68 open files throughout; 0.86 of a core each of the
  eight hours. Captures a second, the first twenty rounds and the
  last: 170 and 169 at 1 us/div, 173 and 173 at 100 ns/div, 155 and
  154 with two channels, 22.4 and 22.5 with the spectrum.
- The sine, 527 times: at 24 MS/s 999.922 to 999.963 Hz, 0.7544 to
  0.7563 V, THD 0.24 to 0.30 %; at 50 ms/div 999.940 to 999.990 Hz;
  in roll mode at 200 ms/div 999.937 to 999.949 Hz. The clock answered
  every `/play`.
- The anonymous memory, at the same step of each round:

       5 min   54.72 MB       2 h   75.98 MB
      30 min   54.99 MB       4 h   76.04 MB
      60 min   55.05 MB       6 h   76.10 MB
      85 min   55.06 MB       8 h   76.12 MB

  - It ends: 0.34 MB in the first 80 minutes, ever slower, and 0.14 MB
    in the seven hours after the jump, 0.04 MB of it in the last four.
    None of the steps of 0.2 MB the three hours had.
  - The jump of 20 MB came, once, in the 87th minute, within 35 s:
    +3.6 MB in the step at 50 ms/div, +12.5 in roll mode at 1 s/div,
    +5.0 at 1 us/div after `disconnect` and `connect`; 87 rounds
    before and 439 after had nothing like it. The four hours had it
    at 30 minutes, in the step at 50 ms/div too; the three hours and
    the hour with the poll did not.
  - It is not of the heap the logger sees, the main arena, which is
    that of the window's thread: in use there 49.1 MB at the least of
    every hour and 51.0 to 51.6 MB as the mean, the first hour and
    the last alike, the arena 61 MB, across the jump as well. So it
    is of another thread, the worker's most likely, as the steps it
    came in are those with the most samples kept; or of the driver.
    Not looked into: a guess is that a worker, of which each
    `connect` starts a new one, got an arena of glibc other than the
    one before, whose freed memory stays with the process.

Nothing leaks that eight hours show: the memory comes to a level, with
or without the jump, which is taken once and kept. Nothing found that
asks for a change.

## Release 0.2.0

`v0.2.0-rc6` is `5d02f58`: after it the plan alone changed. Tried by the
user on macOS as well, as the last of the three systems: all well.

- [x] 1. `v0.2.0-rc6` tried by the user, on macOS too.
- [x] 2. `CHANGELOG.md`: `Unreleased` to `0.2.0` with the date, and its
      links. The `Cargo.toml`s are `0.2.0` already.
- [x] 2a. From 0.1.0: the `gui.conf` that `v0.1.0` writes, with settings
      other than the defaults, read by this build with `--virtual`: what
      is kept, what is lost, nothing in the log.
      Done with the build for Linux of the release 0.1.0, under Xvfb: a
      `gui.conf` it wrote, every value set to another than the default,
      read and written again by it, then read by this build. `get_state`
      has all of it: both channels with scale, position, probe and
      coupling, the time base and its position, the trigger, the
      calibration output, `ac_mod`, Peak detect and the order of Hi-res,
      the view, the math, `Smooth` off. Written again, the 33 lines of
      0.1.0 are as they were, the cursors, the folder of the exports, the
      retaining and the spectrum too, with the 20 new ones at their
      defaults between them. The lists of the scales and the time bases,
      which the file has by their place, are those of 0.1.0. The window
      keeps its size on a screen that has room for it, and is that of
      the screen on the 640 by 480 of Xvfb, as "A window larger than the
      screen" has it. Nothing in the log. Linux alone: the file and its
      reader are the same on the three systems, the folder is not.
- [x] 2b. The section `0.2.0` of `CHANGELOG.md` against the code and the
      README: what it tells that was changed again by a later candidate.
      58 entries read against the code by an agent; nothing of them was
      changed again and left as it was told. Three were not exact, and
      are as the README has it now: the rate of the ADC with Hi-res is
      15 MS/s at 200 us/div and 10 MS/s at 100 us/div with one channel
      too, a whole multiple of the rate shown; `To peak` has the second
      marker on twice the frequency; the wheel with Shift is the scale
      of the channel the trigger is of. An empty line in a list and a
      line not wrapped. Left as they are: Direct3D 12 first does not
      tell that a discrete GPU comes before an integrated one, which
      the README does; the captures a second are left of `MCP` when the
      server is on. Not looked at: what is told of the device and of
      bugs that are gone.
- [x] 3. The checks, then the tag `v0.2.0` and the push of both, once the
      user says so: the CI makes the release of it.
      Done on 2026-12-12: `v0.2.0` is `7291d88`. The CI passed on the
      tag, the macOS builds too, and made the release, no pre-release,
      with the six files: `aarch64-linux`, `x86_64-linux`, the `.exe` and
      the `.msi` for Windows, `aarch64-macos` and `x86_64-macos`.

## Intel's Vulkan crashes at device creation

Found on 2026-12-12. The "no window, no error" on Windows with Intel
graphics, in "A window larger than the screen" and "Direct3D 12 first on
Windows", was taken for a hang. It is a native crash in Intel's Vulkan
driver.

- Machines: a ThinkPad T480 (Intel UHD 620) and a Surface Go 3 (Intel
  UHD 615, `8086:591C`), Windows 11 (build 26100 on the Surface). Both have
  the Intel driver 31.0.101.2135, the legacy branch for 6th to 10th gen.
- With Vulkan (`v0.2.0-rc3` without `WGPU_BACKEND`, or with
  `WGPU_BACKEND=vulkan`) the log ends with `Supported extensions` of
  `wgpu_hal::vulkan::adapter`, which is written just before
  `vkCreateDevice`. About 1 ms later the process is gone.
- The exit code is -1073741819 (0xC0000005, access violation). In Event
  Viewer, "Application Error" names `igvk64.dll`, Intel's Vulkan driver,
  as the faulting module. The entry of the Surface, with the program of
  the release 0.2.0 started with `WGPU_BACKEND=vulkan`: `igvk64.dll` 31.0.101.2135, time stamp 0x67c9af60
  (2025-03-06), fault offset 0x000000000064ea72, in
  `DriverStore\FileRepository\iigd_dch.inf_amd64_455c6697b7aa9522`.
- There is no panic: `report::install_panic_hook` wrote no `error.log`
  and showed no message box, because the crash is in native code.
- `WGPU_BACKEND=vulkan` alone, with no Gl or Dx12 instance in the
  process, crashes the same way. An interaction with Intel's OpenGL
  driver in the same process is ruled out.
- With Dx12 the same GPU creates its device, compiles the shaders with
  FXC and shows the window, with no warning.

Not determined:

- Which extension or feature triggers the crash. A candidate was
  `VK_EXT_robustness2`, which wgpu enables when the driver advertises
  it and which broke rendering on an older Intel Windows driver
  (gfx-rs/wgpu#4599). This was an analogy, not a finding, and it is
  not the cause: see "The cause" below.
- Gl was not tried on these machines.
- "Direct3D 12 first on Windows" says that reports of others have this
  driver crash or hang programs of wgpu. There is no source for that:
  only this driver, on these two GPUs, is known.

The selector of 0.2.0 (Dx12, then Gl, then Vulkan on Windows) already
avoids the crash. Nothing in the adapter choice changes.

- [x] 1. This section, and `agents/wgpu-intel-vulkan-crash.md`: the text
      of an issue for gfx-rs/wgpu, with placeholders for the version of
      `igvk64.dll` and the exception offset from Event Viewer. Not
      posted: the user decides.
- [x] 2. GUI: the comment of `rank` in `main.rs` tells what was observed
      in place of "Others tell the same". `AGENTS.md` the same: the
      driver crashes, and only this one is known.
- [x] 3. GUI: on Windows an unhandled-exception filter
      (`SetUnhandledExceptionFilter`) that writes to `error.log` the
      exception code and address, the module that holds the address and
      the offset in it, the adapter that was taken and what to try. No
      allocation in the filter, raw `extern "system"` declarations, no
      message box, and `EXCEPTION_CONTINUE_SEARCH` returned, so Windows
      Error Reporting and Event Viewer still get the crash. A hidden
      `--crash-test` writes to an invalid address to try it. `README.md`,
      `AGENTS.md`, `CHANGELOG.md` under `Added`.
- [x] 4. The checks. The Windows build with `x86_64-pc-windows-gnu`, and
      `--crash-test` under Wine if it runs there.
      Done on Linux alone: the debug build for `x86_64-pc-windows-gnu`
      under Wine, in a prefix of its own, with `--crash-test`:
      `error.log` has the exception 0xC0000005, `rusty6022.exe` and the
      offset, "writing address 0x8" and `Renderer: not selected yet`.
      Not tried: on Windows itself, with the MSVC build of the CI, and
      with the crash of the driver, which was not reproduced. That the
      adapter is told was not seen either: under Wine the crash comes
      before one is taken.

### The cause

Found on 2026-12-12 in the reports of others. The issue was posted by
the user as gfx-rs/wgpu#11435.

- It is a bug of wgpu 30, gfx-rs/wgpu#9845. Since #9161, every
  `request_device` on Vulkan creates a descriptor pool with
  `poolSizeCount == 0`, for the empty bind group layout of wgpu-core.
  Vulkan allows that only since 1.3.215. Intel's legacy driver crashes
  in `vkCreateDescriptorPool`, which is called right after
  `vkCreateDevice`. wgpu 29 did not do this.
- The fix is #10124, merged to trunk on 2026-09-03: a pool that would
  be empty gets one `SAMPLER` entry. wgpu 31.0.0 has it. The backport to
  `v30` is #10985, merged on 2026-12-09. No release of wgpu 30 has it
  yet: the latest `wgpu-hal` of 30 on crates.io is 30.0.2, of
  2026-11-12, which is what `Cargo.lock` has. Its
  `src/vulkan/descriptor.rs` was read: the fix is not there.
- #10985 has nine minidumps of another program, with the driver
  31.0.101.2112 on HD Graphics 610: an access violation writing at
  `igvk64.dll+0x64ea72` on the thread that creates the device, with
  `maxSets` 64 and `poolSizeCount` 0 in the call. The fault offset of
  the Surface Go 3 is the same, 0x64ea72, with the driver 31.0.101.2135.
- Not shown on our machines: there is no stack of the crash from the
  T480 or the Surface Go 3. The same offset, the same place in the
  start and that Dx12 works are what there is.
- Other programs of wgpu 30 report the same on HD 520, HD 530, UHD 620
  and UHD 630, with drivers from 30.0.101.1404 to 31.0.101.2145, so a
  newer driver does not help. One, ludovic111/horizon#976, keeps a copy
  of `wgpu-hal` with the fix in its repository.

What follows for the program:

- Nothing is vendored. `egui-wgpu` 0.38.0 asks for `wgpu ^30.0`: once
  `wgpu-hal` 30.0.3 is released, `cargo update -p wgpu-hal` takes it.
- The order of the adapters on Windows stays: Dx12 works on every
  machine that was tried.

- [x] 5. This subsection, the comment of `rank`, `AGENTS.md`, and in
      `agents/wgpu-intel-vulkan-crash.md` the text of a comment for
      #11435 that names #9845, #10124 and #10985. Not posted.
- [ ] 6. With `wgpu-hal` 30.0.3 or later: `cargo update -p wgpu-hal`,
      the checks, and on the T480 or the Surface Go 3 the program of the
      CI with `WGPU_BACKEND=vulkan`: a window, or the crash is another.

## The trigger point under the legend

The marker of the trigger point, above the graticule, is painted by
`screen::show` before its captions, and the legend of the graded picture
and the rate badge are painted by `App` after `show` has returned: all
of them are over it where they meet. The captions stay where they are;
only the marker is to be over them.

- [x] 1. `show` keeps the marker out of what it paints and gives it back
      in `ScreenAction`; both callers paint it last, `App` after the
      legend and the badge. A layer of its own was looked at: egui puts
      a sublayer above its parent only if the parent is an area, which
      the central panel need not be.
- [x] 2. Tried under `xvfb-run` with `--virtual`, retain graded on and
      the trigger point under the legend; the checks; a commit.
