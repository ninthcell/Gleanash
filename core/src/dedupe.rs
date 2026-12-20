//! Entries with equal content shown as one.
//!
//! The store is not touched: records stay separate, and the view groups the
//! shown ones by (locked folder, content hash) and shows each group as one
//! entry, merged across its records the way siblings are merged inside one
//! record. Nothing here writes; the plans below give the documents a user
//! action writes (to every member, in one commit).
//!
//! Rules (where they differ from the design document, see verify/notes/dedupe.md):
//! - group key: the item's lock scope ([`ItemView::scope`]: every locked
//!   folder above it, VERIFY_FINDINGS C2/C3; None = none) and `file.ch`. Items
//!   without a hash, and items this device does not show (hidden, needing an
//!   old password, broken), are alone.
//! - representative: the smallest member id.
//! - `name`, `star`, `annotation`, `url`: the larger stamp, ties to the
//!   smaller record id. Tags and folders: per element, as siblings. File
//!   fields (with `ch`): the representative's.
//! - trash: see [`in_trash`] (a trash of a merged entry covers the copies
//!   that existed then; anything else out of the trash keeps it out).

use crate::hlc::Clock;
use crate::merge::{decode, join_rest, join_sets, join_stamps, merge_item, ItemDoc, ItemView, Tree, View};
use crate::store::{Record, Replica, Version};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The content hash of a file: standard base64 (padded) of the SHA-256 of
/// the original's bytes. The apps compute it with their own SHA-256 (the
/// desktop's `sha2`, the browser's `crypto.subtle`); this one is the
/// reference (the parity tests compare them).
pub fn content_hash(bytes: &[u8]) -> String {
    crate::sha256::b64e(&crate::sha256::sha256(bytes))
}

/// (lock scope or None, content hash).
pub type GroupKey = (Option<String>, String);

/// The group key of a shown item (None: no hash, alone).
pub fn group_key(v: &ItemView) -> Option<GroupKey> {
    (!v.file.ch.is_empty()).then(|| (v.scope.clone(), v.file.ch.clone()))
}

/// A merged entry of two or more records.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Group {
    /// The merged document ([`merge_entry`]).
    pub doc: ItemDoc,
    /// As shown: `id` = representative, `members` = every record id.
    pub item: ItemView,
}

fn st<'a>(d: &'a ItemDoc, k: &str) -> &'a str {
    d.h.get(k).map(String::as_str).unwrap_or("")
}

/// Does this record's trash cover every copy of its content? A trash written
/// after the hash was known (by trashing an entry of that content). A trash
/// older than the hash (made before the copies were known to be equal, e.g.
/// one of two old duplicates thrown away) covers only its record.
pub fn covers(d: &ItemDoc) -> bool {
    d.deleted > 0 && !d.file.ch.is_empty() && st(d, "file") < st(d, "deleted")
}

/// When a record not in the trash was last put (or brought back) out of it:
/// its `deleted` stamp, or for one never trashed its oldest stamp (creation).
fn out_stamp(d: &ItemDoc) -> &str {
    match d.h.get("deleted") {
        Some(s) => s,
        None => d.h.values().map(String::as_str).min().unwrap_or(""),
    }
}

/// An entry is in the trash iff every member is, or was out of it only
/// before the latest covering trash of a member ([`covers`]). So merging
/// alone never puts an entry in the trash, a trash of the merged entry also
/// holds for a copy added earlier on a device not seen yet, and a copy added
/// (or restored) after that trash brings the entry back (add beats trash).
pub fn in_trash(ms: &[&ItemDoc]) -> bool {
    let t = ms.iter().filter(|d| covers(d)).map(|d| st(d, "deleted")).max().unwrap_or("");
    !ms.is_empty() && ms.iter().all(|d| d.deleted > 0 || (!t.is_empty() && out_stamp(d) < t))
}

