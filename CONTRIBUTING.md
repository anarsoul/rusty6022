# Contributing to Rusty6022

Reports and changes are welcome, as
[issues](https://github.com/anarsoul/rusty6022/issues) and pull requests on
GitHub. For anything larger than a fix, open an issue first and say what
you have in mind: it is cheaper to agree on it before it is written.

[AGENTS.md](AGENTS.md) tells how the code is laid out and what the device
does that is not obvious. It is written for agents, and is as true for
people: read it before a change. What is known of the protocol is in
[docs/hantek6022_protocol.md](docs/hantek6022_protocol.md).

## Reporting a problem

A report needs enough to see the problem without the device that had it:

- the version of the program and what `Device` shows of the device:
  `Copy info` there copies both. Without a window, `rusty6022 --version`;
- the system and its version;
- which device it is: 6022BE, 6022BL or DSO-2020, and whether it has the
  AC modification;
- what was done, what came of it and what was expected. A screenshot or
  the `PNG` and `CSV` of the capture, from `Export`, say more than a
  description;
- the log, written with `rusty6022 --log FILE`, with `RUST_LOG=debug` if
  the fault is in talking to the device;
- `error.log`, if the program ended or said that it wrote one. README
  tells where it is on each system.

Whether the same happens with `rusty6022 --virtual` is worth telling: it
says on which side of USB the problem is.

## Devices nobody tried

All of it was made and tried with one DSO-6022BE. The 6022BL and the
Voltcraft DSO-2020 get their firmware and should work; the AC coupling
needs a modified device. A report that one of them works, with the system
it was tried on, is as welcome as a report that it does not.

## Working on it

Rust 1.88 or newer is all it takes; there is no library of the system to
install.

    cargo run -p rusty6022_gui -- --virtual --run

`--virtual` has a virtual device in place of the scope, so most of the
program can be worked on without one. The tests need no device either.

Before a change is sent, all of these pass, without warnings; the CI runs
the same on every push, with the warnings of clippy as errors:

    cargo fmt --all
    cargo clippy --workspace --all-targets
    cargo test --workspace
    cargo build --release --workspace

## What a change brings with it

- A test, where what changed can be tried without a device. The worker
  has tests that capture from the virtual device.
- Whether it was tried on hardware, in the pull request: on which device
  and which system. What talks to the device can only be checked with
  one. A change that was not tried is not refused for it, but it has to
  be said.
- `README.md` kept true, when what the user sees changes.
- A line under `Unreleased` in `CHANGELOG.md`, in the same commit, when
  the user would notice the change.
- `AGENTS.md` kept true, when the layout changes or something new is
  learned of the device, and the protocol document for what is learned of
  the protocol.
- A reason for every new dependency, in the commit message.

## Code

- Comments tell why, and what the device does. What the code does is in
  the code.
- Facts about the device go next to the code that relies on them, and
  protocol knowledge into `rusty6022_lib`, not into the GUI.
- Nothing in the GUI blocks on USB: the worker thread alone has the
  device, and the window talks to it over channels.
- The GUI is ported from `hanteker_gui` of
  [hanteker](https://github.com/hkoosha/hanteker). What is the same there
  is best kept the same.
- Everything in the repository is in English.
- Text the user sees (tooltips, messages, the README) is plain technical
  English, as in a scope manual: standard terms, normal grammar, short
  sentences. [AGENTS.md](AGENTS.md#writing-user-facing-text) has the
  details.

## Commits

- One change, one commit, each building and passing its tests. A fix of
  an earlier commit of the same pull request is folded into it.
- The subject names the part first, where there is one: `GUI: ...`,
  `Lib: ...`; `git log` has examples.
- The body tells what was wrong or missing and why the change is the
  answer to it, not what the diff already shows.

## The firmware and the EEPROM

The firmware images in `rusty6022_lib/firmware` are those of
[Hantek6022API](https://github.com/Ho-Ro/Hantek6022API), byte for byte.
Changes to the firmware go there. A newer release of it is taken whole:
the images, `VERSION` in `firmware.rs` and the tag named in the README
change together.

Nothing in the program writes to the EEPROM of the device: it holds the
calibration and what the device is to the bus, and a wrong byte there is
hard to undo. A change that writes to it will be looked at very
carefully, and has to do so only when the user asked for exactly that.

## Changes made with an agent

Much of this project was written with coding agents, and changes made
with them are welcome. Others are to know of it, though:

- Say in the pull request that an agent or another AI tool was used,
  which one, and for what: the code, the tests, the text.
- A commit an agent wrote, or wrote with you, has a `Co-Authored-By`
  trailer that names it, as the commits of this project have.
- The same holds for a report: say so if an AI found the problem or wrote
  the text, and what of it you have seen yourself.

Who sends a change answers for it all the same: read it, understand it,
run it, and say what was tried and what was not.

## Licence

Rusty6022 is under GPL-3.0, see [LICENSE](LICENSE). What you send is
under the same, and you are to have the right to send it: say where code
comes from that is not your own, and under which licence.
