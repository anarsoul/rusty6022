# Rusty6022

An oscilloscope program for the Hantek DSO-6022BE and DSO-6022BL (and the
Voltcraft DSO-2020) USB scopes, written in Rust. It runs the open firmware
by [Ho-Ro](https://github.com/Ho-Ro/Hantek6022API).

![A 1 kHz square wave from the calibration output, with cursors](rusty6022_gui/screenshots/time.png)

The workspace has two crates:

- `rusty6022_gui`: the scope program, built with
  [egui](https://github.com/emilk/egui). The executable is called `rusty6022`.
- `rusty6022_lib`: USB access to the device, its firmware and its calibration.

## Installation

[Releases](https://github.com/anarsoul/rusty6022/releases) have prebuilt
binaries:

| File | Platform |
| --- | --- |
| `rusty6022-<version>-x86_64-linux.tar.gz` | Linux x86_64, glibc 2.35 or newer (Ubuntu 22.04, Debian 12 and later) |
| `rusty6022-<version>-aarch64-linux.tar.gz` | Linux ARM64 (aarch64), glibc 2.35 or newer. On a GPU limited to OpenGL ES 2.0, start it with `--renderer glow` |
| `rusty6022-<version>-x86_64-windows.msi` | Windows x86_64, installer |
| `rusty6022-<version>-x86_64-windows.exe` | Windows x86_64, portable executable |
| `rusty6022-<version>-aarch64-macos.zip` | macOS 11+ on Apple silicon (`Rusty6022.app`) |
| `rusty6022-<version>-x86_64-macos.zip` | macOS 11+ on Intel (`Rusty6022.app`) |

On Windows, the `.msi` installs the program for all users in
`Program Files\Rusty6022` and adds a `Rusty6022` folder to the Start menu
with three shortcuts: `Rusty6022`, `Rusty6022 (OpenGL renderer)` and
`Rusty6022 (software renderer)`. Use the first one; the other two are for
a GPU or driver that the default renderer has problems with, see
[Command line](#command-line). Uninstall the program from `Apps` in the
Windows settings. The `.exe` is the program alone and runs from any folder.
Neither file installs the WinUSB driver: see [Windows](#windows) below.
Neither is signed, so Windows SmartScreen may warn about it: choose
`More info`, then `Run anyway`.

See [CHANGELOG.md](CHANGELOG.md) for what changed. Every push also builds
these binaries as artifacts of its run under `Actions`, available for
90 days to anyone logged in to GitHub.

### Building from source

You need Rust 1.88 or newer. No system libraries are required: USB access
uses [nusb](https://crates.io/crates/nusb), a pure-Rust library.

    cargo run --release -p rusty6022_gui

To cross-compile for Windows on Linux, add the rustup target and install
MinGW-w64 GCC (its `windres` embeds the icon in the executable):

    rustup target add x86_64-pc-windows-gnu
    cargo build --release -p rusty6022_gui --target x86_64-pc-windows-gnu

### USB access

The scope has no firmware in flash. The program uploads it every time the
scope is plugged in; the scope then drops off the bus and re-enumerates
with a different USB ID. Your system has to let the program open both IDs:

| Device | Without firmware | With firmware |
| --- | --- | --- |
| Hantek DSO-6022BE | `04B4:6022` | `04B5:6022` |
| Hantek DSO-6022BL | `04B4:602A` | `04B5:602A` |
| Voltcraft DSO-2020 | `04B4:2020` | `04B5:6022` |

#### Linux

By default only root can open the device. Install the udev rules from
OpenHantek6022, or put this in `/etc/udev/rules.d/60-hantek6022.rules`:

    SUBSYSTEM=="usb", ATTR{idVendor}=="04b4", ATTR{idProduct}=="6022", TAG+="uaccess"
    SUBSYSTEM=="usb", ATTR{idVendor}=="04b4", ATTR{idProduct}=="602a", TAG+="uaccess"
    SUBSYSTEM=="usb", ATTR{idVendor}=="04b4", ATTR{idProduct}=="2020", TAG+="uaccess"
    SUBSYSTEM=="usb", ATTR{idVendor}=="04b5", ATTR{idProduct}=="6022", TAG+="uaccess"
    SUBSYSTEM=="usb", ATTR{idVendor}=="04b5", ATTR{idProduct}=="602a", TAG+="uaccess"

#### Windows

Both USB IDs need the WinUSB driver. If OpenHantek6022's driver is
installed, nothing more is needed. Otherwise install it with
[Zadig](https://zadig.akeo.ie) in two steps:

1. With the scope plugged in, install WinUSB for the ID without firmware,
   e.g. `04B4:6022` for a DSO-6022BE.
2. Start rusty6022 and press `Connect`. The firmware is uploaded and the
   scope comes back as `04B5:6022`. Install WinUSB for that ID too; if
   Zadig does not list it, enable `Options` → `List All Devices`.

If the program uploads the firmware and then loses the scope, step 2 is
missing.

#### macOS

Move `Rusty6022.app` from the zip to `Applications`. The program is not
signed with an Apple developer certificate, so remove the quarantine flag
from a downloaded copy:

    xattr -dr com.apple.quarantine Rusty6022.app

To pass command-line options such as `--version`, run the executable
inside the bundle:

    Rusty6022.app/Contents/MacOS/rusty6022 --version

## Getting started

`Connect` opens the first scope found and uploads the firmware, which
takes a second or two; the firmware images are built into the program (see
[Licence](#licence)). The factory calibration is read from the scope's
EEPROM and used. Nothing is ever written to the EEPROM.

When there is no scope, after `Disconnect`, or if the scope is unplugged,
the last capture stays on screen with dimmed traces, to show it is no
longer live.

### Command line

    rusty6022 --connect     connect on startup
    rusty6022 --run         connect and start capturing
    rusty6022 --auto        connect and run Auto to find the signal
    rusty6022 --virtual     use the virtual device (combine with the above)
    rusty6022 --version     print the program and firmware versions
    rusty6022 --log FILE    write the log to FILE
    rusty6022 --renderer glow
                            render with OpenGL instead of wgpu
    rusty6022 --fallback-adapter
                            render without the GPU
    rusty6022 --mcp         enable the MCP server for this run, see below
    rusty6022 --no-mcp      disable the MCP server for this run
    rusty6022 --mcp-port PORT
                            run the MCP server on another port
    rusty6022 --help        print the options

### Program settings

`⚙` in the toolbar, left of `?`, opens the `Settings` window. It holds
what belongs to the program and the hardware, not to a capture:

- The connected scope: model, firmware version and USB ID.
- `Modified for AC coupling`: adds a `Coupling` choice to each channel, see
  [Test signal and AC coupling](#test-signal-and-ac-coupling).
- `Calibrate zero` and `Forget`, see [Zero calibration](#zero-calibration).
- `MCP server`: lets other programs control the scope, see
  [Remote control (MCP)](#remote-control-mcp). While the server is running,
  its address is shown below the checkbox; click it to copy it.
- The program version, and `Copy info`.

These settings are remembered, and presets do not change them. Press `Esc`
or `⚙` again to close the window. The `Settings` window and the keyboard
and mouse help are shown one at a time.

The `Device` section of the panel holds `Test signal` only.

### Device info and bug reports

Once connected, the `Settings` window shows the scope model, firmware
version and USB ID. `Copy info` there copies the
program and firmware versions, the operating system and the device details
for a bug report.

A fatal error is written, with the versions, to `error.log` in:

- Windows: `%LOCALAPPDATA%\rusty6022` (also shown in a message box)
- macOS: `~/Library/Logs/rusty6022`
- elsewhere: `~/.local/state/rusty6022`

Please attach it to bug reports. A crash of the USB worker is logged
there too: the window stays open, shows that it is disconnected and where
the log is, and the program needs to be restarted.

On Windows, a crash in native code, such as an access violation in the
graphics driver, is also written to `error.log`, without a message box. The
entry names the exception code, the module (DLL) that crashed and the
renderer in use. If the module belongs to the graphics driver, start
`Rusty6022 (OpenGL renderer)` or `Rusty6022 (software renderer)` from the
Start menu, or start the program with `--renderer glow` or
`--fallback-adapter`.

### Logging and rendering problems

`--log FILE` writes the log to FILE, overwritten on each start, instead of
standard error (which goes nowhere on Windows). Among other things it
records the GPU adapter that renders the window: name, backend, type and
driver. `RUST_LOG` sets the level, e.g. `RUST_LOG=debug`; by default the
file gets `info` and above, standard error `warn` and above.

If the window is drawn incorrectly or not at all, `--fallback-adapter`
renders with a software adapter such as WARP on Windows or llvmpipe in Mesa,
if available. It is slower, but tells you whether the GPU or its driver is
at fault. macOS has no software adapter. If the GPU fails when the window is
created, the program switches to the software adapter by itself and logs
why; if it merely renders wrong, the program cannot detect that.

On Windows the program renders with Direct3D 12 when the GPU supports it,
then with OpenGL, and with Vulkan last. A discrete GPU is preferred to an
integrated one. To force one backend, set the environment variable
`WGPU_BACKEND` to `dx12`, `gl` or `vulkan` before starting the program.

The default renderer, wgpu, needs Vulkan, Metal, Direct3D 12, OpenGL 3.3 or
OpenGL ES 3.0. On a GPU limited to OpenGL ES 2.0 or OpenGL 2.1, such as a
Mali-400 with the lima driver, start the program with `--renderer glow`.
The log then records the OpenGL renderer, version and vendor.
`--fallback-adapter` cannot be combined with `--renderer glow`; to render
without the GPU there, set `LIBGL_ALWAYS_SOFTWARE=1` (Mesa).

The Windows installer adds a Start menu shortcut for each of the two
options: `Rusty6022 (OpenGL renderer)` starts the program with
`--renderer glow`, `Rusty6022 (software renderer)` with
`--fallback-adapter`.

### Zero calibration

`Calibrate zero` in the `Settings` window measures the ADC output at 0 V for each
gain, both below 30 MS/s and at 30 MS/s, and uses that instead of the
factory values. The EEPROM holds the factory values, but only in whole
LSB, and they can be further off: 3 LSB at 30 MS/s on the unit tested, a
tenth of a division.

Short the inputs of the enabled channels first, probe tip to its own ground
clip; an input that is not at 0 V is rejected. The result is stored by the
program under the scope's serial number, and `Forget` discards it. The
EEPROM is not written. A scope that reports no serial number cannot store a
result, so `Calibrate zero` is unavailable for it.

### Virtual device

`Virtual` connects to a simulated scope instead of a USB one. It accepts
the same settings and produces 8-bit samples at the configured rate, just
like the hardware, so everything the program does with samples can be tried
with it. `Signal` sets the waveform of each channel:

- `Sine`, optionally with 2nd and 3rd harmonics, set by THD in percent;
- `Square`, with edges limited to the ~20 MHz input bandwidth;
- `Calibration`, like the 2 V calibration output, at the `Test signal`
  frequency;
- `PDM`, a looped half-second of audio from [docs/pdm.md](docs/pdm.md),
  recorded from the real scope at 30 MS/s;
- `Off`, 0 V.

`Noise` adds ADC noise; the real scope has about 0.28 LSB RMS. The signal
settings are remembered.

### Capturing

`Run` starts continuous capture. `Single`, or `Run` with trigger mode
`Single`, takes one capture and stops; `Single` also works while running.
`Auto` tries the gains and three time bases for about a second and picks
scales, positions, time base and trigger level that show the signal.

### Keyboard shortcuts

These work whenever no text field has focus:

| Key | Action |
| --- | --- |
| `Space` | Run / Stop |
| `S` | Single |
| `A` | Auto |
| `←` `→` | Slower / faster time base |
| `↑` `↓` | Smaller / larger V/div of the trigger channel (channel 1 for the math trace) |
| `1` `2` | Toggle channel 1 or 2 |
| `T` | Trigger level to 50 % |
| `Z` | Toggle zoom |
| `H` | Toggle histogram |
| `M` | Show or hide measurements |
| `Ctrl+S` | Save as CSV |
| `Ctrl+P` | Save as PNG |
| `?` `F1` | Show keyboard and mouse help |

### Mouse

The mouse wheel over the screen changes the time base (up is faster).
Over the zoom it changes the zoom time base; over the spectrum, the span
(up is narrower). With Shift, it changes the V/div of the trigger channel
(up makes the trace larger). Over a channel marker on the left edge, it
changes that channel's V/div, without Shift.

### Saved settings and presets

Settings, window size, cursors, zoom, `Smooth`, `Retain`, `Histogram` and
the last export folder are saved in `rusty6022/gui.conf` in the system
config directory (`~/.config` on Linux). The scope itself stores nothing.

`Presets` in the toolbar saves the current settings under a name with
`Save as…` and restores them when you pick that name; `Delete` removes
one. A preset includes the controls and the display options: scales,
probes, time base, trigger, math, view, measurements, zoom, cursors,
`Smooth`, `Retain`, histogram and spectrum. It does not include what
belongs to the program or the hardware: the window, the MCP server, the zero
calibration, `Modified for AC coupling` and the virtual device signals.

The **Built-in** section offers **Edges** (200 ns/div with graded persistence)
and **Probe compensation** (200 µs/div, 1 kHz calibration output). For compensation,
adjust the probe trimmer until the square wave has a flat top without rounded
corners or overshoot. Both presets use channel 1 with a ×10 probe. Choose
`Save as…` to save a copy under a new name. Built-in names are reserved
regardless of case. If you already have `edges.conf`, load or delete it as
`user:edges`. The same prefix applies to any built-in name. Save a copy
under a new name before deleting the original.
The MCP `preset` tool returns these read-only names in `built_in` alongside
the user list in `presets`.

Each user preset is a file `NAME.conf` in `rusty6022/presets` next to
`gui.conf`, in the same format, so you can copy and share it. A preset
with only some of the lines sets only those settings.

## How the scope works

### The hardware

The scope is an 8-bit ADC on USB. It streams samples and has neither
memory nor a hardware trigger. Its four gains cover ±5 V, ±2.5 V, ±1 V
and ±0.5 V at the input; the eight scales from 20 mV/div to 5 V/div are
these gains, zoomed in or out. A signal beyond the gain's range clips: the
screen header says so, the level measurements of that channel turn red,
and `Vpp` is shown as `>` the clipped value.

A trace can also leave the screen without clipping, e.g. 1 V at
100 mV/div. It is cut at the edge, and an arrow in its colour marks each
place where it goes off screen.

The scope cannot detect the probe. Set `Probe` for each channel to x1
(default), x10, x100 or x1000; everything is then in volts at the probe
tip: scales, cursors, measurements, math trace, spectrum and CSV.

### Captures and triggering

A capture is a block of 20000 samples, twice the most the screen shows.
The scope restarts for each block. The trigger fires where the signal
crosses the level in the chosen direction after having been slightly
beyond it on the other side, so noise around the level does not cause
false triggers. The trigger point is found with sub-sample precision,
which keeps traces with few samples steady.

The header shows `TRIG` when triggered; `AUTO` when trigger mode `Auto`
shows an untriggered capture after 0.1 s without a trigger; and `WAIT`
while `Normal` and `Single` wait for one.

Positions, scales, the trigger point and the time base are applied in
software, so a capture on screen can be moved, scaled and stretched
afterwards, even when stopped. The markers on the screen edges can be
dragged, and double-clicking one centres it: channel positions on the
left, trigger level on the right, trigger point at the top. Hovering or
dragging a marker shows its value: a channel's position in divisions and
volts, the trigger's level.

The trigger level is a voltage, so it follows when its channel is moved or
rescaled. `Level` under `Trigger` shows it and accepts typed values such
as `0.5`, `500 mV` or `-1.2 V`. `50 %` next to it, or the `T` key, sets
it halfway between the minimum and maximum of the signal on screen.

The trigger source is a channel or, if enabled, the math trace; the level
is then in the math trace's unit, around the screen centre. `Auto` always
puts the trigger on a channel. If the chosen source is not available (its
channel is off, or there is no math trace), the trigger uses the other
channel or channel 1, and an arrow next to the sources shows which. The
chosen source is restored once it is available again.

### Time bases and sample rates

Time bases range from 100 ns/div to 10 s/div. The scope samples at up to
30 MS/s with one channel and 15 MS/s with two, the most USB can carry
without gaps. Channel 2 on its own is sampled as if both were on. At the
fastest time bases there are few samples (three per division at
100 ns/div), each marked with a dot. With `Smooth`, the curve between
them uses sin(x)/x interpolation.

From 500 ns/div and slower, the scope samples faster than the time base
needs. `Acquire` chooses how those extra samples are used, and how fast
the scope samples:

- With `Sample`, the scope samples at 10 MS/s down to 10 ms/div, and
  slower below that, keeping one of up to 200 ADC samples per displayed
  point.
- With `Hi-res` and `Peak detect`, the scope samples as fast as the `ADC`
  setting allows (by default 24 MS/s with one channel, 15 MS/s with two)
  at every time base down to 200 ms/div, using up to 4800 ADC samples per
  point, or 6000 with `Max`. The header shows both rates, e.g.
  `24.00 MSa/s → 500.0 kSa/s`.

The ADC rate is always an integer multiple of the display rate. So at
200 µs/div (5 MS/s) the scope runs at 15 MS/s, as in the screenshot above;
with two channels at 500 µs/div it runs at 12 MS/s; at 100 µs/div, 10 MS/s.

There is no anti-aliasing filter before the ADC: signal content above the
ADC's Nyquist frequency, half the ADC rate, aliases to a false lower
frequency, and no later filter can remove it. For example, the noise in an
audio bitstream was six times higher at 50 ms/div than at 10 ms/div while
the scope sampled slower there. Decimation does not slow down captures; it
takes about a quarter of a CPU core.

### The ADC setting

`ADC` sets the maximum ADC rate for `Hi-res` and `Peak detect`: 24 MS/s
by default, `Max`, or a rate from 24 MS/s down to 1 MS/s. The scope uses
the fastest rate up to that limit that is an integer multiple of the
display rate, and never samples slower than with `Sample`. The header
shows which rate is used.

Signal content near a multiple of the ADC rate aliases to low
frequencies. A bitstream has the least noise near multiples of its own bit
rate and the most between them: for 4 or 8 Mbit/s, 24 and 16 MS/s are
such multiples, 30 MS/s is not.

The ADC also behaves differently at 30 MS/s. Its zero is 1 LSB higher,
for which the scope has a separate calibration; on the unit tested that
was 3 LSB off (12 mV at the input at 100 mV/div), which
`Calibrate zero` fixes. A sine in a bitstream also showed harmonics there
that it did not at 24 and 16 MS/s: the 2nd 7–12 dB higher, plus the 3rd
and 5th. This is why `Max` is not the default, and it is labelled
`less linear` when it means 30 MS/s. With two channels the limit is
15 MS/s, so 24 MS/s and `Max` are the same.

### Acquisition modes

- `Sample`: keeps only the first ADC sample of each group, like a scope
  that simply skips samples. Noise and spikes stay visible; signals that
  are too fast alias.
- `Hi-res`: filters all ADC samples. Less noise, and half a bit of extra
  resolution for every doubling of the sample count, shown in the header
  as e.g. `Hi-res, ~13 bit`. Signals faster than the display rate are
  mostly rejected instead of aliased: a bitstream at several MHz shows the
  audio it encodes. See below for what still aliases.
- `Peak detect`: shows the average, with a band behind it spanning the
  minimum and maximum of the ADC samples, so spikes too short for the
  time base still show. Min, Max and Vpp use the band; the CSV has the
  averages.

### The Hi-res filter

The filter is a CIC filter of order `Filter` (3 by default), i.e. a moving
average applied that many times. Each order attenuates content above the
display rate by at least 13 dB more, with complete nulls at multiples of
that rate. Content between Nyquist (half the display rate) and the rate is
attenuated less and can still alias. With fewer than four ADC samples per
point the filter is a plain average: at 10 MS/s and above, and at 5 MS/s
with two channels.

The filter also attenuates some in-band content. At order 3: 0.4 dB at a
tenth of the display rate, 1.7 dB at a fifth, 2.7 dB at a quarter. `Flat`
(on by default) compensates this with a short extra filter: sine
amplitudes then read within 0.1 dB up to a quarter of the rate. The cost
is about a third of a bit of noise, more of the content near Nyquist
getting through, and up to 7 % overshoot on edges.

When the signal is faster than that, the header shows how much the
fundamental reads low, e.g. `CH1 600.0 Hz reads 0.6 dB low` at 200 ms/div
without `Flat`. From a sixth of the rate on, a sine also looks aliased, and
the header says both, e.g. `Aliasing likely: Fs/2 2.500 kHz · CH1 -0.3 dB`
for 1.5 kHz with `Flat`. The same applies to the average in `Peak detect`,
which has no `Flat`; its band is unaffected. A faster time base samples
faster.

The trigger works on the displayed samples; in `Peak detect` mode it uses
the samples `Hi-res` would show, not the raw bitstream, which crosses any
level constantly. Hover over the rate in the header to see how each point
is made and what the filter rejects.

### Roll mode

From 100 ms/div and slower, a capture would take seconds. Instead, samples
scroll in from the right as they arrive, without a trigger, and the header
shows `ROLL`.

### Bandwidth and aliasing

The analog bandwidth is about 20 MHz, with no filter before the ADC: more
than the Nyquist frequency of any ADC rate. A signal above Nyquist aliases
to a false lower frequency. When consecutive samples are barely correlated,
as such a signal makes them, the header shows `Aliasing likely` instead of
the rate.

### Test signal and AC coupling

`Test signal` under `Device` sets the frequency of the square wave on the
calibration output, from 32 Hz to 100 kHz.

A stock scope is DC coupled only. With the
[AC coupling hardware mod](docs/hantek6022_protocol.md#8-acdc-coupling-hardware-modification)
it can be switched: enable `Modified for AC coupling` in the settings (`⚙`
in the toolbar), and each channel gets a `Coupling` choice. The program cannot
detect whether the mod is installed.

### Bitstreams

[docs/pdm.md](docs/pdm.md) walks through a PDM audio signal at 4 Mbit/s
(250 ns per bit): in the time domain with `Sample`, `Retain`, `Graded`,
`Smooth` and `Hi-res`, through a probe at x10 and x1, and as a spectrum,
explaining what each view shows.

## Analyzing a capture

### Measurements

Measurements of the samples on screen are shown below it: a column per
measurement and a row per trace. Columns that do not fit the window width
wrap into a second block. Values update three times a second, each the
average of the captures since the last update, and immediately when
settings change.

`Measure` chooses which measurements are shown; hover over a name for an
explanation. By default everything is shown except `Level`, the widths,
the edges and the distortion. The math trace only has `Vpp`, `Mean`,
`Min` and `Max`. The checkbox before `Measure`, or the `M` key, hides the
measurements and gives their space to the screen.

- `Vpp`, `Mean`, `Min`, `Max`: of the samples on screen.
- `RMS`: root mean square, over whole periods on screen if there are any.
  `AC RMS`: RMS with the DC component removed, as a multimeter in AC mode
  reads it. `Level`: AC RMS in decibels relative to 1 V RMS (dBV), 1 mW
  into 600 Ω (dBu) or 1 mW into 50 Ω (dBm), as chosen in `Measure`.
- `Freq`, `Period`, `Duty`, `+Width`, `-Width`: measured between rising
  crossings of the midpoint between minimum and maximum. They need at
  least one full period on screen.
- `Rise`, `Fall`: average 10–90 % transition time of the edges on screen,
  between the base and top levels (the most common low and high levels),
  measured on the `Smooth` curve where it is drawn. An edge shorter than
  two samples is shown as `<` two sample periods. Edges faster than about
  20 ns, beyond the input bandwidth, read slower than they are.
- `THD`, `THD+N`: how much a sine deviates from a pure one, as a percent
  and in dB relative to the fundamental (the frequency of the period).
  `THD` is the RMS of harmonics 2 to 10 below Nyquist; `THD+N` is
  the RMS of everything except the fundamental, noise included. They need
  at least six full periods on screen.

  Each harmonic is measured at its exact frequency and corrected for the
  `Hi-res` filter's attenuation. Harmonics attenuated by more than 6 dB are
  excluded; hover over `THD` to see how many. 8-bit quantization and ADC
  noise add about 0.6 % for a full-screen sine; `Hi-res` reduces that.

  `THD+N` covers everything up to Nyquist, so it changes with
  the time base, and readings are only comparable over the same band;
  hover over `THD+N` to see it. For the audio band (20 Hz to 20 kHz), use
  a time base giving 40–50 kS/s (20 ms/div) with `Hi-res`, whose band is
  set by the rate. Or set `THD+N up to` in `Measure` to 20, 22 or 80 kHz
  instead of Nyquist: content above the limit is excluded, and with
  `Hi-res` the result is the same at every time base fast enough for it.
  `THD` still counts harmonics up to Nyquist regardless of the
  limit, so with a limit `THD+N` may read lower than `THD`; signals above
  the limit get no `THD+N`. Without `Hi-res`, ADC noise above Nyquist
  aliases into the band, equally at every time base.

### Cursors and pointer readout

`Time cursors` and `Voltage cursors` each add two draggable cursors.
Times are relative to the trigger point; voltages are in each channel's
scale.

Without cursors, the right side of the status bar shows what is under the
pointer: the time relative to the trigger point (or to the right edge in
roll mode) and each trace's voltage there, in its colour. Over the
spectrum it shows frequency and level; in `XY`, the voltages of both
channels.

### Zoom

`Zoom`, under `Horizontal`, shows a magnified part of the screen below it,
at its own faster time base, down to one that still leaves it 50 samples.
The main screen keeps a third of the height. The zoomed region is marked
on the main screen: drag it, or double-click to centre it. When the main
time base changes, the zoom stays at the same time relative to the
trigger. At slow time bases it uses the samples of the block that the
main screen does not show; at fast ones, the sin(x)/x curve of `Smooth`.
Cursors appear in both and can be dragged in either. Measurements,
retained traces and CSV export use the main screen; a PNG includes both.

### Persistence (Retain)

`Retain` keeps previous traces under the latest one: for 1 s, 5 s, or with
`∞` until you press `Clear` at the end of the row. They fade with age and
are brighter where they overlap more often. With `Graded`, they are
coloured by how often they pass through each point: violet for once,
through blue, green and yellow, to red for the most frequent. Changing a
setting starts over; only `∞` keeps accumulating while another view than
`Time` is shown.

### Histogram

`Histogram` shows how often each trace sits at each level: which levels a
signal has, how much they spread, and where between them the trigger is
reliable. It is drawn as a strip to the right of the screen, past the
trigger level marker, which points into it. It accumulates over captures
until `Clear` is pressed or the settings change, using the samples on
screen or, with time cursors on, the samples between them. A row below
the screen shows the number of captures and each trace's mean and
standard deviation.

Each ADC code gets a bar as tall as 1 LSB on screen; levels
closer than that (from `Hi-res` or the math trace) are merged into bars
two logical pixels tall. `Log` (on by default) scales the bars
logarithmically over five decades, so a level seen once in thousands of
samples shows up next to common ones. Without it, the one or two levels a
signal settles at fill the strip and the rest are tiny. In roll mode,
samples reappear further left on the next screen, so the histogram only
covers the latest screen.

### Views

`Time`, `XY` and `Spectrum` in the toolbar choose the view: voltage vs.
time; channel 2 vs. channel 1; or the frequency spectrum of one trace, up
to Nyquist (half the sample rate), in dB of the RMS value of a sine at
each frequency.

### Spectrum

The highest peak is marked and shown in the top right corner of the
graph, updated three times a second as an average, like the measurements.
`Of` selects the trace when more than one is available (enabled channels
and the math trace); the graph header shows which one is used.

The spectrum of noise, or of something noise-like such as a bitstream, is
itself noisy: each level is as likely to be half as double the true value,
however many samples there are. So the block is split into segments of
`Points` samples, each overlapping the previous by half, and their spectra
are averaged: 18 segments of 2048 by default. Fewer points give a smoother
spectrum, more give finer frequency resolution; 16384 is one FFT of the
whole block. `Average` additionally averages the spectra of the last 4, 16
or 64 captures drawn; captures that arrive between redraws are not
counted. The spectrum uses the samples as `Acquire` produced them; in
roll mode, with fewer than a block, it uses all available samples.

`Span` limits the displayed range to 0 Hz up to a frequency from 10 Hz to
10 MHz, instead of Nyquist (7.5 MHz from the fastest time base down to
50 µs/div with both channels). It is kept when the time base changes; if
Nyquist is lower, everything is shown. `Span` only zooms
the view; `Points` sets the resolution. The marked peak is the highest one
within the span.

`Log`, next to it, makes the frequency axis logarithmic, each decade
equally wide, instead of linear from 0 Hz. Useful for audio, which
otherwise occupies only the first hundredth of a 0–500 kHz axis. The axis
starts at the first frequency above 0 Hz, which a log axis cannot show, and
has grid lines at 1 to 9 of each decade.

The second row of spectrum options sets the window and levels:

- `Window`: the weighting applied to each segment. All windows show a sine
  that fits the segment a whole number of times at its correct level; they
  differ in peak width, leakage, and how much a sine between two bins
  reads low. The reported peak is corrected for that, whatever the window.
  - `Hann` (default): narrow peak, low leakage; good for most signals.
    Reads up to 1.4 dB low between bins.
  - `Flat top`: reads a sine's amplitude within 0.02 dB wherever it falls,
    with the widest peak. Best for accurate amplitudes.
  - `Blackman-Harris`: leakage below -90 dB eight bins away, at the cost
    of a wider peak. Best for a weak tone far from a strong one.
  - `Hamming`: like Hann, with lower near side lobes but higher far ones.
    Best for a weak tone close to a strong one.
  - `Rectangular`: no window. Narrowest peak, but strong leakage for
    anything that does not fit the segment exactly. Only for such signals.
- `Scale`: 1, 2, 5, 10 or 20 dB/div; 10 by default.
- `Top`: the reference level at the top of the graph. `Auto` puts it just
  above the largest sine that fits the screen. Drag the scale on the left
  of the graph to move it one division at a time; double-click there to
  return to `Auto`.
- `Unit`: dBV, dBu or dBm, as for the `Level` measurement. The spectrum of
  the math product is in dB relative to 1 V².

In the spectrum view, the cursor rows have their own options. `Markers`
adds two markers that can be dragged along the frequency axis. Each shows
the frequency and level of the highest point within a few pixels, corrected
like the peak, so it snaps to a nearby peak. Next to them are the
differences in Hz and dB.

While `To peak` is on, `M1` tracks the highest peak and `M2` twice its
frequency, from capture to capture, so `ΔL` is the second harmonic
relative to the fundamental. Turning it off, or dragging a marker, keeps
the markers in place; a peak that moves still carries them along, which
makes them easier to grab. Turning it on again moves them back to the
peak. Markers update three times a second, like the peak; when not on the
peak they keep their frequency when the span changes, and one beyond the
span sits at its end. `Level cursors` add two draggable horizontal
cursors, in the spectrum's unit.

### Math

`Math`, in the panel after the channels, adds a trace computed from both
channels, in volts: their sum, difference or product. It needs both
channels; with one off, the setting is kept and the panel says the trace
is not shown.

### Export

`Export` in the toolbar saves what is on screen. `CSV…` saves the samples
on screen: time relative to the trigger point in seconds, each channel's
voltage, and the math trace if enabled. `PNG…` saves a screenshot.

## Remote control (MCP)

`MCP server` in the settings (`⚙` in the toolbar) makes the program listen for
[Model Context Protocol](https://modelcontextprotocol.io) clients. An AI
agent such as Claude Code can then do anything you can do in the window,
and read what it shows. The server is at

    http://127.0.0.1:6022/mcp

which is the address to give a client, e.g.
`claude mcp add --transport http rusty6022 http://127.0.0.1:6022/mcp`.
While it is running, a green `MCP` appears at the right of the status bar;
it turns red if the port could not be opened, and the `Settings` window
shows the error in place of the address. The server is off by default, and
the setting is remembered. `--mcp` and `--no-mcp` override it for one run,
during which the checkbox cannot be changed, and `--mcp-port PORT` uses
another port.

Tools:

| Tool | Description |
| --- | --- |
| `get_state` | The device, capture status and all settings |
| `connect`, `disconnect` | Connect to the scope, or with `virtual` to the virtual device |
| `calibrate_zero` | Measure the zero levels with the inputs at 0 V, as `Calibrate zero` does, or with `forget` discard them |
| `acquire` | `run`, `stop`, `single` or `auto`; the last two return when done, with an error if interrupted |
| `set` | Any setting: scales, positions, time base, trigger, math, virtual device signals, view |
| `preset` | Presets: `list`, `load`, `save` or `delete` by `name` |
| `wait_for_capture` | Returns once there is a capture taken with the current settings |
| `get_measurements` | All measurements of each trace of the last capture, as numbers, plus how much the fundamental reads low and the `THD+N` band |
| `get_samples` | The samples on screen as CSV, decimated, or all of them to a file |
| `get_spectrum` | The highest peaks of a trace's spectrum, and the full spectrum as CSV to a file |
| `screenshot` | The screen or the window as PNG, inline or to a file |

Actions taken through MCP show in the window as if done there. A window
that is not being drawn (hidden, or minimized on some systems) does not
respond.

Any program on the computer can reach the server, without a password;
other computers cannot, since it only listens on 127.0.0.1. Requests from
web pages are rejected. `get_samples`, `get_spectrum` and `screenshot`
write to the path they are given, overwriting any existing file, with the
permissions of the user running the program.

## Icon

On Wayland, a window gets its icon from the program's desktop entry. To
install it, and add the program to the menu, with `rusty6022` in your
`PATH`:

    install -Dm644 rusty6022_gui/assets/rusty6022.desktop ~/.local/share/applications/rusty6022.desktop
    install -Dm644 rusty6022_gui/assets/icon.svg ~/.local/share/icons/hicolor/scalable/apps/rusty6022.svg

## Tested

With a Hantek DSO-6022BE on Linux x86_64, Linux ARM64 (a Pinebook with a
Mali-400 GPU, using `--renderer glow`), Windows x86_64 and macOS on Apple
silicon; the last three with the CI builds. The Intel macOS build was only
tested under Rosetta 2.

The 6022BL and DSO-2020 get their own firmware and should work, but are
untested. AC coupling was tested on a device with the AC coupling hardware
mod.

## Licence

GPL-3.0, see [LICENSE](LICENSE).

The GUI is based on [hanteker](https://github.com/hkoosha/hanteker), the
program for the Hantek 2xx2 handheld scopes, adapted to this device.

The firmware images in `rusty6022_lib/firmware` are from
[Hantek6022API](https://github.com/Ho-Ro/Hantek6022API) by Ho-Ro, firmware
version 0x0210, byte for byte as in `PyHT6022/Firmware/HEX` at tag
[2.10.9](https://github.com/Ho-Ro/Hantek6022API/tree/2.10.9) (commit
`fc1432c`). They are GPL as well; their sources are in that repository.

The device and its protocol are documented in
[docs/hantek6022_protocol.md](docs/hantek6022_protocol.md). For
contributors and their agents: [AGENTS.md](AGENTS.md). Guidelines for bug
reports and pull requests: [CONTRIBUTING.md](CONTRIBUTING.md).

Use at your own risk.
