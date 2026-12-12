//! The original the user looks at goes first:
//! `Input::FocusOriginal`. Two engines wired back to back (a holder that is
//! never changed by it, and a requester that is), with one queue per direction
//! so a test decides what is still in flight when an input arrives.
//!
//! The holder is the engine as it was before the focus input existed: it only
//! ever sees plain `blob_want` messages (a repeated one replaces its stream),
//! so an older desktop behaves the same way.

use gleanash_core::{Applied, Delta, Dot, Listing, Record, Replica, VClock};
use gleanash_sync::*;
use std::collections::{BTreeMap, VecDeque};

const MB: usize = 1_000_000;

struct H {
    rep: Replica,
    blobs: BTreeMap<(String, bool), Vec<u8>>,
    /// The partial downloads (what `WriteBlob` appended).
    part: BTreeMap<String, Vec<u8>>,
    /// Is there room for files (`Host::file_space_ok`)?
    room: bool,
}

impl H {
    fn new(dev: &str) -> H {
        let mut rep = Replica::new("lib", dev);
        rep.set_gated(true);
        H { rep, blobs: BTreeMap::new(), part: BTreeMap::new(), room: true }
    }
    fn with(mut self, id: &str, bytes: Vec<u8>) -> H {
        self.blobs.insert((id.to_string(), true), bytes);
        self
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
        Err(HostError::Other("no".into()))
    }
    fn items(&self, f: &mut dyn FnMut(&Record)) {
        for r in self.rep.records().filter(|r| r.kind == "i" && r.is_live()) {
            f(r)
        }
    }
    fn has_blob(&self, id: &str, k: BlobKind) -> bool {
        self.blobs.contains_key(&(id.to_string(), k == BlobKind::Original))
    }
    fn blob_len(&self, id: &str, k: BlobKind) -> Option<u64> {
        self.blobs.get(&(id.to_string(), k == BlobKind::Original)).map(|b| b.len() as u64)
    }
    fn blob_partial(&self, id: &str, k: BlobKind) -> u64 {
        if k == BlobKind::Original {
            self.part.get(id).map_or(0, |p| p.len() as u64)
        } else {
            0
        }
    }
    fn missing_blobs(&self, _: BlobKind) -> Vec<String> {
        vec![]
    }
    fn file_space_ok(&self) -> bool {
        self.room
    }
}

fn bytes(len: usize, seed: usize) -> Vec<u8> {
    (0..len).map(|i| (i.wrapping_mul(31).wrapping_add(i >> 8).wrapping_add(seed * 7) % 251) as u8).collect()
}

const IDS: [&str; 5] = ["vid00001", "vid00002", "vid00003", "vid00004", "vid00005"];

struct Dev {
    m: Machine,
    h: H,
    name: &'static str,
}

struct World {
    d: [Dev; 2],
    now: u64,
    /// What is on its way to each side (the network).
    to: [VecDeque<Input>; 2],
    /// What a side hands to itself at once (a read's answer, a stored file).
    local: [VecDeque<Input>; 2],
    turn: [bool; 2],
    /// Every action, with the side that made it, in order.
    log: Vec<(usize, Action)>,
}

