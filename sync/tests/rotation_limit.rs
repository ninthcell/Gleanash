//! The engine rotates the device id for three causes:
//! the relay's `dup` (A), a peer's hello that claims more of this
//! device's dots than it has made (B), and a received delta that holds a larger
//! dot of this device (C). A and B are not needed for correctness and are
//! limited to 3 an hour each; C is (invariant 1) and never is.

use gleanash_core::member::{path_fps, EpochId};
use gleanash_core::wire::delta_messages_owned;
use gleanash_core::{epoch_device_id, Applied, Delta, Dot, Listing, Record, Replica, VClock, Version};
use gleanash_sync::*;
use std::collections::{BTreeMap, VecDeque};

const HOUR: u64 = 3_600_000;

struct H {
    rep: Replica,
    base: String,
    /// `rotate` calls, and how many of them gave a new id.
    calls: u32,
    rotations: u32,
    /// Rotate for real (else every call is refused).
    can_rotate: bool,
}

impl H {
    fn new(device: &str) -> H {
        H { rep: Replica::new("lib", device), base: device.to_string(), calls: 0, rotations: 0, can_rotate: true }
    }
}

impl Host for H {
    fn hello(&self) -> HelloInfo {
        let r = &self.rep;
        HelloInfo { lib: r.lib_id().into(), device: r.device().into(), counter: r.counter(), v: r.hello_vector(), h: r.horizon().clone(), digest: r.exposed_digest() }
    }
    fn delta_for(&self, p: &VClock) -> Result<Delta, HostError> {
        Ok(self.rep.delta_for(p)?)
    }
    fn apply_delta(&mut self, d: &Delta) -> Result<Applied, HostError> {
        Ok(self.rep.apply_delta(d)?)
    }
    fn listing(&self) -> Result<Listing, HostError> {
        Ok(self.rep.listing()?)
    }
    fn full_wants(&self, l: &Listing) -> Vec<Dot> {
        self.rep.full_wants(l)
    }
    fn fetch(&self, d: &[Dot]) -> Result<Vec<Record>, HostError> {
        Ok(self.rep.fetch(d)?)
    }
    fn apply_full(&mut self, l: &Listing, f: &[Record]) -> Result<Applied, HostError> {
        Ok(self.rep.apply_full(l, f)?)
    }
    fn rotate(&mut self) -> Result<String, HostError> {
        self.calls += 1;
        if !self.can_rotate {
            return Err(HostError::Other("no rotation here".into()));
        }
        self.rotations += 1;
        let new = format!("{}r{}", self.base, self.rotations);
        self.rep.rotate(new.clone()).map_err(|e| HostError::Other(e.to_string()))?;
        Ok(new)
    }
    fn items(&self, _: &mut dyn FnMut(&Record)) {}
    fn has_blob(&self, _: &str, _: BlobKind) -> bool {
        false
    }
    fn blob_len(&self, _: &str, _: BlobKind) -> Option<u64> {
        None
    }
    fn blob_partial(&self, _: &str, _: BlobKind) -> u64 {
        0
    }
    fn missing_blobs(&self, _: BlobKind) -> Vec<String> {
        vec![]
    }
    fn screen_sender(&self, from: &str, vs: &VClock, recs: &[Record], l: Option<&Listing>) -> Result<(), HostError> {
        Ok(self.rep.screen_sender(from, vs, recs, l)?)
    }
}

fn up(m: &mut Machine, h: &mut H, now: u64, peer: &str, device: &str) -> Vec<Action> {
    m.handle(h, now, Input::PeerUp { peer: peer.into(), device: device.into(), kind: "desktop".into(), path: Path::Direct })
}

fn hello(device: &str, v: VClock, epoch: EpochId) -> Msg {
    Msg::Hello { lib: "lib".into(), device: device.into(), v, h: VClock::new(), digest: String::new(), role: Role::Cache, proto: 1, epoch, linger: false, chain: vec![], range: false, heard: false }
}

fn claim(device: &str, n: u64) -> VClock {
    let mut v = VClock::new();
    v.raise(device, n);
    v
}

fn reconnects(acts: &[Action]) -> Vec<String> {
    acts.iter().filter_map(|a| if let Action::Reconnect { device } = a { Some(device.clone()) } else { None }).collect()
}

fn peers(m: &Machine, h: &H) -> Vec<String> {
    m.status(h).peers.iter().map(|p| p.peer.clone()).collect()
}

