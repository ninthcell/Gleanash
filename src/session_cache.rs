//! The originals a `cache` holds (a phone that fetches them when they are wanted): how much room they take, and letting
//! them go again.
//!
//! An original goes only when the engine allows it for the file key its record has now (`Machine::may_evict_at`: an archive
//! said itself that it holds an intact copy under that key, and was seen lately; docs/ARCHITECTURE.md §8.4). The question
//! and the delete are one step on the engine's own thread ([`Session::let_go_now`]): what the archives said and the records
//! that came from other devices do not change in between.

use super::*;
use gleanash_store::HeldOriginal;
use gleanash_sync::native::StoreHost;
use gleanash_sync::Machine;

/// How much a cache keeps of originals that could come again: beyond it, the ones not opened for the longest time go (the
/// web app's budget, `web/js/1a-store.js`).
const LIMIT: u64 = 1 << 30;
/// An original opened this recently may still be on the screen.
const IN_USE_MS: u64 = 10 * 60 * 1000;
/// How many are looked at in one step on the engine's thread.
const BATCH: usize = 64;

/// What this device stores, in bytes of the sealed files.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheUsage {
    pub previews: u64,
    pub originals: u64,
    /// Of `originals`: those no other device is known to have.
    pub only_here: u64,
}

impl Session {
    pub fn cache_usage(&self) -> CacheUsage {
        CacheUsage {
            previews: self.store.previews_len(),
            originals: self.store.originals_by_use().iter().map(|x| x.len).sum(),
            only_here: self.sync_status().only_here.map_or(0, |o| o.bytes),
        }
    }

    /// Let go of every original that could come again ("비우기"); `dry`: only say which. How many, and their bytes.
    /// `None`: the engine does not run, and only it knows.
    pub fn cache_clear(&self, dry: bool) -> Option<(usize, u64)> {
        let gone = self.let_go(&self.store.originals_by_use(), !dry)?;
        Some((gone.len(), gone.iter().map(|x| x.len).sum()))
    }

    /// Keep a cache within its limit: the originals not opened for the longest time go, down to nine tenths of it. With no
    /// room on the disk, all of them.
    pub(crate) fn trim_cache(&self) {
        if !self.is_cache() {
            return;
        }
        let limit = match self.live.cache_limit.load(Ordering::Relaxed) {
            0 => LIMIT,
            n => n,
        };
        let sum = |l: &[HeldOriginal]| l.iter().map(|x| x.len).sum::<u64>();
        let held = self.store.originals_by_use();
        let full = self.store.full().is_some();
        if !full && sum(&held) <= limit {
            return;
        }
        // What could not come again does not count against the limit: it stays, however much it is.
        let Some(may) = self.let_go(&held, false) else { return };
        let total = sum(&may);
        let mut over = if full {
            u64::MAX
        } else if total > limit {
            total - limit / 10 * 9
        } else {
            0
        };
        let now = self.store.clock_ms();
        let mut go = vec![];
        for x in may {
            if over == 0 {
                break;
            }
            // (A date in the future is a clock that was set back, not a use.)
            if x.used <= now && now - x.used < IN_USE_MS {
                continue;
            }
            over = over.saturating_sub(x.len);
            go.push(x);
        }
        self.let_go(&go, true);
    }

    /// Of `list`, the originals that may go now; with `drop` they are gone when this returns. `None`: the engine does not
    /// answer (it does not run, or stops just now).
    fn let_go(&self, list: &[HeldOriginal], drop: bool) -> Option<Vec<HeldOriginal>> {
        let step = |part: Vec<HeldOriginal>| {
            let me = self.me.clone();
            let mut answer = None;
            self.with_node(|n| answer = Some(n.ask(move |m, h| me.upgrade().and_then(|s| s.let_go_now(m, h, part, drop)))));
            answer?.recv_timeout(Duration::from_secs(10)).ok()
        };
        let mut out = vec![];
        if list.is_empty() {
            step(vec![])?; // (an answer, or none)
        }
        for part in list.chunks(BATCH) {
            for _ in 0..40 {
                if let Some(l) = step(part.to_vec())? {
                    out.extend(l);
                    break;
                }
                std::thread::sleep(Duration::from_millis(50)); // (a file is being replaced)
            }
        }
        Some(out)
    }

    /// [`Session::let_go`] for a few, on the engine's thread. `None`: not at this moment.
    fn let_go_now(&self, m: &Machine, h: &StoreHost, list: Vec<HeldOriginal>, drop: bool) -> Option<Vec<HeldOriginal>> {
        // `may_evict_at` leaves the role to its caller.
        if m.config().role != Role::Cache {
            return Some(vec![]);
        }
        // A better file put in the place of the one that was added (session_upgrade.rs) is there before its record, which
        // still names the key of the old one: the archives' word is about that one.
        let _writing = self.fill_writing.try_lock().ok()?;
        let store = h.store();
        let now = store.clock_ms();
        let may = |id: &str| {
            // The key of the record as the store has it now: none while the merged view is behind.
            let fk = store.with(|rep| rep.record(id).filter(|r| r.is_live()).and_then(|r| lock(&self.merger).file(r).map(|f| f.fk.clone())));
            fk.is_some_and(|k| !k.is_empty() && m.may_evict_at(id, &gleanash_core::file_key_id(&k), now))
        };
        Some(list.into_iter().filter(|x| may(&x.id) && (!drop || store.drop_blob(&x.id, BlobKind::Original).is_ok())).collect())
    }

    /// Tests: as while a file is being replaced.
    #[cfg(test)]
    pub(crate) fn hold_files(&self) -> std::sync::MutexGuard<'_, ()> {
        lock(&self.fill_writing)
    }
}
