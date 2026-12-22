//! Sunrise / sunset (NOAA approximation) and clock-driven time of day.
//! spec://vibe#time-of-day
use chrono::{Datelike, NaiveDate};
use std::f64::consts::PI;
use vibe_engine::TimeOfDay;

/// What the sun does on a given day at a given place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SunDay {
    /// Local sunrise and sunset, minutes after local midnight.
    Normal {
        sunrise_min: f64,
        sunset_min: f64,
    },
    PolarDay,
    PolarNight,
}

/// `utc_offset_h`: local offset from UTC in hours (e.g. +3 for Moscow).
pub fn sun_day(date: NaiveDate, lat_deg: f64, lon_deg: f64, utc_offset_h: f64) -> SunDay {
    let n = date.ordinal() as f64;
    let g = 2.0 * PI / 365.0 * (n - 1.0);
    let eqtime = 229.18
        * (0.000075 + 0.001868 * g.cos()
            - 0.032077 * g.sin()
            - 0.014615 * (2.0 * g).cos()
            - 0.040849 * (2.0 * g).sin());
    let decl = 0.006918 - 0.399912 * g.cos() + 0.070257 * g.sin() - 0.006758 * (2.0 * g).cos()
        + 0.000907 * (2.0 * g).sin()
        - 0.002697 * (3.0 * g).cos()
        + 0.00148 * (3.0 * g).sin();
    let lat = lat_deg.to_radians();
    let cos_ha = (90.833f64.to_radians().cos() / (lat.cos() * decl.cos())) - lat.tan() * decl.tan();
    if cos_ha < -1.0 {
        return SunDay::PolarDay;
    }
    if cos_ha > 1.0 {
        return SunDay::PolarNight;
    }
    let ha = cos_ha.acos().to_degrees();
    let rise_utc = 720.0 - 4.0 * (lon_deg + ha) - eqtime;
    let set_utc = 720.0 - 4.0 * (lon_deg - ha) - eqtime;
    let off = utc_offset_h * 60.0;
    SunDay::Normal { sunrise_min: (rise_utc + off).rem_euclid(1440.0), sunset_min: (set_utc + off).rem_euclid(1440.0) }
}

/// Dawn = sunrise −45…+60 min, dusk = sunset −60…+45 min. `shift_min` moves both.
pub fn time_of_day(minute_of_day: f64, sun: SunDay, shift_min: f64) -> TimeOfDay {
    match sun {
        SunDay::PolarDay => TimeOfDay::Day,
        SunDay::PolarNight => TimeOfDay::Night,
        SunDay::Normal { sunrise_min, sunset_min } => {
            let (r, s) = (sunrise_min + shift_min, sunset_min + shift_min);
            let m = minute_of_day;
            if m >= r - 45.0 && m < r + 60.0 {
                TimeOfDay::Dawn
            } else if m >= r + 60.0 && m < s - 60.0 {
                TimeOfDay::Day
            } else if m >= s - 60.0 && m < s + 45.0 {
                TimeOfDay::Dusk
            } else {
                TimeOfDay::Night
            }
        }
    }
}

/// Rough default location from the UTC offset (longitude of the zone's centre,
/// mid latitude) — the user can enter real coordinates in settings.
pub fn default_location(utc_offset_h: f64) -> (f64, f64) {
    (52.0, (utc_offset_h * 15.0).clamp(-180.0, 180.0))
}

pub fn fmt_hm(min: f64) -> String {
    let m = min.rem_euclid(1440.0).round() as i64;
    format!("{:02}:{:02}", m / 60 % 24, m % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hm(h: u32, m: u32) -> f64 {
        (h * 60 + m) as f64
    }

    #[test]
    fn moscow_solstices_within_five_minutes() {
        let (lat, lon) = (55.7558, 37.6173);
        let near = |got: f64, want: f64| (got - want).abs() <= 5.0;
        match sun_day(NaiveDate::from_ymd_opt(2026, 6, 21).unwrap(), lat, lon, 3.0) {
            SunDay::Normal { sunrise_min, sunset_min } => {
                assert!(near(sunrise_min, hm(3, 44)), "rise {}", fmt_hm(sunrise_min));
                assert!(near(sunset_min, hm(21, 18)), "set {}", fmt_hm(sunset_min));
            }
            other => panic!("{other:?}"),
        }
        match sun_day(NaiveDate::from_ymd_opt(2026, 12, 21).unwrap(), lat, lon, 3.0) {
            SunDay::Normal { sunrise_min, sunset_min } => {
                assert!(near(sunrise_min, hm(8, 59)), "rise {}", fmt_hm(sunrise_min));
                assert!(near(sunset_min, hm(15, 58)), "set {}", fmt_hm(sunset_min));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn polar_cases() {
        let d = NaiveDate::from_ymd_opt(2026, 6, 21).unwrap();
        assert_eq!(sun_day(d, 78.2, 15.6, 2.0), SunDay::PolarDay); // Longyearbyen
        let w = NaiveDate::from_ymd_opt(2026, 12, 21).unwrap();
        assert_eq!(sun_day(w, 78.2, 15.6, 1.0), SunDay::PolarNight);
    }

    #[test]
    fn day_phases() {
        let sun = SunDay::Normal { sunrise_min: hm(6, 0), sunset_min: hm(18, 0) };
        assert_eq!(time_of_day(hm(5, 30), sun, 0.0), TimeOfDay::Dawn);
        assert_eq!(time_of_day(hm(12, 0), sun, 0.0), TimeOfDay::Day);
        assert_eq!(time_of_day(hm(17, 30), sun, 0.0), TimeOfDay::Dusk);
        assert_eq!(time_of_day(hm(23, 0), sun, 0.0), TimeOfDay::Night);
        assert_eq!(time_of_day(hm(3, 0), sun, 0.0), TimeOfDay::Night);
        // shifting by +2 h turns 6:30 from day... into dawn
        assert_eq!(time_of_day(hm(7, 30), sun, 120.0), TimeOfDay::Dawn);
    }
}
