//! The eviction rule (OBLIGATIONS N2) on one
//! `cache` engine fed by hand: an archive's acknowledgement lets it drop its
//! copy of an original only while it has seen that archive alive recently
//! (a session with it within `Config::archive_seen_ms`, dated by its own wall
//! clock, `Host::wall_ms`), or when two archives acknowledged it. Sightings
//! are kept in `SyncState` across restarts; a clock that went back does not
//! make an old sighting fresh.

use gleanash_core::member::{Card, Chain};
use gleanash_core::wire::{BlobKind, Msg, Role};
use gleanash_core::{Applied, Delta, Dot, Listing, Op, Record, Replica, VClock};
use gleanash_sync::*;
use std::cell::Cell;

const DAY: u64 = 24 * 3600 * 1000;
const HOUR: u64 = 3600 * 1000;
/// A wall clock (ms since 1970) in 2027.
const T0: u64 = 1_800_000_000_000;

struct H {
    rep: Replica,
    wall: Cell<Option<u64>>,
}

fn ce(e: gleanash_core::Error) -> HostError {
    HostError::Core(e)
}

impl Host for H {
    fn hello(&self) -> HelloInfo {
        let r = &self.rep;
        HelloInfo { lib: r.lib_id().into(), device: r.device().into(), counter: r.counter(), v: r.hello_vector(), h: r.horizon().clone(), digest: r.exposed_digest() }
    }
    fn delta_for(&self, peer: &VClock) -> Result<Delta, HostError> {
        self.rep.delta_for(peer).map_err(ce)
    }
    fn apply_delta(&mut self, d: &Delta) -> Result<Applied, HostError> {
        self.rep.apply_delta(d).map_err(ce)
    }
    fn listing(&self) -> Result<Listing, HostError> {
        self.rep.listing().map_err(ce)
    }
    fn full_wants(&self, l: &Listing) -> Vec<Dot> {
        self.rep.full_wants(l)
    }
    fn fetch(&self, dots: &[Dot]) -> Result<Vec<Record>, HostError> {
        self.rep.fetch(dots).map_err(ce)
    }
    fn apply_full(&mut self, l: &Listing, fetched: &[Record]) -> Result<Applied, HostError> {
        self.rep.apply_full(l, fetched).map_err(ce)
    }
    fn rotate(&mut self) -> Result<String, HostError> {
        Err(HostError::Other("no rotation here".into()))
    }
    fn items(&self, f: &mut dyn FnMut(&Record)) {
        for r in self.rep.records().filter(|r| r.kind == "i" && r.is_live()) {
            f(r);
        }
    }
    fn has_blob(&self, _id: &str, kind: BlobKind) -> bool {
        kind == BlobKind::Original
    }
    fn blob_len(&self, _id: &str, kind: BlobKind) -> Option<u64> {
        (kind == BlobKind::Original).then_some(10)
    }
    fn blob_partial(&self, _: &str, _: BlobKind) -> u64 {
        0
    }
    fn missing_blobs(&self, _: BlobKind) -> Vec<String> {
        vec![]
    }
    fn wall_ms(&self) -> Option<u64> {
        self.wall.get()
    }
}

/// A cache engine holding the original of "photo1" (and "photo2").
struct Eng {
    h: H,
    m: Machine,
    now: u64,
    saved: Option<String>,
}

fn cfg() -> Config {
    Config { role: Role::Cache, ..Config::default() }
}

impl Eng {
    fn new(wall: u64, state: Option<&str>) -> Eng {
        let mut rep = Replica::new("lib", "phone");
        rep.commit(&[Op::Put { id: "photo1".into(), kind: "i".into(), v: "sealed1".into(), k: None }, Op::Put { id: "photo2".into(), kind: "i".into(), v: "sealed2".into(), k: None }]).unwrap();
        let h = H { rep, wall: Cell::new(Some(wall)) };
        let m = Machine::new(cfg(), &h, state);
        Eng { h, m, now: 1000, saved: state.map(String::from) }
    }
    fn feed(&mut self, wall: u64, i: Input) {
        self.now += 10;
        self.h.wall.set(Some(wall));
        for a in self.m.handle(&mut self.h, self.now, i) {
            if let Action::SaveState { json } = a {
                self.saved = Some(json);
            }
        }
    }
    /// A session with an archive (`chain` empty: it acknowledges as `d:<device>`).
    fn archive_up(&mut self, wall: u64, peer: &str, device: &str, chain: Chain) {
        self.feed(wall, Input::PeerUp { peer: peer.into(), device: device.into(), kind: "desktop".into(), path: Path::Direct });
        let hello = Msg::Hello { lib: "lib".into(), device: device.into(), v: VClock::new(), h: VClock::new(), digest: String::new(), role: Role::Archive, proto: 1, epoch: Default::default(), linger: false, chain, range: false, heard: false };
        self.feed(wall, Input::Message { peer: peer.into(), msg: hello });
    }
    fn have(&mut self, wall: u64, peer: &str, id: &str, fk: &str) {
        self.feed(wall, Input::Message { peer: peer.into(), msg: Msg::BlobHave { id: id.into(), kind: BlobKind::Original, verified: true, fk: fk.into() } });
    }
    fn down(&mut self, wall: u64, peer: &str) {
        self.feed(wall, Input::PeerDown { peer: peer.into() });
    }
    /// Let the save timer run out: the last saved state.
    fn save(&mut self, wall: u64) -> String {
        self.now += 10_000;
        self.feed(wall, Input::Tick);
        self.saved.clone().expect("state saved")
    }
    fn may(&self, id: &str, fk: &str, wall: u64) -> bool {
        self.m.may_evict_at(id, fk, wall)
    }
    fn unseen(&self, wall: u64) -> Vec<UnseenArchive> {
        self.h.wall.set(Some(wall));
        self.m.status(&self.h).archives_unseen
    }
}

