//! The device on the bus: finding it, giving it its firmware, and what it
//! can be told once it runs that.

use std::fmt;
use std::thread;
use std::time::{Duration, Instant};

use rusb::{Device, DeviceHandle, GlobalContext};

use crate::calibration::{self, Calibration};
use crate::firmware;
use crate::protocol::{self, Scale};

/// For the requests of the firmware: it answers at once or not at all.
const CONTROL_TIMEOUT: Duration = Duration::from_millis(500);
/// A request that timed out is tried so often, as OpenHantek does.
const CONTROL_ATTEMPTS: usize = 3;
const UPLOAD_TIMEOUT: Duration = Duration::from_millis(1000);
/// A device that got its firmware is back on the bus within two seconds.
const REENUMERATION_TIMEOUT: Duration = Duration::from_secs(8);
const REENUMERATION_POLL: Duration = Duration::from_millis(100);

const VENDOR_OUT: u8 = 0x40;
const VENDOR_IN: u8 = 0xc0;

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
    Usb(rusb::Error),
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
        matches!(self, Error::Usb(rusb::Error::NoDevice))
    }

    pub fn is_timeout(&self) -> bool {
        matches!(self, Error::Usb(rusb::Error::Timeout))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotFound => write!(f, "no Hantek 6022 found"),
            Error::Usb(rusb::Error::Access) => write!(
                f,
                "no permission to open the device: on Linux it needs a udev rule"
            ),
            Error::Usb(rusb::Error::NoDevice) => write!(f, "the device is gone"),
            Error::Usb(rusb::Error::Busy) => write!(f, "another program has the device"),
            Error::Usb(error) => write!(f, "USB: {}", error),
            Error::Firmware(what) => write!(f, "firmware image: {}", what),
            Error::NotBack => write!(f, "the device did not come back with its firmware"),
            Error::CalFrequency(hz) => write!(f, "the calibration output can not do {} Hz", hz),
        }
    }
}

impl std::error::Error for Error {}

impl From<rusb::Error> for Error {
    fn from(error: rusb::Error) -> Self {
        Error::Usb(error)
    }
}

/// What opening a device is busy with, when it takes long.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    UploadingFirmware,
    WaitingForDevice,
}

struct Found {
    device: Device<GlobalContext>,
    model: Model,
    /// The version of the firmware it runs, if it runs the open one.
    version: Option<u16>,
}

fn bcd(version: rusb::Version) -> u16 {
    let part = |decimal: u8| (decimal / 10 * 16 + decimal % 10) as u16;
    part(version.major()) << 8 | (version.minor() as u16) << 4 | version.sub_minor() as u16
}

/// Where a device is on the bus.
struct Place {
    bus: u8,
    address: u8,
    /// The ports from the root hub to it, if the system tells them.
    ports: Option<Vec<u8>>,
}

impl Place {
    fn of(device: &Device<GlobalContext>) -> Self {
        Self {
            bus: device.bus_number(),
            address: device.address(),
            ports: device.port_numbers().ok(),
        }
    }

    /// Whether `device` is what the one here came back as after it left
    /// the bus: on the same port, at another address. Until it leaves it
    /// is still at its own, and looks as it will when it is back.
    fn came_back_as(&self, device: &Device<GlobalContext>) -> bool {
        let now = Self::of(device);
        let same_port = match (&self.ports, &now.ports) {
            (Some(was), Some(is)) => self.bus == now.bus && was == is,
            _ => true,
        };
        same_port && (now.bus, now.address) != (self.bus, self.address)
    }
}

