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
use rusty6022_lib::protocol::{self, Sampling, Scale};
use rusty6022_lib::{Calibration, Error, Hantek6022, Stage};

use crate::analysis::MathOp;
use crate::generator::{Generator, Signal};
use crate::settings::{Acquisition, TriggerMode, TriggerSlope};
use rusty6022_lib::decimate::{Decimated, Decimator};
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

/// A read of rolling samples is to take about this long: the screen moves
/// on so often.
const ROLL_READ_SECS: f64 = 0.04;

/// How long `Auto` looks for a trigger before it shows a capture without.
/// A block is shorter than the period of a slow signal: at 5 µs/div it is
/// 0.67 ms, and of a 1 kHz square wave every other one has no edge in it.
/// Shown at once, each such was a flat line off the triggered traces, seen
/// in graded retention as the colour of the rare.
const AUTO_WAIT: Duration = Duration::from_millis(100);

/// The most bytes of such a read, as OpenHantek has it.
const ROLL_READ_MOST: usize = protocol::PACKET_BYTES * 78;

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
    /// it, and the order of the filter of Hi-res: see [`rusty6022_lib::decimate`].
    pub acquisition: Acquisition,
    pub order: u8,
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
}

/// What a bug report needs to know of the device.
#[derive(Clone, PartialEq)]
pub struct Connected {
    pub name: String,
    /// As `bcdDevice` has it: `0x0210`.
    pub firmware: u16,
    /// Vendor and product, as it runs the firmware.
    pub usb_id: (u16, u16),
}

impl Connected {
    /// The device made in the program.
    pub fn is_virtual(&self) -> bool {
        self.usb_id == (0, 0)
    }

    /// `firmware 0x0210, USB 04B5:6022`.
    pub fn details(&self) -> String {
        if self.is_virtual() {
            return "made in the program".to_owned();
        }
        format!(
            "firmware 0x{:04X}, USB {:04X}:{:04X}",
            self.firmware, self.usb_id.0, self.usb_id.1
        )
    }
}

