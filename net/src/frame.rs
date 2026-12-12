//! Session frames (docs/PROTOCOL.md §4). After the handshake every frame is
//! authenticated with the direction's AES-256-GCM key and a 96-bit nonce
//! made of a 32-bit stream prefix and a 64-bit counter:
//!
//! DATA  10 ‖ tag(4) ‖ seq(8) ‖ AES-GCM(plain) ‖ gcm-tag(16)      nonce 00000001 ‖ seq
//! BLOB  11 ‖ tag(4) ‖ seq(8) ‖ stream(4) ‖ offset(8) ‖ gmac(16) ‖ payload
//!       gmac = AES-GCM tag over empty plaintext, AAD = header ‖ payload  nonce 00000001 ‖ seq
//! ACK   12 ‖ tag(4) ‖ actr(8) ‖ AES-GCM(upto(8) ‖ flags(1)) ‖ gcm-tag(16)  nonce 00000002 ‖ actr
//! RESET 04 ‖ tag(4)                                              (plaintext, "unknown session")
//! BATCH 05 ‖ (len(4) ‖ frame)*                                    (tunnel packing, plaintext wrapper)
//!
//! DATA and BLOB share one sequence space (the reliable ordered stream);
//! the AAD of DATA and ACK is their 13-byte header. Blob payloads are
//! already sealed with the item's file key (DESIGN §4.2-5), so they are not
//! encrypted again, only authenticated and bound to session and position.

use aes_gcm::aead::{AeadInPlace, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce, Tag};

pub const RESET: u8 = 0x04;
/// Tunnel only: several session frames in one relay message, each as u32 length ‖ frame.
pub const BATCH: u8 = 0x05;
pub const DATA: u8 = 0x10;
pub const BLOB: u8 = 0x11;
pub const ACK: u8 = 0x12;
pub const DATA_HDR: usize = 13;
pub const BLOB_HDR: usize = 25;
pub const BLOB_OVERHEAD: usize = BLOB_HDR + 16;
pub const ACK_LEN: usize = 13 + 9 + 16;
/// Largest DATA plaintext (1 flag byte + body) and blob payload: 64 KiB
/// (DESIGN §6; with headers far below the 256 KiB DataChannel/relay limit).
pub const MAX_PLAIN: usize = 64 * 1024;
pub const MAX_BLOB: usize = 64 * 1024;
/// Hard cap on one sealed BLOB stream through the relay tunnel (the relay
/// enforces the same value from the plaintext BLOB header). Keep in step with
/// `gleanash_core::wire::RELAY_BLOB_CAP`, the relay's `BLOB_CAP` and web/js.
pub const RELAY_BLOB_CAP: u64 = 10 * 1024 * 1024;

const P_STREAM: u32 = 1;
const P_ACK: u32 = 2;

fn nonce(prefix: u32, ctr: u64) -> [u8; 12] {
    let mut n = [0u8; 12];
    n[..4].copy_from_slice(&prefix.to_be_bytes());
    n[4..].copy_from_slice(&ctr.to_be_bytes());
    n
}

/// One direction's key.
#[derive(Clone)]
pub struct Dir {
    c: Aes256Gcm,
    tag: [u8; 4],
}

#[derive(Debug, PartialEq, Eq)]
pub enum Opened {
    Data { seq: u64, plain: Vec<u8> },
    Blob { seq: u64, stream: u32, offset: u64, payload: Vec<u8> },
}

impl Dir {
    pub fn new(key: &[u8; 32], tag: [u8; 4]) -> Dir {
        Dir { c: Aes256Gcm::new(key.into()), tag }
    }

    fn hdr(&self, ty: u8, ctr: u64) -> Vec<u8> {
        let mut h = Vec::with_capacity(DATA_HDR);
        h.push(ty);
        h.extend_from_slice(&self.tag);
        h.extend_from_slice(&ctr.to_be_bytes());
        h
    }

    pub fn seal_data(&self, seq: u64, plain: &[u8]) -> Vec<u8> {
        let mut f = self.hdr(DATA, seq);
        let mut body = plain.to_vec();
        let t = self.c.encrypt_in_place_detached(Nonce::from_slice(&nonce(P_STREAM, seq)), &f, &mut body).expect("seal");
        f.extend_from_slice(&body);
        f.extend_from_slice(&t);
        f
    }

