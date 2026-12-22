//! Platform-independent pieces of FreakyPods.
//!
//! Nothing here touches Bluetooth directly: the platform layer hands us the
//! bytes of an Apple (company ID `0x004C`) manufacturer-data section, and we
//! turn them into a [`PodsStatus`].

pub mod aap;
pub mod alerts;
pub mod ear;
pub mod model;
pub mod proximity;
pub mod tracker;

pub use alerts::{LidWatcher, LowBatteryAlert, LowBatteryWatcher};
pub use ear::{EarSource, EarWatcher, MediaAction};
pub use model::Model;
pub use proximity::{Battery, PodsStatus, parse_proximity_pairing};
pub use tracker::Tracker;

/// Bluetooth SIG company identifier assigned to Apple.
pub const APPLE_COMPANY_ID: u16 = 0x004C;
