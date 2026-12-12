//! Following a rekey (§13.4): a device's own edits, kept in a field-level
//! log outside the replica, replayed onto the fresh replica of the new epoch.
//!
//! Why a log and not the surviving versions: a device's version is replaced
//! by the next device's edit (which merged it), so its own edit may live
//! only inside a version of the device being removed, which is discarded.
//! Why fields and not whole documents: a version document of mine holds
//! other devices' merged fields, among them the removed device's post-cut
//! edits and stamps forged with my device id; replaying documents would
//! carry those into the new epoch. The log holds exactly what my commits
//! changed: [`edits_of`] diffs the merged document a commit was built on
//! against the one it wrote (new stamps are the commit's own; a forged stamp
//! already in the document is not new), so nobody else's field can enter it.
//! (One exception: a replay commit's diff against the base holds
//! the fields it carried over, and so the stamps of a device that was cut off,
//! written before the cut; a removed device's writes after it are not carried.)
//!
//! Entry format: [`Edit`] = record id, kind, the dot of the commit, and one
//! of: `create` (the whole plaintext I created), `set` (a field, its value,
//! its stamp; a board element is the field `_board/<element id>`), `elem` (a
//! tag / folder membership: new add and / or remove stamp), `delete` (with the versions it replaced), `tidy` (the "정리" of a
//! merged entry as an intent: its content hash and lock scope, the record
//! kept). A tidy writes other records' fields into
//! the kept one and deletes them: logged as those fields, it would carry a
//! removed device's post-cut writes into the new epoch; left out, it would
//! lose honest devices' fields. So it is replayed by planning it again on
//! the fresh base: [`replay`] runs `plan_tidy` on the group as it is then,
//! and does nothing if the kept record is gone or no other copy is left.
//!
//! Pruning. §13.4 drops an entry once the vectors of every current member
//! of my epoch cover its dot ([`prune`]). The simulation shows that this
//! loses edits: a device cannot know every member (one paired meanwhile by
//! another device, unknown here, can issue a rekey whose cut misses the
//! entry), and a removed device's forged dots make vectors claim more than
//! they hold. Nor is a time limit safe: dropping what I wrote before I
//! followed into my epoch, once its rekey is older than twice the linger
//! window, still loses edits, because a more senior rekey from an epoch I
//! passed can reach me arbitrarily late (its issuer was offline), and its
//! base lacks them. What is safe, and what the simulation runs with:
//! [`compact`], one entry per field / element I touched (my latest stamp).
//! The log is then bounded by the fields this device ever edited (about the
//! size of its share of the library), and a follow replays all of it. Consequences: a
//! member that stays offline (or never comes back without being removed)
//! keeps every entry since it was last seen; entries written under an older
//! replica device id (rotation, §2.6) are pruned by the same rule (vectors
//! keep old ids). At a follow, entries the cut covers are in the base and
//! can go; the replayed ones are logged again under the new dot (the replay
//! commit's diff against the base is exactly them).
//!
//! Following:
//! 1. Take the whole log (see [`unsynced`] for why not only what the cut
//!    misses). The issuer replays its log into its own replica too.
//! 2. Start a fresh replica under a new device id, in the new room, sync.
//!    Once its vector covers the cut it holds the base ([`NotReady`] before).
//! 3. [`replay`] the entries in log order (the order they were written; dot
//!    order is not time order across rotated device ids) onto the merged
//!    current document:
//!    a set wins if its stamp is larger than the field's, an element joins,
//!    a create starts the record if it is gone (else merges as a sibling).
//!    A delete is replayed when no later entry of mine edits the record (else
//!    it lived on in my view) and every current version of it is one the
//!    delete replaced (it saw them; §13.4's "not changed after the cut"
//!    would also delete a base version the delete never saw, against §2.2).
//!    Entries on a record the fresh replica has never held wait in
//!    `pending` (its creator, another follower, may replay it later; a
//!    removed device's unsynced creation never comes, by §13.1, and the
//!    edits on top of it are lost with it). Entries on a record the base
//!    deleted (every tomb under the cut) are dropped: the log holds only my
//!    fields, not the rest of the record, so here the delete wins (deviation
//!    from §2.2's "an edit survives a concurrent delete", which still holds
//!    within an epoch), and nothing of this epoch can bring it back.
//!    Entries on a record deleted after the cut (in this epoch) wait in
//!    `pending` too: another member's edit concurrent with that delete may
//!    still arrive and bring the record back (§2.2), and then they apply;
//!    while it stays deleted, the delete wins as above (VERIFY_FINDINGS Q5:
//!    dropping them lost the edit on a record that lived on).
//!    One write per record, only if the result differs. Locked items whose
//!    key is not open wait in `pending`. The library record's `link.*`
//!    fields are not replayed (only an issuer writes links, for its own
//!    branch), nor a password bundle whose base epoch is not on the new path.

