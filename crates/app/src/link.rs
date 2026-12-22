//! The AAP channel to the AirPods, behind a small interface so the UI does
//! not care how the bytes get there.
//!
//! - [`crate::driver::start`]: the real channel, through the kernel driver.
//! - [`SimulatedLink`]: pretend AirPods for `--demo` and UI work.

use freakypods_core::Model;
use freakypods_core::aap::{Session, SimulatedAirPods};

/// Receives everything that happens on the channel. Called from any thread.
pub type OnEvent = Box<dyn FnMut(LinkEvent) + Send>;

pub enum LinkEvent {
    /// The channel is open; the link sends the opening packets itself.
    Up { link: Box<dyn Link>, model: Option<Model> },
    /// There is no channel. It may come back with another `Up`.
    Down(LinkError),
    /// The AirPods sent a packet.
    Packet(Vec<u8>),
}

pub trait Link: Send {
    /// Send one AAP packet to the AirPods.
    fn send(&mut self, packet: &[u8]) -> Result<(), LinkError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkError {
    /// The FreakyPods driver is not installed.
    DriverMissing,
    /// The driver is there, but no AirPods are connected to this PC.
    NotConnected,
    Io(String),
}

impl std::fmt::Display for LinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::DriverMissing => write!(f, "needs the FreakyPods driver"),
            Self::NotConnected => write!(f, "AirPods not connected"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for LinkError {}

/// Answers like real AirPods would, synchronously.
pub struct SimulatedLink {
    buds: SimulatedAirPods,
    on_event: OnEvent,
}

impl SimulatedLink {
    pub fn connect(on_event: OnEvent) -> Result<Box<dyn Link>, LinkError> {
        let mut link = SimulatedLink { buds: SimulatedAirPods::default(), on_event };
        for packet in Session::opening_packets() {
            link.send(packet)?;
        }
        Ok(Box::new(link))
    }
}

impl Link for SimulatedLink {
    fn send(&mut self, packet: &[u8]) -> Result<(), LinkError> {
        for reply in self.buds.handle(packet) {
            (self.on_event)(LinkEvent::Packet(reply));
        }
        Ok(())
    }
}