impl World {
    /// Side 0 holds `files`, side 1 (a cache) asks for them.
    fn new(files: &[(&str, Vec<u8>)]) -> World {
        let mut holder = H::new("devaa");
        for (id, b) in files {
            holder = holder.with(id, b.clone());
        }
        let mk = |h: H, role, name| {
            let m = Machine::new(Config { role, ..Config::default() }, &h, None);
            Dev { m, h, name, }
        };
        World { d: [mk(holder, Role::Archive, "a"), mk(H::new("devbb"), Role::Cache, "b")], now: 1000, to: Default::default(), local: Default::default(), turn: [false; 2], log: vec![] }
    }
    fn up(&mut self, path: Path) {
        self.to[0].push_back(Input::PeerUp { peer: "b".into(), device: "devbb".into(), kind: "desktop".into(), path });
        self.to[1].push_back(Input::PeerUp { peer: "a".into(), device: "devaa".into(), kind: "desktop".into(), path });
        self.run(None);
    }
    /// An input the requester gets from its own host (the viewer).
    fn feed(&mut self, i: Input) {
        self.exec(1, i);
    }
    fn exec(&mut self, side: usize, input: Input) {
        self.now += 1;
        let acts = {
            let d = &mut self.d[side];
            d.m.handle(&mut d.h, self.now, input)
        };
        let other = 1 - side;
        let name = self.d[side].name;
        for a in acts {
            match a.clone() {
                Action::Send { msg, .. } => self.to[other].push_back(Input::Message { peer: name.into(), msg }),
                Action::SendBlob { stream, offset, data, .. } => self.to[other].push_back(Input::Blob { peer: name.into(), stream, offset, data }),
                Action::ReadBlob { peer, stream, id, kind, offset, len } => {
                    let all = &self.d[side].h.blobs[&(id, kind == BlobKind::Original)];
                    let data = Ok(all[offset as usize..offset as usize + len].to_vec());
                    self.local[side].push_back(Input::BlobRead { peer, stream, offset, data });
                }
                Action::WriteBlob { id, offset, data, .. } => {
                    let part = self.d[side].h.part.entry(id.clone()).or_default();
                    assert_eq!(offset, part.len() as u64, "chunks of {id} stay contiguous");
                    part.extend_from_slice(&data);
                }
                Action::AbortBlob { id, .. } => {
                    self.d[side].h.part.remove(&id);
                }
                Action::FinishBlob { id, kind, total } => {
                    let d = &mut self.d[side];
                    let part = d.h.part.remove(&id).unwrap_or_default();
                    assert_eq!(part.len() as u64, total, "{id} complete");
                    d.h.blobs.insert((id.clone(), kind == BlobKind::Original), part);
                    self.local[side].push_back(Input::BlobStored { id, kind, result: Ok(()), verdict: Verdict::Unknown, fk: String::new() });
                }
                _ => {}
            }
            self.log.push((side, a));
        }
    }
    /// Deliver one thing to `side`: its own answers and what the network brought
    /// take turns. False: nothing to do.
    fn step(&mut self, side: usize) -> bool {
        self.turn[side] = !self.turn[side];
        let i = if self.turn[side] { self.local[side].pop_front().or_else(|| self.to[side].pop_front()) } else { self.to[side].pop_front().or_else(|| self.local[side].pop_front()) };
        let Some(i) = i else { return false };
        self.exec(side, i);
        true
    }
    /// Deliver until the network is quiet (or `limit` inputs went by): the two
    /// sides take turns, one input each.
    fn run(&mut self, limit: Option<usize>) {
        let mut n = 0;
        loop {
            let mut any = false;
            for side in [0, 1] {
                if limit.is_some_and(|l| n >= l) {
                    return;
                }
                if self.step(side) {
                    any = true;
                    n += 1;
                }
            }
            if !any {
                return;
            }
        }
    }
    /// Deliver everything that is queued for `side` right now, and what its
    /// own answers lead to on that side only (nothing goes to the other side).
    fn deliver_all_to(&mut self, side: usize) {
        while self.step(side) {}
    }
    fn part_len(&self, id: &str) -> u64 {
        self.d[1].h.part.get(id).map_or(0, |p| p.len() as u64)
    }
    fn have(&self, id: &str) -> Option<&Vec<u8>> {
        self.d[1].h.blobs.get(&(id.to_string(), true))
    }
    /// Index in the log of the requester's first `WriteBlob` of `id`.
    fn first_write(&self, id: &str) -> Option<usize> {
        self.log.iter().position(|(s, a)| *s == 1 && matches!(a, Action::WriteBlob { id: i, .. } if i == id))
    }
    fn finished(&self, id: &str) -> Option<usize> {
        self.log.iter().position(|(s, a)| *s == 1 && matches!(a, Action::FinishBlob { id: i, .. } if i == id))
    }
    fn aborts(&self) -> usize {
        self.log.iter().filter(|(_, a)| matches!(a, Action::AbortBlob { .. })).count()
    }
    /// How many `blob_no_space` notes the requester gave for `id`.
    fn no_space_notes(&self, id: &str) -> usize {
        self.log.iter().filter(|(s, a)| *s == 1 && matches!(a, Action::Note { note: Note::BlobNoSpace { id: i, .. } } if i == id)).count()
    }
    /// The requester's request slots in use now (user + focus + background, one peer).
    fn slots_in_use(&self) -> usize {
        self.d[1].m.sizes().wants_in_flight_per_peer
    }
    /// The write of `id` fails for lack of room (the host's `file_space_ok` is false from now on).
    fn no_room(&mut self, id: &str) {
        self.d[1].h.room = false;
        self.feed(Input::BlobWriteFailed { id: id.into(), kind: BlobKind::Original, error: "quota exceeded".into() });
    }
    fn room_again(&mut self) {
        self.d[1].h.room = true;
        self.feed(Input::Tick);
    }
    /// The `blob_want`s the requester sent for `id`, in order: (offset, user).
    fn wants_sent(&self, id: &str) -> Vec<(u64, bool)> {
        self.log
            .iter()
            .filter_map(|(s, a)| match a {
                Action::Send { msg: Msg::BlobWant { id: i, kind: BlobKind::Original, offset, user }, .. } if *s == 1 && i == id => Some((*offset, *user)),
                _ => None,
            })
            .collect()
    }
}

