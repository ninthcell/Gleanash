//! Range previews (B'1): `blob_range`,
//! `hello.range`, `Input::WantRange`, `Action::RangeData` / `RangeFailed`.
//! Two engines wired back to back (the end of a file arrives before the
//! whole-file download, equal to the sealed bytes) and single engines with
//! hand-made messages (every way a range cannot be given, the holder's
//! priority and path rules).

use gleanash_core::{Applied, Delta, Dot, Listing, Record, Replica, VClock};
use gleanash_sync::*;
use std::collections::{BTreeMap, VecDeque};

const BASE: u32 = 1 << 31;

struct H {
    rep: Replica,
    blobs: BTreeMap<(String, bool), Vec<u8>>,
}

impl H {
    fn new(dev: &str) -> H {
        let mut rep = Replica::new("lib", dev);
        rep.set_gated(true);
        H { rep, blobs: BTreeMap::new() }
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
    fn blob_partial(&self, _: &str, _: BlobKind) -> u64 {
        0
    }
    fn missing_blobs(&self, _: BlobKind) -> Vec<String> {
        vec![]
    }
}

fn bytes(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i.wrapping_mul(31).wrapping_add(i >> 8) % 251) as u8).collect()
}

fn hello(dev: &str, role: Role, range: bool) -> Msg {
    Msg::Hello { lib: "lib".into(), device: dev.into(), v: VClock::new(), h: VClock::new(), digest: String::new(), role, proto: 1, epoch: Default::default(), linger: false, chain: vec![], range, heard: false }
}

// ------------------------------------------------------------------ two engines

struct Dev {
    m: Machine,
    h: H,
    name: &'static str,
    /// Every action this engine produced, in order.
    log: Vec<Action>,
    part: Vec<u8>,
}

struct World {
    d: [Dev; 2],
    now: u64,
    /// (receiver side, input): one FIFO, so everything is in order.
    q: VecDeque<(usize, Input)>,
}

impl World {
    fn new(holder: H, requester: H) -> World {
        let mk = |h: H, role, name| {
            let m = Machine::new(Config { role, ..Config::default() }, &h, None);
            Dev { m, h, name, log: vec![], part: vec![] }
        };
        World { d: [mk(holder, Role::Archive, "a"), mk(requester, Role::Cache, "b")], now: 1000, q: VecDeque::new() }
    }
    fn up(&mut self, path: Path) {
        self.q.push_back((0, Input::PeerUp { peer: "b".into(), device: "devbb".into(), kind: "desktop".into(), path }));
        self.q.push_back((1, Input::PeerUp { peer: "a".into(), device: "devaa".into(), kind: "desktop".into(), path }));
        self.run(None);
    }
    fn feed(&mut self, side: usize, i: Input) {
        self.q.push_back((side, i));
    }
    /// Deliver inputs until none is left (or `limit` were delivered).
    fn run(&mut self, limit: Option<usize>) {
        let mut n = 0;
        while let Some((side, input)) = self.q.pop_front() {
            self.now += 1;
            let acts = {
                let d = &mut self.d[side];
                d.m.handle(&mut d.h, self.now, input)
            };
            let other = 1 - side;
            for a in acts {
                match a.clone() {
                    Action::Send { peer: _, msg } => self.q.push_back((other, Input::Message { peer: self.d[side].name.into(), msg })),
                    Action::SendBlob { stream, offset, data, .. } => self.q.push_back((other, Input::Blob { peer: self.d[side].name.into(), stream, offset, data })),
                    Action::ReadBlob { peer, stream, id, kind, offset, len } => {
                        let all = &self.d[side].h.blobs[&(id, kind == BlobKind::Original)];
                        let data = Ok(all[offset as usize..offset as usize + len].to_vec());
                        self.q.push_back((side, Input::BlobRead { peer, stream, offset, data }));
                    }
                    Action::WriteBlob { offset, data, .. } => {
                        assert_eq!(offset, self.d[side].part.len() as u64, "whole-file chunks stay contiguous");
                        self.d[side].part.extend_from_slice(&data);
                    }
                    Action::FinishBlob { id, kind, total } => {
                        let d = &mut self.d[side];
                        assert_eq!(d.part.len() as u64, total);
                        d.h.blobs.insert((id.clone(), kind == BlobKind::Original), std::mem::take(&mut d.part));
                        self.q.push_back((side, Input::BlobStored { id, kind, result: Ok(()), verdict: Verdict::Unknown, fk: String::new() }));
                    }
                    _ => {}
                }
                self.d[side].log.push(a);
            }
            n += 1;
            if limit.is_some_and(|l| n >= l) {
                break;
            }
        }
    }
}

