//! `gleanash-core` for the web app (one
//! sync core, Rust, also running in the browser).
//!
//! # ABI
//!
//! A plain C ABI, no wasm-bindgen, no imports. Every call is
//! `gl_call(op, args) -> result`, both JSON text in linear memory:
//!
//! ```text
//! gl_alloc(len) -> ptr                    JS writes op / args there
//! gl_call(op_ptr, op_len, args_ptr, args_len) -> out_ptr
//!                                         consumes both inputs; out = u32 LE length ‖ JSON
//! gl_free(out_ptr, length + 4)            JS releases the result after copying it
//! ```
//!
//! The result is `{"ok": <value>}` or `{"err": "<Name>", "msg": "…", "data": …}`.
//! `web/js/0-core.js` is the loader (`HCore.call(op, args)`).
//!
//! # Objects
//!
//! Calls name objects by small integer handles: a *library* (`replica.new` /
//! `replica.restore`: a [`Replica`] plus a plaintext cache by dot) and a
//! *clock* (`clock.new`). Handles live until `obj.free`.
//!
//! # Decryption hand-off
//!
//! Web Crypto is asynchronous and keys never enter this module, so merging
//! is two-step instead of a callback: `open.pending` lists the versions not
//! yet opened that the given keys can open (sealed text, record id and kind,
//! the key id); JavaScript decrypts them and hands the plaintexts back with
//! `open.provide` (or `null`: could not be opened). Everything that merges
//! (`merge.view`, the edit helpers) then reads plaintexts from that cache. A
//! dot always names the same bytes, so the cache never needs invalidating,
//! only pruning (dead dots, `open.forget` when a folder is locked again).
//!
//! # Extending
//!
//! [`dispatch`] routes on the prefix before the first dot of `op`. The sync
//! state machine (crate `gleanash-sync`) is the prefix `sync.*` (module
//! `sync`): its own objects next to these, reaching the library's replica
//! through [`with_lib`]; chunk bytes cross as raw memory, not JSON.

use gleanash_core::board;
use gleanash_core::dedupe;
use gleanash_core::member::carry::{self as carry_mod, Edit, EditOp};
use gleanash_core::merge::{self, kind, DeviceDoc, FileInfo, FolderDoc, ItemDoc, MetaDoc, Tree, VaultDoc};
use gleanash_core::{hlc, Clock, Delta, Dot, Listing, Op, Record, Replica, Snapshot, VClock, Version};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Bumped when a call changes incompatibly (the loader checks it).
pub const API_VERSION: u32 = 1;

// ---------------------------------------------------------------- ABI

#[no_mangle]
pub extern "C" fn gl_alloc(len: usize) -> *mut u8 {
    let mut v = Vec::<u8>::with_capacity(len.max(1));
    let p = v.as_mut_ptr();
    std::mem::forget(v);
    p
}

/// # Safety
/// `p` must come from `gl_alloc(cap)` or be a result of `gl_call` with
/// `cap` = its length + 4.
#[no_mangle]
pub unsafe extern "C" fn gl_free(p: *mut u8, cap: usize) {
    drop(Vec::from_raw_parts(p, 0, cap.max(1)));
}

/// Free a secret handed out as `[ptr, len]` (`pqc.*`), zeroing it first.
///
/// # Safety
/// `p` must be a secret result of `pqc.*` with exactly this length.
#[no_mangle]
pub unsafe extern "C" fn gl_free_wipe(p: *mut u8, len: usize) {
    if p.is_null() || len == 0 {
        return;
    }
    let mut v = Vec::from_raw_parts(p, len, len);
    zeroize::Zeroize::zeroize(&mut v[..]);
    drop(v);
}

/// # Safety
/// Both inputs must come from `gl_alloc` with exactly these lengths; they
/// are freed here.
#[no_mangle]
pub unsafe extern "C" fn gl_call(op: *mut u8, op_len: usize, args: *mut u8, args_len: usize) -> *mut u8 {
    let op_v = Vec::from_raw_parts(op, op_len, op_len.max(1));
    let args_v = Vec::from_raw_parts(args, args_len, args_len.max(1));
    let out = call(std::str::from_utf8(&op_v).unwrap_or(""), std::str::from_utf8(&args_v).unwrap_or("null"));
    let mut buf = Vec::with_capacity(out.len() + 4);
    buf.extend_from_slice(&(out.len() as u32).to_le_bytes());
    buf.extend_from_slice(out.as_bytes());
    let mut b = buf.into_boxed_slice(); // capacity == length, as gl_free expects
    let p = b.as_mut_ptr();
    std::mem::forget(b);
    p
}

/// The whole API as one function (also what native tests call).
pub fn call(op: &str, args: &str) -> String {
    match dispatch(op, args) {
        Ok(s) => format!("{{\"ok\":{s}}}"),
        Err(f) => json!({"err": f.name, "msg": f.msg, "data": f.data}).to_string(),
    }
}

// ---------------------------------------------------------------- errors

/// A failed call: a stable name the JavaScript side switches on.
#[derive(Debug)]
pub struct Fail {
    pub name: String,
    pub msg: String,
    pub data: Value,
}

pub fn fail(name: &str, msg: impl Into<String>) -> Fail {
    Fail { name: name.into(), msg: msg.into(), data: Value::Null }
}

impl From<gleanash_core::Error> for Fail {
    fn from(e: gleanash_core::Error) -> Fail {
        use gleanash_core::Error as E;
        let msg = e.to_string();
        let (name, data) = match e {
            E::NeedFull => ("NeedFull", Value::Null),
            E::Gap => ("Gap", Value::Null),
            E::NeedRotation => ("NeedRotation", Value::Null),
            E::Collision(d) => ("Collision", json!(d)),
            E::Kind(id) => ("Kind", json!(id)),
            E::Malformed(m) => ("Malformed", json!(m)),
            E::Missing(d) => ("Missing", json!(d)),
            E::Digest { have, want } => ("Digest", json!({"have": have, "want": want})),
            E::Immutable(id) => ("Immutable", json!(id)),
            E::UnknownKey(k) => ("UnknownKey", json!(k)),
            E::NotDurable => ("NotDurable", Value::Null),
            E::Screened(d) => ("Screened", json!(d)),
        };
        Fail { name: name.into(), msg, data }
    }
}

impl From<serde_json::Error> for Fail {
    fn from(e: serde_json::Error) -> Fail {
        fail("BadArgs", e.to_string())
    }
}

type Res = Result<String, Fail>;

fn args<T: DeserializeOwned>(s: &str) -> Result<T, Fail> {
    Ok(serde_json::from_str(s)?)
}
fn out<T: serde::Serialize + ?Sized>(v: &T) -> Res {
    Ok(serde_json::to_string(v)?)
}

// ---------------------------------------------------------------- objects

/// A library copy: the replica, and the plaintexts JavaScript opened, by
/// dot, with the key id that sealed them (`None` = library key; plaintext
/// `None` = could not be opened).
pub struct Lib {
    pub rep: Replica,
    pub plain: HashMap<Dot, (Option<String>, Option<String>)>,
    /// The merged view kept up to date (`merge.changes`, P5).
    pub merger: merge::Merger,
    /// Records changed since the last `merge.changes`.
    pub dirty: BTreeSet<String>,
    /// Records that may have versions not opened yet, and the keys that was
    /// last checked for (`open.pending`; None: check every record).
    pub unread: BTreeSet<String>,
    pub unread_keys: Option<BTreeSet<String>>,
}

impl Lib {
    /// Records changed (by a commit, an applied delta or full reconcile).
    pub fn touch<'a>(&mut self, ids: impl IntoIterator<Item = &'a String>) {
        for id in ids {
            self.dirty.insert(id.clone());
            self.unread.insert(id.clone());
        }
    }
}

enum Obj {
    Lib(Box<Lib>),
    Clock(Clock),
}

#[derive(Default)]
struct Objs {
    next: u32,
    map: HashMap<u32, Obj>,
}

thread_local! {
    static OBJS: RefCell<Objs> = RefCell::new(Objs::default());
}

fn add(o: Obj) -> u32 {
    OBJS.with(|c| {
        let mut c = c.borrow_mut();
        c.next += 1;
        let h = c.next;
        c.map.insert(h, o);
        h
    })
}

/// Run `f` on library `h` (for other modules of this crate, e.g. sync).
pub fn with_lib<T>(h: u32, f: impl FnOnce(&mut Lib) -> Result<T, Fail>) -> Result<T, Fail> {
    OBJS.with(|c| match c.borrow_mut().map.get_mut(&h) {
        Some(Obj::Lib(l)) => f(l),
        _ => Err(fail("NoHandle", format!("no library {h}"))),
    })
}

fn with_clock<T>(h: u32, f: impl FnOnce(&mut Clock) -> Result<T, Fail>) -> Result<T, Fail> {
    OBJS.with(|c| match c.borrow_mut().map.get_mut(&h) {
        Some(Obj::Clock(k)) => f(k),
        _ => Err(fail("NoHandle", format!("no clock {h}"))),
    })
}

/// A library and a clock at once.
fn with_lib_clock<T>(h: u32, ch: u32, f: impl FnOnce(&mut Lib, &mut Clock) -> Result<T, Fail>) -> Result<T, Fail> {
    OBJS.with(|c| {
        let mut c = c.borrow_mut();
        let Some(Obj::Clock(mut clock)) = c.map.remove(&ch) else { return Err(fail("NoHandle", format!("no clock {ch}"))) };
        let r = match c.map.get_mut(&h) {
            Some(Obj::Lib(l)) => f(l, &mut clock),
            _ => Err(fail("NoHandle", format!("no library {h}"))),
        };
        c.map.insert(ch, Obj::Clock(clock));
        r
    })
}

// ---------------------------------------------------------------- dispatch

