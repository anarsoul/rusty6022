//! The device on the bus: finding it, giving it its firmware, and what it
//! can be told once it runs that.

use std::collections::VecDeque;
use std::fmt;
use std::thread;
use std::time::{Duration, Instant};

use nusb::transfer::{Bulk, ControlIn, ControlOut, ControlType, In, Recipient, TransferError};
use nusb::{DeviceId, DeviceInfo, Endpoint, ErrorKind, Interface, MaybeFuture};

use crate::calibration::{self, Calibration};
use crate::firmware;
use crate::protocol::{self, Scale};

/// For the requests of the firmware: it answers at once or not at all.
const CONTROL_TIMEOUT: Duration = Duration::from_millis(500);
/// A request that timed out is tried so often, as OpenHantek does.
const CONTROL_ATTEMPTS: usize = 3;
const UPLOAD_TIMEOUT: Duration = Duration::from_millis(1000);
/// How long a transfer that was taken back gets to come back.
const CANCEL_TIMEOUT: Duration = Duration::from_millis(1000);
/// How often they are taken back before that is given up.
const CANCEL_ATTEMPTS: usize = 2;
/// A device that got its firmware is back on the bus within two seconds.
const REENUMERATION_TIMEOUT: Duration = Duration::from_secs(8);
const REENUMERATION_POLL: Duration = Duration::from_millis(100);
/// How long after a failed transfer an unplugged device may still be on
/// the list of the system: macOS keeps it there for a while.
const GONE_WAIT: Duration = Duration::from_millis(250);
const GONE_POLL: Duration = Duration::from_millis(25);

/// The samples are read by so many transfers at once, each sent again as
/// it comes back. One big transfer has gaps: in a block of 24 KB at 30 MS/s
/// one is missed about every 20 KB, and 64 of 2 KB miss one in some MB.
/// Measured with libusb on Linux, see the protocol document.
const TRANSFERS: usize = 64;
/// The most bytes a transfer is for, and the least: a packet.
const TRANSFER_BYTES: usize = 2048;
const PACKET_BYTES: usize = 512;
/// A transfer is for about so many samples: one comes back only when it is
/// full, and at slow rates a read would wait long for that.
const TRANSFER_TIME: Duration = Duration::from_millis(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Model {
    Dso6022Be,
    Dso6022Bl,
    /// A 6022BE by another name: with firmware it is one to the bus as well.
    Dso2020,
}

impl Model {
    pub fn name(self) -> &'static str {
        match self {
            Model::Dso6022Be => "Hantek 6022BE",
            Model::Dso6022Bl => "Hantek 6022BL",
            Model::Dso2020 => "Voltcraft DSO-2020",
        }
    }

    /// The image for the model: that of one is not for the other, their
    /// pins differ.
    fn firmware(self) -> &'static str {
        match self {
            Model::Dso6022Be | Model::Dso2020 => firmware::DSO6022BE,
            Model::Dso6022Bl => firmware::DSO6022BL,
        }
    }
}

/// What a device is to the bus without firmware.
const LOADERS: [(u16, u16, Model); 3] = [
    (0x04b4, 0x6022, Model::Dso6022Be),
    (0x04b4, 0x602a, Model::Dso6022Bl),
    (0x04b4, 0x2020, Model::Dso2020),
];

/// And with the open firmware.
const RUNNING: [(u16, u16, Model); 2] = [
    (0x04b5, 0x6022, Model::Dso6022Be),
    (0x04b5, 0x602a, Model::Dso6022Bl),
];

#[derive(Debug)]
pub enum Error {
    /// No device on the bus.
    NotFound,
    /// Finding, opening or claiming the device failed.
    Usb(nusb::Error),
    /// A request or a read failed.
    Transfer(TransferError),
    /// A request had no answer, or a read no samples, in time.
    Timeout,
    /// The firmware image is broken.
    Firmware(String),
    /// The device did not come back after it got its firmware.
    NotBack,
    /// Not a frequency the calibration output can have.
    CalFrequency(u32),
}

impl Error {
    /// Whether the device was unplugged.
    pub fn is_device_gone(&self) -> bool {
        match self {
            Error::Usb(error) => error.kind() == ErrorKind::Disconnected,
            Error::Transfer(error) => *error == TransferError::Disconnected,
            _ => false,
        }
    }

