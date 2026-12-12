//! Unit tests with model cryptography: a key is `04 ‖ seed…` at the real sizes (2592 / 1568 bytes), a
//! signature `sig:<seed>:<sha256(msg)>`. The real formats are pinned by
//! `ident/tests/vectors.json`.

use super::carry::{self, Ctx, Edit, Write};
use super::*;
use crate::hlc::Clock;
use crate::merge::{ItemDoc, MetaDoc};
use crate::sha256::{b64e, sha256};
use crate::store::{Delta, Op, Record, Replica, Version};
use crate::vclock::Dot;

fn key(seed: u8, rk: bool) -> String {
    // Model keys of the real sizes: an ML-DSA-87 signing key (2592 bytes) or
    // an ML-KEM-1024 recipient key (1568 bytes), byte 1 = the seed.
    let mut b = vec![4u8, seed];
    b.resize(if rk { 1568 } else { 2592 }, seed);
    b64e(&b)
}
fn sig(seed: u8, msg: &str) -> String {
    format!("sig:{seed}:{}", hex(&sha256(msg.as_bytes())))
}
fn seed_of(k: &str) -> u8 {
    b64d(k).map(|b| b[1]).unwrap_or(0)
}
/// The model verifier: every check whose signature is the key's.
fn verify(checks: &[SigCheck]) -> BTreeSet<SigCheck> {
    checks.iter().filter(|c| c.sig == sig(seed_of(&c.key), &c.msg)).cloned().collect()
}

const LIB: &str = "legacylib0001";

fn card(seed: u8, by: Option<(u8, &Card)>, epoch: &EpochId, at: u64) -> Card {
    let (sign, rk) = (key(seed, false), key(seed, true));
    let me = member_id(&sign).unwrap();
    let (by_id, by_seed) = match by {
        Some((s, c)) => (c.id(), s),
        None => (me, seed),
    };
    let msg = cert_input(LIB, &sign, &rk, &by_id, epoch, at);
    Card { sign, rk, cert: Cert { by: by_id, epoch: epoch.clone(), at, sig: sig(by_seed, &msg) } }
}

struct W {
    chains: BTreeMap<u8, Chain>,
}

impl W {
    /// Root 1 (t=1); 1 introduces 2 (t=2) and 3 (t=3); 2 introduces 4 (t=4).
    fn new() -> W {
        let g = EpochId::genesis();
        let r = card(1, None, &g, 1);
        let a = card(2, Some((1, &r)), &g, 2);
        let b = card(3, Some((1, &r)), &g, 3);
        let c = card(4, Some((2, &a)), &g, 4);
        let mut chains = BTreeMap::new();
        chains.insert(1, vec![r.clone()]);
        chains.insert(2, vec![r.clone(), a.clone()]);
        chains.insert(3, vec![r.clone(), b]);
        chains.insert(4, vec![r, a, c]);
        W { chains }
    }
    fn id(&self, s: u8) -> MemberId {
        self.chains[&s].last().unwrap().id()
    }
    fn all(&self) -> BTreeMap<MemberId, Chain> {
        self.chains.values().map(|c| (c.last().unwrap().id(), c.clone())).collect()
    }
    fn rekey(&self, issuer: u8, from: &EpochId, members: &BTreeMap<MemberId, Chain>, removed: &[u8], at: u64) -> Rekey {
        let removed: BTreeSet<MemberId> = removed.iter().map(|s| self.id(*s)).collect();
        let mut d = Rekey::draft(LIB, from, &self.id(issuer), at, &VClock::new(), members, &removed);
        for m in d.member_ids() {
            d.wraps.insert(m.clone(), format!("wrap-{m}"));
        }
        d.sig = sig(issuer, &d.signing_input());
        d
    }
}

fn build(docs: &[Rekey], admits: &[Admit]) -> Tree {
    let ok = verify(&Tree::checks(docs, admits));
    Tree::build(LIB, docs, admits, &ok)
}

#[test]
fn ids_and_bound_libraries() {
    let k = key(9, false);
    let id = member_id(&k).unwrap();
    assert_eq!(id.len(), 64, "256-bit member ids");
    assert!(member_id("AAAA").is_none());
    assert!(member_id(&key(9, true)).is_none(), "a recipient key is not a signing key");
    let lib = bound_lib_id(&k).unwrap();
    assert_eq!(lib.len(), LIB_ID_LEN);
    assert!(lib.starts_with('s') && is_bound(&lib) && is_current_lib(&lib) && !is_bound(LIB));
    assert_ne!(bound_lib_id(&key(8, false)), Some(lib.clone()));
    // Ids of the earlier formats are not current.
    let v3 = format!("p{}", &lib[1..]);
    for old in ["rabcdefghijkmnpqrstuvwxyz2", "qvva85znq4utxcawrdz5new7tm", "legacylib0001", v3.as_str()] {
        assert!(!is_current_lib(old), "{old}");
    }
    // In a bound library only the bound key is a root.
    let g = EpochId::genesis();
    let mut r = card(9, None, &g, 1);
    let mut other = card(8, None, &g, 1);
    for c in [&mut r, &mut other] {
        c.cert.sig = sig(seed_of(&c.sign), &cert_input(&lib, &c.sign, &c.rk, &c.cert.by, &g, 1));
    }
    let ok = verify(&[chain_checks(&lib, &[r.clone()]), chain_checks(&lib, &[other.clone()])].concat());
    assert!(chain_ok(&lib, &[r], &ok));
    assert!(!chain_ok(&lib, &[other.clone()], &ok), "a planted root is refused in a bound library");
    let o = card(8, None, &g, 1);
    assert!(chain_ok(LIB, &[o.clone()], &verify(&chain_checks(LIB, &[o]))), "but accepted in a legacy one");
}

/// Documents travel with cards by hash (docs/PQC_DESIGN.md §4.2): the signed
/// text is the same in both forms, each card goes once, a document whose
/// cards are missing is held, and a card under the wrong hash is not used.
#[test]
fn doc_sets_carry_cards_once_and_resolve() {
    let w = W::new();
    let g = EpochId::genesis();
    let d = w.rekey(1, &g, &w.all(), &[3], 10);
    let e1 = d.epoch();
    let n = card(4, Some((2, w.chains[&2].last().unwrap())), &e1, 20);
    let mut ad = Admit { lib: LIB.into(), epoch: e1.clone(), member: vec![w.chains[&2][0].clone(), w.chains[&2][1].clone(), n], wrap: "w".into(), sig: String::new() };
    ad.sig = sig(2, &ad.signing_input());

    // Same signed text and id in both forms; the text names hashes, not keys.
    assert_eq!(d.to_ref().signing_input(), d.signing_input());
    assert_eq!(d.to_ref().id(), d.id());
    assert_eq!(d.id().len(), 64);
    assert!(!d.signing_input().contains(&w.chains[&1][0].sign), "cards by hash only");
    assert_eq!(ad.to_ref().signing_input(), ad.signing_input());
    // Changing any card changes the signed text (the hash covers it).
    let mut d2 = d.clone();
    d2.members[0][0].cert.at += 1;
    assert_ne!(d2.signing_input(), d.signing_input());

    // Packing: every card once (the root is in every chain).
    let set = DocSet::pack(&[d.clone()], &[ad.clone()], &BTreeSet::new());
    let distinct: BTreeSet<CardHash> = d.members.iter().flatten().chain(ad.member.iter()).map(Card::hash).collect();
    assert_eq!(set.cards.len(), distinct.len());
    let (r, a, un) = set.unpack(&|_| None);
    assert_eq!((r, a), (vec![d.clone()], vec![ad.clone()]));
    assert!(un.rekeys.is_empty() && un.admits.is_empty() && un.missing.is_empty());

    // Cards the receiver has are skipped, and found again through `known`.
    let root = w.chains[&1][0].clone();
    let skip: BTreeSet<CardHash> = [root.hash()].into_iter().collect();
    let set2 = DocSet::pack(&[d.clone()], &[], &skip);
    assert_eq!(set2.cards.len(), set.cards.len() - 1 - 1, "no root, no admit-only card");
    let (r, _, un) = set2.unpack(&|_| None);
    assert!(r.is_empty() && un.rekeys.len() == 1 && un.missing == vec![root.hash()], "held, naming the missing card");
    let idx = card_index([&root]);
    let (r, _, un) = set2.unpack(&|h| idx.get(h).cloned());
    assert_eq!(r, vec![d.clone()]);
    assert!(un.missing.is_empty());

    // A card under another card's hash is not used.
    let mut forged = set.clone();
    let i = forged.cards.iter().position(|c| c.hash() == root.hash()).unwrap();
    forged.cards[i].cert.at += 1;
    let (r, _, un) = forged.unpack(&|_| None);
    assert!(r.is_empty() && un.missing == vec![root.hash()]);

    // Another format is not resolved.
    let mut old = d.to_ref();
    old.v = 2;
    assert_eq!(old.resolve(&|h| set.cards.iter().find(|c| c.hash() == h).cloned()), Err(vec![]));
    // Wire JSON round trip.
    let back: DocSet = serde_json::from_str(&serde_json::to_string(&set).unwrap()).unwrap();
    assert_eq!(back, set);
}

#[test]
fn rekey_validation_and_anchoring() {
    let w = W::new();
    let g = EpochId::genesis();
    let d = w.rekey(1, &g, &w.all(), &[3], 10);
    let t = build(&[d.clone()], &[]);
    assert!(t.rejected.is_empty(), "{:?}", t.rejected);
    let e1 = d.epoch();
    assert_eq!(e1.n, 1);
    assert!(t.is_member(&e1, &w.id(2)) && !t.is_member(&e1, &w.id(3)));
    // Tampering: a forged signature, a wrap missing, a member both listed and removed.
    let mut bad = d.clone();
    bad.at = 11;
    assert_eq!(build(&[bad], &[]).rejected.values().next().unwrap(), "signature");
    let mut bad = d.clone();
    bad.wraps.pop_first();
    bad.sig = sig(1, &bad.signing_input());
    assert_eq!(build(&[bad], &[]).rejected.values().next().unwrap(), "wraps");
    // A removed member (3) signs a backdated introduction for a ghost: in
    // epoch 1 the ghost is not anchored, so a rekey listing it is refused.
    let ghost = card(50, Some((3, w.chains[&3].last().unwrap())), &g, 0);
    let mut m = t.nodes[&e1.id].members.clone();
    m.insert(ghost.id(), vec![w.chains[&3][0].clone(), w.chains[&3][1].clone(), ghost.clone()]);
    let d2 = w.rekey(2, &e1, &m, &[], 20);
    let t2 = build(&[d.clone(), d2.clone()], &[]);
    assert!(t2.rejected[&d2.id()].contains("not anchored"), "{:?}", t2.rejected);
    // A member introduced in epoch 1 by a member of epoch 1 is fine.
    let n = card(60, Some((2, w.chains[&2].last().unwrap())), &e1, 30);
    let nchain = vec![w.chains[&2][0].clone(), w.chains[&2][1].clone(), n.clone()];
    let ok = verify(&chain_checks(LIB, &nchain));
    let mem = t.members_of(&e1, &[nchain.clone()], &ok);
    assert!(mem.contains_key(&n.id()));
    let d3 = w.rekey(2, &e1, &mem, &[], 31);
    let t3 = build(&[d.clone(), d3.clone()], &[]);
    assert!(t3.rejected.is_empty(), "{:?}", t3.rejected);
    assert!(t3.is_member(&d3.epoch(), &n.id()));
    // An anchor cannot present an older (more senior) chain of itself.
    let mut forged = t.nodes[&e1.id].members.clone();
    let fake = card(4, Some((1, &w.chains[&1][0])), &g, 0);
    forged.insert(fake.id(), vec![w.chains[&1][0].clone(), fake]);
    let d4 = w.rekey(4, &e1, &forged, &[], 40);
    assert!(build(&[d, d4.clone()], &[]).rejected[&d4.id()].contains("not anchored"));
}

