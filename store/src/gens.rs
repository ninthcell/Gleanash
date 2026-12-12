//! The content-only backup's dated generations:
//! which days a backup keeps, the dates, and the names of the
//! files a generation and a covered original have. Pure functions, no I/O.
//!
//! A generation is `gens/<YYYY-MM-DD>.bin`, one per local day (a second backup
//! on the same day replaces it). Kept: every day of the last 7 days, and of the
//! 4 weeks before them the newest generation of each week; a pinned generation
//! stays whatever its age. A generation is pinned by a person, or by a backup that
//! finds a mass change since it ([`mass_change`]): then for [`PIN_MS`].

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Days a daily generation is kept (today and the 6 before).
pub const KEEP_DAYS: i64 = 7;
/// Weeks kept after those days, one generation each.
pub const KEEP_WEEKS: i64 = 4;

/// A backup that changed more documents than this (and more than [`PIN_PERCENT`] % of
/// the previous generation's), or moved more replaced originals aside than
/// [`PIN_OLD_MOVED`], pins the generation before it.
pub const PIN_MIN_CHANGED: u64 = 1000;
pub const PIN_PERCENT: u64 = 20;
pub const PIN_OLD_MOVED: usize = 100;
/// How long a pin set by a backup lasts (a person's pin lasts until they release it).
pub const PIN_MS: u64 = 90 * 24 * 3600 * 1000;

/// The documents of the previous generation that this one changed or lost, of how many it had.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DumpDiff {
    pub changed: u64,
    pub total: u64,
}

/// Is this a mass change? More than
/// `max(1000, 20 %)` of the previous generation's documents changed, or more than 100
/// originals were replaced by this backup.
pub fn mass_change(diff: Option<DumpDiff>, old_moved: usize) -> bool {
    let docs = diff.is_some_and(|d| d.changed > PIN_MIN_CHANGED && d.changed.saturating_mul(100) > d.total.saturating_mul(PIN_PERCENT));
    docs || old_moved > PIN_OLD_MOVED
}

/// The backup key of a generation, sealed under the library key of the key epoch the
/// generation was made in: `seal(DK_e, BK)` bound to the epoch's id. It holds no key;
/// only a device that has `DK_e` (a member, through its key ring) opens it, so it is of
/// no use to someone who has the backup drive only. It lets a member open a generation
/// whose key lost the library record's BK (two devices made a first BK at once).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeySeal {
    /// The key epoch's number (the index of its key in the ring) and id.
    pub n: u64,
    pub eid: String,
    pub sealed: String,
}

/// A password-wrapped backup key in `backup.json`: the password that opens it
/// (`salt`, `iter`) and `seal(KEK(password), "gleanash:bk", BK)`. Entries are
/// added, never removed, so a folder opens with an old and a new password.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BkEntry {
    pub at: u64,
    pub salt: String,
    pub iter: u32,
    pub wrapped_bk: String,
}

/// What `backup.json` says of one generation.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GenInfo {
    /// When it was taken (ms).
    pub at: u64,
    /// Documents it holds, and records it could not open (left out).
    pub docs: u64,
    pub skipped: u64,
    /// The dump's checksum (what a reader must find again).
    pub sum: String,
    /// The size of the file.
    pub bytes: u64,
    /// The generation's backup key under the library key of its epoch (None: the caller gave none).
    pub seal: Option<KeySeal>,
}

/// What a dump holds, as the writer says and as a reader finds again.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DumpMeta {
    pub docs: u64,
    pub sum: String,
}

/// Days since 1970-01-01 of a civil date (proleptic Gregorian).
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The inverse of [`days_from_civil`].
pub fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// The day index of `YYYY-MM-DD` (None for anything else: a generation name
/// becomes a path, so only this exact shape is accepted).
pub fn day_index(day: &str) -> Option<i64> {
    let b = day.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' || !b.iter().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit()) {
        return None;
    }
    let (y, m, d) = (day[..4].parse::<i64>().ok()?, day[5..7].parse::<i64>().ok()?, day[8..].parse::<i64>().ok()?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let i = days_from_civil(y, m, d);
    (civil_from_days(i) == (y, m, d)).then_some(i)
}

