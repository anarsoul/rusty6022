//! Worker thread owning the USB device, so that the UI never blocks on USB.
//!
//! The device sends samples and nothing else. What makes a scope of that is
//! done here: one sample of those that make one of a slow rate, volts with
//! the calibration, the trigger.

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui;
use log::{debug, warn};
use rusty6022_lib::calibration::{GAINS, Zeros};
use rusty6022_lib::protocol::{self, Sampling, Scale};
use rusty6022_lib::{Calibration, Error, Hantek6022, Stage};

use crate::analysis::MathOp;
use crate::generator::{Generator, Signal};
use crate::settings::{Acquisition, TriggerMode, TriggerSlope};
use rusty6022_lib::decimate::{self, Decimated, Decimator};
use rusty6022_lib::trigger;

/// Samples of each channel in a block, as they are shown: two screens of the
/// most a screen has.
pub const BLOCK_SAMPLES: usize = 20_000;

/// How many events may wait for the window before those that are only good
/// while they are new are not sent any more: captures, that there is no
/// trigger.
///
/// The window takes the events when it is drawn, and a window that is not
/// seen is not drawn: minimised, on another desktop or behind others it
/// took none, dozens of captures a second built up, and it stood still
/// working through them all when it was turned to again.
const EVENTS_WAITING_MOST: usize = 4;

/// What to do while the window has enough to work through.
const WINDOW_BUSY_PAUSE: Duration = Duration::from_millis(2);

/// How soon the window is drawn after an event is sent to it. Not at once:
/// egui draws twice for each request to draw at once, the second time for
/// widgets that settle a frame late, and once for one that is to come
/// later. The second time had the window drawn for every capture twice,
/// and an event changes nothing that has to settle: what it shows is drawn
/// once, and what then needs another frame asks for it itself.
const REPAINT_DELAY: Duration = Duration::from_millis(1);

/// Rolling samples are shown about this often, and a read of them is to
/// take no longer.
const ROLL_READ_SECS: f64 = 0.04;

/// How long `Auto` looks for a trigger before it shows a capture without.
/// A block is shorter than the period of a slow signal: at 5 µs/div it is
/// 0.67 ms, and of a 1 kHz square wave every other one has no edge in it.
/// Shown at once, each such was a flat line off the triggered traces, seen
/// in graded retention as the colour of the rare.
const AUTO_WAIT: Duration = Duration::from_millis(100);

/// The most bytes of a read, as OpenHantek has it for those that roll.
/// What is read is made into samples before the next read, and the device
/// goes on meanwhile: the library has transfers out for 128 KB, 4 ms at
/// 30 MS/s, and what comes after they are full is lost. This is a good
/// millisecond of it then.
const READ_MOST: usize = protocol::PACKET_BYTES * 78;

/// So many blocks in a row that came short are an error. One may be of a
/// system that was busy; with each of them the window has nothing new to
/// show, and says it is running.
const SHORT_READS_MOST: u8 = 3;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AcquireMode {
    Stop,
    Run,
    Single,
}

/// What the trigger is found in.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum TriggerSource {
    /// The channel, 0 or 1.
    Channel(usize),
    /// The math trace, which the window makes of the traces, made here
    /// as well: of volts at the probes, so with what the probes divide by.
    Math { op: MathOp, probes: [f32; 2] },
}

#[derive(Clone, PartialEq, Debug)]
pub struct TriggerConfig {
    pub source: TriggerSource,
    pub slope: TriggerSlope,
    pub mode: TriggerMode,
    /// In volts at the input, or in the unit of the math trace.
    pub level: f32,
    /// How far beyond the level the signal has to have been to pass it, in
    /// the unit of the level.
    pub hysteresis: f32,
    /// Samples on the screen before the trigger point.
    pub before: f32,
    /// Samples on the screen.
    pub screen: f32,
}

/// What to capture and how.
#[derive(Clone, PartialEq, Debug)]
pub struct Config {
    pub scales: [Scale; 2],
    pub enabled: [bool; 2],
    /// DC coupling, for a device that can do anything else.
    pub dc: [bool; 2],
    pub sampling: Sampling,
    /// What a sample is made of where the device takes more than one for
    /// it, the order of the filter of Hi-res, and whether `Flat` is after
    /// it: see [`rusty6022_lib::decimate`].
    pub acquisition: Acquisition,
    pub order: u8,
    pub flat: bool,
    /// Send the samples as they come, the last screen of them, without a
    /// trigger.
    pub roll: bool,
    /// Of the calibration output, in Hz.
    pub cal_frequency: u32,
    pub trigger: TriggerConfig,
}

impl Config {
    /// How many channels the device samples. Channel 2 does not come alone.
    fn channels(&self) -> usize {
        if self.enabled[1] { 2 } else { 1 }
    }

    /// How much of a sine at `hz` the samples have: what the filter of
    /// Hi-res takes off of it, with `Flat` after it or not, or the mean of
    /// Peak detect. See [`decimate::response`].
    pub fn response(&self, hz: f64) -> f64 {
        decimate::response(
            self.acquisition,
            self.order,
            self.sampling.oversampling as usize,
            self.flat,
            hz / self.sampling.rate as f64,
        )
    }

    /// By how many dB the samples have less of a sine at `hz` than the
    /// signal.
    pub fn droop_db(&self, hz: f64) -> f64 {
        // Nothing taken off is 0, not -0, which it would be told as.
        -20.0 * self.response(hz).max(1e-12).log10() + 0.0
    }

    /// Whether a sine at `hz` is beyond the part of the rate the samples
    /// have it as it is in, to within [`decimate::FLAT_DB`].
    pub fn beyond_flat(&self, hz: f64) -> bool {
        let flat = decimate::flat_up_to(
            self.acquisition,
            self.order,
            self.sampling.oversampling as usize,
            self.flat,
        );
        hz / self.sampling.rate as f64 > flat
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Acquire {
    pub mode: AcquireMode,
    pub config: Config,
}

pub enum Command {
    /// Leave the device in order and end.
    Quit,
    Connect,
    /// To the device made in the program.
    ConnectVirtual,
    Disconnect,
    /// What the channels of the virtual device get.
    Signals([Signal; 2]),
    /// The zeros that were found, each with the serial number of its
    /// device: the worker has them before it connects, and no capture is
    /// made without those of the device.
    Zeros(Vec<(String, Zeros)>),
    /// Find the zeros of these channels, whose inputs are at 0 V: see
    /// [`Worker::calibrate_zero`].
    CalibrateZero([bool; 2]),
    /// Set the device up, and capture or stop. With the number of the
    /// request, counted by [`DeviceHandle::acquire`]: see
    /// [`Event::AcquireStopped`].
    Acquire(u64, Acquire),
}

/// What was captured, in volts at the inputs.
pub struct Frame {
    /// 1-based channel numbers, and the samples of each: all of the block,
    /// or the last screen of those that roll.
    pub channels: Vec<(usize, Vec<f32>)>,
    /// Peak detect: the least and the most of what the device sampled for
    /// each of the samples of a channel. Nothing otherwise.
    pub extremes: Vec<(usize, [Vec<f32>; 2])>,
    /// What it was captured with.
    pub config: Config,
    /// Where the trigger point is, in samples from the first: where the
    /// signal passed the level, or where it would be shown if it had.
    pub trigger_at: f32,
    /// Whether the signal passed the level.
    pub triggered: bool,
    /// Whether the samples of each channel reached an end of what the ADC
    /// can tell: the signal is beyond.
    pub clipped: [bool; 2],
    /// What the virtual device made the samples of. The signals are not
    /// of the config: a capture of the config may be of others still.
    pub signals: Option<[Signal; 2]>,
}

/// What a bug report needs to know of the device.
#[derive(Clone, PartialEq)]
pub struct Connected {
    pub name: String,
    /// As `bcdDevice` has it: `0x0210`.
    pub firmware: u16,
    /// Vendor and product, as it runs the firmware.
    pub usb_id: (u16, u16),
    /// What its zeros are kept by.
    pub serial: String,
}

impl Connected {
    /// The device made in the program.
    pub fn is_virtual(&self) -> bool {
        self.usb_id == (0, 0)
    }

    /// `firmware 0x0210, USB 04B5:6022`.
    pub fn details(&self) -> String {
        if self.is_virtual() {
            return "simulated device".to_owned();
        }
        format!(
            "firmware 0x{:04X}, USB {:04X}:{:04X}",
            self.firmware, self.usb_id.0, self.usb_id.1
        )
    }

    /// All of it in a line: `Hantek DSO-6022BE, firmware 0x0210, USB
    /// 04B5:6022`.
    pub fn describe(&self) -> String {
        format!("{}, {}", self.name, self.details())
    }
}

pub enum Event {
    Connected(Connected),
    /// What connecting is busy with.
    Connecting(&'static str),
    Disconnected,
    Frame(Frame),
    /// The zeros of the device with this serial number, after some were
    /// found: all it has.
    Zeroed(String, Zeros),
    /// Acquisition is running but there is no trigger.
    Waiting,
    /// Acquisition has ended: after a single capture, or because of an
    /// error. With the number of the request that was the last the worker
    /// had when it ended.
    ///
    /// Another request may have been on its way then, and the worker goes
    /// on with that one: the end of any but the last one sent is not for
    /// the window, which would take it for the end of what it asked for
    /// last. [`DeviceHandle::poll`] leaves those out.
    AcquireStopped(u64),
    Error(String),
}

pub struct DeviceHandle {
    tx: Sender<Command>,
    rx: Receiver<Event>,
    thread: Option<thread::JoinHandle<()>>,
    /// The thread has left the device in order and ended.
    done: Arc<AtomicBool>,
    /// Events sent and not taken yet: see [`EVENTS_WAITING_MOST`].
    waiting: Arc<AtomicUsize>,
    /// How many requests to acquire were sent: the number of the last.
    acquires: Cell<u64>,
}

/// What the thread leaves behind when it ends, however it ends: that it
/// did, and, if it was a panic, word of it for the window. Without, the
/// window went on saying it is connected and running, with nothing to
/// take what it sends.
struct Ending {
    tx: Sender<Event>,
    waiting: Arc<AtomicUsize>,
    done: Arc<AtomicBool>,
    ctx: egui::Context,
}

impl Drop for Ending {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Relaxed);
        if !thread::panicking() {
            return;
        }
        for event in [Event::Disconnected, Event::Error(failed())] {
            self.waiting.fetch_add(1, Ordering::Relaxed);
            let _ = self.tx.send(event);
        }
        self.ctx.request_repaint();
    }
}

/// What is told of a thread that ended with a panic. The panic itself is
/// in the log: see [`crate::report`].
pub fn failed() -> String {
    let log = match crate::report::log_path() {
        Some(path) => format!(" What happened is written in {}.", path.display()),
        None => String::new(),
    };
    format!(
        "The part of the program that has the device failed: the program is to be started \
         again.{log}"
    )
}

impl Drop for DeviceHandle {
    /// Waits until the device is left in order: not sampling.
    fn drop(&mut self) {
        let _ = self.tx.send(Command::Quit);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The name of the worker's thread: [`crate::report`] knows its panics by
/// it.
pub const THREAD: &str = "hantek-usb";

/// How long [`DeviceHandle::quitter`] waits for the device to be left in
/// order. Longer than the longest read.
const QUIT_TIMEOUT: Duration = Duration::from_secs(3);

impl DeviceHandle {
    pub fn spawn(ctx: egui::Context) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (event_tx, event_rx) = mpsc::channel();
        let done = Arc::new(AtomicBool::new(false));
        let waiting = Arc::new(AtomicUsize::new(0));
        let sent = waiting.clone();
        // Dropped after the worker, which leaves the device in order as
        // it is dropped.
        let ending = Ending {
            tx: event_tx.clone(),
            waiting: waiting.clone(),
            done: done.clone(),
            ctx: ctx.clone(),
        };
        let thread = thread::Builder::new()
            .name(THREAD.to_string())
            .spawn(move || {
                let _ending = ending;
                Worker::new(cmd_rx, event_tx, sent, ctx).run();
            })
            .expect("failed to spawn the device thread");
        Self {
            tx: cmd_tx,
            rx: event_rx,
            thread: Some(thread),
            done,
            waiting,
            acquires: Cell::new(0),
        }
    }

    /// Whether the thread is there to take what is sent. It is until the
    /// program ends, unless it failed.
    pub fn alive(&self) -> bool {
        !self.done.load(Ordering::Relaxed)
    }

    /// Asks to set the device up, and to capture or stop.
    pub fn acquire(&self, acquire: Acquire) {
        self.acquires.set(self.acquires.get() + 1);
        self.send(Command::Acquire(self.acquires.get(), acquire));
    }

    pub fn send(&self, command: Command) {
        if self.tx.send(command).is_err() {
            warn!("device thread is gone");
        }
    }

    /// Something to call from any thread when the program is to end and
    /// nothing else may get to it, as on a signal: it has the device left
    /// in order, and returns once that is done or has taken too long.
    pub fn quitter(&self) -> impl Fn() + Send + 'static + use<> {
        let tx = self.tx.clone();
        let done = self.done.clone();
        move || {
            let _ = tx.send(Command::Quit);
            let since = Instant::now();
            while !done.load(Ordering::Relaxed) && since.elapsed() < QUIT_TIMEOUT {
                thread::sleep(Duration::from_millis(10));
            }
        }
    }