/// Route a call. New modules add an arm for their prefix.
pub fn dispatch(op: &str, a: &str) -> Res {
    let (module, name) = op.split_once('.').unwrap_or((op, ""));
    match module {
        "version" => out(&json!({"api": API_VERSION, "core": env!("CARGO_PKG_VERSION")})),
        "obj" => obj_op(name, a),
        "replica" => replica_op(name, a),
        "open" => open_op(name, a),
        "merge" => merge_op(name, a),
        "clock" => clock_op(name, a),
        "hlc" => hlc_op(name, a),
        "sync" => sync::sync_op(name, a),
        "member" => member::member_op(name, a),
        "rekey" => member::rekey_op(name, a),
        "admit" => member::admit_op(name, a),
        "keychain" => member::keychain_op(name, a),
        "carry" => member::carry_op(name, a),
        "docs" => member::docs_op(name, a),
        "pqc" => pqc::pqc_op(name, a),
        "taken" => taken_op(name, a),
        _ => Err(fail("UnknownOp", op)),
    }
}

#[derive(Deserialize)]
struct H {
    h: u32,
}

fn obj_op(name: &str, a: &str) -> Res {
    match name {
        "free" => {
            let H { h } = args(a)?;
            let had = OBJS.with(|c| c.borrow_mut().map.remove(&h).is_some());
            out(&had)
        }
        "count" => out(&OBJS.with(|c| c.borrow().map.len())),
        _ => Err(fail("UnknownOp", format!("obj.{name}"))),
    }
}

// ---------------------------------------------------------------- replica

fn new_lib(rep: Replica) -> u32 {
    add(Obj::Lib(Box::new(Lib { rep, plain: HashMap::new(), merger: merge::Merger::new(), dirty: BTreeSet::new(), unread: BTreeSet::new(), unread_keys: None })))
}

fn dots_of(r: Option<&Record>) -> Vec<Dot> {
    r.map(|r| r.vers.iter().map(|x| x.dot.clone()).collect()).unwrap_or_default()
}

fn replica_op(name: &str, a: &str) -> Res {
    match name {
        "new" => {
            #[derive(Deserialize)]
            struct A {
                lib: String,
                device: String,
                tomb_cap: Option<usize>,
            }
            let A { lib, device, tomb_cap } = args(a)?;
            if lib.is_empty() || device.is_empty() {
                return Err(fail("BadArgs", "empty library or device id"));
            }
            let mut r = Replica::new(lib, device);
            if let Some(c) = tomb_cap {
                r.set_tomb_cap(c);
            }
            out(&json!({"h": new_lib(r)}))
        }
        "restore" => {
            #[derive(Deserialize)]
            struct A {
                snapshot: Snapshot,
                tomb_cap: Option<usize>,
            }
            let A { snapshot, tomb_cap } = args(a)?;
            let r = Replica::restore_owned(snapshot, tomb_cap.unwrap_or(gleanash_core::DEFAULT_TOMB_CAP))?;
            out(&json!({"h": new_lib(r)}))
        }
        // §13.4: back in the epoch of a frozen replica (the text of
        // `replica.freeze`), under the fresh id `device` of that epoch.
        "thaw" => {
            #[derive(Deserialize)]
            struct A {
                frozen: String,
                device: String,
            }
            let A { frozen, device } = args(a)?;
            let (r, was) = Replica::thaw(&frozen, &device, gleanash_core::DEFAULT_TOMB_CAP)?;
            let v = r.vector().clone();
            out(&json!({"h": new_lib(r), "was": was, "v": v}))
        }
        _ => {
            // Everything else works on an existing library.
            let H { h } = args(a)?;
            with_lib(h, |l| replica_call(l, name, a))
        }
    }
}

/// One op's plaintexts for the own-edit log (`replica.commit` `plains`).
#[derive(Deserialize, Default)]
#[serde(default)]
struct PlainArg {
    /// What the log diffs against (a merged entry's write without the
    /// user's change); absent: the record's merged plaintext here.
    before: Option<String>,
    /// The plaintext a put writes.
    after: Option<String>,
    /// Entries to log instead of a diff (an intent; empty: none).
    instead: Option<Vec<EditOp>>,
}

/// The merged plaintext of a live record from the opened versions (the
/// desktop's `Session::merged_plain`); None when not all of it is open, and
/// for vault and member records (write-once).
fn merged_plain(l: &Lib, r: &Record) -> Option<String> {
    let mut open = opener(l);
    match r.kind.as_str() {
        kind::ITEM => serde_json::to_string(&merge::merge_item(&merge::decode::<ItemDoc>(r, &mut open)?)?).ok(),
        kind::FOLDER => serde_json::to_string(&merge::merge_folder(&merge::decode::<FolderDoc>(r, &mut open)?)?).ok(),
        kind::VAULT | gleanash_core::MEMBER => None,
        _ => serde_json::to_string(&merge::merge_meta(&merge::decode::<MetaDoc>(r, &mut open)?)?.0).ok(),
    }
}

fn replica_call(l: &mut Lib, name: &str, a: &str) -> Res {
    let rep = &mut l.rep;
    match name {
        "snapshot" => out(&rep.snapshot()),
        // §13.4: what to keep of an epoch left, as the desktop writes it
        // (the raw text; "null" when the replica does not hold the base).
        "freeze" => Ok(rep.freeze().unwrap_or_else(|| "null".to_string())),
        "info" => out(&json!({
            "lib": rep.lib_id(), "device": rep.device(), "counter": rep.counter(), "v": rep.vector(), "h": rep.horizon(),
            "digest": rep.digest(), "gated": rep.is_gated(), "durable": rep.durable(), "exposable": rep.exposable(),
            "needs_rotation": rep.needs_rotation(), "tombs": rep.tomb_count(), "records": rep.records().count(),
        })),
        "set_gated" => {
            #[derive(Deserialize)]
            struct A {
                on: bool,
            }
            rep.set_gated(args::<A>(a)?.on);
            out(&rep.durable())
        }
        "mark_durable" => {
            #[derive(Deserialize)]
            struct A {
                n: u64,
            }
            rep.mark_durable(args::<A>(a)?.n);
            out(&rep.durable())
        }
        // "Recently deleted": the store keeps
        // the last live versions of records that die (web/js/1a-store.js).
        "track_deaths" => {
            #[derive(Deserialize)]
            struct A {
                on: bool,
            }
            rep.track_deaths(args::<A>(a)?.on);
            out(&true)
        }
        "take_deaths" => {
            let deaths = rep.take_deaths();
            let v: Vec<Value> = deaths.iter().filter(|r| r.kind == kind::ITEM || r.kind == kind::FOLDER).map(|r| json!({"id": r.id, "kind": r.kind, "vers": r.vers})).collect();
            out(&v)
        }
        "set_tomb_cap" => {
            #[derive(Deserialize)]
            struct A {
                cap: usize,
            }
            rep.set_tomb_cap(args::<A>(a)?.cap);
            out(&rep.tomb_count())
        }
        "commit" => {
            #[derive(Deserialize)]
            struct A {
                ops: Vec<Op>,
                /// Record id → the dots of the versions the ops were built on.
                /// Anything else there now (a remote change slipped in while
                /// JavaScript was sealing) refuses the commit: `Changed`.
                #[serde(default)]
                expect: BTreeMap<String, Vec<Dot>>,
                /// The own-edit log (§13.4): per op (same order), what it was
                /// built on and what it writes; absent: nothing is logged
                /// (tests, the issuer's link write). The entries come back in
                /// `log`, to be journaled with the commit in one unit.
                plains: Option<Vec<PlainArg>>,
            }
            let A { ops, expect, plains } = args(a)?;
            let mut changed = vec![];
            for (id, want) in &expect {
                let mut have = dots_of(rep.record(id));
                let mut want = want.clone();
                have.sort();
                want.sort();
                if have != want {
                    changed.push(id.clone());
                }
            }
            if !changed.is_empty() {
                return Err(Fail { name: "Changed".into(), msg: format!("changed meanwhile: {changed:?}"), data: json!(changed) });
            }
            // What each op replaces, read before the commit changes it.
            let seen: Vec<(String, Vec<Dot>, Option<String>)> = match &plains {
                None => vec![],
                Some(ps) => ops
                    .iter()
                    .enumerate()
                    .map(|(i, op)| {
                        let id = match op {
                            Op::Put { id, .. } | Op::Delete { id } => id,
                        };
                        let r = l.rep.record(id).filter(|r| r.is_live());
                        let given = ps.get(i).and_then(|p| p.before.clone());
                        let wants_merged = matches!(op, Op::Put { .. }) && given.is_none() && ps.get(i).is_some_and(|p| p.instead.is_none());
                        let before = r.and_then(|r| given.or_else(|| if wants_merged { merged_plain(l, r) } else { None }));
                        (r.map(|r| r.kind.clone()).unwrap_or_default(), dots_of(r), before)
                    })
                    .collect(),
            };
            let rep = &mut l.rep;
            let before = rep.counter();
            let known = rep.vector().clone();
            let dots = rep.commit(&ops)?;
            let mut log: Vec<Edit> = vec![];
            if let Some(ps) = &plains {
                for (i, (op, dot)) in ops.iter().zip(&dots).enumerate() {
                    let Some(dot) = dot else { continue };
                    let p = ps.get(i);
                    let (knd, seen_dots, before) = &seen[i];
                    let (id, k) = match op {
                        Op::Put { id, kind, .. } => (id, kind.clone()),
                        Op::Delete { id } => (id, knd.clone()),
                    };
                    if let Some(ins) = p.and_then(|p| p.instead.as_ref()) {
                        log.extend(ins.iter().map(|o| Edit { id: id.clone(), kind: k.clone(), dot: dot.clone(), op: o.clone() }));
                        continue;
                    }
                    match op {
                        Op::Put { .. } => {
                            if let Some(after) = p.and_then(|p| p.after.as_deref()) {
                                log.extend(carry_mod::edits_of(id, &k, dot, before.as_deref(), after));
                            }
                        }
                        Op::Delete { .. } => log.push(carry_mod::delete_edit(id, &k, dot, seen_dots, &known)),
                    }
                }
            }
            let res = out(&json!({"dots": dots, "before": before, "counter": rep.counter(), "device": rep.device(), "log": log}));
            let ids: Vec<String> = ops.iter().zip(&dots).filter(|(_, d)| d.is_some()).map(|(op, _)| match op {
                Op::Put { id, .. } | Op::Delete { id } => id.clone(),
            }).collect();
            l.touch(&ids);
            res
        }
        "hello" => out(&json!({"lib": rep.lib_id(), "device": rep.device(), "v": rep.hello_vector(), "h": rep.horizon(), "digest": rep.exposed_digest()})),
        "peer_saw_more" => {
            #[derive(Deserialize)]
            struct A {
                v: VClock,
            }
            out(&rep.peer_saw_more(&args::<A>(a)?.v))
        }
        "delta_for" => {
            #[derive(Deserialize)]
            struct A {
                v: VClock,
            }
            out(&rep.delta_for(&args::<A>(a)?.v)?)
        }
        "apply_delta" => {
            #[derive(Deserialize)]
            struct A {
                delta: Delta,
                #[serde(default)]
                replay: bool,
            }
            let A { delta, replay } = args(a)?;
            // `replay`: a unit of this store's own journal, applied once
            // already after the epoch guard of its time (`Replica::replaying`).
            let ap = if replay { rep.replaying(|r| r.apply_delta(&delta))? } else { rep.apply_delta(&delta)? };
            l.touch(&ap.changed);
            out(&json!({"changed": ap.changed, "rotate": ap.rotate}))
        }
        "listing" => out(&rep.listing()?),
        "full_wants" => {
            #[derive(Deserialize)]
            struct A {
                listing: Listing,
            }
            out(&rep.full_wants(&args::<A>(a)?.listing))
        }
        "fetch" => {
            #[derive(Deserialize)]
            struct A {
                dots: Vec<Dot>,
            }
            out(&rep.fetch(&args::<A>(a)?.dots)?)
        }
        "apply_full" => {
            #[derive(Deserialize)]
            struct A {
                listing: Listing,
                #[serde(default)]
                fetched: Vec<Record>,
                #[serde(default)]
                replay: bool,
            }
            let A { listing, fetched, replay } = args(a)?;
            let ap = if replay { rep.replaying(|r| r.apply_full(&listing, &fetched))? } else { rep.apply_full(&listing, &fetched)? };
            l.touch(&ap.changed);
            out(&json!({"changed": ap.changed, "rotate": ap.rotate}))
        }
        "restore_lost" => {
            #[derive(Deserialize)]
            struct A {
                listing: Listing,
                #[serde(default)]
                fetched: Vec<Record>,
                #[serde(default)]
                replay: bool,
            }
            let A { listing, fetched, replay } = args(a)?;
            let ap = if replay { rep.replaying(|r| r.restore_lost(&listing, &fetched))? } else { rep.restore_lost(&listing, &fetched)? };
            l.touch(&ap.changed);
            out(&json!({"changed": ap.changed, "rotate": ap.rotate}))
        }
        "rotate" => {
            #[derive(Deserialize)]
            struct A {
                device: String,
            }
            rep.rotate(args::<A>(a)?.device)?;
            out(&json!({"device": rep.device(), "counter": rep.counter()}))
        }
        "record" => {
            #[derive(Deserialize)]
            struct A {
                id: String,
            }
            out(&rep.record(&args::<A>(a)?.id))
        }
        "ids" => {
            #[derive(Deserialize)]
            struct A {
                kind: Option<String>,
                #[serde(default)]
                live: bool,
            }
            let A { kind, live } = args(a)?;
            let ids: Vec<&str> = rep.records().filter(|r| kind.as_deref().map_or(true, |k| r.kind == k) && (!live || r.is_live())).map(|r| r.id.as_str()).collect();
            out(&ids)
        }
        "recompute_digest" => out(&rep.recompute_digest().hex()),
        "set_epoch" => {
            #[derive(Deserialize)]
            struct A {
                epoch: u32,
                #[serde(default)]
                cuts: BTreeMap<u32, VClock>,
                /// Fingerprints of the path (G4); none: a store from before them.
                #[serde(default)]
                fps: BTreeMap<u32, String>,
            }
            let A { epoch, cuts, fps } = args(a)?;
            rep.set_epoch(epoch, fps, cuts);
            out(&json!({"epoch": rep.epoch(), "fp": rep.fp_of(rep.epoch()), "digest": rep.digest()}))
        }
        // After replaying the journal: held tombs the epoch guard refuses
        // (G1; none unless the library took one before epoch 0 screened tombs).
        "drop_inadmissible_tombs" => out(&json!({"dropped": rep.drop_inadmissible_tombs()})),
        _ => Err(fail("UnknownOp", format!("replica.{name}"))),
    }
}