/// The merged document of a group's members (each the merge of its record's
/// siblings), in any order. One member: that document.
pub fn merge_entry(members: &[(&str, &ItemDoc)]) -> Option<ItemDoc> {
    let mut s: Vec<&(&str, &ItemDoc)> = members.iter().collect();
    s.sort_by(|a, b| a.0.cmp(b.0));
    let rep = s.first()?.1;
    let win = |k: &str| {
        let mut b = 0;
        for i in 1..s.len() {
            if st(s[i].1, k) > st(s[b].1, k) {
                b = i;
            }
        }
        s[b].1
    };
    let mut out = ItemDoc { name: win("name").name.clone(), star: win("star").star, annotation: win("annotation").annotation.clone(), cite: rep.cite.clone(), url: win("url").url.clone(), file: rep.file.clone(), ..Default::default() };
    for (_, d) in &s {
        join_stamps(&mut out.h, &d.h);
        join_sets(&mut out.tags, &d.tags);
        join_sets(&mut out.folders, &d.folders);
        crate::board::join(&mut out.elements, &d.elements);
    }
    // The representative's file and paper metadata (with their own stamps).
    for k in ["file", "cite"] {
        match rep.h.get(k) {
            Some(s) => out.h.insert(k.into(), s.clone()),
            None => out.h.remove(k),
        };
    }
    let docs: Vec<&ItemDoc> = s.iter().map(|(_, d)| *d).collect();
    out.rest = join_rest(&docs, |k| if k == "file" { rep } else { win(k) });
    if in_trash(&docs) {
        let mut best: Option<&ItemDoc> = None;
        for d in docs.iter().filter(|d| d.deleted > 0) {
            if best.is_none_or(|b| st(d, "deleted") > st(b, "deleted")) {
                best = Some(d);
            }
        }
        out.deleted = best.map_or(0, |d| d.deleted);
    }
    out.h.retain(|_, v| !v.is_empty());
    Some(out)
}

/// What an edit of an entry writes: `f` edits the merged document once (its
/// stamps beat everything this device sees), and every member gets the
/// result with its own file fields and its own trash state unless `f`
/// changed them. The members then carry the whole merged state, so they show
/// the edit even apart (another device holding only some of them, a group
/// split later by a locked folder). Members: `(record id, merged siblings)`.
pub fn plan_edit<R>(members: &[(String, ItemDoc)], c: &mut Clock, now: u64, f: impl FnOnce(&mut ItemDoc, &mut Clock, u64) -> R) -> (Vec<(String, ItemDoc)>, R) {
    let refs: Vec<(&str, &ItemDoc)> = members.iter().map(|(i, d)| (i.as_str(), d)).collect();
    let mut m = merge_entry(&refs).unwrap_or_default();
    let (del0, file0) = (st(&m, "deleted").to_string(), st(&m, "file").to_string());
    let r = f(&mut m, c, now);
    let (trash, file) = (st(&m, "deleted") != del0, st(&m, "file") != file0);
    let out = members
        .iter()
        .map(|(id, own)| {
            let mut d = m.clone();
            let mut keep = |k: &str| match own.h.get(k) {
                Some(s) => d.h.insert(k.into(), s.clone()),
                None => d.h.remove(k),
            };
            if !file {
                keep("file");
            }
            if !trash {
                keep("deleted");
            }
            if !file {
                d.file = own.file.clone();
                // So are the unknown fields of the file group (those without
                // a stamp of their own, [`ItemDoc::rest`]).
                d.rest.retain(|k, _| m.h.contains_key(k));
                d.rest.extend(own.rest.iter().filter(|(k, _)| !m.h.contains_key(*k)).map(|(k, v)| (k.clone(), v.clone())));
            }
            if !trash {
                d.deleted = own.deleted;
            }
            (id.clone(), d)
        })
        .collect();
    (out, r)
}

/// "정리": the merged result written to one member (its own file), the other
/// members deleted, in one commit. The member kept is `keep` (the apps pass
/// the first member, representative first, whose original they hold, so the
/// one copy of the file that is surely somewhere is the one kept), or the
/// representative.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tidy {
    pub keep: (String, ItemDoc),
    pub delete: Vec<String>,
}

