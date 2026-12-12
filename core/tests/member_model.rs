//! Refinement tests for `verify/SyncModel/Epochs.lean` and
//! `verify/SyncModel/EpochIds.lean` (device disconnect, R2) on the real
//! `Replica` and its epoch guard (`set_epoch`, `admissible`,
//! `admissible_tomb`, `screen`, and the engine's source check
//! `screen_sender`).
//!
//! 1. The counterexamples of the Lean model, run on the code, now refused
//!    (VERIFY_FINDINGS G1–G4):
//!    - `Cex.screened_base` (G1): a tomb under a replica id tagged with epoch
//!      2 is refused by epoch 0 too (`¬ lax0`), so it never reaches the first
//!      rekey's base, and followers take the base. A library that took one
//!      before the fix drops it when the replica is opened.
//!    - `Cex.forged_tag` (G2): a removed device's post-cut delete under an id
//!      tagged 1 is refused by the epoch-0 replica that would forward it.
//!    - `Cex.dot_under_cut` (G3): a forged version under a dot the cut
//!      covers, forwarded into a follower before the base arrives, is
//!      refused (closed-epoch writes reach an unsettled replica only from a
//!      replica of its epoch holding the base); the real write arrives.
//!    - `Cex.sibling` (G4): a write made on a sibling branch (same epoch
//!      number, another rekey) that merged the removed device's post-cut
//!      field, forwarded into the winning branch, is refused: labels carry
//!      the epoch's fingerprint, and the guard takes only labels of its own
//!      path (`EpochIds.r2_guard` without (HB), `EpochIds.Cex.sibling_refused`).
//!
//!    And of `verify/SyncModel/Dominance.lean` (§13.6) on the real `Tree`:
//!    `Cex`, the removed root's rekey, now on no member's route
//!    (VERIFY_FINDINGS G10), the ways a removed device could still move
//!    members (`Cex2` among them), and a cycle and a chain of
//!    one-way removals.
//! 2. `epoch_model_random`: random schedules of the model's events on real
//!    replicas over a *tree* of epochs: commits whose content merges field
//!    pairs of what the device holds, hostile writes with forged dots, forged
//!    labels and forged tags, old-room syncs, rekeys (some removing the
//!    hostile device, sibling rekeys keeping it), follows into fresh
//!    replicas, branch switches (a device moves to another branch with its
//!    old replica kept aside), and forwarding of *any* left-behind replica,
//!    sibling branches included, before and after the base is in, also to a
//!    device in that replica's epoch while the sender is in another. At every
//!    step the invariants the Lean proofs carry: `ILab` (every label an
//!    honest replica holds is an epoch of its path), `HAdm` (every write an
//!    honest replica holds passes its own guard, tombs in epoch 0 included),
//!    `Inv2.good` / `r2_guard` for every rekey that removed the hostile
//!    device (versions, tombs and field pairs of the removed device in that
//!    epoch's subtree are the base's or older than the rekey with the dot
//!    under its cut), and the G3 closure. At the end: no `Screened` between
//!    honest devices of one epoch (`never_screened`). `MEMBER_MODEL_SEEDS`,
//!    `MEMBER_MODEL_STEPS`.

use gleanash_core::member::{cert_input, choose, decide, intent_left, member_id, seniority, Answers, Card, Cert, Chain, Decision, EpochId, MemberId, Rekey, SigCheck, Tree};
use gleanash_core::sha256::{b64d, b64e, hex, sha256};
use gleanash_core::{epoch_device_id, epoch_fp, id_epoch, id_label, Delta, Dot, Error, Record, Replica, VClock, Version};
use std::collections::{BTreeMap, BTreeSet};

/// One sync as the engine runs it: the source check with the sender's
/// replica id (`screen_sender`), then the apply (with the epoch guard).
fn sync(from: &Replica, to: &mut Replica) -> Result<(), Error> {
    match from.delta_for(to.vector()) {
        Ok(d) => {
            to.screen_sender(from.device(), &d.vs, &d.records, None)?;
            to.apply_delta(&d).map(|_| ())
        }
        Err(Error::NeedFull) => {
            let l = from.listing()?;
            let wants = to.full_wants(&l);
            let f = from.fetch(&wants)?;
            to.screen_sender(from.device(), &l.vs, &f, Some(&l))?;
            to.apply_full(&l, &f).map(|_| ())
        }
        Err(e) => Err(e),
    }
}

fn cuts(c: &VClock) -> BTreeMap<u32, VClock> {
    let mut m = BTreeMap::new();
    m.insert(0, c.clone());
    m
}

/// Fingerprints of a path through one epoch 1 whose rekey id is `id`.
fn fps(id: &str) -> BTreeMap<u32, String> {
    [(1, epoch_fp(id))].into_iter().collect()
}

/// A replica id of epoch 1 (rekey id `id`).
fn id1(base: &str, id: &str) -> String {
    epoch_device_id(base, 1, &epoch_fp(id))
}

fn has_tomb(r: &Replica, t: &Dot) -> bool {
    r.records().any(|x| x.tombs.contains(t))
}

/// Lean `Cex.screened_base` (G1): refused at epoch 0, so the base is clean.
#[test]
fn forged_tag_tomb_is_refused_at_epoch_zero_and_the_first_base_is_taken() {
    // A hostile member runs its store under an id tagged with epoch 2.
    let mut x = Replica::new("L", "xx02");
    let mut i = Replica::new("L", "ii");
    i.put("r", "i", "v", None).unwrap();
    i.put("s", "i", "w", None).unwrap();
    sync(&i, &mut x).unwrap();
    let t = x.delete("r").unwrap().unwrap();
    assert_eq!(id_epoch(&t.dev), 2);
    // Epoch 0 screens tomb tags like every other epoch (`¬ lax0`).
    match sync(&x, &mut i) {
        Err(Error::Screened(d)) => assert!(d.contains(&t)),
        other => panic!("expected Screened, got {other:?}"),
    }
    assert!(!has_tomb(&i, &t));
    // The first rekey: i's replica is the base of epoch 1; a follower takes it.
    let cut = i.vector().clone();
    i.set_epoch(1, fps("E"), cuts(&cut));
    i.rotate(id1("ii", "E")).unwrap();
    let mut y = Replica::new("L", id1("yy", "E"));
    y.set_epoch(1, fps("E"), cuts(&cut));
    sync(&i, &mut y).expect("the follower takes the base");
    assert!(y.vector().dominates(&cut) && y.digest() == i.digest());
    // Also by a full reconcile after the issuer pruned its tombs.
    i.set_tomb_cap(0);
    let mut z = Replica::new("L", id1("zz", "E"));
    z.set_epoch(1, fps("E"), cuts(&cut));
    sync(&i, &mut z).expect("the follower takes the base by a listing");
    assert_eq!(z.digest(), i.digest());
}