    pub fn poll(&self) -> impl Iterator<Item = Event> + '_ {
        self.rx.try_iter().filter_map(|event| {
            self.waiting.fetch_sub(1, Ordering::Relaxed);
            match event {
                // Of a request the window made another after.
                Event::AcquireStopped(of) if of != self.acquires.get() => None,
                event => Some(event),
            }
        })
    }
}

/// What was made of the samples of a channel, in volts at its input.
#[derive(Default)]
struct Volts {
    samples: Vec<f32>,
    least: Vec<f32>,
    most: Vec<f32>,
    /// What the trigger is found in.
    trigger: Vec<f32>,
}

impl Volts {
    /// Adds what was made of some more samples.
    fn extend(
        &mut self,
        made: &Decimated,
        calibration: &Calibration,
        config: &Config,
        channel: usize,
    ) {
        let scale = config.scales[channel];
        let volts = |steps: &f32| calibration.volts(*steps, scale, channel, &config.sampling);
        self.samples.extend(made.samples.iter().map(volts));
        self.least.extend(made.least.iter().map(volts));
        self.most.extend(made.most.iter().map(volts));
        self.trigger.extend(made.filtered.iter().map(volts));
    }

    fn trigger(&self) -> &[f32] {
        if self.trigger.is_empty() {
            &self.samples
        } else {
            &self.trigger
        }
    }

    /// Keeps the last `count` of each.
    fn keep(&mut self, count: usize) {
        for values in [&mut self.samples, &mut self.least, &mut self.most] {
            let over = values.len().saturating_sub(count);
            values.drain(..over);
        }
        // Samples that roll have no trigger.
        self.trigger.clear();
    }
}

/// The samples of `channel` in what was read of `channels`.
fn of_channel(raw: &[u8], channels: usize, channel: usize) -> impl Iterator<Item = u8> + '_ {
    raw.iter().skip(channel).step_by(channels).copied()
}

/// How many bytes to read at a time of samples that are shown as they come:
/// whole packets.
fn roll_read_bytes(sampling: &Sampling, channels: usize) -> usize {
    let bytes = sampling.raw_rate() as f64 * channels as f64 * ROLL_READ_SECS;
    let packet = protocol::PACKET_BYTES;
    ((bytes / packet as f64).round() as usize * packet).clamp(packet, READ_MOST)
}

/// What the device was told. All of it stops the sampling when it is told.
#[derive(Default)]
struct Told {
    gains: [Option<u8>; 2],
    channels: Option<usize>,
    rate: Option<u8>,
    dc: Option<[bool; 2]>,
    cal_frequency: Option<u32>,
}

/// The samples as they are made of what is read, piece by piece: those of
/// a block, or those that are shown as they come. What the device gave is
/// not kept, there is too much of it: 30 MB for a block of a second.
struct Stream {
    /// What they are sampled with and made of: others do not go next to
    /// them.
    sampling: Sampling,
    channels: usize,
    /// Which of them are made into samples. One that was left out for a
    /// while has samples of before it, and none of the while.
    enabled: [bool; 2],
    acquisition: Acquisition,
    order: u8,
    flat: bool,
    /// Bytes still to drop: see [`protocol::SETTLE_BYTES`].
    settling: usize,
    /// Bytes read that are not a sample of every channel yet.
    rest: Vec<u8>,
    /// One for each channel, from one read to the next: there are no seams
    /// in what they make.
    decimators: Vec<Decimator>,
    /// What was made of each channel; of those that roll the last screen.
    volts: [Volts; 2],
    /// How many samples of each channel there were since the start.
    count: usize,
    /// Whether any of each channel clipped since this was asked last.
    clipped: [bool; 2],
    /// When those that roll were shown last.
    shown: Option<Instant>,
}

impl Stream {
    fn new(config: &Config) -> Self {
        let channels = config.channels();
        let ratio = config.sampling.oversampling as usize;
        Self {
            sampling: config.sampling,
            channels,
            enabled: config.enabled,
            acquisition: config.acquisition,
            order: config.order,
            flat: config.flat,
            settling: protocol::SETTLE_BYTES.div_ceil(channels) * channels,
            rest: Vec::new(),
            decimators: (0..channels)
                .map(|_| Decimator::new(config.acquisition, config.order, ratio, config.flat))
                .collect(),
            volts: Default::default(),
            count: 0,
            clipped: [false; 2],
            shown: None,
        }
    }

    /// How many bytes are to be read for `samples` of each channel.
    fn bytes_for(&self, samples: usize) -> usize {
        self.settling + self.decimators[0].raw_for(samples) * self.channels
    }

    /// Whether it is of what `config` asks for.
    fn fits(&self, config: &Config) -> bool {
        self.sampling == config.sampling
            && self.channels == config.channels()
            && self.enabled == config.enabled
            && self.acquisition == config.acquisition
            && self.order == config.order
            && self.flat == config.flat
    }

    /// Takes what was read. The filters begin with the first sample after
    /// those dropped: see [`protocol::SETTLE_BYTES`].
    fn push(&mut self, mut raw: &[u8], config: &Config, calibration: &Calibration) {
        let dropped = self.settling.min(raw.len());
        self.settling -= dropped;
        raw = &raw[dropped..];
        // Mostly there is no rest, and nothing is copied.
        let joined;
        let raw = if self.rest.is_empty() {
            raw
        } else {
            self.rest.extend_from_slice(raw);
            joined = std::mem::take(&mut self.rest);
            &joined[..]
        };

        let whole = raw.len() / self.channels * self.channels;
        let mut counted = false;
        for channel in 0..self.channels {
            // Channel 1 comes along with channel 2 alone.
            if !config.enabled[channel] {
                continue;
            }
            let mut made = Decimated::default();
            let decimator = &mut self.decimators[channel];
            decimator.push(of_channel(&raw[..whole], self.channels, channel), &mut made);
            self.clipped[channel] |= decimator.take_clipped();
            if !std::mem::replace(&mut counted, true) {
                self.count += made.samples.len();
            }
            self.volts[channel].extend(&made, calibration, config, channel);
        }
        self.rest = raw[whole..].to_vec();
    }

