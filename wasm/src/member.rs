//! Membership and key epochs for the web app,
//! `gleanash_core::member` as JSON calls, format v4. No key enters here: the
//! core hands out the texts to sign and the AADs to wrap with, JavaScript
//! does the cryptography (Web Crypto and `pqc.*`) and hands back what
//! verified (`ok`: the checks that passed, from `rekey.checks` /
//! `member.checks` → `HCrypto.verifyChecks`).
//!
//! - `member.id {sign}`, `member.bound_lib {sign}`, `member.is_current_lib
//!   {lib}`, `member.card_hash {card}`, `member.cert_input
//!   {lib, sign, rk, by, epoch, at}`, `member.device_input {lib, device,
//!   member}`, `member.checks {lib, chains}`, `member.cascade {members,
//!   targets}`, `member.seniority {chain}`, `member.repair_input {lib, room,
//!   offer, join, sign, rk, chain}`, `member.repair_chain_ok {lib, chain, ok}`.
//! - `rekey.draft {lib, from, issuer, at, cut, members, removed}` → `{doc,
//!   wraps: [{member, rk, aad}]}`; fill `wraps`, then
//!   `rekey.signing_input {doc}` → `{input, id, epoch, fp}`, sign, set `sig`.
//!   `rekey.wrap_aad {doc, member}`: the AAD of a member's wrap (to unwrap mine).
//!   `admit.signing_input {admit}` → `{input, aad}`.
//! - `docs.pack {rekeys, admits, skip?}` → a `DocSet` (wire form, every card
//!   once, minus the hashes in `skip`); `docs.unpack {set, cards?}` →
//!   `{rekeys, admits, held: {rekeys, admits, missing}}` (`cards`: cards the
//!   page already has).
//! - Over the set of known documents (stateless; pass them every time, as
//!   `docs` / `admits` or as one `set`):
//!   `rekey.checks {docs, admits}`, `rekey.tree {lib, docs, admits, ok}` (a
//!   summary), `rekey.choose {…, me, chain}`, `rekey.cuts {…, epoch}`,
//!   `rekey.members {…, epoch, chains, chain_ok}`, `rekey.overruled {…, to,
//!   targets, by}`, `rekey.intent_left
//!   {targets, members}`, `rekey.decide {…, me, chain, at, stay}` (the
//!   engine's `gleanash_sync::decide_here`), `rekey.repaired {…, me, at,
//!   admitted}` → `{answers, from, chain}` or null (the answers after a
//!   re-pair), `rekey.repair_removed {…, at, chains}`, `rekey.may_readmit
//!   {…, at, chain}`, `member.chain_ok {lib, chain, ok}`.
//! - `keychain.plan {lib, bundle, path, links}` (`KeyGap` if the bundle's base
//!   is not on the path or a link is missing), `keychain.aads {lib, base, to}`.
//! - The own-edit log: `carry.edits_of {id, kind, dot, before, after}`,
//!   `carry.delete_edit {id, kind, dot, seen, known?}`, `carry.compact {log}`,
//!   `carry.unsynced {log, cut}`, `carry.replay {h, entries, cut, keys,
//!   path}` (reads plaintexts from the library's cache: `NeedOpen` lists the
//!   versions to open first), `carry.seen_record {seen, now, v}` → seen,
//!   `carry.adopt {h, cut, seen, ats, revived, keys}` → entries (`NeedOpen`
//!   likewise).
//! - `rekey.cuts` → `{path, cuts, fps}` (fps: the path's fingerprints, G4).
//! - `replica.set_epoch {h, epoch, cuts, fps}` is in `replica.*`; `member.path_fps {path}`.

