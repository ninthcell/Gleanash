//! Gleanash PQC primitives, format v4.
//!
//! Only standard algorithms, called through their standard interfaces; no
//! hybrid and no combiner of our own. Shared by the desktop and the
//! browser's wasm build:
//!
//! - [`hpke`]: RFC 9180 HPKE with the ML-KEM-1024 KEM (draft-ietf-hpke-pq,
//!   `0x0042`), HKDF-SHA384, AES-256-GCM or export-only.
//! - [`sign`]: pure ML-DSA-87 (FIPS 204), hedged.
//! - [`handshake`]: the peer handshake: an ephemeral ML-KEM-1024 exchange
//!   through the HPKE psk-mode key schedule, HMAC-SHA384 PSK authentication.
//! - [`wrap`]: the recipient wrap of membership documents: HPKE base mode.
//!
//! No randomness is read here: every caller passes the fresh bytes it took
//! from the operating system (native) or `crypto.getRandomValues` (browser).
//! That keeps the same code usable from `wasm32-unknown-unknown` and makes
//! every vector reproducible.

pub mod handshake;
pub mod hpke;
pub mod sign;
pub mod wrap;

/// The format of everything this crate makes (handshake version byte,
/// labels, wraps, signing inputs in `gleanash-core`).
pub const FORMAT: u8 = 4;

/// A heap buffer of secret bytes (an expanded key), wiped when dropped.
#[derive(Clone)]
pub(crate) struct Secret<const N: usize>(Box<[u8; N]>);

impl<const N: usize> Secret<N> {
    pub(crate) fn new() -> Self {
        Secret(Box::new([0u8; N]))
    }
}

impl<const N: usize> std::ops::Deref for Secret<N> {
    type Target = [u8; N];
    fn deref(&self) -> &[u8; N] {
        &self.0
    }
}

impl<const N: usize> std::ops::DerefMut for Secret<N> {
    fn deref_mut(&mut self) -> &mut [u8; N] {
        &mut self.0
    }
}

impl<const N: usize> Drop for Secret<N> {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.0[..]);
    }
}

/// Hex, for the shared vector files.
pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Unhex, for tests and the wasm calls.
pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

/// Constant-time byte comparison.
pub fn eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// One section of the shared vector file `tests/vectors_v4.json`: written
/// when `GLEANASH_WRITE_PQC_VECTORS` is set (run with `--test-threads=1`),
/// asserted otherwise. The browser reproduces the same file
/// (`web/tests/net_unit.mjs`, `web/tests/pqc_member_unit.mjs`).
#[cfg(test)]
pub(crate) fn check_vector(path: &str, section: &str, v: serde_json::Value) {
    let mut all: serde_json::Value = std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_else(|| serde_json::json!({}));
    if std::env::var("GLEANASH_WRITE_PQC_VECTORS").is_ok() {
        all[section] = v;
        std::fs::write(path, serde_json::to_string_pretty(&all).unwrap() + "\n").unwrap();
        return;
    }
    assert_eq!(all[section], v, "PQC v4 vector section {section} changed");
}