    pub fn is_timeout(&self) -> bool {
        matches!(self, Error::Timeout)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotFound => write!(f, "no Hantek 6022 found"),
            _ if self.is_device_gone() => write!(f, "the device is gone"),
            Error::Usb(error) if error.kind() == ErrorKind::PermissionDenied => write!(
                f,
                "no permission to open the device: on Linux it needs a udev rule"
            ),
            Error::Usb(error) if error.kind() == ErrorKind::Busy => {
                write!(f, "another program has the device")
            }
            Error::Usb(error) => write!(f, "USB: {}", error),
            Error::Transfer(TransferError::Stall) => {
                write!(f, "the device refused the request")
            }
            Error::Transfer(error) => write!(f, "USB: {}", error),
            Error::Timeout => write!(f, "the device did not answer in time"),
            Error::Firmware(what) => write!(f, "firmware image: {}", what),
            Error::NotBack => write!(f, "the device did not come back with its firmware"),
            Error::CalFrequency(hz) => write!(f, "the calibration output can not do {} Hz", hz),
        }
    }
}

impl std::error::Error for Error {}

impl From<nusb::Error> for Error {
    fn from(error: nusb::Error) -> Self {
        Error::Usb(error)
    }
}

impl From<TransferError> for Error {
    fn from(error: TransferError) -> Self {
        match error {
            // What nusb makes of a timeout.
            TransferError::Cancelled => Error::Timeout,
            error => Error::Transfer(error),
        }
    }
}

/// What opening a device is busy with, when it takes long.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    UploadingFirmware,
    WaitingForDevice,
}

struct Found {
    device: DeviceInfo,
    model: Model,
    /// The version of the firmware it runs, if it runs the open one.
    version: Option<u16>,
}

/// Where a device is on the bus.
struct Place {
    /// What the system knows it by while it is on the bus. A device that
    /// left and came back is another to it: on Linux by its address, on
    /// macOS, which may give it the same address again, by its entry in
    /// the registry.
    id: DeviceId,
    /// The ports from the root hub to it, if the system tells them.
    ports: Vec<u8>,
}

impl Place {
    fn of(device: &DeviceInfo) -> Self {
        Self {
            id: device.id(),
            ports: device.port_chain().to_vec(),
        }
    }

    /// Whether `device` is what the one here came back as after it left
    /// the bus: on the same port, and another to the system. Until it
    /// leaves it is still itself, and looks as it will when it is back.
    fn came_back_as(&self, device: &DeviceInfo) -> bool {
        let now = Self::of(device);
        let same_port = self.ports.is_empty() || now.ports.is_empty() || self.ports == now.ports;
        same_port && now.id != self.id
    }
}

/// The first device on the bus of those `wanted` takes.
fn find_where(wanted: impl Fn(&Found) -> bool) -> Result<Option<Found>, Error> {
    for device in nusb::list_devices().wait()? {
        let id = (device.vendor_id(), device.product_id());
        let of = |list: &[(u16, u16, Model)]| {
            list.iter()
                .find(|(vendor, product, _)| (*vendor, *product) == id)
                .map(|(_, _, model)| *model)
        };
        let found = if let Some(model) = of(&RUNNING) {
            Found {
                version: Some(device.device_version()),
                device,
                model,
            }
        } else if let Some(model) = of(&LOADERS) {
            Found {
                device,
                model,
                version: None,
            }
        } else {
            continue;
        };
        if wanted(&found) {
            return Ok(Some(found));
        }
    }
    Ok(None)
}

fn find() -> Result<Option<Found>, Error> {
    find_where(|_| true)
}

/// The requests go through the interface and not the device: Windows has
/// them only so.
fn claim(device: &DeviceInfo) -> Result<Interface, Error> {
    let device = device.open().wait()?;
    // macOS chooses a configuration only for a device some driver of its
    // own takes, and none takes this one: until one is set it has no
    // interface to claim. The device has one configuration.
    if device.active_configuration().is_err()
        && let Some(value) = device
            .configurations()
            .next()
            .map(|c| c.configuration_value())
    {
        device.set_configuration(value).wait()?;
    }
    Ok(device.detach_and_claim_interface(0).wait()?)
}

fn control_out(
    interface: &Interface,
    request: u8,
    value: u16,
    data: &[u8],
    timeout: Duration,
) -> Result<(), TransferError> {
    interface
        .control_out(
            ControlOut {
                control_type: ControlType::Vendor,
                recipient: Recipient::Device,
                request,
                value,
                index: 0,
                data,
            },
            timeout,
        )
        .wait()
}