use crate::{args, fail, need_open, out, with_lib, Fail, Res};
use gleanash_core::member::carry::{self, Ctx, Edit};
use gleanash_core::member::keychain::{self, Bundle};
use gleanash_core::member::{self as m, Admit, Answers, Chain, DocSet, EpochId, MemberId, Rekey, SigCheck, Tree};
use gleanash_core::{Dot, VClock};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
struct Docs {
    #[serde(default)]
    lib: String,
    #[serde(default)]
    docs: Vec<Rekey>,
    #[serde(default)]
    admits: Vec<Admit>,
    /// The same documents in wire form (cards once), added to the above.
    #[serde(default)]
    set: Option<DocSet>,
    /// Checks that verified.
    #[serde(default)]
    ok: Vec<SigCheck>,
}

impl Docs {
    fn resolved(&self) -> (Vec<Rekey>, Vec<Admit>) {
        let (mut r, mut a) = (self.docs.clone(), self.admits.clone());
        if let Some(set) = &self.set {
            let (sr, sa, _) = set.unpack(&|_| None);
            r.extend(sr);
            a.extend(sa);
        }
        (r, a)
    }
    fn tree(&self) -> Tree {
        let ok: BTreeSet<SigCheck> = self.ok.iter().cloned().collect();
        let (r, a) = self.resolved();
        Tree::build(&self.lib, &r, &a, &ok)
    }
}

pub fn docs_op(name: &str, a: &str) -> Res {
    match name {
        "pack" => {
            #[derive(Deserialize)]
            struct A {
                #[serde(default)]
                rekeys: Vec<Rekey>,
                #[serde(default)]
                admits: Vec<Admit>,
                #[serde(default)]
                skip: BTreeSet<m::CardHash>,
            }
            let A { rekeys, admits, skip } = args(a)?;
            out(&DocSet::pack(&rekeys, &admits, &skip))
        }
        "unpack" => {
            #[derive(Deserialize)]
            struct A {
                set: DocSet,
                #[serde(default)]
                cards: Vec<m::Card>,
            }
            let A { set, cards } = args(a)?;
            let known = m::card_index(&cards);
            let (rekeys, admits, held) = set.unpack(&|h| known.get(h).cloned());
            out(&json!({"rekeys": rekeys, "admits": admits, "held": held}))
        }
        _ => Err(fail("UnknownOp", format!("docs.{name}"))),
    }
}

fn summary(t: &Tree) -> Value {
    let nodes: Vec<Value> = t
        .nodes
        .values()
        .map(|n| {
            json!({
                "epoch": n.epoch, "parent": n.parent, "children": n.children,
                "members": n.members.keys().collect::<Vec<_>>(),
                "issuer": n.doc.as_ref().map(|d| &d.issuer), "removed": n.doc.as_ref().map(|d| &d.removed), "at": n.doc.as_ref().map(|d| d.at),
            })
        })
        .collect();
    let admits: BTreeMap<&String, Vec<&MemberId>> = t.admits.iter().map(|(e, a)| (e, a.keys().collect())).collect();
    json!({"nodes": nodes, "admits": admits, "rejected": t.rejected, "main_line": t.main_line()})
}