fn range_data(log: &[Action]) -> Vec<(u64, u64, Vec<u8>)> {
    log.iter().filter_map(|a| if let Action::RangeData { offset, total, data, .. } = a { Some((*offset, *total, data.clone())) } else { None }).collect()
}
fn failed(log: &[Action]) -> Vec<(u64, String)> {
    log.iter().filter_map(|a| if let Action::RangeFailed { offset, reason, .. } = a { Some((*offset, reason.clone())) } else { None }).collect()
}
fn sent(acts: &[Action]) -> Vec<&Msg> {
    acts.iter().filter_map(|a| if let Action::Send { msg, .. } = a { Some(msg) } else { None }).collect()
}
fn want_range(id: &str, offset: u64, len: u64) -> Input {
    Input::WantRange { id: id.into(), kind: BlobKind::Original, offset, len }
}

#[test]
fn the_end_range_arrives_equal_to_the_sealed_bytes_and_the_download_is_untouched() {
    let blob = bytes(3_000_000);
    let mut w = World::new(H::new("devaa").with("vid00001", blob.clone()), H::new("devbb"));
    w.up(Path::Direct);
    // The hello says the engine answers ranges.
    assert!(w.d[0].log.iter().any(|a| matches!(a, Action::Send { msg: Msg::Hello { range: true, .. }, .. })));
    let (off, len) = (blob.len() as u64 - 150_000, 150_000u64);
    w.feed(1, want_range("vid00001", off, len));
    w.run(None);

    let got = range_data(&w.d[1].log);
    assert!(got.len() >= 3, "64 KiB chunks: {}", got.len());
    let mut next = off;
    let mut all = vec![];
    for (o, total, data) in &got {
        assert_eq!((*o, *total), (next, blob.len() as u64));
        next += data.len() as u64;
        all.extend_from_slice(data);
    }
    assert_eq!(all, &blob[off as usize..], "the bytes are the sealed file's range");
    assert!(failed(&w.d[1].log).is_empty());
    // Not a download: nothing written, finished, aborted, advertised or counted.
    let requester = &w.d[1];
    assert!(!requester.log.iter().any(|a| matches!(a, Action::WriteBlob { .. } | Action::FinishBlob { .. } | Action::AbortBlob { .. })));
    assert!(!requester.log.iter().any(|a| matches!(a, Action::Send { msg: Msg::BlobHave { .. } | Msg::BlobWant { .. }, .. })), "no want was started");
    assert_eq!(requester.m.pending_wants(), 0);
    assert!(requester.m.status(&requester.h).peers[0].transfers.is_empty());
    assert!(w.d[0].m.status(&w.d[0].h).peers[0].transfers.is_empty(), "a range is not a transfer on the holder either");
    // The holder's range stream came from the high id space and ended with the range.
    let starts: Vec<(u32, u64, u64)> = w.d[0].log.iter().filter_map(|a| if let Action::Send { msg: Msg::BlobStart { stream, offset, total, .. }, .. } = a { Some((*stream, *offset, *total)) } else { None }).collect();
    assert_eq!(starts, vec![(BASE, off, blob.len() as u64)]);
}

