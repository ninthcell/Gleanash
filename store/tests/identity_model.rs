//! The real `Store` against the Lean models of device identity and local
//! durability (verify/SyncModel/Identity.lean, Durable.lean).
//!
//! Random schedules of the model's events, on real library folders and real
//! device markers: local commits, flushes, hellos and deltas / full
//! reconciles shown to peers, deltas and full reconciles received from
//! peers (so a peer can show a store more of its own id than it wrote),
//! rotations, compactions, power cuts at any byte of the journal at or after
//! the fsynced length, clean closes, reopenings, folders put down while they
//! stay open (`Store::rest`: to the model a close, and the next change an
//! open), saved copies of folders,
//! copies restored in place, and copies placed at another path or on another
//! computer (another app-data folder). The disk is modelled by file contents
//! (`sync: false`): "fsynced" is the journal length when the last flush,
//! rotation, open or compaction returned.
//!
//! Checked at every step:
//! - **U1**: every write shown to a peer (versions and tombs of deltas and
//!   fetches) is recorded under its dot; one dot never shows two different
//!   writes, and no peer ever sees `Collision`.
//! - **U2 / U6**: after a power cut and reopening, the folder continues under
//!   a new id (only a clean close, or a rest with no change after it, keeps
//!   it: `cleanRule`, VERIFY_FINDINGS A9)
//!   and its vector covers every own dot it showed under the old one (hello
//!   vector, deltas).
//! - **D1 / D2 / D5 / D7**: after a power cut at byte `c` (the rest cut off,
//!   or garbled with whole units after the damage), the reopened store is
//!   exactly the state after the last journal unit that ends at or before
//!   `c` (vector, checksum and horizon), whatever compaction did before.
//!
//! `Identity.lean` proves (`copy_elsewhere_breaks_u1`, `restore_breaks_u1`)
//! that a copy of a folder whose journal has an unfsynced tail breaks U1 with
//! the old marker rule, and (`u1_clean`) that the corrected rule the store
//! now follows never does. By default copies are taken of closed folders;
//! `IDENTITY_UNCLEAN=1` copies open folders at any moment too, and U1 must
//! still hold. The two tests at the end replay the two old executions on the
//! real store and show there is no collision any more.
//!
//! `IDENTITY_SEEDS` (default 40) and `IDENTITY_STEPS` (default 200).

use gleanash_store::core::{Delta, Dot, Error as CoreError, Op, Record, Replica, VClock};
use gleanash_store::{Error, KeyBundle, Options, Store, ITEM};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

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
    fn chance(&mut self, pct: u64) -> bool {
        self.next() % 100 < pct
    }
}

fn env(name: &str, default: u64) -> u64 {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

fn opts() -> Options {
    Options { background: false, sync: false, ..Options::default() }
}

fn keys() -> KeyBundle {
    KeyBundle { e: 0, eid: String::new(), salt: "c2FsdA==".into(), iter: 1, wrapped_dk: "d3JhcHBlZA==".into(), ..Default::default() }
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let p = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &p);
        } else {
            std::fs::copy(e.path(), p).unwrap();
        }
    }
}

fn jlen(dir: &Path) -> u64 {
    std::fs::metadata(dir.join("journal.jsonl")).map(|m| m.len()).unwrap_or(0)
}

type State3 = (VClock, String, VClock);

fn state(s: &Store) -> State3 {
    s.with(|r| (r.vector().clone(), r.digest(), r.horizon().clone()))
}

/// One library folder at one path, with the test's view of its disk.
struct Slot {
    dir: PathBuf,
    app: PathBuf,
    store: Option<Store>,
    /// Journal bytes known fsynced.
    dur: u64,
    /// (journal length, state) after each change since the last open / compaction.
    hist: Vec<(u64, State3)>,
    /// (device, counter): own dots shown by this folder under its current id.
    shown: (String, u64),
    /// A copy was restored here since the last open: a rotation is allowed.
    restored: bool,
}