use super::keychain::{self, LINK};
use super::EpochId;
use crate::merge::{self, kind, FileInfo, FolderDoc, ItemDoc, MetaDoc, Tree, LIBRARY};
use crate::store::{Record, Replica, Version, MEMBER, VAULT};
use crate::vclock::{Dot, VClock};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// One entry of the own-edit log.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Edit {
    pub id: String,
    pub kind: String,
    pub dot: Dot,
    #[serde(flatten)]
    pub op: EditOp,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum EditOp {
    /// I created the record: its whole plaintext (every stamp in it is mine).
    Create { doc: String },
    /// A field: item `name` `star` `annotation` `url` `deleted` `file` and
    /// each board element (`_board/<id>`),
    /// folder `name` `color` `parent` `lock`, or any meta field.
    Set { field: String, value: Value, stamp: String },
    /// A set element of an item (`set` = `tags` / `folders`): the add and /
    /// or remove stamp this commit set.
    Elem {
        set: String,
        elem: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        add: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rem: Option<String>,
    },
    /// I deleted it, replacing these versions (`seen`). `known` is my replica's
    /// vector when I deleted: a version it covers is one I saw too, even when
    /// a later version of mine (an edit on top of it) replaced it before the
    /// delete, so `seen` alone no longer names it. Empty in entries
    /// written before.
    Delete {
        seen: Vec<Dot>,
        #[serde(default, skip_serializing_if = "VClock::is_empty")]
        known: VClock,
    },
    /// I tidied the merged entry of content `ch` in lock scope `scope`
    /// (`Tree::scope_of`), keeping this record (`Edit::id`).
    Tidy {
        ch: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scope: Option<String>,
    },
}

/// The log's field name of a board element: `_board/<element id>`.
const BOARD_FIELD: &str = "_board/";

fn item_value(d: &ItemDoc, f: &str) -> Option<Value> {
    Some(match f {
        "name" => d.name.clone().into(),
        "star" => d.star.into(),
        "annotation" => d.annotation.clone().into(),
        "url" => d.url.clone().into(),
        "deleted" => d.deleted.into(),
        "file" => serde_json::to_value(&d.file).ok()?,
        _ => return None,
    })
}

fn folder_value(d: &FolderDoc, f: &str) -> Option<Value> {
    Some(match f {
        "name" => d.name.clone().into(),
        "color" => d.color.clone().into(),
        "parent" => d.parent.clone().into(),
        "lock" => d.lock.clone().into(),
        _ => return None,
    })
}

/// The log entries of one put: `before` is the merged plaintext the commit
/// was built on (None: the record did not exist here), `after` what it
/// wrote, `dot` the dot the commit gave it. Merges written without a user
/// change (re-seals) give none.
pub fn edits_of(id: &str, knd: &str, dot: &Dot, before: Option<&str>, after: &str) -> Vec<Edit> {
    let e = |op| Edit { id: id.into(), kind: knd.into(), dot: dot.clone(), op };
    let Some(before) = before.filter(|_| knd != VAULT && knd != MEMBER) else {
        return if knd == MEMBER { vec![] } else { vec![e(EditOp::Create { doc: after.into() })] };
    };
    let mut out = vec![];
    match knd {
        kind::ITEM => {
            let (Ok(b), Ok(a)) = (serde_json::from_str::<ItemDoc>(before), serde_json::from_str::<ItemDoc>(after)) else { return out };
            for (f, s) in &a.h {
                if b.h.get(f) != Some(s) {
                    if let Some(value) = item_value(&a, f) {
                        out.push(e(EditOp::Set { field: f.clone(), value, stamp: s.clone() }));
                    }
                }
            }
            for (el, x) in &a.elements {
                if b.elements.get(el).map(|o| &o.h) != Some(&x.h) {
                    if let Ok(value) = serde_json::to_value(x) {
                        out.push(e(EditOp::Set { field: format!("{BOARD_FIELD}{el}"), value, stamp: x.h.clone() }));
                    }
                }
            }
            for (set, (bs, as_)) in [("tags", (&b.tags, &a.tags)), ("folders", (&b.folders, &a.folders))] {
                for (el, x) in as_ {
                    let old = bs.get(el);
                    let add = (old.map(|o| &o.0) != Some(&x.0)).then(|| x.0.clone()).filter(|s| !s.is_empty());
                    let rem = (old.and_then(|o| o.1.as_ref()) != x.1.as_ref()).then(|| x.1.clone()).flatten();
                    if add.is_some() || rem.is_some() {
                        out.push(e(EditOp::Elem { set: set.into(), elem: el.clone(), add, rem }));
                    }
                }
            }
        }
        kind::FOLDER => {
            let (Ok(b), Ok(a)) = (serde_json::from_str::<FolderDoc>(before), serde_json::from_str::<FolderDoc>(after)) else { return out };
            for (f, s) in &a.h {
                if b.h.get(f) != Some(s) {
                    if let Some(value) = folder_value(&a, f) {
                        out.push(e(EditOp::Set { field: f.clone(), value, stamp: s.clone() }));
                    }
                }
            }
        }
        _ => {
            let (Ok(b), Ok(a)) = (serde_json::from_str::<MetaDoc>(before), serde_json::from_str::<MetaDoc>(after)) else { return out };
            for (f, s) in &a.h {
                if b.h.get(f) != Some(s) {
                    out.push(e(EditOp::Set { field: f.clone(), value: a.get(f).cloned().unwrap_or(Value::Null), stamp: s.clone() }));
                }
            }
        }
    }
    out
}