#[test]
fn a_range_goes_out_before_the_whole_file_stream_which_goes_on_unchanged() {
    let blob = bytes(3_000_000);
    let mut w = World::new(H::new("devaa").with("vid00001", blob.clone()), H::new("devbb"));
    w.up(Path::Direct);
    w.feed(1, Input::WantOriginal { id: "vid00001".into() });
    w.run(Some(14)); // the whole-file stream is under way
    let written = |w: &World| w.d[1].log.iter().filter(|a| matches!(a, Action::WriteBlob { .. })).count();
    assert!(written(&w) > 0 && !w.d[1].log.iter().any(|a| matches!(a, Action::FinishBlob { .. })), "mid-download");
    let (off, len) = (blob.len() as u64 - 100_000, 100_000u64);
    w.feed(1, want_range("vid00001", off, len));
    w.run(None);

    let log = &w.d[1].log;
    let last_range = log.iter().rposition(|a| matches!(a, Action::RangeData { .. })).expect("range data");
    let finish = log.iter().position(|a| matches!(a, Action::FinishBlob { .. })).expect("the download finished");
    assert!(last_range < finish, "the range was complete before the download");
    let all: Vec<u8> = range_data(log).into_iter().flat_map(|(_, _, d)| d).collect();
    assert_eq!(all, &blob[off as usize..]);
    // The download is the file, whole, in order (`World` asserts contiguity) and was not restarted.
    assert_eq!(w.d[1].h.blobs[&("vid00001".to_string(), true)], blob);
    assert_eq!(log.iter().filter(|a| matches!(a, Action::Send { msg: Msg::BlobWant { .. }, .. })).count(), 1, "one whole-file request");
    assert!(!log.iter().any(|a| matches!(a, Action::AbortBlob { .. })));
}

// ------------------------------------------------------------------ requester, one engine

fn requester(_range_hello: bool, paths: &[(&str, Path, bool)]) -> (Machine, H) {
    let mut h = H::new("devbb");
    let mut m = Machine::new(Config::default(), &h, None);
    
    for (i, (peer, path, range)) in paths.iter().enumerate() {
        m.handle(&mut h, 1 + i as u64, Input::PeerUp { peer: peer.to_string(), device: format!("dev{i}x"), kind: "desktop".into(), path: *path });
        m.handle(&mut h, 2 + i as u64, Input::Message { peer: peer.to_string(), msg: hello(&format!("dev{i}x"), Role::Archive, *range) });
    }
    (m, h)
}

#[test]
fn a_range_that_cannot_be_given_says_so_and_sends_nothing() {
    let id = "vid00001";
    // No peer at all.
    let (mut m, mut h) = requester(true, &[]);
    let acts = m.handle(&mut h, 10, want_range(id, 0, 1000));
    assert!(matches!(acts[..], [Action::RangeFailed { ref reason, offset: 0, .. }] if reason == "offline"), "{acts:?}");
    // Only a peer behind the tunnel.
    let (mut m, mut h) = requester(true, &[("p", Path::Tunnel, true)]);
    let acts = m.handle(&mut h, 10, want_range(id, 0, 1000));
    assert!(matches!(acts[..], [Action::RangeFailed { ref reason, .. }] if reason == "no_direct"), "{acts:?}");
    assert!(!sent(&acts).iter().any(|m| matches!(m, Msg::BlobRange { .. })));
    // A direct peer that does not know `range` (an older version).
    let (mut m, mut h) = requester(true, &[("p", Path::Direct, false)]);
    let acts = m.handle(&mut h, 10, want_range(id, 0, 1000));
    assert!(matches!(acts[..], [Action::RangeFailed { ref reason, .. }] if reason == "no_range"), "{acts:?}");
    // Bad ranges and a blob that is here.
    let (mut m, mut h) = requester(true, &[("p", Path::Direct, true)]);
    for (o, l) in [(0, 0), (0, MAX_RANGE_LEN + 1), (u64::MAX, 2)] {
        let acts = m.handle(&mut h, 10, want_range(id, o, l));
        assert!(matches!(acts[..], [Action::RangeFailed { ref reason, .. }] if reason == "invalid"), "{o} {l} {acts:?}");
    }
    let acts = m.handle(&mut h, 10, want_range("../etc", 0, 10));
    assert!(matches!(acts[..], [Action::RangeFailed { ref reason, .. }] if reason == "invalid"));
    h.blobs.insert((id.to_string(), true), vec![1]);
    let acts = m.handle(&mut h, 10, want_range(id, 0, 10));
    assert!(matches!(acts[..], [Action::RangeFailed { ref reason, .. }] if reason == "held"));
    // Nothing was asked of anybody, and no want exists.
    assert_eq!(m.pending_wants(), 0);
}

