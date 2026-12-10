//! Excel serial dates.
//!
//! In the default 1900 date system serial 1 is 1900-01-01 and serial 60 is the
//! non-existent 1900-02-29, kept for compatibility with Lotus 1-2-3. Serials
//! from 61 on are therefore days since 1899-12-30. In the 1904 system serial 0
//! is 1904-01-01.

/// Days since 1970-01-01 for a proleptic Gregorian date (H. Hinnant's algorithm).
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = m as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Inverse of [`days_from_civil`].
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

const EPOCH_1899_12_30: i64 = -25_569; // days_from_civil(1899, 12, 30)
const EPOCH_1904_01_01: i64 = -24_107; // days_from_civil(1904, 1, 1)

/// Date to serial. Returns `None` for dates before the epoch.
pub fn to_serial(y: i64, m: u32, d: u32, date1904: bool) -> Option<f64> {
    let days = days_from_civil(y, m, d);
    if date1904 {
        let s = days - EPOCH_1904_01_01;
        return if s >= 0 { Some(s as f64) } else { None };
    }
    let s = days - EPOCH_1899_12_30;
    if s >= 61 {
        Some(s as f64)
    } else if s >= 2 {
        // 1900-01-01 .. 1900-02-28: one less because of the fictitious Feb 29.
        Some((s - 1) as f64)
    } else {
        None
    }
}

/// Serial to (year, month, day). Serial 60 in the 1900 system is 1900-02-29;
/// serial 0 is "1900-01-00" which we report as (1900, 1, 0).
pub fn from_serial(serial: f64, date1904: bool) -> Option<(i64, u32, u32)> {
    if !serial.is_finite() || serial < 0.0 || serial >= 2_958_466.0 {
        return None;
    }
    let s = serial.floor() as i64;
    if date1904 {
        return Some(civil_from_days(s + EPOCH_1904_01_01));
    }
    match s {
        0 => Some((1900, 1, 0)),
        60 => Some((1900, 2, 29)),
        1..=59 => Some(civil_from_days(s + EPOCH_1899_12_30 + 1)),
        _ => Some(civil_from_days(s + EPOCH_1899_12_30)),
    }
}

/// Time of day from the fractional part, rounded to the nearest millisecond.
/// Returns (hour, minute, second, millisecond) and a day carry when rounding
/// reaches midnight.
pub fn time_parts(serial: f64) -> (u32, u32, u32, u32, bool) {
    let frac = serial - serial.floor();
    let mut ms = (frac * 86_400_000.0).round() as i64;
    let carry = ms >= 86_400_000;
    if carry {
        ms -= 86_400_000;
    }
    let h = (ms / 3_600_000) as u32;
    let m = ((ms / 60_000) % 60) as u32;
    let s = ((ms / 1000) % 60) as u32;
    (h, m, s, (ms % 1000) as u32, carry)
}

/// Excel DATE(): normalises month/day overflow; years 0..1899 are offset by 1900.
pub fn date_fn(year: f64, month: f64, day: f64, date1904: bool) -> Option<f64> {
    let mut y = year.trunc() as i64;
    if !(0..=9999).contains(&y) {
        return None;
    }
    if y < 1900 {
        y += 1900;
    }
    let m = month.trunc() as i64;
    let d = day.trunc() as i64;
    let total_m = y * 12 + (m - 1);
    let yy = total_m.div_euclid(12);
    let mm = (total_m.rem_euclid(12) + 1) as u32;
    // Serial of the first of the month, then add days.
    let first = if !date1904 && yy == 1900 && mm <= 2 {
        // Within the fake-leap-year window compute directly in serial space.
        if mm == 1 {
            1
        } else {
            32
        }
    } else {
        let days = days_from_civil(yy, mm, 1);
        let base = if date1904 { EPOCH_1904_01_01 } else { EPOCH_1899_12_30 };
        let s = days - base;
        if !date1904 && s < 61 {
            s - 1
        } else {
            s
        }
    };
    let serial = first + d - 1;
    if !(0..=2_958_465).contains(&serial) {
        return None;
    }
    Some(serial as f64)
}

pub fn is_leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

pub fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => {
            if is_leap(y) || y == 1900 {
                29
            } else {
                28
            }
        }
    }
}

const MONTHS: [&str; 12] = ["january", "february", "march", "april", "may", "june", "july", "august", "september", "october", "november", "december"];