/// The log entry of a delete: `seen` = the versions it replaced, `known` =
/// the replica's vector before it.
pub fn delete_edit(id: &str, knd: &str, dot: &Dot, seen: &[Dot], known: &VClock) -> Edit {
    Edit { id: id.into(), kind: knd.into(), dot: dot.clone(), op: EditOp::Delete { seen: seen.to_vec(), known: known.clone() } }
}

/// Keep only my latest stamp per field and per set element (an older
/// entry of mine for the same field can only lose to it). Safe at any time;
/// bounds the log by the fields I have touched.
pub fn compact(log: &mut Vec<Edit>) {
    let mut best: BTreeMap<(String, String), usize> = BTreeMap::new();
    let mut elems: BTreeMap<(String, String, String), (usize, Option<String>, Option<String>)> = BTreeMap::new();
    for (i, e) in log.iter().enumerate() {
        match &e.op {
            EditOp::Set { field, stamp, .. } => {
                let k = (e.id.clone(), field.clone());
                let newer = best.get(&k).map_or(true, |&j| matches!(&log[j].op, EditOp::Set { stamp: s, .. } if stamp > s));
                if newer {
                    best.insert(k, i);
                }
            }
            EditOp::Elem { set, elem, add, rem } => {
                let x = elems.entry((e.id.clone(), set.clone(), elem.clone())).or_insert((i, None, None));
                x.0 = i;
                if add.as_ref() > x.1.as_ref() {
                    x.1 = add.clone();
                }
                if rem.as_ref() > x.2.as_ref() {
                    x.2 = rem.clone();
                }
            }
            _ => {}
        }
    }
    let keep_set: BTreeSet<usize> = best.into_values().collect();
    let keep_elem: BTreeMap<usize, (Option<String>, Option<String>)> = elems.into_values().map(|(i, a, r)| (i, (a, r))).collect();
    let old = std::mem::take(log);
    for (i, mut e) in old.into_iter().enumerate() {
        match &mut e.op {
            EditOp::Set { .. } if !keep_set.contains(&i) => continue,
            EditOp::Elem { add, rem, .. } => match keep_elem.get(&i) {
                Some((a, r)) => {
                    *add = a.clone();
                    *rem = r.clone();
                }
                None => continue,
            },
            _ => {}
        }
        log.push(e);
    }
}

/// Drop the entries every given member vector covers (§13.4's rule; see
/// the module docs: on its own it is not safe).
pub fn prune(log: &mut Vec<Edit>, members: &[&VClock]) {
    log.retain(|e| !members.iter().all(|v| v.covers(&e.dot)));
}

/// The entries the rekey's cut does not cover (§13.4's "my unsynced
/// edits"). Not enough on its own (found by the simulation): a removed
/// device can forge versions under my dots ahead of my counter, and every
/// replica that takes them then claims (in its vector, and so in a cut) to
/// have seen my real edits under those numbers. So a follower replays the
/// whole log (entries the base already has change nothing), and the issuer
/// replays it into its own replica right after issuing; this function is
/// what the cut claims is missing, for display and statistics.
pub fn unsynced(log: &[Edit], cut: &VClock) -> Vec<Edit> {
    log.iter().filter(|e| !cut.covers(&e.dot)).cloned().collect()
}

/// One write to seal (the plaintext `doc` with the new epoch's library key,
/// or the folder key `key`) and commit with `expect = base`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Write {
    Put { id: String, kind: String, doc: String, key: Option<String>, base: Vec<Dot> },
    Delete { id: String, base: Vec<Dot> },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Replayed {
    pub writes: Vec<Write>,
    /// Entries that cannot be replayed yet (a locked folder whose key is not
    /// open). Keep them and replay again later.
    pub pending: Vec<Edit>,
    /// Records whose entries needed no write.
    pub done: usize,
}

/// The fresh replica does not hold the base yet: sync first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotReady;

pub struct Ctx<'a> {
    /// Opened folder passwords (vault record ids).
    pub open_keys: &'a BTreeSet<String>,
    /// The new epoch's path from epoch 0 (for the library key bundle).
    pub path: &'a [EpochId],
}

#[derive(Clone, PartialEq)]
enum Doc {
    Item(ItemDoc),
    Folder(FolderDoc),
    Meta(MetaDoc),
}