/// VERIFY_FINDINGS Q5 (seed 741 of the membership simulation before the
/// fix): a member both listed by a rekey and admitted into its epoch is
/// recorded there by its most senior chain (the admission's), and the next
/// epoch lists it so. A device it introduces in that epoch is a member, and
/// can admit others, only through that chain, not through the one it was
/// first paired with. So an introduction uses the chain the epoch records
/// (`members()[me]`, as the apps do), not the one kept locally.
#[test]
fn an_introduction_uses_the_chain_the_epoch_records() {
    let w = W::new();
    let g = EpochId::genesis();
    // 1 removes 2; 4 (introduced by 2) stays listed with that chain, and 1
    // also admits it into epoch 1 (a re-pairing): a shorter chain.
    let d1 = w.rekey(1, &g, &w.all(), &[2], 10);
    let e1 = d1.epoch();
    let root = w.chains[&1][0].clone();
    let a4 = card(4, Some((1, &root)), &e1, 20);
    let mut ad = Admit { lib: LIB.into(), epoch: e1.clone(), member: vec![root.clone(), a4.clone()], wrap: "w".into(), sig: String::new() };
    ad.sig = sig(1, &ad.signing_input());
    let t1 = build(&[d1.clone()], &[ad.clone()]);
    assert!(t1.rejected.is_empty(), "{:?}", t1.rejected);
    assert_eq!(t1.nodes[&e1.id].members[&w.id(4)], w.chains[&4], "listed with the chain through 2");
    let m1 = t1.members_of(&e1, &[], &BTreeSet::new());
    assert_eq!(m1[&w.id(4)], vec![root.clone(), a4.clone()], "the epoch keeps the most senior chain");
    // 4 issues epoch 2 (removing 3): it lists 4 by that chain.
    let d2 = w.rekey(4, &e1, &m1, &[3], 30);
    let e2 = d2.epoch();
    let t2 = build(&[d1.clone(), d2.clone()], &[ad.clone()]);
    assert!(t2.rejected.is_empty(), "{:?}", t2.rejected);
    let recorded = t2.members_of(&e2, &[], &BTreeSet::new())[&w.id(4)].clone();
    assert_eq!(recorded, m1[&w.id(4)]);
    // 4 introduces 5 in epoch 2, with the recorded chain or the local one.
    let n = card(5, Some((4, &a4)), &e2, 40);
    let good: Chain = [recorded, vec![n.clone()]].concat();
    let stale: Chain = [w.chains[&4].clone(), vec![card(5, Some((4, w.chains[&4].last().unwrap())), &e2, 40)]].concat();
    let ok = verify(&[chain_checks(LIB, &good), chain_checks(LIB, &stale)].concat());
    assert!(t2.members_of(&e2, &[good.clone()], &ok).contains_key(&n.id()));
    assert!(!t2.members_of(&e2, &[stale.clone()], &ok).contains_key(&n.id()), "not through the chain 4 was first paired with");
    // 5 admits 6 into epoch 2 (a re-pairing): the admission is anchored, and
    // brings 6 the key of epoch 2, only through the recorded chain.
    for (chain, admitted) in [(good, true), (stale, false)] {
        let c6 = card(6, Some((5, chain.last().unwrap())), &e2, 50);
        let mut a = Admit { lib: LIB.into(), epoch: e2.clone(), member: [chain, vec![c6.clone()]].concat(), wrap: "w".into(), sig: String::new() };
        a.sig = sig(5, &a.signing_input());
        let t = build(&[d1.clone(), d2.clone()], &[ad.clone(), a]);
        assert_eq!(t.admits.get(&e2.id).is_some_and(|x| x.contains_key(&c6.id())), admitted);
    }
}

/// `choose` / `decide` for member `s` of [`W`], living in epoch `at`, with no
/// answers.
fn ch(t: &Tree, w: &W, s: u8, at: &EpochId) -> Choice {
    choose(t, &w.id(s), &w.chains[&s], at, &Answers::new())
}
fn dec(t: &Tree, w: &W, s: u8, at: &EpochId) -> Decision {
    decide(t, &w.id(s), &w.chains[&s], at, &Answers::new())
}
fn answer(e: &EpochId, d: &Rekey) -> Answers {
    [(e.id.clone(), d.id())].into_iter().collect()
}
fn followed(d: Decision) -> EpochId {
    match d {
        Decision::Follow { to, .. } => to,
        d => panic!("not a follow: {d:?}"),
    }
}
/// `by`'s admission of `member` into `epoch`: the card it signs at the end of
/// its own chain `intro`.
fn admission(by: u8, intro: &[Card], member: u8, epoch: &EpochId) -> Admit {
    let c = card(member, Some((by, intro.last().unwrap())), epoch, 100);
    let mut a = Admit { lib: LIB.into(), epoch: epoch.clone(), member: [intro.to_vec(), vec![c]].concat(), wrap: "w".into(), sig: String::new() };
    a.sig = sig(by, &a.signing_input());
    a
}

/// VERIFY_FINDINGS Q6 (seed 415 of the membership simulation): 1 (senior)
/// removes 4 from epoch 0; before that, 3 had opened a sibling epoch S from
/// epoch 0 that did not know 4, and admitted 4 into it. 4's chain now ends in
/// S, so the walk starts there; the admission into a branch that lost at epoch
/// 0 must not undo the winner's removal there: 4 is outvoted (§13.6), not
/// `current`. Admitted on the main line instead (a re-pairing by its member),
/// 4 is back.
///
/// When 4 removes 1 back, those two rekeys bar each other and the epoch is
/// contested: S, whose issuer nobody removed, does not win by that.
/// 4 stays in S as 3 admitted it, 1 on its own branch.
#[test]
fn an_admission_on_a_losing_branch_does_not_undo_a_mutual_removal() {
    let w = W::new();
    let g = EpochId::genesis();
    let mut no4 = w.all();
    no4.remove(&w.id(4));
    let s = w.rekey(3, &g, &no4, &[], 5);
    let es = s.epoch();
    let ad = admission(3, &w.chains[&3], 4, &es);
    let win = w.rekey(1, &g, &w.all(), &[4], 10);
    let t = build(&[s.clone(), win.clone()], &[ad.clone()]);
    assert!(t.rejected.is_empty(), "{:?}", t.rejected);
    assert_eq!(t.winner(&g).unwrap().id(), win.id());
    assert!(t.is_member(&es, &w.id(4)));
    // Known by its first chain, 4 walks from epoch 0: outvoted already.
    assert_eq!(ch(&t, &w, 4, &g).outvoted.as_deref(), Some(""));
    // Known by the admission's chain, it walks from S: outvoted too.
    let c = choose(&t, &w.id(4), &ad.member, &es, &Answers::new());
    assert_eq!(c.path.last(), Some(&es));
    assert_eq!(c.outvoted.as_deref(), Some(""), "{c:?}");
    assert_eq!(decide(&t, &w.id(4), &ad.member, &es, &Answers::new()), Decision::Removed { by: vec![w.id(1)], docs: vec![win.id()], outvoted: true });
    // Re-paired on the main line by 1: back in.
    let back = admission(1, &w.chains[&1], 4, &win.epoch());
    let t2 = build(&[s.clone(), win.clone()], &[ad.clone(), back.clone()]);
    let c = choose(&t2, &w.id(4), &back.member, &win.epoch(), &Answers::new());
    assert_eq!((c.path.last(), c.outvoted.as_deref(), c.stop.as_str()), (Some(&win.epoch()), None, "current"));
    assert_eq!(decide(&t2, &w.id(4), &back.member, &win.epoch(), &Answers::new()), Decision::Stay);

    // 4 removes 1 back.
    let junior = w.rekey(4, &g, &w.all(), &[1], 11);
    let t = build(&[s.clone(), win.clone(), junior.clone()], &[ad.clone()]);
    assert!(t.barred(&win.id()) && t.barred(&junior.id()) && !t.barred(&s.id()));
    assert!(t.winner(&g).is_none() && t.contested(&g));
    for chain in [&w.chains[&4], &ad.member] {
        let c = choose(&t, &w.id(4), chain, &es, &Answers::new());
        assert_eq!((c.path.last(), c.outvoted.as_deref(), c.stop.as_str()), (Some(&es), None, "current"));
        assert_eq!(decide(&t, &w.id(4), chain, &es, &Answers::new()), Decision::Stay);
    }
    // 1 stays on its own rekey's branch; one still in epoch 0 is asked.
    assert_eq!(dec(&t, &w, 1, &win.epoch()), Decision::Stay);
    assert!(matches!(dec(&t, &w, 2, &g), Decision::Contested(_)));
}