pub fn plan_tidy(members: &[(String, ItemDoc)], keep: Option<&str>, c: &mut Clock, now: u64) -> Option<Tidy> {
    let mut s: Vec<&(String, ItemDoc)> = members.iter().collect();
    s.sort_by(|a, b| a.0.cmp(&b.0));
    if let Some(i) = keep.and_then(|k| s.iter().position(|(id, _)| id == k)) {
        let x = s.remove(i);
        s.insert(0, x);
    }
    let ((rid, rdoc), rest) = s.split_first()?;
    let docs: Vec<&ItemDoc> = s.iter().map(|(_, d)| d).collect();
    let want = in_trash(&docs);
    let (mut v, _) = plan_edit(members, c, now, |_, _, _| ());
    let mut d = v.iter_mut().find(|(i, _)| i == rid).map(|x| std::mem::take(&mut x.1)).unwrap_or_else(|| (*rdoc).clone());
    if (d.deleted > 0) != want {
        d.set_trashed(want, c, now);
    }
    Some(Tidy { keep: (rid.clone(), d), delete: rest.iter().map(|(i, _)| i.clone()).collect() })
}

/// The context of an add whose file is already in the library (§6): its
/// folders and tags are added, an address kept, and the entry leaves the
/// trash. Returns whether anything changed.
pub fn apply_add(d: &mut ItemDoc, folders: &[String], tags: &[String], url: &str, c: &mut Clock, now: u64) -> bool {
    let mut changed = false;
    let have = d.folder_list();
    for f in folders.iter().filter(|f| !have.contains(f)) {
        d.add_folder(f, c, now);
        changed = true;
    }
    let have = d.tag_list();
    for t in tags.iter().map(|t| t.trim()).filter(|t| !t.is_empty() && !have.iter().any(|h| h == t)) {
        d.add_tag(t, c, now);
        changed = true;
    }
    if d.url.is_empty() && !url.trim().is_empty() {
        d.set_url(url.trim(), c, now);
        changed = true;
    }
    if d.deleted > 0 {
        d.set_trashed(false, c, now);
        changed = true;
    }
    changed
}

impl View {
    /// What the user sees: every shown record not in a group, and one merged
    /// entry per group (unordered).
    pub fn entries(&self) -> impl Iterator<Item = &ItemView> + '_ {
        self.items.values().filter(|v| !self.rep_of.contains_key(&v.id)).chain(self.groups.values().map(|g| &g.item))
    }
    /// The entry shown under this id (None: not shown, or shown as another id).
    pub fn entry(&self, id: &str) -> Option<&ItemView> {
        match self.rep_of.get(id) {
            Some(r) if r == id => self.groups.get(id).map(|g| &g.item),
            Some(_) => None,
            None => self.items.get(id),
        }
    }
    /// The id of the entry that shows record `id`.
    pub fn shown_as(&self, id: &str) -> Option<&str> {
        match self.rep_of.get(id) {
            Some(r) => Some(r),
            None => self.items.get(id).map(|v| v.id.as_str()),
        }
    }
    /// The records of the entry shown as `id` (empty if none).
    pub fn members_of(&self, id: &str) -> Vec<String> {
        match self.entry(id) {
            Some(v) if !v.members.is_empty() => v.members.clone(),
            Some(_) => vec![id.to_string()],
            None => vec![],
        }
    }
    /// What a stored reference `{src, sch}` (a clip's, a board element's)
    /// points to here: (1) the entry that shows the record `src`; (2) else a
    /// shown entry with content hash `sch`, one in the lock scope `scope`
    /// first; (3) else None (deleted, or in a locked folder not opened). Only
    /// entries `fits` takes count.
    pub fn resolve(&self, src: &str, sch: &str, scope: Option<&str>, fits: impl Fn(&ItemView) -> bool) -> Option<&ItemView> {
        if let Some(e) = self.shown_as(src).and_then(|id| self.entry(id)).filter(|e| fits(e)) {
            return Some(e);
        }
        if sch.is_empty() {
            return None;
        }
        let mut same = self.entries().filter(|e| e.file.ch == sch && fits(e)).collect::<Vec<_>>();
        same.sort_by(|x, y| x.id.cmp(&y.id));
        same.iter().copied().find(|e| e.scope.as_deref() == scope).or_else(|| same.first().copied())
    }
    /// The entry an added file with hash `ch` in lock scope `scope`
    /// ([`Tree::scope_of`]; None: outside locked folders) would join. A
    /// scan; [`crate::merge::Merger::find`] uses its index.
    pub fn find(&self, scope: Option<&str>, ch: &str) -> Option<&str> {
        if ch.is_empty() {
            return None;
        }
        self.items.values().find(|v| v.file.ch == ch && v.scope.as_deref() == scope).and_then(|v| self.shown_as(&v.id))
    }
}