impl Slot {
    fn s(&self) -> &Store {
        self.store.as_ref().unwrap()
    }
    fn note(&mut self) {
        let len = jlen(&self.dir);
        let st = state(self.s());
        if self.hist.last().map(|h| h.0) != Some(len) {
            self.hist.push((len, st));
        } else {
            self.hist.last_mut().unwrap().1 = st;
        }
    }
    /// Everything written so far is fsynced (a flush, rotation, open or compaction returned).
    fn synced(&mut self) {
        self.dur = jlen(&self.dir);
        self.note();
    }
    fn opened(&mut self) {
        self.hist.clear();
        self.synced();
        self.restored = false;
        let s = self.s();
        let dev = s.device();
        if dev != self.shown.0 {
            self.shown = (dev, 0);
        }
    }
}

#[derive(Default)]
struct Stats {
    commits: usize,
    shown: usize,
    received: usize,
    fulls: usize,
    rotations: usize,
    cuts: usize,
    torn: usize,
    garbled: usize,
    copies: usize,
    restores: usize,
    places: usize,
    compactions: usize,
    rests: usize,
    kept: usize,
}

struct World {
    base: PathBuf,
    apps: Vec<PathBuf>,
    slots: Vec<Slot>,
    peers: Vec<Replica>,
    /// Saved copies and the slot each was taken from.
    backups: Vec<(PathBuf, usize)>,
    /// U1: what each shown dot wrote.
    shown: BTreeMap<Dot, String>,
    unclean: bool,
    n: usize,
    st: Stats,
}

/// A U1 break: (dot, one write, the other).
type Break = (Dot, String, String);

impl World {
    fn fresh(&mut self, what: &str) -> PathBuf {
        self.n += 1;
        self.base.join(format!("{what}{}", self.n))
    }

    /// Record the writes a delta or fetch shows; a dot that already showed
    /// another write breaks U1.
    fn show(&mut self, recs: &[Record]) -> Result<(), Break> {
        for r in recs {
            for v in &r.vers {
                self.record(&v.dot, format!("put {} {}", r.id, v.v))?;
            }
            for t in &r.tombs {
                self.record(t, format!("delete {}", r.id))?;
            }
        }
        Ok(())
    }
    fn record(&mut self, d: &Dot, w: String) -> Result<(), Break> {
        match self.shown.get(d) {
            Some(old) if *old != w => Err((d.clone(), old.clone(), w)),
            Some(_) => Ok(()),
            None => {
                self.shown.insert(d.clone(), w);
                self.st.shown += 1;
                Ok(())
            }
        }
    }

    fn open_slots(&self) -> Vec<usize> {
        (0..self.slots.len()).filter(|&i| self.slots[i].store.is_some()).collect()
    }
    fn closed_slots(&self) -> Vec<usize> {
        (0..self.slots.len()).filter(|&i| self.slots[i].store.is_none()).collect()
    }

    fn open(&mut self, i: usize, at: &str) {
        let sl = &mut self.slots[i];
        let s = Store::open(&sl.dir, &sl.app, opts()).unwrap_or_else(|e| panic!("{at}: open failed: {e}"));
        sl.store = Some(s);
        sl.opened();
    }

