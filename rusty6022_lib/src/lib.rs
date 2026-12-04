//! The Hantek DSO-6022BE, DSO-6022BL and Voltcraft DSO-2020 over USB, with
//! the open firmware of Ho-Ro. `docs/hantek6022_protocol.md` tells what is
//! known of the device; the sections named in the comments are those of it.

pub mod calibration;
pub mod device;
pub mod firmware;
pub mod protocol;

pub use calibration::Calibration;
pub use device::{Error, Hantek6022, Model, Stage};
pub use protocol::{Sampling, Scale};