    pub fn seal_blob(&self, seq: u64, stream: u32, offset: u64, payload: &[u8]) -> Vec<u8> {
        let mut f = self.hdr(BLOB, seq);
        f.extend_from_slice(&stream.to_be_bytes());
        f.extend_from_slice(&offset.to_be_bytes());
        let mut aad = Vec::with_capacity(BLOB_HDR + payload.len());
        aad.extend_from_slice(&f);
        aad.extend_from_slice(payload);
        let t = self.c.encrypt_in_place_detached(Nonce::from_slice(&nonce(P_STREAM, seq)), &aad, &mut []).expect("seal");
        f.extend_from_slice(&t);
        f.extend_from_slice(payload);
        f
    }

    pub fn seal_ack(&self, actr: u64, upto: u64, flags: u8) -> Vec<u8> {
        let mut f = self.hdr(ACK, actr);
        let mut body = upto.to_be_bytes().to_vec();
        body.push(flags);
        let t = self.c.encrypt_in_place_detached(Nonce::from_slice(&nonce(P_ACK, actr)), &f, &mut body).expect("seal");
        f.extend_from_slice(&body);
        f.extend_from_slice(&t);
        f
    }

    /// Verify and open a DATA or BLOB frame of this session.
    pub fn open(&self, f: &[u8]) -> Option<Opened> {
        if f.len() < DATA_HDR + 16 || f[1..5] != self.tag {
            return None;
        }
        let seq = u64::from_be_bytes(f[5..13].try_into().unwrap());
        let n = nonce(P_STREAM, seq);
        match f[0] {
            DATA => {
                let (h, rest) = f.split_at(DATA_HDR);
                let (ct, t) = rest.split_at(rest.len() - 16);
                let mut body = ct.to_vec();
                self.c.decrypt_in_place_detached(Nonce::from_slice(&n), h, &mut body, Tag::from_slice(t)).ok()?;
                Some(Opened::Data { seq, plain: body })
            }
            BLOB if f.len() >= BLOB_OVERHEAD => {
                let stream = u32::from_be_bytes(f[13..17].try_into().unwrap());
                let offset = u64::from_be_bytes(f[17..25].try_into().unwrap());
                let mut aad = Vec::with_capacity(f.len() - 16);
                aad.extend_from_slice(&f[..BLOB_HDR]);
                aad.extend_from_slice(&f[BLOB_OVERHEAD..]);
                self.c.decrypt_in_place_detached(Nonce::from_slice(&n), &aad, &mut [], Tag::from_slice(&f[BLOB_HDR..BLOB_OVERHEAD])).ok()?;
                Some(Opened::Blob { seq, stream, offset, payload: f[BLOB_OVERHEAD..].to_vec() })
            }
            _ => None,
        }
    }

    /// (actr, upto, flags)
    pub fn open_ack(&self, f: &[u8]) -> Option<(u64, u64, u8)> {
        if f.len() != ACK_LEN || f[0] != ACK || f[1..5] != self.tag {
            return None;
        }
        let actr = u64::from_be_bytes(f[5..13].try_into().unwrap());
        let mut body = f[13..22].to_vec();
        self.c.decrypt_in_place_detached(Nonce::from_slice(&nonce(P_ACK, actr)), &f[..13], &mut body, Tag::from_slice(&f[22..])).ok()?;
        Some((actr, u64::from_be_bytes(body[..8].try_into().unwrap()), body[8]))
    }
}

/// The session tag of a session frame (DATA/BLOB/ACK/RESET).
pub fn tag_of(f: &[u8]) -> Option<[u8; 4]> {
    match *f.first()? {
        DATA | BLOB | ACK | RESET if f.len() >= 5 => Some(f[1..5].try_into().unwrap()),
        _ => None,
    }
}

pub fn reset(tag: [u8; 4]) -> Vec<u8> {
    let mut f = vec![RESET];
    f.extend_from_slice(&tag);
    f
}