fn want(id: &str) -> Input {
    Input::WantOriginal { id: id.into() }
}
fn focus(id: Option<&str>) -> Input {
    Input::FocusOriginal { id: id.map(String::from) }
}

fn five_files() -> Vec<(&'static str, Vec<u8>)> {
    IDS.iter().enumerate().map(|(i, id)| (*id, bytes(20 * MB + i * 1000, i + 1))).collect()
}

/// Five videos opened one after the other, the last one is looked at: its
/// first chunk comes before the first video is done (C1 of §16.3 without the
/// focus the fifth waits for a free slot, and then for the holder's reading
/// order, until the first one has ended).
#[test]
fn the_focus_original_gets_its_first_chunk_before_the_first_one_ends() {
    let files = five_files();
    let mut w = World::new(&files);
    w.up(Path::Direct);
    for id in &IDS[..4] {
        w.feed(want(id));
    }
    // Some seconds of the first four (the holder reads the earliest user streams first: the
    // first ones get the bytes, the others wait behind them).
    w.run(Some(400));
    assert!(w.part_len(IDS[0]) > 0 && IDS[..4].iter().all(|id| w.finished(id).is_none()));
    // The fifth is opened and looked at.
    w.feed(want(IDS[4]));
    w.feed(focus(Some(IDS[4])));
    w.run(None);

    let first5 = w.first_write(IDS[4]).expect("the fifth was written");
    let first_end = IDS[..4].iter().filter_map(|id| w.finished(id)).min().expect("the others ended too");
    assert!(first5 < first_end, "the fifth's first chunk ({first5}) comes before any other video ends ({first_end})");
    let last5 = w.finished(IDS[4]).unwrap();
    for id in &IDS[..4] {
        assert!(last5 < w.finished(id).unwrap(), "the focus original ends before {id}");
    }
    // Nothing was thrown away and everything arrived whole.
    assert_eq!(w.aborts(), 0, "no partial file was dropped");
    for (id, b) in &files {
        assert_eq!(w.have(id), Some(b), "{id} arrived, byte for byte");
    }
}

