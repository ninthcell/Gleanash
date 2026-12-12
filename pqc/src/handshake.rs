//! The peer handshake, format v4: an
//! ephemeral ML-KEM-1024 key exchange run through the HPKE (RFC 9180) psk-mode
//! key schedule, export-only (AEAD `0xFFFF`), with SHA-384 transcripts and
//! HMAC-SHA384 PSK authentication.
//!
//! Wire format (all integers big endian, fixed widths):
//!
//! ```text
//! INIT  = 01 || 04 || sid_i(16) || ek_i(1568) || mac(48)                 1634 bytes
//! RESP  = 02 || 04 || sid_i(16) || sid_r(16) || enc(1568) || mac(48)     1650 bytes
//! FIN   = 03 || sid_i(16) || sid_r(16) || mac(48)                        81 bytes
//! ```
//!
//! Transcript and keys:
//!
//! ```text
//! t1 = SHA-384("gleanash hs1 v4" || room(16) || lp(id_i) || lp(id_r) || sid_i || ek_i)
//! mac_init = HMAC-SHA384(PSK, "gleanash hs init v4" || t1)
//! psk_hs   = HMAC-SHA384(PSK, "gleanash v4 session psk" || t1)        (not on the wire)
//! (enc, ss) = ML-KEM-1024.Encaps(ek_i, m)                             the HPKE Encap
//! t2 = SHA-384("gleanash hs2 v4" || t1 || sid_r || enc)
//! ctx = KeySchedule(mode_psk, ss, info = "gleanash hs v4" || t1 || sid_r,
//!                   psk = psk_hs, psk_id = "gleanash v4 psk")          suite (0x0042, 0x0002, 0xFFFF)
//! i2r, r2i       = ctx.Export("gleanash v4 i2r" / "... r2i" || t2, 32)
//! conf_i, conf_r = ctx.Export("gleanash v4 conf i" / "... conf r" || t2, 48)
//! mac_resp = HMAC-SHA384(conf_r, "gleanash hs resp v4" || t2)
//! mac_fin  = HMAC-SHA384(conf_i, "gleanash hs fin v4" || t2)
//! sid = t2[0..16], tag = t2[0..4]
//! ```
//!
//! RESP and FIN are authenticated with confirmation keys that depend on the
//! ML-KEM shared secret of this attempt and on the PSK, so a peer that only
//! replays the PSK cannot confirm a session. The PSK is used only through
//! HMAC-SHA384 (the INIT tag and `psk_hs`), so the browser holds it as a
//! non-extractable HMAC key. A replayed INIT gets a fresh `sid_r` and `enc`,
//! so an old FIN cannot confirm it.
//!
//! The shared secret, `psk_hs` and the derived keys are wiped when dropped;
//! the session keys handed out are the caller's to keep.

use crate::eq;
use crate::hpke::{self, AEAD_EXPORT_ONLY, MODE_PSK};
use hkdf::Hkdf;
use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha384};
use zeroize::{Zeroize, Zeroizing};

pub const VERSION: u8 = crate::FORMAT;
pub const INIT: u8 = 0x01;
pub const RESP: u8 = 0x02;
pub const FIN: u8 = 0x03;

pub const MLKEM_PK_LEN: usize = hpke::EK_LEN;
pub const MLKEM_CT_LEN: usize = hpke::ENC_LEN;
pub const MAC_LEN: usize = 48;
pub const INIT_LEN: usize = 1 + 1 + 16 + MLKEM_PK_LEN + MAC_LEN;
pub const RESP_LEN: usize = 1 + 1 + 16 + 16 + MLKEM_CT_LEN + MAC_LEN;
pub const FIN_LEN: usize = 1 + 16 + 16 + MAC_LEN;

pub const INFO_LABEL: &[u8] = b"gleanash hs v4";
pub const PSK_ID: &[u8] = b"gleanash v4 psk";
pub const SESSION_PSK_LABEL: &[u8] = b"gleanash v4 session psk";
pub const INIT_MAC_LABEL: &[u8] = b"gleanash hs init v4";