pub fn month_name(m: u32) -> &'static str {
    ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"][(m.clamp(1, 12) - 1) as usize]
}

pub fn day_name(weekday0_sunday: u32) -> &'static str {
    ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"][(weekday0_sunday % 7) as usize]
}

fn parse_month(s: &str) -> Option<u32> {
    let l = s.to_ascii_lowercase();
    if l.len() < 3 {
        return None;
    }
    MONTHS.iter().position(|m| m.starts_with(&l) || (l.len() >= 3 && m[..3] == l[..3] && m.starts_with(&l))).map(|i| i as u32 + 1).or_else(|| {
        if l == "sept" {
            Some(9)
        } else {
            None
        }
    })
}

/// Parse a time string like `13:45`, `1:45 PM`, `13:45:30.5`. Returns a day fraction.
pub fn parse_time(s: &str) -> Option<f64> {
    let s = s.trim();
    let lower = s.to_ascii_lowercase();
    let (body, ampm) = if let Some(b) = lower.strip_suffix("am").or_else(|| lower.strip_suffix("a")) {
        (b.trim().to_string(), Some(false))
    } else if let Some(b) = lower.strip_suffix("pm").or_else(|| lower.strip_suffix("p")) {
        (b.trim().to_string(), Some(true))
    } else {
        (lower.clone(), None)
    };
    let parts: Vec<&str> = body.split(':').collect();
    if parts.is_empty() || parts.len() > 3 || (parts.len() == 1 && ampm.is_none()) {
        return None;
    }
    let h: f64 = parts[0].trim().parse::<u32>().ok()? as f64;
    let m: f64 = if parts.len() > 1 { parts[1].trim().parse::<u32>().ok()? as f64 } else { 0.0 };
    let sec: f64 = if parts.len() > 2 { parts[2].trim().parse::<f64>().ok()? } else { 0.0 };
    if m >= 60.0 || !(0.0..60.0).contains(&sec) {
        return None;
    }
    let mut h = h;
    if let Some(pm) = ampm {
        if h > 12.0 || h == 0.0 && parts.len() == 1 {
            return None;
        }
        if h == 12.0 {
            h = 0.0;
        }
        if pm {
            h += 12.0;
        }
    } else if h >= 10000.0 {
        return None;
    }
    Some((h * 3600.0 + m * 60.0 + sec) / 86400.0)
}

/// Parse a date (and optional time) string the way Excel's DATEVALUE/VALUE do
/// in an en-US locale. Accepts ISO `2024-03-05`, `3/5/2024`, `5-Mar-2024`,
/// `March 5, 2024`, `5 March 2024`, `Mar 2024` (first of month).
pub fn parse_date(s: &str, date1904: bool) -> Option<f64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    // Split off a time part: last token(s) containing ':' or am/pm.
    let mut date_part = s.to_string();
    let mut time = 0.0;
    if let Some(sp) = s.find([' ', 'T']) {
        let (d, t) = s.split_at(sp);
        let t = t[1..].trim();
        if t.contains(':') {
            if let Some(tv) = parse_time(t) {
                date_part = d.to_string();
                time = tv;
            }
        }
    }
    let d = date_part.trim().trim_end_matches(',');
    let ymd = parse_date_only(d)?;
    let serial = date_fn(ymd.0 as f64, ymd.1 as f64, ymd.2 as f64, date1904)?;
    Some(serial + time)
}

fn year_fix(y: i64, digits: usize) -> i64 {
    if digits <= 2 {
        if y < 30 {
            2000 + y
        } else {
            1900 + y
        }
    } else {
        y
    }
}

fn valid(y: i64, m: u32, d: u32) -> Option<(i64, u32, u32)> {
    if (1..=12).contains(&m) && d >= 1 && d <= days_in_month(y, m) && (1900..=9999).contains(&y) {
        Some((y, m, d))
    } else {
        None
    }
}

