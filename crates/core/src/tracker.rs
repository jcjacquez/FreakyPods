//! Picks "your" AirPods out of every proximity-pairing broadcast in range.
//!
//! Advertisements use rotating random addresses, so until we can resolve them
//! with keys from AAP (phase 3) we use a heuristic: keep only strong signals
//! (your buds are on your head or next to the PC), optionally only one model,
//! and forget a device that has gone quiet.

use std::time::{Duration, Instant};

use crate::{Model, PodsStatus};

#[derive(Debug, Clone)]
pub struct TrackerConfig {
    /// Ignore advertisements weaker than this (dBm). Buds worn while sitting
    /// at the PC were measured at -62..-82 dBm, so the cut-off is generous;
    /// the "stick to the current device" rule keeps neighbours' pods out.
    pub min_rssi: i16,
    /// Only accept this model, if set.
    pub pinned_model: Option<Model>,
    /// Drop the device after this long without an advertisement.
    pub stale_after: Duration,
}

impl Default for TrackerConfig {
    fn default() -> Self {
        Self {
            min_rssi: -85,
            pinned_model: None,
            stale_after: Duration::from_secs(20),
        }
    }
}

#[derive(Debug, Clone)]
struct Seen {
    status: PodsStatus,
    rssi: i16,
    at: Instant,
}

#[derive(Debug, Default)]
pub struct Tracker {
    config: TrackerConfig,
    current: Option<Seen>,
}

impl Tracker {
    pub fn new(config: TrackerConfig) -> Self {
        Self { config, current: None }
    }

    /// Feed one parsed advertisement. Returns `true` if the displayed status changed.
    pub fn observe(&mut self, status: PodsStatus, rssi: i16, now: Instant) -> bool {
        if rssi < self.config.min_rssi {
            return false;
        }
        if let Some(pinned) = self.config.pinned_model {
            if status.model != pinned {
                return false;
            }
        }
        self.expire(now);

        // Keep the current device unless a different model is clearly closer,
        // so two people's AirPods in one room do not flicker back and forth.
        if let Some(cur) = &self.current {
            if cur.status.model != status.model && rssi < cur.rssi + 10 {
                return false;
            }
        }

        let changed = self.current.as_ref().map(|c| comparable(&c.status) != comparable(&status)).unwrap_or(true);
        self.current = Some(Seen { status, rssi, at: now });
        changed
    }

    /// Forget the device if it went quiet. Returns `true` if it was dropped.
    pub fn expire(&mut self, now: Instant) -> bool {
        let stale = self
            .current
            .as_ref()
            .is_some_and(|c| now.duration_since(c.at) > self.config.stale_after);
        if stale {
            self.current = None;
        }
        stale
    }

    pub fn current(&self) -> Option<&PodsStatus> {
        self.current.as_ref().map(|c| &c.status)
    }
}

/// Ignore which pod happened to broadcast: it alternates and is not user-visible.
fn comparable(s: &PodsStatus) -> PodsStatus {
    PodsStatus {
        broadcaster_is_left: false,
        ..s.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_proximity_pairing;

    fn status(model: [u8; 2], pods: u8) -> PodsStatus {
        let mut v = vec![0x07, 0x19, 0x01, model[0], model[1], 0x20, pods, 0x05, 0x00, 0x00, 0x00];
        v.extend_from_slice(&[0; 16]);
        parse_proximity_pairing(&v).unwrap()
    }

    #[test]
    fn ignores_weak_signals() {
        let mut t = Tracker::default();
        let now = Instant::now();
        assert!(!t.observe(status([0x0E, 0x20], 0x88), -95, now));
        assert!(t.current().is_none());
        assert!(t.observe(status([0x0E, 0x20], 0x88), -45, now));
        assert!(t.current().is_some());
    }

    #[test]
    fn reports_change_only_when_status_differs() {
        let mut t = Tracker::default();
        let now = Instant::now();
        assert!(t.observe(status([0x0E, 0x20], 0x88), -45, now));
        assert!(!t.observe(status([0x0E, 0x20], 0x88), -45, now));
        assert!(t.observe(status([0x0E, 0x20], 0x87), -45, now));
    }

    #[test]
    fn sticks_to_current_model_unless_other_is_much_closer() {
        let mut t = Tracker::default();
        let now = Instant::now();
        t.observe(status([0x0E, 0x20], 0x88), -50, now);
        assert!(!t.observe(status([0x14, 0x20], 0x55), -45, now));
        assert_eq!(t.current().unwrap().model, Model::AirPodsPro);
        assert!(t.observe(status([0x14, 0x20], 0x55), -35, now));
        assert_eq!(t.current().unwrap().model, Model::AirPodsPro2);
    }

    #[test]
    fn pinned_model_filters_others() {
        let mut t = Tracker::new(TrackerConfig {
            pinned_model: Some(Model::AirPodsPro2),
            ..Default::default()
        });
        let now = Instant::now();
        assert!(!t.observe(status([0x0E, 0x20], 0x88), -30, now));
        assert!(t.observe(status([0x14, 0x20], 0x88), -50, now));
    }

    #[test]
    fn expires_quiet_devices() {
        let mut t = Tracker::default();
        let now = Instant::now();
        t.observe(status([0x0E, 0x20], 0x88), -45, now);
        assert!(!t.expire(now + Duration::from_secs(5)));
        assert!(t.expire(now + Duration::from_secs(30)));
        assert!(t.current().is_none());
    }
}