    /// The store shows itself to peer `p`: hello, then a delta for the
    /// peer's vector (or a full reconcile the peer pulls).
    fn expose(&mut self, i: usize, p: usize, full: bool, at: &str) -> Result<(), Break> {
        let hello = self.slots[i].s().hello();
        let dev = self.slots[i].s().device();
        // `delta_for` / `listing` / `fetch` flush first only if own dots are not durable yet.
        let flushes = !self.slots[i].s().with(|r| r.exposable());
        if full {
            let l = match self.slots[i].s().listing() {
                Ok(l) => l,
                Err(e) => panic!("{at}: listing {e}"),
            };
            let f = self.slots[i].s().fetch(&self.peers[p].full_wants(&l)).unwrap();
            if flushes {
                self.slots[i].synced();
            }
            self.show(&f)?;
            match self.peers[p].apply_full(&l, &f) {
                Ok(_) => {}
                Err(CoreError::Collision(d)) => return Err((d, "peer".into(), "collision on full".into())),
                Err(e) => panic!("{at}: peer apply_full {e}"),
            }
        } else {
            let d = match self.slots[i].s().delta_for(self.peers[p].vector()) {
                Ok(d) => d,
                Err(Error::Core(CoreError::NeedFull)) => {
                    if flushes {
                        self.slots[i].synced();
                    }
                    return self.expose(i, p, true, at);
                }
                Err(e) => panic!("{at}: delta_for {e}"),
            };
            if flushes {
                self.slots[i].synced();
            }
            self.show(&d.records)?;
            match self.peers[p].apply_delta(&d) {
                Ok(_) => {}
                Err(CoreError::Collision(d)) => return Err((d, "peer".into(), "collision on delta".into())),
                Err(CoreError::Gap) | Err(CoreError::NeedFull) => {}
                Err(e) => panic!("{at}: peer apply_delta {e}"),
            }
        }
        // What this folder has shown of its own id (hello and the delta both
        // advertise only the durable prefix).
        let now = self.slots[i].s().hello().v.get(&dev).max(hello.v.get(&dev));
        let sl = &mut self.slots[i];
        if sl.shown.0 == dev {
            sl.shown.1 = sl.shown.1.max(now);
        }
        Ok(())
    }

    /// Peer `p` sends the store what it lacks.
    fn receive(&mut self, i: usize, p: usize, at: &str) -> Result<(), Break> {
        let v = self.slots[i].s().with(|r| r.vector().clone());
        let res = match self.peers[p].delta_for(&v) {
            Ok(d) => self.slots[i].s().apply_delta(&d),
            Err(CoreError::NeedFull) => {
                self.st.fulls += 1;
                let l = self.peers[p].listing().unwrap();
                let wants = self.slots[i].s().full_wants(&l);
                let f = self.peers[p].fetch(&wants).unwrap();
                self.slots[i].s().apply_full(&l, &f)
            }
            Err(e) => panic!("{at}: peer delta_for {e}"),
        };
        match res {
            Ok(ap) => {
                self.st.received += 1;
                if ap.rotate {
                    self.st.rotations += 1;
                    self.slots[i].synced();
                    let dev = self.slots[i].s().device();
                    self.slots[i].shown = (dev, 0);
                } else {
                    self.slots[i].note();
                }
                Ok(())
            }
            Err(Error::Core(CoreError::Collision(d))) => Err((d, "store".into(), "collision on receive".into())),
            Err(e) => panic!("{at}: apply {e}"),
        }
    }