/// The entry of a group: `docs` sorted by id, at least two.
fn build_group(tree: &Tree, key: &GroupKey, docs: &[(String, ItemDoc)], items: &BTreeMap<String, ItemView>) -> Group {
    let refs: Vec<(&str, &ItemDoc)> = docs.iter().map(|(i, d)| (i.as_str(), d)).collect();
    let doc = merge_entry(&refs).unwrap_or_default();
    let mut item = doc.view(&docs[0].0);
    item.folders.retain(|f| tree.folders.contains_key(f));
    // The group's scope (and sealing folder), also if the merged folder set
    // lost it (members removing each other's folders): grouping never moves
    // content out.
    item.scope = key.0.clone();
    item.vault = items.get(&docs[0].0).and_then(|x| x.vault.clone());
    item.siblings = docs.iter().map(|(i, _)| items.get(i).map_or(1, |x| x.siblings)).max().unwrap_or(1);
    item.members = docs.iter().map(|(i, _)| i.clone()).collect();
    Group { doc, item }
}

/// Group a freshly built view (`merge::view`). `doc_of` decodes a record.
pub(crate) fn group_all(v: &mut View, doc_of: &mut dyn FnMut(&str) -> Option<ItemDoc>) {
    let mut idx: BTreeMap<GroupKey, Vec<String>> = BTreeMap::new();
    for (id, iv) in &v.items {
        if let Some(k) = group_key(iv) {
            idx.entry(k).or_default().push(id.clone());
        }
    }
    for (k, ids) in idx.into_iter().filter(|(_, ids)| ids.len() > 1) {
        let docs: Vec<(String, ItemDoc)> = ids.iter().filter_map(|id| doc_of(id).map(|d| (id.clone(), d))).collect();
        if docs.len() < 2 {
            continue;
        }
        let g = build_group(&v.tree, &k, &docs, &v.items);
        for m in &g.item.members {
            v.rep_of.insert(m.clone(), g.item.id.clone());
        }
        v.groups.insert(g.item.id.clone(), g);
    }
}

/// The content index of [`crate::merge::Merger`]: shown records by group
/// key and the representative of each group. An update regroups only the
/// keys of records that moved or were decoded again (decrypting the members
/// of those groups again: no documents are kept, which at 50,000 items with
/// 10 % copies saved about 33 MB), so its cost is the size of the groups
/// touched, not of the library.
#[derive(Clone, Debug, Default)]
pub(crate) struct Grouper {
    /// Sorted ids (most keys have one: a vector, not a tree).
    index: HashMap<GroupKey, Vec<String>>,
    key: HashMap<String, GroupKey>,
    /// Group key → its representative (a key of `view.groups`).
    rep: HashMap<GroupKey, String>,
}

impl Grouper {
    pub(crate) fn first(&self, k: &GroupKey) -> Option<&String> {
        self.index.get(k).and_then(|s| s.iter().next())
    }

    fn doc(rep: &Replica, id: &str, open: &mut impl FnMut(&Record, &Version) -> Option<String>) -> Option<ItemDoc> {
        let r = rep.record(id).filter(|r| r.is_live())?;
        decode::<ItemDoc>(r, open).and_then(|s| merge_item(&s))
    }