/// A: `dup` ten times: three rotations, then the relay is left alone for an
/// hour (no rotation, no reconnect, the status says so), then it is tried
/// again under the same id, and the next `dup` rotates again.
#[test]
fn ten_relay_dups_rotate_three_times_then_the_relay_rests() {
    let mut h = H::new("devaa");
    let mut m = Machine::new(Config::default(), &h, None);
    let mut now = 1_000;
    let mut seen = vec![];
    for i in 0..10 {
        now += 1_000;
        let acts = m.handle(&mut h, now, Input::Duplicate);
        seen.extend(reconnects(&acts));
        assert_eq!(m.status(&h).relay_resting, i >= 3, "dup {i}");
    }
    assert_eq!(h.rotations, 3, "three rotations an hour");
    assert_eq!(h.calls, 3, "the engine did not even ask for a fourth");
    assert_eq!(seen.len(), 3, "a reconnect after each rotation only: {seen:?}");
    assert_eq!(h.rep.device(), "devaar3");
    assert!(m.next_deadline().is_some(), "the end of the rest is a deadline");

    // Half the rest: still resting, nothing happens.
    now += HOUR / 2;
    assert!(reconnects(&m.handle(&mut h, now, Input::Tick)).is_empty());
    assert!(m.status(&h).relay_resting);
    // Past it: one reconnect under the same id, and the relay is used again.
    now += HOUR / 2 + 1_000;
    let acts = m.handle(&mut h, now, Input::Tick);
    assert_eq!(reconnects(&acts), vec!["devaar3".to_string()], "same id, no rotation");
    assert!(!m.status(&h).relay_resting);
    assert_eq!(h.rotations, 3);
    assert!(reconnects(&m.handle(&mut h, now + 1_000, Input::Tick)).is_empty(), "only once");
    // A real second copy later: the hour's allowance is back.
    let acts = m.handle(&mut h, now + 2_000, Input::Duplicate);
    assert_eq!(h.rotations, 4);
    assert_eq!(reconnects(&acts).len(), 1);
}

/// A rotation for another cause ends the rest: the relay's `dup` was about
/// the old id.
#[test]
fn a_new_id_ends_the_relays_rest() {
    let mut h = H::new("devaa");
    let mut m = Machine::new(Config { rotate_limit: 1, ..Config::default() }, &h, None);
    m.handle(&mut h, 1_000, Input::Duplicate);
    m.handle(&mut h, 2_000, Input::Duplicate);
    assert!(m.status(&h).relay_resting);
    h.rep.rotate("other").unwrap();
    m.handle(&mut h, 3_000, Input::Rotated);
    assert!(!m.status(&h).relay_resting);
}

/// B: a peer whose hello claims more of my id than I made, ten times (each
/// time after it connects again): three rotations; then its session ends and
/// it is not taken for an hour; commits go on; other peers are unaffected.
#[test]
fn ten_false_hellos_rotate_three_times_then_the_peer_is_cut_off() {
    let mut h = H::new("devaa");
    let mut m = Machine::new(Config::default(), &h, None);
    let mut now = 1_000;
    for i in 0..10 {
        now += 1_000;
        up(&mut m, &mut h, now, "p", "devbb");
        let me = h.rep.device().to_string();
        let acts = m.handle(&mut h, now, Input::Message { peer: "p".into(), msg: hello("devbb", claim(&me, 5), EpochId::default()) });
        assert_eq!(reconnects(&acts).len(), (i < 3) as usize, "hello {i}");
    }
    assert_eq!(h.rotations, 3, "three rotations an hour");
    assert_eq!(h.calls, 3);
    assert!(peers(&m, &h).is_empty(), "the session with that peer is over");
    let dev = h.rep.device().to_string();

    // It tries again, and says more: nothing is taken.
    now += 1_000;
    up(&mut m, &mut h, now, "p", "devbb");
    assert!(peers(&m, &h).is_empty(), "not taken for an hour");
    let acts = m.handle(&mut h, now, Input::Message { peer: "p".into(), msg: hello("devbb", claim(&dev, 9), EpochId::default()) });
    assert!(acts.is_empty());
    assert_eq!((h.calls, h.rep.device()), (3, dev.as_str()));

    // Writing goes on, under the same id: the claimed dots are not in the store.
    let before = h.rep.counter();
    h.rep.put("x", "i", "mine", None).unwrap();
    let acts = m.handle(&mut h, now + 10, Input::Changed);
    assert_eq!(h.rep.counter(), before + 1);
    assert_eq!((h.calls, h.rep.device()), (3, dev.as_str()), "a commit rotates nothing");
    assert!(reconnects(&acts).is_empty());

    // Another device is not touched by it.
    up(&mut m, &mut h, now + 20, "q", "devcc");
    m.handle(&mut h, now + 20, Input::Message { peer: "q".into(), msg: hello("devcc", VClock::new(), EpochId::default()) });
    assert_eq!(peers(&m, &h), vec!["q".to_string()]);

    // After the hour it is taken again, and a first claim rotates again.
    now += HOUR + 1_000;
    m.handle(&mut h, now, Input::Tick);
    up(&mut m, &mut h, now, "p", "devbb");
    assert!(peers(&m, &h).contains(&"p".to_string()));
    let acts = m.handle(&mut h, now, Input::Message { peer: "p".into(), msg: hello("devbb", claim(&dev, 9), EpochId::default()) });
    assert_eq!(h.rotations, 4);
    assert_eq!(reconnects(&acts).len(), 1);
}