/// `YYYY-MM-DD` of a day index.
pub fn day_name(i: i64) -> String {
    let (y, m, d) = civil_from_days(i);
    format!("{y:04}-{m:02}-{d:02}")
}

/// The UTC day of a time in ms (the fallback when the caller names no local day).
pub fn utc_day(ms: u64) -> String {
    day_name((ms / 86_400_000) as i64)
}

/// The generations to keep of `days` when `today` is the day being written:
/// every day of the last [`KEEP_DAYS`], and of the [`KEEP_WEEKS`] calendar
/// weeks before the current one the newest generation of each. The weeks are
/// fixed (`day / 7`), not a window sliding with today: a week's newest day
/// does not change once the week is over, so the survivor of a week is the
/// same on every later backup. A day after today (a clock set back) counts as
/// today. `pinned` days are kept whatever their age.
pub fn keep(days: &BTreeSet<String>, today: &str, pinned: &BTreeSet<String>) -> BTreeSet<String> {
    let Some(t) = day_index(today) else { return days.clone() };
    let week = |i: i64| i.div_euclid(7);
    let mut kept = BTreeSet::new();
    let mut newest: BTreeMap<i64, (i64, &String)> = BTreeMap::new();
    for d in days {
        let Some(i) = day_index(d) else { continue };
        if pinned.contains(d) || (t - i).max(0) < KEEP_DAYS {
            kept.insert(d.clone());
        }
        let back = week(t) - week(i.min(t));
        if (1..=KEEP_WEEKS).contains(&back) {
            let e = newest.entry(week(i)).or_insert((i, d));
            if i > e.0 {
                *e = (i, d);
            }
        }
    }
    kept.extend(newest.into_values().map(|(_, d)| d.clone()));
    kept
}

/// The relative path of a generation.
pub fn gen_name(day: &str) -> String {
    format!("gens/{day}.bin")
}

/// The day a file name in `gens/` is a generation of (`<day>.bin`).
pub fn gen_of_name(name: &str) -> Option<&str> {
    let d = name.strip_suffix(".bin")?;
    day_index(d).map(|_| d)
}

/// The name a covered original gets (`files/xx/<id>.<ms>.old`: `ms` is the
/// modified time of the file it was when it was copied).
pub fn old_file_name(id: &str, mt: u64) -> String {
    let shard = id.get(..2).unwrap_or("__");
    format!("files/{shard}/{id}.{mt}.old")
}