    /// Power cut (or kill) and restart: the journal keeps any prefix that
    /// holds the fsynced bytes. Checks D1 and U2 / U6.
    fn cut(&mut self, i: usize, rng: &mut Rng, at: &str) {
        let sl = &mut self.slots[i];
        let before_dev = sl.s().device();
        let resting = sl.s().is_resting();
        sl.store.take().unwrap().crash();
        let len = jlen(&sl.dir);
        assert!(sl.dur <= len, "{at}: fsynced length beyond the file");
        if resting {
            assert_eq!(sl.dur, len, "{at}: marked clean with an unfsynced tail");
        }
        let c = sl.dur + (rng.next() % (len - sl.dur + 1));
        if c < len {
            self.st.torn += 1;
            let jp = sl.dir.join("journal.jsonl");
            if rng.chance(40) {
                // Garbled, not torn (D7): zeros from `c`, whole units after them.
                let mut j = std::fs::read(&jp).unwrap();
                let end = (c + 1 + rng.next() % (len - c)) as usize;
                for x in &mut j[c as usize..end.min(len as usize)] {
                    *x = 0;
                }
                std::fs::write(&jp, j).unwrap();
                self.st.garbled += 1;
            } else {
                let f = std::fs::OpenOptions::new().write(true).open(&jp).unwrap();
                f.set_len(c).unwrap();
            }
        }
        let want = sl.hist.iter().rev().find(|h| h.0 <= c).map(|h| h.1.clone()).unwrap_or_else(|| panic!("{at}: no state at or before byte {c}"));
        let s = Store::open(&sl.dir, &sl.app, opts()).unwrap_or_else(|e| panic!("{at}: open after a cut at {c} of {len}: {e}"));
        // D1 / D2 / D5: exactly the state after the last whole unit.
        assert_eq!(state(&s), want, "{at}: cut at byte {c} of {len} (fsynced {}): not the state after the last whole unit", sl.dur);
        // A9: not closed cleanly, so a new id (put down with nothing changed
        // since: closed cleanly, the id stays); U2 / U6: every own dot shown
        // under the old id is still there.
        if resting {
            assert_eq!(s.rotated_on_open(), None, "{at}: a new id although it had been put down");
            self.st.kept += 1;
        } else {
            assert_eq!(s.rotated_on_open(), Some(before_dev.as_str()), "{at}: kept the id after a power cut");
        }
        if sl.shown.0 == before_dev {
            assert!(s.with(|r| r.vector().get(&before_dev)) >= sl.shown.1, "{at}: lost own dot {} that was shown", sl.shown.1);
        }
        sl.store = Some(s);
        sl.opened();
        self.st.cuts += 1;
    }
}

fn put(id: String, v: String) -> Op {
    Op::Put { id, kind: ITEM.into(), v, k: None }
}

