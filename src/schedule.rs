//! Daily start/stop times, quick sleep timer, Windows autostart.
//! spec://vibe#schedule
use chrono::{NaiveDate, NaiveTime};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum StopAction {
    /// Fade out and stop playback.
    #[default]
    Silence,
    /// Fade out, then put the PC to sleep.
    Sleep,
    /// Fade out, then shut the PC down.
    Shutdown,
}

impl StopAction {
    pub const ALL: [StopAction; 3] = [StopAction::Silence, StopAction::Sleep, StopAction::Shutdown];
    pub fn key(self) -> &'static str {
        match self {
            StopAction::Silence => "silence",
            StopAction::Sleep => "sleep",
            StopAction::Shutdown => "shutdown",
        }
    }
    pub fn from_key(k: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.key() == k)
    }
}

/// "HH:MM" → time.
pub fn parse_hm(s: &str) -> Option<NaiveTime> {
    let (h, m) = s.trim().split_once(':')?;
    NaiveTime::from_hms_opt(h.trim().parse().ok()?, m.trim().parse().ok()?, 0)
}

/// Fires once per day at `at` (within a 2-minute window, so a missed tick
/// still triggers but a late app start doesn't fire hours later).
#[derive(Clone, Debug, Default)]
pub struct Daily {
    last_fired: Option<NaiveDate>,
}

impl Daily {
    pub fn due(&mut self, now_date: NaiveDate, now: NaiveTime, at: NaiveTime) -> bool {
        if self.last_fired == Some(now_date) {
            return false;
        }
        let d = (now - at).num_seconds();
        if (0..120).contains(&d) {
            self.last_fired = Some(now_date);
            return true;
        }
        false
    }
}

/// Smooth volume ramp used for "fade in at start time" and "fade out to sleep".
#[derive(Clone, Copy, Debug)]
pub struct Fade {
    from: f32,
    to: f32,
    start: Instant,
    dur: Duration,
}

impl Fade {
    pub fn new(from: f32, to: f32, dur: Duration) -> Self {
        Self { from, to, start: Instant::now(), dur }
    }
    /// (gain, finished)
    pub fn value(&self) -> (f32, bool) {
        let t = (self.start.elapsed().as_secs_f32() / self.dur.as_secs_f32().max(0.001)).min(1.0);
        // equal-loudness-ish curve
        let s = t * t * (3.0 - 2.0 * t);
        (self.from + (self.to - self.from) * s, t >= 1.0)
    }
}

/// Put the PC to sleep / shut it down (Windows).
pub fn run_power_action(a: StopAction) {
    #[cfg(target_os = "windows")]
    {
        let res = match a {
            StopAction::Silence => return,
            // SetSuspendState(hibernate=0, force=1, disableWake=0)
            StopAction::Sleep => {
                std::process::Command::new("rundll32.exe").args(["powrprof.dll,SetSuspendState", "0,1,0"]).spawn()
            }
            // 30 s grace period: `shutdown /a` cancels
            StopAction::Shutdown => std::process::Command::new("shutdown").args(["/s", "/t", "30"]).spawn(),
        };
        if let Err(e) = res {
            tracing::warn!(%e, ?a, "power action failed");
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = a;
}

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "iridium";
pub const AUTOSTART_ARG: &str = "--autostart";

/// Register/unregister start with Windows (current user, no admin rights).
pub fn set_autostart(on: bool) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use winreg::enums::{HKEY_CURRENT_USER, KEY_SET_VALUE};
        let hkcu = winreg::RegKey::predef(HKEY_CURRENT_USER);
        let key = hkcu.open_subkey_with_flags(RUN_KEY, KEY_SET_VALUE).map_err(|e| e.to_string())?;
        if on {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            key.set_value(RUN_VALUE, &format!("\"{}\" {AUTOSTART_ARG}", exe.display())).map_err(|e| e.to_string())
        } else {
            match key.delete_value(RUN_VALUE) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(e.to_string()),
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = on;
        Err("autostart is Windows-only".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_times() {
        assert_eq!(parse_hm("08:45"), NaiveTime::from_hms_opt(8, 45, 0));
        assert_eq!(parse_hm(" 1:05 "), NaiveTime::from_hms_opt(1, 5, 0));
        assert_eq!(parse_hm("25:00"), None);
        assert_eq!(parse_hm("noon"), None);
    }

    #[test]
    fn daily_fires_once_in_window() {
        let d = NaiveDate::from_ymd_opt(2026, 11, 27).unwrap();
        let at = NaiveTime::from_hms_opt(1, 0, 0).unwrap();
        let mut s = Daily::default();
        assert!(!s.due(d, NaiveTime::from_hms_opt(0, 59, 59).unwrap(), at));
        assert!(s.due(d, NaiveTime::from_hms_opt(1, 0, 30).unwrap(), at));
        assert!(!s.due(d, NaiveTime::from_hms_opt(1, 1, 0).unwrap(), at), "only once a day");
        let next = d.succ_opt().unwrap();
        assert!(!s.due(next, NaiveTime::from_hms_opt(3, 0, 0).unwrap(), at), "late start must not fire");
        assert!(s.due(next, NaiveTime::from_hms_opt(1, 1, 59).unwrap(), at));
    }

    #[test]
    fn fade_reaches_target() {
        let f = Fade::new(1.0, 0.0, Duration::from_millis(1));
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(f.value(), (0.0, true));
        assert_eq!(StopAction::from_key("sleep"), Some(StopAction::Sleep));
    }
}