pub fn member_op(name: &str, a: &str) -> Res {
    match name {
        "id" => {
            #[derive(Deserialize)]
            struct A {
                sign: String,
            }
            out(&m::member_id(&args::<A>(a)?.sign).ok_or_else(|| fail("BadArgs", "not an ML-DSA-87 signing key"))?)
        }
        "bound_lib" => {
            #[derive(Deserialize)]
            struct A {
                sign: String,
            }
            out(&m::bound_lib_id(&args::<A>(a)?.sign))
        }
        "is_current_lib" => {
            #[derive(Deserialize)]
            struct A {
                lib: String,
            }
            out(&m::is_current_lib(&args::<A>(a)?.lib))
        }
        "card_hash" => {
            #[derive(Deserialize)]
            struct A {
                card: m::Card,
            }
            out(&args::<A>(a)?.card.hash())
        }
        "recipient_ok" => {
            #[derive(Deserialize)]
            struct A {
                rk: String,
            }
            out(&m::recipient_key_ok(&args::<A>(a)?.rk))
        }
        "cert_input" => {
            #[derive(Deserialize)]
            struct A {
                lib: String,
                sign: String,
                rk: String,
                by: String,
                epoch: EpochId,
                at: u64,
            }
            let A { lib, sign, rk, by, epoch, at } = args(a)?;
            out(&m::cert_input(&lib, &sign, &rk, &by, &epoch, at))
        }
        "device_input" => {
            #[derive(Deserialize)]
            struct A {
                lib: String,
                device: String,
                member: String,
            }
            let A { lib, device, member } = args(a)?;
            out(&m::device_input(&lib, &device, &member))
        }
        "checks" => {
            #[derive(Deserialize)]
            struct A {
                lib: String,
                chains: Vec<Chain>,
            }
            let A { lib, chains } = args(a)?;
            let s: BTreeSet<SigCheck> = chains.iter().flat_map(|c| m::chain_checks(&lib, c)).collect();
            out(&s)
        }
        "cascade" => {
            #[derive(Deserialize)]
            struct A {
                members: BTreeMap<MemberId, Chain>,
                targets: BTreeSet<MemberId>,
            }
            let A { members, targets } = args(a)?;
            out(&m::cascade(&members, &targets))
        }
        "chain_ok" => {
            #[derive(Deserialize)]
            struct A {
                lib: String,
                chain: Chain,
                #[serde(default)]
                ok: Vec<SigCheck>,
            }
            let A { lib, chain, ok } = args(a)?;
            let ok: BTreeSet<SigCheck> = ok.into_iter().collect();
            out(&m::chain_ok(&lib, &chain, &ok))
        }
        // Re-pairing (PROTOCOL §9.4): the text to MAC, and which chains may ask.
        "repair_input" => {
            #[derive(Deserialize)]
            struct A {
                lib: String,
                room: String,
                offer: String,
                join: String,
                sign: String,
                rk: String,
                chain: Chain,
            }
            let A { lib, room, offer, join, sign, rk, chain } = args(a)?;
            out(&m::repair_input(&lib, &room, &offer, &join, &sign, &rk, &chain))
        }
        "repair_chain_ok" => {
            #[derive(Deserialize)]
            struct A {
                lib: String,
                chain: Chain,
                #[serde(default)]
                ok: Vec<SigCheck>,
            }
            let A { lib, chain, ok } = args(a)?;
            let ok: BTreeSet<SigCheck> = ok.into_iter().collect();
            out(&m::repair_chain_ok(&lib, &chain, &ok))
        }
        "seniority" => {
            #[derive(Deserialize)]
            struct A {
                chain: Chain,
            }
            out(&m::seniority(&args::<A>(a)?.chain))
        }
        // The fingerprints of a path of epochs (G4), for `replica.set_epoch`.
        "path_fps" => {
            #[derive(Deserialize)]
            struct A {
                path: Vec<EpochId>,
            }
            out(&m::path_fps(&args::<A>(a)?.path))
        }
        _ => Err(fail("UnknownOp", format!("member.{name}"))),
    }
}