/// A library from before G1 that took such a tomb (its own journal replays
/// without the guard) drops it when opened, then forms epoch 1 normally.
#[test]
fn a_library_from_before_g1_drops_a_forged_tag_tomb_and_rekeys() {
    let mut x = Replica::new("L", "xx02");
    let mut i = Replica::new("L", "ii");
    i.put("r", "i", "v", None).unwrap();
    i.put("s", "i", "w", None).unwrap();
    sync(&i, &mut x).unwrap();
    let t = x.delete("r").unwrap().unwrap();
    let d = x.delta_for(i.vector()).unwrap();
    // What the old rule let in, replayed from the journal as it was applied.
    i.replaying(|r| r.apply_delta(&d)).unwrap();
    assert!(has_tomb(&i, &t));
    // Pruned too: its horizon names the tagged id.
    let mut j = i.clone();
    j.set_tomb_cap(0);
    assert!(j.horizon().get(&t.dev) > 0);
    // Opening sets the epoch: the tomb and the horizon entry go.
    i.set_epoch(0, BTreeMap::new(), BTreeMap::new());
    j.set_epoch(0, BTreeMap::new(), BTreeMap::new());
    assert!(!has_tomb(&i, &t));
    assert_eq!(j.horizon().get(&t.dev), 0);
    assert_eq!(i.drop_inadmissible_tombs(), 0);
    // Readable as before, and a new device of epoch 0 syncs from both.
    assert!(i.record("s").is_some_and(|r| r.is_live()));
    for src in [&i, &j] {
        let mut n = Replica::new("L", "nn");
        sync(src, &mut n).expect("a new device syncs");
        assert_eq!(n.digest(), src.digest());
    }
    // And the first rekey forms.
    let cut = i.vector().clone();
    i.set_epoch(1, fps("E"), cuts(&cut));
    i.rotate(id1("ii", "E")).unwrap();
    let mut y = Replica::new("L", id1("yy", "E"));
    y.set_epoch(1, fps("E"), cuts(&cut));
    sync(&i, &mut y).expect("the follower takes the base");
    assert_eq!(y.digest(), i.digest());
}

/// Lean `Cex.forged_tag` (G2): the epoch-0 replica refuses the tomb, so
/// there is nothing to forward.
#[test]
fn forged_tag_tomb_from_a_removed_device_is_refused_at_epoch_zero() {
    let mut i = Replica::new("L", "ii");
    i.put("r", "i", "v", None).unwrap();
    let mut y = Replica::new("L", "yy");
    sync(&i, &mut y).unwrap();
    let mut x = Replica::new("L", "xx");
    sync(&i, &mut x).unwrap();
    // i removes x: the cut.
    let cut = i.vector().clone();
    i.set_epoch(1, fps("E"), cuts(&cut));
    i.rotate(id1("ii", "E")).unwrap();
    // After the cut, x deletes r under an id tagged with epoch 1 (it can
    // read the rekey's id in the old room, so the fingerprint is right too).
    x.rotate(id1("xq", "E")).unwrap();
    let t = x.delete("r").unwrap().unwrap();
    assert!(!cut.covers(&t));
    // y has not followed yet: its epoch-0 replica refuses the tomb.
    assert!(matches!(sync(&x, &mut y), Err(Error::Screened(d)) if d.contains(&t)));
    assert!(!has_tomb(&y, &t));
    // y follows and forwards the one it left behind: nothing of x's after the cut.
    let mut y1 = Replica::new("L", id1("yy", "E"));
    y1.set_epoch(1, fps("E"), cuts(&cut));
    sync(&i, &mut y1).unwrap();
    let _ = sync(&y, &mut y1);
    assert!(!has_tomb(&y1, &t));
    assert!(y1.record("r").is_some_and(|r| r.is_live()));
}

/// Lean `Cex.dot_under_cut` (G3): before the base, closed-epoch writes only
/// from a replica of the epoch holding the base; after it, the join cannot
/// add a dot the cut covers.
#[test]
fn forged_dot_under_the_cut_is_refused_and_the_real_write_arrives() {
    let mut i = Replica::new("L", "ii");
    let real = i.put("r", "i", "real", None).unwrap();
    let cut = i.vector().clone();
    i.set_epoch(1, fps("E"), cuts(&cut));
    i.rotate(id1("ii", "E")).unwrap();
    // x never saw i's write; after the cut it forges a version under that dot.
    let mut x = Replica::new("L", "xx");
    let mut vs = x.vector().clone();
    vs.raise("ii", real.n);
    let forged = Delta {
        for_v: x.vector().clone(),
        vs,
        records: vec![Record { id: "q".into(), kind: "i".into(), vers: vec![Version { dot: real.clone(), v: "forged".into(), k: None, e: 0, ef: String::new() }], tombs: vec![] }],
    };
    x.apply_delta(&forged).unwrap();
    // y (not followed, never met i) takes it in the old room.
    let mut y = Replica::new("L", "yy");
    sync(&x, &mut y).unwrap();
    // y follows and forwards its old replica into the fresh one before the base.
    let mut y1 = Replica::new("L", id1("yy", "E"));
    y1.set_epoch(1, fps("E"), cuts(&cut));
    assert!(!y1.settled());
    match sync(&y, &mut y1) {
        Err(Error::Screened(d)) => assert!(d.contains(&real)),
        other => panic!("expected Screened, got {other:?}"),
    }
    // Nor piecemeal from a replica of epoch 1 that does not hold the base.
    let part = y.delta_for(y1.vector()).unwrap();
    assert!(matches!(y1.screen_sender(&id1("zz", "E"), &VClock::new(), &part.records, None), Err(Error::Screened(_))));
    // The base: the real write arrives.
    sync(&i, &mut y1).unwrap();
    assert!(y1.settled());
    assert!(y1.record("r").is_some_and(|r| r.vers.iter().any(|v| v.v == "real")));
    assert!(y1.record("q").is_none());
    // Settled: even a forwarder posing as a member of epoch 1 cannot add it
    // (the dot is seen here, and means another record: a collision).
    let mut lie = y.delta_for(&VClock::new()).unwrap();
    lie.for_v = y1.vector().clone();
    let _ = y1.screen_sender(&id1("yy", "E"), &lie.vs, &lie.records, None).and_then(|_| y1.apply_delta(&lie).map(|_| ()));
    assert!(y1.record("q").is_none_or(|r| r.vers.iter().all(|v| v.v != "forged")));
    assert_eq!(y1.digest(), i.digest());
}