// ---------------------------------------------------------------- decryption hand-off

#[derive(Deserialize)]
struct KeysArg {
    h: u32,
    /// Opened folder passwords (vault record ids); the library key is implied.
    #[serde(default)]
    keys: BTreeSet<String>,
}

fn open_op(name: &str, a: &str) -> Res {
    match name {
        "pending" => {
            #[derive(Deserialize)]
            struct A {
                #[serde(flatten)]
                k: KeysArg,
                limit: Option<usize>,
            }
            let A { k, limit } = args(a)?;
            with_lib(k.h, |l| {
                // Only records changed since they were last found all opened
                // (every record again when the keys differ from last time).
                if l.unread_keys.as_ref() != Some(&k.keys) {
                    l.unread = l.rep.records().filter(|r| r.is_live()).map(|r| r.id.clone()).collect();
                    l.unread_keys = Some(k.keys.clone());
                }
                let mut list = vec![];
                let mut done = vec![];
                'all: for id in &l.unread {
                    let Some(r) = l.rep.record(id).filter(|r| r.is_live()) else {
                        done.push(id.clone());
                        continue;
                    };
                    let mut left = false;
                    for x in &r.vers {
                        if l.plain.contains_key(&x.dot) || x.k.as_ref().is_some_and(|kid| !k.keys.contains(kid)) {
                            continue;
                        }
                        left = true;
                        list.push(json!({"id": r.id, "kind": r.kind, "dot": x.dot, "v": x.v, "k": x.k, "e": x.e}));
                        if limit.is_some_and(|n| list.len() >= n) {
                            break 'all;
                        }
                    }
                    if !left {
                        done.push(id.clone());
                    }
                }
                for id in done {
                    l.unread.remove(&id);
                }
                out(&list)
            })
        }
        "provide" => {
            #[derive(Deserialize)]
            struct Item {
                dot: Dot,
                plain: Option<String>,
            }
            #[derive(Deserialize)]
            struct A {
                h: u32,
                items: Vec<Item>,
            }
            let A { h, items } = args(a)?;
            with_lib(h, |l| {
                // Only versions that exist; the key id comes from the replica, not the caller.
                let found: Vec<(Dot, Option<String>, Option<String>)> = items.into_iter().filter_map(|it| l.rep.version(&it.dot).map(|(_, x)| x.k.clone()).map(|k| (it.dot, k, it.plain))).collect();
                let n = found.len();
                for (d, k, p) in found {
                    l.plain.insert(d, (k, p));
                }
                out(&n)
            })
        }
        "forget" => {
            #[derive(Deserialize)]
            struct A {
                h: u32,
                /// Forget what these keys opened; absent = forget everything.
                keys: Option<BTreeSet<String>>,
            }
            let A { h, keys } = args(a)?;
            with_lib(h, |l| {
                let before = l.plain.len();
                match keys {
                    Some(ks) => l.plain.retain(|_, (k, _)| !k.as_ref().is_some_and(|k| ks.contains(k))),
                    None => l.plain.clear(),
                }
                l.unread_keys = None; // list again at the next `open.pending`
                out(&(before - l.plain.len()))
            })
        }
        "count" => {
            let H { h } = args(a)?;
            with_lib(h, |l| out(&l.plain.len()))
        }
        _ => Err(fail("UnknownOp", format!("open.{name}"))),
    }
}

fn opener(l: &Lib) -> impl FnMut(&Record, &Version) -> Option<String> + '_ {
    move |_, x| l.plain.get(&x.dot).and_then(|(_, p)| p.clone())
}

/// Versions of `r` that `keys` can open but JavaScript has not opened yet.
fn unopened(l: &Lib, r: &Record, keys: &BTreeSet<String>) -> Vec<Dot> {
    r.vers.iter().filter(|x| x.k.as_ref().map_or(true, |k| keys.contains(k)) && !l.plain.contains_key(&x.dot)).map(|x| x.dot.clone()).collect()
}

fn need_open(dots: Vec<Dot>) -> Fail {
    Fail { name: "NeedOpen".into(), msg: format!("{} versions not opened yet (open.pending / open.provide)", dots.len()), data: json!(dots) }
}

// ---------------------------------------------------------------- merge

fn folder_docs(l: &Lib) -> Result<BTreeMap<String, (FolderDoc, usize)>, Fail> {
    let mut need = vec![];
    let mut out = BTreeMap::new();
    let none = BTreeSet::new();
    for r in l.rep.records().filter(|r| r.is_live() && r.kind == kind::FOLDER) {
        let miss = unopened(l, r, &none);
        if !miss.is_empty() {
            need.extend(miss);
            continue;
        }
        if let Some(d) = merge::decode::<FolderDoc>(r, &mut opener(l)).and_then(|s| merge::merge_folder(&s)) {
            out.insert(r.id.clone(), (d, r.vers.len()));
        }
    }
    if need.is_empty() {
        Ok(out)
    } else {
        Err(need_open(need))
    }
}

/// The merged item; `NeedOpen` / `Locked` when its siblings cannot all be read.
fn item_doc(l: &Lib, id: &str, keys: &BTreeSet<String>) -> Result<ItemDoc, Fail> {
    let r = l.rep.record(id).filter(|r| r.is_live() && r.kind == kind::ITEM).ok_or_else(|| fail("NoItem", id))?;
    if !merge::readable(&r.vers, keys) {
        return Err(Fail { name: "Locked".into(), msg: format!("{id} needs a folder password"), data: json!(merge::missing_keys(&r.vers, keys)) });
    }
    let miss = unopened(l, r, keys);
    if !miss.is_empty() {
        return Err(need_open(miss));
    }
    merge::decode::<ItemDoc>(r, &mut opener(l)).and_then(|s| merge::merge_item(&s)).ok_or_else(|| fail("Broken", format!("{id} cannot be opened")))
}

