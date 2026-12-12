//! UTC timestamps in the one form the manifest uses, `YYYY-MM-DDTHH:MM:SSZ`.
//! No time zone database and no dependency: days-from-civil arithmetic.

fn is_leap(y: u64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn month_days(y: u64, m: u64) -> u64 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => 28 + is_leap(y) as u64,
    }
}

/// Days since 1970-01-01 of a civil date (Howard Hinnant's algorithm), `y >= 1970`.
fn days_from_civil(y: u64, m: u64, d: u64) -> u64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: u64) -> (u64, u64, u64) {
    let z = z + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Seconds since the Unix epoch of `YYYY-MM-DDTHH:MM:SSZ` (exactly that form,
/// UTC, year 1970 to 9999). Anything else is `None`.
pub fn parse_utc(s: &str) -> Option<u64> {
    let b = s.as_bytes();
    if b.len() != 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' || b[16] != b':' || b[19] != b'Z' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| -> Option<u64> {
        let part = &b[r];
        if !part.iter().all(u8::is_ascii_digit) {
            return None;
        }
        std::str::from_utf8(part).ok()?.parse().ok()
    };
    let (y, mo, d, h, mi, se) = (num(0..4)?, num(5..7)?, num(8..10)?, num(11..13)?, num(14..16)?, num(17..19)?);
    if y < 1970 || !(1..=12).contains(&mo) || d < 1 || d > month_days(y, mo) || h > 23 || mi > 59 || se > 59 {
        return None;
    }
    Some(days_from_civil(y, mo, d) * 86_400 + h * 3600 + mi * 60 + se)
}

/// `YYYY-MM-DDTHH:MM:SSZ` of Unix seconds.
pub fn format_utc(secs: u64) -> String {
    let (y, m, d) = civil_from_days(secs / 86_400);
    let r = secs % 86_400;
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", r / 3600, r % 3600 / 60, r % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_instants() {
        assert_eq!(parse_utc("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_utc("2000-02-29T12:00:00Z"), Some(951_825_600));
        assert_eq!(parse_utc("2026-12-05T00:00:00Z"), Some(1_796_428_800));
        assert_eq!(format_utc(1_796_428_800), "2026-12-05T00:00:00Z");
    }

    #[test]
    fn round_trip_over_many_days() {
        for day in (0..60_000u64).step_by(7) {
            let t = day * 86_400 + day % 86_400;
            assert_eq!(parse_utc(&format_utc(t)), Some(t), "{}", format_utc(t));
        }
    }

    #[test]
    fn strict_form_only() {
        for bad in ["", "2026-12-05", "2026-12-05T00:00:00", "2026-12-05 00:00:00Z", "2026-13-05T00:00:00Z", "2026-02-29T00:00:00Z", "2026-12-05T24:00:00Z", "2026-12-05T00:60:00Z", "1969-12-31T23:59:59Z", "2026-12-05T00:00:00+09:00", "+026-12-05T00:00:00Z"] {
            assert_eq!(parse_utc(bad), None, "{bad}");
        }
    }
}