/// Lean `Cex.sibling` (G4), refused since labels name epochs
/// (`EpochIds.Cex.sibling_refused`). Device 0 removes x (rekey "M", epoch 1);
/// device 3 issues a sibling rekey "S" from epoch 0 that keeps x, after
/// taking in a write x made after M's cut; in S it writes a version that
/// merged x's field. It then moves to M's branch (the more senior issuer)
/// and forwards the replica it left behind. Under the number-only guard the
/// version's label (1) was M's number and it went in, with x's post-cut
/// field; now its label is (1, fp(S)), off the receiver's path: refused, by
/// the source check before the base and by the guard after it, delta or
/// full reconcile. Tombs under S's ids alike.
#[test]
fn sibling_branch_write_forwarded_into_the_winner_is_refused() {
    let mut d0 = Replica::new("L", "aa");
    d0.put("r", "i", "base", None).unwrap();
    let mut x = Replica::new("L", "xx");
    let mut d3 = Replica::new("L", "cc");
    sync(&d0, &mut x).unwrap();
    sync(&d0, &mut d3).unwrap();
    // M: device 0 removes x.
    let cut_m = d0.vector().clone();
    d0.set_epoch(1, fps("M"), cuts(&cut_m));
    d0.rotate(id1("aa", "M")).unwrap();
    // x writes after M's cut; device 3 (still in epoch 0) takes it.
    x.put("r", "i", "x-field", None).unwrap();
    sync(&x, &mut d3).unwrap();
    // S: device 3's sibling rekey from epoch 0, keeping x; it merges x's
    // field into a write of its own there, and deletes another record.
    d3.put("s", "i", "s", None).unwrap();
    let cut_s = d3.vector().clone();
    d3.set_epoch(1, fps("S"), cuts(&cut_s));
    d3.rotate(id1("cc", "S")).unwrap();
    let merged = d3.put("r", "i", "x-field+mine", None).unwrap();
    let tomb = d3.delete("s").unwrap().unwrap();
    assert_eq!(d3.record("r").unwrap().vers[0].e, 1, "the same number as M");
    assert_eq!(id_label(&tomb.dev), (1, epoch_fp("S").as_str()));
    // Device 3 moves to M (fresh replica) and forwards the one it left.
    let old = d3;
    let mut d3 = Replica::new("L", id1("cd", "M"));
    d3.set_epoch(1, fps("M"), cuts(&cut_m));
    // Before the base: the source check (not a replica of M with the base).
    assert!(matches!(sync(&old, &mut d3), Err(Error::Screened(d)) if d.contains(&merged)));
    // After the base: the guard itself, delta and full reconcile.
    sync(&d0, &mut d3).unwrap();
    assert!(d3.settled());
    match sync(&old, &mut d3) {
        Err(Error::Screened(d)) => assert!(d.contains(&merged) && d.contains(&tomb), "{d:?}"),
        other => panic!("expected Screened, got {other:?}"),
    }
    let l = old.listing().unwrap();
    let f = old.fetch(&d3.full_wants(&l)).unwrap();
    assert!(matches!(d3.apply_full(&l, &f), Err(Error::Screened(_))));
    assert!(d3.record("r").unwrap().vers.iter().all(|v| v.v == "base"), "x's post-cut field stays out");
    assert!(d3.record("s").is_none());
    assert_eq!(d3.digest(), d0.digest());
    // A label with M's number and S's fingerprint is no label of M's path,
    // and neither is M's number without a fingerprint (the old format).
    let v = old.record("r").unwrap().vers[0].clone();
    assert!(!d3.admissible(&v) && !d3.admissible(&Version { ef: String::new(), ..v.clone() }));
    assert!(d3.admissible(&Version { ef: epoch_fp("M"), ..v }));
}

/// G3 through a sibling: before its base, a follower takes closed-epoch
/// writes only from a replica *of its own epoch* holding the base. A replica
/// of a sibling epoch with the same number whose vector covers the cut is no
/// such source: it may hold, as its own branch's base, a write the removed
/// device forged under a dot of this epoch's cut (`Cex.dot_under_cut`), and
/// the real write would then never arrive. The source check compares the
/// whole label of the sender's id, not its number.
#[test]
fn a_sibling_replica_is_no_base_source() {
    let mut i = Replica::new("L", "ii");
    let real = i.put("r", "i", "real", None).unwrap();
    let cut_m = i.vector().clone();
    i.set_epoch(1, fps("M"), cuts(&cut_m));
    i.rotate(id1("ii", "M")).unwrap();
    // x, after M's rekey, forges a version under i's dot in epoch 0.
    let mut x = Replica::new("L", "xx");
    let mut vs = x.vector().clone();
    vs.raise("ii", real.n);
    let forged = Delta { for_v: x.vector().clone(), vs, records: vec![Record { id: "q".into(), kind: "i".into(), vers: vec![Version { dot: real.clone(), v: "forged".into(), k: None, e: 0, ef: String::new() }], tombs: vec![] }] };
    x.apply_delta(&forged).unwrap();
    // c (never met i) takes it and issues a sibling rekey S keeping x: the
    // forged write is part of S's base; c's replica covers M's cut.
    let mut c = Replica::new("L", "cc");
    sync(&x, &mut c).unwrap();
    let cut_s = c.vector().clone();
    c.set_epoch(1, fps("S"), cuts(&cut_s));
    c.rotate(id1("cc", "S")).unwrap();
    assert!(c.vector().dominates(&cut_m));
    // c moves to M and forwards its S replica before M's base is in.
    let mut c1 = Replica::new("L", id1("cd", "M"));
    c1.set_epoch(1, fps("M"), cuts(&cut_m));
    match sync(&c, &mut c1) {
        Err(Error::Screened(d)) => assert!(d.contains(&real)),
        other => panic!("expected Screened, got {other:?}"),
    }
    // M's base: the real write arrives.
    sync(&i, &mut c1).unwrap();
    assert!(c1.record("r").is_some_and(|r| r.vers.iter().any(|v| v.v == "real")) && c1.record("q").is_none());
}

/// Members 1..=n of a library with model cryptography: 1 is the root and
/// introduced the others, so a smaller number is the more senior one. All in
/// epoch 0.
struct Model {
    ids: BTreeMap<u8, MemberId>,
    members: BTreeMap<MemberId, Chain>,
}

const LIB: &str = "legacylib0001";

/// Model keys of the real sizes; byte 1 names the signer.
fn model_key(seed: u8, len: usize) -> String {
    let mut b = vec![4u8, seed];
    b.resize(len, seed);
    b64e(&b)
}

fn model_sign(seed: u8, msg: &str) -> String {
    format!("sig:{seed}:{}", hex(&sha256(msg.as_bytes())))
}

impl Model {
    fn new(n: u8) -> Model {
        let g = EpochId::genesis();
        let card = |seed: u8| {
            let (s, e) = (model_key(seed, 2592), model_key(seed, 1568));
            let by = member_id(&model_key(1, 2592)).unwrap();
            let sig = model_sign(1, &cert_input(LIB, &s, &e, &by, &g, seed as u64));
            Card { sign: s, rk: e, cert: Cert { by, epoch: g.clone(), at: seed as u64, sig } }
        };
        let root = card(1);
        let chains: Vec<Chain> = std::iter::once(vec![root.clone()]).chain((2..=n).map(|i| vec![root.clone(), card(i)])).collect();
        Model { ids: (1..=n).zip(chains.iter().map(|c| c.last().unwrap().id())).collect(), members: chains.into_iter().map(|c| (c.last().unwrap().id(), c)).collect() }
    }
    fn chain(&self, m: u8) -> &Chain {
        &self.members[&self.ids[&m]]
    }
    /// A rekey from epoch 0 listing everyone but `removed`.
    fn rekey(&self, by: u8, removed: &[u8]) -> Rekey {
        self.rekey_from(by, &EpochId::genesis(), &self.members, removed)
    }
    fn rekey_from(&self, by: u8, from: &EpochId, members: &BTreeMap<MemberId, Chain>, removed: &[u8]) -> Rekey {
        let removed = removed.iter().map(|m| self.ids[m].clone()).collect();
        let mut d = Rekey::draft(LIB, from, &self.ids[&by], 10, &VClock::new(), members, &removed);
        d.wraps = d.member_ids().into_iter().map(|m| (m, "w".to_string())).collect();
        d.sig = model_sign(by, &d.signing_input());
        d
    }
    fn tree(&self, docs: &[Rekey]) -> Tree {
        let ok: BTreeSet<SigCheck> = Tree::checks(docs, &[]).into_iter().filter(|c| c.sig == model_sign(b64d(&c.key).unwrap()[1], &c.msg)).collect();
        let t = Tree::build(LIB, docs, &[], &ok);
        assert!(t.rejected.is_empty(), "{:?}", t.rejected);
        t
    }
}

