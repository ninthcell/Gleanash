//! Hybrid logical clock.
//!
//! String form: 11 hex digits of wall-clock milliseconds, 4 hex digits of a
//! logical counter, then the device id: `"0192f3a4b5c0003dev1"`. Both numbers
//! are fixed width, so comparing two strings compares (ms, counter, device),
//! and the empty string is smaller than every stamp ("never set").
//!
//! A stamp is always made larger than the largest stamp seen in decrypted
//! records, so a phone whose clock runs behind still orders its edits after
//! what it saw. Ties between devices fall to the device id.

/// Largest logical counter that fits the 4 hex digits. When a burst would
/// pass it, the clock borrows the next millisecond instead.
const MAX_C: u32 = 0xffff;
/// 11 hex digits of milliseconds reach the year 2527.
const MAX_MS: u64 = 0xfff_ffff_ffff;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Hlc {
    pub ms: u64,
    pub c: u32,
    pub dev: String,
}

impl Hlc {
    pub fn parse(s: &str) -> Option<Hlc> {
        if s.len() < 15 || !s.is_char_boundary(15) {
            return None;
        }
        let ms = u64::from_str_radix(&s[..11], 16).ok()?;
        let c = u32::from_str_radix(&s[11..15], 16).ok()?;
        if !s[..15].bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
            return None;
        }
        Some(Hlc { ms, c, dev: s[15..].to_string() })
    }
}

impl std::fmt::Display for Hlc {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:011x}{:04x}{}", self.ms.min(MAX_MS), self.c.min(MAX_C), self.dev)
    }
}

/// A stamp right after `s`, by device `dev`: `s` with `!dev` appended. It is
/// larger than `s` and smaller than every stamp above `s` that a clock makes,
/// also one of the same millisecond with the next counter (`!` sorts below
/// every character of a device id). Its milliseconds and counter are `s`'s.
/// For a write that is not an edit (a back-fill): it replaces what `s` stamped
/// and loses to any real write made since.
pub fn just_after(s: &str, dev: &str) -> String {
    format!("{s}!{dev}")
}

/// The milliseconds of a stamp (0 for "" or garbage).
pub fn ms_of(s: &str) -> u64 {
    Hlc::parse(s).map(|h| h.ms).unwrap_or(0)
}

/// One device's clock. Not persisted by itself: after a restart, observing
/// the stamps of the records you are about to edit is enough (the merge
/// helpers in [`crate::merge`] do that), because a stamp only has to beat
/// the stamps it overwrites.
#[derive(Clone, Debug, Default)]
pub struct Clock {
    dev: String,
    ms: u64,
    c: u32,
}

impl Clock {
    pub fn new(dev: impl Into<String>) -> Clock {
        Clock { dev: dev.into(), ms: 0, c: 0 }
    }
    pub fn device(&self) -> &str {
        &self.dev
    }
    /// After a device-id rotation.
    pub fn set_device(&mut self, dev: impl Into<String>) {
        self.dev = dev.into();
    }
    /// A new stamp, larger than every stamp made or observed so far.
    pub fn tick(&mut self, now_ms: u64) -> String {
        if now_ms > self.ms {
            self.ms = now_ms.min(MAX_MS);
            self.c = 0;
        } else if self.c < MAX_C {
            self.c += 1;
        } else {
            self.ms = (self.ms + 1).min(MAX_MS);
            self.c = 0;
        }
        Hlc { ms: self.ms, c: self.c, dev: self.dev.clone() }.to_string()
    }
    /// Remember a stamp seen elsewhere; the next tick will be larger.
    pub fn observe(&mut self, other: &str) {
        if let Some(h) = Hlc::parse(other) {
            if (h.ms, h.c) > (self.ms, self.c) {
                self.ms = h.ms;
                self.c = h.c;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn string_order_is_clock_order() {
        let mut a = Clock::new("a");
        let mut b = Clock::new("b");
        let s1 = a.tick(1000);
        let s2 = a.tick(1000);
        let s3 = a.tick(999); // clock went back
        assert!(s1 < s2 && s2 < s3);
        // b's clock is far behind but has seen s3.
        b.observe(&s3);
        let s4 = b.tick(5);
        assert!(s4 > s3);
        assert_eq!(Hlc::parse(&s4).unwrap().dev, "b");
        // A later wall clock beats a big counter.
        let s5 = a.tick(1001);
        assert!(s5 > s4 && ms_of(&s5) == 1001);
        // Same ms and counter: the device id decides.
        assert!(Hlc { ms: 7, c: 0, dev: "a".into() }.to_string() < Hlc { ms: 7, c: 0, dev: "b".into() }.to_string());
        assert!(String::new() < s1);
        assert_eq!(Hlc::parse(&s1).unwrap().to_string(), s1);
        assert!(Hlc::parse("xyz").is_none());
    }

    #[test]
    fn just_after_sits_below_every_later_stamp() {
        let at = |c, dev: &str| Hlc { ms: 7, c, dev: dev.into() }.to_string();
        let s = at(0, "m");
        let t = just_after(&s, "z");
        assert!(s < t && ms_of(&t) == 7);
        // The next counter of the same millisecond, a larger device id (one
        // that extends `s`'s included) and a later millisecond all beat it.
        for later in [at(1, "0"), at(0, "n"), at(0, "m0_x"), Clock::new("0").tick(8)] {
            assert!(t < later, "{later}");
        }
        assert!(just_after(&s, "a") < just_after(&s, "b"));
        assert!(t < just_after(&t, "a"), "again on itself");
        assert!(String::new() < just_after("", "a") && ms_of(&just_after("", "a")) == 0);
    }

    #[test]
    fn counter_overflow_borrows_a_millisecond() {
        let mut a = Clock::new("a");
        let mut last = a.tick(10);
        for _ in 0..70_000 {
            let s = a.tick(10);
            assert!(s > last);
            last = s;
        }
        assert!(ms_of(&last) > 10);
    }
}