fn parse(knd: &str, s: &str) -> Option<Doc> {
    Some(match knd {
        kind::ITEM => Doc::Item(serde_json::from_str(s).ok()?),
        kind::FOLDER => Doc::Folder(serde_json::from_str(s).ok()?),
        _ => Doc::Meta(serde_json::from_str(s).ok()?),
    })
}

fn merged(rec: &Record, open: &mut impl FnMut(&Record, &Version) -> Option<String>) -> Option<Option<Doc>> {
    if rec.vers.is_empty() {
        return Some(None);
    }
    Some(Some(match rec.kind.as_str() {
        kind::ITEM => Doc::Item(merge::merge_item(&merge::decode(rec, open)?)?),
        kind::FOLDER => Doc::Folder(merge::merge_folder(&merge::decode(rec, open)?)?),
        _ => Doc::Meta(merge::merge_meta(&merge::decode(rec, open)?)?.0),
    }))
}

fn sibling(a: Doc, b: Doc) -> Doc {
    let (x, y) = (Dot::new("", 0), Dot::new("", 1));
    match (a, b) {
        (Doc::Item(a), Doc::Item(b)) => Doc::Item(merge::merge_item(&[(x, a), (y, b)]).unwrap()),
        (Doc::Folder(a), Doc::Folder(b)) => Doc::Folder(merge::merge_folder(&[(x, a), (y, b)]).unwrap()),
        (Doc::Meta(a), Doc::Meta(b)) => Doc::Meta(merge::merge_meta(&[(x, a), (y, b)]).unwrap().0),
        (a, _) => a,
    }
}

fn set(d: &mut Doc, f: &str, v: &Value, s: &str, path: &[EpochId], library: bool) {
    let newer = |h: &merge::Stamps| h.get(f).map_or(true, |c| s > c.as_str());
    match d {
        Doc::Item(d) if f.starts_with(BOARD_FIELD) => {
            if let Ok(x) = serde_json::from_value::<crate::board::Element>(v.clone()) {
                let one = [(f[BOARD_FIELD.len()..].to_string(), crate::board::Element { h: s.into(), ..x })].into();
                crate::board::join(&mut d.elements, &one);
            }
        }
        Doc::Item(d) if newer(&d.h) => {
            match f {
                "name" => d.name = v.as_str().unwrap_or_default().into(),
                "star" => d.star = v.as_u64().unwrap_or(0).min(5) as u8,
                "annotation" => d.annotation = v.as_str().unwrap_or_default().into(),
                "url" => d.url = v.as_str().unwrap_or_default().into(),
                "deleted" => d.deleted = v.as_i64().unwrap_or(0),
                "file" => d.file = serde_json::from_value::<FileInfo>(v.clone()).unwrap_or_default(),
                _ => return,
            }
            d.h.insert(f.into(), s.into());
        }
        Doc::Folder(d) if newer(&d.h) => {
            match f {
                "name" => d.name = v.as_str().unwrap_or_default().into(),
                "color" => d.color = v.as_str().unwrap_or_default().into(),
                "parent" => d.parent = v.as_str().map(Into::into),
                "lock" => d.lock = v.as_str().map(Into::into),
                _ => return,
            }
            d.h.insert(f.into(), s.into());
        }
        Doc::Meta(d) if newer(&d.h) => {
            if library && (f.starts_with(LINK) || (f == "keys" && serde_json::from_value::<keychain::Bundle>(v.clone()).is_ok_and(|b| !path.contains(&b.base())))) {
                return;
            }
            if v.is_null() {
                d.fields.remove(f);
            } else {
                d.fields.insert(f.into(), v.clone());
            }
            d.h.insert(f.into(), s.into());
        }
        _ => {}
    }
}

fn elem(d: &mut Doc, set: &str, el: &str, add: &Option<String>, rem: &Option<String>) {
    let Doc::Item(d) = d else { return };
    let s = if set == "tags" { &mut d.tags } else { &mut d.folders };
    let e = s.entry(el.into()).or_default();
    if let Some(a) = add.as_ref().filter(|a| **a > e.0) {
        e.0 = a.clone();
    }
    if let Some(r) = rem.as_ref().filter(|r| Some(*r) > e.1.as_ref()) {
        e.1 = Some(r.clone());
    }
}

fn folder_tree(rep: &Replica, open: &mut impl FnMut(&Record, &Version) -> Option<String>) -> Tree {
    let docs = rep
        .records()
        .filter(|r| r.kind == kind::FOLDER && r.is_live())
        .filter_map(|r| merge::decode::<FolderDoc>(r, open).and_then(|s| merge::merge_folder(&s)).map(|f| (r.id.clone(), (f, r.vers.len()))))
        .collect();
    Tree::build(&docs)
}