/// The ones taken to the background go on from where they are, with a plain
/// `blob_want` (the offset they have, `user: false`) that a holder of any age
/// answers; the old stream's chunks still on the way are dropped, so the new
/// stream starts exactly where the partial file ends.
#[test]
fn a_demoted_original_resumes_at_its_part_and_the_old_chunks_are_dropped() {
    let files = vec![(IDS[0], bytes(20 * MB, 1)), (IDS[1], bytes(20 * MB + 1000, 2))];
    let mut w = World::new(&files);
    w.up(Path::Direct);
    w.feed(want(IDS[0]));
    w.feed(want(IDS[1]));
    w.run(Some(300));
    assert!(w.part_len(IDS[0]) > 0);
    // The holder runs ahead: chunks of both streams are on the way to the requester.
    for _ in 0..40 {
        w.step(0);
    }
    let in_flight = w.to[1].iter().filter(|i| matches!(i, Input::Blob { .. })).count();
    assert!(in_flight >= 20, "{in_flight} chunks are in flight");
    let before = w.part_len(IDS[0]);
    // The second one is looked at: the first goes to the background.
    w.feed(focus(Some(IDS[1])));
    let resent = w.wants_sent(IDS[0]);
    assert_eq!(resent.len(), 2, "asked again once: {resent:?}");
    assert_eq!(resent[1], (before, false), "from its part, as a background request");
    // The old chunks reach the requester before the holder has even heard of the new request.
    w.deliver_all_to(1);
    assert_eq!(w.part_len(IDS[0]), before, "chunks of the old stream were not written");
    w.run(None);
    assert_eq!(w.aborts(), 0, "the part was never dropped");
    for (id, b) in &files {
        assert_eq!(w.have(id), Some(b), "{id} arrived, byte for byte");
    }
    // The second one was served first.
    assert!(w.finished(IDS[1]).unwrap() < w.finished(IDS[0]).unwrap());
}

/// The old stream's `blob_start` was still on the way when the request was
/// sent again: it is taken (it starts where the part ends), then the new
/// stream starts at the same offset and re-sends what is already here. Those
/// bytes are skipped; the part is not dropped.
#[test]
fn an_old_start_that_was_in_flight_does_not_cost_the_part() {
    let files = vec![(IDS[0], bytes(10 * MB, 1)), (IDS[1], bytes(10 * MB + 1000, 2))];
    let mut w = World::new(&files);
    w.up(Path::Direct);
    w.feed(want(IDS[0]));
    // The holder hears it and starts: blob_start and chunks are on the way, none has arrived.
    for _ in 0..30 {
        w.step(0);
    }
    assert!(w.to[1].iter().any(|i| matches!(i, Input::Message { msg: Msg::BlobStart { .. }, .. })));
    assert_eq!(w.part_len(IDS[0]), 0);
    w.feed(want(IDS[1]));
    w.feed(focus(Some(IDS[1])));
    let resent = w.wants_sent(IDS[0]);
    assert_eq!(resent, vec![(0, true), (0, false)], "asked again, from the start, in the background");
    // The old start and its chunks arrive first and are taken (they start where the part ends) ...
    for _ in 0..10 {
        w.step(1);
    }
    let part = w.part_len(IDS[0]);
    assert!(part > 0 && part < 10 * MB as u64, "{part}");
    // ... then the new stream, which begins at 0 again.
    w.run(None);
    assert_eq!(w.aborts(), 0, "the part was never dropped");
    for (id, b) in &files {
        assert_eq!(w.have(id), Some(b), "{id} arrived, byte for byte");
    }
}

/// The focus original has a slot of its own: the four user slots are taken by
/// other user requests, and it is still asked for at once. Without a focus it
/// waits for one of them.
#[test]
fn the_focus_original_has_a_slot_of_its_own() {
    let files = vec![(IDS[4], bytes(MB, 5))];
    let mut w = World::new(&files);
    w.up(Path::Direct);
    // Four previews nobody answers: the user slots are full.
    w.feed(Input::WantPreviews { ids: vec!["thm00001".into(), "thm00002".into(), "thm00003".into(), "thm00004".into()] });
    w.feed(want(IDS[4]));
    assert!(w.wants_sent(IDS[4]).is_empty(), "no user slot is free");
    w.feed(focus(Some(IDS[4])));
    assert_eq!(w.wants_sent(IDS[4]), vec![(0, true)], "asked at once, as a user request");
    // Looking away does not take it back.
    w.feed(focus(None));
    assert_eq!(w.wants_sent(IDS[4]).len(), 1);
    w.run(None);
    assert_eq!(w.have(IDS[4]), Some(&files[0].1));
}