/// Lean `Dominance.Cex` on the real `Tree`: A removes the root R; R then
/// issues from the same epoch a rekey listing everyone. By seniority alone,
/// the old rule (`old_rule_follows_removed_root`), B and A itself followed R.
/// Now (`new_rule_holds`) they take A's, and R's rekey is on no member's
/// route, wherever it is and whatever its user answers.
#[test]
fn a_removed_roots_rekey_is_on_no_route() {
    // R = 1, A = 2, B = 3.
    let w = Model::new(3);
    let g = EpochId::genesis();
    let da = w.rekey(2, &[1]);
    let dr = w.rekey(1, &[]);
    let t = w.tree(&[da.clone(), dr.clone()]);
    // R ranks first: seniority alone would take it.
    assert!(seniority(w.chain(1)) < seniority(w.chain(2)));
    assert!(t.barred(&dr.id()) && !t.barred(&da.id()));
    assert_eq!(t.winner(&g).map(Rekey::id), Some(da.id()));
    let answers: [Answers; 2] = [Answers::new(), [(g.id.clone(), dr.id())].into()];
    for m in [2, 3] {
        // In epoch 0, or having taken R's rekey before A's arrived.
        for at in [g.clone(), dr.epoch()] {
            for stay in &answers {
                assert_eq!(choose(&t, &w.ids[&m], w.chain(m), &at, stay).path, vec![g.clone(), da.epoch()], "member {m} at {at:?}");
            }
        }
    }
}

/// A removed device cannot hand the win to a third rekey. A removes
/// X; B, not having heard of it, removes Y from the same epoch; A is senior,
/// so everyone ends on A's rekey. Later X issues from that epoch a rekey
/// removing A. A's and X's now bar each other and nobody bars B's, but it does
/// not win: the epoch is contested. Those on A's branch
/// stay, and one still in epoch 0 asks.
#[test]
fn a_removed_device_cannot_move_members_to_an_older_sibling() {
    // The root = 1, A = 2, B = 3, X = 4, Y = 5.
    let w = Model::new(5);
    let g = EpochId::genesis();
    let (a, b, x) = (w.rekey(2, &[4]), w.rekey(3, &[5]), w.rekey(4, &[2]));
    let before = w.tree(&[a.clone(), b.clone()]);
    assert_eq!(before.winner(&g).map(Rekey::id), Some(a.id()));
    let after = w.tree(&[a.clone(), b.clone(), x.clone()]);
    assert!(after.contested(&g) && !after.barred(&b.id()));
    assert_eq!(after.main_line(), vec![g.clone()]);
    for m in [1, 2, 3] {
        for t in [&before, &after] {
            assert_eq!(decide(t, &w.ids[&m], w.chain(m), &a.epoch(), &Answers::new()), Decision::Stay, "member {m}");
        }
        // Still in epoch 0: nothing moves it until its user answers.
        assert!(matches!(decide(&after, &w.ids[&m], w.chain(m), &g, &Answers::new()), Decision::Contested(_)), "member {m}");
        // The user may still pick B's side, from either place.
        let answer: Answers = [(g.id.clone(), b.id())].into();
        for at in [g.clone(), a.epoch()] {
            assert_eq!(choose(&after, &w.ids[&m], w.chain(m), &at, &answer).path, vec![g.clone(), b.epoch()], "member {m} answers B");
        }
    }
    // Y, removed by B's and not by A's, stays on A's branch too.
    assert_eq!(decide(&after, &w.ids[&5], w.chain(5), &a.epoch(), &Answers::new()), Decision::Stay);
}

/// Nor through the winner's own subtree. A removes Y; B,
/// junior, removes X from the same epoch: an honest concurrent removal, A's
/// wins and B issues its removal again below. X then issues from A's epoch a
/// rekey listing everyone. That makes X an issuer below A's rekey, which B's
/// removed, but A's own issuer nobody removed: A's still wins.
#[test]
fn a_removed_device_cannot_move_members_through_the_winners_subtree() {
    // The root = 1, A = 2, B = 3, X = 4, Y = 5.
    let w = Model::new(5);
    let g = EpochId::genesis();
    let (a, b) = (w.rekey(2, &[5]), w.rekey(3, &[4]));
    let first = w.tree(&[a.clone(), b.clone()]);
    assert!(!first.barred(&a.id()) && !first.barred(&b.id()));
    assert_eq!(first.winner(&g).map(Rekey::id), Some(a.id()));
    // B follows A's, where X is still a member: B's removal is left to do.
    let below_a = first.members_of(&a.epoch(), &[], &BTreeSet::new());
    assert!(matches!(decide(&first, &w.ids[&3], w.chain(3), &b.epoch(), &Answers::new()), Decision::Follow { to, .. } if to == a.epoch()));
    assert_eq!(intent_left(&[w.ids[&4].clone()].into(), &below_a), [w.ids[&4].clone()].into());
    let a2 = w.rekey_from(3, &a.epoch(), &below_a, &[4]);
    let x = w.rekey_from(4, &a.epoch(), &below_a, &[]);
    // X's rekey before or after B's second removal.
    for (docs, at) in [(vec![a.clone(), b.clone(), x.clone()], &a), (vec![a.clone(), b.clone(), a2.clone(), x.clone()], &a2)] {
        let t = w.tree(&docs);
        assert_eq!(t.winner(&g).map(Rekey::id), Some(a.id()));
        if at.id() == a2.id() {
            for m in [1, 2, 3] {
                assert_eq!(decide(&t, &w.ids[&m], w.chain(m), &a2.epoch(), &Answers::new()), Decision::Stay, "member {m}");
            }
        }
    }
}