/// `(id, modified ms)` of the file name `<id>.<ms>.old`.
pub fn parse_old(file: &str) -> Option<(String, u64)> {
    let stem = file.strip_suffix(".old")?;
    let (id, ms) = stem.rsplit_once('.')?;
    if !crate::valid_id(id) || ms.is_empty() || ms.len() > 20 || !ms.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((id.to_string(), ms.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn days(from: &str, n: i64) -> BTreeSet<String> {
        let a = day_index(from).unwrap();
        (0..n).map(|k| day_name(a + k)).collect()
    }

    #[test]
    fn dates_round_trip_and_bad_names_are_refused() {
        for s in ["1970-01-01", "2026-12-11", "2024-02-29", "2000-03-01"] {
            assert_eq!(day_name(day_index(s).unwrap()), s);
        }
        assert_eq!(day_index("2026-12-11").unwrap() - day_index("2026-12-04").unwrap(), 7);
        assert_eq!(utc_day(0), "1970-01-01");
        for bad in ["", "2026-1-1", "2026-13-01", "2026-02-30", "../../x", "2026-12-11.bin", "20261211", "2026-12-1x"] {
            assert!(day_index(bad).is_none(), "{bad}");
        }
        assert_eq!(gen_of_name("2026-12-11.bin"), Some("2026-12-11"));
        assert_eq!(gen_of_name("2026-12-11.bin.tmp"), None);
        assert_eq!(gen_of_name("x.bin"), None);
    }

    #[test]
    fn a_week_of_days_then_a_generation_a_week() {
        // 60 days of daily backups, the last one today (2026-12-11).
        let all = days("2026-10-13", 60);
        assert_eq!(all.iter().next_back().unwrap(), "2026-12-11");
        let t = day_index("2026-12-11").unwrap();
        let kept = keep(&all, "2026-12-11", &BTreeSet::new());
        // The last 7 days, every one.
        for k in 0..7 {
            assert!(kept.contains(&day_name(t - k)), "day {k}");
        }
        // Then the last day of each of the 4 weeks before this one.
        for w in 1..=4 {
            let last = (week_of(t) - w) * 7 + 6;
            assert!(kept.contains(&day_name(last)), "week -{w}: {}", day_name(last));
        }
        assert!(kept.len() >= 10 && kept.len() <= 11, "{kept:?}");
        // Nothing older than the 4th week back.
        let cut = (week_of(t) - 4) * 7;
        assert!(kept.iter().all(|d| day_index(d).unwrap() >= cut), "{kept:?}");
        // The survivors do not change as the days go on: with a backup every day, a week that is over
        // keeps its last day, whatever day it is looked at.
        let mut have: BTreeSet<String> = BTreeSet::new();
        for k in 0..120 {
            let today = t - 119 + k;
            have.insert(day_name(today));
            have = keep(&have, &day_name(today), &BTreeSet::new());
            assert!(have.len() <= 11, "day {k}: {have:?}");
            for d in &have {
                let i = day_index(d).unwrap();
                if today - i >= 14 {
                    assert_eq!(i.rem_euclid(7), 6, "day {k}: {d} is kept but is not the last day of its week");
                }
            }
        }
        // A pinned one stays.
        let pin: BTreeSet<String> = ["2026-10-20".to_string()].into();
        assert!(keep(&all, "2026-12-11", &pin).contains("2026-10-20"));
    }

    fn week_of(i: i64) -> i64 {
        i.div_euclid(7)
    }

    #[test]
    fn sparse_backups_keep_the_newest_of_their_week() {
        // 2026-11-16 is a Monday; days/7 buckets run Thursday to Wednesday, so test against the rule itself.
        let have: BTreeSet<String> = ["2026-11-20", "2026-11-22", "2026-11-23", "2026-12-10"].iter().map(|s| s.to_string()).collect();
        let kept = keep(&have, "2026-12-11", &BTreeSet::new());
        assert!(kept.contains("2026-12-10"));
        let w = |d: &str| week_of(day_index(d).unwrap());
        for d in ["2026-11-20", "2026-11-22", "2026-11-23"] {
            let newest_of_week = have.iter().filter(|x| w(x) == w(d)).max().unwrap();
            assert_eq!(kept.contains(d), d == newest_of_week && (1..=4).contains(&(w("2026-12-11") - w(d))), "{d}");
        }
    }

    #[test]
    fn a_mass_change_is_over_a_thousand_and_a_fifth_or_a_hundred_originals() {
        let d = |changed, total| Some(DumpDiff { changed, total });
        assert!(!mass_change(d(10, 100), 0), "ordinary edits");
        assert!(!mass_change(d(1000, 3000), 0), "exactly 1000 is not over it");
        assert!(mass_change(d(1001, 3000), 0));
        assert!(!mass_change(d(1001, 6000), 0), "over 1000 but not over a fifth of 6000");
        assert!(mass_change(d(1201, 6000), 0));
        assert!(!mass_change(d(2000, 10_000), 0), "exactly a fifth is not over it");
        assert!(mass_change(d(2001, 10_000), 0));
        assert!(!mass_change(d(50, 60), 0), "a small library is never pinned by its documents");
        assert!(!mass_change(None, 100) && mass_change(None, 101), "replaced originals");
        assert!(!mass_change(None, 0));
    }

    #[test]
    fn covered_file_names() {
        let n = old_file_name("abcd1234", 1_700_000_000_000);
        assert_eq!(n, "files/ab/abcd1234.1700000000000.old");
        assert_eq!(parse_old("abcd1234.1700000000000.old"), Some(("abcd1234".into(), 1_700_000_000_000)));
        for bad in ["abcd1234.bin", "abcd1234..old", "abcd1234.x.old", "ab.12.old", "../x.12.old"] {
            assert_eq!(parse_old(bad), None, "{bad}");
        }
    }
}
