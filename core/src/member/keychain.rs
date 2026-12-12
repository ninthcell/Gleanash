//! The password-wrapped key bundle across key epochs (§13.7).
//!
//! A device that opens the library with the password (a desktop at start, a
//! new device at pairing) needs the current library key. A rekey cannot
//! re-wrap under the password (nobody has it at hand), so the bundle stays
//! at the epoch where the password was last set (its *base*) and forward
//! links lead from there to the current epoch:
//!
//! - bundle `{e, eid, salt, iter, wrapped_dk}` in the library record's
//!   `keys` field. Base epoch 0: `wrapped_dk = seal(KEK, "gleanash:dk",
//!   DK₀)`, exactly today's format (`e`, `eid` omitted). Base `b > 0`:
//!   `wrapped_dk = seal(KEK, ring_aad, DK₀ ‖ … ‖ DK_b)`, the keys of every
//!   epoch on the path to `b` (so old records stay readable without
//!   backward seals, see [`super::Rekey`]).
//! - one field per later epoch, `link.<epoch id>` = `seal(DK_prev,
//!   link_aad, DK_epoch)`, written by the rekey's issuer as its first commit
//!   in the new epoch. Fields are keyed by epoch id, so links of competing
//!   branches never overwrite each other.
//!
//! A forward link opens with an older key: it must never be readable by a
//! removed device. It lives only in records sealed with the new epoch's key
//! (and in pairing bundles, local key files), never in a rekey document.
//!
//! Changing the password wraps the ring of the current epoch: the base moves
//! up, earlier links become unused (they are kept; clearing them in the same
//! field write would race with a concurrent rekey's link).

use super::EpochId;
use crate::merge::MetaDoc;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The password-wrapped bundle (`keys` field of the library record).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bundle {
    #[serde(default, skip_serializing_if = "is_zero")]
    pub e: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub eid: String,
    pub salt: String,
    pub iter: u32,
    pub wrapped_dk: String,
    /// The backup key under the password key / under the base epoch's library
    /// key; opaque here, carried so a
    /// bundle read and written back keeps them. Empty: omitted.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub wrapped_bk: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub bk: String,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl Bundle {
    pub fn base(&self) -> EpochId {
        EpochId { n: self.e, id: self.eid.clone() }
    }
}

/// AAD of the wrapped ring of a base epoch (epoch 0: today's `gleanash:dk`).
pub fn ring_aad(lib: &str, base: &EpochId) -> String {
    if base.n == 0 {
        "gleanash:dk".into()
    } else {
        format!("gleanash:ring:{lib}:{}:{}", base.n, base.id)
    }
}

/// AAD of the forward link into epoch `to`.
pub fn link_aad(lib: &str, to: &EpochId) -> String {
    format!("gleanash:link:{lib}:{}:{}", to.n, to.id)
}

pub const LINK: &str = "link.";

pub fn link_field(to: &EpochId) -> String {
    format!("{LINK}{}", to.id)
}

/// The bundle and links of a merged library record.
pub fn from_meta(m: &MetaDoc) -> (Option<Bundle>, BTreeMap<String, String>) {
    let b = m.get("keys").and_then(|v| serde_json::from_value(v.clone()).ok());
    let links = m.fields.iter().filter_map(|(k, v)| Some((k.strip_prefix(LINK)?.to_string(), v.as_str()?.to_string()))).collect();
    (b, links)
}

/// How to get from the password to the key of the last epoch of `path`
/// (epoch 0 first): open the bundle, keep its ring's keys of
/// `path[..=start]`, then open these links in order (`to`, sealed), each
/// with the last key so far.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub start: usize,
    pub links: Vec<(EpochId, String)>,
}

/// The plan for a bundle on a path. Its base on the path: the ring up to the
/// base, then the links after it. A base that is not on the path (a password
/// set on a branch this device has left by following another one,
/// VERIFY_FINDINGS K1): the bundle's ring still starts with epoch 0's key,
/// which every path shares, so the plan starts there and takes the links of
/// the whole path (a follow writes all of them into `keyring.json`; an
/// AEAD failure on the first link means a wrong password or a foreign
/// bundle). Err: what is missing (a link, or the path).
pub fn unlock_plan(b: &Bundle, path: &[EpochId], links: &BTreeMap<String, String>) -> Result<Plan, String> {
    if path.is_empty() {
        return Err("path".into());
    }
    let start = path.iter().position(|e| *e == b.base()).unwrap_or(0);
    let links = path[start + 1..].iter().map(|e| links.get(&e.id).map(|s| (e.clone(), s.clone())).ok_or_else(|| format!("link {}", e.id))).collect::<Result<_, _>>()?;
    Ok(Plan { start, links })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_walks_links_from_the_base() {
        let e = |n: u32, id: &str| EpochId { n, id: id.into() };
        let path = vec![e(0, ""), e(1, "a"), e(2, "b")];
        let mut links = BTreeMap::new();
        links.insert("a".to_string(), "L1".to_string());
        links.insert("b".to_string(), "L2".to_string());
        links.insert("z".to_string(), "other branch".to_string());
        let b0 = Bundle { salt: "s".into(), iter: 1, wrapped_dk: "w".into(), ..Default::default() };
        assert_eq!(unlock_plan(&b0, &path, &links).unwrap(), Plan { start: 0, links: vec![(e(1, "a"), "L1".into()), (e(2, "b"), "L2".into())] });
        let b1 = Bundle { e: 1, eid: "a".into(), ..b0.clone() };
        assert_eq!(unlock_plan(&b1, &path, &links).unwrap(), Plan { start: 1, links: vec![(e(2, "b"), "L2".into())] });
        // K1: a base on another branch starts from epoch 0 with every link of the path.
        let bz = Bundle { e: 1, eid: "z".into(), ..b0.clone() };
        assert_eq!(unlock_plan(&bz, &path, &links), unlock_plan(&b0, &path, &links));
        assert_eq!(unlock_plan(&Bundle { e: 3, eid: "y".into(), ..b0.clone() }, &path[..1], &links).unwrap(), Plan { start: 0, links: vec![] });
        assert_eq!(unlock_plan(&b0, &[], &links), Err("path".into()));
        links.remove("b");
        assert_eq!(unlock_plan(&b0, &path, &links), Err("link b".into()));
        assert_eq!(unlock_plan(&bz, &path, &links), Err("link b".into()));
        assert_eq!(serde_json::to_string(&b0).unwrap(), r#"{"salt":"s","iter":1,"wrapped_dk":"w"}"#, "base 0 is today's bundle");
        assert_eq!(ring_aad("L", &e(0, "")), "gleanash:dk");
    }
}
