//! Worker thread owning the USB device, so that the UI never blocks on USB.
//!
//! The device sends samples and nothing else. What makes a scope of that is
//! done here: the mean of the samples that make one of a slow rate, volts
//! with the calibration, the trigger.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui;
use log::{debug, warn};
use rusty6022_lib::protocol::{self, Sampling, Scale};
use rusty6022_lib::{Calibration, Error, Hantek6022, Stage};

use crate::settings::{TriggerMode, TriggerSlope};
use crate::trigger;

/// Samples of each channel in a block, after averaging: two screens of the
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

/// Samples of each channel that are dropped after a start when the samples
/// are shown as they come: the ADC has not settled.
const ROLL_SETTLE_SAMPLES: usize = 2048;

/// A read of rolling samples is to take about this long: the screen moves
/// on so often.
const ROLL_READ_SECS: f64 = 0.04;

/// The most bytes of such a read, as OpenHantek has it.
const ROLL_READ_MOST: usize = 512 * 78;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AcquireMode {
    Stop,
    Run,
    Single,
}

#[derive(Clone, PartialEq, Debug)]
pub struct TriggerConfig {
    /// The channel, 0 or 1.
    pub source: usize,
    pub slope: TriggerSlope,
    pub mode: TriggerMode,
    /// In volts at the input.
    pub level: f32,
    /// How far beyond the level the signal has to have been to pass it, in
    /// volts.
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
    /// Make each sample the mean of those the device took for it, not the
    /// first of them: see [`decimate`].
    pub hi_res: bool,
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
    Disconnect,
    /// Set the device up, and capture or stop.
    Acquire(Acquire),
}

/// What was captured, in volts at the inputs.
pub struct Frame {
    /// 1-based channel numbers, and the samples of each: all of the block,
    /// or the last screen of those that roll.
    pub channels: Vec<(usize, Vec<f32>)>,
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

pub enum Event {
    /// The name of the device.
    Connected(String),
    /// What connecting is busy with.
    Connecting(&'static str),
    Disconnected,
    Frame(Frame),
    /// Acquisition is running but there is no trigger.
    Waiting,
    /// Acquisition has ended: after a single capture, or because of an error.
    AcquireStopped,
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

/// How long [`DeviceHandle::quitter`] waits for the device to be left in
/// order. Longer than the longest read.
const QUIT_TIMEOUT: Duration = Duration::from_secs(3);

impl DeviceHandle {
    pub fn spawn(ctx: egui::Context) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (event_tx, event_rx) = mpsc::channel();
        let done = Arc::new(AtomicBool::new(false));
        let ended = done.clone();
        let waiting = Arc::new(AtomicUsize::new(0));
        let sent = waiting.clone();
        let thread = thread::Builder::new()
            .name("hantek-usb".to_string())
            .spawn(move || {
                Worker::new(cmd_rx, event_tx, sent, ctx).run();
                ended.store(true, Ordering::Relaxed);
            })
            .expect("failed to spawn the device thread");
        Self {
            tx: cmd_tx,
            rx: event_rx,
            thread: Some(thread),
            done,
            waiting,
        }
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
        self.rx.try_iter().inspect(|_| {
            self.waiting.fetch_sub(1, Ordering::Relaxed);
        })
    }
}

/// One sample for every `oversampling` samples of a channel, 0 or 1, in
/// what was read of `channels`: their mean with `hi_res`, the first of them
/// without. And whether any of the samples that went into it is at an end
/// of what the ADC can tell.
///
/// The mean is worth half a bit of resolution for every doubling of
/// `oversampling`, and keeps what is too fast for the rate out of it. The
/// first alone is what a scope does that only leaves samples out: it shows
/// the noise and the spikes there are, and aliases.
fn decimate(
    raw: &[u8],
    channels: usize,
    channel: usize,
    oversampling: usize,
    hi_res: bool,
) -> (Vec<f32>, bool) {
    let mut clipped = false;
    let samples = raw
        .chunks_exact(channels * oversampling)
        .map(|chunk| {
            let taken = if hi_res { oversampling } else { 1 };
            let mut sum = 0u32;
            for &sample in chunk.iter().skip(channel).step_by(channels).take(taken) {
                clipped |= sample == u8::MIN || sample == u8::MAX;
                sum += sample as u32;
            }
            sum as f32 / taken as f32
        })
        .collect();
    (samples, clipped)
}

/// How many bytes to read at a time of samples that are shown as they come:
/// whole packets.
fn roll_read_bytes(sampling: &Sampling, channels: usize) -> usize {
    let bytes = sampling.raw_rate() as f64 * channels as f64 * ROLL_READ_SECS;
    ((bytes / 512.0).round() as usize * 512).clamp(512, ROLL_READ_MOST)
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
    /// What they are sampled with: others do not go next to them.
    sampling: Sampling,
    channels: usize,
    /// Bytes still to drop: see [`ROLL_SETTLE_SAMPLES`].
    settling: usize,
    /// Bytes read that are not enough for a mean yet.
    rest: Vec<u8>,
    /// The last screen of each channel, in volts.
    volts: [Vec<f32>; 2],
    /// How many samples of each channel there were since the start.
    count: usize,
}

impl Roll {
    fn new(sampling: Sampling, channels: usize) -> Self {
        Self {
            sampling,
            channels,
            settling: ROLL_SETTLE_SAMPLES * channels,
            rest: Vec::new(),
            volts: [Vec::new(), Vec::new()],
            count: 0,
        }
    }

