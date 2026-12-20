//! calendar dates, timestamps and the clock, one copy for the whole core.

const DAY: i64 = 86_400;

/// days since 1970-01-01 of a date in the proleptic Gregorian calendar (Howard Hinnant's algorithm).
pub fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (i64::from(month) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// the date of a day count since 1970-01-01, as year, month and day.
pub fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// now as Unix milliseconds, moved by `NAVIA_TEST_CLOCK_OFFSET` seconds in debug test runs so a run can cross local
/// midnight on cue.
pub fn now_ms() -> i64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
    now + clock_offset() * 1000
}

fn clock_offset() -> i64 {
    if !cfg!(debug_assertions) {
        return 0;
    }
    static OFFSET: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    *OFFSET.get_or_init(|| std::env::var("NAVIA_TEST_CLOCK_OFFSET").ok().and_then(|v| v.parse().ok()).unwrap_or(0))
}

/// seconds the local time zone is ahead of UTC at Unix time `now`.
#[cfg(unix)]
pub fn utc_offset(now: i64) -> i64 {
    // SAFETY: localtime_r only writes the `tm` it's given.
    unsafe {
        let t = now as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() { 0 } else { tm.tm_gmtoff as i64 }
    }
}

/// seconds the local time zone is ahead of UTC at Unix time `now`, daylight saving included.
#[cfg(windows)]
pub fn utc_offset(now: i64) -> i64 {
    use windows::Win32::Foundation::SYSTEMTIME;
    use windows::Win32::System::Time::SystemTimeToTzSpecificLocalTime;
    let (year, month, day) = civil_from_days(now.div_euclid(DAY));
    let secs = now.rem_euclid(DAY);
    let utc = SYSTEMTIME { wYear: year as u16, wMonth: month as u16, wDayOfWeek: 0, wDay: day as u16, wHour: (secs / 3600) as u16, wMinute: (secs % 3600 / 60) as u16, wSecond: (secs % 60) as u16, wMilliseconds: 0 };
    let mut local = SYSTEMTIME::default();
    // SAFETY: both point at live SYSTEMTIMEs, and no zone means the system's own.
    if unsafe { SystemTimeToTzSpecificLocalTime(None, &utc, &mut local) }.is_err() {
        return 0;
    }
    let local_secs = days_from_civil(i64::from(local.wYear), u32::from(local.wMonth), u32::from(local.wDay)) * DAY + i64::from(local.wHour) * 3600 + i64::from(local.wMinute) * 60 + i64::from(local.wSecond);
    local_secs - now
}

#[cfg(not(any(unix, windows)))]
pub fn utc_offset(_now: i64) -> i64 {
    0
}

/// an RFC 3339 time (`2026-11-18T13:16:22.016375086Z`, or with an offset) as Unix seconds and nanoseconds, the offset
/// applied, so two compare whatever their fraction's length or offset.
pub fn parse_rfc3339(text: &str) -> Option<(i64, u32)> {
    let num = |s: &str| -> Option<i64> { (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse().ok()).flatten() };
    let (date, rest) = text.trim().split_once(['T', 't', ' '])?;
    let mut d = date.splitn(3, '-');
    let (year, month, day) = (num(d.next()?)?, num(d.next()?)?, num(d.next()?)?);
    let zone_at = rest.find(['Z', 'z', '+', '-'])?;
    let (clock, zone) = rest.split_at(zone_at);
    let (hms, fraction) = clock.split_once('.').unwrap_or((clock, ""));
    let mut t = hms.splitn(3, ':');
    let (hour, minute) = (num(t.next()?)?, num(t.next()?)?);
    let second = t.next().map_or(Some(0), num)?;
    let nanos = if fraction.is_empty() { 0 } else { num(&format!("{fraction:0<9}")[..9])? as u32 };
    let offset = match zone {
        "Z" | "z" => 0,
        _ => {
            let sign = if zone.starts_with('-') { -1 } else { 1 };
            let body = &zone[1..];
            let (h, m) = body.split_once(':').unwrap_or((body.get(..2)?, body.get(2..).filter(|m| !m.is_empty()).unwrap_or("0")));
            sign * (num(h)? * 3600 + num(m)? * 60)
        }
    };
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    Some((days_from_civil(year, month as u32, day as u32) * DAY + hour * 3600 + minute * 60 + second - offset, nanos))
}

/// [`parse_rfc3339`] as Unix milliseconds. `None` before 1970 too, like Go's zero time, which Navidrome sends for an
/// empty queue.
pub fn parse_iso8601_ms(text: &str) -> Option<u64> {
    let (secs, nanos) = parse_rfc3339(text)?;
    u64::try_from(secs).ok().map(|s| s * 1000 + u64::from(nanos / 1_000_000))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_and_dates_round_trip() {
        for days in [-1, 0, 59, 60, 11_016, 20_000, 30_000] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
    }

    #[test]
    fn timestamps_read_their_offset_and_fraction() {
        assert_eq!(parse_iso8601_ms("2024-05-01T12:00:00Z"), Some(1_714_564_800_000));
        assert_eq!(parse_iso8601_ms("2024-05-01T14:00:00.5+02:00"), Some(1_714_564_800_500));
        assert_eq!(parse_iso8601_ms("2024-05-01T07:00:00-0500"), Some(1_714_564_800_000));
        assert_eq!(parse_iso8601_ms("2026-11-18T13:16:22.016375086Z"), Some(1_795_007_782_016));
        assert_eq!(parse_iso8601_ms("0001-01-01T00:00:00Z"), None);
        assert_eq!(parse_iso8601_ms("yesterday"), None);
        assert_eq!(parse_rfc3339("2026-11-18T13:16:22.016375086Z"), Some((1_795_007_782, 16_375_086)));
    }
}