/// Lean `Dominance.Cex2` on the real `Tree`: capture through a side
/// branch. From epoch 0 A removes Z (`a`) and B removes Y (`b`); A is senior
/// and wins. Below `b`, B removes X (`c1`) while the root, senior, removes Z
/// and lists X (`c2`). Below `a`, A removes X (`ra`). X, still a member of
/// `a`'s epoch, then issues from it (`x`), removing A.
///
/// `x` makes `b` taint `a` one way, since `c1` removed X. The first fix
/// then let `b` win, and its main line went on to `c2`: a key X holds
/// (`first_fix_captures`). Taint bars nothing, so `a` stays (`after`). In
/// `a`'s epoch `ra` and `x` remove each other, so X gets no further than the
/// question.
#[test]
fn a_removed_device_cannot_revive_a_branch_that_keeps_it() {
    // The root = 1, A = 2, B = 3, X = 4, Y = 5, Z = 6.
    let w = Model::new(6);
    let g = EpochId::genesis();
    let (a, b) = (w.rekey(2, &[6]), w.rekey(3, &[5]));
    let t = w.tree(&[a.clone(), b.clone()]);
    let (below_a, below_b) = (t.members_of(&a.epoch(), &[], &BTreeSet::new()), t.members_of(&b.epoch(), &[], &BTreeSet::new()));
    let c1 = w.rekey_from(3, &b.epoch(), &below_b, &[4]);
    let c2 = w.rekey_from(1, &b.epoch(), &below_b, &[6]);
    let ra = w.rekey_from(2, &a.epoch(), &below_a, &[4]);
    let x = w.rekey_from(4, &a.epoch(), &below_a, &[2]);
    let docs = [a.clone(), b.clone(), c1, c2.clone(), ra.clone()];
    let before = w.tree(&docs);
    assert_eq!(before.main_line(), vec![g.clone(), a.epoch(), ra.epoch()]);
    let after = w.tree(&[&docs[..], std::slice::from_ref(&x)].concat());
    // The side branch would hand X a key.
    assert_eq!(after.winner(&b.epoch()).map(Rekey::id), Some(c2.id()));
    assert!(c2.lists(&w.ids[&4]));
    // But `a` still wins, and the main line ends at the contest in its epoch.
    assert!(!after.barred(&a.id()) && !after.barred(&b.id()));
    assert_eq!(after.winner(&g).map(Rekey::id), Some(a.id()));
    assert!(after.contested(&a.epoch()));
    assert_eq!(after.main_line(), vec![g.clone(), a.epoch()]);
    for m in [1, 2, 3] {
        // Following `ra` already: nothing moves it.
        assert_eq!(decide(&after, &w.ids[&m], w.chain(m), &ra.epoch(), &Answers::new()), Decision::Stay, "member {m}");
        // In `a`'s epoch still: asked, not moved.
        assert!(matches!(decide(&after, &w.ids[&m], w.chain(m), &a.epoch(), &Answers::new()), Decision::Contested(_)), "member {m}");
        // From epoch 0 it takes `a`, never `b`.
        assert_eq!(choose(&after, &w.ids[&m], w.chain(m), &g, &Answers::new()).path, vec![g.clone(), a.epoch()], "member {m}");
    }
}

/// One-way removals in a cycle (§13.6, Lean `contested_of_all_barred`): A
/// removes B, B removes C, C removes A, all from epoch 0. Every rekey is barred
/// and none taints back the one barring it, so none is a candidate: contested,
/// whatever the seniority.
#[test]
fn a_cycle_of_removals_is_contested() {
    // The root = 1, A = 2, B = 3, C = 4.
    let w = Model::new(4);
    let g = EpochId::genesis();
    let (a, b, c) = (w.rekey(2, &[3]), w.rekey(3, &[4]), w.rekey(4, &[2]));
    let t = w.tree(&[a.clone(), b.clone(), c.clone()]);
    assert!(t.barred(&a.id()) && t.barred(&b.id()) && t.barred(&c.id()));
    assert!(t.winner(&g).is_none() && t.contested(&g));
    assert_eq!(t.main_line(), vec![g.clone()]);
    // Each issuer stays on its own branch.
    for (m, d) in [(2, &a), (3, &b), (4, &c)] {
        assert_eq!(decide(&t, &w.ids[&m], w.chain(m), &d.epoch(), &Answers::new()), Decision::Stay, "member {m}");
    }
    // The bystander is asked, and all three sides keep it.
    let asked = decide(&t, &w.ids[&1], w.chain(1), &g, &Answers::new());
    assert!(matches!(&asked, Decision::Contested(q) if q.sides.len() == 3 && q.sides.iter().all(|s| s.open)), "{asked:?}");
}

/// A chain of removals (§13.6): A removes B, and B, at the same time, removes
/// C. A's wins and C stays, although both are senior to A here. So it is when
/// C issued too: B's rekey bars C's although it is barred itself.
#[test]
fn a_chain_of_removals_keeps_the_end_of_the_chain() {
    // The root = 1, C = 2, B = 3, A = 4.
    let w = Model::new(4);
    let g = EpochId::genesis();
    let (a, b, c) = (w.rekey(4, &[3]), w.rekey(3, &[2]), w.rekey(2, &[]));
    for docs in [vec![a.clone(), b.clone()], vec![a.clone(), b.clone(), c.clone()]] {
        let t = w.tree(&docs);
        assert!(t.barred(&b.id()) && !t.barred(&a.id()));
        assert_eq!(t.winner(&g).map(Rekey::id), Some(a.id()), "{} rekeys", docs.len());
        assert!(a.lists(&w.ids[&2]));
        // C takes A's from epoch 0, and from its own rekey's epoch; the root
        // also from B's.
        let mut places = vec![(1, g.clone()), (1, b.epoch()), (2, g.clone())];
        places.extend((docs.len() == 3).then(|| (2, c.epoch())));
        for (m, at) in places {
            assert_eq!(choose(&t, &w.ids[&m], w.chain(m), &at, &Answers::new()).path, vec![g.clone(), a.epoch()], "member {m} at {at:?}");
        }
        // B is out, also from its own branch.
        for at in [g.clone(), b.epoch()] {
            assert_eq!(decide(&t, &w.ids[&3], w.chain(3), &at, &Answers::new()), Decision::Removed { by: vec![w.ids[&4].clone()], docs: vec![a.id()], outvoted: false });
        }
    }
}

// ---------------------------------------------------------------- random schedules

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    fn chance(&mut self, p: f64) -> bool {
        ((self.next() >> 11) as f64 / (1u64 << 53) as f64) < p
    }
}

/// The ghost of one write or field pair (Lean `World`): who really made it, and when.
#[derive(Clone, Debug)]
struct Ghost {
    auth: usize,
    time: u64,
}

/// One epoch of the tree (Lean `Doc` with its ghosts).
#[derive(Clone)]
struct Ep {
    parent: Option<usize>,
    n: u32,
    /// The rekey id ("" for epoch 0); its fingerprint labels the epoch.
    id: String,
    removed: BTreeSet<usize>,
    /// Members (holders of its key): the parent's minus the removed.
    members: BTreeSet<usize>,
    cut: VClock,
    /// Ghost base: dots (with the version payload) of the issuer's replica.
    base: BTreeSet<(Dot, String)>,
    /// Field pairs of the base.
    base_pairs: BTreeSet<String>,
    time: u64,
}