    /// Takes what was read. Tells whether any of each channel clipped.
    fn push(&mut self, mut raw: &[u8], config: &Config, calibration: &Calibration) -> [bool; 2] {
        let dropped = self.settling.min(raw.len());
        self.settling -= dropped;
        raw = &raw[dropped..];
        self.rest.extend_from_slice(raw);

        let oversampling = self.sampling.oversampling as usize;
        let whole = self.rest.len() / (self.channels * oversampling);
        let mut clipped = [false; 2];
        for channel in 0..self.channels {
            let (means, clips) = decimate(
                &self.rest,
                self.channels,
                channel,
                oversampling,
                config.hi_res,
            );
            clipped[channel] = clips;
            let scale = config.scales[channel];
            self.volts[channel].extend(
                means
                    .into_iter()
                    .map(|mean| calibration.volts(mean, scale, channel, &self.sampling)),
            );
            // No more than a screen is kept.
            let keep = config.trigger.screen.ceil() as usize + 1;
            let over = self.volts[channel].len().saturating_sub(keep);
            self.volts[channel].drain(..over);
        }
        self.rest.drain(..whole * self.channels * oversampling);
        self.count += whole;
        clipped
    }
}

struct Worker {
    rx: Receiver<Command>,
    tx: Sender<Event>,
    /// Events sent and not taken yet.
    waiting: Arc<AtomicUsize>,
    ctx: egui::Context,
    device: Option<Hantek6022>,
    acquire: Option<Acquire>,
    told: Told,
    roll: Option<Roll>,
    /// Whether the device was told to sample.
    sampling: bool,
    /// What is read from the device.
    raw: Vec<u8>,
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
            acquire: None,
            told: Told::default(),
            roll: None,
            sampling: false,
            raw: Vec::new(),
        }
    }

    fn emit(&self, event: Event) {
        self.waiting.fetch_add(1, Ordering::Relaxed);
        if self.tx.send(event).is_ok() {
            self.ctx.request_repaint();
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
            Command::Disconnect => {
                self.device = None;
                self.forget();
                self.emit(Event::Disconnected);
            }
            Command::Acquire(acquire) => {
                self.acquire = Some(acquire);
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
                let name = device.model().name().to_owned();
                self.device = Some(device);
                self.emit(Event::Connected(name));
                // What was asked for before there was a device.
                if let Err(error) = self.set_up() {
                    self.fail(error);
                }
            }
            Err(error) => self.emit(Event::Error(error.to_string())),
        }
    }