#[test]
fn seniority_concurrent_and_mutual_removal() {
    let w = W::new();
    let g = EpochId::genesis();
    // 2 (senior) removes 4, 3 removes 1 concurrently: everyone listed in
    // both follows 2's rekey; 4 is only in 3's (stays there, outvoted), 1 only
    // in 2's. Neither removed an issuer, so nothing is barred and seniority
    // decides as before (Lean `Dominance.pick_eq_old`).
    let a = w.rekey(2, &g, &w.all(), &[4], 10);
    let b = w.rekey(3, &g, &w.all(), &[1], 5);
    let t = build(&[a.clone(), b.clone()], &[]);
    assert!(!t.barred(&a.id()) && !t.barred(&b.id()) && !t.contested(&g));
    assert_eq!(t.winner(&g).unwrap().id(), a.id());
    assert_eq!(t.main_line(), vec![g.clone(), a.epoch()]);
    for s in [1, 2, 3] {
        let c = ch(&t, &w, s, &g);
        assert_eq!(c.path.last().unwrap(), &a.epoch(), "member {s}");
        assert!(c.contested.is_empty());
    }
    let c4 = ch(&t, &w, 4, &g);
    assert_eq!(c4.path.last().unwrap(), &b.epoch());
    assert_eq!(c4.outvoted.as_deref(), Some(""));
    // Mutual: 2 removes 3, 3 removes 2. The epoch is contested: nobody wins
    // whatever the seniority (Lean `Dominance.mutual_bar`).
    let a = w.rekey(2, &g, &w.all(), &[3], 10);
    let b = w.rekey(3, &g, &w.all(), &[2], 10);
    let t = build(&[a.clone(), b.clone()], &[]);
    assert!(t.barred(&a.id()) && t.barred(&b.id()) && t.contested(&g));
    assert!(t.winner(&g).is_none());
    assert_eq!(t.main_line(), vec![g.clone()]);
    // Each issuer stays on its own branch.
    for (s, d) in [(2, &a), (3, &b)] {
        let c = ch(&t, &w, s, &d.epoch());
        assert_eq!((c.path.last(), c.outvoted.as_deref(), c.contested[0].on.clone()), (Some(&d.epoch()), None, Some(d.id())), "member {s}");
        assert_eq!(dec(&t, &w, s, &d.epoch()), Decision::Stay);
    }
    // 1 and 4 are asked, with both sides open.
    let mut sides = vec![Side { doc: a.id(), issuer: w.id(2), open: true }, Side { doc: b.id(), issuer: w.id(3), open: true }];
    sides.sort_by(|x, y| x.doc.cmp(&y.doc));
    let asked = Contest { at: g.clone(), sides, on: None };
    for s in [1, 4] {
        assert_eq!(dec(&t, &w, s, &g), Decision::Contested(asked.clone()), "member {s}");
        let c = ch(&t, &w, s, &g);
        assert_eq!((c.path.len(), c.stop.as_str(), &c.contested), (1, "contested", &vec![asked.clone()]));
    }
    // 1's user picks 2's side.
    assert_eq!(followed(decide(&t, &w.id(1), &w.chains[&1], &g, &answer(&g, &a))), a.epoch());
    // Cascade: removing 2 also removes 4 (introduced by 2).
    let cas = cascade(&w.all(), &[w.id(2)].into_iter().collect());
    assert_eq!(cas, [w.id(2), w.id(4)].into_iter().collect());
    // A removed device stops; one the issuer did not know waits for admission.
    let mut m = w.all();
    m.remove(&w.id(4));
    let d = w.rekey(1, &g, &m, &[], 10); // 4 neither listed nor removed
    let t = build(&[d.clone()], &[]);
    let c = ch(&t, &w, 4, &g);
    assert_eq!((c.stop.as_str(), c.path.len()), ("waiting", 1));
    // 2 (its introducer, a member of epoch 1) admits it.
    let e1 = d.epoch();
    let ad = admission(2, &w.chains[&2], 4, &e1);
    let t = build(&[d.clone()], &[ad.clone()]);
    assert_eq!(ch(&t, &w, 4, &g).path.last().unwrap(), &e1);
    // The intent of a device is done once its targets are gone.
    let mem = t.members_of(&e1, &[], &BTreeSet::new());
    assert!(intent_left(&[w.id(4)].into_iter().collect(), &mem).contains(&w.id(4)));
    assert!(intent_left(&["nobody".to_string()].into_iter().collect(), &mem).is_empty(), "void: never a member");
    let d = w.rekey(1, &g, &w.all(), &[2], 10);
    let t = build(&[d.clone()], &[]);
    let c = ch(&t, &w, 2, &g);
    assert_eq!((c.stop.as_str(), c.removed_by.clone()), ("removed", vec![d.id()]));
    assert_eq!(t.cuts_to(&d.epoch()).len(), 1);
}

// ---------------------------------------------------------------- a removal goes before seniority (G10)

/// Lean `Dominance.Cex` (`old_rule_follows_removed_root`, `new_rule_holds`)
/// and `removal_holds`: 2 removes the root 1; 1, the most senior, then issues
/// from the same epoch a rekey listing everyone. Seniority alone took everyone
/// (2 included) to 1's branch.
#[test]
fn a_removed_senior_cannot_pull_members_back() {
    let w = W::new();
    let g = EpochId::genesis();
    let da = w.rekey(2, &g, &w.all(), &[1], 10);
    let dr = w.rekey(1, &g, &w.all(), &[], 20);
    let t = build(&[da.clone(), dr.clone()], &[]);
    assert!(t.rejected.is_empty(), "{:?}", t.rejected);
    assert!(t.barred(&dr.id()) && !t.barred(&da.id()));
    assert_eq!(t.main_line(), vec![g.clone(), da.epoch()]);
    for s in [2, 3, 4] {
        // Still in epoch 0, or having taken 1's rekey before 2's arrived.
        for at in [g.clone(), dr.epoch()] {
            // Whatever the answer: epoch 0 is not contested.
            for stay in [Answers::new(), answer(&g, &dr)] {
                match decide(&t, &w.id(s), &w.chains[&s], &at, &stay) {
                    Decision::Follow { to, moved, .. } => assert_eq!((to, moved), (da.epoch(), at != g), "member {s}"),
                    d => panic!("member {s}: {d:?}"),
                }
            }
        }
        assert_eq!(dec(&t, &w, s, &da.epoch()), Decision::Stay);
    }
    // 1 is out, also from its own branch (never "follow" back to epoch 0).
    let out = Decision::Removed { by: vec![w.id(2)], docs: vec![da.id()], outvoted: false };
    assert_eq!(dec(&t, &w, 1, &g), out);
    assert_eq!(dec(&t, &w, 1, &dr.epoch()), out);
}

/// Lean `Dominance.bar_ancestor`: 1 is removed in epoch 1 and then issues from
/// epoch 0, where it was still a member. The branch that removed it later
/// bars that rekey; if 1 removes one of its issuers there, both are barred.
#[test]
fn a_removed_device_issuing_from_an_ancestor_epoch_is_barred() {
    let w = W::new();
    let g = EpochId::genesis();
    let d1 = w.rekey(2, &g, &w.all(), &[4], 10);
    let e1 = d1.epoch();
    let m1 = build(&[d1.clone()], &[]).members_of(&e1, &[], &BTreeSet::new());
    let d2 = w.rekey(2, &e1, &m1, &[1], 20);
    let late = w.rekey(1, &g, &w.all(), &[], 30);
    let t = build(&[d1.clone(), d2.clone(), late.clone()], &[]);
    assert!(t.rejected.is_empty(), "{:?}", t.rejected);
    assert!(t.barred(&late.id()) && !t.barred(&d1.id()));
    assert_eq!(t.main_line(), vec![g.clone(), e1.clone(), d2.epoch()]);
    for at in [g.clone(), late.epoch(), e1.clone()] {
        assert_eq!(followed(dec(&t, &w, 3, &at)), d2.epoch());
    }
    assert_eq!(followed(dec(&t, &w, 1, &late.epoch())), e1);
    assert_eq!(dec(&t, &w, 1, &e1), Decision::Removed { by: vec![w.id(2)], docs: vec![d2.id()], outvoted: false });
    // Without the removal below it, the senior's rekey would win.
    assert_eq!(build(&[d1.clone(), late.clone()], &[]).winner(&g).unwrap().id(), late.id());
    let back = w.rekey(1, &g, &w.all(), &[2], 30);
    let t = build(&[d1.clone(), d2.clone(), back.clone()], &[]);
    assert!(t.contested(&g));
    assert_eq!(dec(&t, &w, 3, &d2.epoch()), Decision::Stay);
    assert!(matches!(dec(&t, &w, 3, &g), Decision::Contested(_)));
}

/// Lean `Dominance.dom_below`: 1 removes 4; 4 is left on 3's concurrent branch
/// and from there removes 1. That bars 1's rekey, which taints the branch 4
/// acts on: 4 can raise the question, it takes nobody along.
#[test]
fn a_removed_device_acting_below_the_losing_branch_contests() {
    let w = W::new();
    let g = EpochId::genesis();
    let win = w.rekey(1, &g, &w.all(), &[4], 10);
    let other = w.rekey(3, &g, &w.all(), &[], 11);
    let t = build(&[win.clone(), other.clone()], &[]);
    assert_eq!(t.winner(&g).unwrap().id(), win.id());
    let e = other.epoch();
    let m = t.members_of(&e, &[], &BTreeSet::new());
    let below = w.rekey(4, &e, &m, &[1], 20);
    let t = build(&[win.clone(), other.clone(), below.clone()], &[]);
    assert!(t.rejected.is_empty(), "{:?}", t.rejected);
    assert!(t.barred(&win.id()) && !t.barred(&other.id()) && !t.barred(&below.id()));
    assert!(t.contested(&g));
    // A device on the winner's branch stays; one still in epoch 0 is asked.
    assert_eq!(dec(&t, &w, 2, &win.epoch()), Decision::Stay);
    assert!(matches!(dec(&t, &w, 2, &g), Decision::Contested(_)));
    // On the other branch it goes on down it.
    assert_eq!(followed(dec(&t, &w, 2, &e)), below.epoch());
}

/// `Tree::admitted_below` and the entry path: an admission (a pairing) below a
/// barred rekey does not take the device there.
#[test]
fn admissions_below_a_barred_branch_do_not_count() {
    let w = W::new();
    let g = EpochId::genesis();
    // Neither rekey knows 4; 1 admits it into its own branch.
    let mut no4 = w.all();
    no4.remove(&w.id(4));
    let da = w.rekey(2, &g, &no4, &[1], 10);
    let dr = w.rekey(1, &g, &no4, &[], 20);
    let er = dr.epoch();
    let m = build(&[dr.clone()], &[]).members_of(&er, &[], &BTreeSet::new());
    let dr2 = w.rekey(1, &er, &m, &[], 30);
    for target in [er.clone(), dr2.epoch()] {
        let ad = admission(1, &w.chains[&1], 4, &target);
        // Alone, 1's branch takes it.
        let t = build(&[dr.clone(), dr2.clone()], &[ad.clone()]);
        assert_eq!(ch(&t, &w, 4, &g).path.last(), Some(&target));
        let t = build(&[da.clone(), dr.clone(), dr2.clone()], &[ad.clone()]);
        assert!(t.rejected.is_empty() && t.barred(&dr.id()), "{:?}", t.rejected);
        assert!(t.is_member(&target, &w.id(4)));
        assert_eq!(t.admitted_below(&g, &w.id(4)), None);
        // By its first chain (introduced by 2): wait for an admission on 2's side.
        let c = ch(&t, &w, 4, &g);
        assert_eq!((c.path.len(), c.stop.as_str()), (1, "waiting"));
        // By the chain 1 gave it: 1 is out, and so is the pairing.
        let c = choose(&t, &w.id(4), &ad.member, &target, &Answers::new());
        assert_eq!((c.path.len(), c.stop.as_str()), (1, "removed"));
        assert_eq!(decide(&t, &w.id(4), &ad.member, &target, &Answers::new()), Decision::Removed { by: vec![w.id(2)], docs: vec![da.id()], outvoted: false });
    }
}