pub type Psk = [u8; 48];
pub type Room = [u8; 16];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HsError {
    Malformed,
    Version,
    BadMac,
    BadKey,
    Unexpected,
}

/// What a finished handshake gives both sides.
#[derive(Clone, PartialEq, Eq)]
pub struct SessionKeys {
    pub sid: [u8; 16],
    pub tag: [u8; 4],
    pub tx: [u8; 32],
    pub rx: [u8; 32],
    pub initiator: bool,
}

impl std::fmt::Debug for SessionKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SessionKeys {{ sid: {}, initiator: {} }}", crate::hex(&self.sid), self.initiator)
    }
}

fn hmac(key: &[u8], parts: &[&[u8]]) -> [u8; MAC_LEN] {
    let mut m = <Hmac<Sha384> as KeyInit>::new_from_slice(key).expect("HMAC takes any key length");
    for p in parts {
        m.update(p);
    }
    m.finalize().into_bytes().into()
}

fn sha384(parts: &[&[u8]]) -> [u8; 48] {
    let mut h = Sha384::new();
    for p in parts {
        h.update(p);
    }
    h.finalize().into()
}

/// One length byte and the id. Relay peer ids are 16 characters; anything
/// over 255 bytes cannot be encoded and is refused by the callers.
fn lp(id: &str) -> Vec<u8> {
    let b = id.as_bytes();
    let mut v = vec![b.len().min(255) as u8];
    v.extend_from_slice(b);
    v
}

fn ids_ok(a: &str, b: &str) -> bool {
    a.len() <= 255 && b.len() <= 255
}

fn th1(room: &Room, id_i: &str, id_r: &str, sid_i: &[u8; 16], ek_i: &[u8]) -> [u8; 48] {
    sha384(&[b"gleanash hs1 v4", room, &lp(id_i), &lp(id_r), sid_i, ek_i])
}

fn th2(t1: &[u8; 48], sid_r: &[u8; 16], enc: &[u8]) -> [u8; 48] {
    sha384(&[b"gleanash hs2 v4", t1, sid_r, enc])
}

/// The session and confirmation keys of one handshake.
pub struct Derived {
    pub i2r: [u8; 32],
    pub r2i: [u8; 32],
    pub conf_i: [u8; 48],
    pub conf_r: [u8; 48],
}

impl Drop for Derived {
    fn drop(&mut self) {
        self.i2r.zeroize();
        self.r2i.zeroize();
        self.conf_i.zeroize();
        self.conf_r.zeroize();
    }
}

/// The HPKE psk of this attempt: HMAC-SHA384(PSK, label || t1). Not sent;
/// a label distinct from the INIT tag. (The browser computes it with its
/// non-extractable PSK key and hands the bytes to [`derive`].)
fn session_psk(psk: &Psk, t1: &[u8; 48]) -> Zeroizing<[u8; 48]> {
    Zeroizing::new(hmac(psk, &[SESSION_PSK_LABEL, t1]))
}

/// Session and confirmation keys: the HPKE psk-mode key schedule over the
/// ML-KEM shared secret, then `Export` bound to `t2`. Changing any input
/// changes every output.
pub fn derive(psk_hs: &[u8; 48], ss: &[u8; 32], t1: &[u8; 48], sid_r: &[u8; 16], t2: &[u8; 48]) -> Derived {
    let mut info = Vec::with_capacity(INFO_LABEL.len() + 48 + 16);
    info.extend_from_slice(INFO_LABEL);
    info.extend_from_slice(t1);
    info.extend_from_slice(sid_r);
    let ctx = hpke::key_schedule(AEAD_EXPORT_ONLY, MODE_PSK, ss, &info, psk_hs, PSK_ID);
    let mut d = Derived { i2r: [0; 32], r2i: [0; 32], conf_i: [0; 48], conf_r: [0; 48] };
    let x = |label: &[u8]| [label, t2.as_slice()].concat();
    ctx.export(&x(b"gleanash v4 i2r"), &mut d.i2r);
    ctx.export(&x(b"gleanash v4 r2i"), &mut d.r2i);
    ctx.export(&x(b"gleanash v4 conf i"), &mut d.conf_i);
    ctx.export(&x(b"gleanash v4 conf r"), &mut d.conf_r);
    d
}