/// `None` only lets go of the focus: the ones in the background stay there
/// (the viewer is closed, nothing is waiting), a new request is a user
/// request again, and a focus that is set again takes the original back to
/// the front.
#[test]
fn letting_go_of_the_focus_keeps_the_background_and_a_new_focus_takes_back() {
    let files = vec![(IDS[0], bytes(10 * MB, 1)), (IDS[1], bytes(10 * MB + 1000, 2)), (IDS[2], bytes(10 * MB + 2000, 3))];
    let mut w = World::new(&files);
    w.up(Path::Direct);
    w.feed(want(IDS[0]));
    w.feed(want(IDS[1]));
    w.run(Some(200));
    w.feed(focus(Some(IDS[1])));
    assert_eq!(w.wants_sent(IDS[0]).last().map(|x| x.1), Some(false), "the first went to the background");
    let sent = w.log.len();
    w.feed(focus(None));
    assert!(!w.log[sent..].iter().any(|(_, a)| matches!(a, Action::Send { msg: Msg::BlobWant { .. }, .. })), "nothing is asked again");
    // A request now is a user request.
    w.feed(want(IDS[2]));
    assert_eq!(w.wants_sent(IDS[2]), vec![(0, true)]);
    // The first is looked at again: it comes back to the front.
    w.feed(want(IDS[0]));
    w.feed(focus(Some(IDS[0])));
    assert_eq!(w.wants_sent(IDS[0]).last().map(|x| x.1), Some(true));
    w.run(None);
    assert_eq!(w.aborts(), 0);
    for (id, b) in &files {
        assert_eq!(w.have(id), Some(b), "{id} arrived, byte for byte");
    }
}

/// A queued user original goes to the background when another one is looked
/// at, is still asked for, and does not vanish at the next rescan (a cache has
/// no back-fill list that would keep it).
#[test]
fn a_queued_original_goes_to_the_background_and_is_still_fetched() {
    let files = vec![(IDS[0], bytes(3 * MB, 1)), (IDS[1], bytes(3 * MB, 2)), (IDS[2], bytes(3 * MB, 3)), (IDS[3], bytes(3 * MB, 4)), (IDS[4], bytes(3 * MB, 5)), ("vid00006", bytes(3 * MB, 6))];
    let mut w = World::new(&files);
    w.up(Path::Direct);
    // Six requests: the fifth and the sixth wait in the queue (four user slots).
    for id in IDS.iter().chain(["vid00006"].iter()) {
        w.feed(want(id));
    }
    assert!(w.wants_sent(IDS[4]).is_empty() && w.wants_sent("vid00006").is_empty());
    w.feed(focus(Some("vid00006")));
    // The rescan runs while the fifth is still queued as a background want.
    w.now += 5000;
    w.feed(Input::Tick);
    assert_eq!(w.d[1].m.pending_wants(), 6, "every want is still there");
    w.run(None);
    assert_eq!(w.aborts(), 0);
    for (id, b) in &files {
        assert_eq!(w.have(id), Some(b), "{id} arrived, byte for byte");
    }
}

