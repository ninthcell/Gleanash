//! A peer that is authenticated (it has the library key) but broken or
//! hostile: what it sends must not crash the device, grow its memory or disk
//! without bound, or make it touch a file name the peer chose. One machine
//! (an archive) and hand-made messages.

use gleanash_core::{Applied, Delta, Dot, Listing, Record, Replica, VClock};
use gleanash_sync::*;
use std::collections::BTreeMap;

struct Host1 {
    rep: Replica,
    blobs: BTreeMap<(String, bool), Vec<u8>>,
}

impl Host for Host1 {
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
    fn missing_blobs(&self, k: BlobKind) -> Vec<String> {
        self.rep.records().filter(|r| r.kind == "i" && r.is_live() && !self.has_blob(&r.id, k)).map(|r| r.id.clone()).collect()
    }
}

fn msg(m: &mut Machine, h: &mut Host1, now: u64, msg: Msg) -> Vec<Action> {
    m.handle(h, now, Input::Message { peer: "p".into(), msg })
}

fn sends(acts: &[Action]) -> Vec<&Msg> {
    acts.iter().filter_map(|a| if let Action::Send { msg, .. } = a { Some(msg) } else { None }).collect()
}

#[test]
fn a_broken_or_hostile_peer_cannot_crash_or_exhaust_a_device() {
    let mut rep = Replica::new("lib", "devaa");
    rep.set_gated(true);
    let mut h = Host1 { rep, blobs: BTreeMap::new() };
    let mut m = Machine::new(Config { role: Role::Archive, can_fetch: true, ..Config::default() }, &h, None);
    m.handle(&mut h, 1, Input::PeerUp { peer: "p".into(), device: "devbb".into(), kind: "web".into(), path: Path::Direct });
    msg(&mut m, &mut h, 2, Msg::Hello { lib: "lib".into(), device: "devbb".into(), v: VClock::new(), h: VClock::new(), digest: String::new(), role: Role::Cache, proto: 1, epoch: Default::default(), linger: false, chain: vec![], range: false, heard: false });

    // Offers: ids with path characters are never asked for; at most one
    // message's worth (2,000) of ids is taken from one offer.
    let mut ids: Vec<String> = ["../../etc", r"..\..\x", "C:\\x", "", "abc", "UPPER123", "a/b/c/d"].iter().map(|s| s.to_string()).collect();
    ids.extend((0..5000).map(|i| format!("good{i:05}")));
    let acts = msg(&mut m, &mut h, 3, Msg::BlobOffer { ids });
    let mut asked: Vec<String> = sends(&acts).iter().filter_map(|x| if let Msg::BlobWant { id, .. } = x { Some(id.clone()) } else { None }).collect();
    for t in 0..200 {
        let acts = m.handle(&mut h, 4 + t, Input::Tick);
        asked.extend(sends(&acts).iter().filter_map(|x| if let Msg::BlobWant { id, .. } = x { Some(id.clone()) } else { None }));
    }
    assert!(!asked.is_empty() && asked.iter().all(|id| id.starts_with("good")), "only well-formed ids asked for: {:?}", &asked[..asked.len().min(5)]);
    assert!(m.pending_wants() <= 2000, "one offer adds at most 2,000 wants, got {}", m.pending_wants());

    // Requests for ids with path characters: "missing", nothing read.
    let acts = msg(&mut m, &mut h, 300, Msg::BlobWant { id: "../../etc/passwd".into(), kind: BlobKind::Original, offset: 0, user: true });
    assert!(matches!(sends(&acts)[..], [Msg::BlobNone { reason, .. }] if reason == "missing"));
    assert!(!acts.iter().any(|a| matches!(a, Action::ReadBlob { .. })));

    // A file larger than any file may be: refused before a byte is written.
    let id = asked[0].clone();
    let acts = msg(&mut m, &mut h, 301, Msg::BlobStart { id: id.clone(), kind: BlobKind::Original, stream: 7, offset: 0, total: u64::MAX });
    let acts2 = m.handle(&mut h, 302, Input::Blob { peer: "p".into(), stream: 7, offset: 0, data: vec![1; 1000] });
    assert!(!acts.iter().chain(acts2.iter()).any(|a| matches!(a, Action::WriteBlob { .. } | Action::FinishBlob { .. })), "{acts:?} {acts2:?}");

    // Another one: chunks out of place, beyond its total, empty.
    let id2 = asked[1].clone();
    msg(&mut m, &mut h, 303, Msg::BlobStart { id: id2.clone(), kind: BlobKind::Original, stream: 8, offset: 0, total: 100 });
    let empty = m.handle(&mut h, 304, Input::Blob { peer: "p".into(), stream: 8, offset: 0, data: vec![] });
    assert!(!empty.iter().any(|a| matches!(a, Action::WriteBlob { .. })), "an empty chunk writes nothing");
    let beyond = m.handle(&mut h, 305, Input::Blob { peer: "p".into(), stream: 8, offset: 0, data: vec![0; 101] });
    assert!(beyond.iter().any(|a| matches!(a, Action::AbortBlob { .. })) && !beyond.iter().any(|a| matches!(a, Action::WriteBlob { .. })), "beyond its total: aborted");
    let wild = m.handle(&mut h, 306, Input::Blob { peer: "p".into(), stream: 99, offset: u64::MAX - 3, data: vec![0; 10] });
    assert!(!wild.iter().any(|a| matches!(a, Action::WriteBlob { .. })), "a stream never started is ignored");

    // Full reconcile: too many dots per full_want, answers nobody asked for,
    // more answers than asked: refused or dropped, never kept.
    let dots: Vec<Dot> = (1..=5000).map(|n| Dot { dev: "devaa".into(), n }).collect();
    let acts = msg(&mut m, &mut h, 400, Msg::FullWant { dots });
    assert!(matches!(sends(&acts)[..], [Msg::FullGone { .. }]));
    let rec = Record { id: "item0001".into(), kind: "i".into(), ..Default::default() };
    msg(&mut m, &mut h, 401, Msg::FullData { records: vec![rec.clone(); 10], last: true });
    for x in 0..3 {
        msg(&mut m, &mut h, 402 + x, Msg::FullData { records: vec![rec.clone()], last: true });
    }

    // fetch_url with an id that is not one, or an enormous address.
    let acts = msg(&mut m, &mut h, 500, Msg::FetchUrl { req: 1, url: "https://x/y".into(), id: "../../evil".into() });
    assert!(matches!(sends(&acts)[..], [Msg::FetchUrlDone { error: Some(_), .. }]));
    assert!(!acts.iter().any(|a| matches!(a, Action::Fetch { .. })));
    let acts = msg(&mut m, &mut h, 501, Msg::FetchUrl { req: 2, url: "x".repeat(100_000), id: "item0002".into() });
    assert!(!acts.iter().any(|a| matches!(a, Action::Fetch { .. })));

    // Endless delta pieces never complete: what is held stays bounded (the
    // assembler's limit, tested with a small one in gleanash-core).
    for s in 0..50 {
        msg(&mut m, &mut h, 600 + s, Msg::Delta { seq: s as u32, records: vec![rec.clone()] });
    }
    let st = m.status(&h);
    assert_eq!(st.peers.len(), 1, "still connected and working");
    assert!(m.sizes().incoming_streams <= Config::default().user_slots + Config::default().backfill_slots);
}