pub fn rekey_op(name: &str, a: &str) -> Res {
    match name {
        "draft" => {
            #[derive(Deserialize)]
            struct A {
                lib: String,
                from: EpochId,
                issuer: MemberId,
                at: u64,
                cut: VClock,
                members: BTreeMap<MemberId, Chain>,
                #[serde(default)]
                removed: BTreeSet<MemberId>,
            }
            let A { lib, from, issuer, at, cut, members, removed } = args(a)?;
            if !members.contains_key(&issuer) || removed.contains(&issuer) {
                return Err(fail("BadArgs", "the issuer must stay a member"));
            }
            let doc = Rekey::draft(&lib, &from, &issuer, at, &cut, &members, &removed);
            let wraps: Vec<Value> = doc.members.iter().filter_map(|c| c.last()).map(|c| json!({"member": c.id(), "rk": c.rk, "aad": doc.wrap_aad(&c.id())})).collect();
            out(&json!({"doc": doc, "wraps": wraps}))
        }
        "signing_input" => {
            #[derive(Deserialize)]
            struct A {
                doc: Rekey,
            }
            let d = args::<A>(a)?.doc;
            out(&json!({"input": d.signing_input(), "id": d.id(), "epoch": d.epoch(), "fp": d.epoch().fp()}))
        }
        "wrap_aad" => {
            #[derive(Deserialize)]
            struct A {
                doc: Rekey,
                member: MemberId,
            }
            let A { doc, member } = args(a)?;
            out(&doc.wrap_aad(&member))
        }
        "decide" => {
            #[derive(Deserialize)]
            struct A {
                #[serde(flatten)]
                d: Docs,
                me: MemberId,
                #[serde(default)]
                chain: Chain,
                #[serde(default)]
                at: EpochId,
                #[serde(default)]
                stay: Answers,
            }
            let A { d, me, chain, at, stay } = args(a)?;
            out(&gleanash_sync::decide_here(&d.tree(), &me, &chain, &at, &stay))
        }
        // Re-pairing (§13.5): what becomes of the stored answers.
        "repaired" => {
            #[derive(Deserialize)]
            struct A {
                #[serde(flatten)]
                d: Docs,
                me: MemberId,
                #[serde(default)]
                at: EpochId,
                #[serde(default)]
                admitted: EpochId,
            }
            let A { d, me, at, admitted } = args(a)?;
            out(&gleanash_sync::repaired(&d.tree(), &me, &at, &admitted))
        }
        // Re-pairing: was the asker (the last card of `chains[0]`) disconnected? (PROTOCOL §9.4)
        "repair_removed" => {
            #[derive(Deserialize)]
            struct A {
                #[serde(flatten)]
                d: Docs,
                #[serde(default)]
                at: EpochId,
                chains: Vec<Chain>,
            }
            let A { d, at, chains } = args(a)?;
            out(&m::repair_removed(&d.tree(), &at, &chains))
        }
        // May a member in `at` admit the device of `chain` by itself?
        "may_readmit" => {
            #[derive(Deserialize)]
            struct A {
                #[serde(flatten)]
                d: Docs,
                #[serde(default)]
                at: EpochId,
                chain: Chain,
            }
            let A { d, at, chain } = args(a)?;
            out(&m::may_readmit(&d.tree(), &at, &chain))
        }
        "checks" => {
            let d: Docs = args(a)?;
            let (r, ad) = d.resolved();
            out(&Tree::checks(&r, &ad))
        }
        "tree" => {
            let d: Docs = args(a)?;
            out(&summary(&d.tree()))
        }
        "choose" => {
            #[derive(Deserialize)]
            struct A {
                #[serde(flatten)]
                d: Docs,
                me: MemberId,
                #[serde(default)]
                chain: Chain,
                #[serde(default)]
                at: EpochId,
                #[serde(default)]
                stay: Answers,
            }
            let A { d, me, chain, at, stay } = args(a)?;
            out(&m::choose(&d.tree(), &me, &chain, &at, &stay))
        }
        // §13.4: which frozen replicas to keep and which to serve.
        "kept_frozen" => {
            #[derive(Deserialize)]
            struct A {
                #[serde(flatten)]
                d: Docs,
                #[serde(default)]
                at: EpochId,
                now: u64,
                frozen: Vec<(EpochId, u64)>,
            }
            let A { d, at, now, frozen } = args(a)?;
            out(&m::kept_frozen(&d.tree(), &at, now, &frozen))
        }
        "cuts" => {
            #[derive(Deserialize)]
            struct A {
                #[serde(flatten)]
                d: Docs,
                epoch: EpochId,
            }
            let A { d, epoch } = args(a)?;
            let t = d.tree();
            out(&json!({"path": t.path_to(&epoch), "cuts": t.cuts_to(&epoch), "fps": t.fps_to(&epoch)}))
        }
        "members" => {
            #[derive(Deserialize)]
            struct A {
                #[serde(flatten)]
                d: Docs,
                epoch: EpochId,
                /// Chains from the member records of this epoch's replica.
                #[serde(default)]
                chains: Vec<Chain>,
                /// Their checks that verified (`member.checks`).
                #[serde(default)]
                chain_ok: Vec<SigCheck>,
            }
            let A { d, epoch, chains, chain_ok } = args(a)?;
            let ok: BTreeSet<SigCheck> = chain_ok.into_iter().chain(d.ok.iter().cloned()).collect();
            out(&d.tree().members_of(&epoch, &chains, &ok))
        }
        // §13.6: what a side of a contest overrules of a removal intent.
        "overruled" => {
            #[derive(Deserialize)]
            struct A {
                #[serde(flatten)]
                d: Docs,
                #[serde(default)]
                to: EpochId,
                targets: BTreeSet<MemberId>,
                #[serde(default)]
                by: Option<String>,
            }
            let A { d, to, targets, by } = args(a)?;
            out(&gleanash_sync::overruled(&d.tree(), &to, &targets, by.as_deref()))
        }
        "intent_left" => {
            #[derive(Deserialize)]
            struct A {
                targets: BTreeSet<MemberId>,
                members: BTreeMap<MemberId, Chain>,
            }
            let A { targets, members } = args(a)?;
            out(&m::intent_left(&targets, &members))
        }
        _ => Err(fail("UnknownOp", format!("rekey.{name}"))),
    }
}

