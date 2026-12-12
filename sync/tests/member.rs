//! 연결 끊기 through the sync engine (docs/PROTOCOL.md
//! §12.6): the shared protocol pieces the desktop and the web app drive.
//!
//! Devices run one [`Machine`] per room they are in (their epoch's room, and
//! the rooms of older epochs they linger in, with a [`NullHost`], or with the
//! [`FrozenHost`] of the replica they froze there); every
//! message goes through JSON. The host side does what the apps do: keeps
//! the documents, verifies their signatures (model signatures, as in
//! `core/tests/membership.rs`), follows on `Membership { Follow }` with a
//! fresh replica under an id of the new epoch, replays its own-edit log on
//! `BaseReady`, admits on `AdmitWanted`, and stops on `Removed`.
//!
//! Scenario (every seed, with random edits and contact orders around it):
//! A (root), B, C, D in epoch 0. C is away. A removes D: B, online, follows
//! through A lingering in room 0. D, removed, keeps writing and meets C in
//! room 0 before C hears of it; C pairs W there. C then meets a lingering
//! member, gets the rekey, follows: its own edits survive, D's do not. W,
//! unknown to the rekey, is admitted by a member it meets in room 0 and
//! follows too. D meets a lingering member and learns it was removed, by A.
//! At the end A, B, C, W hold one state in epoch 1 and nothing D wrote after
//! the cut is in it. `MSYNC_SEEDS` (default 200).

use gleanash_core::member::carry::{self, Ctx, Edit, Write};
use gleanash_core::member::*;
use gleanash_core::merge::{self, ItemDoc};
use gleanash_core::sha256::{b64d, b64e, hex, sha256};
use gleanash_core::{epoch_device_id, Applied, Clock, Delta, Dot, Listing, Op, Record, Replica, VClock, Version, DEFAULT_TOMB_CAP};
use gleanash_sync::*;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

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
}