#[test]
fn a_refusal_goes_on_to_the_next_direct_peer_then_fails() {
    let id = "vid00001";
    let (mut m, mut h) = requester(true, &[("p1", Path::Direct, true), ("p2", Path::Direct, true), ("t", Path::Tunnel, true)]);
    let acts = m.handle(&mut h, 10, want_range(id, 4096, 5000));
    let asked: Vec<&str> = acts.iter().filter_map(|a| if let Action::Send { peer, msg: Msg::BlobRange { offset: 4096, len: 5000, .. } } = a { Some(peer.as_str()) } else { None }).collect();
    assert_eq!(asked.len(), 1, "{acts:?}");
    let first = asked[0].to_string();
    let second = if first == "p1" { "p2" } else { "p1" };
    // The same range again while it is on its way: nothing new.
    let again = m.handle(&mut h, 11, want_range(id, 4096, 5000));
    assert!(again.is_empty(), "{again:?}");
    // The first says missing: the other direct peer is asked, never the tunnel one.
    let acts = m.handle(&mut h, 12, Input::Message { peer: first.clone(), msg: Msg::BlobRangeNone { id: id.into(), kind: BlobKind::Original, offset: 4096, reason: "missing".into() } });
    assert!(acts.iter().any(|a| matches!(a, Action::Send { peer, msg: Msg::BlobRange { .. } } if peer == second)), "{acts:?}");
    assert!(failed(&acts).is_empty());
    // An answer from the peer that was asked before does not count.
    let stale = m.handle(&mut h, 13, Input::Message { peer: first.clone(), msg: Msg::BlobRangeNone { id: id.into(), kind: BlobKind::Original, offset: 4096, reason: "busy".into() } });
    assert!(stale.is_empty(), "{stale:?}");
    let acts = m.handle(&mut h, 14, Input::Message { peer: second.into(), msg: Msg::BlobRangeNone { id: id.into(), kind: BlobKind::Original, offset: 4096, reason: "missing".into() } });
    assert_eq!(failed(&acts), vec![(4096, "refused".to_string())], "{acts:?}");
    // It is over: the range can be asked again.
    let acts = m.handle(&mut h, 15, want_range(id, 4096, 5000));
    assert!(sent(&acts).iter().any(|m| matches!(m, Msg::BlobRange { .. })));
}

#[test]
fn a_range_in_flight_ends_with_a_failure_when_the_peer_or_the_path_goes_or_it_stalls() {
    let id = "vid00001";
    let start = |m: &mut Machine, h: &mut H, peer: &str, total: u64| {
        m.handle(h, 20, want_range(id, 1000, 3000));
        m.handle(h, 21, Input::Message { peer: peer.into(), msg: Msg::BlobStart { id: id.into(), kind: BlobKind::Original, stream: BASE + 5, offset: 1000, total } });
        let acts = m.handle(h, 22, Input::Blob { peer: peer.into(), stream: BASE + 5, offset: 1000, data: vec![7; 1000] });
        assert_eq!(range_data(&acts), vec![(1000, total, vec![7; 1000])]);
    };
    // The peer goes away.
    let (mut m, mut h) = requester(true, &[("p", Path::Direct, true)]);
    start(&mut m, &mut h, "p", 100_000);
    let acts = m.handle(&mut h, 30, Input::PeerDown { peer: "p".into() });
    assert_eq!(failed(&acts), vec![(1000, "lost".to_string())]);
    // The path becomes the tunnel: no more bytes are taken.
    let (mut m, mut h) = requester(true, &[("p", Path::Direct, true)]);
    start(&mut m, &mut h, "p", 100_000);
    let acts = m.handle(&mut h, 30, Input::Path { peer: "p".into(), path: Path::Tunnel });
    assert_eq!(failed(&acts), vec![(1000, "lost".to_string())]);
    let acts = m.handle(&mut h, 31, Input::Blob { peer: "p".into(), stream: BASE + 5, offset: 2000, data: vec![7; 1000] });
    assert!(range_data(&acts).is_empty() && failed(&acts).is_empty(), "{acts:?}");
    // No chunk for stall_ms.
    let (mut m, mut h) = requester(true, &[("p", Path::Direct, true)]);
    start(&mut m, &mut h, "p", 100_000);
    let acts = m.handle(&mut h, 22 + Config::default().stall_ms, Input::Tick);
    assert_eq!(failed(&acts), vec![(1000, "lost".to_string())]);
    // A chunk out of place ends it, and the rest of the stream is ignored.
    let (mut m, mut h) = requester(true, &[("p", Path::Direct, true)]);
    start(&mut m, &mut h, "p", 100_000);
    let acts = m.handle(&mut h, 30, Input::Blob { peer: "p".into(), stream: BASE + 5, offset: 5000, data: vec![7; 10] });
    assert_eq!(failed(&acts), vec![(1000, "lost".to_string())]);
    // A chunk past the range's end too (1000..4000 was asked).
    let (mut m, mut h) = requester(true, &[("p", Path::Direct, true)]);
    start(&mut m, &mut h, "p", 100_000);
    let acts = m.handle(&mut h, 30, Input::Blob { peer: "p".into(), stream: BASE + 5, offset: 2000, data: vec![7; 5000] });
    assert_eq!(failed(&acts), vec![(1000, "lost".to_string())]);
    assert!(range_data(&acts).is_empty());
}

