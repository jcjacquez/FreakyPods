//! Decides *when* to show the popup and the low-battery notification.
//! Pure state machines, so the rules are unit-tested without any UI.

use crate::{Battery, PodsStatus};

/// Fires once each time the case lid opens with the buds inside.
///
/// The lid bit is only meaningful while the case is reporting (case battery
/// present) and no bud is worn; outside that it is ignored, so a stray bit
/// while you are wearing the buds never pops the window.
#[derive(Debug, Default)]
pub struct LidWatcher {
    was_open: bool,
}

impl LidWatcher {
    /// Returns `true` on the transition to "lid open".
    pub fn update(&mut self, status: Option<&PodsStatus>) -> bool {
        let open = status.is_some_and(|s| {
            s.lid_open && s.case.is_some() && !s.left_in_ear && !s.right_in_ear
        });
        let fired = open && !self.was_open;
        self.was_open = open;
        fired
    }
}

/// Levels at which to warn, highest first.
pub const LOW_BATTERY_LEVELS: [u8; 2] = [20, 10];
/// Battery has to climb this far above a level before it can warn again,
/// so a reading that flips between 20 % and 30 % warns only once.
const REARM_MARGIN: u8 = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LowBatteryAlert {
    /// The level that was crossed (20 or 10).
    pub level: u8,
    /// The lowest bud reading that triggered it.
    pub percent: u8,
}

/// Warns when the lowest bud that is not charging drops to 20 %, then 10 %.
#[derive(Debug, Default)]
pub struct LowBatteryWatcher {
    /// Index into `LOW_BATTERY_LEVELS` of the next level to warn at.
    next: usize,
}

impl LowBatteryWatcher {
    pub fn update(&mut self, status: Option<&PodsStatus>) -> Option<LowBatteryAlert> {
        let s = status?;
        let buds = [s.left, s.right];
        let draining: Vec<Battery> = buds.into_iter().flatten().filter(|b| !b.charging).collect();

        if draining.is_empty() {
            // Both buds charging (or unknown): start over once they are back out.
            if buds.iter().flatten().any(|b| b.charging) {
                self.next = 0;
            }
            return None;
        }
        let lowest = draining.iter().map(|b| b.percent).min()?;

        // Re-arm levels the battery has recovered from.
        while self.next > 0 && lowest >= LOW_BATTERY_LEVELS[self.next - 1] + REARM_MARGIN {
            self.next -= 1;
        }

        let mut alert = None;
        while let Some(&level) = LOW_BATTERY_LEVELS.get(self.next) {
            if lowest > level {
                break;
            }
            // Skip straight to the lowest crossed level: one warning, not two.
            alert = Some(LowBatteryAlert { level, percent: lowest });
            self.next += 1;
        }
        alert
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Model;

    fn pods(left: Option<(u8, bool)>, right: Option<(u8, bool)>) -> PodsStatus {
        let b = |v: Option<(u8, bool)>| v.map(|(percent, charging)| Battery { percent, charging });
        PodsStatus {
            model: Model::AirPodsPro,
            left: b(left),
            right: b(right),
            case: None,
            left_in_ear: true,
            right_in_ear: true,
            lid_open: false,
            broadcaster_is_left: true,
            color: 0,
        }
    }

    fn in_case(lid_open: bool) -> PodsStatus {
        PodsStatus {
            case: Some(Battery { percent: 80, charging: false }),
            left_in_ear: false,
            right_in_ear: false,
            lid_open,
            ..pods(Some((90, true)), Some((90, true)))
        }
    }

    #[test]
    fn lid_fires_once_per_opening() {
        let mut w = LidWatcher::default();
        assert!(!w.update(Some(&in_case(false))));
        assert!(w.update(Some(&in_case(true))));
        assert!(!w.update(Some(&in_case(true))));
        assert!(!w.update(Some(&in_case(false))));
        assert!(w.update(Some(&in_case(true))));
    }

    #[test]
    fn lid_ignored_while_worn_or_case_unknown() {
        let mut w = LidWatcher::default();
        let mut worn = pods(Some((70, false)), Some((70, false)));
        worn.lid_open = true; // as in the real capture: bit clear, case away
        assert!(!w.update(Some(&worn)));
        assert!(!w.update(None));
    }

    #[test]
    fn warns_at_20_then_10() {
        let mut w = LowBatteryWatcher::default();
        assert_eq!(w.update(Some(&pods(Some((30, false)), Some((40, false))))), None);
        assert_eq!(
            w.update(Some(&pods(Some((20, false)), Some((40, false))))),
            Some(LowBatteryAlert { level: 20, percent: 20 })
        );
        assert_eq!(w.update(Some(&pods(Some((20, false)), Some((40, false))))), None);
        assert_eq!(w.update(Some(&pods(Some((30, false)), Some((40, false))))), None, "flicker does not re-warn");
        assert_eq!(
            w.update(Some(&pods(Some((10, false)), Some((30, false))))),
            Some(LowBatteryAlert { level: 10, percent: 10 })
        );
        assert_eq!(w.update(Some(&pods(Some((0, false)), Some((30, false))))), None);
    }

    #[test]
    fn jumping_past_both_levels_warns_once() {
        let mut w = LowBatteryWatcher::default();
        assert_eq!(
            w.update(Some(&pods(Some((10, false)), None))),
            Some(LowBatteryAlert { level: 10, percent: 10 })
        );
        assert_eq!(w.update(Some(&pods(Some((10, false)), None))), None);
    }

    #[test]
    fn charging_buds_are_ignored_and_rearm() {
        let mut w = LowBatteryWatcher::default();
        assert!(w.update(Some(&pods(Some((20, false)), None))).is_some());
        // One bud charging, the other fine: no warning from the charging one.
        assert_eq!(w.update(Some(&pods(Some((10, true)), Some((50, false))))), None);
        // Both charging: re-arm, so the next drain warns again.
        assert_eq!(w.update(Some(&pods(Some((10, true)), Some((10, true))))), None);
        assert!(w.update(Some(&pods(Some((20, false)), None))).is_some());
    }

    #[test]
    fn recovery_rearms() {
        let mut w = LowBatteryWatcher::default();
        assert!(w.update(Some(&pods(Some((20, false)), None))).is_some());
        assert_eq!(w.update(Some(&pods(Some((40, false)), None))), None);
        assert!(w.update(Some(&pods(Some((20, false)), None))).is_some());
    }
}
