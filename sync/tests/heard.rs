//! Hearsay about archives (`who_has` / `held_by`)
//! on one engine fed by hand: what a cache accepts from a peer that
//! says it heard of an archive's acknowledgement, and what it never does with
//! it. The three-device story is `model_blobs.rs`
//! (`hearsay_clears_only_here_but_not_eviction`).

use gleanash_core::member::EpochId;
use gleanash_core::wire::{BlobKind, HeldAck, Msg, Role};
use gleanash_core::{Applied, Delta, Dot, Listing, Op, Record, Replica, VClock};
use gleanash_sync::*;
use std::cell::RefCell;
use std::collections::BTreeSet;

fn ce(e: gleanash_core::Error) -> HostError {
    HostError::Core(e)
}

struct H {
    rep: Replica,
    /// What `Host::archive_whos` says (None: the host cannot tell).
    archives: RefCell<Option<BTreeSet<String>>>,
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
    fn file_key(&self, _id: &str) -> Option<String> {
        Some("k1".into())
    }
    fn wall_ms(&self) -> Option<u64> {
        Some(1_800_000_000_000)
    }
    fn archive_whos(&self) -> Option<BTreeSet<String>> {
        self.archives.borrow().clone()
    }
}

/// A cache engine holding the original of "photo1" and "photo2", nobody's
/// acknowledgement for either.
struct Eng {
    h: H,
    m: Machine,
    now: u64,
    saved: Option<String>,
    sent: Vec<(String, Msg)>,
}

impl Eng {
    fn new(state: Option<&str>) -> Eng {
        let mut rep = Replica::new("lib", "phone");
        rep.commit(&[Op::Put { id: "photo1".into(), kind: "i".into(), v: "sealed1".into(), k: None }, Op::Put { id: "photo2".into(), kind: "i".into(), v: "sealed2".into(), k: None }]).unwrap();
        let h = H { rep, archives: RefCell::new(None) };
        let m = Machine::new(Config { role: Role::Cache, local_only_ms: 0, ..Config::default() }, &h, state);
        let mut e = Eng { h, m, now: 1000, saved: state.map(String::from), sent: vec![] };
        e.feed(Input::Changed);
        e
    }
    fn feed(&mut self, i: Input) {
        self.now += 10;
        for a in self.m.handle(&mut self.h, self.now, i) {
            match a {
                Action::SaveState { json } => self.saved = Some(json),
                Action::Send { peer, msg } => self.sent.push((peer, msg)),
                _ => {}
            }
        }
    }
    fn hello(&self, device: &str, role: Role, heard: bool) -> Msg {
        Msg::Hello { lib: "lib".into(), device: device.into(), v: VClock::new(), h: VClock::new(), digest: String::new(), role, proto: 1, epoch: Default::default(), linger: false, chain: vec![], range: false, heard }
    }
    fn peer(&mut self, peer: &str, device: &str, role: Role, heard: bool) {
        self.feed(Input::PeerUp { peer: peer.into(), device: device.into(), kind: "web".into(), path: Path::Direct });
        let hello = self.hello(device, role, heard);
        self.feed(Input::Message { peer: peer.into(), msg: hello });
    }
    fn say(&mut self, peer: &str, msg: Msg) {
        self.feed(Input::Message { peer: peer.into(), msg });
    }
    fn held(&mut self, peer: &str, acks: &[(&str, &str, &str)], v: &VClock, epoch: EpochId) {
        let acks = acks.iter().map(|(id, who, fk)| HeldAck { id: (*id).into(), who: (*who).into(), fk: (*fk).into() }).collect();
        self.say(peer, Msg::HeldBy { acks, v: v.clone(), epoch });
    }
    fn who_has(&self, peer: &str) -> Vec<Vec<String>> {
        self.sent.iter().filter(|(p, _)| p == peer).filter_map(|(_, m)| if let Msg::WhoHas { ids } = m { Some(ids.clone()) } else { None }).collect()
    }
    fn only_here(&self) -> Vec<String> {
        self.m.local_only().iter().cloned().collect()
    }
}

fn dots(e: &Eng) -> VClock {
    e.h.rep.vector().clone()
}

