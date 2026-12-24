//! What a `cache` says is only here (`Status::local_originals`, `Status::local_edits`) when its host keeps no marks of its own
//! (`Config::note_fetched`): an original that came from another device is that device's, as long as it is a member; what was
//! added here is only here until an archive has it. Display only: `may_evict` never reads it.

use gleanash_core::member::{cert_input, member_id, Card, Cert, Chain, EpochId, Rekey, SigCheck, Tree, bound_lib_id, MemberId};
use gleanash_core::sha256::{b64d, b64e, hex, sha256};
use gleanash_core::wire::{BlobKind, Msg, Role};
use gleanash_core::{Applied, Delta, Dot, Listing, Op, Record, Replica, VClock};
use gleanash_sync::*;
use std::collections::{BTreeMap, BTreeSet};

fn ce(e: gleanash_core::Error) -> HostError {
    HostError::Core(e)
}

struct H {
    rep: Replica,
    originals: BTreeSet<String>,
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
    fn has_blob(&self, id: &str, kind: BlobKind) -> bool {
        kind == BlobKind::Original && self.originals.contains(id)
    }
    fn blob_len(&self, id: &str, kind: BlobKind) -> Option<u64> {
        self.has_blob(id, kind).then_some(10)
    }
    fn blob_partial(&self, _: &str, _: BlobKind) -> u64 {
        0
    }
    fn missing_blobs(&self, _: BlobKind) -> Vec<String> {
        vec![]
    }
    fn held_originals(&self) -> Vec<String> {
        self.originals.iter().cloned().collect()
    }
    fn wall_ms(&self) -> Option<u64> {
        Some(1_800_000_000_000)
    }
}

// Model keys and signatures, as in `member.rs`.
fn key(seed: u8, rk: bool) -> String {
    let mut b = vec![4u8, seed];
    b.resize(if rk { 1568 } else { 2592 }, seed);
    b64e(&b)
}
fn sign(seed: u8, msg: &str) -> String {
    format!("sig:{seed}:{}", hex(&sha256(msg.as_bytes())))
}
fn verify(checks: &[SigCheck]) -> Vec<SigCheck> {
    checks.iter().filter(|c| c.sig == sign(b64d(&c.key).map(|b| b[1]).unwrap_or(0), &c.msg)).cloned().collect()
}
fn lib() -> String {
    bound_lib_id(&key(1, false)).unwrap()
}
/// The card of the device with keys `seed`, certified by the one with keys `by`.
fn card(seed: u8, by: u8) -> Card {
    let (s, e) = (key(seed, false), key(seed, true));
    let (by_id, g) = (member_id(&key(by, false)).unwrap(), EpochId::genesis());
    let sig = sign(by, &cert_input(&lib(), &s, &e, &by_id, &g, 1000));
    Card { cert: Cert { by: by_id, epoch: g, at: 1000, sig }, sign: s, rk: e }
}

/// The phone: a cache that added "mine" (with its original) and got the record "theirs" from the archive "pc".
struct Phone {
    h: H,
    m: Machine,
    now: u64,
    saved: Option<String>,
    /// What the pc has shown it holds.
    pc_v: VClock,
}

fn cfg(room: EpochId, role: Role) -> Config {
    Config { role, note_fetched: true, local_only_ms: 0, save_ms: 0, room, ..Config::default() }
}

