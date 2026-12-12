//! "Recently deleted": the last live versions
//! of records that died here, kept for the grace period (30 days, the clock
//! rule of the file grace, VERIFY_FINDINGS A14) so the person can bring
//! them back. Local to this device: only sealed versions it already held,
//! never sent anywhere.
//!
//! The list is a function of the journal: every unit carries the time it
//! was applied (`at`), the core reports the records each unit killed
//! (`Replica::take_deaths`), and a `forget` unit removes entries. Replaying
//! the journal therefore rebuilds the same list (recovery is a prefix, D1),
//! and the snapshot holds it whole. Entries whose record is live again
//! (restored here, or a concurrent edit won) are not shown and are dropped
//! at the next snapshot; a second death replaces the entry.

use gleanash_core::{Record, Version};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Kinds a person deletes: items and folders. Device, member and lock
/// records are not the person's deletions (and the last two never die).
pub const KINDS: [&str; 2] = ["i", "f"];

/// At most this many entries, and this many bytes of sealed versions; the
/// oldest go first (a mass delete must not hold the whole library twice).
pub const MAX_ENTRIES: usize = 20_000;
pub const MAX_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    pub id: String,
    pub kind: String,
    /// The record's live versions just before it died (sealed, as held).
    pub vers: Vec<Version>,
    /// When it died here (ms, this device's clock).
    pub at: u64,
}

impl Kept {
    fn bytes(&self) -> u64 {
        self.vers.iter().map(|v| v.v.len() as u64 + 64).sum()
    }
}

#[derive(Clone, Debug, Default)]
pub struct KeepList {
    map: BTreeMap<String, Kept>,
    bytes: u64,
    /// Entries pushed out by the caps since this store was opened.
    pub overflowed: u64,
}

impl KeepList {
    pub fn from_vec(v: Vec<Kept>) -> KeepList {
        let mut k = KeepList::default();
        for e in v {
            k.insert(e);
        }
        k
    }

    pub fn to_vec(&self) -> Vec<Kept> {
        let mut v: Vec<Kept> = self.map.values().cloned().collect();
        v.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.id.cmp(&b.id)));
        v
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn get(&self, id: &str) -> Option<&Kept> {
        self.map.get(id)
    }

    fn insert(&mut self, e: Kept) {
        self.bytes += e.bytes();
        if let Some(old) = self.map.insert(e.id.clone(), e) {
            self.bytes -= old.bytes();
        }
    }

    fn remove(&mut self, id: &str) -> bool {
        match self.map.remove(id) {
            Some(old) => {
                self.bytes -= old.bytes();
                true
            }
            None => false,
        }
    }

    /// Records that died at `at` (from `Replica::take_deaths`).
    pub fn capture(&mut self, deaths: Vec<Arc<Record>>, at: u64) {
        for r in deaths {
            if KINDS.contains(&r.kind.as_str()) && !r.vers.is_empty() {
                self.insert(Kept { id: r.id.clone(), kind: r.kind.clone(), vers: r.vers.clone(), at });
            }
        }
        self.cap();
    }

    /// "Delete now": no longer restorable here.
    pub fn forget(&mut self, ids: &[String]) -> usize {
        ids.iter().filter(|id| self.remove(id)).count()
    }

    /// Drop entries older than `grace_ms`, and those `live` says are alive
    /// again (shown nowhere; their next death is captured anew).
    pub fn prune(&mut self, now: u64, grace_ms: u64, live: impl Fn(&str) -> bool) {
        let gone: Vec<String> = self.map.values().filter(|e| now.saturating_sub(e.at) >= grace_ms || live(&e.id)).map(|e| e.id.clone()).collect();
        for id in gone {
            self.remove(&id);
        }
    }

    fn cap(&mut self) {
        if self.map.len() <= MAX_ENTRIES && self.bytes <= MAX_BYTES {
            return;
        }
        let mut by_age: Vec<(u64, String)> = self.map.values().map(|e| (e.at, e.id.clone())).collect();
        by_age.sort();
        for (_, id) in by_age {
            if self.map.len() <= MAX_ENTRIES && self.bytes <= MAX_BYTES {
                break;
            }
            self.remove(&id);
            self.overflowed += 1;
        }
    }
}
