# Hantek 6022BE/BL: open firmware and USB protocol reference

Everything needed to write a host application (e.g. in Rust) for the Hantek DSO-6022BE / DSO-6022BL running the
open firmware by Ho-Ro. Derived from the OpenHantek6022 sources (`openhantek/src/{usb,hantekprotocol,hantekdso}`)
and the firmware sources (https://github.com/Ho-Ro/Hantek6022API, `Firmware/DSO6022BE/scope6022.inc`,
`dso6022be.c`, `DSO6022BL/dso6022bl.c`, `descriptor.inc`), firmware version **0x0210**.

The host application only needs the prebuilt Intel HEX files (`openhantek/res/firmware/dso6022be-firmware.hex`,
`dso6022bl-firmware.hex`; identical to the upstream ones). Licence: the firmware sources carry LGPL-2.1+ /
GPL-2+ headers (sigrok fx2lafw heritage) and the Hantek6022API project as a whole is released under GPL-3.
Mind this when embedding the hex files in another application.

## 0. Where to get the firmware

The firmware is developed in https://github.com/Ho-Ro/Hantek6022API; prebuilt hex files are committed there, so
no 8051 toolchain (sdcc, fx2lib) is needed.

| Device              | Upstream path (same file also in `PyHT6022/Firmware/HEX/`) | Copy in OpenHantek6022                              |
|---------------------|-------------------------------------------------------------|-----------------------------------------------------|
| 6022BE, DSO-2020    | `Firmware/DSO6022BE/dso6022be-firmware.hex`                 | `openhantek/res/firmware/dso6022be-firmware.hex`    |
| 6022BL              | `Firmware/DSO6022BL/dso6022bl-firmware.hex`                 | `openhantek/res/firmware/dso6022bl-firmware.hex`    |

- The version of a hex set is recorded in `dso602x_fw_version.h` next to the files (`DSO602x_FW_VER = 0x0210`)
  and upstream in `Firmware/DSO6022BE/descriptor.inc` (`FIRMWARE_VERSION`, stored byte-swapped: `0x1002`).
  The host must know this number to compare it with `bcdDevice` (section 2), so take the hex files and the
  version constant from the same commit.
- BE and BL images differ (port pins, PID); do not load one into the other model.
- The files in the two repositories are byte-identical at firmware 0x0210.

## 1. Hardware in one paragraph

Cypress CY7C68013A (EZ-USB FX2LP, 8051 core, 16 kB RAM, no flash) + dual 8-bit ADC AD9288 + per channel an input
divider (~1/10), AD8065 buffer and a 74HC4051 analog mux that selects the gain (x1, x2, x5, x10). The FX2 GPIF
engine clocks the ADC and pushes the bytes straight into the endpoint FIFO; the 8051 never touches sample data.
There is **no sample memory and no hardware trigger**: the device is a raw streaming ADC, everything else
(trigger, oversampling, calibration, AC removal without the HW mod) is done on the host. A 256 byte I2C EEPROM
(24LC02B, address 0x51) holds the boot VID/PID and the calibration values.

## 2. USB identification

| Device                | without firmware (boot loader) | with open firmware | hex file                    |
|-----------------------|--------------------------------|--------------------|-----------------------------|
| Hantek DSO-6022BE     | `04b4:6022`                    | `04b5:6022`        | `dso6022be-firmware.hex`    |
| Hantek DSO-6022BL     | `04b4:602a`                    | `04b5:602a`        | `dso6022bl-firmware.hex`    |
| Voltcraft DSO-2020    | `04b4:2020`                    | `04b5:6022`        | `dso6022be-firmware.hex`    |

With firmware loaded:

- `bcdDevice` = firmware version, currently `0x0210`. OpenHantek (re)uploads the firmware when VID/PID do not
  match the "with firmware" pair **or** `bcdDevice < 0x0210`. Re-uploading over a running open firmware works
  (the `0xA0` request is implemented by the FX2 hardware, not by the firmware).
- Strings: manufacturer `OpenHantek`, product `DSO-6022BE` / `DSO-6022BL`, serial number = 12 hex characters
  derived from the FX2LP unique ID (stable per device; OpenHantek uses `<product>_<serial>` as settings file key).
