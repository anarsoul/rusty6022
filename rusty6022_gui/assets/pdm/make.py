#!/usr/bin/env python3
"""The PDM of the virtual device, from a recording of the real one.

    cargo run -p rusty6022_lib --example record -- pdm.raw 3 30 0.2
    python3 make.py pdm.raw START SECS

The recording is of channel 1 at 30 MS/s and 200 mV/div. Writes, next to
this script, `bits.bin`, SECS of the bits from START, packed, the first in
the highest bit of a byte, and `edges.rs`, the clock, the levels and how
the edges go from a perfect step, to be included by `generator.rs`.

The clock is found from where the samples pass the middle of the levels;
each bit is the sample at its middle. The levels and the edges are a
least-squares fit of the samples to: the low level, the step to the high
one where the bit is 1, and for each rising and falling edge a table of
what is to be added to that, from 3 samples before the edge to 15 after,
in sixteenths of a sample. The samples are that to within less than half
a step RMS. Needs numpy.
"""

import os
import sys

import numpy as np

RATE = 30e6
# Of the scale the recording is made at, 200 mV/div, and of the device it was
# made with: steps for a volt, and the step of 0 V at 30 MS/s.
STEPS_PER_VOLT = 126.25
ZERO = 130.0
B = 16
LO, HI = -3, 15
W = (HI - LO) * B


def clock(x, mid):
    a, b = x[:-1], x[1:]
    i = np.nonzero((a < mid) != (b < mid))[0]
    edges = i + (mid - a[i]) / (b[i] - a[i])
    best = max(
        np.arange(7.49, 7.51, 0.00001),
        key=lambda t: abs(np.mean(np.exp(2j * np.pi * edges[:200000] / t))),
    )
    # The phase of 1 ms after 1 ms, for how the clock goes from the guess.
    n = 30000
    phases = np.unwrap(
        [
            np.angle(np.mean(np.exp(2j * np.pi * edges[(edges >= k * n) & (edges < (k + 1) * n)] / best)))
            for k in range(len(x) // n)
        ]
    )
    slope = np.polyfit((np.arange(len(phases)) + 0.5) * n, phases, 1)[0]
    period = best / (1 - slope * best / 2 / np.pi)
    phase = np.angle(np.mean(np.exp(2j * np.pi * edges / period))) / 2 / np.pi * period
    off = ((edges - phase) / period + 0.5) % 1 - 0.5
    print(f"a bit is {period:.6f} samples; edges off by {abs(off).max():.3f} of a bit at most")
    # So little is a lot for edges of a sample: the clock of the bits wanders
    # against that of the samples. Where the edges are of each 0.1 ms.
    n = 3000
    at = np.arange(len(x) // n)
    window = np.searchsorted(edges, at * n), np.searchsorted(edges, (at + 1) * n)
    turns = np.exp(2j * np.pi * off)
    sums = np.concatenate(([0], np.cumsum(turns)))
    wander = np.angle(sums[window[1]] - sums[window[0]]) / 2 / np.pi * period
    print(f"the clock wanders by {np.std(wander):.3f} samples RMS")
    return period, phase, ((at + 0.5) * n, wander)


def boundary(j, period, phase, wander):
    """Where bit j starts, in samples."""
    nominal = phase + j * period
    return nominal + np.interp(nominal, *wander)


def design(bits, period, phase, wander, n0, n1):
    t = np.arange(n0, n1, dtype=np.float64)
    k = np.floor((t - phase - np.interp(t, *wander)) / period).astype(int)
    rows = np.zeros((len(t), 2 + 2 * W))
    rows[:, 0] = 1
    rows[:, 1] = bits[k]
    for dj in range(-int(np.ceil(HI / period)) - 1, int(np.ceil(-LO / period)) + 2):
        j = k + dj
        tau = t - boundary(j, period, phase, wander)
        m = (tau >= LO) & (tau < HI) & (j >= 1) & (j < len(bits))
        r = np.nonzero(m)[0]
        jj = j[m]
        d = bits[jj].astype(int) - bits[jj - 1]
        at = ((tau[m] - LO) * B).astype(int)
        rows[r[d == 1], 2 + at[d == 1]] += 1
        rows[r[d == -1], 2 + W + at[d == -1]] += 1
    return rows


def main():
    path, start, secs = sys.argv[1], float(sys.argv[2]), float(sys.argv[3])
    x = np.fromfile(path, dtype=np.uint8).astype(np.float64)
    mid = (np.percentile(x, 5) + np.percentile(x, 95)) / 2
    period, phase, wander = clock(x, mid)
    count = int((len(x) - phase - 2 * period) // period)
    middles = boundary(np.arange(count) + 0.5, period, phase, wander)
    bits = (np.interp(middles, np.arange(len(x)), x) > mid).astype(np.int8)

    p = 2 + 2 * W
    normal = np.zeros((p, p))
    right = np.zeros(p)
    # A chunk of 20000 samples in every 30 is enough, and 30 times as quick.
    for n0 in range(1000, len(x) - 21000, 600000):
        rows = design(bits, period, phase, wander, n0, n0 + 20000)
        normal += rows.T @ rows
        right += rows.T @ x[n0 : n0 + 20000]
    fit = np.linalg.solve(normal + 1e-6 * np.eye(p), right)
    rows = design(bits, period, phase, wander, 1000, 1_001_000)
    print(f"the samples less the model: {np.std(x[1000:1_001_000] - rows @ fit):.3f} steps RMS")

    here = os.path.dirname(os.path.abspath(__file__))
    first = int(start * RATE / period)
    chosen = bits[first : first + int(secs * RATE / period) // 8 * 8]
    with open(os.path.join(here, "bits.bin"), "wb") as out:
        out.write(np.packbits(chosen.astype(np.uint8)).tobytes())

    low, step = fit[0], fit[1]

    def table(values):
        lines = []
        for i in range(0, len(values), 8):
            lines.append("    " + " ".join(f"{v:.4f}," for v in values[i : i + 8]))
        return "\n".join(lines)

    with open(os.path.join(here, "edges.rs"), "w") as out:
        out.write(
            f"""// Made by make.py from a recording: do not edit.

/// Samples at 30 MS/s of a bit.
pub const BIT_SAMPLES: f64 = {period:.6f};
/// The levels of 0 and 1, in volts at the input.
pub const LOW: f32 = {(low - ZERO) / STEPS_PER_VOLT:.5f};
pub const HIGH: f32 = {(low + step - ZERO) / STEPS_PER_VOLT:.5f};
/// Parts of a sample of the tables of the edges.
pub const EDGE_PARTS: usize = {B};
/// Samples before an edge where the tables start.
pub const EDGE_BEFORE: usize = {-LO};
/// What is to be added to a perfect step from 0 to 1 after a rising edge,
/// and taken from one from 1 to 0 after a falling one, as a part of the
/// step from the low level to the high one.
pub const RISING: [f32; {W}] = [
{table(fit[2 : 2 + W] / step)}
];
pub const FALLING: [f32; {W}] = [
{table(-fit[2 + W :] / step)}
];
"""
        )
    print(f"{len(chosen)} bits, {len(chosen) / 8 / 1024:.0f} KiB")


main()