struct Dev {
    rep: Replica,
    /// Index into `World::eps`.
    ep: usize,
    hostile: bool,
    nrep: u32,
    /// Replicas left behind, with their epoch.
    old: Vec<(usize, Replica)>,
    name: char,
}

fn rid(name: char, nrep: u32) -> String {
    let mut s = String::new();
    s.push(name);
    s.push((b'a' + (nrep % 26) as u8) as char);
    s.push((b'a' + (nrep / 26 % 26) as u8) as char);
    s
}

/// The pairs a payload carries: `auth:seq|p1,p2,…`.
fn pairs_of(v: &str) -> Vec<&str> {
    v.split_once('|').map(|(_, p)| p.split(',').filter(|s| !s.is_empty()).collect()).unwrap_or_default()
}

struct World {
    rng: Rng,
    devs: Vec<Dev>,
    eps: Vec<Ep>,
    clock: u64,
    /// Ghosts of payloads (`auth:seq`), pairs (`p<seq>`) and tombs (`tomb:<dot>`).
    ghosts: BTreeMap<String, Ghost>,
    seq: u64,
    stats: BTreeMap<&'static str, u64>,
}

impl World {
    fn new(seed: u64) -> World {
        let names = ['a', 'b', 'c', 'd', 'x'];
        let devs = names.iter().map(|&n| Dev { rep: Replica::new("L", rid(n, 0)), ep: 0, hostile: n == 'x', nrep: 0, old: vec![], name: n }).collect();
        let g = Ep { parent: None, n: 0, id: String::new(), removed: BTreeSet::new(), members: (0..names.len()).collect(), cut: VClock::new(), base: BTreeSet::new(), base_pairs: BTreeSet::new(), time: 0 };
        World { rng: Rng(seed), devs, eps: vec![g], clock: 0, ghosts: BTreeMap::new(), seq: 0, stats: BTreeMap::new() }
    }
    fn bump(&mut self, k: &'static str) {
        *self.stats.entry(k).or_default() += 1;
    }
    fn tick(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }
    /// The epochs from epoch 0 to `k`.
    fn path(&self, k: usize) -> Vec<usize> {
        let mut out = vec![k];
        while let Some(p) = self.eps[*out.last().unwrap()].parent {
            out.push(p);
        }
        out.reverse();
        out
    }
    /// `a` is `k` or an epoch on its path (Lean `Under`).
    fn under(&self, a: usize, k: usize) -> bool {
        self.path(k).contains(&a)
    }
    fn fp(&self, k: usize) -> String {
        epoch_fp(&self.eps[k].id)
    }
    /// What `set_epoch` gets for a replica of epoch `k`.
    fn guard_of(&self, k: usize) -> (u32, BTreeMap<u32, String>, BTreeMap<u32, VClock>) {
        let p = self.path(k);
        let fps = p.iter().filter(|&&e| e != 0).map(|&e| (self.eps[e].n, self.fp(e))).collect();
        let cuts = p.iter().skip(1).map(|&e| (self.eps[e].n - 1, self.eps[e].cut.clone())).collect();
        (self.eps[k].n, fps, cuts)
    }
    fn new_id(&mut self, i: usize, k: usize) -> String {
        self.devs[i].nrep += 1;
        epoch_device_id(&rid(self.devs[i].name, self.devs[i].nrep), self.eps[k].n, &self.fp(k))
    }
    /// A payload by `auth`: a new pair of its own plus, sometimes, the pairs
    /// of a version it holds of the same record (a merge: R2 is also about
    /// fields that travel inside someone else's write).
    fn payload(&mut self, auth: usize, rec: &str) -> String {
        self.seq += 1;
        let t = self.tick();
        let head = format!("{auth}:{}", self.seq);
        let mine = format!("p{}", self.seq);
        self.ghosts.insert(head.clone(), Ghost { auth, time: t });
        self.ghosts.insert(mine.clone(), Ghost { auth, time: t });
        let mut ps = vec![mine];
        if self.rng.chance(0.6) {
            let held: Vec<String> = self.devs[auth].rep.record(rec).map(|r| r.vers.iter().flat_map(|v| pairs_of(&v.v).into_iter().map(String::from)).collect()).unwrap_or_default();
            ps.extend(held.into_iter().take(4));
        }
        format!("{head}|{}", ps.join(","))
    }
    /// An honest edit (or the hostile device's ordinary one).
    fn commit(&mut self, i: usize) {
        if self.devs[i].rep.needs_rotation() {
            let k = self.devs[i].ep;
            let id = self.new_id(i, k);
            self.devs[i].rep.rotate(id).unwrap();
        }
        let id = format!("r{}", self.rng.below(6));
        let p = self.payload(i, &id);
        let del = self.rng.chance(0.15) && self.devs[i].rep.record(&id).is_some_and(|r| r.is_live());
        let res = if del { self.devs[i].rep.delete(&id).map(|_| ()) } else { self.devs[i].rep.put(&id, "i", &p, None).map(|_| ()) };
        res.unwrap();
        if del {
            let d = Dot::new(self.devs[i].rep.device(), self.devs[i].rep.counter());
            let t = self.clock;
            self.ghosts.insert(format!("tomb:{d}"), Ghost { auth: i, time: t });
        }
        self.bump("commits");
    }
    /// A label the hostile device may claim: its own, any epoch's of the tree
    /// (it reads every rekey in the old rooms), a number without fingerprint
    /// (the old format), or a made-up fingerprint.
    fn some_label(&mut self, i: usize) -> (u32, String) {
        match self.rng.below(4) {
            0 => {
                let k = self.devs[i].ep;
                (self.eps[k].n, self.fp(k))
            }
            1 => {
                let k = self.rng.below(self.eps.len());
                (self.eps[k].n, self.fp(k))
            }
            2 => (1 + self.rng.below(2) as u32, String::new()),
            _ => (1 + self.rng.below(2) as u32, "zzzzzzzzzzzzzzzz".into()),
        }
    }
    /// The hostile device: a version under a member's dot (maybe one a cut
    /// covers) or its own, with a forged label; or a delete under an id with
    /// a forged label (`Cex.screened_base`, `Cex.forged_tag`, and G4's
    /// sibling labels). It bypasses its own guard (`replaying`).
    fn hostile(&mut self, i: usize) {
        let others: Vec<String> = self.devs[i].rep.vector().iter().map(|(k, _)| k.clone()).filter(|k| !k.starts_with('x')).collect();
        if others.is_empty() {
            return self.commit(i);
        }
        let id = format!("r{}", self.rng.below(6));
        let (e, ef) = self.some_label(i);
        if self.rng.chance(0.4) {
            // A delete under a forged label (its tomb must never reach a
            // branch that removed the device, nor a sibling's replica).
            let rec = self.devs[i].rep.record(&id).cloned();
            let Some(r) = rec.filter(|r| r.is_live()) else { return };
            self.devs[i].nrep += 1;
            let dev = epoch_device_id(&rid('x', self.devs[i].nrep), e, &ef);
            let dot = Dot::new(dev.clone(), 1);
            let mut vs = self.devs[i].rep.vector().clone();
            vs.raise(&dev, 1);
            let d = Delta { for_v: self.devs[i].rep.vector().clone(), vs, records: vec![Record { id: id.clone(), kind: "i".into(), vers: vec![], tombs: vec![dot.clone()] }] };
            let t = self.tick();
            if self.devs[i].rep.replaying(|r| r.apply_delta(&d)).is_ok() {
                let _ = r;
                self.ghosts.insert(format!("tomb:{dot}"), Ghost { auth: i, time: t });
                self.bump("hostile_deletes");
            }
            return;
        }
        let p = self.payload(i, &id);
        let rep = &mut self.devs[i].rep;
        let dot = if self.rng.chance(0.6) {
            let o = others[self.rng.below(others.len())].clone();
            let n = rep.vector().get(&o) + 1 + self.rng.below(2) as u64;
            Dot::new(o, n)
        } else {
            Dot::new(rep.device(), rep.vector().get(rep.device()) + 1)
        };
        let r = rep.record(&id).cloned().unwrap_or(Record { id: id.clone(), kind: "i".into(), ..Default::default() });
        let mut vers = r.vers.clone();
        vers.push(Version { dot: dot.clone(), v: p.clone(), k: None, e, ef });
        let mut vs = rep.vector().clone();
        vs.raise(&dot.dev, dot.n);
        let d = Delta { for_v: rep.vector().clone(), vs, records: vec![Record { id, kind: "i".into(), vers, tombs: r.tombs.clone() }] };
        if rep.replaying(|r| r.apply_delta(&d)).is_ok() {
            self.bump("forged");
        }
    }
    /// The issuer must hold the base of its epoch (the model's "settled").
    fn settled(&self, i: usize) -> bool {
        let k = self.devs[i].ep;
        k == 0 || self.devs[i].rep.vector().dominates(&self.eps[k].cut)
    }
    /// A rekey from `i`'s epoch: the first from epoch 0 removes the hostile
    /// device; later ones remove it with probability ½ if it is a member,
    /// else nobody (sibling branches that keep it).
    fn issue(&mut self, i: usize) {
        let p = self.devs[i].ep;
        if !self.settled(i) || self.eps.len() >= 7 || self.eps[p].n >= 3 {
            return;
        }
        let x = self.devs.iter().position(|d| d.hostile).unwrap();
        let first = !self.eps.iter().any(|e| e.parent == Some(0));
        let removed: BTreeSet<usize> = if self.eps[p].members.contains(&x) && (first && p == 0 || self.rng.chance(0.5)) { [x].into() } else { BTreeSet::new() };
        let cut = self.devs[i].rep.vector().clone();
        let base: BTreeSet<(Dot, String)> = self.devs[i].rep.records().flat_map(|r| r.vers.iter().map(|v| (v.dot.clone(), v.v.clone())).collect::<Vec<_>>()).collect();
        let base_pairs = base.iter().flat_map(|(_, v)| pairs_of(v).into_iter().map(String::from)).collect();
        let time = self.tick();
        let k = self.eps.len();
        let members = self.eps[p].members.difference(&removed).cloned().collect();
        self.eps.push(Ep { parent: Some(p), n: self.eps[p].n + 1, id: format!("e{k}"), removed: removed.clone(), members, cut, base, base_pairs, time });
        if !removed.is_empty() {
            self.bump("rekeys_removing");
        }
        let (n, fps, cuts) = self.guard_of(k);
        self.devs[i].ep = k;
        self.devs[i].rep.set_epoch(n, fps, cuts);
        let id = self.new_id(i, k);
        self.devs[i].rep.rotate(id).unwrap();
        self.bump("rekeys");
    }
    /// Follow into another epoch `i` is a member of, not on its path behind
    /// it: below it (a follow), or on another branch (a move, §13.6). The
    /// replica starts afresh; the old one is kept aside.
    fn follow(&mut self, i: usize) {
        let cur = self.devs[i].ep;
        let to: Vec<usize> = (0..self.eps.len()).filter(|&k| k != cur && self.eps[k].members.contains(&i) && !self.under(k, cur)).collect();
        if to.is_empty() {
            return;
        }
        let k = to[self.rng.below(to.len())];
        if !self.under(cur, k) {
            self.bump("branch_moves");
        }
        let (n, fps, cuts) = self.guard_of(k);
        let id = self.new_id(i, k);
        let mut fresh = Replica::new("L", id);
        fresh.set_epoch(n, fps, cuts);
        let d = &mut self.devs[i];
        let old = std::mem::replace(&mut d.rep, fresh);
        d.old.push((cur, old));
        d.ep = k;
        self.bump("follows");
    }
    /// A sync in room `ep(a)` (both in that epoch).
    fn sync(&mut self, a: usize, b: usize) {
        if a == b || self.devs[a].ep != self.devs[b].ep {
            return;
        }
        let (src, dst) = if a < b {
            let (l, r) = self.devs.split_at_mut(b);
            (&r[0].rep, &mut l[a].rep)
        } else {
            let (l, r) = self.devs.split_at_mut(a);
            (&l[b].rep, &mut r[0].rep)
        };
        match sync(src, dst) {
            Ok(()) => self.bump("syncs"),
            Err(Error::Screened(_)) if self.devs[b].hostile => self.bump("screened_hostile"),
            Err(Error::Screened(_)) => self.bump("screened"),
            Err(Error::Collision(_)) => self.bump("collisions"),
            Err(e) => panic!("sync {b}->{a}: {e:?}"),
        }
    }
    /// A member forwards a replica it left behind — any of them, from its own
    /// path or from a branch it moved away from — into its own room, or hands
    /// it to an honest device that is in that replica's epoch while the sender
    /// is elsewhere (a replica kept frozen, §13.4; `Step.forward` relates the
    /// two devices' epochs in no way).
    fn forward(&mut self, a: usize) {
        if self.devs[a].old.is_empty() || self.devs[a].hostile {
            return;
        }
        let k = self.rng.below(self.devs[a].old.len());
        let (from_ep, src) = self.devs[a].old[k].clone();
        let there: Vec<usize> = (0..self.devs.len()).filter(|&j| j != a && !self.devs[j].hostile && self.devs[j].ep == from_ep).collect();
        let b = match self.rng.chance(0.5) && !there.is_empty() {
            true => there[self.rng.below(there.len())],
            false => a,
        };
        // Handed out of another epoch to a device in the replica's own.
        let handed = b != a && self.devs[a].ep != from_ep;
        let based = from_ep == 0 || src.vector().dominates(&self.eps[from_ep].cut);
        let sibling = !self.under(from_ep, self.devs[b].ep);
        let whole = self.rng.chance(0.5);
        let res = if whole {
            sync(&src, &mut self.devs[b].rep)
        } else {
            // Part of it: one record the receiver lacks a dot of (the model's `S ⊆ old`).
            let to = &self.devs[b].rep;
            let recs: Vec<Record> = src.records().filter(|r| r.vers.iter().map(|v| &v.dot).chain(r.tombs.iter()).any(|d| !to.vector().covers(d))).cloned().collect();
            if recs.is_empty() {
                return;
            }
            let r = recs[self.rng.below(recs.len())].clone();
            let mut vs = to.vector().clone();
            for d in r.vers.iter().map(|v| &v.dot).chain(r.tombs.iter()) {
                vs.raise(&d.dev, d.n.max(vs.get(&d.dev)));
            }
            let d = Delta { for_v: to.vector().clone(), vs, records: vec![r] };
            let to = &mut self.devs[b].rep;
            to.screen_sender(src.device(), &d.vs, &d.records, None).and_then(|_| to.apply_delta(&d).map(|_| ()))
        };
        if handed && based && whole {
            // It holds its base, so who is there refuses nothing of it (part
            // of it does not say that it holds the base: G3 may refuse that).
            match res {
                Ok(()) => self.bump("handed"),
                Err(Error::Screened(_)) => self.bump("handed_screened"),
                _ => {}
            }
        }
        match (res, sibling) {
            (Ok(()), false) => self.bump("forwards"),
            (Ok(()), true) => self.bump("forwards_sibling"),
            (Err(Error::Screened(_)), false) => self.bump("forwards_screened"),
            (Err(Error::Screened(_)), true) => self.bump("forwards_sibling_screened"),
            (Err(Error::Collision(_)), _) => self.bump("collisions"),
            (Err(e), _) => panic!("forward {a} into {b}: {e:?}"),
        }
    }