#[test]
fn a_range_that_reaches_the_end_of_the_file_is_complete_at_the_end() {
    let id = "vid00001";
    let (mut m, mut h) = requester(true, &[("p", Path::Direct, true)]);
    m.handle(&mut h, 20, want_range(id, 900, 2_000_000));
    // The file is 1,500 bytes: the range is cut at its end.
    m.handle(&mut h, 21, Input::Message { peer: "p".into(), msg: Msg::BlobStart { id: id.into(), kind: BlobKind::Original, stream: BASE, offset: 900, total: 1500 } });
    let acts = m.handle(&mut h, 22, Input::Blob { peer: "p".into(), stream: BASE, offset: 900, data: vec![1; 600] });
    assert_eq!(range_data(&acts).len(), 1);
    // Finished: a second chunk finds no stream, and a new request is sent again.
    let acts = m.handle(&mut h, 23, Input::Blob { peer: "p".into(), stream: BASE, offset: 1500, data: vec![1; 10] });
    assert!(acts.iter().all(|a| !matches!(a, Action::RangeData { .. } | Action::RangeFailed { .. })));
    let acts = m.handle(&mut h, 24, want_range(id, 900, 100));
    assert!(sent(&acts).iter().any(|m| matches!(m, Msg::BlobRange { .. })));
}

#[test]
fn a_whole_file_blob_start_is_not_taken_for_a_range_and_the_other_way_round() {
    let id = "vid00001";
    let (mut m, mut h) = requester(true, &[("p", Path::Direct, true)]);
    m.handle(&mut h, 20, want_range(id, 0, 1000));
    // A blob_start from the low id space (the whole-file kind) for a file never wanted: ignored.
    let acts = m.handle(&mut h, 21, Input::Message { peer: "p".into(), msg: Msg::BlobStart { id: id.into(), kind: BlobKind::Original, stream: 3, offset: 0, total: 1000 } });
    assert!(acts.is_empty(), "{acts:?}");
    let acts = m.handle(&mut h, 22, Input::Blob { peer: "p".into(), stream: 3, offset: 0, data: vec![1; 10] });
    assert!(acts.iter().all(|a| !matches!(a, Action::RangeData { .. } | Action::WriteBlob { .. })), "{acts:?}");
    // A high-id start nobody asked for: ignored as well.
    let acts = m.handle(&mut h, 23, Input::Message { peer: "p".into(), msg: Msg::BlobStart { id: "other001".into(), kind: BlobKind::Original, stream: BASE + 9, offset: 0, total: 1000 } });
    assert!(acts.is_empty());
}

// ------------------------------------------------------------------ holder, one engine