/// One random run; `Err` is a U1 break (only expected with `unclean`).
fn run(seed: u64, steps: usize, unclean: bool, st: &mut Stats) -> Result<(), (String, Break)> {
    let mut rng = Rng(seed.wrapping_mul(0x2545_f491_4f6c_dd1d) ^ 0x1234);
    let base = std::env::temp_dir().join(format!("gleanash-idmodel-{}-{seed}-{}", std::process::id(), gleanash_store::new_id()));
    let apps = vec![base.join("app0"), base.join("app1")];
    let mut w = World { base: base.clone(), apps, slots: vec![], peers: vec![], backups: vec![], shown: BTreeMap::new(), unclean, n: 0, st: Stats::default() };
    // One library, created on computer 0.
    let dir = w.fresh("lib");
    let s = Store::create(&dir, &w.apps[0], "lib1", &keys(), opts()).unwrap();
    s.with(|_| ());
    let mut slot = Slot { dir, app: w.apps[0].clone(), store: Some(s), dur: 0, hist: vec![], shown: (String::new(), 0), restored: false };
    slot.opened();
    w.slots.push(slot);
    for p in 0..2 {
        let mut r = Replica::new("lib1", format!("peer{p}"));
        r.set_tomb_cap(3 + p);
        w.peers.push(r);
    }
    let ids: Vec<String> = (0..6).map(|k| format!("rec{k}")).collect();
    let mut result = Ok(());
    for step in 0..steps {
        let at = format!("seed {seed} step {step}");
        let open = w.open_slots();
        let closed = w.closed_slots();
        let roll = rng.below(100);
        let r: Result<(), Break> = (|| {
            if roll < 28 && !open.is_empty() {
                let i = open[rng.below(open.len())];
                let id = ids[rng.below(ids.len())].clone();
                let op = if rng.chance(15) { Op::Delete { id } } else { put(id, format!("s{seed}x{step}")) };
                w.slots[i].s().commit(&[op]).unwrap();
                w.slots[i].note();
                w.st.commits += 1;
            } else if roll < 36 && !open.is_empty() {
                let i = open[rng.below(open.len())];
                if rng.chance(50) {
                    w.slots[i].s().rest().unwrap();
                    assert!(w.slots[i].s().is_resting());
                    w.st.rests += 1;
                } else {
                    w.slots[i].s().flush_now().unwrap();
                }
                w.slots[i].synced();
            } else if roll < 52 && !open.is_empty() {
                let i = open[rng.below(open.len())];
                if rng.chance(30) {
                    // A hello alone: the vector with own dots up to the durable mark.
                    let sl = &mut w.slots[i];
                    let dev = sl.s().device();
                    let n = sl.s().hello().v.get(&dev);
                    if sl.shown.0 == dev {
                        sl.shown.1 = sl.shown.1.max(n);
                    }
                } else {
                    let p = rng.below(w.peers.len());
                    let full = rng.chance(20);
                    w.expose(i, p, full, &at)?;
                }
            } else if roll < 62 && !open.is_empty() {
                let i = open[rng.below(open.len())];
                let p = rng.below(w.peers.len());
                w.receive(i, p, &at)?;
            } else if roll < 68 {
                let p = rng.below(w.peers.len());
                let id = ids[rng.below(ids.len())].clone();
                if rng.chance(20) {
                    let _ = w.peers[p].delete(&id);
                } else {
                    w.peers[p].put(&id, ITEM, &format!("p{p}s{seed}x{step}"), None).unwrap();
                }
                // Peers also talk to each other.
                if rng.chance(30) {
                    let q = 1 - p;
                    let v = w.peers[q].vector().clone();
                    match w.peers[p].delta_for(&v) {
                        Ok(d) => {
                            let d: Delta = d;
                            match w.peers[q].apply_delta(&d) {
                                Err(CoreError::Collision(d)) => return Err((d, "peer".into(), "collision between peers".into())),
                                _ => {}
                            }
                        }
                        Err(_) => {}
                    }
                }
            } else if roll < 72 && !open.is_empty() {
                let i = open[rng.below(open.len())];
                w.slots[i].s().rotate().unwrap();
                w.slots[i].synced();
                let dev = w.slots[i].s().device();
                w.slots[i].shown = (dev, 0);
                w.st.rotations += 1;
            } else if roll < 75 && !open.is_empty() {
                let i = open[rng.below(open.len())];
                w.slots[i].s().compact().unwrap();
                let sl = &mut w.slots[i];
                sl.hist.clear();
                sl.synced();
                w.st.compactions += 1;
            } else if roll < 83 && !open.is_empty() {
                let i = open[rng.below(open.len())];
                w.cut(i, &mut rng, &at);
            } else if roll < 87 && !open.is_empty() {
                // Clean close.
                let i = open[rng.below(open.len())];
                w.slots[i].store.take().unwrap().close().unwrap();
            } else if roll < 91 && !closed.is_empty() {
                let i = closed[rng.below(closed.len())];
                let restored = w.slots[i].restored;
                let before = w.slots[i].shown.clone();
                w.open(i, &at);
                if !restored {
                    // Reopening after a clean close keeps the id.
                    assert_eq!(w.slots[i].s().rotated_on_open(), None, "{at}: a clean restart rotated");
                    assert_eq!(w.slots[i].s().device(), before.0, "{at}: a clean restart changed the id");
                }
            } else if roll < 96 {
                // A saved copy: of a closed folder, or (unclean) of any as it reads now.
                let cands: Vec<usize> = if w.unclean { (0..w.slots.len()).collect() } else { w.closed_slots() };
                if !cands.is_empty() {
                    let i = cands[rng.below(cands.len())];
                    let to = w.fresh("bak");
                    copy_dir(&w.slots[i].dir, &to);
                    w.backups.push((to, i));
                    w.st.copies += 1;
                }
            } else if roll < 98 && !open.is_empty() {
                // The rollback the marker exists for, as one run of events: a clean copy,
                // more commits shown, a clean close, the copy restored in place, reopened.
                let i = open[rng.below(open.len())];
                w.slots[i].store.take().unwrap().close().unwrap();
                let to = w.fresh("bak");
                copy_dir(&w.slots[i].dir, &to);
                w.backups.push((to.clone(), i));
                w.st.copies += 1;
                w.open(i, &at);
                w.slots[i].s().commit(&[put(ids[rng.below(ids.len())].clone(), format!("s{seed}x{step}r"))]).unwrap();
                w.slots[i].note();
                w.expose(i, 0, false, &at)?;
                w.slots[i].store.take().unwrap().close().unwrap();
                let sl = &mut w.slots[i];
                std::fs::remove_dir_all(&sl.dir).unwrap();
                copy_dir(&to, &sl.dir);
                sl.restored = true;
                w.st.restores += 1;
                w.open(i, &at);
                w.slots[i].s().commit(&[put(ids[rng.below(ids.len())].clone(), format!("s{seed}x{step}q"))]).unwrap();
                w.slots[i].note();
                w.expose(i, 1, false, &at)?;
                w.expose(i, 0, false, &at)?;
            } else if roll < 99 && !w.backups.is_empty() && !closed.is_empty() {
                // Restore a copy in place.
                let i = closed[rng.below(closed.len())];
                // Mostly an older copy of this very folder (the restore the marker must catch).
                let own: Vec<PathBuf> = w.backups.iter().filter(|b| b.1 == i).map(|b| b.0.clone()).collect();
                let b = if !own.is_empty() && rng.chance(75) { own[rng.below(own.len())].clone() } else { w.backups[rng.below(w.backups.len())].0.clone() };
                let sl = &mut w.slots[i];
                std::fs::remove_dir_all(&sl.dir).unwrap();
                copy_dir(&b, &sl.dir);
                sl.restored = true;
                sl.dur = 0;
                w.st.restores += 1;
            } else if !w.backups.is_empty() && w.slots.len() < 5 {
                // Place a copy at a new path, on this computer or another.
                let b = w.backups[rng.below(w.backups.len())].0.clone();
                let dir = w.fresh("lib");
                copy_dir(&b, &dir);
                let app = w.apps[rng.below(2)].clone();
                w.slots.push(Slot { dir, app, store: None, dur: 0, hist: vec![], shown: (String::new(), 0), restored: true });
                let i = w.slots.len() - 1;
                w.open(i, &at);
                assert!(w.slots[i].s().rotated_on_open().is_some(), "{at}: a copy at another path kept the id");
                w.st.places += 1;
            }
            Ok(())
        })();
        if let Err(b) = r {
            result = Err((at, b));
            break;
        }
    }
    for sl in &mut w.slots {
        if let Some(s) = sl.store.take() {
            s.crash();
        }
    }
    let s2 = std::mem::take(&mut w.st);
    st.commits += s2.commits;
    st.shown += s2.shown;
    st.received += s2.received;
    st.fulls += s2.fulls;
    st.rotations += s2.rotations;
    st.cuts += s2.cuts;
    st.torn += s2.torn;
    st.garbled += s2.garbled;
    st.copies += s2.copies;
    st.restores += s2.restores;
    st.places += s2.places;
    st.compactions += s2.compactions;
    st.rests += s2.rests;
    st.kept += s2.kept;
    let _ = std::fs::remove_dir_all(&base);
    result
}