    /// The Lean invariants, at every step.
    fn check(&self, seed: u64, step: u64) {
        for (i, d) in self.devs.iter().enumerate() {
            if d.hostile {
                continue;
            }
            let path = self.path(d.ep);
            let labels: BTreeSet<(u32, String)> = path.iter().map(|&k| (self.eps[k].n, self.fp(k))).collect();
            let cur = (self.eps[d.ep].n, self.fp(d.ep));
            for r in d.rep.records() {
                for v in &r.vers {
                    // ILab (Amb.lab_ok by epoch), and HAdm: everything held passes its own guard.
                    assert!(labels.contains(&(v.e, v.ef.clone())), "seed {seed} step {step}: dev {i} holds label ({}, {}) off its path", v.e, v.ef);
                    assert!(d.rep.admissible(v), "seed {seed} step {step}: dev {i} holds an inadmissible version {}", v.dot);
                    // G3 closed: a closed-epoch version here came with the base,
                    // so no forged dot under the cut stands for the real write.
                    if (v.e, v.ef.clone()) != cur {
                        assert!(self.eps[d.ep].base.contains(&(v.dot.clone(), v.v.clone())), "seed {seed} step {step}: dev {i} (epoch {}) holds closed-epoch version {} ({}) that is not its base's", d.ep, v.dot, v.v);
                    }
                }
                for t in &r.tombs {
                    assert!(d.rep.admissible_tomb(t), "seed {seed} step {step}: dev {i} holds an inadmissible tomb {t}");
                    let (e, ef) = id_label(&t.dev);
                    assert!(labels.contains(&(e, ef.to_string())), "seed {seed} step {step}: dev {i} holds tomb {t} labelled off its path");
                }
            }
            // Inv2.good / r2_guard, for every rekey that removed someone, in
            // its subtree: the removed device's versions are base versions or
            // older than the rekey with dots under its cut; its tombs likewise;
            // its field pairs, wherever they travel, base pairs or older.
            for (k, e1) in self.eps.iter().enumerate() {
                if e1.removed.is_empty() || !self.under(k, d.ep) {
                    continue;
                }
                for r in d.rep.records() {
                    for v in &r.vers {
                        if let Some(g) = self.ghosts.get(v.v.split('|').next().unwrap_or("")) {
                            if e1.removed.contains(&g.auth) {
                                let in_base = e1.base.contains(&(v.dot.clone(), v.v.clone()));
                                let pre = g.time < e1.time && e1.cut.covers(&v.dot);
                                assert!(in_base || pre, "seed {seed} step {step}: dev {i} (epoch {}) holds {} by the removed device, made at {} after rekey {k} at {}", d.ep, v.dot, g.time, e1.time);
                            }
                        }
                        for p in pairs_of(&v.v) {
                            let Some(g) = self.ghosts.get(p) else { continue };
                            if e1.removed.contains(&g.auth) {
                                assert!(e1.base_pairs.contains(p) || g.time < e1.time, "seed {seed} step {step}: dev {i} (epoch {}) holds the removed device's field {p} (made at {}) in {}, after rekey {k} at {}", d.ep, g.time, v.dot, e1.time);
                            }
                        }
                    }
                    for t in &r.tombs {
                        let Some(g) = self.ghosts.get(&format!("tomb:{t}")) else { continue };
                        if e1.removed.contains(&g.auth) {
                            assert!(g.time < e1.time && e1.cut.covers(t), "seed {seed} step {step}: dev {i} holds tomb {t} the removed device wrote after rekey {k}");
                        }
                    }
                }
            }
        }
    }
}