    /// Keeps the last screen of those that roll, and no more.
    fn keep_screen(&mut self, config: &Config) {
        let keep = config.trigger.screen.ceil() as usize + 1;
        for volts in &mut self.volts {
            volts.keep(keep);
        }
    }
}

/// The device the worker has: the one on USB, or the one made here.
enum Scope {
    Usb(Hantek6022),
    Virtual(Generator),
}

/// What both do, as the device does it.
macro_rules! either {
    ($scope:expr, $device:ident => $call:expr) => {
        match $scope {
            Scope::Usb($device) => $call,
            Scope::Virtual($device) => $call,
        }
    };
}

impl Scope {
    fn set_scale(&mut self, channel: usize, scale: Scale) -> Result<(), Error> {
        either!(self, device => device.set_scale(channel, scale))
    }

    fn set_channels(&mut self, channels: u8) -> Result<(), Error> {
        either!(self, device => device.set_channels(channels))
    }

    fn set_sample_rate(&mut self, id: u8) -> Result<(), Error> {
        either!(self, device => device.set_sample_rate(id))
    }

    fn set_coupling(&mut self, ch1_dc: bool, ch2_dc: bool) -> Result<(), Error> {
        either!(self, device => device.set_coupling(ch1_dc, ch2_dc))
    }

    fn set_cal_frequency(&mut self, hz: u32) -> Result<u32, Error> {
        either!(self, device => device.set_cal_frequency(hz))
    }

    fn start(&mut self) -> Result<(), Error> {
        either!(self, device => device.start())
    }

    fn stop(&mut self) -> Result<(), Error> {
        either!(self, device => device.stop())
    }

    fn read(&mut self, samples: &mut [u8], timeout: Duration) -> Result<usize, Error> {
        either!(self, device => device.read(samples, timeout))
    }

    fn calibration(&self) -> &Calibration {
        either!(self, device => device.calibration())
    }

    /// What its zeros are kept by.
    fn serial(&self) -> String {
        match self {
            Scope::Usb(device) => device.serial().to_owned(),
            Scope::Virtual(_) => VIRTUAL_SERIAL.to_owned(),
        }
    }
}

/// The serial number of the device made in the program.
pub const VIRTUAL_SERIAL: &str = "virtual";

/// How many samples of a channel a zero is the mean of.
const ZERO_SAMPLES: usize = 100_000;
/// An input is not at 0 V whose samples are further apart than this, in
/// steps, or whose mean is further from the middle, as OpenHantek has it.
const ZERO_NOISE_MOST: u8 = 10;
const ZERO_OFF_MOST: f64 = 20.0;
/// The rates the zeros are found at, as the device is told them: one
/// below 30 MS/s, where the ADC is the same at all of them, with both
/// channels, and 30 MS/s, where it is a step higher, with channel 1
/// alone: channel 2 is never sampled at it.
const ZERO_RATES: [(u8, usize); 2] = [(10, 2), (30, 1)];

/// Why no zeros were found.
enum ZeroError {
    Device(Error),
    /// The channel, from 0, whose input is not at 0 V.
    NotZero(usize),
}

impl From<Error> for ZeroError {
    fn from(error: Error) -> Self {
        Self::Device(error)
    }
}

struct Worker {
    rx: Receiver<Command>,
    tx: Sender<Event>,
    /// Events sent and not taken yet.
    waiting: Arc<AtomicUsize>,
    ctx: egui::Context,
    device: Option<Scope>,
    /// What the channels of the virtual device get, whether it is there or
    /// not.
    signals: [Signal; 2],
    /// The zeros that were found, by the serial number of their device.
    zeros: Vec<(String, Zeros)>,
    /// That of the device, with its zeros.
    calibration: Calibration,
    acquire: Option<Acquire>,
    /// The number of the request that is.
    serial: u64,
    told: Told,
    roll: Option<Stream>,
    /// Whether the device was told to sample.
    sampling: bool,
    /// What is read from the device.
    raw: Vec<u8>,
    /// Since when no trigger was found, if it is not found now.
    untriggered_since: Option<Instant>,
    /// How many blocks in a row came short.
    short_reads: u8,
}

impl Worker {
    fn new(
        rx: Receiver<Command>,
        tx: Sender<Event>,
        waiting: Arc<AtomicUsize>,
        ctx: egui::Context,
    ) -> Self {
        Self {
            rx,
            tx,
            waiting,
            ctx,
            device: None,
            signals: Default::default(),
            zeros: Vec::new(),
            calibration: Calibration::default(),
            acquire: None,
            serial: 0,
            told: Told::default(),
            roll: None,
            sampling: false,
            raw: Vec::new(),
            untriggered_since: None,
            short_reads: 0,
        }
    }

    fn emit(&self, event: Event) {
        self.waiting.fetch_add(1, Ordering::Relaxed);
        if self.tx.send(event).is_ok() {
            self.ctx.request_repaint_after(REPAINT_DELAY);
        }
    }

    /// For what is only good while it is new.
    fn emit_news(&self, event: Event) {
        if self.window_keeps_up() {
            self.emit(event);
        }
    }

    fn window_keeps_up(&self) -> bool {
        self.waiting.load(Ordering::Relaxed) < EVENTS_WAITING_MOST
    }

    fn acquiring(&self) -> bool {
        self.device.is_some()
            && self.acquire.as_ref().is_some_and(|acquire| {
                acquire.mode != AcquireMode::Stop && acquire.config.enabled.contains(&true)
            })
    }

    fn run(mut self) {
        loop {
            // While it captures the commands are taken between the reads.
            let command = if self.acquiring() {
                match self.rx.try_recv() {
                    Ok(command) => Some(command),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => break,
                }
            } else {
                match self.rx.recv() {
                    Ok(command) => Some(command),
                    Err(_) => break,
                }
            };
            match command {
                Some(Command::Quit) => break,
                Some(command) => self.handle(command),
                None => {
                    if let Err(error) = self.capture() {
                        self.fail(error);
                    }
                }
            }
        }
        // Dropping the device stops its sampling.
        self.device = None;
    }

    fn handle(&mut self, command: Command) {
        match command {
            Command::Quit => {}
            Command::Connect => self.connect(),
            Command::ConnectVirtual => self.connect_virtual(),
            Command::Signals(signals) => {
                let others = self.signals != signals;
                self.signals = signals;
                if let Some(Scope::Virtual(generator)) = &mut self.device
                    && others
                {
                    generator.set_signals(signals);
                    // The screen that rolls would have both: it is begun
                    // anew, as with another config.
                    self.roll = None;
                }
            }
            Command::Zeros(zeros) => {
                self.zeros = zeros;
                let before = self.calibration.clone();
                self.calibrate();
                // The volts of the screen that rolls are of the zeros
                // before: with those after next to them a level that
                // stays has a step. It is begun anew.
                if self.calibration != before {
                    self.roll = None;
                }
            }
            Command::CalibrateZero(channels) => match self.calibrate_zero(channels) {
                Ok(()) => {}
                Err(ZeroError::Device(error)) => self.fail(error),
                Err(ZeroError::NotZero(channel)) => {
                    self.emit(Event::Error(format!(
                        "The input of CH{} is not at 0 V: short it, the tip of the probe \
                         to its ground clip, and try again. No zero was changed.",
                        channel + 1
                    )));
                    // It goes on with what was asked for before.
                    if let Err(error) = self.set_up() {
                        self.fail(error);
                    }
                }
            },
            Command::Disconnect => {
                self.device = None;
                self.forget();
                self.emit(Event::Disconnected);
            }
            Command::Acquire(serial, acquire) => {
                self.serial = serial;
                self.acquire = Some(acquire);
                // In a row is of one capturing: not over a stop, or what
                // was asked for before.
                self.short_reads = 0;
                if let Err(error) = self.set_up() {
                    self.fail(error);
                }
            }
        }
    }

    /// The calibration of the device, with the zeros there are for it.
    fn calibrate(&mut self) {
        let Some(device) = &self.device else {
            return;
        };
        let serial = device.serial();
        let zeros = self.zeros.iter().find(|(of, _)| *of == serial);
        self.calibration = match zeros {
            Some((_, zeros)) => device.calibration().with_zeros(zeros),
            None => device.calibration().clone(),
        };
    }

    /// Finds the sample that 0 V makes, of `channels`, whose inputs are at
    /// 0 V: for each gain the mean of the samples at a rate below 30 MS/s
    /// and, of channel 1, at 30 MS/s. The EEPROM has the same and may be
    /// off by steps: 3 at 30 MS/s on a DSO-6022BE as the factory left it.
    /// All of them are found or none is changed.
    fn calibrate_zero(&mut self, channels: [bool; 2]) -> Result<(), ZeroError> {
        let Some(device) = &mut self.device else {
            return Ok(());
        };
        // Whatever it was told, it is told other things now.
        self.told = Told::default();
        self.roll = None;
        self.sampling = false;
        let mut found = Zeros::default();
        for (index, gain) in GAINS.into_iter().enumerate() {
            let Some(scale) = Scale::ALL.into_iter().find(|scale| scale.gain() == gain) else {
                continue;
            };
            for channel in 0..2 {
                device.set_scale(channel, scale)?;
            }
            for (speed, (rate, count)) in ZERO_RATES.into_iter().enumerate() {
                if !(0..count).any(|channel| channels[channel]) {
                    continue;
                }
                device.set_channels(count as u8)?;
                device.set_sample_rate(rate)?;
                let bytes = protocol::SETTLE_BYTES + ZERO_SAMPLES * count;
                let mut raw = vec![0; bytes.next_multiple_of(protocol::PACKET_BYTES)];
                device.start()?;
                let read = device.read(&mut raw, Duration::from_secs(2));
                device.stop()?;
                if read? < raw.len() {
                    return Err(Error::Timeout.into());
                }
                let raw = &raw[protocol::SETTLE_BYTES..];
                for channel in (0..count).filter(|channel| channels[*channel]) {
                    let (mut sum, mut least, mut most) = (0u64, u8::MAX, u8::MIN);
                    for sample in of_channel(raw, count, channel) {
                        sum += sample as u64;
                        least = least.min(sample);
                        most = most.max(sample);
                    }
                    let mean = sum as f64 / (raw.len() / count) as f64;
                    if most - least > ZERO_NOISE_MOST
                        || (mean - protocol::ZERO as f64).abs() > ZERO_OFF_MOST
                    {
                        return Err(ZeroError::NotZero(channel));
                    }
                    // To a hundredth of a step: the mean is no better.
                    found.steps[speed][index][channel] =
                        Some(((mean * 100.0).round() / 100.0) as f32);
                }
            }
        }
        let serial = device.serial();
        let zeros = match self.zeros.iter_mut().find(|(of, _)| *of == serial) {
            Some((_, zeros)) => {
                *zeros = found.or(zeros);
                zeros.clone()
            }
            None => {
                self.zeros.push((serial.clone(), found.clone()));
                found
            }
        };
        self.calibrate();
        self.emit(Event::Zeroed(serial, zeros));
        // On with what was asked for before.
        self.set_up()?;
        Ok(())
    }