fn parse_date_only(s: &str) -> Option<(i64, u32, u32)> {
    let toks: Vec<&str> = s.split(['-', '/', ' ', ',', '.']).filter(|t| !t.is_empty()).collect();
    let num = |t: &str| -> Option<i64> {
        if t.chars().all(|c| c.is_ascii_digit()) && !t.is_empty() {
            t.parse().ok()
        } else {
            None
        }
    };
    match toks.len() {
        3 => {
            let (a, b, c) = (toks[0], toks[1], toks[2]);
            match (num(a), num(b), num(c)) {
                (Some(x), Some(y), Some(z)) => {
                    if a.len() == 4 {
                        valid(x, y as u32, z as u32)
                    } else {
                        // US order m/d/y.
                        valid(year_fix(z, c.len()), x as u32, y as u32)
                    }
                }
                (Some(y), None, Some(d)) if a.len() == 4 => valid(y, parse_month(b)?, d as u32),
                (Some(d), None, Some(y)) => valid(year_fix(y, c.len()), parse_month(b)?, d as u32),
                (None, Some(d), Some(y)) => valid(year_fix(y, c.len()), parse_month(a)?, d as u32),
                _ => None,
            }
        }
        2 => {
            let (a, b) = (toks[0], toks[1]);
            match (num(a), num(b)) {
                // "3/5" -> current year is ambiguous; Excel uses the current year. We
                // refuse rather than depend on the clock.
                (Some(_), Some(_)) => None,
                (None, Some(y)) if b.len() == 4 => valid(y, parse_month(a)?, 1),
                (Some(y), None) if a.len() == 4 => valid(y, parse_month(b)?, 1),
                _ => None,
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serial_roundtrip_and_leap_bug() {
        assert_eq!(to_serial(1900, 1, 1, false), Some(1.0));
        assert_eq!(to_serial(1900, 2, 28, false), Some(59.0));
        assert_eq!(to_serial(1900, 3, 1, false), Some(61.0));
        assert_eq!(from_serial(60.0, false), Some((1900, 2, 29)));
        assert_eq!(from_serial(59.0, false), Some((1900, 2, 28)));
        assert_eq!(from_serial(61.0, false), Some((1900, 3, 1)));
        assert_eq!(to_serial(2024, 1, 1, false), Some(45292.0));
        assert_eq!(from_serial(45292.0, false), Some((2024, 1, 1)));
        assert_eq!(to_serial(1904, 1, 1, true), Some(0.0));
        assert_eq!(to_serial(2024, 1, 1, true), Some(45292.0 - 1462.0));
        for s in 1..80000 {
            let (y, m, d) = from_serial(s as f64, false).unwrap();
            if s != 60 {
                assert_eq!(to_serial(y, m, d, false), Some(s as f64));
            }
        }
    }

    #[test]
    fn date_function() {
        assert_eq!(date_fn(1900.0, 2.0, 29.0, false), Some(60.0));
        assert_eq!(date_fn(1900.0, 3.0, 1.0, false), Some(61.0));
        assert_eq!(date_fn(2008.0, 14.0, 2.0, false), Some(39846.0)); // 2009-02-02
        assert_eq!(date_fn(2008.0, 1.0, 35.0, false), Some(39482.0)); // 2008-02-04
        assert_eq!(date_fn(108.0, 1.0, 2.0, false), Some(39449.0)); // 2008-01-02
        assert_eq!(date_fn(2024.0, 0.0, 1.0, false), to_serial(2023, 12, 1, false));
        assert_eq!(date_fn(-1.0, 1.0, 1.0, false), None);
        assert_eq!(date_fn(1900.0, 1.0, 0.0, false), Some(0.0));
    }

    #[test]
    fn parsing() {
        assert_eq!(parse_date("2024-03-05", false), to_serial(2024, 3, 5, false));
        assert_eq!(parse_date("3/5/2024", false), to_serial(2024, 3, 5, false));
        assert_eq!(parse_date("5-Mar-2024", false), to_serial(2024, 3, 5, false));
        assert_eq!(parse_date("March 5, 2024", false), to_serial(2024, 3, 5, false));
        assert_eq!(parse_date("2024-02-30", false), None);
        assert_eq!(parse_date("hello", false), None);
        assert_eq!(parse_time("12:00"), Some(0.5));
        assert_eq!(parse_time("6:00 PM"), Some(0.75));
        assert_eq!(parse_time("12:00 AM"), Some(0.0));
        let v = parse_date("2024-01-01 06:00", false).unwrap();
        assert!((v - 45292.25).abs() < 1e-9);
    }

    #[test]
    fn times() {
        assert_eq!(time_parts(0.5), (12, 0, 0, 0, false));
        assert_eq!(time_parts(45292.75), (18, 0, 0, 0, false));
        let (h, m, s, _, _) = time_parts(1.0 / 86400.0 * 3661.0);
        assert_eq!((h, m, s), (1, 1, 1));
    }
}