fn env(name: &str, d: u64) -> u64 {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(d)
}

#[test]
fn epoch_model_random() {
    let seeds = env("MEMBER_MODEL_SEEDS", 200);
    let steps = env("MEMBER_MODEL_STEPS", 400);
    let mut total: BTreeMap<&'static str, u64> = BTreeMap::new();
    for seed in 0..seeds {
        let mut w = World::new(seed);
        for step in 0..steps {
            let n = w.devs.len();
            let i = w.rng.below(n);
            match w.rng.below(100) {
                0..=29 => {
                    if w.devs[i].hostile && w.rng.chance(0.6) {
                        w.hostile(i);
                    } else {
                        w.commit(i);
                    }
                }
                30..=67 => {
                    let j = w.rng.below(n);
                    w.sync(i, j);
                }
                68..=73 => {
                    if !w.devs[i].hostile {
                        w.issue(i);
                    }
                }
                74..=87 => {
                    // The hostile device follows too where it is listed
                    // (sibling branches that keep it).
                    w.follow(i);
                }
                _ => {
                    // Forwarding, before and after the base is in, from any
                    // branch (G3: before, the source check refuses closed-epoch
                    // writes; after, the join adds no dot the cut covers; G4:
                    // a sibling's labels are on no path of the receiver).
                    if !w.devs[i].hostile {
                        w.forward(i);
                    }
                }
            }
            w.check(seed, step);
        }
        for (k, v) in w.stats {
            *total.entry(k).or_default() += v;
        }
    }
    eprintln!("member_model: {total:?}");
    // From epoch 0 on (G1 fixed): Screened only ever refuses the hostile device.
    assert_eq!(total.get("screened"), None, "honest members of one epoch screened each other (never_screened)");
    assert_eq!(total.get("handed_screened"), None, "a device refused a base-holding replica of its own epoch handed from another");
    for k in ["rekeys", "rekeys_removing", "follows", "branch_moves", "forged", "forwards", "forwards_screened", "forwards_sibling_screened", "syncs", "hostile_deletes", "screened_hostile", "handed"] {
        assert!(total.get(k).copied().unwrap_or(0) > 0, "{k} not exercised");
    }
}