    /// What is known of a device is not known of the next.
    fn forget(&mut self) {
        self.told = Told::default();
        self.roll = None;
        self.sampling = false;
        self.short_reads = 0;
    }

    fn connect(&mut self) {
        self.device = None;
        self.forget();
        let opened = Hantek6022::open(|stage| {
            self.emit(Event::Connecting(match stage {
                Stage::UploadingFirmware => "Uploading the firmware…",
                Stage::WaitingForDevice => "Waiting for the device to come back…",
            }))
        });
        match opened {
            Ok(device) => {
                debug!(
                    "{}, firmware {:04x}, serial {}",
                    device.model().name(),
                    device.firmware_version(),
                    device.serial()
                );
                let connected = Connected {
                    name: device.model().name().to_owned(),
                    firmware: device.firmware_version(),
                    usb_id: device.usb_id(),
                    serial: device.serial().to_owned(),
                };
                self.device = Some(Scope::Usb(device));
                self.calibrate();
                self.emit(Event::Connected(connected));
                // What was asked for before there was a device.
                if let Err(error) = self.set_up() {
                    self.fail(error);
                }
            }
            Err(error) => self.emit(Event::Error(error.to_string())),
        }
    }

    fn connect_virtual(&mut self) {
        self.device = Some(Scope::Virtual(Generator::new(self.signals)));
        self.forget();
        self.calibrate();
        self.emit(Event::Connected(Connected {
            name: "Virtual 6022".to_owned(),
            firmware: 0,
            usb_id: (0, 0),
            serial: VIRTUAL_SERIAL.to_owned(),
        }));
        if let Err(error) = self.set_up() {
            self.fail(error);
        }
    }

    fn fail(&mut self, error: Error) {
        warn!("{}", error);
        // Unplugged in the middle of a read the device may have given an
        // I/O error. That it takes no stop either tells for sure.
        let gone = error.is_device_gone()
            || self
                .device
                .as_mut()
                .and_then(|device| device.stop().err())
                .is_some_and(|stop| stop.is_device_gone());
        if gone {
            self.device = None;
            self.forget();
            self.emit(Event::Disconnected);
            self.emit(Event::Error("The device was unplugged.".to_owned()));
            return;
        }
        if let Some(acquire) = &mut self.acquire {
            acquire.mode = AcquireMode::Stop;
        }
        // Whatever it was told is not known to have arrived.
        self.forget();
        self.emit(Event::AcquireStopped(self.serial));
        self.emit(Event::Error(error.to_string()));
    }

    /// Tells the device what it has not been told yet of what is asked for,
    /// and stops its sampling if nothing is to be captured. Tells whether
    /// the device was told anything: that stops its sampling too.
    fn set_up(&mut self) -> Result<bool, Error> {
        let (Some(device), Some(acquire)) = (&mut self.device, &self.acquire) else {
            return Ok(false);
        };
        let config = &acquire.config;
        let mut told = false;
        for channel in 0..2 {
            let gain = config.scales[channel].gain();
            if self.told.gains[channel] != Some(gain) {
                device.set_scale(channel, config.scales[channel])?;
                self.told.gains[channel] = Some(gain);
                told = true;
            }
        }
        if self.told.channels != Some(config.channels()) {
            device.set_channels(config.channels() as u8)?;
            self.told.channels = Some(config.channels());
            told = true;
        }
        if self.told.rate != Some(config.sampling.id) {
            device.set_sample_rate(config.sampling.id)?;
            self.told.rate = Some(config.sampling.id);
            told = true;
        }
        if self.told.dc != Some(config.dc) {
            device.set_coupling(config.dc[0], config.dc[1])?;
            self.told.dc = Some(config.dc);
            told = true;
        }
        if self.told.cal_frequency != Some(config.cal_frequency) {
            device.set_cal_frequency(config.cal_frequency)?;
            self.told.cal_frequency = Some(config.cal_frequency);
            told = true;
        }
        if told {
            self.sampling = false;
        }
        if acquire.mode == AcquireMode::Stop {
            // Its LED tells whether it samples.
            if self.sampling {
                device.stop()?;
                self.sampling = false;
            }
            self.roll = None;
        }
        Ok(told)
    }

    /// After a single capture.
    fn stop(&mut self) -> Result<(), Error> {
        if let Some(acquire) = &mut self.acquire {
            acquire.mode = AcquireMode::Stop;
        }
        self.set_up()?;
        self.emit(Event::AcquireStopped(self.serial));
        Ok(())
    }

    /// The signals the samples are made of, if they are made.
    fn made_of(&self) -> Option<[Signal; 2]> {
        matches!(self.device, Some(Scope::Virtual(_))).then_some(self.signals)
    }

    fn capture(&mut self) -> Result<(), Error> {
        let Some(acquire) = self.acquire.clone() else {
            return Ok(());
        };
        if acquire.config.roll {
            self.capture_roll(&acquire)
        } else {
            self.roll = None;
            self.capture_block(&acquire)
        }
    }

    /// A block of samples that has no gaps, with the trigger found in it.
    /// It is not next to the one before: the device starts anew for each.
    fn capture_block(&mut self, acquire: &Acquire) -> Result<(), Error> {
        let single = acquire.mode == AcquireMode::Single;
        // More captures than the window takes are of no use to anybody.
        if !single && !self.window_keeps_up() {
            thread::sleep(WINDOW_BUSY_PAUSE);
            return Ok(());
        }
        self.set_up()?;
        let signals = self.made_of();
        let Some(device) = &mut self.device else {
            return Ok(());
        };
        let config = &acquire.config;
        let channels = config.channels();
        // The filter of Hi-res drops its first samples, and the start of
        // what the device gives is dropped: more is read.
        let mut stream = Stream::new(config);
        let bytes = stream.bytes_for(BLOCK_SAMPLES);
        let per_second = config.sampling.raw_rate() as f64 * channels as f64;

        // Read in pieces, each made into samples before the next: see
        // `READ_MOST`. A piece gets the time it takes and some.
        device.start()?;
        self.sampling = true;
        self.raw.resize(READ_MOST, 0);
        let mut read = 0;
        while read < bytes {
            let piece = &mut self.raw[..READ_MOST.min(bytes - read)];
            let secs = piece.len() as f64 / per_second;
            let got = device.read(piece, Duration::from_secs_f64(2.0 * secs + 1.0))?;
            stream.push(&piece[..got], config, &self.calibration);
            read += got;
            if got < piece.len() {
                break;
            }
        }
        if read < bytes {
            warn!("{} bytes of {}", read, bytes);
            self.short_reads += 1;
            if self.short_reads >= SHORT_READS_MOST {
                self.short_reads = 0;
                return Err(Error::Timeout);
            }
            return Ok(());
        }
        self.short_reads = 0;
        let clipped = stream.clipped;
        let trigger_delay = stream.decimators[0].trigger_delay();
        let volts = stream.volts;

        let trigger = &config.trigger;
        let screen = (trigger.screen.ceil() as usize).min(BLOCK_SAMPLES);
        let before = (trigger.before.max(0.0).ceil() as usize).min(screen);
        // In the samples as the filter makes them, where there is one: in
        // those of the device a stream of bits passes any level all the
        // time. Where they are not the ones shown, the place found is put
        // right for those.
        let math;
        let source = match trigger.source {
            TriggerSource::Channel(channel) => volts[channel.min(1)].trigger(),
            TriggerSource::Math { op, probes } => {
                let [first, second] = &volts;
                math = first
                    .trigger()
                    .iter()
                    .zip(second.trigger())
                    .map(|(first, second)| op.apply(first * probes[0], second * probes[1]))
                    .collect::<Vec<_>>();
                &math
            }
        };
        let found = trigger::find(
            source,
            trigger.level,
            trigger.hysteresis,
            trigger.slope,
            before,
            screen - before,
        )
        .map(|at| at - trigger_delay);
        if found.is_some() {
            self.untriggered_since = None;
        } else if trigger.mode != TriggerMode::Auto {
            self.emit_news(Event::Waiting);
            return Ok(());
        } else if self
            .untriggered_since
            .get_or_insert_with(Instant::now)
            .elapsed()
            < AUTO_WAIT
        {
            return Ok(());
        }
        let [first, second] = volts;
        let mut frame = Frame {
            channels: Vec::new(),
            extremes: Vec::new(),
            config: config.clone(),
            // Without a trigger: the middle of the block.
            trigger_at: found.unwrap_or(((BLOCK_SAMPLES - screen) / 2) as f32 + trigger.before),
            triggered: found.is_some(),
            clipped,
            signals,
        };
        for (channel, volts) in [first, second].into_iter().enumerate() {
            if !config.enabled[channel] {
                continue;
            }
            frame.channels.push((channel + 1, volts.samples));
            if !volts.least.is_empty() {
                frame
                    .extremes
                    .push((channel + 1, [volts.least, volts.most]));
            }
        }
        if single {
            self.emit(Event::Frame(frame));
            self.stop()
        } else {
            self.emit_news(Event::Frame(frame));
            Ok(())
        }
    }