- Device class `ff/ff/ff`, EP0 max packet 64, one configuration, bus powered, 500 mA.
- Interface 0, alternate setting 0 (class `ff`, subclass 0, protocol 0): **one bulk IN endpoint `0x86`**,
  512 bytes at high speed (64 at full speed). This is the only mode OpenHantek uses.
- Alternate settings 1..7 (protocol 1): isochronous IN endpoint `0x82` with 3x1024 / 2x1024 / 1024 bytes per
  microframe down to 512 bytes per 8 microframes. Selected with a standard SET_INTERFACE. Iso guarantees
  bandwidth (gapless up to about 20 MB/s) but is optional; bulk reaches 30 MB/s with occasional gaps.

Linux needs a udev rule for both VID/PID pairs (`utils/udev_rules/60-openhantek.rules`:
`TAG+="uaccess"`). On Linux detach a kernel driver if one is bound; claim interface 0 before any transfer.

## 3. Firmware upload (Intel HEX to FX2 RAM)

The FX2 boot loader implements vendor request `0xA0` ("firmware load") in hardware.

All transfers: `bmRequestType = 0x40` (vendor, host-to-device, device), `bRequest = 0xA0`,
`wValue = address`, `wIndex = 0`, data = bytes to write. Timeout 1000 ms.

1. Open the device (boot loader VID/PID), claim interface 0.
2. Hold the 8051 in reset: write 1 byte `0x01` to address `0xE600` (CPUCS register).
3. For every data record (type `00`) of the hex file: write its bytes to its 16 bit address. Records are at most
   32 bytes; consecutive records may be merged into larger writes but that is not required.
   The 6022 images only use `0x0000..0x3FFF` (internal RAM), so `0xA0` is sufficient (no second stage loader,
   no `0xA3`). Stop at the EOF record (type `01`). The files contain no other record types.
4. Release reset: write 1 byte `0x00` to `0xE600`. The firmware starts and immediately forces a re-enumeration,
   so this transfer may fail with an I/O / no-device error. Treat that as success.
5. Close the handle. The device disappears and comes back within about 1..2 s with the new VID/PID and
   possibly a new bus address. Poll the bus (or use hotplug) until it shows up, then open it again.

Intel HEX line: `:LLAAAATT<data>CC`, `LL` data length, `AAAA` big endian address, `TT` type, `CC` two's
complement checksum of all preceding bytes.

The firmware is lost at power-off / unplug; the upload is needed after every plug-in.

## 4. Control requests of the running firmware

All requests are vendor requests on EP0 with `wIndex = 0`.
Write: `bmRequestType = 0x40`; read: `0xC0`. OpenHantek uses a 500 ms timeout and up to 3 attempts on timeout.

| bRequest | Name            | wValue        | Data                                                                      |
|----------|-----------------|---------------|---------------------------------------------------------------------------|
| `0xE0`   | set gain CH1    | 0             | 1 byte: `1`, `2`, `5` or `10`                                             |
| `0xE1`   | set gain CH2    | 0             | 1 byte: `1`, `2`, `5` or `10`                                             |
| `0xE2`   | set sample rate | 0             | 1 byte: rate ID, see 4.2                                                  |
| `0xE3`   | start/stop      | 0             | 1 byte: `1` = clear FIFO and start sampling, `0` = stop                   |
| `0xE4`   | channel count   | 0             | 1 byte: `1` = CH1 only, `2` = CH1+CH2                                     |
| `0xE5`   | coupling        | 0             | 1 byte bitmask, see section 8 (needs the AC/DC hardware mod)              |
| `0xE6`   | cal-out freq    | 0             | 1 byte: encoded frequency, see 4.3                                        |
| `0xA2`   | EEPROM          | EEPROM address| read (`0xC0`) or write (`0x40`) `wLength` bytes, see section 6            |
| `0xA0`   | RAM/CPUCS       | address       | FX2 hardware request, see section 3                                       |

Important behaviour of the firmware command handler:

- **Every vendor request stops the running acquisition first** (GPIF abort and commit of the last packet),
  including EEPROM access and "harmless" settings. After any command a new `0xE3 01` is required.
- An invalid parameter (unknown gain or rate ID, channel count other than 1/2, cal frequency out of range)
  stalls EP0, i.e. the control transfer fails with a pipe error.