/// A device connected on a branch that lost by rank, which the winner
/// neither knows nor removes, is not left there: it is `waiting` at the epoch
/// the branches split, a member of the winner may admit it, and with that
/// admission it follows to the winning branch.
#[test]
fn a_device_connected_on_a_losing_branch_waits_and_is_admitted_again() {
    let w = W::new();
    let g = EpochId::genesis();
    // 1 (senior) removes 4; 2 concurrently removes 3. 1's rekey wins.
    let win = w.rekey(1, &g, &w.all(), &[4], 10);
    let lose = w.rekey(2, &g, &w.all(), &[3], 10);
    let (ew, el) = (win.epoch(), lose.epoch());
    // 2 pairs 5 on its branch, 5 pairs 6 there.
    let pair = |by: u8, intro: &Chain, new: u8, at: &EpochId| -> Chain { [intro.clone(), vec![card(new, Some((by, intro.last().unwrap())), at, 20)]].concat() };
    let c5 = pair(2, &w.chains[&2], 5, &el);
    let c6 = pair(5, &c5, 6, &el);
    let id = |c: &Chain| c.last().unwrap().id();
    let t = build(&[win.clone(), lose.clone()], &[]);
    assert_eq!(t.winner(&g).unwrap().id(), win.id());
    // Before the winner is known, nothing to say.
    let alone = build(std::slice::from_ref(&lose), &[]);
    assert_eq!(decide(&alone, &id(&c5), &c5, &el, &Answers::new()), Decision::Stay);
    for c in [&c5, &c6] {
        let ch = choose(&t, &id(c), c, &el, &Answers::new());
        assert_eq!((ch.path.clone(), ch.stop.as_str(), ch.outvoted), (vec![g.clone()], "waiting", None));
        assert_eq!(decide(&t, &id(c), c, &el, &Answers::new()), Decision::Waiting { epoch: g.clone() });
        // Not a disconnected device, and a member of the winner may admit it.
        assert!(!repair_removed(&t, &ew, std::slice::from_ref(c)));
        assert!(may_readmit(&t, &ew, c));
        // Not by one still on the losing branch: to it, nothing is wrong.
        assert!(!may_readmit(&t, &el, c));
    }
    // A member that never saw the losing rekey does not take them for
    // disconnected either (6's introducer is unknown to the winner too).
    let blind = build(std::slice::from_ref(&win), &[]);
    for c in [&c5, &c6] {
        assert!(!repair_removed(&blind, &ew, std::slice::from_ref(c)));
    }
    // 2, moved to the winner, admits 5 again: 5 follows, by its old chain too
    // and by the admission's.
    let ad = admission(2, &w.chains[&2], 5, &ew);
    let t = build(&[win.clone(), lose.clone()], std::slice::from_ref(&ad));
    for c in [&c5, &ad.member] {
        assert_eq!(followed(decide(&t, &id(&c5), c, &el, &Answers::new())), ew);
    }
    assert_eq!(decide(&t, &id(&c5), &ad.member, &ew, &Answers::new()), Decision::Stay);
    assert!(!may_readmit(&t, &ew, &c5), "a member already");
    // A deeper admission on the losing branch does not outweigh the winner.
    let m = build(std::slice::from_ref(&lose), &[]).members_of(&el, &[], &BTreeSet::new());
    let deeper = w.rekey(2, &el, &m, &[], 30);
    let low = admission(2, &w.chains[&2], 5, &deeper.epoch());
    let t = build(&[win.clone(), lose.clone(), deeper.clone()], std::slice::from_ref(&low));
    assert_eq!(decide(&t, &id(&c5), &low.member, &deeper.epoch(), &Answers::new()), Decision::Waiting { epoch: g.clone() });
    // Whoever added it is removed on the winning branch: not admitted again.
    let m = build(std::slice::from_ref(&win), &[]).members_of(&ew, &[], &BTreeSet::new());
    let later = w.rekey(1, &ew, &m, &[2], 40);
    let t = build(&[win.clone(), lose.clone(), later.clone()], &[]);
    for c in [&c5, &c6] {
        assert!(!may_readmit(&t, &later.epoch(), c));
    }
    // Added by a device the winner removes: removed, as before.
    let c7 = pair(4, &w.chains[&4], 7, &el);
    let t = build(&[win.clone(), lose.clone()], &[]);
    assert!(matches!(decide(&t, &id(&c7), &c7, &el, &Answers::new()), Decision::Removed { outvoted: false, .. }));
    assert!(!may_readmit(&t, &ew, &c7));
    // Disconnected on the losing branch: it stays disconnected.
    let m = build(std::slice::from_ref(&lose), &[]).members_of(&el, std::slice::from_ref(&c5), &verify(&chain_checks(LIB, &c5)));
    assert!(m.contains_key(&id(&c5)), "5 is a member of the losing epoch by its pairing");
    let mut cut = Rekey::draft(LIB, &el, &w.id(2), 30, &VClock::new(), &m, &[id(&c5)].into_iter().collect());
    for x in cut.member_ids() {
        cut.wraps.insert(x.clone(), format!("wrap-{x}"));
    }
    cut.sig = sig(2, &cut.signing_input());
    let t = build(&[win.clone(), lose.clone(), cut.clone()], &[]);
    assert!(t.rejected.is_empty(), "{:?}", t.rejected);
    assert!(matches!(decide(&t, &id(&c5), &c5, &el, &Answers::new()), Decision::Removed { .. }));
    assert!(!may_readmit(&t, &ew, &c5));
}

/// So is a device the losing rekey lists and the winning one does not
/// know (it was connected before the branches split, unknown to the winner's
/// issuer): it waits instead of following the loser.
#[test]
fn a_device_only_the_losing_rekey_lists_waits_for_the_winner() {
    let w = W::new();
    let g = EpochId::genesis();
    let mut no4 = w.all();
    no4.remove(&w.id(4));
    let win = w.rekey(1, &g, &no4, &[], 10);
    let lose = w.rekey(3, &g, &w.all(), &[], 10);
    let t = build(&[win.clone(), lose.clone()], &[]);
    assert_eq!(t.winner(&g).unwrap().id(), win.id());
    for at in [g.clone(), lose.epoch()] {
        assert_eq!(dec(&t, &w, 4, &at), Decision::Waiting { epoch: g.clone() }, "at {at:?}");
    }
    assert!(may_readmit(&t, &win.epoch(), &w.chains[&4]));
}

/// At a contested epoch, a device added on the other side by a device
/// that was itself added there is not disconnected for that: the nearest
/// introducer the asked branch's rekey knows decides, as under a winner
/// Left to the direct introducer alone, a member of one side
/// refused to re-pair it (`waiting` became `removed`), and the simulation
/// never settled with a hash that made the contest go that way.
#[test]
fn a_device_added_twice_on_the_other_side_of_a_contest_waits() {
    let w = W::new();
    let g = EpochId::genesis();
    // 2 and 3 remove each other: the epoch is contested.
    let a = w.rekey(2, &g, &w.all(), &[3], 10);
    let b = w.rekey(3, &g, &w.all(), &[2], 11);
    let (ea, eb) = (a.epoch(), b.epoch());
    let t = build(&[a.clone(), b.clone()], &[]);
    assert!(t.contested(&g));
    let pair = |by: u8, intro: &Chain, new: u8, at: &EpochId| -> Chain { [intro.clone(), vec![card(new, Some((by, intro.last().unwrap())), at, 20)]].concat() };
    // 1 (listed by both rekeys) pairs 5 on b's side, 5 pairs 6 there.
    let c5 = pair(1, &w.chains[&1], 5, &eb);
    let c6 = pair(5, &c5, 6, &eb);
    for c in [&c5, &c6] {
        let ch = choose(&t, &c.last().unwrap().id(), c, &ea, &Answers::new());
        assert_eq!((ch.path.clone(), ch.stop.as_str()), (vec![g.clone()], "waiting"), "a's rekey knows 1");
        assert!(!repair_removed(&t, &ea, std::slice::from_ref(c)));
    }
    // 3 (removed by a) pairs 7 on b's side, 7 pairs 8: whoever it traces back to
    // first is 3, removed by a's rekey, so they are disconnected.
    let c7 = pair(3, &w.chains[&3], 7, &eb);
    let c8 = pair(7, &c7, 8, &eb);
    for c in [&c7, &c8] {
        assert!(repair_removed(&t, &ea, std::slice::from_ref(c)), "added through a removed device");
    }
}

/// Lean `Dominance.Keeps`, `route_taken`, `no_capture`: at a contested epoch a
/// barred rekey is taken only by the device's own choice, the branch it is
/// on or its user's answer.
#[test]
fn a_contested_epoch_keeps_the_branch_or_asks() {
    let w = W::new();
    let g = EpochId::genesis();
    // 2 and 3 remove each other, each with those it introduced (3's rekey
    // removes 4 with 2).
    let a = w.rekey(2, &g, &w.all(), &[3], 10);
    let b = w.rekey(3, &g, &w.all(), &[2, 4], 11);
    let t = build(&[a.clone(), b.clone()], &[]);
    // Only one side keeps 4: still asked, not moved.
    let Decision::Contested(c) = dec(&t, &w, 4, &g) else { panic!("{:?}", dec(&t, &w, 4, &g)) };
    assert_eq!(c.sides.iter().map(|s| (s.doc == a.id(), s.open)).collect::<BTreeSet<_>>(), [(true, true), (false, false)].into_iter().collect());
    // An answer for a side that does not keep it counts for nothing.
    assert!(matches!(decide(&t, &w.id(4), &w.chains[&4], &g, &answer(&g, &b)), Decision::Contested(_)));
    assert_eq!(followed(decide(&t, &w.id(4), &w.chains[&4], &g, &answer(&g, &a))), a.epoch());
    // 1: stays on the branch it is on, and switches when its user says so.
    assert_eq!(dec(&t, &w, 1, &a.epoch()), Decision::Stay);
    assert_eq!(dec(&t, &w, 1, &b.epoch()), Decision::Stay);
    match decide(&t, &w.id(1), &w.chains[&1], &a.epoch(), &answer(&g, &b)) {
        Decision::Follow { to, moved: true, .. } => assert_eq!(to, b.epoch()),
        d => panic!("{d:?}"),
    }
    // A device paired into a side is told of the contest, and stays; a
    // re-pairing into one side can still be switched by an answer.
    let ad = admission(2, &w.chains[&2], 5, &a.epoch());
    let t2 = build(&[a.clone(), b.clone()], &[ad.clone()]);
    let c = choose(&t2, &ad.member_id(), &ad.member, &a.epoch(), &Answers::new());
    assert_eq!((c.path.last(), c.contested[0].on.clone()), (Some(&a.epoch()), Some(a.id())));
    assert_eq!(decide(&t2, &ad.member_id(), &ad.member, &a.epoch(), &Answers::new()), Decision::Stay);
    let again = admission(2, &w.chains[&2], 1, &a.epoch());
    let t2 = build(&[a.clone(), b.clone()], &[again.clone()]);
    assert_eq!(followed(decide(&t2, &w.id(1), &again.member, &a.epoch(), &answer(&g, &b))), b.epoch());
    // Removed by both sides: nothing to ask.
    let a = w.rekey(2, &g, &w.all(), &[3, 4], 10);
    let t = build(&[a.clone(), b.clone()], &[]);
    let Decision::Removed { mut docs, outvoted: false, .. } = dec(&t, &w, 4, &g) else { panic!("{:?}", dec(&t, &w, 4, &g)) };
    docs.sort();
    let mut both = vec![a.id(), b.id()];
    both.sort();
    assert_eq!(docs, both);
    // Known to neither: wait for an admission.
    let mut no4 = w.all();
    no4.remove(&w.id(4));
    let a = w.rekey(2, &g, &no4, &[3], 10);
    let b = w.rekey(3, &g, &no4, &[2], 11);
    let t = build(&[a, b], &[]);
    assert!(t.contested(&g));
    assert_eq!(dec(&t, &w, 4, &g), Decision::Waiting { epoch: g.clone() });
}