pub fn admit_op(name: &str, a: &str) -> Res {
    match name {
        "signing_input" => {
            #[derive(Deserialize)]
            struct A {
                admit: Admit,
            }
            let ad = args::<A>(a)?.admit;
            out(&json!({"input": ad.signing_input(), "aad": ad.wrap_aad()}))
        }
        _ => Err(fail("UnknownOp", format!("admit.{name}"))),
    }
}

pub fn keychain_op(name: &str, a: &str) -> Res {
    match name {
        "plan" => {
            #[derive(Deserialize)]
            struct A {
                lib: String,
                bundle: Bundle,
                path: Vec<EpochId>,
                #[serde(default)]
                links: BTreeMap<String, String>,
            }
            let A { lib, bundle, path, links } = args(a)?;
            match keychain::unlock_plan(&bundle, &path, &links) {
                Ok(p) => out(&json!({"ring_aad": keychain::ring_aad(&lib, &bundle.base()), "start": p.start, "links": p.links.iter().map(|(e, s)| json!({"to": e, "sealed": s, "aad": keychain::link_aad(&lib, e)})).collect::<Vec<_>>()})),
                Err(e) => Err(Fail { name: "KeyGap".into(), msg: format!("cannot reach the current key: {e}"), data: json!(e) }),
            }
        }
        "aads" => {
            #[derive(Deserialize)]
            struct A {
                lib: String,
                #[serde(default)]
                base: Option<EpochId>,
                #[serde(default)]
                to: Option<EpochId>,
            }
            let A { lib, base, to } = args(a)?;
            out(&json!({"ring": base.map(|b| keychain::ring_aad(&lib, &b)), "link": to.as_ref().map(|t| keychain::link_aad(&lib, t)), "field": to.map(|t| keychain::link_field(&t))}))
        }
        _ => Err(fail("UnknownOp", format!("keychain.{name}"))),
    }
}

