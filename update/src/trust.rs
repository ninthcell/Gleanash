//! The keys and hosts the app trusts: `packaging/update-keys.json`, public
//! keys only (nothing in it is secret), compiled into the app.
//!
//! ```json
//! {"format": 1,
//!  "keys": [{"name": "K1", "public": "<base64 ML-DSA-87 public key>"},
//!           {"name": "K2", "public": "<base64 ML-DSA-87 public key>", "role": "reserve"}],
//!  "hosts": ["dl.example.com"]}
//! ```
//!
//! Key names are never reused: a revoked name stays revoked.
//!
//! A key's `role` is `"primary"` (the default when left out) or `"reserve"`.
//! A reserve key is the recovery path of a leaked primary key, so no manifest
//! can revoke it, whoever signed that manifest: it leaves the list only when a
//! new app version ships a different `update-keys.json`.

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use gleanash_pqc::sign::PublicKey;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct KeyEntry {
    pub name: String,
    pub public: String,
    /// `"primary"` or `"reserve"`; absent means primary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
}

/// What a trusted key may do beyond signing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Role {
    /// Signs releases; a manifest signed by another valid key can revoke it.
    #[default]
    Primary,
    /// The recovery key: nothing can revoke it.
    Reserve,
}

/// The JSON file as written.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct TrustFile {
    pub format: u32,
    pub keys: Vec<KeyEntry>,
    #[serde(default)]
    pub hosts: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct TrustedKey {
    pub name: String,
    pub public: PublicKey,
    pub role: Role,
}

/// The parsed trust: usable keys and the hosts an update URL may name.
#[derive(Clone, Debug, Default)]
pub struct Trust {
    pub keys: Vec<TrustedKey>,
    /// Lower-case host names.
    pub hosts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustError {
    Json,
    Format(u32),
    KeyName(String),
    DuplicateKey(String),
    KeyBytes(String),
    KeyRole(String),
    Host(String),
}

impl std::fmt::Display for TrustError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TrustError::Json => write!(f, "update-keys.json is not valid JSON"),
            TrustError::Format(n) => write!(f, "update-keys.json format {n} is not supported"),
            TrustError::KeyName(n) => write!(f, "bad key name {n:?}"),
            TrustError::DuplicateKey(n) => write!(f, "key {n} is listed twice"),
            TrustError::KeyBytes(n) => write!(f, "key {n} is not an ML-DSA-87 public key"),
            TrustError::KeyRole(n) => write!(f, "key {n} has an unknown role (use \"primary\" or \"reserve\")"),
            TrustError::Host(h) => write!(f, "bad host {h:?}"),
        }
    }
}

impl std::error::Error for TrustError {}

impl Trust {
    pub fn parse(json: &str) -> Result<Trust, TrustError> {
        let f: TrustFile = serde_json::from_str(json).map_err(|_| TrustError::Json)?;
        if f.format != 1 {
            return Err(TrustError::Format(f.format));
        }
        let mut keys: Vec<TrustedKey> = Vec::new();
        for e in &f.keys {
            if e.name.is_empty() || e.name.len() > 32 || !e.name.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.')) {
                return Err(TrustError::KeyName(e.name.clone()));
            }
            if keys.iter().any(|k| k.name == e.name) {
                return Err(TrustError::DuplicateKey(e.name.clone()));
            }
            let bytes = B64.decode(&e.public).map_err(|_| TrustError::KeyBytes(e.name.clone()))?;
            let public = PublicKey::from_bytes(&bytes).map_err(|_| TrustError::KeyBytes(e.name.clone()))?;
            let role = match e.role.as_deref() {
                None | Some("primary") => Role::Primary,
                Some("reserve") => Role::Reserve,
                Some(_) => return Err(TrustError::KeyRole(e.name.clone())),
            };
            keys.push(TrustedKey { name: e.name.clone(), public, role });
        }
        let mut hosts = Vec::new();
        for h in &f.hosts {
            let low = h.to_ascii_lowercase();
            // A host name only: validated through the URL rules.
            if crate::manifest::url_host(&format!("https://{low}/")).as_deref() != Some(low.as_str()) {
                return Err(TrustError::Host(h.clone()));
            }
            hosts.push(low);
        }
        Ok(Trust { keys, hosts })
    }

    /// Updates can run only with at least one key and one host.
    pub fn configured(&self) -> bool {
        !self.keys.is_empty() && !self.hosts.is_empty()
    }

    pub fn key(&self, name: &str) -> Option<&TrustedKey> {
        self.keys.iter().find(|k| k.name == name)
    }

    /// True when `name` is a trusted reserve key (nothing may revoke it).
    pub fn is_reserve(&self, name: &str) -> bool {
        self.key(name).is_some_and(|k| k.role == Role::Reserve)
    }
}

/// The committed `packaging/update-keys.json`, as compiled in.
pub const EMBEDDED: &str = include_str!("../../packaging/update-keys.json");

/// The trust compiled into this build. An unreadable file is an error, not an empty trust.
pub fn embedded() -> Result<Trust, TrustError> {
    Trust::parse(EMBEDDED)
}

/// False while `packaging/update-keys.json` has no key or no host (or cannot
/// be read): the app then shows "updates off" and never asks the network.
pub fn updates_configured() -> bool {
    embedded().is_ok_and(|t| t.configured())
}