#[test]
fn identity_and_durability_follow_the_model() {
    let seeds = env("IDENTITY_SEEDS", 40);
    let steps = env("IDENTITY_STEPS", 200) as usize;
    let unclean = env("IDENTITY_UNCLEAN", 0) == 1;
    let mut st = Stats::default();
    for seed in 0..seeds {
        if let Err((at, (d, a, b))) = run(seed, steps, unclean, &mut st) {
            panic!("U1 broken at {at}: dot {d} showed {a:?} and then {b:?}");
        }
    }
    eprintln!(
        "identity model: {seeds} seeds x {steps} steps: {} commits, {} writes shown, {} received ({} full), {} rotations, {} power cuts ({} inside the unfsynced tail, {} of them garbled), {} copies, {} restores, {} placed elsewhere, {} compactions, {} put down ({} cuts kept the id){}",
        st.commits, st.shown, st.received, st.fulls, st.rotations, st.cuts, st.torn, st.garbled, st.copies, st.restores, st.places, st.compactions, st.rests, st.kept,
        if unclean { "; open folders copied too" } else { "" }
    );
}

/// `copy_elsewhere_breaks_u1` on the real store, now with `cleanRule`
/// (VERIFY_FINDINGS A9): a commit not yet fsynced, a copy of the folder as it
/// reads, a power cut that loses the commit. The copy opens on another
/// computer, rotates, and shows the old id's dot; the original was not closed
/// cleanly, so it rotates too and its next write is a new dot. No peer sees
/// one dot with two writes.
#[test]
fn copy_before_fsync_then_power_cut_shows_each_dot_once() {
    let base = std::env::temp_dir().join(format!("gleanash-idce1-{}-{}", std::process::id(), gleanash_store::new_id()));
    let (dir, app, other, app2) = (base.join("lib"), base.join("app"), base.join("copy"), base.join("app2"));
    let s = Store::create(&dir, &app, "lib1", &keys(), opts()).unwrap();
    let dev = s.device();
    s.flush_now().unwrap();
    let durable = jlen(&dir);
    s.commit(&[put("aaaa".into(), "first".into())]).unwrap(); // dot (dev, 1), not fsynced
    copy_dir(&dir, &other); // a copy reads it
    s.crash();
    // Power cut: the unfsynced commit is gone.
    std::fs::OpenOptions::new().write(true).open(dir.join("journal.jsonl")).unwrap().set_len(durable).unwrap();
    let c = Store::open(&other, &app2, opts()).unwrap();
    assert!(c.rotated_on_open().is_some());
    let mut peer = Replica::new("lib1", "peer");
    peer.apply_delta(&c.delta_for(peer.vector()).unwrap()).unwrap();
    assert_eq!(peer.version(&Dot::new(dev.clone(), 1)).map(|(_, v)| v.v.clone()), Some("first".to_string()));
    let s = Store::open(&dir, &app, opts()).unwrap();
    assert_eq!(s.rotated_on_open(), Some(dev.as_str()), "the original was killed: a new id");
    s.commit(&[put("bbbb".into(), "second".into())]).unwrap();
    let d = s.delta_for(&VClock::new()).unwrap();
    assert!(d.records.iter().flat_map(|r| r.vers.iter()).all(|v| v.dot.dev != dev), "nothing under the old id again");
    peer.apply_delta(&s.delta_for(peer.vector()).unwrap()).expect("no collision");
    assert_eq!(peer.version(&Dot::new(dev.clone(), 1)).map(|(_, v)| v.v.clone()), Some("first".to_string()));
    drop((s, c));
    let _ = std::fs::remove_dir_all(&base);
}