fn holder(path: Path, blobs: &[(&str, usize)]) -> (Machine, H) {
    let mut h = H::new("devaa");
    for (id, n) in blobs {
        h.blobs.insert((id.to_string(), true), bytes(*n));
    }
    let mut m = Machine::new(Config { role: Role::Archive, ..Config::default() }, &h, None);
    m.handle(&mut h, 1, Input::PeerUp { peer: "p".into(), device: "devbb".into(), kind: "desktop".into(), path });
    m.handle(&mut h, 2, Input::Message { peer: "p".into(), msg: hello("devbb", Role::Cache, true) });
    (m, h)
}
fn ask(m: &mut Machine, h: &mut H, now: u64, id: &str, offset: u64, len: u64) -> Vec<Action> {
    m.handle(h, now, Input::Message { peer: "p".into(), msg: Msg::BlobRange { id: id.into(), kind: BlobKind::Original, offset, len } })
}
fn none_of(acts: &[Action]) -> Vec<String> {
    sent(acts).iter().filter_map(|m| if let Msg::BlobRangeNone { reason, .. } = m { Some(reason.clone()) } else { None }).collect()
}

#[test]
fn the_holder_refuses_ranges_it_must_not_or_cannot_give() {
    // Not here, not a valid id.
    let (mut m, mut h) = holder(Path::Direct, &[("vid00001", 1_000_000)]);
    assert_eq!(none_of(&ask(&mut m, &mut h, 10, "nothere1", 0, 100)), ["missing"]);
    assert_eq!(none_of(&ask(&mut m, &mut h, 11, "../etc", 0, 100)), ["missing"]);
    // Empty, too long, outside the file.
    assert_eq!(none_of(&ask(&mut m, &mut h, 12, "vid00001", 0, 0)), ["range"]);
    assert_eq!(none_of(&ask(&mut m, &mut h, 13, "vid00001", 0, MAX_RANGE_LEN + 1)), ["range"]);
    assert_eq!(none_of(&ask(&mut m, &mut h, 14, "vid00001", 1_000_000, 10)), ["range"]);
    // A range reaching past the end is cut at it.
    let acts = ask(&mut m, &mut h, 15, "vid00001", 999_000, 5000);
    assert!(none_of(&acts).is_empty());
    let read = acts.iter().find_map(|a| if let Action::ReadBlob { len, offset, .. } = a { Some((*offset, *len)) } else { None });
    assert_eq!(read, Some((999_000, 1000)), "{acts:?}");
    // A tunnel path: refused, nothing read, whatever the file.
    let (mut m, mut h) = holder(Path::Tunnel, &[("small001", 5000)]);
    let acts = ask(&mut m, &mut h, 10, "small001", 0, 100);
    assert_eq!(none_of(&acts), ["tunnel"]);
    assert!(!acts.iter().any(|a| matches!(a, Action::ReadBlob { .. })));
    // A whole-file request for a small original still follows the old rules (here: user may cross).
    let acts = m.handle(&mut h, 11, Input::Message { peer: "p".into(), msg: Msg::BlobWant { id: "small001".into(), kind: BlobKind::Original, offset: 0, user: true } });
    assert!(acts.iter().any(|a| matches!(a, Action::ReadBlob { .. })));
}

#[test]
fn the_holder_caps_range_streams_and_a_repeated_range_replaces_its_stream() {
    let (mut m, mut h) = holder(Path::Direct, &[("vid00001", 4_000_000)]);
    let mut streams = vec![];
    for i in 0..4u64 {
        let acts = ask(&mut m, &mut h, 10 + i, "vid00001", i * 100_000, 50_000);
        assert!(none_of(&acts).is_empty());
        for a in &acts {
            if let Action::Send { msg: Msg::BlobStart { stream, .. }, .. } = a {
                streams.push(*stream);
            }
        }
    }
    assert_eq!(streams, [BASE, BASE + 1, BASE + 2, BASE + 3].map(|s| s as u32));
    assert_eq!(none_of(&ask(&mut m, &mut h, 20, "vid00001", 900_000, 50_000)), ["busy"], "a fifth at once");
    // The same range again replaces its stream (no growth).
    let acts = ask(&mut m, &mut h, 21, "vid00001", 0, 50_000);
    assert!(none_of(&acts).is_empty(), "{acts:?}");
    assert!(m.sizes().serve_per_peer <= 4);
}