    fn fail(&mut self, error: Error) {
        warn!("{}", error);
        if error.is_device_gone() {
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
        if let Some(device) = &self.device {
            let _ = device.stop();
        }
        self.emit(Event::AcquireStopped);
        self.emit(Event::Error(error.to_string()));
    }

    /// Tells the device what it has not been told yet of what is asked for,
    /// and stops its sampling if nothing is to be captured. Tells whether
    /// the device was told anything: that stops its sampling too.
    fn set_up(&mut self) -> Result<bool, Error> {
        let (Some(device), Some(acquire)) = (&self.device, &self.acquire) else {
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
        self.emit(Event::AcquireStopped);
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
        let Some(device) = &self.device else {
            return Ok(());
        };
        let config = &acquire.config;
        let channels = config.channels();
        let oversampling = config.sampling.oversampling as usize;
        let net = BLOCK_SAMPLES * oversampling;
        let gross = protocol::gross_samples(net);
        self.raw.resize(gross * channels, 0);

        // One read for all of it: between two reads samples get lost.
        let secs = gross as f64 / config.sampling.raw_rate() as f64;
        device.start()?;
        self.sampling = true;
        let read = device.read(&mut self.raw, Duration::from_secs_f64(2.0 * secs + 1.0))?;
        if read < self.raw.len() {
            warn!("{} bytes of {}", read, self.raw.len());
            return Ok(());
        }

        // What comes first is of an ADC that has not settled.
        let good = &self.raw[(gross - net) * channels..];
        let mut clipped = [false; 2];
        let mut volts: [Vec<f32>; 2] = [Vec::new(), Vec::new()];
        for channel in 0..channels {
            if !config.enabled[channel] {
                continue;
            }
            let (means, clips) = decimate(good, channels, channel, oversampling, config.hi_res);
            clipped[channel] = clips;
            let scale = config.scales[channel];
            volts[channel] = means
                .into_iter()
                .map(|mean| {
                    device
                        .calibration()
                        .volts(mean, scale, channel, &config.sampling)
                })
                .collect();
        }

        let trigger = &config.trigger;
        let screen = (trigger.screen.ceil() as usize).min(BLOCK_SAMPLES);
        let before = (trigger.before.max(0.0).ceil() as usize).min(screen);
        let found = trigger::find(
            &volts[trigger.source.min(1)],
            trigger.level,
            trigger.hysteresis,
            trigger.slope,
            before,
            screen - before,
        );
        if found.is_none() && trigger.mode != TriggerMode::Auto {
            self.emit_news(Event::Waiting);
            return Ok(());
        }
        let frame = Frame {
            channels: volts
                .into_iter()
                .enumerate()
                .filter(|(channel, _)| config.enabled[*channel])
                .map(|(channel, volts)| (channel + 1, volts))
                .collect(),
            config: config.clone(),
            // Without a trigger: the middle of the block.
            trigger_at: found.unwrap_or(((BLOCK_SAMPLES - screen) / 2) as f32 + trigger.before),
            triggered: found.is_some(),
            clipped,
        };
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
        let Some(device) = &self.device else {
            return Ok(());
        };
        let config = &acquire.config;
        let channels = config.channels();
        let same = self
            .roll
            .as_ref()
            .is_some_and(|roll| roll.sampling == config.sampling && roll.channels == channels);
        if told || !same || !self.sampling {
            device.start()?;
            self.sampling = true;
            self.roll = Some(Roll::new(config.sampling, channels));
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
                .map(|channel| (channel + 1, roll.volts[channel].clone()))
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

    use crate::settings::Settings;

    #[test]
    fn decimates() {
        // Two channels, two samples to the mean.
        let raw = [100, 10, 102, 12, 104, 0, 106, 20, 1, 2];
        assert_eq!(decimate(&raw, 2, 0, 2, true), (vec![101.0, 105.0], false));
        assert_eq!(decimate(&raw, 2, 1, 2, true), (vec![11.0, 10.0], true));
        // Without the mean: the first of each two, and what is left out
        // does not count as clipped.
        assert_eq!(decimate(&raw, 2, 0, 2, false), (vec![100.0, 104.0], false));
        assert_eq!(decimate(&raw, 2, 1, 2, false), (vec![10.0, 0.0], true));
        assert_eq!(
            decimate(&[5, 0, 7, 255], 1, 0, 2, false),
            (vec![5.0, 7.0], false)
        );
        // One channel as it comes.
        for hi_res in [false, true] {
            assert_eq!(
                decimate(&[1, 255, 3], 1, 0, 1, hi_res),
                (vec![1.0, 255.0, 3.0], true)
            );
            assert_eq!(decimate(&[], 2, 0, 5, hi_res), (vec![], false));
        }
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
        let mut config = settings.config();
        config.sampling = Sampling {
            rate: 100,
            id: 102,
            oversampling: 4,
        };
        config.trigger.screen = 5.0;
        let calibration = Calibration::default();
        let mut roll = Roll::new(config.sampling, 2);
        roll.settling = 4;

        // Four bytes dropped, then a mean and three bytes of the next.
        let raw = [
            9, 9, 9, 9, 128, 128, 128, 128, 128, 128, 128, 128, 255, 128, 255,
        ];
        assert_eq!(roll.push(&raw, &config, &calibration), [false, false]);
        assert_eq!(roll.count, 1);
        assert_eq!(roll.volts, [vec![0.0], vec![0.0]]);
        assert_eq!(roll.rest, vec![255, 128, 255]);

        // The rest of that mean: channel 1 clipped.
        let raw = [128, 255, 128, 255, 128];
        assert_eq!(roll.push(&raw, &config, &calibration), [true, false]);
        assert_eq!(roll.count, 2);
        assert_eq!(roll.volts[0].len(), 2);
        assert!(roll.volts[0][1] > 5.0);
        assert_eq!(roll.volts[1], vec![0.0, 0.0]);
        assert!(roll.rest.is_empty());

        // No more than a screen is kept.
        let raw = [128; 8 * 20];
        roll.push(&raw, &config, &calibration);
        assert_eq!(roll.count, 22);
        assert_eq!(roll.volts[0].len(), 6);
        assert_eq!(roll.volts[1].len(), 6);
    }
}