#[test]
fn a_cache_asks_a_heard_peer_that_is_no_archive_and_keeps_offering_to_archives() {
    let mut e = Eng::new(None);
    assert_eq!(e.only_here(), ["photo1", "photo2"]);
    // An archive is offered the originals as before; no `who_has` for it.
    e.peer("pc", "devpc", Role::Archive, true);
    assert!(e.sent.iter().any(|(p, m)| p == "pc" && matches!(m, Msg::BlobOffer { ids } if ids.len() == 2)));
    assert!(e.who_has("pc").is_empty(), "an archive is offered, not asked");
    // A phone that said `heard` is asked once, for both ids.
    e.peer("c", "devc", Role::Cache, true);
    assert_eq!(e.who_has("c"), vec![vec!["photo1".to_string(), "photo2".to_string()]]);
    // Not again for the same ids, not even when the set is recomputed.
    e.feed(Input::Changed);
    e.feed(Input::Tick);
    assert_eq!(e.who_has("c").len(), 1);
    // The answer clears photo1 (and the record: the vector covers its dots), but not photo2.
    let v = dots(&e);
    e.held("c", &[("photo1", "d:devpc", "k1")], &v, EpochId::default());
    assert_eq!(e.only_here(), ["photo2"]);
    // `heard_clear` names what hearsay alone cleared (an item no longer listed for another reason is not in it).
    assert_eq!(e.m.status(&e.h).heard_clear, ["photo1"]);
    assert!(e.m.state().acks.is_empty() && e.m.state().safe_v.is_empty(), "hearsay stays out of acks and safe_v");
    assert!(!e.m.may_evict("photo1", "k1"), "a heard acknowledgement drops nothing");
    assert!(e.m.status(&e.h).local_records.is_empty(), "the heard vector covers the records");
    // A new session with the archive offers photo1 again (the offer reads acks only).
    e.feed(Input::PeerDown { peer: "pc".into() });
    e.sent.clear();
    e.peer("pc", "devpc", Role::Archive, true);
    assert!(e.sent.iter().any(|(p, m)| p == "pc" && matches!(m, Msg::BlobOffer { ids } if ids.contains(&"photo1".to_string()))), "{:?}", e.sent);
    // The archive's own acknowledgement lets it go.
    e.say("pc", Msg::BlobHave { id: "photo1".into(), kind: BlobKind::Original, verified: true, fk: "k1".into() });
    assert!(e.m.may_evict("photo1", "k1"));
}

#[test]
fn a_peer_without_heard_is_never_sent_or_believed() {
    let mut e = Eng::new(None);
    e.peer("old", "devold", Role::Cache, false);
    assert!(e.who_has("old").is_empty());
    e.feed(Input::Changed);
    assert!(e.who_has("old").is_empty());
    // It is not answered either.
    e.say("old", Msg::WhoHas { ids: vec!["photo1".into()] });
    assert!(!e.sent.iter().any(|(_, m)| matches!(m, Msg::HeldBy { .. })));
    // And an answer it was never asked for counts for nothing.
    let v = dots(&e);
    e.held("old", &[("photo1", "d:devpc", "k1")], &v, EpochId::default());
    assert_eq!(e.only_here(), ["photo1", "photo2"]);
}

#[test]
fn only_what_was_asked_from_a_known_archive_in_the_same_epoch_counts() {
    let mut e = Eng::new(None);
    e.peer("c", "devc", Role::Cache, true);
    let v = dots(&e);
    // Another epoch: nothing is taken, not even the vector.
    e.held("c", &[("photo1", "d:devpc", "k1")], &v, EpochId { n: 1, id: "e1".into() });
    assert_eq!(e.only_here(), ["photo1", "photo2"]);
    assert!(e.m.state().heard.v.is_empty());
    // Not a device name, an empty key, an id that was not asked, a made-up id.
    e.held("c", &[("photo1", "pc", "k1"), ("photo1", "d:devpc", ""), ("other", "d:devpc", "k1"), ("../x", "d:devpc", "k1")], &VClock::new(), EpochId::default());
    assert_eq!(e.only_here(), ["photo1", "photo2"]);
    assert!(e.m.state().heard.acks.is_empty());
    // A host that tells the archives: a device that is no archive in its records counts for nothing.
    *e.h.archives.borrow_mut() = Some(["d:devnas".to_string()].into());
    let v = dots(&e);
    e.held("c", &[("photo1", "d:devpc", "k1"), ("photo2", "d:devnas", "k1")], &v, EpochId::default());
    assert_eq!(e.only_here(), ["photo1"], "only the nas is an archive");
    // The pc was one and the records now say it is not: what was heard of it goes.
    *e.h.archives.borrow_mut() = Some(BTreeSet::new());
    e.feed(Input::Changed);
    e.feed(Input::Tick);
    assert_eq!(e.only_here(), ["photo1", "photo2"]);
    assert!(e.m.state().heard.acks.is_empty());
}

