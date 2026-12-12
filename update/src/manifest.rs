//! The manifest and the file that carries it (docs/DESKTOP_UPDATE.md §5-2).
//!
//! The signed bytes are the `payload`, byte for byte; the manifest is parsed
//! from them only after a signature checked. The signed message is
//! [`DOMAIN`] `||` payload, so a signature made for an update is useless
//! anywhere else.

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use gleanash_pqc::sign::PrivateKey;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::timeutil;

/// Domain separation in front of every signed payload.
pub const DOMAIN: &[u8] = b"gleanash-update-v1\0";
/// The manifest format this crate reads and writes.
pub const FORMAT: u32 = 1;
/// Limits on what is parsed (a hostile host can send anything).
pub const MAX_FILE: usize = 128 * 1024;
pub const MAX_PAYLOAD: usize = 32 * 1024;
pub const MAX_SIGS: usize = 8;
pub const MAX_NOTES: usize = 16 * 1024;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub format: u32,
    pub channel: String,
    pub platform: String,
    /// Grows by one per release; the app takes only a larger one (§1-2).
    pub seq: u64,
    pub version: String,
    /// `YYYY-MM-DDTHH:MM:SSZ`, when this manifest was signed (freeze check).
    pub issued: String,
    pub url: String,
    pub size: u64,
    /// Lower-case hex SHA-256 of the exe.
    pub sha256: String,
    /// 0 to 100: the share of profiles that receive it (§5-4).
    pub rollout: u32,
    /// Apps older than this are urged to update (§5-4); not enforced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_seq: Option<u64>,
    /// Names of update keys that are no longer trusted.
    #[serde(default)]
    pub revoke: Vec<String>,
    /// Release notes by language code (`ko`, `en`, `ja`, `zh`; `default` for an untagged text).
    #[serde(default)]
    pub notes: BTreeMap<String, String>,
}

fn simple_name(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && s.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
}

impl Manifest {
    /// Shape checks that need no key: the reason of the first failure.
    pub fn validate(&self) -> Result<(), &'static str> {
        if !simple_name(&self.channel, 32) {
            return Err("channel");
        }
        if !simple_name(&self.platform, 32) {
            return Err("platform");
        }
        if self.seq == 0 {
            return Err("seq");
        }
        if self.version.is_empty() || self.version.len() > 64 || !self.version.bytes().all(|c| c.is_ascii_graphic()) {
            return Err("version");
        }
        if timeutil::parse_utc(&self.issued).is_none() {
            return Err("issued");
        }
        if self.url.is_empty() || self.url.len() > 2048 {
            return Err("url");
        }
        if self.size == 0 {
            return Err("size");
        }
        if self.sha256.len() != 64 || !self.sha256.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')) {
            return Err("sha256");
        }
        if self.rollout > 100 {
            return Err("rollout");
        }
        if self.min_seq.is_some_and(|m| m == 0 || m > self.seq) {
            return Err("min_seq");
        }
        if self.revoke.len() > 16 || !self.revoke.iter().all(|k| simple_name(k, 32)) {
            return Err("revoke");
        }
        if self.notes.len() > 16 || self.notes.iter().map(|(k, v)| k.len() + v.len()).sum::<usize>() > MAX_NOTES || !self.notes.keys().all(|k| simple_name(k, 16)) {
            return Err("notes");
        }
        Ok(())
    }

    /// `issued` as Unix seconds.
    pub fn issued_unix(&self) -> Option<u64> {
        timeutil::parse_utc(&self.issued)
    }

    /// The payload bytes of this manifest, as the signing tool writes them.
    pub fn to_payload(&self) -> Vec<u8> {
        serde_json::to_vec_pretty(self).expect("a manifest serializes")
    }
}

/// One signature of the uploaded file.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SigEntry {
    pub key: String,
    pub sig: String,
}

/// The uploaded file: `{"payload": "<base64>", "sigs": [{"key", "sig"}]}`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SignedFile {
    pub payload: String,
    #[serde(default)]
    pub sigs: Vec<SigEntry>,
}

/// The exact bytes that are signed.
pub fn signing_input(payload: &[u8]) -> Vec<u8> {
    let mut m = Vec::with_capacity(DOMAIN.len() + payload.len());
    m.extend_from_slice(DOMAIN);
    m.extend_from_slice(payload);
    m
}

/// An ML-DSA-87 signature over `DOMAIN || payload`. `rnd`: 32 fresh random
/// bytes (hedged ML-DSA); nothing is read from the system here.
pub fn sign(key: &PrivateKey, payload: &[u8], rnd: &[u8; 32]) -> Vec<u8> {
    key.sign(&signing_input(payload), b"", rnd).expect("empty context")
}

impl SignedFile {
    /// An unsigned file for `payload` (what `release-sign manifest` writes).
    pub fn unsigned(payload: &[u8]) -> SignedFile {
        SignedFile { payload: B64.encode(payload), sigs: Vec::new() }
    }

    pub fn parse(bytes: &[u8]) -> Result<SignedFile, &'static str> {
        if bytes.len() > MAX_FILE {
            return Err("size");
        }
        serde_json::from_slice(bytes).map_err(|_| "envelope")
    }

    /// The payload bytes (strict standard base64).
    pub fn payload_bytes(&self) -> Result<Vec<u8>, &'static str> {
        if self.payload.len() > MAX_PAYLOAD / 3 * 4 + 4 {
            return Err("payload size");
        }
        let p = B64.decode(&self.payload).map_err(|_| "payload base64")?;
        if p.len() > MAX_PAYLOAD {
            return Err("payload size");
        }
        Ok(p)
    }

    /// Add or replace the signature of key `name`.
    pub fn set_sig(&mut self, name: &str, sig: &[u8]) {
        let sig = B64.encode(sig);
        match self.sigs.iter_mut().find(|e| e.key == name) {
            Some(e) => e.sig = sig,
            None => self.sigs.push(SigEntry { key: name.to_string(), sig }),
        }
    }

    pub fn to_json(&self) -> Vec<u8> {
        let mut out = serde_json::to_vec_pretty(self).expect("a signed file serializes");
        out.push(b'\n');
        out
    }
}

/// The host of an update URL: `https` only, no user info, port 443 or none,
/// a plain DNS name (no IP literal). Lower-cased.
pub fn url_host(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    let auth = rest.split(['/', '?', '#']).next()?;
    let (host, port) = match auth.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (auth, None),
    };
    if port.is_some_and(|p| p != "443") {
        return None;
    }
    let host = host.to_ascii_lowercase();
    let ok = !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|l| !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-') && l.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-'))
        && !host.bytes().all(|c| c.is_ascii_digit() || c == b'.');
    ok.then_some(host)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts() {
        assert_eq!(url_host("https://dl.example.com/windows/x.exe").as_deref(), Some("dl.example.com"));
        assert_eq!(url_host("https://DL.Example.com:443/x?y#z").as_deref(), Some("dl.example.com"));
        for bad in [
            "http://dl.example.com/x",
            "https://dl.example.com:8443/x",
            "https://user@dl.example.com/x",
            "https://dl.example.com@evil.example/x",
            "https://dl.example.com\\@evil/x",
            "https://127.0.0.1/x",
            "https://[::1]/x",
            "https:///x",
            "https://-a.example/x",
            "https://a..example/x",
            "ftp://dl.example.com/x",
            "dl.example.com/x",
        ] {
            assert_eq!(url_host(bad), None, "{bad}");
        }
    }
}