pub fn carry_op(name: &str, a: &str) -> Res {
    match name {
        "edits_of" => {
            #[derive(Deserialize)]
            struct A {
                id: String,
                kind: String,
                dot: Dot,
                before: Option<String>,
                after: String,
            }
            let A { id, kind, dot, before, after } = args(a)?;
            out(&carry::edits_of(&id, &kind, &dot, before.as_deref(), &after))
        }
        "delete_edit" => {
            #[derive(Deserialize)]
            struct A {
                id: String,
                kind: String,
                dot: Dot,
                seen: Vec<Dot>,
                #[serde(default)]
                known: VClock,
            }
            let A { id, kind, dot, seen, known } = args(a)?;
            out(&carry::delete_edit(&id, &kind, &dot, &seen, &known))
        }
        "compact" => {
            #[derive(Deserialize)]
            struct A {
                log: Vec<Edit>,
            }
            let mut log = args::<A>(a)?.log;
            carry::compact(&mut log);
            out(&log)
        }
        "unsynced" => {
            #[derive(Deserialize)]
            struct A {
                log: Vec<Edit>,
                cut: VClock,
            }
            let A { log, cut } = args(a)?;
            out(&carry::unsynced(&log, &cut))
        }
        "replay" => {
            #[derive(Deserialize)]
            struct A {
                h: u32,
                entries: Vec<Edit>,
                cut: VClock,
                #[serde(default)]
                keys: BTreeSet<String>,
                #[serde(default)]
                path: Vec<EpochId>,
            }
            let A { h, entries, cut, keys, path } = args(a)?;
            with_lib(h, |l| {
                // Every readable live version must have been opened first.
                let ids: BTreeSet<&str> = entries.iter().map(|e| e.id.as_str()).collect();
                let mut need = vec![];
                for r in l.rep.records().filter(|r| r.is_live() && (ids.contains(r.id.as_str()) || r.kind == "f")) {
                    need.extend(r.vers.iter().filter(|x| x.k.as_ref().map_or(true, |k| keys.contains(k)) && !l.plain.contains_key(&x.dot)).map(|x| x.dot.clone()));
                }
                if !need.is_empty() {
                    return Err(need_open(need));
                }
                let open = |_: &gleanash_core::Record, x: &gleanash_core::Version| l.plain.get(&x.dot).and_then(|(_, p)| p.clone());
                match carry::replay(&entries, &cut, &l.rep, &Ctx { open_keys: &keys, path: &path }, open) {
                    Ok(r) => out(&r),
                    Err(carry::NotReady) => Err(fail("NotReady", "the replica does not hold the new epoch's base yet")),
                }
            })
        }
        "seen_record" => {
            #[derive(Deserialize)]
            struct A {
                #[serde(default)]
                seen: carry::Seen,
                now: u64,
                v: VClock,
            }
            let A { mut seen, now, v } = args(a)?;
            seen.record(now, &v);
            out(&seen)
        }
        "revived_note" => {
            // Versions the checksum repair took back, with the time.
            #[derive(Deserialize)]
            struct A {
                #[serde(default)]
                revived: carry::Revived,
                now: u64,
                dots: Vec<gleanash_core::Dot>,
            }
            let A { mut revived, now, dots } = args(a)?;
            revived.note(now, dots);
            out(&revived)
        }
        "adopt" => {
            // What a follow carries besides my own edits (`carry::adopt`):
            // `ats` the `at` of the rekeys on the new path that are not on mine.
            #[derive(Deserialize)]
            struct A {
                h: u32,
                cut: VClock,
                #[serde(default)]
                seen: carry::Seen,
                ats: Vec<u64>,
                #[serde(default)]
                revived: carry::Revived,
                #[serde(default)]
                keys: BTreeSet<String>,
            }
            let A { h, cut, seen, ats, revived, keys } = args(a)?;
            // What the repair took back after the checkpoint is not carried.
            let Some(t) = carry::Seen::safe_time(&ats) else { return out(&Vec::<Edit>::new()) };
            let (Some(safe), Some(skip)) = (seen.before(t).cloned(), revived.after(t)) else { return out(&Vec::<Edit>::new()) };
            with_lib(h, |l| {
                let mut need = vec![];
                for r in l.rep.records() {
                    need.extend(
                        r.vers
                            .iter()
                            .filter(|x| safe.covers(&x.dot) && !cut.covers(&x.dot) && !skip.contains(&x.dot) && x.k.as_ref().map_or(true, |k| keys.contains(k)) && !l.plain.contains_key(&x.dot))
                            .map(|x| x.dot.clone()),
                    );
                }
                if !need.is_empty() {
                    return Err(need_open(need));
                }
                let open = |_: &gleanash_core::Record, x: &gleanash_core::Version| l.plain.get(&x.dot).and_then(|(_, p)| p.clone());
                out(&carry::adopt(&l.rep, &cut, &safe, &skip, open))
            })
        }
        _ => Err(fail("UnknownOp", format!("carry.{name}"))),
    }
}