/// A and B are counted apart: three of each.
#[test]
fn dup_and_hello_are_counted_apart() {
    let mut h = H::new("devaa");
    let mut m = Machine::new(Config::default(), &h, None);
    let mut now = 1_000;
    for _ in 0..3 {
        now += 1_000;
        m.handle(&mut h, now, Input::Duplicate);
    }
    for _ in 0..3 {
        now += 1_000;
        up(&mut m, &mut h, now, "p", "devbb");
        let me = h.rep.device().to_string();
        m.handle(&mut h, now, Input::Message { peer: "p".into(), msg: hello("devbb", claim(&me, 5), EpochId::default()) });
    }
    assert_eq!(h.rotations, 6);
    now += 1_000;
    up(&mut m, &mut h, now, "p", "devbb");
    let me = h.rep.device().to_string();
    m.handle(&mut h, now, Input::Message { peer: "p".into(), msg: hello("devbb", claim(&me, 5), EpochId::default()) });
    m.handle(&mut h, now + 1, Input::Duplicate);
    assert_eq!(h.rotations, 6, "both limits are spent");
}

/// C is not limited: after both limits are spent, a delta that holds a larger
/// dot of this device still rotates (U1: the dot is already in the store).
#[test]
fn a_larger_dot_of_mine_in_a_delta_rotates_after_the_limits() {
    let mut h = H::new("devaa");
    let mut m = Machine::new(Config::default(), &h, None);
    let mut now = 1_000;
    // (Hellos first: a rotation for any cause ends the relay's rest.)
    for _ in 0..4 {
        now += 1_000;
        up(&mut m, &mut h, now, "p", "devbb");
        let me = h.rep.device().to_string();
        m.handle(&mut h, now, Input::Message { peer: "p".into(), msg: hello("devbb", claim(&me, 5), EpochId::default()) });
    }
    for _ in 0..5 {
        now += 1_000;
        m.handle(&mut h, now, Input::Duplicate);
    }
    assert_eq!(h.rotations, 6);
    assert!(m.status(&h).relay_resting && peers(&m, &h).is_empty());

    // A copy of this device wrote on; a peer that connected with an honest
    // hello forwards it afterwards.
    let me = h.rep.device().to_string();
    let mut twin = Replica::new("lib", &me);
    for i in 0..9 {
        twin.put(&format!("r{i}"), "i", "x", None).unwrap();
    }
    now += 1_000;
    up(&mut m, &mut h, now, "q", "devcc");
    m.handle(&mut h, now, Input::Message { peer: "q".into(), msg: hello("devcc", VClock::new(), EpochId::default()) });
    let mut seen = vec![];
    for msg in delta_messages_owned(twin.delta_for(&VClock::new()).unwrap(), 1 << 20) {
        seen.extend(reconnects(&m.handle(&mut h, now, Input::Message { peer: "q".into(), msg })));
    }
    assert_eq!(h.rotations, 7, "C rotated");
    assert_eq!(seen.len(), 1);
    assert_ne!(h.rep.device(), me);
    assert!(h.rep.record("r8").is_some(), "the dots came in");
}