/// Step 3 (see the module docs): `entries` from [`unsynced`] (or what an
/// earlier replay left pending), `cut` the rekey's, `open` opens a version
/// of the fresh replica.
pub fn replay(entries: &[Edit], cut: &VClock, rep: &Replica, cx: &Ctx, mut open: impl FnMut(&Record, &Version) -> Option<String>) -> Result<Replayed, NotReady> {
    if !rep.vector().dominates(cut) {
        return Err(NotReady);
    }
    let mut out = Replayed::default();
    let mut by_rec: BTreeMap<&str, Vec<&Edit>> = BTreeMap::new();
    let mut tidies: Vec<&Edit> = vec![];
    for e in entries.iter().filter(|e| e.kind != MEMBER) {
        if matches!(e.op, EditOp::Tidy { .. }) {
            tidies.push(e);
            continue;
        }
        by_rec.entry(&e.id).or_default().push(e);
    }
    let mut tree: Option<Tree> = None;
    for (id, es) in by_rec {
        let knd = es[0].kind.clone();
        let empty = Record { id: id.into(), kind: knd.clone(), ..Default::default() };
        let cur = rep.record(id).filter(|r| r.is_live()).unwrap_or(&empty);
        let base: Vec<Dot> = cur.vers.iter().map(|x| x.dot.clone()).collect();
        let pend = |out: &mut Replayed| out.pending.extend(es.iter().map(|e| (*e).clone()));
        if !merge::readable(&cur.vers, cx.open_keys) {
            pend(&mut out);
            continue;
        }
        if knd == VAULT {
            match es.iter().find_map(|e| if let EditOp::Create { doc } = &e.op { Some(doc) } else { None }) {
                Some(doc) if rep.record(id).is_none() => out.writes.push(Write::Put { id: id.into(), kind: knd.clone(), doc: doc.clone(), key: None, base }),
                _ => out.done += 1,
            }
            continue;
        }
        let Some(start) = merged(cur, &mut open) else {
            pend(&mut out);
            continue;
        };
        // Not held at all, and not created by me: its creator (another
        // follower) has not replayed it yet. Wait; it may never come (a
        // removed device's unsynced creation), then the entries stay pending.
        let creates = es.iter().any(|e| matches!(e.op, EditOp::Create { .. }));
        if start.is_none() && rep.record(id).is_none() && !creates {
            pend(&mut out);
            continue;
        }
        // Held but deleted, by a delete the cut does not cover (one written
        // in this epoch): an edit concurrent with that delete, not here yet,
        // brings the record back (§2.2 within the epoch), and my entries
        // apply to it then. Wait (VERIFY_FINDINGS Q5: dropping them lost my
        // edit on a record that lived on). A record the base deleted (every
        // tomb under the cut) stays deleted: every write of this epoch is
        // made on top of the base, so nothing brings it back.
        if rep.record(id).is_some_and(|r| !r.is_live() && r.tombs.iter().any(|t| !cut.covers(t))) && es.iter().any(|e| !matches!(e.op, EditOp::Delete { .. })) {
            pend(&mut out);
            continue;
        }
        let library = knd == kind::META && id == LIBRARY;
        let mut state = start.clone();
        // The dots of the creations applied so far (the delete after them).
        let mut created: Vec<Dot> = vec![];
        for e in &es {
            match &e.op {
                EditOp::Create { doc } => {
                    // Only into a record never held here (one the base deleted stays deleted).
                    if rep.record(id).is_some() && state.is_none() {
                        continue;
                    }
                    if let Some(mut c) = parse(&knd, doc) {
                        if library {
                            // Created on another branch: no links, a bundle only if on the path.
                            if let Doc::Meta(m) = &mut c {
                                let keep: Vec<String> = m.h.keys().cloned().collect();
                                let mut clean = MetaDoc::default();
                                for k in keep {
                                    let (v, s) = (m.get(&k).cloned().unwrap_or(Value::Null), m.h[&k].clone());
                                    let mut d = Doc::Meta(clean);
                                    set(&mut d, &k, &v, &s, cx.path, true);
                                    let Doc::Meta(x) = d else { unreachable!() };
                                    clean = x;
                                }
                                *m = clean;
                            }
                        }
                        state = Some(match state {
                            None => c,
                            Some(s) => sibling(s, c),
                        });
                        created.push(e.dot.clone());
                    }
                }
                EditOp::Set { field, value, stamp } => {
                    if let Some(d) = &mut state {
                        set(d, field, value, stamp, cx.path, library);
                    }
                }
                EditOp::Elem { set, elem: el, add, rem } => {
                    if let Some(d) = &mut state {
                        elem(d, set, el, add, rem);
                    }
                }
                EditOp::Tidy { .. } => {}
                EditOp::Delete { seen, known } => {
                    // An edit of mine after it: the record lived on in my view
                    // (a concurrent edit brought it back), so the delete is void.
                    let later = es.iter().skip_while(|x| !std::ptr::eq(*x, e)).skip(1).any(|x| !matches!(x.op, EditOp::Delete { .. }));
                    // A version the delete saw: one it replaced, or one my
                    // replica's vector covered then (a version of mine on top
                    // of it replaced it before the delete).
                    let saw = |d: &Dot| seen.contains(d) || known.covers(d);
                    // The base holds nothing of the record: what is left is
                    // what my own entries created here, and the delete saw
                    // it if it covers their dots (an entry another device's
                    // version came in by, adopted, but a delete from before
                    // it arrived did not see, stays).
                    let saw_all = if cur.vers.is_empty() { !created.is_empty() && created.iter().all(saw) } else { cur.vers.iter().all(|x| saw(&x.dot)) };
                    if !later && state.is_some() && saw_all {
                        state = None;
                    }
                }
            }
        }
        match (&state, &start) {
            (None, None) => out.done += 1,
            (None, Some(_)) => out.writes.push(Write::Delete { id: id.into(), base }),
            (Some(s), _) if Some(s) == start.as_ref() => out.done += 1,
            (Some(s), _) => {
                let (doc, key) = match s {
                    Doc::Item(d) => {
                        let t = tree.get_or_insert_with(|| folder_tree(rep, &mut open));
                        let fs: Vec<String> = d.folder_list().into_iter().filter(|f| t.folders.contains_key(f)).collect();
                        (serde_json::to_string(d).unwrap_or_default(), t.key_of(&fs))
                    }
                    Doc::Folder(d) => (serde_json::to_string(d).unwrap_or_default(), None),
                    Doc::Meta(d) => (serde_json::to_string(d).unwrap_or_default(), None),
                };
                if key.as_ref().is_some_and(|k| !cx.open_keys.contains(k)) {
                    pend(&mut out);
                    continue;
                }
                out.writes.push(Write::Put { id: id.into(), kind: knd, doc, key, base });
            }
        }
    }
    for e in tidies {
        replay_tidy(e, rep, cx, &mut open, &mut tree, &mut out);
    }
    Ok(out)
}