/// Writes the image into the RAM of the FX2 and lets it run. The request is
/// one of the FX2 itself: it is there whatever the device runs.
fn upload(device: &DeviceInfo, image: &str) -> Result<(), Error> {
    let records = firmware::parse(image).map_err(Error::Firmware)?;
    let interface = claim(device)?;
    let write = |address: u16, data: &[u8]| {
        control_out(
            &interface,
            protocol::FIRMWARE_LOAD,
            address,
            data,
            UPLOAD_TIMEOUT,
        )
    };
    // The 8051 is held in reset while its program is written.
    write(protocol::CPUCS, &[1])?;
    for record in &records {
        write(record.address, &record.data)?;
    }
    // The firmware leaves the bus as the first thing it does, to come back
    // as what it is: that may be before this request is answered.
    match write(protocol::CPUCS, &[0]) {
        Ok(()) | Err(TransferError::Disconnected | TransferError::Stall | TransferError::Fault) => {
            Ok(())
        }
        Err(error) => Err(error.into()),
    }
}

/// The error of a transfer, as `Disconnected` if the device left. Unplugged
/// in the middle of a transfer the device need not be told of so: macOS
/// gives codes of its own, as `kIOReturnNotResponding`. Whether it left is
/// looked at as long as the system may take to have it off its list.
fn gone_or(id: DeviceId, error: Error) -> Error {
    if !matches!(
        error,
        Error::Transfer(TransferError::Fault | TransferError::Unknown(_))
    ) {
        return error;
    }
    let since = Instant::now();
    loop {
        // Taken for there if that can not be found out.
        let present = nusb::list_devices()
            .wait()
            .map_or(true, |mut devices| devices.any(|device| device.id() == id));
        if !present {
            log::debug!("{}: the device left", error);
            return Error::Transfer(TransferError::Disconnected);
        }
        if since.elapsed() >= GONE_WAIT {
            return error;
        }
        thread::sleep(GONE_POLL);
    }
}

fn is_current(found: &Found) -> bool {
    found
        .version
        .is_some_and(|version| version >= firmware::VERSION)
}

/// The transfers out on the endpoint of the samples, and what came back of
/// them that no read took yet.
struct Samples {
    endpoint: Endpoint<Bulk, In>,
    rest: VecDeque<u8>,
    /// Samples a second of each channel, as the device was told, if it was.
    rate: Option<u32>,
    channels: u8,
}

impl Samples {
    /// Sends out the transfers, of a size for the rate.
    fn fill(&mut self) {
        let bytes = self.rate.map_or(TRANSFER_BYTES, |rate| {
            transfer_bytes(rate as f64 * self.channels as f64 * TRANSFER_TIME.as_secs_f64())
        });
        while self.endpoint.pending() < TRANSFERS {
            let buffer = self.endpoint.allocate(bytes);
            self.endpoint.submit(buffer);
        }
    }

    /// Takes back all transfers and forgets what came: it is of a sampling
    /// that ended.
    ///
    /// A transfer that was taken back comes back at once. If none does
    /// within `CANCEL_TIMEOUT` they are taken back once more, and then not
    /// waited for any longer: that is a `Timeout`, and whoever has the
    /// device goes on, to end if nothing else. They are waited for again
    /// by the next request.
    fn cancel(&mut self) -> Result<(), Error> {
        self.rest.clear();
        let mut attempt = 0;
        self.endpoint.cancel_all();
        while self.endpoint.pending() > 0 {
            if self.endpoint.wait_next_complete(CANCEL_TIMEOUT).is_some() {
                continue;
            }
            attempt += 1;
            log::warn!(
                "{} cancelled reads did not come back",
                self.endpoint.pending()
            );
            if attempt >= CANCEL_ATTEMPTS {
                return Err(Error::Timeout);
            }
            self.endpoint.cancel_all();
        }
        Ok(())
    }
}

/// A whole number of packets, at least one, at most [`TRANSFER_BYTES`].
fn transfer_bytes(bytes: f64) -> usize {
    (bytes as usize / PACKET_BYTES * PACKET_BYTES).clamp(PACKET_BYTES, TRANSFER_BYTES)
}

pub struct Hantek6022 {
    interface: Interface,
    /// What the system knows the device by, to see whether it left.
    id: DeviceId,
    samples: Samples,
    model: Model,
    version: u16,
    /// Vendor and product, as it runs the firmware.
    usb_id: (u16, u16),
    serial: String,
    calibration: Calibration,
}

impl Hantek6022 {
    /// Opens the first device on the bus. One that has no firmware, or an
    /// older one, gets it first, which takes a second or two: `stage` is
    /// told then.
    pub fn open(stage: impl FnMut(Stage)) -> Result<Self, Error> {
        Self::open_with(false, stage)
    }