/// Two engines of one room, wired directly: run until quiet.
fn wire(a: &mut (Machine, H), b: &mut (Machine, H), now: &mut u64) {
    let mut q: VecDeque<(usize, Input)> = VecDeque::from([
        (0, Input::PeerUp { peer: "1".into(), device: b.1.rep.device().into(), kind: "desktop".into(), path: Path::Direct }),
        (1, Input::PeerUp { peer: "0".into(), device: a.1.rep.device().into(), kind: "desktop".into(), path: Path::Direct }),
    ]);
    for round in 0..200 {
        while let Some((i, inp)) = q.pop_front() {
            let (m, h) = if i == 0 { (&mut a.0, &mut a.1) } else { (&mut b.0, &mut b.1) };
            for act in m.handle(h, *now, inp) {
                match act {
                    Action::Send { msg, .. } => {
                        let msg: Msg = serde_json::from_str(&serde_json::to_string(&msg).unwrap()).unwrap();
                        q.push_back((1 - i, Input::Message { peer: i.to_string(), msg }));
                    }
                    Action::Flush => {
                        let c = h.rep.counter();
                        h.rep.mark_durable(c);
                        q.push_back((i, Input::Durable));
                    }
                    _ => {}
                }
            }
        }
        *now += 300;
        if round % 2 == 0 {
            q.push_back((0, Input::Tick));
            q.push_back((1, Input::Tick));
        }
    }
}

/// G3 and C: a device cut off from the library (its replica is of epoch 0, its
/// id carries that tag) sends, with an honest-looking hello (it says nothing
/// about my id, so B does not fire), a delta whose version carries a dot of
/// MY current id beyond what I made. Were it applied, C would rotate. The
/// epoch guard refuses it whole (the peer drops to documents only), before
/// and after this device has the base, and nothing rotates.
#[test]
fn a_cut_off_devices_forged_dot_of_my_id_does_not_reach_c() {
    let e1 = EpochId { n: 1, id: "E1".into() };
    let cfg = || Config { room: e1.clone(), forward_min_ms: 0, forward_max_ms: 0, ..Config::default() };
    let rid = |name: &str| epoch_device_id(name, e1.n, &e1.fp());
    let mut i = Replica::new("lib", "iia");
    i.put("r", "i", "real", None).unwrap();
    let cut = i.vector().clone();
    let cuts: BTreeMap<u32, VClock> = [(0, cut)].into_iter().collect();
    let fps = path_fps(&[EpochId::genesis(), e1.clone()]);
    i.set_epoch(1, fps.clone(), cuts.clone());
    i.rotate(rid("iia")).unwrap();
    let me = rid("ffa");
    let mut f = Replica::new("lib", me.clone());
    f.set_epoch(1, fps, cuts);
    assert_eq!(f.counter(), 0);

    // The forged delta: a version under my id's dot 7, which I never made.
    let forged_dot = Dot { dev: me.clone(), n: 7 };
    let mut vs = VClock::new();
    vs.raise(&me, 7);
    let forged = Delta { for_v: VClock::new(), vs, records: vec![Record { id: "q".into(), kind: "i".into(), vers: vec![Version { dot: forged_dot, v: "forged".into(), k: None, e: 0, ef: String::new() }], tombs: vec![] }] };
    let send_forged = |m: &mut Machine, h: &mut H, now: u64| -> (Vec<String>, bool) {
        up(m, h, now, "y", "yya");
        m.handle(h, now, Input::Message { peer: "y".into(), msg: hello("yya", VClock::new(), e1.clone()) });
        let mut rc = vec![];
        for msg in delta_messages_owned(forged.clone(), 1 << 20) {
            rc.extend(reconnects(&m.handle(h, now, Input::Message { peer: "y".into(), msg })));
        }
        (rc, m.status(h).peers.iter().any(|p| p.peer == "y" && p.linger))
    };

    // (1) No base yet.
    let mut now = 1_000_000;
    let fh = H { rep: f, base: me.clone(), calls: 0, rotations: 0, can_rotate: true };
    let mut fm = (Machine::new(cfg(), &fh, None), fh);
    let (rc, linger) = send_forged(&mut fm.0, &mut fm.1, now);
    assert!(rc.is_empty() && fm.1.calls == 0, "no rotation without the base: {rc:?}");
    assert!(fm.1.rep.record("q").is_none() && linger, "refused whole, documents only");

    // (2) With the base from the issuer.
    let ih = H { rep: i, base: "iia".into(), calls: 0, rotations: 0, can_rotate: false };
    let mut im = (Machine::new(cfg(), &ih, None), ih);
    let fh = H { rep: fm.1.rep.clone(), base: me.clone(), calls: 0, rotations: 0, can_rotate: true };
    let mut fm = (Machine::new(cfg(), &fh, None), fh);
    wire(&mut fm, &mut im, &mut now);
    assert!(fm.1.rep.settled(), "the base is in");
    assert_eq!(fm.1.rep.device(), me);
    now += 1_000;
    let (rc, linger) = send_forged(&mut fm.0, &mut fm.1, now);
    assert!(rc.is_empty() && fm.1.calls == 0, "no rotation with the base either: {rc:?}");
    assert!(fm.1.rep.record("q").is_none() && linger, "refused whole, documents only");
}