/// A tidy intent on the fresh base (after this replay's other writes): the
/// shown copies of content `ch` in lock scope `scope`, as they are now, go
/// through `plan_tidy` keeping `e.id`; nothing if `e.id` is gone or alone.
fn replay_tidy(e: &Edit, rep: &Replica, cx: &Ctx, open: &mut impl FnMut(&Record, &Version) -> Option<String>, tree: &mut Option<Tree>, out: &mut Replayed) {
    let EditOp::Tidy { ch, scope } = &e.op else { return };
    let t = tree.get_or_insert_with(|| folder_tree(rep, open)).clone();
    // Current documents: this replay's writes first, then the base.
    let mut written: BTreeMap<String, Option<ItemDoc>> = BTreeMap::new();
    for w in &out.writes {
        match w {
            Write::Put { id, kind: k, doc, .. } if k == kind::ITEM => {
                written.insert(id.clone(), serde_json::from_str(doc).ok());
            }
            Write::Delete { id, .. } => {
                written.insert(id.clone(), None);
            }
            _ => {}
        }
    }
    let mut members: Vec<(String, ItemDoc)> = vec![];
    for r in rep.records().filter(|r| r.kind == kind::ITEM && r.is_live()) {
        let doc = match written.get(&r.id) {
            Some(d) => d.clone(),
            None if merge::readable(&r.vers, cx.open_keys) => merge::decode::<ItemDoc>(r, open).and_then(|s| merge::merge_item(&s)),
            None => None,
        };
        let Some(d) = doc else { continue };
        let fs: Vec<String> = d.folder_list().into_iter().filter(|f| t.folders.contains_key(f)).collect();
        if d.file.ch == *ch && t.scope_of(&fs) == *scope {
            members.push((r.id.clone(), d));
        }
    }
    if members.len() < 2 || !members.iter().any(|(id, _)| *id == e.id) {
        out.done += 1;
        return;
    }
    let mut clock = crate::hlc::Clock::new(rep.device().to_string());
    let Some(plan) = crate::dedupe::plan_tidy(&members, Some(&e.id), &mut clock, 0) else { return };
    let base_of = |id: &str| rep.record(id).map(|r| r.vers.iter().map(|x| x.dot.clone()).collect::<Vec<Dot>>()).unwrap_or_default();
    let fs: Vec<String> = plan.keep.1.folder_list().into_iter().filter(|f| t.folders.contains_key(f)).collect();
    let key = t.key_of(&fs);
    if key.as_ref().is_some_and(|k| !cx.open_keys.contains(k)) {
        out.pending.push(e.clone());
        return;
    }
    let gone: BTreeSet<&String> = plan.delete.iter().collect();
    out.writes.retain(|w| match w {
        Write::Put { id, .. } | Write::Delete { id, .. } => *id != plan.keep.0 && !gone.contains(id),
    });
    out.writes.push(Write::Put { id: plan.keep.0.clone(), kind: kind::ITEM.into(), doc: serde_json::to_string(&plan.keep.1).unwrap_or_default(), key, base: base_of(&plan.keep.0) });
    for id in &plan.delete {
        out.writes.push(Write::Delete { id: id.clone(), base: base_of(id) });
    }
}