    /// As `open`, and with `reload` the device gets the firmware anew
    /// whatever it runs: it then is as after it was plugged in.
    pub fn open_with(reload: bool, mut stage: impl FnMut(Stage)) -> Result<Self, Error> {
        let mut found = find()?.ok_or(Error::NotFound)?;
        if reload || !is_current(&found) {
            // What it comes back as tells no DSO-2020 from a 6022BE.
            let model = found.model;
            let place = Place::of(&found.device);
            stage(Stage::UploadingFirmware);
            upload(&found.device, model.firmware())?;
            drop(found);
            stage(Stage::WaitingForDevice);
            let deadline = Instant::now() + REENUMERATION_TIMEOUT;
            found = loop {
                thread::sleep(REENUMERATION_POLL);
                // The device may be seen before it can be asked. Another
                // scope on the bus is not the one that got the firmware.
                if let Ok(Some(found)) =
                    find_where(|found| is_current(found) && place.came_back_as(&found.device))
                {
                    break Found { model, ..found };
                }
                if Instant::now() > deadline {
                    return Err(Error::NotBack);
                }
            };
        }

        // Right after it is back the device may not be ready to be opened.
        let deadline = Instant::now() + Duration::from_secs(2);
        let interface = loop {
            match claim(&found.device) {
                Ok(interface) => break interface,
                Err(Error::Usb(error))
                    if matches!(
                        error.kind(),
                        ErrorKind::PermissionDenied | ErrorKind::Busy | ErrorKind::Other
                    ) && Instant::now() < deadline =>
                {
                    thread::sleep(REENUMERATION_POLL)
                }
                Err(error) => return Err(error),
            }
        };

        let serial = found.device.serial_number().unwrap_or_default().to_owned();
        let samples = Samples {
            endpoint: interface.endpoint::<Bulk, In>(protocol::ENDPOINT)?,
            rest: VecDeque::new(),
            rate: None,
            channels: 2,
        };
        let mut device = Self {
            interface,
            id: found.device.id(),
            samples,
            model: found.model,
            version: found.version.unwrap_or(firmware::VERSION),
            usb_id: (found.device.vendor_id(), found.device.product_id()),
            serial,
            calibration: Calibration::default(),
        };
        device.calibration = device.read_calibration()?;
        Ok(device)
    }

    pub fn model(&self) -> Model {
        self.model
    }

    /// Of the firmware, as `bcdDevice` has it: `0x0210`.
    pub fn firmware_version(&self) -> u16 {
        self.version
    }

    /// Vendor and product of the device on the bus, with the firmware:
    /// `(0x04b5, 0x6022)`. A DSO-2020 is a 6022BE then.
    pub fn usb_id(&self) -> (u16, u16) {
        self.usb_id
    }

    /// Twelve hexadecimal digits, the same every time for a device.
    pub fn serial(&self) -> &str {
        &self.serial
    }

    pub fn calibration(&self) -> &Calibration {
        &self.calibration
    }

    /// A request of the firmware with a byte of data. Every one of them
    /// stops the sampling: it is to be started again after.
    ///
    /// The device refuses a byte it can do nothing with: that is a stall.
    fn request(&mut self, request: u8, byte: u8) -> Result<(), Error> {
        // What is read after it would be cut short by it: the device ends
        // what it sends with the packet it has.
        let taken_back = self.samples.cancel();
        // The device is told whatever came of that: the request is what
        // stops its sampling, and one that left is known by the error of
        // it. Transfers that stayed out are an error only after.
        let mut attempt = 0;
        loop {
            attempt += 1;
            match control_out(&self.interface, request, 0, &[byte], CONTROL_TIMEOUT)
                .map_err(Error::from)
            {
                Ok(()) => return taken_back,
                Err(Error::Timeout) if attempt < CONTROL_ATTEMPTS => {
                    log::warn!("request {:#04x} timed out, once more", request);
                }
                Err(error) => return Err(gone_or(self.id, error)),
            }
        }
    }

    fn read_calibration(&self) -> Result<Calibration, Error> {
        let bytes = self
            .interface
            .control_in(
                ControlIn {
                    control_type: ControlType::Vendor,
                    recipient: Recipient::Device,
                    request: protocol::EEPROM,
                    value: calibration::ADDRESS,
                    index: 0,
                    length: calibration::LENGTH as u16,
                },
                CONTROL_TIMEOUT,
            )
            .wait()
            .map_err(|error| gone_or(self.id, error.into()))?;
        let Ok(bytes) = <[u8; calibration::LENGTH]>::try_from(bytes.as_slice()) else {
            log::warn!(
                "calibration: {} bytes of {}",
                bytes.len(),
                calibration::LENGTH
            );
            return Ok(Calibration::default());
        };
        log::debug!("calibration: {:02x?}", bytes);
        Ok(Calibration::from_eeprom(&bytes))
    }

