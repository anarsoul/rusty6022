//! The Hantek DSO-6022BE, DSO-6022BL and Voltcraft DSO-2020 over USB, with
//! the open firmware of Ho-Ro. `docs/hantek6022_protocol.md` tells what is
//! known of the device; the sections named in the comments are those of it.
//!
//! The device gives the bytes of its ADC and nothing else: `decimate`
//! makes the samples of a time base of them, and `trigger` finds the
//! trigger in those.

pub mod calibration;
pub mod decimate;
pub mod device;
pub mod firmware;
pub mod protocol;
pub mod trigger;

pub use calibration::Calibration;
pub use device::{Error, Hantek6022, Model, Stage};
pub use protocol::{Sampling, Scale};