/// The first device on the bus of those `wanted` takes.
fn find_where(wanted: impl Fn(&Found) -> bool) -> Result<Option<Found>, Error> {
    for device in rusb::devices()?.iter() {
        let Ok(descriptor) = device.device_descriptor() else {
            continue;
        };
        let id = (descriptor.vendor_id(), descriptor.product_id());
        let of = |list: &[(u16, u16, Model)]| {
            list.iter()
                .find(|(vendor, product, _)| (*vendor, *product) == id)
                .map(|(_, _, model)| *model)
        };
        let found = if let Some(model) = of(&RUNNING) {
            Found {
                device,
                model,
                version: Some(bcd(descriptor.device_version())),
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

fn claim(device: &Device<GlobalContext>) -> Result<DeviceHandle<GlobalContext>, Error> {
    let handle = device.open()?;
    // Not all systems have kernel drivers to detach.
    match handle.set_auto_detach_kernel_driver(true) {
        Ok(()) | Err(rusb::Error::NotSupported) => {}
        Err(error) => return Err(error.into()),
    }
    handle.claim_interface(0)?;
    Ok(handle)
}

/// Writes the image into the RAM of the FX2 and lets it run. The request is
/// one of the FX2 itself: it is there whatever the device runs.
fn upload(device: &Device<GlobalContext>, image: &str) -> Result<(), Error> {
    let records = firmware::parse(image).map_err(Error::Firmware)?;
    let handle = claim(device)?;
    let write = |address: u16, data: &[u8]| {
        handle.write_control(
            VENDOR_OUT,
            protocol::FIRMWARE_LOAD,
            address,
            0,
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
        Ok(_) | Err(rusb::Error::Io | rusb::Error::NoDevice | rusb::Error::Pipe) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn is_current(found: &Found) -> bool {
    found
        .version
        .is_some_and(|version| version >= firmware::VERSION)
}

pub struct Hantek6022 {
    handle: DeviceHandle<GlobalContext>,
    model: Model,
    version: u16,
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
        let handle = loop {
            match claim(&found.device) {
                Ok(handle) => break handle,
                Err(Error::Usb(rusb::Error::Access | rusb::Error::Busy | rusb::Error::Io))
                    if Instant::now() < deadline =>
                {
                    thread::sleep(REENUMERATION_POLL)
                }
                Err(error) => return Err(error),
            }
        };

        let descriptor = found.device.device_descriptor()?;
        let serial = descriptor
            .serial_number_string_index()
            .and_then(|index| handle.read_string_descriptor_ascii(index).ok())
            .unwrap_or_default();
        let mut device = Self {
            handle,
            model: found.model,
            version: found.version.unwrap_or(firmware::VERSION),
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
    /// The device refuses a byte it can do nothing with: that is a `Pipe`
    /// error.
    fn request(&self, request: u8, byte: u8) -> Result<(), Error> {
        let mut attempt = 0;
        loop {
            attempt += 1;
            match self
                .handle
                .write_control(VENDOR_OUT, request, 0, 0, &[byte], CONTROL_TIMEOUT)
            {
                Ok(_) => return Ok(()),
                Err(rusb::Error::Timeout) if attempt < CONTROL_ATTEMPTS => {
                    log::warn!("request {:#04x} timed out, once more", request);
                }
                Err(error) => return Err(error.into()),
            }
        }
    }

    fn read_calibration(&self) -> Result<Calibration, Error> {
        let mut bytes = [0u8; calibration::LENGTH];
        let read = self.handle.read_control(
            VENDOR_IN,
            protocol::EEPROM,
            calibration::ADDRESS,
            0,
            &mut bytes,
            CONTROL_TIMEOUT,
        )?;
        if read != bytes.len() {
            log::warn!("calibration: {} bytes of {}", read, bytes.len());
            return Ok(Calibration::default());
        }
        log::debug!("calibration: {:02x?}", bytes);
        Ok(Calibration::from_eeprom(&bytes))
    }

    /// Sets the gain of a channel, 0 or 1, to that of a scale.
    pub fn set_scale(&self, channel: usize, scale: Scale) -> Result<(), Error> {
        let request = if channel == 0 {
            protocol::SET_GAIN_CH1
        } else {
            protocol::SET_GAIN_CH2
        };
        self.request(request, scale.gain())
    }

    /// Sets the rate of each channel, by its byte: see `protocol::RATES`.
    pub fn set_sample_rate(&self, id: u8) -> Result<(), Error> {
        self.request(protocol::SET_SAMPLE_RATE, id)
    }

    /// One channel, which is channel 1, or both. There is no channel 2
    /// alone: it is both, with every other byte left out.
    pub fn set_channels(&self, channels: u8) -> Result<(), Error> {
        self.request(protocol::SET_CHANNELS, channels.clamp(1, 2))
    }

    /// Does something only on a device modified for AC coupling. Others are
    /// DC whatever they are told.
    pub fn set_coupling(&self, ch1_dc: bool, ch2_dc: bool) -> Result<(), Error> {
        self.request(
            protocol::SET_COUPLING,
            protocol::coupling_byte(ch1_dc, ch2_dc),
        )
    }

    /// Sets the square on the calibration output to the nearest frequency
    /// it can have, and tells which that is.
    pub fn set_cal_frequency(&self, hz: u32) -> Result<u32, Error> {
        let (byte, set) = protocol::cal_frequency_byte(hz).ok_or(Error::CalFrequency(hz))?;
        self.request(protocol::SET_CAL_FREQUENCY, byte)?;
        Ok(set)
    }

    /// Empties what is waiting to be read and starts to sample. What is
    /// read next begins with channel 1.
    pub fn start(&self) -> Result<(), Error> {
        self.request(protocol::START_STOP, 1)
    }

    pub fn stop(&self) -> Result<(), Error> {
        self.request(protocol::START_STOP, 0)
    }

    /// Reads samples: bytes of 0 to 255 with 128 for 0 V, those of channel
    /// 1 and 2 in turn if it is both. Tells how many there were; with a
    /// timeout that is all that came until then.
    ///
    /// Ask for a multiple of 512, the size of a packet. Samples that are
    /// not read in time are lost and nothing tells: one long read has no
    /// gaps where many short ones may.
    pub fn read(&self, samples: &mut [u8], timeout: Duration) -> Result<usize, Error> {
        Ok(self
            .handle
            .read_bulk(protocol::ENDPOINT, samples, timeout)?)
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
        let _ = self.handle.release_interface(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(bcd(rusb::Version::from_bcd(0x0210)), 0x0210);
        assert_eq!(bcd(rusb::Version::from_bcd(0x0204)), 0x0204);
        assert_eq!(bcd(rusb::Version::from_bcd(0x1234)), 0x1234);
    }
}