fn session(t2: &[u8; 48], d: &Derived, initiator: bool) -> SessionKeys {
    let mut sid = [0u8; 16];
    sid.copy_from_slice(&t2[..16]);
    let mut tag = [0u8; 4];
    tag.copy_from_slice(&t2[..4]);
    if initiator {
        SessionKeys { sid, tag, tx: d.i2r, rx: d.r2i, initiator }
    } else {
        SessionKeys { sid, tag, tx: d.r2i, rx: d.i2r, initiator }
    }
}

/// The side that sent INIT, waiting for RESP.
pub struct Initiator {
    pub sid_i: [u8; 16],
    ml: hpke::Recipient,
    t1: [u8; 48],
}

/// The side that answered an INIT, waiting for FIN.
pub struct Responder {
    pub sid_i: [u8; 16],
    pub sid_r: [u8; 16],
    t2: [u8; 48],
    d: Derived,
}

/// Start a handshake. `eph_mlkem` is a fresh 64-byte ML-KEM seed (`d || z`).
pub fn initiate(room: &Room, psk: &Psk, me: &str, peer: &str, sid_i: [u8; 16], eph_mlkem: &[u8; 64]) -> Result<(Initiator, Vec<u8>), HsError> {
    if !ids_ok(me, peer) {
        return Err(HsError::Malformed);
    }
    let ml = hpke::Recipient::from_seed(eph_mlkem);
    let ek = ml.public_bytes();
    let t1 = th1(room, me, peer, &sid_i, &ek);
    let mac = hmac(psk, &[INIT_MAC_LABEL, &t1]);
    let mut f = Vec::with_capacity(INIT_LEN);
    f.push(INIT);
    f.push(VERSION);
    f.extend_from_slice(&sid_i);
    f.extend_from_slice(&ek);
    f.extend_from_slice(&mac);
    Ok((Initiator { sid_i, ml, t1 }, f))
}

/// Check an INIT from `peer` and answer it. `mlkem_m` is the 32-byte FIPS
/// 203 encapsulation randomness.
pub fn respond(room: &Room, psk: &Psk, me: &str, peer: &str, init: &[u8], sid_r: [u8; 16], mlkem_m: &[u8; 32]) -> Result<(Responder, Vec<u8>), HsError> {
    if init.len() != INIT_LEN || init[0] != INIT || !ids_ok(me, peer) {
        return Err(HsError::Malformed);
    }
    if init[1] != VERSION {
        return Err(HsError::Version);
    }
    let sid_i: [u8; 16] = init[2..18].try_into().unwrap();
    let ek_i = &init[18..18 + MLKEM_PK_LEN];
    let t1 = th1(room, peer, me, &sid_i, ek_i);
    if !eq(&hmac(psk, &[INIT_MAC_LABEL, &t1]), &init[INIT_LEN - MAC_LEN..]) {
        return Err(HsError::BadMac);
    }
    let (enc, ss) = hpke::encap(ek_i, mlkem_m).map_err(|_| HsError::BadKey)?;
    let t2 = th2(&t1, &sid_r, &enc);
    let d = derive(&session_psk(psk, &t1), &ss, &t1, &sid_r, &t2);
    let mac = hmac(&d.conf_r, &[b"gleanash hs resp v4", &t2]);
    let mut f = Vec::with_capacity(RESP_LEN);
    f.push(RESP);
    f.push(VERSION);
    f.extend_from_slice(&sid_i);
    f.extend_from_slice(&sid_r);
    f.extend_from_slice(&enc);
    f.extend_from_slice(&mac);
    Ok((Responder { sid_i, sid_r, t2, d }, f))
}