/// `restore_breaks_u1` on the real store, now with `cleanRule`: the backup
/// holds a commit that the power cut took from the original; the original,
/// not closed cleanly, continues under a new id, writes, shows it and closes
/// cleanly; the backup restored in place finds a clean marker of another id
/// and rotates. Each dot shows one write.
#[test]
fn restored_copy_after_a_power_cut_shows_each_dot_once() {
    let base = std::env::temp_dir().join(format!("gleanash-idce2-{}-{}", std::process::id(), gleanash_store::new_id()));
    let (dir, app, bak) = (base.join("lib"), base.join("app"), base.join("bak"));
    let s = Store::create(&dir, &app, "lib1", &keys(), opts()).unwrap();
    let dev = s.device();
    s.flush_now().unwrap();
    let durable = jlen(&dir);
    s.commit(&[put("aaaa".into(), "first".into())]).unwrap();
    copy_dir(&dir, &bak);
    s.crash();
    std::fs::OpenOptions::new().write(true).open(dir.join("journal.jsonl")).unwrap().set_len(durable).unwrap();
    let s = Store::open(&dir, &app, opts()).unwrap();
    assert_eq!(s.rotated_on_open(), Some(dev.as_str()));
    s.commit(&[put("bbbb".into(), "second".into())]).unwrap();
    let mut peer = Replica::new("lib1", "peer");
    peer.apply_delta(&s.delta_for(peer.vector()).unwrap()).unwrap();
    assert_eq!(peer.version(&Dot::new(dev.clone(), 1)), None, "the old id's dot 1 was never written again");
    s.close().unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    copy_dir(&bak, &dir);
    let r = Store::open(&dir, &app, opts()).unwrap();
    assert_eq!(r.rotated_on_open(), Some(dev.as_str()), "the restored copy rotates");
    peer.apply_delta(&r.delta_for(peer.vector()).unwrap()).expect("no collision");
    assert_eq!(peer.version(&Dot::new(dev.clone(), 1)).map(|(_, v)| v.v.clone()), Some("first".to_string()));
    drop(r);
    let _ = std::fs::remove_dir_all(&base);
}