- Only the first data byte is evaluated. OpenHantek sends 2 bytes for `0xE0`, `0xE1`, `0xE2` (the second byte
  is an internal table index used only on the host side); 1 byte is enough.
- Power-on defaults: gain x1 on both channels, 1 MS/s, 2 channels, bulk interface, DC coupling, 1 kHz cal-out.
- LED: red blinking when idle, green while sampling. On the 6022BL the firmware itself switches the hardware
  to "analog mode" (PA7 = 1); the host does nothing special for the BL.

### 4.1 Gain (`0xE0`, `0xE1`)

| Byte | HW gain | Full ADC range at BNC | approx. V per ADC step | used for V/div settings   |
|------|---------|-----------------------|------------------------|---------------------------|
| 1    | x1      | +-5 V                 | 40 mV                  | 1 V, 2 V, 5 V             |
| 2    | x2      | +-2.5 V               | 20 mV                  | 500 mV                    |
| 5    | x5      | +-1 V                 | 8 mV                   | 200 mV                    |
| 10   | x10     | +-0.5 V               | 4 mV                   | 20 mV, 50 mV, 100 mV      |

There are only 4 hardware ranges. The 8 "V/div" steps of the GUI are the 4 ranges plus software zoom. The step
index 0..7 (20 mV .. 5 V/div) still matters because the calibration EEPROM has one entry per step.
The absolute maximum is +-5 V at the BNC (x1 probe); beyond that the input clamps.

### 4.2 Sample rate (`0xE2`)

Rates are per channel. IDs supported by firmware 0x0210:

| ID  | Rate     | ID  | Rate     | ID | Rate    | ID | Rate    |
|-----|----------|-----|----------|----|---------|----|---------|
| 102 | 20 kS/s  | 113 | 128 kS/s | 1  | 1 MS/s  | 10 | 10 MS/s |
| 103 | 32 kS/s  | 120 | 200 kS/s | 2  | 2 MS/s  | 12 | 12 MS/s |
| 104 | 40 kS/s  | 140 | 400 kS/s | 3  | 3 MS/s  | 15 | 15 MS/s |
| 105 | 50 kS/s  | 150 | 500 kS/s | 4  | 4 MS/s  | 16 | 16 MS/s |
| 106 | 64 kS/s  | 164 | 640 kS/s | 5  | 5 MS/s  | 24 | 24 MS/s |
| 110 | 100 kS/s |     |          | 6  | 6 MS/s  | 30 | 30 MS/s |
|     |          |     |          | 8  | 8 MS/s  | 48 | 48 MS/s |

IDs below 100 are MS/s. IDs `1NN` are mostly `NN * 10 kS/s`, but 103, 106, 113 and 164 are exceptions
(32, 64, 128, 640 kS/s), so use a table, not the formula.

USB throughput limits (bulk): the data rate is `rate * channels` bytes/s. Reliable: up to **30 MS/s with one
channel**, up to **15 MS/s with two channels**. 48 MS/s always overruns; 24 and 30 MS/s overrun with two
channels. On overrun the FIFO silently drops data: the stream has gaps, there is no error indication.

### 4.3 Calibration output frequency (`0xE6`)

Square wave on the probe compensation pin (about 0..2 V), generated by timer 2 (`f = 2 MHz / n`), so only
integer dividers of 2 MHz are exact. Range 32 Hz .. 100 kHz, encoded in one byte:

| Byte      | Frequency                                         |
|-----------|---------------------------------------------------|
| 0         | 100 Hz (sigrok compatibility)                     |
| 1..100    | byte * 1 kHz                                      |
| 101, 102  | invalid                                           |
| 103       | 32 Hz (lowest possible)                           |
| 104..200  | (byte - 100) * 10 Hz, i.e. 40 Hz .. 1000 Hz       |
| 201..255  | (byte - 200) * 100 Hz, i.e. 100 Hz .. 5500 Hz     |

OpenHantek encoding: `f < 1000`: `100 + round(f/10)` (and 110 is sent as 0); `f <= 5500` and not a multiple
of 1000: `200 + round(f/100)`; otherwise `round(f/1000)`. It offers the steps
32, 40, 50, 60, 80, 100, 120, 160, 200, 250, 300, 400, 440, 500, 600, 660, 800 Hz,
1, 1.2, 1.6, 2, 2.5, 3, 4, 5, 6, 8, 10, 12, 16, 20, 25, 30, 40, 50, 60, 80, 100 kHz.