#[test]
fn a_different_file_key_does_not_count_and_a_withdrawn_archive_takes_its_hearsay_along() {
    let mut e = Eng::new(None);
    e.peer("c", "devc", Role::Cache, true);
    let v = dots(&e);
    e.held("c", &[("photo1", "d:devpc", "k2"), ("photo2", "d:devpc", "k1")], &v, EpochId::default());
    assert_eq!(e.only_here(), ["photo1"], "the host's record names k1: only photo2's acknowledgement is for it");
    // The pc says itself that it is no archive any more (a hello): what was heard of it is withdrawn.
    e.peer("pc", "devpc", Role::Cache, true);
    // (A cache is not an archive: its hello withdraws `d:devpc`.)
    assert_eq!(e.only_here(), ["photo1", "photo2"]);
}

#[test]
fn heard_state_is_saved_forgets_its_vector_with_the_epoch_and_answers_others() {
    let mut e = Eng::new(None);
    e.peer("c", "devc", Role::Cache, true);
    let v = dots(&e);
    e.held("c", &[("photo1", "d:devpc", "k1")], &v, EpochId::default());
    // Tick past the save timer.
    e.now += 10_000;
    e.feed(Input::Tick);
    let saved = e.saved.clone().expect("saved");
    let e2 = Eng::new(Some(&saved));
    assert_eq!(e2.m.state().heard, e.m.state().heard);
    assert!(e2.m.state().heard.acks.contains_key("photo1") && !e2.m.state().heard.v.is_empty());
    // It passes the hearsay on, with its own knowledge, to a peer that asks (and only a `heard` one).
    let mut e3 = Eng::new(Some(&saved));
    e3.peer("d", "devd", Role::Cache, true);
    e3.say("d", Msg::WhoHas { ids: vec!["photo1".into(), "photo2".into(), "bad id".into()] });
    let got = e3.sent.iter().rev().find_map(|(p, m)| if let (true, Msg::HeldBy { acks, v, epoch }) = (p == "d", m) { Some((acks.clone(), v.clone(), epoch.clone())) } else { None }).expect("held_by");
    assert_eq!(got.0, vec![HeldAck { id: "photo1".into(), who: "d:devpc".into(), fk: "k1".into() }]);
    assert!(!got.1.is_empty());
    assert_eq!(got.2, EpochId::default());
}

/// After a disconnect forgot what the archives had confirmed
/// (`safe_v`), the status says "checking again with the archive" instead of a
/// count, until an archive (not any device) shows its vector. Display only:
/// saved with the state, gone from it once over.
#[test]
fn recheck_lasts_until_an_archive_says_hello() {
    let mut e = Eng::new(Some(r#"{"recheck":true}"#));
    assert!(e.m.status(&e.h).recheck);
    e.peer("c", "devc", Role::Cache, false);
    assert!(e.m.status(&e.h).recheck, "a cache cannot end it");
    e.peer("p", "devpc", Role::Archive, false);
    assert!(!e.m.status(&e.h).recheck);
    e.now += 10_000;
    e.feed(Input::Tick);
    assert!(!e.saved.clone().expect("saved").contains("recheck"));
    // A state without the flag (every older state) shows nothing.
    let e2 = Eng::new(None);
    assert!(!e2.m.status(&e2.h).recheck);
}