impl Phone {
    fn new() -> Phone {
        let mut pc = Replica::new(lib(), "pcdev");
        pc.commit(&[Op::Put { id: "theirs".into(), kind: "i".into(), v: "sealed1".into(), k: None }]).unwrap();
        let mut rep = Replica::new(lib(), "phone");
        rep.apply_delta(&pc.delta_for(rep.vector()).unwrap()).unwrap();
        rep.commit(&[Op::Put { id: "mine".into(), kind: "i".into(), v: "sealed2".into(), k: None }]).unwrap();
        let h = H { rep, originals: ["mine".to_string()].into() };
        let m = Machine::new(cfg(EpochId::genesis(), Role::Cache), &h, None);
        let mut p = Phone { h, m, now: 1000, saved: None, pc_v: pc.vector().clone() };
        p.feed(Input::Changed);
        p
    }
    /// The engine again, from what it saved.
    fn restart(&mut self, cfg: Config) {
        let state = self.saved.clone().expect("a saved state");
        self.m = Machine::new(cfg, &self.h, Some(&state));
        self.feed(Input::Changed);
    }
    fn feed(&mut self, i: Input) -> Vec<Action> {
        self.now += 10;
        let acts = self.m.handle(&mut self.h, self.now, i);
        for a in &acts {
            if let Action::SaveState { json } = a {
                self.saved = Some(json.clone());
            }
        }
        acts
    }
    fn say(&mut self, msg: Msg) -> Vec<Action> {
        self.feed(Input::Message { peer: "p".into(), msg })
    }
    fn pc_up(&mut self) {
        let hello = Msg::Hello { lib: lib(), device: "pcdev".into(), v: self.pc_v.clone(), h: VClock::new(), digest: String::new(), role: Role::Archive, proto: 1, epoch: EpochId::genesis(), linger: false, chain: vec![card(1, 1), card(2, 1)], range: false, heard: false };
        self.feed(Input::PeerUp { peer: "p".into(), device: "pcdev".into(), kind: "desktop".into(), path: Path::Direct });
        self.say(hello);
    }
    /// The person opens "theirs": the original comes from the pc, which cannot check its copy (its folder is locked there),
    /// so nobody acknowledges it.
    fn open_theirs(&mut self) {
        let id = "theirs".to_string();
        let acts = self.feed(Input::WantOriginal { id: id.clone() });
        assert!(acts.iter().any(|a| matches!(a, Action::Send { msg: Msg::BlobWant { id: i, .. }, .. } if *i == id)), "{acts:?}");
        self.say(Msg::BlobStart { id: id.clone(), kind: BlobKind::Original, stream: 1, offset: 0, total: 10 });
        let acts = self.feed(Input::Blob { peer: "p".into(), stream: 1, offset: 0, data: vec![7; 10] });
        assert!(acts.iter().any(|a| matches!(a, Action::FinishBlob { .. })), "{acts:?}");
        self.h.originals.insert(id.clone());
        let acts = self.feed(Input::BlobStored { id: id.clone(), kind: BlobKind::Original, result: Ok(()), verdict: Verdict::Good, fk: "k1".into() });
        assert!(acts.iter().any(|a| matches!(a, Action::Note { note: Note::BlobReady { .. } })), "{acts:?}");
    }
    fn settle(&mut self) {
        self.feed(Input::Tick);
        self.now += 5000;
        self.feed(Input::Tick);
    }
    fn status(&self) -> Status {
        self.m.status(&self.h)
    }
}

#[test]
fn an_original_from_another_device_is_not_only_here() {
    let mut p = Phone::new();
    p.pc_up();
    p.settle();
    let s = p.status();
    assert_eq!((s.local_only.clone(), s.local_edits.clone(), s.local_originals), (vec!["mine".to_string()], vec!["mine".to_string()], vec!["mine".to_string()]));
    p.open_theirs();
    // At once, and after the recount: no moment at which it reads as only here.
    assert_eq!(p.status().local_originals, ["mine"]);
    p.settle();
    let s = p.status();
    // The engine's own set names it (its copy here is not acknowledged): it is offered, and never dropped.
    assert_eq!(s.local_only, ["mine", "theirs"]);
    assert_eq!((s.local_originals, s.local_edits), (vec!["mine".to_string()], vec!["mine".to_string()]));
    assert!(!p.m.may_evict("theirs", "k1"), "where it came from permits nothing");
    // It says the same after a restart.
    p.restart(cfg(EpochId::genesis(), Role::Cache));
    p.settle();
    assert_eq!(p.status().local_originals, ["mine"]);
    // The archive has the picture added here, not its record yet: an edit only.
    p.pc_up();
    p.say(Msg::BlobHave { id: "mine".into(), kind: BlobKind::Original, verified: true, fk: "k2".into() });
    p.settle();
    let s = p.status();
    assert!(s.local_originals.is_empty(), "{:?}", s.local_originals);
    assert_eq!(s.local_edits, ["mine"]);
    // The copy goes: so does the note of where it came from.
    p.h.originals.remove("theirs");
    p.feed(Input::Changed);
    p.settle();
    assert!(p.m.state().fetched.is_empty());
}