#[test]
fn a_range_stream_goes_before_whole_file_streams_and_does_not_replace_one() {
    let blobs: Vec<(String, usize)> = (0..6).map(|i| (format!("vid{i:05}"), 2_000_000)).collect();
    let refs: Vec<(&str, usize)> = blobs.iter().map(|(a, b)| (a.as_str(), *b)).collect();
    let (mut m, mut h) = holder(Path::Direct, &refs);
    // Six whole-file requests: four streams run (two reads in flight), two wait.
    let mut reads: Vec<(u32, u64)> = vec![];
    for (i, (id, _)) in blobs.iter().enumerate() {
        let acts = m.handle(&mut h, 10 + i as u64, Input::Message { peer: "p".into(), msg: Msg::BlobWant { id: id.clone(), kind: BlobKind::Original, offset: 0, user: false } });
        reads.extend(acts.iter().filter_map(|a| if let Action::ReadBlob { stream, offset, .. } = a { Some((*stream, *offset)) } else { None }));
    }
    assert_eq!(reads.len(), Config::default().reads_per_peer, "reads are capped");
    // A range for the last, still queued file: its stream starts at once (before the queued ones) ...
    let acts = ask(&mut m, &mut h, 30, "vid00005", 1_900_000, 70_000);
    assert!(sent(&acts).iter().any(|x| matches!(x, Msg::BlobStart { stream, .. } if *stream >= BASE)), "{acts:?}");
    // ... and when a read returns, the next read is the range's, not a whole-file stream's.
    let (stream, offset) = reads[0];
    let acts = m.handle(&mut h, 31, Input::BlobRead { peer: "p".into(), stream, offset, data: Ok(bytes(2_000_000)[offset as usize..offset as usize + 65536].to_vec()) });
    let next: Vec<u32> = acts.iter().filter_map(|a| if let Action::ReadBlob { stream, .. } = a { Some(*stream) } else { None }).collect();
    assert_eq!(next, [BASE], "{acts:?}");
    // The whole-file stream of the same file as a range was not replaced: a want for it is a new one.
    let acts = m.handle(&mut h, 32, Input::Message { peer: "p".into(), msg: Msg::BlobWant { id: "vid00005".into(), kind: BlobKind::Original, offset: 0, user: false } });
    assert!(none_of(&acts).is_empty());
    // And the range stream survives that (the want that replaced the earlier whole-file stream left it).
    let acts = m.handle(&mut h, 33, Input::BlobRead { peer: "p".into(), stream: BASE, offset: 1_900_000, data: Ok(bytes(2_000_000)[1_900_000..1_965_536].to_vec()) });
    assert!(acts.iter().any(|a| matches!(a, Action::SendBlob { stream, .. } if *stream == BASE)), "{acts:?}");
}

#[test]
fn a_range_stream_stops_when_the_path_becomes_the_tunnel() {
    let (mut m, mut h) = holder(Path::Direct, &[("vid00001", 3_000_000)]);
    let acts = ask(&mut m, &mut h, 10, "vid00001", 2_000_000, 200_000);
    let (stream, offset) = acts.iter().find_map(|a| if let Action::ReadBlob { stream, offset, .. } = a { Some((*stream, *offset)) } else { None }).expect("first read");
    assert_eq!(stream, BASE);
    // The path goes down to the tunnel: the stream ends with blob_range_none (not blob_none).
    let acts = m.handle(&mut h, 11, Input::Path { peer: "p".into(), path: Path::Tunnel });
    assert_eq!(none_of(&acts), ["tunnel"], "{acts:?}");
    assert!(!sent(&acts).iter().any(|m| matches!(m, Msg::BlobNone { .. })));
    // The read that was in flight returns: nothing is sent for the stopped stream.
    let acts = m.handle(&mut h, 12, Input::BlobRead { peer: "p".into(), stream, offset, data: Ok(bytes(3_000_000)[offset as usize..offset as usize + 65536].to_vec()) });
    assert!(!acts.iter().any(|a| matches!(a, Action::SendBlob { .. } | Action::ReadBlob { .. })), "{acts:?}");
}