    /// Sets the gain of a channel, 0 or 1, to that of a scale.
    pub fn set_scale(&mut self, channel: usize, scale: Scale) -> Result<(), Error> {
        let request = if channel == 0 {
            protocol::SET_GAIN_CH1
        } else {
            protocol::SET_GAIN_CH2
        };
        self.request(request, scale.gain())
    }

    /// Sets the rate of each channel, by its byte: see `protocol::RATES`.
    pub fn set_sample_rate(&mut self, id: u8) -> Result<(), Error> {
        self.request(protocol::SET_SAMPLE_RATE, id)?;
        self.samples.rate = protocol::RATES
            .iter()
            .find(|(byte, _)| *byte == id)
            .map(|(_, rate)| *rate);
        Ok(())
    }

    /// One channel, which is channel 1, or both. There is no channel 2
    /// alone: it is both, with every other byte left out.
    pub fn set_channels(&mut self, channels: u8) -> Result<(), Error> {
        self.request(protocol::SET_CHANNELS, channels.clamp(1, 2))?;
        self.samples.channels = channels.clamp(1, 2);
        Ok(())
    }

    /// Does something only on a device modified for AC coupling. Others are
    /// DC whatever they are told.
    pub fn set_coupling(&mut self, ch1_dc: bool, ch2_dc: bool) -> Result<(), Error> {
        self.request(
            protocol::SET_COUPLING,
            protocol::coupling_byte(ch1_dc, ch2_dc),
        )
    }

    /// Sets the square on the calibration output to the nearest frequency
    /// it can have, and tells which that is.
    pub fn set_cal_frequency(&mut self, hz: u32) -> Result<u32, Error> {
        let (byte, set) = protocol::cal_frequency_byte(hz).ok_or(Error::CalFrequency(hz))?;
        self.request(protocol::SET_CAL_FREQUENCY, byte)?;
        Ok(set)
    }

    /// Empties what is waiting to be read and starts to sample. What is
    /// read next begins with channel 1.
    pub fn start(&mut self) -> Result<(), Error> {
        self.request(protocol::START_STOP, 1)?;
        // At once: the FIFO of the device is full after 2048 bytes, and
        // what comes while it is full is lost.
        self.samples.fill();
        Ok(())
    }

    pub fn stop(&mut self) -> Result<(), Error> {
        self.request(protocol::START_STOP, 0)
    }

    /// Reads samples of the sampling `start` began: bytes of 0 to 255 with
    /// 128 for 0 V, those of channel 1 and 2 in turn if it is both. Tells
    /// how many there were; with a timeout that is all that came until
    /// then, and none is a `Timeout`.
    ///
    /// Reads one after another have no gaps between them as long as they
    /// come in time: the transfers stay out between them. Samples that are
    /// not read in time are lost and nothing tells.
    pub fn read(&mut self, samples: &mut [u8], timeout: Duration) -> Result<usize, Error> {
        let deadline = Instant::now() + timeout;
        let queue = &mut self.samples;
        let mut got = queue.rest.len().min(samples.len());
        for (to, from) in samples.iter_mut().zip(queue.rest.drain(..got)) {
            *to = from;
        }
        while got < samples.len() {
            if queue.endpoint.pending() == 0 {
                // Not started: nothing will come.
                break;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            let Some(completion) = queue.endpoint.wait_next_complete(left) else {
                break;
            };
            if let Err(error) = completion.status {
                return Err(gone_or(self.id, error.into()));
            }
            let data = &completion.buffer[..];
            let take = data.len().min(samples.len() - got);
            samples[got..got + take].copy_from_slice(&data[..take]);
            queue.rest.extend(&data[take..]);
            got += take;
            queue.endpoint.submit(completion.buffer);
        }
        if got == 0 && !samples.is_empty() {
            return Err(Error::Timeout);
        }
        Ok(got)
    }

    /// The time to give a read of so many bytes, as OpenHantek has it.
    pub fn read_timeout(bytes: usize) -> Duration {
        Duration::from_millis(500 * (bytes as u64 / 512).max(1))
    }
}

impl Drop for Hantek6022 {
    fn drop(&mut self) {
        // The LED of the device tells whether it samples.
        let _ = self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfers() {
        // 30 MS/s: a millisecond is 30000 bytes.
        assert_eq!(transfer_bytes(30_000.0), TRANSFER_BYTES);
        // 1 MS/s of two channels: two KB.
        assert_eq!(transfer_bytes(2000.0), 1536);
        // 20 kS/s: 20 bytes, still a packet.
        assert_eq!(transfer_bytes(20.0), PACKET_BYTES);
    }
}