impl Initiator {
    /// Check RESP; the session is ready on this side. Returns the FIN to send.
    pub fn finish(&self, psk: &Psk, resp: &[u8]) -> Result<(SessionKeys, Vec<u8>), HsError> {
        if resp.len() != RESP_LEN || resp[0] != RESP {
            return Err(HsError::Malformed);
        }
        if resp[1] != VERSION {
            return Err(HsError::Version);
        }
        if resp[2..18] != self.sid_i {
            return Err(HsError::Unexpected);
        }
        let sid_r: [u8; 16] = resp[18..34].try_into().unwrap();
        let enc = &resp[34..34 + MLKEM_CT_LEN];
        let ss = self.ml.decap(enc).map_err(|_| HsError::Malformed)?;
        let t2 = th2(&self.t1, &sid_r, enc);
        let d = derive(&session_psk(psk, &self.t1), &ss, &self.t1, &sid_r, &t2);
        if !eq(&hmac(&d.conf_r, &[b"gleanash hs resp v4", &t2]), &resp[RESP_LEN - MAC_LEN..]) {
            return Err(HsError::BadMac);
        }
        let mut f = Vec::with_capacity(FIN_LEN);
        f.push(FIN);
        f.extend_from_slice(&self.sid_i);
        f.extend_from_slice(&sid_r);
        f.extend_from_slice(&hmac(&d.conf_i, &[b"gleanash hs fin v4", &t2]));
        Ok((session(&t2, &d, true), f))
    }
}

impl Responder {
    pub fn confirm(&self, fin: &[u8]) -> Result<SessionKeys, HsError> {
        if fin.len() != FIN_LEN || fin[0] != FIN {
            return Err(HsError::Malformed);
        }
        if fin[1..17] != self.sid_i || fin[17..33] != self.sid_r {
            return Err(HsError::Unexpected);
        }
        if !eq(&hmac(&self.d.conf_i, &[b"gleanash hs fin v4", &self.t2]), &fin[33..]) {
            return Err(HsError::BadMac);
        }
        Ok(session(&self.t2, &self.d, false))
    }
}

/// The library room and PSK from a 32-byte data key. Labels are v4 only, so
/// a device never meets a device of another format in the same relay room.
#[derive(Clone, PartialEq, Eq)]
pub struct RoomSecrets {
    pub room: Room,
    pub psk: Psk,
}

impl std::fmt::Debug for RoomSecrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RoomSecrets {{ room: {}, psk: <hidden> }}", crate::hex(&self.room))
    }
}

impl Drop for RoomSecrets {
    fn drop(&mut self) {
        self.psk.zeroize();
    }
}

/// The pairing code salt (PBKDF2-HMAC-SHA384).
pub const PAIR_SALT: &str = "gleanash pair v4";

impl RoomSecrets {
    pub fn from_dk(dk: &[u8; 32]) -> RoomSecrets {
        let mut room = [0u8; 48];
        Hkdf::<Sha384>::new(Some(b"gleanash v4 room salt"), dk).expand(b"gleanash v4 room", &mut room).expect("48 bytes");
        let mut r = [0u8; 16];
        r.copy_from_slice(&room[..16]);
        let mut psk = [0u8; 48];
        Hkdf::<Sha384>::new(Some(b"gleanash v4 peer salt"), dk).expand(b"gleanash v4 peer", &mut psk).expect("48 bytes");
        RoomSecrets { room: r, psk }
    }

