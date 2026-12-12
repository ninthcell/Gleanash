//! Gleanash desktop update: the signed manifest and everything that decides
//! whether the app may trust it (docs/DESKTOP_UPDATE.md §1-2, §5).
//!
//! Pure logic: no network, no file I/O, no clock and no randomness (callers
//! pass `now` and fresh random bytes). The signature is the project's
//! pure ML-DSA-87 (FIPS 204, `gleanash_pqc::sign`) over
//! `"gleanash-update-v1\0" || payload`, where the payload is the manifest
//! JSON, checked byte for byte before it is parsed.
//!
//! The desktop's check, in order (U3):
//!
//! 1. [`updates_configured`] (else show "updates off", ask nothing);
//! 2. [`verify_signed`] on the downloaded `stable.json`: authentic? then
//!    [`State::apply_revocations`], [`State::note_seen`] (the newest `seq` and
//!    `issued` seen; an older replay leaves it alone; a reserve key's manifest
//!    overrides what primary keys' manifests left) and [`is_frozen`] for
//!    the "info is old" line;
//! 3. [`verify`] (the same plus the `seq`, replay and host rules): newer?
//!    then [`State::in_rollout`], and after the download the exe's SHA-256
//!    and size.

pub mod manifest;
pub mod state;
pub mod timeutil;
pub mod trust;
pub mod verify;

pub use manifest::{sign, signing_input, url_host, Manifest, SigEntry, SignedFile, DOMAIN, FORMAT};
pub use state::{rollout_allows, rollout_bucket, State};
pub use trust::{embedded as embedded_trust, updates_configured, Role, Trust, TrustError, TrustFile, TrustedKey};
pub use verify::{is_frozen, verify, verify_signed, Context, Reject, Signed, FREEZE_DAYS};