The signal is toggled in an interrupt routine and jitters by a few microseconds. It freezes when the kernel
autosuspends the idle USB port, so keep the device open while the output is needed. (Optional HW mod: PE2/T2OUT delivers a jitter-free pulse at 2f,
see `HANTEK6022_Frequency_Generator_Modification.pdf`; no protocol impact.)

## 5. Acquisition

### 5.1 Stream format

Bulk IN on `0x86` returns raw unsigned 8 bit ADC values, no header, no framing:

- 1 channel: `CH1 CH1 CH1 ...`
- 2 channels: `CH1 CH2 CH1 CH2 ...` (interleaved, a transfer always starts with CH1 after a start command)

Encoding is offset binary: `0x80` = 0 V, larger = more positive. `0x00` and `0xFF` mean the input clipped.
"CH2 only" does not exist on the wire: request 2 channels and ignore CH1.

### 5.2 One acquisition cycle (what OpenHantek does)

```
send changed settings (E0, E1, E2, E4, E5, E6)   # each of them stops sampling
send E3 [01]                                      # reset FIFO, start GPIF
bulk read N bytes from 0x86                       # one big transfer
(next cycle; E3 [00] only when the user stops or the program exits)
```

- `0xE3 01` resets the FIFOs, so every block starts with fresh data and is internally gapless (below the
  throughput limit), but consecutive blocks are **not** contiguous in time.
- The first samples after a start are garbage/unsettled (ADC start-up). OpenHantek requests at least 1024 and
  typically 2048+ extra samples and drops them from the start of the block.
- What follows the first 2048 bytes (four packets) of a block is not contiguous with them: measured on a
  DSO-6022BE with a PDM signal, the samples jump there in about three blocks of four, after the fifth packet in
  up to one of ten (more at 30 MS/s), seldom after the sixth, at 24 and 30 MS/s with one channel and at 15 MS/s
  with two alike. It is counted in bytes, not samples: OpenHantek's 2528 dropped samples are past it with two
  channels (5056 bytes), not with one (2528 bytes). Dropping 4096 bytes is enough. The jumps later in a block,
  at packet boundaries too, are the occasional bulk gaps of section 2.
- The jump is of the host coming late to the endpoint, not only of the read being sent after the start: with a
  read already waiting when `E3 01` goes out it is in about one block of four or five instead of nine of ten,
  after 2048 or 2560 bytes, seldom 3072, at most 3584. The host controller (xHCI) seems to come back to an IN
  endpoint that said NAK only after up to a microframe, longer than the 68 µs four packets take at 30 MB/s.
  How many transfers wait, or how big, makes no difference to it. To have a read wait before the start, stop
  the device first and read away what is left: after `E3 00` the FIFO holds 2048 bytes, four full packets, and a
  read sent while it samples gets the old run and ends short at the start.
- The ADC shows no settling on a PDM signal at 200 mV/div: the first sample of a block is as good as any.
- The gaps later in a block are not rare with one big transfer: in about half of 24 KB blocks at 24 or 30 MS/s
  with one channel, three of four 44 KB blocks at 15 MS/s with two; 5 to 8 per 100 KB. Many small transfers
  in the queue at once all but end them: 64 of 2 KB or 4 KB give 0.01 to 0.12 per 100 KB, 16 KB ones 1.5, 64 KB
  ones 3 to 5.5. One transfer read after another still has a gap between them. With nusb on Linux the same:
  one big transfer 1.8 to 5.7 per 100 KB, 64 transfers of 2 KB sent right after `E3 01` none in 900 blocks.
  Sent after the start they leave the jumps of the first 4096 bytes as with one transfer, and no later ones.
- Block size: with `net = 20000 * oversampling` wanted samples per channel the host requests
  `gross = ((net + 1024) / 1024 + 2) * 1024` samples (integer division) times the channel count in bytes,
  i.e. a multiple of 1024 so that the transfer ends on a full USB packet, and drops the first `gross - net`.
  Example: 20000 samples, no oversampling, 2 channels: 22528 samples = 45056 bytes, 2528 samples dropped.
- Bulk timeout used: `500 ms * bytes / 512`. Large blocks are read in a single libusb transfer (up to several MB),
  which proved more robust than many small ones.
