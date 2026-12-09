# Rusty6022

A scope for the Hantek DSO-6022BE and DSO-6022BL (and the Voltcraft DSO-2020)
USB oscilloscopes, in Rust, for the open firmware of
[Ho-Ro](https://github.com/Ho-Ro/Hantek6022API).

![A 1 kHz square from the calibration output, with cursors](rusty6022_gui/screenshots/time.png)

- `rusty6022_gui`: the scope, made with [egui](https://github.com/emilk/egui).
  The program is called `rusty6022`.
- `rusty6022_lib`: the device over USB, its firmware, its calibration.

## Getting it

[Releases](https://github.com/anarsoul/rusty6022/releases) have the program
built for each system:

| File | For |
| --- | --- |
| `rusty6022-<version>-x86_64-linux.tar.gz` | Linux on x86_64, with glibc 2.35 or newer: Ubuntu 22.04, Debian 12 and later |
| `rusty6022-<version>-x86_64-windows.exe` | Windows on x86_64 |
| `rusty6022-<version>-aarch64-macos.zip` | macOS 11 or newer on Apple silicon: `Rusty6022.app` |
| `rusty6022-<version>-x86_64-macos.zip` | macOS 11 or newer on Intel: `Rusty6022.app` |

What changed is in [CHANGELOG.md](CHANGELOG.md). Every push builds the same
as artifacts of the run under `Actions`: for those logged in to GitHub, for
90 days.

To build it, with Rust 1.88 or newer and no library of the system (USB is
[nusb](https://crates.io/crates/nusb), in Rust):

    cargo run --release -p rusty6022_gui

For Windows it can be built on Linux, with the target of rustup and the
GCC of MinGW-w64, whose `windres` puts the icon into the program file:

    rustup target add x86_64-pc-windows-gnu
    cargo build --release -p rusty6022_gui --target x86_64-pc-windows-gnu

The device has no firmware of its own: the program uploads it after every
plug-in, and the device leaves the bus and comes back as another. The
system has to let the program have both:

| Device | Without the firmware | With it |
| --- | --- | --- |
| Hantek DSO-6022BE | `04B4:6022` | `04B5:6022` |
| Hantek DSO-6022BL | `04B4:602A` | `04B5:602A` |
| Voltcraft DSO-2020 | `04B4:2020` | `04B5:6022` |

### Linux

Only root has the device unless a udev rule says otherwise: the one of
OpenHantek6022, or this in `/etc/udev/rules.d/60-hantek6022.rules`:

    SUBSYSTEM=="usb", ATTR{idVendor}=="04b4", ATTR{idProduct}=="6022", TAG+="uaccess"
    SUBSYSTEM=="usb", ATTR{idVendor}=="04b4", ATTR{idProduct}=="602a", TAG+="uaccess"
    SUBSYSTEM=="usb", ATTR{idVendor}=="04b4", ATTR{idProduct}=="2020", TAG+="uaccess"
    SUBSYSTEM=="usb", ATTR{idVendor}=="04b5", ATTR{idProduct}=="6022", TAG+="uaccess"
    SUBSYSTEM=="usb", ATTR{idVendor}=="04b5", ATTR{idProduct}=="602a", TAG+="uaccess"

### Windows

Both IDs need the WinUSB driver. That of OpenHantek6022 is it already;
otherwise [Zadig](https://zadig.akeo.ie) installs it, in two steps:

1. With the scope plugged in, install WinUSB for its ID without the
   firmware: `04B4:6022` for a DSO-6022BE.
2. Start rusty6022 and press `Connect`: the firmware is uploaded and the
   device comes back as `04B5:6022`. Install WinUSB for that too, with
   `Options` → `List All Devices` if Zadig does not show it.

If the program uploads the firmware and then loses the scope, the second
step is missing.

### macOS

Put `Rusty6022.app` from the zip into `Applications`. It is not signed by a
developer Apple knows, so a downloaded one has to be let out of quarantine:

    xattr -dr com.apple.quarantine Rusty6022.app

The options, such as `--version`, are of the program in it:

    Rusty6022.app/Contents/MacOS/rusty6022 --version

## Using it

`Connect` opens the first device found and uploads the firmware, which takes
a second or two; the images are part of the program, see
[the licence](#licence). The calibration in the EEPROM of the device is read
and used; nothing is ever written to it. With no device, after
`Disconnect` or when it is gone, the last capture stays on the screen, its
traces dim: it is not of anything that still comes in.

    rusty6022 --connect     connect at the start
    rusty6022 --run         connect, and capture
    rusty6022 --auto        connect, and find settings that show the signal
    rusty6022 --virtual     to the virtual device, with any of the above
    rusty6022 --version     tell the versions of the program and its firmware
    rusty6022 --log FILE    write the log to FILE
    rusty6022 --fallback-adapter
                            draw without the GPU
    rusty6022 --mcp         have the MCP server on, see below

`Device` shows, once connected, the device, its firmware and its USB ID.
`⚙` in the toolbar opens the settings of the program, with its version;
`Copy info` there copies the version and the device, for a bug report.
An error that stops the program is written, with the versions, to
`error.log` in `%LOCALAPPDATA%\rusty6022` on Windows, where it is also
shown in a message box, `~/Library/Logs/rusty6022` on macOS and
`~/.local/state/rusty6022` elsewhere: attach it to a bug report. A fault
of the part that has the device is written there too; the window stays,
says it is not connected and where the log is, and the program is to be
started again.

`Calibrate zero` under `Device` finds what the device samples at 0 V, at
each of its gains, below 30 MS/s and at it, and the levels are from that. The
device has the same in its EEPROM, as the factory wrote it, in whole
steps of the ADC, and that may be off by more: three steps at 30 MS/s on
the one tried, a tenth of a division. Short the inputs of the channels
that are on first, the tip of the probe to its own ground clip; an input
that is not at 0 V is refused. What is found is kept by the program for
the device with that serial number, and `Forget` drops it; the EEPROM is
not written. A device that tells no serial number has none to keep them
by, and no `Calibrate zero`.

`--log FILE` writes what the program logs to the file, made anew with
every start, in place of the standard error, which on Windows goes
nowhere: among it the GPU adapter that draws the window, its name,
backend, type and driver. `RUST_LOG` sets how much is logged, as
`RUST_LOG=debug`; without it the file gets `info` and above, the
standard error warnings and above. Where the
window is drawn wrong or not at all, `--fallback-adapter` draws it
without the GPU, with a software adapter such as WARP of Windows or
llvmpipe of Mesa, if the system has one: slower, and telling whether the
GPU or its driver is at fault. macOS has none. Where the GPU fails as
the window is made, the program takes the software adapter by itself, and
the log tells why; where it draws wrong, it can not know.

`Virtual` connects to a device made in the program, without one on USB. It
takes the same settings and gives samples of eight bits, as the device
does, at the rate it is set to, so everything the program does with
samples is done with them too. `Signal` chooses what each channel gets:

- `Sine`, with harmonics 2 and 3 of a THD set in percent;
- `Square`, with the edges of an input of about 20 MHz;
- `Calibration`, the square of the calibration output, 2 V at the
  frequency of `Test signal`;
- `PDM`, half a second of the sound of [docs/pdm.md](docs/pdm.md),
  recorded from the device at 30 MS/s, over and over;
- `Off`, 0 V;

and how much noise of the ADC there is, about 0.28 of a step on the
device. The signals are remembered.

`Run` captures. `Single`, and `Run` with the trigger mode `Single`, take one
capture and stop; `Single` while running too. `Auto` finds scales, positions, a time base and a trigger
level that show the signal, trying the gains and three time bases in a
second or so.

Keys, while nothing is being typed in:

| Key | |
| --- | --- |
| `Space` | Run or Stop |
| `S` | Single |
| `A` | Auto |
| `←` `→` | Slower or faster time base |
| `↑` `↓` | Smaller or larger scale of the channel the trigger is of, channel 1 for the math trace |
| `1` `2` | Channel on or off |
| `T` | Trigger level at half of the signal |
| `Z` | Zoom on or off |
| `H` | Histogram on or off |
| `M` | Measurements shown or folded |
| `Ctrl+S` | Save as CSV |
| `Ctrl+P` | Save as PNG |
| `?` `F1` | A window with the keys and what the mouse does |

The wheel of the mouse over the screen is the time base, up for a faster
one; over the zoom, that of the zoom; over the spectrum, its span, up for
a narrower one. With Shift it is the scale of the channel the trigger is
of, up for a larger trace, and over the marker of a channel at the left
edge the scale of that channel, without Shift.

The settings, the window size, the cursors, the zoom, `Smooth`, `Retain`,
`Histogram` and the folder of the last file saved are remembered in
`rusty6022/gui.conf` of the folder of the settings of programs: `~/.config`
on Linux. The device itself remembers nothing.

`Presets` in the toolbar keeps the settings under a name, with `Save as…`,
and sets them again when the name is chosen; `Delete` deletes one. A
preset has what the controls show and how a capture is shown: the scales,
the probes, the time base, the trigger, the math trace, the view, the
measurements, the zoom, the cursors, `Smooth`, `Retain`, the histogram and
the spectrum. It has not what is of the program or of what is plugged in:
the window, the MCP server, the zeros, `Modified for AC coupling` and the
signals of the virtual device. Each is a file `NAME.conf` in
`rusty6022/presets` next to `gui.conf`, of lines as that has them, to copy
and to give away; one that has only some of the lines sets only those.

### What the device does, and what is made of it here

The device is an ADC of eight bits on USB: it sends samples, and has neither
memory nor trigger. Its four gains take ±5 V, ±2.5 V, ±1 V and ±0.5 V at the
input; the eight scales of 20 mV to 5 V per division are these, shown larger
or smaller. A signal beyond the gain is clipped, and the header of the
screen says so; what is measured of the levels of such a channel is red,
and `Vpp` is `>` what is left of it.

A trace can be beyond the top or the bottom of the screen without that,
1 V at 100 mV per division: it is cut at the edge, and an arrow of its
colour at the edge points to where it went, at each place it leaves.

The device can not tell which probe is on a channel: `Probe` of each channel
says it, x1 (as it comes), x10, x100 or x1000. Everything is then in volts
at the tip of the probe: the scale, the cursors, the measurements, the math
trace, the spectrum and the CSV.

A capture is a block of 20000 samples, twice the most the screen shows; the
device starts anew for each. The trigger is where the signal passes the
level in the chosen direction after having been a little beyond it on the
other side, so that noise around the level does not count. It is found to a
part of a sample, which keeps still a trace of few samples. The header says
`TRIG` when there was one, `AUTO` when the trigger mode `Auto` shows a
capture without, after a tenth of a second of none, and `WAIT` while
`Normal` and `Single` wait for one.

Positions, scales, the trigger point and the time base are of this program
alone: a capture on the screen can be moved, scaled and stretched
afterwards, also when stopped. The markers on the edges of the screen can
be dragged, and a double click centres them: channel positions on the left,
the trigger level on the right, the trigger point on top. One that is
pointed at or dragged tells what it is at: a channel its position, in
divisions and in volts, the trigger its level. The trigger level
is a voltage: it goes along when its channel is moved or scaled. `Level`
under `Trigger` tells it and takes it typed in, as `0.5`, `500 mV` or
`-1.2 V`; `50 %` next to it, and the key `T`, put it halfway between the
least and the most of the signal on the screen.

The trigger source is a channel or, where there is one, the math trace:
the level is then of the math trace, in its unit, around the centre of
the screen. `Auto` puts the trigger on a channel. Where the source chosen
is not there, a channel that is off or no math trace, the trigger is of
the other channel, or of channel 1, and an arrow next to the sources tells
which; the source chosen is kept for when it is there again.

The time bases are from 100 ns to 10 s per division. The device samples at
30 MS/s at most with one channel and 15 MS/s with two, all that gets
through USB without gaps; channel 2 alone is sampled as both. At the fastest
time bases there are few samples, three to a division at 100 ns, each
marked with a dot; with `Smooth` the curve between them is that of sin(x)/x
interpolation.

From 500 ns per division on the device samples faster than the time base
needs. `Acquire` chooses what is made of that, and how fast the device
samples. With `Sample` that is 10 MS/s down to 10 ms per division and
slower below, up to 200 samples for one. With `Hi-res` and `Peak detect`
it is as fast as `ADC`, below, has it, as it comes 24 MS/s with one
channel and 15 MS/s with two, at every time base down to 200 ms per
division, up to 4800 samples for one, 6000 with `Max`, and the header
tells both rates: `24.00 MSa/s → 500.0 kSa/s`. The rate of the device is
that of the samples by a whole number, so it is 15 MS/s for the 5 MS/s of
200 µs per division, as in the picture above, with two channels 12 MS/s
at 500 µs per division, and the 10 MS/s of the samples at 100 µs. Nothing
filters before the ADC: what the signal has above half the rate the device
samples at shows as something slower, and no filter takes it out again.
The noise in the sound of a stream of bits was six times as much at
50 ms per division as at 10 ms while the device sampled slower there.
A block takes as long as before; making the samples of it takes a quarter
of a core.

`ADC` is the most the device samples at with `Hi-res` and `Peak detect`:
24 MS/s as it comes, `Max`, or a rate from 24 MS/s down to 1 MS/s. It
samples at the fastest rate no more than that which the rate of the
samples is a whole number of, and never slower than with `Sample`; the
header tells which. What the signal has next to a multiple of the rate
the device samples at shows as something slow. A stream of bits has least of its noise next to the
multiples of its own rate and most between them: for one of 4 or
8 Mbit/s, 24 or 16 MS/s are such a multiple, 30 MS/s is not. And at
30 MS/s the ADC is not as it is below: its zero is a step higher, for
which the device has a calibration of its own, and on the one device
tried that was three steps off, 12 mV at the input at 100 mV per
division, which `Calibrate zero` sets right, and a sine in a stream of
bits had harmonics there that it had not at 24 and 16 MS/s: the second
7 to 12 dB more, and the third and the fifth. So `Max` is not what it
comes with, and says `less linear` where it is 30 MS/s; with two
channels it is 15 MS/s, and 24 MS/s is the same as `Max`.

- `Sample`: the first alone, as a scope does that only leaves samples out.
  Noise and spikes show, and what is too fast shows as something slower.
- `Hi-res`: all of them, through a filter. Less noise, and half a bit more
  than the eight of the ADC for every doubling of the samples, which the
  header tells: `Hi-res, ~13 bit`. What is too fast for the rate is kept
  out: a stream of bits at some MHz shows as the sound in it.
- `Peak detect`: their mean, with a band behind it from the least to the
  most of them: a spike too short for the time base still shows. Min, Max
  and Vpp are of the band, the CSV has the means.

The filter is a CIC filter of order `Filter`, 3 as it comes: the mean taken
that many times over. Each order holds what is too fast down by 13 dB at
worst, and nothing is left at the multiples of the sample rate. What is
between half the rate and the rate is held down less, and still shows as
something slower. With fewer than four samples for one it is the plain
mean: at 10 MS/s and above, and with two channels at 5 MS/s.

It takes off some of what is below half the rate too: of order 3, 0.4 dB
at a tenth of the rate, 1.7 dB at a fifth, 2.7 dB at a quarter. `Flat`,
on as it comes, gives that back after it with a short filter of its own:
a sine reads its amplitude to within 0.1 dB up to a quarter of the rate.
It costs a third of a bit of noise and more of what is next to half the
rate, and an edge overshoots by up to 7 %.

Where the signal is faster than that, the header says by how much it
reads low, of the fundamental: `CH1 600.0 Hz reads 0.6 dB low` at 200 ms
per division without `Flat`. From a sixth of the rate on a sine looks
aliased too, and it is said after that: `Aliasing likely: Fs/2 2.500 kHz
· CH1 -0.3 dB` of 1.5 kHz with `Flat`. The same is of the mean of `Peak
detect`, which has no `Flat`: its band is as it is. A faster time base
samples faster.

The trigger is found in the samples as they are shown, with `Peak detect`
in those `Hi-res` would show: not in a stream of bits, which passes any
level all the time. The header tells the rate; pointing at it tells what a
sample is made of and what the filter keeps out.

From 100 ms per division on a block would take seconds: the samples roll
through the screen from the right as they come, without a trigger, and the
header says `ROLL`.

The inputs let through about 20 MHz, with no filter before the ADC: more
than half of any rate it samples at. A signal above half of the rate shows
as something slower. The header says `Aliasing likely` in place of the rate
when the samples of a capture have little to do with each other, as such a
signal makes them.

`Test signal` under `Device` sets the frequency of the square on the
calibration output, 32 Hz to 100 kHz.

A device as it is sold is DC coupled. One with the
[AC modification](docs/hantek6022_protocol.md#8-acdc-coupling-hardware-modification)
can be switched: tick `Modified for AC coupling` in the settings, `⚙` in
the toolbar, and each channel gets a `Coupling`. The device can not tell whether it has it.

### A stream of bits

[docs/pdm.md](docs/pdm.md) shows what is made of PDM of a sound at
4 Mbit/s, a bit of 250 ns: in time with `Sample`, `Retain`, `Graded`,
`Smooth` and `Hi-res`, through a probe at 10x and at 1x, and its spectrum,
with what each part of them shows.

### Looking at a capture

Below the screen are measurements of the samples on it: a column for each
measurement, a row for each trace, and the columns that do not fit the
width of the window in a block of their own below. They change three times
a second, to be read, each the mean of the captures shown since the last
change, and at once when the settings change. `Measure` chooses which there
are; pointing at the name of one tells what it is. As it comes a row has all
but `Level`, the widths, the edges and the distortion; the math trace has
only `Vpp`, `Mean`, `Min` and `Max`. The box before `Measure`, and the key
`M`, fold them away: the screen has their room then.

- `Vpp`, `Mean`, `Min`, `Max`: of the samples on the screen.
- `RMS`: the root mean square, over the whole periods on the screen if there
  are any. `AC RMS`: with the mean taken off, what a multimeter set to AC
  shows. `Level`: that in decibels, of a volt RMS (dBV), of a milliwatt in
  600 Ω (dBu) or in 50 Ω (dBm), as chosen in `Measure`.
- `Freq`, `Period`, `Duty`, `+Width`, `-Width`: from one rising pass of the
  middle between the least and the most to the next; only if the screen
  holds a whole period.
- `Rise`, `Fall`: the mean time of the edges on the screen from 10 % to
  90 % of the way between the base and the top, the levels the signal is at
  most often, on the curve of `Smooth` where it is drawn. An edge of less
  than two samples shows as `<` the time of two; one faster than about
  20 ns, more than the inputs let through, shows slower than it is.
- `THD`, `THD+N`: how far a sine is from a pure one, as a percent and in
  dB of the fundamental, the frequency of the period: the RMS value of its
  harmonics, the 2nd to the 10th below half the rate, and of all but the
  fundamental, noise too. Each harmonic is taken at its very frequency, and
  set right by what `Hi-res` holds down of it; one it holds down by more
  than 6 dB is not counted, and pointing at `THD` tells how many are not.
  Six whole periods on the screen at least. The steps of the ADC of eight
  bits and its noise add about 0.6 % to a sine over the screen, which
  `Hi-res` brings down. `THD+N` is of all the samples have up to half the
  sample rate, so it changes with the time base, and two of them compare
  only over the same band: pointing at `THD+N` tells it. For a figure of
  the audio band, 20 Hz to 20 kHz, take a time base with 40 to 50 kS/s,
  20 ms a division, with `Hi-res`, whose band the rate sets; or
  `THD+N up to` in `Measure`, 20, 22 or 80 kHz in place of half the rate,
  which keeps out all that is above it, and with `Hi-res` has the same
  figure at every time base that is fast enough for it. `THD` counts its
  harmonics to half the rate whatever the limit: with one, `THD+N` has
  not those above it and may be the less of the two, and of a signal
  above it there is none. Without `Hi-res`
  the noise of the ADC above half the rate is in the samples as noise
  below it, at every time base as much.

`Time cursors` and `Voltage cursors` put two cursors each on the screen, to
drag. Times are from the trigger point, voltages in the scale of each
channel.

Without them, the status bar tells at its right what is under the pointer
on the screen: the time from the trigger point, from the right edge of
samples that roll, and the volts each trace would be at there, in its
colour. Over the spectrum it is the frequency and the level, over `XY` the
volts of both channels.

`Zoom`, under `Horizontal`, shows a part of the screen larger below it, at a
faster time base of its own, down to the one that leaves it 50 samples of
the screen; the screen keeps a third of the height. What it
shows is marked on the screen, to drag there, and a double click centres it;
when the time base of the screen changes it stays at the same time from the
trigger point. At the slow time bases it has the samples of the block the
screen does not show, at the fast ones the sin(x)/x curve of `Smooth`. The
cursors are on both and can be dragged on either; the measurements, the
retained traces and the CSV are of the screen, a PNG has both.

`Retain` keeps the traces of the captures before under the last one: for a
second, for five, or with `∞` until `Clear`, at the end of its row, is
pressed. They fade as they
get old and are brighter where they pass often. With `Graded` they are in
colours for how often they pass a place: violet where one did, over blue,
green and yellow to red where most do. A change of the settings starts
anew; only `∞` goes on keeping them while a view other than `Time` is
shown.

`Histogram` shows how often each trace is at each level: which levels a
signal has, how much they spread, and where between them the trigger is
safe. It is a strip right of the screen, past the marker of the trigger
level, which points into it. It is gathered over the captures until `Clear`
is pressed or the settings change, of the samples on the screen or, with the
time cursors on, between them. Below the screen, in a row of their own,
are of how many captures it is, and the mean and the standard deviation of
each trace. A level of the ADC has a
bar as high as the steps are apart; levels closer than that, of `Hi-res` or
of the math trace, are put together two points high. `Log`, on unless
turned off, draws the bars by the logarithm of how often, over five
decades: a level taken once in thousands of samples shows next to the
common ones. Without it the one or two levels a signal settles at are as
long as the strip and the rest is short. Samples that roll come again
further left at the next screen: then it is of the last screen alone.

`Time`, `XY` and `Spectrum` in the toolbar choose what the screen shows of
a capture: `Time`, volts over time;
`XY`, channel 2 over channel 1; `Spectrum`, the levels of the frequencies in
one trace, up to half the sample rate, in dB of the RMS value of a sine at
each. The highest peak is marked, and told in the top right corner of the
graph as the measurements are: three times a second, as a mean. `Of`
chooses the trace, of the channels that are on and the math trace, where
there is more than one; the header of the graph tells which it is of.

The spectrum of noise, or of what looks like it, as a stream of bits does,
is noise itself: each level as likely half as twice what it should be,
however many samples there are. So the block is cut into pieces of `Points`
samples, each half over the one before, and the mean of their spectra is
shown: 18 pieces of 2048 as it comes. Fewer points make a calmer spectrum,
more tell closer frequencies apart; 16384 is one spectrum of the whole
block. `Average` shows on top of that the mean of the spectra of the last
4, 16 or 64 captures shown, when more come than the window draws. The
spectrum is of the samples as `Acquire` made them; of samples that roll,
fewer than a block, it is of all there are.

`Span` shows the spectrum from 0 Hz up to a frequency of its own, 10 Hz to
10 MHz, in place of half the sample rate: 7.5 MHz from the fastest time base
to 50 µs/div with both channels. It stays when the time base changes; where
half the rate is less, all is shown. It does not tell closer frequencies
apart, `Points` does. The peak told and marked is the highest in the span.

`Log`, after it, has the frequencies by their logarithm, each decade as
wide as the next, where they are evenly from 0 Hz without it: for sound,
which is all in the first hundredth of 0 to 500 kHz. The axis begins at
the first frequency of the spectrum above 0 Hz, which has no place on it,
and its lines are at 1 to 9 of each decade.

A second row of the spectrum, below those of its markers, has its window
and its levels:

- `Window`: what the samples of a piece are weighted with. Each shows a sine
  that fits the piece a whole number of times at its level; they differ in
  how wide a peak is, how far a frequency spreads, and how much lower a sine
  between two frequencies of the spectrum shows. The peak that is told is
  set right for that, whatever the window.
  - `Hann`, as it comes: a narrow peak and little spread, for most signals.
    Up to 1.4 dB too low between two frequencies.
  - `Flat top`: a sine at its level wherever it falls, within 0.02 dB, with
    the widest peak. For the levels of sines.
  - `Blackman-Harris`: spreads next to nothing, below -90 dB eight steps
    off. For a weak frequency next to a strong one.
  - `Hamming`: like Hann, the near spread lower and the far higher.
  - `Rectangular`: no window, the narrowest peak, and what does not fit the
    piece spreads far. For what fits it exactly.
- `Scale`: 1, 2, 5, 10 or 20 dB to the division, 10 as it comes.
- `Top`: the level at the top of the graph. `Auto` has the largest sine the
  screen takes below it. The levels on the left of the graph can be dragged,
  a division at a time; a double click there is `Auto` again.
- `Unit`: dBV, dBu or dBm, as for `Level` of the measurements. The spectrum
  of the product of the math trace is in dB of one V².

With the spectrum the rows of the cursors are its own. `Markers` puts two
markers on it to drag along the frequencies. Each reads the frequency and
the level of the highest point within a few points of it, set right as the
peak is: it holds onto a peak it is put near. Next to them is how far
apart they are, in Hz and in dB. While `To peak` is down, `M1` is on the
highest peak and `M2` on twice its frequency, and they stay with them from
capture to capture: `ΔL` is then the second harmonic against the
fundamental. Let go, or a marker dragged, it is up and they stay where
they were: a peak that moves takes them along, and they are then easier
to catch. Pressed again, it puts them back on the peak. They change three
times a second, as the peak does, and when not on the peak stay at their
frequency when the span changes; one beyond it is at its end. `Level cursors` are two
levels to drag, in the unit of the spectrum.

`Math`, in the panel after the channels, adds a trace of both channels, in
volts: their sum, their difference or their product. It needs both
channels: with one off it is kept as set, and says that it is not shown.

`Export` in the toolbar saves what the screen shows. `CSV…` saves the
samples on the screen: the time from the trigger point in seconds, the
volts of each channel, and the math trace if it is on. `PNG…` saves a
picture of the screen.

### Control by another program

`MCP server` in the settings, `⚙` in the toolbar, has the program listen
for clients of the
[Model Context Protocol](https://modelcontextprotocol.io): an agent, such
as Claude Code, can then do what is done at the window, and read what it
shows. It is at

    http://127.0.0.1:6022/mcp

which is what a client is given, as with
`claude mcp add --transport http rusty6022 http://127.0.0.1:6022/mcp`.
While it is on, a green `MCP` at the right of the status bar tells so,
red when the port could not be had. It is off as the program comes, and
remembered. `--mcp` and `--no-mcp`
have it on or off for one run whatever is remembered, and
`--mcp-port PORT` on another port.

The tools:

| Tool | |
| --- | --- |
| `get_state` | The device, how capturing goes, and all the settings |
| `connect`, `disconnect` | To the device, or with `virtual` to the virtual one |
| `acquire` | `run`, `stop`, `single` or `auto`; the last two answer when done, with an error if they were stopped before |
| `set` | Any of the settings: scales, positions, time base, trigger, math, the signals of the virtual device, the view |
| `preset` | The presets: `list`, `load`, `save` or `delete` one by its `name` |
| `wait_for_capture` | Answers once there is a capture made with the settings as they are |
| `get_measurements` | All the measurements of each trace of the last capture, as numbers, by how much the samples read the fundamental low, and the band `THD+N` is of |
| `get_samples` | The samples on the screen as CSV, thinned, or all into a file |
| `get_spectrum` | The highest peaks of the spectrum of a trace, and all of it as CSV into a file |
| `screenshot` | The screen or the window as a PNG, or into a file |

What a tool does shows in the window as if it had been done there. A
window that is not drawn, hidden or minimized on some systems, does not
answer.

Any program of the computer can reach the server, without a password,
and none of another computer: it listens on 127.0.0.1 alone. A page in a
browser is refused. `get_samples`, `get_spectrum` and `screenshot` write
the file they are told to, over what is there, as the user that runs the
program.

## Icon

A window on Wayland gets its icon from the desktop entry of the program. To
have that, and the program in the menu, with `rusty6022` in the `PATH`:

    install -Dm644 rusty6022_gui/assets/rusty6022.desktop ~/.local/share/applications/rusty6022.desktop
    install -Dm644 rusty6022_gui/assets/icon.svg ~/.local/share/icons/hicolor/scalable/apps/rusty6022.svg

## Tested

With a Hantek DSO-6022BE on Linux, Windows x86_64 and macOS on Apple
silicon; on the last two with the programs the CI built. The build for
macOS on Intel was tried only under Rosetta 2.

The 6022BL and the DSO-2020 get the firmware made for them and should work,
but nobody tried; nor the AC coupling, which the device at hand does not
have.

## Licence

GPL-3.0, see [LICENSE](LICENSE).

The GUI is that of [hanteker](https://github.com/hkoosha/hanteker), the
scope for the Hantek 2xx2 handhelds, made to fit this device.

The firmware images in `rusty6022_lib/firmware` are those of
[Hantek6022API](https://github.com/Ho-Ro/Hantek6022API) by Ho-Ro, firmware
version 0x0210, byte for byte as in `PyHT6022/Firmware/HEX` at its tag
[2.10.9](https://github.com/Ho-Ro/Hantek6022API/tree/2.10.9) (commit
`fc1432c`). They are GPL as well, with their sources there.

What is known of the device and its protocol is in
[docs/hantek6022_protocol.md](docs/hantek6022_protocol.md). For those who
work on the code, and their agents: [AGENTS.md](AGENTS.md). What is asked
of a report or a change: [CONTRIBUTING.md](CONTRIBUTING.md).

Use at your own risk.
