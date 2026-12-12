//! Key derivation (docs/PROTOCOL.md §2, format v4): library room id and peer PSK
//! from the data key, relay peer ids, pairing codes and their room/PSK.
//! It uses HKDF-SHA384 / PBKDF2-HMAC-SHA384 and a 48-byte PSK, so the browser
//! can hold it as a non-extractable HMAC-SHA384 key.

use hmac::{Hmac, Mac};
use sha2::Sha384;

pub type Key = [u8; 32];
pub type Psk = [u8; 48];

pub(crate) fn hmac384(key: &[u8], parts: &[&[u8]]) -> [u8; 48] {
    let mut m = <Hmac<Sha384> as Mac>::new_from_slice(key).expect("HMAC takes any key length");
    for p in parts {
        m.update(p);
    }
    m.finalize().into_bytes().into()
}

pub fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).expect("system random numbers");
    b
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

const B64URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Unpadded base64url (only used for 12-byte peer ids: exactly 16 chars).
pub(crate) fn b64url(b: &[u8]) -> String {
    let mut out = String::new();
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..=c.len() {
            out.push(B64URL[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

/// Where a library's devices meet and how they recognise each other.
#[derive(Clone, PartialEq, Eq)]
pub struct RoomSecrets {
    /// 32 lowercase hex characters; the relay sees this, nothing else.
    pub room: String,
    /// 48-byte PSK; authenticates the handshake and seeds the session key
    /// schedule. Never leaves the device.
    pub psk: Psk,
}

impl std::fmt::Debug for RoomSecrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RoomSecrets {{ room: {}, psk: <hidden> }}", self.room)
    }
}

impl RoomSecrets {
    /// The library room and PSK from the data key (`gleanash-pqc`). v4
    /// labels only, so a device never meets one of another format there.
    pub fn from_dk(dk: &Key) -> RoomSecrets {
        let v = gleanash_pqc::handshake::RoomSecrets::from_dk(dk);
        RoomSecrets { room: hex(&v.room), psk: v.psk }
    }

    /// The temporary pairing room for a normalized 12-character code.
    pub fn from_pairing_code(code: &str, iter: u32) -> RoomSecrets {
        let v = gleanash_pqc::handshake::RoomSecrets::from_pairing_code(code, iter);
        RoomSecrets { room: hex(&v.room), psk: v.psk }
    }

    pub(crate) fn room_bytes(&self) -> [u8; 16] {
        let v = unhex(&self.room).unwrap_or_default();
        let mut r = [0u8; 16];
        if v.len() == 16 {
            r.copy_from_slice(&v);
        }
        r
    }
}

/// The relay address of a device in a library room: an opaque pseudonym the
/// relay can compare (duplicate device ids, §2.6-3) but not link to the
/// device id without the PSK. 16 characters of base64url.
pub fn peer_id_for(psk: &Psk, device: &str) -> String {
    b64url(&hmac384(psk, &[b"gleanash devtag:", device.as_bytes()])[..12])
}

/// A relay address that says nothing about a device, in the shape of
/// [`peer_id_for`]: for a room where the device's own was refused (§1.4).
pub fn random_peer_id() -> String {
    b64url(&random::<12>())
}

/// A re-pairing device's proof that it holds a library key: hex of
/// `HMAC-SHA384(psk, text)`. The text starts with `gleanash repair v4\n`
/// (`gleanash_core::member::repair_input`), which no other HMAC under the PSK does.
pub fn repair_proof(psk: &Psk, text: &str) -> String {
    hex(&hmac384(psk, &[text.as_bytes()]))
}

/// Is `proof` the [`repair_proof`] of `text`? Constant time.
pub fn repair_proof_ok(psk: &Psk, text: &str, proof: &str) -> bool {
    let Some(p) = unhex(proof) else { return false };
    let mut m = <Hmac<Sha384> as Mac>::new_from_slice(psk).expect("HMAC takes any key length");
    m.update(text.as_bytes());
    m.verify_slice(&p).is_ok()
}

// ------------------------------------------------------------------ pairing codes

/// Crockford base32: no I, L, O, U. 12 symbols = 60 bits.
pub const CODE_ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
pub const PAIR_SALT: &str = gleanash_pqc::handshake::PAIR_SALT;
pub const PAIR_ITER: u32 = 200_000;

/// A fresh code, 12 symbols, no separators (see [`format_code`]).
pub fn new_code() -> String {
    random::<12>().iter().map(|b| CODE_ALPHABET[(b & 31) as usize] as char).collect()
}

/// `K7QM2XPA9RTD` -> `K7QM-2XPA-9RTD`.
pub fn format_code(code: &str) -> String {
    let c: Vec<char> = code.chars().collect();
    c.chunks(4).map(|x| x.iter().collect::<String>()).collect::<Vec<_>>().join("-")
}

/// What the user typed -> the canonical 12 symbols. Case, spaces and dashes
/// do not matter; O reads as 0, I and L as 1 (Crockford). None if it cannot
/// be a code.
pub fn normalize_code(input: &str) -> Option<String> {
    let mut out = String::new();
    for ch in input.chars() {
        let c = match ch.to_ascii_uppercase() {
            ' ' | '-' | '\t' => continue,
            'O' => '0',
            'I' | 'L' => '1',
            c => c,
        };
        if !c.is_ascii() || !CODE_ALPHABET.contains(&(c as u8)) {
            return None;
        }
        out.push(c);
    }
    (out.len() == 12).then_some(out)
}

// ------------------------------------------------------------------ relay QR

/// Label of the relay-QR tag; separates its HMAC input from the other PSK HMACs
/// (INIT tag, the handshake's HPKE psk, `devtag:`).
pub const RELAY_QR_LABEL: &str = "gleanash v4 relay qr";

/// The canonical form of a relay address in a link's `r` (§5.1): spaces and trailing `/`
/// gone, scheme and host lower case; for `wss://` without a path just `host[:port]`,
/// otherwise the whole address. None: not a `ws://` / `wss://` address.
/// The tag [`relay_qr_tag`] is over this form, so both implementations agree on it
/// (`net/tests/vectors_v4.json`, `relay_qr`).
pub fn relay_qr_form(relay: &str) -> Option<String> {
    let r = relay.trim();
    let (scheme, rest) = r.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "ws" && scheme != "wss" {
        return None;
    }
    let (authority, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    if authority.is_empty() || authority.contains(['@', ' ', '\t']) || path.contains(['?', '#', ' ', '\t']) {
        return None;
    }
    let (authority, path) = (authority.to_ascii_lowercase(), path.trim_end_matches('/'));
    Some(if scheme == "wss" && path.is_empty() { authority } else { format!("{scheme}://{authority}{path}") })
}

/// The address a link's `r` stands for: the canonical form, with `wss://` put back
/// in front of a bare host. None: not usable.
pub fn relay_from_qr(r: &str) -> Option<String> {
    let r = r.trim();
    let full = if r.contains("://") { r.to_string() } else { format!("wss://{r}") };
    let form = relay_qr_form(&full)?;
    Some(if form.contains("://") { form } else { format!("wss://{form}") })
}

/// `r` as it is written into a link: everything but `A-Za-z0-9-._~` and `:` is percent-encoded.
pub fn relay_qr_encode(r: &str) -> String {
    let mut out = String::new();
    for b in r.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~:".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The tag `m` of a link's `r` (§5.3): `base64url(HMAC-SHA384(psk, label ‖ 0x00 ‖ r)[0..9])`,
/// 12 characters. `r` is the canonical form ([`relay_qr_form`]). Only a device that
/// has the library's PSK can make it.
pub fn relay_qr_tag(psk: &Psk, r: &str) -> String {
    b64url(&hmac384(psk, &[RELAY_QR_LABEL.as_bytes(), &[0], r.as_bytes()])[..9])
}

/// The relay QR's parameters (§5.1), `r=<relay>&m=<tag>`: the whole of a "relay QR"
/// (`<web origin>/#r=…&m=…`, no `j`), which carries `r` even when it is the build relay (an
/// isolated device must be able to learn it). None: the relay has no usable form.
pub fn relay_qr_params(relay: &str, psk: &Psk) -> Option<String> {
    // An address, or already a canonical form (a bare host stands for `wss://host`).
    let r = relay_qr_form(&if relay.contains("://") { relay.to_string() } else { format!("wss://{}", relay.trim()) })?;
    Some(format!("r={}&m={}", relay_qr_encode(&r), relay_qr_tag(psk, &r)))
}

/// What a pairing link adds when the library does not live on the build relay (§5.1):
/// `&r=<relay>&m=<tag>`. Empty when the library's relay is the build relay (the link is
/// then byte for byte the old one) or not usable. `build` is the relay the web app of
/// the build uses (may be empty).
pub fn pairing_link_extra(lib_relay: &str, build: &str, psk: &Psk) -> String {
    let Some(r) = relay_qr_form(lib_relay) else { return String::new() };
    if relay_qr_form(build).as_deref() == Some(r.as_str()) {
        return String::new();
    }
    relay_qr_params(&r, psk).map(|p| format!("&{p}")).unwrap_or_default()
}

/// Does `m` belong to `r` for this PSK? Compared in constant time.
pub fn relay_qr_ok(psk: &Psk, r: &str, m: &str) -> bool {
    let Some(form) = relay_qr_form(&if r.contains("://") { r.to_string() } else { format!("wss://{r}") }) else { return false };
    let want = relay_qr_tag(psk, &form);
    want.len() == m.len() && want.bytes().zip(m.bytes()).fold(0u8, |d, (a, b)| d | (a ^ b)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes() {
        for _ in 0..50 {
            let c = new_code();
            assert_eq!(c.len(), 12);
            assert_eq!(normalize_code(&format_code(&c).to_lowercase()).as_deref(), Some(c.as_str()));
        }
        assert_eq!(normalize_code("k7qm-2xpa-9rtd").as_deref(), Some("K7QM2XPA9RTD"));
        assert_eq!(normalize_code("OIL0 0000 0000").as_deref(), Some("011000000000"));
        assert_eq!(normalize_code("K7QM-2XPA-9RT"), None);
        assert_eq!(normalize_code("K7QM-2XPA-9RTU"), None);
        assert_eq!(b64url(&[0xff; 12]).len(), 16);
    }

    #[test]
    fn relay_qr_forms() {
        assert_eq!(relay_qr_form("wss://Relay.Example.COM/").as_deref(), Some("relay.example.com"));
        assert_eq!(relay_qr_form(" wss://relay.example:8443 ").as_deref(), Some("relay.example:8443"));
        assert_eq!(relay_qr_form("wss://relay.example/room/").as_deref(), Some("wss://relay.example/room"));
        assert_eq!(relay_qr_form("ws://127.0.0.1:9000").as_deref(), Some("ws://127.0.0.1:9000"));
        assert_eq!(relay_qr_form("https://relay.example"), None);
        assert_eq!(relay_qr_form("relay.example"), None);
        assert_eq!(relay_qr_form("wss://"), None);
        assert_eq!(relay_qr_form("wss://u@relay.example"), None);
        assert_eq!(relay_from_qr("relay.example:8443").as_deref(), Some("wss://relay.example:8443"));
        assert_eq!(relay_from_qr("wss://relay.example/room").as_deref(), Some("wss://relay.example/room"));
        assert_eq!(relay_qr_encode("wss://relay.example/room"), "wss:%2F%2Frelay.example%2Froom");
        let psk = [7u8; 48];
        let m = relay_qr_tag(&psk, "relay.example");
        assert_eq!(m.len(), 12);
        assert!(relay_qr_ok(&psk, "relay.example", &m));
        assert!(relay_qr_ok(&psk, "WSS://Relay.Example/", &m), "any spelling of the same relay");
        assert!(!relay_qr_ok(&psk, "relay.other", &m));
        assert!(!relay_qr_ok(&[8u8; 48], "relay.example", &m), "another library's key");
        assert!(!relay_qr_ok(&psk, "relay.example", ""));
        // A relay QR (`#r=…&m=…`) names the relay even when it is the build relay; a link does not.
        assert_eq!(relay_qr_params("wss://relay.example", &psk), Some(format!("r=relay.example&m={m}")));
        assert_eq!(pairing_link_extra("wss://relay.example", "wss://relay.example", &psk), "");
        assert_eq!(relay_qr_params("", &psk), None);
    }
}
