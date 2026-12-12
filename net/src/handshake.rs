//! The peer handshake (docs/PROTOCOL.md §3, format v4): the crate
//! `gleanash-pqc` owns the frames, transcript and key schedule; this module
//! only supplies fresh ephemeral seeds from the system RNG.
//!
//! One format only: there is no fallback to an older handshake.

pub use gleanash_pqc::handshake::{
    initiate, respond, HsError, Initiator, Psk, Responder, Room, SessionKeys, FIN, FIN_LEN, INIT,
    INIT_LEN, MAC_LEN, MLKEM_CT_LEN, MLKEM_PK_LEN, RESP, RESP_LEN, VERSION,
};

use crate::keys::random;

/// A fresh ML-KEM-1024 decapsulation seed (`d || z`).
pub fn new_mlkem_seed() -> [u8; 64] {
    random()
}

/// The 32 bytes of FIPS 203 encapsulation randomness.
pub fn new_mlkem_m() -> [u8; 32] {
    random()
}
