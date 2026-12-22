//! Decides when taking a bud out should pause, and putting it back resume.

use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaAction {
    Pause,
    /// Resume only what we paused; the media layer remembers what that was.
    Resume,
}

/// Where a reading came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EarSource {
    /// Bluetooth broadcasts: a little late, and the two buds can disagree.
    Broadcast,
    /// The AirPods' own reports over the control channel.
    Channel,
}

impl EarSource {
    /// A bud must read as back in for this long before we resume. Pausing is
    /// immediate: if two readings disagree, we end up paused, not flapping.
    fn settle(self) -> Duration {
        match self {
            Self::Broadcast => Duration::from_secs(1),
            Self::Channel => Duration::from_millis(300),
        }
    }
}

/// After this long, putting a bud in no longer restarts old audio.
const RESUME_WINDOW: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, Default)]
pub struct EarWatcher {
    /// Buds in ear at the last update, and who said so; `None` until we have
    /// seen the AirPods.
    last: Option<(EarSource, u8)>,
    paused_at: Option<Instant>,
    back_in_since: Option<Instant>,
}

impl EarWatcher {
    /// When to call `update` again even if nothing was received.
    pub fn deadline(&self) -> Option<Instant> {
        let (source, _) = self.last?;
        Some(self.back_in_since? + source.settle())
    }

    /// Feed the number of buds in an ear. Call for every reading, changed or
    /// not, and at `deadline`.
    pub fn update(&mut self, reading: Option<(EarSource, u8)>, now: Instant) -> Option<MediaAction> {
        let Some((source, worn)) = reading else {
            // Out of range or in the closed case: not a removal, start over.
            *self = Self::default();
            return None;
        };
        let (last_source, before) = self.last.replace((source, worn))?;
        if last_source != source {
            // The two sources can lag each other, so a difference between
            // them does not mean a bud moved.
            self.back_in_since = None;
            return None;
        }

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
        if self.back_in_since.is_some_and(|t| now.duration_since(t) >= source.settle()) {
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
    use EarSource::{Broadcast, Channel};

    fn worn(left: bool, right: bool) -> (EarSource, u8) {
        (Broadcast, u8::from(left) + u8::from(right))
    }

    /// Feeds (milliseconds, left, right) and collects the actions.
    fn run(steps: &[(u64, bool, bool)]) -> Vec<(u64, MediaAction)> {
        let (mut w, start) = (EarWatcher::default(), Instant::now());
        steps
            .iter()
            .filter_map(|&(ms, l, r)| {
                w.update(Some(worn(l, r)), start + Duration::from_millis(ms)).map(|a| (ms, a))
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
        w.update(Some(worn(true, true)), t);
        assert_eq!(w.update(None, t), None);
        assert_eq!(w.update(Some(worn(false, false)), t), None);
    }

    #[test]
    fn channel_resumes_sooner_and_on_its_own_timer() {
        let (mut w, t) = (EarWatcher::default(), Instant::now());
        let at = |ms| t + Duration::from_millis(ms);
        w.update(Some((Channel, 2)), at(0));
        assert_eq!(w.update(Some((Channel, 1)), at(1000)), Some(Pause));
        assert_eq!(w.deadline(), None);
        assert_eq!(w.update(Some((Channel, 2)), at(3000)), None);
        assert_eq!(w.deadline(), Some(at(3300)));
        assert_eq!(w.update(Some((Channel, 2)), at(3300)), Some(Resume));
        assert_eq!(w.deadline(), None);
    }

    #[test]
    fn switching_source_is_not_a_removal() {
        let (mut w, t) = (EarWatcher::default(), Instant::now());
        w.update(Some((Broadcast, 2)), t);
        assert_eq!(w.update(Some((Channel, 1)), t), None);
        assert_eq!(w.update(Some((Channel, 0)), t), Some(Pause));
        assert_eq!(w.update(Some((Broadcast, 2)), t), None);
        assert_eq!(w.deadline(), None, "nor a return");
    }
}