- Continuous streaming without restart also works (keep several async bulk transfers queued, as the python
  `read_async` does); needed for gapless recording, not used by the OpenHantek GUI.

### 5.3 Timebase, oversampling

The firmware has no rate below 20 kS/s. Slow effective rates are produced on the host by averaging
`oversampling` consecutive raw samples, which also improves the resolution (up to more than 11 effective bits).
The ADC has no filter before it: the slower it is run, the more of the signal is above half its rate and
shows as something slower, in the averaged samples too. Any rate that is the effective one by a whole number
makes it as well; rusty6022 runs the ADC at 30 MS/s, or 15 MS/s with two channels, where the samples are made
of all of them (`Sampling::oversampled`), or at a slower one that is chosen, and by this table where one is
taken of them.
OpenHantek table (effective rate, rate ID, oversampling):

| Effective | ID  | Avg | Effective | ID | Avg | Effective | ID | Avg |
|-----------|-----|-----|-----------|----|-----|-----------|----|-----|
| 100 S/s   | 102 | 200 | 10 kS/s   | 1  | 100 | 1 MS/s    | 10 | 10  |
| 200 S/s   | 104 | 200 | 20 kS/s   | 2  | 100 | 2 MS/s    | 10 | 5   |
| 500 S/s   | 110 | 200 | 50 kS/s   | 5  | 100 | 5 MS/s    | 10 | 2   |
| 1 kS/s    | 120 | 200 | 100 kS/s  | 10 | 100 | 10 MS/s   | 10 | 1   |
| 2 kS/s    | 140 | 200 | 200 kS/s  | 10 | 50  | 12 MS/s   | 12 | 1   |
| 5 kS/s    | 1   | 200 | 500 kS/s  | 10 | 20  | 15 MS/s   | 15 | 1   |
|           |     |     |           |    |     | 24, 30, 48 MS/s | 24, 30, 48 | 1 |

The timebase picks the highest effective rate with `rate * screen_time <= 10000` (half of the 20000 sample
block, so the software trigger has a full screen of slack) that is below the channel-count limit of 4.2.

Roll mode / very slow rates (effective rate < 10 kS/s): the block would take seconds, so the host reads it
in chunks of `512 * 78 = 39936` bytes (timeout 5 s each) and updates the display after each chunk; the net block
is `40 * 256 = 10240` samples in roll mode. In this regime OpenHantek always sets 2 channels.

### 5.4 Raw value to voltage

For channel `ch` and gain step `g` (0..7):

```
adc     = mean of `oversampling` raw bytes                  (float)
offset  = EEPROM offset for (g, ch), default 128.0          (section 6)
gaincal = EEPROM gain for (g, ch), default 1.0              (section 6)
volts   = (adc - offset) / steps_per_volt[g] * gaincal * probe_attenuation
```

`steps_per_volt` (nominal, already including the known front end gain errors):

| Gain step (V/div) | 20 mV | 50 mV | 100 mV | 200 mV | 500 mV | 1 V   | 2 V   | 5 V   |
|-------------------|-------|-------|--------|--------|--------|-------|-------|-------|
| HW gain byte      | 10    | 10    | 10     | 5      | 2      | 1     | 1     | 1     |
| ADC steps per V   | 250   | 250   | 250    | 126.25 | 49.50  | 24.75 | 24.75 | 24.75 |

(Ideal values would be 256 / 10 V * gain = 25.6, 51.2, 128, 256; the python library uses those together with
default gain factors 1.01, 1.01, 0.99, 1.0, which is the same thing.)

OpenHantek additionally applies an optional per-user correction from an ini file after the offset step:
`(adc - offset - user_offset) * user_gain`. Inverting a channel is a sign flip on the host.

### 5.5 Software trigger (host side, for reference)

Search the 20000 sample block for a level crossing in the window that leaves `pre = position * screen_samples`
samples before and `screen_samples - pre` after it; accept a crossing only if the mean of the `n` samples before
is on the far side of the level and the mean of the `n` samples after is on the near side
(`n = 1, 20 or 400` = "smooth" setting, noise rejection). Then display `screen_samples` around the hit.
Modes: AUTO (free run if nothing found), NORMAL (keep last triggered trace), SINGLE (stop after first hit),
ROLL. The following opposite and same-direction crossings give pulse width / duty cycle.

