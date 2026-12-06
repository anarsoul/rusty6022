# Rusty6022

A scope for the Hantek DSO-6022BE and DSO-6022BL (and the Voltcraft DSO-2020)
USB oscilloscopes, in Rust, for the open firmware of
[Ho-Ro](https://github.com/Ho-Ro/Hantek6022API).

![A 1 kHz square from the calibration output, with cursors](rusty6022_gui/screenshots/time.png)

- `rusty6022_gui`: the scope on the desktop, made with
  [egui](https://github.com/emilk/egui). The program is called `rusty6022`.
- `rusty6022_lib`: the library it is made with: the device over USB, its
  firmware, its calibration.

## Getting it

[Releases](https://github.com/anarsoul/rusty6022/releases) have the program
built for each system, named for the version and the system:

| File | For |
| --- | --- |
| `rusty6022-<version>-x86_64-linux.tar.gz` | Linux on x86_64, with glibc 2.35 or newer: Ubuntu 22.04, Debian 12 and later |
| `rusty6022-<version>-x86_64-windows.exe` | Windows on x86_64 |
| `rusty6022-<version>-aarch64-macos.zip` | macOS 11 or newer on Apple silicon: `Rusty6022.app` |
| `rusty6022-<version>-x86_64-macos.zip` | macOS 11 or newer on Intel: `Rusty6022.app` |

What changed from one to the next is in [CHANGELOG.md](CHANGELOG.md). Every
push builds the same, as the artifacts of the run under `Actions`, which
only those logged in to GitHub can download, and only for 90 days.

To build it:

    cargo run --release -p rusty6022_gui

It needs Rust 1.88 or newer, and no library of the system: USB is done by
[nusb](https://crates.io/crates/nusb), in Rust.

The device is two devices to the system: it has no firmware of its own,
gets it from the program after every plug-in, and then leaves the bus and
comes back as another. Both need to be let to the program:

| Device | Without the firmware | With it |
| --- | --- | --- |
| Hantek DSO-6022BE | `04B4:6022` | `04B5:6022` |
| Hantek DSO-6022BL | `04B4:602A` | `04B5:602A` |
| Voltcraft DSO-2020 | `04B4:2020` | `04B5:6022` |

### Linux

The device is for root only unless a udev rule says otherwise. The one of
OpenHantek6022 does, or this in `/etc/udev/rules.d/60-hantek6022.rules`:

    SUBSYSTEM=="usb", ATTR{idVendor}=="04b4", ATTR{idProduct}=="6022", TAG+="uaccess"
    SUBSYSTEM=="usb", ATTR{idVendor}=="04b4", ATTR{idProduct}=="602a", TAG+="uaccess"
    SUBSYSTEM=="usb", ATTR{idVendor}=="04b4", ATTR{idProduct}=="2020", TAG+="uaccess"
    SUBSYSTEM=="usb", ATTR{idVendor}=="04b5", ATTR{idProduct}=="6022", TAG+="uaccess"
    SUBSYSTEM=="usb", ATTR{idVendor}=="04b5", ATTR{idProduct}=="602a", TAG+="uaccess"

### Windows

The program gets at the device only through the WinUSB driver, and both
IDs of the device need it. If the driver of OpenHantek6022 is installed,
they have it already and nothing is to be done. Otherwise
[Zadig](https://zadig.akeo.ie) installs it, in two steps:

1. With the scope plugged in, choose it in Zadig as it is before it has the
   firmware: `04B4:6022` for a DSO-6022BE, see the table above. Install
   WinUSB for it.
2. Start rusty6022 and press `Connect`. The firmware is uploaded and the
   device comes back as another: `04B5:6022` for a DSO-6022BE. Choose that
   one in Zadig too, with `Options` → `List All Devices` if it is not
   shown, and install WinUSB for it as well.

If the program finds the scope, uploads the firmware and then loses it,
the second step is missing.

### macOS

The zip has the application, `Rusty6022.app`, to put into `Applications`.
It is not signed by a developer Apple knows, and one that was downloaded has
to be let out of quarantine:

    xattr -dr com.apple.quarantine Rusty6022.app

The options, such as `--version`, are of the program in it:

    Rusty6022.app/Contents/MacOS/rusty6022 --version

## Using it

`Connect` opens the first device found. The device has no firmware of its
own: it is uploaded after every plug-in, which takes a second or two, and
the device then comes back to the bus as another one. The images are part of
the program, see [the licence](#licence). Nothing is ever written to the
EEPROM of the device; the calibration in it is read and used.

    rusty6022 --connect     connect at the start
    rusty6022 --run         connect, and capture
    rusty6022 --auto        connect, and find settings that show the signal
    rusty6022 --version     tell the versions of the program and its firmware

`Device` shows the version of the program and, once connected, the device,
its firmware and its USB ID. `Copy info` copies them with the system, for a
bug report.

`Run` captures, `Single` takes one capture and stops, and so does `Run` if
the trigger mode is `Single`. `Auto` finds scales, positions, a time base and
a trigger level that show the signal: it tries the gains and three time
bases, which takes a second or so.

There are keys for what is used most, as long as nothing is being typed in:

| Key | |
| --- | --- |
| `Space` | Run or Stop |
| `S` | Single |
| `A` | Auto |
| `←` `→` | Slower or faster time base |
| `1` `2` | Channel on or off |
| `Z` | Zoom on or off |
| `H` | Histogram on or off |
| `Ctrl+S` | Save as CSV |
| `Ctrl+P` | Save as PNG |

The settings, the size of the window, the cursors, the zoom, `Smooth`,
`Retain`, `Histogram` and the folder of the last file saved are remembered for the next start, in
`rusty6022/gui.conf` where the settings of programs are kept: `~/.config` on
Linux. The device itself remembers nothing.

### What the device does, and what is made of it here

The device is an ADC of eight bits on USB: it sends samples, and has neither
memory nor trigger. It has four gains, which take ±5 V, ±2.5 V, ±1 V and
±0.5 V at the input; a x10 probe makes that ten times as much. The eight
scales of 20 mV to 5 V per division are these four, shown larger or smaller.
A signal beyond what the gain takes is clipped, and the header of the screen
says so.

The device can not tell which probe is on a channel: `Probe` of each
channel says it, x1, x10, x100 or x1000, x1 as it comes. Everything is then
in volts at the tip of the probe: the scale, the cursors, the
measurements, the math trace, the spectrum and the CSV.

A capture is a block of 20000 samples, twice what the screen shows at most.
The trigger is looked for in it: where the signal passes the level in the
chosen direction, having been a little beyond it on the other side before,
so that noise around the level does not count. The place is found to a part
of a sample, which keeps a trace still that has few samples. The header says
`TRIG` if there was one, `AUTO` if the trigger mode `Auto` shows a capture
without, which it does when none was found for a tenth of a second, and
`WAIT` while `Normal` and `Single` wait for one. One block is
not next to the one before: the device starts anew for each.

Positions, scales, the trigger point and the time base are of this program
alone. A capture that is on the screen can be moved, scaled and stretched
after it was made, also when stopped. The markers on the edges of the screen
can be dragged: channel positions on the left, the trigger level on the
right, the trigger point on top. A double click centres them. The trigger
level is a voltage: it goes along when its channel is moved or scaled.

The time bases are from 100 ns to 10 s per division. The device samples at
30 MS/s at most with one channel and at 15 MS/s with two, which is all that
gets through USB without gaps; channel 2 alone is sampled as both. At the
fastest time bases there are few samples on the screen, three to a division
at 100 ns. Each is marked with a dot, and with `Smooth` on the curve between
them is the one sin(x)/x interpolation gives.

From 500 ns per division on the device samples faster than the time base
needs, up to 200 times. `Acquire` chooses what is made of that:

- `Sample`: the first of them alone, as a scope does that only leaves
  samples out. The noise and the spikes there are show, and what is too fast
  shows as something slower.
- `Hi-res`: all of them, through a filter. Less noise, more resolution than
  the eight bits of the ADC, half a bit for every doubling of the samples,
  which the header of the screen tells: `Hi-res, ~11 bit`. What is too fast
  for the rate is kept out, so that a stream of bits at some MHz shows as
  the sound that is in it.
- `Peak detect`: their mean, and behind it a band from the least to the
  most of them. A spike too short for the time base still shows. Min, Max
  and Vpp are of the band; the CSV has the means.

The filter is the mean of the samples taken `Filter` times over, a CIC
filter of that order, 3 as it comes. The mean alone holds what is too fast
down by 13 dB at worst, each order by 13 dB more, and there is nothing left
at the multiples of the sample rate. What is between half the rate and the
rate is held down less, and still shows as something slower. Where the
device takes fewer than four samples for one, at 2 MS/s and above, it is the
plain mean.

A stream of bits, PDM of a sound, 4 Mbit/s: a bit is 250 ns, and at its
fastest, 0101, it is a square of 2 MHz. With `Sample` and `Retain` of a
second, without `Graded` and with it. At 1 µs per division the bits show,
the last capture over those before. At 2 ms per division `Sample` keeps a
bit here and there: a band from the zeros to the ones, in which the sound
shows only where there are more of the one or the other.

| | Retain | Retain, Graded |
| --- | --- | --- |
| 1 µs/div | ![The bits](rusty6022_gui/screenshots/pdm-bits.png) | ![The bits, graded](rusty6022_gui/screenshots/pdm-bits-graded.png) |
| 2 ms/div | ![A band of bits](rusty6022_gui/screenshots/pdm-band.png) | ![A band of bits, graded](rusty6022_gui/screenshots/pdm-band-graded.png) |

The bits are not square: that is aliasing. A square has odd harmonics
without end, and the input lets them through up to about 20 MHz: those of
2 MHz above 15 MHz, half of 30 MS/s, show as something slower. The
sin(x)/x curve of `Smooth` takes the samples for a signal with nothing
above half the rate, and rings: the wiggles before an edge and on top of a
bit. Without `Smooth` they are gone, the overshoot after an edge is not: it
is in the samples, and it is of the input of the scope, not of the signal.
A scope of 70 MHz shows the same bits square, through the same probe at
10x, compensated on the calibration output of this one. A bit is seven or
eight samples, an edge falls between two of them and slopes over one.
`Freq` is of the rising edges, which come and go with the sound, not of
the bits.

With the probe at 1x there is no overshoot: a probe at 1x lets through only
up to about 6 MHz, and the edges come too slow for it. The same bits at
500 ns/div, `Smooth` off, `Retain` of a second, graded; `Hi-res` at
30 MS/s takes a sample for each, as `Sample` does:

![The same PDM through a probe at 1x](rusty6022_gui/screenshots/pdm-bits-1x.png)

`Hi-res` with a filter of order 3, at 2 ms per division, makes the sound of
the same bits:

![The same PDM with Hi-res: the sound](rusty6022_gui/screenshots/pdm-hires.png)

The trigger is found in the samples as they are shown, and with `Peak
detect` in those `Hi-res` would show: not in a stream of bits, which passes
any level all the time. The header of the screen tells the rate; pointing
at it tells what a sample is made of and what the filter keeps out.

From 100 ms per division on a block would take seconds. The samples are
shown as they come then, rolling through the screen from the right, without
a trigger: the header says `ROLL`.

The device has no filter before its ADC, and its inputs let through about
20 MHz: more than half of any rate it samples at. A signal above half of the
rate shows as something slower. The header says `Aliasing likely` in place
of the rate if the samples of a capture have little to do with each other,
which such a signal makes them.

`Test signal` sets the frequency of the square on the calibration output of
the device, 32 Hz to 100 kHz.

A device as it is sold is DC coupled. One that has the
[AC modification](docs/hantek6022_protocol.md#8-acdc-coupling-hardware-modification)
can be switched: tick `Modified for AC coupling` under `Device`, and each
channel gets a `Coupling`. The device can not tell whether it has it.

### Looking at a capture

Below the screen are measurements taken from the samples on it. They
change three times a second, to be read: each is the mean of the captures
shown since the last change. A change of the settings shows the new values
at once. They are a table, a column for each measurement and a row for
each trace; the columns that do not fit the width of the window go to a
block of their own below. `Measure` chooses which there are; pointing at
the name of one tells what it is. The math trace has `Vpp`, `Mean`, `Min`
and `Max` of them.

- `Vpp`, `Mean`, `Min`, `Max`: of the samples on the screen.
- `RMS`: the root mean square, over the whole periods on the screen if
  there are any. `AC RMS`: the same with the mean taken off, what a
  multimeter set to AC shows. `Level`: that in decibels, of a volt RMS
  (dBV), of a milliwatt in 600 Ω (dBu) or in 50 Ω (dBm), as chosen in
  `Measure`.
- `Freq`, `Period`, `Duty`, `+Width`, `-Width`: of the periods, from one
  rising pass of the middle between the least and the most to the next;
  only if the screen holds a whole period.
- `Rise`, `Fall`: how long an edge takes from 10 % to 90 % of the way from
  the base to the top, the levels the signal is at most often, and back:
  the mean of the edges on the screen, on the curve of `Smooth` where it
  is drawn. An edge of less than two samples can not be told apart from a
  faster one: it shows as `<` the time of two. The inputs let through about
  20 MHz: an edge faster than about 20 ns is shown slower than it is.

As it comes a row has all but `Level`, the widths and the edges.

`Time cursors` and `Voltage cursors` put two cursors each on the screen, to
drag where needed. Times are read from the trigger point, voltages in the
scale of each channel.

`Zoom`, under `Horizontal`, shows a part of the screen larger: below it,
at a time base of its own, faster than that of the screen. The screen
takes a third of the height then, the zoom the rest. What the zoom shows
is marked on the screen, to be dragged there; a double click centres it.
When the time base of the screen changes, the zoom stays at the same time
from the trigger point. At the slow time bases a block has more samples
than the screen shows, and the zoom has them; at the fast ones it has the
sin(x)/x curve of `Smooth`. The cursors are on both and can be dragged on
either; the measurements, the retained traces and the CSV are of the
screen, a PNG has both.

`Retain` keeps the traces of the captures before on the screen, under the
one of the last: for a second, for five, or with `∞` until `Clear` is
pressed. They fade as they get old, and where they pass often they are
brighter. With `Graded` they are in colours for how often they pass a place:
violet where one did, over blue, green and yellow to red where most do. A
change of the settings starts anew. Only `∞` goes on keeping them while
another view than `Time` is shown.

`Histogram` shows how often each trace is at each level, as bars in a
strip of its own right of the screen, past the marker of the trigger level,
which points into it: which levels a signal has, how much they spread, and where between
them the trigger is safe. It is gathered over the captures until `Clear` is
pressed or the settings change, of the samples on the screen or, with the
time cursors on, of those between them. Above it are of how many captures
it is, and the mean and the standard deviation of each trace. A level of
the ADC that is taken has a bar of its own, as high as the steps are
apart; levels closer than that, of `Hi-res` or of the math trace, are put
together two points high. `Log`, on unless it is turned off, draws
the bars by the logarithm of how often, five decades of it: a level taken
once in thousands of samples shows next to the common ones. Without it the
one or two levels a signal settles at are as long as the strip and the
rest is short. Samples that roll are the same again further
left: then it is of the last screen alone.

`View` chooses what the screen shows of a capture. `Time` is volts over
time. `XY` is channel 2 over channel 1. `Spectrum` is the levels of the
frequencies in one trace, up to half the sample rate, in dB of the RMS
value of a sine at each. The highest peak is marked, and told in the top right
corner of the graph as the measurements are: three times a second, as a
mean. `Of` chooses the trace, of the channels that are on and the math
trace; with only one channel on there is no choice to make.

The spectrum of noise is noise itself, each level of it as likely half as
twice of what it should be, and so is that of a signal that looks like
noise, as a stream of bits does. More samples do not help: they only make
more such levels. So the block is cut into pieces of `Points` samples, each
half over the one before, and what is shown is the mean of their spectra:
18 pieces of 2048 as it comes. Fewer points make a calmer spectrum, more
tell frequencies apart that are closer together; 16384 is one spectrum of
all of the block. `Average` shows the mean of the spectra of the last 4, 16
or 64 captures on top of that: of those shown, where more come than the
window is drawn. The spectrum is of the samples as `Acquire`
made them. Samples that roll are fewer than a block: theirs is of all there
are.

`Span` shows the spectrum from 0 Hz up to a frequency of its own, 10 Hz to
10 MHz, in place of up to half the sample rate: up to 7.5 MHz from the
fastest time base to 50 µs/div with both channels. The span stays when the
time base changes, and where half the rate is less, all is shown. It does
not tell frequencies apart that are closer together, `Points` does. The
peak told and marked is the highest in the span.

A second row below the spectrum has its window and its levels:

- `Window`: what the samples of a piece are weighted with. Each shows a
  sine that fits the piece a whole number of times at its level; they
  differ in how wide a peak is, how far a frequency spreads, and how much
  lower a sine between two frequencies of the spectrum shows. The peak that
  is told is set right for that, whatever the window.
  - `Hann`, as it comes: a narrow peak and little spread, for most
    signals. Up to 1.4 dB too low between two frequencies.
  - `Flat top`: a sine at its level wherever it falls, within 0.02 dB, with
    the widest peak. For the levels of sines.
  - `Blackman-Harris`: spreads next to nothing, below -90 dB eight steps
    off. For a weak frequency next to a strong one.
  - `Hamming`: like Hann, the near spread lower and the far higher.
  - `Rectangular`: no window, the narrowest peak, and what does not fit the
    piece spreads far. For what fits it exactly.
- `Scale`: 1, 2, 5, 10 or 20 dB to the division, 10 as it comes.
- `Top`: the level at the top of the graph. `Auto` has the largest sine the
  screen takes below it. The levels on the left of the graph can be
  dragged, a division at a time; a double click there is `Auto` again.
- `Unit`: of a volt RMS (dBV), of a milliwatt in 600 Ω (dBu) or in 50 Ω
  (dBm); the same as of `Level` of the measurements. The spectrum of the
  product of the math trace is in dB of one V².

With the spectrum the rows of the cursors are of its own: `Markers` puts
two markers on it, to drag along the frequencies. Each reads the frequency
and the level of the highest point within a few points of it, set right
as the peak is: it holds onto a peak it is put near. Below are how far
apart they are, in Hz and in dB. `Level cursors` are two levels to drag, in
the unit of the spectrum. What the markers read changes three times a
second, as the peak does. They stay where they were put, in Hz, when the
span changes; one beyond it is at its end.

The spectrum of the stream of bits of before, the PDM of a sound at
4 Mbit/s: at 1 µs/div, `Sample`, 30 MS/s, 2048 points, the mean of 16
captures, `Hann`.

![The spectrum of a stream of bits](rusty6022_gui/screenshots/spectrum.png)

- Arches, with dips between them at 4, 8 and 12 MHz: bits at random, each
  250 ns long, have nothing at the multiples of their rate. Each arch is
  lower than the one before, as of any stream of square bits.
- Lines in the dips, at 4, 8 and 12 MHz: the stream would have none there
  if its rising and falling edges were alike. They are not: `Rise` and
  `Fall` tell the one apart from the other.
- The line at 14 MHz is that at 16 MHz, above half the rate, 15 MHz, and
  folded down to 30 − 16. The input lets it through, and nothing keeps it
  from the samples.
- The first arch falls away towards 0 Hz, 30 dB below its top: the
  modulator of PDM puts the noise of having only two levels in the MHz, as
  far above the sound as it can. The sound itself is at the very left, in the
  first steps of 14.6 kHz: `Hi-res` at 2 ms/div shows it, as above.
- The peak told is the top of that arch, the most of noise: its frequency
  changes from one capture to the next.

`Math` adds a trace computed from both channels, in volts: their sum, their
difference or their product. It is offered only while both channels are on.

`CSV` saves the samples on the screen: the time from the trigger point in
seconds, then the volts of each channel, then the math trace if it is on.
`PNG` saves a picture of the screen.

## Icon

A window on Wayland has no icon of its own: it gets the one of the desktop
entry of the program. To have that, and the program in the menu, with
`rusty6022` somewhere in the `PATH`:

    install -Dm644 rusty6022_gui/assets/rusty6022.desktop ~/.local/share/applications/rusty6022.desktop
    install -Dm644 rusty6022_gui/assets/icon.svg ~/.local/share/icons/hicolor/scalable/apps/rusty6022.svg

## Tested

With a Hantek DSO-6022BE, on Linux, on Windows x86_64 and on macOS on
Apple silicon (aarch64); on Windows and macOS with the programs the CI
built. The build for macOS on Intel was tried on Apple silicon, under
Rosetta 2, not on an Intel Mac.

The 6022BL and the DSO-2020 get the firmware made for them and should work
as well, but nobody tried. The AC coupling was not tried either: the device
at hand does not have the modification.

## Licence

GPL-3.0, see [LICENSE](LICENSE).

The GUI is that of [hanteker](https://github.com/hkoosha/hanteker), the
scope for the Hantek 2xx2 handhelds, made to fit this device.

The firmware images in `rusty6022_lib/firmware` are those of
[Hantek6022API](https://github.com/Ho-Ro/Hantek6022API) by Ho-Ro, firmware
version 0x0210, byte for byte as they are in its tag
[2.10.9](https://github.com/Ho-Ro/Hantek6022API/tree/2.10.9) (commit
`fc1432c`), in `PyHT6022/Firmware/HEX`. They are GPL as well; their sources
are there, at that tag.

What is known of the device and its protocol is in
[docs/hantek6022_protocol.md](docs/hantek6022_protocol.md). For those who
work on the code, and their agents: [AGENTS.md](AGENTS.md).

Use at your own risk.
