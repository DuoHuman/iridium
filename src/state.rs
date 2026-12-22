//! Playback state, session clock and the Studio draft. spec://vibe#gui-redesign
//! Slint-free: the windows only render what is here.

use std::time::{Duration, Instant};
use vibe_engine::Target;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Transport {
    Playing,
    Paused,
    Stopped,
}

impl Transport {
    pub fn index(self) -> i32 {
        match self {
            Transport::Playing => 0,
            Transport::Paused => 1,
            Transport::Stopped => 2,
        }
    }
}

/// Session time: runs while playing, holds on pause, resets on stop.
#[derive(Clone, Debug, Default)]
pub struct SessionClock {
    acc: Duration,
    since: Option<Instant>,
}

impl SessionClock {
    pub fn on_transport(&mut self, t: Transport, now: Instant) {
        match t {
            Transport::Playing => {
                if self.since.is_none() {
                    self.since = Some(now);
                }
            }
            Transport::Paused => {
                if let Some(s) = self.since.take() {
                    self.acc += now.saturating_duration_since(s);
                }
            }
            Transport::Stopped => {
                self.since = None;
                self.acc = Duration::ZERO;
            }
        }
    }

    pub fn elapsed(&self, now: Instant) -> Duration {
        self.acc + self.since.map_or(Duration::ZERO, |s| now.saturating_duration_since(s))
    }

    pub fn text(&self, now: Instant) -> String {
        let s = self.elapsed(now).as_secs();
        format!("{:02}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    }
}

/// Studio draft: which saved world it started from. The live values are the
/// director's target; the draft is dirty when they differ from the base.
#[derive(Clone, Debug)]
pub struct Draft {
    pub base_id: String,
    pub base: Target,
}

// saved presets are rounded to 0.01, so a restored session must not look edited
const EPS: f32 = 0.011;

/// Whether `cur` differs from `base` in anything a saved world stores.
/// The mode is excluded (the user's mode lock is a global setting), the time
/// of day too when it follows the clock.
pub fn differs(base: &Target, cur: &Target, tod_follows_clock: bool) -> bool {
    let f = |a: f32, b: f32| (a - b).abs() > EPS;
    let w_sum = |t: &Target| t.weights.iter().map(|w| w.max(0.0)).sum::<f32>().max(1e-6);
    let (sb, sc) = (w_sum(base), w_sum(cur));
    base.weights.iter().zip(cur.weights.iter()).any(|(a, b)| f(a / sb, b / sc))
        || base.overrides.iter().zip(cur.overrides.iter()).any(|(a, b)| match (a, b) {
            (None, None) => false,
            (Some(x), Some(y)) => f(*x, *y),
            _ => true,
        })
        || base.animate.iter().zip(cur.animate.iter()).any(|(a, b)| f(*a, *b))
        || base.distance.iter().zip(cur.distance.iter()).any(|(a, b)| f(*a, *b))
        || (0..base.activity.len().max(cur.activity.len()))
            .any(|i| f(base.activity.get(i).copied().unwrap_or(0.0), cur.activity.get(i).copied().unwrap_or(0.0)))
        || f(base.variety, cur.variety)
        || (!tod_follows_clock && base.tod != cur.tod)
}

/// Ask before replacing the world only when the user actually edited it in
/// the Studio (a restored session or a dock knob alone never asks).
pub fn confirm_leave(dirty: bool, studio_touched: bool, has_world: bool) -> bool {
    dirty && studio_touched && has_world
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibe_engine::TimeOfDay;

    #[test]
    fn session_clock_runs_holds_resets() {
        let t0 = Instant::now();
        let mut c = SessionClock::default();
        c.on_transport(Transport::Playing, t0);
        assert_eq!(c.elapsed(t0 + Duration::from_secs(10)).as_secs(), 10);
        c.on_transport(Transport::Paused, t0 + Duration::from_secs(10));
        assert_eq!(c.elapsed(t0 + Duration::from_secs(100)).as_secs(), 10, "holds on pause");
        c.on_transport(Transport::Playing, t0 + Duration::from_secs(100));
        // repeated Play (e.g. from every repaint) must not restart the clock
        c.on_transport(Transport::Playing, t0 + Duration::from_secs(105));
        assert_eq!(c.elapsed(t0 + Duration::from_secs(110)).as_secs(), 20);
        assert_eq!(c.text(t0 + Duration::from_secs(110)), "00:00:20");
        c.on_transport(Transport::Stopped, t0 + Duration::from_secs(110));
        assert_eq!(c.elapsed(t0 + Duration::from_secs(200)).as_secs(), 0, "resets on stop");
        c.on_transport(Transport::Playing, t0);
        assert_eq!(c.text(t0 + Duration::from_secs(3 * 3600 + 62)), "03:01:02");
    }

    #[test]
    fn leave_dialog_only_after_studio_edits() {
        assert!(!confirm_leave(true, false, true), "restored session differs, but nothing edited");
        assert!(!confirm_leave(false, true, true), "edited back to the saved values");
        assert!(!confirm_leave(true, true, false), "no saved world to leave");
        assert!(confirm_leave(true, true, true));
    }

    #[test]
    fn draft_dirty_detection() {
        let base = Target::default_for(3);
        let mut cur = base.clone();
        assert!(!differs(&base, &cur, false));
        cur.weights[0] = 2.0; // same proportions → not a change
        assert!(!differs(&base, &cur, false));
        cur.weights[1] = 0.5;
        assert!(differs(&base, &cur, false));
        let mut cur = base.clone();
        cur.overrides[2] = Some(0.4);
        assert!(differs(&base, &cur, false), "new override");
        let mut cur = base.clone();
        cur.activity[1] = 0.003;
        assert!(!differs(&base, &cur, false), "below tolerance");
        cur.activity[1] = 0.2;
        assert!(differs(&base, &cur, false));
        let mut cur = base.clone();
        cur.mode = vibe_engine::Mode::Samples;
        assert!(!differs(&base, &cur, false), "mode lock is not a draft edit");
        cur.tod = TimeOfDay::Night;
        assert!(differs(&base, &cur, false));
        assert!(!differs(&base, &cur, true), "time of day from the clock is not an edit");
    }
}