/// `stale_len_breaks_resume` (Durable.lean) on the real `Incoming`, now with
/// the reset record made durable (VERIFY_FINDINGS D6): a length record left
/// from an earlier part of the same blob. The new download resets to 0 and
/// fsyncs that record; a checkpoint fsyncs 1 byte and records "1" without an
/// fsync. The disk is modelled by what was fsynced (`on_fsync`): the power
/// cut brings back the last durable record and the durable bytes of the part
/// with garbage after them. The download resumes at or below the durable
/// bytes, never on garbage.
#[test]
fn stale_length_record_never_resumes_on_garbage() {
    use gleanash_store::BlobKind;
    use std::sync::{Arc, Mutex};
    let base = std::env::temp_dir().join(format!("gleanash-idd4-{}-{}", std::process::id(), gleanash_store::new_id()));
    let (dir, app) = (base.join("lib"), base.join("app"));
    let durable: Arc<Mutex<BTreeMap<PathBuf, Vec<u8>>>> = Arc::default();
    let d2 = durable.clone();
    let o = Options { on_fsync: Some(Arc::new(move |p: &Path| drop(d2.lock().unwrap().insert(p.to_path_buf(), std::fs::read(p).unwrap_or_default())))), ..opts() };
    let s = Store::create(&dir, &app, "lib1", &keys(), o).unwrap();
    let (part, len) = (dir.join("tmp").join("in-original-blob0001.part"), dir.join("tmp").join("in-original-blob0001.len"));
    let record = |n: u64| format!("{n} {:x}\n", n ^ 0x9e37_79b9_7f4a_7c15);
    std::fs::write(&len, record(2)).unwrap(); // left behind, durable
    durable.lock().unwrap().insert(len.clone(), record(2).into_bytes());
    let mut inc = s.incoming("blob0001", BlobKind::Original).unwrap();
    assert_eq!(inc.offset(), 0, "no part: start over");
    inc.write(&[1]).unwrap();
    inc.checkpoint().unwrap(); // the byte is fsynced; the record "1" is not
    drop(inc);
    // Power cut: every file goes back to its last fsynced contents, and the
    // part has garbage after its durable bytes.
    let back = durable.lock().unwrap().clone();
    std::fs::write(&len, &back[&len]).unwrap();
    let mut p = back.get(&part).cloned().unwrap_or_default();
    let durable_part = p.len() as u64;
    p.extend([0u8, 0]);
    std::fs::write(&part, p).unwrap();
    let inc = s.incoming("blob0001", BlobKind::Original).unwrap();
    assert!(inc.offset() <= durable_part, "resumes at {} past the durable {durable_part} bytes", inc.offset());
    assert_eq!(std::fs::read(&part).unwrap(), vec![1u8; inc.offset() as usize], "only the sender's bytes before the offset");
    inc.abort();
    drop(s);
    let _ = std::fs::remove_dir_all(&base);
}