/// A member's chain of one card (its id: from the signing key, a model key
/// of the real ML-DSA-87 size).
fn member(n: u8) -> Chain {
    let mut raw = vec![4u8];
    raw.extend(std::iter::repeat_n(n, gleanash_core::member::SIGN_KEY_LEN - 1));
    vec![Card { sign: gleanash_core::sha256::b64e(&raw), rk: "E".into(), cert: Default::default() }]
}

#[test]
fn an_archive_counts_for_seven_days_after_it_was_last_seen() {
    let mut e = Eng::new(T0, None);
    e.archive_up(T0, "p1", "pc", vec![]);
    e.have(T0, "p1", "photo1", "k1");
    // Connected: its word counts, whatever the clock says.
    assert!(e.may("photo1", "k1", T0) && e.may("photo1", "k1", T0 + 30 * DAY));
    assert!(!e.may("photo1", "k2", T0), "only for the key it named (A11)");
    assert!(!e.may("photo2", "k1", T0), "only what it acknowledged");
    // The session ends an hour later: seen alive until then.
    let gone = T0 + HOUR;
    e.down(gone, "p1");
    assert_eq!(e.m.state().seen.get("d:pc").map(|s| s.at), Some(gone));
    assert!(e.may("photo1", "k1", gone + 6 * DAY));
    assert!(e.may("photo1", "k1", gone + 7 * DAY - 1));
    assert!(!e.may("photo1", "k1", gone + 7 * DAY), "not seen for 7 days: kept (N2)");
    assert!(!e.may("photo1", "k1", gone + 300 * DAY));
    // `may_evict` judges at the wall clock of the last input.
    e.feed(gone + 8 * DAY, Input::Tick);
    assert!(!e.m.may_evict("photo1", "k1"));
    // An original kept for that reason is not "cleared by hearsay": only what other devices passed on is.
    assert!(e.m.status(&e.h).heard_clear.is_empty());
    // The person is told why (the devices tab, archive_warning).
    assert!(e.unseen(gone + 6 * DAY).is_empty());
    assert_eq!(e.unseen(gone + 8 * DAY), vec![UnseenArchive { who: "d:pc".into(), device: "pc".into(), days: 8 }]);
    // It comes back: its word counts again, the notice goes.
    e.archive_up(gone + 9 * DAY, "p1", "pc", vec![]);
    assert!(e.may("photo1", "k1", gone + 9 * DAY));
    assert!(e.unseen(gone + 9 * DAY).is_empty());
}

#[test]
fn a_clock_that_went_back_does_not_make_an_old_sighting_fresh() {
    let mut e = Eng::new(T0, None);
    e.archive_up(T0, "p1", "pc", vec![]);
    e.have(T0, "p1", "photo1", "k1");
    e.down(T0, "p1");
    // The clock is set back (by a day, by a year): the sighting is dated
    // after "now", so it does not count until the archive is seen again.
    assert!(!e.may("photo1", "k1", T0 - 1));
    assert!(!e.may("photo1", "k1", T0 - DAY));
    assert!(!e.may("photo1", "k1", T0 - 365 * DAY));
    // (Reading the elapsed time as 0, as a saturating subtraction would,
    // would keep it fresh for 7 days plus however far the clock went back.)
    // Seen again under the wrong clock: dated by it, and counts 7 days of it.
    let back = T0 - 30 * DAY;
    e.archive_up(back, "p1", "pc", vec![]);
    e.feed(back, Input::Tick);
    e.down(back, "p1");
    assert_eq!(e.m.state().seen.get("d:pc").map(|s| s.at), Some(back), "re-dated by the clock now, not kept at the later date");
    assert!(e.may("photo1", "k1", back + 6 * DAY) && !e.may("photo1", "k1", back + 7 * DAY));
    // The clock is put right again (forward): older than 7 days at once.
    assert!(!e.may("photo1", "k1", T0));
    // Connected while the clock goes back: re-dated at once (not only at the end).
    e.archive_up(T0, "p1", "pc", vec![]);
    e.feed(T0 - 2 * DAY, Input::Tick);
    assert_eq!(e.m.state().seen.get("d:pc").map(|s| s.at), Some(T0 - 2 * DAY));
}

