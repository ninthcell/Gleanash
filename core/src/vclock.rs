//! Dots and version vectors.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The name of one write: `(device, n)`. Every device numbers its writes
/// 1, 2, 3 … without gaps, so a vector entry `device → n` can say "I have
/// seen all of them up to n". On the wire: `["device", n]`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(from = "(String, u64)", into = "(String, u64)")]
pub struct Dot {
    pub dev: String,
    pub n: u64,
}

impl Dot {
    pub fn new(dev: impl Into<String>, n: u64) -> Dot {
        Dot { dev: dev.into(), n }
    }
}

impl From<(String, u64)> for Dot {
    fn from((dev, n): (String, u64)) -> Dot {
        Dot { dev, n }
    }
}
impl From<Dot> for (String, u64) {
    fn from(d: Dot) -> (String, u64) {
        (d.dev, d.n)
    }
}

impl std::fmt::Display for Dot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}", self.dev, self.n)
    }
}

/// Version vector `device → n`: every dot `(device, 1..=n)` has been seen
/// (is held, or is known to be dead). Zero entries are never stored, so two
/// equal vectors are equal maps.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct VClock(pub BTreeMap<String, u64>);

impl VClock {
    pub fn new() -> VClock {
        VClock::default()
    }
    pub fn get(&self, dev: &str) -> u64 {
        self.0.get(dev).copied().unwrap_or(0)
    }
    /// Raise one entry (never lowers it).
    pub fn raise(&mut self, dev: &str, n: u64) {
        if n > self.get(dev) {
            self.0.insert(dev.to_string(), n);
        }
    }
    pub fn covers(&self, d: &Dot) -> bool {
        d.n <= self.get(&d.dev)
    }
    /// `self ⊒ other`
    pub fn dominates(&self, other: &VClock) -> bool {
        other.0.iter().all(|(d, &n)| self.get(d) >= n)
    }
    /// `self := self ⊔ other`
    pub fn join(&mut self, other: &VClock) {
        for (d, &n) in &other.0 {
            self.raise(d, n);
        }
    }
    pub fn iter(&self) -> impl Iterator<Item = (&String, &u64)> {
        self.0.iter()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dot_wire_form_and_vector_order() {
        let d = Dot::new("a", 3);
        assert_eq!(serde_json::to_string(&d).unwrap(), "[\"a\",3]");
        assert_eq!(serde_json::from_str::<Dot>("[\"a\",3]").unwrap(), d);
        let mut v = VClock::new();
        v.raise("a", 3);
        v.raise("a", 1);
        assert!(v.covers(&d) && !v.covers(&Dot::new("a", 4)) && !v.covers(&Dot::new("b", 1)));
        let mut w = VClock::new();
        w.raise("b", 2);
        assert!(!v.dominates(&w) && v.dominates(&VClock::new()));
        w.join(&v);
        assert!(w.dominates(&v) && w.get("a") == 3 && w.get("b") == 2);
        assert_eq!(serde_json::to_string(&w).unwrap(), "{\"a\":3,\"b\":2}");
    }
}