    /// The samples as they come, at rates at which a block takes seconds:
    /// what is sent is the last screen of them, after every read.
    fn capture_roll(&mut self, acquire: &Acquire) -> Result<(), Error> {
        let told = self.set_up()?;
        let signals = self.made_of();
        let Some(device) = &mut self.device else {
            return Ok(());
        };
        let config = &acquire.config;
        let channels = config.channels();
        let same = self.roll.as_ref().is_some_and(|roll| roll.fits(config));
        if told || !same || !self.sampling {
            device.start()?;
            self.sampling = true;
            self.roll = Some(Stream::new(config));
        }
        let Some(roll) = &mut self.roll else {
            return Ok(());
        };

        let bytes = roll_read_bytes(&config.sampling, channels);
        self.raw.resize(bytes, 0);
        let secs = bytes as f64 / (config.sampling.raw_rate() as f64 * channels as f64);
        let read = device.read(&mut self.raw, Duration::from_secs_f64(4.0 * secs + 1.0))?;
        roll.push(&self.raw[..read], config, &self.calibration);
        roll.keep_screen(config);
        // Not after every read: at the rates the device is read at there
        // are hundreds of them in a second. A single capture ends with the
        // read that has the last of its screen.
        let single = acquire.mode == AcquireMode::Single;
        let full = single && roll.count as f32 >= config.trigger.screen;
        let due = roll
            .shown
            .is_none_or(|shown| shown.elapsed().as_secs_f64() >= ROLL_READ_SECS);
        if roll.count == 0 || !(due || full) {
            return Ok(());
        }
        roll.shown = Some(Instant::now());
        let clipped = std::mem::take(&mut roll.clipped);

        let frame = Frame {
            channels: (0..channels)
                .filter(|channel| config.enabled[*channel])
                .map(|channel| (channel + 1, roll.volts[channel].samples.clone()))
                .collect(),
            extremes: (0..channels)
                .filter(|channel| {
                    config.enabled[*channel] && !roll.volts[*channel].least.is_empty()
                })
                .map(|channel| {
                    let volts = &roll.volts[channel];
                    (channel + 1, [volts.least.clone(), volts.most.clone()])
                })
                .collect(),
            config: config.clone(),
            trigger_at: 0.0,
            triggered: false,
            clipped,
            signals,
        };
        // A single capture is a screen of them.
        if full {
            self.emit(Event::Frame(frame));
            return self.stop();
        }
        self.emit_news(Event::Frame(frame));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis;
    use rusty6022_lib::protocol::SAMPLINGS;

    use crate::screen::MATH_CHANNEL;
    use crate::settings::{Settings, TimeScale};

    /// The events of a worker as the window gets them, for as long as
    /// `more` says there are more to wait for, or none came in time.
    fn events(handle: &DeviceHandle, mut more: impl FnMut(&[Event]) -> bool) -> Vec<Event> {
        let mut events = Vec::new();
        let until = Instant::now() + Duration::from_secs(5);
        while more(&events) && Instant::now() < until {
            events.extend(handle.poll());
            thread::sleep(Duration::from_millis(1));
        }
        events
    }

    fn frames(events: &[Event]) -> Vec<&Frame> {
        events
            .iter()
            .filter_map(|event| match event {
                Event::Frame(frame) => Some(frame),
                _ => None,
            })
            .collect()
    }

    fn stopped(events: &[Event]) -> usize {
        events
            .iter()
            .filter(|event| matches!(event, Event::AcquireStopped(_)))
            .count()
    }

    /// A worker with the virtual device, which gives a sine of 1 kHz from
    /// -0.5 to 0.5 V on both channels.
    fn virtual_scope() -> DeviceHandle {
        let handle = DeviceHandle::spawn(egui::Context::default());
        handle.send(Command::ConnectVirtual);
        handle
    }

    #[test]
    fn captures_with_the_trigger() {
        let handle = virtual_scope();
        let config = Settings::default().config();
        handle.acquire(Acquire {
            mode: AcquireMode::Run,
            config: config.clone(),
        });
        let events = events(&handle, |events| frames(events).is_empty());
        assert!(matches!(&events[0], Event::Connected(connected) if connected.is_virtual()));
        let frame = frames(&events)[0];
        assert!(frame.triggered);
        assert_eq!(frame.config, config);
        assert_eq!(frame.clipped, [false; 2]);
        let [(channel, volts)] = &frame.channels[..] else {
            panic!("one channel is on");
        };
        assert_eq!((*channel, volts.len()), (1, BLOCK_SAMPLES));
        // Rising through 0 V at the trigger point, with half a screen
        // before it; a quarter of a period on, 250 samples at 1 MS/s, at
        // the top.
        let at = frame.trigger_at;
        assert!((5000.0..15_000.0).contains(&at), "{at}");
        let at = at.round() as usize;
        assert!(volts[at].abs() < 0.02, "{}", volts[at]);
        assert!(volts[at - 250] < -0.45 && volts[at + 250] > 0.45);
    }

    #[test]
    fn triggers_on_the_math() {
        let handle = virtual_scope();
        // The sum of both channels, from -1 to 1 V, rising through 0.5 V:
        // each channel is at half of that then, not at the level.
        let mut settings = Settings {
            trigger_source: MATH_CHANNEL,
            trigger_level_div: 0.5,
            math: MathOp::Add,
            ..Settings::default()
        };
        settings.channels[1].enabled = true;
        let config = settings.config();
        assert!(matches!(config.trigger.source, TriggerSource::Math { .. }));
        handle.acquire(Acquire {
            mode: AcquireMode::Run,
            config,
        });
        let events = events(&handle, |events| frames(events).is_empty());
        let frame = frames(&events)[0];
        assert!(frame.triggered);
        assert_eq!(frame.channels.len(), 2);
        let at = frame.trigger_at.round() as usize;
        let per_period = frame.config.sampling.rate as usize / 1000;
        for (_, volts) in &frame.channels {
            assert!((volts[at] - 0.25).abs() < 0.02, "{}", volts[at]);
            assert!(volts[at + per_period / 6] > 0.45);
        }
    }

    #[test]
    fn single_ends() {
        let handle = virtual_scope();
        handle.acquire(Acquire {
            mode: AcquireMode::Single,
            config: Settings::default().config(),
        });
        let events = events(&handle, |events| stopped(events) == 0);
        assert_eq!(frames(&events).len(), 1);
        assert_eq!(stopped(&events), 1);
        // And nothing after it.
        thread::sleep(Duration::from_millis(100));
        assert_eq!(handle.poll().count(), 0);
    }

    #[test]
    fn panic_is_told() {
        let (tx, rx) = mpsc::channel();
        let done = Arc::new(AtomicBool::new(false));
        let waiting = Arc::new(AtomicUsize::new(0));
        let ending = Ending {
            tx,
            waiting: waiting.clone(),
            done: done.clone(),
            ctx: egui::Context::default(),
        };
        let thread = thread::spawn(move || {
            let _ending = ending;
            panic!("as the worker might");
        });
        assert!(thread.join().is_err());
        assert!(done.load(Ordering::Relaxed));
        assert_eq!(waiting.load(Ordering::Relaxed), 2);
        assert!(matches!(rx.try_recv(), Ok(Event::Disconnected)));
        assert!(matches!(rx.try_recv(), Ok(Event::Error(text)) if text == failed()));

        // One that ends as it is to says nothing.
        let handle = DeviceHandle::spawn(egui::Context::default());
        assert!(handle.alive());
        handle.send(Command::Quit);
        let since = Instant::now();
        while handle.alive() && since.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(1));
        }
        assert!(!handle.alive());
        assert_eq!(handle.poll().count(), 0);
    }

    #[test]
    fn run_while_single_is_under_way() {
        // 5 ms to the division: a block takes a tenth of a second, and
        // `Run` comes in the middle of it.
        let settings = Settings {
            time_scale: TimeScale::at_least(5e-3),
            ..Settings::default()
        };
        let config = settings.config();
        assert_eq!(config.sampling.rate, 200_000);
        let handle = virtual_scope();
        handle.acquire(Acquire {
            mode: AcquireMode::Single,
            config: config.clone(),
        });
        thread::sleep(Duration::from_millis(40));
        handle.acquire(Acquire {
            mode: AcquireMode::Run,
            config,
        });
        // The worker goes on capturing, and the window is not told that it
        // stopped: that was of the single capture, which it asked for no
        // more.
        let events = events(&handle, |events| frames(events).len() < 3);
        assert_eq!(frames(&events).len(), 3);
        assert_eq!(stopped(&events), 0);
    }

    /// The samples of channel 1 the worker makes of the PDM of the virtual
    /// device, as `settings` have it sampled, read in pieces: `count` of
    /// them, the first of the time `secs` after the bytes that are dropped.
    fn pdm_samples(settings: &Settings, sampling: Sampling, secs: f64, count: usize) -> Vec<f32> {
        use crate::generator::Waveform;
        let config = Config {
            sampling,
            ..settings.config()
        };
        let signal = Signal {
            waveform: Waveform::Pdm,
            ..Signal::default()
        };
        let mut generator = Generator::new([signal; 2]);
        generator.set_channels(config.channels() as u8).unwrap();
        generator.set_sample_rate(sampling.id).unwrap();
        for (channel, scale) in config.scales.into_iter().enumerate() {
            generator.set_scale(channel, scale).unwrap();
        }
        let mut stream = Stream::new(&config);
        let dropped = (stream.settling / stream.channels) as f64 / sampling.raw_rate() as f64;
        let mut raw = vec![0; stream.bytes_for(count)];
        // Pieces of a size that is no whole number of anything.
        for piece in raw.chunks_mut(READ_MOST - 13) {
            generator.fill(secs - dropped, piece);
            stream.push(piece, &config, generator.calibration());
        }
        assert_eq!(stream.volts[0].samples.len(), count);
        std::mem::take(&mut stream.volts[0].samples)
    }

    /// How far `a` and `b` are apart, RMS, in what they have of the sound:
    /// in the means of as many of them as are 50 µs, of samples at `rate`.
    fn rms_of_difference(a: &[f32], b: &[f32], rate: u32) -> f64 {
        let each = (rate / 20_000) as usize;
        let apart: Vec<f64> = a
            .chunks_exact(each)
            .zip(b.chunks_exact(each))
            .map(|(a, b)| a.iter().zip(b).map(|(a, b)| (a - b) as f64).sum::<f64>() / each as f64)
            .collect();
        (apart.iter().map(|apart| apart * apart).sum::<f64>() / apart.len() as f64).sqrt()
    }

    #[test]
    fn hi_res_noise_is_of_no_time_base() {
        // A stream of bits has its noise in the MHz. What of it is above
        // half the rate of the ADC is in the sound for good; how much of
        // it there is must not be of the time base.
        const SECS: f64 = 0.01;
        let mut settings = Settings {
            adc_rate: None,
            ..Settings::default()
        };
        settings.channels[0].scale = Scale::Mv200;
        let mut slow = Vec::new();
        for ms in [1.0, 2.0, 5.0, 10.0, 20.0, 50.0] {
            settings.time_scale = TimeScale::at_least(ms * 1e-3);
            settings.channels[1].enabled = false;
            settings.acquisition = Acquisition::HiRes;
            let sampling = settings.sampling();
            assert_eq!(sampling.raw_rate(), 30_000_000, "{ms} ms");
            let rate = sampling.rate;
            let count = (rate as f64 * SECS) as usize;
            // All of the same time of the signal, well into it.
            let secs = 0.1;
            let made = pdm_samples(&settings, sampling, secs, count);

            // The same at once: `Decimator` alone, of the bytes at 30 MS/s.
            let whole = {
                let mut all = settings.clone();
                all.time_scale = TimeScale::all().next().unwrap();
                let fastest = all.sampling();
                assert_eq!((fastest.raw_rate(), fastest.oversampling), (30_000_000, 1));
                let ratio = sampling.oversampling as usize;
                let decimator = Decimator::new(
                    Acquisition::HiRes,
                    settings.hi_res_order,
                    ratio,
                    settings.hi_res_flat,
                );
                let raw = pdm_samples(&all, fastest, secs, decimator.raw_for(count));
                // Back to the steps they were, to within a part of 10^5.
                let scale = settings.channels[0].scale;
                let calibration = crate::generator::calibration();
                let zero = calibration.offset(scale, 0, true);
                let steps = raw.iter().map(|volts| {
                    (volts * scale.steps_per_volt() * calibration.gain(scale, 0) + zero).round()
                        as u8
                });
                let mut out = Decimated::default();
                Decimator::new(
                    Acquisition::HiRes,
                    settings.hi_res_order,
                    ratio,
                    settings.hi_res_flat,
                )
                .push(steps, &mut out);
                out.samples
                    .iter()
                    .map(|steps| calibration.volts(*steps, scale, 0, &sampling))
                    .collect::<Vec<f32>>()
            };
            assert_eq!(made.len(), whole.len());
            assert!(rms_of_difference(&made, &whole, 20_000) < 1e-6, "{ms} ms");

            // With two channels the ADC is half as fast: next to nothing
            // of the bits is above half of that either.
            settings.channels[1].enabled = true;
            let both = settings.sampling();
            assert_eq!(both.raw_rate(), 15_000_000, "{ms} ms");
            let noise = rms_of_difference(&pdm_samples(&settings, both, secs, count), &made, rate);
            println!("{ms} ms/div, two channels: {noise} V");
            assert!(noise < 0.002, "{ms} ms, two channels: {noise}");

            // As it was, and as `Sample` still has the device sample: the
            // slower the time base, the slower the ADC.
            settings.channels[1].enabled = false;
            settings.acquisition = Acquisition::Sample;
            let table = settings.sampling();
            settings.acquisition = Acquisition::HiRes;
            let noise = rms_of_difference(&pdm_samples(&settings, table, secs, count), &made, rate);
            println!("{ms} ms/div: {} Sa/s, {noise} V", table.raw_rate());
            slow.push(noise);
        }
        // At 10 MS/s little, at 2 MS/s several times as much.
        assert!(slow[0] < 0.004 && slow[5] > 3.0 * slow[0], "{slow:?}");
    }

    #[test]
    fn level_is_of_no_rate() {
        // The zero of the device at 30 MS/s is another than below: what
        // is made of its samples has the one of the rate the ADC is run
        // at, not of the rate of the samples. A level that does not
        // change reads the same whatever both are. A step is 0.04 V here.
        use crate::generator::Waveform;
        let handle = virtual_scope();
        handle.send(Command::Signals(
            [Signal {
                waveform: Waveform::Sine,
                amplitude: 0.0,
                offset: 0.3,
                ..Signal::default()
            }; 2],
        ));
        let mut settings = Settings::default();
        let mut high_speed = 0;
        for both in [false, true] {
            settings.channels[1].enabled = both;
            for acquisition in Acquisition::ALL {
                settings.acquisition = acquisition;
                for adc_rate in [None, Some(24_000_000)] {
                    settings.adc_rate = adc_rate;
                    for secs in [100e-9, 20e-6, 1e-3, 20e-3] {
                        settings.time_scale = TimeScale::at_least(secs);
                        let config = settings.config();
                        high_speed += config.sampling.high_speed() as usize;
                        handle.acquire(Acquire {
                            mode: AcquireMode::Single,
                            config: config.clone(),
                        });
                        let events = events(&handle, |events| stopped(events) == 0);
                        let frame = frames(&events)[0];
                        assert_eq!(frame.config, config);
                        assert_eq!(frame.channels.len(), 1 + both as usize);
                        for (channel, volts) in &frame.channels {
                            let mean = volts.iter().sum::<f32>() / volts.len() as f32;
                            assert!(
                                (mean - 0.3).abs() < 0.01,
                                "CH{channel} {acquisition:?} {adc_rate:?} {secs} s: {mean} V"
                            );
                        }
                    }
                }
            }
        }
        // With one channel alone, and not where 24 MS/s was asked for.
        assert!(high_speed > 4);
    }

    /// A level that does not change, on both channels.
    fn level(volts: f64) -> Command {
        use crate::generator::Waveform;
        Command::Signals(
            [Signal {
                waveform: Waveform::Sine,
                amplitude: 0.0,
                offset: volts,
                ..Signal::default()
            }; 2],
        )
    }

    #[test]
    fn frames_tell_their_signals() {
        // What waits for a capture of the signals as they are now knows
        // it by them: a frame that has them is of them alone, a block and
        // the samples that roll alike.
        let (Command::Signals(low), Command::Signals(high)) = (level(0.1), level(0.3)) else {
            unreachable!()
        };
        let handle = virtual_scope();
        let mut settings = Settings::default();
        for secs in [1e-3, 0.1] {
            settings.time_scale = TimeScale::at_least(secs);
            let config = settings.config();
            assert_eq!(config.roll, secs >= 0.1);
            handle.send(Command::Signals(low));
            handle.acquire(Acquire {
                mode: AcquireMode::Run,
                config,
            });
            let before = events(&handle, |events| {
                !frames(events)
                    .iter()
                    .any(|frame| frame.signals == Some(low))
            });
            assert!(!frames(&before).is_empty());
            handle.send(Command::Signals(high));
            let after = events(&handle, |events| {
                !frames(events)
                    .iter()
                    .any(|frame| frame.signals == Some(high))
            });
            for frame in frames(&after) {
                let is = if frame.signals == Some(high) {
                    0.3
                } else {
                    0.1
                };
                let (_, volts) = &frame.channels[0];
                let off = volts
                    .iter()
                    .map(|volts| (volts - is).abs())
                    .fold(0.0, f32::max);
                assert!(off < 0.05, "{secs} s/div, {is} V: {off} V off");
            }
            assert!(
                frames(&after)
                    .iter()
                    .any(|frame| frame.signals == Some(high))
            );
        }
    }

    #[test]
    fn same_signals_keep_the_roll() {
        // The window sends the signals it has once it is connected, those
        // the worker has already too: the samples that roll go on then,
        // and each frame has as many as the one before or more.
        let Command::Signals(low) = level(0.1) else {
            unreachable!()
        };
        let handle = virtual_scope();
        let settings = Settings {
            time_scale: TimeScale::at_least(0.1),
            ..Settings::default()
        };
        handle.send(Command::Signals(low));
        handle.acquire(Acquire {
            mode: AcquireMode::Run,
            config: settings.config(),
        });
        let mut all = events(&handle, |events| frames(events).len() < 5);
        handle.send(Command::Signals(low));
        all.extend(events(&handle, |events| frames(events).len() < 5));
        let counts: Vec<usize> = frames(&all)
            .iter()
            .map(|frame| frame.channels[0].1.len())
            .collect();
        assert!(counts.len() >= 10, "{counts:?}");
        assert!(counts.is_sorted(), "{counts:?}");
    }

    #[test]
    fn other_channels_begin_the_roll_anew() {
        // With channel 2 on the device samples both, channel 1 shown or
        // not. Left out for a while and shown again, channel 1 is not to
        // have its samples of before next to the new ones: both are of
        // the same time, and as many.
        let handle = virtual_scope();
        let mut settings = Settings {
            time_scale: TimeScale::at_least(0.1),
            ..Settings::default()
        };
        settings.channels[1].enabled = true;
        let both = settings.config();
        let mut before = 0;
        for ch1 in [true, false, true] {
            settings.channels[0].enabled = ch1;
            let config = settings.config();
            handle.acquire(Acquire {
                mode: AcquireMode::Run,
                config: config.clone(),
            });
            let of_it = |events: &[Event]| {
                frames(events)
                    .into_iter()
                    .filter(|frame| frame.config == config)
                    .map(|frame| {
                        let counts: Vec<usize> = frame
                            .channels
                            .iter()
                            .map(|(_, volts)| volts.len())
                            .collect();
                        counts
                    })
                    .collect::<Vec<_>>()
            };
            let events = events(&handle, |events| of_it(events).len() < 3);
            let counts = of_it(&events);
            assert_eq!(counts.len(), 3, "CH1 {ch1}");
            for counts in &counts {
                assert_eq!(counts.len(), 1 + ch1 as usize);
                assert_eq!(counts[0], counts[counts.len() - 1], "CH1 {ch1}: {counts:?}");
            }
            // Anew: fewer than there were at last.
            assert!(before == 0 || counts[0][0] < before, "CH1 {ch1}");
            before = counts[2][0];
        }
        assert_eq!(both, settings.config());
    }

    #[test]
    fn other_zeros_begin_the_roll_anew() {
        // A level that stays, and zeros 10 steps off told while it rolls:
        // 0.4 V. No frame has samples of both.
        let handle = virtual_scope();
        let settings = Settings {
            time_scale: TimeScale::at_least(0.1),
            ..Settings::default()
        };
        handle.send(level(0.3));
        handle.acquire(Acquire {
            mode: AcquireMode::Run,
            config: settings.config(),
        });
        let mut all = events(&handle, |events| frames(events).len() < 3);
        let zeros = Zeros {
            steps: [[[Some(138.0); 2]; 4]; 2],
        };
        handle.send(Command::Zeros(vec![(VIRTUAL_SERIAL.to_owned(), zeros)]));
        all.extend(events(&handle, |events| frames(events).len() < 5));
        let means: Vec<f32> = frames(&all)
            .iter()
            .map(|frame| {
                let (_, volts) = &frame.channels[0];
                let least = volts.iter().copied().fold(f32::MAX, f32::min);
                let most = volts.iter().copied().fold(f32::MIN, f32::max);
                assert!(most - least < 0.1, "{least} V to {most} V");
                (least + most) / 2.0
            })
            .collect();
        assert!(means.len() >= 8, "{means:?}");
        assert!((means[0] - 0.3).abs() < 0.05, "{means:?}");
        assert!((means[means.len() - 1] - 0.3).abs() > 0.3, "{means:?}");
    }

    #[test]
    fn droop_of_each() {
        // 1 MS/s, of 24 at 24 MS/s.
        let mut settings = Settings::default();
        let rate = settings.sampling().rate as f64;
        let config = settings.config();
        assert!(config.flat);
        // Flat up to a quarter of the rate, and not at 0.3 of it, where
        // the filter of order 3 takes off about 4 dB and Flat gives some.
        assert!(config.droop_db(0.25 * rate).abs() < decimate::FLAT_DB);
        assert!(!config.beyond_flat(0.25 * rate));
        assert!(config.beyond_flat(0.3 * rate));
        let droop = config.droop_db(0.3 * rate);
        assert!(droop > decimate::FLAT_DB && droop < 2.0, "{droop}");
        // Without it: 1.7 dB at a fifth of the rate, beyond the flat part
        // already at a tenth.
        settings.hi_res_flat = false;
        let config = settings.config();
        assert!((config.droop_db(0.2 * rate) - 1.74).abs() < 0.01);
        assert!(config.beyond_flat(0.1 * rate));
        assert!(!config.beyond_flat(0.02 * rate));
        // Sample takes nothing off.
        settings.acquisition = Acquisition::Sample;
        let config = settings.config();
        assert_eq!(config.droop_db(0.4 * rate), 0.0);
        assert!(config.droop_db(0.4 * rate).is_sign_positive());
        assert!(!config.beyond_flat(0.49 * rate));
        // Peak detect: its mean, Flat or not.
        settings.acquisition = Acquisition::PeakDetect;
        settings.hi_res_flat = true;
        let config = settings.config();
        assert!(config.beyond_flat(0.1 * rate));
        assert!((config.droop_db(0.2 * rate) - 0.58).abs() < 0.01);
    }

    #[test]
    fn hi_res_is_flat_to_a_quarter() {
        // A sine of 2 V at 0.02 to 0.3 of the rate, 1 MS/s, of 24 of the
        // device each: what Hi-res reads of it, flat and not.
        use crate::generator::Waveform;
        let handle = virtual_scope();
        let mut settings = Settings::default();
        settings.channels[0].scale = Scale::Mv500;
        let sampling = settings.sampling();
        assert_eq!((sampling.rate, sampling.oversampling), (1_000_000, 24));
        let db = |ratio: f64| 20.0 * ratio.log10();
        for frequency in [0.02, 0.1, 0.2, 0.25, 0.3] {
            let signal = Signal {
                waveform: Waveform::Sine,
                frequency: frequency * sampling.rate as f64,
                amplitude: 4.0,
                ..Signal::default()
            };
            handle.send(Command::Signals([signal; 2]));
            for flat in [false, true] {
                settings.hi_res_flat = flat;
                handle.acquire(Acquire {
                    mode: AcquireMode::Single,
                    config: settings.config(),
                });
                let events = events(&handle, |events| stopped(events) == 0);
                let frame = frames(&events)[0];
                assert_eq!(frame.signals, Some([signal; 2]));
                let (_, volts) = &frame.channels[0];
                // Whole periods at every frequency: 100 samples are.
                let volts = &volts[..volts.len() / 100 * 100];
                let (mut re, mut im) = (0.0, 0.0);
                for (idx, volts) in volts.iter().enumerate() {
                    let (sin, cos) = (std::f64::consts::TAU * frequency * idx as f64).sin_cos();
                    re += *volts as f64 * cos;
                    im += *volts as f64 * sin;
                }
                let read = re.hypot(im) / volts.len() as f64;
                let told = decimate::response(Acquisition::HiRes, 3, 24, flat, frequency);
                assert!(
                    (db(read) - db(told)).abs() < 0.05,
                    "{frequency} {flat}: {read} V, {told}"
                );
                if flat && frequency <= 0.25 {
                    assert!(db(read).abs() < 0.1, "{frequency}: {read} V");
                }
            }
        }
    }

    #[test]
    fn thd_of_harmonics_near_the_limit() {
        // A sine at a tenth of the rate with its second and third, the
        // third at 0.3 of the rate, where Hi-res takes 4 dB off without
        // Flat: THD as it was set, with Flat and without, each harmonic
        // set right by what is taken off of it.
        use crate::generator::Waveform;
        let handle = virtual_scope();
        let mut settings = Settings::default();
        settings.channels[0].scale = Scale::Mv500;
        let rate = settings.sampling().rate as f64;
        let signal = Signal {
            waveform: Waveform::Sine,
            frequency: 0.1 * rate,
            amplitude: 4.0,
            thd: 2.0,
            ..Signal::default()
        };
        handle.send(Command::Signals([signal; 2]));
        for flat in [false, true] {
            settings.hi_res_flat = flat;
            let config = settings.config();
            handle.acquire(Acquire {
                mode: AcquireMode::Single,
                config: config.clone(),
            });
            let events = events(&handle, |events| stopped(events) == 0);
            let (_, volts) = &frames(&events)[0].channels[0];
            let found =
                analysis::distortion_within(volts, 10.0, |part| config.response(part * rate), None)
                    .unwrap();
            assert!((found.thd - 0.02).abs() < 0.0006, "{flat}: {found:?}");
            // The fifth and those after it are at half the rate or above.
            assert!(found.left_out >= 6, "{found:?}");
            // Not set right, the third reads less: by 3.5 dB more than
            // the fundamental without Flat.
            let as_read = analysis::distortion_within(volts, 10.0, |_| 1.0, None).unwrap();
            if !flat {
                assert!(as_read.thd < 0.018, "{as_read:?}");
            }
        }
    }

    #[test]
    fn thd_n_is_of_the_noise_in_its_band() {
        // A sine of 1 kHz with noise of eight steps, each sample of the
        // ADC with its own, and no filter: at 1 MS/s and at 50 kS/s the
        // samples have all of it, from nothing to half their rate. THD+N
        // is of the band it tells, less only the little below a period
        // of the samples.
        let handle = virtual_scope();
        let mut settings = Settings {
            acquisition: Acquisition::Sample,
            ..Settings::default()
        };
        settings.channels[0].scale = Scale::Mv500;
        let signal = Signal {
            amplitude: 2.0,
            noise: 8.0,
            ..Signal::default()
        };
        handle.send(Command::Signals([signal; 2]));
        for secs in [1e-3, 20e-3] {
            settings.time_scale = TimeScale::at_least(secs);
            let rate = settings.sampling().rate as f64;
            let config = settings.config();
            handle.acquire(Acquire {
                mode: AcquireMode::Single,
                config: config.clone(),
            });
            let events = events(&handle, |events| stopped(events) == 0);
            let (_, volts) = &frames(&events)[0].channels[0];
            let found = analysis::distortion_within(volts, rate / 1000.0, |_| 1.0, None).unwrap();
            let (low, high) = found.band;
            assert_eq!(high, 0.5);
            assert!((low - 1.0 / volts.len() as f64).abs() < 1e-12, "{found:?}");
            // The noise and the steps, for each Hz of the band as much:
            // in volts, of the sine of 1 V.
            let step = 1.0 / config.scales[0].steps_per_volt() as f64;
            let noise = (8.0f64.powi(2) + 1.0 / 12.0) * step * step;
            let within = noise * (high - low) / 0.5;
            let thd_n = (within / 0.5).sqrt();
            assert!(
                (found.thd_n.unwrap() / thd_n - 1.0).abs() < 0.05,
                "{secs}: {found:?} {thd_n}"
            );
        }
    }

    #[test]
    fn thd_n_up_to_a_limit_is_of_no_time_base() {
        // The same sine and noise through Hi-res, the ADC at 24 MS/s: up
        // to half the rate THD+N is of 500 kHz at 1 MS/s and of 50 kHz at
        // 100 kS/s, three times the noise. Up to 20 kHz it is the same
        // at both, of the noise the ADC has in 20 kHz of its 12 MHz.
        let handle = virtual_scope();
        let mut settings = Settings::default();
        settings.channels[0].scale = Scale::Mv500;
        let signal = Signal {
            amplitude: 2.0,
            noise: 8.0,
            ..Signal::default()
        };
        handle.send(Command::Signals([signal; 2]));
        let step = 1.0 / settings.config().scales[0].steps_per_volt() as f64;
        let noise = (8.0f64.powi(2) + 1.0 / 12.0) * step * step;
        let mut whole = Vec::new();
        for secs in [1e-3, 10e-3] {
            settings.time_scale = TimeScale::at_least(secs);
            let sampling = settings.sampling();
            let rate = sampling.rate as f64;
            let config = settings.config();
            handle.acquire(Acquire {
                mode: AcquireMode::Single,
                config: config.clone(),
            });
            let events = events(&handle, |events| stopped(events) == 0);
            let (_, volts) = &frames(&events)[0].channels[0];
            let of = |limit: Option<f64>| {
                analysis::distortion_within(
                    volts,
                    rate / 1000.0,
                    |part| config.response(part * rate),
                    limit.map(|hz| hz / rate),
                )
                .unwrap()
            };
            let found = of(Some(20e3));
            let (low, high) = found.band;
            assert!((high * rate - 20e3).abs() < 1e-6, "{found:?}");
            let within = noise * (high - low) * rate / (sampling.raw_rate() as f64 / 2.0);
            let thd_n = (within / 0.5).sqrt();
            // Of some eighty frequencies at 1 MS/s: the noise is known
            // no better.
            assert!(
                (found.thd_n.unwrap() / thd_n - 1.0).abs() < 0.15,
                "{secs}: {found:?} {thd_n}"
            );
            whole.push(of(None).thd_n.unwrap());
        }
        assert!(whole[0] > 2.5 * whole[1], "{whole:?}");
    }

    /// The mean of channel 1 of a single capture, in volts.
    fn mean_of_capture(handle: &DeviceHandle, settings: &Settings) -> f32 {
        handle.acquire(Acquire {
            mode: AcquireMode::Single,
            config: settings.config(),
        });
        let events = events(handle, |events| stopped(events) == 0);
        let (_, volts) = &frames(&events)[0].channels[0];
        volts.iter().sum::<f32>() / volts.len() as f32
    }

    fn zeroed(handle: &DeviceHandle) -> Result<(String, Zeros), String> {
        let done = |event: &Event| matches!(event, Event::Zeroed(..) | Event::Error(_));
        let events = events(handle, |events| !events.iter().any(done));
        match events.into_iter().find(done) {
            Some(Event::Zeroed(serial, zeros)) => Ok((serial, zeros)),
            Some(Event::Error(error)) => Err(error),
            _ => panic!("neither zeros nor an error"),
        }
    }

    #[test]
    fn zeros_are_found() {
        let handle = virtual_scope();
        // With 20 mV at the inputs: what is found is that much off what
        // the device has, at every gain.
        handle.send(level(0.02));
        handle.send(Command::CalibrateZero([true, true]));
        let (serial, zeros) = zeroed(&handle).unwrap();
        assert_eq!(serial, VIRTUAL_SERIAL);
        let calibration = crate::generator::calibration();
        for (index, gain) in GAINS.into_iter().enumerate() {
            let scale = Scale::ALL
                .into_iter()
                .find(|scale| scale.gain() == gain)
                .unwrap();
            for (speed, channel) in [(0, 0), (0, 1), (1, 0)] {
                let found = zeros.steps[speed][index][channel].unwrap();
                let is = calibration.offset(scale, channel, speed == 1)
                    + 0.02 * scale.steps_per_volt() / calibration.gain(scale, channel);
                assert!(
                    (found - is).abs() < 0.15,
                    "x{gain} {speed} {channel}: {found}, {is}"
                );
            }
            // Channel 2 is never sampled at 30 MS/s.
            assert_eq!(zeros.steps[1][index][1], None);
        }

        // A level reads 20 mV less for it, whatever the ADC is run at.
        handle.send(level(0.32));
        // Hi-res at 30 MS/s, which has offsets of its own.
        let mut settings = Settings {
            adc_rate: None,
            ..Settings::default()
        };
        for acquisition in [Acquisition::Sample, Acquisition::HiRes] {
            settings.acquisition = acquisition;
            assert_eq!(
                settings.sampling().high_speed(),
                acquisition == Acquisition::HiRes
            );
            let mean = mean_of_capture(&handle, &settings);
            assert!((mean - 0.3).abs() < 0.01, "{acquisition:?}: {mean} V");
        }

        // An input that is not at 0 V is refused, and nothing changes: not
        // those of a channel that was not asked for either.
        handle.send(Command::Signals(Default::default()));
        handle.send(Command::CalibrateZero([true, false]));
        let error = zeroed(&handle).unwrap_err();
        assert!(error.contains("CH1 is not at 0 V"), "{error}");
        handle.send(level(0.32));
        let mean = mean_of_capture(&handle, &settings);
        assert!((mean - 0.3).abs() < 0.01, "after a refusal: {mean} V");

        // Channel 1 alone, at 0 V now: channel 2 keeps what it had.
        handle.send(level(0.0));
        handle.send(Command::CalibrateZero([true, false]));
        let (_, again) = zeroed(&handle).unwrap();
        assert_eq!(again.steps[0][3][1], zeros.steps[0][3][1]);
        assert!((again.steps[1][3][0].unwrap() - 129.0).abs() < 0.15);

        // Without them the device is as its calibration has it.
        handle.send(Command::Zeros(vec![(VIRTUAL_SERIAL.to_owned(), zeros)]));
        handle.send(level(0.32));
        let mean = mean_of_capture(&handle, &settings);
        assert!((mean - 0.3).abs() < 0.01, "told: {mean} V");
        handle.send(Command::Zeros(vec![("another".to_owned(), again)]));
        let mean = mean_of_capture(&handle, &settings);
        assert!((mean - 0.32).abs() < 0.01, "of another device: {mean} V");
    }

    #[test]
    fn roll_reads() {
        // 20 kS/s of one channel: two packets in 51 ms.
        assert_eq!(roll_read_bytes(&SAMPLINGS[0], 1), 1024);
        assert_eq!(roll_read_bytes(&SAMPLINGS[0], 2), 1536);
        // 1 MS/s of two channels: no more than OpenHantek reads.
        assert_eq!(roll_read_bytes(&SAMPLINGS[6], 2), READ_MOST);
    }

    #[test]
    fn rolls() {
        let mut settings = Settings::default();
        settings.channels[1].enabled = true;
        settings.acquisition = Acquisition::PeakDetect;
        let mut config = settings.config();
        // Too few to the sample for the filter: none are dropped.
        config.sampling = Sampling {
            rate: 100,
            id: 102,
            oversampling: 2,
        };
        config.trigger.screen = 5.0;
        let calibration = crate::generator::calibration();
        let mut roll = Stream::new(&config);
        assert!(roll.fits(&config));
        roll.settling = 4;

        // Four bytes dropped, then a sample of each channel, one more of
        // the first and a byte.
        let raw = [9, 9, 9, 9, 128, 128, 128, 128, 255, 128, 128];
        roll.push(&raw, &config, &calibration);
        assert_eq!(std::mem::take(&mut roll.clipped), [true, false]);
        assert_eq!(roll.count, 1);
        assert_eq!(roll.volts[0].samples, [0.0]);
        assert_eq!(roll.volts[1].samples, [0.0]);
        assert_eq!(roll.rest, [128]);

        // The rest of the second sample, in pieces: clipped was channel 1,
        // in the read before.
        roll.push(&[128], &config, &calibration);
        roll.push(&[128, 128], &config, &calibration);
        assert_eq!(roll.clipped, [false, false]);
        assert_eq!(roll.count, 2);
        assert!(roll.volts[0].samples[1] > 2.0);
        assert_eq!(roll.volts[0].least[1], 0.0);
        assert!(roll.volts[0].most[1] > 5.0);
        assert_eq!(roll.volts[1].samples, [0.0, 0.0]);
        assert!(roll.rest.is_empty());

        // No more than a screen is kept.
        let raw = [128; 4 * 20];
        roll.push(&raw, &config, &calibration);
        roll.keep_screen(&config);
        assert_eq!(roll.count, 22);
        for volts in &roll.volts {
            assert_eq!(volts.samples.len(), 6);
            assert_eq!(volts.least.len(), 6);
            assert_eq!(volts.most.len(), 6);
        }

        // Made of something else, it is another.
        config.acquisition = Acquisition::Sample;
        assert!(!roll.fits(&config));
    }
}