## 6. Calibration EEPROM

24LC02B, 256 bytes, accessed with request `0xA2`, `wValue` = byte address, `wIndex` = 0.
Read: `bmRequestType 0xC0`, firmware returns the data in 64 byte EP0 packets. Write: `0x40`; OpenHantek writes
in three transfers of 32, 16 and 32 bytes (keep single writes <= 64 bytes).

**Never write addresses 0..7**: they hold the FX2 boot descriptor (`c0 b4 04 22 60 00 00 00` on a 6022BE =
boot VID/PID). Destroying them changes how the device enumerates.

Calibration block: 80 bytes at address 8. Every 16 byte group is ordered
`CH1@20mV, CH2@20mV, CH1@50mV, CH2@50mV, ... , CH1@5V, CH2@5V` (index = `2 * gain_step + channel`).

| EEPROM addr | Block offset | Content                                                  | Written by                 |
|-------------|--------------|----------------------------------------------------------|----------------------------|
| 8..23       | 0..15        | offset, low speed (effective rate < 30 MS/s)             | factory                    |
| 24..39      | 16..31       | offset, high speed (>= 30 MS/s)                          | factory                    |
| 40..55      | 32..47       | gain                                                     | calibration tool (0xFF new)|
| 56..71      | 48..63       | offset fine part, low speed                              | calibration tool (0xFF new)|
| 72..87      | 64..79       | offset fine part, high speed                             | calibration tool (0xFF new)|

Decoding (bytes `0x00` and `0xFF` mean "not set"):

- Offset: the ADC value that corresponds to 0 V, nominal `0x80`. `offset = raw + (fine - 0x80) / 250.0`.
- Gain: `factor = 1.0 + (byte - 0x80) / 500.0` (range 0.75 .. 1.25), unset = 1.0.

Encoding for writing: offset valid only for `96 < offset < 140`: `raw = round(offset)`,
`fine = round(0x80 + 250 * (offset - raw))`, else both 0; gain valid for 0.75..1.25:
`round(0x80 + 500 * (gain - 1))`, else 0.

Difference between the two reference implementations when the fine byte is unset (factory state):
OpenHantek then ignores the raw offset too and uses 128.0; the python library uses the factory raw byte alone.
Using the raw byte alone is the more useful behaviour for a new implementation.

Measured on a DSO-6022BE (2026-12-07): the mean byte of a level that does not change is the same at every
rate from 100 kS/s to 24 MS/s and 1.07 higher at 30 MS/s, at all four gains. The high speed offsets are of
the rate of the ADC, whatever is made of its samples. The factory values of that device were 132 (low) and
130 (high) for channel 1 at every scale: two lower where the ADC is one higher, so its levels at 30 MS/s
read three steps more than below. A pin driven low read 0.03 V with the low speed offsets. rusty6022 can find
the zeros itself, the same way as the procedure below, and keeps them on the host (`calibration::Zeros`).

Since only 4 hardware gains exist, the three x10 steps (20/50/100 mV) and the three x1 steps (1/2/5 V) normally
carry the same values.

Offset calibration procedure (OpenHantek "calibrate offset"): inputs shorted to GND, for each gain step measure
the mean ADC value at a slow and at a fast rate, store it as the new offset. Sanity check used: reject if
peak-to-peak noise is more than 10 steps or the deviation more than 20 steps.

## 7. Recommended host sequence

1. Enumerate; match the VID/PID table of section 2.
2. If boot-loader ID or `bcdDevice` < required version: upload the hex (section 3), wait for re-enumeration.
3. Open, (Linux: detach kernel driver), claim interface 0 (alt setting 0 is the default).
4. Read serial number string; read 80 bytes of calibration from EEPROM address 8.
5. Send gain CH1/CH2, channel count, sample rate, coupling (only meaningful with the mod), cal frequency.
6. Loop: send changed settings, `E3 01`, bulk read block, drop the leading samples, convert, trigger, display.
7. On exit: `E3 00`, release interface, close.

Handle `NO_DEVICE` at any point (unplug); after a replug the device is back in boot loader state and needs the
firmware again. Do the bulk reads in a dedicated thread; a large pending bulk read can be cancelled when a
setting changes (OpenHantek restarts the block on gain, rate, coupling or channel count changes).

