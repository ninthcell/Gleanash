//! `update-state.json` (in the profile folder): what the app has learned
//! about updates and must remember between runs. This crate defines the type
//! and its JSON; reading and writing the file is the desktop backend's job.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

use crate::verify::Signed;

/// At most this many failed sequence numbers are kept (the newest).
const MAX_FAILED: usize = 32;

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct State {
    pub format: u32,
    /// The largest `seq` this profile has accepted for installing. A manifest
    /// must be strictly newer than this and than the running exe's own seq.
    /// A reserve key's manifest with a smaller `seq` lowers it
    /// ([`State::note_seen`]).
    pub max_seq: u64,
    /// Names of update keys revoked by a verified manifest. Never shrinks.
    pub revoked: BTreeSet<String>,
    /// The newest authentic manifest this profile has looked at, as
    /// (`seen_seq`, `seen_issued`): a manifest older than this pair is a
    /// replay ([`State::is_stale`]). `issued` is Unix seconds. Zero: none yet.
    pub seen_seq: u64,
    pub seen_issued: u64,
    /// The same pair for manifests with a reserve key's signature, which only
    /// such manifests move. Zero: none yet.
    pub reserve_seq: u64,
    pub reserve_issued: u64,
    /// Sequence numbers whose download, check or start failed.
    pub failed_seqs: BTreeSet<u64>,
    /// Lower-case hex of 16 random bytes, made once, never sent anywhere
    /// (the rollout bucket, §5-4). Empty until [`State::ensure_profile_random`].
    pub profile_random: String,
}

impl State {
    pub fn new() -> State {
        State { format: 1, ..State::default() }
    }

    /// A damaged or unknown file is the caller's to replace with
    /// [`State::new`] (the revocations are then lost; keep a copy if the
    /// file is only unreadable).
    pub fn from_json(s: &str) -> Option<State> {
        let mut st: State = serde_json::from_str(s).ok()?;
        if st.format == 0 {
            st.format = 1;
        }
        (st.format == 1).then_some(st)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("state serializes") + "\n"
    }

    /// Remember the revocations of a manifest that verified (the ones that
    /// count: [`Signed::revoke`], trusted primary keys only).
    /// True when the set grew (write the file).
    pub fn apply_revocations(&mut self, signed: &Signed) -> bool {
        let before = self.revoked.len();
        self.revoked.extend(signed.revoke.iter().cloned());
        self.revoked.len() != before
    }

    /// A manifest older than the newest one seen: a smaller `seq`, or the
    /// same `seq` issued earlier. A larger `seq` is never stale, whatever its
    /// `issued` says (a wrong clock at the owner must not lock the app out
    /// for good); the same manifest again is not stale.
    ///
    /// A reserve key's manifest ([`Signed::reserve`]) is compared with the
    /// newest one of a reserve key only: whatever a primary key signed, it
    /// cannot make the recovery release stale.
    pub fn is_stale(&self, signed: &Signed) -> bool {
        let (seq, at) = if signed.reserve { (self.reserve_seq, self.reserve_issued) } else { (self.seen_seq, self.seen_issued) };
        let m = &signed.manifest;
        m.seq < seq || (m.seq == seq && m.issued_unix().is_some_and(|t| t < at))
    }

    /// Record an authentic manifest (one that passed [`crate::verify_signed`])
    /// as seen, unless it is [stale](State::is_stale). True when something
    /// changed (write the file).
    ///
    /// A primary key's manifest only moves the pair forward. A reserve key's
    /// manifest replaces it, backwards too, and lowers `max_seq` when that is
    /// above its own `seq`: a leaked primary key that signed a huge `seq` (or
    /// a far future `issued`) is undone by the next release the reserve key
    /// signs, with an ordinary `seq`.
    pub fn note_seen(&mut self, signed: &Signed) -> bool {
        let m = &signed.manifest;
        let Some(issued) = m.issued_unix() else { return false };
        if self.is_stale(signed) {
            return false;
        }
        let before = (self.seen_seq, self.seen_issued, self.reserve_seq, self.reserve_issued, self.max_seq);
        (self.seen_seq, self.seen_issued) = (m.seq, issued);
        if signed.reserve {
            (self.reserve_seq, self.reserve_issued) = (m.seq, issued);
            if self.max_seq > m.seq {
                // `m` itself must still be newer than what was accepted.
                self.max_seq = m.seq.saturating_sub(1);
            }
        }
        before != (self.seen_seq, self.seen_issued, self.reserve_seq, self.reserve_issued, self.max_seq)
    }

    /// Raise the accepted sequence number (never lowers it).
    pub fn accept_seq(&mut self, seq: u64) {
        self.max_seq = self.max_seq.max(seq);
    }

    pub fn mark_failed(&mut self, seq: u64) {
        self.failed_seqs.insert(seq);
        while self.failed_seqs.len() > MAX_FAILED {
            let first = *self.failed_seqs.iter().next().expect("not empty");
            self.failed_seqs.remove(&first);
        }
    }

    pub fn has_failed(&self, seq: u64) -> bool {
        self.failed_seqs.contains(&seq)
    }

    /// Store `random` as the profile value unless a valid one exists.
    /// True when it was stored (write the file).
    pub fn ensure_profile_random(&mut self, random: [u8; 16]) -> bool {
        if self.profile_bytes().is_some() {
            return false;
        }
        self.profile_random = random.iter().map(|b| format!("{b:02x}")).collect();
        true
    }

    fn profile_bytes(&self) -> Option<[u8; 16]> {
        let s = &self.profile_random;
        if s.len() != 32 {
            return None;
        }
        let mut out = [0u8; 16];
        for (i, o) in out.iter_mut().enumerate() {
            *o = u8::from_str_radix(s.get(2 * i..2 * i + 2)?, 16).ok()?;
        }
        Some(out)
    }

    /// Does this profile fall in the rollout of `seq`? False until the
    /// profile value exists.
    pub fn in_rollout(&self, seq: u64, rollout: u32) -> bool {
        self.profile_bytes().is_some_and(|r| rollout_allows(&r, seq, rollout))
    }
}

/// The bucket 0..=99 of a profile for one release: the first 8 bytes of
/// `SHA-256("gleanash-rollout-v1\0" || random || seq as 8 bytes big endian)`
/// as a big-endian number, modulo 100.
pub fn rollout_bucket(random: &[u8; 16], seq: u64) -> u32 {
    let mut h = Sha256::new();
    h.update(b"gleanash-rollout-v1\0");
    h.update(random);
    h.update(seq.to_be_bytes());
    let d = h.finalize();
    (u64::from_be_bytes(d[..8].try_into().expect("8 bytes")) % 100) as u32
}

/// `bucket < rollout`: 0 lets nobody in, 100 or more everybody.
pub fn rollout_allows(random: &[u8; 16], seq: u64, rollout: u32) -> bool {
    rollout_bucket(random, seq) < rollout
}