/// A device no document names (a restored backup's new identity: one card of
/// its own) is not removed by a rekey it hears of, and no member admits it by
/// itself. Once a document names it, it is judged as any other.
#[test]
fn a_device_no_document_names_is_unknown_not_removed() {
    let w = W::new();
    let g = EpochId::genesis();
    let da = w.rekey(1, &g, &w.all(), &[3], 10);
    let t = build(std::slice::from_ref(&da), &[]);
    // The restored PC: key 9 signs its own card.
    let restored = vec![card(9, None, &g, 100)];
    assert_eq!(restored.len(), 1);
    let id = restored[0].id();
    for at in [&g, &da.epoch()] {
        assert_eq!(decide(&t, &id, &restored, at, &Answers::new()), Decision::Unknown, "at {at:?}");
    }
    assert!(!may_readmit(&t, &da.epoch(), &restored) && !repair_removed(&t, &da.epoch(), std::slice::from_ref(&restored)));
    // A chain of one card that the rekey removes (the creator's) stays removed.
    let t = build(&[w.rekey(2, &g, &w.all(), &[1], 11)], &[]);
    assert_eq!(w.chains[&1].len(), 1);
    assert!(matches!(dec(&t, &w, 1, &g), Decision::Removed { .. }));
}

/// [`repair_removed`] under the dominance rule: a removed device's rekeys, and
/// what it adds on its branch, are judged from the branch that asks.
#[test]
fn a_re_pair_is_judged_from_the_askers_branch() {
    let w = W::new();
    let g = EpochId::genesis();
    let check = |t: &Tree, at: &EpochId, chain: &Chain, removed: bool, what: &str| assert_eq!(repair_removed(t, at, std::slice::from_ref(chain)), removed, "{what}");
    // 2 removes 3; 3's rekey, which removes 4, is barred and counts for
    // nothing. A device 3 pairs on its own branch is out with it.
    let da = w.rekey(2, &g, &w.all(), &[3], 10);
    let dr = w.rekey(3, &g, &w.all(), &[4], 20);
    let ghost = admission(3, &w.chains[&3], 5, &dr.epoch());
    let t = build(&[da.clone(), dr.clone()], &[ghost.clone()]);
    assert!(t.barred(&dr.id()) && !t.contested(&g));
    check(&t, &da.epoch(), &w.chains[&4], false, "removed only by the removed");
    check(&t, &da.epoch(), &w.chains[&3], true, "removed");
    check(&t, &da.epoch(), &ghost.member, true, "paired by the removed");
    // 2 and 3 remove each other: each side judges by its own rekey.
    let db = w.rekey(3, &g, &w.all(), &[2], 11);
    let ghost = admission(3, &w.chains[&3], 5, &db.epoch());
    let own = admission(1, &w.chains[&1], 6, &da.epoch());
    let t = build(&[da.clone(), db.clone()], &[ghost.clone(), own.clone()]);
    assert!(t.contested(&g));
    check(&t, &da.epoch(), &w.chains[&3], true, "removed on my branch");
    check(&t, &da.epoch(), &w.chains[&2], false, "removed on the other branch");
    check(&t, &da.epoch(), &ghost.member, true, "paired on the other branch by one mine removed");
    check(&t, &db.epoch(), &ghost.member, false, "its own branch");
    check(&t, &db.epoch(), &w.chains[&2], true, "removed on that branch");
    check(&t, &da.epoch(), &own.member, false, "paired on my branch");
    check(&t, &db.epoch(), &own.member, false, "paired on the other side by one both keep: it can come");
    // The device list's view, from my branch, of one my rekey does not know.
    assert!(matches!(decide(&t, &ghost.member_id(), &ghost.member, &da.epoch(), &Answers::new()), Decision::Removed { .. }));
}

/// Lean `Dominance.Bar.mono`, `barred_forever`: no later document frees a
/// barred rekey, so the removed never get picked again.
#[test]
fn barred_stays_barred_as_documents_arrive() {
    let w = W::new();
    let g = EpochId::genesis();
    let da = w.rekey(2, &g, &w.all(), &[1], 10);
    let dr = w.rekey(1, &g, &w.all(), &[], 20);
    let er = dr.epoch();
    let m = build(&[dr.clone()], &[]).members_of(&er, &[], &BTreeSet::new());
    let mut docs = vec![da.clone(), dr.clone()];
    // 1 goes on issuing: down its branch, a second rekey from epoch 0, and at
    // last a removal of 2.
    let more = [w.rekey(1, &er, &m, &[], 30), w.rekey(1, &g, &w.all(), &[], 40), w.rekey(1, &er, &m, &[2], 50)];
    for d in std::iter::once(None).chain(more.iter().map(Some)) {
        docs.extend(d.cloned());
        let t = build(&docs, &[]);
        assert!(t.rejected.is_empty(), "{:?}", t.rejected);
        assert!(t.barred(&dr.id()), "{} documents", docs.len());
        assert_ne!(t.winner_id(&g), Some(&dr.id()));
        // 3, knowing the removal, is never taken to 1 by itself.
        assert_eq!(dec(&t, &w, 3, &da.epoch()), Decision::Stay);
        match dec(&t, &w, 3, &g) {
            Decision::Follow { to, .. } => assert_eq!(to, da.epoch()),
            Decision::Contested(_) => assert!(t.contested(&g)),
            d => panic!("{d:?}"),
        }
    }
    assert!(build(&docs, &[]).contested(&g), "the removal of 2 contests the epoch");
}

// ---------------------------------------------------------------- epoch guard and carry

fn seal(e: u32, plain: &str) -> String {
    format!("DK{e}|{plain}")
}
fn open(_: &crate::store::Record, x: &Version) -> Option<String> {
    x.v.split_once('|').map(|(_, p)| p.to_string())
}
/// The fingerprints of a path through an epoch 1 with id "e1".
fn fps1() -> BTreeMap<u32, String> {
    [(1, crate::store::epoch_fp("e1"))].into_iter().collect()
}
/// A replica id of that epoch 1.
fn id1(base: &str) -> String {
    crate::store::epoch_device_id(base, 1, &crate::store::epoch_fp("e1"))
}