/// Focus with no room for files: a background original and
/// the focus original both fail to be written for lack of room. Only the one
/// the user waits for (the focus) is told `blob_no_space`, once; nothing is
/// asked for while there is no room; the request slots (user, focus,
/// background) go back to zero and are not freed twice; with room again both
/// are asked for again (the focus as a user request, the other in the
/// background) and arrive byte for byte.
#[test]
fn no_room_for_files_with_a_focus_keeps_the_slots_and_tells_only_the_one_looked_at() {
    let files = vec![(IDS[0], bytes(10 * MB, 1)), (IDS[1], bytes(10 * MB + 1000, 2))];
    let mut w = World::new(&files);
    w.up(Path::Direct);
    w.feed(want(IDS[0]));
    w.feed(want(IDS[1]));
    w.run(Some(200));
    assert_eq!(w.slots_in_use(), 2);
    w.feed(focus(Some(IDS[1])));
    assert_eq!(w.wants_sent(IDS[0]).last().map(|x| x.1), Some(false), "the first went to the background");
    assert_eq!(w.slots_in_use(), 2, "a slot moved, none was added");
    // The background one fails first: nobody waits for it, nobody is told.
    w.no_room(IDS[0]);
    assert_eq!(w.slots_in_use(), 1, "its background slot is freed once");
    assert_eq!(w.no_space_notes(IDS[0]), 0, "a background original is not reported");
    // Then the one looked at.
    w.feed(Input::BlobWriteFailed { id: IDS[1].into(), kind: BlobKind::Original, error: "quota exceeded".into() });
    assert_eq!(w.slots_in_use(), 0, "every slot is free");
    assert_eq!(w.no_space_notes(IDS[1]), 1, "the one looked at is told");
    w.run(None);
    let (a, b) = (w.wants_sent(IDS[0]).len(), w.wants_sent(IDS[1]).len());
    w.feed(Input::Tick);
    assert_eq!((w.wants_sent(IDS[0]).len(), w.wants_sent(IDS[1]).len()), (a, b), "nothing is asked for without room");
    assert_eq!((w.no_space_notes(IDS[0]), w.no_space_notes(IDS[1])), (0, 1), "told once, not on every input");
    // Room again: both wake.
    w.room_again();
    assert_eq!(w.wants_sent(IDS[1]).last(), Some(&(0, true)), "the focus is a user request again");
    assert_eq!(w.wants_sent(IDS[0]).last(), Some(&(0, false)), "the other stays in the background");
    assert_eq!(w.slots_in_use(), 2);
    w.run(None);
    assert_eq!(w.slots_in_use(), 0, "no slot leaked");
    for (id, b) in &files {
        assert_eq!(w.have(id), Some(b), "{id} arrived, byte for byte");
    }
}

/// An original that is waiting for room (parked, told once) is looked at, and
/// another one that was asked for after it goes to the background: the
/// first is not told again, the second is not told at all after it left the
/// user requests, and room wakes the focus first as a user request.
#[test]
fn the_focus_moves_to_an_original_that_waits_for_room() {
    let files = vec![(IDS[0], bytes(10 * MB, 1)), (IDS[1], bytes(3 * MB, 2))];
    let mut w = World::new(&files);
    w.up(Path::Direct);
    w.feed(want(IDS[0]));
    w.run(Some(100));
    w.no_room(IDS[0]);
    assert_eq!(w.no_space_notes(IDS[0]), 1);
    assert_eq!(w.slots_in_use(), 0);
    // Asked for while there is no room: queued, not sent, and the user is told.
    w.feed(want(IDS[1]));
    assert_eq!(w.no_space_notes(IDS[1]), 1);
    assert!(w.wants_sent(IDS[1]).is_empty());
    // The viewer opens the second, then goes back to the first (parked).
    w.feed(focus(Some(IDS[1])));
    w.feed(focus(Some(IDS[0])));
    assert_eq!(w.no_space_notes(IDS[0]), 1, "told once");
    assert_eq!(w.no_space_notes(IDS[1]), 1, "told once");
    assert_eq!(w.slots_in_use(), 0, "nothing is asked for without room");
    assert!(w.wants_sent(IDS[1]).is_empty());
    w.room_again();
    assert_eq!(w.wants_sent(IDS[0]).last(), Some(&(0, true)), "the one looked at is asked for as a user request");
    assert_eq!(w.wants_sent(IDS[1]).last(), Some(&(0, false)), "the other is in the background");
    w.run(None);
    assert_eq!(w.slots_in_use(), 0, "no slot leaked");
    for (id, b) in &files {
        assert_eq!(w.have(id), Some(b), "{id} arrived, byte for byte");
    }
}