/// Membership documents travel with cards by hash (docs/PQC_DESIGN.md §4.2):
/// a document whose card has not arrived is held, not reported and not
/// refused; the card arriving later (in another message) releases it; a card
/// sent under another card's hash, a document of another format and one of
/// another library are never reported.
#[test]
fn documents_wait_for_their_cards_and_forged_cards_are_not_used() {
    use gleanash_core::member::{Card, Cert, DocSet, EpochId, Rekey};
    let mut rep = Replica::new("lib", "devaa");
    rep.set_gated(true);
    let mut h = Host1 { rep, blobs: BTreeMap::new() };
    let mut m = Machine::new(Config { role: Role::Archive, can_fetch: true, ..Config::default() }, &h, None);
    m.handle(&mut h, 1, Input::PeerUp { peer: "p".into(), device: "devbb".into(), kind: "web".into(), path: Path::Direct });
    msg(&mut m, &mut h, 2, Msg::Hello { lib: "lib".into(), device: "devbb".into(), v: VClock::new(), h: VClock::new(), digest: String::new(), role: Role::Cache, proto: 1, epoch: Default::default(), linger: false, chain: vec![], range: false, heard: false });
    let card = |n: u8| Card { sign: format!("S{n}"), rk: format!("E{n}"), cert: Cert { by: format!("b{n}"), epoch: EpochId::genesis(), at: n as u64, sig: format!("sig{n}") } };
    let (a, b) = (card(1), card(2));
    let doc = Rekey { lib: "lib".into(), to: 1, issuer: "i".into(), members: vec![vec![a.clone(), b.clone()]], ..Default::default() };
    let arrived = |acts: &[Action]| -> Vec<Rekey> {
        acts.iter().filter_map(|x| if let Action::Note { note: Note::DocsArrived { rekeys, .. } } = x { Some(rekeys.clone()) } else { None }).flatten().collect()
    };
    let full = DocSet::pack(&[doc.clone()], &[], &Default::default());
    assert_eq!(full.cards.len(), 2);

    // Card b is missing: held, nothing reported.
    let acts = msg(&mut m, &mut h, 3, Msg::Docs { cards: vec![a.clone()], rekeys: full.rekeys.clone(), admits: vec![] });
    assert!(arrived(&acts).is_empty(), "a document with a missing card waits");
    // b under its own hash, alone: the held document is reported, resolved.
    let acts = msg(&mut m, &mut h, 4, Msg::Docs { cards: vec![b.clone()], rekeys: vec![], admits: vec![] });
    assert_eq!(arrived(&acts), vec![doc.clone()], "the card releases the held document");
    // Seen once: the same document again is not reported a second time.
    let acts = msg(&mut m, &mut h, 5, Msg::Docs { cards: full.cards.clone(), rekeys: full.rekeys.clone(), admits: vec![] });
    assert!(arrived(&acts).is_empty());

    // Another document naming a card c; a forged card (other contents) is sent: never used.
    let c = card(3);
    let doc2 = Rekey { lib: "lib".into(), to: 1, issuer: "j".into(), members: vec![vec![a.clone(), c.clone()]], ..Default::default() };
    let set2 = DocSet::pack(&[doc2.clone()], &[], &Default::default());
    let mut forged = c.clone();
    forged.sign = "attacker".into();
    let acts = msg(&mut m, &mut h, 6, Msg::Docs { cards: vec![forged], rekeys: set2.rekeys.clone(), admits: vec![] });
    assert!(arrived(&acts).is_empty(), "a card that is not the named one does not resolve the document");
    let acts = msg(&mut m, &mut h, 7, Msg::Docs { cards: vec![c.clone()], rekeys: vec![], admits: vec![] });
    assert_eq!(arrived(&acts), vec![doc2.clone()]);

    // Another format, another library: never reported.
    let mut old = DocSet::pack(&[Rekey { issuer: "k".into(), ..doc.clone() }], &[], &Default::default());
    old.rekeys[0].v = 2;
    let mut other = DocSet::pack(&[Rekey { lib: "other".into(), issuer: "l".into(), ..doc.clone() }], &[], &Default::default());
    other.rekeys[0].lib = "other".into();
    let acts = msg(&mut m, &mut h, 8, Msg::Docs { cards: old.cards.clone(), rekeys: old.rekeys, admits: vec![] });
    let acts2 = msg(&mut m, &mut h, 9, Msg::Docs { cards: other.cards.clone(), rekeys: other.rekeys, admits: vec![] });
    assert!(arrived(&acts).is_empty() && arrived(&acts2).is_empty());

    // Held documents are bounded: 300 documents whose cards never come.
    for i in 0..300u32 {
        let d = Rekey { lib: "lib".into(), to: 1, issuer: format!("x{i}"), members: vec![vec![card((i % 200) as u8 + 10)]], ..Default::default() };
        let s = DocSet::pack(&[d], &[], &Default::default());
        msg(&mut m, &mut h, 10 + i as u64, Msg::Docs { cards: vec![], rekeys: s.rekeys, admits: vec![] });
    }
    assert!(m.sizes().pending_docs <= 256, "held documents stay bounded: {}", m.sizes().pending_docs);
}