#[test]
fn labels_name_epochs_not_numbers() {
    use crate::store::{epoch_device_id, epoch_fp, id_label};
    let f = epoch_fp("e1");
    assert_eq!(f.len(), crate::store::FP_LEN);
    assert!(!f.contains('0') && !f.contains('_') && f != epoch_fp("e2") && epoch_fp("").is_empty());
    assert_eq!(epoch_device_id("abc", 3, "pq"), "abc03_pq");
    assert_eq!(epoch_device_id("abc", 3, ""), "abc03");
    assert_eq!(epoch_device_id("abc", 0, "pq"), "abc");
    assert_eq!(
        [id_label("abc"), id_label("abc01_pq"), id_label("abc012_x"), id_label("abc01"), id_label("abc01_"), id_label("abc00_pq"), id_label("0ab_pq"), id_label("ab0x_pq")],
        [(0, ""), (1, "pq"), (12, "x"), (1, ""), (0, ""), (0, ""), (0, ""), (0, "")]
    );
    // Two sibling epochs numbered 1 (ids "e1", "e2"): a replica of one
    // refuses the other's writes and tombs, current or closed.
    let cut = VClock::new();
    let mut a = Replica::new("L", id1("a"));
    a.set_epoch(1, fps1(), [(0, cut.clone())].into_iter().collect());
    let s = epoch_device_id("s", 1, &epoch_fp("e2"));
    let mut b = Replica::new("L", s.as_str());
    b.set_epoch(1, [(1, epoch_fp("e2"))].into_iter().collect(), [(0, cut.clone())].into_iter().collect());
    b.put("i1", "i", "x", None).unwrap();
    assert_eq!(b.record("i1").unwrap().vers[0].ef, epoch_fp("e2"));
    assert_eq!(a.apply_delta(&b.delta_for(a.vector()).unwrap()), Err(crate::Error::Screened(vec![Dot::new(s.as_str(), 1)])));
    b.delete("i1").unwrap();
    let l = b.listing().unwrap();
    assert!(matches!(a.apply_full(&l, &b.fetch(&a.full_wants(&l)).unwrap()), Err(crate::Error::Screened(_))));
    // Before the base, nothing closed comes from a replica of the sibling.
    assert!(!a.takes_closed_from(&s, &VClock::new()) || a.settled());
    // One epoch later, the sibling's epoch-1 writes stay out (not on my path).
    let mut c = Replica::new("L", epoch_device_id("c", 2, &epoch_fp("e3")));
    let all: VClock = b.vector().clone();
    c.set_epoch(2, [(1, epoch_fp("e1")), (2, epoch_fp("e3"))].into_iter().collect(), [(0, cut.clone()), (1, all.clone())].into_iter().collect());
    let x = b.record("i1").unwrap().tombs[0].clone();
    assert!(!c.admissible_tomb(&x));
    let v = Version { dot: Dot::new(s.as_str(), 1), v: "x".into(), k: None, e: 1, ef: epoch_fp("e2") };
    assert!(!c.admissible(&v) && c.admissible(&Version { ef: epoch_fp("e1"), ..v.clone() }));
    // The checksum covers the fingerprint; epoch 0 writes neither field.
    let v0 = Version { dot: Dot::new("a", 1), v: "x".into(), k: None, e: 0, ef: String::new() };
    assert_eq!(serde_json::to_string(&v0).unwrap(), r#"{"dot":["a",1],"v":"x"}"#);
    assert_ne!(crate::store::version_hash("i", "i", &v), crate::store::version_hash("i", "i", &Version { ef: epoch_fp("e1"), ..v.clone() }));
}

#[test]
fn a_store_from_before_fingerprints_is_relabelled_by_its_path() {
    use crate::store::{epoch_device_id, epoch_fp};
    // A replica of epoch 1 written before G4: number-only labels and ids.
    let mut a = Replica::new("L", "a");
    a.put("i0", "i", "x", None).unwrap();
    let cut = a.vector().clone();
    let cuts: BTreeMap<u32, VClock> = [(0, cut.clone())].into_iter().collect();
    a.set_epoch(1, BTreeMap::new(), cuts.clone());
    a.rotate(epoch_device_id("a", 1, "")).unwrap();
    a.put("i1", "i", "y", None).unwrap();
    a.put("i2", "i", "z", None).unwrap();
    a.delete("i2").unwrap();
    assert_eq!(a.record("i1").unwrap().vers[0].ef, "", "no fingerprint yet");
    // A second device of the same path, also old: the same versions.
    let mut b = Replica::new("L", epoch_device_id("b", 1, ""));
    b.set_epoch(1, BTreeMap::new(), cuts.clone());
    b.apply_delta(&a.delta_for(b.vector()).unwrap()).unwrap();
    assert_eq!(a.digest(), b.digest());
    // The upgrade: fingerprints of the path. Versions get them, the
    // checksum follows, tombs under ids without one are dropped.
    for r in [&mut a, &mut b] {
        r.set_epoch(1, fps1(), cuts.clone());
        assert_eq!(r.recompute_digest(), r.digest_raw());
        assert_eq!(r.record("i1").unwrap().vers[0].ef, epoch_fp("e1"));
        assert_eq!(r.record("i0").unwrap().vers[0].ef, "", "epoch 0 keeps its format");
        assert!(r.record("i2").is_none_or(|x| x.tombs.is_empty()));
        assert!(matches!(r.put("i3", "i", "w", None), Err(crate::Error::Malformed(_))), "an id without a fingerprint cannot write");
    }
    assert_eq!(a.digest(), b.digest(), "the same path gives the same checksum");
    a.rotate(id1("a")).unwrap();
    a.put("i3", "i", "w", None).unwrap();
    b.rotate(id1("b")).unwrap();
    b.apply_delta(&a.delta_for(b.vector()).unwrap()).unwrap();
    assert_eq!(b.record("i3").unwrap().vers[0].ef, epoch_fp("e1"));
    // An old peer's number-only data is refused after the upgrade.
    let mut o = Replica::new("L", epoch_device_id("o", 1, ""));
    o.set_epoch(1, BTreeMap::new(), cuts.clone());
    o.put("i4", "i", "v", None).unwrap();
    assert!(matches!(a.apply_delta(&o.delta_for(a.vector()).unwrap()), Err(crate::Error::Screened(_))));
}

#[test]
fn epoch_guard_drops_what_a_closed_epoch_wrote_after_its_cut() {
    let mut a = Replica::new("L", "a");
    let mut x = Replica::new("L", "x");
    a.put("i1", "i", &seal(0, "{}"), None).unwrap();
    x.apply_delta(&a.delta_for(x.vector()).unwrap()).unwrap();
    let cut = a.vector().clone();
    // a issues: its replica moves to epoch 1. x (removed) keeps writing in epoch 0,
    // also under a's dot.
    a.set_epoch(1, fps1(), [(0, cut.clone())].into_iter().collect());
    a.rotate(id1("a")).unwrap(); // the issuer takes an id of the new epoch
    a.put("i2", "i", &seal(1, "{}"), None).unwrap();
    assert_eq!(a.record("i2").unwrap().vers[0].e, 1);
    x.put("i3", "i", &seal(0, "{}"), None).unwrap();
    let mut forged = x.delta_for(a.vector()).unwrap();
    forged.records.push(Record { id: "i4".into(), kind: "i".into(), vers: vec![Version { dot: Dot::new("a", 9), v: seal(0, "{}"), k: None, e: 0, ef: String::new() }], tombs: vec![] });
    forged.vs.raise("a", 9);
    // Refused whole (taking the rest would still join the sender's vector).
    assert!(matches!(a.apply_delta(&forged), Err(crate::Error::Screened(d)) if d.len() == 2));
    assert!(a.record("i3").is_none() && a.record("i4").is_none());
    // A version of a later epoch is refused too; the digest keeps e.
    let mut b = Replica::new("L", "b");
    let d = a.delta_for(b.vector()).unwrap();
    assert_eq!(b.apply_delta(&d), Err(crate::Error::Screened(vec![Dot::new(id1("a"), 1)])));
    assert!(b.vector().is_empty(), "nothing taken");
    let v1 = Version { dot: Dot::new("a", 1), v: "x".into(), k: None, e: 0, ef: String::new() };
    let v2 = Version { e: 3, ..v1.clone() };
    assert_ne!(crate::store::version_hash("i", "i", &v1), crate::store::version_hash("i", "i", &v2));
    assert_eq!(serde_json::to_string(&v1).unwrap(), r#"{"dot":["a",1],"v":"x"}"#, "epoch 0 is not written");
    // A refused version cannot replace what it claims to have seen: x
    // overwrote i1 after the cut; its vector covers a:1, but a keeps a:1.
    let mut i1 = x.record("i1").unwrap().clone();
    x.put("i1", "i", &seal(0, "{\"by\":\"x\"}"), None).unwrap();
    i1.vers = x.record("i1").unwrap().vers.clone();
    let d = Delta { for_v: VClock::new(), vs: x.vector().clone(), records: vec![i1] };
    for owned in [false, true] {
        let mut c = a.clone();
        let r = if owned { c.apply_delta_owned(d.clone()) } else { c.apply_delta(&d) };
        assert!(matches!(r, Err(crate::Error::Screened(d)) if d.len() == 1));
        assert_eq!(c.record("i1").unwrap().vers.iter().map(|v| v.dot.clone()).collect::<Vec<_>>(), vec![Dot::new("a", 1)], "owned {owned}");
    }
    let mut c = a.clone();
    let l = x.listing().unwrap();
    let f = x.fetch(&c.full_wants(&l)).unwrap();
    assert!(matches!(c.apply_full(&l, &f), Err(crate::Error::Screened(_))));
    assert!(c.record("i1").unwrap().vers.iter().any(|v| v.dot == Dot::new("a", 1)), "full reconcile too");
}

#[test]
fn epoch_guard_refuses_tombs_of_a_closed_epoch_beyond_its_cut() {
    use crate::store::id_epoch;
    assert_eq!((id_epoch("abc"), id_epoch("abc01"), id_epoch("abc012"), id_epoch("abc00"), id_epoch("0ab"), id_epoch("ab0x")), (0, 1, 12, 0, 0, 0));
    let mut a = Replica::new("L", "a");
    let mut x = Replica::new("L", "x");
    a.put("i1", "i", &seal(0, "{}"), None).unwrap();
    a.put("i2", "i", &seal(0, "{}"), None).unwrap();
    x.apply_delta(&a.delta_for(x.vector()).unwrap()).unwrap();
    x.delete("i2").unwrap(); // before the cut: part of the base
    a.apply_delta(&x.delta_for(a.vector()).unwrap()).unwrap();
    let cut = a.vector().clone();
    a.set_epoch(1, fps1(), [(0, cut.clone())].into_iter().collect());
    assert!(matches!(a.put("i9", "i", &seal(1, "{}"), None), Err(crate::Error::Malformed(_))), "an untagged id cannot write in epoch 1");
    a.rotate(id1("a")).unwrap();
    // x (removed) deletes i1 in the old room; a member forwards x's replica.
    x.delete("i1").unwrap();
    for how in 0..3 {
        let mut c = a.clone();
        let r = match how {
            0 => c.apply_delta(&x.delta_for(c.vector()).unwrap()),
            1 => c.apply_delta_owned(x.delta_for(c.vector()).unwrap()),
            _ => {
                let l = x.listing().unwrap();
                let f = x.fetch(&c.full_wants(&l)).unwrap();
                c.apply_full(&l, &f)
            }
        };
        assert_eq!(r, Err(crate::Error::Screened(vec![Dot::new("x", 2)])), "path {how}");
        assert!(c.record("i1").unwrap().is_live() && !c.record("i2").unwrap().is_live(), "path {how}");
    }
    // A delete of the new epoch travels.
    a.delete("i1").unwrap();
    let mut b = Replica::new("L", id1("b"));
    b.set_epoch(1, fps1(), [(0, cut)].into_iter().collect());
    b.apply_delta(&a.delta_for(b.vector()).unwrap()).unwrap();
    assert!(!b.record("i1").unwrap().is_live());
}


fn item(c: &mut Clock, name: &str, now: u64) -> ItemDoc {
    ItemDoc::new(name, crate::merge::FileInfo { ext: "jpg".into(), ..Default::default() }, c, now)
}
fn doc(r: &Replica, id: &str) -> Option<ItemDoc> {
    let rec = r.record(id).filter(|r| r.is_live())?;
    crate::merge::merge_item(&crate::merge::decode::<ItemDoc>(rec, &mut |a, b| open(a, b)).unwrap())
}

/// A device with its own-edit log: every put logs what it changed.
struct D {
    r: Replica,
    c: Clock,
    log: Vec<Edit>,
}
impl D {
    fn new(dev: &str) -> D {
        D { r: Replica::new("L", dev), c: Clock::new(dev), log: vec![] }
    }
    fn put(&mut self, id: &str, d: &ItemDoc) {
        let before = doc(&self.r, id).map(|d| serde_json::to_string(&d).unwrap());
        let after = serde_json::to_string(d).unwrap();
        let dot = self.r.put(id, "i", &seal(self.r.epoch(), &after), None).unwrap();
        self.log.extend(carry::edits_of(id, "i", &dot, before.as_deref(), &after));
    }
    fn delete(&mut self, id: &str) {
        let seen: Vec<Dot> = self.r.record(id).unwrap().vers.iter().map(|x| x.dot.clone()).collect();
        let known = self.r.vector().clone();
        let dot = self.r.delete(id).unwrap().unwrap();
        self.log.push(carry::delete_edit(id, "i", &dot, &seen, &known));
    }
    fn from(&mut self, o: &D) {
        self.r.apply_delta(&o.r.delta_for(self.r.vector()).unwrap()).unwrap();
    }
    fn commit(&mut self, ws: &[Write]) {
        let ops: Vec<Op> = ws
            .iter()
            .map(|w| match w {
                Write::Put { id, kind, doc, key, .. } => Op::Put { id: id.clone(), kind: kind.clone(), v: seal(self.r.epoch(), doc), k: key.clone() },
                Write::Delete { id, .. } => Op::Delete { id: id.clone() },
            })
            .collect();
        self.r.commit(&ops).unwrap();
    }
}

fn follow(f: &D, issuer: &D, cut: &VClock, dev: &str) -> (D, carry::Replayed) {
    let mut g = D::new(&id1(dev));
    g.r.set_epoch(1, fps1(), [(0, cut.clone())].into_iter().collect());
    let todo = carry::unsynced(&f.log, cut);
    let none = BTreeSet::new();
    let path = [EpochId::genesis()];
    let cx = Ctx { open_keys: &none, path: &path };
    assert_eq!(carry::replay(&todo, cut, &g.r, &cx, open), Err(carry::NotReady));
    g.from(issuer);
    let out = carry::replay(&todo, cut, &g.r, &cx, open).unwrap();
    g.commit(&out.writes);
    (g, out)
}

#[test]
fn an_edit_superseded_by_the_removed_device_is_replayed_from_the_log() {
    // §13.4's example: Y renames, X (to be removed) stars on top of it, Y
    // receives X's version and loses its own; I removes X without having
    // synced with either.
    let (mut i, mut x, mut y) = (D::new("i"), D::new("x"), D::new("y"));
    i.put("p", &item(&mut Clock::new("i"), "P", 1));
    x.from(&i);
    y.from(&i);
    let mut p = doc(&y.r, "p").unwrap();
    p.set_name("P by y", &mut y.c, 10);
    y.put("p", &p);
    x.from(&y);
    let mut px = doc(&x.r, "p").unwrap();
    px.set_star(5, &mut x.c, 20);
    x.put("p", &px);
    y.from(&x);
    assert!(y.r.record("p").unwrap().vers.iter().all(|v| v.dot.dev == "x"), "y's own version is gone");
    // x also forges a name stamp under y's device id, which y then merges.
    let mut forged = doc(&x.r, "p").unwrap();
    forged.name = "forged".into();
    forged.h.insert("name".into(), "fffffffffff0000y".into());
    x.put("p", &forged);
    y.from(&x);
    let mut q = doc(&y.r, "p").unwrap();
    assert_eq!(q.name, "forged");
    q.set_annotation("note by y", &mut y.c, 30);
    y.put("p", &q);
    assert!(y.log.iter().all(|e| !matches!(&e.op, carry::EditOp::Set { value, .. } if value == "forged")), "a forged stamp under my id is not my edit");
    let cut = i.r.vector().clone();
    let (g, out) = follow(&y, &i, &cut, "y2");
    assert!(out.pending.is_empty());
    let p = doc(&g.r, "p").unwrap();
    assert_eq!((p.name.as_str(), p.star, p.annotation.as_str()), ("P by y", 0, "note by y"), "the rename and note survive, x's star and forgery do not");
    // Replaying again writes nothing; pruning by members' vectors empties the log.
    let none = BTreeSet::new();
    let path = [EpochId::genesis()];
    let again = carry::replay(&carry::unsynced(&y.log, &cut), &cut, &g.r, &Ctx { open_keys: &none, path: &path }, open).unwrap();
    assert!(again.writes.is_empty());
    let mut log = y.log.clone();
    carry::prune(&mut log, &[i.r.vector()]);
    assert!(!log.is_empty());
    x.from(&y);
    carry::prune(&mut log, &[y.r.vector(), x.r.vector()]);
    assert!(log.is_empty());
}

#[test]
fn deletes_replay_only_over_what_they_saw() {
    let (mut i, mut f, mut h) = (D::new("i"), D::new("f"), D::new("h"));
    i.put("p", &item(&mut Clock::new("i"), "P", 1));
    i.put("q", &item(&mut Clock::new("i"), "Q", 1));
    f.from(&i);
    h.from(&i);
    // h edits p and the issuer sees it; f deletes p (not having seen h's edit) and q.
    let mut p = doc(&h.r, "p").unwrap();
    p.set_name("P by h", &mut h.c, 5);
    h.put("p", &p);
    i.from(&h);
    f.delete("p");
    f.delete("q");
    let cut = i.r.vector().clone();
    let (g, _) = follow(&f, &i, &cut, "f2");
    assert_eq!(doc(&g.r, "p").unwrap().name, "P by h", "the edit stays (§2.2)");
    assert!(doc(&g.r, "q").is_none(), "q was deleted over what f saw");
}

/// f edits p, so its version V2 replaces the issuer's V1 in f's
/// replica, then deletes it: the delete's `seen` is [V2] and the base holds V1
/// only. The delete saw V1 through the edit on top of it (f's vector then
/// covered it), so it replays; an edit of another device the delete never saw
/// still keeps the record (the test above).
#[test]
fn a_delete_after_an_edit_that_replaced_the_base_version_replays() {
    let (mut i, mut f, mut h) = (D::new("i"), D::new("f"), D::new("h"));
    i.put("p", &item(&mut Clock::new("i"), "P", 1));
    i.put("q", &item(&mut Clock::new("i"), "Q", 1));
    f.from(&i);
    h.from(&i);
    for id in ["p", "q"] {
        let mut d = doc(&f.r, id).unwrap();
        d.set_name("by f", &mut f.c, 5);
        f.put(id, &d);
    }
    // h edits q and the issuer sees it; f never does.
    let mut q = doc(&h.r, "q").unwrap();
    q.set_name("Q by h", &mut h.c, 6);
    h.put("q", &q);
    i.from(&h);
    f.delete("p");
    f.delete("q");
    assert!(f.r.record("p").is_none_or(|r| !r.is_live()));
    let cut = i.r.vector().clone();
    let (g, _) = follow(&f, &i, &cut, "f2");
    assert!(doc(&g.r, "p").is_none(), "p's delete saw V1 through f's edit");
    assert_eq!(doc(&g.r, "q").unwrap().name, "Q by h", "h's edit, never seen by f's delete, stays");
}

/// A record f created and deleted, which the base never saw, is
/// not created again by the replay of its own entries; one whose creation the
/// delete did not see (a version another device made, carried by an adopted
/// entry that the delete predates) is.
#[test]
fn a_record_created_and_deleted_by_the_follower_stays_deleted() {
    let (mut i, mut f) = (D::new("i"), D::new("f"));
    i.put("base", &item(&mut Clock::new("i"), "B", 1));
    f.from(&i);
    f.put("tmp", &item(&mut Clock::new("f"), "tmp", 2));
    let mut t = doc(&f.r, "tmp").unwrap();
    t.set_name("tmp edited", &mut f.c, 3);
    f.put("tmp", &t);
    f.delete("tmp");
    f.put("kept", &item(&mut Clock::new("f"), "kept", 4));
    let cut = i.r.vector().clone();
    let (g, out) = follow(&f, &i, &cut, "f2");
    assert!(doc(&g.r, "tmp").is_none(), "created and deleted: nothing to bring back");
    assert!(g.r.record("tmp").is_none_or(|r| !r.is_live()));
    assert_eq!(doc(&g.r, "kept").unwrap().name, "kept");
    assert!(out.pending.is_empty());
    // An adopted creation the delete had not seen is not deleted by it.
    let mut x = D::new("x");
    x.put("r", &item(&mut Clock::new("x"), "R by x", 1));
    let adopted = carry::adopt(&x.r, &VClock::new(), x.r.vector(), &BTreeSet::new(), open);
    assert_eq!(adopted.len(), 1);
    let early = Edit { id: "r".into(), kind: "i".into(), dot: Dot::new("f", 99), op: carry::EditOp::Delete { seen: vec![Dot::new("f", 98)], known: VClock::new() } };
    let mut todo = adopted.clone();
    todo.push(early);
    let none = BTreeSet::new();
    let path = [EpochId::genesis()];
    let mut g2 = D::new(&id1("g2"));
    g2.r.set_epoch(1, fps1(), [(0, cut.clone())].into_iter().collect());
    g2.from(&i);
    let out = carry::replay(&todo, &cut, &g2.r, &Ctx { open_keys: &none, path: &path }, open).unwrap();
    g2.commit(&out.writes);
    assert_eq!(doc(&g2.r, "r").unwrap().name, "R by x", "the delete did not see x's version");
}

/// VERIFY_FINDINGS Q5: a record deleted in the new epoch (after the cut) by
/// one member while another edits it concurrently. A late follower whose
/// fresh replica holds only the delete must keep its entries for that record
/// and replay them once the concurrent edit brings the record back; a record
/// the base deleted stays deleted (the documented deviation from §2.2).
#[test]
fn an_edit_on_a_record_deleted_after_the_cut_waits_for_a_concurrent_edit() {
    let (mut i, mut f) = (D::new("i"), D::new("f"));
    i.put("p", &item(&mut Clock::new("i"), "P", 1));
    i.put("q", &item(&mut Clock::new("i"), "Q", 1));
    f.from(&i);
    // The base deletes q; f, still in epoch 0, renames both.
    i.delete("q");
    for (id, name) in [("p", "P by f"), ("q", "Q by f")] {
        let mut d = doc(&f.r, id).unwrap();
        d.set_name(name, &mut f.c, 10);
        f.put(id, &d);
    }
    let cut = i.r.vector().clone();
    // Epoch 1: u deletes p, w stars it without having seen the delete.
    let fresh = |dev: &str| {
        let mut x = D::new(&id1(dev));
        x.r.set_epoch(1, fps1(), [(0, cut.clone())].into_iter().collect());
        x.from(&i);
        x
    };
    let (mut u, mut w) = (fresh("u"), fresh("w"));
    u.delete("p");
    let mut p = doc(&w.r, "p").unwrap();
    p.set_star(3, &mut w.c, 20);
    w.put("p", &p);
    // f follows from u: p is deleted there, w's edit has not arrived.
    let (mut g, out) = follow(&f, &u, &cut, "f2");
    assert!(doc(&g.r, "p").is_none() && doc(&g.r, "q").is_none());
    assert!(out.writes.is_empty(), "nothing to write yet: {:?}", out.writes);
    assert!(out.pending.iter().all(|e| e.id == "p") && out.pending.iter().any(|e| matches!(&e.op, carry::EditOp::Set { field, .. } if field == "name")), "p's entries wait, q's are dropped: {:?}", out.pending);
    // w's concurrent edit brings p back (§2.2 within the epoch); the held
    // entries are retried after that remote change (the apps pass no cut).
    g.from(&w);
    assert_eq!(doc(&g.r, "p").unwrap().name, "P");
    let none = BTreeSet::new();
    let path = [EpochId::genesis()];
    let again = carry::replay(&out.pending, &VClock::new(), &g.r, &Ctx { open_keys: &none, path: &path }, open).unwrap();
    assert!(again.pending.is_empty());
    g.commit(&again.writes);
    let p = doc(&g.r, "p").unwrap();
    assert_eq!((p.name.as_str(), p.star), ("P by f", 3), "the rename is back, with w's star");
    assert!(doc(&g.r, "q").is_none(), "the base's delete wins");
}

#[test]
fn library_links_and_foreign_bundles_are_not_replayed() {
    let mut f = D::new("f");
    let mut m = MetaDoc::default();
    m.set("name", "lib".into(), &mut f.c, 1);
    let v = serde_json::to_string(&m).unwrap();
    let d0 = f.r.put("library", "n", &seal(0, &v), None).unwrap();
    f.log.extend(carry::edits_of("library", "n", &d0, None, &v));
    let cut = f.r.vector().clone();
    let before = v.clone();
    m.set("link.b1", "sealed".into(), &mut f.c, 2);
    m.set("keys", serde_json::json!({"e": 1, "eid": "b1", "salt": "s", "iter": 1, "wrapped_dk": "w"}), &mut f.c, 3);
    m.set("name", "renamed".into(), &mut f.c, 4);
    let v = serde_json::to_string(&m).unwrap();
    let d1 = f.r.put("library", "n", &seal(0, &v), None).unwrap();
    f.log.extend(carry::edits_of("library", "n", &d1, Some(&before), &v));
    assert_eq!(f.log.len(), 4);
    let mut issuer = D::new("i");
    issuer.r.put("library", "n", &seal(0, &before), None).unwrap();
    let cut2 = issuer.r.vector().clone();
    let _ = cut;
    let none = BTreeSet::new();
    let path = [EpochId::genesis(), EpochId { n: 1, id: "a1".into() }];
    let out = carry::replay(&carry::unsynced(&f.log, &cut2), &cut2, &issuer.r, &Ctx { open_keys: &none, path: &path }, open).unwrap();
    let Write::Put { doc, .. } = &out.writes[0] else { panic!() };
    let m: MetaDoc = serde_json::from_str(doc).unwrap();
    assert!(m.get("link.b1").is_none() && m.get("keys").is_none() && m.get("name") == Some(&"renamed".into()));
}

// ---------------------------------------------------------------- frozen replicas (§13.4)

/// A frozen replica is kept while a walk can lead to its epoch, and served
/// while one can end there. In a mutual removal both sides are barred, yet a
/// user's answer leads to either: neither is closed off.
#[test]
fn frozen_replicas_are_kept_while_a_walk_can_lead_there() {
    let w = W::new();
    let g = EpochId::genesis();
    let a = w.rekey(2, &g, &w.all(), &[3], 10);
    let b = w.rekey(3, &g, &w.all(), &[2], 10);
    let t = build(&[a.clone(), b.clone()], &[]);
    assert!(t.barred(&a.id()) && !t.closed_off(&a.epoch()) && !t.closed_off(&b.epoch()));
    assert_eq!(kept_frozen(&t, &b.epoch(), 100, &[(a.epoch(), 200)]), vec![KeptFrozen { epoch: a.epoch(), until: 200, serve: true }]);
    // A removed device's late rekey, and what is below it: closed off.
    let da = w.rekey(2, &g, &w.all(), &[1], 10);
    let dr = w.rekey(1, &g, &w.all(), &[], 20);
    let below = w.rekey(1, &dr.epoch(), &w.all(), &[], 30);
    let t = build(&[da.clone(), dr.clone(), below.clone()], &[]);
    assert!(t.rejected.is_empty(), "{:?}", t.rejected);
    assert!(t.closed_off(&dr.epoch()) && t.closed_off(&below.epoch()) && !t.closed_off(&da.epoch()));
    assert!(kept_frozen(&t, &da.epoch(), 100, &[(dr.epoch(), 200), (below.epoch(), 200)]).is_empty());
    // A rekey from the epoch wins: kept until its time, not served.
    let e1 = da.epoch();
    let mut rest = w.all();
    rest.remove(&w.id(1));
    let next = w.rekey(2, &e1, &rest, &[], 40);
    let t = build(&[da.clone(), next], &[]);
    assert_eq!(kept_frozen(&t, &g, 100, &[(e1.clone(), 200)]), vec![KeptFrozen { epoch: e1.clone(), until: 200, serve: false }]);
    // Past its time, or back in it: gone.
    assert!(kept_frozen(&t, &g, 200, &[(e1.clone(), 200)]).is_empty());
    assert!(kept_frozen(&t, &e1, 100, &[(e1.clone(), 200)]).is_empty());
    // The latest three; an epoch whose rekey is not known is not served.
    let many: Vec<(EpochId, u64)> = (0..5).map(|i| (EpochId { n: 1, id: format!("x{i}") }, 200 + i)).collect();
    let k = kept_frozen(&t, &g, 100, &many);
    assert_eq!(k.iter().map(|k| k.until).collect::<Vec<_>>(), [204, 203, 202]);
    assert!(k.iter().all(|k| !k.serve));
}

/// A adds a photo and syncs it to B; C, which never got it, removes
/// A. B follows: the base lacks the photo and B's own log does not have it
/// (A created it). With the checkpoint B took before the rekey, [`carry::adopt`]
/// brings it into the new epoch; a write A makes after the rekey and passes
/// to B before B knows of the removal is not taken, nor anything B received
/// within the margin.
#[test]
fn a_photo_delivered_to_a_follower_but_not_to_the_issuer_is_carried() {
    let (mut a, mut b, mut c) = (D::new("a"), D::new("b"), D::new("c"));
    c.put("c-own", &item(&mut Clock::new("c"), "c's own", 1));
    a.put("photo", &item(&mut Clock::new("a"), "from a", 1));
    b.from(&a);
    let t0: u64 = 1_000_000_000;
    let mut seen = carry::Seen::default();
    seen.record(t0, b.r.vector());
    // The rekey: C's cut, issued an hour later.
    let cut = c.r.vector().clone();
    let at = t0 + 3600 * 1000;
    // After the rekey, A (removed, B unaware) writes again and B takes it in.
    a.put("late", &item(&mut Clock::new("a"), "after removal", 2));
    b.from(&a);
    seen.record(at + 60 * 1000, b.r.vector());

    // Without carrying: lost (the current rule).
    let (g, _) = follow(&b, &c, &cut, "b2");
    assert!(doc(&g.r, "photo").is_none(), "the base and B's log lack it");

    // With carrying.
    let safe = seen.safe(&[at]).expect("a checkpoint before the rekey").clone();
    let adopted = carry::adopt(&b.r, &cut, &safe, &BTreeSet::new(), open);
    assert_eq!(adopted.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["photo"], "only what B held before the rekey");
    let mut todo = adopted;
    todo.extend(carry::unsynced(&b.log, &cut));
    let mut g = D::new(&id1("b3"));
    g.r.set_epoch(1, fps1(), [(0, cut.clone())].into_iter().collect());
    g.from(&c);
    let none = BTreeSet::new();
    let path = [EpochId::genesis()];
    let out = carry::replay(&todo, &cut, &g.r, &Ctx { open_keys: &none, path: &path }, open).unwrap();
    g.commit(&out.writes);
    assert_eq!(doc(&g.r, "photo").unwrap().name, "from a");
    assert!(doc(&g.r, "late").is_none());

    // A checkpoint inside the margin is not enough.
    let mut close = carry::Seen::default();
    close.record(at - carry::CARRY_MARGIN_MS + 1, b.r.vector());
    assert!(close.safe(&[at]).is_none());
    // The earliest rekey of the path counts.
    assert!(seen.safe(&[at + 999_999_999, t0]).is_none());
}

/// A delete C made and synced to B, not to the issuer, is not
/// carried by B's follow (`carry::adopt` takes live versions only): the record
/// is live in the base and stays live in the new epoch. Pinned on purpose
/// a revival is undone by one more delete, a delete
/// carried from a removed device could not be.
#[test]
fn a_delete_synced_to_a_follower_but_not_to_the_issuer_is_not_carried() {
    let (mut i, mut b, mut c) = (D::new("i"), D::new("b"), D::new("c"));
    i.put("r", &item(&mut Clock::new("i"), "R", 1));
    b.from(&i);
    c.from(&i);
    c.delete("r");
    b.from(&c);
    assert!(b.r.record("r").is_some_and(|r| !r.is_live()), "B holds C's tomb");
    let cut = i.r.vector().clone();
    let adopted = carry::adopt(&b.r, &cut, b.r.vector(), &Default::default(), open);
    assert!(adopted.is_empty(), "no entry for a record B holds only as a tomb: {adopted:?}");
    let (g, _) = follow(&b, &i, &cut, "b2");
    assert_eq!(doc(&g.r, "r").unwrap().name, "R", "the base's record lives on");
}

/// A version the checksum repair brought back after the checkpoint is
/// not carried, though the checkpoint's vector covers its dot; one that was
/// back before it is. A log that lost entries to its cap tells nothing about
/// what is after its floor.
#[test]
fn a_revived_version_is_not_carried_by_an_older_checkpoint() {
    let (mut a, mut b, mut c) = (D::new("a"), D::new("b"), D::new("c"));
    c.put("c-own", &item(&mut Clock::new("c"), "c's own", 1));
    a.put("kept", &item(&mut Clock::new("a"), "kept", 1));
    a.put("back", &item(&mut Clock::new("a"), "revived", 1));
    b.from(&a);
    let t0: u64 = 1_000_000_000;
    let mut seen = carry::Seen::default();
    seen.record(t0, b.r.vector());
    let cut = c.r.vector().clone();
    let at = t0 + 3600 * 1000;
    let safe = seen.safe(&[at]).unwrap().clone();
    let dot = |id: &str| b.r.record(id).unwrap().vers[0].dot.clone();
    let mut rv = carry::Revived::default();
    // "back" was revived 55 minutes after the checkpoint (after the margin of the rekey), "kept" before it.
    assert!(rv.note(t0 + 55 * 60 * 1000, [dot("back")]));
    assert!(rv.note(t0 - 1, [dot("kept")]));
    assert!(!rv.note(t0 - 1, [dot("kept")]), "nothing new");
    let t = carry::Seen::safe_time(&[at]).unwrap();
    let skip = rv.after(t).unwrap();
    assert_eq!(skip.len(), 1);
    let out = carry::adopt(&b.r, &cut, &safe, &skip, open);
    assert_eq!(out.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["kept"]);
    // A dot revived again counts at the later time.
    assert!(rv.note(t0 + 56 * 60 * 1000, [dot("kept")]));
    assert_eq!(rv.after(t).unwrap().len(), 2);
    // The cap drops the oldest entries and raises the floor: before it, nothing is known.
    let mut big = carry::Revived::default();
    let mut e = vec![];
    for i in 0..5000u64 {
        e.push((10 + i, Dot::new("x", i + 1)));
    }
    big.absorb(e);
    assert_eq!(big.dots.len(), 4096);
    assert_eq!(big.floor, 10 + 903);
    assert!(big.after(10 + 903).is_some());
    assert!(big.after(10 + 902).is_none());
    assert!(big.after(5).is_none());
}

/// A rekey counts at the earlier of its issuer's clock and the time it
/// was first received here.
#[test]
fn a_rekey_counts_at_the_earlier_of_its_clock_and_its_arrival() {
    assert_eq!(carry::carry_time(5000, None), 5000);
    assert_eq!(carry::carry_time(5000, Some(7000)), 5000, "a slow issuer clock stays");
    assert_eq!(carry::carry_time(5000, Some(3000)), 3000, "a fast issuer clock is cut back");
}

#[test]
fn seen_checkpoints_thin_out_with_age() {
    let mut s = carry::Seen::default();
    let mut v = VClock::new();
    let day = 24 * 3600 * 1000u64;
    for i in 0..(200 * 24 * 12) {
        v.raise("x", i + 1);
        s.record(i * 5 * 60 * 1000, &v);
    }
    assert!(s.0.len() <= 256, "{} checkpoints", s.0.len());
    let now = (200 * 24 * 12 - 1) * 5 * 60 * 1000;
    // Still one within an hour of a time an hour ago, and one about 100 days back.
    let h = s.before(now - 3600 * 1000).unwrap().get("x");
    assert!(h + 24 >= (now - 3600 * 1000) / (5 * 60 * 1000), "{h}");
    assert!(s.before(now - 100 * day).is_some());
    // Times are increasing and the same vector is not recorded twice.
    assert!(s.0.windows(2).all(|w| w[0].0 < w[1].0));
    let n = s.0.len();
    s.record(now + 1, &v);
    assert_eq!(s.0.len(), n);
}