pub enum Event {
    Connected(Connected),
    /// What connecting is busy with.
    Connecting(&'static str),
    Disconnected,
    Frame(Frame),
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
    ((bytes / packet as f64).round() as usize * packet).clamp(packet, ROLL_READ_MOST)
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

/// The samples that are shown as they come.
struct Roll {
    /// What they are sampled with and made of: others do not go next to
    /// them.
    sampling: Sampling,
    channels: usize,
    acquisition: Acquisition,
    order: u8,
    /// Bytes still to drop: see [`protocol::SETTLE_BYTES`].
    settling: usize,
    /// Bytes read that are not a sample of every channel yet.
    rest: Vec<u8>,
    /// One for each channel, from one read to the next: there are no seams
    /// in what they make.
    decimators: Vec<Decimator>,
    /// The last screen of each channel.
    volts: [Volts; 2],
    /// How many samples of each channel there were since the start.
    count: usize,
}

impl Roll {
    fn new(config: &Config) -> Self {
        let channels = config.channels();
        let ratio = config.sampling.oversampling as usize;
        Self {
            sampling: config.sampling,
            channels,
            acquisition: config.acquisition,
            order: config.order,
            settling: protocol::SETTLE_BYTES.div_ceil(channels) * channels,
            rest: Vec::new(),
            decimators: (0..channels)
                .map(|_| Decimator::new(config.acquisition, config.order, ratio))
                .collect(),
            volts: Default::default(),
            count: 0,
        }
    }

    /// Whether it is of what `config` asks for.
    fn fits(&self, config: &Config) -> bool {
        self.sampling == config.sampling
            && self.channels == config.channels()
            && self.acquisition == config.acquisition
            && self.order == config.order
    }

    /// Takes what was read. Tells whether any of each channel clipped.
    fn push(&mut self, mut raw: &[u8], config: &Config, calibration: &Calibration) -> [bool; 2] {
        let dropped = self.settling.min(raw.len());
        self.settling -= dropped;
        raw = &raw[dropped..];
        self.rest.extend_from_slice(raw);

        let whole = self.rest.len() / self.channels * self.channels;
        let mut clipped = [false; 2];
        // No more than a screen is kept.
        let keep = config.trigger.screen.ceil() as usize + 1;
        for channel in 0..self.channels {
            let mut made = Decimated::default();
            let decimator = &mut self.decimators[channel];
            decimator.push(
                of_channel(&self.rest[..whole], self.channels, channel),
                &mut made,
            );
            clipped[channel] = decimator.take_clipped();
            if channel == 0 {
                self.count += made.samples.len();
            }
            self.volts[channel].extend(&made, calibration, config, channel);
            self.volts[channel].keep(keep);
        }
        self.rest.drain(..whole);
        clipped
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
    acquire: Option<Acquire>,
    /// The number of the request that is.
    serial: u64,
    told: Told,
    roll: Option<Roll>,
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
                self.signals = signals;
                if let Some(Scope::Virtual(generator)) = &mut self.device {
                    generator.set_signals(signals);
                }
            }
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
                };
                self.device = Some(Scope::Usb(device));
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
        self.emit(Event::Connected(Connected {
            name: "Virtual 6022".to_owned(),
            firmware: 0,
            usb_id: (0, 0),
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
        let Some(device) = &mut self.device else {
            return Ok(());
        };
        let config = &acquire.config;
        let channels = config.channels();
        let oversampling = config.sampling.oversampling as usize;
        let decimator = || Decimator::new(config.acquisition, config.order, oversampling);
        // The filter of Hi-res drops its first samples: more are read.
        let net = decimator().raw_for(BLOCK_SAMPLES);
        let gross = protocol::gross_samples(net, channels);
        self.raw.resize(gross * channels, 0);

        // One read for all of it, with the time it takes and some.
        let secs = gross as f64 / config.sampling.raw_rate() as f64;
        device.start()?;
        self.sampling = true;
        let read = device.read(&mut self.raw, Duration::from_secs_f64(2.0 * secs + 1.0))?;
        if read < self.raw.len() {
            warn!("{} bytes of {}", read, self.raw.len());
            self.short_reads += 1;
            if self.short_reads >= SHORT_READS_MOST {
                self.short_reads = 0;
                return Err(Error::Timeout);
            }
            return Ok(());
        }
        self.short_reads = 0;

        // What comes first is of no use: see `protocol::SETTLE_BYTES`.
        let good = &self.raw[(gross - net) * channels..];
        let mut clipped = [false; 2];
        let mut volts: [Volts; 2] = Default::default();
        for channel in 0..channels {
            if !config.enabled[channel] {
                continue;
            }
            let mut decimator = decimator();
            let mut made = Decimated::default();
            decimator.push(of_channel(good, channels, channel), &mut made);
            clipped[channel] = decimator.take_clipped();
            volts[channel].extend(&made, device.calibration(), config, channel);
        }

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
        .map(|at| at - decimator().trigger_delay());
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
        let Some(device) = &mut self.device else {
            return Ok(());
        };
        let config = &acquire.config;
        let channels = config.channels();
        let same = self.roll.as_ref().is_some_and(|roll| roll.fits(config));
        if told || !same || !self.sampling {
            device.start()?;
            self.sampling = true;
            self.roll = Some(Roll::new(config));
        }
        let Some(roll) = &mut self.roll else {
            return Ok(());
        };

        let bytes = roll_read_bytes(&config.sampling, channels);
        self.raw.resize(bytes, 0);
        let secs = bytes as f64 / (config.sampling.raw_rate() as f64 * channels as f64);
        let read = device.read(&mut self.raw, Duration::from_secs_f64(4.0 * secs + 1.0))?;
        let clipped = roll.push(&self.raw[..read], config, device.calibration());
        if roll.count == 0 {
            return Ok(());
        }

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
        };
        // A single capture is a screen of them.
        if acquire.mode == AcquireMode::Single {
            if roll.count as f32 >= config.trigger.screen {
                self.emit(Event::Frame(frame));
                return self.stop();
            }
            self.emit_news(Event::Frame(frame));
        } else {
            self.emit_news(Event::Frame(frame));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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

    #[test]
    fn roll_reads() {
        // 20 kS/s of one channel: two packets in 51 ms.
        assert_eq!(roll_read_bytes(&SAMPLINGS[0], 1), 1024);
        assert_eq!(roll_read_bytes(&SAMPLINGS[0], 2), 1536);
        // 1 MS/s of two channels: no more than OpenHantek reads.
        assert_eq!(roll_read_bytes(&SAMPLINGS[6], 2), ROLL_READ_MOST);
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
        let calibration = Calibration::default();
        let mut roll = Roll::new(&config);
        assert!(roll.fits(&config));
        roll.settling = 4;

        // Four bytes dropped, then a sample of each channel, one more of
        // the first and a byte.
        let raw = [9, 9, 9, 9, 128, 128, 128, 128, 255, 128, 128];
        assert_eq!(roll.push(&raw, &config, &calibration), [true, false]);
        assert_eq!(roll.count, 1);
        assert_eq!(roll.volts[0].samples, [0.0]);
        assert_eq!(roll.volts[1].samples, [0.0]);
        assert_eq!(roll.rest, [128]);

        // The rest of the second sample, in pieces: clipped was channel 1,
        // in the read before.
        assert_eq!(roll.push(&[128], &config, &calibration), [false, false]);
        assert_eq!(
            roll.push(&[128, 128], &config, &calibration),
            [false, false]
        );
        assert_eq!(roll.count, 2);
        assert!(roll.volts[0].samples[1] > 2.0);
        assert_eq!(roll.volts[0].least[1], 0.0);
        assert!(roll.volts[0].most[1] > 5.0);
        assert_eq!(roll.volts[1].samples, [0.0, 0.0]);
        assert!(roll.rest.is_empty());

        // No more than a screen is kept.
        let raw = [128; 4 * 20];
        roll.push(&raw, &config, &calibration);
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