Rust notes: `rusb` (libusb binding) or `nusb` (pure Rust) cover everything used here (control, bulk,
string descriptors, hotplug/enumeration), but only `nusb` has transfers that wait in a queue, which the
reads need (section 5.2); the hex files can be embedded with `include_str!` and parsed with
the `ihex` crate or about 30 lines of code.

## 8. AC/DC coupling hardware modification

The stock 6022 is DC coupled only. Without the mod, "AC" can only be emulated on the host by subtracting the
mean, which does not help when a DC component drives the input into clipping. The mod
(`docs/HANTEK6022_AC_Modification.pdf`) copies the SainSmart DDS120 input circuit.

### 8.1 Circuit (per channel)

- Cut the trace between the BNC centre pin and R17 (CH1) / R27 (CH2) and bridge the cut with a
  **100 nF** capacitor: AC coupling with a corner frequency of about 1.6 Hz (the input impedance is about 1 MOhm).
  10 nF gives 16 Hz and visibly tilts a 1 kHz square wave.
- Parallel to the capacitor: a PhotoMOS relay **AQY210EH** (output pins 3/4) in series with a **1 kOhm**
  resistor that limits the discharge current. Relay on = capacitor shorted = DC coupling.
- Relay LED (pins 1/2) is driven from an FX2 port E pin through **220 Ohm** to ground: pin high = LED on = DC.
- 6022BE: the pins are on the unpopulated header JP2 next to the FX2 (PE0..PE5).
  CH1 = **PE3** (FX2 pin 89), CH2 = **PE0** (FX2 pin 86). Same assignment as the DDS120.
- 6022BL has no JP2: use R41 (**PE1**) for CH1 and R40 (**PE0**) for CH2. The BL firmware drives PE1 and PE3
  together for CH1, so either wiring works (firmware >= 0x0208).

### 8.2 Protocol

Request `0xE5`, 1 data byte, one nibble per channel, bit set = DC:

| Byte   | CH1 | CH2 |
|--------|-----|-----|
| `0x11` | DC  | DC  |
| `0x01` | DC  | AC  |
| `0x10` | AC  | DC  |
| `0x00` | AC  | AC  |

- Bit 0 controls CH1 (BE: PE3; BL: PE1+PE3), bit 4 controls CH2 (PE0). Both channels are always set by one
  command, so the host must remember the state of the other channel.
- The firmware starts with the port pins high (`IOE = 0x09` on BE, `0x0B` on BL), i.e. **DC**, so a modified
  scope behaves like an unmodified one until told otherwise.
- Supported since firmware 0x0204. Like every vendor command it stops the acquisition.
- On an unmodified scope the command only toggles unconnected pins and is harmless.

### 8.3 Host side

- The mod **cannot be detected** by software. OpenHantek has a persistent per-device user option
  ("Scope has hardware modification for AC coupling", key `hasACmodification`) that enables the AC/DC choice
  in the channel settings; without it the coupling is forced to DC.
- After switching, discard the running block and start a new one. Switching to AC takes several time constants
  (tau = 0.1 s) to settle when the signal has a DC component.
- Calibration (offsets, gains) is unaffected by the coupling.
- In AC mode the +-5 V clipping limit applies to the AC part only; the DC part is then across the capacitor and
  the open PhotoMOS, so their voltage ratings limit the allowed DC offset.

## 9. Firmware internals worth knowing

- Sample clocking: `0xE2` loads a 32 byte GPIF waveform plus an `IFCONFIG` value (30 or 48 MHz interface clock)
  per rate; the rates are integer dividers of 30 or 48 MHz, hence the odd list.
- `0xE4` sets the FIFO to 8 bit (1 channel, port B = CH1) or 16 bit (2 channels, port B + port D) mode; that is
  where the interleaving comes from.
- Gain select pins: 6022BE port C bits 2..4 (CH1) and 5..7 (CH2); 6022BL port A bits 1..3 and 4..6. Cal-out:
  PA7 (BE) / PC2 (BL). LEDs: PC0 (red), PC1 (green).
- The original Hantek firmware uses the same request codes `0xE0..0xE3` and `0xA2`, but channel count, stop
  (`E3 00`), alternate interfaces, coupling and the extended rate / cal-out lists exist only in the open
  firmware. Check `bcdDevice` rather than assuming them.