    /// Regroup after the per-record view changed for `ids` (`rebuild`: from
    /// scratch). Returns the ids whose entry may have changed and the
    /// replacements (see [`crate::merge::Changes`]).
    pub(crate) fn update(&mut self, v: &mut View, rep: &Replica, ids: BTreeSet<String>, rebuild: bool, open: &mut impl FnMut(&Record, &Version) -> Option<String>) -> (BTreeSet<String>, BTreeMap<String, String>) {
        let ids: BTreeSet<String> = if rebuild {
            *self = Grouper::default();
            v.groups.clear();
            v.rep_of.clear();
            v.items.keys().cloned().collect()
        } else {
            ids
        };
        let mut dirty: BTreeSet<GroupKey> = BTreeSet::new();
        for id in &ids {
            let new = v.items.get(id).and_then(group_key);
            let old = self.key.get(id).cloned();
            dirty.extend(old.iter().cloned());
            dirty.extend(new.iter().cloned());
            if old != new {
                if let Some(k) = old {
                    if let Some(s) = self.index.get_mut(&k) {
                        if let Ok(i) = s.binary_search(id) {
                            s.remove(i);
                        }
                        if s.is_empty() {
                            self.index.remove(&k);
                        }
                    }
                    self.key.remove(id);
                }
                if let Some(k) = new {
                    let s = self.index.entry(k.clone()).or_default();
                    if let Err(i) = s.binary_search(id) {
                        s.insert(i, id.clone());
                    }
                    self.key.insert(id.clone(), k);
                }
            }
        }
        // Take every touched group out first: a record may move between keys.
        let mut old: BTreeMap<GroupKey, Group> = BTreeMap::new();
        for k in &dirty {
            if let Some(g) = self.rep.remove(k).and_then(|r| v.groups.remove(&r)) {
                for m in &g.item.members {
                    v.rep_of.remove(m);
                }
                old.insert(k.clone(), g);
            }
        }
        let mut new: BTreeMap<GroupKey, Group> = BTreeMap::new();
        for k in &dirty {
            let Some(ms) = self.index.get(k).filter(|s| s.len() > 1).cloned() else { continue };
            let docs: Vec<(String, ItemDoc)> = ms.iter().filter_map(|id| Grouper::doc(rep, id, open).map(|d| (id.clone(), d))).collect();
            if docs.len() < 2 {
                continue;
            }
            let g = build_group(&v.tree, k, &docs, &v.items);
            for m in &g.item.members {
                v.rep_of.insert(m.clone(), g.item.id.clone());
            }
            self.rep.insert(k.clone(), g.item.id.clone());
            v.groups.insert(g.item.id.clone(), g.clone());
            new.insert(k.clone(), g);
        }
        if rebuild {
            return Default::default();
        }
        let mut entries = ids.clone();
        for k in &dirty {
            let (o, n) = (old.get(k), new.get(k));
            if o != n {
                for g in o.into_iter().chain(n) {
                    entries.extend(g.item.members.iter().cloned());
                }
            }
        }
        let mut replaced = BTreeMap::new();
        for g in old.values() {
            let a = &g.item.id;
            if v.entry(a).is_none() {
                if let Some(b) = g.item.members.iter().find_map(|m| v.shown_as(m)) {
                    replaced.insert(a.clone(), b.to_string());
                }
            }
        }
        // Records shown alone before (moved, or joined by a new copy).
        let was_grouped: BTreeSet<&String> = old.values().flat_map(|g| g.item.members.iter()).collect();
        let joined = new.values().flat_map(|g| g.item.members.iter()).filter(|m| !was_grouped.contains(m));
        for id in ids.iter().chain(joined) {
            if !replaced.contains_key(id) && v.entry(id).is_none() {
                if let Some(b) = v.shown_as(id) {
                    replaced.insert(id.clone(), b.to_string());
                }
            }
        }
        (entries, replaced)
    }
}

#[cfg(test)]
mod tests;