    /// The temporary pairing room for a normalized 12-symbol code.
    pub fn from_pairing_code(code: &str, iter: u32) -> RoomSecrets {
        let mut k = Zeroizing::new([0u8; 48]);
        pbkdf2::pbkdf2_hmac::<Sha384>(code.as_bytes(), PAIR_SALT.as_bytes(), iter, &mut *k);
        let mut room = [0u8; 48];
        Hkdf::<Sha384>::new(None, &*k).expand(b"gleanash v4 pair room", &mut room).expect("48 bytes");
        let mut r = [0u8; 16];
        r.copy_from_slice(&room[..16]);
        let mut psk = [0u8; 48];
        Hkdf::<Sha384>::new(None, &*k).expand(b"gleanash v4 pair psk", &mut psk).expect("48 bytes");
        RoomSecrets { room: r, psk }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args() -> (Room, Psk, [u8; 16], [u8; 16], [u8; 64], [u8; 32]) {
        (std::array::from_fn(|i| i as u8), std::array::from_fn(|i| (i as u8).wrapping_mul(3)), [0x11; 16], [0x22; 16], [9; 64], [6; 32])
    }

    #[test]
    fn round_trip_and_rejections() {
        let (room, psk, sid_i, sid_r, ml_i, m) = args();
        let (i, init) = initiate(&room, &psk, "alice", "bob", sid_i, &ml_i).unwrap();
        assert_eq!((init.len(), init[1]), (INIT_LEN, 4));
        let (r, resp) = respond(&room, &psk, "bob", "alice", &init, sid_r, &m).unwrap();
        assert_eq!(resp.len(), RESP_LEN);
        let (ki, fin) = i.finish(&psk, &resp).unwrap();
        let kr = r.confirm(&fin).unwrap();
        assert_eq!(ki.tx, kr.rx);
        assert_eq!(ki.rx, kr.tx);
        assert_ne!(ki.tx, ki.rx);
        assert_eq!(ki.sid, kr.sid);

        let wrong: Psk = [0xaa; 48];
        assert_eq!(respond(&room, &wrong, "bob", "alice", &init, sid_r, &m).err(), Some(HsError::BadMac));
        assert_eq!(respond(&room, &psk, "alice", "bob", &init, sid_r, &m).err(), Some(HsError::BadMac));
        assert_eq!(respond(&room, &psk, "carol", "alice", &init, sid_r, &m).err(), Some(HsError::BadMac));
        let mut other_room = room;
        other_room[0] ^= 1;
        assert_eq!(respond(&other_room, &psk, "bob", "alice", &init, sid_r, &m).err(), Some(HsError::BadMac));
        // The initiator with the wrong PSK cannot confirm the responder.
        assert_eq!(i.finish(&wrong, &resp).err(), Some(HsError::BadMac));

        let mut v3 = init.clone();
        v3[1] = 3;
        assert_eq!(respond(&room, &psk, "bob", "alice", &v3, sid_r, &m).err(), Some(HsError::Version));
        let mut rv = resp.clone();
        rv[1] = 3;
        assert_eq!(i.finish(&psk, &rv).err(), Some(HsError::Version));

        let mut bad = fin.clone();
        bad[40] ^= 1;
        assert_eq!(r.confirm(&bad).err(), Some(HsError::BadMac));

        let (r2, _) = respond(&room, &psk, "bob", "alice", &init, [0x33; 16], &m).unwrap();
        assert_eq!(r2.confirm(&fin).err(), Some(HsError::Unexpected));
        let mut fin_re = fin.clone();
        fin_re[17..33].copy_from_slice(&[0x33; 16]);
        assert_eq!(r2.confirm(&fin_re).err(), Some(HsError::BadMac));

        let long = "x".repeat(256);
        assert_eq!(initiate(&room, &psk, &long, "bob", sid_i, &ml_i).err(), Some(HsError::Malformed));
    }

    /// With the transcript fixed, the keys depend on the PSK and on the KEM
    /// secret each on its own.
    #[test]
    fn derive_depends_on_each_input_independently() {
        let (psk, ss, t1, sid_r, t2) = ([1u8; 48], [2u8; 32], [3u8; 48], [4u8; 16], [5u8; 48]);
        let base = derive(&psk, &ss, &t1, &sid_r, &t2);
        assert_ne!(base.i2r, base.r2i);
        assert_ne!(base.conf_i, base.conf_r);
        let differs = |d: Derived| d.i2r != base.i2r && d.r2i != base.r2i && d.conf_i != base.conf_i && d.conf_r != base.conf_r;
        let mut x = psk;
        x[0] ^= 1;
        assert!(differs(derive(&x, &ss, &t1, &sid_r, &t2)));
        let mut x = ss;
        x[0] ^= 1;
        assert!(differs(derive(&psk, &x, &t1, &sid_r, &t2)));
        let mut x = t1;
        x[0] ^= 1;
        assert!(differs(derive(&psk, &ss, &x, &sid_r, &t2)));
        let mut x = sid_r;
        x[0] ^= 1;
        assert!(differs(derive(&psk, &ss, &t1, &x, &t2)));
        let mut x = t2;
        x[0] ^= 1;
        assert!(differs(derive(&psk, &ss, &t1, &sid_r, &x)));
    }

    #[test]
    fn init_tag_and_session_psk_are_domain_separated() {
        let psk: Psk = [0x09; 48];
        let t = [0x0a; 48];
        assert_ne!(hmac(&psk, &[INIT_MAC_LABEL, &t]), *session_psk(&psk, &t));
    }

    #[test]
    fn tampered_resp_is_rejected() {
        let (room, psk, sid_i, sid_r, ml_i, m) = args();
        let (i, init) = initiate(&room, &psk, "alice", "bob", sid_i, &ml_i).unwrap();
        let (_, resp) = respond(&room, &psk, "bob", "alice", &init, sid_r, &m).unwrap();
        for at in [34 + 10, 20, RESP_LEN - 1] {
            let mut bad = resp.clone();
            bad[at] ^= 1;
            assert_eq!(i.finish(&psk, &bad).err(), Some(HsError::BadMac), "byte {at}");
        }
        let (r, _) = respond(&room, &psk, "bob", "alice", &init, sid_r, &m).unwrap();
        let mut fin = vec![FIN];
        fin.extend_from_slice(&sid_i);
        fin.extend_from_slice(&sid_r);
        fin.extend_from_slice(&[0u8; MAC_LEN]);
        assert_eq!(r.confirm(&fin).err(), Some(HsError::BadMac));
    }

    /// With everything else fixed, the encapsulation randomness (the KEM
    /// secret) changes the keys.
    #[test]
    fn the_kem_contributes() {
        let (room, psk, sid_i, sid_r, ml_i, m) = args();
        let keys = |m: &[u8; 32]| {
            let (i, init) = initiate(&room, &psk, "alice", "bob", sid_i, &ml_i).unwrap();
            let (_, resp) = respond(&room, &psk, "bob", "alice", &init, sid_r, m).unwrap();
            i.finish(&psk, &resp).unwrap().0
        };
        let (a, b) = (keys(&m), keys(&[5; 32]));
        assert!(a.tx != b.tx && a.rx != b.rx);
    }

    /// The shared Gleanash v4 vector: fixed inputs, every frame, transcript,
    /// shared secret, session key and confirmation MAC. Written only when
    /// `GLEANASH_WRITE_PQC_VECTORS=1`; otherwise asserted.
    #[test]
    fn handshake_vectors() {
        use serde_json::json;
        let room: Room = std::array::from_fn(|i| i as u8);
        let psk: Psk = std::array::from_fn(|i| (i as u8).wrapping_mul(5).wrapping_add(1));
        let sid_i = [0x11u8; 16];
        let sid_r = [0x22u8; 16];
        let ml_i: [u8; 64] = std::array::from_fn(|i| (i as u8).wrapping_mul(7).wrapping_add(3));
        let m: [u8; 32] = std::array::from_fn(|i| (i as u8).wrapping_mul(11).wrapping_add(9));

        let (i, init) = initiate(&room, &psk, "alice", "bob", sid_i, &ml_i).unwrap();
        let (r, resp) = respond(&room, &psk, "bob", "alice", &init, sid_r, &m).unwrap();
        let (ki, fin) = i.finish(&psk, &resp).unwrap();
        let kr = r.confirm(&fin).unwrap();
        assert_eq!(ki.tx, kr.rx);
        assert_eq!(ki.sid, kr.sid);

        let enc = &resp[34..34 + MLKEM_CT_LEN];
        let ss = hpke::decap(&ml_i, enc).unwrap();
        let d = &r.d;
        let t2 = &r.t2;
        let psk_hs = session_psk(&psk, &i.t1);
        let dk_secrets = RoomSecrets::from_dk(&[7u8; 32]);
        let code_secrets = RoomSecrets::from_pairing_code("K7QM2XPA9RTD", 200000);

        let v = json!({
            "comment": "Gleanash v4 handshake vector: ML-KEM-1024 through the HPKE psk-mode key schedule (RFC 9180, suite 0x0042/0x0002/0xFFFF), SHA-384 transcripts, HMAC-SHA384 PSK. Hex; labels UTF-8.",
            "room": crate::hex(&room),
            "psk": crate::hex(&psk),
            "initiator_id": "alice",
            "responder_id": "bob",
            "sid_i": crate::hex(&sid_i),
            "sid_r": crate::hex(&sid_r),
            "eph_i_mlkem_seed": crate::hex(&ml_i),
            "mlkem_m": crate::hex(&m),
            "eph_i_mlkem_public": crate::hex(&init[18..18 + MLKEM_PK_LEN]),
            "enc": crate::hex(enc),
            "t1": crate::hex(&i.t1),
            "t2": crate::hex(t2),
            "ss_mlkem": crate::hex(&*ss),
            "session_psk": crate::hex(&*psk_hs),
            "hpke_info": crate::hex(&[INFO_LABEL, &i.t1, &sid_r].concat()),
            "hpke_psk_id": String::from_utf8_lossy(PSK_ID),
            "keys": {
                "i2r": crate::hex(&d.i2r),
                "r2i": crate::hex(&d.r2i),
                "conf_i": crate::hex(&d.conf_i),
                "conf_r": crate::hex(&d.conf_r),
                "sid": crate::hex(&ki.sid),
                "tag": crate::hex(&ki.tag),
            },
            "mac_init": crate::hex(&init[INIT_LEN - MAC_LEN..]),
            "mac_resp": crate::hex(&resp[RESP_LEN - MAC_LEN..]),
            "mac_fin": crate::hex(&fin[FIN_LEN - MAC_LEN..]),
            "frames": {
                "init": crate::hex(&init),
                "resp": crate::hex(&resp),
                "fin": crate::hex(&fin),
            },
            "sizes": {
                "init": INIT_LEN, "resp": RESP_LEN, "fin": FIN_LEN,
                "mlkem_public": MLKEM_PK_LEN, "mac": MAC_LEN,
            },
            "secrets_from_dk": {
                "dk": crate::hex(&[7u8; 32]),
                "room": crate::hex(&dk_secrets.room),
                "psk": crate::hex(&dk_secrets.psk),
            },
            "secrets_from_pairing_code": {
                "code": "K7QM2XPA9RTD",
                "iter": 200000,
                "room": crate::hex(&code_secrets.room),
                "psk": crate::hex(&code_secrets.psk),
            },
        });
        crate::check_vector(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/vectors_v4.json"), "handshake", v);
    }

    #[test]
    fn room_and_pairing_secrets_are_stable_and_distinct() {
        let a = RoomSecrets::from_dk(&[1u8; 32]);
        assert_eq!(a, RoomSecrets::from_dk(&[1u8; 32]));
        let c = RoomSecrets::from_pairing_code("K7QM2XPA9RTD", 1000);
        assert_eq!(c, RoomSecrets::from_pairing_code("K7QM2XPA9RTD", 1000));
        assert_ne!(a.psk, c.psk);
        assert_ne!(a.room, RoomSecrets::from_dk(&[2u8; 32]).room);
    }
}
