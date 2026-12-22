//! The AAP channel to the AirPods, behind a small interface so the UI does
//! not care how the bytes get there.
//!
//! - [`connect_driver`]: the real channel. Windows gives apps no L2CAP API,
//!   so this will talk to the FreakyPods kernel driver once it exists. For
//!   now it always reports [`LinkError::DriverMissing`].
//! - [`SimulatedLink`]: pretend AirPods for `--demo` and UI work.

use freakypods_core::aap::SimulatedAirPods;

/// Receives every packet the AirPods send. Called from any thread.
pub type OnPacket = Box<dyn FnMut(Vec<u8>) + Send>;

pub trait Link: Send {
    /// Send one AAP packet to the AirPods.
    fn send(&mut self, packet: &[u8]) -> Result<(), LinkError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkError {
    /// The FreakyPods driver is not installed (it has not been written yet).
    DriverMissing,
    Io(String),
}

impl std::fmt::Display for LinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::DriverMissing => write!(f, "needs the FreakyPods driver"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for LinkError {}

/// Open the AAP channel through the driver.
///
/// TODO(driver): open the driver's device interface, start a reader thread
/// that feeds `on_packet`, and send packets with `DeviceIoControl`.
pub fn connect_driver(_on_packet: OnPacket) -> Result<Box<dyn Link>, LinkError> {
    Err(LinkError::DriverMissing)
}

/// Answers like real AirPods would, synchronously.
pub struct SimulatedLink {
    buds: SimulatedAirPods,
    on_packet: OnPacket,
}

impl SimulatedLink {
    pub fn connect(on_packet: OnPacket) -> Box<dyn Link> {
        Box::new(SimulatedLink { buds: SimulatedAirPods::default(), on_packet })
    }
}

impl Link for SimulatedLink {
    fn send(&mut self, packet: &[u8]) -> Result<(), LinkError> {
        for reply in self.buds.handle(packet) {
            (self.on_packet)(reply);
        }
        Ok(())
    }
}
