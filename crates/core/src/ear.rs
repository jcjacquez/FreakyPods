//! Decides when taking a bud out should pause, and putting it back resume.

use std::time::{Duration, Instant};

use crate::PodsStatus;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaAction {
    Pause,
    /// Resume only what we paused; the media layer remembers what that was.
    Resume,
}

/// A bud must read as back in for this long before we resume. Pausing is
/// immediate: if two broadcasts disagree, we end up paused, not flapping.
const RESUME_SETTLE: Duration = Duration::from_secs(1);
/// After this long, putting a bud in no longer restarts old audio.
const RESUME_WINDOW: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, Default)]
pub struct EarWatcher {
    /// Buds in ear at the last update; `None` until we have seen the AirPods.
    worn: Option<u8>,
    paused_at: Option<Instant>,
    back_in_since: Option<Instant>,
}

impl EarWatcher {
    /// Call for every advertisement, changed or not, so the settle time runs.
    pub fn update(&mut self, status: Option<&PodsStatus>, now: Instant) -> Option<MediaAction> {
        let Some(s) = status else {
            // Out of range or in the closed case: not a removal, start over.
            *self = Self::default();
            return None;
        };
        let worn = u8::from(s.left_in_ear) + u8::from(s.right_in_ear);
        let before = self.worn.replace(worn)?;

        if worn < before {
            self.paused_at = Some(now);
            self.back_in_since = None;
            return Some(MediaAction::Pause);
        }
        if worn > before && self.paused_at.is_some() {
            self.back_in_since = Some(now);
        }
        if self.paused_at.is_some_and(|t| now.duration_since(t) > RESUME_WINDOW) {
            self.paused_at = None;
            self.back_in_since = None;
        }
        if self.back_in_since.is_some_and(|t| now.duration_since(t) >= RESUME_SETTLE) {
            self.paused_at = None;
            self.back_in_since = None;
            return Some(MediaAction::Resume);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Model;

    fn worn(left: bool, right: bool) -> PodsStatus {
        PodsStatus {
            model: Model::AirPodsPro3,
            left: None,
            right: None,
            case: None,
            left_in_ear: left,
            right_in_ear: right,
            lid_open: false,
            broadcaster_is_left: true,
            color: 0,
        }
    }

    /// Feeds (milliseconds, left, right) and collects the actions.
    fn run(steps: &[(u64, bool, bool)]) -> Vec<(u64, MediaAction)> {
        let (mut w, start) = (EarWatcher::default(), Instant::now());
        steps
            .iter()
            .filter_map(|&(ms, l, r)| {
                w.update(Some(&worn(l, r)), start + Duration::from_millis(ms)).map(|a| (ms, a))
            })
            .collect()
    }

    use MediaAction::{Pause, Resume};

    #[test]
    fn removing_pauses_and_returning_resumes_after_settling() {
        let got = run(&[(0, true, true), (1000, false, true), (3000, true, true), (3500, true, true), (4100, true, true), (5200, true, true)]);
        assert_eq!(got, [(1000, Pause), (4100, Resume)]);
    }

    #[test]
    fn first_sighting_and_putting_buds_in_do_nothing() {
        assert_eq!(run(&[(0, false, true), (1000, false, true)]), []);
        assert_eq!(run(&[(0, false, false), (1000, true, true), (3000, true, true)]), []);
    }

    #[test]
    fn disagreeing_broadcasts_stay_paused() {
        let got = run(&[(0, true, true), (100, false, true), (600, true, true), (1100, false, true), (1600, true, true), (2100, false, true)]);
        assert!(got.iter().all(|(_, a)| *a == Pause), "{got:?}");
    }

    #[test]
    fn does_not_resume_after_the_window() {
        let late = 6 * 60 * 1000;
        assert_eq!(run(&[(0, true, true), (1000, false, true), (late, true, true), (late + 2000, true, true)]), [(1000, Pause)]);
    }

    #[test]
    fn losing_the_airpods_is_not_a_removal() {
        let (mut w, t) = (EarWatcher::default(), Instant::now());
        w.update(Some(&worn(true, true)), t);
        assert_eq!(w.update(None, t), None);
        assert_eq!(w.update(Some(&worn(false, false)), t), None);
    }
}