/// The key an item with these folders must be sealed with (as the desktop).
fn key_for(tree: &Tree, doc: &ItemDoc) -> Option<String> {
    let fs: Vec<String> = doc.folder_list().into_iter().filter(|f| tree.folders.contains_key(f)).collect();
    tree.key_of(&fs)
}

/// One record write for JavaScript to seal and commit (`doc` sealed with
/// `key`: a vault record id, or the library key for null), or a delete.
#[derive(serde::Serialize)]
struct OutOp {
    id: String,
    kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    doc: Option<String>,
    key: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    delete: bool,
    /// Dots the write is based on (`replica.commit` `expect`).
    base: Vec<Dot>,
    /// The plaintext the own-edit log diffs this write against instead of
    /// the record's own merged document (§13.4; `replica.commit` `plains`):
    /// a merged entry's write without the user's change, so fields the
    /// record got from the entry's other records are not logged as mine.
    #[serde(skip_serializing_if = "Option::is_none")]
    before: Option<String>,
    /// Log these entries for the write instead of a diff (the tidy intent;
    /// empty: nothing).
    #[serde(skip_serializing_if = "Option::is_none")]
    instead: Option<Vec<EditOp>>,
}

fn put_op(l: &Lib, id: &str, knd: &str, doc: &impl serde::Serialize, key: Option<String>) -> Result<OutOp, Fail> {
    Ok(OutOp { id: id.into(), kind: knd.into(), doc: Some(serde_json::to_string(doc)?), key, delete: false, base: dots_of(l.rep.record(id)), before: None, instead: None })
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Patch {
    name: Option<String>,
    star: Option<u8>,
    annotation: Option<String>,
    url: Option<String>,
    /// The whole tag list (as the desktop's patch).
    tags: Option<Vec<String>>,
    add_tags: Vec<String>,
    remove_tags: Vec<String>,
    /// The whole folder list (only existing folders are added).
    folders: Option<Vec<String>>,
    add_folder: Option<String>,
    remove_folder: Option<String>,
    /// Several folders at once (the picker's adds and removes, never the
    /// whole list: another device may have changed it meanwhile).
    add_folders: Vec<String>,
    remove_folders: Vec<String>,
    /// The context of an add whose file is already in the library
    /// (`dedupe::apply_add`): folders, tags, address; leaves the trash.
    add: Option<AddCtx>,
    /// Only in this folder ("" = in none).
    move_folder: Option<String>,
    trash: Option<bool>,
    /// Fill in the file of an address-only item (ignored if it has one).
    file: Option<FileInfo>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct AddCtx {
    folders: Vec<String>,
    tags: Vec<String>,
    url: String,
}

fn apply_patch(d: &mut ItemDoc, p: &Patch, exists: &dyn Fn(&str) -> bool, c: &mut Clock, now: u64) {
    for f in p.add_folders.iter().filter(|f| exists(f)) {
        if !d.folder_list().contains(f) {
            d.add_folder(f, c, now);
        }
    }
    for f in &p.remove_folders {
        d.remove_folder(f, c, now);
    }
    if let Some(a) = &p.add {
        let fs: Vec<String> = a.folders.iter().filter(|f| exists(f)).cloned().collect();
        dedupe::apply_add(d, &fs, &a.tags, &a.url, c, now);
    }
    if let Some(n) = &p.name {
        if !n.trim().is_empty() && n.trim() != d.name {
            d.set_name(n.trim(), c, now);
        }
    }
    if let Some(s) = p.star {
        if s.min(5) != d.star {
            d.set_star(s, c, now);
        }
    }
    if let Some(a) = &p.annotation {
        if *a != d.annotation {
            d.set_annotation(a, c, now);
        }
    }
    if let Some(u) = &p.url {
        if u.trim() != d.url {
            d.set_url(u.trim(), c, now);
        }
    }
    if let Some(t) = &p.tags {
        let want: Vec<String> = t.iter().map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect();
        for x in d.tag_list() {
            if !want.contains(&x) {
                d.remove_tag(&x, c, now);
            }
        }
        let have = d.tag_list();
        for x in &want {
            if !have.contains(x) {
                d.add_tag(x, c, now);
            }
        }
    }
    for t in p.add_tags.iter().map(|x| x.trim()).filter(|x| !x.is_empty()) {
        if !d.tag_list().iter().any(|x| x == t) {
            d.add_tag(t, c, now);
        }
    }
    for t in &p.remove_tags {
        d.remove_tag(t, c, now);
    }
    if let Some(fs) = &p.folders {
        for x in d.folder_list() {
            if !fs.contains(&x) {
                d.remove_folder(&x, c, now);
            }
        }
        let have = d.folder_list();
        for x in fs.iter().filter(|x| exists(x)) {
            if !have.contains(x) {
                d.add_folder(x, c, now);
            }
        }
    }
    if let Some(f) = &p.add_folder {
        if exists(f) && !d.folder_list().contains(f) {
            d.add_folder(f, c, now);
        }
    }
    if let Some(f) = &p.remove_folder {
        d.remove_folder(f, c, now);
    }
    if let Some(f) = &p.move_folder {
        for x in d.folder_list() {
            if &x != f {
                d.remove_folder(&x, c, now);
            }
        }
        if !f.is_empty() && exists(f) && !d.folder_list().contains(f) {
            d.add_folder(f, c, now);
        }
    }
    if let Some(on) = p.trash {
        if on != (d.deleted > 0) {
            d.set_trashed(on, c, now);
        }
    }
    if let Some(f) = &p.file {
        if d.file.fk.is_empty() {
            d.set_file(f.clone(), c, now);
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "a", rename_all = "snake_case")]
enum Action {
    Create {
        id: String,
        name: String,
        #[serde(default)]
        parent: Option<String>,
    },
    Update {
        id: String,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        color: Option<String>,
        /// New parent; "" = top level; absent = unchanged.
        #[serde(default)]
        parent: Option<String>,
    },
    /// Sub-folders move one level up; items stay (their membership is ignored).
    Delete { id: String },
    /// Set or change the password: `kid` is a new vault record, `vault` its
    /// plaintext (made by JavaScript: salt, iter, lock check).
    Lock { id: String, kid: String, vault: VaultDoc },
    Unlock { id: String },
}

fn merge_op(name: &str, a: &str) -> Res {
    match name {
        // Pure helpers (no handle).
        "readable" | "missing_keys" | "access" => {
            #[derive(Deserialize)]
            struct A {
                vers: Vec<Version>,
                #[serde(default)]
                keys: BTreeSet<String>,
                key: Option<String>,
                /// Every lock above (`Tree::locks_of`; default: `key`) and every
                /// folder's current password (default: none), C1–C3.
                locks: Option<BTreeSet<String>>,
                #[serde(default)]
                current: BTreeSet<String>,
            }
            let A { vers, keys, key, locks, current } = args(a)?;
            let locks = locks.unwrap_or_else(|| key.iter().cloned().collect());
            match name {
                "readable" => out(&merge::readable(&vers, &keys)),
                "missing_keys" => out(&merge::missing_keys(&vers, &keys)),
                _ => out(&match merge::access(&vers, key.as_deref(), &locks, &keys, &current) {
                    merge::Access::Hidden => json!({"access": "hidden"}),
                    merge::Access::Visible => json!({"access": "visible"}),
                    merge::Access::Reseal { key } => json!({"access": "reseal", "key": key}),
                }),
            }
        }
        // The identity of a file key in acknowledgments (blob_have.fk, A11).
        "file_key_id" => {
            #[derive(Deserialize)]
            struct A {
                fk: String,
            }
            out(&gleanash_core::file_key_id(&args::<A>(a)?.fk))
        }
        "tree" => {
            #[derive(Deserialize)]
            struct A {
                folders: BTreeMap<String, FolderDoc>,
            }
            let A { folders } = args(a)?;
            let m: BTreeMap<String, (FolderDoc, usize)> = folders.into_iter().map(|(k, d)| (k, (d, 1))).collect();
            out(&Tree::build(&m))
        }
        "content_hash" => {
            // The reference content hash of bytes (standard base64 in `b64`),
            // to check the page's crypto.subtle result against.
            #[derive(Deserialize)]
            struct A {
                b64: String,
            }
            let A { b64 } = args(a)?;
            let bytes = gleanash_core::sha256::b64d(&b64).ok_or_else(|| fail("Base64", "bad base64"))?;
            out(&dedupe::content_hash(&bytes))
        }
        "merge_entry" => {
            // Merge plaintexts of several records as one entry: {members: [[id, doc], …]}.
            #[derive(Deserialize)]
            struct A {
                members: Vec<(String, ItemDoc)>,
            }
            let A { members } = args(a)?;
            let refs: Vec<(&str, &ItemDoc)> = members.iter().map(|(i, d)| (i.as_str(), d)).collect();
            out(&dedupe::merge_entry(&refs))
        }
        "merge_docs" => {
            // Merge plaintexts given directly: {kind, sibs: [[dot, doc], …]}.
            #[derive(Deserialize)]
            struct A {
                kind: String,
                sibs: Vec<(Dot, Value)>,
            }
            let A { kind: k, sibs } = args(a)?;
            fn typed<T: DeserializeOwned>(s: Vec<(Dot, Value)>) -> Result<Vec<(Dot, T)>, Fail> {
                s.into_iter().map(|(d, v)| Ok((d, serde_json::from_value(v)?))).collect()
            }
            match k.as_str() {
                kind::ITEM => out(&merge::merge_item(&typed(sibs)?)),
                kind::FOLDER => out(&merge::merge_folder(&typed(sibs)?)),
                _ => out(&merge::merge_meta(&typed(sibs)?).map(|(m, c)| json!({"doc": m, "contested": c}))),
            }
        }
        _ => {
            let H { h } = args(a)?;
            merge_call(h, name, a)
        }
    }
}

// ---------------------------------------------------------------- taken

/// The date-taken explorer (`gleanash_core::taken`): one call per step, stateless.
///
/// The caller sends the prefix (`b64`, the first `min(len, 64 KiB)` bytes)
/// and every chunk it has read so far (`reads`: `{offset, b64}`), plus the
/// offset answer (`offset`, minutes east) once the explorer asked for it.
/// This call rebuilds the explorer, replays those reads and answers with the
/// next step:
/// - `{"need": {"offset": u64, "len": u32}}`: read that range and send it in
///   `reads` next time;
/// - `{"need_offset": i64}`: the UTC instant (ms) whose local offset is asked
///   for; send `offset` next time;
/// - `{"done": {"taken": i64, "taken_off": i16?} | null}`: the answer.
fn taken_op(name: &str, a: &str) -> Res {
    match name {
        "probe" => {
            #[derive(Deserialize)]
            struct Read {
                offset: u64,
                b64: String,
            }
            #[derive(Deserialize)]
            struct A {
                len: u64,
                now: i64,
                /// The prefix: the first `min(len, 64 KiB)` bytes of the file.
                b64: String,
                /// The chunks read so far in answer to `need`.
                #[serde(default)]
                reads: Vec<Read>,
                /// The local UTC offset in minutes east at the instant of a
                /// previous `need_offset`.
                #[serde(default)]
                offset: Option<i16>,
            }
            let A { len, now, b64, reads, offset } = args(a)?;
            let b64d = |s: &str| gleanash_core::sha256::b64d(s).ok_or_else(|| fail("Base64", "bad base64"));
            let prefix = b64d(&b64)?;
            let mut chunks = Vec::with_capacity(reads.len());
            for r in &reads {
                chunks.push((r.offset, b64d(&r.b64)?));
            }
            let mut ex = gleanash_core::taken::Explorer::new(&prefix, len, now);
            for _ in 0..64 {
                match ex.step() {
                    gleanash_core::taken::Step::Need { offset: at, len: n } => {
                        if let Some((_, bytes)) = chunks.iter().find(|(off, _)| *off == at) {
                            ex.feed(bytes);
                        } else {
                            return out(&json!({"need": {"offset": at, "len": n}}));
                        }
                    }
                    gleanash_core::taken::Step::NeedOffset { utc_ms } => match offset {
                        Some(min) => ex.feed_offset(min),
                        None => return out(&json!({"need_offset": utc_ms})),
                    },
                    gleanash_core::taken::Step::Done(t) => return out(&json!({"done": t})),
                }
            }
            Err(fail("TooManySteps", "the explorer did not finish"))
        }
        _ => Err(fail("UnknownOp", format!("taken.{name}"))),
    }
}

fn merge_call(h: u32, name: &str, a: &str) -> Res {
    match name {
        "view" => {
            let KeysArg { keys, .. } = args(a)?;
            with_lib(h, |l| view(l, &keys))
        }
        "changes" => {
            #[derive(Deserialize)]
            struct A {
                #[serde(flatten)]
                k: KeysArg,
                /// Send every item and the whole tree and meta (the page lost its copy).
                #[serde(default)]
                all: bool,
            }
            let A { k, all } = args(a)?;
            with_lib(h, |l| changes(l, &k.keys, all))
        }
        // "Recently deleted": kept versions
        // (opened by JavaScript: `plains`, one per version, null where it
        // could not) merged into one document; with `clock`, the write that
        // brings each back (a put after the delete, out of the trash, sealed
        // with the key its folders need today). Records alive again are skipped.
        "kept" => {
            #[derive(Deserialize)]
            struct K {
                id: String,
                kind: String,
                vers: Vec<Version>,
                plains: Vec<Option<String>>,
            }
            #[derive(Deserialize)]
            struct A {
                items: Vec<K>,
                #[serde(default)]
                clock: Option<u32>,
                #[serde(default)]
                now: u64,
            }
            let A { items, clock, now } = args(a)?;
            let docs = |k: &K| -> Option<Value> {
                let r = Record { id: k.id.clone(), kind: k.kind.clone(), vers: k.vers.clone(), tombs: vec![] };
                let mut open = |_: &Record, v: &Version| k.vers.iter().position(|x| x.dot == v.dot).and_then(|i| k.plains.get(i).cloned().flatten());
                match k.kind.as_str() {
                    kind::ITEM => merge::decode::<ItemDoc>(&r, &mut open).and_then(|s| merge::merge_item(&s)).map(|d| json!(d)),
                    kind::FOLDER => merge::decode::<FolderDoc>(&r, &mut open).and_then(|s| merge::merge_folder(&s)).map(|d| json!(d)),
                    _ => None,
                }
            };
            match clock {
                None => out(&items.iter().map(|k| json!({"id": k.id, "kind": k.kind, "doc": docs(k)})).collect::<Vec<_>>()),
                Some(ch) => with_lib_clock(h, ch, |l, c| {
                    let tree = Tree::build(&folder_docs(l)?);
                    let mut ops = vec![];
                    for k in &items {
                        if l.rep.record(&k.id).is_some_and(|r| r.is_live()) {
                            continue;
                        }
                        let Some(d) = docs(k) else { return Err(fail("Locked", format!("{} cannot be opened here", k.id))) };
                        if k.kind == kind::ITEM {
                            let mut doc: ItemDoc = serde_json::from_value(d)?;
                            if doc.deleted != 0 {
                                doc.set_trashed(false, c, now);
                            }
                            let key = key_for(&tree, &doc);
                            ops.push(put_op(l, &k.id, kind::ITEM, &doc, key)?);
                        } else {
                            let doc: FolderDoc = serde_json::from_value(d)?;
                            ops.push(put_op(l, &k.id, kind::FOLDER, &doc, None)?);
                        }
                    }
                    out(&json!({"ops": ops}))
                }),
            }
        }
        "doc" => {
            #[derive(Deserialize)]
            struct A {
                id: String,
            }
            let A { id } = args(a)?;
            with_lib(h, |l| {
                let Some(r) = l.rep.record(&id).filter(|r| r.is_live()) else { return out(&Value::Null) };
                let doc = match r.kind.as_str() {
                    kind::ITEM => merge::decode::<ItemDoc>(r, &mut opener(l)).and_then(|s| merge::merge_item(&s)).map(|d| json!(d)),
                    kind::FOLDER => merge::decode::<FolderDoc>(r, &mut opener(l)).and_then(|s| merge::merge_folder(&s)).map(|d| json!(d)),
                    kind::VAULT => merge::decode::<VaultDoc>(r, &mut opener(l)).and_then(|s| s.into_iter().min_by(|a, b| a.0.cmp(&b.0))).map(|d| json!(d.1)),
                    _ => merge::decode::<MetaDoc>(r, &mut opener(l)).and_then(|s| merge::merge_meta(&s)).map(|d| json!(d.0)),
                };
                out(&doc)
            })
        }
        "new_item" => {
            #[derive(Deserialize)]
            struct A {
                clock: u32,
                now: u64,
                id: String,
                name: String,
                #[serde(default)]
                file: FileInfo,
                #[serde(default)]
                folders: Vec<String>,
                #[serde(default)]
                tags: Vec<String>,
                #[serde(default)]
                url: String,
                #[serde(default)]
                annotation: String,
            }
            let A { clock, now, id, name, file, folders, tags, url, annotation } = args(a)?;
            with_lib_clock(h, clock, |l, c| {
                if l.rep.record(&id).is_some() {
                    return Err(fail("Exists", id));
                }
                let tree = Tree::build(&folder_docs(l)?);
                let mut d = ItemDoc::new(&name, file, c, now);
                for f in folders.iter().filter(|f| tree.folders.contains_key(*f)) {
                    d.add_folder(f, c, now);
                }
                for t in tags.iter().map(|t| t.trim()).filter(|t| !t.is_empty()) {
                    d.add_tag(t, c, now);
                }
                if !url.trim().is_empty() {
                    d.set_url(url.trim(), c, now);
                }
                if !annotation.is_empty() {
                    d.set_annotation(&annotation, c, now);
                }
                let key = key_for(&tree, &d);
                out(&put_op(l, &id, kind::ITEM, &d, key)?)
            })
        }
        "add_clip" => {
            // A clip of a video (the desktop's
            // `Session::add_clip`, one `gleanash_core::clip::plan` for both):
            // the page's view must be current (`merge.changes`) and has sealed
            // the clip's preview (if any) under `fk` as record `id` already.
            #[derive(Deserialize)]
            struct P {
                width: u32,
                height: u32,
                #[serde(default)]
                palette: Vec<[u8; 3]>,
                #[serde(default)]
                palette_w: Vec<u8>,
            }
            #[derive(Deserialize)]
            struct A {
                clock: u32,
                now: u64,
                #[serde(default)]
                keys: BTreeSet<String>,
                /// The new record's id and its preview's file key (new, random).
                id: String,
                fk: String,
                /// The item the clip is made from (any record of its entry) and the span, ms.
                src: String,
                a: u64,
                b: u64,
                #[serde(default)]
                preview: Option<P>,
            }
            let A { clock, now, keys, id, fk, src, a, b, preview } = args(a)?;
            with_lib_clock(h, clock, |l, c| {
                let made = preview.map(|p| gleanash_core::clip::Preview { width: p.width, height: p.height, palette: p.palette, palette_w: p.palette_w });
                let planned = gleanash_core::clip::plan(&l.merger, &gleanash_core::clip::NewClip { src: &src, a, b, fk: &fk, preview: made, now }).map_err(|e| fail(e.code(), e.to_string()))?;
                let tree = Tree::build(&folder_docs(l)?);
                match planned {
                    gleanash_core::clip::Planned::Existing(eid) => {
                        // Nothing new; a clip in the trash comes back out (as any add of known content).
                        let trashed = l.merger.view().entry(&eid).is_some_and(|e| e.deleted > 0);
                        let ops = if trashed { edit_entries(l, c, now, &keys, &tree, std::slice::from_ref(&eid), &|d, c, n| { dedupe::apply_add(d, &[], &[], "", c, n); })?.0 } else { vec![] };
                        out(&json!({"id": eid, "existed": true, "ops": ops}))
                    }
                    gleanash_core::clip::Planned::New(n) => {
                        if l.rep.record(&id).is_some() {
                            return Err(fail("Exists", id));
                        }
                        let d = n.doc(c);
                        let key = key_for(&tree, &d);
                        out(&json!({"id": id, "existed": false, "ops": [put_op(l, &id, kind::ITEM, &d, key)?]}))
                    }
                }
            })
        }
        "board_new" => {
            // A mood board (the desktop's
            // `Session::board_new`, one `gleanash_core::board` for both): the
            // page's view must be current (`merge.changes`).
            #[derive(Deserialize)]
            struct A {
                clock: u32,
                now: u64,
                /// The new record's id and file key (new, random).
                id: String,
                fk: String,
                name: String,
                #[serde(default)]
                folder: Option<String>,
                #[serde(default)]
                items: Vec<String>,
            }
            let A { clock, now, id, fk, name, folder, items } = args(a)?;
            with_lib_clock(h, clock, |l, c| {
                if l.rep.record(&id).is_some() {
                    return Err(fail("Exists", id));
                }
                let tree = Tree::build(&folder_docs(l)?);
                let n = board::NewBoard { name: &name, folder: folder.as_deref(), items: &items, fk: &fk, now };
                let d = board::new_board(l.merger.view(), &n, c).map_err(board_fail)?;
                let key = key_for(&tree, &d);
                out(&json!({"id": id, "ops": [put_op(l, &id, kind::ITEM, &d, key)?]}))
            })
        }
        "board_edit" => {
            #[derive(Deserialize)]
            struct A {
                clock: u32,
                now: u64,
                #[serde(default)]
                keys: BTreeSet<String>,
                id: String,
                #[serde(flatten)]
                change: board::Edit,
            }
            let A { clock, now, keys, id, change } = args(a)?;
            with_lib_clock(h, clock, |l, c| {
                let id = shown_board(l, &id)?;
                let tree = Tree::build(&folder_docs(l)?);
                let mut d = item_doc(l, &id, &keys)?;
                if !board::edit(l.merger.view(), &mut d, &change, c, now).map_err(board_fail)? {
                    return out(&json!({"ops": []}));
                }
                let key = key_for(&tree, &d);
                out(&json!({"ops": [put_op(l, &id, kind::ITEM, &d, key)?]}))
            })
        }
        "board_get" => {
            #[derive(Deserialize)]
            struct A {
                #[serde(default)]
                keys: BTreeSet<String>,
                id: String,
            }
            let A { keys, id } = args(a)?;
            with_lib(h, |l| {
                let id = shown_board(l, &id)?;
                let d = item_doc(l, &id, &keys)?;
                out(&board::content(l.merger.view(), &id, &d).map_err(board_fail)?)
            })
        }
        "set_link" => {
            // A record written as a link item (the
            // desktop's `Session::set_link`, one `gleanash_core::link::write` for
            // both): a new id, an address-only item or a link item. The page has
            // sealed the preview (if any) under `fk` as record `id` already, for
            // a record it knows takes one. No ops: nothing to write.
            #[derive(Deserialize)]
            struct P {
                width: u32,
                height: u32,
                #[serde(default)]
                palette: Vec<[u8; 3]>,
                #[serde(default)]
                palette_w: Vec<u8>,
            }
            #[derive(Deserialize)]
            struct A {
                clock: u32,
                now: u64,
                #[serde(default)]
                keys: BTreeSet<String>,
                id: String,
                /// The preview's file key (new, random).
                fk: String,
                url: String,
                /// The name to give it; "" keeps it (a new one: the title).
                #[serde(default)]
                name: String,
                /// The page's title.
                #[serde(default)]
                title: String,
                #[serde(default)]
                preview: Option<P>,
            }
            let A { clock, now, keys, id, fk, url, name, title, preview } = args(a)?;
            with_lib_clock(h, clock, |l, c| {
                let old = match l.rep.record(&id) {
                    None => None,
                    Some(r) if r.is_live() && r.kind == kind::ITEM => Some(item_doc(l, &id, &keys)?),
                    Some(_) => return out(&json!({"ops": []})),
                };
                let preview = preview.map(|p| gleanash_core::clip::Preview { width: p.width, height: p.height, palette: p.palette, palette_w: p.palette_w });
                let Some(d) = gleanash_core::link::write(old, &gleanash_core::link::NewLink { url: &url, name: &name, title: &title, fk: &fk, preview, now }, c) else {
                    return out(&json!({"ops": []}));
                };
                let tree = Tree::build(&folder_docs(l)?);
                let key = key_for(&tree, &d);
                out(&json!({"ops": [put_op(l, &id, kind::ITEM, &d, key)?]}))
            })
        }
        "edit_items" => {
            #[derive(Deserialize)]
            struct A {
                clock: u32,
                now: u64,
                #[serde(default)]
                keys: BTreeSet<String>,
                ids: Vec<String>,
                #[serde(default)]
                patch: Patch,
            }
            let A { clock, now, keys, ids, patch } = args(a)?;
            with_lib_clock(h, clock, |l, c| {
                let tree = Tree::build(&folder_docs(l)?);
                let exists = |f: &str| tree.folders.contains_key(f);
                // Each id stands for its entry: the edit goes to every record
                // of it (`dedupe::plan_edit`), each entry once.
                let (ops, skipped) = edit_entries(l, c, now, &keys, &tree, &ids, &|d, c, now| apply_patch(d, &patch, &exists, c, now))?;
                out(&json!({"ops": ops, "skipped": skipped}))
            })
        }
        "set_preview" => {
            // A preview made in the page for a record that has none (a video's
            // frame, 5-upload.js / 5h-video.js): its fields go into that
            // record's own file group, sealed under the record's own file key.
            // One record, not the whole entry: the other records of a merged
            // entry keep their own file groups (a preview exists for this one).
            #[derive(Deserialize)]
            struct A {
                clock: u32,
                now: u64,
                #[serde(default)]
                keys: BTreeSet<String>,
                id: String,
                /// The record's file key, as the page has it: the write is for
                /// this record only, and nothing happens if it changed.
                fk: String,
                #[serde(default)]
                width: u32,
                #[serde(default)]
                height: u32,
                #[serde(default)]
                palette: Vec<[u8; 3]>,
                #[serde(default)]
                palette_w: Vec<u8>,
            }
            let A { clock, now, keys, id, fk, width, height, palette, palette_w } = args(a)?;
            with_lib_clock(h, clock, |l, c| {
                let tree = Tree::build(&folder_docs(l)?);
                let mut d = match item_doc(l, &id, &keys) {
                    Ok(d) => d,
                    // Gone meanwhile (deleted, merged): nothing to write.
                    Err(f) if f.name == "NoItem" => return out(&json!({"ops": []})),
                    Err(f) => return Err(f),
                };
                // A board has no synced preview.
                if d.file.fk.is_empty() || d.file.fk != fk || d.file.has_thumb || d.file.board.is_some() {
                    return out(&json!({"ops": []}));
                }
                let mut f = d.file.clone();
                f.width = width.min(16384);
                f.height = height.min(16384);
                f.set_palette(palette, palette_w);
                f.has_thumb = true;
                d.set_file(f, c, now);
                let key = key_for(&tree, &d);
                out(&json!({"ops": [put_op(l, &id, kind::ITEM, &d, key)?]}))
            })
        }
        "find" => {
            // The entry an added file would join: by its
            // content hash and the locked folder its folders put it in.
            #[derive(Deserialize)]
            struct A {
                ch: String,
                #[serde(default)]
                folders: Vec<String>,
            }
            let A { ch, folders } = args(a)?;
            with_lib(h, |l| {
                let v = l.merger.view();
                let fs: Vec<String> = folders.into_iter().filter(|f| v.tree.folders.contains_key(f)).collect();
                let scope = v.tree.scope_of(&fs);
                out(&l.merger.find(scope.as_deref(), &ch))
            })
        }
        "tidy" => {
            #[derive(Deserialize)]
            struct A {
                clock: u32,
                now: u64,
                #[serde(default)]
                keys: BTreeSet<String>,
                id: String,
                /// The record to keep (one whose original the page holds).
                #[serde(default)]
                keep: Option<String>,
            }
            let A { clock, now, keys, id, keep } = args(a)?;
            with_lib_clock(h, clock, |l, c| {
                let tree = Tree::build(&folder_docs(l)?);
                let mut docs = vec![];
                for r in entry_groups(l, &[id]).into_iter().flatten() {
                    docs.push((r.clone(), item_doc(l, &r, &keys)?));
                }
                let mut ops = vec![];
                if let Some(t) = dedupe::plan_tidy(&docs, keep.as_deref(), c, now) {
                    // Logged as an intent (as the desktop's Session::tidy): planned
                    // again on a new epoch's base, never as the fields it wrote.
                    let fs: Vec<String> = t.keep.1.folder_list().into_iter().filter(|f| tree.folders.contains_key(f)).collect();
                    let mut keep_op = put_op(l, &t.keep.0, kind::ITEM, &t.keep.1, key_for(&tree, &t.keep.1))?;
                    keep_op.instead = Some(vec![EditOp::Tidy { ch: t.keep.1.file.ch.clone(), scope: tree.scope_of(&fs) }]);
                    ops.push(keep_op);
                    for id in t.delete {
                        ops.push(OutOp { kind: kind::ITEM.into(), doc: None, key: None, delete: true, base: dots_of(l.rep.record(&id)), before: None, instead: Some(vec![]), id });
                    }
                }
                out(&json!({"ops": ops}))
            })
        }
        "backfill" => {
            // Content hashes the page computed for originals it holds:
            // `fills` = [{id, fk, ch}]; written where the record has no hash
            // yet and still has that file.
            #[derive(Deserialize)]
            struct Fill {
                id: String,
                fk: String,
                ch: String,
            }
            #[derive(Deserialize)]
            struct A {
                clock: u32,
                now: u64,
                #[serde(default)]
                keys: BTreeSet<String>,
                fills: Vec<Fill>,
            }
            let A { clock, now, keys, fills } = args(a)?;
            with_lib_clock(h, clock, |l, c| {
                let tree = Tree::build(&folder_docs(l)?);
                let mut ops = vec![];
                for f in fills {
                    match item_doc(l, &f.id, &keys) {
                        Ok(mut d) if d.file.ch.is_empty() && d.file.fk == f.fk && !f.ch.is_empty() => {
                            d.set_ch(&f.ch, c, now);
                            ops.push(put_op(l, &f.id, kind::ITEM, &d, key_for(&tree, &d))?);
                        }
                        Err(e) if e.name == "NeedOpen" => return Err(e),
                        _ => {}
                    }
                }
                out(&json!({"ops": ops}))
            })
        }
        "edit_folders" => {
            #[derive(Deserialize)]
            struct A {
                clock: u32,
                now: u64,
                #[serde(default)]
                keys: BTreeSet<String>,
                actions: Vec<Action>,
            }
            let A { clock, now, keys, actions } = args(a)?;
            with_lib_clock(h, clock, |l, c| edit_folders(l, c, now, &keys, actions))
        }
        "edit_meta" => {
            #[derive(Deserialize)]
            struct A {
                clock: u32,
                now: u64,
                id: String,
                kind: String,
                #[serde(default)]
                set: BTreeMap<String, Value>,
                /// A device record: the fields that differ are stamped.
                device: Option<DeviceDoc>,
            }
            let A { clock, now, id, kind: knd, set, device } = args(a)?;
            with_lib_clock(h, clock, |l, c| {
                let rec = l.rep.record(&id).filter(|r| r.is_live());
                if let Some(r) = rec {
                    if r.kind != knd {
                        return Err(fail("Kind", id));
                    }
                    let miss = unopened(l, r, &BTreeSet::new());
                    if !miss.is_empty() {
                        return Err(need_open(miss));
                    }
                }
                let mut m = rec.and_then(|r| merge::decode::<MetaDoc>(r, &mut opener(l))).and_then(|s| merge::merge_meta(&s)).map(|x| x.0).unwrap_or_default();
                let before = m.clone();
                for (k, v) in set {
                    m.set(&k, v, c, now);
                }
                if let Some(d) = device {
                    m = d.to_meta(&m, c, now);
                }
                if m == before && rec.is_some_and(|r| r.vers.len() == 1) {
                    return out(&Value::Null);
                }
                out(&put_op(l, &id, &knd, &m, None)?)
            })
        }
        _ => Err(fail("UnknownOp", format!("merge.{name}"))),
    }
}

/// Edit the entries named by `ids` (each once, every record of it): `apply`
/// changes the merged document the way `dedupe::plan_edit` writes it to all
/// records. Returns the writes and the records skipped (locked, broken).
/// `NeedOpen` when a record's plaintexts are not all opened yet.
fn edit_entries(l: &Lib, c: &mut Clock, now: u64, keys: &BTreeSet<String>, tree: &Tree, ids: &[String], apply: &dyn Fn(&mut ItemDoc, &mut Clock, u64)) -> Result<(Vec<OutOp>, Vec<Value>), Fail> {
    let mut ops = vec![];
    let mut skipped = vec![];
    for g in entry_groups(l, ids) {
        let mut docs = vec![];
        for id in &g {
            match item_doc(l, id, keys) {
                Ok(d) => docs.push((id.clone(), d)),
                Err(f) if f.name == "NeedOpen" => return Err(f),
                Err(f) => skipped.push(json!({"id": id, "why": f.name})),
            }
        }
        if docs.is_empty() {
            continue;
        }
        // A merged entry: the own-edit log diffs each record against
        // the entry's write without the user's change (the desktop's
        // Session::edit_items / commit_with_base), so only the user's
        // change is logged, never fields of the entry's other records.
        let mut base: BTreeMap<String, String> = BTreeMap::new();
        if docs.len() > 1 {
            let (b, _) = dedupe::plan_edit(&docs, c, now, |_, _, _| ());
            for (id, d) in b {
                base.insert(id, serde_json::to_string(&d)?);
            }
        }
        let (w, _) = dedupe::plan_edit(&docs, c, now, |d, c, now| apply(d, c, now));
        for (id, d) in &w {
            let key = key_for(tree, d);
            let mut op = put_op(l, id, kind::ITEM, d, key)?;
            op.before = base.remove(id);
            ops.push(op);
        }
    }
    Ok((ops, skipped))
}

/// The records of the entries named by `ids` (an id may be any record of an
/// entry, e.g. a selection from before a merge), each entry once. Before the
/// first `merge.changes` (no kept view) every id is its own entry.
fn entry_groups(l: &Lib, ids: &[String]) -> Vec<Vec<String>> {
    let v = l.merger.view();
    let mut seen = HashSet::new();
    ids.iter()
        .map(|id| match v.shown_as(id) {
            Some(r) => v.members_of(r),
            None => vec![id.clone()],
        })
        .filter(|g| g.first().is_some_and(|x| seen.insert(x.clone())))
        .collect()
}

fn board_fail(e: board::BoardError) -> Fail {
    fail(e.code(), e.to_string())
}

/// The id of the shown board `id` (the kept view must be current).
fn shown_board(l: &Lib, id: &str) -> Result<String, Fail> {
    let v = l.merger.view();
    let e = v.shown_as(id).and_then(|id| v.entry(id)).ok_or_else(|| board_fail(board::BoardError::NoBoard))?;
    if e.file.board.is_none() {
        return Err(board_fail(board::BoardError::NotBoard));
    }
    Ok(e.id.clone())
}

/// Records of merged entries other than their representative, as shown
/// alone (their own id and file fields: blob checks and reads are per record).
fn member_views<'a>(v: &'a merge::View) -> impl Iterator<Item = &'a merge::ItemView> + 'a {
    v.groups.values().flat_map(|g| g.item.members.iter().skip(1)).filter_map(|m| v.items.get(m))
}

/// The desktop's `Session::edit_folders` (src/session.rs): edit the merged
/// folder documents, write the changed ones, and re-seal every item whose key
/// changes with the tree (they need their old and new keys open).
fn edit_folders(l: &Lib, c: &mut Clock, now: u64, keys: &BTreeSet<String>, actions: Vec<Action>) -> Res {
    let mut fs = folder_docs(l)?;
    let before = fs.clone();
    let shown = Tree::build(&before);
    let mut ops: Vec<OutOp> = vec![];
    let mut added: BTreeSet<String> = BTreeSet::new();
    let no_folder = |id: &str| fail("NoFolder", id);
    let need_key = |f: &FolderDoc| -> Result<(), Fail> {
        match &f.lock {
            Some(k) if !keys.contains(k) => Err(fail("FolderLocked", "open the folder first")),
            _ => Ok(()),
        }
    };
    for act in actions {
        match act {
            Action::Create { id, name, parent } => {
                let parent = parent.filter(|p| !p.is_empty());
                if let Some(p) = &parent {
                    if !fs.contains_key(p) {
                        return Err(fail("NoParent", p.clone()));
                    }
                }
                if fs.contains_key(&id) || l.rep.record(&id).is_some() {
                    return Err(fail("Exists", id));
                }
                fs.insert(id, (FolderDoc::new(name.trim(), parent.as_deref(), c, now), 1));
            }
            Action::Update { id, name, color, parent } => {
                if let Some(p) = parent.as_ref().filter(|p| !p.is_empty()) {
                    let mut cur = Some(p.clone());
                    while let Some(x) = cur {
                        if x == id {
                            return Err(fail("Cycle", "a folder cannot move into itself"));
                        }
                        cur = shown.folders.get(&x).and_then(|f| f.parent.clone());
                    }
                    if !fs.contains_key(p) {
                        return Err(fail("NoParent", p.clone()));
                    }
                }
                let (d, _) = fs.get_mut(&id).ok_or_else(|| no_folder(&id))?;
                if let Some(n) = name {
                    if !n.trim().is_empty() && n.trim() != d.name {
                        d.set_name(n.trim(), c, now);
                    }
                }
                if let Some(col) = color {
                    if col != d.color {
                        d.set_color(&col, c, now);
                    }
                }
                if let Some(p) = parent {
                    let p = Some(p).filter(|p| !p.is_empty());
                    let was = shown.folders.get(&id).and_then(|f| f.parent.clone());
                    if p != was || p != d.parent {
                        d.set_parent(p.as_deref(), c, now);
                    }
                }
            }
            Action::Delete { id } => {
                let (d, _) = fs.get(&id).ok_or_else(|| no_folder(&id))?;
                need_key(d)?;
                let up = shown.folders.get(&id).and_then(|f| f.parent.clone());
                fs.remove(&id);
                for (cid, (d, _)) in fs.iter_mut() {
                    if shown.folders.get(cid).and_then(|f| f.parent.as_deref()) == Some(id.as_str()) {
                        d.set_parent(up.as_deref(), c, now);
                    }
                }
                ops.push(OutOp { id: id.clone(), kind: kind::FOLDER.into(), doc: None, key: None, delete: true, base: dots_of(l.rep.record(&id)), before: None, instead: None });
            }
            Action::Lock { id, kid, vault } => {
                let (d, _) = fs.get_mut(&id).ok_or_else(|| no_folder(&id))?;
                need_key(d)?;
                if kid.is_empty() || l.rep.record(&kid).is_some() || added.contains(&kid) {
                    return Err(fail("Exists", kid));
                }
                d.set_lock(Some(&kid), c, now);
                ops.push(put_op(l, &kid, kind::VAULT, &vault, None)?);
                added.insert(kid);
            }
            Action::Unlock { id } => {
                let (d, _) = fs.get_mut(&id).ok_or_else(|| no_folder(&id))?;
                if d.lock.is_none() {
                    return Err(fail("NotLocked", id));
                }
                need_key(d)?;
                d.set_lock(None, c, now);
            }
        }
    }
    for (id, (d, _)) in &fs {
        if before.get(id).map(|b| &b.0) != Some(d) {
            ops.push(put_op(l, id, kind::FOLDER, d, None)?);
        }
    }
    let (t0, t1) = (Tree::build(&before), Tree::build(&fs));
    let ids: BTreeSet<&String> = before.keys().chain(fs.keys()).collect();
    if ids.iter().any(|id| t0.key_of(&[(*id).clone()]) != t1.key_of(&[(*id).clone()])) {
        let mut open = keys.clone();
        open.extend(added.iter().cloned());
        // Merged entries move as one (as the desktop's Session::reseal_groups):
        // every record gets the merged document and the key its folders need.
        let mut grouped: HashSet<String> = HashSet::new();
        let groups: Vec<Vec<String>> = l.merger.view().groups.values().map(|g| g.item.members.clone()).collect();
        for g in groups {
            let recs: Vec<&Record> = g.iter().filter_map(|id| l.rep.record(id).filter(|r| r.is_live() && r.kind == kind::ITEM)).collect();
            if recs.len() < 2 || !recs.iter().all(|r| merge::readable(&r.vers, &open)) {
                continue;
            }
            let mut docs = vec![];
            for r in &recs {
                docs.push((r.id.clone(), item_doc(l, &r.id, &open)?));
            }
            let (w, _) = dedupe::plan_edit(&docs, c, now, |_, _, _| ());
            let k = key_for(&t1, &w[0].1);
            grouped.extend(g.iter().cloned());
            if recs.iter().all(|r| r.vers.iter().all(|v| v.k == k)) && docs.iter().all(|(_, d)| key_for(&t1, d) == k) {
                continue;
            }
            for (id, d) in &w {
                // No user change: the own-edit log gets nothing from it.
                let mut op = put_op(l, id, kind::ITEM, d, k.clone())?;
                op.before = op.doc.clone();
                ops.push(op);
            }
        }
        for rec in l.rep.records().filter(|r| r.is_live() && r.kind == kind::ITEM && !grouped.contains(&r.id)) {
            if !merge::readable(&rec.vers, &open) {
                continue; // someone with that password re-seals it later
            }
            let doc = item_doc(l, &rec.id, &open)?;
            let k = key_for(&t1, &doc);
            if rec.vers.iter().any(|v| v.k != k) {
                ops.push(put_op(l, &rec.id, kind::ITEM, &doc, k)?);
            }
        }
    }
    out(&json!({"ops": ops}))
}

/// `merge::view` with the opened plaintexts, as JSON for the page.
fn view(l: &mut Lib, keys: &BTreeSet<String>) -> Res {
    // Drop plaintexts of versions that no longer exist.
    let live: HashSet<Dot> = l.rep.records().flat_map(|r| r.vers.iter().map(|x| x.dot.clone())).collect();
    l.plain.retain(|d, _| live.contains(d));
    let l: &Lib = l;
    let v = merge::view(&l.rep, keys, opener(l));
    let mut unopened_n = 0;
    for r in l.rep.records().filter(|r| r.is_live()) {
        unopened_n += unopened(l, r, keys).len();
    }
    let devices: BTreeMap<&String, DeviceDoc> =
        v.meta.iter().filter(|(id, _)| l.rep.record(id).is_some_and(|r| r.kind == kind::DEVICE)).map(|(id, m)| (id, DeviceDoc::from_meta(m))).collect();
    let library_contested = l
        .rep
        .record(merge::LIBRARY)
        .filter(|r| r.vers.len() > 1)
        .and_then(|r| merge::decode::<MetaDoc>(r, &mut opener(l)))
        .and_then(|s| merge::merge_meta(&s))
        .map(|x| x.1)
        .unwrap_or_default();
    out(&json!({
        // Entries: records with equal content shown as one (`members`).
        "items": v.entries().collect::<Vec<_>>(),
        "members": member_views(&v).collect::<Vec<_>>(),
        "folders": v.tree.folders.values().collect::<Vec<_>>(),
        "lifted": v.tree.lifted,
        "meta": v.meta,
        "devices": devices,
        "library_contested": library_contested,
        "hidden": v.hidden,
        "needs_key": v.needs_key,
        "reseal": v.reseal,
        "vaults": v.vaults,
        "broken": v.broken,
        "unopened": unopened_n,
        "device": l.rep.device(),
    }))
}

/// `merge.changes` (P5): the kept view brought up to date with the records
/// changed since the last call, and only what moved: `items` (changed or
/// new), `removed` (ids no longer shown); the folder tree, vaults, meta and
/// devices only when they changed (`tree` / `meta`); always the small sets
/// (`hidden`, `needs_key`, `reseal`, `broken`). `full`: everything is new
/// (first call for this library, or `all` asked for): `items` holds every
/// item. Equal to `merge.view` (the core simulation checks the merger
/// against the full merge at every step; meta records come as `meta_docs`).
fn changes(l: &mut Lib, keys: &BTreeSet<String>, all: bool) -> Res {
    let dirty = std::mem::take(&mut l.dirty);
    // Drop plaintexts of versions that no longer exist, now and then (a
    // whole pass; amortised over the changes since the last one).
    if l.plain.len() > 4096 && l.plain.len() > 2 * l.merger.len().max(1) + 1024 {
        let live: HashSet<Dot> = l.rep.records().flat_map(|r| r.vers.iter().map(|x| x.dot.clone())).collect();
        l.plain.retain(|d, _| live.contains(d));
    }
    let Lib { rep, plain, merger, .. } = l;
    let open = |_: &Record, x: &Version| plain.get(&x.dot).and_then(|(_, p)| p.clone());
    let mut ch = merger.update(rep, Some(&mut dirty.iter().map(String::as_str)), keys, open);
    ch.full |= all;
    let v = merger.view();
    // Entries (records with equal content shown as one); `members`: the
    // other records of merged entries, per record; `replaced`: entries now
    // shown under another id (selection and open views follow).
    let ids: BTreeSet<&String> = ch.entries.iter().chain(ch.items.iter()).collect();
    let (items, removed, members, members_gone): (Vec<&merge::ItemView>, Vec<&String>, Vec<&merge::ItemView>, Vec<&String>) = if ch.full {
        (v.entries().collect(), vec![], member_views(v).collect(), vec![])
    } else {
        let is_member = |id: &String| v.rep_of.get(id).is_some_and(|r| r != id) && v.items.contains_key(id);
        (
            ids.iter().filter_map(|id| v.entry(id)).collect(),
            ids.iter().filter(|id| v.entry(id).is_none()).copied().collect(),
            ids.iter().filter(|id| is_member(id)).filter_map(|id| v.items.get(*id)).collect(),
            ids.iter().filter(|id| !is_member(id)).copied().collect(),
        )
    };
    let mut o = json!({
        "full": ch.full,
        "tree": ch.full || ch.tree,
        "meta": ch.full || ch.meta,
        "items": items,
        "removed": removed,
        "members": members,
        "members_gone": members_gone,
        "replaced": if ch.full { BTreeMap::new() } else { ch.replaced.clone() },
        "hidden": v.hidden,
        "needs_key": v.needs_key,
        "reseal": v.reseal,
        "broken": v.broken,
        "device": rep.device(),
    });
    if ch.full || ch.tree {
        o["folders"] = json!(v.tree.folders.values().collect::<Vec<_>>());
        o["lifted"] = json!(v.tree.lifted);
        o["vaults"] = json!(v.vaults);
    }
    if ch.full || ch.meta {
        let devices: BTreeMap<&String, DeviceDoc> = v.meta.iter().filter(|(id, _)| rep.record(id).is_some_and(|r| r.kind == kind::DEVICE)).map(|(id, m)| (id, DeviceDoc::from_meta(m))).collect();
        let library_contested = rep
            .record(merge::LIBRARY)
            .filter(|r| r.vers.len() > 1)
            .and_then(|r| merge::decode::<MetaDoc>(r, &mut |_, x| plain.get(&x.dot).and_then(|(_, p)| p.clone())))
            .and_then(|s| merge::merge_meta(&s))
            .map(|x| x.1)
            .unwrap_or_default();
        o["meta_docs"] = json!(v.meta);
        o["devices"] = json!(devices);
        o["library_contested"] = json!(library_contested);
    }
    out(&o)
}

// ---------------------------------------------------------------- clocks

fn clock_op(name: &str, a: &str) -> Res {
    match name {
        "new" => {
            #[derive(Deserialize)]
            struct A {
                device: String,
            }
            out(&json!({"h": add(Obj::Clock(Clock::new(args::<A>(a)?.device)))}))
        }
        "tick" => {
            #[derive(Deserialize)]
            struct A {
                h: u32,
                now: u64,
            }
            let A { h, now } = args(a)?;
            with_clock(h, |c| out(&c.tick(now)))
        }
        "observe" => {
            #[derive(Deserialize)]
            struct A {
                h: u32,
                s: String,
            }
            let A { h, s } = args(a)?;
            with_clock(h, |c| {
                c.observe(&s);
                out(&true)
            })
        }
        "set_device" => {
            #[derive(Deserialize)]
            struct A {
                h: u32,
                device: String,
            }
            let A { h, device } = args(a)?;
            with_clock(h, |c| {
                c.set_device(device);
                out(&true)
            })
        }
        _ => Err(fail("UnknownOp", format!("clock.{name}"))),
    }
}

fn hlc_op(name: &str, a: &str) -> Res {
    #[derive(Deserialize)]
    struct A {
        s: String,
    }
    let A { s } = args(a)?;
    match name {
        "parse" => out(&hlc::Hlc::parse(&s).map(|x| json!({"ms": x.ms, "c": x.c, "dev": x.dev}))),
        "ms_of" => out(&hlc::ms_of(&s)),
        _ => Err(fail("UnknownOp", format!("hlc.{name}"))),
    }
}

mod member;
mod pqc;
mod sync;

#[cfg(test)]
mod tests;