/// How far apart two clocks may be for [`adopt`]: versions this
/// device held `CARRY_MARGIN_MS` before the rekey's `at` (its issuer's
/// clock) by its own clock are carried. With clocks further apart, a write
/// a removed device made after the rekey could pass (promise 35's condition).
pub const CARRY_MARGIN_MS: u64 = 10 * 60 * 1000;

/// Checkpoints of this replica's vector by local time: `(t, v)`
/// says "at time `t` this replica had seen every dot `v` covers". Local
/// metadata, not part of the replica. Not cleared when the replica is replaced
/// (a checkpoint says which dots were covered then, and a dot names one content
/// forever, so an old one only narrows what [`adopt`] carries). Losing one only
/// makes [`Seen::before`] older (safe).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Seen(pub Vec<(u64, VClock)>);

impl Seen {
    /// The finest slot: one checkpoint per minute.
    const MIN_GAP_MS: u64 = 60 * 1000;
    /// Hard cap (the slots give about 16 per doubling of age: some 210 over 200 days).
    const MAX: usize = 256;

    /// The slot of a checkpoint taken at `t`, seen at `now`: a width of a
    /// minute doubled while it stays at most 1/16 of the age, aligned to
    /// absolute time. Coarser slots contain finer ones, so a slot never
    /// empties: a checkpoint goes only when a newer one shares its slot.
    fn slot(now: u64, t: u64) -> (u64, u64) {
        let age = now.saturating_sub(t);
        let mut g = Self::MIN_GAP_MS;
        while g.saturating_mul(32) <= age {
            g *= 2;
        }
        (g, t / g)
    }

    /// Note the vector `v`, read before `now` was taken. Older checkpoints
    /// are thinned out: the newest of each slot ([`Self::slot`]) is kept.
    pub fn record(&mut self, now: u64, v: &VClock) {
        if self.0.last().is_some_and(|(_, l)| l == v) {
            return;
        }
        self.0.push((now, v.clone()));
        let mut slots = BTreeSet::new();
        let mut keep: Vec<(u64, VClock)> = Vec::with_capacity(self.0.len());
        for (t, v) in self.0.drain(..).rev() {
            if slots.insert(Self::slot(now, t)) && keep.len() < Self::MAX {
                keep.push((t, v));
            }
        }
        keep.reverse();
        self.0 = keep;
    }

    /// The vector held at local time `t` (the last checkpoint taken by then).
    pub fn before(&self, t: u64) -> Option<&VClock> {
        self.0.iter().rev().find(|(x, _)| *x <= t).map(|(_, v)| v)
    }

    /// What [`adopt`] may carry when following rekeys issued at `ats` (the
    /// documents on the new path that are not on mine): the vector held
    /// [`CARRY_MARGIN_MS`] before the earliest of them. None: nothing.
    pub fn safe(&self, ats: &[u64]) -> Option<&VClock> {
        self.before(Self::safe_time(ats)?)
    }

    /// The local time [`Self::safe`] looks at: [`CARRY_MARGIN_MS`] before the
    /// earliest of `ats`. What was brought back after it ([`Revived`]) is not
    /// carried.
    pub fn safe_time(ats: &[u64]) -> Option<u64> {
        ats.iter().min()?.checked_sub(CARRY_MARGIN_MS)
    }
}

/// The time a rekey counts at for [`Seen::safe`]: its issuer's clock
/// `at`, or when this device first received the document if that was earlier.
/// An issuer whose clock runs fast would otherwise push the margin past
/// writes it never saw; this only ever moves the time earlier, so the error
/// is to carry less.
pub fn carry_time(at: u64, first_heard: Option<u64>) -> u64 {
    first_heard.map_or(at, |h| h.min(at))
}

/// Versions the checksum repair (`Replica::restore_lost`) brought back into
/// this replica, with the local time of each. A checkpoint
/// ([`Seen`]) holds a vector, which covers a dot whether it is held or not: a
/// version a later state replaced is covered but dead here, and a peer
/// that is cut off can offer it again, with content of its own, at equal
/// vectors. [`adopt`] must not carry a version that came back after the
/// checkpoint it goes by. Local metadata like [`Seen`]; cleared when the
/// replica is replaced.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Revived {
    /// Entries at or before this time may have been dropped (the cap): what
    /// was revived then is unknown, so a checkpoint before it carries nothing.
    pub floor: u64,
    pub dots: Vec<(u64, Dot)>,
}

impl Revived {
    /// More than this many are thinned: the oldest go and `floor` rises.
    const MAX: usize = 4096;