#[test]
fn two_archives_count_without_being_seen() {
    let mut e = Eng::new(T0, None);
    e.archive_up(T0, "p1", "pc", member(1));
    e.archive_up(T0, "p2", "nas", member(2));
    e.have(T0, "p1", "photo1", "k1");
    e.have(T0, "p2", "photo1", "k1");
    // photo2: the second archive holds it under another key (A11).
    e.have(T0, "p1", "photo2", "k1");
    e.have(T0, "p2", "photo2", "k9");
    e.down(T0, "p1");
    e.down(T0, "p2");
    let late = T0 + 60 * DAY;
    assert!(e.may("photo1", "k1", late), "two archives hold it for this key");
    assert!(!e.may("photo2", "k1", late), "only one archive for this key, not seen for 60 days");
    // Both are named as not seen (each once, by member id).
    let u = e.unseen(late);
    assert!(u.iter().all(|x| x.who.starts_with("m:") && x.days == 60), "{u:?}");
    let names: std::collections::BTreeSet<String> = u.into_iter().map(|x| x.device).collect();
    assert_eq!(names, ["nas", "pc"].iter().map(|s| s.to_string()).collect());
}

#[test]
fn two_device_ids_without_a_member_id_count_once() {
    // An archive that showed no chain acknowledges under its device id; a
    // rotation gives it another (the same disk): that is not two archives.
    let mut e = Eng::new(T0, None);
    e.archive_up(T0, "p1", "pc", vec![]);
    e.have(T0, "p1", "photo1", "k1");
    e.down(T0, "p1");
    e.archive_up(T0, "p2", "pcr1", vec![]);
    e.have(T0, "p2", "photo1", "k1");
    e.down(T0, "p2");
    assert_eq!(e.m.state().acks.get("photo1").map(|m| m.len()), Some(2));
    assert!(e.may("photo1", "k1", T0 + DAY));
    assert!(!e.may("photo1", "k1", T0 + 8 * DAY), "one archive (maybe) under two ids, not seen for 8 days");
    // A member id and a device id may be the same archive too.
    let mut e = Eng::new(T0, None);
    e.archive_up(T0, "p1", "pc", vec![]);
    e.have(T0, "p1", "photo1", "k1");
    e.down(T0, "p1");
    e.archive_up(T0, "p2", "pc", member(1));
    e.have(T0, "p2", "photo1", "k1");
    e.down(T0, "p2");
    assert!(!e.may("photo1", "k1", T0 + 8 * DAY));
}

#[test]
fn sightings_survive_a_restart() {
    let mut e = Eng::new(T0, None);
    e.archive_up(T0, "p1", "pc", vec![]);
    e.have(T0, "p1", "photo1", "k1");
    e.down(T0 + HOUR, "p1");
    let json = e.save(T0 + HOUR);
    // A new engine from the saved state (the app restarted the next day).
    let e2 = Eng::new(T0 + DAY, Some(&json));
    assert_eq!(e2.m.state().seen.get("d:pc").map(|s| (s.at, s.device.as_str())), Some((T0 + HOUR, "pc")));
    assert!(e2.may("photo1", "k1", T0 + DAY));
    assert!(!e2.may("photo1", "k1", T0 + HOUR + 7 * DAY));
    // Restarted with the clock set back: not fresh.
    let e3 = Eng::new(T0 - DAY, Some(&json));
    assert!(!e3.may("photo1", "k1", T0 - DAY));
    // A state from before the rule (acknowledgements, no sightings): its
    // archives count only once seen again; the notice waits 7 days from now
    // (it cannot tell how long ago they were seen).
    let old = r#"{"safe_v":{},"acks":{"photo1":{"d:pc":"k1"}}}"#;
    let mut e4 = Eng::new(T0, Some(old));
    assert!(!e4.may("photo1", "k1", T0));
    e4.feed(T0, Input::Tick);
    assert_eq!(e4.m.state().seen_since, T0);
    assert!(e4.unseen(T0 + 6 * DAY).is_empty());
    assert_eq!(e4.unseen(T0 + 7 * DAY).len(), 1);
    e4.archive_up(T0 + 7 * DAY, "p1", "pc", vec![]);
    assert!(e4.may("photo1", "k1", T0 + 7 * DAY));
}

#[test]
fn a_crash_during_a_long_session_loses_at_most_an_hour_of_it() {
    // Connected for days: the sighting is written down again at least hourly
    // (saved with the state), so a crash without a PeerDown leaves a recent one.
    let mut e = Eng::new(T0, None);
    e.archive_up(T0, "p1", "pc", vec![]);
    e.have(T0, "p1", "photo1", "k1");
    let mut t = T0;
    while t < T0 + 3 * DAY {
        t += 10 * 60 * 1000;
        e.feed(t, Input::Tick);
    }
    let json = e.save(t);
    let e2 = Eng::new(t, Some(&json));
    let at = e2.m.state().seen.get("d:pc").unwrap().at;
    assert!(at + HOUR >= t && at <= t, "last sighting {at}, crash at {t}");
}
