# A stream of bits on the scope

What the [README](../README.md) tells of `Acquire`, `Retain`, `Smooth`
and the spectrum, on one signal that is hard for a scope of 30 MS/s.

## In time

PDM of a sound at 4 Mbit/s: a bit is 250 ns, and at its fastest, 0101, a
square of 2 MHz. With `Sample` and `Retain` of a second, without `Graded`
and with it: at 1 µs per division the bits show, the last capture over those
before; at 2 ms per division `Sample` keeps a bit here and there, a band
from the zeros to the ones in which the sound shows only where there are
more of the one or the other.

| | Retain | Retain, Graded |
| --- | --- | --- |
| 1 µs/div | ![The bits](../rusty6022_gui/screenshots/pdm-bits.png) | ![The bits, graded](../rusty6022_gui/screenshots/pdm-bits-graded.png) |
| 2 ms/div | ![A band of bits](../rusty6022_gui/screenshots/pdm-band.png) | ![A band of bits, graded](../rusty6022_gui/screenshots/pdm-band-graded.png) |

The bits are not square: that is aliasing. The odd harmonics of the square
go through the input up to about 20 MHz, and those above 15 MHz, half of
30 MS/s, show as something slower. The sin(x)/x curve of `Smooth` takes the
samples for a signal with nothing above half the rate, and rings: the
wiggles before an edge and on top of a bit are gone without it. The
overshoot after an edge is not: it is in the samples, of the input of the
scope, not of the signal. A scope of 70 MHz shows the same bits square,
through the same probe at 10x, compensated on the calibration output of
this one. A bit is seven or eight samples; an edge falls between two of them
and slopes over one. `Freq` is of the rising edges, which come and go with
the sound, not of the bits.

A probe at 1x lets through only about 6 MHz, too slow for the edges to
overshoot. The same bits at 500 ns/div, `Smooth` off, `Retain` of a second,
graded; `Hi-res`, with `ADC` at `Max`, 30 MS/s, takes a sample for each,
as `Sample` does:

![The same PDM through a probe at 1x](../rusty6022_gui/screenshots/pdm-bits-1x.png)

`Hi-res` with a filter of order 3, at 2 ms per division, makes the sound of
the same bits, a sample of 48 of the device at 24 MS/s:

![The same PDM with Hi-res: the sound](../rusty6022_gui/screenshots/pdm-hires.png)

## Its spectrum

At 1 µs/div, `Sample`, 30 MS/s, 2048 points, the mean of 16 captures,
`Hann`:

![The spectrum of a stream of bits](../rusty6022_gui/screenshots/spectrum.png)

- Arches, with dips between them at 4, 8 and 12 MHz: bits at random, each
  250 ns long, have nothing at the multiples of their rate. Each arch is
  lower than the one before, as of any stream of square bits.
- Lines in the dips: there would be none if the rising and falling edges
  were alike. They are not: `Rise` and `Fall` tell them apart.
- The line at 14 MHz is that at 16 MHz, above half the rate, 15 MHz, folded
  down to 30 − 16. The input lets it through, and nothing keeps it from the
  samples.
- The first arch falls 30 dB from its top towards 0 Hz: the modulator of
  PDM puts the noise of having only two levels in the MHz, as far above the
  sound as it can. The sound is at the very left, in the first steps of
  14.6 kHz: `Hi-res` at 2 ms/div shows it, as above.
- The peak told is the top of that arch, the most of noise: its frequency
  changes from one capture to the next.