    pub fn is_empty(&self) -> bool {
        self.floor == 0 && self.dots.is_empty()
    }

    /// Note that `dots` came back at `t`. A dot that came back again counts at
    /// the later time. Returns whether anything changed.
    pub fn note(&mut self, t: u64, dots: impl IntoIterator<Item = Dot>) -> bool {
        self.absorb(dots.into_iter().map(|d| (t, d)))
    }

    /// Take in entries (another copy of the log, with their own times).
    pub fn absorb(&mut self, entries: impl IntoIterator<Item = (u64, Dot)>) -> bool {
        let mut changed = false;
        for (t, d) in entries {
            match self.dots.iter_mut().find(|(_, x)| *x == d) {
                Some((u, _)) if *u >= t => {}
                Some((u, _)) => {
                    *u = t;
                    changed = true;
                }
                None => {
                    self.dots.push((t, d));
                    changed = true;
                }
            }
        }
        if self.dots.len() > Self::MAX {
            self.dots.sort_by_key(|(t, _)| *t);
            let over = self.dots.len() - Self::MAX;
            if let Some((t, _)) = self.dots.drain(..over).next_back() {
                self.floor = self.floor.max(t);
            }
            changed = true;
        }
        changed
    }

    /// The dots that came back after local time `t`; None when entries from
    /// after `t` may have been dropped, so nothing can be told.
    pub fn after(&self, t: u64) -> Option<BTreeSet<Dot>> {
        (self.floor <= t).then(|| self.dots.iter().filter(|(u, _)| *u > t).map(|(_, d)| d.clone()).collect())
    }
}

/// What a follower carries besides its own edits. The base is the
/// issuer's replica, so a version the issuer never saw is not in it, even
/// when this device received it long before the rekey (a photo a removed
/// device added and synced here, but not to the issuer). Such a version was
/// made before the rekey if this device already held it then: `safe` is the
/// vector it had [`CARRY_MARGIN_MS`] before the rekey ([`Seen::safe`]). A
/// removed device's later writes, which can reach a device that does not yet
/// know of the removal, come after that and are not taken (promise 35).
///
/// For each record of the old replica `rep`, the current versions `safe`
/// covers and the `cut` does not are merged into one `create` entry (its
/// stamps are their authors', not mine), replayed by [`replay`] like my own:
/// a record never held in the new epoch is created, a live one merges it as
/// a sibling (stamps decide, so nothing regresses), one the base deleted
/// stays deleted. Not carried: device and member records (each device
/// writes its own), the library record (the issuer's), and locked versions
/// whose key is not open (`open` fails). A version replaced by a later one
/// (another device's edit) is no longer in the replica and is not carried.
///
/// Nor is a delete (a tomb) this device received: a record the removed device
/// erased and synced here, but not to the issuer, is live in the base, and
/// the new epoch holds it again. That is on purpose: it keeps what a
/// lost or stolen device could erase before it was cut off, the model carries
/// pairs only (a tomb has none), and a wrong revival costs a deletion to do
/// again where a wrong delete would lose a photo. Only my own deletes are
/// replayed (the log), over what they saw.
///
/// Nor is one in `revived`: the checksum repair brought it back
/// after the checkpoint `safe` was taken ([`Revived::after`]), so the
/// vector's cover of its dot says nothing about when its content arrived.
pub fn adopt(rep: &Replica, cut: &VClock, safe: &VClock, revived: &BTreeSet<Dot>, mut open: impl FnMut(&Record, &Version) -> Option<String>) -> Vec<Edit> {
    let mut out = vec![];
    for r in rep.records() {
        let carried = r.kind == kind::ITEM || r.kind == kind::FOLDER || r.kind == VAULT || (r.kind == kind::META && r.id != LIBRARY);
        if !carried {
            continue;
        }
        let vers: Vec<Version> = r.vers.iter().filter(|x| safe.covers(&x.dot) && !cut.covers(&x.dot) && !revived.contains(&x.dot)).cloned().collect();
        let Some(dot) = vers.iter().map(|x| x.dot.clone()).max() else { continue };
        let sub = Record { id: r.id.clone(), kind: r.kind.clone(), vers, tombs: vec![] };
        let doc = if r.kind == VAULT {
            sub.vers.iter().max_by(|a, b| a.dot.cmp(&b.dot)).and_then(|v| open(&sub, v))
        } else {
            match merged(&sub, &mut open) {
                Some(Some(Doc::Item(d))) => serde_json::to_string(&d).ok(),
                Some(Some(Doc::Folder(d))) => serde_json::to_string(&d).ok(),
                Some(Some(Doc::Meta(d))) => serde_json::to_string(&d).ok(),
                _ => None,
            }
        };
        if let Some(doc) = doc {
            out.push(Edit { id: r.id.clone(), kind: r.kind.clone(), dot, op: EditOp::Create { doc } });
        }
    }
    out
}