fn key(seed: u8, rk: bool) -> String {
    // Model keys of the real sizes: an ML-DSA-87 signing key (2592 bytes) or
    // an ML-KEM-1024 recipient key (1568 bytes), byte 1 = the seed.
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
fn tok(e: &EpochId) -> String {
    format!("K{}", e.id)
}
fn open(keys: &BTreeSet<String>, x: &Version) -> Option<String> {
    let (t, p) = x.v.split_once('|')?;
    keys.contains(t).then(|| p.to_string())
}

struct Host {
    rep: Replica,
}

impl gleanash_sync::Host for Host {
    fn hello(&self) -> HelloInfo {
        let r = &self.rep;
        HelloInfo { lib: r.lib_id().into(), device: r.device().into(), counter: r.counter(), v: r.hello_vector(), h: r.horizon().clone(), digest: r.exposed_digest() }
    }
    fn delta_for(&self, peer: &VClock) -> Result<Delta, HostError> {
        Ok(self.rep.delta_for(peer)?)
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
    fn fetch(&self, dots: &[Dot]) -> Result<Vec<Record>, HostError> {
        Ok(self.rep.fetch(dots)?)
    }
    fn apply_full(&mut self, l: &Listing, f: &[Record]) -> Result<Applied, HostError> {
        Ok(self.rep.apply_full(l, f)?)
    }
    fn rotate(&mut self) -> Result<String, HostError> {
        Err(HostError::Other("no rotation here".into()))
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

struct Dev {
    name: String,
    seed: u8,
    id: MemberId,
    chain: Chain,
    at: EpochId,
    keys: BTreeSet<String>,
    host: Host,
    null: NullHost,
    clock: Clock,
    nrep: u32,
    /// Machines by room (epoch id).
    rooms: BTreeMap<String, Machine>,
    /// Replicas frozen in epochs left (§13.4).
    frozen: BTreeMap<EpochId, FrozenHost>,
    rekeys: BTreeMap<String, Rekey>,
    admits: Vec<Admit>,
    log: Vec<Edit>,
    todo: Vec<Edit>,
    base_cut: Option<VClock>,
    decision: Option<Decision>,
    /// The user's answers at contested epochs.
    answers: Answers,
    online: bool,
    hostile: bool,
    /// Writes made after its removal (hostile), by sealed text.
    post: BTreeSet<String>,
}

struct World {
    rng: Rng,
    lib: String,
    devs: Vec<Dev>,
    lockbox: Vec<(MemberId, Vec<String>)>,
    now: u64,
    next_id: u64,
    cut: Option<VClock>,
    /// Honest edits (device, record, name) that must be visible at the end.
    edits: Vec<(usize, String, String)>,
    /// Peers currently connected: (room, a, b).
    links: BTreeSet<(String, usize, usize)>,
    stats: BTreeMap<&'static str, u64>,
}

fn rid(name: &str, n: u32, epoch: &EpochId) -> String {
    epoch_device_id(&format!("{name}{}", (b'a' + n as u8) as char), epoch.n, &epoch.fp())
}

impl World {
    fn new(seed: u64) -> World {
        let lib = bound_lib_id(&key(1, false)).unwrap();
        let mut w = World { rng: Rng(seed ^ 0xabcdef), lib, devs: vec![], lockbox: vec![], now: 1_000_000, next_id: 0, cut: None, edits: vec![], links: BTreeSet::new(), stats: BTreeMap::new() };
        let g = EpochId::genesis();
        let root = w.card(1, None, &g);
        w.add("da", 1, vec![root]);
        for (name, seed) in [("db", 2u8), ("dc", 3), ("dd", 4)] {
            let mut chain = w.devs[0].chain.clone();
            chain.push(w.card(seed, Some(0), &g));
            w.add(name, seed, chain);
        }
        w
    }

    fn bump(&mut self, k: &'static str) {
        *self.stats.entry(k).or_default() += 1;
    }

    fn card(&self, seed: u8, by: Option<usize>, epoch: &EpochId) -> Card {
        let (s, e) = (key(seed, false), key(seed, true));
        let me = member_id(&s).unwrap();
        let (by_id, by_seed) = by.map_or((me, seed), |i| (self.devs[i].id.clone(), self.devs[i].seed));
        let at = self.now;
        Card { cert: Cert { by: by_id.clone(), epoch: epoch.clone(), at, sig: sign(by_seed, &cert_input(&self.lib, &s, &e, &by_id, epoch, at)) }, sign: s, rk: e }
    }

    fn machine(&self, room: &EpochId, host: &dyn gleanash_sync::Host) -> Machine {
        Machine::new(Config { room: room.clone(), forward_min_ms: 0, forward_max_ms: 0, ..Config::default() }, host, None)
    }

    fn add(&mut self, name: &str, seed: u8, chain: Chain) -> usize {
        let at = chain.last().unwrap().cert.epoch.clone();
        let mut rep = Replica::new(self.lib.clone(), rid(name, 0, &at));
        rep.set_epoch(at.n, [(at.n, at.fp())].into_iter().filter(|(n, _)| *n > 0).collect(), BTreeMap::new());
        let host = Host { rep };
        let null = NullHost { lib: self.lib.clone(), device: format!("{name}l") };
        let m = self.machine(&at, &host);
        let id = chain.last().unwrap().id();
        let mut d = Dev {
            name: name.into(),
            seed,
            id,
            chain,
            at: at.clone(),
            keys: [tok(&at)].into_iter().collect(),
            clock: Clock::new(host.rep.device()),
            host,
            null,
            nrep: 0,
            rooms: BTreeMap::new(),
            frozen: BTreeMap::new(),
            rekeys: BTreeMap::new(),
            admits: vec![],
            log: vec![],
            todo: vec![],
            base_cut: None,
            decision: None,
            answers: Answers::new(),
            online: true,
            hostile: false,
            post: BTreeSet::new(),
        };
        d.rooms.insert(at.id.clone(), m);
        self.devs.push(d);
        let i = self.devs.len() - 1;
        let (member, chain, room) = (self.devs[i].id.clone(), self.devs[i].chain.clone(), at.id.clone());
        self.input(i, &room, Input::Identity { member, chain, epoch: at });
        i
    }

    // ------------------------------------------------------------ machines and the wire

    fn input(&mut self, i: usize, room: &str, inp: Input) {
        self.pump(VecDeque::from([(i, room.to_string(), inp)]));
    }

    fn pump(&mut self, mut q: VecDeque<(usize, String, Input)>) {
        while let Some((i, room, inp)) = q.pop_front() {
            let d = &mut self.devs[i];
            let main = room == d.at.id;
            let Some(m) = d.rooms.get_mut(&room) else { continue };
            let frozen = d.frozen.iter_mut().find(|(e, _)| e.id == room);
            let host: &mut dyn gleanash_sync::Host = match frozen {
                _ if main => &mut d.host,
                Some((_, f)) => f,
                None => &mut d.null,
            };
            let acts = m.handle(host, self.now, inp);
            for a in acts {
                match a {
                    Action::Send { peer, msg } => {
                        let j: usize = peer.parse().unwrap();
                        if !self.links.contains(&(room.clone(), i.min(j), i.max(j))) {
                            continue;
                        }
                        // Through JSON, as on the wire.
                        let msg: Msg = serde_json::from_str(&serde_json::to_string(&msg).unwrap()).unwrap();
                        q.push_back((j, room.clone(), Input::Message { peer: i.to_string(), msg }));
                    }
                    Action::Flush => {
                        let d = &mut self.devs[i];
                        let c = d.host.rep.counter();
                        d.host.rep.mark_durable(c);
                        q.push_back((i, room.clone(), Input::Durable));
                    }
                    Action::Note { note } => self.note(i, &room, note, &mut q),
                    _ => {}
                }
            }
        }
    }

    fn note(&mut self, i: usize, room: &str, note: Note, q: &mut VecDeque<(usize, String, Input)>) {
        match note {
            Note::DocsArrived { rekeys, admits } => {
                if self.devs[i].hostile {
                    return; // the attacker ignores them: its room stays open
                }
                self.bump("docs_arrived");
                let d = &mut self.devs[i];
                for r in rekeys {
                    d.rekeys.insert(r.id(), r);
                }
                d.admits.extend(admits);
                self.prune_frozen(i);
                self.feed_docs(i, q);
            }
            Note::Membership { decision } => {
                if self.devs[i].hostile || room != self.devs[i].at.id {
                    return;
                }
                self.devs[i].decision = Some(decision.clone());
                // Waiting above its epoch (its branch lost): into that room too, as the apps do.
                if let Decision::Waiting { epoch } = &decision {
                    self.bump("waiting");
                    let d = &self.devs[i];
                    if *epoch != d.at && !d.rooms.contains_key(&epoch.id) {
                        let m = self.machine(epoch, &d.null);
                        let (member, chain, at) = (d.id.clone(), d.chain.clone(), d.at.clone());
                        self.devs[i].rooms.insert(epoch.id.clone(), m);
                        q.push_back((i, epoch.id.clone(), Input::Identity { member, chain, epoch: at }));
                        self.feed_docs(i, q);
                    }
                }
                if let Decision::Follow { to, cut, cuts, path, .. } = decision {
                    self.follow(i, &path, &to, cut, cuts, q);
                }
            }
            Note::AdmitWanted { chain } => {
                self.bump("admit_wanted");
                self.admit(i, &chain, q);
            }
            Note::BaseReady => {
                if room == self.devs[i].at.id {
                    self.replay(i);
                    q.push_back((i, room.to_string(), Input::BaseCut { cut: None }));
                    q.push_back((i, room.to_string(), Input::Changed));
                }
            }
            Note::Error { text } => {
                if text.contains("closed key epoch") {
                    self.bump("screened");
                }
            }
            _ => {}
        }
    }

    /// The host's documents, verified, to every machine of device i.
    fn feed_docs(&mut self, i: usize, q: &mut VecDeque<(usize, String, Input)>) {
        let d = &self.devs[i];
        let rekeys: Vec<Rekey> = d.rekeys.values().cloned().collect();
        let ok = verify(&Tree::checks(&rekeys, &d.admits));
        for room in d.rooms.keys() {
            q.push_back((i, room.clone(), Input::Docs { rekeys: rekeys.clone(), admits: d.admits.clone(), ok: ok.clone() }));
        }
    }

    fn tree(&self, i: usize) -> Tree {
        let d = &self.devs[i];
        let rekeys: Vec<Rekey> = d.rekeys.values().cloned().collect();
        let ok: BTreeSet<SigCheck> = verify(&Tree::checks(&rekeys, &d.admits)).into_iter().collect();
        Tree::build(&self.lib, &rekeys, &d.admits, &ok)
    }

    // ------------------------------------------------------------ membership

    fn issue(&mut self, i: usize, target: usize) {
        let t = self.tree(i);
        let chains: Vec<Chain> = self.devs.iter().map(|d| d.chain.clone()).collect();
        let ok: BTreeSet<SigCheck> = verify(&chains.iter().flat_map(|c| chain_checks(&self.lib, c)).collect::<Vec<_>>()).into_iter().collect();
        let members = t.members_of(&self.devs[i].at, &chains, &ok);
        let removed: BTreeSet<MemberId> = [self.devs[target].id.clone()].into_iter().collect();
        let d = &self.devs[i];
        let mut doc = Rekey::draft(&self.lib, &d.at, &d.id, self.now, d.host.rep.vector(), &members, &removed);
        let base = self.lockbox.len();
        for (k, m) in doc.member_ids().into_iter().enumerate() {
            doc.wraps.insert(m.clone(), format!("W{}", base + k));
            self.lockbox.push((m, vec![]));
        }
        doc.sig = sign(d.seed, &doc.signing_input());
        let ne = doc.epoch();
        for k in base..self.lockbox.len() {
            self.lockbox[k].1 = vec![tok(&ne)];
        }
        self.cut = Some(doc.cut.clone());
        // The issuer's replica is the base: a tagged id, then its log replayed.
        let old = self.devs[i].at.clone();
        let cuts = {
            let d = &mut self.devs[i];
            d.rekeys.insert(doc.id(), doc.clone());
            d.keys.insert(tok(&ne));
            d.nrep += 1;
            let r = rid(&d.name, d.nrep, &ne);
            let mut fps = d.host.rep.fps().clone();
            fps.insert(ne.n, ne.fp());
            let mut c = BTreeMap::new();
            c.insert(old.n, doc.cut.clone());
            d.host.rep.set_epoch(ne.n, fps, c.clone());
            d.host.rep.rotate(r.clone()).unwrap();
            d.clock.set_device(r);
            d.at = ne.clone();
            c
        };
        let _ = cuts;
        // The old room's machine lingers; a new one for the new room.
        let m = self.machine(&ne, &self.devs[i].host);
        self.devs[i].rooms.insert(ne.id.clone(), m);
        self.devs[i].todo = self.devs[i].log.clone();
        self.replay(i);
        let mut q = VecDeque::new();
        let (member, chain) = (self.devs[i].id.clone(), self.devs[i].chain.clone());
        for room in self.devs[i].rooms.keys().cloned().collect::<Vec<_>>() {
            q.push_back((i, room, Input::Identity { member: member.clone(), chain: chain.clone(), epoch: ne.clone() }));
        }
        self.feed_docs(i, &mut q);
        while let Some((j, room, inp)) = q.pop_front() {
            self.input(j, &room, inp);
        }
        self.bump("issued");
    }

    fn follow(&mut self, i: usize, path: &[EpochId], to: &EpochId, cut: VClock, cuts: BTreeMap<u32, VClock>, q: &mut VecDeque<(usize, String, Input)>) {
        let t = self.tree(i);
        let me = self.devs[i].id.clone();
        for e in path {
            if self.devs[i].keys.contains(&tok(e)) {
                continue;
            }
            let w = t.node(e).and_then(|n| n.doc.as_ref()).and_then(|d| d.wraps.get(&me).cloned()).or_else(|| t.admits.get(&e.id).and_then(|a| a.get(&me)).map(|a| a.wrap.clone()));
            let k: usize = w.expect("a wrap for me").trim_start_matches('W').parse().unwrap();
            assert_eq!(self.lockbox[k].0, me);
            self.devs[i].keys.extend(self.lockbox[k].1.clone());
        }
        // Admitted on the way: that certificate is mine now.
        if let Some(a) = path.iter().rev().find_map(|e| t.admits.get(&e.id).and_then(|a| a.get(&me))) {
            self.devs[i].chain = a.member.clone();
        }
        // §13.4: keep what is left if it holds its base; take back what was
        // kept for the epoch entered.
        let old = self.devs[i].at.clone();
        let left = self.devs[i].host.rep.freeze();
        let back = self.devs[i].frozen.remove(to);
        if left.is_some() || back.is_some() {
            // As the apps, which restart their engines: those rooms' sessions end.
            let gone: Vec<(String, usize, usize)> = self.links.iter().filter(|(r, x, y)| (*x == i || *y == i) && (*r == old.id || *r == to.id)).cloned().collect();
            for (room, x, y) in gone {
                self.links.remove(&(room.clone(), x, y));
                let j = x + y - i;
                q.push_back((j, room, Input::PeerDown { peer: i.to_string() }));
            }
        }
        let lib = self.lib.clone();
        let d = &mut self.devs[i];
        d.nrep += 1;
        let r = rid(&d.name, d.nrep, to);
        let thawed = back.map(|f| Replica::thaw(&f.rep.freeze().unwrap(), &r, DEFAULT_TOMB_CAP).unwrap().0);
        let todo = match &thawed {
            Some(x) => d.log.iter().filter(|e| !x.vector().covers(&e.dot)).cloned().collect(),
            None => d.log.clone(),
        };
        let mut rep = thawed.unwrap_or_else(|| Replica::new(lib, r.clone()));
        rep.set_epoch(to.n, path_fps(path), cuts);
        d.host = Host { rep };
        d.clock.set_device(r);
        d.at = to.clone();
        d.todo = todo;
        d.base_cut = Some(cut.clone());
        if let Some(text) = left {
            let host = FrozenHost { rep: Replica::frozen(&text, DEFAULT_TOMB_CAP).unwrap() };
            let m = Machine::new(Config { room: old.clone(), serve_frozen: true, forward_min_ms: 0, forward_max_ms: 0, ..Config::default() }, &host, None);
            d.rooms.insert(old.id.clone(), m);
            d.frozen.insert(old.clone(), host);
        }
        let m = Machine::new(Config { room: to.clone(), forward_min_ms: 0, forward_max_ms: 0, ..Config::default() }, &d.host, None);
        d.rooms.insert(to.id.clone(), m);
        // Keep at most the last 3 older rooms (§13.5).
        let (member, chain) = (d.id.clone(), d.chain.clone());
        for room in d.rooms.keys() {
            q.push_back((i, room.clone(), Input::Answers { answers: d.answers.clone() }));
            q.push_back((i, room.clone(), Input::Identity { member: member.clone(), chain: chain.clone(), epoch: to.clone() }));
        }
        self.prune_frozen(i);
        self.feed_docs(i, q);
        q.push_back((i, to.id.clone(), Input::BaseCut { cut: Some(cut) }));
        // G6: the whole log waits for the base; it counts as unsaved elsewhere.
        let n = self.devs[i].todo.len() as u64;
        q.push_back((i, to.id.clone(), Input::PendingEdits { n }));
        // Links of the new room come up at the next contact.
        self.bump("followed");
    }

    /// What the apps delete (`kept_frozen`; no time passes here).
    fn prune_frozen(&mut self, i: usize) {
        let t = self.tree(i);
        let d = &mut self.devs[i];
        let list: Vec<(EpochId, u64)> = d.frozen.keys().map(|e| (e.clone(), u64::MAX)).collect();
        let keep: BTreeSet<EpochId> = kept_frozen(&t, &d.at, 0, &list).into_iter().map(|k| k.epoch).collect();
        d.frozen.retain(|e, _| keep.contains(e));
    }

    fn admit(&mut self, i: usize, chain: &Chain, q: &mut VecDeque<(usize, String, Input)>) {
        let t = self.tree(i);
        let at = self.devs[i].at.clone();
        let last = chain.last().unwrap();
        let seed = b64d(&last.sign).unwrap()[1];
        let mut c = t.members_of(&at, &[], &BTreeSet::new()).get(&self.devs[i].id).cloned().unwrap_or_else(|| self.devs[i].chain.clone());
        let card = Card { cert: Cert { by: self.devs[i].id.clone(), epoch: at.clone(), at: self.now, sig: sign(self.devs[i].seed, &cert_input(&self.lib, &last.sign, &last.rk, &self.devs[i].id, &at, self.now)) }, sign: last.sign.clone(), rk: last.rk.clone() };
        let _ = seed;
        c.push(card);
        let ring: Vec<String> = t.path_to(&at).iter().map(tok).collect();
        self.lockbox.push((last.id(), ring));
        let mut a = Admit { lib: self.lib.clone(), epoch: at, member: c, wrap: format!("W{}", self.lockbox.len() - 1), sig: String::new() };
        a.sig = sign(self.devs[i].seed, &a.signing_input());
        self.devs[i].admits.push(a);
        self.feed_docs(i, q);
        self.bump("admitted");
    }

    fn replay(&mut self, i: usize) {
        let d = &self.devs[i];
        if d.todo.is_empty() {
            return;
        }
        let cut = d.base_cut.clone().unwrap_or_default();
        let t = self.tree(i);
        let path = t.path_to(&d.at);
        let none = BTreeSet::new();
        let keys = d.keys.clone();
        let Ok(out) = carry::replay(&d.todo, &cut, &d.host.rep, &Ctx { open_keys: &none, path: &path }, |_, x| open(&keys, x)) else { return };
        let tk = tok(&d.at);
        let ops: Vec<Op> = out
            .writes
            .into_iter()
            .map(|w| match w {
                Write::Put { id, kind, doc, .. } => Op::Put { id, kind, v: format!("{tk}|{doc}"), k: None },
                Write::Delete { id, .. } => Op::Delete { id },
            })
            .collect();
        let n = ops.len() as u64;
        self.commit(i, ops);
        self.devs[i].todo = out.pending;
        *self.stats.entry("replayed").or_default() += n;
        let (room, left) = (self.devs[i].at.id.clone(), self.devs[i].todo.len() as u64);
        self.input(i, &room, Input::PendingEdits { n: left });
    }

    // ------------------------------------------------------------ edits

    fn commit(&mut self, i: usize, ops: Vec<Op>) {
        if ops.is_empty() {
            return;
        }
        let d = &mut self.devs[i];
        let befores: Vec<Option<String>> = ops
            .iter()
            .map(|op| {
                let Op::Put { id, .. } = op else { return None };
                let r = d.host.rep.record(id).filter(|r| r.is_live())?;
                merge::merge_item(&merge::decode::<ItemDoc>(r, &mut |_, x| open(&d.keys, x))?).map(|x| serde_json::to_string(&x).unwrap())
            })
            .collect();
        let dots = d.host.rep.commit(&ops).unwrap();
        let c = d.host.rep.counter();
        d.host.rep.mark_durable(c);
        if !d.hostile {
            for ((op, dot), before) in ops.iter().zip(&dots).zip(befores) {
                if let (Op::Put { id, kind, v, .. }, Some(dot)) = (op, dot) {
                    let after = v.split_once('|').unwrap().1;
                    d.log.extend(carry::edits_of(id, kind, dot, before.as_deref(), after));
                }
            }
            carry::compact(&mut d.log);
        } else {
            for op in &ops {
                if let Op::Put { v, .. } = op {
                    d.post.insert(v.clone());
                }
            }
        }
        let rooms: Vec<String> = d.rooms.keys().cloned().collect();
        let at = d.at.id.clone();
        if rooms.contains(&at) {
            self.input(i, &at, Input::Changed);
        }
    }

    fn edit(&mut self, i: usize) {
        let d = &self.devs[i];
        let items: Vec<String> = d.host.rep.records().filter(|r| r.kind == "i" && r.is_live()).map(|r| r.id.clone()).collect();
        self.now += 7;
        let now = self.now;
        let tk = tok(&self.devs[i].at);
        let name = if self.devs[i].hostile { format!("X!{}", self.next_id) } else { format!("n{}", self.next_id) };
        self.next_id += 1;
        let pick = (!items.is_empty() && self.rng.below(3) > 0).then(|| items[self.rng.below(items.len())].clone());
        let (id, doc) = match pick {
            Some(id) => {
                let d = &mut self.devs[i];
                let r = d.host.rep.record(&id).unwrap();
                let Some(mut doc) = merge::decode::<ItemDoc>(r, &mut |_, x| open(&d.keys, x)).and_then(|s| merge::merge_item(&s)) else { return };
                doc.set_name(&name, &mut d.clock, now);
                (id, doc)
            }
            None => {
                let id = format!("i{}{}", self.devs[i].name, self.next_id);
                (id, ItemDoc::new(&name, merge::FileInfo { ext: "jpg".into(), fk: "fk".into(), ..Default::default() }, &mut self.devs[i].clock, now))
            }
        };
        if !self.devs[i].hostile {
            self.edits.push((i, id.clone(), name));
        }
        self.commit(i, vec![Op::Put { id, kind: "i".into(), v: format!("{tk}|{}", serde_json::to_string(&doc).unwrap()), k: None }]);
    }

    // ------------------------------------------------------------ contact

    /// Bring up every shared room of devices a and b (both online, both
    /// holding the room's key), run until quiet.
    fn contact(&mut self, a: usize, b: usize) {
        for _ in 0..6 {
            let shared: Vec<String> = self.devs[a].rooms.keys().filter(|r| self.devs[b].rooms.contains_key(*r)).cloned().collect();
            let mut new = false;
            for room in shared {
                let k = (room.clone(), a.min(b), a.max(b));
                if self.links.insert(k) {
                    new = true;
                    // Both ends up before any message arrives, as over the transport.
                    let up = |x: usize, y: usize, w: &World| (x, room.clone(), Input::PeerUp { peer: y.to_string(), device: w.devs[y].name.clone(), kind: "desktop".into(), path: Path::Direct });
                    let q = VecDeque::from([up(a, b, self), up(b, a, self)]);
                    self.pump(q);
                }
            }
            for _ in 0..3 {
                self.now += 400;
                for x in [a, b] {
                    for room in self.devs[x].rooms.keys().cloned().collect::<Vec<_>>() {
                        self.input(x, &room, Input::Tick);
                    }
                }
            }
            if !new {
                break;
            }
        }
        // Pending replay entries are retried once their records arrive (R1).
        for x in [a, b] {
            let d = &self.devs[x];
            if !d.hostile && d.todo.iter().any(|e| d.host.rep.record(&e.id).is_some()) && d.base_cut.as_ref().map_or(true, |c| d.host.rep.vector().dominates(c)) {
                self.replay(x);
            }
        }
        // G6: own edits not replayed yet are never shown as saved elsewhere.
        for x in [a, b] {
            let d = &self.devs[x];
            if d.hostile {
                continue;
            }
            let lw = d.rooms.get(&d.at.id).map_or(0, |m| m.local_writes());
            assert!(lw >= d.todo.len() as u64, "{}: local_writes {lw} with {} log entries waiting", d.name, d.todo.len());
            if !d.todo.is_empty() {
                self.stats.entry("pending_counted").and_modify(|n| *n += 1).or_insert(1);
            }
        }
    }

    fn part(&mut self, a: usize, b: usize) {
        let gone: Vec<(String, usize, usize)> = self.links.iter().filter(|(_, x, y)| (*x, *y) == (a.min(b), a.max(b))).cloned().collect();
        for (room, x, y) in gone {
            self.links.remove(&(room.clone(), x, y));
            self.input(x, &room, Input::PeerDown { peer: y.to_string() });
            self.input(y, &room, Input::PeerDown { peer: x.to_string() });
        }
    }

    fn mingle(&mut self, among: &[usize], rounds: usize) {
        for _ in 0..rounds {
            let a = among[self.rng.below(among.len())];
            let b = among[self.rng.below(among.len())];
            if a != b {
                if self.rng.below(4) == 0 {
                    self.edit(a);
                }
                self.contact(a, b);
                if self.rng.below(3) == 0 {
                    self.part(a, b);
                }
            }
        }
    }
}

fn run(seed: u64) -> BTreeMap<&'static str, u64> {
    let mut w = World::new(seed);
    let (a, b, c, d) = (0, 1, 2, 3);
    // Epoch 0: everyone edits and syncs.
    w.mingle(&[a, b, c, d], 12);
    for x in [a, b, c, d] {
        w.edit(x);
    }
    for x in [b, c, d] {
        w.contact(a, x);
    }
    // C goes away; A removes D while B is online.
    for x in [b, c, d] {
        w.part(c, x);
        w.part(a, x);
    }
    w.part(c, a);
    w.devs[c].online = false;
    w.edit(c); // unsynced edit of C (offline)
    w.issue(a, d);
    w.devs[d].hostile = true;
    w.part(b, d);
    w.contact(a, b);
    assert_eq!(w.devs[b].at, w.devs[a].at, "seed {seed}: B followed through A lingering in room 0");
    w.mingle(&[a, b], 6);
    // D keeps writing and meets C (who has not heard) in room 0; C pairs W there.
    w.devs[c].online = true;
    for _ in 0..3 {
        w.edit(d);
    }
    w.contact(c, d);
    w.edit(c);
    let g = EpochId::genesis();
    let mut chain = w.devs[c].chain.clone();
    chain.push(w.card(5, Some(c), &g));
    let wi = w.add("dw", 5, chain);
    w.contact(c, wi);
    w.edit(wi);
    w.contact(c, wi);
    w.edit(d);
    w.contact(c, d);
    w.part(c, d);
    // C meets a lingering member: follows; its edits survive, D's do not.
    let helper = if w.rng.below(2) == 0 { a } else { b };
    w.contact(c, helper);
    assert_eq!(w.devs[c].at, w.devs[a].at, "seed {seed}: C followed ({:?}, docs {}, links {:?}) A {:?} C {:?}", w.devs[c].decision, w.devs[c].rekeys.len(), w.links, w.devs[a].rooms.iter().map(|(k, m)| (k.clone(), m.stats().docs_out, m.stats().docs_in)).collect::<Vec<_>>(), w.devs[c].rooms.iter().map(|(k, m)| (k.clone(), m.stats().docs_out, m.stats().docs_in, m.status(&NullHost::default()).peers.len())).collect::<Vec<_>>());
    // W meets a member in room 0: admitted, follows.
    let m = [a, b, c][w.rng.below(3)];
    w.contact(wi, m);
    w.contact(wi, m);
    assert_eq!(w.devs[wi].at, w.devs[a].at, "seed {seed}: W was admitted and followed ({:?})", w.devs[wi].decision);
    // D meets a lingering member: removed, by A.
    let lm = [a, b, c][w.rng.below(3)];
    w.contact(d, lm);
    // Everyone remaining syncs.
    w.mingle(&[a, b, c, wi], 10);
    for _ in 0..3 {
        for x in [b, c, wi] {
            w.contact(a, x);
        }
    }
    let rem = [a, b, c, wi];
    for &x in &rem {
        assert_eq!(w.devs[x].at, w.devs[a].at);
        assert_eq!(w.devs[x].host.rep.digest(), w.devs[a].host.rep.digest(), "seed {seed}: {x} differs");
        assert!(w.devs[x].todo.iter().all(|e| w.devs[x].host.rep.record(&e.id).is_none()), "seed {seed}: replay left over");
    }
    // Nothing D wrote after the cut; every honest edit visible or superseded.
    let cut = w.cut.clone().unwrap();
    for r in w.devs[a].host.rep.records() {
        for x in &r.vers {
            assert!(!w.devs[d].post.contains(&x.v) || cut.covers(&x.dot), "seed {seed}: D's post-cut write {} is in the new epoch", x.dot);
            assert!(!x.v.contains("X!"), "seed {seed}: D's marker in {}", r.id);
        }
    }
    let keys = w.devs[a].keys.clone();
    for (x, id, name) in w.edits.clone() {
        // A record D created that the cut missed is lost with every edit on it (§13.1).
        if x == d || (id.starts_with("idd") && w.devs[a].host.rep.record(&id).is_none()) {
            continue;
        }
        let r = w.devs[a].host.rep.record(&id).unwrap_or_else(|| panic!("seed {seed}: {id} ({name}) gone"));
        assert!(merge::decode::<ItemDoc>(r, &mut |_, v| open(&keys, v)).is_some(), "seed {seed}: {id} unreadable");
    }
    // C's offline edits are there: its log entries are all visible.
    for e in w.devs[c].log.clone() {
        if let carry::EditOp::Set { field, stamp, .. } = &e.op {
            let Some(r) = w.devs[a].host.rep.record(&e.id) else {
                assert!(e.id.starts_with("idd"), "seed {seed}: {} gone", e.id);
                continue;
            };
            let doc = merge::merge_item(&merge::decode::<ItemDoc>(r, &mut |_, v| open(&keys, v)).unwrap()).unwrap();
            assert!(doc.h.get(field).is_some_and(|s| s >= stamp), "seed {seed}: C's edit of {} {field} lost", e.id);
        }
    }
    assert!(matches!(w.devs[d].rooms.len(), 1));
    let td = {
        // D's view as an honest copy of it would decide (it ignored the docs).
        let t = w.tree(a);
        decide(&t, &w.devs[d].id, &w.devs[d].chain, &EpochId::genesis(), &Default::default())
    };
    match td {
        Decision::Removed { by, outvoted: false, .. } => assert_eq!(by, vec![w.devs[a].id.clone()]),
        x => panic!("seed {seed}: D decides {x:?}"),
    }
    w.stats
}

#[test]
fn disconnect_through_the_engine() {
    let seeds: u64 = std::env::var("MSYNC_SEEDS").ok().and_then(|s| s.parse().ok()).unwrap_or(200);
    let mut total: BTreeMap<&str, u64> = BTreeMap::new();
    for seed in 0..seeds {
        for (k, v) in run(seed) {
            *total.entry(k).or_default() += v;
        }
    }
    println!("{seeds} seeds: {total:?}");
    for k in ["issued", "followed", "admitted", "admit_wanted", "docs_arrived", "replayed", "pending_counted"] {
        assert!(total.get(k).copied().unwrap_or(0) > 0, "{k} not exercised");
    }
}

/// A member forwarding closed-epoch data is refused whole and dropped to
/// documents only; the hello of epoch 0 is the old one on the wire.
#[test]
fn wire_compat_and_screened_peers() {
    let h = Msg::Hello { lib: "L".into(), device: "d".into(), v: VClock::new(), h: VClock::new(), digest: String::new(), role: Role::Cache, proto: 1, epoch: EpochId::genesis(), linger: false, chain: vec![], range: false, heard: false };
    assert_eq!(serde_json::to_string(&h).unwrap(), r#"{"t":"hello","lib":"L","device":"d","v":{},"h":{},"digest":"","role":"cache","proto":1}"#);
    let old: Msg = serde_json::from_str(r#"{"t":"hello","lib":"L","device":"d","v":{},"h":{},"digest":"","role":"cache"}"#).unwrap();
    assert!(matches!(old, Msg::Hello { linger: false, ref chain, ref epoch, .. } if chain.is_empty() && *epoch == EpochId::genesis()));
}

/// Two engines of one room, wired directly (no relay): run until quiet.
fn wire(a: &mut (Machine, Host), b: &mut (Machine, Host), now: &mut u64) {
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

/// G3 through the engine: a peer of the new room whose replica is an old
/// one (a backup, a bug: its id carries epoch 0's tag) offers a forged
/// write under a dot the cut covers to a follower that has no base yet:
/// refused whole, the peer drops to documents only; the base then brings
/// the real write.
#[test]
fn a_follower_takes_closed_epoch_writes_only_with_the_base() {
    let e1 = EpochId { n: 1, id: "E1".into() };
    let cfg = || Config { room: e1.clone(), forward_min_ms: 0, forward_max_ms: 0, ..Config::default() };
    let mut i = Replica::new("L", "iia");
    let real = i.put("r", "i", "real", None).unwrap();
    let cut = i.vector().clone();
    let cuts: BTreeMap<u32, VClock> = [(0, cut.clone())].into_iter().collect();
    let fps = path_fps(&[EpochId::genesis(), e1.clone()]);
    i.set_epoch(1, fps.clone(), cuts.clone());
    i.rotate(rid("ii", 0, &e1)).unwrap();
    // The old replica holding a forged version under i's dot.
    let mut y = Replica::new("L", "yya");
    let mut vs = VClock::new();
    vs.raise("iia", real.n);
    let forged = Delta { for_v: VClock::new(), vs, records: vec![Record { id: "q".into(), kind: "i".into(), vers: vec![Version { dot: real.clone(), v: "forged".into(), k: None, e: 0, ef: String::new() }], tombs: vec![] }] };
    y.apply_delta(&forged).unwrap();
    let mut f = Replica::new("L", rid("ff", 0, &e1));
    f.set_epoch(1, fps, cuts);
    let mut now = 1_000_000;
    let fh = Host { rep: f };
    let mut fm = (Machine::new(cfg(), &fh, None), fh);
    let yh = Host { rep: y };
    let mut ym = (Machine::new(cfg(), &yh, None), yh);
    wire(&mut fm, &mut ym, &mut now);
    assert!(fm.1.rep.record("q").is_none(), "the forged write is not in");
    assert!(fm.0.status(&fm.1).peers.iter().any(|p| p.linger), "the forwarding peer is documents only");
    assert!(fm.0.status(&fm.1).last_error.is_some_and(|e| e.contains("closed key epoch")));
    // The base from the issuer, a replica of epoch 1 that holds it.
    let ih = Host { rep: i };
    let mut im = (Machine::new(cfg(), &ih, None), ih);
    let fh = Host { rep: fm.1.rep.clone() };
    let mut fm = (Machine::new(cfg(), &fh, None), fh);
    wire(&mut fm, &mut im, &mut now);
    assert!(fm.1.rep.settled());
    assert!(fm.1.rep.record("r").is_some_and(|r| r.vers.iter().any(|v| v.v == "real")));
    assert_eq!(fm.1.rep.digest(), im.1.rep.digest());
}

/// G4 through the engine (Lean `Cex.sibling`, refused since labels name
/// epochs): a member that moved from a sibling branch (rekey "S", number 1,
/// keeping the removed device) to the winning one ("M", number 1) connects
/// with the replica it left there, in M's room. Its write merged the removed
/// device's post-cut field; its label is (1, fp(S)). Refused whole, the peer
/// drops to documents only, and the follower keeps M's state.
#[test]
fn a_sibling_branch_replica_is_refused_through_the_engine() {
    let em = EpochId { n: 1, id: "M".into() };
    let es = EpochId { n: 1, id: "S".into() };
    let cfg = || Config { room: em.clone(), forward_min_ms: 0, forward_max_ms: 0, ..Config::default() };
    let mut i = Replica::new("L", "iia");
    i.put("r", "i", "base", None).unwrap();
    let mut x = Replica::new("L", "xxa");
    x.apply_delta(&i.delta_for(x.vector()).unwrap()).unwrap();
    let cut_m = i.vector().clone();
    i.set_epoch(1, path_fps(&[EpochId::genesis(), em.clone()]), [(0, cut_m.clone())].into_iter().collect());
    i.rotate(rid("ii", 0, &em)).unwrap();
    // The removed device writes after M's cut; c takes it in epoch 0 and
    // issues S (keeping x), then writes on top of x's field there.
    x.put("r", "i", "x-field", None).unwrap();
    let mut c = Replica::new("L", "cca");
    c.apply_delta(&x.delta_for(c.vector()).unwrap()).unwrap();
    let cut_s = c.vector().clone();
    c.set_epoch(1, path_fps(&[EpochId::genesis(), es.clone()]), [(0, cut_s)].into_iter().collect());
    c.rotate(rid("cc", 0, &es)).unwrap();
    c.put("r", "i", "x-field+mine", None).unwrap();
    // A follower of M with the base.
    let mut f = Replica::new("L", rid("ff", 0, &em));
    f.set_epoch(1, path_fps(&[EpochId::genesis(), em.clone()]), [(0, cut_m)].into_iter().collect());
    let mut now = 1_000_000;
    let ih = Host { rep: i };
    let mut im = (Machine::new(cfg(), &ih, None), ih);
    let fh = Host { rep: f };
    let mut fm = (Machine::new(cfg(), &fh, None), fh);
    wire(&mut fm, &mut im, &mut now);
    assert!(fm.1.rep.settled());
    // c, moved to M, runs its old S replica in M's room.
    let ch = Host { rep: c };
    let mut cm = (Machine::new(cfg(), &ch, None), ch);
    let fh = Host { rep: fm.1.rep.clone() };
    let mut fm = (Machine::new(cfg(), &fh, None), fh);
    wire(&mut fm, &mut cm, &mut now);
    assert!(fm.1.rep.record("r").unwrap().vers.iter().all(|v| v.v == "base"), "the removed device's post-cut field stays out");
    assert!(fm.0.status(&fm.1).peers.iter().any(|p| p.linger), "the sibling's replica is documents only");
    assert!(fm.0.status(&fm.1).last_error.is_some_and(|e| e.contains("closed key epoch")));
    assert_eq!(fm.1.rep.digest(), im.1.rep.digest());
}

/// G6 at the engine: log entries waiting to be replayed count in
/// `local_writes` until the host says they are replayed.
#[test]
fn pending_log_entries_count_as_local_writes() {
    let e1 = EpochId { n: 1, id: "E1".into() };
    let mut r = Replica::new("L", rid("ff", 0, &e1));
    r.set_epoch(1, path_fps(&[EpochId::genesis(), e1.clone()]), BTreeMap::new());
    let mut h = Host { rep: r };
    let mut m = Machine::new(Config { room: e1, ..Config::default() }, &h, None);
    m.handle(&mut h, 1, Input::Tick);
    assert_eq!(m.status(&h).local_writes, 0);
    m.handle(&mut h, 2, Input::PendingEdits { n: 3 });
    assert_eq!(m.local_writes(), 3);
    assert_eq!(m.status(&h).local_writes, 3);
    // Replayed: one new write of this device (on no archive yet), nothing waiting.
    h.rep.put("r", "i", "x", None).unwrap();
    m.handle(&mut h, 3, Input::PendingEdits { n: 0 });
    assert_eq!(m.local_writes(), 1);
}

// ---------------------------------------------------------------- contests (§13.6)

impl World {
    /// The user of device i picks `doc` at the contested epoch `at`.
    fn answer(&mut self, i: usize, at: &EpochId, doc: &str) {
        self.devs[i].answers.insert(at.id.clone(), doc.into());
        let answers = self.devs[i].answers.clone();
        for room in self.devs[i].rooms.keys().cloned().collect::<Vec<_>>() {
            self.input(i, &room, Input::Answers { answers: answers.clone() });
        }
    }

    fn part_all(&mut self) {
        for a in 0..self.devs.len() {
            for b in a + 1..self.devs.len() {
                self.part(a, b);
            }
        }
    }

    /// A version here holds `name`.
    fn has(&self, i: usize, name: &str) -> bool {
        let marker = format!("\"{name}\"");
        self.devs[i].host.rep.records().any(|r| r.vers.iter().any(|v| v.v.contains(&marker)))
    }

    /// A new edit of device i; its name.
    fn named_edit(&mut self, i: usize) -> String {
        self.edit(i);
        self.edits.last().unwrap().2.clone()
    }

    /// The contest device i is stopped at: where, and who issued the sides.
    fn stopped(&self, i: usize) -> (EpochId, BTreeSet<MemberId>) {
        match &self.devs[i].decision {
            Some(Decision::Contested(c)) => {
                assert!(c.on.is_none() && c.sides.iter().all(|s| s.open), "{c:?}");
                (c.at.clone(), c.sides.iter().map(|s| s.issuer.clone()).collect())
            }
            d => panic!("{} decides {d:?}", self.devs[i].name),
        }
    }
}

/// Four devices in sync in epoch 0, then A and D remove each other and hear
/// of it: each stays on its own side. B and C have heard nothing.
fn split(seed: u64) -> World {
    let mut w = World::new(seed);
    for x in [1, 2, 3] {
        w.edit(x);
        w.contact(0, x);
    }
    w.contact(0, 1);
    w.contact(0, 2);
    w.part_all();
    w.issue(0, 3);
    w.issue(3, 0);
    let (ea, ed) = (w.devs[0].at.clone(), w.devs[3].at.clone());
    w.contact(0, 3);
    w.part_all();
    assert_eq!((&w.devs[0].at, &w.devs[3].at), (&ea, &ed), "seed {seed}: each keeps its branch");
    assert_eq!((w.devs[0].rekeys.len(), w.devs[3].rekeys.len()), (2, 2));
    w
}

/// Decision 2: until the user answers, a device at a contested epoch neither
/// sends nor takes replica data there, admits nobody, and still hands the
/// documents on. The answer takes it to that side with its own edits.
#[test]
fn a_contested_epoch_syncs_no_replica_until_answered() {
    let mut w = split(1);
    let (a, b, c, d) = (0, 1, 2, 3);
    let g = EpochId::genesis();
    w.contact(c, a);
    assert_eq!(w.devs[c].at, g, "C does not move on its own");
    assert_eq!(w.stopped(c), (g.clone(), [w.devs[a].id.clone(), w.devs[d].id.clone()].into()));
    w.part_all();
    // B hears of both from C (documents only).
    w.contact(b, c);
    assert_eq!(w.devs[b].at, g);
    assert_eq!(w.stopped(b).0, g);
    let (on_b, on_c) = (w.named_edit(b), w.named_edit(c));
    w.contact(b, c);
    assert!(!w.has(b, &on_c) && !w.has(c, &on_b), "no replica data between stopped devices");
    assert!(w.devs[c].rooms[""].status(&NullHost::default()).peers.iter().all(|p| p.linger));
    // A device the rekeys did not know is not admitted by a stopped one.
    let mut chain = w.devs[b].chain.clone();
    chain.push(w.card(5, Some(b), &g));
    let wi = w.add("dw", 5, chain);
    w.contact(wi, c);
    assert_eq!(w.stats.get("admit_wanted"), None);
    w.part_all();
    // The answers: each follows the side its user picked.
    let side = |w: &World, issuer: usize| w.devs[issuer].at.id.clone();
    let (to_a, to_d) = (side(&w, a), side(&w, d));
    w.answer(c, &g, &to_a);
    assert_eq!(w.devs[c].at.id, to_a);
    w.contact(c, a);
    w.contact(c, a);
    assert_eq!(w.devs[c].host.rep.digest(), w.devs[a].host.rep.digest());
    assert!(w.has(a, &on_c), "C's edit went along");
    w.answer(b, &g, &to_d);
    assert_eq!(w.devs[b].at.id, to_d);
    w.contact(b, d);
    w.contact(b, d);
    assert_eq!(w.devs[b].host.rep.digest(), w.devs[d].host.rep.digest());
    assert!(w.has(d, &on_b) && !w.has(d, &on_c) && !w.has(a, &on_b), "the sides do not mix");
}

/// Documents go to a peer for every epoch it is a member of, not only up to
/// the epoch it is in: a device left in epoch 0 learns that the removals of
/// epoch 1 are mutual, and asks there without moving into the closed epoch.
#[test]
fn a_device_left_in_epoch_0_gets_the_removals_of_epoch_1() {
    let mut w = World::new(2);
    let (a, b, c, d) = (0, 1, 2, 3);
    for x in [b, c, d] {
        w.edit(x);
        w.contact(a, x);
    }
    w.part_all();
    w.issue(a, d);
    let e1 = w.devs[a].at.clone();
    w.contact(a, b);
    w.contact(a, b);
    assert_eq!(w.devs[b].at, e1);
    w.part_all();
    w.issue(a, b);
    w.issue(b, a);
    w.contact(a, b);
    w.part_all();
    let (to_a, to_b) = (w.devs[a].at.clone(), w.devs[b].at.clone());
    // D, removed from epoch 0, is not a member of epoch 1: nothing from there.
    w.contact(d, a);
    assert_eq!(w.devs[d].rekeys.len(), 1);
    w.part_all();
    // C is: all three rekeys, from epoch 0.
    w.contact(c, a);
    assert_eq!(w.devs[c].rekeys.len(), 3);
    assert_eq!(w.devs[c].at, EpochId::genesis(), "not into an epoch it could only sit in");
    assert_eq!(w.stopped(c), (e1.clone(), [w.devs[a].id.clone(), w.devs[b].id.clone()].into()));
    let t = w.tree(c);
    assert!(matches!(decide(&t, &w.devs[c].id, &w.devs[c].chain, &EpochId::genesis(), &Answers::new()), Decision::Follow { ref to, .. } if *to == e1), "the core's rule alone would move it there");
    // The answer takes it straight to that side.
    w.answer(c, &e1, &to_b.id);
    assert_eq!(w.devs[c].at, to_b);
    w.contact(c, b);
    w.contact(c, b);
    assert_eq!(w.devs[c].host.rep.digest(), w.devs[b].host.rep.digest());
    assert_ne!(to_a, to_b);
}

/// 다시 연결 replaces the stored answers with the side of the member it went
/// through: a leftover answer would keep (or take) the device on the old one.
#[test]
fn a_re_pair_replaces_the_stored_answers() {
    let mut w = split(3);
    let (a, b, c, d) = (0, 1, 2, 3);
    let g = EpochId::genesis();
    w.contact(b, a);
    let (to_a, to_d) = (w.devs[a].at.clone(), w.devs[d].at.clone());
    w.answer(b, &g, &to_d.id);
    assert_eq!(w.devs[b].at, to_d);
    // B pairs again through A: admitted into A's epoch.
    let chain = w.devs[b].chain.clone();
    let mut q = VecDeque::new();
    w.admit(a, &chain, &mut q);
    let admit = w.devs[a].admits.last().unwrap().clone();
    w.devs[b].admits.push(admit);
    let t = w.tree(b);
    let (me, answers) = (w.devs[b].id.clone(), w.devs[b].answers.clone());
    assert_eq!(decide_here(&t, &me, &chain, &to_d, &answers), Decision::Stay, "the old answer keeps it on D's side");
    let p = repaired(&t, &me, &to_d, &to_a).unwrap();
    assert_eq!(p.answers, [(g.id.clone(), to_a.id.clone())].into_iter().collect());
    assert_eq!(p.from, g);
    assert!(matches!(decide_here(&t, &me, p.chain.as_ref().unwrap(), &p.from, &p.answers), Decision::Follow { ref to, .. } if *to == to_a));
    // A restored PC (a new identity) admitted below the contest: an
    // admission under a barred rekey does not count by itself, so the
    // admission's chain becomes its own.
    w.issue(a, c);
    let e2 = w.devs[a].at.clone();
    let mut chain = w.devs[a].chain.clone();
    chain.push(w.card(6, Some(a), &g));
    let me = chain.last().unwrap().id();
    w.admit(a, &chain, &mut q);
    let t = w.tree(a);
    assert!(!matches!(decide_here(&t, &me, &chain, &g, &Answers::new()), Decision::Follow { .. }));
    let p = repaired(&t, &me, &g, &e2).unwrap();
    assert!(matches!(decide_here(&t, &me, p.chain.as_ref().unwrap(), &p.from, &p.answers), Decision::Follow { ref to, .. } if *to == e2));
}

// ---------------------------------------------------------------- frozen replicas (§13.4)

/// Four devices that all hold epoch 0.
fn synced(seed: u64) -> World {
    let mut w = World::new(seed);
    for x in [1, 2, 3] {
        w.edit(x);
        w.contact(0, x);
    }
    for x in [1, 2, 3] {
        w.contact(0, x);
    }
    w.part_all();
    w
}

/// B issues, loses to A's more senior rekey and moves to A's epoch, keeping
/// the base of its own frozen. D, which B's rekey left out, then removes A,
/// so B's rekey wins again: B takes its replica back with what only it had,
/// and C, following there, gets the base from it. A's epoch is closed off
/// then: what B left of it goes.
#[test]
fn a_branch_that_wins_again_still_has_its_base() {
    let mut w = synced(4);
    let (a, b, c, d) = (0, 1, 2, 3);
    w.issue(b, d);
    let eb = w.devs[b].at.clone();
    let only_b = w.named_edit(b);
    w.issue(a, c);
    let ea = w.devs[a].at.clone();
    w.contact(b, a);
    w.contact(b, a);
    assert_eq!(w.devs[b].at, ea);
    assert!(w.devs[b].host.rep.settled());
    assert!(w.devs[b].frozen.contains_key(&eb), "B keeps the base it leaves");
    w.part_all();
    let on_a = w.named_edit(b);
    w.issue(d, a);
    w.contact(d, b);
    assert_eq!(w.devs[b].at, eb, "{:?}", w.devs[b].decision);
    assert!(w.devs[b].host.rep.settled(), "B has the base of its epoch back");
    assert!(w.has(b, &only_b) && w.has(b, &on_a), "with its writes there and on A's branch");
    assert!(w.devs[b].frozen.is_empty(), "A's epoch is closed off: dropped");
    w.part_all();
    w.contact(c, b);
    w.contact(c, b);
    assert_eq!(w.devs[c].at, eb);
    assert!(w.devs[c].host.rep.settled(), "C got the base from B");
    assert_eq!(w.devs[c].host.rep.digest(), w.devs[b].host.rep.digest());
}

/// In a contest the user switches sides and the issuer leaves its epoch before
/// anyone had its base. A device that answers for that side afterwards gets it
/// from the frozen replica, which only sends; once a rekey from the epoch wins,
/// it is documents only there.
#[test]
fn a_left_epochs_base_is_handed_out_send_only() {
    let mut w = synced(5);
    let (a, b, c, d) = (0, 1, 2, 3);
    let g = EpochId::genesis();
    // A removes B, B removes C, C removes A: nobody wins in epoch 0.
    w.issue(a, b);
    w.issue(b, c);
    w.issue(c, a);
    let (ea, eb) = (w.devs[a].at.clone(), w.devs[b].at.clone());
    let only_a = w.named_edit(a);
    w.contact(a, b);
    w.contact(a, c);
    w.part_all();
    assert_eq!((&w.devs[a].at, w.devs[a].rekeys.len()), (&ea, 3));
    w.answer(a, &g, &eb.id);
    assert_eq!(w.devs[a].at, eb);
    let left = (w.devs[a].frozen[&ea].rep.vector().clone(), w.devs[a].frozen[&ea].rep.digest());
    // D, which saw none of it, is asked and answers for A's side.
    w.contact(d, a);
    w.answer(d, &g, &ea.id);
    assert_eq!(w.devs[d].at, ea);
    assert!(!w.devs[d].host.rep.settled(), "nothing there yet");
    w.contact(d, a);
    assert!(w.devs[d].host.rep.settled(), "the base from the frozen replica ({:?})", w.devs[d].rooms[&ea.id].status(&NullHost::default()).last_error);
    assert!(w.has(d, &only_a), "and what A wrote there before it left");
    assert!(!w.devs[a].rooms[&ea.id].status(&NullHost::default()).linger);
    // D's writes there stay out of it, and out of A's replica.
    let on_d = w.named_edit(d);
    w.contact(d, a);
    w.contact(d, a);
    assert_eq!((w.devs[a].frozen[&ea].rep.vector().clone(), w.devs[a].frozen[&ea].rep.digest()), left, "send only");
    assert!(!w.has(a, &on_d));
    assert_eq!(w.devs[a].rooms[&ea.id].stats().deltas_in, 0);
    // A rekey from the epoch wins: nobody's walk ends there any more.
    w.issue(d, c);
    w.contact(d, a);
    assert!(w.devs[a].rooms[&ea.id].status(&NullHost::default()).linger);
    assert!(w.devs[a].frozen.contains_key(&ea), "kept for its time, not served");
}

// ---------------------------------------------------------------- losing branches

impl World {
    /// `by` pairs a new device into its epoch: its card, the keys of the path
    /// and the documents.
    fn pair(&mut self, by: usize, name: &str, seed: u8) -> usize {
        let at = self.devs[by].at.clone();
        let mut chain = self.devs[by].chain.clone();
        chain.push(self.card(seed, Some(by), &at));
        let t = self.tree(by);
        let i = self.add(name, seed, chain);
        let (keys, rekeys, admits) = (self.devs[by].keys.clone(), self.devs[by].rekeys.clone(), self.devs[by].admits.clone());
        let d = &mut self.devs[i];
        d.keys.extend(keys);
        d.rekeys = rekeys;
        d.admits = admits;
        d.host.rep.set_epoch(at.n, path_fps(&t.path_to(&at)), t.cuts_to(&at));
        let mut q = VecDeque::new();
        self.feed_docs(i, &mut q);
        self.pump(q);
        i
    }
}

/// A removes C while B removes D: A's rekey wins by rank. E, paired by B on
/// B's branch, is unknown to it. When B moves to A's branch, E hears of it in
/// the room B left (where B hands out its frozen replica), waits, is admitted
/// again and follows, with what only it had.
#[test]
fn a_device_paired_on_a_losing_branch_reaches_the_winner() {
    for seed in 7..12 {
        let mut w = synced(seed);
        let (a, b, c, d) = (0, 1, 2, 3);
        w.issue(a, c);
        w.issue(b, d);
        let (ea, eb) = (w.devs[a].at.clone(), w.devs[b].at.clone());
        let e = w.pair(b, "de", 5);
        w.contact(b, e);
        w.contact(b, e);
        let on_e = w.named_edit(e);
        w.part_all();
        // Not heard of A's rekey yet: nothing to say.
        assert_eq!((&w.devs[e].at, w.stats.get("waiting")), (&eb, None), "seed {seed}");
        w.contact(a, b);
        w.contact(a, b);
        assert_eq!(w.devs[b].at, ea, "seed {seed}");
        w.part_all();
        w.contact(b, e);
        w.contact(b, e);
        assert!(w.stats.get("waiting").is_some(), "seed {seed}: E is told");
        assert_eq!(w.devs[e].at, ea, "seed {seed}: {:?}", w.devs[e].decision);
        w.part_all();
        for _ in 0..3 {
            w.contact(e, a);
        }
        assert!(w.devs[e].host.rep.settled() && w.has(a, &on_e), "seed {seed}: E's edit reached A");
        assert_eq!(w.devs[e].host.rep.digest(), w.devs[a].host.rep.digest(), "seed {seed}");
    }
}

/// The hello rule of §13.7: in the room of epoch 0 the
/// waiting device's card, of the lost branch, admits it to nothing. B, which
/// connected it, admits it again after its move (the apps' `admit_again`), and
/// the admission reaches it in that room.
#[test]
fn a_waiting_device_is_admitted_by_who_connected_it_not_by_a_hello() {
    let mut w = synced(13);
    let (a, b, c, d) = (0, 1, 2, 3);
    let g = EpochId::genesis();
    w.issue(a, c);
    w.issue(b, d);
    let (ea, eb) = (w.devs[a].at.clone(), w.devs[b].at.clone());
    let e = w.pair(b, "de", 5);
    w.contact(b, e);
    w.contact(b, e);
    w.part_all();
    w.contact(a, b);
    w.contact(a, b);
    assert_eq!(w.devs[b].at, ea);
    w.part_all();
    // Nobody serves the lost epoch's room any more; E hears of A's rekey.
    w.devs[b].rooms.remove(&eb.id);
    w.devs[b].frozen.remove(&eb);
    let win = w.devs[a].rekeys[&ea.id].clone();
    w.devs[e].rekeys.insert(win.id(), win);
    let mut q = VecDeque::new();
    w.feed_docs(e, &mut q);
    w.pump(q);
    assert_eq!(w.devs[e].decision, Some(Decision::Waiting { epoch: g.clone() }));
    assert!(w.devs[e].rooms.contains_key(&g.id));
    w.contact(a, e);
    w.contact(b, e);
    assert_eq!((w.stats.get("admit_wanted"), &w.devs[e].at), (None, &eb), "a hello there admits nothing");
    w.part_all();
    let chain = w.devs[e].chain.clone();
    assert!(may_readmit(&w.tree(b), &ea, &chain));
    let mut q = VecDeque::new();
    w.admit(b, &chain, &mut q);
    w.pump(q);
    w.contact(b, e);
    w.contact(b, e);
    assert_eq!(w.devs[e].at, ea, "{:?}", w.devs[e].decision);
    w.part_all();
    for _ in 0..3 {
        w.contact(e, a);
    }
    assert_eq!(w.devs[e].host.rep.digest(), w.devs[a].host.rep.digest());
}