#[test]
fn a_failed_read_ends_a_range_stream_with_blob_range_none() {
    let (mut m, mut h) = holder(Path::Direct, &[("vid00001", 3_000_000)]);
    let acts = ask(&mut m, &mut h, 10, "vid00001", 2_000_000, 200_000);
    let (stream, offset) = acts.iter().find_map(|a| if let Action::ReadBlob { stream, offset, .. } = a { Some((*stream, *offset)) } else { None }).unwrap();
    let acts = m.handle(&mut h, 11, Input::BlobRead { peer: "p".into(), stream, offset, data: Err("io".into()) });
    assert_eq!(none_of(&acts), ["missing"]);
}

// ------------------------------------------------------------------ wire forms

#[test]
fn the_wire_forms_are_stable_and_an_old_hello_means_no_range() {
    let r = Msg::BlobRange { id: "x".into(), kind: BlobKind::Original, offset: 33, len: 2_097_152 };
    assert_eq!(serde_json::to_string(&r).unwrap(), r#"{"t":"blob_range","id":"x","kind":"original","offset":33,"len":2097152}"#);
    let n = Msg::BlobRangeNone { id: "x".into(), kind: BlobKind::Original, offset: 33, reason: "tunnel".into() };
    assert_eq!(serde_json::to_string(&n).unwrap(), r#"{"t":"blob_range_none","id":"x","kind":"original","offset":33,"reason":"tunnel"}"#);
    let old = r#"{"t":"hello","lib":"L","device":"d","v":{},"h":{},"digest":"","role":"cache","proto":1}"#;
    assert!(matches!(serde_json::from_str::<Msg>(old).unwrap(), Msg::Hello { range: false, .. }));
    let with = serde_json::to_string(&hello("d", Role::Cache, true)).unwrap();
    assert!(with.contains(r#""range":true"#), "{with}");
    assert!(!serde_json::to_string(&hello("d", Role::Cache, false)).unwrap().contains("range"));
}

#[test]
fn a_chunk_refused_again_after_it_was_offered_again_is_not_lost_with_its_stream() {
    // A range of 65,691 bytes: a full chunk and a last one of 155. The transport takes the first and
    // refuses the last twice (its window is full): the second refusal comes after the chunk was taken
    // out of the held list and offered again, and the finished stream must still be there to hold it.
    let id = "vid00001";
    let (mut m, mut h) = holder(Path::Direct, &[(id, 100_000)]);
    let all = bytes(100_000);
    let (start, last_at) = (30_000u64, 30_000u64 + 65_536);
    let mut q: VecDeque<Input> = VecDeque::new();
    q.push_back(Input::Message { peer: "p".into(), msg: Msg::BlobRange { id: id.into(), kind: BlobKind::Original, offset: start, len: 65_691 } });
    let (mut now, mut refusals, mut offered, mut taken) = (10u64, 2, 0, vec![]);
    for _ in 0..400 {
        let input = q.pop_front().unwrap_or_else(|| {
            now += 25;
            Input::Tick
        });
        let acts = m.handle(&mut h, now, input);
        for a in acts {
            match a {
                Action::ReadBlob { peer, stream, offset, len, .. } => q.push_back(Input::BlobRead { peer, stream, offset, data: Ok(all[offset as usize..offset as usize + len].to_vec()) }),
                Action::SendBlob { peer, stream, offset, data } => {
                    if offset == last_at {
                        offered += 1;
                        if refusals > 0 {
                            refusals -= 1;
                            q.push_front(Input::BlobRefused { peer, stream, offset, data });
                            continue;
                        }
                    }
                    taken.push((offset, data.len()));
                }
                _ => {}
            }
        }
    }
    assert_eq!(taken, vec![(start, 65_536), (last_at, 155)], "the last chunk was offered {offered} times");
    assert_eq!(offered, 3);
}