#[test]
fn an_edit_of_theirs_is_an_edit_not_a_picture() {
    let mut p = Phone::new();
    p.pc_up();
    p.open_theirs();
    p.h.rep.commit(&[Op::Put { id: "theirs".into(), kind: "i".into(), v: "edited".into(), k: None }]).unwrap();
    p.feed(Input::Changed);
    p.settle();
    let s = p.status();
    assert_eq!((s.local_edits, s.local_originals), (vec!["mine".to_string(), "theirs".into()], vec!["mine".to_string()]));
}

#[test]
fn without_the_config_every_copy_no_archive_has_counts() {
    let mut p = Phone::new();
    p.feed(Input::Tick);
    p.restart(Config { note_fetched: false, ..cfg(EpochId::genesis(), Role::Cache) });
    p.pc_up();
    p.open_theirs();
    p.settle();
    assert!(p.m.state().fetched.is_empty());
    assert_eq!(p.status().local_originals, ["mine", "theirs"]);
}

/// An archive vouches for its copies, so others may have dropped theirs meanwhile: after it, every unacknowledged copy counts.
#[test]
fn a_time_as_an_archive_forgets_where_originals_came_from() {
    let mut p = Phone::new();
    p.pc_up();
    p.open_theirs();
    p.settle();
    p.feed(Input::SetRole { role: Role::Archive });
    p.feed(Input::SetRole { role: Role::Cache });
    p.settle();
    assert_eq!(p.status().local_originals, ["mine", "theirs"]);
    // The same when the engine was off while the role changed.
    let mut p = Phone::new();
    p.pc_up();
    p.open_theirs();
    p.settle();
    p.restart(cfg(EpochId::genesis(), Role::Archive));
    p.settle();
    p.restart(cfg(EpochId::genesis(), Role::Cache));
    p.settle();
    assert_eq!(p.status().local_originals, ["mine", "theirs"]);
}

/// The pc is disconnected: what came from it may be nowhere else now.
#[test]
fn a_disconnected_sender_no_longer_holds_anything() {
    let mut p = Phone::new();
    p.pc_up();
    p.open_theirs();
    p.settle();
    let (me, pc) = (vec![card(1, 1)], vec![card(1, 1), card(2, 1)]);
    assert_eq!(p.m.state().fetched.get("theirs"), Some(&format!("m:{}", pc[1].id())), "by its member id");
    let members: BTreeMap<MemberId, Chain> = [(me[0].id(), me.clone()), (pc[1].id(), pc.clone())].into();
    let mut doc = Rekey::draft(&lib(), &EpochId::genesis(), &me[0].id(), 2000, p.h.rep.vector(), &members, &[pc[1].id()].into());
    for m in doc.member_ids() {
        doc.wraps.insert(m, "W".into());
    }
    doc.sig = sign(1, &doc.signing_input());
    let ok = verify(&Tree::checks(std::slice::from_ref(&doc), &[]));
    // The engine of the new epoch's room, from the state of the old one.
    let e = doc.epoch();
    p.restart(cfg(e.clone(), Role::Cache));
    p.feed(Input::Identity { member: me[0].id(), chain: me, epoch: e });
    p.feed(Input::Docs { rekeys: vec![doc], admits: vec![], ok });
    p.settle();
    assert_eq!(p.status().local_originals, ["mine", "theirs"]);
    assert!(p.m.state().fetched.is_empty());
}
